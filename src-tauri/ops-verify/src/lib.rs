//! Linux 独立验证入口：直接编译并测试真实 crate 中的 `src-tauri/src/models.rs` 与 `src-tauri/src/organize.rs`
//! 不复制业务代码、不依赖 `tauri` / `webkit2gtk`。

#[path = "../../src/models.rs"]
pub mod models;

#[path = "../../src/organize.rs"]
pub mod organize;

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
            Path::new(r"D:\照片")
        ));
        assert!(!is_same_or_inside_dir(
            Path::new(r"D:\照片导出"),
            Path::new(r"D:\照片")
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

    /// 基于真实 fixture (`/home/nan/agent-handoff/fixtures/tr-919.db`) 的全链路测试：
    /// 造 8 个真实临时文件并映射到临时副本 DB →
    /// 1) 复制到 `<分类>/<标签>/` 校验目录结构与字节内容完全一致
    /// 2) 测试同名冲突三种策略（skip / overwrite / rename）
    /// 3) 测试目标目录位于照片库内部被拦截拒绝
    /// 4) 测试移动模式（跨盘回退路径）校验源文件移走、目标内容一致、DB `file_path` 已同步更新
    #[tokio::test]
    async fn real_fixture_tr_919_end_to_end_copy_conflicts_guard_and_move() {
        let fixture_db = Path::new("/home/nan/agent-handoff/fixtures/tr-919.db");
        assert!(
            fixture_db.exists(),
            "缺少验收 fixture 数据库：{}",
            fixture_db.display()
        );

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
        let fixture_db = Path::new("/home/nan/agent-handoff/fixtures/tr-919.db");
        assert!(fixture_db.exists(), "缺少 fixture: {}", fixture_db.display());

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
}
