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
mod paths;
mod relocate;
mod scanner;
mod search;
mod thumbs;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::{Emitter, Manager};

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
            let profile_dir = app.path().app_data_dir()?;
            let app_paths = Arc::new(paths::AppPaths::resolve_runtime(&profile_dir)?);
            tracing::info!("{}", app_paths.format_startup_log_line());
            if let Some(reason) = &app_paths.fallback_reason {
                tracing::warn!("portable mode fallback: {reason}");
            }
            app_paths.append_startup_log();

            // 允许 asset:// 协议读取当前数据目录（涵盖便携 data\thumbs、data\faces 与 TIMEREEL_DATA_DIR）
            if let Err(e) = app
                .asset_protocol_scope()
                .allow_directory(app_paths.data_root(), true)
            {
                tracing::warn!(
                    "注册数据目录 asset 协议白名单失败 ({}): {e}",
                    app_paths.data_root().display()
                );
            }

            let db_path = app_paths.db_path();
            let pool = tauri::async_runtime::block_on(db::init(&db_path))?;
            match tauri::async_runtime::block_on(paths::reanchor_db_cache_paths(
                &pool,
                &app_paths.thumbs_dir(),
                &app_paths.faces_dir(),
            )) {
                Ok(n) if n > 0 => {
                    tracing::info!("已将 {n} 条缩略图/头像缓存路径重锚定至当前数据目录");
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("重锚定缓存路径失败（不影响正常启动）: {e:#}");
                }
            }

            let scan_lock = Arc::new(AtomicBool::new(false));
            let auto_tag_coord = Arc::new(commands::AutoTagCoordinator::new());
            let resource_dir = app.path().resource_dir().ok();
            let semantic_paths = search::ModelSearchPaths::from_runtime(
                app_paths.exe_dir.as_deref(),
                resource_dir.as_deref(),
                app_paths.data_root(),
            );
            let semantic_coord = Arc::new(search::SemanticIndexCoordinator::new(semantic_paths));

            app.manage(app_paths.clone());
            app.manage(AppState { pool: pool.clone() });
            app.manage(commands::ScanLock(scan_lock.clone()));
            app.manage(auto_tag_coord.clone());
            app.manage(Arc::new(face_scan::FaceScanCoordinator::new()));
            app.manage(semantic_coord.clone());
            app.manage(Arc::new(organize::OrganizeExportCoordinator::new()));
            tracing::info!("database ready at {}", db_path.display());

            // 按配置创建主窗口：便携模式下将 WebView2 数据目录也收敛到 <data_root>/webview2
            if let Some(win_cfg) = app.config().app.windows.first() {
                let mut builder = tauri::WebviewWindowBuilder::from_config(app.handle(), win_cfg)?;
                if app_paths.is_portable() {
                    let webview_dir = app_paths.webview_data_dir();
                    tracing::info!("webview data_directory={}", webview_dir.display());
                    builder = builder.data_directory(webview_dir);
                }
                builder.build()?;
            }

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

            // 启动后异步执行一次轻量文件可用性校验（仅 stat，不读内容、不阻塞启动）
            let pool_for_health = pool.clone();
            let handle_for_health = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                match relocate::verify_library_availability(&pool_for_health).await {
                    Ok(report) => {
                        if report.newly_marked_offline > 0 || report.newly_restored_online > 0 {
                            tracing::info!(
                                "启动可用性校验完成：total={} online={} offline={} (+offline={} +online={}) {}ms",
                                report.total_photos,
                                report.online_count,
                                report.offline_count,
                                report.newly_marked_offline,
                                report.newly_restored_online,
                                report.elapsed_ms
                            );
                            let _ = handle_for_health.emit("library://availability-updated", report);
                        }
                    }
                    Err(e) => {
                        tracing::warn!("启动可用性校验失败（不影响正常使用）: {e:#}");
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

                let stale_summary = if photo_count > 0 {
                    match thumbs::inspect_stale_thumbnails(&pool).await {
                        Ok(ins) => {
                            if ins.summary.stale_count > 0 {
                                tracing::info!(
                                    "启动检测到陈旧缩略图: stale={}, rebuildable={}, missing_source={}",
                                    ins.summary.stale_count,
                                    ins.summary.rebuildable_count,
                                    ins.summary.missing_source_count
                                );
                            }
                            let _ = handle.emit("thumbs://stale-detected", ins.summary.clone());
                            ins.summary
                        }
                        Err(e) => {
                            tracing::warn!("启动检测陈旧缩略图失败（不影响正常使用）: {e:#}");
                            models::ThumbStaleSummary::default()
                        }
                    }
                } else {
                    models::ThumbStaleSummary::default()
                };

                // 老库大版本首次升级时自动后台重建（仅当存在可重建项，源文件缺失项绝不反复重试）
                let need_thumb_upgrade = photo_count > 0
                    && !commands::is_thumb_version_current(ver.as_deref())
                    && stale_summary.rebuildable_count > 0;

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
                        "检测到老库缩略图版本需升级（陈旧 {} 张，可重建 {} 张，缺失 {} 张），开始后台重建",
                        stale_summary.stale_count,
                        stale_summary.rebuildable_count,
                        stale_summary.missing_source_count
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
                        Ok(res) if res.rebuilt > 0 => {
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
            commands::inspect_stale_thumbnails,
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
            commands::get_library_health_summary,
            commands::verify_library_availability,
            commands::preview_relocate_missing,
            commands::apply_relocate_missing,
            commands::resolve_ambiguous_relocate,
            commands::list_offline_photos,
            commands::export_offline_photos_list,
            commands::preview_purge_offline,
            commands::purge_offline_photos,
            commands::get_data_storage_info,
            commands::convert_to_portable_mode,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Time Reel");
}
