//! 缩略图陈旧检测、按项重建与旧缓存安全清理（零 tauri 依赖，可独立单元测试）
//!
//! 设计原则：
//! 1. 不依赖全局 `user_settings.thumb_version` 判断是否需要重建；
//! 2. 双重判定：缩略图文件名版本后缀 `_t{v}.jpg` + 实际像素长边（只读文件头，不解码像素）；
//! 3. 不提高缩略图规格：沿用 `scanner::THUMB_LONG_EDGE` (640) / `THUMB_JPEG_QUALITY` (90) / `THUMB_VERSION` (2)；
//! 4. 源文件缺失的照片绝不反复重试解码，明确标为 `missing_source` 并保留旧缩略图与库记录；
//! 5. 仅在某张照片新缩略图生成且落库成功后，才安全删除 `thumbs_dir` 内对应的旧 `_t*.jpg` 缓存文件，绝不触碰用户原图。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use sqlx::{Row, SqlitePool};

use crate::models::{
    ScanProgress, ThumbRebuildFailure, ThumbRebuildResult, ThumbStaleSummary,
};
use crate::organize::{check_file_presence, FilePresence};
use crate::scanner;

/// 单张照片的缩略图陈旧判定原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleReason {
    /// 数据库未记录路径、缓存文件不存在，或缓存文件损坏无法读取尺寸
    MissingOrCorruptCache,
    /// 文件名版本后缀低于当前 `THUMB_VERSION`（如历史 `_t.jpg` 代表 v1）
    OutdatedVersion { actual_version: Option<u32> },
    /// 版本后缀达标，但实际像素长边小于期望值（竖图同样按长边计算）
    Undersized {
        actual_long_edge: u32,
        expected_long_edge: u32,
    },
}

/// 单条陈旧缩略图待处理记录
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleThumbEntry {
    pub id: i64,
    pub file_path: String,
    pub file_name: String,
    pub content_hash: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub thumb_path: Option<String>,
    pub preview_path: Option<String>,
    pub reason: StaleReason,
    pub source_missing: bool,
}

/// 全库陈旧检测完整结果（摘要 + 明细）
#[derive(Debug, Clone, Default)]
pub struct StaleThumbInspection {
    pub summary: ThumbStaleSummary,
    pub items: Vec<StaleThumbEntry>,
}

#[derive(Debug, Clone)]
struct PhotoThumbRow {
    id: i64,
    file_path: String,
    file_name: String,
    content_hash: String,
    width: Option<i64>,
    height: Option<i64>,
    thumb_path: Option<String>,
    preview_path: Option<String>,
}

/// 从缩略图文件名解析缓存版本号：
/// - `{hash}_t.jpg`  -> `Some(1)`（v1 历史格式）
/// - `{hash}_t2.jpg` -> `Some(2)`
/// - `{hash}_t{N}.jpg` (N >= 1) -> `Some(N)`
/// - 其他命名（如 `_p2.jpg` 或非法后缀）-> `None`
pub fn parse_thumb_version(path: &Path) -> Option<u32> {
    let raw = path.to_str();
    let file_name = raw
        .and_then(|s| s.rsplit(['/', '\\']).next())
        .filter(|s| !s.is_empty())
        .or_else(|| path.file_name().and_then(|n| n.to_str()))?;

    let lower = file_name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".jpg")?;
    let (prefix, suffix) = stem.rsplit_once("_t")?;
    if prefix.is_empty() {
        return None;
    }
    if suffix.is_empty() {
        return Some(1);
    }
    if suffix.bytes().all(|b| b.is_ascii_digit()) {
        suffix.parse::<u32>().ok().filter(|&v| v >= 1)
    } else {
        None
    }
}

/// 计算单张照片期望的缩略图长边像素值：
/// - 与 `scanner::thumb_target` 保持一致：不放大原图，原图大于 `THUMB_LONG_EDGE` (640) 时目标为 640；
/// - 竖图同样按长边计算（如 1320×2868 期望长边 640，生成 295×640）；
/// - 若原图尺寸缺失，按 `THUMB_LONG_EDGE` (640) 要求。
pub fn expected_thumb_long_edge(src_width: Option<i64>, src_height: Option<i64>) -> u32 {
    match (src_width, src_height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            let src_long = (w as u64).max(h as u64);
            src_long.min(scanner::THUMB_LONG_EDGE as u64) as u32
        }
        _ => scanner::THUMB_LONG_EDGE,
    }
}

/// 双重判定单张照片的缩略图是否陈旧：
/// 1. 路径为空 / 文件不存在 / 无法读取头尺寸 -> `MissingOrCorruptCache`
/// 2. 文件名版本后缀 < `THUMB_VERSION` -> `OutdatedVersion`
/// 3. 实际像素长边 < 期望长边（640，竖图按长边；原图本身小于 640 则按原图长边）-> `Undersized`
/// 4. 全部达标 -> `None`
pub fn classify_thumb_staleness(
    thumb_path: Option<&str>,
    src_width: Option<i64>,
    src_height: Option<i64>,
) -> Option<StaleReason> {
    let trimmed = thumb_path.map(str::trim).filter(|s| !s.is_empty());
    let Some(tp) = trimmed else {
        return Some(StaleReason::MissingOrCorruptCache);
    };

    let path = Path::new(tp);
    if !path.is_file() {
        return Some(StaleReason::MissingOrCorruptCache);
    }

    let version = parse_thumb_version(path);
    if version.is_none_or(|v| v < scanner::THUMB_VERSION) {
        return Some(StaleReason::OutdatedVersion {
            actual_version: version,
        });
    }

    let Ok((tw, th)) = image::image_dimensions(path) else {
        return Some(StaleReason::MissingOrCorruptCache);
    };

    let actual_long = tw.max(th);
    let expected_long = expected_thumb_long_edge(src_width, src_height);
    if actual_long < expected_long {
        return Some(StaleReason::Undersized {
            actual_long_edge: actual_long,
            expected_long_edge: expected_long,
        });
    }

    None
}

/// 安全判断一个文件是否为可删除的旧版 `_t*.jpg` 缩略图缓存：
/// - 必须真实存在且是普通文件；
/// - 必须位于 `thumbs_dir` 内部（绝不触碰用户原图目录）；
/// - 必须不等于刚生成的 `new_thumb_path`；
/// - 文件名必须符合 `{content_hash}_t*.jpg`（且版本低于 `THUMB_VERSION`）。
fn is_safe_old_thumb_file(
    thumbs_dir: &Path,
    candidate: &Path,
    content_hash: &str,
    new_thumb_path: &Path,
) -> bool {
    if !candidate.is_file() {
        return false;
    }

    let Some(file_name) = candidate.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower_name = file_name.to_ascii_lowercase();
    let expected_prefix = format!("{}_t", content_hash.to_ascii_lowercase());
    if !lower_name.starts_with(&expected_prefix) || !lower_name.ends_with(".jpg") {
        return false;
    }

    let Some(ver) = parse_thumb_version(candidate) else {
        return false;
    };
    if ver >= scanner::THUMB_VERSION {
        return false;
    }

    let Ok(canon_root) = fs::canonicalize(thumbs_dir) else {
        return false;
    };
    let Ok(canon_cand) = fs::canonicalize(candidate) else {
        return false;
    };
    if !canon_cand.starts_with(&canon_root) {
        return false;
    }

    if let Ok(canon_new) = fs::canonicalize(new_thumb_path) {
        if canon_cand == canon_new {
            return false;
        }
    } else if candidate == new_thumb_path {
        return false;
    }

    true
}

/// 安全校验一个候选文件是否严格位于 `thumbs_dir` 内部且为普通文件（非符号链接）。
/// 通过校验后返回规范化后的绝对路径；凡在 `thumbs_dir` 之外、为符号链接或不存在的路径一律返回 `None`。
/// 用于缩略图/预览图缓存清理边界防护，杜绝误删用户原图或缓存目录外同名文件。
pub fn is_safe_cache_file_in_thumbs_dir(thumbs_dir: &Path, candidate: &Path) -> Option<PathBuf> {
    if !thumbs_dir.is_dir() {
        return None;
    }
    let sym_meta = fs::symlink_metadata(candidate).ok()?;
    if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
        return None;
    }
    let canon_root = fs::canonicalize(thumbs_dir).ok()?;
    let canon_cand = fs::canonicalize(candidate).ok()?;
    if canon_cand.starts_with(&canon_root) && canon_cand != canon_root {
        Some(canon_cand)
    } else {
        None
    }
}

/// 枚举某条照片记录可能对应的缩略图/预览图缓存候选路径（尚未过滤磁盘存在性与安全边界）：
/// 包含 DB 记录的 `thumb_path` / `preview_path`，以及 `thumbs_dir` 内按 `content_hash` 生成的历史与当前版本 `_t*` / `_p*` 文件名。
pub fn collect_photo_cache_candidates(
    thumbs_dir: &Path,
    content_hash: &str,
    thumb_path: Option<&str>,
    preview_path: Option<&str>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(p) = thumb_path.map(str::trim).filter(|s| !s.is_empty()) {
        candidates.push(PathBuf::from(p));
    }
    if let Some(p) = preview_path.map(str::trim).filter(|s| !s.is_empty()) {
        candidates.push(PathBuf::from(p));
    }
    let hash = content_hash.trim();
    if !hash.is_empty() {
        candidates.push(thumbs_dir.join(format!("{hash}_t.jpg")));
        candidates.push(thumbs_dir.join(format!("{hash}_p.jpg")));
        for v in 1..=scanner::THUMB_VERSION {
            candidates.push(thumbs_dir.join(format!("{hash}_t{v}.jpg")));
            candidates.push(thumbs_dir.join(format!("{hash}_p{v}.jpg")));
        }
    }
    candidates
}

/// 重建成功后清理对应的旧版 `_t*.jpg` 缓存文件（如 `{hash}_t.jpg`）。
/// 严格限制在 `thumbs_dir` 内，只删自己生成的旧版缩略图缓存，绝不碰用户照片或 `_p*.jpg`。
/// 返回实际删除的旧文件数量。
pub fn cleanup_old_thumb_files(
    thumbs_dir: &Path,
    content_hash: &str,
    old_thumb_path: Option<&str>,
    new_thumb_path: &Path,
) -> usize {
    if content_hash.trim().is_empty() || !thumbs_dir.is_dir() {
        return 0;
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    // 1. 标准历史 v1 命名：{hash}_t.jpg
    candidates.push(thumbs_dir.join(format!("{content_hash}_t.jpg")));
    // 2. 其他低版本命名：{hash}_t1.jpg .. {hash}_t{THUMB_VERSION - 1}.jpg
    for v in 1..scanner::THUMB_VERSION {
        candidates.push(thumbs_dir.join(format!("{content_hash}_t{v}.jpg")));
    }
    // 3. 数据库曾记录的旧缩略图路径（同样须通过安全边界与命名校验）
    if let Some(old_str) = old_thumb_path.map(str::trim).filter(|s| !s.is_empty()) {
        candidates.push(PathBuf::from(old_str));
    }

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut removed = 0usize;
    for cand in candidates {
        if !is_safe_old_thumb_file(thumbs_dir, &cand, content_hash, new_thumb_path) {
            continue;
        }
        let key = fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
        if !seen.insert(key) {
            continue;
        }
        match fs::remove_file(&cand) {
            Ok(()) => {
                removed += 1;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!("清理旧缩略图缓存失败 {}: {err}", cand.display());
            }
        }
    }

    removed
}

async fn load_ok_photo_thumb_rows(pool: &SqlitePool) -> anyhow::Result<Vec<PhotoThumbRow>> {
    let has_decode_err = has_decode_error_column(pool).await;
    let sql = if has_decode_err {
        r#"SELECT id, file_path, file_name, content_hash, width, height, thumb_path, preview_path
           FROM photos
           WHERE decode_status = 'ok'
             AND (decode_error IS NULL OR TRIM(decode_error) = '')
           ORDER BY id ASC"#
    } else {
        r#"SELECT id, file_path, file_name, content_hash, width, height, thumb_path, preview_path
           FROM photos
           WHERE decode_status = 'ok'
           ORDER BY id ASC"#
    };
    let rows = sqlx::query(sql).fetch_all(pool).await?;

    Ok(rows
        .into_iter()
        .map(|r| PhotoThumbRow {
            id: r.get("id"),
            file_path: r.get("file_path"),
            file_name: r.get("file_name"),
            content_hash: r.get("content_hash"),
            width: r.get("width"),
            height: r.get("height"),
            thumb_path: r.get("thumb_path"),
            preview_path: r.get("preview_path"),
        })
        .collect())
}

async fn has_file_status_column(pool: &SqlitePool) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'file_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false)
}

async fn has_decode_error_column(pool: &SqlitePool) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'decode_error')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false)
}

/// 扫描库中所有 `decode_status = 'ok'` 的照片，不依赖全局 `thumb_version`，
/// 按「文件名版本后缀 + 实际像素长边」双重判定找出全部陈旧缩略图，并区分源文件是否缺失。
pub async fn inspect_stale_thumbnails(pool: &SqlitePool) -> anyhow::Result<StaleThumbInspection> {
    let rows = load_ok_photo_thumb_rows(pool).await?;
    let inspection = tokio::task::spawn_blocking(move || inspect_rows_blocking(rows)).await?;
    Ok(inspection)
}

fn inspect_rows_blocking(rows: Vec<PhotoThumbRow>) -> StaleThumbInspection {
    let mut summary = ThumbStaleSummary {
        total_checked: rows.len(),
        ..Default::default()
    };
    let mut items = Vec::new();

    for row in rows {
        let Some(reason) =
            classify_thumb_staleness(row.thumb_path.as_deref(), row.width, row.height)
        else {
            continue;
        };

        let source_missing = matches!(
            check_file_presence(Path::new(&row.file_path)),
            FilePresence::Missing
        );

        summary.stale_count += 1;
        if source_missing {
            summary.missing_source_count += 1;
        } else {
            summary.rebuildable_count += 1;
        }

        match reason {
            StaleReason::OutdatedVersion { .. } => summary.outdated_version_count += 1,
            StaleReason::Undersized { .. } => summary.undersized_count += 1,
            StaleReason::MissingOrCorruptCache => summary.missing_cache_count += 1,
        }

        items.push(StaleThumbEntry {
            id: row.id,
            file_path: row.file_path,
            file_name: row.file_name,
            content_hash: row.content_hash,
            width: row.width,
            height: row.height,
            thumb_path: row.thumb_path,
            preview_path: row.preview_path,
            reason,
            source_missing,
        });
    }

    StaleThumbInspection { summary, items }
}

/// 重建全库所有陈旧缩略图（即使全局 `thumb_version` 已达标也会处理 stale 项）。
/// - 源文件缺失的条目绝不调用解码器，直接计入 `missing_source` 与 `still_stale`；
/// - 重建并落库成功后，自动清理对应的旧 `_t*.jpg` 文件；
/// - 单张失败记录具体原因并保留旧缩略图。
pub async fn rebuild_stale_thumbnails<F>(
    pool: &SqlitePool,
    thumbs_dir: &Path,
    on_progress: F,
) -> anyhow::Result<ThumbRebuildResult>
where
    F: Fn(ScanProgress) + Send + Sync + 'static,
{
    rebuild_stale_thumbnails_with_generator(
        pool,
        thumbs_dir,
        on_progress,
        |file_path, dir, hash| scanner::regenerate_thumbs(file_path, dir, hash),
    )
    .await
}

/// 可注入缩略图生成器的内部实现（便于单测断言：源文件缺失时解码回调 0 次调用、不反复重试）
pub async fn rebuild_stale_thumbnails_with_generator<F, G>(
    pool: &SqlitePool,
    thumbs_dir: &Path,
    on_progress: F,
    generator: G,
) -> anyhow::Result<ThumbRebuildResult>
where
    F: Fn(ScanProgress) + Send + Sync + 'static,
    G: Fn(&Path, &Path, &str) -> anyhow::Result<(String, String)> + Send + Sync + Clone + 'static,
{
    let inspection = inspect_stale_thumbnails(pool).await?;
    let total = inspection.items.len();
    let has_status_col = has_file_status_column(pool).await;
    let has_decode_err_col = has_decode_error_column(pool).await;
    let mut result = ThumbRebuildResult::default();

    for (i, item) in inspection.items.into_iter().enumerate() {
        let current = if item.file_name.trim().is_empty() {
            Path::new(&item.file_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| item.file_path.clone())
        } else {
            item.file_name.clone()
        };

        let presence = check_file_presence(Path::new(&item.file_path));
        match presence {
            FilePresence::Missing => {
                // 源文件缺失：不尝试解码、不反复重试，明确记录原因
                tracing::warn!(
                    "跳过陈旧缩略图重建（源文件缺失） photo_id={} path={}",
                    item.id,
                    item.file_path
                );
                if has_status_col {
                    let now = chrono::Utc::now().timestamp();
                    let _ = sqlx::query(
                        "UPDATE photos SET file_status = 'offline', last_verified_at = ? WHERE id = ? AND file_status != 'offline'",
                    )
                    .bind(now)
                    .bind(item.id)
                    .execute(pool)
                    .await;
                }
                result.missing_source += 1;
                result.still_stale += 1;
                result.failures.push(ThumbRebuildFailure {
                    photo_id: item.id,
                    file_name: current.clone(),
                    file_path: item.file_path,
                    kind: "missing_source".into(),
                    reason: "源文件缺失，路径修复后可重建".into(),
                });
            }
            FilePresence::PermissionDenied(reason) | FilePresence::Error(reason) => {
                tracing::warn!(
                    "跳过陈旧缩略图重建（源文件不可访问） photo_id={} path={} reason={reason}",
                    item.id,
                    item.file_path
                );
                result.failed += 1;
                result.still_stale += 1;
                result.failures.push(ThumbRebuildFailure {
                    photo_id: item.id,
                    file_name: current.clone(),
                    file_path: item.file_path,
                    kind: "io_error".into(),
                    reason,
                });
            }
            FilePresence::Exists => {
                let file_path = PathBuf::from(&item.file_path);
                let dir_clone = thumbs_dir.to_path_buf();
                let hash_clone = item.content_hash.clone();
                let gen_clone = generator.clone();

                let gen_res = tokio::task::spawn_blocking(move || {
                    gen_clone(&file_path, &dir_clone, &hash_clone)
                })
                .await;

                match gen_res {
                    Ok(Ok((new_thumb, new_preview))) => {
                        let now = chrono::Utc::now().timestamp();
                        let db_res = if has_status_col {
                            sqlx::query(
                                r#"UPDATE photos
                                   SET thumb_path = ?, preview_path = ?, file_status = 'ok', updated_at = ?
                                   WHERE id = ?"#,
                            )
                            .bind(&new_thumb)
                            .bind(&new_preview)
                            .bind(now)
                            .bind(item.id)
                            .execute(pool)
                            .await
                        } else {
                            sqlx::query(
                                "UPDATE photos SET thumb_path = ?, preview_path = ?, updated_at = ? WHERE id = ?",
                            )
                            .bind(&new_thumb)
                            .bind(&new_preview)
                            .bind(now)
                            .bind(item.id)
                            .execute(pool)
                            .await
                        };

                        match db_res {
                            Ok(_) => {
                                let thumbs_dir_clean = thumbs_dir.to_path_buf();
                                let hash_clean = item.content_hash.clone();
                                let old_thumb = item.thumb_path.clone();
                                let new_thumb_buf = PathBuf::from(&new_thumb);
                                let cleaned = tokio::task::spawn_blocking(move || {
                                    cleanup_old_thumb_files(
                                        &thumbs_dir_clean,
                                        &hash_clean,
                                        old_thumb.as_deref(),
                                        &new_thumb_buf,
                                    )
                                })
                                .await
                                .unwrap_or(0);
                                result.cleaned_old_files += cleaned;
                                result.rebuilt += 1;
                            }
                            Err(e) => {
                                tracing::warn!(
                                    "缩略图重建后更新数据库失败 photo_id={}: {e:#}",
                                    item.id
                                );
                                result.failed += 1;
                                result.still_stale += 1;
                                result.failures.push(ThumbRebuildFailure {
                                    photo_id: item.id,
                                    file_name: current.clone(),
                                    file_path: item.file_path,
                                    kind: "db_error".into(),
                                    reason: format!("更新缩略图记录失败：{e}"),
                                });
                            }
                        }
                    }
                    Ok(Err(e)) => {
                        let raw_err = format!("{e:#}");
                        let formatted_code = crate::heic::format_decode_error(&raw_err);
                        tracing::warn!(
                            "重建缩略图失败（将写入明确失败原因，避免后续反复重试） photo_id={} path={} code={formatted_code}: {raw_err}",
                            item.id,
                            item.file_path
                        );
                        // 源文件存在但确认解码失败：落库明确原因 decode_failed:<原因>，防止后续重建反复重试
                        let now = chrono::Utc::now().timestamp();
                        if has_decode_err_col {
                            let _ = sqlx::query(
                                "UPDATE photos SET decode_status = 'failed', decode_error = ?, updated_at = ? WHERE id = ?",
                            )
                            .bind(&formatted_code)
                            .bind(now)
                            .bind(item.id)
                            .execute(pool)
                            .await;
                        } else {
                            let _ = sqlx::query(
                                "UPDATE photos SET decode_status = 'failed', updated_at = ? WHERE id = ?",
                            )
                            .bind(now)
                            .bind(item.id)
                            .execute(pool)
                            .await;
                        }
                        result.failed += 1;
                        result.still_stale += 1;
                        result.failures.push(ThumbRebuildFailure {
                            photo_id: item.id,
                            file_name: current.clone(),
                            file_path: item.file_path,
                            kind: "decode_failed".into(),
                            reason: format!("{formatted_code}（{e}）"),
                        });
                    }
                    Err(e) => {
                        tracing::warn!(
                            "重建缩略图任务异常 photo_id={} path={}: {e}",
                            item.id,
                            item.file_path
                        );
                        result.failed += 1;
                        result.still_stale += 1;
                        result.failures.push(ThumbRebuildFailure {
                            photo_id: item.id,
                            file_name: current.clone(),
                            file_path: item.file_path,
                            kind: "io_error".into(),
                            reason: format!("任务执行异常：{e}"),
                        });
                    }
                }
            }
        }

        on_progress(ScanProgress {
            total,
            done: i + 1,
            current,
        });
    }

    // 仅在 user_settings.thumb_version 缺失或低于当前版本时写入当前版本（绝不靠改回 1 触发重建）
    let current_ver: Option<String> =
        sqlx::query_scalar("SELECT value FROM user_settings WHERE key = 'thumb_version'")
            .fetch_optional(pool)
            .await
            .unwrap_or(None);
    let need_bump_setting = current_ver
        .as_deref()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .is_none_or(|v| v < scanner::THUMB_VERSION);
    if need_bump_setting {
        let now = chrono::Utc::now().timestamp();
        let _ = sqlx::query(
            r#"INSERT INTO user_settings (key, value, updated_at) VALUES ('thumb_version', ?, ?)
               ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at"#,
        )
        .bind(scanner::THUMB_VERSION.to_string())
        .bind(now)
        .execute(pool)
        .await;
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::Arc;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "time-reel-thumbs-test-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn save_solid_jpg(path: &Path, w: u32, h: u32) {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            w,
            h,
            image::Rgb([42, 128, 210]),
        ));
        img.save(path).unwrap();
    }

    fn save_solid_png(path: &Path, w: u32, h: u32) {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            w,
            h,
            image::Rgb([240, 240, 245]),
        ));
        img.save(path).unwrap();
    }

    async fn create_test_pool(db_path: &Path) -> SqlitePool {
        let opts = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        sqlx::query(
            r#"CREATE TABLE photos (
                 id INTEGER PRIMARY KEY,
                 file_path TEXT NOT NULL UNIQUE,
                 file_name TEXT NOT NULL,
                 file_size INTEGER NOT NULL DEFAULT 100,
                 content_hash TEXT NOT NULL UNIQUE,
                 format TEXT NOT NULL DEFAULT 'png',
                 width INTEGER,
                 height INTEGER,
                 decode_status TEXT NOT NULL DEFAULT 'ok',
                 thumb_path TEXT,
                 preview_path TEXT,
                 file_status TEXT NOT NULL DEFAULT 'ok',
                 last_verified_at INTEGER,
                 created_at INTEGER NOT NULL DEFAULT 1,
                 updated_at INTEGER NOT NULL DEFAULT 1
               )"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"CREATE TABLE user_settings (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
               )"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        // 模拟真实环境：全局 thumb_version 已经是 2
        sqlx::query(
            "INSERT INTO user_settings (key, value, updated_at) VALUES ('thumb_version', '2', 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool
    }

    #[test]
    fn parse_version_handles_v1_v2_and_invalid_names() {
        assert_eq!(parse_thumb_version(Path::new("/thumbs/abc123_t.jpg")), Some(1));
        assert_eq!(
            parse_thumb_version(Path::new(r"C:\Users\nan\thumbs\abc123_t.JPG")),
            Some(1)
        );
        assert_eq!(parse_thumb_version(Path::new("/thumbs/abc123_t2.jpg")), Some(2));
        assert_eq!(parse_thumb_version(Path::new("/thumbs/abc123_t12.jpg")), Some(12));
        assert_eq!(parse_thumb_version(Path::new("/thumbs/abc123_p2.jpg")), None);
        assert_eq!(parse_thumb_version(Path::new("/thumbs/_t.jpg")), None);
        assert_eq!(parse_thumb_version(Path::new("/thumbs/abc123_t0.jpg")), None);
        assert_eq!(parse_thumb_version(Path::new("/thumbs/abc123_t2.png")), None);
    }

    /// 验收单测 ① ② ⑤：
    /// ① 存在 `_t.jpg`（长边 256）→ 判定 stale；
    /// ② 长边不足（`_t2.jpg` 但实际仅 118×256）→ 判定 stale；
    /// ⑤ 正常 `_t2.jpg`（295×640 竖图 / 640×480 横图 / 原图本小于 640）→ 不算 stale。
    #[test]
    fn staleness_detection_covers_v1_undersized_and_valid_v2() {
        let base = temp_dir("classify");
        let thumbs = base.join("thumbs");
        fs::create_dir_all(&thumbs).unwrap();

        // ① 历史 v1 `_t.jpg`（118×256 竖截图）-> stale
        let v1_path = thumbs.join("hash1_t.jpg");
        save_solid_jpg(&v1_path, 118, 256);
        assert_eq!(
            classify_thumb_staleness(Some(v1_path.to_str().unwrap()), Some(1320), Some(2868)),
            Some(StaleReason::OutdatedVersion {
                actual_version: Some(1)
            })
        );

        // ② 文件名是 `_t2.jpg`，但实际像素长边只有 256（< 640）-> stale (Undersized)
        let undersized_path = thumbs.join("hash2_t2.jpg");
        save_solid_jpg(&undersized_path, 118, 256);
        assert_eq!(
            classify_thumb_staleness(
                Some(undersized_path.to_str().unwrap()),
                Some(1320),
                Some(2868)
            ),
            Some(StaleReason::Undersized {
                actual_long_edge: 256,
                expected_long_edge: 640
            })
        );

        // ⑤a 正常竖图 `_t2.jpg`（295×640，长边 640）-> 不算 stale
        let valid_portrait = thumbs.join("hash3_t2.jpg");
        save_solid_jpg(&valid_portrait, 295, 640);
        assert_eq!(
            classify_thumb_staleness(
                Some(valid_portrait.to_str().unwrap()),
                Some(1320),
                Some(2868)
            ),
            None
        );

        // ⑤b 正常横图 `_t2.jpg`（640×480，长边 640）-> 不算 stale
        let valid_landscape = thumbs.join("hash4_t2.jpg");
        save_solid_jpg(&valid_landscape, 640, 480);
        assert_eq!(
            classify_thumb_staleness(
                Some(valid_landscape.to_str().unwrap()),
                Some(4000),
                Some(3000)
            ),
            None
        );

        // ⑤c 原图本身小于 640（300×200），缩略图保持 300×200 不放大 -> 不算 stale
        let small_valid = thumbs.join("hash5_t2.jpg");
        save_solid_jpg(&small_valid, 300, 200);
        assert_eq!(
            classify_thumb_staleness(
                Some(small_valid.to_str().unwrap()),
                Some(300),
                Some(200)
            ),
            None
        );

        let _ = fs::remove_dir_all(&base);
    }

    /// 验收单测 ③ ④ ⑤ + 全局 thumb_version 已为 2 仍重建 stale 项：
    /// - 全局 `thumb_version = 2` 时，重建命令依然覆盖 stale 项；
    /// - 源文件缺失的 stale 项记入 `missing_source` / `still_stale`，解码器调用次数为 0（不重试），旧 `_t.jpg` 保留；
    /// - 源文件存在的 v1 `_t.jpg`（118×256）与长边不足 `_t2.jpg` 重建成功升至长边 640（如 295×640），旧 `_t.jpg` 被删除，用户原图不动；
    /// - 正常 `_t2.jpg`（640）不被判定 stale、不被重复重建。
    #[tokio::test]
    async fn rebuild_handles_stale_even_when_version_is_current_skips_missing_and_cleans_old() {
        let base = temp_dir("rebuild-e2e");
        let photos_dir = base.join("photos");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&photos_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let pool = create_test_pool(&base.join("test.db")).await;

        // 1. 手机截图原图 1320×2868（这里用同比例 660×1434 加速解码，长边 > 640 -> 缩略图 295×640）
        let shot_src = photos_dir.join("IMG_1943.PNG");
        save_solid_png(&shot_src, 660, 1434);
        let shot_old_thumb = thumbs_dir.join("hash_shot_t.jpg");
        save_solid_jpg(&shot_old_thumb, 118, 256);

        // 2. 长边不足的 `_t2.jpg`（原图 800×600，缓存错误为 320×240）
        let under_src = photos_dir.join("IMG_under.png");
        save_solid_png(&under_src, 800, 600);
        let under_thumb = thumbs_dir.join("hash_under_t2.jpg");
        save_solid_jpg(&under_thumb, 320, 240);

        // 3. 源文件缺失的 v1 `_t.jpg`
        let missing_src = photos_dir.join("IMG_moved_missing.png");
        let missing_old_thumb = thumbs_dir.join("hash_missing_t.jpg");
        save_solid_jpg(&missing_old_thumb, 118, 256);

        // 4. 已经达标的 `_t2.jpg`（640×480）
        let ok_src = photos_dir.join("IMG_ok.png");
        save_solid_png(&ok_src, 1200, 900);
        let ok_thumb = thumbs_dir.join("hash_ok_t2.jpg");
        save_solid_jpg(&ok_thumb, 640, 480);

        for (id, path, name, hash, w, h, thumb) in [
            (
                1i64,
                &shot_src,
                "IMG_1943.PNG",
                "hash_shot",
                660i64,
                1434i64,
                &shot_old_thumb,
            ),
            (
                2,
                &under_src,
                "IMG_under.png",
                "hash_under",
                800,
                600,
                &under_thumb,
            ),
            (
                3,
                &missing_src,
                "IMG_moved_missing.png",
                "hash_missing",
                1320,
                2868,
                &missing_old_thumb,
            ),
            (
                4,
                &ok_src,
                "IMG_ok.png",
                "hash_ok",
                1200,
                900,
                &ok_thumb,
            ),
        ] {
            sqlx::query(
                r#"INSERT INTO photos (id, file_path, file_name, content_hash, width, height, decode_status, thumb_path)
                   VALUES (?, ?, ?, ?, ?, ?, 'ok', ?)"#,
            )
            .bind(id)
            .bind(path.to_string_lossy().into_owned())
            .bind(name)
            .bind(hash)
            .bind(w)
            .bind(h)
            .bind(thumb.to_string_lossy().into_owned())
            .execute(&pool)
            .await
            .unwrap();
        }

        // 初次检测：总检查 4 张，陈旧 3 张（可重建 2 张，源文件缺失 1 张），达标 1 张
        let before = inspect_stale_thumbnails(&pool).await.unwrap();
        assert_eq!(before.summary.total_checked, 4);
        assert_eq!(before.summary.stale_count, 3);
        assert_eq!(before.summary.rebuildable_count, 2);
        assert_eq!(before.summary.missing_source_count, 1);
        assert_eq!(before.summary.outdated_version_count, 2);
        assert_eq!(before.summary.undersized_count, 1);

        // 统计生成器被调用次数（确认缺失源文件和达标照片 0 次解码）
        let gen_calls = Arc::new(AtomicUsize::new(0));
        let gen_calls_c = gen_calls.clone();
        let report = rebuild_stale_thumbnails_with_generator(
            &pool,
            &thumbs_dir,
            |_| {},
            move |fp, dir, hash| {
                assert_ne!(hash, "hash_missing", "源文件缺失的照片绝不应调用解码器");
                assert_ne!(hash, "hash_ok", "已达标的照片不应重复重建");
                gen_calls_c.fetch_add(1, Ordering::SeqCst);
                scanner::regenerate_thumbs(fp, dir, hash)
            },
        )
        .await
        .unwrap();

        assert_eq!(gen_calls.load(Ordering::SeqCst), 2);
        assert_eq!(report.rebuilt, 2);
        assert_eq!(report.failed, 0);
        assert_eq!(report.still_stale, 1);
        assert_eq!(report.missing_source, 1);
        assert_eq!(report.cleaned_old_files, 1);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].kind, "missing_source");
        assert_eq!(report.failures[0].photo_id, 3);

        // ④ 校验旧 `_t.jpg` 已被删除，新 `_t2.jpg` 为 295×640，用户原图完好
        assert!(!shot_old_thumb.exists(), "重建成功后旧 _t.jpg 应被删除");
        assert!(shot_src.exists(), "绝不能删除用户原图");
        let new_shot_thumb = thumbs_dir.join("hash_shot_t2.jpg");
        assert!(new_shot_thumb.exists());
        assert_eq!(image::image_dimensions(&new_shot_thumb).unwrap(), (295, 640));

        // 长边不足的 `_t2.jpg` 已被覆写升级到 640×480
        assert_eq!(image::image_dimensions(&under_thumb).unwrap(), (640, 480));

        // 缺失源文件的旧缩略图应被保留（避免黑屏），且 file_status 同步标为 offline
        assert!(missing_old_thumb.exists());
        let missing_status: String =
            sqlx::query_scalar("SELECT file_status FROM photos WHERE id = 3")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(missing_status, "offline");

        // ③ 再次执行重建：剩余 1 张源文件缺失照片不会触发任何解码尝试（0 次调用）
        let second_calls = Arc::new(AtomicUsize::new(0));
        let second_calls_c = second_calls.clone();
        let report2 = rebuild_stale_thumbnails_with_generator(
            &pool,
            &thumbs_dir,
            |_| {},
            move |fp, dir, hash| {
                second_calls_c.fetch_add(1, Ordering::SeqCst);
                scanner::regenerate_thumbs(fp, dir, hash)
            },
        )
        .await
        .unwrap();
        assert_eq!(second_calls.load(Ordering::SeqCst), 0);
        assert_eq!(report2.rebuilt, 0);
        assert_eq!(report2.missing_source, 1);
        assert_eq!(report2.still_stale, 1);

        // 模拟路径修复后（把缺失照片放到新位置并更新 DB file_path），再次重建即可清零陈旧数
        let relocated_src = photos_dir.join("subdir").join("IMG_moved_missing.png");
        save_solid_png(&relocated_src, 660, 1434);
        sqlx::query("UPDATE photos SET file_path = ?, file_status = 'ok' WHERE id = 3")
            .bind(relocated_src.to_string_lossy().into_owned())
            .execute(&pool)
            .await
            .unwrap();

        let report3 = rebuild_stale_thumbnails(&pool, &thumbs_dir, |_| {})
            .await
            .unwrap();
        assert_eq!(report3.rebuilt, 1);
        assert_eq!(report3.missing_source, 0);
        assert_eq!(report3.still_stale, 0);
        assert_eq!(report3.cleaned_old_files, 1);
        assert!(!missing_old_thumb.exists());
        assert_eq!(
            image::image_dimensions(thumbs_dir.join("hash_missing_t2.jpg")).unwrap(),
            (295, 640)
        );

        // 最终复查：陈旧数为 0
        let after = inspect_stale_thumbnails(&pool).await.unwrap();
        assert_eq!(after.summary.stale_count, 0);
        assert_eq!(after.summary.missing_source_count, 0);

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cleanup_never_deletes_files_outside_thumbs_dir_or_non_thumb_files() {
        let base = temp_dir("cleanup-safety");
        let thumbs_dir = base.join("thumbs");
        let user_dir = base.join("user_photos");
        fs::create_dir_all(&thumbs_dir).unwrap();
        fs::create_dir_all(&user_dir).unwrap();

        let old_v1 = thumbs_dir.join("abc_t.jpg");
        let new_v2 = thumbs_dir.join("abc_t2.jpg");
        let preview_v1 = thumbs_dir.join("abc_p.jpg");
        let other_v1 = thumbs_dir.join("other_t.jpg");
        let user_photo_with_tricky_name = user_dir.join("abc_t.jpg");

        save_solid_jpg(&old_v1, 100, 100);
        save_solid_jpg(&new_v2, 640, 480);
        save_solid_jpg(&preview_v1, 1000, 800);
        save_solid_jpg(&other_v1, 100, 100);
        save_solid_jpg(&user_photo_with_tricky_name, 1000, 800);

        let removed = cleanup_old_thumb_files(
            &thumbs_dir,
            "abc",
            Some(user_photo_with_tricky_name.to_str().unwrap()),
            &new_v2,
        );
        assert_eq!(removed, 1);
        assert!(!old_v1.exists(), "本照片旧 _t.jpg 应被清理");
        assert!(new_v2.exists(), "新 _t2.jpg 绝不能被删");
        assert!(preview_v1.exists(), "只允许清理 _t*.jpg，不应删 _p.jpg");
        assert!(other_v1.exists(), "其他照片的缓存绝不能被删");
        assert!(
            user_photo_with_tricky_name.exists(),
            "thumbs_dir 外部文件即使同名也绝不能被删"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn confirmed_decode_failure_writes_reason_and_stops_retrying() {
        let base = temp_dir("decode-fail-no-retry");
        let photos_dir = base.join("photos");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&photos_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let pool = create_test_pool(&base.join("test.db")).await;
        sqlx::query("ALTER TABLE photos ADD COLUMN decode_error TEXT")
            .execute(&pool)
            .await
            .unwrap();

        let bad_src = photos_dir.join("corrupt.heic");
        fs::write(&bad_src, b"not a valid image").unwrap();
        sqlx::query(
            r#"INSERT INTO photos (id, file_path, file_name, content_hash, format, decode_status, thumb_path, file_status)
               VALUES (1, ?, 'corrupt.heic', 'hash_corrupt', 'heic', 'ok', NULL, 'ok')"#,
        )
        .bind(bad_src.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let r1 = rebuild_stale_thumbnails_with_generator(
            &pool,
            &thumbs_dir,
            |_| {},
            move |_, _, _| {
                calls_c.fetch_add(1, Ordering::SeqCst);
                anyhow::bail!("CreateDecoderFromFilename: 0x88982F50")
            },
        )
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(r1.failed, 1);
        assert_eq!(r1.failures.len(), 1);
        assert!(r1.failures[0]
            .reason
            .starts_with("decode_failed:corrupt_or_unsupported_container"));

        let (dec_status, dec_err): (String, Option<String>) =
            sqlx::query_as("SELECT decode_status, decode_error FROM photos WHERE id = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(dec_status, "failed");
        assert_eq!(
            dec_err.as_deref(),
            Some("decode_failed:corrupt_or_unsupported_container")
        );

        // 第二次重建：不再反复重试该已确认解码失败的照片（0 次解码调用）
        let calls2 = Arc::new(AtomicUsize::new(0));
        let calls2_c = calls2.clone();
        let r2 = rebuild_stale_thumbnails_with_generator(
            &pool,
            &thumbs_dir,
            |_| {},
            move |_, _, _| {
                calls2_c.fetch_add(1, Ordering::SeqCst);
                anyhow::bail!("should not be called")
            },
        )
        .await
        .unwrap();
        assert_eq!(calls2.load(Ordering::SeqCst), 0);
        assert_eq!(r2.failed, 0);
        assert_eq!(r2.still_stale, 0);

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }
}
