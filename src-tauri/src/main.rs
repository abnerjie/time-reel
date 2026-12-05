#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod db;
mod models;
mod scanner;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::Manager;

pub struct AppState {
    pub pool: sqlx::SqlitePool,
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "time_reel=info".into()),
        )
        .init();

    tauri::Builder::default()
        .setup(|app| {
            let app_data = app.path().app_data_dir()?;
            std::fs::create_dir_all(&app_data)?;
            let db_path = app_data.join("time-reel.db");
            let pool = tauri::async_runtime::block_on(db::init(&db_path))?;
            let scan_lock = Arc::new(AtomicBool::new(false));
            app.manage(AppState { pool: pool.clone() });
            app.manage(commands::ScanLock(scan_lock.clone()));
            tracing::info!("database ready at {}", db_path.display());

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let ver = match db::get_setting(&pool, "thumb_version").await {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!("读取 thumb_version 失败: {e:#}");
                        return;
                    }
                };
                if commands::is_thumb_version_current(ver.as_deref()) {
                    return;
                }
                let photo_count = match db::get_stats(&pool).await {
                    Ok(s) => s.photo_count,
                    Err(e) => {
                        tracing::warn!("读取库统计失败: {e:#}");
                        return;
                    }
                };
                if photo_count <= 0 {
                    return;
                }
                if scan_lock.swap(true, Ordering::SeqCst) {
                    tracing::info!("已有任务进行中，跳过启动自动重建缩略图");
                    return;
                }
                let _guard = commands::ScanGuard::new(scan_lock);
                tracing::info!(
                    "检测到老库缩略图版本需升级（共 {photo_count} 条记录），开始后台重建"
                );
                if let Err(e) = commands::run_thumb_rebuild(handle, pool).await {
                    tracing::warn!("后台自动重建缩略图失败: {e}");
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::scan_library,
            commands::rebuild_thumbnails,
            commands::list_photos,
            commands::list_filmstrip,
            commands::get_photo,
            commands::get_stats,
            commands::toggle_favorite,
            commands::get_library_path,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Time Reel");
}
