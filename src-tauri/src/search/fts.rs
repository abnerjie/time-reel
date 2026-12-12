//! FTS5 关键词全文检索与无 FTS5 时的 LIKE 自动降级
//!
//! - 启动时通过 `PRAGMA compile_options` 自检 `ENABLE_FTS5`；
//! - 若未编入 FTS5，跳过虚表创建并透明回退至 SQL `LIKE` 查询，绝不阻断启动或搜索；
//! - 对 1–2 字中文短词（FTS5 trigram 要求 >= 3 字符），自动配合 LIKE 精确兜底。

use std::collections::{BTreeSet, HashMap, HashSet};

use sqlx::{Row, SqlitePool};

use super::parser::{normalize_trad_to_simp, LOCATION_TAG_PREFIX};

/// 检测当前 SQLite 是否编入 FTS5 模块
pub async fn is_fts5_available(pool: &SqlitePool) -> bool {
    let rows = match sqlx::query("PRAGMA compile_options").fetch_all(pool).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("检测 SQLite compile_options 失败，将降级使用 LIKE 检索: {e:#}");
            return false;
        }
    };
    rows.iter().any(|r| {
        r.try_get::<String, usize>(0)
            .map(|opt| opt.eq_ignore_ascii_case("ENABLE_FTS5"))
            .unwrap_or(false)
    })
}

/// 检查 `photos_fts` 虚表当前是否存在
pub async fn fts_table_exists(pool: &SqlitePool) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='photos_fts')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false)
}

/// FTS5 启动守卫：若编入 FTS5 则幂等创建 `photos_fts`（trigram 分词器），否则跳过并降级
pub async fn ensure_fts_table(pool: &SqlitePool) -> anyhow::Result<bool> {
    if !is_fts5_available(pool).await {
        tracing::info!("当前 SQLite 未启用 FTS5，跳过 photos_fts 创建并启用 LIKE 降级检索");
        return Ok(false);
    }

    let create_res = sqlx::query(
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
    .execute(pool)
    .await;

    match create_res {
        Ok(_) => Ok(true),
        Err(e) => {
            tracing::warn!("创建 photos_fts 失败（自动降级为 LIKE 检索）: {e:#}");
            Ok(false)
        }
    }
}

/// 若 `photos_fts` 可用且行数与 `photos` 不一致，执行一次全量同步
pub async fn ensure_fts_populated(pool: &SqlitePool) -> anyhow::Result<usize> {
    if !fts_table_exists(pool).await {
        return Ok(0);
    }
    let photo_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM photos")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let fts_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM photos_fts")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    if photo_count == 0 && fts_count == 0 {
        return Ok(0);
    }
    if photo_count != fts_count {
        return sync_photos_fts(pool, None).await;
    }
    Ok(0)
}

fn camera_chinese_alias(make: &str) -> Option<&'static str> {
    let lower = make.to_lowercase();
    if lower.contains("canon") {
        Some("佳能")
    } else if lower.contains("apple") || lower.contains("iphone") {
        Some("苹果")
    } else if lower.contains("sony") {
        Some("索尼")
    } else if lower.contains("nikon") {
        Some("尼康")
    } else if lower.contains("fuji") {
        Some("富士")
    } else if lower.contains("leica") {
        Some("徕卡")
    } else if lower.contains("huawei") {
        Some("华为")
    } else if lower.contains("xiaomi") {
        Some("小米")
    } else if lower.contains("samsung") {
        Some("三星")
    } else if lower.contains("dji") {
        Some("大疆")
    } else if lower.contains("ricoh") {
        Some("理光")
    } else if lower.contains("olympus") {
        Some("奥林巴斯")
    } else if lower.contains("panasonic") {
        Some("松下")
    } else {
        None
    }
}

/// 全量（`photo_ids = None`）或增量刷新 `photos_fts`
pub async fn sync_photos_fts(
    pool: &SqlitePool,
    photo_ids: Option<&[i64]>,
) -> anyhow::Result<usize> {
    if !fts_table_exists(pool).await {
        return Ok(0);
    }

    if let Some(ids) = photo_ids {
        if ids.is_empty() {
            return Ok(0);
        }
    }

    // 1. 预加载 geocode_cache（label -> 省市区国家拼接文本），供 location_text 展开
    let mut geo_text_by_label: HashMap<String, String> = HashMap::new();
    let geo_rows = sqlx::query(
        r#"SELECT country, state, city, district, label
           FROM geocode_cache
           WHERE label IS NOT NULL AND TRIM(label) != ''"#,
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    for row in geo_rows {
        let label: String = row.get("label");
        let mut parts: BTreeSet<String> = BTreeSet::new();
        for col in ["country", "state", "city", "district", "label"] {
            if let Some(v) = row.get::<Option<String>, _>(col) {
                let t = v.trim();
                if !t.is_empty() {
                    parts.insert(t.to_string());
                    let simp = normalize_trad_to_simp(t);
                    if simp != t {
                        parts.insert(simp);
                    }
                }
            }
        }
        geo_text_by_label.insert(label, parts.into_iter().collect::<Vec<_>>().join(" "));
    }

    // 2. 拉取目标照片基础信息
    let target_set: Option<HashSet<i64>> = photo_ids.map(|ids| ids.iter().copied().collect());
    let photo_rows = sqlx::query(
        r#"SELECT id, file_name, camera_make, camera_model, lens_model
           FROM photos
           ORDER BY id ASC"#,
    )
    .fetch_all(pool)
    .await?;

    struct PhotoFtsSource {
        id: i64,
        file_name: String,
        camera_text: String,
    }

    let mut sources: Vec<PhotoFtsSource> = Vec::new();
    for row in photo_rows {
        let id: i64 = row.get("id");
        if let Some(ref set) = target_set {
            if !set.contains(&id) {
                continue;
            }
        }
        let file_name: String = row.get("file_name");
        let mut cam_parts: Vec<String> = Vec::new();
        if let Some(make) = row.get::<Option<String>, _>("camera_make") {
            let t = make.trim();
            if !t.is_empty() {
                cam_parts.push(t.to_string());
                if let Some(zh) = camera_chinese_alias(t) {
                    cam_parts.push(zh.to_string());
                }
            }
        }
        if let Some(model) = row.get::<Option<String>, _>("camera_model") {
            let t = model.trim();
            if !t.is_empty() {
                cam_parts.push(t.to_string());
            }
        }
        if let Some(lens) = row.get::<Option<String>, _>("lens_model") {
            let t = lens.trim();
            if !t.is_empty() {
                cam_parts.push(t.to_string());
            }
        }
        sources.push(PhotoFtsSource {
            id,
            file_name,
            camera_text: cam_parts.join(" "),
        });
    }

    // 3. 拉取标签与地点文本
    let mut tags_by_photo: HashMap<i64, Vec<String>> = HashMap::new();
    let mut loc_by_photo: HashMap<i64, Vec<String>> = HashMap::new();
    let tag_rows = sqlx::query(
        r#"SELECT pt.photo_id, t.name
           FROM photo_tags pt
           INNER JOIN tags t ON t.id = pt.tag_id"#,
    )
    .fetch_all(pool)
    .await?;
    for row in tag_rows {
        let pid: i64 = row.get("photo_id");
        if let Some(ref set) = target_set {
            if !set.contains(&pid) {
                continue;
            }
        }
        let name: String = row.get("name");
        let simp = normalize_trad_to_simp(&name);
        tags_by_photo.entry(pid).or_default().push(name.clone());
        if simp != name {
            tags_by_photo.entry(pid).or_default().push(simp);
        }
        if let Some(label) = name.strip_prefix(LOCATION_TAG_PREFIX) {
            let loc_entry = loc_by_photo.entry(pid).or_default();
            loc_entry.push(label.to_string());
            let simp_label = normalize_trad_to_simp(label);
            if simp_label != label {
                loc_entry.push(simp_label);
            }
            if let Some(expanded) = geo_text_by_label.get(label) {
                loc_entry.push(expanded.clone());
            }
        }
    }

    // 4. 拉取人物与称谓别名文本
    let mut people_by_photo: HashMap<i64, BTreeSet<String>> = HashMap::new();
    let alias_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='person_aliases')",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(false);

    let mut aliases_by_person: HashMap<i64, Vec<String>> = HashMap::new();
    if alias_exists {
        let arows = sqlx::query("SELECT person_id, alias FROM person_aliases")
            .fetch_all(pool)
            .await
            .unwrap_or_default();
        for row in arows {
            let person_id: i64 = row.get("person_id");
            let alias: String = row.get("alias");
            aliases_by_person.entry(person_id).or_default().push(alias);
        }
    }

    let face_rows = sqlx::query(
        r#"SELECT DISTINCT f.photo_id, f.person_id, p.name
           FROM faces f
           INNER JOIN people p ON p.id = f.person_id
           WHERE f.person_id IS NOT NULL"#,
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for row in face_rows {
        let pid: i64 = row.get("photo_id");
        if let Some(ref set) = target_set {
            if !set.contains(&pid) {
                continue;
            }
        }
        let person_id: i64 = row.get("person_id");
        let entry = people_by_photo.entry(pid).or_default();
        if let Some(name) = row.get::<Option<String>, _>("name") {
            let t = name.trim();
            if !t.is_empty() {
                entry.insert(t.to_string());
            }
        }
        if let Some(als) = aliases_by_person.get(&person_id) {
            for a in als {
                entry.insert(a.clone());
            }
        }
    }

    // 5. 事务更新 photos_fts
    let mut tx = pool.begin().await?;
    if let Some(ids) = photo_ids {
        for &id in ids {
            sqlx::query("DELETE FROM photos_fts WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    } else {
        sqlx::query("DELETE FROM photos_fts")
            .execute(&mut *tx)
            .await?;
    }

    let mut written = 0usize;
    for src in &sources {
        let location_text = loc_by_photo
            .get(&src.id)
            .map(|v| v.join(" "))
            .unwrap_or_default();
        let people_text = people_by_photo
            .get(&src.id)
            .map(|s| s.iter().cloned().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let tags_text = tags_by_photo
            .get(&src.id)
            .map(|v| v.join(" "))
            .unwrap_or_default();

        sqlx::query(
            r#"INSERT INTO photos_fts (photo_id, file_name, location_text, people_text, tags_text, camera_text)
               VALUES (?, ?, ?, ?, ?, ?)"#,
        )
        .bind(src.id)
        .bind(&src.file_name)
        .bind(&location_text)
        .bind(&people_text)
        .bind(&tags_text)
        .bind(&src.camera_text)
        .execute(&mut *tx)
        .await?;
        written += 1;
    }

    tx.commit().await?;
    Ok(written)
}

/// 删除照片时同步移除 FTS 记录
pub async fn delete_photos_from_fts(pool: &SqlitePool, photo_ids: &[i64]) -> anyhow::Result<()> {
    if photo_ids.is_empty() || !fts_table_exists(pool).await {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for &id in photo_ids {
        sqlx::query("DELETE FROM photos_fts WHERE photo_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// 将任意用户输入安全包裹为 FTS5 短语字面量，防止引号或操作符引发语法错误
fn escape_fts5_phrase(token: &str) -> String {
    let escaped = token.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

/// 关键词检索：优先走 `photos_fts`（trigram >= 3 字符），1-2 字短词或无 FTS5 时自动回退 LIKE
///
/// 返回 `(photo_id -> score, channel)`，其中 channel 为 `"fts5"` / `"like"` / `"fts5+like"`
pub async fn search_keywords(
    pool: &SqlitePool,
    keyword_query: &str,
    force_like_fallback: bool,
) -> anyhow::Result<(HashMap<i64, f32>, String)> {
    let tokens: Vec<String> = keyword_query
        .split_whitespace()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Ok((HashMap::new(), "none".into()));
    }

    let can_use_fts = !force_like_fallback && fts_table_exists(pool).await;
    let mut used_fts = false;
    let mut used_like = false;

    let mut per_token_scores: Vec<HashMap<i64, f32>> = Vec::with_capacity(tokens.len());

    for token in &tokens {
        let char_len = token.chars().count();
        let simp_token = normalize_trad_to_simp(token);
        let mut token_map: HashMap<i64, f32> = HashMap::new();

        if can_use_fts && char_len >= 3 {
            let fts_query = escape_fts5_phrase(&simp_token);
            let rows = sqlx::query(
                r#"SELECT photo_id, bm25(photos_fts) AS rank
                   FROM photos_fts
                   WHERE photos_fts MATCH ?
                   ORDER BY rank ASC
                   LIMIT 2000"#,
            )
            .bind(&fts_query)
            .fetch_all(pool)
            .await;

            match rows {
                Ok(list) => {
                    used_fts = true;
                    for row in list {
                        let pid: i64 = row.get("photo_id");
                        let rank: f64 = row.try_get("rank").unwrap_or(0.0);
                        // bm25 越接近负无穷越相关，映射为 (0.4, 0.95]
                        let score = (0.65 + (rank.abs() / (rank.abs() + 4.0)) * 0.30) as f32;
                        token_map
                            .entry(pid)
                            .and_modify(|s| *s = s.max(score))
                            .or_insert(score);
                    }
                }
                Err(e) => {
                    tracing::warn!("FTS5 MATCH 失败，单次查询回退 LIKE: {e:#}");
                    used_like = true;
                    search_token_via_like(pool, token, &simp_token, &mut token_map).await?;
                }
            }
        } else {
            used_like = true;
            search_token_via_like(pool, token, &simp_token, &mut token_map).await?;
        }

        // 精确命中标签名时追加权重，确保用户手打标签排前列
        let exact_tag_ids: Vec<i64> = sqlx::query_scalar(
            r#"SELECT DISTINCT pt.photo_id
               FROM photo_tags pt
               INNER JOIN tags t ON t.id = pt.tag_id
               WHERE LOWER(t.name) = LOWER(?) OR LOWER(t.name) = LOWER(?)"#,
        )
        .bind(token)
        .bind(&simp_token)
        .fetch_all(pool)
        .await
        .unwrap_or_default();

        for pid in exact_tag_ids {
            token_map
                .entry(pid)
                .and_modify(|s| *s = (*s + 0.25).min(1.25))
                .or_insert(1.0);
        }

        per_token_scores.push(token_map);
    }

    // 多词 AND 交集，分数取均值
    let mut iter = per_token_scores.into_iter();
    let Some(mut acc) = iter.next() else {
        return Ok((HashMap::new(), "none".into()));
    };
    let token_count = tokens.len() as f32;
    for next_map in iter {
        acc.retain(|pid, score| {
            if let Some(&s2) = next_map.get(pid) {
                *score += s2;
                true
            } else {
                false
            }
        });
    }
    for score in acc.values_mut() {
        *score /= token_count;
    }

    let channel = match (used_fts, used_like) {
        (true, false) => "fts5",
        (false, true) => "like",
        (true, true) => "fts5+like",
        (false, false) => "none",
    };

    Ok((acc, channel.to_string()))
}

async fn search_token_via_like(
    pool: &SqlitePool,
    raw_token: &str,
    simp_token: &str,
    out: &mut HashMap<i64, f32>,
) -> anyhow::Result<()> {
    let pat_raw = format!("%{}%", raw_token.to_lowercase());
    let pat_simp = format!("%{}%", simp_token.to_lowercase());

    // 1. 文件名 / 相机字段命中
    let photo_ids: Vec<i64> = sqlx::query_scalar(
        r#"SELECT id FROM photos
           WHERE LOWER(file_name) LIKE ?
              OR LOWER(COALESCE(camera_make, '')) LIKE ?
              OR LOWER(COALESCE(camera_model, '')) LIKE ?
              OR LOWER(COALESCE(lens_model, '')) LIKE ?"#,
    )
    .bind(&pat_raw)
    .bind(&pat_raw)
    .bind(&pat_raw)
    .bind(&pat_raw)
    .fetch_all(pool)
    .await?;
    for pid in photo_ids {
        out.entry(pid)
            .and_modify(|s| *s = s.max(0.70))
            .or_insert(0.70);
    }

    // 2. 标签名命中（涵盖手打标签、地点:*、年份:*、相机:*、人物:*）
    let tag_pids: Vec<i64> = sqlx::query_scalar(
        r#"SELECT DISTINCT pt.photo_id
           FROM photo_tags pt
           INNER JOIN tags t ON t.id = pt.tag_id
           WHERE LOWER(t.name) LIKE ? OR LOWER(t.name) LIKE ?"#,
    )
    .bind(&pat_raw)
    .bind(&pat_simp)
    .fetch_all(pool)
    .await?;
    for pid in tag_pids {
        out.entry(pid)
            .and_modify(|s| *s = s.max(0.85))
            .or_insert(0.85);
    }

    // 3. geocode_cache 层级命中（如搜「广东」命中「深圳市·南山区」）
    let geo_pids: Vec<i64> = sqlx::query_scalar(
        r#"SELECT DISTINCT pt.photo_id
           FROM photo_tags pt
           INNER JOIN tags t ON t.id = pt.tag_id
           WHERE t.name IN (
             SELECT '地点:' || gc.label
             FROM geocode_cache gc
             WHERE gc.label IS NOT NULL
               AND (
                 LOWER(COALESCE(gc.country, '')) LIKE ?
                 OR LOWER(COALESCE(gc.state, '')) LIKE ?
                 OR LOWER(COALESCE(gc.city, '')) LIKE ?
                 OR LOWER(COALESCE(gc.district, '')) LIKE ?
                 OR LOWER(gc.label) LIKE ?
               )
           )"#,
    )
    .bind(&pat_raw)
    .bind(&pat_raw)
    .bind(&pat_raw)
    .bind(&pat_raw)
    .bind(&pat_raw)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for pid in geo_pids {
        out.entry(pid)
            .and_modify(|s| *s = s.max(0.80))
            .or_insert(0.80);
    }

    // 4. 人物名命中
    let people_pids: Vec<i64> = sqlx::query_scalar(
        r#"SELECT DISTINCT f.photo_id
           FROM faces f
           INNER JOIN people p ON p.id = f.person_id
           WHERE p.name IS NOT NULL AND LOWER(p.name) LIKE ?"#,
    )
    .bind(&pat_raw)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for pid in people_pids {
        out.entry(pid)
            .and_modify(|s| *s = s.max(0.85))
            .or_insert(0.85);
    }

    Ok(())
}
