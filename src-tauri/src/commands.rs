//! Tauri IPC 命令入口：参数校验 + 编排，业务逻辑在 db/scanner

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::db;
use crate::face;
use crate::face_db;
use crate::face_scan::{self, FaceScanCoordinator, ScanDirs};
use crate::heic;
use crate::models::{
    AutoTagCompleteEvent, AutoTagReport, AutoTagStartEvent, BatchFavoriteResult,
    BatchTransferResult, BatchTrashResult, ClipboardCopyResult, ConflictPolicy, FaceScanProgress,
    FaceScanReport, FaceScanStatus, LibraryAvailabilityReport, LibraryFolder, LibraryHealthSummary,
    LibraryStats, OfflinePhotoExportReport, OrganizePreview, OrganizeProgress, OrganizeRequest,
    PersonSummary, PhotoDetail, PhotoOpFailure, PhotoSummary, PlacesOverview, PurgeOfflinePreview,
    PurgeOfflineResult, RelocateApplyReport,
    RelocateMissingSample, RelocatePreview, ResolveAmbiguousResult, ScanProgress, ScanResult,
    TagWithCount, ThumbRebuildResult, ThumbStaleSummary, TransferPreflight, TransferredPhoto,
};
use crate::ops;
use crate::organize::{self, ExecuteOptions, OrganizeExportCoordinator};
use crate::paths::{self, AppPaths, ConvertToPortableReport, DataStorageInfo};
use crate::relocate;
use crate::scanner;
use crate::thumbs;
use crate::search::{
    self, ParsedSearchQuery, PersonAlias, SearchEngine, SearchRequest, SearchResponse,
    SearchSuggestions, SemanticIndexCoordinator, SemanticIndexProgress, SemanticIndexReport,
    SemanticIndexStatus, SemanticProgressFn, SemanticSettingsPatch,
};
use crate::AppState;

pub struct ScanLock(pub Arc<AtomicBool>);

/// 扫描/重建结束（无论成败）自动释放锁
pub(crate) struct ScanGuard(Arc<AtomicBool>);
impl ScanGuard {
    pub(crate) fn new(lock: Arc<AtomicBool>) -> Self {
        Self(lock)
    }
}
impl Drop for ScanGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// 后台自动分类协调器：独立于 `ScanLock`，互斥防重入并合并并发导入触发的补跑请求
pub struct AutoTagCoordinator {
    running: AtomicBool,
    rerun_requested: AtomicBool,
}

impl AutoTagCoordinator {
    pub fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            rerun_requested: AtomicBool::new(false),
        }
    }
}

struct AutoTagGuard(Arc<AutoTagCoordinator>);
impl Drop for AutoTagGuard {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::SeqCst);
    }
}

/// 在后台异步执行增量自动分类（不持有 `ScanLock`、不阻塞 UI；失败只记日志，绝不影响导入）
pub(crate) fn spawn_background_auto_tag(
    app: AppHandle,
    pool: SqlitePool,
    coord: Arc<AutoTagCoordinator>,
    trigger: &'static str,
) {
    if coord
        .running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // 已有自动分类在进行中，标记一次合并补跑，确保新导入照片不会被遗漏
        coord.rerun_requested.store(true, Ordering::SeqCst);
        tracing::info!("后台自动分类进行中，已登记合并补跑 trigger={trigger}");
        return;
    }

    tauri::async_runtime::spawn(async move {
        let guard = AutoTagGuard(coord.clone());
        let _ = app.emit(
            "autotag://start",
            AutoTagStartEvent {
                trigger: trigger.to_string(),
            },
        );

        let mut merged_report: Option<AutoTagReport> = None;
        let mut last_error: Option<String> = None;

        loop {
            coord.rerun_requested.store(false, Ordering::SeqCst);
            match db::auto_tag_library(&pool, false).await {
                Ok(rep) => {
                    merged_report = Some(match merged_report {
                        Some(mut prev) => {
                            prev.scanned = rep.scanned;
                            prev.tagged += rep.tagged;
                            prev.tags_created += rep.tags_created;
                            prev.elapsed_ms += rep.elapsed_ms;
                            prev
                        }
                        None => rep,
                    });
                }
                Err(e) => {
                    tracing::warn!("后台自动分类失败（不影响导入） trigger={trigger}: {e:#}");
                    last_error = Some(e.to_string());
                    break;
                }
            }

            if !coord.rerun_requested.swap(false, Ordering::SeqCst) {
                break;
            }
            tracing::info!("检测到新导入合并请求，继续补跑一轮增量自动分类");
        }

        // 先释放运行锁，再刷新搜索 FTS 索引并向前端广播完成事件
        drop(guard);
        if merged_report.is_some() {
            if let Err(e) = search::sync_photos_fts(&pool, None).await {
                tracing::warn!("后台自动分类后刷新 FTS 索引失败（不影响导入）: {e:#}");
            }
            maybe_spawn_incremental_semantic_index(app.clone(), pool.clone());
        }
        let _ = app.emit(
            "autotag://complete",
            AutoTagCompleteEvent {
                trigger: trigger.to_string(),
                report: merged_report,
                error: last_error,
            },
        );
    });
}

#[derive(Debug, Clone, Serialize)]
struct ThumbProgress {
    total: usize,
    done: usize,
    current: String,
}

/// 在后台异步执行一次缩略图陈旧检测并向前端推送 `thumbs://stale-detected`（非阻塞、不弹原生窗）
pub(crate) fn spawn_stale_thumb_check(app: AppHandle, pool: SqlitePool) {
    tauri::async_runtime::spawn(async move {
        match thumbs::inspect_stale_thumbnails(&pool).await {
            Ok(inspection) => {
                if inspection.summary.stale_count > 0 {
                    tracing::info!(
                        "检测到陈旧缩略图: stale={}, rebuildable={}, missing_source={}",
                        inspection.summary.stale_count,
                        inspection.summary.rebuildable_count,
                        inspection.summary.missing_source_count
                    );
                }
                let _ = app.emit("thumbs://stale-detected", inspection.summary);
            }
            Err(e) => {
                tracing::warn!("检测陈旧缩略图失败（不影响正常使用）: {e:#}");
            }
        }
    });
}

/// 判断库中记录的 `thumb_version` 是否已达到当前 `THUMB_VERSION`
pub(crate) fn is_thumb_version_current(setting: Option<&str>) -> bool {
    setting
        .and_then(|v| v.trim().parse::<u32>().ok())
        .is_some_and(|v| v >= scanner::THUMB_VERSION)
}

#[tauri::command]
pub async fn scan_library(
    path: String,
    app: AppHandle,
    state: State<'_, AppState>,
    lock: State<'_, ScanLock>,
    auto_tag_coord: State<'_, Arc<AutoTagCoordinator>>,
) -> Result<(), String> {
    start_single_folder_scan(path, app, state, lock, auto_tag_coord).await
}

/// 增量导入单个文件夹（追加到已有库，不覆盖历史照片）
#[tauri::command]
pub async fn import_folder(
    path: String,
    app: AppHandle,
    state: State<'_, AppState>,
    lock: State<'_, ScanLock>,
    auto_tag_coord: State<'_, Arc<AutoTagCoordinator>>,
) -> Result<(), String> {
    start_single_folder_scan(path, app, state, lock, auto_tag_coord).await
}

async fn start_single_folder_scan(
    path: String,
    app: AppHandle,
    state: State<'_, AppState>,
    lock: State<'_, ScanLock>,
    auto_tag_coord: State<'_, Arc<AutoTagCoordinator>>,
) -> Result<(), String> {
    let normalized = scanner::normalize_folder_path(&path);
    if normalized.is_empty() {
        return Err("请选择或输入有效的文件夹路径".into());
    }
    let root = PathBuf::from(&normalized);
    scanner::validate_folder_readable(&root)?;

    if lock.0.swap(true, Ordering::SeqCst) {
        return Err("已有导入或扫描任务进行中，请稍候".into());
    }

    let pool = state.pool.clone();
    let thumbs_dir = app.state::<Arc<AppPaths>>().thumbs_dir();
    let lock2 = lock.0.clone();
    let coord = auto_tag_coord.inner().clone();

    tauri::async_runtime::spawn(async move {
        let guard = ScanGuard(lock2);

        let (existing_by_hash, existing_paths) =
            match db::list_existing_hash_path_map(&pool).await {
                Ok(v) => v,
                Err(e) => {
                    let _ = app.emit(
                        "scan://complete",
                        err_result(Some(normalized), format!("读取照片库索引失败：{e}")),
                    );
                    return;
                }
            };
        let was_registered = db::has_library_folder(&pool, &normalized)
            .await
            .unwrap_or(false);

        let app2 = app.clone();
        let root_clone = root.clone();
        let outcome = tauri::async_runtime::spawn_blocking(move || {
            scanner::scan_dir_with_index(
                &root_clone,
                &thumbs_dir,
                &existing_by_hash,
                &existing_paths,
                move |p: ScanProgress| {
                    let _ = app2.emit("scan://progress", p);
                },
            )
        })
        .await;

        let mut outcome = match outcome {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => {
                let _ = app.emit("scan://complete", err_result(Some(normalized), e.to_string()));
                return;
            }
            Err(e) => {
                let _ = app.emit(
                    "scan://complete",
                    err_result(Some(normalized), format!("扫描任务异常中断：{e}")),
                );
                return;
            }
        };

        let mut inserted_count = 0usize;
        if !outcome.photos.is_empty() {
            match db::insert_photos(&pool, &outcome.photos).await {
                Ok(inserted) => {
                    inserted_count = inserted;
                    let attempted = outcome.photos.len();
                    if inserted < attempted {
                        let ignored = attempted - inserted;
                        outcome.result.skipped_duplicate += ignored;
                        outcome.result.imported = outcome.result.imported.saturating_sub(ignored);
                    }
                }
                Err(e) => {
                    let _ = app.emit(
                        "scan://complete",
                        err_result(Some(normalized), format!("写入照片库失败：{e}")),
                    );
                    return;
                }
            }
        }

        let r = &mut outcome.result;
        r.folder_path = Some(normalized.clone());
        let total_recognized =
            r.imported + r.skipped_duplicate + r.suspected_moved + r.unsupported + r.failed;

        if total_recognized > 0 || was_registered {
            if let Err(e) =
                db::upsert_library_folder(&pool, &normalized, outcome.video_skipped as i64).await
            {
                tracing::warn!("记录库目录失败 {normalized}: {e:#}");
            }
        }

        if total_recognized == 0 && outcome.unreadable_entries > 0 {
            r.error = Some(format!(
                "无法读取该文件夹中的内容（共 {} 处无权限或读取失败）",
                outcome.unreadable_entries
            ));
        } else if total_recognized == 0 && outcome.video_skipped > 0 {
            r.notice = Some(format!(
                "该文件夹中未找到可导入的照片（已跳过 {} 个视频，当前暂不支持视频）",
                outcome.video_skipped
            ));
        } else if total_recognized == 0 {
            r.notice = Some(
                "该文件夹为空或未找到支持的图片文件（支持 JPG、PNG、WebP、TIFF、HEIC）".into(),
            );
        } else if r.suspected_moved > 0 {
            r.notice = Some(format!(
                "发现 {} 张疑似已移动的照片（原路径已失效），请前往「设置 → 照片库健康检查」预览并修复路径",
                r.suspected_moved
            ));
        } else if outcome.unreadable_entries > 0 {
            r.notice = Some(format!(
                "部分内容无权限读取，已跳过 {} 个条目",
                outcome.unreadable_entries
            ));
        } else if outcome.heic_codec_unavailable && r.unsupported > 0 {
            r.notice = Some(format!(
                "有 {} 张 HEIC 照片因系统缺少 HEIF/HEVC 图像扩展暂无法解码（安装扩展后重启可自动恢复）",
                r.unsupported
            ));
        } else if r.imported == 0
            && r.skipped_duplicate > 0
            && r.unsupported == 0
            && r.failed == 0
        {
            r.notice = Some(format!(
                "未发现新照片，已跳过 {} 张重复照片",
                r.skipped_duplicate
            ));
        }

        for f in &outcome.failed_files {
            tracing::warn!("解码失败，已跳过: {f}");
        }
        let has_error = outcome.result.error.is_some();
        // 先释放 ScanLock 并通知前端导入完成，使界面立即可用；再在后台异步执行陈旧缩略图检测与自动分类
        drop(guard);
        let _ = app.emit("scan://complete", outcome.result);
        spawn_stale_thumb_check(app.clone(), pool.clone());

        if !has_error
            && (inserted_count > 0 || db::needs_initial_auto_tag(&pool).await.unwrap_or(false))
        {
            spawn_background_auto_tag(app, pool, coord, "import");
        }
    });

    Ok(())
}

/// 重新扫描所有已导入的库文件夹（不覆盖已有照片，仅增量发现新照片）
#[tauri::command]
pub async fn rescan_all_folders(
    app: AppHandle,
    state: State<'_, AppState>,
    lock: State<'_, ScanLock>,
    auto_tag_coord: State<'_, Arc<AutoTagCoordinator>>,
) -> Result<(), String> {
    let mut folders: Vec<String> = db::list_library_folders(&state.pool)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|f| f.path)
        .collect();

    if folders.is_empty() {
        if let Some(legacy) = db::get_setting(&state.pool, "library_path")
            .await
            .map_err(|e| e.to_string())?
        {
            let norm = scanner::normalize_folder_path(&legacy);
            if !norm.is_empty() {
                folders.push(norm);
            }
        }
    }

    if folders.is_empty() {
        return Err("尚未导入任何文件夹，请先点击「导入文件夹」".into());
    }

    if lock.0.swap(true, Ordering::SeqCst) {
        return Err("已有导入或扫描任务进行中，请稍候".into());
    }

    let pool = state.pool.clone();
    let thumbs_root = app.state::<Arc<AppPaths>>().thumbs_dir();
    let lock2 = lock.0.clone();
    let coord = auto_tag_coord.inner().clone();

    tauri::async_runtime::spawn(async move {
        let guard = ScanGuard(lock2);
        let started = std::time::Instant::now();

        let (mut existing_by_hash, mut existing_paths) =
            match db::list_existing_hash_path_map(&pool).await {
                Ok(v) => v,
                Err(e) => {
                    let _ = app.emit(
                        "scan://complete",
                        err_result(None, format!("读取照片库索引失败：{e}")),
                    );
                    return;
                }
            };

        let mut agg = ScanResult {
            imported: 0,
            skipped_duplicate: 0,
            unsupported: 0,
            failed: 0,
            elapsed_ms: 0,
            video_skipped: 0,
            suspected_moved: 0,
            total_files: 0,
            folder_path: None,
            error: None,
            notice: None,
        };
        let mut seen_moved_hashes: HashSet<String> = HashSet::new();
        let mut inaccessible: Vec<String> = Vec::new();
        let mut total_unreadable_entries = 0usize;
        let mut any_heic_codec_unavailable = false;
        let mut total_inserted = 0usize;
        let folder_total = folders.len();

        for (idx, folder) in folders.into_iter().enumerate() {
            let root = PathBuf::from(&folder);
            if let Err(err_msg) = scanner::validate_folder_readable(&root) {
                tracing::warn!("重扫跳过不可读目录 {folder}: {err_msg}");
                inaccessible.push(err_msg);
                continue;
            }

            let app2 = app.clone();
            let thumbs_dir = thumbs_root.clone();
            let index_snapshot = existing_by_hash.clone();
            let paths_snapshot = existing_paths.clone();
            let prefix = if folder_total > 1 {
                format!("[{}/{}] ", idx + 1, folder_total)
            } else {
                String::new()
            };

            let outcome = tauri::async_runtime::spawn_blocking(move || {
                scanner::scan_dir_with_index(
                    &root,
                    &thumbs_dir,
                    &index_snapshot,
                    &paths_snapshot,
                    move |mut p: ScanProgress| {
                        if !prefix.is_empty() {
                            p.current = format!("{prefix}{}", p.current);
                        }
                        let _ = app2.emit("scan://progress", p);
                    },
                )
            })
            .await;

            let mut outcome = match outcome {
                Ok(Ok(o)) => o,
                Ok(Err(e)) => {
                    inaccessible.push(e.to_string());
                    continue;
                }
                Err(e) => {
                    inaccessible.push(format!("扫描 {folder} 异常：{e}"));
                    continue;
                }
            };

            if !outcome.photos.is_empty() {
                match db::insert_photos(&pool, &outcome.photos).await {
                    Ok(inserted) => {
                        total_inserted += inserted;
                        let attempted = outcome.photos.len();
                        if inserted < attempted {
                            let ignored = attempted - inserted;
                            outcome.result.skipped_duplicate += ignored;
                            outcome.result.imported =
                                outcome.result.imported.saturating_sub(ignored);
                        }
                        for p in &outcome.photos {
                            existing_by_hash.insert(p.content_hash.clone(), p.file_path.clone());
                            existing_paths.insert(p.file_path.clone());
                        }
                    }
                    Err(e) => {
                        let _ = app.emit(
                            "scan://complete",
                            err_result(Some(folder), format!("写入照片库失败：{e}")),
                        );
                        return;
                    }
                }
            }

            if let Err(e) =
                db::upsert_library_folder(&pool, &folder, outcome.video_skipped as i64).await
            {
                tracing::warn!("更新库目录时间戳失败 {folder}: {e:#}");
            }

            for mv in &outcome.suspected_moves {
                if seen_moved_hashes.insert(mv.content_hash.clone()) {
                    agg.suspected_moved += 1;
                }
            }

            agg.imported += outcome.result.imported;
            agg.skipped_duplicate += outcome.result.skipped_duplicate;
            agg.unsupported += outcome.result.unsupported;
            agg.failed += outcome.result.failed;
            agg.video_skipped += outcome.video_skipped;
            agg.total_files += outcome.result.total_files;
            total_unreadable_entries += outcome.unreadable_entries;
            any_heic_codec_unavailable |= outcome.heic_codec_unavailable;
            for f in &outcome.failed_files {
                tracing::warn!("解码失败，已跳过: {f}");
            }
        }

        agg.elapsed_ms = started.elapsed().as_millis();
        if inaccessible.len() == folder_total {
            agg.error = Some(inaccessible.join("；"));
        } else if !inaccessible.is_empty() {
            agg.notice = Some(format!(
                "有 {} 个历史文件夹不可访问：{}",
                inaccessible.len(),
                inaccessible[0]
            ));
        } else if agg.suspected_moved > 0 {
            agg.notice = Some(format!(
                "发现 {} 张疑似已移动的照片（原路径已失效），请前往「设置 → 照片库健康检查」预览并修复路径",
                agg.suspected_moved
            ));
        } else if total_unreadable_entries > 0 {
            agg.notice = Some(format!(
                "部分子目录无权限读取，已跳过 {total_unreadable_entries} 个条目"
            ));
        } else if any_heic_codec_unavailable && agg.unsupported > 0 {
            agg.notice = Some(format!(
                "有 {} 张 HEIC 照片因系统缺少 HEIF/HEVC 图像扩展暂无法解码（安装扩展后重启可自动恢复）",
                agg.unsupported
            ));
        } else if agg.imported == 0
            && agg.skipped_duplicate > 0
            && agg.unsupported == 0
            && agg.failed == 0
        {
            agg.notice = Some(format!(
                "已是最新，未发现新照片（共跳过 {} 张已有照片）",
                agg.skipped_duplicate
            ));
        } else if agg.imported == 0
            && agg.skipped_duplicate == 0
            && agg.unsupported == 0
            && agg.failed == 0
        {
            agg.notice = Some("已扫描全部目录，未发现可导入的照片".into());
        }

        let has_error = agg.error.is_some();
        drop(guard);
        let _ = app.emit("scan://complete", agg);
        spawn_stale_thumb_check(app.clone(), pool.clone());

        if !has_error
            && (total_inserted > 0 || db::needs_initial_auto_tag(&pool).await.unwrap_or(false))
        {
            spawn_background_auto_tag(app, pool, coord, "rescan");
        }
    });

    Ok(())
}

#[tauri::command]
pub async fn list_library_folders(
    state: State<'_, AppState>,
) -> Result<Vec<LibraryFolder>, String> {
    db::list_library_folders(&state.pool)
        .await
        .map_err(|e| e.to_string())
}

fn err_result(folder_path: Option<String>, msg: String) -> ScanResult {
    ScanResult {
        imported: 0,
        skipped_duplicate: 0,
        unsupported: 0,
        failed: 1,
        elapsed_ms: 0,
        video_skipped: 0,
        suspected_moved: 0,
        total_files: 0,
        folder_path,
        error: Some(msg),
        notice: None,
    }
}

/// 检测全库缩略图陈旧情况（不依赖全局 thumb_version，按版本后缀 + 实际像素长边双重判定）
#[tauri::command]
pub async fn inspect_stale_thumbnails(
    state: State<'_, AppState>,
) -> Result<ThumbStaleSummary, String> {
    thumbs::inspect_stale_thumbnails(&state.pool)
        .await
        .map(|ins| ins.summary)
        .map_err(|e| format!("检测缩略图状态失败：{e}"))
}

/// 按陈旧判定批量重建缩略图/预览图（即使全局 `thumb_version` 已达标也会处理 stale 项），
/// 返回结构化 `{ rebuilt, failed, still_stale, missing_source, ... }`。
pub async fn run_thumb_rebuild(
    app: AppHandle,
    pool: SqlitePool,
) -> Result<ThumbRebuildResult, String> {
    let thumbs_dir = app.state::<Arc<AppPaths>>().thumbs_dir();
    let app_for_progress = app.clone();

    let result = thumbs::rebuild_stale_thumbnails(&pool, &thumbs_dir, move |p: ScanProgress| {
        let _ = app_for_progress.emit("thumbs://progress", p);
    })
    .await
    .map_err(|e| format!("重建缩略图失败：{e}"))?;

    let _ = app.emit("thumbs://complete", result.clone());
    if let Ok(after) = thumbs::inspect_stale_thumbnails(&pool).await {
        let _ = app.emit("thumbs://stale-detected", after.summary);
    }

    tracing::info!(
        "缩略图重建完成: rebuilt={}, failed={}, still_stale={}, missing_source={}, cleaned_old_files={}, version={}",
        result.rebuilt,
        result.failed,
        result.still_stale,
        result.missing_source,
        result.cleaned_old_files,
        scanner::THUMB_VERSION
    );

    Ok(result)
}

/// 批量自动恢复库中在线的待恢复 HEIC/HEIF 照片（含 `unsupported` 与历史未写明原因的 `failed`）：
/// 补全宽高、EXIF 拍摄时间/参数及缩略图/预览图，并将 `decode_status` 更新为 `ok`、`decode_error` 清空。
/// - 源文件不存在时返回 `MissingSource`，仅将 `file_status` 标为 `offline` 并保留原 `decode_status`，绝不误标 `failed`；
/// - 确认解码失败时写入明确的 `decode_failed:<原因>`，后续重建与启动不再反复重试；
/// - 若当前系统缺少 HEIF/HEVC 扩展则优雅跳过，不修改原状态，不崩溃。
pub async fn run_heic_recovery(
    app: AppHandle,
    pool: SqlitePool,
) -> Result<ThumbRebuildResult, String> {
    let jobs = db::list_recoverable_heic_jobs(&pool)
        .await
        .map_err(|e| e.to_string())?;
    if jobs.is_empty() {
        return Ok(ThumbRebuildResult::default());
    }

    if !heic::is_codec_available() {
        tracing::warn!(
            "检测到 {} 条历史 HEIC/HEIF 记录，但当前系统未安装 HEIF 图像扩展，跳过自动恢复",
            jobs.len()
        );
        return Ok(ThumbRebuildResult::default());
    }

    let thumbs_dir = app.state::<Arc<AppPaths>>().thumbs_dir();
    let total = jobs.len();
    let mut recovered_ids: Vec<i64> = Vec::new();
    let mut recovered_count = 0usize;
    let mut failed_count = 0usize;
    let mut missing_source_count = 0usize;
    let mut failures: Vec<crate::models::ThumbRebuildFailure> = Vec::new();
    let mut aborted_due_to_codec = false;

    tracing::info!("开始后台自动恢复 {total} 条待恢复在线 HEIC/HEIF 照片");

    for (i, job) in jobs.into_iter().enumerate() {
        let current = Path::new(&job.file_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| job.file_path.clone());

        let file_path = PathBuf::from(&job.file_path);
        let thumbs_dir_clone = thumbs_dir.clone();
        let content_hash = job.content_hash.clone();

        let res = tauri::async_runtime::spawn_blocking(move || {
            scanner::recover_photo(&file_path, &thumbs_dir_clone, &content_hash)
        })
        .await;

        match res {
            Ok(Ok(recovered)) => {
                match db::update_recovered_photo(&pool, job.id, &recovered).await {
                    Ok(()) => {
                        recovered_count += 1;
                        recovered_ids.push(job.id);
                    }
                    Err(e) => {
                        tracing::warn!("回填 HEIC 记录失败 id={}: {e:#}", job.id);
                        failed_count += 1;
                        failures.push(crate::models::ThumbRebuildFailure {
                            photo_id: job.id,
                            file_name: current.clone(),
                            file_path: job.file_path.clone(),
                            kind: "db_error".into(),
                            reason: format!("回填 HEIC 记录失败：{e}"),
                        });
                    }
                }
            }
            Ok(Err(scanner::DecodeError::MissingSource(reason))) => {
                tracing::warn!(
                    "跳过 HEIC 恢复（源文件已不在原路径，标为 offline 而非 decode_failed） id={} path={}: {reason}",
                    job.id,
                    job.file_path
                );
                if let Err(db_err) =
                    db::mark_photo_offline_preserving_decode_status(&pool, job.id).await
                {
                    tracing::warn!("标记离线状态出错 id={}: {db_err:#}", job.id);
                }
                missing_source_count += 1;
                failures.push(crate::models::ThumbRebuildFailure {
                    photo_id: job.id,
                    file_name: current.clone(),
                    file_path: job.file_path.clone(),
                    kind: "missing_source".into(),
                    reason: "源文件缺失，路径修复后可自动恢复".into(),
                });
            }
            Ok(Err(scanner::DecodeError::CodecUnavailable(reason))) => {
                tracing::warn!(
                    "系统缺少 HEVC/HEIF 解码组件，中止自动恢复并保留剩余记录原状态: {reason}"
                );
                aborted_due_to_codec = true;
                break;
            }
            Ok(Err(scanner::DecodeError::Failed(e))) => {
                let raw_err = format!("{e:#}");
                let code = heic::format_decode_error(&raw_err);
                tracing::warn!(
                    "自动恢复 HEIC 失败（将写入明确原因 {code}，后续不再反复重试） {}: {raw_err}",
                    job.file_path
                );
                if let Err(db_err) =
                    db::mark_photo_decode_failed_with_reason(&pool, job.id, &code).await
                {
                    tracing::warn!("更新失败状态出错 id={}: {db_err:#}", job.id);
                }
                failed_count += 1;
                failures.push(crate::models::ThumbRebuildFailure {
                    photo_id: job.id,
                    file_name: current.clone(),
                    file_path: job.file_path.clone(),
                    kind: "decode_failed".into(),
                    reason: format!("{code}（{e}）"),
                });
            }
            Err(e) => {
                tracing::warn!("自动恢复 HEIC 任务异常 {}: {e}", job.file_path);
                failed_count += 1;
                failures.push(crate::models::ThumbRebuildFailure {
                    photo_id: job.id,
                    file_name: current.clone(),
                    file_path: job.file_path.clone(),
                    kind: "io_error".into(),
                    reason: format!("任务执行异常：{e}"),
                });
            }
        }

        let _ = app.emit(
            "thumbs://progress",
            ThumbProgress {
                total,
                done: i + 1,
                current,
            },
        );
    }

    if !recovered_ids.is_empty() {
        if let Err(e) = search::sync_photos_fts(&pool, Some(&recovered_ids)).await {
            tracing::warn!("HEIC 恢复后刷新 FTS 索引失败（不影响主库与缩略图）: {e:#}");
        }
    }

    let summary = ThumbRebuildResult {
        rebuilt: recovered_count,
        failed: failed_count,
        still_stale: failed_count + missing_source_count,
        missing_source: missing_source_count,
        cleaned_old_files: 0,
        failures,
    };
    let _ = app.emit("thumbs://complete", summary.clone());
    tracing::info!(
        "历史 HEIC 自动恢复结束: recovered={recovered_count}, failed={failed_count}, missing_source={missing_source_count}, aborted_codec={aborted_due_to_codec}"
    );

    Ok(summary)
}

#[tauri::command]
pub async fn rebuild_thumbnails(
    app: AppHandle,
    state: State<'_, AppState>,
    lock: State<'_, ScanLock>,
) -> Result<ThumbRebuildResult, String> {
    if lock.0.swap(true, Ordering::SeqCst) {
        return Err("已有扫描或重建任务进行中，请稍候".into());
    }
    let _guard = ScanGuard::new(lock.0.clone());

    let pool = state.pool.clone();
    let mut result = run_thumb_rebuild(app.clone(), pool.clone()).await?;

    let pending_heic = db::list_recoverable_heic_jobs(&pool)
        .await
        .map_err(|e| e.to_string())?;
    if !pending_heic.is_empty() && heic::is_codec_available() {
        match run_heic_recovery(app, pool).await {
            Ok(heic_res) => {
                result.rebuilt += heic_res.rebuilt;
                result.failed += heic_res.failed;
                result.still_stale += heic_res.still_stale;
                result.missing_source += heic_res.missing_source;
                result.failures.extend(heic_res.failures);
            }
            Err(e) => {
                tracing::warn!("历史 HEIC 自动恢复失败: {e}");
            }
        }
    }

    Ok(result)
}

#[tauri::command]
pub async fn list_photos(
    offset: i64,
    limit: i64,
    state: State<'_, AppState>,
) -> Result<Vec<PhotoSummary>, String> {
    db::list_photos(&state.pool, offset, limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_photo(id: i64, state: State<'_, AppState>) -> Result<Option<PhotoDetail>, String> {
    db::get_photo(&state.pool, id).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_stats(state: State<'_, AppState>) -> Result<LibraryStats, String> {
    db::get_stats(&state.pool).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn toggle_favorite(id: i64, state: State<'_, AppState>) -> Result<bool, String> {
    db::toggle_favorite(&state.pool, id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_library_path(state: State<'_, AppState>) -> Result<Option<String>, String> {
    if let Some(p) = db::get_setting(&state.pool, "library_path")
        .await
        .map_err(|e| e.to_string())?
    {
        if !p.trim().is_empty() {
            return Ok(Some(p));
        }
    }
    let folders = db::list_library_folders(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(folders.into_iter().next().map(|f| f.path))
}

/// 使用系统默认程序打开单张照片
#[tauri::command]
pub async fn open_photo_file(
    id: i64,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let records = db::get_photo_file_records(&state.pool, &[id])
        .await
        .map_err(|e| format!("查询照片记录失败：{e}"))?;
    let rec = records
        .into_iter()
        .next()
        .ok_or_else(|| "照片记录不存在或已被移除".to_string())?;

    let path = PathBuf::from(&rec.file_path);
    match ops::check_file_presence(&path) {
        ops::FilePresence::Exists => {}
        ops::FilePresence::Missing => {
            return Err(format!("原文件不存在（可能已被移动或删除）：{}", rec.file_path));
        }
        ops::FilePresence::PermissionDenied(reason) | ops::FilePresence::Error(reason) => {
            return Err(format!("无法访问原文件 {}：{reason}", rec.file_path));
        }
    }

    app.opener()
        .open_path(rec.file_path.as_str(), None::<&str>)
        .map_err(|e| format!("调用系统程序打开失败：{e}"))
}

/// 在系统资源管理器/文件管理器中定位并高亮显示单张照片
#[tauri::command]
pub async fn reveal_photo_in_folder(
    id: i64,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let records = db::get_photo_file_records(&state.pool, &[id])
        .await
        .map_err(|e| format!("查询照片记录失败：{e}"))?;
    let rec = records
        .into_iter()
        .next()
        .ok_or_else(|| "照片记录不存在或已被移除".to_string())?;

    let path = PathBuf::from(&rec.file_path);
    match ops::check_file_presence(&path) {
        ops::FilePresence::Exists => {}
        ops::FilePresence::Missing => {
            return Err(format!("原文件不存在（可能已被移动或删除）：{}", rec.file_path));
        }
        ops::FilePresence::PermissionDenied(reason) | ops::FilePresence::Error(reason) => {
            return Err(format!("无法访问原文件 {}：{reason}", rec.file_path));
        }
    }

    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|e| format!("在资源管理器中显示失败：{e}"))
}

/// 将选中的照片文件复制到系统剪贴板（Windows 下为 CF_HDROP，可直接 Ctrl+V 粘贴）
#[tauri::command]
pub async fn copy_photos_to_clipboard(
    ids: Vec<i64>,
    state: State<'_, AppState>,
) -> Result<ClipboardCopyResult, String> {
    if ids.is_empty() {
        return Err("未选择任何照片".into());
    }
    let records = db::get_photo_file_records(&state.pool, &ids)
        .await
        .map_err(|e| format!("查询照片记录失败：{e}"))?;
    if records.is_empty() {
        return Err("所选照片记录不存在或已被移除".into());
    }

    tauri::async_runtime::spawn_blocking(move || ops::copy_files_to_system_clipboard(&records))
        .await
        .map_err(|e| format!("剪贴板任务异常中断：{e}"))?
}

/// 批量设置收藏或取消收藏
#[tauri::command]
pub async fn set_favorites(
    ids: Vec<i64>,
    favorite: bool,
    state: State<'_, AppState>,
) -> Result<BatchFavoriteResult, String> {
    if ids.is_empty() {
        return Ok(BatchFavoriteResult {
            updated_ids: Vec::new(),
            favorite,
        });
    }
    let updated_ids = db::set_favorites(&state.pool, &ids, favorite)
        .await
        .map_err(|e| format!("更新收藏状态失败：{e}"))?;
    Ok(BatchFavoriteResult {
        updated_ids,
        favorite,
    })
}

/// 移动或复制前只读预检：检查同名冲突与丢失文件
#[tauri::command]
pub async fn inspect_transfer_conflicts(
    ids: Vec<i64>,
    target_dir: String,
    state: State<'_, AppState>,
) -> Result<TransferPreflight, String> {
    if ids.is_empty() {
        return Err("未选择任何照片".into());
    }
    let records = db::get_photo_file_records(&state.pool, &ids)
        .await
        .map_err(|e| format!("查询照片记录失败：{e}"))?;
    if records.is_empty() {
        return Err("所选照片记录不存在或已被移除".into());
    }
    let target = PathBuf::from(target_dir);
    tauri::async_runtime::spawn_blocking(move || ops::inspect_transfer_conflicts(&records, &target))
        .await
        .map_err(|e| format!("预检任务异常中断：{e}"))?
}

/// 批量复制照片到目标文件夹（按 conflict_policy 处理同名冲突，绝不静默覆盖）
#[tauri::command]
pub async fn copy_photos_to_dir(
    ids: Vec<i64>,
    target_dir: String,
    conflict_policy: ConflictPolicy,
    state: State<'_, AppState>,
) -> Result<BatchTransferResult, String> {
    if ids.is_empty() {
        return Err("未选择任何照片".into());
    }
    let records = db::get_photo_file_records(&state.pool, &ids)
        .await
        .map_err(|e| format!("查询照片记录失败：{e}"))?;
    if records.is_empty() {
        return Err("所选照片记录不存在或已被移除".into());
    }
    let target = PathBuf::from(target_dir);
    tauri::async_runtime::spawn_blocking(move || {
        ops::copy_photos_to_dir(&records, &target, conflict_policy)
    })
    .await
    .map_err(|e| format!("复制任务异常中断：{e}"))?
}

/// 批量移动（剪切）照片到目标文件夹，同步更新数据库路径与文件名（绝不静默覆盖）
#[tauri::command]
pub async fn move_photos_to_dir(
    ids: Vec<i64>,
    target_dir: String,
    conflict_policy: ConflictPolicy,
    state: State<'_, AppState>,
) -> Result<BatchTransferResult, String> {
    if ids.is_empty() {
        return Err("未选择任何照片".into());
    }
    let target = ops::validate_target_dir(Path::new(&target_dir))?;
    let records = db::get_photo_file_records(&state.pool, &ids)
        .await
        .map_err(|e| format!("查询照片记录失败：{e}"))?;
    if records.is_empty() {
        return Err("所选照片记录不存在或已被移除".into());
    }

    let mut result = BatchTransferResult {
        succeeded: Vec::new(),
        skipped: Vec::new(),
        missing: Vec::new(),
        failed: Vec::new(),
    };
    let mut reserved: HashSet<String> = HashSet::new();

    for rec in records {
        let rec_clone = rec.clone();
        let target_clone = target.clone();
        let mut reserved_snapshot = reserved.clone();
        let move_res = tauri::async_runtime::spawn_blocking(move || {
            let outcome = ops::move_single_photo(
                &rec_clone,
                &target_clone,
                conflict_policy,
                &mut reserved_snapshot,
            );
            (outcome, reserved_snapshot)
        })
        .await
        .map_err(|e| format!("移动任务异常中断：{e}"))?;

        reserved = move_res.1;
        match move_res.0 {
            ops::SingleMoveOutcome::Moved {
                new_path,
                new_file_name,
                renamed,
            } => {
                let new_path_str = new_path.to_string_lossy().into_owned();
                match db::update_photo_location(&state.pool, rec.id, &new_path_str, &new_file_name)
                    .await
                {
                    Ok(()) => {
                        result.succeeded.push(TransferredPhoto {
                            photo_id: rec.id,
                            new_path: new_path_str,
                            new_file_name,
                            renamed,
                        });
                    }
                    Err(db_err) => {
                        // DB 更新失败：尝试将文件移回原路径，确保磁盘与库记录一致
                        let orig_path = PathBuf::from(&rec.file_path);
                        let rollback_res = tauri::async_runtime::spawn_blocking(move || {
                            ops::move_file_no_overwrite(&new_path, &orig_path)
                        })
                        .await;
                        let rollback_note = match rollback_res {
                            Ok(Ok(())) => "（已自动恢复原文件位置）".to_string(),
                            Ok(Err(re)) => format!("（回滚原文件位置失败：{re}）"),
                            Err(je) => format!("（回滚任务异常：{je}）"),
                        };
                        result.failed.push(PhotoOpFailure {
                            photo_id: rec.id,
                            file_name: rec.file_name,
                            file_path: rec.file_path,
                            reason: format!("更新数据库路径失败：{db_err}{rollback_note}"),
                        });
                    }
                }
            }
            ops::SingleMoveOutcome::Missing(f) => result.missing.push(f),
            ops::SingleMoveOutcome::Skipped(f) => result.skipped.push(f),
            ops::SingleMoveOutcome::Failed(f) => result.failed.push(f),
        }
    }

    Ok(result)
}

/// 将选中照片安全移入系统回收站（可恢复），并同步删除数据库行与缩略图缓存
#[tauri::command]
pub async fn trash_photos(
    ids: Vec<i64>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<BatchTrashResult, String> {
    if ids.is_empty() {
        return Err("未选择任何照片".into());
    }
    let records = db::get_photo_file_records(&state.pool, &ids)
        .await
        .map_err(|e| format!("查询照片记录失败：{e}"))?;
    if records.is_empty() {
        return Err("所选照片记录不存在或已被移除".into());
    }

    let thumbs_dir = app.state::<Arc<AppPaths>>().thumbs_dir();

    // 1. 先执行系统回收站操作（绝不物理删除）；单条失败保留记录
    let plan = tauri::async_runtime::spawn_blocking(move || {
        ops::execute_trash_stage(&records, ops::move_path_to_system_trash)
    })
    .await
    .map_err(|e| format!("移入回收站任务异常中断：{e}"))?;

    let mut removed_ids =
        Vec::with_capacity(plan.trashed_ids.len() + plan.missing_cleaned_ids.len());
    removed_ids.extend_from_slice(&plan.trashed_ids);
    removed_ids.extend_from_slice(&plan.missing_cleaned_ids);

    // 2. 仅对已成功入回收站或原文件本已丢失的条目，在事务中删除 DB 行与收藏记录
    if !removed_ids.is_empty() {
        db::delete_photos_by_ids(&state.pool, &removed_ids)
            .await
            .map_err(|e| format!("清理数据库照片索引失败：{e}"))?;
        if let Err(e) = search::delete_photos_from_fts(&state.pool, &removed_ids).await {
            tracing::warn!("删除照片后清理 FTS 索引失败（不影响删除）: {e:#}");
        }
        if let Some(sem) = app.try_state::<Arc<SemanticIndexCoordinator>>() {
            sem.remove_photo_ids(&removed_ids);
        }
    }

    // 3. 仅在 DB 删除成功后，清理 thumbs 目录内的对应缩略图与预览图文件
    let cache_paths = plan.cache_paths_to_clean;
    let thumb_cleanup_warnings = if !removed_ids.is_empty() && !cache_paths.is_empty() {
        tauri::async_runtime::spawn_blocking(move || {
            ops::cleanup_cached_thumb_files(&thumbs_dir, &cache_paths)
        })
        .await
        .unwrap_or_else(|e| vec![format!("清理缩略图缓存任务异常：{e}")])
    } else {
        Vec::new()
    };

    for w in &thumb_cleanup_warnings {
        tracing::warn!("{w}");
    }

    Ok(BatchTrashResult {
        trashed_count: plan.trashed_ids.len(),
        missing_cleaned_count: plan.missing_cleaned_ids.len(),
        removed_ids,
        failed: plan.failed,
        thumb_cleanup_warnings,
    })
}

/// 列出所有标签及关联照片数（按照片数倒序）
#[tauri::command]
pub async fn list_tags_with_counts(
    state: State<'_, AppState>,
) -> Result<Vec<TagWithCount>, String> {
    db::list_tags_with_counts(&state.pool)
        .await
        .map_err(|e| e.to_string())
}

/// 按标签分页查询照片摘要
#[tauri::command]
pub async fn photos_by_tag(
    tag_id: i64,
    offset: i64,
    limit: i64,
    state: State<'_, AppState>,
) -> Result<Vec<PhotoSummary>, String> {
    db::photos_by_tag(&state.pool, tag_id, offset, limit)
        .await
        .map_err(|e| e.to_string())
}

/// 给一组照片添加标签（标签不存在时自动创建，重复关联自动忽略）
#[tauri::command]
pub async fn add_tag_to_photos(
    photo_ids: Vec<i64>,
    name: String,
    state: State<'_, AppState>,
) -> Result<TagWithCount, String> {
    let res = db::add_tag_to_photos(&state.pool, &photo_ids, &name)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = search::sync_photos_fts(&state.pool, Some(&photo_ids)).await {
        tracing::warn!("标签变更后刷新 FTS 索引失败（不影响打标）: {e:#}");
    }
    Ok(res)
}

/// 从一组照片移除指定标签
#[tauri::command]
pub async fn remove_tag_from_photos(
    photo_ids: Vec<i64>,
    tag_id: i64,
    state: State<'_, AppState>,
) -> Result<(), String> {
    db::remove_tag_from_photos(&state.pool, &photo_ids, tag_id)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = search::sync_photos_fts(&state.pool, Some(&photo_ids)).await {
        tracing::warn!("移除标签后刷新 FTS 索引失败（不影响移除）: {e:#}");
    }
    Ok(())
}

/// 重命名标签
#[tauri::command]
pub async fn rename_tag(
    tag_id: i64,
    new_name: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    db::rename_tag(&state.pool, tag_id, &new_name)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = search::sync_photos_fts(&state.pool, None).await {
        tracing::warn!("重命名标签后刷新 FTS 索引失败（不影响重命名）: {e:#}");
    }
    Ok(())
}

/// 删除标签（同时清理照片-标签关联）
#[tauri::command]
pub async fn delete_tag(tag_id: i64, state: State<'_, AppState>) -> Result<(), String> {
    db::delete_tag(&state.pool, tag_id)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = search::sync_photos_fts(&state.pool, None).await {
        tracing::warn!("删除标签后刷新 FTS 索引失败（不影响删除）: {e:#}");
    }
    Ok(())
}

/// 查询单张照片的标签列表
#[tauri::command]
pub async fn tags_for_photo(
    photo_id: i64,
    state: State<'_, AppState>,
) -> Result<Vec<TagWithCount>, String> {
    db::tags_for_photo(&state.pool, photo_id)
        .await
        .map_err(|e| e.to_string())
}

/// 按规则为照片库自动分类打标签（幂等；GPS 地点通过可插拔地理编码解析并永久缓存到本地）
#[tauri::command]
pub async fn auto_tag_library(
    force: bool,
    app: AppHandle,
    state: State<'_, AppState>,
    auto_tag_coord: State<'_, Arc<AutoTagCoordinator>>,
) -> Result<AutoTagReport, String> {
    let coord = auto_tag_coord.inner().clone();
    if coord
        .running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("自动分类正在后台进行中，请稍候".into());
    }
    let guard = AutoTagGuard(coord);
    let _ = app.emit(
        "autotag://start",
        AutoTagStartEvent {
            trigger: "manual".into(),
        },
    );

    let res = db::auto_tag_library(&state.pool, force)
        .await
        .map_err(|e| e.to_string());

    drop(guard);
    match &res {
        Ok(report) => {
            if let Err(e) = search::sync_photos_fts(&state.pool, None).await {
                tracing::warn!("自动分类后刷新 FTS 索引失败（不影响分类结果）: {e:#}");
            }
            maybe_spawn_incremental_semantic_index(app.clone(), state.pool.clone());
            let _ = app.emit(
                "autotag://complete",
                AutoTagCompleteEvent {
                    trigger: "manual".into(),
                    report: Some(report.clone()),
                    error: None,
                },
            );
        }
        Err(err) => {
            let _ = app.emit(
                "autotag://complete",
                AutoTagCompleteEvent {
                    trigger: "manual".into(),
                    report: None,
                    error: Some(err.clone()),
                },
            );
        }
    }
    res
}

/// 列出「地点」页聚合总览（已解析地点 + 降级组 + GPS 照片数）
#[tauri::command]
pub async fn list_places(state: State<'_, AppState>) -> Result<PlacesOverview, String> {
    db::list_places(&state.pool)
        .await
        .map_err(|e| e.to_string())
}

// ───────────────────────── 人物 / 人脸 ─────────────────────────

/// 模型目录（数据目录/models/face，可被环境变量 TIME_REEL_FACE_MODEL_DIR 覆盖）与头像目录
fn face_dirs(app: &AppHandle) -> Result<ScanDirs, String> {
    let paths = app.state::<Arc<AppPaths>>();
    Ok(ScanDirs {
        model_dir: face::resolve_model_dir(paths.face_models_dir()),
        faces_dir: paths.faces_dir(),
    })
}

async fn build_face_scan_status(
    app: &AppHandle,
    pool: &SqlitePool,
    coord: &FaceScanCoordinator,
) -> Result<FaceScanStatus, String> {
    let dirs = face_dirs(app)?;
    let stats = face_db::face_stats(pool).await.map_err(|e| e.to_string())?;
    Ok(FaceScanStatus {
        running: coord.is_running(),
        progress: coord.snapshot(),
        stats,
        models_ready: face::models_present(&dirs.model_dir),
        model_help: face_scan::manual_install_help(&dirs.model_dir),
        model_dir: dirs.model_dir.to_string_lossy().into_owned(),
    })
}

/// 查询人脸扫描状态（是否在跑、进度、统计、模型是否就绪）
#[tauri::command]
pub async fn get_face_scan_status(
    app: AppHandle,
    state: State<'_, AppState>,
    coord: State<'_, Arc<FaceScanCoordinator>>,
) -> Result<FaceScanStatus, String> {
    build_face_scan_status(&app, &state.pool, coord.inner()).await
}

/// 启动（或继续）后台人脸扫描：只处理还没处理过的照片；模型缺失时自动下载。立即返回，进度走事件
/// `faces://progress`，结束时发 `faces://complete`
#[tauri::command]
pub async fn start_face_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    coord: State<'_, Arc<FaceScanCoordinator>>,
) -> Result<FaceScanStatus, String> {
    let coord = coord.inner().clone();
    if !coord.try_start() {
        return Err("人脸识别正在进行中".into());
    }
    let dirs = match face_dirs(&app) {
        Ok(d) => d,
        Err(e) => {
            coord.finish();
            return Err(e);
        }
    };
    let pool = state.pool.clone();
    let app_for_task = app.clone();
    let coord_for_task = coord.clone();
    tauri::async_runtime::spawn(async move {
        let app_emit = app_for_task.clone();
        let emit: face_scan::ProgressFn = Arc::new(move |p: &FaceScanProgress| {
            let _ = app_emit.emit("faces://progress", p.clone());
        });
        let report: FaceScanReport =
            face_scan::run_scan(pool, dirs, coord_for_task.clone(), emit).await;
        coord_for_task.finish();
        let _ = app_for_task.emit("faces://complete", report);
    });
    // 返回时任务刚启动，把 running 视为 true
    let mut status = build_face_scan_status(&app, &state.pool, &coord).await?;
    status.running = true;
    Ok(status)
}

/// 请求中断人脸扫描：在途照片处理完就停，已处理结果保留，下次从剩余照片继续
#[tauri::command]
pub async fn cancel_face_scan(coord: State<'_, Arc<FaceScanCoordinator>>) -> Result<(), String> {
    coord.request_cancel();
    Ok(())
}

/// 人物列表（含照片数、封面；有名字的在前）
#[tauri::command]
pub async fn list_people(state: State<'_, AppState>) -> Result<Vec<PersonSummary>, String> {
    face_db::list_people(&state.pool)
        .await
        .map_err(|e| e.to_string())
}

/// 单个人物摘要
#[tauri::command]
pub async fn get_person(
    person_id: i64,
    state: State<'_, AppState>,
) -> Result<Option<PersonSummary>, String> {
    face_db::get_person(&state.pool, person_id)
        .await
        .map_err(|e| e.to_string())
}

/// 人物详情：该人物出现过的照片（分页，排序与时间线一致）
#[tauri::command]
pub async fn photos_by_person(
    person_id: i64,
    offset: i64,
    limit: i64,
    state: State<'_, AppState>,
) -> Result<Vec<PhotoSummary>, String> {
    let mut photos = face_db::photos_by_person(&state.pool, person_id, offset, limit)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = db::hydrate_photo_file_statuses(&state.pool, &mut photos).await {
        tracing::warn!("回填人物照片离线状态失败（不影响展示）: {e:#}");
    }
    Ok(photos)
}

/// 人物改名（空串清除名字）；同步「人物:名字」标签。名字与其他人物重复时报错并提示合并
#[tauri::command]
pub async fn rename_person(
    person_id: i64,
    name: String,
    state: State<'_, AppState>,
) -> Result<Option<PersonSummary>, String> {
    face_db::rename_person(&state.pool, person_id, &name)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = search::sync_photos_fts(&state.pool, None).await {
        tracing::warn!("人物改名后刷新 FTS 索引失败（不影响改名）: {e:#}");
    }
    face_db::get_person(&state.pool, person_id)
        .await
        .map_err(|e| e.to_string())
}

/// 把 source 人物合并进 target（同一个人被拆成两组时用）
#[tauri::command]
pub async fn merge_people(
    source_id: i64,
    target_id: i64,
    state: State<'_, AppState>,
) -> Result<(), String> {
    face_db::merge_people(&state.pool, source_id, target_id)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = search::sync_photos_fts(&state.pool, None).await {
        tracing::warn!("合并人物后刷新 FTS 索引失败（不影响合并）: {e:#}");
    }
    Ok(())
}

/// 给某人物的一批照片打标签；`photo_ids` 为空表示该人物的全部照片。只允许操作属于该人物的照片
#[tauri::command]
pub async fn add_tag_to_person_photos(
    person_id: i64,
    photo_ids: Vec<i64>,
    name: String,
    state: State<'_, AppState>,
) -> Result<TagWithCount, String> {
    let owned = face_db::person_photo_ids(&state.pool, person_id)
        .await
        .map_err(|e| e.to_string())?;
    if owned.is_empty() {
        return Err("该人物不存在或没有照片".into());
    }
    let ids: Vec<i64> = if photo_ids.is_empty() {
        owned
    } else {
        let owned_set: HashSet<i64> = owned.into_iter().collect();
        let (valid, invalid): (Vec<i64>, Vec<i64>) =
            photo_ids.into_iter().partition(|id| owned_set.contains(id));
        if !invalid.is_empty() {
            return Err(format!("有 {} 张照片不属于该人物", invalid.len()));
        }
        valid
    };
    let res = db::add_tag_to_photos(&state.pool, &ids, &name)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = search::sync_photos_fts(&state.pool, Some(&ids)).await {
        tracing::warn!("人物照片打标后刷新 FTS 索引失败（不影响打标）: {e:#}");
    }
    Ok(res)
}

// ───────────────────────── 智能搜索（Phase S1 + S2.1：结构化 + FTS5/LIKE + 语义索引） ─────────────────────────

/// 新照片导入或自动分类合并后，若已开启自动索引且模型就绪，则在后台增量补齐未索引照片
fn maybe_spawn_incremental_semantic_index(app: AppHandle, pool: SqlitePool) {
    let Some(coord_state) = app.try_state::<Arc<SemanticIndexCoordinator>>() else {
        return;
    };
    let coord = coord_state.inner().clone();
    tauri::async_runtime::spawn(async move {
        let settings = search::load_semantic_settings(&pool).await;
        if !settings.enabled || !settings.auto_index_on_import {
            return;
        }
        if !coord.model_resolution().is_ready() {
            return;
        }
        let model_id = coord.active_model_id();
        let model_version = coord.active_model_version();
        let pending = match search::query_semantic_stats(
            &pool,
            &model_id,
            model_version,
            search::MAX_RETRY_COUNT,
        )
        .await
        {
            Ok(s) => s.photo_pending,
            Err(_) => return,
        };
        if pending <= 0 {
            return;
        }
        if !coord.try_start() {
            return;
        }
        tracing::info!("检测到 {pending} 张新照片待建立语义索引，开始后台增量补齐");
        let app_emit = app.clone();
        let emit: SemanticProgressFn = Arc::new(move |p: &SemanticIndexProgress| {
            let _ = app_emit.emit("search://index-progress", p.clone());
        });
        let report: SemanticIndexReport =
            search::run_semantic_index(pool, coord.clone(), false, emit).await;
        coord.finish();
        let _ = app.emit("search://index-complete", report);
    });
}

/// 解析自然语言搜索词为结构化条件与残余关键词（供顶栏实时预览与筛选芯片初始化）
#[tauri::command]
pub async fn parse_search_query(
    query: String,
    state: State<'_, AppState>,
) -> Result<ParsedSearchQuery, String> {
    let engine = SearchEngine::new();
    engine
        .parse_query(&state.pool, &query)
        .await
        .map_err(|e| e.to_string())
}

/// 执行智能搜索（结构化硬过滤 + FTS5/LIKE + Chinese-CLIP 语义向量召回）
#[tauri::command]
pub async fn search_photos(
    req: SearchRequest,
    state: State<'_, AppState>,
    semantic: State<'_, Arc<SemanticIndexCoordinator>>,
) -> Result<SearchResponse, String> {
    let engine = SearchEngine::new();
    engine
        .search_with_semantic(&state.pool, &req, Some(semantic.inner().as_ref()))
        .await
        .map_err(|e| e.to_string())
}

/// 查询语义索引状态（模型完整性、进度、统计、设置项）
#[tauri::command]
pub async fn get_search_index_status(
    reverify: Option<bool>,
    state: State<'_, AppState>,
    semantic: State<'_, Arc<SemanticIndexCoordinator>>,
) -> Result<SemanticIndexStatus, String> {
    let do_reverify = reverify.unwrap_or(false);
    if do_reverify {
        let coord = semantic.inner().clone();
        let _ = tauri::async_runtime::spawn_blocking(move || coord.refresh_model_verification())
            .await;
    }
    semantic
        .build_status(&state.pool, false)
        .await
        .map_err(|e| e.to_string())
}

/// 启动（或继续 / 重建）后台语义索引；进度走 `search://index-progress`，完成发 `search://index-complete`
#[tauri::command]
pub async fn start_search_index(
    rebuild: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
    semantic: State<'_, Arc<SemanticIndexCoordinator>>,
) -> Result<SemanticIndexStatus, String> {
    let rebuild = rebuild.unwrap_or(false);
    let coord = semantic.inner().clone();

    // 若当前尚未就绪，先在后台线程快速复验一次（用户可能刚手动放入了模型文件）
    if !coord.model_resolution().is_ready() {
        let c = coord.clone();
        let verified = tauri::async_runtime::spawn_blocking(move || c.refresh_model_verification())
            .await
            .map_err(|e| format!("模型校验线程异常：{e}"))?;
        if !verified.is_ready() {
            return Err(verified
                .error
                .unwrap_or_else(|| "模型文件缺失或损坏，无法启动语义索引".into()));
        }
    }

    if !coord.try_start() {
        return Err("语义索引或模型下载正在进行中".into());
    }

    // 用户手动开启一次索引后，自动开启语义通道与后续新导入自动增量补齐
    let _ = search::write_setting(&state.pool, search::SETTING_SEMANTIC_ENABLED, "1").await;
    let _ = search::write_setting(&state.pool, search::SETTING_AUTO_INDEX_ON_IMPORT, "1").await;

    let pool = state.pool.clone();
    let app_for_task = app.clone();
    let coord_for_task = coord.clone();
    tauri::async_runtime::spawn(async move {
        let app_emit = app_for_task.clone();
        let emit: SemanticProgressFn = Arc::new(move |p: &SemanticIndexProgress| {
            let _ = app_emit.emit("search://index-progress", p.clone());
        });
        let report = search::run_semantic_index(pool, coord_for_task.clone(), rebuild, emit).await;
        coord_for_task.finish();
        let _ = app_for_task.emit("search://index-complete", report);
    });

    let mut status = coord
        .build_status(&state.pool, false)
        .await
        .map_err(|e| e.to_string())?;
    status.running = true;
    status.paused = false;
    Ok(status)
}

/// 暂停后台语义索引：在途照片完成后安全落库并释放视觉模型，下次点「继续索引」无缝续跑
#[tauri::command]
pub async fn pause_search_index(
    semantic: State<'_, Arc<SemanticIndexCoordinator>>,
) -> Result<(), String> {
    semantic.request_pause();
    Ok(())
}

/// 取消后台语义索引或模型下载：保留已落库向量，安全停止任务
#[tauri::command]
pub async fn cancel_search_index(
    semantic: State<'_, Arc<SemanticIndexCoordinator>>,
) -> Result<(), String> {
    semantic.request_cancel();
    Ok(())
}

/// 可选的可配置 URL 兜底下载模型（默认关闭，仅当用户显式配置了 base_url 时才联网下载）
#[tauri::command]
pub async fn download_search_models(
    base_url: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
    semantic: State<'_, Arc<SemanticIndexCoordinator>>,
) -> Result<SemanticIndexStatus, String> {
    let coord = semantic.inner().clone();
    let settings = search::load_semantic_settings(&state.pool).await;

    let resolved_url = base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(settings.download_base_url);

    let Some(url) = resolved_url else {
        return Err(
            "当前未配置模型下载 URL：语义模型默认随软件便携包离线分发（位于程序目录/models/）。请先配置镜像基础 URL，或将两个 ONNX 文件手动放入模型目录。"
                .into(),
        );
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("模型下载 URL 必须以 http:// 或 https:// 开头".into());
    }

    // 持久化用户填入的 URL 方便下次复用
    if base_url.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        let _ = search::write_setting(
            &state.pool,
            search::model_store::SETTING_DOWNLOAD_BASE_URL,
            &url,
        )
        .await;
    }

    if !coord.try_start() {
        return Err("语义索引或模型下载正在进行中".into());
    }

    let pool = state.pool.clone();
    let app_for_task = app.clone();
    let coord_for_task = coord.clone();
    tauri::async_runtime::spawn(async move {
        let app_emit = app_for_task.clone();
        let emit: SemanticProgressFn = Arc::new(move |p: &SemanticIndexProgress| {
            let _ = app_emit.emit("search://index-progress", p.clone());
        });
        let report = search::run_model_download(pool, coord_for_task.clone(), url, emit).await;
        coord_for_task.finish();
        let _ = app_for_task.emit("search://index-complete", report);
    });

    let mut status = coord
        .build_status(&state.pool, false)
        .await
        .map_err(|e| e.to_string())?;
    status.running = true;
    Ok(status)
}

/// 更新语义搜索设置（启用开关、导入自动增量、相似度阈值、可选下载源 URL）
#[tauri::command]
pub async fn update_search_settings(
    patch: SemanticSettingsPatch,
    state: State<'_, AppState>,
    semantic: State<'_, Arc<SemanticIndexCoordinator>>,
) -> Result<SemanticIndexStatus, String> {
    search::apply_semantic_settings_patch(&state.pool, &patch)
        .await
        .map_err(|e| e.to_string())?;
    semantic
        .build_status(&state.pool, false)
        .await
        .map_err(|e| e.to_string())
}

/// 获取顶栏搜索联想数据（最近搜索、高频地点/人物/标签/相机）
#[tauri::command]
pub async fn get_search_suggestions(
    state: State<'_, AppState>,
) -> Result<SearchSuggestions, String> {
    search::get_search_suggestions(&state.pool)
        .await
        .map_err(|e| e.to_string())
}

/// 获取最近搜索历史
#[tauri::command]
pub async fn list_search_history(
    limit: i64,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    search::list_search_history(&state.pool, limit)
        .await
        .map_err(|e| e.to_string())
}

/// 列出已绑定的人物称谓别名
#[tauri::command]
pub async fn list_person_aliases(state: State<'_, AppState>) -> Result<Vec<PersonAlias>, String> {
    search::list_person_aliases(&state.pool)
        .await
        .map_err(|e| e.to_string())
}

/// 绑定或更新人物称谓别名（如将「老婆」绑定到指定人物）
#[tauri::command]
pub async fn upsert_person_alias(
    alias: String,
    person_id: i64,
    is_self: bool,
    state: State<'_, AppState>,
) -> Result<(), String> {
    search::upsert_person_alias(&state.pool, &alias, person_id, is_self)
        .await
        .map_err(|e| e.to_string())
}

/// 删除人物称谓别名
#[tauri::command]
pub async fn delete_person_alias(
    alias: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    search::delete_person_alias(&state.pool, &alias)
        .await
        .map_err(|e| e.to_string())
}

// ───────────────────────── 按智能分类整理导出（预览 / 执行 / 取消） ─────────────────────────

/// 整理导出只读预检（dry-run）：校验目标目录合法性、防库内递归、统计将写入/冲突/跳过与总字节数
#[tauri::command]
pub async fn preview_organize_export(
    req: OrganizeRequest,
    state: State<'_, AppState>,
) -> Result<OrganizePreview, String> {
    let plan = organize::build_organize_plan_from_db(&state.pool, &req).await?;
    Ok(plan.preview)
}

/// 启动后台按分类整理导出任务：进度走 `organize://progress`，完成走 `organize://complete`
#[tauri::command]
pub async fn start_organize_export(
    req: OrganizeRequest,
    app: AppHandle,
    state: State<'_, AppState>,
    coord: State<'_, Arc<OrganizeExportCoordinator>>,
) -> Result<OrganizeProgress, String> {
    let plan = organize::build_organize_plan_from_db(&state.pool, &req).await?;
    if plan.preview.will_write_count == 0 {
        return Err("当前没有可写入的照片（所有条目均会被跳过）".into());
    }

    let Some(cancel_flag) = coord.try_start(req.mode, plan.entries.len()) else {
        return Err("已有整理导出任务正在进行中，请等待完成或先取消当前任务".into());
    };

    let initial = coord.snapshot_progress();
    let total_entries = initial.total;
    let target_root_for_err = req.target_root.clone();
    let pool = state.pool.clone();
    let app_for_task = app.clone();
    let coord_for_task = coord.inner().clone();
    let mode = req.mode;

    tauri::async_runtime::spawn(async move {
        let rt_handle = tokio::runtime::Handle::current();
        let pool_for_blocking = pool.clone();
        let app_for_progress = app_for_task.clone();
        let coord_for_progress = coord_for_task.clone();

        let moved_ids: Arc<std::sync::Mutex<Vec<i64>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let moved_ids_for_cb = moved_ids.clone();

        let report_res = tauri::async_runtime::spawn_blocking(move || {
            let mut last_emit = std::time::Instant::now()
                .checked_sub(std::time::Duration::from_millis(200))
                .unwrap_or_else(std::time::Instant::now);

            organize::execute_organize_plan(
                &plan,
                &cancel_flag,
                ExecuteOptions::default(),
                |progress| {
                    coord_for_progress.update_progress(progress.clone());
                    let is_terminal = matches!(progress.phase.as_str(), "done" | "cancelled" | "error");
                    let should_emit = is_terminal
                        || progress.done == 1
                        || progress.done == progress.total
                        || last_emit.elapsed() >= std::time::Duration::from_millis(80);
                    if should_emit {
                        last_emit = std::time::Instant::now();
                        let _ = app_for_progress.emit("organize://progress", progress.clone());
                    }
                },
                |photo_id, new_path, new_name| {
                    rt_handle
                        .block_on(organize::update_photo_location_in_db(
                            &pool_for_blocking,
                            photo_id,
                            new_path,
                            new_name,
                        ))
                        .map_err(|e| e.to_string())?;
                    if let Ok(mut guard) = moved_ids_for_cb.lock() {
                        guard.push(photo_id);
                    }
                    Ok(())
                },
            )
        })
        .await;

        let report = match report_res {
            Ok(rep) => rep,
            Err(join_err) => crate::models::OrganizeExportReport {
                status: "error".into(),
                mode,
                target_root: target_root_for_err,
                total: total_entries,
                succeeded: 0,
                renamed: 0,
                overwritten: 0,
                skipped: 0,
                skip_breakdown: Default::default(),
                missing_samples: Vec::new(),
                failed: 0,
                written_bytes: 0,
                elapsed_ms: 0,
                failures: Vec::new(),
                error: Some(format!("整理导出任务异常中断：{join_err}")),
            },
        };

        // 移动模式下若有已迁移照片，顺带刷新 FTS 索引确保文件名/路径检索一致
        if mode == crate::models::OrganizeMode::Move {
            let ids = moved_ids
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            if !ids.is_empty() {
                if let Err(e) = search::sync_photos_fts(&pool, Some(&ids)).await {
                    tracing::warn!("整理移动后刷新 FTS 索引失败（不影响文件与主库）: {e:#}");
                }
            }
        }

        coord_for_task.finish();
        let _ = app_for_task.emit("organize://complete", report);
    });

    Ok(initial)
}

/// 取消正在执行的整理导出任务（已完成条目保持一致，未执行条目立即停止）
#[tauri::command]
pub async fn cancel_organize_export(
    coord: State<'_, Arc<OrganizeExportCoordinator>>,
) -> Result<(), String> {
    coord.request_cancel();
    Ok(())
}

/// 在系统文件管理器中打开已存在的目标目录
#[tauri::command]
pub async fn open_directory_in_explorer(path: String, app: AppHandle) -> Result<(), String> {
    let valid = ops::validate_target_dir(Path::new(&path))?;
    app.opener()
        .open_path(valid.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| format!("无法打开文件夹：{e}"))
}

// ───────────────────────── 照片库健康检查与自动重定位 ─────────────────────────

/// 读取照片库当前可用性摘要（纯 DB 读取，用于设置页卡片初始化）
#[tauri::command]
pub async fn get_library_health_summary(
    state: State<'_, AppState>,
) -> Result<LibraryHealthSummary, String> {
    relocate::get_library_health_summary(&state.pool)
        .await
        .map_err(|e| format!("读取照片库健康状态失败：{e}"))
}

/// 轻量校验全库原文件可用性（仅 `stat`，不读内容，绝不删除记录）
#[tauri::command]
pub async fn verify_library_availability(
    state: State<'_, AppState>,
) -> Result<LibraryAvailabilityReport, String> {
    relocate::verify_library_availability(&state.pool)
        .await
        .map_err(|e| format!("检查原文件可用性失败：{e}"))
}

/// 自动重定位 Dry-run 预览（递归库根，size 快筛 + BLAKE3 匹配，只读不改库不改盘）
#[tauri::command]
pub async fn preview_relocate_missing(
    state: State<'_, AppState>,
) -> Result<RelocatePreview, String> {
    relocate::preview_relocate_missing(&state.pool)
        .await
        .map_err(|e| format!("预览路径修复失败：{e}"))
}

/// 执行自动重定位（仅更新唯一 BLAKE3 匹配项，多义项保持待确认、找不到项标为 offline 绝不删除，并同步 FTS 索引）
#[tauri::command]
pub async fn apply_relocate_missing(
    app: AppHandle,
    state: State<'_, AppState>,
    lock: State<'_, ScanLock>,
) -> Result<RelocateApplyReport, String> {
    let report = relocate::apply_relocate_missing(&state.pool)
        .await
        .map_err(|e| format!("执行路径修复失败：{e}"))?;
    if !report.updated_ids.is_empty() {
        if let Err(e) = search::sync_photos_fts(&state.pool, Some(&report.updated_ids)).await {
            tracing::warn!("重定位后刷新 FTS 全量字段失败（不影响主库路径）: {e:#}");
        }
    }
    spawn_stale_thumb_check(app.clone(), state.pool.clone());
    // 若重定位使历史 HEIC 恢复在线且尚未生成缩略图，自动在后台补出缩略图
    if report.relocated_count > 0 || report.restored_online_count > 0 {
        spawn_background_heic_recovery(app, state.pool.clone(), lock.0.clone());
    }
    Ok(report)
}

/// 多义（同哈希多候选）人工确认落库：校验目标文件 BLAKE3 与库记录一致且无路径冲突后更新路径
#[tauri::command]
pub async fn resolve_ambiguous_relocate(
    photo_id: i64,
    chosen_path: String,
    app: AppHandle,
    state: State<'_, AppState>,
    lock: State<'_, ScanLock>,
) -> Result<ResolveAmbiguousResult, String> {
    let trimmed = chosen_path.trim();
    if trimmed.is_empty() {
        return Err("请选择有效的候选文件路径".into());
    }
    let result = relocate::resolve_ambiguous_relocate(&state.pool, photo_id, Path::new(trimmed))
        .await
        .map_err(|e| format!("人工确认路径失败：{e}"))?;
    if result.status == "updated" {
        if let Err(e) = search::sync_photos_fts(&state.pool, Some(&[photo_id])).await {
            tracing::warn!("人工确认路径后刷新 FTS 全量字段失败（不影响主库路径）: {e:#}");
        }
        spawn_stale_thumb_check(app.clone(), state.pool.clone());
        spawn_background_heic_recovery(app, state.pool.clone(), lock.0.clone());
    }
    Ok(result)
}

fn spawn_background_heic_recovery(
    app: AppHandle,
    pool: SqlitePool,
    scan_lock: Arc<AtomicBool>,
) {
    if !heic::is_codec_available() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let pending = match db::list_recoverable_heic_jobs(&pool).await {
            Ok(jobs) => jobs.len(),
            Err(_) => 0,
        };
        if pending == 0 {
            return;
        }
        if scan_lock.swap(true, Ordering::SeqCst) {
            return;
        }
        let _guard = ScanGuard::new(scan_lock);
        tracing::info!("重定位后检测到 {pending} 条在线 HEIC 待恢复，开始后台自动生成缩略图");
        if let Err(e) = run_heic_recovery(app, pool).await {
            tracing::warn!("重定位后后台恢复 HEIC 失败: {e}");
        }
    });
}

/// 列出所有标记为离线的照片记录
#[tauri::command]
pub async fn list_offline_photos(
    state: State<'_, AppState>,
) -> Result<Vec<RelocateMissingSample>, String> {
    relocate::list_offline_photos(&state.pool)
        .await
        .map_err(|e| format!("查询离线照片清单失败：{e}"))
}

/// 将离线照片记录导出为 UTF-8（含 BOM）CSV 清单
#[tauri::command]
pub async fn export_offline_photos_list(
    target_path: String,
    state: State<'_, AppState>,
) -> Result<OfflinePhotoExportReport, String> {
    let trimmed = target_path.trim();
    if trimmed.is_empty() {
        return Err("请选择有效的清单导出路径".into());
    }
    relocate::export_offline_photos_csv(&state.pool, Path::new(trimmed))
        .await
        .map_err(|e| format!("导出离线清单失败：{e}"))
}

/// 清理离线条目 Dry-run 预览：返回将被清理的离线记录条数、缓存文件数与字节数、前 20 条样例（只读，不修改任何数据）
#[tauri::command]
pub async fn preview_purge_offline(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<PurgeOfflinePreview, String> {
    let thumbs_dir = app.state::<Arc<AppPaths>>().thumbs_dir();
    relocate::preview_purge_offline(&state.pool, &thumbs_dir)
        .await
        .map_err(|e| format!("预览清理离线条目失败：{e}"))
}

/// 清理离线条目：严格仅删除 `file_status = 'offline'` 的库记录与 `thumbs` 目录内缓存，绝不删除任何用户原文件
#[tauri::command]
pub async fn purge_offline_photos(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<PurgeOfflineResult, String> {
    let thumbs_dir = app.state::<Arc<AppPaths>>().thumbs_dir();
    let result = relocate::purge_offline_photos(&state.pool, &thumbs_dir)
        .await
        .map_err(|e| format!("清理离线条目失败：{e}"))?;

    if !result.deleted_ids.is_empty() {
        if let Some(sem) = app.try_state::<Arc<SemanticIndexCoordinator>>() {
            sem.remove_photo_ids(&result.deleted_ids);
        }
        spawn_stale_thumb_check(app, state.pool.clone());
    }

    Ok(result)
}

// ───────────────────────── 数据与存储（便携模式） ─────────────────────────

/// 查询当前数据目录、运行模式（便携 / 用户配置）与只读回退状态
#[tauri::command]
pub async fn get_data_storage_info(
    paths: State<'_, Arc<AppPaths>>,
) -> Result<DataStorageInfo, String> {
    Ok(paths.to_storage_info())
}

/// 从「用户配置」模式转为「便携」模式：完整复制当前库与缓存到 `exe目录/data\` 并写入 `portable.flag`，绝不删除或修改原库
#[tauri::command]
pub async fn convert_to_portable_mode(
    state: State<'_, AppState>,
    paths: State<'_, Arc<AppPaths>>,
    lock: State<'_, ScanLock>,
) -> Result<ConvertToPortableReport, String> {
    if lock.0.swap(true, Ordering::SeqCst) {
        return Err("当前有导入或扫描任务进行中，请等待完成后再转为便携模式".into());
    }
    let _guard = ScanGuard::new(lock.0.clone());
    paths::convert_profile_to_portable(&state.pool, paths.inner())
        .await
        .map_err(|e| format!("转为便携模式失败：{e}"))
}
