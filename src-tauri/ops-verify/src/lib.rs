//! Linux 独立验证入口：直接编译并测试真实 crate 中的 `models.rs`、`organize.rs`、`relocate.rs`、`heic.rs`、`scanner.rs`
//! 不复制业务代码、不依赖 `tauri` / `webkit2gtk`。

#[path = "../../src/heic.rs"]
pub mod heic;

#[path = "../../src/models.rs"]
pub mod models;

#[path = "../../src/organize.rs"]
pub mod organize;

#[path = "../../src/paths.rs"]
pub mod paths;

#[path = "../../src/relocate.rs"]
pub mod relocate;

#[path = "../../src/scanner.rs"]
pub mod scanner;

#[path = "../../src/thumbs.rs"]
pub mod thumbs;

/// 为 `face_db.rs` / `face_cluster.rs` 提供纯字节向量辅助（避免引入 `tract-onnx`）
pub mod face {
    pub fn dot(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    pub fn l2_normalize(v: &[f32]) -> Vec<f32> {
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            v.iter().map(|x| x / norm).collect()
        } else {
            v.to_vec()
        }
    }

    pub fn embedding_to_blob(v: &[f32]) -> Vec<u8> {
        let mut out = Vec::with_capacity(v.len() * 4);
        for x in v {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out
    }

    pub fn blob_to_embedding(b: &[u8]) -> Vec<f32> {
        b.chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    }
}

/// 为 `face_db.rs` 提供最小 `db` 桥接（避免引入 `geocode`/`reqwest`）
pub mod db {
    use sqlx::{Row, SqlitePool};

    use crate::models::PhotoSummary;

    pub async fn get_setting(pool: &SqlitePool, key: &str) -> anyhow::Result<Option<String>> {
        let v: Option<String> =
            sqlx::query_scalar("SELECT value FROM user_settings WHERE key = ?")
                .bind(key)
                .fetch_optional(pool)
                .await?;
        Ok(v)
    }

    pub(crate) fn row_to_summary(r: &sqlx::sqlite::SqliteRow) -> PhotoSummary {
        PhotoSummary {
            id: r.get("id"),
            file_path: r.get("file_path"),
            file_name: r.get("file_name"),
            width: r.get("width"),
            height: r.get("height"),
            taken_at: r.get("taken_at"),
            thumb_path: r.get("thumb_path"),
            decode_status: r.get("decode_status"),
            is_favorite: r.get::<i64, _>("is_favorite") != 0,
            file_status: r
                .try_get::<String, _>("file_status")
                .unwrap_or_else(|_| "ok".to_string()),
            decode_error: r
                .try_get::<Option<String>, _>("decode_error")
                .ok()
                .flatten(),
        }
    }
}

#[path = "../../src/face_cluster.rs"]
pub mod face_cluster;

#[path = "../../src/face_db.rs"]
pub mod face_db;

#[path = "../../src/search"]
pub mod search {
    pub mod types;
    pub mod parser;
    pub mod fts;
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use sqlx::Row;

    use crate::models::{ConflictPolicy, OrganizeMode, OrganizeRequest, OrganizeSource};
    use crate::organize::{
        build_organize_plan_from_db, classify_tag_for_export, execute_organize_plan,
        is_same_or_inside_dir, plan_organize_export, render_relative_dir, sanitize_path_segment,
        update_photo_location_in_db, validate_export_target_root, validate_template,
        ExecuteOptions, OrganizePhotoRecord, OrganizeRenderContext, OrganizeTagInfo,
    };

    static DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "time-reel-ops-verify-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn make_photo(
        id: i64,
        path: &Path,
        taken_at: Option<i64>,
        tags: Vec<(i64, &str, &str)>,
    ) -> OrganizePhotoRecord {
        let size = fs::metadata(path).map(|m| m.len() as i64).unwrap_or(1024);
        let file_name = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        OrganizePhotoRecord {
            id,
            file_path: path.to_string_lossy().into_owned(),
            file_name,
            file_size: size,
            format: "jpg".into(),
            decode_status: "ok".into(),
            taken_at,
            camera_make: Some("Canon".into()),
            camera_model: Some("EOS R5".into()),
            tags: tags
                .into_iter()
                .map(|(tid, name, kind)| OrganizeTagInfo {
                    id: tid,
                    name: name.into(),
                    kind: kind.into(),
                })
                .collect(),
            people: vec!["小明".into()],
        }
    }

    #[test]
    fn template_validation_and_rendering_and_sanitization() {
        // 合法模板
        assert!(validate_template("<分类>/<标签>/").is_ok());
        assert!(validate_template("<年>/<月>/").is_ok());
        assert!(validate_template("<分类>/<标签>/<年>-<月>/").is_ok());
        assert!(validate_template("精选/<地点>/<相机>/<人物>").is_ok());

        // 非法模板拦截
        assert!(validate_template("").is_err());
        assert!(validate_template("   /  ").is_err());
        assert!(validate_template("/abs/path").is_err());
        assert!(validate_template("C:\\Users\\export").is_err());
        assert!(validate_template("../escape/<标签>").is_err());
        assert!(validate_template("<分类>/<未知占位符>").is_err());
        assert!(validate_template("<分类/<标签>").is_err());
        assert!(validate_template("<分类>>").is_err());

        // 路径段清洗（非法字符、Windows 保留名、尾点）
        assert_eq!(sanitize_path_segment("香港:香港島?*/\\"), "香港_香港島____");
        assert_eq!(sanitize_path_segment("CON"), "CON_");
        assert_eq!(sanitize_path_segment("aux.txt"), "aux.txt_");
        assert_eq!(sanitize_path_segment(".."), "未命名");
        assert_eq!(sanitize_path_segment("abc..."), "abc");

        // 标签分类映射
        assert_eq!(
            classify_tag_for_export("相机:Apple", "auto"),
            ("相机", "Apple".into())
        );
        assert_eq!(
            classify_tag_for_export("地点:香港·香港島", "auto"),
            ("地点", "香港·香港島".into())
        );
        assert_eq!(classify_tag_for_export("截图", "system"), ("场景", "截图".into()));
        assert_eq!(
            classify_tag_for_export("我的旅行", "custom"),
            ("我的标签", "我的旅行".into())
        );

        // 模板渲染（有时间与无时间）
        let base = temp_dir("tpl");
        let p_file = base.join("IMG_001.jpg");
        fs::write(&p_file, b"hello").unwrap();
        let photo = make_photo(
            1,
            &p_file,
            Some(1755259200), // 2025-08-15 UTC
            vec![
                (10, "相机:Apple", "auto"),
                (11, "地点:香港·香港島", "auto"),
                (12, "截图", "system"),
            ],
        );
        let ctx_camera = OrganizeRenderContext {
            preferred_tag_ids: vec![10],
            ..Default::default()
        };
        let rel = render_relative_dir("<分类>/<标签>/", &photo, &ctx_camera).unwrap();
        assert_eq!(rel, PathBuf::from("相机").join("Apple"));

        let mut no_date_photo = photo.clone();
        no_date_photo.taken_at = None;
        let rel_no_date =
            render_relative_dir("<分类>/<标签>/<年>-<月>/", &no_date_photo, &ctx_camera).unwrap();
        assert_eq!(rel_no_date, PathBuf::from("相机").join("Apple").join("未知时间"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn target_dir_inside_library_is_rejected_and_sibling_is_allowed() {
        let base = temp_dir("lib-guard");
        let lib_dir = base.join("library");
        let inside_dir = lib_dir.join("export_sub");
        let sibling_dir = base.join("library_export");
        fs::create_dir_all(&inside_dir).unwrap();
        fs::create_dir_all(&sibling_dir).unwrap();

        let libs = vec![lib_dir.to_string_lossy().into_owned()];

        // 等于库目录或位于库目录内部 → 拒绝
        assert!(validate_export_target_root(&lib_dir, &libs).is_err());
        assert!(validate_export_target_root(&inside_dir, &libs).is_err());

        // 同前缀但平级的目录 → 允许
        assert!(validate_export_target_root(&sibling_dir, &libs).is_ok());

        // Windows 风格路径大小写与分隔符边界检测
        assert!(is_same_or_inside_dir(
            Path::new(r"d:\照片\导出\2026"),
            Path::new(r"D:\Photos")
        ));
        assert!(!is_same_or_inside_dir(
            Path::new(r"D:\Photos导出"),
            Path::new(r"D:\Photos")
        ));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn preview_counts_skips_conflicts_and_bytes_without_touching_disk() {
        let base = temp_dir("preview");
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let f_ok = src_dir.join("ok.jpg");
        let f_dup = src_dir.join("dup.jpg");
        let f_missing = src_dir.join("missing.jpg");
        let f_failed = src_dir.join("broken.jpg");
        let f_video = src_dir.join("clip.mp4");

        fs::write(&f_ok, vec![1u8; 100]).unwrap();
        fs::write(&f_dup, vec![2u8; 250]).unwrap();
        fs::write(&f_failed, vec![3u8; 50]).unwrap();
        fs::write(&f_video, vec![4u8; 500]).unwrap();

        // 目标目录已有同名冲突文件
        let conflict_dir = dst_dir.join("相机").join("Canon");
        fs::create_dir_all(&conflict_dir).unwrap();
        fs::write(conflict_dir.join("dup.jpg"), b"OLD").unwrap();

        let mut p_failed = make_photo(3, &f_failed, None, vec![(1, "相机:Canon", "auto")]);
        p_failed.decode_status = "failed".into();
        let mut p_video = make_photo(4, &f_video, None, vec![(1, "相机:Canon", "auto")]);
        p_video.format = "mp4".into();

        let photos = vec![
            make_photo(1, &f_ok, None, vec![(1, "相机:Canon", "auto")]),
            make_photo(2, &f_dup, None, vec![(1, "相机:Canon", "auto")]),
            make_photo(5, &f_missing, None, vec![(1, "相机:Canon", "auto")]),
            p_failed,
            p_video,
        ];
        let ctx = OrganizeRenderContext {
            preferred_tag_ids: vec![1],
            ..Default::default()
        };

        // Rename 策略：写入 2 张（其中 1 张重命名），跳过 3 张（视频1 + 解码失败1 + 缺失1），总字节 350
        let plan_rename = plan_organize_export(
            &photos,
            &ctx,
            &dst_dir,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/",
            ConflictPolicy::Rename,
        )
        .unwrap();
        let p = &plan_rename.preview;
        assert_eq!(p.total_photos, 5);
        assert_eq!(p.will_write_count, 2);
        assert_eq!(p.will_rename_count, 1);
        assert_eq!(p.conflict_count, 1);
        assert_eq!(p.skipped_count, 3);
        assert_eq!(p.skip_breakdown.video, 1);
        assert_eq!(p.skip_breakdown.decode_failed, 1);
        assert_eq!(p.skip_breakdown.missing, 1);
        assert_eq!(p.total_bytes, 350);
        // Dry-run 绝不写入 ok.jpg 或 dup (1).jpg
        assert!(!conflict_dir.join("ok.jpg").exists());
        assert!(!conflict_dir.join("dup (1).jpg").exists());

        // Skip 策略：只写 1 张（100 bytes），conflict_skip = 1
        let plan_skip = plan_organize_export(
            &photos,
            &ctx,
            &dst_dir,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/",
            ConflictPolicy::Skip,
        )
        .unwrap();
        assert_eq!(plan_skip.preview.will_write_count, 1);
        assert_eq!(plan_skip.preview.skip_breakdown.conflict_skip, 1);
        assert_eq!(plan_skip.preview.total_bytes, 100);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn move_cross_device_fallback_and_db_failure_rollback_and_cancel() {
        let base = temp_dir("rollback");
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src_a = src_dir.join("a.jpg");
        let src_b = src_dir.join("b.jpg");
        fs::write(&src_a, b"PHOTO_A_BYTES").unwrap();
        fs::write(&src_b, b"PHOTO_B_BYTES").unwrap();

        // 目标已有旧版 b.jpg，测试 Overwrite 模式 DB 失败时连旧目标也能完整恢复
        let target_cat = dst_dir.join("场景").join("截图");
        fs::create_dir_all(&target_cat).unwrap();
        let old_b = target_cat.join("b.jpg");
        fs::write(&old_b, b"OLD_TARGET_B").unwrap();

        let photos = vec![
            make_photo(1, &src_a, None, vec![(2, "截图", "system")]),
            make_photo(2, &src_b, None, vec![(2, "截图", "system")]),
        ];
        let ctx = OrganizeRenderContext {
            preferred_tag_ids: vec![2],
            ..Default::default()
        };

        let plan = plan_organize_export(
            &photos,
            &ctx,
            &dst_dir,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Move,
            "<分类>/<标签>/",
            ConflictPolicy::Overwrite,
        )
        .unwrap();

        let cancel = AtomicBool::new(false);
        // 强制禁用 hard_link 以验证跨盘 copy+校验+删源 路径；第 2 张模拟 DB 更新失败
        let report = execute_organize_plan(
            &plan,
            &cancel,
            ExecuteOptions {
                allow_hard_link: false,
            },
            |_| {},
            |photo_id, _new_path, _new_name| {
                if photo_id == 2 {
                    Err("模拟 UNIQUE 约束冲突".into())
                } else {
                    Ok(())
                }
            },
        );

        assert_eq!(report.status, "done");
        assert_eq!(report.succeeded, 1);
        assert_eq!(report.failed, 1);
        assert_eq!(report.failures.len(), 1);
        assert!(report.failures[0].reason.contains("已自动恢复原文件位置"));

        // 第 1 张已成功移动
        assert!(!src_a.exists());
        assert_eq!(fs::read(target_cat.join("a.jpg")).unwrap(), b"PHOTO_A_BYTES");

        // 第 2 张因 DB 失败已完整回滚：源文件完好，目标旧文件也完好，且无残留临时文件
        assert!(src_b.exists());
        assert_eq!(fs::read(&src_b).unwrap(), b"PHOTO_B_BYTES");
        assert_eq!(fs::read(&old_b).unwrap(), b"OLD_TARGET_B");
        let leftovers: Vec<_> = fs::read_dir(&target_cat)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".tr-"))
            .collect();
        assert!(leftovers.is_empty(), "不应残留任何临时文件: {leftovers:?}");

        // 验证取消标志生效
        let src_c = src_dir.join("c.jpg");
        let src_d = src_dir.join("d.jpg");
        fs::write(&src_c, b"C").unwrap();
        fs::write(&src_d, b"D").unwrap();
        let cancel_photos = vec![
            make_photo(3, &src_c, None, vec![(2, "截图", "system")]),
            make_photo(4, &src_d, None, vec![(2, "截图", "system")]),
        ];
        let cancel_plan = plan_organize_export(
            &cancel_photos,
            &ctx,
            &dst_dir,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/",
            ConflictPolicy::Rename,
        )
        .unwrap();
        let cancel_flag = AtomicBool::new(false);
        let cancel_report = execute_organize_plan(
            &cancel_plan,
            &cancel_flag,
            ExecuteOptions::default(),
            |p| {
                if p.done >= 1 {
                    cancel_flag.store(true, Ordering::Relaxed);
                }
            },
            |_, _, _| Ok(()),
        );
        assert_eq!(cancel_report.status, "cancelled");
        assert_eq!(cancel_report.succeeded, 1);
        assert!(target_cat.join("c.jpg").exists());
        assert!(!target_cat.join("d.jpg").exists());

        let _ = fs::remove_dir_all(&base);
    }

    /// 基于真实 fixture (`<TIME_REEL_FIXTURES_DIR>/tr-919.db`) 的全链路测试：
    /// 造 8 个真实临时文件并映射到临时副本 DB →
    /// 1) 复制到 `<分类>/<标签>/` 校验目录结构与字节内容完全一致
    /// 2) 测试同名冲突三种策略（skip / overwrite / rename）
    /// 3) 测试目标目录位于照片库内部被拦截拒绝
    /// 4) 测试移动模式（跨盘回退路径）校验源文件移走、目标内容一致、DB `file_path` 已同步更新
    #[tokio::test]
    async fn real_fixture_tr_919_end_to_end_copy_conflicts_guard_and_move() {
        let fixtures_dir = std::env::var("TIME_REEL_FIXTURES_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("agent-handoff/fixtures"));
        let fixture_db_path = fixtures_dir.join("tr-919.db");
        if !fixture_db_path.exists() {
            eprintln!("跳过：未找到 fixture 数据库 tr-919.db（用 TIME_REEL_FIXTURES_DIR 指定）");
            return;
        }
        let fixture_db = fixture_db_path.as_path();

        let base = temp_dir("fixture-e2e");
        let work_db = base.join("tr-919-copy.db");
        fs::copy(fixture_db, &work_db).expect("copy fixture db");

        let fake_lib = base.join("mock_library");
        let export_copy = base.join("export_copy");
        let export_move = base.join("export_move");
        let inside_lib = fake_lib.join("nested_export");
        fs::create_dir_all(&fake_lib).unwrap();
        fs::create_dir_all(&export_copy).unwrap();
        fs::create_dir_all(&export_move).unwrap();
        fs::create_dir_all(&inside_lib).unwrap();

        let opts = SqliteConnectOptions::new()
            .filename(&work_db)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("open work db");

        // 把库目录更新为我们的临时 mock_library
        sqlx::query("DELETE FROM library_folders")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO library_folders (path, added_at, last_scanned_at, video_skipped) VALUES (?, 1, 1, 0)",
        )
        .bind(fake_lib.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("DELETE FROM user_settings WHERE key = 'library_path'")
            .execute(&pool)
            .await
            .unwrap();

        // 从真实 tr-919.db 中挑出两个经典智能分类标签：「相机:Apple」和「截图」
        let tag_camera: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = '相机:Apple'")
            .fetch_one(&pool)
            .await
            .expect("tag 相机:Apple exists in tr-919.db");
        let tag_screenshot: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = '截图'")
            .fetch_one(&pool)
            .await
            .expect("tag 截图 exists in tr-919.db");

        // 各取 4 张 decode_status='ok' 的真实照片记录，在 mock_library 中写入真实测试文件内容
        let cam_ids: Vec<i64> = sqlx::query_scalar(
            r#"SELECT p.id FROM photos p
               INNER JOIN photo_tags pt ON pt.photo_id = p.id
               WHERE pt.tag_id = ? AND p.decode_status = 'ok'
                 AND NOT EXISTS (
                   SELECT 1 FROM photo_tags pt2 WHERE pt2.photo_id = p.id AND pt2.tag_id = ?
                 )
               ORDER BY p.id ASC LIMIT 4"#,
        )
        .bind(tag_camera)
        .bind(tag_screenshot)
        .fetch_all(&pool)
        .await
        .unwrap();

        let scr_ids: Vec<i64> = sqlx::query_scalar(
            r#"SELECT p.id FROM photos p
               INNER JOIN photo_tags pt ON pt.photo_id = p.id
               WHERE pt.tag_id = ? AND p.decode_status = 'ok'
               ORDER BY p.id ASC LIMIT 4"#,
        )
        .bind(tag_screenshot)
        .fetch_all(&pool)
        .await
        .unwrap();

        assert_eq!(cam_ids.len(), 4);
        assert_eq!(scr_ids.len(), 4);

        let mut all_ids = Vec::new();
        all_ids.extend_from_slice(&cam_ids);
        all_ids.extend_from_slice(&scr_ids);

        let mut expected_payloads: Vec<(i64, String, Vec<u8>, PathBuf)> = Vec::new();
        for (idx, &pid) in all_ids.iter().enumerate() {
            let fname = format!("sample_{idx:02}.jpg");
            let real_path = fake_lib.join(&fname);
            let payload = format!("REAL-FIXTURE-PHOTO-{pid}-INDEX-{idx}").into_bytes();
            fs::write(&real_path, &payload).unwrap();

            sqlx::query("UPDATE photos SET file_path = ?, file_name = ?, file_size = ? WHERE id = ?")
                .bind(real_path.to_string_lossy().into_owned())
                .bind(&fname)
                .bind(payload.len() as i64)
                .bind(pid)
                .execute(&pool)
                .await
                .unwrap();

            expected_payloads.push((pid, fname, payload, real_path));
        }

        // 1. 目标目录位于照片库内部必须被拒绝
        let bad_req = OrganizeRequest {
            source: OrganizeSource::PhotoIds {
                ids: all_ids.clone(),
                preferred_tag_ids: vec![tag_camera, tag_screenshot],
                context_category: None,
                context_label: None,
            },
            target_root: inside_lib.to_string_lossy().into_owned(),
            mode: OrganizeMode::Copy,
            template: "<分类>/<标签>/".into(),
            conflict_policy: ConflictPolicy::Rename,
        };
        let err = build_organize_plan_from_db(&pool, &bad_req)
            .await
            .expect_err("target inside library must be rejected");
        assert!(err.contains("递归"), "错误信息应明确提示递归风险: {err}");

        // 2. 复制到 `<分类>/<标签>/` 并校验目录结构与内容完全一致
        let copy_req = OrganizeRequest {
            source: OrganizeSource::PhotoIds {
                ids: all_ids.clone(),
                preferred_tag_ids: vec![tag_camera, tag_screenshot],
                context_category: None,
                context_label: None,
            },
            target_root: export_copy.to_string_lossy().into_owned(),
            mode: OrganizeMode::Copy,
            template: "<分类>/<标签>/".into(),
            conflict_policy: ConflictPolicy::Rename,
        };
        let copy_plan = build_organize_plan_from_db(&pool, &copy_req).await.unwrap();
        assert_eq!(copy_plan.preview.total_photos, 8);
        assert_eq!(copy_plan.preview.will_write_count, 8);
        assert_eq!(copy_plan.preview.folder_count, 2);

        let cancel = AtomicBool::new(false);
        let copy_report = execute_organize_plan(
            &copy_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(copy_report.status, "done");
        assert_eq!(copy_report.succeeded, 8);
        assert_eq!(copy_report.failed, 0);

        for (idx, (_, fname, payload, orig_path)) in expected_payloads.iter().enumerate() {
            let expected_dest = if idx < 4 {
                export_copy.join("相机").join("Apple").join(fname)
            } else {
                export_copy.join("场景").join("截图").join(fname)
            };
            assert!(expected_dest.exists(), "缺少导出文件 {}", expected_dest.display());
            assert_eq!(fs::read(&expected_dest).unwrap(), *payload);
            // 复制模式绝不修改原文件
            assert!(orig_path.exists());
            assert_eq!(fs::read(orig_path).unwrap(), *payload);
        }

        // 3. 同名冲突三种策略测试（在已有 export_copy 上重复导出第一张）
        let first_id = expected_payloads[0].0;
        let first_name = &expected_payloads[0].1;
        let first_dest = export_copy.join("相机").join("Apple").join(first_name);
        fs::write(&first_dest, b"PRE_EXISTING_DATA").unwrap();

        // 3a. Skip
        let skip_req = OrganizeRequest {
            source: OrganizeSource::PhotoIds {
                ids: vec![first_id],
                preferred_tag_ids: vec![tag_camera],
                context_category: None,
                context_label: None,
            },
            target_root: export_copy.to_string_lossy().into_owned(),
            mode: OrganizeMode::Copy,
            template: "<分类>/<标签>/".into(),
            conflict_policy: ConflictPolicy::Skip,
        };
        let skip_plan = build_organize_plan_from_db(&pool, &skip_req).await.unwrap();
        assert_eq!(skip_plan.preview.conflict_count, 1);
        assert_eq!(skip_plan.preview.skip_breakdown.conflict_skip, 1);
        let skip_rep = execute_organize_plan(
            &skip_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(skip_rep.skipped, 1);
        assert_eq!(skip_rep.succeeded, 0);
        assert_eq!(fs::read(&first_dest).unwrap(), b"PRE_EXISTING_DATA");

        // 3b. Rename
        let rename_req = OrganizeRequest {
            conflict_policy: ConflictPolicy::Rename,
            ..skip_req.clone()
        };
        let rename_plan = build_organize_plan_from_db(&pool, &rename_req).await.unwrap();
        assert_eq!(rename_plan.preview.will_rename_count, 1);
        let rename_rep = execute_organize_plan(
            &rename_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(rename_rep.succeeded, 1);
        assert_eq!(rename_rep.renamed, 1);
        assert_eq!(fs::read(&first_dest).unwrap(), b"PRE_EXISTING_DATA");
        let renamed_file = export_copy.join("相机").join("Apple").join("sample_00 (1).jpg");
        assert_eq!(fs::read(&renamed_file).unwrap(), expected_payloads[0].2);

        // 3c. Overwrite
        let overwrite_req = OrganizeRequest {
            conflict_policy: ConflictPolicy::Overwrite,
            ..skip_req.clone()
        };
        let overwrite_plan = build_organize_plan_from_db(&pool, &overwrite_req).await.unwrap();
        assert_eq!(overwrite_plan.preview.will_overwrite_count, 1);
        let overwrite_rep = execute_organize_plan(
            &overwrite_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(overwrite_rep.succeeded, 1);
        assert_eq!(overwrite_rep.overwritten, 1);
        assert_eq!(fs::read(&first_dest).unwrap(), expected_payloads[0].2);

        // 4. 移动模式端到端测试（使用真实 SQLite 更新 + 禁用 hard_link 验证跨盘安全回退）
        let move_req = OrganizeRequest {
            source: OrganizeSource::PhotoIds {
                ids: all_ids.clone(),
                preferred_tag_ids: vec![tag_camera, tag_screenshot],
                context_category: None,
                context_label: None,
            },
            target_root: export_move.to_string_lossy().into_owned(),
            mode: OrganizeMode::Move,
            template: "<分类>/<标签>/".into(),
            conflict_policy: ConflictPolicy::Rename,
        };
        let move_plan = build_organize_plan_from_db(&pool, &move_req).await.unwrap();
        let rt_handle = tokio::runtime::Handle::current();
        let pool_for_cb = pool.clone();
        let move_report = tokio::task::spawn_blocking(move || {
            let cancel_local = AtomicBool::new(false);
            execute_organize_plan(
                &move_plan,
                &cancel_local,
                ExecuteOptions {
                    allow_hard_link: false,
                },
                |_| {},
                |pid, new_path, new_name| {
                    rt_handle
                        .block_on(update_photo_location_in_db(
                            &pool_for_cb,
                            pid,
                            new_path,
                            new_name,
                        ))
                        .map_err(|e| e.to_string())
                },
            )
        })
        .await
        .unwrap();

        assert_eq!(move_report.status, "done");
        assert_eq!(move_report.succeeded, 8);
        assert_eq!(move_report.failed, 0);

        for (idx, (pid, fname, payload, orig_path)) in expected_payloads.iter().enumerate() {
            assert!(!orig_path.exists(), "移动后原文件应已移除");
            let expected_dest = if idx < 4 {
                export_move.join("相机").join("Apple").join(fname)
            } else {
                export_move.join("场景").join("截图").join(fname)
            };
            assert_eq!(fs::read(&expected_dest).unwrap(), *payload);

            // 校验 DB 路径已同步更新
            let row = sqlx::query("SELECT file_path, file_name FROM photos WHERE id = ?")
                .bind(*pid)
                .fetch_one(&pool)
                .await
                .unwrap();
            let db_path: String = row.get("file_path");
            let db_name: String = row.get("file_name");
            assert_eq!(PathBuf::from(db_path), expected_dest);
            assert_eq!(db_name, *fname);
        }

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn large_batch_150_photos_preview_is_bounded_and_unwritable_dir_rejected() {
        let base = temp_dir("batch150");
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        let ro_dir = base.join("readonly_dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();
        fs::create_dir_all(&ro_dir).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&ro_dir).unwrap().permissions();
            perms.set_mode(0o555);
            fs::set_permissions(&ro_dir, perms).unwrap();
            // 非 root 用户下只读目录应被写权限探测拒绝
            let err = validate_export_target_root(&ro_dir, &[]);
            assert!(err.is_err(), "只读目录应被拒绝");
            let mut restore = fs::metadata(&ro_dir).unwrap().permissions();
            restore.set_mode(0o755);
            fs::set_permissions(&ro_dir, restore).unwrap();
        }

        // 构造 150 张真实文件测试大批次预览截断与执行性能
        let mut photos = Vec::with_capacity(150);
        for i in 0..150 {
            let p = src_dir.join(format!("batch_{i:03}.jpg"));
            fs::write(&p, format!("PAYLOAD-{i:03}")).unwrap();
            let tag = match i % 3 {
                0 => (1, "相机:Canon", "auto"),
                1 => (2, "截图", "system"),
                _ => (3, "旅行精选", "custom"),
            };
            photos.push(make_photo(
                i as i64 + 1,
                &p,
                Some(1755259200 + (i as i64) * 86400),
                vec![tag],
            ));
        }

        let ctx = OrganizeRenderContext::default();
        let plan = plan_organize_export(
            &photos,
            &ctx,
            &dst_dir,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/<年>-<月>/",
            ConflictPolicy::Rename,
        )
        .unwrap();

        assert_eq!(plan.preview.total_photos, 150);
        assert_eq!(plan.preview.will_write_count, 150);
        assert!(
            plan.preview.sample_items.len() <= 40,
            "预览样例应截断以防前端渲染卡顿"
        );

        let cancel = AtomicBool::new(false);
        let mut max_done = 0usize;
        let report = execute_organize_plan(
            &plan,
            &cancel,
            ExecuteOptions::default(),
            |p| {
                max_done = max_done.max(p.done);
            },
            |_, _, _| Ok(()),
        );
        assert_eq!(report.status, "done");
        assert_eq!(report.succeeded, 150);
        assert_eq!(report.failed, 0);
        assert_eq!(max_done, 150);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dimensions_time_place_person_and_mixed_priority_export() {
        use std::collections::HashMap;
        use chrono::{Local, TimeZone};

        let base = temp_dir("dimensions");
        let src_dir = base.join("src");
        fs::create_dir_all(&src_dir).unwrap();

        let ts_2026_08 = Local
            .with_ymd_and_hms(2026, 8, 15, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let ts_2025_12 = Local
            .with_ymd_and_hms(2025, 12, 20, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();

        let f1 = src_dir.join("p1.jpg");
        let f2 = src_dir.join("p2.jpg");
        let f3 = src_dir.join("p3.jpg");
        fs::write(&f1, b"P1").unwrap();
        fs::write(&f2, b"P2").unwrap();
        fs::write(&f3, b"P3").unwrap();

        // 1. 时间维度：月桶 `2026-08` + 年桶 `年份:2025` + `unknown`
        let dst_time = base.join("dst_time");
        fs::create_dir_all(&dst_time).unwrap();
        let time_photos = vec![
            make_photo(1, &f1, Some(ts_2026_08), vec![]),
            make_photo(2, &f2, Some(ts_2025_12), vec![]),
            make_photo(3, &f3, None, vec![]),
        ];
        let time_ctx = OrganizeRenderContext {
            preferred_time_buckets: vec!["2026-08".into(), "年份:2025".into(), "unknown".into()],
            ..Default::default()
        };
        let time_plan = plan_organize_export(
            &time_photos,
            &time_ctx,
            &dst_time,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/",
            ConflictPolicy::Rename,
        )
        .unwrap();
        let cancel = AtomicBool::new(false);
        let time_rep = execute_organize_plan(
            &time_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(time_rep.succeeded, 3);
        assert!(dst_time.join("时间").join("2026-08").join("p1.jpg").exists());
        assert!(dst_time.join("时间").join("2025").join("p2.jpg").exists());
        assert!(dst_time.join("时间").join("未知时间").join("p3.jpg").exists());

        // 同选整年标签与具体月标签时，月粒度优先
        let photo_both_ym = make_photo(
            10,
            &f1,
            Some(ts_2026_08),
            vec![(100, "年份:2026", "auto"), (101, "2026-08", "auto")],
        );
        let ctx_ym = OrganizeRenderContext {
            preferred_tag_ids: vec![100, 101],
            ..Default::default()
        };
        assert_eq!(
            render_relative_dir("<分类>/<标签>/", &photo_both_ym, &ctx_ym).unwrap(),
            PathBuf::from("时间").join("2026-08")
        );

        // 2. 地点维度：多选地点各自落 `地点/<地名>/`
        let dst_place = base.join("dst_place");
        fs::create_dir_all(&dst_place).unwrap();
        let place_photos = vec![
            make_photo(1, &f1, Some(ts_2026_08), vec![(201, "地点:深圳市·南山区", "auto")]),
            make_photo(2, &f2, Some(ts_2025_12), vec![(202, "地点:香港·香港島", "auto")]),
        ];
        let place_ctx = OrganizeRenderContext {
            preferred_tag_ids: vec![201, 202],
            ..Default::default()
        };
        let place_plan = plan_organize_export(
            &place_photos,
            &place_ctx,
            &dst_place,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/",
            ConflictPolicy::Rename,
        )
        .unwrap();
        let place_rep = execute_organize_plan(
            &place_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(place_rep.succeeded, 2);
        assert!(dst_place.join("地点").join("深圳市·南山区").join("p1.jpg").exists());
        assert!(dst_place.join("地点").join("香港·香港島").join("p2.jpg").exists());

        // 3. 人物维度：多选人物（含合照与未命名人物），每张照片仅落盘 1 次
        let dst_people = base.join("dst_people");
        fs::create_dir_all(&dst_people).unwrap();
        let mut p_group = make_photo(1, &f1, Some(ts_2026_08), vec![]);
        p_group.people = vec!["小明".into(), "小红".into()];
        let mut p_unnamed = make_photo(2, &f2, Some(ts_2025_12), vec![]);
        p_unnamed.people = vec![];
        let mut photo_person_ids = HashMap::new();
        photo_person_ids.insert(1, vec![10, 11]); // 合照同时包含人物 10 与 11
        photo_person_ids.insert(2, vec![12]);
        let people_ctx = OrganizeRenderContext {
            preferred_people: vec![
                (10, "小明".into()),
                (11, "小红".into()),
                (12, "未命名 1".into()),
            ],
            photo_person_ids,
            ..Default::default()
        };
        let people_plan = plan_organize_export(
            &[p_group, p_unnamed],
            &people_ctx,
            &dst_people,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/",
            ConflictPolicy::Rename,
        )
        .unwrap();
        let people_rep = execute_organize_plan(
            &people_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(people_rep.succeeded, 2);
        assert!(dst_people.join("人物").join("小明").join("p1.jpg").exists());
        assert!(!dst_people.join("人物").join("小红").join("p1.jpg").exists());
        assert!(dst_people.join("人物").join("未命名 1").join("p2.jpg").exists());

        // 4. 跨维度混选（地点 + 人物 + 时间）：按主分类优先级（地点 > 人物 > 时间）落单一目录
        let dst_mixed = base.join("dst_mixed");
        fs::create_dir_all(&dst_mixed).unwrap();
        let mixed_photos = vec![
            // 三者全命中 → 落 地点/深圳市·南山区/
            make_photo(
                1,
                &f1,
                Some(ts_2026_08),
                vec![
                    (301, "地点:深圳市·南山区", "auto"),
                    (302, "人物:小明", "custom"),
                    (303, "2026-08", "auto"),
                ],
            ),
            // 命中 人物 + 时间 → 落 人物/小明/
            make_photo(
                2,
                &f2,
                Some(ts_2026_08),
                vec![(302, "人物:小明", "custom"), (303, "2026-08", "auto")],
            ),
            // 仅命中 时间 → 落 时间/2026-08/
            make_photo(3, &f3, Some(ts_2026_08), vec![(303, "2026-08", "auto")]),
        ];
        // 故意把时间放前面、地点放后面，验证仍严格走主分类优先级（而非输入顺序）
        let mixed_ctx = OrganizeRenderContext {
            preferred_tag_ids: vec![303, 302, 301],
            ..Default::default()
        };
        let mixed_plan = plan_organize_export(
            &mixed_photos,
            &mixed_ctx,
            &dst_mixed,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/",
            ConflictPolicy::Rename,
        )
        .unwrap();
        assert_eq!(mixed_plan.preview.total_photos, 3);
        assert_eq!(mixed_plan.preview.will_write_count, 3);
        let mixed_rep = execute_organize_plan(
            &mixed_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(mixed_rep.succeeded, 3);
        assert!(dst_mixed.join("地点").join("深圳市·南山区").join("p1.jpg").exists());
        assert!(!dst_mixed.join("人物").join("小明").join("p1.jpg").exists());
        assert!(!dst_mixed.join("时间").join("2026-08").join("p1.jpg").exists());

        assert!(dst_mixed.join("人物").join("小明").join("p2.jpg").exists());
        assert!(!dst_mixed.join("时间").join("2026-08").join("p2.jpg").exists());

        assert!(dst_mixed.join("时间").join("2026-08").join("p3.jpg").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn real_fixture_time_buckets_places_and_people_db_export() {
        let fixtures_dir = std::env::var("TIME_REEL_FIXTURES_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("agent-handoff/fixtures"));
        let fixture_db_path = fixtures_dir.join("tr-919.db");
        if !fixture_db_path.exists() {
            eprintln!("跳过：未找到 fixture 数据库 tr-919.db（用 TIME_REEL_FIXTURES_DIR 指定）");
            return;
        }
        let fixture_db = fixture_db_path.as_path();

        let base = temp_dir("fixture-dims");
        let work_db = base.join("tr-919-dims.db");
        fs::copy(fixture_db, &work_db).unwrap();

        let fake_lib = base.join("lib");
        fs::create_dir_all(&fake_lib).unwrap();

        let opts = SqliteConnectOptions::new()
            .filename(&work_db)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();

        sqlx::query("DELETE FROM library_folders").execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO library_folders (path, added_at, last_scanned_at, video_skipped) VALUES (?, 1, 1, 0)",
        )
        .bind(fake_lib.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("DELETE FROM user_settings WHERE key = 'library_path'")
            .execute(&pool)
            .await
            .unwrap();

        // 给一个真实人物命名为「测试家人」，保留另一位为未命名
        let top_people: Vec<i64> = sqlx::query_scalar(
            r#"SELECT p.id FROM people p
               INNER JOIN faces f ON f.person_id = p.id
               INNER JOIN photos ph ON ph.id = f.photo_id
               WHERE ph.decode_status = 'ok'
               GROUP BY p.id
               ORDER BY COUNT(DISTINCT f.photo_id) DESC, p.id ASC
               LIMIT 2"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(top_people.len(), 2);
        let named_pid = top_people[0];
        let unnamed_pid = top_people[1];
        sqlx::query("UPDATE people SET name = '测试家人' WHERE id = ?")
            .bind(named_pid)
            .execute(&pool)
            .await
            .unwrap();

        // 为两个地点、两个时间月、两个人物各自挑出若干照片写入真实临时文件
        let hk_tag: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = '地点:香港·香港島'")
            .fetch_one(&pool)
            .await
            .unwrap();
        let sz_tag: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = '地点:深圳市·南山区'")
            .fetch_one(&pool)
            .await
            .unwrap();
        let dec_tag: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = '2025-12'")
            .fetch_one(&pool)
            .await
            .unwrap();

        let hk_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT p.id FROM photos p JOIN photo_tags pt ON pt.photo_id = p.id WHERE pt.tag_id = ? AND p.decode_status = 'ok' LIMIT 2",
        )
        .bind(hk_tag)
        .fetch_all(&pool)
        .await
        .unwrap();
        let sz_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT p.id FROM photos p JOIN photo_tags pt ON pt.photo_id = p.id WHERE pt.tag_id = ? AND p.decode_status = 'ok' LIMIT 2",
        )
        .bind(sz_tag)
        .fetch_all(&pool)
        .await
        .unwrap();
        let dec_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT p.id FROM photos p JOIN photo_tags pt ON pt.photo_id = p.id WHERE pt.tag_id = ? AND p.decode_status = 'ok' LIMIT 2",
        )
        .bind(dec_tag)
        .fetch_all(&pool)
        .await
        .unwrap();
        let p_named_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT p.id FROM photos p JOIN faces f ON f.photo_id = p.id WHERE f.person_id = ? AND p.decode_status = 'ok' LIMIT 2",
        )
        .bind(named_pid)
        .fetch_all(&pool)
        .await
        .unwrap();
        let p_unnamed_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT p.id FROM photos p JOIN faces f ON f.photo_id = p.id WHERE f.person_id = ? AND p.decode_status = 'ok' AND p.id NOT IN (SELECT photo_id FROM faces WHERE person_id = ?) LIMIT 2",
        )
        .bind(unnamed_pid)
        .bind(named_pid)
        .fetch_all(&pool)
        .await
        .unwrap();

        let mut touched: Vec<i64> = Vec::new();
        touched.extend(&hk_ids);
        touched.extend(&sz_ids);
        touched.extend(&dec_ids);
        touched.extend(&p_named_ids);
        touched.extend(&p_unnamed_ids);
        touched.sort_unstable();
        touched.dedup();

        for &pid in &touched {
            let fname = format!("photo_{pid}.jpg");
            let fpath = fake_lib.join(&fname);
            let data = format!("DATA-{pid}").into_bytes();
            fs::write(&fpath, &data).unwrap();
            sqlx::query("UPDATE photos SET file_path = ?, file_name = ?, file_size = ? WHERE id = ?")
                .bind(fpath.to_string_lossy().into_owned())
                .bind(&fname)
                .bind(data.len() as i64)
                .bind(pid)
                .execute(&pool)
                .await
                .unwrap();
        }

        let cancel = AtomicBool::new(false);

        // A. TimeBuckets 从 DB 按 `2025-12` 导出
        let dst_time = base.join("out_time");
        fs::create_dir_all(&dst_time).unwrap();
        let time_req = OrganizeRequest {
            source: OrganizeSource::TimeBuckets {
                buckets: vec!["2025-12".into()],
            },
            target_root: dst_time.to_string_lossy().into_owned(),
            mode: OrganizeMode::Copy,
            template: "<分类>/<标签>/".into(),
            conflict_policy: ConflictPolicy::Rename,
        };
        let time_plan = build_organize_plan_from_db(&pool, &time_req).await.unwrap();
        let time_rep = execute_organize_plan(
            &time_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert!(time_rep.succeeded >= dec_ids.len());
        for &pid in &dec_ids {
            assert!(dst_time
                .join("时间")
                .join("2025-12")
                .join(format!("photo_{pid}.jpg"))
                .exists());
        }

        // B. TagIds 多选两个地点
        let dst_places = base.join("out_places");
        fs::create_dir_all(&dst_places).unwrap();
        let place_req = OrganizeRequest {
            source: OrganizeSource::TagIds {
                tag_ids: vec![hk_tag, sz_tag],
            },
            target_root: dst_places.to_string_lossy().into_owned(),
            mode: OrganizeMode::Copy,
            template: "<分类>/<标签>/".into(),
            conflict_policy: ConflictPolicy::Rename,
        };
        let place_plan = build_organize_plan_from_db(&pool, &place_req).await.unwrap();
        let place_rep = execute_organize_plan(
            &place_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert!(place_rep.succeeded >= hk_ids.len() + sz_ids.len());
        for &pid in &hk_ids {
            assert!(dst_places
                .join("地点")
                .join("香港·香港島")
                .join(format!("photo_{pid}.jpg"))
                .exists());
        }
        for &pid in &sz_ids {
            assert!(dst_places
                .join("地点")
                .join("深圳市·南山区")
                .join(format!("photo_{pid}.jpg"))
                .exists());
        }

        // C. PersonIds 多选已命名 + 未命名人物
        let dst_people = base.join("out_people");
        fs::create_dir_all(&dst_people).unwrap();
        let people_req = OrganizeRequest {
            source: OrganizeSource::PersonIds {
                person_ids: vec![named_pid, unnamed_pid],
            },
            target_root: dst_people.to_string_lossy().into_owned(),
            mode: OrganizeMode::Copy,
            template: "<分类>/<标签>/".into(),
            conflict_policy: ConflictPolicy::Rename,
        };
        let people_plan = build_organize_plan_from_db(&pool, &people_req).await.unwrap();
        let people_rep = execute_organize_plan(
            &people_plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert!(people_rep.succeeded >= p_named_ids.len() + p_unnamed_ids.len());
        for &pid in &p_named_ids {
            assert!(dst_people
                .join("人物")
                .join("测试家人")
                .join(format!("photo_{pid}.jpg"))
                .exists());
        }
        for &pid in &p_unnamed_ids {
            assert!(dst_people
                .join("人物")
                .join("未命名 1")
                .join(format!("photo_{pid}.jpg"))
                .exists());
        }

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    async fn create_migrated_temp_pool(db_path: &Path) -> sqlx::SqlitePool {
        let opts = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(opts)
            .await
            .expect("open temp sqlite");
        sqlx::migrate!("../migrations")
            .run(&pool)
            .await
            .expect("apply migrations 0001..0007");
        pool
    }

    async fn insert_test_photo(
        pool: &sqlx::SqlitePool,
        file_path: &Path,
        thumb_path: &Path,
        preview_path: &Path,
    ) -> (i64, String) {
        let hash = crate::relocate::hash_file_blake3(file_path).expect("hash file");
        let size = fs::metadata(file_path).expect("meta").len() as i64;
        let file_name = file_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let now = chrono::Utc::now().timestamp();
        let res = sqlx::query(
            r#"INSERT INTO photos
               (file_path, file_name, file_size, content_hash, format, decode_status,
                thumb_path, preview_path, created_at, updated_at)
               VALUES (?, ?, ?, ?, 'jpg', 'ok', ?, ?, ?, ?)"#,
        )
        .bind(file_path.to_string_lossy().as_ref())
        .bind(&file_name)
        .bind(size)
        .bind(&hash)
        .bind(thumb_path.to_string_lossy().as_ref())
        .bind(preview_path.to_string_lossy().as_ref())
        .bind(now)
        .bind(now)
        .execute(pool)
        .await
        .expect("insert test photo");
        (res.last_insert_rowid(), hash)
    }

    #[tokio::test]
    async fn relocate_end_to_end_real_files_preserves_hash_thumbs_and_count() {
        let base = temp_dir("relocate-e2e");
        let root_dir = base.join("library");
        let work_dir = root_dir.join("work");
        let life_dir = root_dir.join("life");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&work_dir).unwrap();
        fs::create_dir_all(&life_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let db_path = base.join("test.db");
        let pool = create_migrated_temp_pool(&db_path).await;

        // 模拟真实库场景：同时注册父目录与子目录作为库根，验证不会把同一文件误判为 2 个候选
        let now = chrono::Utc::now().timestamp();
        for dir in [&root_dir, &work_dir, &life_dir] {
            sqlx::query(
                "INSERT INTO library_folders (path, added_at, last_scanned_at, video_skipped) VALUES (?, ?, ?, 0)",
            )
            .bind(dir.to_string_lossy().as_ref())
            .bind(now)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        }

        // 入库 5 条真实文件（各自不同的内容、大小和缩略图）
        let mut records: Vec<(i64, PathBuf, String, String, String)> = Vec::new();
        for idx in 1..=5usize {
            let src = root_dir.join(format!("photo_{idx}.jpg"));
            let mut payload = vec![(idx as u8).wrapping_mul(37); 500 + idx * 111];
            payload.extend_from_slice(format!("UNIQUE_CONTENT_{idx}").as_bytes());
            fs::write(&src, &payload).unwrap();

            let thumb = thumbs_dir.join(format!("t_{idx}.jpg"));
            let prev = thumbs_dir.join(format!("p_{idx}.jpg"));
            fs::write(&thumb, b"THUMB").unwrap();
            fs::write(&prev, b"PREVIEW").unwrap();

            let (id, hash) = insert_test_photo(&pool, &src, &thumb, &prev).await;
            records.push((
                id,
                src,
                hash,
                thumb.to_string_lossy().into_owned(),
                prev.to_string_lossy().into_owned(),
            ));
        }

        // 建立模拟 photos_fts 表验证重定位后 file_name 索引同步刷新
        let has_fts = sqlx::query(
            r#"CREATE VIRTUAL TABLE IF NOT EXISTS photos_fts USING fts5(
                photo_id UNINDEXED,
                file_name,
                location_text,
                people_text,
                tags_text,
                camera_text,
                tokenize = 'trigram'
            )"#,
        )
        .execute(&pool)
        .await
        .is_ok();
        if has_fts {
            for (id, src, _, _, _) in &records {
                let fname = src.file_name().unwrap().to_string_lossy().into_owned();
                sqlx::query(
                    "INSERT INTO photos_fts (photo_id, file_name, location_text, people_text, tags_text, camera_text) VALUES (?, ?, '北京', '', '', '')",
                )
                .bind(*id)
                .bind(&fname)
                .execute(&pool)
                .await
                .unwrap();
            }
        }

        // 把前 3 条移动到子目录（其中第 3 条同时改名）
        let moved_1 = work_dir.join("photo_1.jpg");
        let moved_2 = life_dir.join("photo_2.jpg");
        let moved_3 = work_dir.join("renamed_trip_photo_3.jpg");
        fs::rename(&records[0].1, &moved_1).unwrap();
        fs::rename(&records[1].1, &moved_2).unwrap();
        fs::rename(&records[2].1, &moved_3).unwrap();

        // 1. Dry-run 预览：可修复 3 / 待确认 0 / 找不到 0，且不修改数据库路径
        let preview = crate::relocate::preview_relocate_missing(&pool)
            .await
            .expect("preview relocate");
        assert_eq!(preview.total_photos, 5);
        assert_eq!(preview.missing_count, 3);
        assert_eq!(preview.fixable_count, 3);
        assert_eq!(preview.ambiguous_count, 0);
        assert_eq!(preview.unfound_count, 0);
        assert_eq!(preview.fixable_samples.len(), 3);
        assert_eq!(preview.scanned_roots.len(), 1, "嵌套子目录应被去重为 1 个根");

        // Dry-run 后 DB 仍保持旧路径
        let old_p1: String = sqlx::query_scalar("SELECT file_path FROM photos WHERE id = ?")
            .bind(records[0].0)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(old_p1, records[0].1.to_string_lossy());

        // 2. 执行重定位
        let report = crate::relocate::apply_relocate_missing(&pool)
            .await
            .expect("apply relocate");
        assert_eq!(report.relocated_count, 3);
        assert_eq!(report.ambiguous_count, 0);
        assert_eq!(report.unfound_count, 0);
        assert_eq!(report.marked_offline_count, 0);
        assert_eq!(report.updated_ids.len(), 3);

        // 3. 断言记录数不变、路径已更新、content_hash / thumb_path / preview_path 不变、状态全 ok
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM photos")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 5, "重定位绝不新增或删除照片记录");

        let expected_paths = [
            moved_1.to_string_lossy().into_owned(),
            moved_2.to_string_lossy().into_owned(),
            moved_3.to_string_lossy().into_owned(),
            records[3].1.to_string_lossy().into_owned(),
            records[4].1.to_string_lossy().into_owned(),
        ];
        for (idx, (id, _, orig_hash, orig_thumb, orig_preview)) in records.iter().enumerate() {
            let row = sqlx::query(
                "SELECT file_path, file_name, content_hash, thumb_path, preview_path, file_status FROM photos WHERE id = ?",
            )
            .bind(*id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(row.get::<String, _>("file_path"), expected_paths[idx]);
            assert_eq!(row.get::<String, _>("content_hash"), *orig_hash);
            assert_eq!(row.get::<Option<String>, _>("thumb_path").as_deref(), Some(orig_thumb.as_str()));
            assert_eq!(row.get::<Option<String>, _>("preview_path").as_deref(), Some(orig_preview.as_str()));
            assert_eq!(row.get::<String, _>("file_status"), "ok");
        }

        if has_fts {
            let fts_name: String =
                sqlx::query_scalar("SELECT file_name FROM photos_fts WHERE photo_id = ?")
                    .bind(records[2].0)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(fts_name, "renamed_trip_photo_3.jpg");
            let fts_loc: String =
                sqlx::query_scalar("SELECT location_text FROM photos_fts WHERE photo_id = ?")
                    .bind(records[2].0)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(fts_loc, "北京", "FTS 其他索引列应保持不变");
        }

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn relocate_rejects_ambiguous_and_same_name_wrong_hash_and_marks_offline_without_delete() {
        let base = temp_dir("relocate-edge");
        let root_dir = base.join("library");
        let sub_a = root_dir.join("sub_a");
        let sub_b = root_dir.join("sub_b");
        let trash_dir = root_dir.join(".dtrash");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&sub_a).unwrap();
        fs::create_dir_all(&sub_b).unwrap();
        fs::create_dir_all(&trash_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let db_path = base.join("edge.db");
        let pool = create_migrated_temp_pool(&db_path).await;
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO library_folders (path, added_at, last_scanned_at, video_skipped) VALUES (?, ?, ?, 0)",
        )
        .bind(root_dir.to_string_lossy().as_ref())
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        // 1. 多义候选：删掉原路径，在 sub_a 和 sub_b 放两份完全相同的拷贝
        let amb_orig = root_dir.join("amb.jpg");
        let amb_bytes = b"AMBIGUOUS_PHOTO_BYTES_001122334455";
        fs::write(&amb_orig, amb_bytes).unwrap();
        let amb_thumb = thumbs_dir.join("amb_t.jpg");
        fs::write(&amb_thumb, b"THUMB_AMB").unwrap();
        let (amb_id, _) = insert_test_photo(&pool, &amb_orig, &amb_thumb, &amb_thumb).await;
        fs::remove_file(&amb_orig).unwrap();
        fs::write(sub_a.join("amb_1.jpg"), amb_bytes).unwrap();
        fs::write(sub_b.join("amb_2.jpg"), amb_bytes).unwrap();

        // 2. 同名不同图：删掉原路径，在 sub_a 放一张同名但内容不同的图（绝不能按文件名误匹配！）
        let gone_orig = root_dir.join("same_name.jpg");
        fs::write(&gone_orig, b"ORIGINAL_IMAGE_CONTENT_AAA").unwrap();
        let gone_thumb = thumbs_dir.join("gone_t.jpg");
        fs::write(&gone_thumb, b"THUMB_GONE").unwrap();
        let (gone_id, _) = insert_test_photo(&pool, &gone_orig, &gone_thumb, &gone_thumb).await;
        fs::remove_file(&gone_orig).unwrap();
        fs::write(sub_a.join("same_name.jpg"), b"DIFFERENT_IMAGE_CONTENT_ZZZ").unwrap();

        // 3. 进了 .dtrash 的文件：应被忽略，标为 offline 而不重定位回库
        let trashed_orig = root_dir.join("trashed.jpg");
        let trashed_bytes = b"TRASHED_IMAGE_CONTENT_999";
        fs::write(&trashed_orig, trashed_bytes).unwrap();
        let trashed_thumb = thumbs_dir.join("trashed_t.jpg");
        fs::write(&trashed_thumb, b"THUMB_TRASH").unwrap();
        let (trashed_id, _) =
            insert_test_photo(&pool, &trashed_orig, &trashed_thumb, &trashed_thumb).await;
        fs::rename(&trashed_orig, trash_dir.join("trashed.jpg")).unwrap();

        // Preview 检查
        let preview = crate::relocate::preview_relocate_missing(&pool)
            .await
            .unwrap();
        assert_eq!(preview.missing_count, 3);
        assert_eq!(preview.fixable_count, 0);
        assert_eq!(preview.ambiguous_count, 1);
        assert_eq!(preview.unfound_count, 2);
        assert_eq!(preview.ambiguous_samples[0].photo_id, amb_id);
        assert_eq!(preview.ambiguous_samples[0].candidate_paths.len(), 2);

        // Apply 执行
        let apply = crate::relocate::apply_relocate_missing(&pool).await.unwrap();
        assert_eq!(apply.relocated_count, 0);
        assert_eq!(apply.ambiguous_count, 1);
        assert_eq!(apply.unfound_count, 2);
        assert_eq!(apply.marked_offline_count, 3);

        // 断言：记录一条都没删，缩略图一条都没删，原路径都没被误改，全部标 offline
        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM photos")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(total, 3);
        assert!(amb_thumb.exists());
        assert!(gone_thumb.exists());
        assert!(trashed_thumb.exists());

        for (id, orig) in [
            (amb_id, &amb_orig),
            (gone_id, &gone_orig),
            (trashed_id, &trashed_orig),
        ] {
            let row = sqlx::query("SELECT file_path, file_status FROM photos WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(row.get::<String, _>("file_path"), orig.to_string_lossy());
            assert_eq!(row.get::<String, _>("file_status"), "offline");
        }

        // 轻量 stat 校验 + 离线清单 CSV 导出验证
        let avail = crate::relocate::verify_library_availability(&pool)
            .await
            .unwrap();
        assert_eq!(avail.total_photos, 3);
        assert_eq!(avail.online_count, 0);
        assert_eq!(avail.offline_count, 3);

        let csv_path = base.join("offline_manifest.csv");
        let csv_rep = crate::relocate::export_offline_photos_csv(&pool, &csv_path)
            .await
            .unwrap();
        assert_eq!(csv_rep.exported_count, 3);
        let csv_bytes = fs::read(&csv_path).unwrap();
        assert!(csv_bytes.starts_with(&[0xEF, 0xBB, 0xBF]), "应带 UTF-8 BOM");
        let csv_text = String::from_utf8_lossy(&csv_bytes[3..]);
        assert!(csv_text.contains("same_name.jpg"));
        assert!(csv_text.contains("amb.jpg"));

        // 若原文件恢复，轻量 stat 校验自动恢复为 ok
        fs::write(&gone_orig, b"ORIGINAL_IMAGE_CONTENT_AAA").unwrap();
        let avail2 = crate::relocate::verify_library_availability(&pool)
            .await
            .unwrap();
        assert_eq!(avail2.online_count, 1);
        assert_eq!(avail2.offline_count, 2);
        assert_eq!(avail2.newly_restored_online, 1);

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scanner_detects_suspected_move_separately_from_duplicate() {
        let base = temp_dir("scanner-move");
        let lib_dir = base.join("photos");
        let sub_dir = lib_dir.join("work");
        let thumbs = base.join("thumbs");
        fs::create_dir_all(&sub_dir).unwrap();
        fs::create_dir_all(&thumbs).unwrap();

        let img_a = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            32,
            32,
            image::Rgb([11, 22, 33]),
        ));
        let img_b = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            32,
            32,
            image::Rgb([220, 120, 40]),
        ));
        let img_c = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            48,
            32,
            image::Rgb([30, 180, 90]),
        ));

        let path_a = lib_dir.join("a.png");
        let path_b = lib_dir.join("b.png");
        let path_c = lib_dir.join("c.png");
        img_a.save(&path_a).unwrap();
        img_b.save(&path_b).unwrap();
        img_c.save(&path_c).unwrap();

        // 首次扫描入库 3 张
        let first = crate::scanner::scan_dir_with_index(
            &lib_dir,
            &thumbs,
            &std::collections::HashMap::new(),
            &std::collections::HashSet::new(),
            |_| {},
        )
        .unwrap();
        assert_eq!(first.result.imported, 3);
        assert_eq!(first.result.suspected_moved, 0);

        let existing_by_hash: std::collections::HashMap<String, String> = first
            .photos
            .iter()
            .map(|p| (p.content_hash.clone(), p.file_path.clone()))
            .collect();
        let existing_paths: std::collections::HashSet<String> = first
            .photos
            .iter()
            .map(|p| p.file_path.clone())
            .collect();

        // 把 a.png 移入子目录（原位置消失）；把 b.png 复制一份进子目录（原位置仍在）；c.png 保持原位
        let moved_a = sub_dir.join("a.png");
        fs::rename(&path_a, &moved_a).unwrap();
        fs::copy(&path_b, sub_dir.join("b_copy.png")).unwrap();

        // 再次扫描：应精准识别 1 条疑似移动，且不计入 skipped_duplicate
        let second = crate::scanner::scan_dir_with_index(
            &lib_dir,
            &thumbs,
            &existing_by_hash,
            &existing_paths,
            |_| {},
        )
        .unwrap();
        assert_eq!(second.result.imported, 0);
        assert_eq!(second.result.suspected_moved, 1);
        assert_eq!(second.suspected_moves.len(), 1);
        assert_eq!(second.suspected_moves[0].old_path, path_a.to_string_lossy());
        assert_eq!(
            second.suspected_moves[0].new_path,
            moved_a.to_string_lossy()
        );
        // b.png 原位 + b_copy.png 副本 + c.png 原位 = 3 条真实重复
        assert_eq!(second.result.skipped_duplicate, 3);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn organize_preview_and_report_break_down_skip_reasons_and_cap_missing_samples_at_10() {
        let base = temp_dir("skip-breakdown");
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let f_ok = src_dir.join("ok.jpg");
        let f_conflict = src_dir.join("conflict.jpg");
        let f_video = src_dir.join("clip.mp4");
        fs::write(&f_ok, b"OK_BYTES").unwrap();
        fs::write(&f_conflict, b"CONFLICT_BYTES").unwrap();
        fs::write(&f_video, b"VIDEO_BYTES").unwrap();

        let target_cat = dst_dir.join("相机").join("Canon");
        fs::create_dir_all(&target_cat).unwrap();
        fs::write(target_cat.join("conflict.jpg"), b"EXISTING").unwrap();

        let mut photos = vec![
            make_photo(1, &f_ok, None, vec![(1, "相机:Canon", "auto")]),
            make_photo(2, &f_conflict, None, vec![(1, "相机:Canon", "auto")]),
        ];
        let mut p_video = make_photo(3, &f_video, None, vec![(1, "相机:Canon", "auto")]);
        p_video.format = "mp4".into();
        photos.push(p_video);

        // 构造 12 条源文件缺失照片，验证统计为 12 且 missing_samples 截断为前 10 条
        for idx in 1..=12i64 {
            let missing_path = src_dir.join(format!("missing_{idx:02}.jpg"));
            photos.push(make_photo(
                100 + idx,
                &missing_path,
                None,
                vec![(1, "相机:Canon", "auto")],
            ));
        }

        // 在非 root Unix 上再构造 1 条无权限源文件，验证 permission_denied 单独计数
        let mut expected_perm_denied = 0usize;
        let f_noperm = src_dir.join("noperm.jpg");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(&f_noperm, b"SECRET_BYTES").unwrap();
            let _ = fs::set_permissions(&f_noperm, fs::Permissions::from_mode(0o000));
            if matches!(
                fs::File::open(&f_noperm),
                Err(ref e) if e.kind() == std::io::ErrorKind::PermissionDenied
            ) {
                expected_perm_denied = 1;
                photos.push(make_photo(
                    200,
                    &f_noperm,
                    None,
                    vec![(1, "相机:Canon", "auto")],
                ));
            }
        }

        let ctx = OrganizeRenderContext {
            preferred_tag_ids: vec![1],
            ..Default::default()
        };

        let plan = plan_organize_export(
            &photos,
            &ctx,
            &dst_dir,
            &[src_dir.to_string_lossy().into_owned()],
            OrganizeMode::Copy,
            "<分类>/<标签>/",
            ConflictPolicy::Skip,
        )
        .unwrap();

        assert_eq!(plan.preview.will_write_count, 1);
        assert_eq!(plan.preview.skipped_count, 14 + expected_perm_denied);
        assert_eq!(plan.preview.skip_breakdown.missing, 12);
        assert_eq!(plan.preview.skip_breakdown.conflict_skip, 1);
        assert_eq!(plan.preview.skip_breakdown.video, 1);
        assert_eq!(
            plan.preview.skip_breakdown.permission_denied,
            expected_perm_denied
        );
        assert_eq!(plan.preview.missing_samples.len(), 10);
        assert!(plan.preview.missing_samples[0].file_path.contains("missing_01.jpg"));

        let cancel = AtomicBool::new(false);
        let report = execute_organize_plan(
            &plan,
            &cancel,
            ExecuteOptions::default(),
            |_| {},
            |_, _, _| Ok(()),
        );
        assert_eq!(report.succeeded, 1);
        assert_eq!(report.skipped, 14 + expected_perm_denied);
        assert_eq!(report.skip_breakdown.missing, 12);
        assert_eq!(report.skip_breakdown.conflict_skip, 1);
        assert_eq!(report.skip_breakdown.video, 1);
        assert_eq!(report.skip_breakdown.permission_denied, expected_perm_denied);
        assert_eq!(report.skip_breakdown.total(), report.skipped);
        assert_eq!(report.missing_samples.len(), 10);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&f_noperm, fs::Permissions::from_mode(0o644));
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn thumbs_decode_failure_records_reason_and_preserves_old_cache() {
        let base = temp_dir("thumbs-decode-fail");
        let photos_dir = base.join("photos");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&photos_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let db_path = base.join("test.db");
        let opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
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
        sqlx::query(
            "INSERT INTO user_settings (key, value, updated_at) VALUES ('thumb_version', '2', 1)",
        )
        .execute(&pool)
        .await
        .unwrap();

        // 损坏的源文件 + 已有旧 v1 缩略图
        let corrupt_src = photos_dir.join("corrupt.png");
        fs::write(&corrupt_src, b"not a valid png payload").unwrap();
        let old_thumb = thumbs_dir.join("corrupt_hash_t.jpg");
        image::DynamicImage::new_rgb8(118, 256)
            .save(&old_thumb)
            .unwrap();

        sqlx::query(
            r#"INSERT INTO photos (id, file_path, file_name, content_hash, width, height, decode_status, thumb_path)
               VALUES (1, ?, 'corrupt.png', 'corrupt_hash', 1320, 2868, 'ok', ?)"#,
        )
        .bind(corrupt_src.to_string_lossy().into_owned())
        .bind(old_thumb.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();

        let report = crate::thumbs::rebuild_stale_thumbnails(&pool, &thumbs_dir, |_| {})
            .await
            .unwrap();
        assert_eq!(report.rebuilt, 0);
        assert_eq!(report.failed, 1);
        assert_eq!(report.still_stale, 1);
        assert_eq!(report.missing_source, 0);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].kind, "decode_failed");
        assert!(!report.failures[0].reason.trim().is_empty());
        assert!(old_thumb.exists(), "解码失败时必须保留旧缩略图");

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    /// 端到端联动：模拟用户真机场景（`thumb_version=2` + 截图被移至子目录导致 v1 `_t.jpg` 滞留）→
    /// 1) 初始检测出 stale + missing_source，重建跳过且不重试；
    /// 2) 跑 `relocate::apply_relocate_missing` 修复路径；
    /// 3) 再跑 `thumbs::rebuild_stale_thumbnails` → 升级到 295×640 `_t2.jpg` 并删除旧 `_t.jpg`。
    #[tokio::test]
    async fn relocate_then_rebuild_stale_thumbnails_upgrades_v1_screenshots_to_640() {
        let base = temp_dir("relocate-thumbs-e2e");
        let lib_root = base.join("library");
        let sub_dir = lib_root.join("screenshots");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&sub_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        // 真实移动后的 PNG 截图（与 1320×2868 同比例，长边 > 640 → 目标 295×640）
        let moved_src = sub_dir.join("IMG_1943.PNG");
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            660,
            1434,
            image::Rgb([230, 235, 240]),
        ))
        .save(&moved_src)
        .unwrap();
        let file_size = fs::metadata(&moved_src).unwrap().len() as i64;
        let content_hash = crate::relocate::hash_file_blake3(&moved_src).unwrap();

        // 旧 v1 缩略图 118×256
        let old_thumb = thumbs_dir.join(format!("{content_hash}_t.jpg"));
        image::DynamicImage::new_rgb8(118, 256)
            .save(&old_thumb)
            .unwrap();

        let db_path = base.join("time-reel.db");
        let opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();

        sqlx::query(
            r#"CREATE TABLE library_folders (
                 id INTEGER PRIMARY KEY,
                 path TEXT NOT NULL UNIQUE,
                 added_at INTEGER NOT NULL,
                 last_scanned_at INTEGER,
                 video_skipped INTEGER NOT NULL DEFAULT 0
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
        sqlx::query(
            r#"CREATE TABLE photos (
                 id INTEGER PRIMARY KEY,
                 file_path TEXT NOT NULL UNIQUE,
                 file_name TEXT NOT NULL,
                 file_size INTEGER NOT NULL,
                 content_hash TEXT NOT NULL UNIQUE,
                 format TEXT NOT NULL DEFAULT 'png',
                 width INTEGER,
                 height INTEGER,
                 taken_at INTEGER,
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

        sqlx::query("INSERT INTO library_folders (path, added_at, last_scanned_at) VALUES (?, 1, 1)")
            .bind(lib_root.to_string_lossy().into_owned())
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO user_settings (key, value, updated_at) VALUES ('thumb_version', '2', 1)",
        )
        .execute(&pool)
        .await
        .unwrap();

        // DB 里记录的是移动前的失效路径
        let old_recorded_path = lib_root.join("IMG_1943.PNG");
        sqlx::query(
            r#"INSERT INTO photos (id, file_path, file_name, file_size, content_hash, format, width, height, decode_status, thumb_path)
               VALUES (1, ?, 'IMG_1943.PNG', ?, ?, 'png', 660, 1434, 'ok', ?)"#,
        )
        .bind(old_recorded_path.to_string_lossy().into_owned())
        .bind(file_size)
        .bind(&content_hash)
        .bind(old_thumb.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();

        // 1. 修复路径前：识别出 stale + missing_source
        let before = crate::thumbs::inspect_stale_thumbnails(&pool).await.unwrap();
        assert_eq!(before.summary.stale_count, 1);
        assert_eq!(before.summary.missing_source_count, 1);
        assert_eq!(before.summary.rebuildable_count, 0);

        let pre_rebuild = crate::thumbs::rebuild_stale_thumbnails(&pool, &thumbs_dir, |_| {})
            .await
            .unwrap();
        assert_eq!(pre_rebuild.rebuilt, 0);
        assert_eq!(pre_rebuild.missing_source, 1);
        assert_eq!(pre_rebuild.still_stale, 1);
        assert!(old_thumb.exists());

        // 2. 执行 tr-relocalize-001 路径修复
        let reloc = crate::relocate::apply_relocate_missing(&pool).await.unwrap();
        assert_eq!(reloc.relocated_count, 1);

        // 3. 修复后立即检测变为可重建，执行重建升至 295×640 并清理旧 _t.jpg
        let mid = crate::thumbs::inspect_stale_thumbnails(&pool).await.unwrap();
        assert_eq!(mid.summary.stale_count, 1);
        assert_eq!(mid.summary.rebuildable_count, 1);
        assert_eq!(mid.summary.missing_source_count, 0);

        let post_rebuild = crate::thumbs::rebuild_stale_thumbnails(&pool, &thumbs_dir, |_| {})
            .await
            .unwrap();
        assert_eq!(post_rebuild.rebuilt, 1);
        assert_eq!(post_rebuild.failed, 0);
        assert_eq!(post_rebuild.still_stale, 0);
        assert_eq!(post_rebuild.missing_source, 0);
        assert_eq!(post_rebuild.cleaned_old_files, 1);
        assert!(!old_thumb.exists(), "重建成功后旧 _t.jpg 必须被清理");
        assert!(moved_src.exists(), "用户原图绝不能受影响");

        let new_thumb = thumbs_dir.join(format!("{content_hash}_t2.jpg"));
        assert!(new_thumb.exists());
        assert_eq!(image::image_dimensions(&new_thumb).unwrap(), (295, 640));

        let final_check = crate::thumbs::inspect_stale_thumbnails(&pool).await.unwrap();
        assert_eq!(final_check.summary.stale_count, 0);

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    /// 验收单测 A（多义人工确认）：
    /// ① 选择候选且 hash 一致 → 更新路径成功、恢复在线并保留 thumb/hash；
    /// ② 选择文件 hash 不一致 → 拒绝写入、原记录保持 offline 不变；
    /// ③ 目标路径已被另一条记录占用 → 走冲突策略跳过不覆盖。
    #[tokio::test]
    async fn resolve_ambiguous_relocate_covers_hash_match_mismatch_and_conflict() {
        let base = temp_dir("resolve-ambiguous");
        let root_dir = base.join("library");
        let copy_a_dir = root_dir.join("copy_a");
        let copy_b_dir = root_dir.join("copy_b");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&copy_a_dir).unwrap();
        fs::create_dir_all(&copy_b_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let db_path = base.join("test.db");
        let pool = create_migrated_temp_pool(&db_path).await;
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO library_folders (path, added_at, last_scanned_at, video_skipped) VALUES (?, ?, ?, 0)",
        )
        .bind(root_dir.to_string_lossy().as_ref())
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        // 准备 1 条待人工确认的多义记录（原本位于 root/amb.jpg，移动后出现两份同内容副本）
        let amb_orig = root_dir.join("amb.jpg");
        let amb_bytes = b"AMBIGUOUS_MANUAL_RESOLVE_PAYLOAD_001";
        fs::write(&amb_orig, amb_bytes).unwrap();
        let amb_thumb = thumbs_dir.join("amb_t2.jpg");
        let amb_prev = thumbs_dir.join("amb_p2.jpg");
        fs::write(&amb_thumb, b"THUMB_AMB").unwrap();
        fs::write(&amb_prev, b"PREV_AMB").unwrap();
        let (amb_id, amb_hash) = insert_test_photo(&pool, &amb_orig, &amb_thumb, &amb_prev).await;
        fs::remove_file(&amb_orig).unwrap();

        let cand_a = copy_a_dir.join("amb_kept.jpg");
        let cand_b = copy_b_dir.join("amb_dup.jpg");
        fs::write(&cand_a, amb_bytes).unwrap();
        fs::write(&cand_b, amb_bytes).unwrap();

        // 准备一个哈希不一致的干扰文件
        let wrong_file = copy_a_dir.join("wrong_content.jpg");
        fs::write(&wrong_file, b"DIFFERENT_CONTENT_HASH_999999").unwrap();

        // 先跑一次 apply，确认 amb_id 归入 ambiguous 并标记为 offline
        let apply = crate::relocate::apply_relocate_missing(&pool)
            .await
            .unwrap();
        assert_eq!(apply.ambiguous_count, 1);
        assert_eq!(apply.ambiguous_samples[0].photo_id, amb_id);

        // ② 选择哈希不一致的文件 → 必须拒绝，且 DB 记录保持原样
        let mismatch_err =
            crate::relocate::resolve_ambiguous_relocate(&pool, amb_id, &wrong_file)
                .await
                .expect_err("hash mismatch must be rejected");
        assert!(
            mismatch_err.to_string().contains("哈希"),
            "unexpected error: {mismatch_err}"
        );
        let after_mismatch = sqlx::query("SELECT file_path, file_status FROM photos WHERE id = ?")
            .bind(amb_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            after_mismatch.get::<String, _>("file_path"),
            amb_orig.to_string_lossy()
        );
        assert_eq!(after_mismatch.get::<String, _>("file_status"), "offline");

        // ③ 构造路径冲突：另一条库记录已经占用了 cand_b 路径（模拟并发/已有记录占用）
        let blocker_bytes = b"BLOCKER_RECORD_OCCUPYING_TARGET_PATH";
        let blocker_tmp = root_dir.join("blocker_tmp.jpg");
        fs::write(&blocker_tmp, blocker_bytes).unwrap();
        let blocker_thumb = thumbs_dir.join("blk_t2.jpg");
        fs::write(&blocker_thumb, b"THUMB_BLK").unwrap();
        let (blocker_id, blocker_hash) =
            insert_test_photo(&pool, &blocker_tmp, &blocker_thumb, &blocker_thumb).await;
        // 将 blocker_id 的 file_path 指向 cand_b（同时磁盘上 cand_b 的内容与 amb_id 哈希一致）
        sqlx::query("UPDATE photos SET file_path = ?, file_name = 'amb_dup.jpg' WHERE id = ?")
            .bind(cand_b.to_string_lossy().as_ref())
            .bind(blocker_id)
            .execute(&pool)
            .await
            .unwrap();

        let conflict_res = crate::relocate::resolve_ambiguous_relocate(&pool, amb_id, &cand_b)
            .await
            .unwrap();
        assert_eq!(conflict_res.status, "conflict_skipped");
        assert_eq!(conflict_res.conflict_photo_id, Some(blocker_id));
        // 断言两条记录均未被覆盖或改写
        let amb_after_conflict =
            sqlx::query("SELECT file_path, file_status FROM photos WHERE id = ?")
                .bind(amb_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            amb_after_conflict.get::<String, _>("file_path"),
            amb_orig.to_string_lossy()
        );
        assert_eq!(
            amb_after_conflict.get::<String, _>("file_status"),
            "offline"
        );
        let blk_after_conflict =
            sqlx::query("SELECT file_path, content_hash FROM photos WHERE id = ?")
                .bind(blocker_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            blk_after_conflict.get::<String, _>("file_path"),
            cand_b.to_string_lossy()
        );
        assert_eq!(
            blk_after_conflict.get::<String, _>("content_hash"),
            blocker_hash
        );

        // ① 选择合法且无冲突的候选 cand_a（哈希一致）→ 更新路径成功、恢复在线，保留缩略图与哈希
        let ok_res = crate::relocate::resolve_ambiguous_relocate(&pool, amb_id, &cand_a)
            .await
            .unwrap();
        assert_eq!(ok_res.status, "updated");
        assert!(ok_res.was_offline);
        assert_eq!(ok_res.new_path, cand_a.to_string_lossy());
        assert_eq!(ok_res.new_file_name, "amb_kept.jpg");
        assert_eq!(ok_res.conflict_photo_id, None);

        let amb_final = sqlx::query(
            "SELECT file_path, file_name, file_status, content_hash, thumb_path, preview_path FROM photos WHERE id = ?",
        )
        .bind(amb_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            amb_final.get::<String, _>("file_path"),
            cand_a.to_string_lossy()
        );
        assert_eq!(amb_final.get::<String, _>("file_name"), "amb_kept.jpg");
        assert_eq!(amb_final.get::<String, _>("file_status"), "ok");
        assert_eq!(amb_final.get::<String, _>("content_hash"), amb_hash);
        assert_eq!(
            amb_final.get::<String, _>("thumb_path"),
            amb_thumb.to_string_lossy()
        );
        assert_eq!(
            amb_final.get::<String, _>("preview_path"),
            amb_prev.to_string_lossy()
        );

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    /// 验证失败原因分类（库根不存在 / 多义候选 / 未注册库根 / 无读取权限）及离线 CSV 导出包含原因列
    #[tokio::test]
    async fn offline_reason_classification_and_csv_export_reason_columns() {
        let base = temp_dir("offline-reasons-csv");
        let registered_root = base.join("registered");
        let unregistered_dir = base.join("unregistered_disk");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&registered_root).unwrap();
        fs::create_dir_all(&unregistered_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let db_path = base.join("test.db");
        let pool = create_migrated_temp_pool(&db_path).await;
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO library_folders (path, added_at, last_scanned_at, video_skipped) VALUES (?, ?, ?, 0)",
        )
        .bind(registered_root.to_string_lossy().as_ref())
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        let thumb = thumbs_dir.join("t.jpg");
        fs::write(&thumb, b"T").unwrap();

        // 1. 已注册库根内原文件缺失
        let missing_in_root = registered_root.join("gone_in_root.jpg");
        fs::write(&missing_in_root, b"MISSING_IN_REGISTERED_ROOT").unwrap();
        let (id_missing, _) = insert_test_photo(&pool, &missing_in_root, &thumb, &thumb).await;
        fs::remove_file(&missing_in_root).unwrap();

        // 2. 原路径位于未注册的目录/磁盘
        let outside_file = unregistered_dir.join("outside.jpg");
        fs::write(&outside_file, b"OUTSIDE_UNREGISTERED_DISK").unwrap();
        let (id_outside, _) = insert_test_photo(&pool, &outside_file, &thumb, &thumb).await;
        fs::remove_file(&outside_file).unwrap();

        // 3. 多义候选（在已注册库根中存在 2 份同哈希副本）
        let amb_file = registered_root.join("multi.jpg");
        let amb_payload = b"MULTI_CANDIDATE_HASH_BYTES";
        fs::write(&amb_file, amb_payload).unwrap();
        let (id_amb, _) = insert_test_photo(&pool, &amb_file, &thumb, &thumb).await;
        fs::remove_file(&amb_file).unwrap();
        fs::create_dir_all(registered_root.join("d1")).unwrap();
        fs::create_dir_all(registered_root.join("d2")).unwrap();
        fs::write(registered_root.join("d1").join("m1.jpg"), amb_payload).unwrap();
        fs::write(registered_root.join("d2").join("m2.jpg"), amb_payload).unwrap();

        // 4. 在非 root Unix 上构造无读取权限目录
        let locked_dir = registered_root.join("locked");
        let locked_file = locked_dir.join("secret.jpg");
        let mut locked_id: Option<i64> = None;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::create_dir_all(&locked_dir).unwrap();
            fs::write(&locked_file, b"LOCKED_FILE_BYTES_12345").unwrap();
            let (lid, _) = insert_test_photo(&pool, &locked_file, &thumb, &thumb).await;
            let _ = fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000));
            if matches!(
                fs::read_dir(&locked_dir),
                Err(ref e) if e.kind() == std::io::ErrorKind::PermissionDenied
            ) {
                locked_id = Some(lid);
            } else {
                // root 环境下 chmod 000 仍可读，移除此条以免干扰断言
                let _ = fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o755));
                sqlx::query("DELETE FROM photos WHERE id = ?")
                    .bind(lid)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        }

        let apply = crate::relocate::apply_relocate_missing(&pool)
            .await
            .unwrap();
        assert_eq!(apply.ambiguous_count, 1);
        assert_eq!(apply.ambiguous_samples[0].photo_id, id_amb);

        let missing_item = apply
            .unfound_samples
            .iter()
            .find(|u| u.photo_id == id_missing)
            .expect("missing_in_root should be present");
        assert_eq!(
            missing_item.reason_code,
            crate::relocate::REASON_MISSING_IN_ROOTS
        );
        assert!(missing_item.reason.contains("不存在"));

        let outside_item = apply
            .unfound_samples
            .iter()
            .find(|u| u.photo_id == id_outside)
            .expect("outside unregistered root should be present");
        assert_eq!(
            outside_item.reason_code,
            crate::relocate::REASON_UNREGISTERED_ROOT
        );
        assert!(outside_item.reason.contains("未注册为库根"));

        if let Some(lid) = locked_id {
            let perm_item = apply
                .unfound_samples
                .iter()
                .find(|u| u.photo_id == lid)
                .expect("permission denied item should be present");
            assert_eq!(
                perm_item.reason_code,
                crate::relocate::REASON_PERMISSION_DENIED
            );
            assert!(perm_item.reason.contains("无读取权限"));
        }

        // 导出离线 CSV 并验证新增的 reason_code / reason 列
        let csv_path = base.join("offline_with_reasons.csv");
        let csv_rep = crate::relocate::export_offline_photos_csv(&pool, &csv_path)
            .await
            .unwrap();
        let expected_exported = 3 + usize::from(locked_id.is_some());
        assert_eq!(csv_rep.exported_count, expected_exported);

        let csv_bytes = fs::read(&csv_path).unwrap();
        assert!(csv_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let csv_text = String::from_utf8_lossy(&csv_bytes[3..]);
        let header = csv_text.lines().next().unwrap_or("");
        assert_eq!(
            header,
            "photo_id,file_name,old_path,file_size,content_hash,taken_at,reason_code,reason"
        );
        assert!(csv_text.contains("源文件在已注册库根中不存在"));
        assert!(csv_text.contains("所在磁盘未注册为库根"));
        assert!(csv_text.contains("找到多个同哈希候选，需人工确认"));
        if locked_id.is_some() {
            assert!(csv_text.contains("目录无读取权限"));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o755));
        }
        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    /// 端到端验证清理离线条目（dry-run 预览 + 事务清理 + 级联/显式子表清理 + thumbs 边界保护 + 审计 + 幂等）
    #[tokio::test]
    async fn purge_offline_photos_only_deletes_offline_cascades_children_cleans_thumbs_and_preserves_outside_and_originals() {
        let base = temp_dir("purge-offline");
        let root_dir = base.join("library");
        let dtrash_dir = root_dir.join(".dtrash");
        let thumbs_dir = base.join("thumbs");
        let outside_dir = base.join("outside");
        fs::create_dir_all(&dtrash_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let db_path = base.join("test.db");
        let pool = create_migrated_temp_pool(&db_path).await;
        let now = chrono::Utc::now().timestamp();

        sqlx::query(
            "INSERT INTO library_folders (path, added_at, last_scanned_at, video_skipped) VALUES (?, ?, ?, 0)",
        )
        .bind(root_dir.to_string_lossy().as_ref())
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        // 若编译期启用了 FTS5，同步建出 photos_fts 以验证 FTS 清理
        let fts_enabled = sqlx::query(
            r#"CREATE VIRTUAL TABLE IF NOT EXISTS photos_fts USING fts5(
                photo_id UNINDEXED,
                file_name,
                location_text,
                people_text,
                tags_text,
                camera_text,
                tokenize = 'trigram'
            )"#,
        )
        .execute(&pool)
        .await
        .is_ok();

        // 创建 2 张在线照片（ok1, ok2）
        let ok1_path = root_dir.join("ok_01.jpg");
        let ok2_path = root_dir.join("ok_02.jpg");
        fs::write(&ok1_path, b"OK_ORIGINAL_PHOTO_1").unwrap();
        fs::write(&ok2_path, b"OK_ORIGINAL_PHOTO_2").unwrap();
        let ok1_thumb = thumbs_dir.join("ok1_t2.jpg");
        let ok1_prev = thumbs_dir.join("ok1_p2.jpg");
        let ok2_thumb = thumbs_dir.join("ok2_t2.jpg");
        let ok2_prev = thumbs_dir.join("ok2_p2.jpg");
        fs::write(&ok1_thumb, vec![1u8; 100]).unwrap();
        fs::write(&ok1_prev, vec![2u8; 200]).unwrap();
        fs::write(&ok2_thumb, vec![3u8; 150]).unwrap();
        fs::write(&ok2_prev, vec![4u8; 250]).unwrap();
        let (ok1_id, _) = insert_test_photo(&pool, &ok1_path, &ok1_thumb, &ok1_prev).await;
        let (ok2_id, _) = insert_test_photo(&pool, &ok2_path, &ok2_thumb, &ok2_prev).await;

        // 创建 3 张离线照片（off1, off2, off3）
        // off1: decode_status='failed', thumbs_dir 内有 _t2 / _p2 / 旧版 _t.jpg，且目录外存在同名缓存文件与 .dtrash 原图
        let off1_orig_tmp = root_dir.join("IMG_0754.HEIC");
        fs::write(&off1_orig_tmp, b"OFFLINE_HEIC_1_PAYLOAD").unwrap();
        let off1_hash = crate::relocate::hash_file_blake3(&off1_orig_tmp).unwrap();
        let off1_thumb = thumbs_dir.join(format!("{off1_hash}_t2.jpg"));
        let off1_prev = thumbs_dir.join(format!("{off1_hash}_p2.jpg"));
        let off1_old_v1 = thumbs_dir.join(format!("{off1_hash}_t.jpg"));
        fs::write(&off1_thumb, vec![10u8; 111]).unwrap();
        fs::write(&off1_prev, vec![11u8; 222]).unwrap();
        fs::write(&off1_old_v1, vec![12u8; 33]).unwrap();
        // 目录外同名文件 & .dtrash 内原图（绝不能被删除）
        let outside_same_name = outside_dir.join(format!("{off1_hash}_t2.jpg"));
        fs::write(&outside_same_name, b"OUTSIDE_SAME_NAME_MUST_STAY").unwrap();
        let dtrash_heic = dtrash_dir.join("IMG_0754-199bc410.HEIC");
        fs::write(&dtrash_heic, b"OFFLINE_HEIC_1_PAYLOAD").unwrap();
        let (off1_id, _) = insert_test_photo(&pool, &off1_orig_tmp, &off1_thumb, &off1_prev).await;
        fs::remove_file(&off1_orig_tmp).unwrap();
        sqlx::query("UPDATE photos SET file_status = 'offline', decode_status = 'failed' WHERE id = ?")
            .bind(off1_id)
            .execute(&pool)
            .await
            .unwrap();

        // off2: decode_status='failed', DB 的 thumb_path 被异常指向 thumbs_dir 外部文件，preview_path 在 thumbs_dir 内
        let off2_orig_tmp = root_dir.join("IMG_0755.HEIC");
        fs::write(&off2_orig_tmp, b"OFFLINE_HEIC_2_PAYLOAD").unwrap();
        let off2_hash = crate::relocate::hash_file_blake3(&off2_orig_tmp).unwrap();
        let outside_pointed_thumb = outside_dir.join("outside_pointed_thumb.jpg");
        fs::write(&outside_pointed_thumb, b"OUTSIDE_POINTED_MUST_NOT_BE_DELETED").unwrap();
        let off2_prev = thumbs_dir.join(format!("{off2_hash}_p2.jpg"));
        fs::write(&off2_prev, vec![20u8; 444]).unwrap();
        let (off2_id, _) =
            insert_test_photo(&pool, &off2_orig_tmp, &outside_pointed_thumb, &off2_prev).await;
        fs::remove_file(&off2_orig_tmp).unwrap();
        sqlx::query("UPDATE photos SET file_status = 'offline', decode_status = 'failed' WHERE id = ?")
            .bind(off2_id)
            .execute(&pool)
            .await
            .unwrap();

        // off3: decode_status='ok', file_status='offline'，原图仍在磁盘上（验证绝不删除任何磁盘原图）
        // 同时在 Unix 上验证 thumbs_dir 内指向外部文件的符号链接不会被误删目标
        let off3_orig = root_dir.join("still_on_disk_offline.jpg");
        fs::write(&off3_orig, b"USER_ORIGINAL_MUST_NEVER_BE_DELETED").unwrap();
        let secret_outside = outside_dir.join("secret_symlink_target.jpg");
        fs::write(&secret_outside, b"SYMLINK_TARGET_MUST_STAY").unwrap();
        #[cfg(unix)]
        let off3_thumb_path = {
            let link_path = thumbs_dir.join("evil_symlink_t2.jpg");
            std::os::unix::fs::symlink(&secret_outside, &link_path).unwrap();
            link_path
        };
        #[cfg(not(unix))]
        let off3_thumb_path = outside_dir.join("evil_non_unix_t2.jpg");
        let (off3_id, _) =
            insert_test_photo(&pool, &off3_orig, &off3_thumb_path, &outside_pointed_thumb).await;
        sqlx::query("UPDATE photos SET file_status = 'offline', decode_status = 'ok' WHERE id = ?")
            .bind(off3_id)
            .execute(&pool)
            .await
            .unwrap();

        // 为 5 张照片全部建立关联数据：tags/photo_tags, people/faces/face_scans, photo_embeddings, semantic_scans, favorites, photos_fts
        let tag_id: i64 = sqlx::query(
            "INSERT INTO tags (name, kind, color, created_at) VALUES ('测试标签', 'custom', NULL, ?)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();

        let person_id: i64 = sqlx::query(
            "INSERT INTO people (name, tag_id, created_at, updated_at) VALUES ('测试人物', NULL, ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();

        for (pid, fname) in [
            (ok1_id, "ok_01.jpg"),
            (ok2_id, "ok_02.jpg"),
            (off1_id, "IMG_0754.HEIC"),
            (off2_id, "IMG_0755.HEIC"),
            (off3_id, "still_on_disk_offline.jpg"),
        ] {
            sqlx::query("INSERT INTO favorites (photo_id, created_at) VALUES (?, ?)")
                .bind(pid)
                .bind(now)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO photo_tags (photo_id, tag_id, source, confidence, created_at) VALUES (?, ?, 'user', NULL, ?)",
            )
            .bind(pid)
            .bind(tag_id)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                r#"INSERT INTO faces
                   (photo_id, person_id, box_x1, box_y1, box_x2, box_y2, img_width, img_height,
                    score, landmarks, embedding, embedding_dim, model_version, crop_path, created_at)
                   VALUES (?, ?, 0.1, 0.1, 0.4, 0.4, 100, 100, 0.99, NULL, X'0000803F', 1, 1, NULL, ?)"#,
            )
            .bind(pid)
            .bind(person_id)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO face_scans (photo_id, status, face_count, model_version, error, scanned_at) VALUES (?, 'ok', 1, 1, NULL, ?)",
            )
            .bind(pid)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO photo_embeddings (photo_id, model_id, model_version, dim, dtype, embedding, indexed_at) VALUES (?, 'cn-clip-rn50', 1, 1, 'f32', X'0000803F', ?)",
            )
            .bind(pid)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO semantic_scans (photo_id, model_id, model_version, status, error, retry_count, input_source, indexed_at) VALUES (?, 'cn-clip-rn50', 1, 'ok', NULL, 0, 'thumb', ?)",
            )
            .bind(pid)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
            if fts_enabled {
                sqlx::query(
                    "INSERT INTO photos_fts (photo_id, file_name, location_text, people_text, tags_text, camera_text) VALUES (?, ?, '', '测试人物', '测试标签', '')",
                )
                .bind(pid)
                .bind(fname)
                .execute(&pool)
                .await
                .unwrap();
            }
        }

        // 1. Dry-run 预览：准确统计条数、解码失败数、安全缓存文件数与字节数，且不修改任何数据
        let expected_cache_bytes = 111 + 222 + 33 + 444;
        let preview = crate::relocate::preview_purge_offline(&pool, &thumbs_dir)
            .await
            .unwrap();
        assert_eq!(preview.offline_count, 3);
        assert_eq!(preview.decode_failed_count, 2);
        assert_eq!(preview.cache_file_count, 4);
        assert_eq!(preview.cache_total_bytes, expected_cache_bytes);
        assert_eq!(preview.samples.len(), 3);
        assert!(preview
            .samples
            .iter()
            .all(|s| !s.file_name.is_empty() && !s.old_path.is_empty() && !s.reason.is_empty()));

        // 确认 Dry-run 绝未改动任何表或磁盘文件
        let count_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM photos")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count_before, 5);
        assert!(off1_thumb.exists());
        assert!(off1_prev.exists());
        assert!(off1_old_v1.exists());
        assert!(off2_prev.exists());
        let audit_before: Option<String> = sqlx::query_scalar(
            "SELECT value FROM user_settings WHERE key = ?",
        )
        .bind(crate::relocate::SETTING_OFFLINE_PURGE_AUDIT)
        .fetch_optional(&pool)
        .await
        .unwrap();
        assert!(audit_before.is_none());

        // 2. 执行清理
        let result = crate::relocate::purge_offline_photos(&pool, &thumbs_dir)
            .await
            .unwrap();
        assert_eq!(result.deleted_count, 3);
        assert_eq!(result.deleted_cache_files, 4);
        assert_eq!(result.freed_cache_bytes, expected_cache_bytes);
        assert!(result.failures.is_empty());

        // 断言只删了那 3 条 offline，2 条 ok 完整保留
        let remaining_ids: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM photos ORDER BY id ASC")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(remaining_ids, vec![ok1_id, ok2_id]);

        // 断言关联子表（photo_tags / faces / face_scans / photo_embeddings / semantic_scans / favorites / photos_fts）
        // 的离线行全部消失，且 ok1/ok2 的关联行完好无损
        for table in [
            "favorites",
            "photo_tags",
            "faces",
            "face_scans",
            "photo_embeddings",
            "semantic_scans",
        ] {
            let offline_left: i64 = sqlx::query_scalar(&format!(
                "SELECT COUNT(*) FROM {table} WHERE photo_id IN (?, ?, ?)"
            ))
            .bind(off1_id)
            .bind(off2_id)
            .bind(off3_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(offline_left, 0, "{table} should have 0 rows for purged offline photos");

            let ok_left: i64 = sqlx::query_scalar(&format!(
                "SELECT COUNT(*) FROM {table} WHERE photo_id IN (?, ?)"
            ))
            .bind(ok1_id)
            .bind(ok2_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(ok_left, 2, "{table} should retain both ok photos");
        }
        if fts_enabled {
            let fts_offline_left: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM photos_fts WHERE photo_id IN (?, ?, ?)",
            )
            .bind(off1_id)
            .bind(off2_id)
            .bind(off3_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(fts_offline_left, 0, "photos_fts offline rows must be deleted");

            let fts_ok_left: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM photos_fts WHERE photo_id IN (?, ?)",
            )
            .bind(ok1_id)
            .bind(ok2_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(fts_ok_left, 2, "photos_fts ok rows must remain");
        }

        // 断言 thumbs 目录内离线缓存被删除，在线照片缓存完好
        assert!(!off1_thumb.exists());
        assert!(!off1_prev.exists());
        assert!(!off1_old_v1.exists());
        assert!(!off2_prev.exists());
        assert!(ok1_thumb.exists());
        assert!(ok1_prev.exists());
        assert!(ok2_thumb.exists());
        assert!(ok2_prev.exists());

        // 断言目录外同名文件、外部指向文件、符号链接目标、.dtrash 文件与所有用户原图完好无损
        assert!(outside_same_name.exists(), "目录外同名文件绝不能被删");
        assert!(outside_pointed_thumb.exists(), "thumbs_dir 之外的 DB 路径文件绝不能被删");
        assert!(secret_outside.exists(), "符号链接指向的外部文件绝不能被删");
        assert!(dtrash_heic.exists(), ".dtrash 内用户文件绝不能被删");
        assert!(off3_orig.exists(), "磁盘上存在的原图绝不能被删");
        assert!(ok1_path.exists());
        assert!(ok2_path.exists());

        // 断言审计摘要已写入 user_settings
        let audit_json_str: String = sqlx::query_scalar(
            "SELECT value FROM user_settings WHERE key = ?",
        )
        .bind(crate::relocate::SETTING_OFFLINE_PURGE_AUDIT)
        .fetch_one(&pool)
        .await
        .unwrap();
        let audit_json: serde_json::Value = serde_json::from_str(&audit_json_str).unwrap();
        assert_eq!(audit_json["count"].as_u64(), Some(3));
        assert_eq!(audit_json["decode_failed_count"].as_u64(), Some(2));
        assert!(audit_json["purged_at"].as_i64().unwrap_or(0) > 0);
        assert_eq!(audit_json["records"].as_array().map(|a| a.len()), Some(3));

        // 3. 重复执行第二次：幂等返回 deleted_count=0 且不报错，不误删 ok 记录，且保留原审计摘要
        let second = crate::relocate::purge_offline_photos(&pool, &thumbs_dir)
            .await
            .unwrap();
        assert_eq!(second.deleted_count, 0);
        assert_eq!(second.deleted_cache_files, 0);
        assert_eq!(second.freed_cache_bytes, 0);
        assert!(second.failures.is_empty());

        let remaining_after_second: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM photos")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(remaining_after_second, 2);

        let audit_after_second: String = sqlx::query_scalar(
            "SELECT value FROM user_settings WHERE key = ?",
        )
        .bind(crate::relocate::SETTING_OFFLINE_PURGE_AUDIT)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audit_after_second, audit_json_str);

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    /// 验证即使外键关闭（foreign_keys=OFF）显式删除仍能清干净全部子表，且 preview 样例截断在前 20 条
    #[tokio::test]
    async fn purge_offline_explicit_child_delete_without_fk_and_preview_caps_at_20() {
        let base = temp_dir("purge-no-fk-cap20");
        let root_dir = base.join("library");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&root_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let db_path = base.join("test.db");
        let init_pool = create_migrated_temp_pool(&db_path).await;
        init_pool.close().await;

        // 故意以 foreign_keys(false) 重新打开，验证显式子表清理不依赖 PRAGMA foreign_keys
        let opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(false)
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();

        let now = chrono::Utc::now().timestamp();
        let tag_id: i64 = sqlx::query(
            "INSERT INTO tags (name, kind, color, created_at) VALUES ('批量测试', 'custom', NULL, ?)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();

        for i in 1..=25i64 {
            let p = root_dir.join(format!("offline_{i:02}.heic"));
            fs::write(&p, format!("OFFLINE_PAYLOAD_{i:02}")).unwrap();
            let t = thumbs_dir.join(format!("off_{i:02}_t2.jpg"));
            fs::write(&t, vec![i as u8; 10]).unwrap();
            let (pid, _) = insert_test_photo(&pool, &p, &t, &t).await;
            fs::remove_file(&p).unwrap();
            sqlx::query("UPDATE photos SET file_status = 'offline', decode_status = 'failed' WHERE id = ?")
                .bind(pid)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO favorites (photo_id, created_at) VALUES (?, ?)")
                .bind(pid)
                .bind(now)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO photo_tags (photo_id, tag_id, source, confidence, created_at) VALUES (?, ?, 'user', NULL, ?)",
            )
            .bind(pid)
            .bind(tag_id)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO photo_embeddings (photo_id, model_id, model_version, dim, dtype, embedding, indexed_at) VALUES (?, 'cn-clip-rn50', 1, 1, 'f32', X'0000803F', ?)",
            )
            .bind(pid)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        }

        let preview = crate::relocate::preview_purge_offline(&pool, &thumbs_dir)
            .await
            .unwrap();
        assert_eq!(preview.offline_count, 25);
        assert_eq!(preview.decode_failed_count, 25);
        assert_eq!(preview.cache_file_count, 25);
        assert_eq!(preview.cache_total_bytes, 250);
        assert_eq!(preview.samples.len(), 20, "preview 样例应截断为前 20 条");

        let res = crate::relocate::purge_offline_photos(&pool, &thumbs_dir)
            .await
            .unwrap();
        assert_eq!(res.deleted_count, 25);
        assert_eq!(res.deleted_cache_files, 25);
        assert_eq!(res.freed_cache_bytes, 250);
        assert!(res.failures.is_empty());

        for table in ["photos", "favorites", "photo_tags", "photo_embeddings"] {
            let left: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(left, 0, "{table} should be empty even with foreign_keys=OFF");
        }

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    async fn insert_test_face(pool: &sqlx::SqlitePool, photo_id: i64, person_id: i64, seed: f32) {
        let now = chrono::Utc::now().timestamp();
        let emb = crate::face::embedding_to_blob(&[seed, 1.0 - seed]);
        sqlx::query(
            r#"INSERT INTO faces
               (photo_id, person_id, box_x1, box_y1, box_x2, box_y2, img_width, img_height,
                score, landmarks, embedding, embedding_dim, model_version, crop_path, created_at)
               VALUES (?, ?, 0.1, 0.1, 0.5, 0.5, 400, 400, 0.95, '[]', ?, 2, 1, NULL, ?)"#,
        )
        .bind(photo_id)
        .bind(person_id)
        .bind(emb)
        .bind(now)
        .execute(pool)
        .await
        .expect("insert test face");
    }

    #[tokio::test]
    async fn merge_people_transfers_faces_aliases_dedups_tags_writes_audit_and_updates_fts() {
        let base = temp_dir("merge-people-full");
        let root_dir = base.join("lib");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&root_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let db_path = base.join("merge_test.db");
        let pool = create_migrated_temp_pool(&db_path).await;
        let now = chrono::Utc::now().timestamp();

        // 造 4 张真实文件并入库：P1, P2, P3, P4
        let mut photo_ids = Vec::new();
        for i in 1..=4 {
            let p = root_dir.join(format!("portrait_{i}.jpg"));
            fs::write(&p, format!("PHOTO_CONTENT_{i}")).unwrap();
            let t = thumbs_dir.join(format!("portrait_{i}_t2.jpg"));
            fs::write(&t, format!("THUMB_{i}")).unwrap();
            let (pid, _) = insert_test_photo(&pool, &p, &t, &t).await;
            photo_ids.push(pid);
        }
        let [p1, p2, p3, p4] = [photo_ids[0], photo_ids[1], photo_ids[2], photo_ids[3]];

        // 人物 A（阿强）：3 张照片（P1, P2, P3）、4 张脸（P1 有 2 张脸，P2 1 张，P3 1 张）
        let person_a: i64 = sqlx::query(
            "INSERT INTO people (name, tag_id, created_at, updated_at) VALUES ('阿强', NULL, ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();
        insert_test_face(&pool, p1, person_a, 0.2).await;
        insert_test_face(&pool, p1, person_a, 0.25).await;
        insert_test_face(&pool, p2, person_a, 0.3).await;
        insert_test_face(&pool, p3, person_a, 0.35).await;

        // 人物 B（大强）：2 张照片（P3, P4）、2 张脸（与 A 共享 P3）
        let person_b: i64 = sqlx::query(
            "INSERT INTO people (name, tag_id, created_at, updated_at) VALUES ('大强', NULL, ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();
        insert_test_face(&pool, p3, person_b, 0.8).await;
        insert_test_face(&pool, p4, person_b, 0.85).await;

        // 同步 A 与 B 的人物标签（P3 同时有 人物:阿强 与 人物:大强）
        crate::face_db::sync_person_tag(&pool, person_a).await.unwrap();
        crate::face_db::sync_person_tag(&pool, person_b).await.unwrap();

        // A 绑定两个别名（含 is_self=1），B 绑定一个别名
        sqlx::query(
            "INSERT INTO person_aliases (alias, person_id, is_self, created_at) VALUES ('强哥', ?, 0, ?)",
        )
        .bind(person_a)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO person_aliases (alias, person_id, is_self, created_at) VALUES ('我自己', ?, 1, ?)",
        )
        .bind(person_a)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO person_aliases (alias, person_id, is_self, created_at) VALUES ('老强', ?, 0, ?)",
        )
        .bind(person_b)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        // 初始化 FTS5 并做初次同步
        let fts_ok = crate::search::fts::ensure_fts_table(&pool).await.unwrap();
        assert!(fts_ok, "bundled SQLite in ops-verify should enable FTS5");
        crate::search::fts::sync_photos_fts(&pool, None).await.unwrap();

        // 1. 断言：merge(source=A, target=A) 报错且数据不变
        let self_err = crate::face_db::merge_people(&pool, person_a, person_a)
            .await
            .expect_err("self-merge must fail");
        assert!(
            self_err.to_string().contains("不能把人物合并到自己"),
            "unexpected self-merge error: {self_err}"
        );
        let people_before = crate::face_db::list_people(&pool).await.unwrap();
        assert_eq!(people_before.len(), 2);
        let a_before = people_before.iter().find(|p| p.id == person_a).unwrap();
        let b_before = people_before.iter().find(|p| p.id == person_b).unwrap();
        assert_eq!((a_before.photo_count, a_before.face_count), (3, 4));
        assert_eq!((b_before.photo_count, b_before.face_count), (2, 2));
        assert!(
            crate::db::get_setting(&pool, crate::face_db::SETTING_MERGE_AUDIT)
                .await
                .unwrap()
                .is_none(),
            "failed self-merge must not write audit record"
        );

        // 2. 断言：源不存在 / 目标不存在给出清晰错误
        let missing_src = crate::face_db::merge_people(&pool, 99999, person_b)
            .await
            .expect_err("missing source must fail");
        assert!(missing_src.to_string().contains("源人物(#99999)不存在"));
        let missing_tgt = crate::face_db::merge_people(&pool, person_a, 88888)
            .await
            .expect_err("missing target must fail");
        assert!(missing_tgt.to_string().contains("目标人物(#88888)不存在"));

        // 3. 执行真实合并：把 A 并入 B，并按 commands::merge_people 同链路刷新 FTS
        crate::face_db::merge_people(&pool, person_a, person_b)
            .await
            .expect("merge A into B");
        crate::search::fts::sync_photos_fts(&pool, None)
            .await
            .expect("sync FTS after merge");

        // 4. 断言：A 行被删，只剩 B，且 B 照片数=去重后 4 张、人脸数=6 张
        let people_after = crate::face_db::list_people(&pool).await.unwrap();
        assert_eq!(people_after.len(), 1);
        let b_after = &people_after[0];
        assert_eq!(b_after.id, person_b);
        assert_eq!(b_after.name.as_deref(), Some("大强"));
        assert_eq!(b_after.photo_count, 4, "3 + 2 - 1 shared = 4 deduplicated photos");
        assert_eq!(b_after.face_count, 6, "4 + 2 = 6 total faces");

        let a_row_exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM people WHERE id = ?)")
                .bind(person_a)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!a_row_exists, "source person row must be deleted");

        // 5. 断言：A 的照片与脸全部指向 B
        let faces_on_a: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM faces WHERE person_id = ?")
                .bind(person_a)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(faces_on_a, 0);
        let faces_on_b: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM faces WHERE person_id = ?")
                .bind(person_b)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(faces_on_b, 6);
        let b_photo_ids = crate::face_db::person_photo_ids(&pool, person_b)
            .await
            .unwrap();
        assert_eq!(b_photo_ids, vec![p1, p2, p3, p4]);

        // 6. 断言：别名全部改指 B（含原属于 A 的两个别名）
        let alias_rows =
            sqlx::query("SELECT alias, person_id, is_self FROM person_aliases ORDER BY alias")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(alias_rows.len(), 3, "all 3 aliases must survive merge");
        for row in &alias_rows {
            let pid: i64 = row.get("person_id");
            assert_eq!(pid, person_b, "alias {} must point to target B", row.get::<String, _>("alias"));
        }

        // 7. 断言：photo_tags 无重复，人物:大强 精确覆盖 P1..P4，人物:阿强 已清理
        let dup_tag_rows: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM (SELECT photo_id, tag_id FROM photo_tags GROUP BY photo_id, tag_id HAVING COUNT(*) > 1)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(dup_tag_rows, 0);

        let b_tagged_photos: Vec<i64> = sqlx::query_scalar(
            r#"SELECT pt.photo_id
               FROM photo_tags pt
               INNER JOIN tags t ON t.id = pt.tag_id
               WHERE t.name = '人物:大强'
               ORDER BY pt.photo_id"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(b_tagged_photos, vec![p1, p2, p3, p4]);

        let a_tag_left: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tags WHERE name = '人物:阿强'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(a_tag_left, 0, "unused source person tag should be cleaned up");

        // 8. 断言：FTS 能搜到合并后的全部 4 张照片（通过人物标签、目标名、以及迁过来的别名）
        let (hits_tag, channel_tag) = crate::search::fts::search_keywords(&pool, "人物:大强", false)
            .await
            .unwrap();
        assert_eq!(channel_tag, "fts5");
        let mut hit_tag_ids: Vec<i64> = hits_tag.keys().copied().collect();
        hit_tag_ids.sort_unstable();
        assert_eq!(hit_tag_ids, vec![p1, p2, p3, p4]);

        let (hits_alias, _) = crate::search::fts::search_keywords(&pool, "我自己", false)
            .await
            .unwrap();
        let mut hit_alias_ids: Vec<i64> = hits_alias.keys().copied().collect();
        hit_alias_ids.sort_unstable();
        assert_eq!(hit_alias_ids, vec![p1, p2, p3, p4]);

        // 9. 断言：user_settings 审计记录准确完整
        let audit_raw = crate::db::get_setting(&pool, crate::face_db::SETTING_MERGE_AUDIT)
            .await
            .unwrap()
            .expect("audit record must exist in user_settings");
        let audit_entries: Vec<serde_json::Value> = serde_json::from_str(&audit_raw).unwrap();
        assert_eq!(audit_entries.len(), 1);
        let entry = &audit_entries[0];
        assert_eq!(entry["source_id"], person_a);
        assert_eq!(entry["source_name"], "阿强");
        assert_eq!(entry["source_photo_count"], 3);
        assert_eq!(entry["source_face_count"], 4);
        assert_eq!(entry["target_id"], person_b);
        assert_eq!(entry["target_name"], "大强");
        assert_eq!(entry["target_photo_count"], 2);
        assert_eq!(entry["target_face_count"], 2);
        assert_eq!(entry["result_name"], "大强");
        assert!(entry["at"].as_i64().unwrap() > 0);
        assert!(entry["at_iso"].as_str().unwrap().contains('T'));

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn merge_people_unnamed_target_inherits_source_name_and_appends_audit() {
        let base = temp_dir("merge-people-inherit-name");
        let root_dir = base.join("lib");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&root_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let db_path = base.join("merge_inherit.db");
        let pool = create_migrated_temp_pool(&db_path).await;
        let now = chrono::Utc::now().timestamp();

        let mut photo_ids = Vec::new();
        for i in 1..=3 {
            let p = root_dir.join(format!("family_{i}.jpg"));
            fs::write(&p, format!("FAMILY_PHOTO_{i}")).unwrap();
            let t = thumbs_dir.join(format!("family_{i}_t2.jpg"));
            fs::write(&t, format!("FAMILY_THUMB_{i}")).unwrap();
            let (pid, _) = insert_test_photo(&pool, &p, &t, &t).await;
            photo_ids.push(pid);
        }
        let [p1, p2, p3] = [photo_ids[0], photo_ids[1], photo_ids[2]];

        // S1 已命名「妈妈」，T 未命名，S2 未命名
        let s1: i64 = sqlx::query(
            "INSERT INTO people (name, tag_id, created_at, updated_at) VALUES ('妈妈', NULL, ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();
        let target: i64 = sqlx::query(
            "INSERT INTO people (name, tag_id, created_at, updated_at) VALUES (NULL, NULL, ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();
        let s2: i64 = sqlx::query(
            "INSERT INTO people (name, tag_id, created_at, updated_at) VALUES (NULL, NULL, ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();

        insert_test_face(&pool, p1, s1, 0.1).await;
        insert_test_face(&pool, p2, target, 0.2).await;
        insert_test_face(&pool, p3, s2, 0.3).await;
        crate::face_db::sync_person_tag(&pool, s1).await.unwrap();

        // 连续两次合并：S1 -> target，再 S2 -> target
        crate::face_db::merge_people(&pool, s1, target).await.unwrap();
        crate::face_db::merge_people(&pool, s2, target).await.unwrap();

        let remaining = crate::face_db::list_people(&pool).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, target);
        assert_eq!(remaining[0].name.as_deref(), Some("妈妈"));
        assert_eq!(remaining[0].photo_count, 3);
        assert_eq!(remaining[0].face_count, 3);

        // 确认 人物:妈妈 标签已覆盖全部 3 张照片
        let tagged: Vec<i64> = sqlx::query_scalar(
            r#"SELECT pt.photo_id
               FROM photo_tags pt
               INNER JOIN tags t ON t.id = pt.tag_id
               WHERE t.name = '人物:妈妈'
               ORDER BY pt.photo_id"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(tagged, vec![p1, p2, p3]);

        // 确认审计日志追加保留两条记录
        let audit_raw = crate::db::get_setting(&pool, crate::face_db::SETTING_MERGE_AUDIT)
            .await
            .unwrap()
            .unwrap();
        let entries: Vec<serde_json::Value> = serde_json::from_str(&audit_raw).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["source_id"], s1);
        assert_eq!(entries[0]["target_name"], serde_json::Value::Null);
        assert_eq!(entries[0]["result_name"], "妈妈");
        assert_eq!(entries[1]["source_id"], s2);
        assert_eq!(entries[1]["target_name"], "妈妈");
        assert_eq!(entries[1]["target_photo_count"], 2);
        assert_eq!(entries[1]["result_name"], "妈妈");

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    // ───────────────────────── 便携模式（paths.rs）验收测试 ─────────────────────────

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    async fn open_migrated_db(db_path: &Path) -> sqlx::SqlitePool {
        let opts = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(opts)
            .await
            .expect("open sqlite db");
        sqlx::migrate!("../migrations")
            .run(&pool)
            .await
            .expect("run migrations");
        pool
    }

    #[tokio::test]
    async fn portable_env_override_writes_db_to_custom_dir_and_leaves_profile_untouched() {
        let base = temp_dir("portable-env");
        let custom_dir = base.join("custom-data");
        let exe_dir = base.join("app-bin");
        let profile_dir = base.join("mock-appdata");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&profile_dir).unwrap();

        let resolved = {
            let _guard = ENV_LOCK.lock().unwrap();
            let prev = std::env::var(crate::paths::ENV_DATA_DIR).ok();
            std::env::set_var(crate::paths::ENV_DATA_DIR, &custom_dir);
            let res =
                crate::paths::AppPaths::resolve_from_env_and_dirs(Some(&exe_dir), &profile_dir);
            match prev {
                Some(v) => std::env::set_var(crate::paths::ENV_DATA_DIR, v),
                None => std::env::remove_var(crate::paths::ENV_DATA_DIR),
            }
            res.expect("resolve with TIMEREEL_DATA_DIR")
        };

        assert_eq!(resolved.mode, crate::paths::StorageMode::Portable);
        assert_eq!(resolved.source, crate::paths::DataDirSource::EnvOverride);
        assert_eq!(resolved.data_root(), custom_dir.as_path());
        assert!(resolved.fallback_reason.is_none());
        assert!(resolved
            .format_startup_log_line()
            .contains("mode=portable"));

        let db_path = resolved.db_path();
        assert_eq!(db_path, custom_dir.join("time-reel.db"));
        let pool = open_migrated_db(&db_path).await;
        resolved.append_startup_log();

        assert!(db_path.is_file(), "time-reel.db 应落在 TIMEREEL_DATA_DIR 下");
        assert!(resolved.startup_log_path().is_file(), "启动日志应落在 data_root/logs 下");

        // 模拟的 %APPDATA% 目录里不应出现任何新文件
        let profile_entries: Vec<_> = fs::read_dir(&profile_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(
            profile_entries.is_empty(),
            "设置 TIMEREEL_DATA_DIR 时 profile 目录不能有任何新文件: {profile_entries:?}"
        );

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn portable_flag_and_existing_data_dir_resolve_next_to_exe() {
        let base = temp_dir("portable-flag");
        let exe_with_flag = base.join("exe-flag");
        let exe_with_data = base.join("exe-data");
        let profile_dir = base.join("mock-appdata");
        fs::create_dir_all(&exe_with_flag).unwrap();
        fs::create_dir_all(exe_with_data.join("data")).unwrap();
        fs::create_dir_all(&profile_dir).unwrap();

        // 情况 A：无环境变量，但 exe 同级有空 portable.flag → 自动创建并落入 exe/data
        fs::write(exe_with_flag.join("portable.flag"), b"").unwrap();
        let p_flag = crate::paths::AppPaths::resolve_with_inputs(
            None,
            Some(&exe_with_flag),
            &profile_dir,
        )
        .expect("resolve with portable.flag");
        assert_eq!(p_flag.mode, crate::paths::StorageMode::Portable);
        assert_eq!(p_flag.source, crate::paths::DataDirSource::PortableFlag);
        assert_eq!(p_flag.data_root(), exe_with_flag.join("data").as_path());
        assert!(exe_with_flag.join("data").is_dir());

        let pool = open_migrated_db(&p_flag.db_path()).await;
        assert!(exe_with_flag.join("data").join("time-reel.db").is_file());
        pool.close().await;

        // 情况 B：无环境变量、无 portable.flag，但已存在 exe/data 目录 → 同样进入便携模式
        let p_data = crate::paths::AppPaths::resolve_with_inputs(
            None,
            Some(&exe_with_data),
            &profile_dir,
        )
        .expect("resolve with existing data/");
        assert_eq!(p_data.mode, crate::paths::StorageMode::Portable);
        assert_eq!(p_data.source, crate::paths::DataDirSource::PortableDataDir);
        assert_eq!(p_data.data_root(), exe_with_data.join("data").as_path());

        // profile 目录依然完全干净
        assert_eq!(fs::read_dir(&profile_dir).unwrap().count(), 0);

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn profile_default_when_no_env_no_flag_and_no_data_dir() {
        let base = temp_dir("profile-default");
        let exe_dir = base.join("exe-clean");
        let profile_dir = base.join("mock-appdata");
        fs::create_dir_all(&exe_dir).unwrap();

        // 空白环境变量字符串应被视为未设置
        let resolved = crate::paths::AppPaths::resolve_with_inputs(
            Some("   "),
            Some(&exe_dir),
            &profile_dir,
        )
        .expect("resolve default profile");

        assert_eq!(resolved.mode, crate::paths::StorageMode::Profile);
        assert_eq!(resolved.source, crate::paths::DataDirSource::ProfileDefault);
        assert_eq!(resolved.data_root(), profile_dir.as_path());
        assert!(resolved.fallback_reason.is_none());
        assert!(resolved.format_startup_log_line().contains("mode=profile"));

        let info = resolved.to_storage_info();
        assert!(!info.fallback_occurred);
        assert!(info.can_convert_to_portable);

        let pool = open_migrated_db(&resolved.db_path()).await;
        assert!(profile_dir.join("time-reel.db").is_file());
        assert!(
            !exe_dir.join("data").exists(),
            "非便携模式不应在 exe 旁边创建 data 目录"
        );
        pool.close().await;

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn portable_unwritable_data_dir_falls_back_to_profile_with_clear_error() {
        let base = temp_dir("portable-readonly");
        let profile_dir = base.join("mock-appdata");
        fs::create_dir_all(&profile_dir).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            // 场景 1：exe 目录只读（含 portable.flag，无法创建 data/）
            let ro_exe = base.join("program-files-sim");
            fs::create_dir_all(&ro_exe).unwrap();
            fs::write(ro_exe.join("portable.flag"), b"").unwrap();
            fs::set_permissions(&ro_exe, fs::Permissions::from_mode(0o555)).unwrap();

            let res1 = crate::paths::AppPaths::resolve_with_inputs(
                None,
                Some(&ro_exe),
                &profile_dir,
            )
            .expect("should fallback instead of crashing");

            // 先恢复权限以便清理
            fs::set_permissions(&ro_exe, fs::Permissions::from_mode(0o755)).unwrap();

            assert_eq!(res1.mode, crate::paths::StorageMode::Profile);
            assert_eq!(res1.source, crate::paths::DataDirSource::ProfileFallback);
            assert_eq!(res1.data_root(), profile_dir.as_path());
            let reason1 = res1.fallback_reason.as_deref().unwrap_or("");
            assert!(
                reason1.contains("不可写") && reason1.contains("回退"),
                "应返回清晰的回退原因: {reason1}"
            );
            let info1 = res1.to_storage_info();
            assert!(info1.fallback_occurred);
            assert_eq!(
                info1.attempted_dir.as_deref(),
                Some(ro_exe.join("data").to_string_lossy().as_ref())
            );

            // 场景 2：data/ 已存在但本身只读（chmod 0555）→ 探针写入失败并回退
            let exe2 = base.join("exe-ro-data");
            let ro_data = exe2.join("data");
            fs::create_dir_all(&ro_data).unwrap();
            fs::write(exe2.join("portable.flag"), b"").unwrap();
            fs::set_permissions(&ro_data, fs::Permissions::from_mode(0o555)).unwrap();

            let res2 = crate::paths::AppPaths::resolve_with_inputs(
                None,
                Some(&exe2),
                &profile_dir,
            )
            .expect("should fallback on read-only existing data/");

            fs::set_permissions(&ro_data, fs::Permissions::from_mode(0o755)).unwrap();

            assert_eq!(res2.mode, crate::paths::StorageMode::Profile);
            assert_eq!(res2.source, crate::paths::DataDirSource::ProfileFallback);
            assert_eq!(res2.data_root(), profile_dir.as_path());
            assert!(res2.fallback_reason.is_some());

            // 回退后的 profile 库应可正常初始化
            let pool = open_migrated_db(&res2.db_path()).await;
            assert!(profile_dir.join("time-reel.db").is_file());
            pool.close().await;
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn convert_profile_to_portable_copies_everything_rebases_caches_and_preserves_original() {
        let base = temp_dir("convert-portable");
        let exe_dir = base.join("app");
        let profile_dir = base.join("mock-appdata");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&profile_dir).unwrap();

        let paths = crate::paths::AppPaths::resolve_with_inputs(
            None,
            Some(&exe_dir),
            &profile_dir,
        )
        .unwrap();
        assert_eq!(paths.mode, crate::paths::StorageMode::Profile);

        // 准备真实 profile 库 + thumbs + faces + models/face
        let pool = open_migrated_db(&paths.db_path()).await;
        let orig_thumb = paths.thumbs_dir().join("abc123_v2.jpg");
        let orig_preview = paths.thumbs_dir().join("abc123_preview_v2.jpg");
        let orig_face = paths.faces_dir().join("face_1.jpg");
        let orig_model = paths.face_models_dir().join("det_10g.onnx");
        fs::create_dir_all(paths.thumbs_dir()).unwrap();
        fs::create_dir_all(paths.faces_dir()).unwrap();
        fs::create_dir_all(paths.face_models_dir()).unwrap();
        fs::write(&orig_thumb, b"THUMB_BYTES").unwrap();
        fs::write(&orig_preview, b"PREVIEW_BYTES").unwrap();
        fs::write(&orig_face, b"FACE_CROP_BYTES").unwrap();
        fs::write(&orig_model, b"MOCK_ONNX_MODEL").unwrap();

        let now = 1_750_000_000i64;
        let photo_id: i64 = sqlx::query(
            r#"INSERT INTO photos (
                file_path, file_name, file_size, format, content_hash,
                decode_status, thumb_path, preview_path, created_at, updated_at
            ) VALUES (?, 'a.jpg', 123, 'jpg', 'abc123', 'ok', ?, ?, ?, ?)"#,
        )
        .bind("/photos/a.jpg")
        .bind(orig_thumb.to_string_lossy().into_owned())
        .bind(orig_preview.to_string_lossy().into_owned())
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();

        sqlx::query(
            r#"INSERT INTO faces (
                photo_id, person_id, box_x1, box_y1, box_x2, box_y2,
                img_width, img_height, score, embedding, embedding_dim, model_version,
                crop_path, created_at
            ) VALUES (?, NULL, 0.1, 0.1, 0.3, 0.3, 800, 600, 0.99, ?, 4, 1, ?, ?)"#,
        )
        .bind(photo_id)
        .bind(vec![0u8; 16])
        .bind(orig_face.to_string_lossy().into_owned())
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        // 执行「转为便携模式」（仅复制，绝不删原库）
        let report = crate::paths::convert_profile_to_portable(&pool, &paths)
            .await
            .expect("convert profile to portable");

        assert!(report.original_preserved);
        assert!(report.message.contains("已复制到 data\\"));
        assert!(report.message.contains("重启后生效"));
        assert!(report.copied_files >= 5); // db + thumb + preview + face + model
        assert_eq!(report.rebased_cache_rows, 2); // 1 photo row + 1 face row

        // 校验便携目录产物与 portable.flag
        let flag = exe_dir.join("portable.flag");
        let new_data = exe_dir.join("data");
        assert!(flag.is_file());
        assert_eq!(fs::metadata(&flag).unwrap().len(), 0);
        assert!(new_data.join("time-reel.db").is_file());
        assert_eq!(
            fs::read(new_data.join("thumbs").join("abc123_v2.jpg")).unwrap(),
            b"THUMB_BYTES"
        );
        assert_eq!(
            fs::read(new_data.join("faces").join("face_1.jpg")).unwrap(),
            b"FACE_CROP_BYTES"
        );
        assert_eq!(
            fs::read(new_data.join("models").join("face").join("det_10g.onnx")).unwrap(),
            b"MOCK_ONNX_MODEL"
        );

        // 校验复制后的便携库可正常读取，且缓存路径已重锚定至新 data/
        let new_pool = open_migrated_db(&new_data.join("time-reel.db")).await;
        let row = sqlx::query("SELECT file_path, thumb_path, preview_path FROM photos WHERE id = ?")
            .bind(photo_id)
            .fetch_one(&new_pool)
            .await
            .unwrap();
        assert_eq!(row.get::<String, _>("file_path"), "/photos/a.jpg");
        assert_eq!(
            PathBuf::from(row.get::<String, _>("thumb_path")),
            new_data.join("thumbs").join("abc123_v2.jpg")
        );
        assert_eq!(
            PathBuf::from(row.get::<String, _>("preview_path")),
            new_data.join("thumbs").join("abc123_preview_v2.jpg")
        );
        let new_crop: String = sqlx::query_scalar("SELECT crop_path FROM faces LIMIT 1")
            .fetch_one(&new_pool)
            .await
            .unwrap();
        assert_eq!(PathBuf::from(new_crop), new_data.join("faces").join("face_1.jpg"));
        new_pool.close().await;

        // 严格校验：原 profile 库与所有缓存文件完好无损、原库路径未被篡改
        assert!(paths.db_path().is_file());
        assert_eq!(fs::read(&orig_thumb).unwrap(), b"THUMB_BYTES");
        assert_eq!(fs::read(&orig_preview).unwrap(), b"PREVIEW_BYTES");
        assert_eq!(fs::read(&orig_face).unwrap(), b"FACE_CROP_BYTES");
        assert_eq!(fs::read(&orig_model).unwrap(), b"MOCK_ONNX_MODEL");
        let orig_thumb_in_db: String =
            sqlx::query_scalar("SELECT thumb_path FROM photos WHERE id = ?")
                .bind(photo_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(PathBuf::from(orig_thumb_in_db), orig_thumb);

        // 模拟「重启」：再次解析时自动命中便携模式
        let after_restart = crate::paths::AppPaths::resolve_with_inputs(
            None,
            Some(&exe_dir),
            &profile_dir,
        )
        .unwrap();
        assert_eq!(after_restart.mode, crate::paths::StorageMode::Portable);
        assert_eq!(after_restart.data_root(), new_data.as_path());

        pool.close().await;
        let _ = fs::remove_dir_all(&base);
    }
}
