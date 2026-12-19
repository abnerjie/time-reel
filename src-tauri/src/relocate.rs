//! 照片库健康检查、轻量离线标记与 BLAKE3 自动重定位核心模块（零 tauri 依赖，可独立测试）
//!
//! 安全约束：
//! 1. **只按 `content_hash`（BLAKE3）判等重定位**：绝不按文件名单独匹配改路径，防止同名不同图指错文件；
//! 2. **唯一匹配才自动修改**：同一哈希命中多个候选路径时归入「待确认」列表，绝不猜测；
//! 3. **只改数据库路径，不移动/删除任何磁盘文件**：不新增照片记录，保留原 `id`、`content_hash`、`thumb_path`、`preview_path` 与全部标签/人物关联；
//! 4. **找不到一律标 `offline`，禁止 DELETE 记录或删除缩略图**；
//! 5. **计算量控制**：遍历库根时先用 `file_size` 快筛，仅大小命中缺失记录时才读盘计算 BLAKE3。

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use sqlx::{Row, SqlitePool};
use walkdir::WalkDir;

use crate::models::{
    LibraryAvailabilityReport, LibraryHealthSummary, OfflinePhotoExportReport,
    PurgeOfflineFailure, PurgeOfflinePreview, PurgeOfflineResult, PurgeOfflineSample,
    RelocateApplyReport, RelocateAmbiguousSample, RelocateMatchSample, RelocateMissingSample,
    RelocatePreview, ResolveAmbiguousResult,
};
use crate::organize::{
    check_file_presence, is_same_or_inside_dir, load_library_folder_paths, normalize_path_key,
    FilePresence,
};
use crate::thumbs::{collect_photo_cache_candidates, is_safe_cache_file_in_thumbs_dir};

const MAX_PREVIEW_SAMPLES: usize = 1000;
const MAX_PURGE_PREVIEW_SAMPLES: usize = 20;
const MAX_PURGE_AUDIT_RECORDS: usize = 200;

/// 清理离线条目审计摘要在 `user_settings` 表中的键名
pub const SETTING_OFFLINE_PURGE_AUDIT: &str = "offline_purge_audit";

pub const REASON_MISSING_IN_ROOTS: &str = "missing_in_roots";
pub const REASON_AMBIGUOUS_CANDIDATES: &str = "ambiguous_candidates";
pub const REASON_PERMISSION_DENIED: &str = "permission_denied";
pub const REASON_UNREGISTERED_ROOT: &str = "unregistered_root";
pub const REASON_DECODE_FAILED: &str = "decode_failed";
pub const REASON_PATH_CONFLICT: &str = "path_conflict";
pub const REASON_ROOT_UNREADABLE: &str = "root_unreadable";
pub const REASON_IO_ERROR: &str = "io_error";
pub const REASON_RELOCATABLE_IN_ROOTS: &str = "relocatable_in_roots";

/// 遍历库根时应跳过的目录/文件（与 `scanner.rs` 保持一致，避免把 `.dtrash` 垃圾箱文件重定位回来）
fn is_skipped_entry(path: &Path) -> bool {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if name.starts_with('.') || name.eq_ignore_ascii_case("thumbs.db") {
            return true;
        }
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "$recycle.bin" | "system volume information"
        ) {
            return true;
        }
    }
    false
}

/// 流式计算文件 BLAKE3 十六进制哈希（与 `scanner::hash_file` 完全一致）
pub fn hash_file_blake3(path: &Path) -> anyhow::Result<String> {
    let f = File::open(path)?;
    let mut reader = BufReader::with_capacity(128 * 1024, f);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[derive(Debug, Clone)]
struct PhotoHealthRow {
    id: i64,
    file_path: String,
    file_name: String,
    file_size: i64,
    content_hash: String,
    taken_at: Option<i64>,
    file_status: String,
    decode_status: String,
}

/// 读取全部照片的基础健康字段（兼容未运行 0007 迁移或极简测试表结构）
async fn load_all_photo_health_rows(pool: &SqlitePool) -> anyhow::Result<Vec<PhotoHealthRow>> {
    let has_status_col: bool = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'file_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let has_decode_col: bool = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'decode_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let sql = match (has_status_col, has_decode_col) {
        (true, true) => {
            r#"SELECT id, file_path, file_name, file_size, content_hash, taken_at,
                      COALESCE(file_status, 'ok') AS file_status,
                      COALESCE(decode_status, 'ok') AS decode_status
               FROM photos
               ORDER BY id ASC"#
        }
        (true, false) => {
            r#"SELECT id, file_path, file_name, file_size, content_hash, taken_at,
                      COALESCE(file_status, 'ok') AS file_status,
                      'ok' AS decode_status
               FROM photos
               ORDER BY id ASC"#
        }
        (false, true) => {
            r#"SELECT id, file_path, file_name, file_size, content_hash, taken_at,
                      'ok' AS file_status,
                      COALESCE(decode_status, 'ok') AS decode_status
               FROM photos
               ORDER BY id ASC"#
        }
        (false, false) => {
            r#"SELECT id, file_path, file_name, file_size, content_hash, taken_at,
                      'ok' AS file_status,
                      'ok' AS decode_status
               FROM photos
               ORDER BY id ASC"#
        }
    };

    let rows = sqlx::query(sql).fetch_all(pool).await?;

    Ok(rows
        .into_iter()
        .map(|r| PhotoHealthRow {
            id: r.get("id"),
            file_path: r.get("file_path"),
            file_name: r.get("file_name"),
            file_size: r.get("file_size"),
            content_hash: r.get("content_hash"),
            taken_at: r.get("taken_at"),
            file_status: r.get("file_status"),
            decode_status: r.get("decode_status"),
        })
        .collect())
}

/// 去除被父目录已包含的嵌套库根（例如同时注册了 `D:\Photos` 与 `D:\Photos\工作` 时，仅遍历 `D:\Photos`），
/// 避免同一物理文件被重复扫描与误判为多义候选。
pub fn prune_nested_roots(roots: &[String]) -> Vec<PathBuf> {
    let mut unique: Vec<(PathBuf, String)> = Vec::new();
    let mut seen = HashSet::new();
    for raw in roots {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let pb = PathBuf::from(trimmed);
        let key = normalize_path_key(&pb);
        if seen.insert(key.clone()) {
            unique.push((pb, key));
        }
    }

    // 路径较短者排前，便于先保留外层父目录
    unique.sort_by(|a, b| a.1.len().cmp(&b.1.len()).then_with(|| a.1.cmp(&b.1)));

    let mut pruned: Vec<PathBuf> = Vec::new();
    for (cand, _) in unique {
        let covered = pruned
            .iter()
            .any(|parent| is_same_or_inside_dir(&cand, parent));
        if !covered {
            pruned.push(cand);
        }
    }
    pruned
}

/// 纯 DB 读取当前健康摘要（不触碰磁盘）
pub async fn get_library_health_summary(pool: &SqlitePool) -> anyhow::Result<LibraryHealthSummary> {
    let row = sqlx::query(
        r#"SELECT
             COUNT(*) AS total,
             COALESCE(SUM(CASE WHEN file_status = 'offline' THEN 1 ELSE 0 END), 0) AS offline_count,
             MAX(last_verified_at) AS last_verified_at
           FROM photos"#,
    )
    .fetch_one(pool)
    .await?;

    let total = row.get::<i64, _>("total").max(0) as usize;
    let offline = row.get::<i64, _>("offline_count").max(0) as usize;
    let online = total.saturating_sub(offline);
    let last_verified_at: Option<i64> = row.get("last_verified_at");

    Ok(LibraryHealthSummary {
        total_photos: total,
        online_count: online,
        offline_count: offline,
        last_verified_at,
    })
}

/// 轻量可用性校验：仅执行 `stat` 检查所有照片原路径是否存在，更新 `file_status` 与 `last_verified_at`。
/// 不读取任何文件内容，绝不删除任何记录或缩略图。
pub async fn verify_library_availability(
    pool: &SqlitePool,
) -> anyhow::Result<LibraryAvailabilityReport> {
    let started = Instant::now();
    let rows = load_all_photo_health_rows(pool).await?;
    let total_photos = rows.len();

    // 在阻塞线程中做纯 stat 检查，避免占用异步执行器
    let stat_results: Vec<(i64, bool, bool)> = tokio::task::spawn_blocking(move || {
        rows.into_iter()
            .map(|r| {
                let exists = matches!(
                    check_file_presence(Path::new(&r.file_path)),
                    FilePresence::Exists
                );
                let was_offline = r.file_status == "offline";
                (r.id, exists, was_offline)
            })
            .collect()
    })
    .await?;

    let now = chrono::Utc::now().timestamp();
    let mut online_count = 0usize;
    let mut offline_count = 0usize;
    let mut newly_marked_offline = 0usize;
    let mut newly_restored_online = 0usize;

    let mut tx = pool.begin().await?;
    for (id, exists, was_offline) in stat_results {
        let next_status = if exists {
            online_count += 1;
            if was_offline {
                newly_restored_online += 1;
            }
            "ok"
        } else {
            offline_count += 1;
            if !was_offline {
                newly_marked_offline += 1;
            }
            "offline"
        };
        sqlx::query("UPDATE photos SET file_status = ?, last_verified_at = ? WHERE id = ?")
            .bind(next_status)
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    Ok(LibraryAvailabilityReport {
        total_photos,
        online_count,
        offline_count,
        newly_marked_offline,
        newly_restored_online,
        verified_at: now,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

/// 自动重定位完整计划（供 dry-run 预览与实际执行复用同一套匹配逻辑）
#[derive(Debug, Clone)]
pub struct RelocatePlan {
    pub total_photos: usize,
    pub valid_photo_ids: Vec<(i64, bool)>, // (id, was_offline)
    pub restored_in_place: Vec<RelocateMatchSample>,
    pub fixable: Vec<(RelocateMatchSample, bool)>, // (match, was_offline)
    pub ambiguous: Vec<RelocateAmbiguousSample>,
    pub unfound: Vec<RelocateMissingSample>,
    pub scanned_roots: Vec<String>,
    pub unreadable_roots: Vec<String>,
    pub scanned_files: usize,
    pub hashed_files: usize,
    pub elapsed_ms: u128,
}

impl RelocatePlan {
    pub fn to_preview(&self) -> RelocatePreview {
        let missing_count = self.fixable.len() + self.ambiguous.len() + self.unfound.len();
        RelocatePreview {
            total_photos: self.total_photos,
            missing_count,
            fixable_count: self.fixable.len(),
            ambiguous_count: self.ambiguous.len(),
            unfound_count: self.unfound.len(),
            scanned_roots: self.scanned_roots.clone(),
            unreadable_roots: self.unreadable_roots.clone(),
            scanned_files: self.scanned_files,
            hashed_files: self.hashed_files,
            elapsed_ms: self.elapsed_ms,
            fixable_samples: self
                .fixable
                .iter()
                .take(MAX_PREVIEW_SAMPLES)
                .map(|(m, _)| m.clone())
                .collect(),
            ambiguous_samples: self
                .ambiguous
                .iter()
                .take(MAX_PREVIEW_SAMPLES)
                .cloned()
                .collect(),
            unfound_samples: self
                .unfound
                .iter()
                .take(MAX_PREVIEW_SAMPLES)
                .cloned()
                .collect(),
        }
    }
}

#[derive(Debug, Clone)]
enum MissingPresence {
    Missing,
    PermissionDenied,
    IoError(String),
}

/// 判定单条未能自动找回记录的具体失败原因分类与用户可读说明
fn classify_unfound_reason(
    row: &PhotoHealthRow,
    presence: &MissingPresence,
    raw_roots: &[PathBuf],
    permission_denied_dirs: &[PathBuf],
    other_unreadable_roots: &[PathBuf],
) -> (String, String) {
    let old_path = Path::new(&row.file_path);

    // 1. 显式无读取权限（文件本身、父目录、或所属已注册目录无读取权限）
    if matches!(presence, MissingPresence::PermissionDenied) {
        return (
            REASON_PERMISSION_DENIED.to_string(),
            "目录无读取权限".to_string(),
        );
    }
    if permission_denied_dirs
        .iter()
        .any(|dir| is_same_or_inside_dir(old_path, dir))
    {
        return (
            REASON_PERMISSION_DENIED.to_string(),
            "目录无读取权限".to_string(),
        );
    }
    if let Some(parent) = old_path.parent() {
        if let Err(err) = fs::read_dir(parent) {
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                return (
                    REASON_PERMISSION_DENIED.to_string(),
                    "目录无读取权限".to_string(),
                );
            }
        }
    }

    // 2. 解码失败且无有效内容哈希（无法按 BLAKE3 自动匹配）
    if row.content_hash.trim().is_empty()
        || (row.decode_status != "ok" && row.content_hash.trim().len() < 16)
    {
        return (REASON_DECODE_FAILED.to_string(), "解码失败".to_string());
    }

    // 3. 所属已注册库目录当前无法访问（如移动硬盘未连接）
    if other_unreadable_roots
        .iter()
        .any(|root| is_same_or_inside_dir(old_path, root))
    {
        return (
            REASON_ROOT_UNREADABLE.to_string(),
            "已注册库目录当前无法访问（可能移动硬盘未连接）".to_string(),
        );
    }

    // 4. 原路径所在目录/磁盘未注册为库根
    let inside_any_registered_root = raw_roots
        .iter()
        .any(|root| is_same_or_inside_dir(old_path, root));
    if raw_roots.is_empty() || !inside_any_registered_root {
        return (
            REASON_UNREGISTERED_ROOT.to_string(),
            "所在磁盘未注册为库根".to_string(),
        );
    }

    // 5. 其他 I/O 错误
    if let MissingPresence::IoError(msg) = presence {
        return (
            REASON_IO_ERROR.to_string(),
            if msg.trim().is_empty() {
                "文件读写异常".to_string()
            } else {
                msg.clone()
            },
        );
    }

    // 6. 默认：已扫遍所有可读库根，确实找不到同哈希原文件
    (
        REASON_MISSING_IN_ROOTS.to_string(),
        "源文件在已注册库根中不存在".to_string(),
    )
}

/// 纯只读构建自动重定位计划：
/// 1. `stat` 筛出所有路径失效记录；
/// 2. 递归遍历所有已注册库根（自动去重嵌套目录，跳过 `.dtrash` 等隐藏/系统目录）；
/// 3. 用 `file_size` 快筛，再对候选文件算 BLAKE3 并与缺失记录 `content_hash` 精确匹配；
/// 4. 唯一匹配 → `fixable`；多候选 → `ambiguous`（不自动改）；无匹配 → `unfound`（标 offline 不删）。
pub async fn build_relocate_plan(pool: &SqlitePool) -> anyhow::Result<RelocatePlan> {
    let raw_roots = load_library_folder_paths(pool).await?;
    let rows = load_all_photo_health_rows(pool).await?;

    tokio::task::spawn_blocking(move || build_relocate_plan_sync(rows, raw_roots))
        .await
        .map_err(|e| anyhow::anyhow!("构建重定位计划任务中断：{e}"))?
}

fn build_relocate_plan_sync(
    rows: Vec<PhotoHealthRow>,
    raw_roots: Vec<String>,
) -> anyhow::Result<RelocatePlan> {
    let started = Instant::now();
    let total_photos = rows.len();

    let mut valid_photo_ids: Vec<(i64, bool)> = Vec::new();
    let mut restored_in_place: Vec<RelocateMatchSample> = Vec::new();
    let mut valid_db_paths: HashSet<String> = HashSet::new();
    let mut missing_rows: Vec<(PhotoHealthRow, MissingPresence)> = Vec::new();

    for r in rows {
        let p = Path::new(&r.file_path);
        match check_file_presence(p) {
            FilePresence::Exists => {
                valid_db_paths.insert(normalize_path_key(p));
                let was_offline = r.file_status == "offline";
                valid_photo_ids.push((r.id, was_offline));
                if was_offline {
                    restored_in_place.push(RelocateMatchSample {
                        photo_id: r.id,
                        old_path: r.file_path.clone(),
                        new_path: r.file_path,
                        old_file_name: r.file_name.clone(),
                        new_file_name: r.file_name,
                        content_hash: r.content_hash,
                        was_offline: true,
                    });
                }
            }
            FilePresence::Missing => {
                missing_rows.push((r, MissingPresence::Missing));
            }
            FilePresence::PermissionDenied(_) => {
                missing_rows.push((r, MissingPresence::PermissionDenied));
            }
            FilePresence::Error(msg) => {
                missing_rows.push((r, MissingPresence::IoError(msg)));
            }
        }
    }

    // 检查所有注册库根的可读性，区分无读取权限 vs 其他不可访问，并对可读库根做嵌套目录去重
    let raw_root_paths: Vec<PathBuf> = raw_roots
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    let mut readable_raw: Vec<String> = Vec::new();
    let mut unreadable_roots: Vec<String> = Vec::new();
    let mut permission_denied_dirs: Vec<PathBuf> = Vec::new();
    let mut other_unreadable_roots: Vec<PathBuf> = Vec::new();
    for root_str in &raw_roots {
        let trimmed = root_str.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = Path::new(trimmed);
        match fs::read_dir(p) {
            Ok(_) if p.is_dir() => {
                readable_raw.push(trimmed.to_string());
            }
            Ok(_) => {
                unreadable_roots.push(trimmed.to_string());
                other_unreadable_roots.push(p.to_path_buf());
            }
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                unreadable_roots.push(trimmed.to_string());
                permission_denied_dirs.push(p.to_path_buf());
            }
            Err(_) => {
                unreadable_roots.push(trimmed.to_string());
                other_unreadable_roots.push(p.to_path_buf());
            }
        }
    }
    let scan_roots = prune_nested_roots(&readable_raw);
    let scanned_roots: Vec<String> = scan_roots
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();

    if missing_rows.is_empty() {
        return Ok(RelocatePlan {
            total_photos,
            valid_photo_ids,
            restored_in_place,
            fixable: Vec::new(),
            ambiguous: Vec::new(),
            unfound: Vec::new(),
            scanned_roots,
            unreadable_roots,
            scanned_files: 0,
            hashed_files: 0,
            elapsed_ms: started.elapsed().as_millis(),
        });
    }

    // 构造 size 快筛索引与 content_hash 精确索引（绝不按文件名单独匹配）
    let mut missing_sizes: HashSet<u64> = HashSet::with_capacity(missing_rows.len());
    let mut missing_by_hash: HashMap<String, usize> = HashMap::with_capacity(missing_rows.len());
    for (idx, (r, _)) in missing_rows.iter().enumerate() {
        if r.content_hash.trim().is_empty() {
            continue;
        }
        if r.file_size >= 0 {
            missing_sizes.insert(r.file_size as u64);
        }
        missing_by_hash.insert(r.content_hash.clone(), idx);
    }

    let mut candidates_by_idx: Vec<Vec<PathBuf>> = vec![Vec::new(); missing_rows.len()];
    let mut seen_candidate_keys: HashSet<String> = HashSet::new();
    let mut scanned_files = 0usize;
    let mut hashed_files = 0usize;

    if !missing_by_hash.is_empty() {
        for root in &scan_roots {
            for entry in WalkDir::new(root)
                .follow_links(false)
                .into_iter()
                .filter_entry(|e| e.depth() == 0 || !is_skipped_entry(e.path()))
            {
                let entry = match entry {
                    Ok(e) => e,
                    Err(err) => {
                        if let Some(io_err) = err.io_error() {
                            if io_err.kind() == std::io::ErrorKind::PermissionDenied {
                                if let Some(p) = err.path() {
                                    permission_denied_dirs.push(p.to_path_buf());
                                }
                            }
                        }
                        continue;
                    }
                };
                if !entry.file_type().is_file() {
                    continue;
                }
                scanned_files += 1;

                let path = entry.path();
                let key = normalize_path_key(path);
                if !seen_candidate_keys.insert(key.clone()) {
                    continue;
                }
                // 已被其他有效库记录占用的物理文件不能被复用为重定位目标
                if valid_db_paths.contains(&key) {
                    continue;
                }

                // 阶段 1：按 file_size 快筛（仅元数据 stat，零内容读取）
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if !missing_sizes.contains(&meta.len()) {
                    continue;
                }

                // 阶段 2：计算 BLAKE3 哈希并精确匹配 content_hash
                hashed_files += 1;
                let Ok(hash) = hash_file_blake3(path) else {
                    continue;
                };
                if let Some(&missing_idx) = missing_by_hash.get(&hash) {
                    candidates_by_idx[missing_idx].push(path.to_path_buf());
                }
            }
        }
    }

    let mut fixable: Vec<(RelocateMatchSample, bool)> = Vec::new();
    let mut ambiguous: Vec<RelocateAmbiguousSample> = Vec::new();
    let mut unfound: Vec<RelocateMissingSample> = Vec::new();

    for (idx, (row, presence)) in missing_rows.into_iter().enumerate() {
        let mut cands = std::mem::take(&mut candidates_by_idx[idx]);
        cands.sort();
        match cands.len() {
            1 => {
                let new_pb = &cands[0];
                let new_path = new_pb.to_string_lossy().into_owned();
                let new_file_name = new_pb
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| row.file_name.clone());
                let was_offline = row.file_status == "offline";
                fixable.push((
                    RelocateMatchSample {
                        photo_id: row.id,
                        old_path: row.file_path,
                        new_path,
                        old_file_name: row.file_name,
                        new_file_name,
                        content_hash: row.content_hash,
                        was_offline,
                    },
                    was_offline,
                ));
            }
            n if n > 1 => {
                ambiguous.push(RelocateAmbiguousSample {
                    photo_id: row.id,
                    old_path: row.file_path,
                    file_name: row.file_name,
                    content_hash: row.content_hash,
                    candidate_paths: cands
                        .into_iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect(),
                });
            }
            _ => {
                let (reason_code, reason) = classify_unfound_reason(
                    &row,
                    &presence,
                    &raw_root_paths,
                    &permission_denied_dirs,
                    &other_unreadable_roots,
                );
                unfound.push(RelocateMissingSample {
                    photo_id: row.id,
                    old_path: row.file_path,
                    file_name: row.file_name,
                    file_size: row.file_size,
                    content_hash: row.content_hash,
                    taken_at: row.taken_at,
                    reason_code,
                    reason,
                });
            }
        }
    }

    Ok(RelocatePlan {
        total_photos,
        valid_photo_ids,
        restored_in_place,
        fixable,
        ambiguous,
        unfound,
        scanned_roots,
        unreadable_roots,
        scanned_files,
        hashed_files,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

/// Dry-run 预览自动重定位结果（只读，不修改任何数据库记录或磁盘文件）
pub async fn preview_relocate_missing(pool: &SqlitePool) -> anyhow::Result<RelocatePreview> {
    let plan = build_relocate_plan(pool).await?;
    Ok(plan.to_preview())
}

/// 若 `photos_fts` 虚表存在，增量同步已重定位照片的 `file_name`（保留其余索引列不变）。
/// 在完整 Tauri 应用中，命令层还会调用 `search::sync_photos_fts` 全字段刷新以确保万无一失。
async fn sync_fts_file_names_if_exists(
    pool: &SqlitePool,
    updated: &[RelocateMatchSample],
) -> anyhow::Result<()> {
    if updated.is_empty() {
        return Ok(());
    }
    let fts_exists: bool = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='photos_fts')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);
    if !fts_exists {
        return Ok(());
    }

    let mut tx = pool.begin().await?;
    for item in updated {
        let existing = sqlx::query(
            r#"SELECT location_text, people_text, tags_text, camera_text
               FROM photos_fts
               WHERE photo_id = ?
               LIMIT 1"#,
        )
        .bind(item.photo_id)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(row) = existing {
            let location_text: String = row.get("location_text");
            let people_text: String = row.get("people_text");
            let tags_text: String = row.get("tags_text");
            let camera_text: String = row.get("camera_text");

            sqlx::query("DELETE FROM photos_fts WHERE photo_id = ?")
                .bind(item.photo_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                r#"INSERT INTO photos_fts
                   (photo_id, file_name, location_text, people_text, tags_text, camera_text)
                   VALUES (?, ?, ?, ?, ?, ?)"#,
            )
            .bind(item.photo_id)
            .bind(&item.new_file_name)
            .bind(location_text)
            .bind(people_text)
            .bind(tags_text)
            .bind(camera_text)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// 执行自动重定位：
/// - 仅更新**唯一 BLAKE3 匹配**记录的 `file_path` / `file_name` 并置 `file_status = 'ok'`；
/// - 保留原 `id`、`content_hash`、`thumb_path`、`preview_path` 与全部关联数据，不新增记录；
/// - 多义候选（待确认）与找不到项**绝不改路径、绝不删除记录**，统一标为 `file_status = 'offline'`；
/// - 路径已恢复正常的有效记录同步置为 `file_status = 'ok'`；
/// - 同步刷新 `photos_fts` 中受影响记录的 `file_name`。
pub async fn apply_relocate_missing(pool: &SqlitePool) -> anyhow::Result<RelocateApplyReport> {
    let started = Instant::now();
    let plan = build_relocate_plan(pool).await?;
    let now = chrono::Utc::now().timestamp();

    let mut tx = pool.begin().await?;
    let mut restored_online_count = 0usize;

    // 1. 更新原本有效的照片状态与校验时间戳
    for &(photo_id, was_offline) in &plan.valid_photo_ids {
        if was_offline {
            restored_online_count += 1;
        }
        sqlx::query("UPDATE photos SET file_status = 'ok', last_verified_at = ? WHERE id = ?")
            .bind(now)
            .bind(photo_id)
            .execute(&mut *tx)
            .await?;
    }

    // 2. 更新唯一匹配的失效记录路径（保留 content_hash / thumb_path / preview_path 不变）
    let mut relocated_samples: Vec<RelocateMatchSample> = Vec::new();
    let mut conflict_samples: Vec<RelocateMissingSample> = Vec::new();
    let mut updated_ids: Vec<i64> = Vec::new();
    let mut skipped_conflicts = 0usize;

    for (sample, was_offline) in &plan.fixable {
        // 防御性检查目标路径未被其他记录占用（避免违反 file_path UNIQUE）
        let occupied: Option<i64> =
            sqlx::query_scalar("SELECT id FROM photos WHERE file_path = ? AND id != ? LIMIT 1")
                .bind(&sample.new_path)
                .bind(sample.photo_id)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(other_id) = occupied {
            skipped_conflicts += 1;
            conflict_samples.push(RelocateMissingSample {
                photo_id: sample.photo_id,
                old_path: sample.old_path.clone(),
                file_name: sample.old_file_name.clone(),
                file_size: 0,
                content_hash: sample.content_hash.clone(),
                taken_at: None,
                reason_code: REASON_PATH_CONFLICT.to_string(),
                reason: format!(
                    "目标路径已被库中其他照片（#{}）占用，已按冲突策略跳过（{}）",
                    other_id, sample.new_path
                ),
            });
            sqlx::query(
                "UPDATE photos SET file_status = 'offline', last_verified_at = ? WHERE id = ?",
            )
            .bind(now)
            .bind(sample.photo_id)
            .execute(&mut *tx)
            .await?;
            continue;
        }

        let res = sqlx::query(
            r#"UPDATE photos
               SET file_path = ?, file_name = ?, file_status = 'ok',
                   last_verified_at = ?, updated_at = ?
               WHERE id = ?"#,
        )
        .bind(&sample.new_path)
        .bind(&sample.new_file_name)
        .bind(now)
        .bind(now)
        .bind(sample.photo_id)
        .execute(&mut *tx)
        .await;

        match res {
            Ok(_) => {
                if *was_offline {
                    restored_online_count += 1;
                }
                updated_ids.push(sample.photo_id);
                relocated_samples.push(sample.clone());
            }
            Err(e) => {
                tracing::warn!(
                    "重定位更新 photo_id={} 失败（已安全跳过）: {e:#}",
                    sample.photo_id
                );
                skipped_conflicts += 1;
                conflict_samples.push(RelocateMissingSample {
                    photo_id: sample.photo_id,
                    old_path: sample.old_path.clone(),
                    file_name: sample.old_file_name.clone(),
                    file_size: 0,
                    content_hash: sample.content_hash.clone(),
                    taken_at: None,
                    reason_code: REASON_PATH_CONFLICT.to_string(),
                    reason: format!("更新路径冲突或数据库写入受阻，已安全跳过：{e}"),
                });
            }
        }
    }

    // 3. 多义候选与找不到项统一标为 offline，绝不 DELETE
    let mut marked_offline_count = skipped_conflicts;
    for item in &plan.ambiguous {
        sqlx::query("UPDATE photos SET file_status = 'offline', last_verified_at = ? WHERE id = ?")
            .bind(now)
            .bind(item.photo_id)
            .execute(&mut *tx)
            .await?;
        marked_offline_count += 1;
    }
    for item in &plan.unfound {
        sqlx::query("UPDATE photos SET file_status = 'offline', last_verified_at = ? WHERE id = ?")
            .bind(now)
            .bind(item.photo_id)
            .execute(&mut *tx)
            .await?;
        marked_offline_count += 1;
    }

    tx.commit().await?;

    // 4. 刷新 FTS5 文件名索引（若启用 FTS5）
    if let Err(e) = sync_fts_file_names_if_exists(pool, &relocated_samples).await {
        tracing::warn!("重定位后更新 photos_fts 失败（不影响主库路径）: {e:#}");
    }

    Ok(RelocateApplyReport {
        relocated_count: updated_ids.len(),
        ambiguous_count: plan.ambiguous.len(),
        unfound_count: plan.unfound.len(),
        marked_offline_count,
        restored_online_count,
        skipped_conflicts,
        updated_ids,
        elapsed_ms: started.elapsed().as_millis(),
        samples: relocated_samples
            .into_iter()
            .take(MAX_PREVIEW_SAMPLES)
            .collect(),
        ambiguous_samples: plan
            .ambiguous
            .into_iter()
            .take(MAX_PREVIEW_SAMPLES)
            .collect(),
        unfound_samples: plan
            .unfound
            .into_iter()
            .take(MAX_PREVIEW_SAMPLES)
            .collect(),
        scanned_roots: plan.scanned_roots,
        unreadable_roots: plan.unreadable_roots,
        conflict_samples: conflict_samples
            .into_iter()
            .take(MAX_PREVIEW_SAMPLES)
            .collect(),
        restored_in_place_samples: plan
            .restored_in_place
            .into_iter()
            .take(MAX_PREVIEW_SAMPLES)
            .collect(),
    })
}

/// 多义（同哈希多候选）人工确认落库：
/// 1. 校验所选目标文件存在且可读；
/// 2. 实时重新计算目标文件 BLAKE3 哈希并与数据库 `content_hash` 精确核对，不一致直接拒绝；
/// 3. 事务内校验目标路径未被其他记录占用（含规范化路径比对），若冲突按策略跳过绝不覆盖；
/// 4. 校验通过后仅更新该记录的 `file_path` / `file_name` / `file_status = 'ok'` 并同步 FTS 索引。
pub async fn resolve_ambiguous_relocate(
    pool: &SqlitePool,
    photo_id: i64,
    chosen_path: &Path,
) -> anyhow::Result<ResolveAmbiguousResult> {
    let chosen_raw = chosen_path.to_string_lossy();
    let trimmed = chosen_raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("请选择有效的候选文件路径");
    }
    let target_pb = PathBuf::from(trimmed);

    // 1. 校验目标文件存在、可读且为普通文件
    match check_file_presence(&target_pb) {
        FilePresence::Exists => {}
        FilePresence::Missing => {
            anyhow::bail!("所选候选文件不存在：{trimmed}");
        }
        FilePresence::PermissionDenied(reason) => {
            anyhow::bail!("所选候选文件无读取权限（{reason}）：{trimmed}");
        }
        FilePresence::Error(reason) => {
            anyhow::bail!("无法访问所选候选文件（{reason}）：{trimmed}");
        }
    }
    if !target_pb.is_file() {
        anyhow::bail!("所选路径不是普通文件：{trimmed}");
    }

    // 2. 读取原库记录（兼容无 file_status 列的极老表结构）
    let has_status_col: bool = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'file_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let row = if has_status_col {
        sqlx::query(
            r#"SELECT id, file_path, file_name, content_hash,
                      COALESCE(file_status, 'ok') AS file_status
               FROM photos
               WHERE id = ?
               LIMIT 1"#,
        )
        .bind(photo_id)
        .fetch_optional(pool)
        .await?
    } else {
        sqlx::query(
            r#"SELECT id, file_path, file_name, content_hash,
                      'ok' AS file_status
               FROM photos
               WHERE id = ?
               LIMIT 1"#,
        )
        .bind(photo_id)
        .fetch_optional(pool)
        .await?
    };

    let Some(row) = row else {
        anyhow::bail!("照片记录（#{photo_id}）不存在或已被移除");
    };

    let old_path: String = row.get("file_path");
    let old_file_name: String = row.get("file_name");
    let expected_hash: String = row.get("content_hash");
    let file_status: String = row.get("file_status");
    let was_offline = file_status == "offline";

    if expected_hash.trim().is_empty() {
        anyhow::bail!("该照片缺少内容哈希，无法校验候选文件一致性");
    }

    // 3. 重新计算候选文件 BLAKE3 哈希并精确核对（拒绝哈希不一致的文件）
    let hash_target = target_pb.clone();
    let actual_hash = tokio::task::spawn_blocking(move || hash_file_blake3(&hash_target))
        .await
        .map_err(|e| anyhow::anyhow!("校验候选文件哈希任务中断：{e}"))??;

    if !actual_hash.eq_ignore_ascii_case(expected_hash.trim()) {
        anyhow::bail!(
            "所选文件的内容哈希（BLAKE3）与原记录不一致，已拒绝更新路径（防止误绑到其他照片）"
        );
    }

    let new_path = target_pb.to_string_lossy().into_owned();
    let new_file_name = target_pb
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| old_file_name.clone());

    let chosen_key = normalize_path_key(&target_pb);
    let now = chrono::Utc::now().timestamp();

    // 4. 事务内检测目标路径冲突（精确匹配 + 规范化匹配，遇冲突跳过不覆盖）
    let mut tx = pool.begin().await?;
    let mut conflict_id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM photos WHERE file_path = ? AND id != ? LIMIT 1")
            .bind(&new_path)
            .bind(photo_id)
            .fetch_optional(&mut *tx)
            .await?;

    if conflict_id.is_none() {
        let other_rows = sqlx::query("SELECT id, file_path FROM photos WHERE id != ?")
            .bind(photo_id)
            .fetch_all(&mut *tx)
            .await?;
        for other in other_rows {
            let other_id: i64 = other.get("id");
            let other_path: String = other.get("file_path");
            if normalize_path_key(Path::new(&other_path)) == chosen_key {
                conflict_id = Some(other_id);
                break;
            }
        }
    }

    if let Some(other_id) = conflict_id {
        tx.rollback().await?;
        return Ok(ResolveAmbiguousResult {
            status: "conflict_skipped".to_string(),
            photo_id,
            old_path,
            new_path,
            new_file_name,
            was_offline,
            conflict_photo_id: Some(other_id),
            message: format!(
                "目标路径已被库中另一条照片记录（#{}）占用，已按冲突策略跳过，未覆盖原记录",
                other_id
            ),
        });
    }

    // 5. 更新路径与在线状态（保留 id / content_hash / thumb_path / preview_path 不变）
    if has_status_col {
        sqlx::query(
            r#"UPDATE photos
               SET file_path = ?, file_name = ?, file_status = 'ok',
                   last_verified_at = ?, updated_at = ?
               WHERE id = ?"#,
        )
        .bind(&new_path)
        .bind(&new_file_name)
        .bind(now)
        .bind(now)
        .bind(photo_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            r#"UPDATE photos
               SET file_path = ?, file_name = ?, updated_at = ?
               WHERE id = ?"#,
        )
        .bind(&new_path)
        .bind(&new_file_name)
        .bind(now)
        .bind(photo_id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    // 6. 同步 FTS5 文件名索引
    let sample = RelocateMatchSample {
        photo_id,
        old_path: old_path.clone(),
        new_path: new_path.clone(),
        old_file_name,
        new_file_name: new_file_name.clone(),
        content_hash: expected_hash,
        was_offline,
    };
    if let Err(e) = sync_fts_file_names_if_exists(pool, &[sample]).await {
        tracing::warn!("人工确认路径后更新 photos_fts 失败（不影响主库路径）: {e:#}");
    }

    Ok(ResolveAmbiguousResult {
        status: "updated".to_string(),
        photo_id,
        old_path,
        new_path,
        new_file_name,
        was_offline,
        conflict_photo_id: None,
        message: if was_offline {
            "已确认目标路径并恢复在线".to_string()
        } else {
            "已确认并更新目标路径".to_string()
        },
    })
}

/// 列出当前所有标记为 `offline` 的照片记录（附精准的失败原因分类与说明）
pub async fn list_offline_photos(pool: &SqlitePool) -> anyhow::Result<Vec<RelocateMissingSample>> {
    let rows = sqlx::query(
        r#"SELECT id, file_path, file_name, file_size, content_hash, taken_at
           FROM photos
           WHERE file_status = 'offline'
           ORDER BY taken_at DESC NULLS LAST, id ASC"#,
    )
    .fetch_all(pool)
    .await?;

    if rows.is_empty() {
        return Ok(Vec::new());
    }

    // 借助只读重定位计划，为每条离线记录补充精确的失败原因（区分多义/库根不存在/无权限/未注册库根等）
    let mut reason_by_id: HashMap<i64, (String, String)> = HashMap::new();
    if let Ok(plan) = build_relocate_plan(pool).await {
        for item in plan.unfound {
            reason_by_id.insert(item.photo_id, (item.reason_code, item.reason));
        }
        for item in plan.ambiguous {
            reason_by_id.insert(
                item.photo_id,
                (
                    REASON_AMBIGUOUS_CANDIDATES.to_string(),
                    format!(
                        "找到多个同哈希候选，需人工确认（发现 {} 处同哈希文件）",
                        item.candidate_paths.len()
                    ),
                ),
            );
        }
        for (item, _) in plan.fixable {
            reason_by_id.insert(
                item.photo_id,
                (
                    REASON_RELOCATABLE_IN_ROOTS.to_string(),
                    format!("在已注册库根中发现唯一匹配文件，可执行自动修复（{}）", item.new_path),
                ),
            );
        }
        for item in plan.restored_in_place {
            reason_by_id.insert(
                item.photo_id,
                (
                    "restored_available".to_string(),
                    "原路径文件当前已可访问，点击「检查」即可恢复在线".to_string(),
                ),
            );
        }
    }

    Ok(rows
        .into_iter()
        .map(|r| {
            let photo_id: i64 = r.get("id");
            let (reason_code, reason) = reason_by_id.remove(&photo_id).unwrap_or_else(|| {
                (
                    REASON_MISSING_IN_ROOTS.to_string(),
                    "源文件在已注册库根中不存在".to_string(),
                )
            });
            RelocateMissingSample {
                photo_id,
                old_path: r.get("file_path"),
                file_name: r.get("file_name"),
                file_size: r.get("file_size"),
                content_hash: r.get("content_hash"),
                taken_at: r.get("taken_at"),
                reason_code,
                reason,
            }
        })
        .collect())
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// 将当前所有 `offline` 照片导出为 UTF-8（含 BOM）CSV 清单（含失败原因列），方便在 Windows Excel 中排查
pub async fn export_offline_photos_csv(
    pool: &SqlitePool,
    target_path: &Path,
) -> anyhow::Result<OfflinePhotoExportReport> {
    let items = list_offline_photos(pool).await?;
    if let Some(parent) = target_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut buf = Vec::new();
    // UTF-8 BOM 保证 Windows Excel 直接双击不乱码
    buf.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    buf.write_all(
        b"photo_id,file_name,old_path,file_size,content_hash,taken_at,reason_code,reason\r\n",
    )?;
    for item in &items {
        let taken = item
            .taken_at
            .map(|t| t.to_string())
            .unwrap_or_default();
        let line = format!(
            "{},{},{},{},{},{},{},{}\r\n",
            item.photo_id,
            csv_escape(&item.file_name),
            csv_escape(&item.old_path),
            item.file_size,
            csv_escape(&item.content_hash),
            taken,
            csv_escape(&item.reason_code),
            csv_escape(&item.reason),
        );
        buf.write_all(line.as_bytes())?;
    }
    fs::write(target_path, buf)?;

    Ok(OfflinePhotoExportReport {
        exported_count: items.len(),
        target_path: target_path.to_string_lossy().into_owned(),
    })
}

// ───────────────────────── 清理离线条目（Dry-run 预览 / 事务删除 / 缓存边界清理 / 审计） ─────────────────────────

#[derive(Debug, Clone)]
struct OfflinePurgeRow {
    id: i64,
    file_path: String,
    file_name: String,
    content_hash: String,
    thumb_path: Option<String>,
    preview_path: Option<String>,
    decode_status: String,
}

#[derive(Debug, Clone)]
struct CacheDeleteTarget {
    photo_id: i64,
    file_name: String,
    canon_path: PathBuf,
    bytes: u64,
}

async fn table_exists(pool: &SqlitePool, table_name: &str) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
    )
    .bind(table_name)
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false)
}

async fn load_offline_purge_rows(pool: &SqlitePool) -> anyhow::Result<Vec<OfflinePurgeRow>> {
    let has_status_col: bool = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'file_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);
    if !has_status_col {
        return Ok(Vec::new());
    }

    let has_decode_col: bool = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'decode_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let sql = if has_decode_col {
        r#"SELECT id, file_path, file_name, content_hash, thumb_path, preview_path,
                  COALESCE(decode_status, 'ok') AS decode_status
           FROM photos
           WHERE file_status = 'offline'
           ORDER BY taken_at DESC NULLS LAST, id ASC"#
    } else {
        r#"SELECT id, file_path, file_name, content_hash, thumb_path, preview_path,
                  'ok' AS decode_status
           FROM photos
           WHERE file_status = 'offline'
           ORDER BY taken_at DESC NULLS LAST, id ASC"#
    };

    let rows = sqlx::query(sql).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| OfflinePurgeRow {
            id: r.get("id"),
            file_path: r.get("file_path"),
            file_name: r.get("file_name"),
            content_hash: r.get("content_hash"),
            thumb_path: r.get("thumb_path"),
            preview_path: r.get("preview_path"),
            decode_status: r.get("decode_status"),
        })
        .collect())
}

/// 收集必须受保护的路径与哈希：
/// 1. 全部照片（含 ok 与 offline）的 `file_path`，绝不允许误删任何用户原图；
/// 2. 全部非 offline（`ok`）照片仍在使用的 `thumb_path` / `preview_path` 与 `content_hash`，绝不误删在线照片缓存。
async fn load_protected_cache_guards(
    pool: &SqlitePool,
) -> anyhow::Result<(Vec<String>, HashSet<String>)> {
    let rows = sqlx::query(
        r#"SELECT file_path, content_hash, thumb_path, preview_path,
                  COALESCE(file_status, 'ok') AS file_status
           FROM photos"#,
    )
    .fetch_all(pool)
    .await?;

    let mut protected_raw_paths: Vec<String> = Vec::with_capacity(rows.len() * 2);
    let mut protected_hashes: HashSet<String> = HashSet::new();

    for r in rows {
        let file_path: String = r.get("file_path");
        if !file_path.trim().is_empty() {
            protected_raw_paths.push(file_path);
        }
        let status: String = r.get("file_status");
        if status != "offline" {
            let hash: String = r.get("content_hash");
            if !hash.trim().is_empty() {
                protected_hashes.insert(hash);
            }
            if let Some(tp) = r.get::<Option<String>, _>("thumb_path") {
                if !tp.trim().is_empty() {
                    protected_raw_paths.push(tp);
                }
            }
            if let Some(pp) = r.get::<Option<String>, _>("preview_path") {
                if !pp.trim().is_empty() {
                    protected_raw_paths.push(pp);
                }
            }
        }
    }

    Ok((protected_raw_paths, protected_hashes))
}

/// 同步扫描并校验将要清理的缩略图/预览图缓存文件：
/// - 严格限定在 `thumbs_dir` 内部（通过 `thumbs::is_safe_cache_file_in_thumbs_dir` 规范路径 + 非符号链接校验）；
/// - 排除全部受保护路径（用户原文件及在线照片缓存）；
/// - 按规范化绝对路径去重并统计真实字节数。
fn collect_safe_cache_targets_sync(
    thumbs_dir: &Path,
    offline_rows: &[OfflinePurgeRow],
    protected_raw_paths: &[String],
    protected_hashes: &HashSet<String>,
) -> Vec<CacheDeleteTarget> {
    if offline_rows.is_empty() || !thumbs_dir.is_dir() {
        return Vec::new();
    }

    let mut protected_canon: HashSet<PathBuf> = HashSet::new();
    let mut protected_keys: HashSet<String> = HashSet::new();
    for raw in protected_raw_paths {
        let p = Path::new(raw);
        protected_keys.insert(normalize_path_key(p));
        if let Ok(c) = fs::canonicalize(p) {
            protected_canon.insert(c);
        }
    }

    let mut seen_canon: HashSet<PathBuf> = HashSet::new();
    let mut targets: Vec<CacheDeleteTarget> = Vec::new();

    for row in offline_rows {
        let hash_for_lookup = if protected_hashes.contains(row.content_hash.trim()) {
            ""
        } else {
            row.content_hash.as_str()
        };
        let candidates = collect_photo_cache_candidates(
            thumbs_dir,
            hash_for_lookup,
            row.thumb_path.as_deref(),
            row.preview_path.as_deref(),
        );
        for cand in candidates {
            let Some(canon_path) = is_safe_cache_file_in_thumbs_dir(thumbs_dir, &cand) else {
                if cand.exists() {
                    tracing::warn!(
                        "跳过非缩略图缓存目录内或符号链接路径（已保护）：{}",
                        cand.display()
                    );
                }
                continue;
            };
            if protected_canon.contains(&canon_path)
                || protected_keys.contains(&normalize_path_key(&canon_path))
            {
                continue;
            }
            if !seen_canon.insert(canon_path.clone()) {
                continue;
            }
            let bytes = fs::metadata(&canon_path).map(|m| m.len()).unwrap_or(0);
            targets.push(CacheDeleteTarget {
                photo_id: row.id,
                file_name: row.file_name.clone(),
                canon_path,
                bytes,
            });
        }
    }

    targets
}

/// 清理离线条目 Dry-run 预览：
/// 返回将被清理的离线记录条数、解码失败条数、thumbs 目录内可安全释放的缓存文件数与总字节，
/// 以及前 20 条样例（文件名 + 原路径 + 原因），**不修改任何数据库记录或磁盘文件**。
pub async fn preview_purge_offline(
    pool: &SqlitePool,
    thumbs_dir: &Path,
) -> anyhow::Result<PurgeOfflinePreview> {
    let offline_rows = load_offline_purge_rows(pool).await?;
    if offline_rows.is_empty() {
        return Ok(PurgeOfflinePreview {
            offline_count: 0,
            decode_failed_count: 0,
            cache_file_count: 0,
            cache_total_bytes: 0,
            samples: Vec::new(),
        });
    }

    let offline_count = offline_rows.len();
    let decode_failed_count = offline_rows
        .iter()
        .filter(|r| r.decode_status != "ok")
        .count();

    let detailed = list_offline_photos(pool).await.unwrap_or_default();
    let mut reason_by_id: HashMap<i64, (String, String)> = HashMap::with_capacity(detailed.len());
    for item in detailed {
        reason_by_id.insert(item.photo_id, (item.reason_code, item.reason));
    }

    let (protected_raw_paths, protected_hashes) = load_protected_cache_guards(pool).await?;
    let thumbs_dir_owned = thumbs_dir.to_path_buf();
    let rows_for_cache = offline_rows.clone();
    let cache_targets = tokio::task::spawn_blocking(move || {
        collect_safe_cache_targets_sync(
            &thumbs_dir_owned,
            &rows_for_cache,
            &protected_raw_paths,
            &protected_hashes,
        )
    })
    .await
    .map_err(|e| anyhow::anyhow!("统计待清理缓存任务中断：{e}"))?;

    let cache_file_count = cache_targets.len();
    let cache_total_bytes: u64 = cache_targets.iter().map(|t| t.bytes).sum();

    let samples = offline_rows
        .into_iter()
        .take(MAX_PURGE_PREVIEW_SAMPLES)
        .map(|row| {
            let (reason_code, reason) = reason_by_id.remove(&row.id).unwrap_or_else(|| {
                (
                    REASON_MISSING_IN_ROOTS.to_string(),
                    "源文件在已注册库根中不存在".to_string(),
                )
            });
            PurgeOfflineSample {
                photo_id: row.id,
                file_name: row.file_name,
                old_path: row.file_path,
                decode_status: row.decode_status,
                reason_code,
                reason,
            }
        })
        .collect();

    Ok(PurgeOfflinePreview {
        offline_count,
        decode_failed_count,
        cache_file_count,
        cache_total_bytes,
        samples,
    })
}

/// 清理离线条目（严格仅删除 `file_status = 'offline'` 的数据库记录及 `thumbs_dir` 内对应缓存）：
/// 1. 清理前写入 `user_settings`（键 `offline_purge_audit`）摘要与结构化审计日志，便于事后追溯；
/// 2. 同一事务内显式清理关联子表（`favorites` / `photo_tags` / `faces` / `face_scans` / `photo_embeddings` / `semantic_scans`）
///    与 `photos_fts`（若存在），并执行 `DELETE FROM photos WHERE id = ? AND file_status = 'offline'`（与外键 CASCADE 双保险）；
/// 3. 事务提交成功后，仅删除通过 `thumbs::is_safe_cache_file_in_thumbs_dir` 校验的 `thumbs_dir` 内缓存文件；
/// 4. **绝不删除磁盘上的任何用户原文件**（包括 `.dtrash` 回收站文件与缓存目录外同名文件）；
/// 5. 幂等：重复执行返回 `deleted_count = 0` 且不报错、不覆盖已有审计记录。
pub async fn purge_offline_photos(
    pool: &SqlitePool,
    thumbs_dir: &Path,
) -> anyhow::Result<PurgeOfflineResult> {
    let offline_rows = load_offline_purge_rows(pool).await?;
    if offline_rows.is_empty() {
        return Ok(PurgeOfflineResult::default());
    }

    let (protected_raw_paths, protected_hashes) = load_protected_cache_guards(pool).await?;
    let thumbs_dir_owned = thumbs_dir.to_path_buf();
    let rows_for_cache = offline_rows.clone();
    let cache_targets = tokio::task::spawn_blocking(move || {
        collect_safe_cache_targets_sync(
            &thumbs_dir_owned,
            &rows_for_cache,
            &protected_raw_paths,
            &protected_hashes,
        )
    })
    .await
    .map_err(|e| anyhow::anyhow!("扫描待清理缓存文件任务中断：{e}"))?;

    // 预先检查各关联表是否存在（兼容不同迁移版本或精简测试库）
    let has_user_settings = table_exists(pool, "user_settings").await;
    let has_favorites = table_exists(pool, "favorites").await;
    let has_photo_tags = table_exists(pool, "photo_tags").await;
    let has_faces = table_exists(pool, "faces").await;
    let has_face_scans = table_exists(pool, "face_scans").await;
    let has_photo_embeddings = table_exists(pool, "photo_embeddings").await;
    let has_semantic_scans = table_exists(pool, "semantic_scans").await;
    let has_photos_fts = table_exists(pool, "photos_fts").await;

    let mut tx = pool.begin().await?;

    // 在事务内二次确认当前仍为 offline 的记录，防止并发状态恢复导致误删 ok 记录
    let current_offline_ids: HashSet<i64> =
        sqlx::query_scalar("SELECT id FROM photos WHERE file_status = 'offline'")
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .collect();

    let confirmed_rows: Vec<OfflinePurgeRow> = offline_rows
        .into_iter()
        .filter(|r| current_offline_ids.contains(&r.id))
        .collect();

    if confirmed_rows.is_empty() {
        tx.rollback().await?;
        return Ok(PurgeOfflineResult::default());
    }

    let confirmed_id_set: HashSet<i64> = confirmed_rows.iter().map(|r| r.id).collect();
    let confirmed_targets: Vec<CacheDeleteTarget> = cache_targets
        .into_iter()
        .filter(|t| confirmed_id_set.contains(&t.photo_id))
        .collect();

    let now = chrono::Utc::now();
    let now_ts = now.timestamp();
    let decode_failed_count = confirmed_rows
        .iter()
        .filter(|r| r.decode_status != "ok")
        .count();
    let planned_cache_files = confirmed_targets.len();
    let planned_cache_bytes: u64 = confirmed_targets.iter().map(|t| t.bytes).sum();

    // 1. 清理前写入审计摘要（日志 + user_settings 一行摘要，便于用户事后追溯）
    let sample_names: Vec<&str> = confirmed_rows
        .iter()
        .take(10)
        .map(|r| r.file_name.as_str())
        .collect();
    tracing::info!(
        "开始清理离线条目（审计）：time={} count={} decode_failed={} planned_cache_files={} planned_cache_bytes={} samples={:?}",
        now.to_rfc3339(),
        confirmed_rows.len(),
        decode_failed_count,
        planned_cache_files,
        planned_cache_bytes,
        sample_names
    );

    if has_user_settings {
        let audit_records: Vec<serde_json::Value> = confirmed_rows
            .iter()
            .take(MAX_PURGE_AUDIT_RECORDS)
            .map(|r| {
                serde_json::json!({
                    "photo_id": r.id,
                    "file_name": r.file_name,
                    "old_path": r.file_path,
                    "decode_status": r.decode_status,
                })
            })
            .collect();
        let audit_summary = serde_json::json!({
            "purged_at": now_ts,
            "purged_at_iso": now.to_rfc3339(),
            "count": confirmed_rows.len(),
            "decode_failed_count": decode_failed_count,
            "planned_cache_files": planned_cache_files,
            "planned_cache_bytes": planned_cache_bytes,
            "records_truncated": confirmed_rows.len() > MAX_PURGE_AUDIT_RECORDS,
            "records": audit_records,
        });
        sqlx::query(
            r#"INSERT INTO user_settings (key, value, updated_at)
               VALUES (?, ?, ?)
               ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at"#,
        )
        .bind(SETTING_OFFLINE_PURGE_AUDIT)
        .bind(audit_summary.to_string())
        .bind(now_ts)
        .execute(&mut *tx)
        .await?;
    }

    // 2. 显式清理所有关联表与 FTS，再按 file_status = 'offline' 严格条件删除 photos 行
    let mut deleted_ids: Vec<i64> = Vec::with_capacity(confirmed_rows.len());
    for row in &confirmed_rows {
        let id = row.id;
        if has_favorites {
            sqlx::query("DELETE FROM favorites WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        if has_photo_tags {
            sqlx::query("DELETE FROM photo_tags WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        if has_faces {
            sqlx::query("DELETE FROM faces WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        if has_face_scans {
            sqlx::query("DELETE FROM face_scans WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        if has_photo_embeddings {
            sqlx::query("DELETE FROM photo_embeddings WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        if has_semantic_scans {
            sqlx::query("DELETE FROM semantic_scans WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        if has_photos_fts {
            sqlx::query("DELETE FROM photos_fts WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        let res = sqlx::query("DELETE FROM photos WHERE id = ? AND file_status = 'offline'")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if res.rows_affected() > 0 {
            deleted_ids.push(id);
        }
    }

    tx.commit().await?;

    // 3. 事务提交后再删除 thumbs_dir 内的安全缓存文件（二次边界复验，绝不碰任何目录外文件）
    let deleted_id_set: HashSet<i64> = deleted_ids.iter().copied().collect();
    let final_targets: Vec<CacheDeleteTarget> = confirmed_targets
        .into_iter()
        .filter(|t| deleted_id_set.contains(&t.photo_id))
        .collect();

    let thumbs_dir_for_delete = thumbs_dir.to_path_buf();
    let (deleted_cache_files, freed_cache_bytes, failures) =
        tokio::task::spawn_blocking(move || {
            let mut removed_files = 0usize;
            let mut freed_bytes = 0u64;
            let mut failures: Vec<PurgeOfflineFailure> = Vec::new();

            for target in final_targets {
                // 删除前二次复验边界，确保仍严格位于 thumbs_dir 内且非符号链接
                let Some(verified_path) =
                    is_safe_cache_file_in_thumbs_dir(&thumbs_dir_for_delete, &target.canon_path)
                else {
                    continue;
                };
                let size_before = fs::metadata(&verified_path)
                    .map(|m| m.len())
                    .unwrap_or(target.bytes);
                match fs::remove_file(&verified_path) {
                    Ok(()) => {
                        removed_files += 1;
                        freed_bytes = freed_bytes.saturating_add(size_before);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        let path_str = verified_path.to_string_lossy().into_owned();
                        tracing::warn!("清理离线照片缓存文件失败 {path_str}: {err}");
                        failures.push(PurgeOfflineFailure {
                            photo_id: Some(target.photo_id),
                            file_name: target.file_name,
                            path: path_str,
                            reason: format!("删除缓存文件失败：{err}"),
                        });
                    }
                }
            }

            (removed_files, freed_bytes, failures)
        })
        .await
        .map_err(|e| anyhow::anyhow!("清理缩略图缓存文件任务中断：{e}"))?;

    Ok(PurgeOfflineResult {
        deleted_count: deleted_ids.len(),
        deleted_cache_files,
        freed_cache_bytes,
        deleted_ids,
        failures,
    })
}
