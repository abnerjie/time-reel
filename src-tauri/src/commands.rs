//! Tauri IPC 命令入口：参数校验 + 编排，业务逻辑在 db/scanner

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::db;
use crate::models::{LibraryStats, PhotoDetail, PhotoSummary, ScanProgress, ScanResult};
use crate::scanner;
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

#[derive(Debug, Clone, Serialize)]
struct ThumbProgress {
    total: usize,
    done: usize,
    current: String,
}

#[derive(Debug, Clone, Serialize)]
struct ThumbComplete {
    rebuilt: usize,
    failed: usize,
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
) -> Result<(), String> {
    let root = PathBuf::from(&path);
    if !root.is_dir() {
        return Err(format!("目录不存在或不可读: {path}"));
    }
    if lock.0.swap(true, Ordering::SeqCst) {
        return Err("已有扫描任务进行中".into());
    }

    db::set_setting(&state.pool, "library_path", &path)
        .await
        .map_err(|e| e.to_string())?;

    let pool = state.pool.clone();
    let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let lock2 = lock.0.clone();

    tauri::async_runtime::spawn(async move {
        let _guard = ScanGuard(lock2);

        let existing: HashSet<String> =
            match sqlx::query_scalar::<_, String>("SELECT content_hash FROM photos")
                .fetch_all(&pool)
                .await
            {
                Ok(v) => v.into_iter().collect(),
                Err(e) => {
                    let _ = app.emit("scan://complete", err_result(e.to_string()));
                    return;
                }
            };

        let app2 = app.clone();
        let outcome = tauri::async_runtime::spawn_blocking(move || {
            let thumbs_dir = app_data.join("thumbs");
            scanner::scan_dir(&root, &thumbs_dir, &existing, move |p: ScanProgress| {
                let _ = app2.emit("scan://progress", p);
            })
        })
        .await;

        let outcome = match outcome {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => {
                let _ = app.emit("scan://complete", err_result(e.to_string()));
                return;
            }
            Err(e) => {
                let _ = app.emit("scan://complete", err_result(e.to_string()));
                return;
            }
        };

        if let Err(e) = insert_photos(&pool, &outcome.photos).await {
            let _ = app.emit("scan://complete", err_result(e.to_string()));
            return;
        }
        let _ = db::set_setting(&pool, "video_skipped", &outcome.video_skipped.to_string()).await;
        for f in &outcome.failed_files {
            tracing::warn!("解码失败，已跳过: {f}");
        }
        let _ = app.emit("scan://complete", outcome.result);
    });

    Ok(())
}

fn err_result(_msg: String) -> ScanResult {
    ScanResult {
        imported: 0,
        skipped_duplicate: 0,
        unsupported: 0,
        failed: 1,
        elapsed_ms: 0,
    }
}

async fn insert_photos(pool: &SqlitePool, photos: &[scanner::NewPhoto]) -> anyhow::Result<()> {
    db::insert_photos(pool, photos).await
}

/// 批量重建库中所有可解码照片的缩略图/预览图，返回 (重建成功数, 失败数)
pub async fn run_thumb_rebuild(app: AppHandle, pool: SqlitePool) -> Result<(usize, usize), String> {
    let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let thumbs_dir = app_data.join("thumbs");

    let jobs = db::list_thumb_jobs(&pool)
        .await
        .map_err(|e| e.to_string())?;
    let total = jobs.len();
    let mut rebuilt = 0usize;
    let mut failed = 0usize;

    for (i, job) in jobs.into_iter().enumerate() {
        let current = Path::new(&job.file_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| job.file_path.clone());

        let file_path = PathBuf::from(&job.file_path);
        let thumbs_dir_clone = thumbs_dir.clone();
        let content_hash = job.content_hash.clone();

        let res = tauri::async_runtime::spawn_blocking(move || {
            scanner::regenerate_thumbs(&file_path, &thumbs_dir_clone, &content_hash)
        })
        .await;

        match res {
            Ok(Ok((thumb, preview))) => {
                match db::update_thumb_paths(&pool, job.id, &thumb, &preview).await {
                    Ok(()) => rebuilt += 1,
                    Err(e) => {
                        tracing::warn!("更新缩略图路径失败 id={}: {e:#}", job.id);
                        failed += 1;
                    }
                }
            }
            Ok(Err(e)) => {
                tracing::warn!("重建缩略图失败 {}: {e:#}", job.file_path);
                failed += 1;
            }
            Err(e) => {
                tracing::warn!("重建缩略图任务异常 {}: {e}", job.file_path);
                failed += 1;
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

    db::set_setting(&pool, "thumb_version", &scanner::THUMB_VERSION.to_string())
        .await
        .map_err(|e| e.to_string())?;

    let _ = app.emit("thumbs://complete", ThumbComplete { rebuilt, failed });
    tracing::info!(
        "缩略图重建完成: rebuilt={rebuilt}, failed={failed}, version={}",
        scanner::THUMB_VERSION
    );

    Ok((rebuilt, failed))
}

#[tauri::command]
pub async fn rebuild_thumbnails(
    app: AppHandle,
    state: State<'_, AppState>,
    lock: State<'_, ScanLock>,
) -> Result<(), String> {
    if lock.0.swap(true, Ordering::SeqCst) {
        return Err("已有任务进行中".into());
    }
    let guard = ScanGuard::new(lock.0.clone());

    let ver = db::get_setting(&state.pool, "thumb_version")
        .await
        .map_err(|e| e.to_string())?;
    if is_thumb_version_current(ver.as_deref()) {
        return Ok(());
    }

    let pool = state.pool.clone();
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        if let Err(e) = run_thumb_rebuild(app, pool).await {
            tracing::warn!("缩略图重建失败: {e}");
        }
    });

    Ok(())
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
pub async fn list_filmstrip(state: State<'_, AppState>) -> Result<Vec<PhotoSummary>, String> {
    db::list_filmstrip(&state.pool).await.map_err(|e| e.to_string())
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
    db::get_setting(&state.pool, "library_path")
        .await
        .map_err(|e| e.to_string())
}
