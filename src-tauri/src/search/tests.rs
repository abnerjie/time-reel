//! 搜索模块综合单测（不依赖 tauri，可在 Linux 独立验证 crate 与 Windows 真实 crate 双向运行）

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;

use super::engine::{
    list_person_aliases, list_search_history, upsert_person_alias, SearchEngine,
};
use super::fts::{
    ensure_fts_populated, ensure_fts_table, fts_table_exists, is_fts5_available, search_keywords,
    sync_photos_fts,
};
use super::parser::{QueryParser, RuleQueryParser, SearchDictionary};
use super::types::{
    DateRangeFilter, PersonFilter, PlaceFilter, SearchRequest, SearchSort, SemanticQueryStatus,
    StructuredFilters, TagFilter,
};

/// 外置验收 fixture 根目录（真实库副本 / 模型 / 标定缩略图，不入库）。
/// 用环境变量 `TIME_REEL_FIXTURES_DIR` 指定；未设置或文件不存在时，依赖它的测试自动跳过。
fn fixtures_root() -> std::path::PathBuf {
    std::env::var("TIME_REEL_FIXTURES_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("agent-handoff/fixtures"))
}

const MIGRATION_0001: &str = include_str!("../../migrations/0001_init.sql");
const MIGRATION_0002: &str = include_str!("../../migrations/0002_library_folders.sql");
const MIGRATION_0003: &str = include_str!("../../migrations/0003_tags.sql");
const MIGRATION_0004: &str = include_str!("../../migrations/0004_geocode_cache.sql");
const MIGRATION_0005: &str = include_str!("../../migrations/0005_faces.sql");
const MIGRATION_0006: &str = include_str!("../../migrations/0006_search.sql");

fn fixed_now() -> chrono::DateTime<Local> {
    let naive = NaiveDate::from_ymd_opt(2026, 12, 12)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap();
    Local
        .from_local_datetime(&naive)
        .earliest()
        .unwrap_or_else(Local::now)
}

fn local_ts(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> i64 {
    let naive = NaiveDate::from_ymd_opt(y, m, d)
        .unwrap()
        .and_hms_opt(h, min, s)
        .unwrap();
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.timestamp())
        .unwrap_or_else(|| naive.and_utc().timestamp())
}

fn sample_dict() -> SearchDictionary {
    let mut dict = SearchDictionary::default();
    dict.add_place("深圳市", &["地点:深圳市·南山区", "地点:深圳市·龙岗区"]);
    dict.add_place("南山区", &["地点:深圳市·南山区"]);
    dict.add_place("广东省", &["地点:深圳市·南山区", "地点:广州市·荔湾区"]);
    dict.add_place("香港", &["地点:香港·香港島", "地点:香港·九龍"]);
    dict.add_place("香港島", &["地点:香港·香港島"]);
    dict.add_place("澳門", &["地点:澳門", "地点:澳門·路氹填海區"]);
    dict.people.push(super::parser::PersonDictEntry {
        person_id: 10,
        name: "小丽".into(),
        normalized_key: "小丽".into(),
    });
    dict.people.push(super::parser::PersonDictEntry {
        person_id: 11,
        name: "张三".into(),
        normalized_key: "张三".into(),
    });
    dict.custom_tags.push(TagFilter {
        tag_id: 101,
        name: "旅行".into(),
    });
    dict.custom_tags.push(TagFilter {
        tag_id: 102,
        name: "2025年会".into(),
    });
    dict.all_tags_by_name.insert(
        "截图".into(),
        TagFilter {
            tag_id: 12,
            name: "截图".into(),
        },
    );
    dict.all_tags_by_name.insert(
        "广角".into(),
        TagFilter {
            tag_id: 11,
            name: "广角".into(),
        },
    );
    dict.cameras = vec![
        "Canon EOS 5D Mark III".into(),
        "iPhone 17 Pro Max".into(),
        "Canon".into(),
        "Apple".into(),
    ];
    dict
}

async fn setup_memory_db() -> SqlitePool {
    let opts = SqliteConnectOptions::new()
        .filename(":memory:")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .expect("open memory sqlite");

    for sql in [
        MIGRATION_0001,
        MIGRATION_0002,
        MIGRATION_0003,
        MIGRATION_0004,
        MIGRATION_0005,
        MIGRATION_0006,
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.expect("run migration");
    }
    pool
}

async fn seed_test_library(pool: &SqlitePool) {
    let now = 1_765_000_000_i64;
    // 插入 5 张覆盖不同时间/地点/人物/相机/方向/收藏的照片
    let photos = [
        (
            1_i64,
            "/p/sz_canon_202508.jpg",
            "IMG_SZ_20250815_CAT.jpg",
            4000_i64,
            3000_i64,
            local_ts(2025, 8, 15, 18, 30, 0),
            Some("Canon"),
            Some("Canon EOS 5D Mark III"),
        ),
        (
            2_i64,
            "/p/hk_iphone_202602.jpg",
            "IMG_HK_20260205_NIGHT.jpg",
            3000_i64,
            4000_i64,
            local_ts(2026, 2, 5, 21, 0, 0),
            Some("Apple"),
            Some("iPhone 17 Pro Max"),
        ),
        (
            3_i64,
            "/p/sz_group_202608.jpg",
            "DSC_GROUP_HOTPOT.jpg",
            4000_i64,
            2667_i64,
            local_ts(2026, 8, 20, 19, 0, 0),
            Some("Sony"),
            Some("ILCE-7M4"),
        ),
        (
            4_i64,
            "/p/macao_202611.jpg",
            "IMG_MACAO_20261111.jpg",
            3000_i64,
            4000_i64,
            local_ts(2026, 11, 11, 14, 0, 0),
            Some("Apple"),
            Some("iPhone 16"),
        ),
        (
            5_i64,
            "/p/screenshot_202612.png",
            "Screenshot_20261210.png",
            1170_i64,
            2532_i64,
            local_ts(2026, 12, 10, 10, 0, 0),
            None,
            None,
        ),
    ];

    for (id, path, name, w, h, taken, make, model) in photos {
        sqlx::query(
            r#"INSERT INTO photos
               (id, file_path, file_name, file_size, content_hash, format, width, height,
                taken_at, camera_make, camera_model, decode_status, created_at, updated_at)
               VALUES (?, ?, ?, 1024, ?, 'jpg', ?, ?, ?, ?, ?, 'ok', ?, ?)"#,
        )
        .bind(id)
        .bind(path)
        .bind(name)
        .bind(format!("hash_{id}"))
        .bind(w)
        .bind(h)
        .bind(taken)
        .bind(make)
        .bind(model)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await
        .unwrap();
    }

    // 收藏：photo 1 & photo 3
    for pid in [1_i64, 3_i64] {
        sqlx::query("INSERT INTO favorites (photo_id, created_at) VALUES (?, ?)")
            .bind(pid)
            .bind(now)
            .execute(pool)
            .await
            .unwrap();
    }

    // geocode_cache
    sqlx::query(
        r#"INSERT INTO geocode_cache
           (coord_key, lat, lon, provider, country, state, city, district, label, created_at)
           VALUES
           ('22.54,113.94', 22.54, 113.94, 'nominatim', '中国', '广东省', '深圳市', '南山区', '深圳市·南山区', ?),
           ('22.28,114.17', 22.28, 114.17, 'nominatim', '中国', '香港', '香港', '香港島', '香港·香港島', ?),
           ('22.15,113.56', 22.15, 113.56, 'nominatim', '中国', '澳門', '澳門', '路氹填海區', '澳門·路氹填海區', ?)"#,
    )
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await
    .unwrap();

    // 标签
    let tags = [
        (1_i64, "地点:深圳市·南山区", "auto"),
        (2_i64, "地点:香港·香港島", "auto"),
        (3_i64, "地点:澳門·路氹填海區", "auto"),
        (4_i64, "横向", "auto"),
        (5_i64, "竖向", "auto"),
        (6_i64, "截图", "system"),
        (7_i64, "相机:Canon", "auto"),
        (8_i64, "猫", "custom"),
        (9_i64, "火锅", "custom"),
    ];
    for (tid, name, kind) in tags {
        sqlx::query("INSERT INTO tags (id, name, kind, created_at) VALUES (?, ?, ?, ?)")
            .bind(tid)
            .bind(name)
            .bind(kind)
            .bind(now)
            .execute(pool)
            .await
            .unwrap();
    }

    let photo_tags = [
        (1_i64, 1_i64, "auto"),
        (1, 4, "auto"),
        (1, 7, "auto"),
        (1, 8, "user"),
        (2, 2, "auto"),
        (2, 5, "auto"),
        (3, 1, "auto"),
        (3, 4, "auto"),
        (3, 9, "user"),
        (4, 3, "auto"),
        (4, 5, "auto"),
        (5, 6, "system"),
    ];
    for (pid, tid, src) in photo_tags {
        sqlx::query(
            "INSERT INTO photo_tags (photo_id, tag_id, source, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(pid)
        .bind(tid)
        .bind(src)
        .bind(now)
        .execute(pool)
        .await
        .unwrap();
    }

    // 人物与人脸：person 1 = 我（阿明），person 2 = 小丽（老婆）
    // photo 1 仅小丽（1 张脸）；photo 3 两人合照（2 张脸）
    sqlx::query("INSERT INTO people (id, name, created_at, updated_at) VALUES (1, '阿明', ?, ?), (2, '小丽', ?, ?)")
        .bind(now)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await
        .unwrap();

    let dummy_emb = vec![0u8; 16];
    let faces = [
        (1_i64, 1_i64, 2_i64), // photo 1: 小丽
        (2_i64, 3_i64, 1_i64), // photo 3: 阿明
        (3_i64, 3_i64, 2_i64), // photo 3: 小丽
    ];
    for (fid, pid, person_id) in faces {
        sqlx::query(
            r#"INSERT INTO faces
               (id, photo_id, person_id, box_x1, box_y1, box_x2, box_y2, img_width, img_height,
                score, embedding, embedding_dim, model_version, created_at)
               VALUES (?, ?, ?, 0.1, 0.1, 0.4, 0.4, 1000, 1000, 0.99, ?, 4, 1, ?)"#,
        )
        .bind(fid)
        .bind(pid)
        .bind(person_id)
        .bind(&dummy_emb)
        .bind(now)
        .execute(pool)
        .await
        .unwrap();
    }
}

// ───────────────────────── 1. 查询解析单测（>= 18 组中文用例） ─────────────────────────

#[test]
fn parse_chinese_queries_comprehensive() {
    let parser = RuleQueryParser;
    let dict = sample_dict();
    let now = fixed_now(); // 2026-12-12

    // 用例 1: 2025年8月
    let p1 = parser.parse("2025年8月", &dict, now);
    let dr1 = p1.filters.date_range.as_ref().expect("date_range");
    assert_eq!(dr1.label, "2025年8月");
    assert_eq!(dr1.start, local_ts(2025, 8, 1, 0, 0, 0));
    assert_eq!(dr1.end, local_ts(2025, 8, 31, 23, 59, 59));
    assert_eq!(p1.semantic_text, None);

    // 用例 2: 二零二五年八月（中文数字规范化）
    let p2 = parser.parse("二零二五年八月", &dict, now);
    assert_eq!(
        p2.filters.date_range.as_ref().map(|d| d.label.as_str()),
        Some("2025年8月")
    );

    // 用例 3: 去年冬天（2026 年视角 → 2025-12-01 ~ 2026-02-28）
    let p3 = parser.parse("去年冬天", &dict, now);
    let dr3 = p3.filters.date_range.as_ref().expect("last winter");
    assert_eq!(dr3.start, local_ts(2025, 12, 1, 0, 0, 0));
    assert_eq!(dr3.end, local_ts(2026, 2, 28, 23, 59, 59));
    assert_eq!(p3.semantic_text, None);

    // 用例 4: 2025年8月在深圳拍的照片
    let p4 = parser.parse("2025年8月在深圳拍的照片", &dict, now);
    assert_eq!(
        p4.filters.date_range.as_ref().map(|d| d.label.as_str()),
        Some("2025年8月")
    );
    assert_eq!(p4.filters.places.len(), 1);
    assert_eq!(p4.filters.places[0].term, "深圳");
    assert!(p4.filters.places[0].known_in_library);
    assert_eq!(p4.semantic_text, None);

    // 用例 5: 在深圳
    let p5 = parser.parse("在深圳", &dict, now);
    assert_eq!(p5.filters.places.len(), 1);
    assert_eq!(p5.filters.places[0].term, "深圳");
    assert!(p5.filters.places[0].known_in_library);

    // 用例 6: 香港（无介词直接命中本库词典）
    let p6 = parser.parse("香港", &dict, now);
    assert_eq!(p6.filters.places.len(), 1);
    assert_eq!(p6.filters.places[0].term, "香港");
    assert!(p6.filters.places[0].known_in_library);
    assert!(p6.filters.places[0]
        .matched_tag_names
        .contains(&"地点:香港·香港島".to_string()));

    // 用例 7: 简繁归一（香港岛 → 命中 香港·香港島；澳门 → 命中 澳門）
    let p7a = parser.parse("香港岛", &dict, now);
    assert_eq!(p7a.filters.places.len(), 1);
    assert!(p7a.filters.places[0].known_in_library);
    let p7b = parser.parse("澳门", &dict, now);
    assert_eq!(p7b.filters.places.len(), 1);
    assert!(p7b.filters.places[0].known_in_library);

    // 用例 8: 省级地名（广东 → 命中深圳与广州标签）
    let p8 = parser.parse("广东", &dict, now);
    assert_eq!(p8.filters.places.len(), 1);
    assert!(p8.filters.places[0].known_in_library);
    assert!(p8.filters.places[0].matched_tag_names.len() >= 2);

    // 用例 9: 未命名/库外地点降级（去年冬天在东京的夜景）
    let p9 = parser.parse("去年冬天在东京的夜景", &dict, now);
    assert!(p9.filters.date_range.is_some());
    assert_eq!(p9.filters.places.len(), 1);
    assert_eq!(p9.filters.places[0].term, "东京");
    assert!(!p9.filters.places[0].known_in_library);
    assert_eq!(p9.semantic_text.as_deref(), Some("夜景"));

    // 用例 10: 佳能 横向
    let p10 = parser.parse("佳能 横向", &dict, now);
    assert_eq!(
        p10.filters.camera.as_ref().map(|c| c.query.as_str()),
        Some("Canon")
    );
    assert_eq!(p10.filters.orientation.as_deref(), Some("landscape"));
    assert_eq!(p10.semantic_text, None);

    // 用例 11: 和我老婆的合照（未绑定别名 → 引导芯片）
    let p11 = parser.parse("和我老婆的合照", &dict, now);
    assert_eq!(p11.filters.min_faces, Some(2));
    assert_eq!(p11.unresolved_aliases, vec!["老婆".to_string()]);
    assert!(p11.filters.people.is_empty());

    // 用例 12: 和我老婆的合照（已绑定「老婆」和「我」→ 双人交集）
    let mut dict_bound = dict.clone();
    dict_bound.aliases.push(super::parser::AliasDictEntry {
        alias: "老婆".into(),
        normalized_key: "老婆".into(),
        person_id: 10,
        person_display_name: "小丽".into(),
        is_self: false,
    });
    dict_bound.self_person = Some(PersonFilter {
        person_id: 1,
        display_name: "阿明".into(),
        matched_alias: Some("我".into()),
    });
    let p12 = parser.parse("和我老婆的合照", &dict_bound, now);
    assert_eq!(p12.filters.min_faces, Some(2));
    assert!(p12.unresolved_aliases.is_empty());
    let pids: Vec<i64> = p12.filters.people.iter().map(|p| p.person_id).collect();
    assert_eq!(pids, vec![1, 10]);

    // 用例 13: 拍过的猫（纯残余词）
    let p13 = parser.parse("拍过的猫", &dict, now);
    assert!(p13.filters.is_empty());
    assert_eq!(p13.semantic_text.as_deref(), Some("猫"));

    // 用例 14: 在海边日落（场景词不被误判为未知城市）
    let p14 = parser.parse("在海边日落", &dict, now);
    assert!(p14.filters.places.is_empty());
    assert_eq!(p14.semantic_text.as_deref(), Some("海边日落"));

    // 用例 15: 收藏 竖向 截图
    let p15 = parser.parse("收藏 竖向 截图", &dict, now);
    assert_eq!(p15.filters.is_favorite, Some(true));
    assert_eq!(p15.filters.orientation.as_deref(), Some("portrait"));
    assert_eq!(p15.filters.tags.len(), 1);
    assert_eq!(p15.filters.tags[0].name, "截图");

    // 用例 16: 最近7天 + 相对时间
    let p16 = parser.parse("最近7天", &dict, now);
    let dr16 = p16.filters.date_range.as_ref().expect("recent 7 days");
    assert_eq!(dr16.label, "最近7天");
    assert_eq!(dr16.start, local_ts(2026, 12, 6, 0, 0, 0));
    assert_eq!(dr16.end, local_ts(2026, 12, 12, 23, 59, 59));

    // 用例 17: 上个月（2026-12 视角 → 2026年11月）
    let p17 = parser.parse("上个月", &dict, now);
    let dr17 = p17.filters.date_range.as_ref().expect("last month");
    assert_eq!(dr17.label, "2026年11月");
    assert_eq!(dr17.start, local_ts(2026, 11, 1, 0, 0, 0));
    assert_eq!(dr17.end, local_ts(2026, 11, 30, 23, 59, 59));

    // 用例 18: 人物姓名 + 自定义标签 + 裸年份
    let p18 = parser.parse("2026年 小丽 旅行", &dict, now);
    assert_eq!(
        p18.filters.date_range.as_ref().map(|d| d.label.as_str()),
        Some("2026年")
    );
    assert_eq!(p18.filters.people.len(), 1);
    assert_eq!(p18.filters.people[0].display_name, "小丽");
    assert_eq!(p18.filters.tags.len(), 1);
    assert_eq!(p18.filters.tags[0].name, "旅行");
    assert_eq!(p18.semantic_text, None);

    // 用例 19: ISO 日期 2025-08-15
    let p19 = parser.parse("2025-08-15", &dict, now);
    let dr19 = p19.filters.date_range.as_ref().expect("iso date");
    assert_eq!(dr19.label, "2025年8月15日");
    assert_eq!(dr19.start, local_ts(2025, 8, 15, 0, 0, 0));
    assert_eq!(dr19.end, local_ts(2025, 8, 15, 23, 59, 59));

    // 用例 20: 具体相机机型 iPhone 17 Pro Max
    let p20 = parser.parse("iPhone 17 Pro Max 香港", &dict, now);
    assert_eq!(
        p20.filters.camera.as_ref().map(|c| c.query.as_str()),
        Some("iPhone 17 Pro Max")
    );
    assert_eq!(p20.filters.places[0].term, "香港");
}

// ───────────────────────── 2. 0006 迁移幂等与级联删除测试 ─────────────────────────

#[tokio::test]
async fn migration_0006_is_idempotent_and_cascades() {
    let pool = setup_memory_db().await;
    // 在同一数据库上再执行一次 0006_search.sql，必须幂等成功
    sqlx::raw_sql(MIGRATION_0006)
        .execute(&pool)
        .await
        .expect("re-running 0006_search.sql must succeed");

    // FTS5 守卫重复执行也必须幂等
    let fts1 = ensure_fts_table(&pool).await.expect("first ensure_fts");
    let fts2 = ensure_fts_table(&pool).await.expect("second ensure_fts");
    assert_eq!(fts1, fts2);

    // 验证 4 张表都已创建且外键级联删除生效
    seed_test_library(&pool).await;
    sqlx::query(
        r#"INSERT INTO photo_embeddings (photo_id, model_id, model_version, dim, dtype, embedding, indexed_at)
           VALUES (1, 'cn-clip-rn50', 1, 1024, 'f32', X'0000803F', 100)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    upsert_person_alias(&pool, "老婆", 2, false).await.unwrap();
    assert_eq!(list_person_aliases(&pool).await.unwrap().len(), 1);

    // 删除 photo 1 后 photo_embeddings 应级联清空
    sqlx::query("DELETE FROM photos WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let emb_cnt: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM photo_embeddings")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(emb_cnt, 0);
}

// ───────────────────────── 3. SQL 组合查询测试 ─────────────────────────

#[tokio::test]
async fn sql_combination_queries() {
    let pool = setup_memory_db().await;
    seed_test_library(&pool).await;
    ensure_fts_table(&pool).await.unwrap();
    ensure_fts_populated(&pool).await.unwrap();
    upsert_person_alias(&pool, "老婆", 2, false).await.unwrap();
    upsert_person_alias(&pool, "我", 1, true).await.unwrap();

    let engine = SearchEngine::new();
    let now = fixed_now();

    // 1) 时间区间：2025年8月 -> photo 1
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "2025年8月".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r.total, 1);
    assert_eq!(r.items[0].photo.id, 1);
    assert_eq!(r.semantic_status, SemanticQueryStatus::NotNeeded);

    // 2) 地点 tag：深圳 -> photo 1 & photo 3
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "在深圳".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    let ids: Vec<i64> = r.items.iter().map(|h| h.photo.id).collect();
    assert_eq!(ids, vec![3, 1]);

    // 3) 人物 + 合照：和我老婆的合照 -> photo 3（photo 1 只有小丽一人）
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "和我老婆的合照".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r.total, 1);
    assert_eq!(r.items[0].photo.id, 3);

    // 4) 仅人物：小丽 -> photo 1 & photo 3
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "小丽".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r.total, 2);

    // 5) 收藏 + 相机交集：收藏 佳能 -> photo 1
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "收藏 佳能".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r.total, 1);
    assert_eq!(r.items[0].photo.id, 1);

    // 6) 组合交集：2026年 深圳 收藏 横向 -> photo 3
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "2026年 在深圳 收藏 横向".into(),
                record_history: true,
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r.total, 1);
    assert_eq!(r.items[0].photo.id, 3);
    assert_eq!(
        list_search_history(&pool, 5).await.unwrap(),
        vec!["2026年 在深圳 收藏 横向".to_string()]
    );

    // 7) 排序切换：TakenAsc
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "深圳".into(),
                sort: SearchSort::TakenAsc,
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    let asc_ids: Vec<i64> = r.items.iter().map(|h| h.photo.id).collect();
    assert_eq!(asc_ids, vec![1, 3]);

    // 8) 前端删改筛选芯片覆盖（移除 date_range 后深圳返回 2 张）
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "2025年8月 深圳".into(),
                filters: Some(StructuredFilters {
                    places: vec![PlaceFilter {
                        term: "深圳".into(),
                        matched_tag_names: vec!["地点:深圳市·南山区".into()],
                        known_in_library: true,
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r.total, 2);
}

// ───────────────────────── 4. 空结果逐条件诊断测试 ─────────────────────────

#[tokio::test]
async fn empty_result_per_condition_diagnostics() {
    let pool = setup_memory_db().await;
    seed_test_library(&pool).await;
    ensure_fts_table(&pool).await.unwrap();
    ensure_fts_populated(&pool).await.unwrap();

    let engine = SearchEngine::new();
    let now = fixed_now();

    // 组合 1：2025年8月（1张）+ 香港（1张，在2026年2月）→ 交集为 0
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "2025年8月 香港".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r.total, 0);
    assert_eq!(r.facet_counts.len(), 2);
    let date_facet = r.facet_counts.iter().find(|f| f.kind == "date").unwrap();
    let place_facet = r.facet_counts.iter().find(|f| f.kind == "place").unwrap();
    assert_eq!(date_facet.individual_count, 1);
    assert_eq!(date_facet.without_count, 1);
    assert_eq!(place_facet.individual_count, 1);
    assert_eq!(place_facet.without_count, 1);
    assert!(!r.relax_hints.is_empty());

    // 组合 2：2026年 + 在东京（库外未知地点）→ 诊断明确提示无东京 GPS，移除地点可得 4 张
    let r2 = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "2026年 在东京".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r2.total, 0);
    let tokyo_hint = r2
        .relax_hints
        .iter()
        .find(|h| h.kind == "place" && h.key == "东京")
        .expect("tokyo relax hint");
    assert_eq!(tokyo_hint.relaxed_count, 4);
    assert!(tokyo_hint.suggestion.contains("东京"));
}

// ───────────────────────── 5. FTS5 与 LIKE 降级路径测试 ─────────────────────────

#[tokio::test]
async fn fts5_and_like_fallback_search() {
    let pool = setup_memory_db().await;
    seed_test_library(&pool).await;

    // 1) 验证 bundled SQLite 编译启用了 FTS5
    assert!(
        is_fts5_available(&pool).await,
        "bundled libsqlite3-sys should enable FTS5"
    );
    let created = ensure_fts_table(&pool).await.unwrap();
    assert!(created);
    assert!(fts_table_exists(&pool).await);
    let synced = sync_photos_fts(&pool, None).await.unwrap();
    assert_eq!(synced, 5);

    // 2) 长词走 FTS5 trigram 通道（如 HOTPOT / Mark III / IMG_HK）
    let (hits_fts, ch_fts) = search_keywords(&pool, "HOTPOT", false).await.unwrap();
    assert_eq!(ch_fts, "fts5");
    assert!(hits_fts.contains_key(&3));

    // 3) 短词（1-2 字符，如「猫」）自动走 LIKE 兜底，不因 trigram 长度限制漏召回
    let (hits_short, ch_short) = search_keywords(&pool, "猫", false).await.unwrap();
    assert_eq!(ch_short, "like");
    assert!(hits_short.contains_key(&1));

    // 4) 强制降级 LIKE 路径与真实删掉 photos_fts 模拟无 FTS5 环境，两者均能稳定命中
    let (hits_like, ch_like) = search_keywords(&pool, "HOTPOT", true).await.unwrap();
    assert_eq!(ch_like, "like");
    assert!(hits_like.contains_key(&3));

    sqlx::query("DROP TABLE photos_fts")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!fts_table_exists(&pool).await);

    let engine = SearchEngine::new();
    let res = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "HOTPOT".into(),
                ..Default::default()
            },
            fixed_now(),
        )
        .await
        .unwrap();
    assert!(!res.fts_enabled);
    assert_eq!(res.total, 1);
    assert_eq!(res.items[0].photo.id, 3);
    assert_eq!(res.semantic_status, SemanticQueryStatus::ModelMissing);
}

// ───────────────────────── 6. 真实库 tr-919.db 副本冒烟验证 ─────────────────────────

#[tokio::test]
async fn smoke_on_real_fixture_tr_919_db() {
    let fixture_path_buf = fixtures_root().join("tr-919.db");
    let fixture_path = fixture_path_buf.as_path();
    if !fixture_path.exists() {
        // 非 Linux 测试机（如 Windows 构建机无此路径）时跳过而不失败
        return;
    }

    let tmp_db = std::env::temp_dir().join(format!(
        "tr-919-search-smoke-{}.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp_db);
    std::fs::copy(fixture_path, &tmp_db).expect("copy tr-919.db to temp");

    let opts = SqliteConnectOptions::new()
        .filename(&tmp_db)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(opts)
        .await
        .expect("open temp tr-919.db");

    // 跑两遍 0006 迁移验证幂等性
    sqlx::raw_sql(MIGRATION_0006).execute(&pool).await.unwrap();
    sqlx::raw_sql(MIGRATION_0006).execute(&pool).await.unwrap();
    super::init_search_storage(&pool).await;

    let engine = SearchEngine::new();
    let now = fixed_now();

    // 直接 SQL 基准统计
    let sql_2026: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM photos WHERE taken_at BETWEEN ? AND ?",
    )
    .bind(local_ts(2026, 1, 1, 0, 0, 0))
    .bind(local_ts(2026, 12, 31, 23, 59, 59))
    .fetch_one(&pool)
    .await
    .unwrap();
    let sql_sz: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT pt.photo_id) FROM photo_tags pt JOIN tags t ON t.id=pt.tag_id WHERE t.name LIKE '地点:%深圳%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let sql_hk: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT pt.photo_id) FROM photo_tags pt JOIN tags t ON t.id=pt.tag_id WHERE t.name LIKE '地点:%香港%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let sql_canon: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM photos WHERE LOWER(COALESCE(camera_make,'')) LIKE '%canon%' OR LOWER(COALESCE(camera_model,'')) LIKE '%canon%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let sql_macao: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT pt.photo_id) FROM photo_tags pt JOIN tags t ON t.id=pt.tag_id WHERE t.name LIKE '地点:%澳門%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let sql_gd: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT pt.photo_id) FROM photo_tags pt JOIN tags t ON t.id=pt.tag_id WHERE t.name IN (SELECT '地点:' || label FROM geocode_cache WHERE state LIKE '%广东%' AND label IS NOT NULL)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // 通过 SearchEngine 执行真实查询并逐一比对
    let r_2026 = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "2026年".into(),
                limit: Some(2000),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    let r_sz = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "深圳".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    let r_hk = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "香港".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    let r_canon = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "佳能".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    let r_macao = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "澳门".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    let r_gd = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "广东".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();

    println!(
        "[tr-919.db smoke] 2026年={} (sql={}, {}ms) | 深圳={} (sql={}, {}ms) | 香港={} (sql={}, {}ms) | 佳能={} (sql={}, {}ms) | 澳门={} (sql={}, {}ms) | 广东={} (sql={}, {}ms)",
        r_2026.total, sql_2026, r_2026.elapsed_ms,
        r_sz.total, sql_sz, r_sz.elapsed_ms,
        r_hk.total, sql_hk, r_hk.elapsed_ms,
        r_canon.total, sql_canon, r_canon.elapsed_ms,
        r_macao.total, sql_macao, r_macao.elapsed_ms,
        r_gd.total, sql_gd, r_gd.elapsed_ms,
    );

    assert_eq!(r_2026.total as i64, sql_2026);
    assert_eq!(r_sz.total as i64, sql_sz);
    assert_eq!(r_hk.total as i64, sql_hk);
    assert_eq!(r_canon.total as i64, sql_canon);
    assert_eq!(r_macao.total as i64, sql_macao);
    assert_eq!(r_gd.total as i64, sql_gd);

    // 验证空结果诊断：2026年 在东京
    let r_tokyo = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "2026年 在东京".into(),
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(r_tokyo.total, 0);
    assert!(r_tokyo
        .relax_hints
        .iter()
        .any(|h| h.kind == "place" && h.key == "东京" && h.relaxed_count == sql_2026));

    // 清理临时文件
    pool.close().await;
    let _ = std::fs::remove_file(&tmp_db);
    let _ = std::fs::remove_file(format!("{}-wal", tmp_db.display()));
    let _ = std::fs::remove_file(format!("{}-shm", tmp_db.display()));
}

#[test]
fn date_range_filter_struct_sanity() {
    let now = fixed_now();
    assert_eq!(now.year(), 2026);
    let dr = DateRangeFilter {
        start: 1,
        end: 2,
        label: "test".into(),
    };
    assert_eq!(dr.label, "test");
}

// ───────────────────────── Phase S2.1 语义编码 / 索引 / 混合检索 / 降级单测 ─────────────────────────

#[test]
fn encoder_smoke_fp16_matches_fp32_reference() {
    use std::path::PathBuf;
    use super::encoder::{
        cosine_sim_f64, l2_norm, ChineseClipTractEncoder, SemanticEncoder, CN_CLIP_RN50_DIM,
    };
    use super::model_store::{
        compute_file_blake3, resolve_and_verify_models, ModelReadyState, ModelSearchPaths,
        TEXT_MODEL_FILE, VISION_MODEL_FILE,
    };

    let fixtures_clip = fixtures_root().join("clip");
    let fixtures_thumbs = fixtures_root().join("thumbs");
    let fp16_v = fixtures_clip.join(VISION_MODEL_FILE);
    let fp16_t = fixtures_clip.join(TEXT_MODEL_FILE);
    let fp32_v = fixtures_clip.join("rn50_vision_fp32_opset14.onnx");
    let fp32_t = fixtures_clip.join("rn50_text_fp32_opset14.onnx");

    if !(fp16_v.is_file() && fp16_t.is_file() && fp32_v.is_file() && fp32_t.is_file()) {
        eprintln!("跳过 encoder_smoke_fp16_matches_fp32_reference：未找到本地 fixtures/clip 模型");
        return;
    }

    // 校验 BLAKE3 与离线路径解析
    let (v_size, v_b3) = compute_file_blake3(&fp16_v).unwrap();
    let (t_size, t_b3) = compute_file_blake3(&fp16_t).unwrap();
    eprintln!("[FP16 BLAKE3] vision: size={v_size} blake3={v_b3}");
    eprintln!("[FP16 BLAKE3] text:   size={t_size} blake3={t_b3}");

    let sample_img = std::fs::read_dir(&fixtures_thumbs)
        .ok()
        .and_then(|rd| {
            let mut jpgs: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.file_name().and_then(|s| s.to_str()).is_some_and(|n| n.ends_with("_t2.jpg")))
                .collect();
            jpgs.sort();
            jpgs.into_iter().next()
        })
        .expect("fixtures/thumbs 应至少包含 1 张 _t2.jpg 样本");

    let enc_fp16 = ChineseClipTractEncoder::new(fp16_v.clone(), fp16_t.clone(), None)
        .expect("创建 FP16 编码器失败");
    let enc_fp32 = ChineseClipTractEncoder::new(fp32_v, fp32_t, None)
        .expect("创建 FP32 编码器失败");

    let img_fp16 = enc_fp16
        .encode_image_path(&sample_img, None)
        .expect("FP16 视觉编码失败");
    let img_fp32 = enc_fp32
        .encode_image_path(&sample_img, None)
        .expect("FP32 视觉编码失败");

    assert_eq!(img_fp16.len(), CN_CLIP_RN50_DIM);
    assert_eq!(img_fp32.len(), CN_CLIP_RN50_DIM);
    assert!((l2_norm(&img_fp16) - 1.0).abs() < 1e-5);
    let img_cos = cosine_sim_f64(&img_fp16, &img_fp32);
    eprintln!(
        "[encoder_smoke] image={} dim={} cos(fp16, fp32)={img_cos:.6}",
        sample_img.file_name().unwrap().to_string_lossy(),
        img_fp16.len()
    );
    assert!(
        img_cos >= 0.9999,
        "FP16 视觉向量与 FP32 余弦应 >= 0.9999，实际 {img_cos:.6}"
    );

    let txt_fp16 = enc_fp16.encode_text("海边日落").expect("FP16 文本编码失败");
    let txt_fp32 = enc_fp32.encode_text("海边日落").expect("FP32 文本编码失败");
    assert_eq!(txt_fp16.len(), CN_CLIP_RN50_DIM);
    assert!((l2_norm(&txt_fp16) - 1.0).abs() < 1e-5);
    let txt_cos = cosine_sim_f64(&txt_fp16, &txt_fp32);
    let cross_cos = cosine_sim_f64(&img_fp16, &txt_fp16);
    eprintln!(
        "[encoder_smoke] text='海边日落' dim={} cos(fp16, fp32)={txt_cos:.6} cross_cos={cross_cos:.4}",
        txt_fp16.len()
    );
    assert!(
        txt_cos >= 0.9999,
        "FP16 文本向量与 FP32 余弦应 >= 0.9999，实际 {txt_cos:.6}"
    );

    // 验证卸载视觉塔不报错
    enc_fp16.unload_vision();

    // 验证 exe/models 目录的精确字节数 + BLAKE3 校验
    let paths = ModelSearchPaths::for_dirs(Some(fixtures_clip), PathBuf::from("/nonexistent/appdata"));
    let resolved = resolve_and_verify_models(&paths);
    assert_eq!(
        resolved.state,
        ModelReadyState::Ready,
        "fixtures/clip 中的 FP16 ONNX 应通过字节数 + BLAKE3 校验: {:?}",
        resolved.error
    );
    assert_eq!(resolved.source.as_deref(), Some("exe_models"));
}

#[tokio::test]
async fn indexer_cancel_resume_single_failure_heic_skip_and_version_isolation() {
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use super::encoder::{l2_normalize, SemanticEncoder};
    use super::indexer::{
        run_semantic_index, SemanticIndexCoordinator, SemanticProgressFn, MAX_RETRY_COUNT,
    };
    use super::model_store::ModelSearchPaths;
    use super::vector_index::{query_semantic_stats, VectorIndex};

    struct TestMockEncoder {
        version: i64,
        encode_counts: Mutex<HashMap<String, usize>>,
        total_calls: AtomicUsize,
        cancel_after: Option<usize>,
        coord_to_cancel: Mutex<Option<Arc<SemanticIndexCoordinator>>>,
    }

    impl SemanticEncoder for TestMockEncoder {
        fn model_id(&self) -> &str {
            "cn-clip-rn50"
        }
        fn model_version(&self) -> i64 {
            self.version
        }
        fn dim(&self) -> usize {
            4
        }
        fn encode_image_rgb(&self, rgb: &image::RgbImage) -> anyhow::Result<Vec<f32>> {
            let p = rgb.get_pixel(0, 0);
            let raw = vec![p[0] as f32 + 1.0, p[1] as f32 + 1.0, p[2] as f32 + 1.0, self.version as f32];
            Ok(l2_normalize(&raw).0)
        }
        fn encode_image_path(&self, path: &Path, _orientation: Option<u32>) -> anyhow::Result<Vec<f32>> {
            let fname = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if fname.contains("panic_photo") {
                panic!("模拟单图推理 panic");
            }
            if fname.contains("bad_photo") {
                anyhow::bail!("模拟单图解码损坏");
            }
            let n = self.total_calls.fetch_add(1, Ordering::SeqCst) + 1;
            {
                let mut counts = self.encode_counts.lock().unwrap();
                *counts.entry(fname).or_insert(0) += 1;
            }
            // 稍微延迟以确保多线程取消逻辑确定触发
            std::thread::sleep(std::time::Duration::from_millis(15));
            if let Some(limit) = self.cancel_after {
                if n >= limit {
                    if let Some(coord) = self.coord_to_cancel.lock().unwrap().as_ref() {
                        coord.request_cancel();
                    }
                }
            }
            let img = image::open(path)?.to_rgb8();
            self.encode_image_rgb(&img)
        }
        fn encode_text(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
            Ok(vec![1.0, 0.0, 0.0, 0.0])
        }
    }

    let tmp_dir = std::env::temp_dir().join(format!(
        "time-reel-sem-idx-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // 生成 6 张合法小图 + 1 张会 panic 的图 + 1 张会报错的图 + 1 张无缩略图 HEIC
    let mut paths = Vec::new();
    for i in 0..6u8 {
        let p = tmp_dir.join(format!("ok_{i}.png"));
        let img = image::RgbImage::from_pixel(16, 16, image::Rgb([10 + i * 20, 40, 80]));
        img.save(&p).unwrap();
        paths.push((format!("ok_{i}.png"), p, "png"));
    }
    let panic_path = tmp_dir.join("panic_photo.png");
    image::RgbImage::from_pixel(16, 16, image::Rgb([1, 2, 3]))
        .save(&panic_path)
        .unwrap();
    let bad_path = tmp_dir.join("bad_photo.png");
    std::fs::write(&bad_path, b"not a valid image").unwrap();
    let heic_path = tmp_dir.join("sample_missing_thumb.heic");
    std::fs::write(&heic_path, b"fake heic bytes").unwrap();

    let pool = setup_memory_db().await;
    let now = chrono::Utc::now().timestamp();
    let mut ts = 1_750_000_000i64;
    for (idx, (fname, p, fmt)) in paths.iter().enumerate() {
        ts += 100;
        sqlx::query(
            r#"INSERT INTO photos (file_path, file_name, file_size, content_hash, format, taken_at,
                                   decode_status, thumb_path, created_at, updated_at)
               VALUES (?1, ?2, 100, ?3, ?4, ?5, 'ok', ?6, ?7, ?7)"#,
        )
        .bind(p.to_string_lossy().as_ref())
        .bind(fname)
        .bind(format!("hash_ok_{idx}"))
        .bind(fmt)
        .bind(ts)
        .bind(p.to_string_lossy().as_ref())
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
    }
    // 插入 panic 图、损坏图、无缩略图 HEIC（放在较早时间以便第 1 轮先处理合法图触发取消）
    for (i, (fname, p, fmt, thumb)) in [
        ("panic_photo.png", &panic_path, "png", Some(panic_path.to_string_lossy().to_string())),
        ("bad_photo.png", &bad_path, "png", None),
        ("sample_missing_thumb.heic", &heic_path, "heic", None),
    ]
    .into_iter()
    .enumerate()
    {
        sqlx::query(
            r#"INSERT INTO photos (file_path, file_name, file_size, content_hash, format, taken_at,
                                   decode_status, thumb_path, created_at, updated_at)
               VALUES (?1, ?2, 100, ?3, ?4, ?5, 'ok', ?6, ?7, ?7)"#,
        )
        .bind(p.to_string_lossy().as_ref())
        .bind(fname)
        .bind(format!("hash_edge_{i}"))
        .bind(fmt)
        .bind(1_700_000_000i64 + i as i64)
        .bind(thumb)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
    }

    // 第 1 轮：中途取消
    let mock_v1 = Arc::new(TestMockEncoder {
        version: 1,
        encode_counts: Mutex::new(HashMap::new()),
        total_calls: AtomicUsize::new(0),
        cancel_after: Some(2),
        coord_to_cancel: Mutex::new(None),
    });
    let coord_v1 = Arc::new(SemanticIndexCoordinator::with_custom_encoder(
        mock_v1.clone(),
        ModelSearchPaths::for_dirs(None, tmp_dir.clone()),
    ));
    *mock_v1.coord_to_cancel.lock().unwrap() = Some(coord_v1.clone());

    let noop_emit: SemanticProgressFn = Arc::new(|_| {});
    assert!(coord_v1.try_start());
    let rep1 = run_semantic_index(pool.clone(), coord_v1.clone(), false, noop_emit.clone()).await;
    coord_v1.finish();
    assert_eq!(rep1.status, "cancelled", "第 1 轮应被中途取消: {rep1:?}");
    assert!(rep1.indexed >= 2 && rep1.indexed < 6, "取消前应已落库部分照片: {rep1:?}");

    let counts_after_round1 = mock_v1.encode_counts.lock().unwrap().clone();
    assert!(!counts_after_round1.is_empty());

    // 第 2 轮：关闭取消触发器，重启续跑
    let mock_v1_resume = Arc::new(TestMockEncoder {
        version: 1,
        encode_counts: Mutex::new(counts_after_round1),
        total_calls: AtomicUsize::new(0),
        cancel_after: None,
        coord_to_cancel: Mutex::new(None),
    });
    let coord_v1_resume = Arc::new(SemanticIndexCoordinator::with_custom_encoder(
        mock_v1_resume.clone(),
        ModelSearchPaths::for_dirs(None, tmp_dir.clone()),
    ));
    assert!(coord_v1_resume.try_start());
    let rep2 =
        run_semantic_index(pool.clone(), coord_v1_resume.clone(), false, noop_emit.clone()).await;
    coord_v1_resume.finish();

    assert_eq!(rep2.status, "done", "续跑应顺利完成: {rep2:?}");
    assert_eq!(rep2.total_indexed_in_db, 6, "6 张合法图应全部落库");
    assert_eq!(rep2.failed, 2, "panic_photo 与 bad_photo 应隔离记为 failed");
    assert_eq!(rep2.skipped, 1, "HEIC 无法解码应记为 skipped");

    // 断言每张合法图从头到尾仅被编码了 1 次（断点续跑绝不重复计算）
    let final_counts = mock_v1_resume.encode_counts.lock().unwrap().clone();
    for i in 0..6 {
        let fname = format!("ok_{i}.png");
        assert_eq!(
            final_counts.get(&fname).copied().unwrap_or(0),
            1,
            "{fname} 应只计算 1 次，不允许续跑重复计算"
        );
    }

    let stats_v1 = query_semantic_stats(&pool, "cn-clip-rn50", 1, MAX_RETRY_COUNT)
        .await
        .unwrap();
    assert_eq!(stats_v1.photo_indexed, 6);
    assert_eq!(stats_v1.photo_failed, 2);
    assert_eq!(stats_v1.photo_skipped, 1);
    assert_eq!(stats_v1.embedding_count, 6);

    // 验证 model_version 升级为 2 后，绝不混用 v1 向量
    let loaded_v1 = coord_v1_resume
        .vector_index()
        .ensure_loaded(&pool, "cn-clip-rn50", 1, 4)
        .await
        .unwrap();
    assert_eq!(loaded_v1, 6);

    let loaded_v2 = coord_v1_resume
        .vector_index()
        .ensure_loaded(&pool, "cn-clip-rn50", 2, 4)
        .await
        .unwrap();
    assert_eq!(loaded_v2, 0, "升级 model_version=2 后绝不可加载 v1 旧向量");
    assert_eq!(
        coord_v1_resume.vector_index().loaded_count("cn-clip-rn50", 2),
        0
    );
    let v2_hits = coord_v1_resume.vector_index().search_top_k(
        "cn-clip-rn50",
        2,
        &[1.0, 0.0, 0.0, 0.0],
        None,
        0.0,
        10,
    );
    assert!(v2_hits.is_empty(), "v2 检索绝不能命中 v1 向量");

    let stats_v2 = query_semantic_stats(&pool, "cn-clip-rn50", 2, MAX_RETRY_COUNT)
        .await
        .unwrap();
    assert_eq!(stats_v2.photo_indexed, 0);
    assert_eq!(stats_v2.photo_pending, 9, "升级版本后所有 9 张 ok 照片均应待重算");

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn semantic_search_topk_threshold_prefilter_and_match_reasons() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::encoder::{l2_normalize, SemanticEncoder};
    use super::indexer::{
        write_setting, SemanticIndexCoordinator, SETTING_MIN_SIMILARITY, SETTING_RELATIVE_MARGIN,
    };
    use super::model_store::ModelSearchPaths;
    use super::types::{MatchReason, SemanticConfidence};
    use super::vector_index::{save_index_batch, PendingIndexWrite};

    struct FixedQueryEncoder;
    impl SemanticEncoder for FixedQueryEncoder {
        fn model_id(&self) -> &str {
            "cn-clip-rn50"
        }
        fn model_version(&self) -> i64 {
            1
        }
        fn dim(&self) -> usize {
            4
        }
        fn encode_image_rgb(&self, _rgb: &image::RgbImage) -> anyhow::Result<Vec<f32>> {
            Ok(vec![1.0, 0.0, 0.0, 0.0])
        }
        fn encode_text(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
            // 查询向量固定为 [1, 0, 0, 0]，这样每张照片向量第 0 维即为精确余弦相似度
            Ok(vec![1.0, 0.0, 0.0, 0.0])
        }
    }

    let pool = setup_memory_db().await;
    ensure_fts_table(&pool).await.unwrap();
    let now_ts = chrono::Utc::now().timestamp();

    // 4 张照片（贴近真实 Chinese-CLIP RN50 分布）：
    // p1: 香港, 2026-06, cos = 0.530（高匹配）
    // p2: 深圳, 2026-06, cos = 0.508（高匹配，与 p1 差 0.022 <= 0.035）
    // p3: 深圳, 2025-06, cos = 0.498（中匹配，与 p1 差 0.032 <= 0.035）
    // p4: 深圳, 2026-06, cos = 0.420（与 p1 差 0.110 > 0.035，纯语义应被相对 margin 截断）
    let rows = [
        (1i64, "p1_hk.jpg", local_ts(2026, 6, 1, 10, 0, 0), "地点:香港·香港島", 0.530f32),
        (2i64, "p2_sz.jpg", local_ts(2026, 6, 2, 10, 0, 0), "地点:深圳市·南山区", 0.508f32),
        (3i64, "p3_sz_old.jpg", local_ts(2025, 6, 3, 10, 0, 0), "地点:深圳市·南山区", 0.498f32),
        (4i64, "p4_sz_low.jpg", local_ts(2026, 6, 4, 10, 0, 0), "地点:深圳市·南山区", 0.420f32),
    ];

    let mut writes = Vec::new();
    for (id, name, taken_at, loc_tag, target_cos) in rows {
        sqlx::query(
            r#"INSERT INTO photos (id, file_path, file_name, file_size, content_hash, format, taken_at,
                                   decode_status, created_at, updated_at)
               VALUES (?1, ?2, ?3, 100, ?4, 'jpg', ?5, 'ok', ?6, ?6)"#,
        )
        .bind(id)
        .bind(format!("/photos/{name}"))
        .bind(name)
        .bind(format!("hash_{id}"))
        .bind(taken_at)
        .bind(now_ts)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query("INSERT OR IGNORE INTO tags (name, kind, created_at) VALUES (?1, 'auto', ?2)")
            .bind(loc_tag)
            .bind(now_ts)
            .execute(&pool)
            .await
            .unwrap();
        let tid: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = ?1")
            .bind(loc_tag)
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO photo_tags (photo_id, tag_id, source, created_at) VALUES (?1, ?2, 'auto', ?3)")
            .bind(id)
            .bind(tid)
            .bind(now_ts)
            .execute(&pool)
            .await
            .unwrap();

        // 构造单位向量 [target_cos, sqrt(1 - target_cos^2), 0, 0]
        let y = (1.0f32 - target_cos * target_cos).sqrt();
        let emb = l2_normalize(&[target_cos, y, 0.0, 0.0]).0;
        writes.push(PendingIndexWrite {
            photo_id: id,
            model_id: "cn-clip-rn50".into(),
            model_version: 1,
            status: "ok".into(),
            error: None,
            input_source: Some("thumb".into()),
            embedding: Some(emb),
        });
    }
    save_index_batch(&pool, &writes, None).await.unwrap();
    sync_photos_fts(&pool, None).await.unwrap();

    let coord = SemanticIndexCoordinator::with_custom_encoder(
        Arc::new(FixedQueryEncoder),
        ModelSearchPaths::for_dirs(None, PathBuf::from("/tmp/sem-search-test")),
    );
    let engine = SearchEngine::new();
    let now = fixed_now();

    // 1. 纯语义搜索「海边日落」：Top-K + 相对 margin (0.035) 保留 p1(0.530)/p2(0.508)/p3(0.498)，过滤掉 p4(0.420)
    let res_all = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "海边日落".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();

    assert_eq!(
        res_all.semantic_status,
        SemanticQueryStatus::Used {
            model_id: "cn-clip-rn50".into(),
            indexed: 4,
            total: 4,
        }
    );
    assert!(!res_all.semantic_low_confidence);
    let hit_ids: Vec<i64> = res_all.items.iter().map(|h| h.photo.id).collect();
    assert_eq!(
        hit_ids,
        vec![1, 2, 3],
        "应按相似度 0.530 > 0.508 > 0.498 排序并由相对 margin 截断 0.420"
    );

    // 检查 MatchReason::Semantic 完整携带 score、model_id、model_version、confidence、low_confidence、rank
    let first_sem = res_all.items[0].match_reasons.iter().find_map(|r| match r {
        MatchReason::Semantic {
            score,
            model_id,
            model_version,
            confidence,
            low_confidence,
            rank,
        } => Some((
            *score,
            model_id.clone(),
            *model_version,
            *confidence,
            *low_confidence,
            *rank,
        )),
        _ => None,
    });
    let (s0, mid0, mv0, conf0, low0, rank0) = first_sem.expect("应包含 MatchReason::Semantic");
    assert!((s0 - 0.530).abs() < 1e-4);
    assert_eq!(mid0, "cn-clip-rn50");
    assert_eq!(mv0, 1);
    assert_eq!(conf0, SemanticConfidence::High);
    assert!(!low0);
    assert_eq!(rank0, Some(1));

    // 2. 结构化预过滤 + 语义组合：「深圳 海边日落」应过滤掉香港高分图 p1(0.530)，
    // 且由于结构化候选已收窄到 3 张（<= STRUCTURED_SOFT_RANK_CAP），不因相对 margin 误砍 p4(0.420)
    let res_sz = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "深圳 海边日落".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();
    let sz_ids: Vec<i64> = res_sz.items.iter().map(|h| h.photo.id).collect();
    assert_eq!(
        sz_ids,
        vec![2, 3, 4],
        "结构化地点预过滤应排除香港 p1，并在已收窄的深圳候选内按相似度排序保留全部高于底线候选"
    );
    assert!(res_sz.items[0]
        .match_reasons
        .iter()
        .any(|r| matches!(r, MatchReason::PlaceMatch { .. })));
    assert!(res_sz.items[0]
        .match_reasons
        .iter()
        .any(|r| matches!(r, MatchReason::Semantic { .. })));

    // 3. 覆盖 user_settings 绝对底线到 0.515：全库只剩 p1(0.530) 高于底线
    write_setting(&pool, SETTING_MIN_SIMILARITY, "0.515").await.unwrap();
    let res_strict = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "海边日落".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();
    let strict_ids: Vec<i64> = res_strict.items.iter().map(|h| h.photo.id).collect();
    assert_eq!(strict_ids, vec![1], "user_settings 覆盖绝对底线 0.515 后仅 p1(0.530) 应通过");
    assert!(!res_strict.semantic_low_confidence);

    // 4. 覆盖 user_settings 相对窗口 Δ=0.015（恢复底线 0.25）：仅 p1(0.530) 在 [0.515, 0.530] 内
    write_setting(&pool, SETTING_MIN_SIMILARITY, "0.25").await.unwrap();
    write_setting(&pool, SETTING_RELATIVE_MARGIN, "0.015").await.unwrap();
    let res_tight_margin = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "海边日落".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();
    let tight_ids: Vec<i64> = res_tight_margin.items.iter().map(|h| h.photo.id).collect();
    assert_eq!(tight_ids, vec![1], "收紧相对窗口 Δ=0.015 后应仅保留 p1");
}

#[test]
fn semantic_policy_margin_topk_and_confidence_tiers() {
    use super::types::SemanticConfidence;
    use super::vector_index::{
        classify_semantic_confidence, select_semantic_candidates, SemanticSelectionPolicy,
    };

    // 1. 分档标签映射（高 >= 0.50 / 中 >= 0.465 / 低 < 0.465 / low_confidence 强制 Low）
    assert_eq!(classify_semantic_confidence(0.525, false), SemanticConfidence::High);
    assert_eq!(classify_semantic_confidence(0.500, false), SemanticConfidence::High);
    assert_eq!(classify_semantic_confidence(0.487, false), SemanticConfidence::Medium);
    assert_eq!(classify_semantic_confidence(0.465, false), SemanticConfidence::Medium);
    assert_eq!(classify_semantic_confidence(0.451, false), SemanticConfidence::Low);
    assert_eq!(classify_semantic_confidence(0.520, true), SemanticConfidence::Low);
    assert_eq!(classify_semantic_confidence(f32::NAN, false), SemanticConfidence::Low);

    // 2. 纯语义：相对 margin + Top-K 生效
    let mut scored = Vec::new();
    for i in 0..30i64 {
        // 前 12 张在 [0.500, 0.522]，后 18 张在 [0.430, 0.464]
        let sim = if i < 12 {
            0.522 - (i as f32) * 0.002
        } else {
            0.464 - ((i - 12) as f32) * 0.002
        };
        scored.push((i + 1, sim));
    }
    let policy = SemanticSelectionPolicy {
        min_similarity: 0.25,
        relative_margin: 0.035,
        top_k: 10,
        fallback_top_k: 5,
        low_confidence_best_sim: 0.465,
        has_structured_filter: false,
        has_keyword_hits: false,
    };
    let sel = select_semantic_candidates(scored.clone(), &policy);
    assert!(!sel.low_confidence);
    assert!(!sel.fallback_triggered);
    assert_eq!(sel.hits.len(), 10, "应受 top_k=10 限制");
    assert_eq!(sel.hits[0].0, 1);

    // 增大 top_k 后应由相对 margin (0.522 - 0.035 = 0.487) 精确截断出前 12 张
    let policy_wide_k = SemanticSelectionPolicy {
        top_k: 150,
        ..policy.clone()
    };
    let sel_margin = select_semantic_candidates(scored, &policy_wide_k);
    assert!(!sel_margin.low_confidence);
    assert_eq!(sel_margin.hits.len(), 12, "相对 margin 应恰好保留前 12 张 >= 0.487");

    // 3. 全部低于绝对下限 → 触发空结果降级，返回最接近的 fallback_top_k 张 + low_confidence=true
    let low_scored: Vec<(i64, f32)> = (1..=25).map(|i| (i, 0.44 - (i as f32) * 0.005)).collect();
    let strict_policy = SemanticSelectionPolicy {
        min_similarity: 0.55,
        fallback_top_k: 12,
        ..SemanticSelectionPolicy::default()
    };
    let sel_fb = select_semantic_candidates(low_scored.clone(), &strict_policy);
    assert!(sel_fb.low_confidence);
    assert!(sel_fb.fallback_triggered);
    assert_eq!(sel_fb.hits.len(), 12, "全部低于底线时应降级返回最接近的 12 张");
    assert!(sel_fb.low_confidence_reason.as_deref().unwrap_or("").contains("0.55"));

    // 4. 全部低于绝对下限但已有精确关键词命中 → 不强塞低分向量
    let kw_policy = SemanticSelectionPolicy {
        has_keyword_hits: true,
        ..strict_policy
    };
    let sel_kw = select_semantic_candidates(low_scored, &kw_policy);
    assert!(sel_kw.hits.is_empty());
    assert!(!sel_kw.fallback_triggered);

    // 5. 模拟 300 张库中无真猫（最高分 0.451 < 0.465，但高于底线 0.25）→ 返回 fallback_top_k=20 张 + low_confidence=true
    let cat_like: Vec<(i64, f32)> = (1..=300)
        .map(|i| (i, 0.451 - (i as f32) * 0.00025))
        .collect();
    let sel_cat = select_semantic_candidates(cat_like, &SemanticSelectionPolicy::default());
    assert!(sel_cat.low_confidence);
    assert!(!sel_cat.fallback_triggered);
    assert_eq!(sel_cat.hits.len(), 20, "整体低置信度应收敛返回最接近的 20 张（>= 10）");
    assert!(sel_cat.low_confidence_reason.is_some());
}

#[tokio::test]
async fn semantic_empty_degradation_and_structured_preservation() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::encoder::{l2_normalize, SemanticEncoder};
    use super::indexer::{write_setting, SemanticIndexCoordinator, SETTING_MIN_SIMILARITY};
    use super::model_store::ModelSearchPaths;
    use super::types::{MatchReason, SemanticConfidence};
    use super::vector_index::{save_index_batch, PendingIndexWrite};

    struct FixedQueryEncoder;
    impl SemanticEncoder for FixedQueryEncoder {
        fn model_id(&self) -> &str {
            "cn-clip-rn50"
        }
        fn model_version(&self) -> i64 {
            1
        }
        fn dim(&self) -> usize {
            4
        }
        fn encode_image_rgb(&self, _rgb: &image::RgbImage) -> anyhow::Result<Vec<f32>> {
            Ok(vec![1.0, 0.0, 0.0, 0.0])
        }
        fn encode_text(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
            Ok(vec![1.0, 0.0, 0.0, 0.0])
        }
    }

    let pool = setup_memory_db().await;
    ensure_fts_table(&pool).await.unwrap();
    let now_ts = chrono::Utc::now().timestamp();

    // 构造 15 张照片（全部余弦在 0.39 ~ 0.431，模拟旧阈值 0.44 下会返回 0 条的「猫」场景）：
    // 其中 1..=5 在深圳，6..=15 在香港；15 号文件名含「黑猫」用于测试关键词命中保护
    let mut writes = Vec::new();
    for id in 1..=15i64 {
        let loc_tag = if id <= 5 {
            "地点:深圳市·南山区"
        } else {
            "地点:香港·香港島"
        };
        let fname = if id == 15 {
            "香港黑猫.jpg".to_string()
        } else {
            format!("photo_{id:02}.jpg")
        };
        let cos = 0.431 - (id as f32) * 0.002;
        sqlx::query(
            r#"INSERT INTO photos (id, file_path, file_name, file_size, content_hash, format, taken_at,
                                   decode_status, created_at, updated_at)
               VALUES (?1, ?2, ?3, 100, ?4, 'jpg', ?5, 'ok', ?6, ?6)"#,
        )
        .bind(id)
        .bind(format!("/photos/{fname}"))
        .bind(&fname)
        .bind(format!("hash_deg_{id}"))
        .bind(local_ts(2026, 7, id as u32, 12, 0, 0))
        .bind(now_ts)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query("INSERT OR IGNORE INTO tags (name, kind, created_at) VALUES (?1, 'auto', ?2)")
            .bind(loc_tag)
            .bind(now_ts)
            .execute(&pool)
            .await
            .unwrap();
        let tid: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = ?1")
            .bind(loc_tag)
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO photo_tags (photo_id, tag_id, source, created_at) VALUES (?1, ?2, 'auto', ?3)",
        )
        .bind(id)
        .bind(tid)
        .bind(now_ts)
        .execute(&pool)
        .await
        .unwrap();

        let y = (1.0f32 - cos * cos).sqrt();
        writes.push(PendingIndexWrite {
            photo_id: id,
            model_id: "cn-clip-rn50".into(),
            model_version: 1,
            status: "ok".into(),
            error: None,
            input_source: Some("thumb".into()),
            embedding: Some(l2_normalize(&[cos, y, 0.0, 0.0]).0),
        });
    }
    save_index_batch(&pool, &writes, None).await.unwrap();
    sync_photos_fts(&pool, None).await.unwrap();

    let coord = SemanticIndexCoordinator::with_custom_encoder(
        Arc::new(FixedQueryEncoder),
        ModelSearchPaths::for_dirs(None, PathBuf::from("/tmp/sem-deg-test")),
    );
    let engine = SearchEngine::new();
    let now = fixed_now();

    // 1. 默认阈值下搜「白猫」（最高余弦 0.429，旧版 0.44 返回 0 条）：现在返回全部 15 张最接近候选 + 低置信度标记
    let res_cat = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "白猫".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();
    assert_eq!(res_cat.total, 15, "低分分布下不应清空整页，应返回最接近候选");
    assert!(res_cat.semantic_low_confidence);
    assert!(res_cat.semantic_low_confidence_reason.is_some());
    assert!(matches!(
        res_cat.items[0].match_reasons.first(),
        Some(MatchReason::Semantic {
            confidence: SemanticConfidence::Low,
            low_confidence: true,
            rank: Some(1),
            ..
        })
    ));

    // 2. 人为提高绝对底线到 0.70（全部 15 张均低于底线）：触发空结果降级 + 结构化硬条件「深圳」依然生效！
    write_setting(&pool, SETTING_MIN_SIMILARITY, "0.70").await.unwrap();
    let res_sz_deg = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "深圳 白猫".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();
    assert_eq!(
        res_sz_deg.total, 5,
        "结构化条件已收窄到深圳 5 张，即使全部低于底线 0.70 也不应砍光，且不可混入香港照片"
    );
    assert!(res_sz_deg.semantic_low_confidence);
    assert!(res_sz_deg
        .semantic_low_confidence_reason
        .as_deref()
        .unwrap_or("")
        .contains("0.70"));
    let sz_ids: Vec<i64> = res_sz_deg.items.iter().map(|h| h.photo.id).collect();
    assert_eq!(sz_ids, vec![1, 2, 3, 4, 5], "应严格限定在深圳 5 张并按余弦降序");

    // 3. 结构化硬条件本身匹配 0 张（2020 年）：降级绝不绕过结构化硬条件，仍返回 0 条与放宽建议
    let res_hard_empty = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "2020年 白猫".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();
    assert_eq!(res_hard_empty.total, 0, "结构化硬条件无命中时必须返回 0 条");
    assert!(!res_hard_empty.semantic_low_confidence);
    assert!(!res_hard_empty.relax_hints.is_empty(), "应给出移除时间条件的放宽建议");

    // 4. 全部低于底线 0.70，但搜「黑猫」有精确文件名命中（photo 15）：不混入其余 14 张低分向量
    let res_kw_only = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "黑猫".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();
    let kw_ids: Vec<i64> = res_kw_only.items.iter().map(|h| h.photo.id).collect();
    assert_eq!(kw_ids, vec![15], "已有精确关键词命中时不应混入低于底线的低分向量");
    assert!(!res_kw_only.semantic_low_confidence);
}

#[tokio::test]
async fn model_missing_corrupted_and_download_disabled_degrades_gracefully() {
    use std::sync::atomic::AtomicBool;

    use super::indexer::SemanticIndexCoordinator;
    use super::model_store::{
        download_models_from_base_url, ModelReadyState, ModelSearchPaths, TEXT_MODEL_FILE,
        VISION_MODEL_FILE,
    };

    let tmp_dir = std::env::temp_dir().join(format!(
        "time-reel-sem-missing-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let exe_models = tmp_dir.join("exe_models");
    let appdata_models = tmp_dir.join("appdata_models");
    std::fs::create_dir_all(&exe_models).unwrap();
    std::fs::create_dir_all(&appdata_models).unwrap();

    let pool = setup_memory_db().await;
    ensure_fts_table(&pool).await.unwrap();
    let now_ts = chrono::Utc::now().timestamp();

    sqlx::query(
        r#"INSERT INTO photos (id, file_path, file_name, file_size, content_hash, format, taken_at,
                               decode_status, created_at, updated_at)
           VALUES (1, '/photos/火锅聚餐.jpg', '火锅聚餐.jpg', 100, 'h1', 'jpg', ?1, 'ok', ?2, ?2)"#,
    )
    .bind(local_ts(2026, 8, 10, 19, 0, 0))
    .bind(now_ts)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO tags (id, name, kind, created_at) VALUES (1, '地点:深圳市·福田区', 'auto', ?1)")
        .bind(now_ts)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO photo_tags (photo_id, tag_id, source, created_at) VALUES (1, 1, 'auto', ?1)")
        .bind(now_ts)
        .execute(&pool)
        .await
        .unwrap();
    sync_photos_fts(&pool, None).await.unwrap();

    // 1. 模型缺失：语义通道自动跳过，结构化与 FTS5 搜索照常返回正确结果
    let coord_missing = SemanticIndexCoordinator::new(ModelSearchPaths::for_dirs(
        Some(exe_models.clone()),
        appdata_models.clone(),
    ));
    let res_m = coord_missing.refresh_model_verification();
    assert_eq!(res_m.state, ModelReadyState::Missing);

    let engine = SearchEngine::new();
    let now = fixed_now();

    let r_struct = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "2026年8月 深圳".into(),
                ..Default::default()
            },
            Some(&coord_missing),
            now,
        )
        .await
        .unwrap();
    assert_eq!(r_struct.total, 1);
    assert_eq!(r_struct.semantic_status, SemanticQueryStatus::NotNeeded);

    let r_kw = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "火锅".into(),
                ..Default::default()
            },
            Some(&coord_missing),
            now,
        )
        .await
        .unwrap();
    assert_eq!(r_kw.total, 1, "模型缺失时 FTS5/关键词仍应命中文件名「火锅聚餐.jpg」");
    assert_eq!(r_kw.semantic_status, SemanticQueryStatus::ModelMissing);

    // 2. 模型损坏（写入假文件）：启动校验报错并自动关闭语义通道，结构化查询仍正常
    std::fs::write(exe_models.join(VISION_MODEL_FILE), b"corrupted vision").unwrap();
    std::fs::write(exe_models.join(TEXT_MODEL_FILE), b"corrupted text").unwrap();
    let res_c = coord_missing.refresh_model_verification();
    assert_eq!(res_c.state, ModelReadyState::Corrupted);
    assert!(res_c.error.as_deref().unwrap_or("").contains("模型文件缺失或损坏"));

    let r_corrupt = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "深圳 火锅".into(),
                ..Default::default()
            },
            Some(&coord_missing),
            now,
        )
        .await
        .unwrap();
    assert_eq!(r_corrupt.total, 1, "模型损坏时结构化 + FTS5 仍应正常命中");
    assert!(matches!(
        r_corrupt.semantic_status,
        SemanticQueryStatus::ModelCorrupted { .. }
    ));

    // 3. 默认未配置下载 URL 时下载兜底应安全拒绝
    let cancel = AtomicBool::new(false);
    let dl_err = download_models_from_base_url("", &appdata_models, &cancel, |_| {})
        .await
        .unwrap_err();
    assert!(format!("{dl_err:#}").contains("未配置模型下载 URL"));

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn diverse_300_real_model_cat_and_scene_calibration_regression() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::indexer::{run_semantic_index, SemanticIndexCoordinator, SemanticProgressFn};
    use super::model_store::{ModelSearchPaths, TEXT_MODEL_FILE, VISION_MODEL_FILE};
    use super::types::{MatchReason, SemanticConfidence};

    let fixtures_clip = fixtures_root().join("clip");
    let fixtures_diverse = fixtures_root().join("thumbs-diverse");
    if !(fixtures_clip.join(VISION_MODEL_FILE).is_file()
        && fixtures_clip.join(TEXT_MODEL_FILE).is_file()
        && fixtures_diverse.is_dir())
    {
        eprintln!(
            "跳过 diverse_300_real_model_cat_and_scene_calibration_regression：未找到本地模型或 300 张标定集"
        );
        return;
    }

    let mut jpgs: Vec<PathBuf> = std::fs::read_dir(&fixtures_diverse)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("jpg"))
        })
        .collect();
    jpgs.sort();
    assert_eq!(jpgs.len(), 300, "thumbs-diverse 应包含 300 张缩略图");

    let pool = setup_memory_db().await;
    ensure_fts_table(&pool).await.unwrap();
    let now_ts = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await.unwrap();
    for (idx, path) in jpgs.iter().enumerate() {
        let fname = path.file_name().unwrap().to_string_lossy().into_owned();
        let pstr = path.to_string_lossy().into_owned();
        sqlx::query(
            r#"INSERT INTO photos (id, file_path, file_name, file_size, content_hash, format, taken_at,
                                   decode_status, thumb_path, created_at, updated_at)
               VALUES (?1, ?2, ?3, 100, ?4, 'jpg', ?5, 'ok', ?2, ?6, ?6)"#,
        )
        .bind((idx + 1) as i64)
        .bind(&pstr)
        .bind(&fname)
        .bind(format!("div_hash_{idx}"))
        .bind(1_750_000_000i64 + (idx as i64) * 60)
        .bind(now_ts)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    let coord = Arc::new(SemanticIndexCoordinator::new(ModelSearchPaths::for_dirs(
        Some(fixtures_clip),
        PathBuf::from("/tmp/time-reel-diverse-300-appdata"),
    )));
    let noop_emit: SemanticProgressFn = Arc::new(|_| {});
    assert!(coord.try_start());
    let rep = run_semantic_index(pool.clone(), coord.clone(), false, noop_emit).await;
    coord.finish();
    assert_eq!(rep.status, "done");
    assert_eq!(rep.total_indexed_in_db, 300);

    let engine = SearchEngine::new();
    let now = fixed_now();

    // 1. 搜「猫」：不再因 0.44 硬阈值归零，至少返回 10 条（收敛为 20 条最接近候选），且诚实标记低置信度
    let res_cat = engine
        .search_with_semantic_at(
            &pool,
            &SearchRequest {
                query: "猫".into(),
                sort: SearchSort::Relevance,
                ..Default::default()
            },
            Some(&coord),
            now,
        )
        .await
        .unwrap();
    assert!(
        res_cat.items.len() >= 10,
        "300 张集上搜「猫」应至少返回 10 条，实际 {}",
        res_cat.items.len()
    );
    assert!(
        res_cat.semantic_low_confidence,
        "300 张集不含真猫，搜「猫」应触发低置信度标记"
    );

    // 2. 搜「日落」「美食」「夜景」「花」：均应正常高/中置信度召回，且 Top-1 命中真实标定目标
    for (q, expected_min_count, expect_high_top1) in [
        ("日落", 10usize, true),
        ("夜景", 20usize, true),
        ("美食", 10usize, true),
        ("花", 1usize, false),
    ] {
        let r = engine
            .search_with_semantic_at(
                &pool,
                &SearchRequest {
                    query: q.into(),
                    sort: SearchSort::Relevance,
                    ..Default::default()
                },
                Some(&coord),
                now,
            )
            .await
            .unwrap();
        assert!(
            !r.semantic_low_confidence,
            "库中存在真实目标的查询「{q}」不应误判为低置信度"
        );
        assert!(
            r.items.len() >= expected_min_count,
            "查询「{q}」应至少返回 {expected_min_count} 条，实际 {}",
            r.items.len()
        );
        let top1_conf = r.items[0].match_reasons.iter().find_map(|m| match m {
            MatchReason::Semantic { confidence, .. } => Some(*confidence),
            _ => None,
        });
        if expect_high_top1 {
            assert_eq!(
                top1_conf,
                Some(SemanticConfidence::High),
                "查询「{q}」Top-1 应为 High 分档"
            );
        } else {
            assert_eq!(
                top1_conf,
                Some(SemanticConfidence::Medium),
                "查询「{q}」Top-1 应为 Medium 分档"
            );
        }
    }
}
