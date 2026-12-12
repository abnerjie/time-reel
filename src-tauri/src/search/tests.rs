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
        name: "林小雨".into(),
        normalized_key: "林小雨".into(),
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

    // 人物与人脸：person 1 = 我（阿楠），person 2 = 林小雨（老婆）
    // photo 1 仅林小雨（1 张脸）；photo 3 两人合照（2 张脸）
    sqlx::query("INSERT INTO people (id, name, created_at, updated_at) VALUES (1, '阿楠', ?, ?), (2, '林小雨', ?, ?)")
        .bind(now)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await
        .unwrap();

    let dummy_emb = vec![0u8; 16];
    let faces = [
        (1_i64, 1_i64, 2_i64), // photo 1: 林小雨
        (2_i64, 3_i64, 1_i64), // photo 3: 阿楠
        (3_i64, 3_i64, 2_i64), // photo 3: 林小雨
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
        person_display_name: "林小雨".into(),
        is_self: false,
    });
    dict_bound.self_person = Some(PersonFilter {
        person_id: 1,
        display_name: "阿楠".into(),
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
    let p18 = parser.parse("2026年 林小雨 旅行", &dict, now);
    assert_eq!(
        p18.filters.date_range.as_ref().map(|d| d.label.as_str()),
        Some("2026年")
    );
    assert_eq!(p18.filters.people.len(), 1);
    assert_eq!(p18.filters.people[0].display_name, "林小雨");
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

    // 3) 人物 + 合照：和我老婆的合照 -> photo 3（photo 1 只有林小雨一人）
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

    // 4) 仅人物：林小雨 -> photo 1 & photo 3
    let r = engine
        .search_at(
            &pool,
            &SearchRequest {
                query: "林小雨".into(),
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
    let fixture_path = std::path::Path::new("/home/nan/agent-handoff/fixtures/tr-919.db");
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
