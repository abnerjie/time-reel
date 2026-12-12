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
    LibraryAvailabilityReport, LibraryHealthSummary, OfflinePhotoExportReport, RelocateApplyReport,
    RelocateAmbiguousSample, RelocateMatchSample, RelocateMissingSample, RelocatePreview,
};
use crate::organize::{
    check_file_presence, is_same_or_inside_dir, load_library_folder_paths, normalize_path_key,
    FilePresence,
};

const MAX_PREVIEW_SAMPLES: usize = 50;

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
}

/// 读取全部照片的基础健康字段（兼容未运行 0007 迁移的极老测试库）
async fn load_all_photo_health_rows(pool: &SqlitePool) -> anyhow::Result<Vec<PhotoHealthRow>> {
    let has_status_col: bool = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'file_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let rows = if has_status_col {
        sqlx::query(
            r#"SELECT id, file_path, file_name, file_size, content_hash, taken_at,
                      COALESCE(file_status, 'ok') AS file_status
               FROM photos
               ORDER BY id ASC"#,
        )
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query(
            r#"SELECT id, file_path, file_name, file_size, content_hash, taken_at
               FROM photos
               ORDER BY id ASC"#,
        )
        .fetch_all(pool)
        .await?
    };

    Ok(rows
        .into_iter()
        .map(|r| PhotoHealthRow {
            id: r.get("id"),
            file_path: r.get("file_path"),
            file_name: r.get("file_name"),
            file_size: r.get("file_size"),
            content_hash: r.get("content_hash"),
            taken_at: r.get("taken_at"),
            file_status: if has_status_col {
                r.get("file_status")
            } else {
                "ok".to_string()
            },
        })
        .collect())
}

/// 去除被父目录已包含的嵌套库根（例如同时注册了 `D:\照片` 与 `D:\照片\工作` 时，仅遍历 `D:\照片`），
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
    let mut valid_db_paths: HashSet<String> = HashSet::new();
    let mut missing_rows: Vec<PhotoHealthRow> = Vec::new();

    for r in rows {
        let p = Path::new(&r.file_path);
        match check_file_presence(p) {
            FilePresence::Exists => {
                valid_db_paths.insert(normalize_path_key(p));
                valid_photo_ids.push((r.id, r.file_status == "offline"));
            }
            FilePresence::Missing
            | FilePresence::PermissionDenied(_)
            | FilePresence::Error(_) => {
                missing_rows.push(r);
            }
        }
    }

    // 检查所有注册库根的可读性，并对可读库根做嵌套目录去重
    let mut readable_raw: Vec<String> = Vec::new();
    let mut unreadable_roots: Vec<String> = Vec::new();
    for root_str in &raw_roots {
        let p = Path::new(root_str);
        if p.is_dir() && fs::read_dir(p).is_ok() {
            readable_raw.push(root_str.clone());
        } else {
            unreadable_roots.push(root_str.clone());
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
    for (idx, r) in missing_rows.iter().enumerate() {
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
                let Ok(entry) = entry else {
                    continue;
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

    for (idx, row) in missing_rows.into_iter().enumerate() {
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
                unfound.push(RelocateMissingSample {
                    photo_id: row.id,
                    old_path: row.file_path,
                    file_name: row.file_name,
                    file_size: row.file_size,
                    content_hash: row.content_hash,
                    taken_at: row.taken_at,
                });
            }
        }
    }

    Ok(RelocatePlan {
        total_photos,
        valid_photo_ids,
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
        if occupied.is_some() {
            skipped_conflicts += 1;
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
    })
}

/// 列出当前所有标记为 `offline` 的照片记录
pub async fn list_offline_photos(pool: &SqlitePool) -> anyhow::Result<Vec<RelocateMissingSample>> {
    let rows = sqlx::query(
        r#"SELECT id, file_path, file_name, file_size, content_hash, taken_at
           FROM photos
           WHERE file_status = 'offline'
           ORDER BY taken_at DESC NULLS LAST, id ASC"#,
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| RelocateMissingSample {
            photo_id: r.get("id"),
            old_path: r.get("file_path"),
            file_name: r.get("file_name"),
            file_size: r.get("file_size"),
            content_hash: r.get("content_hash"),
            taken_at: r.get("taken_at"),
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

/// 将当前所有 `offline` 照片导出为 UTF-8（含 BOM）CSV 清单，方便在 Windows Excel 中排查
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
    buf.write_all(b"photo_id,file_name,old_path,file_size,content_hash,taken_at\r\n")?;
    for item in &items {
        let taken = item
            .taken_at
            .map(|t| t.to_string())
            .unwrap_or_default();
        let line = format!(
            "{},{},{},{},{},{}\r\n",
            item.photo_id,
            csv_escape(&item.file_name),
            csv_escape(&item.old_path),
            item.file_size,
            csv_escape(&item.content_hash),
            taken
        );
        buf.write_all(line.as_bytes())?;
    }
    fs::write(target_path, buf)?;

    Ok(OfflinePhotoExportReport {
        exported_count: items.len(),
        target_path: target_path.to_string_lossy().into_owned(),
    })
}
