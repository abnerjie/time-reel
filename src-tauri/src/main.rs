#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auto_tag;
mod commands;
mod db;
mod face;
mod face_cluster;
mod face_db;
mod face_scan;
mod geocode;
mod heic;
mod models;
mod ops;
mod organize;
mod scanner;
mod search;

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
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let app_data = app.path().app_data_dir()?;
            std::fs::create_dir_all(&app_data)?;
            let db_path = app_data.join("time-reel.db");
            let pool = tauri::async_runtime::block_on(db::init(&db_path))?;
            let scan_lock = Arc::new(AtomicBool::new(false));
            let auto_tag_coord = Arc::new(commands::AutoTagCoordinator::new());
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let resource_dir = app.path().resource_dir().ok();
            let semantic_paths = search::ModelSearchPaths::from_runtime(
                exe_dir.as_deref(),
                resource_dir.as_deref(),
                &app_data,
            );
            let semantic_coord = Arc::new(search::SemanticIndexCoordinator::new(semantic_paths));

            app.manage(AppState { pool: pool.clone() });
            app.manage(commands::ScanLock(scan_lock.clone()));
            app.manage(auto_tag_coord.clone());
            app.manage(Arc::new(face_scan::FaceScanCoordinator::new()));
            app.manage(semantic_coord.clone());
            app.manage(Arc::new(organize::OrganizeExportCoordinator::new()));
            tracing::info!("database ready at {}", db_path.display());

            // 启动时后台校验离线语义模型完整性（字节数 + BLAKE3）；缺失或损坏自动关闭语义通道，绝不阻断启动
            let semantic_for_startup = semantic_coord.clone();
            tauri::async_runtime::spawn(async move {
                match tauri::async_runtime::spawn_blocking(move || {
                    semantic_for_startup.refresh_model_verification()
                })
                .await
                {
                    Ok(res) if res.is_ready() => {
                        tracing::info!(
                            "semantic model verified ready: source={:?} dir={:?}",
                            res.source,
                            res.active_dir
                        );
                    }
                    Ok(res) => {
                        tracing::warn!(
                            "semantic model unavailable (semantic channel disabled; structured/FTS5 unaffected): state={:?} err={:?}",
                            res.state,
                            res.error
                        );
                    }
                    Err(e) => {
                        tracing::warn!("semantic model startup verification failed: {e}");
                    }
                }
            });

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let ver = match db::get_setting(&pool, "thumb_version").await {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!("读取 thumb_version 失败: {e:#}");
                        None
                    }
                };
                let photo_count = match db::get_stats(&pool).await {
                    Ok(s) => s.photo_count,
                    Err(e) => {
                        tracing::warn!("读取库统计失败: {e:#}");
                        return;
                    }
                };
                let need_thumb_upgrade =
                    photo_count > 0 && !commands::is_thumb_version_current(ver.as_deref());

                let pending_heic_count = match db::list_recoverable_heic_jobs(&pool).await {
                    Ok(jobs) => jobs.len(),
                    Err(e) => {
                        tracing::warn!("查询待恢复 HEIC 记录失败: {e:#}");
                        0
                    }
                };
                let need_heic_recovery = if pending_heic_count > 0 {
                    if heic::is_codec_available() {
                        true
                    } else {
                        tracing::warn!(
                            "库中有 {pending_heic_count} 条历史 HEIC 记录，但当前系统未安装 HEIF 图像扩展，跳过启动自动恢复"
                        );
                        false
                    }
                } else {
                    false
                };

                if !need_thumb_upgrade && !need_heic_recovery {
                    return;
                }
                if scan_lock.swap(true, Ordering::SeqCst) {
                    tracing::info!("已有任务进行中，跳过启动后台缩略图维护");
                    return;
                }
                let _guard = commands::ScanGuard::new(scan_lock);

                if need_thumb_upgrade {
                    tracing::info!(
                        "检测到老库缩略图版本需升级（共 {photo_count} 条记录），开始后台重建"
                    );
                    if let Err(e) = commands::run_thumb_rebuild(handle.clone(), pool.clone()).await
                    {
                        tracing::warn!("后台自动重建缩略图失败: {e}");
                    }
                }
                if need_heic_recovery {
                    tracing::info!(
                        "检测到 {pending_heic_count} 条历史 HEIC 记录待恢复，开始后台自动生成缩略图与补全 EXIF"
                    );
                    match commands::run_heic_recovery(handle.clone(), pool.clone()).await {
                        Ok((recovered, _)) if recovered > 0 => {
                            commands::spawn_background_auto_tag(
                                handle,
                                pool,
                                auto_tag_coord,
                                "heic_recovery",
                            );
                        }
                        Ok(_) => {}
                        Err(e) => {
                            tracing::warn!("后台自动恢复 HEIC 失败: {e}");
                        }
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::scan_library,
            commands::import_folder,
            commands::rescan_all_folders,
            commands::list_library_folders,
            commands::rebuild_thumbnails,
            commands::list_photos,
            commands::get_photo,
            commands::get_stats,
            commands::toggle_favorite,
            commands::get_library_path,
            commands::open_photo_file,
            commands::reveal_photo_in_folder,
            commands::copy_photos_to_clipboard,
            commands::set_favorites,
            commands::inspect_transfer_conflicts,
            commands::copy_photos_to_dir,
            commands::move_photos_to_dir,
            commands::trash_photos,
            commands::list_tags_with_counts,
            commands::photos_by_tag,
            commands::add_tag_to_photos,
            commands::remove_tag_from_photos,
            commands::rename_tag,
            commands::delete_tag,
            commands::tags_for_photo,
            commands::auto_tag_library,
            commands::list_places,
            commands::get_face_scan_status,
            commands::start_face_scan,
            commands::cancel_face_scan,
            commands::list_people,
            commands::get_person,
            commands::photos_by_person,
            commands::rename_person,
            commands::merge_people,
            commands::add_tag_to_person_photos,
            commands::parse_search_query,
            commands::search_photos,
            commands::get_search_index_status,
            commands::start_search_index,
            commands::pause_search_index,
            commands::cancel_search_index,
            commands::download_search_models,
            commands::update_search_settings,
            commands::get_search_suggestions,
            commands::list_search_history,
            commands::list_person_aliases,
            commands::upsert_person_alias,
            commands::delete_person_alias,
            commands::preview_organize_export,
            commands::start_organize_export,
            commands::cancel_organize_export,
            commands::open_directory_in_explorer,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Time Reel");
}
