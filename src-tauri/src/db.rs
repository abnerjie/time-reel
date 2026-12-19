//! SQLite 连接与查询（sqlx，WAL 模式）

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};

use crate::auto_tag::{self, AutoTagPhotoRow};
use crate::geocode::{self, ReverseGeocoder};
use crate::models::{
    AutoTagReport, LibraryFolder, LibraryStats, PhotoDetail, PhotoSummary, PlaceSummary,
    PlacesOverview, TagWithCount,
};

pub async fn init(db_path: &Path) -> anyhow::Result<SqlitePool> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(opts)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    reconcile_geocode_cache_and_tags(&pool).await?;
    crate::search::init_search_storage(&pool).await;
    Ok(pool)
}

/// 格式化规则升级后，离线自愈 `geocode_cache.label` 与已生成的自动地点标签（幂等、零网络请求）
///
/// 仅当某条缓存记录含结构化地点字段且按最新 [`geocode::format_place_label`] 计算的 `label`
/// 与库内旧值不一致时才开启写事务：
/// 1. 刷新 `geocode_cache.label`；
/// 2. 将对应坐标桶下照片的旧 `source = 'auto'` 地点标签平滑迁移至新地名（不动用户手打标签）；
/// 3. 清理由此变成无照片引用的 `kind = 'auto'` 旧地点标签。
pub async fn reconcile_geocode_cache_and_tags(pool: &SqlitePool) -> anyhow::Result<usize> {
    let cache_rows = sqlx::query(
        r#"SELECT coord_key, country, country_code, state, city, district, display_name, label
           FROM geocode_cache"#,
    )
    .fetch_all(pool)
    .await?;

    let mut changed_buckets: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    for r in cache_rows {
        let coord_key: String = r.get("coord_key");
        let country: Option<String> = r.get("country");
        let country_code: Option<String> = r.get("country_code");
        let state: Option<String> = r.get("state");
        let city: Option<String> = r.get("city");
        let district: Option<String> = r.get("district");
        let display_name: Option<String> = r.get("display_name");
        let stored_label: Option<String> = r.get("label");

        let new_label = geocode::format_cached_row_label(
            country.as_deref(),
            country_code.as_deref(),
            state.as_deref(),
            city.as_deref(),
            district.as_deref(),
            display_name.as_deref(),
            stored_label.as_deref(),
        );

        if new_label != stored_label {
            changed_buckets.insert(coord_key, (stored_label, new_label));
        }
    }

    if changed_buckets.is_empty() {
        return Ok(0);
    }

    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;

    for (coord_key, (_, new_label)) in &changed_buckets {
        sqlx::query("UPDATE geocode_cache SET label = ? WHERE coord_key = ?")
            .bind(new_label.as_deref())
            .bind(coord_key)
            .execute(&mut *tx)
            .await?;
    }

    let existing_tag_rows = sqlx::query("SELECT id, name FROM tags")
        .fetch_all(&mut *tx)
        .await?;
    let mut tag_cache: HashMap<String, i64> = existing_tag_rows
        .into_iter()
        .map(|r| (r.get::<String, _>("name"), r.get::<i64, _>("id")))
        .collect();

    let gps_photos = sqlx::query(
        "SELECT id, gps_latitude, gps_longitude FROM photos WHERE gps_latitude IS NOT NULL AND gps_longitude IS NOT NULL",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut touched_old_tag_ids: HashSet<i64> = HashSet::new();
    let mut migrated_links = 0usize;

    for r in gps_photos {
        let photo_id: i64 = r.get("id");
        let lat: f64 = r.get("gps_latitude");
        let lon: f64 = r.get("gps_longitude");
        let Some((coord_key, _, _)) = geocode::quantize_coord(lat, lon) else {
            continue;
        };
        let Some((Some(old_label), Some(new_label))) = changed_buckets.get(&coord_key) else {
            continue;
        };
        if old_label == new_label {
            continue;
        }

        let old_tag_name = format!("{}{old_label}", auto_tag::LOCATION_TAG_PREFIX);
        let Some(&old_tag_id) = tag_cache.get(&old_tag_name) else {
            continue;
        };

        let del = sqlx::query(
            "DELETE FROM photo_tags WHERE photo_id = ? AND tag_id = ? AND source = 'auto'",
        )
        .bind(photo_id)
        .bind(old_tag_id)
        .execute(&mut *tx)
        .await?;
        if del.rows_affected() == 0 {
            continue;
        }

        let new_tag_name = format!("{}{new_label}", auto_tag::LOCATION_TAG_PREFIX);
        let new_tag_id = if let Some(&id) = tag_cache.get(&new_tag_name) {
            id
        } else {
            let res = sqlx::query(
                "INSERT INTO tags (name, kind, color, created_at) VALUES (?, 'auto', NULL, ?)",
            )
            .bind(&new_tag_name)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            let id = res.last_insert_rowid();
            tag_cache.insert(new_tag_name, id);
            id
        };

        sqlx::query(
            r#"INSERT OR IGNORE INTO photo_tags (photo_id, tag_id, source, confidence, created_at)
               VALUES (?, ?, 'auto', NULL, ?)"#,
        )
        .bind(photo_id)
        .bind(new_tag_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        touched_old_tag_ids.insert(old_tag_id);
        migrated_links += 1;
    }

    for old_tag_id in touched_old_tag_ids {
        sqlx::query(
            r#"DELETE FROM tags
               WHERE id = ?
                 AND kind = 'auto'
                 AND NOT EXISTS (SELECT 1 FROM photo_tags pt WHERE pt.tag_id = tags.id)"#,
        )
        .bind(old_tag_id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    let updated_count = changed_buckets.len();
    tracing::info!(
        "reconciled geocode_cache labels: cache_updated={}, photo_tag_links_migrated={}",
        updated_count,
        migrated_links
    );
    Ok(updated_count)
}

pub async fn list_photos(
    pool: &SqlitePool,
    offset: i64,
    limit: i64,
) -> anyhow::Result<Vec<PhotoSummary>> {
    let rows = sqlx::query(
        r#"SELECT p.id, p.file_path, p.file_name, p.width, p.height, p.taken_at,
                  p.thumb_path, p.decode_status, p.file_status, p.decode_error,
                  EXISTS(SELECT 1 FROM favorites f WHERE f.photo_id = p.id) AS is_favorite
           FROM photos p
           ORDER BY p.taken_at DESC NULLS LAST, p.id DESC
           LIMIT ? OFFSET ?"#,
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(row_to_summary).collect())
}

pub async fn get_photo(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<PhotoDetail>> {
    let row = sqlx::query(
        r#"SELECT p.*, EXISTS(SELECT 1 FROM favorites f WHERE f.photo_id = p.id) AS is_favorite
           FROM photos p WHERE p.id = ?"#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else { return Ok(None) };
    Ok(Some(PhotoDetail {
        summary: row_to_summary(&r),
        preview_path: r.get("preview_path"),
        file_size: r.get("file_size"),
        format: r.get("format"),
        camera_make: r.get("camera_make"),
        camera_model: r.get("camera_model"),
        lens_model: r.get("lens_model"),
        iso: r.get("iso"),
        aperture: r.get("aperture"),
        shutter_speed: r.get("shutter_speed"),
        focal_length: r.get("focal_length"),
        gps_latitude: r.get("gps_latitude"),
        gps_longitude: r.get("gps_longitude"),
        content_hash: r.get("content_hash"),
    }))
}

pub async fn get_stats(pool: &SqlitePool) -> anyhow::Result<LibraryStats> {
    let row = sqlx::query(
        r#"SELECT COUNT(*) AS c,
                  MIN(taken_at) AS earliest,
                  MAX(taken_at) AS latest,
                  COALESCE(SUM(CASE WHEN file_status = 'offline' THEN 1 ELSE 0 END), 0) AS offline_count
           FROM photos"#,
    )
    .fetch_one(pool)
    .await?;
    let folder_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM library_folders")
        .fetch_one(pool)
        .await?;
    let video_skipped: i64 = if folder_count > 0 {
        sqlx::query_scalar("SELECT COALESCE(SUM(video_skipped), 0) FROM library_folders")
            .fetch_one(pool)
            .await?
    } else {
        get_setting(pool, "video_skipped")
            .await?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    Ok(LibraryStats {
        photo_count: row.get("c"),
        video_skipped,
        earliest_taken_at: row.get("earliest"),
        latest_taken_at: row.get("latest"),
        offline_count: row.get("offline_count"),
    })
}

/// 返回新的收藏状态
pub async fn toggle_favorite(pool: &SqlitePool, id: i64) -> anyhow::Result<bool> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM favorites WHERE photo_id = ?)")
            .bind(id)
            .fetch_one(pool)
            .await?;
    if exists {
        sqlx::query("DELETE FROM favorites WHERE photo_id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(false)
    } else {
        sqlx::query("INSERT INTO favorites (photo_id, created_at) VALUES (?, ?)")
            .bind(id)
            .bind(chrono::Utc::now().timestamp())
            .execute(pool)
            .await?;
        Ok(true)
    }
}

pub async fn get_setting(pool: &SqlitePool, key: &str) -> anyhow::Result<Option<String>> {
    let v: Option<String> =
        sqlx::query_scalar("SELECT value FROM user_settings WHERE key = ?")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(v)
}

/// 查询库中已有的所有 content_hash 与 file_path，用于增量扫描查重
pub async fn list_existing_hashes_and_paths(
    pool: &SqlitePool,
) -> anyhow::Result<(HashSet<String>, HashSet<String>)> {
    let rows = sqlx::query("SELECT content_hash, file_path FROM photos")
        .fetch_all(pool)
        .await?;
    let mut hashes = HashSet::with_capacity(rows.len());
    let mut paths = HashSet::with_capacity(rows.len());
    for r in rows {
        hashes.insert(r.get::<String, _>("content_hash"));
        paths.insert(r.get::<String, _>("file_path"));
    }
    Ok((hashes, paths))
}

/// 查询库中已有的 `content_hash -> file_path` 映射与 `file_path` 集合，用于扫描时区分真实重复与疑似移动
pub async fn list_existing_hash_path_map(
    pool: &SqlitePool,
) -> anyhow::Result<(HashMap<String, String>, HashSet<String>)> {
    let rows = sqlx::query("SELECT content_hash, file_path FROM photos")
        .fetch_all(pool)
        .await?;
    let mut by_hash = HashMap::with_capacity(rows.len());
    let mut paths = HashSet::with_capacity(rows.len());
    for r in rows {
        let h: String = r.get("content_hash");
        let p: String = r.get("file_path");
        by_hash.insert(h, p.clone());
        paths.insert(p);
    }
    Ok((by_hash, paths))
}

/// 批量回填 `PhotoSummary.file_status` 与 `decode_error`（供未直接 select 这些列的查询如 `face_db::photos_by_person` 补全状态）
pub async fn hydrate_photo_file_statuses(
    pool: &SqlitePool,
    photos: &mut [PhotoSummary],
) -> anyhow::Result<()> {
    if photos.is_empty() {
        return Ok(());
    }
    let has_decode_error = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'decode_error')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let mut status_map: HashMap<i64, (String, Option<String>)> = HashMap::with_capacity(photos.len());
    let ids: Vec<i64> = photos.iter().map(|p| p.id).collect();
    for chunk in ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let sql = if has_decode_error {
            format!("SELECT id, file_status, decode_error FROM photos WHERE id IN ({placeholders})")
        } else {
            format!("SELECT id, file_status, NULL AS decode_error FROM photos WHERE id IN ({placeholders})")
        };
        let mut q = sqlx::query(&sql);
        for id in chunk {
            q = q.bind(*id);
        }
        let rows = q.fetch_all(pool).await?;
        for r in rows {
            status_map.insert(
                r.get::<i64, _>("id"),
                (
                    r.get::<String, _>("file_status"),
                    r.try_get::<Option<String>, _>("decode_error").ok().flatten(),
                ),
            );
        }
    }
    for p in photos.iter_mut() {
        if let Some((st, err)) = status_map.get(&p.id) {
            p.file_status = st.clone();
            p.decode_error = err.clone();
        }
    }
    Ok(())
}

/// 列出所有已导入的照片库目录（按首次添加时间正序）
pub async fn list_library_folders(pool: &SqlitePool) -> anyhow::Result<Vec<LibraryFolder>> {
    let rows = sqlx::query(
        r#"SELECT id, path, added_at, last_scanned_at, video_skipped
           FROM library_folders
           ORDER BY added_at ASC, id ASC"#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| LibraryFolder {
            id: r.get("id"),
            path: r.get("path"),
            added_at: r.get("added_at"),
            last_scanned_at: r.get("last_scanned_at"),
            video_skipped: r.get("video_skipped"),
        })
        .collect())
}

/// 检查指定目录是否已在库目录列表中
pub async fn has_library_folder(pool: &SqlitePool, path: &str) -> anyhow::Result<bool> {
    let exists: bool = if cfg!(windows) {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM library_folders WHERE LOWER(path) = LOWER(?))",
        )
        .bind(path)
        .fetch_one(pool)
        .await?
    } else {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM library_folders WHERE path = ?)")
            .bind(path)
            .fetch_one(pool)
            .await?
    };
    Ok(exists)
}

/// 记录或更新已导入的目录，并同步兼容旧版 user_settings（library_path / video_skipped）
pub async fn upsert_library_folder(
    pool: &SqlitePool,
    path: &str,
    video_skipped: i64,
) -> anyhow::Result<LibraryFolder> {
    let now = chrono::Utc::now().timestamp();
    let existing_id: Option<i64> = if cfg!(windows) {
        sqlx::query_scalar("SELECT id FROM library_folders WHERE LOWER(path) = LOWER(?) LIMIT 1")
            .bind(path)
            .fetch_optional(pool)
            .await?
    } else {
        sqlx::query_scalar("SELECT id FROM library_folders WHERE path = ? LIMIT 1")
            .bind(path)
            .fetch_optional(pool)
            .await?
    };

    let folder_id = if let Some(id) = existing_id {
        sqlx::query("UPDATE library_folders SET last_scanned_at = ?, video_skipped = ? WHERE id = ?")
            .bind(now)
            .bind(video_skipped)
            .bind(id)
            .execute(pool)
            .await?;
        id
    } else {
        let res = sqlx::query(
            r#"INSERT INTO library_folders (path, added_at, last_scanned_at, video_skipped)
               VALUES (?, ?, ?, ?)"#,
        )
        .bind(path)
        .bind(now)
        .bind(now)
        .bind(video_skipped)
        .execute(pool)
        .await?;
        res.last_insert_rowid()
    };

    // 同步维护旧版单目录与汇总视频跳过计数，保持向后兼容
    set_setting(pool, "library_path", path).await?;
    let total_video_skipped: i64 =
        sqlx::query_scalar("SELECT COALESCE(SUM(video_skipped), 0) FROM library_folders")
            .fetch_one(pool)
            .await?;
    set_setting(pool, "video_skipped", &total_video_skipped.to_string()).await?;

    let row = sqlx::query(
        "SELECT id, path, added_at, last_scanned_at, video_skipped FROM library_folders WHERE id = ?",
    )
    .bind(folder_id)
    .fetch_one(pool)
    .await?;

    Ok(LibraryFolder {
        id: row.get("id"),
        path: row.get("path"),
        added_at: row.get("added_at"),
        last_scanned_at: row.get("last_scanned_at"),
        video_skipped: row.get("video_skipped"),
    })
}

/// 批量写入扫描结果（事务，忽略哈希/路径冲突），返回实际新增条数
pub async fn insert_photos(
    pool: &SqlitePool,
    photos: &[crate::scanner::NewPhoto],
) -> anyhow::Result<usize> {
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;
    let mut inserted = 0usize;
    for p in photos {
        let res = sqlx::query(
            r#"INSERT OR IGNORE INTO photos
               (file_path, file_name, file_size, content_hash, format, width, height,
                orientation, taken_at, taken_at_source, camera_make, camera_model, lens_model,
                iso, aperture, shutter_speed, focal_length, gps_latitude, gps_longitude,
                decode_status, thumb_path, preview_path, created_at, updated_at)
               VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"#,
        )
        .bind(&p.file_path)
        .bind(&p.file_name)
        .bind(p.file_size)
        .bind(&p.content_hash)
        .bind(&p.format)
        .bind(p.width)
        .bind(p.height)
        .bind(p.orientation)
        .bind(p.taken_at)
        .bind(&p.taken_at_source)
        .bind(&p.camera_make)
        .bind(&p.camera_model)
        .bind(&p.lens_model)
        .bind(p.iso)
        .bind(p.aperture)
        .bind(&p.shutter_speed)
        .bind(p.focal_length)
        .bind(p.gps_latitude)
        .bind(p.gps_longitude)
        .bind(&p.decode_status)
        .bind(&p.thumb_path)
        .bind(&p.preview_path)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        inserted += res.rows_affected() as usize;
    }
    tx.commit().await?;
    Ok(inserted)
}

pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO user_settings (key, value, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(chrono::Utc::now().timestamp())
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ThumbJob {
    pub id: i64,
    pub file_path: String,
    pub content_hash: String,
}

/// 列出所有可解码照片（decode_status='ok'），用于批量重建缩略图
#[allow(dead_code)]
pub async fn list_thumb_jobs(pool: &SqlitePool) -> anyhow::Result<Vec<ThumbJob>> {
    let rows = sqlx::query(
        r#"SELECT id, file_path, content_hash
           FROM photos
           WHERE decode_status = 'ok'
           ORDER BY id ASC"#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| ThumbJob {
            id: r.get("id"),
            file_path: r.get("file_path"),
            content_hash: r.get("content_hash"),
        })
        .collect())
}

/// 列出所有待自动恢复的在线 HEIC/HEIF 照片：
/// 1. 历史标记为 `unsupported` 且在线的 HEIC/HEIF；
/// 2. 历史因文件暂时移走被误标为 `failed`、如今重定位后已在线且尚未写入明确 `decode_error`（且无缩略图）的 HEIC/HEIF；
/// 3. 明确排除离线记录（`file_status = 'offline'`）以及已写入明确失败原因（`decode_error IS NOT NULL`）的记录，避免反复重试。
pub async fn list_recoverable_heic_jobs(pool: &SqlitePool) -> anyhow::Result<Vec<ThumbJob>> {
    let has_file_status = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'file_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let has_decode_error = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'decode_error')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let sql = match (has_file_status, has_decode_error) {
        (true, true) => {
            r#"SELECT id, file_path, content_hash
               FROM photos
               WHERE LOWER(format) IN ('heic', 'heif')
                 AND COALESCE(file_status, 'ok') != 'offline'
                 AND (
                   decode_status = 'unsupported'
                   OR (
                     decode_status = 'failed'
                     AND (thumb_path IS NULL OR TRIM(thumb_path) = '')
                     AND (decode_error IS NULL OR TRIM(decode_error) = '')
                   )
                 )
               ORDER BY id ASC"#
        }
        (false, true) => {
            r#"SELECT id, file_path, content_hash
               FROM photos
               WHERE LOWER(format) IN ('heic', 'heif')
                 AND (
                   decode_status = 'unsupported'
                   OR (
                     decode_status = 'failed'
                     AND (thumb_path IS NULL OR TRIM(thumb_path) = '')
                     AND (decode_error IS NULL OR TRIM(decode_error) = '')
                   )
                 )
               ORDER BY id ASC"#
        }
        (true, false) => {
            r#"SELECT id, file_path, content_hash
               FROM photos
               WHERE LOWER(format) IN ('heic', 'heif')
                 AND COALESCE(file_status, 'ok') != 'offline'
                 AND decode_status = 'unsupported'
               ORDER BY id ASC"#
        }
        (false, false) => {
            r#"SELECT id, file_path, content_hash
               FROM photos
               WHERE decode_status = 'unsupported'
                 AND LOWER(format) IN ('heic', 'heif')
               ORDER BY id ASC"#
        }
    };

    let rows = sqlx::query(sql).fetch_all(pool).await?;
    Ok(rows
        .iter()
        .map(|r| ThumbJob {
            id: r.get("id"),
            file_path: r.get("file_path"),
            content_hash: r.get("content_hash"),
        })
        .collect())
}

/// 恢复单张历史 `unsupported` / 无原因误标 `failed` 照片：补全尺寸、EXIF 元数据与缩略图路径，
/// 并将 `decode_status` 置为 `ok`、清空 `decode_error`、确保 `file_status = 'ok'`。
pub async fn update_recovered_photo(
    pool: &SqlitePool,
    id: i64,
    recovered: &crate::scanner::RecoveredPhoto,
) -> anyhow::Result<()> {
    let has_decode_error = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'decode_error')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);
    let has_file_status = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'file_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    let sql = match (has_decode_error, has_file_status) {
        (true, true) => {
            r#"UPDATE photos
               SET width = ?,
                   height = ?,
                   orientation = ?,
                   taken_at = ?,
                   taken_at_source = ?,
                   camera_make = ?,
                   camera_model = ?,
                   lens_model = ?,
                   iso = ?,
                   aperture = ?,
                   shutter_speed = ?,
                   focal_length = ?,
                   gps_latitude = ?,
                   gps_longitude = ?,
                   decode_status = 'ok',
                   decode_error = NULL,
                   file_status = 'ok',
                   thumb_path = ?,
                   preview_path = ?,
                   updated_at = ?
               WHERE id = ?"#
        }
        (true, false) => {
            r#"UPDATE photos
               SET width = ?,
                   height = ?,
                   orientation = ?,
                   taken_at = ?,
                   taken_at_source = ?,
                   camera_make = ?,
                   camera_model = ?,
                   lens_model = ?,
                   iso = ?,
                   aperture = ?,
                   shutter_speed = ?,
                   focal_length = ?,
                   gps_latitude = ?,
                   gps_longitude = ?,
                   decode_status = 'ok',
                   decode_error = NULL,
                   thumb_path = ?,
                   preview_path = ?,
                   updated_at = ?
               WHERE id = ?"#
        }
        (false, true) => {
            r#"UPDATE photos
               SET width = ?,
                   height = ?,
                   orientation = ?,
                   taken_at = ?,
                   taken_at_source = ?,
                   camera_make = ?,
                   camera_model = ?,
                   lens_model = ?,
                   iso = ?,
                   aperture = ?,
                   shutter_speed = ?,
                   focal_length = ?,
                   gps_latitude = ?,
                   gps_longitude = ?,
                   decode_status = 'ok',
                   file_status = 'ok',
                   thumb_path = ?,
                   preview_path = ?,
                   updated_at = ?
               WHERE id = ?"#
        }
        (false, false) => {
            r#"UPDATE photos
               SET width = ?,
                   height = ?,
                   orientation = ?,
                   taken_at = ?,
                   taken_at_source = ?,
                   camera_make = ?,
                   camera_model = ?,
                   lens_model = ?,
                   iso = ?,
                   aperture = ?,
                   shutter_speed = ?,
                   focal_length = ?,
                   gps_latitude = ?,
                   gps_longitude = ?,
                   decode_status = 'ok',
                   thumb_path = ?,
                   preview_path = ?,
                   updated_at = ?
               WHERE id = ?"#
        }
    };

    sqlx::query(sql)
        .bind(recovered.width)
        .bind(recovered.height)
        .bind(recovered.orientation)
        .bind(recovered.taken_at)
        .bind(&recovered.taken_at_source)
        .bind(&recovered.camera_make)
        .bind(&recovered.camera_model)
        .bind(&recovered.lens_model)
        .bind(recovered.iso)
        .bind(recovered.aperture)
        .bind(&recovered.shutter_speed)
        .bind(recovered.focal_length)
        .bind(recovered.gps_latitude)
        .bind(recovered.gps_longitude)
        .bind(&recovered.thumb_path)
        .bind(&recovered.preview_path)
        .bind(chrono::Utc::now().timestamp())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 将确认损坏或不可解码的照片标记为 `failed` 并写入明确的 `decode_failed:<原因>`，
/// 供 UI 展示且确保后续启动与缩略图重建不再反复重试。
pub async fn mark_photo_decode_failed_with_reason(
    pool: &SqlitePool,
    id: i64,
    raw_reason: &str,
) -> anyhow::Result<()> {
    let reason = crate::heic::format_decode_error(raw_reason);
    let now = chrono::Utc::now().timestamp();
    let has_decode_error = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'decode_error')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);

    if has_decode_error {
        sqlx::query(
            "UPDATE photos SET decode_status = 'failed', decode_error = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&reason)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query("UPDATE photos SET decode_status = 'failed', updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// 将确认损坏或不可解码的历史照片标记为 `failed`（默认原因 `decode_failed:decode_error`）
pub async fn mark_photo_decode_failed(pool: &SqlitePool, id: i64) -> anyhow::Result<()> {
    mark_photo_decode_failed_with_reason(pool, id, "decode_failed:decode_error").await
}

/// 恢复任务发现源文件已不存在时，仅将 `file_status` 标为 `offline` 并保留原 `decode_status`，
/// 绝不将「路径失效/文件被移走」误标为 `decode_status = 'failed'`。
pub async fn mark_photo_offline_preserving_decode_status(
    pool: &SqlitePool,
    id: i64,
) -> anyhow::Result<()> {
    let has_file_status = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('photos') WHERE name = 'file_status')",
    )
    .fetch_one(pool)
    .await
    .map(|v| v != 0)
    .unwrap_or(false);
    if !has_file_status {
        return Ok(());
    }
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        "UPDATE photos SET file_status = 'offline', last_verified_at = ?, updated_at = ? WHERE id = ?",
    )
    .bind(now)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 更新单张照片的缩略图与预览图路径
#[allow(dead_code)]
pub async fn update_thumb_paths(
    pool: &SqlitePool,
    id: i64,
    thumb: &str,
    preview: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE photos SET thumb_path = ?, preview_path = ?, updated_at = ? WHERE id = ?",
    )
    .bind(thumb)
    .bind(preview)
    .bind(chrono::Utc::now().timestamp())
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct PhotoFileRecord {
    pub id: i64,
    pub file_path: String,
    pub file_name: String,
    pub thumb_path: Option<String>,
    pub preview_path: Option<String>,
}

/// 按 ID 列表查询照片文件路径与缓存路径（保留调用方去重后的顺序）
pub async fn get_photo_file_records(
    pool: &SqlitePool,
    ids: &[i64],
) -> anyhow::Result<Vec<PhotoFileRecord>> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut records = Vec::with_capacity(ids.len());
    for &id in ids {
        if !seen.insert(id) {
            continue;
        }
        let row = sqlx::query(
            r#"SELECT id, file_path, file_name, thumb_path, preview_path
               FROM photos WHERE id = ?"#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        if let Some(r) = row {
            records.push(PhotoFileRecord {
                id: r.get("id"),
                file_path: r.get("file_path"),
                file_name: r.get("file_name"),
                thumb_path: r.get("thumb_path"),
                preview_path: r.get("preview_path"),
            });
        }
    }
    Ok(records)
}

/// 在事务中批量删除照片记录及其收藏关系，返回实际删除的照片行数
pub async fn delete_photos_by_ids(pool: &SqlitePool, ids: &[i64]) -> anyhow::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut tx = pool.begin().await?;
    let mut deleted = 0usize;
    for &id in ids {
        sqlx::query("DELETE FROM favorites WHERE photo_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let res = sqlx::query("DELETE FROM photos WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        deleted += res.rows_affected() as usize;
    }
    tx.commit().await?;
    Ok(deleted)
}

/// 移动原文件后同步更新照片路径与文件名
pub async fn update_photo_location(
    pool: &SqlitePool,
    id: i64,
    new_file_path: &str,
    new_file_name: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE photos SET file_path = ?, file_name = ?, updated_at = ? WHERE id = ?",
    )
    .bind(new_file_path)
    .bind(new_file_name)
    .bind(chrono::Utc::now().timestamp())
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 批量设置收藏/取消收藏状态（仅作用于库中存在的照片），返回已处理的照片 ID 列表
pub async fn set_favorites(
    pool: &SqlitePool,
    ids: &[i64],
    favorite: bool,
) -> anyhow::Result<Vec<i64>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let now = chrono::Utc::now().timestamp();
    let mut seen = HashSet::with_capacity(ids.len());
    let mut updated = Vec::with_capacity(ids.len());
    let mut tx = pool.begin().await?;
    for &id in ids {
        if !seen.insert(id) {
            continue;
        }
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM photos WHERE id = ?)")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        if !exists {
            continue;
        }
        if favorite {
            sqlx::query("INSERT OR IGNORE INTO favorites (photo_id, created_at) VALUES (?, ?)")
                .bind(id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query("DELETE FROM favorites WHERE photo_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        updated.push(id);
    }
    tx.commit().await?;
    Ok(updated)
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

fn row_to_tag_with_count(r: &sqlx::sqlite::SqliteRow) -> TagWithCount {
    TagWithCount {
        id: r.get("id"),
        name: r.get("name"),
        kind: r.get("kind"),
        color: r.get("color"),
        photo_count: r.get("photo_count"),
    }
}

/// 列出所有标签及关联照片数（按照片数倒序，其次名称正序）
pub async fn list_tags_with_counts(pool: &SqlitePool) -> anyhow::Result<Vec<TagWithCount>> {
    let rows = sqlx::query(
        r#"SELECT t.id, t.name, t.kind, t.color, COUNT(pt.photo_id) AS photo_count
           FROM tags t
           LEFT JOIN photo_tags pt ON pt.tag_id = t.id
           GROUP BY t.id
           ORDER BY photo_count DESC, t.name ASC"#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(row_to_tag_with_count).collect())
}

/// 按标签分页查询照片摘要（排序与 list_photos 保持一致）
pub async fn photos_by_tag(
    pool: &SqlitePool,
    tag_id: i64,
    offset: i64,
    limit: i64,
) -> anyhow::Result<Vec<PhotoSummary>> {
    let safe_offset = offset.max(0);
    let safe_limit = limit.max(0);
    let rows = sqlx::query(
        r#"SELECT p.id, p.file_path, p.file_name, p.width, p.height, p.taken_at,
                  p.thumb_path, p.decode_status, p.file_status, p.decode_error,
                  EXISTS(SELECT 1 FROM favorites f WHERE f.photo_id = p.id) AS is_favorite
           FROM photos p
           INNER JOIN photo_tags pt ON pt.photo_id = p.id
           WHERE pt.tag_id = ?
           ORDER BY p.taken_at DESC NULLS LAST, p.id DESC
           LIMIT ? OFFSET ?"#,
    )
    .bind(tag_id)
    .bind(safe_limit)
    .bind(safe_offset)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(row_to_summary).collect())
}

/// 给一组照片打标签（不存在则自动创建 custom 标签，重复关联自动忽略），返回最新标签统计
pub async fn add_tag_to_photos(
    pool: &SqlitePool,
    photo_ids: &[i64],
    name: &str,
) -> anyhow::Result<TagWithCount> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        anyhow::bail!("标签名称不能为空");
    }

    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;

    let existing_id: Option<i64> = sqlx::query_scalar("SELECT id FROM tags WHERE name = ? LIMIT 1")
        .bind(trimmed)
        .fetch_optional(&mut *tx)
        .await?;

    let tag_id = if let Some(id) = existing_id {
        id
    } else {
        let res = sqlx::query(
            "INSERT INTO tags (name, kind, color, created_at) VALUES (?, 'custom', NULL, ?)",
        )
        .bind(trimmed)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        res.last_insert_rowid()
    };

    let mut seen = HashSet::with_capacity(photo_ids.len());
    for &photo_id in photo_ids {
        if !seen.insert(photo_id) {
            continue;
        }
        sqlx::query(
            r#"INSERT OR IGNORE INTO photo_tags (photo_id, tag_id, source, confidence, created_at)
               SELECT ?, ?, 'user', NULL, ?
               WHERE EXISTS(SELECT 1 FROM photos WHERE id = ?)"#,
        )
        .bind(photo_id)
        .bind(tag_id)
        .bind(now)
        .bind(photo_id)
        .execute(&mut *tx)
        .await?;
    }

    let row = sqlx::query(
        r#"SELECT t.id, t.name, t.kind, t.color, COUNT(pt.photo_id) AS photo_count
           FROM tags t
           LEFT JOIN photo_tags pt ON pt.tag_id = t.id
           WHERE t.id = ?
           GROUP BY t.id"#,
    )
    .bind(tag_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row_to_tag_with_count(&row))
}

/// 从一组照片移除指定标签
pub async fn remove_tag_from_photos(
    pool: &SqlitePool,
    photo_ids: &[i64],
    tag_id: i64,
) -> anyhow::Result<()> {
    if photo_ids.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    let mut seen = HashSet::with_capacity(photo_ids.len());
    for &photo_id in photo_ids {
        if !seen.insert(photo_id) {
            continue;
        }
        sqlx::query("DELETE FROM photo_tags WHERE photo_id = ? AND tag_id = ?")
            .bind(photo_id)
            .bind(tag_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// 重命名标签（不允许重名或空名）
pub async fn rename_tag(pool: &SqlitePool, tag_id: i64, new_name: &str) -> anyhow::Result<()> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        anyhow::bail!("标签名称不能为空");
    }

    let existing: Option<String> = sqlx::query_scalar("SELECT name FROM tags WHERE id = ?")
        .bind(tag_id)
        .fetch_optional(pool)
        .await?;
    let Some(current_name) = existing else {
        anyhow::bail!("标签不存在");
    };
    if current_name == trimmed {
        return Ok(());
    }

    let conflict: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tags WHERE name = ? AND id != ?)")
            .bind(trimmed)
            .bind(tag_id)
            .fetch_one(pool)
            .await?;
    if conflict {
        anyhow::bail!("标签「{trimmed}」已存在");
    }

    sqlx::query("UPDATE tags SET name = ? WHERE id = ?")
        .bind(trimmed)
        .bind(tag_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 删除标签（photo_tags 通过外键 ON DELETE CASCADE 自动清理）
pub async fn delete_tag(pool: &SqlitePool, tag_id: i64) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM tags WHERE id = ?")
        .bind(tag_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 查询单张照片已关联的标签列表（custom 优先，其次 system、auto）
pub async fn tags_for_photo(
    pool: &SqlitePool,
    photo_id: i64,
) -> anyhow::Result<Vec<TagWithCount>> {
    let rows = sqlx::query(
        r#"SELECT t.id, t.name, t.kind, t.color,
                  (SELECT COUNT(*) FROM photo_tags pt2 WHERE pt2.tag_id = t.id) AS photo_count
           FROM tags t
           INNER JOIN photo_tags pt ON pt.tag_id = t.id
           WHERE pt.photo_id = ?
           ORDER BY CASE t.kind WHEN 'custom' THEN 0 WHEN 'system' THEN 1 ELSE 2 END,
                    t.name ASC"#,
    )
    .bind(photo_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(row_to_tag_with_count).collect())
}

/// 按规则批量自动打标签（幂等；force=true 时先清空旧的自动/系统关联再重算，保留用户手打标签）
///
/// GPS 坐标会按 0.01° 聚类去重，优先命中本地 SQLite `geocode_cache`，未命中时按配置调用可插拔地理编码器，
/// 失败或无结果自动降级为「地点:有坐标」且绝不阻塞或中断分类。
pub async fn auto_tag_library(pool: &SqlitePool, force: bool) -> anyhow::Result<AutoTagReport> {
    let config = geocode::load_config_from_db(pool).await?;
    let geocoder = geocode::build_geocoder(&config);
    auto_tag_library_with_geocoder(pool, force, geocoder.as_deref()).await
}

/// 可注入任意 [`ReverseGeocoder`] 实现的批量自动打标签核心逻辑（便于测试及扩展离线/外部数据源）
pub async fn auto_tag_library_with_geocoder(
    pool: &SqlitePool,
    force: bool,
    geocoder: Option<&dyn ReverseGeocoder>,
) -> anyhow::Result<AutoTagReport> {
    let started = Instant::now();
    let rows = sqlx::query(
        r#"SELECT id, file_name, file_path, format, width, height, taken_at,
                  camera_make, camera_model, focal_length, gps_latitude, gps_longitude,
                  decode_status
           FROM photos
           ORDER BY id ASC"#,
    )
    .fetch_all(pool)
    .await?;

    let photos: Vec<AutoTagPhotoRow> = rows
        .iter()
        .map(|r| AutoTagPhotoRow {
            id: r.get("id"),
            file_name: r.get("file_name"),
            file_path: r.get("file_path"),
            format: r.get("format"),
            width: r.get("width"),
            height: r.get("height"),
            taken_at: r.get("taken_at"),
            camera_make: r.get("camera_make"),
            camera_model: r.get("camera_model"),
            focal_length: r.get("focal_length"),
            gps_latitude: r.get("gps_latitude"),
            gps_longitude: r.get("gps_longitude"),
            decode_status: r.get("decode_status"),
        })
        .collect();

    // 在开启写事务前完成坐标聚类、缓存查询与必要的远程地理编码，避免网络请求期间长时间锁库
    let buckets = geocode::cluster_coordinates(photos.iter().filter_map(|p| {
        match (p.gps_latitude, p.gps_longitude) {
            (Some(lat), Some(lon)) => Some((lat, lon)),
            _ => None,
        }
    }));
    let (location_by_bucket, _geo_stats) = geocode::resolve_buckets(
        pool,
        &buckets,
        geocoder,
        geocode::DEFAULT_MAX_CONSECUTIVE_FAILURES,
    )
    .await?;

    let scanned = photos.len();
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;

    if force {
        sqlx::query("DELETE FROM photo_tags WHERE source IN ('auto', 'system')")
            .execute(&mut *tx)
            .await?;
    }

    let existing_tag_rows = sqlx::query("SELECT id, name FROM tags")
        .fetch_all(&mut *tx)
        .await?;
    let mut tag_cache: HashMap<String, i64> = existing_tag_rows
        .into_iter()
        .map(|r| (r.get::<String, _>("name"), r.get::<i64, _>("id")))
        .collect();
    let loc_tag_like = format!("{}%", auto_tag::LOCATION_TAG_PREFIX);
    let mut removed_stale_loc_links = false;

    let mut rule_hits: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut tagged = 0usize;
    let mut tags_created = 0usize;

    for photo in &photos {
        let resolved_label = match (photo.gps_latitude, photo.gps_longitude) {
            (Some(lat), Some(lon)) => geocode::quantize_coord(lat, lon)
                .and_then(|(key, _, _)| location_by_bucket.get(&key))
                .and_then(|opt| opt.as_deref()),
            _ => None,
        };

        let generated =
            auto_tag::evaluate_photo_with_location(photo, resolved_label, &mut rule_hits);
        let mut photo_newly_tagged = false;

        // 即便 force=false，若该照片此次解析出了真实地名，也清理其旧的自动地点标签
        // （含降级标签「地点:有坐标」与旧规则生成的地名），避免与新地名共存；不动用户手打标签
        if !force {
            if let Some(label) = resolved_label.map(str::trim).filter(|s| !s.is_empty()) {
                let target_loc_tag = format!("{}{label}", auto_tag::LOCATION_TAG_PREFIX);
                let del = sqlx::query(
                    r#"DELETE FROM photo_tags
                       WHERE photo_id = ?
                         AND source = 'auto'
                         AND tag_id IN (
                             SELECT id FROM tags
                             WHERE name LIKE ? AND name != ?
                         )"#,
                )
                .bind(photo.id)
                .bind(&loc_tag_like)
                .bind(&target_loc_tag)
                .execute(&mut *tx)
                .await?;
                if del.rows_affected() > 0 {
                    removed_stale_loc_links = true;
                }
            }
        }

        for tag in generated {
            let tag_id = if let Some(&id) = tag_cache.get(&tag.name) {
                id
            } else {
                let res = sqlx::query(
                    "INSERT INTO tags (name, kind, color, created_at) VALUES (?, ?, NULL, ?)",
                )
                .bind(&tag.name)
                .bind(tag.kind)
                .bind(now)
                .execute(&mut *tx)
                .await?;
                let id = res.last_insert_rowid();
                tag_cache.insert(tag.name.clone(), id);
                tags_created += 1;
                id
            };

            let res = sqlx::query(
                r#"INSERT OR IGNORE INTO photo_tags (photo_id, tag_id, source, confidence, created_at)
                   VALUES (?, ?, ?, NULL, ?)"#,
            )
            .bind(photo.id)
            .bind(tag_id)
            .bind(tag.source)
            .bind(now)
            .execute(&mut *tx)
            .await?;

            if res.rows_affected() > 0 {
                photo_newly_tagged = true;
            }
        }

        if photo_newly_tagged {
            tagged += 1;
        }
    }

    if force {
        sqlx::query(
            r#"DELETE FROM tags
               WHERE kind IN ('auto', 'system')
                 AND NOT EXISTS (SELECT 1 FROM photo_tags pt WHERE pt.tag_id = tags.id)"#,
        )
        .execute(&mut *tx)
        .await?;
    } else if removed_stale_loc_links {
        sqlx::query(
            r#"DELETE FROM tags
               WHERE kind = 'auto'
                 AND name LIKE ?
                 AND NOT EXISTS (SELECT 1 FROM photo_tags pt WHERE pt.tag_id = tags.id)"#,
        )
        .bind(&loc_tag_like)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    let elapsed_ms = started.elapsed().as_millis();
    auto_tag::log_rule_hits(scanned, tagged, tags_created, elapsed_ms, &rule_hits);

    Ok(AutoTagReport {
        scanned,
        tagged,
        tags_created,
        elapsed_ms,
    })
}

/// 判断库内是否存在照片但从未产生过任何自动/系统标签（用于老库在导入/重扫时补打一次，避免启动或重复扫描全量重跑）
pub async fn needs_initial_auto_tag(pool: &SqlitePool) -> anyhow::Result<bool> {
    let has_photos: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM photos)")
        .fetch_one(pool)
        .await?;
    if !has_photos {
        return Ok(false);
    }
    let has_auto_tags: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM photo_tags WHERE source IN ('auto', 'system'))",
    )
    .fetch_one(pool)
    .await?;
    Ok(!has_auto_tags)
}

/// 聚合「地点」页总览：真实地名优先，降级标签「地点:有坐标」单独分组，封面取最新拍摄且有缩略图的照片
pub async fn list_places(pool: &SqlitePool) -> anyhow::Result<PlacesOverview> {
    let loc_prefix_like = format!("{}%", auto_tag::LOCATION_TAG_PREFIX);

    let rows = sqlx::query(
        r#"SELECT t.id AS tag_id,
                  t.name AS tag_name,
                  COUNT(pt.photo_id) AS photo_count,
                  MIN(p.taken_at) AS earliest_taken_at,
                  MAX(p.taken_at) AS latest_taken_at,
                  (
                    SELECT p2.thumb_path
                    FROM photo_tags pt2
                    INNER JOIN photos p2 ON p2.id = pt2.photo_id
                    WHERE pt2.tag_id = t.id
                      AND p2.thumb_path IS NOT NULL
                      AND p2.thumb_path != ''
                    ORDER BY p2.taken_at DESC NULLS LAST, p2.id DESC
                    LIMIT 1
                  ) AS cover_thumb_path
           FROM tags t
           INNER JOIN photo_tags pt ON pt.tag_id = t.id
           INNER JOIN photos p ON p.id = pt.photo_id
           WHERE t.name LIKE ?
           GROUP BY t.id
           HAVING COUNT(pt.photo_id) > 0
           ORDER BY photo_count DESC, latest_taken_at DESC NULLS LAST, t.name ASC"#,
    )
    .bind(&loc_prefix_like)
    .fetch_all(pool)
    .await?;

    let mut places = Vec::with_capacity(rows.len());
    let mut fallback: Option<PlaceSummary> = None;

    for r in rows {
        let tag_id: i64 = r.get("tag_id");
        let tag_name: String = r.get("tag_name");
        let stripped = tag_name
            .strip_prefix(auto_tag::LOCATION_TAG_PREFIX)
            .unwrap_or(&tag_name)
            .trim()
            .to_string();
        if stripped.is_empty() {
            continue;
        }
        let is_fallback = tag_name == auto_tag::FALLBACK_LOCATION_TAG;
        let summary = PlaceSummary {
            tag_id,
            tag_name,
            name: stripped,
            is_fallback,
            photo_count: r.get("photo_count"),
            cover_thumb_path: r.get("cover_thumb_path"),
            earliest_taken_at: r.get("earliest_taken_at"),
            latest_taken_at: r.get("latest_taken_at"),
        };
        if is_fallback {
            fallback = Some(summary);
        } else {
            places.push(summary);
        }
    }

    let gps_photo_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)
           FROM photos
           WHERE gps_latitude IS NOT NULL
             AND gps_longitude IS NOT NULL
             AND gps_latitude >= -90.0 AND gps_latitude <= 90.0
             AND gps_longitude >= -180.0 AND gps_longitude <= 180.0"#,
    )
    .fetch_one(pool)
    .await?;

    let resolved_photo_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(DISTINCT pt.photo_id)
           FROM photo_tags pt
           INNER JOIN tags t ON t.id = pt.tag_id
           WHERE t.name LIKE ?
             AND t.name != ?
             AND LENGTH(TRIM(SUBSTR(t.name, ?))) > 0"#,
    )
    .bind(&loc_prefix_like)
    .bind(auto_tag::FALLBACK_LOCATION_TAG)
    .bind((auto_tag::LOCATION_TAG_PREFIX.chars().count() + 1) as i64)
    .fetch_one(pool)
    .await?;

    Ok(PlacesOverview {
        places,
        fallback,
        gps_photo_count,
        resolved_photo_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_new_photo(path: &str, name: &str, hash: &str, taken_at: Option<i64>) -> crate::scanner::NewPhoto {
        crate::scanner::NewPhoto {
            file_path: path.into(),
            file_name: name.into(),
            file_size: 1024,
            content_hash: hash.into(),
            format: "jpg".into(),
            width: Some(800),
            height: Some(600),
            orientation: Some(1),
            taken_at,
            taken_at_source: Some("exif".into()),
            camera_make: None,
            camera_model: None,
            lens_model: None,
            iso: None,
            aperture: None,
            shutter_speed: None,
            focal_length: None,
            gps_latitude: None,
            gps_longitude: None,
            decode_status: "ok".into(),
            thumb_path: None,
            preview_path: None,
        }
    }

    #[test]
    fn migration_preserves_legacy_library_path_and_photos() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-mig-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("legacy.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // 1. 模拟旧版库（仅执行 0001_init.sql）
            let opts = SqliteConnectOptions::new()
                .filename(&db_path)
                .create_if_missing(true);
            let legacy_pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(opts)
                .await
                .unwrap();
            let init_sql = include_str!("../migrations/0001_init.sql");
            sqlx::raw_sql(init_sql).execute(&legacy_pool).await.unwrap();
            set_setting(&legacy_pool, "library_path", "D:\\旧照片").await.unwrap();
            set_setting(&legacy_pool, "video_skipped", "5").await.unwrap();
            insert_photos(
                &legacy_pool,
                &[make_new_photo("D:\\旧照片\\a.jpg", "a.jpg", "hash_a", Some(1700000000))],
            )
            .await
            .unwrap();
            legacy_pool.close().await;

            // 2. 通过新版 init 跑完整 sqlx migrate
            let pool = init(&db_path).await.unwrap();
            let folders = list_library_folders(&pool).await.unwrap();
            assert_eq!(folders.len(), 1);
            assert_eq!(folders[0].path, "D:\\旧照片");
            assert_eq!(folders[0].video_skipped, 5);

            let stats = get_stats(&pool).await.unwrap();
            assert_eq!(stats.photo_count, 1);
            assert_eq!(stats.video_skipped, 5);
            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn multi_folder_append_and_dedup() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-multi-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("multi.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();

            let n1 = insert_photos(
                &pool,
                &[
                    make_new_photo("/lib/a/1.jpg", "1.jpg", "h1", Some(1704067200)),
                    make_new_photo("/lib/a/2.jpg", "2.jpg", "h2", Some(1706745600)),
                ],
            )
            .await
            .unwrap();
            assert_eq!(n1, 2);
            upsert_library_folder(&pool, "/lib/a", 2).await.unwrap();

            // 追加第二个文件夹，包含 1 张重复哈希 + 1 张新照片
            let n2 = insert_photos(
                &pool,
                &[
                    make_new_photo("/lib/b/dup.jpg", "dup.jpg", "h1", Some(1704067200)),
                    make_new_photo("/lib/b/3.jpg", "3.jpg", "h3", Some(1709251200)),
                ],
            )
            .await
            .unwrap();
            assert_eq!(n2, 1);
            upsert_library_folder(&pool, "/lib/b", 3).await.unwrap();

            // 重复登记目录 a 不应新增重复目录行
            upsert_library_folder(&pool, "/lib/a", 4).await.unwrap();

            let folders = list_library_folders(&pool).await.unwrap();
            assert_eq!(folders.len(), 2);
            assert_eq!(folders[0].path, "/lib/a");
            assert_eq!(folders[0].video_skipped, 4);
            assert_eq!(folders[1].path, "/lib/b");
            assert_eq!(folders[1].video_skipped, 3);

            let stats = get_stats(&pool).await.unwrap();
            assert_eq!(stats.photo_count, 3);
            assert_eq!(stats.video_skipped, 7);

            let (hashes, paths) = list_existing_hashes_and_paths(&pool).await.unwrap();
            assert_eq!(hashes.len(), 3);
            assert_eq!(paths.len(), 3);
            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn recoverable_heic_query_and_update_preserves_favorites() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-heic-recover-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("heic.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();

            let mut heic_photo = make_new_photo("/lib/IMG_0449.HEIC", "IMG_0449.HEIC", "h_heic", Some(1795101746));
            heic_photo.format = "heic".into();
            heic_photo.width = None;
            heic_photo.height = None;
            heic_photo.orientation = None;
            heic_photo.taken_at_source = Some("mtime".into());
            heic_photo.decode_status = "unsupported".into();

            let mut bad_heic = make_new_photo("/lib/broken.heif", "broken.heif", "h_bad", Some(1795101746));
            bad_heic.format = "heif".into();
            bad_heic.decode_status = "unsupported".into();

            let ok_jpg = make_new_photo("/lib/ok.jpg", "ok.jpg", "h_jpg", Some(1700000000));

            insert_photos(&pool, &[heic_photo, bad_heic, ok_jpg]).await.unwrap();

            let jobs = list_recoverable_heic_jobs(&pool).await.unwrap();
            assert_eq!(jobs.len(), 2);

            // 模拟用户已收藏其中一张 HEIC，恢复后收藏关系应保留
            let heic_id = jobs[0].id;
            let bad_id = jobs[1].id;
            assert!(toggle_favorite(&pool, heic_id).await.unwrap());

            let recovered = crate::scanner::RecoveredPhoto {
                width: 5712,
                height: 4284,
                orientation: Some(1),
                taken_at: Some(1768126123),
                taken_at_source: Some("exif".into()),
                camera_make: Some("Apple".into()),
                camera_model: Some("iPhone 17 Pro Max".into()),
                lens_model: Some("iPhone 17 Pro Max back triple camera".into()),
                iso: Some(64),
                aperture: Some(1.78),
                shutter_speed: Some("1/120".into()),
                focal_length: Some(6.765),
                gps_latitude: Some(31.23),
                gps_longitude: Some(121.47),
                thumb_path: "/thumbs/h_heic_t2.jpg".into(),
                preview_path: "/thumbs/h_heic_p2.jpg".into(),
            };
            update_recovered_photo(&pool, heic_id, &recovered).await.unwrap();
            mark_photo_decode_failed(&pool, bad_id).await.unwrap();

            // 恢复完成后，不再出现在待恢复列表里
            let remaining = list_recoverable_heic_jobs(&pool).await.unwrap();
            assert!(remaining.is_empty());

            let detail = get_photo(&pool, heic_id).await.unwrap().unwrap();
            assert_eq!(detail.summary.decode_status, "ok");
            assert_eq!(detail.summary.width, Some(5712));
            assert_eq!(detail.summary.height, Some(4284));
            assert_eq!(detail.summary.taken_at, Some(1768126123));
            assert_eq!(detail.summary.thumb_path.as_deref(), Some("/thumbs/h_heic_t2.jpg"));
            assert_eq!(detail.preview_path.as_deref(), Some("/thumbs/h_heic_p2.jpg"));
            assert_eq!(detail.camera_model.as_deref(), Some("iPhone 17 Pro Max"));
            assert!(detail.summary.is_favorite, "恢复 HEIC 后不应丢失收藏状态");

            let bad_detail = get_photo(&pool, bad_id).await.unwrap().unwrap();
            assert_eq!(bad_detail.summary.decode_status, "failed");
            assert!(
                bad_detail
                    .summary
                    .decode_error
                    .as_deref()
                    .is_some_and(|s| s.starts_with("decode_failed:")),
                "确认失败的记录应写入明确的 decode_failed:<原因>"
            );

            // 验证：历史无原因的在线 failed HEIC 应进入待恢复列表；离线 failed 和已写明 decode_error 的不应进入
            let mut legacy_online_failed = make_new_photo(
                "/lib/relocated.heic",
                "relocated.heic",
                "h_legacy_online",
                Some(1795101746),
            );
            legacy_online_failed.format = "heic".into();
            legacy_online_failed.decode_status = "failed".into();
            legacy_online_failed.thumb_path = None;

            let mut legacy_offline_failed = make_new_photo(
                "/lib/missing.heic",
                "missing.heic",
                "h_legacy_offline",
                Some(1795101746),
            );
            legacy_offline_failed.format = "heic".into();
            legacy_offline_failed.decode_status = "failed".into();
            legacy_offline_failed.thumb_path = None;

            insert_photos(&pool, &[legacy_online_failed, legacy_offline_failed])
                .await
                .unwrap();
            sqlx::query("UPDATE photos SET file_status = 'offline' WHERE content_hash = 'h_legacy_offline'")
                .execute(&pool)
                .await
                .unwrap();

            let jobs_after = list_recoverable_heic_jobs(&pool).await.unwrap();
            assert_eq!(jobs_after.len(), 1, "只应选中在线且未记录明确 decode_error 的历史 failed HEIC");
            assert_eq!(jobs_after[0].content_hash, "h_legacy_online");

            // 若恢复时发现源文件缺失，仅标 offline 并保留 decode_status，不写入 decode_error
            let online_id = jobs_after[0].id;
            mark_photo_offline_preserving_decode_status(&pool, online_id)
                .await
                .unwrap();
            let jobs_after_offline = list_recoverable_heic_jobs(&pool).await.unwrap();
            assert!(jobs_after_offline.is_empty());

            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn batch_favorites_location_update_and_delete() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-ops-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("ops.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();
            insert_photos(
                &pool,
                &[
                    make_new_photo("/lib/a.jpg", "a.jpg", "h1", Some(1700000001)),
                    make_new_photo("/lib/b.jpg", "b.jpg", "h2", Some(1700000002)),
                    make_new_photo("/lib/c.jpg", "c.jpg", "h3", Some(1700000003)),
                ],
            )
            .await
            .unwrap();

            let all = list_photos(&pool, 0, 100).await.unwrap();
            assert_eq!(all.len(), 3);
            let ids: Vec<i64> = all.iter().map(|p| p.id).collect();

            // 批量收藏（包含重复 ID 与不存在 ID，不应报错）
            let fav_ids = set_favorites(&pool, &[ids[0], ids[1], ids[0], 99999], true)
                .await
                .unwrap();
            assert_eq!(fav_ids, vec![ids[0], ids[1]]);

            let p0 = get_photo(&pool, ids[0]).await.unwrap().unwrap();
            let p1 = get_photo(&pool, ids[1]).await.unwrap().unwrap();
            let p2 = get_photo(&pool, ids[2]).await.unwrap().unwrap();
            assert!(p0.summary.is_favorite);
            assert!(p1.summary.is_favorite);
            assert!(!p2.summary.is_favorite);

            // 批量取消收藏
            let unfav_ids = set_favorites(&pool, &[ids[0]], false).await.unwrap();
            assert_eq!(unfav_ids, vec![ids[0]]);
            assert!(!get_photo(&pool, ids[0]).await.unwrap().unwrap().summary.is_favorite);

            // 移动后更新路径与文件名
            update_photo_location(&pool, ids[1], "/moved/b (1).jpg", "b (1).jpg")
                .await
                .unwrap();
            let moved = get_photo(&pool, ids[1]).await.unwrap().unwrap();
            assert_eq!(moved.summary.file_path, "/moved/b (1).jpg");
            assert_eq!(moved.summary.file_name, "b (1).jpg");

            // 批量查询记录与删除（同时清理收藏关联）
            let recs = get_photo_file_records(&pool, &[ids[1], ids[2], ids[1]]).await.unwrap();
            assert_eq!(recs.len(), 2);

            let deleted = delete_photos_by_ids(&pool, &[ids[1], ids[2]]).await.unwrap();
            assert_eq!(deleted, 2);

            let stats = get_stats(&pool).await.unwrap();
            assert_eq!(stats.photo_count, 1);
            let fav_remain: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM favorites")
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(fav_remain, 0);

            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tags_crud_and_auto_tag_idempotency() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-tags-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("tags.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();

            let mut p1 = make_new_photo("/lib/shot.png", "shot.png", "h_shot", Some(1704067200));
            p1.format = "png".into();
            p1.width = Some(1080);
            p1.height = Some(2340);

            let mut p2 = make_new_photo("/lib/cam.jpg", "cam.jpg", "h_cam", Some(1715000000));
            p2.width = Some(4000);
            p2.height = Some(3000);
            p2.camera_make = Some("Sony".into());
            p2.focal_length = Some(24.0);
            p2.gps_latitude = Some(39.9);
            p2.gps_longitude = Some(116.4);

            insert_photos(&pool, &[p1, p2]).await.unwrap();
            let photos = list_photos(&pool, 0, 100).await.unwrap();
            assert_eq!(photos.len(), 2);
            let ids: Vec<i64> = photos.iter().map(|p| p.id).collect();

            // 手动批量打标签（含重复）
            let trip = add_tag_to_photos(&pool, &[ids[0], ids[1], ids[0]], "旅行")
                .await
                .unwrap();
            assert_eq!(trip.name, "旅行");
            assert_eq!(trip.kind, "custom");
            assert_eq!(trip.photo_count, 2);

            let filtered = photos_by_tag(&pool, trip.id, 0, 10).await.unwrap();
            assert_eq!(filtered.len(), 2);

            let mock = CountingMockGeocoder::with_place(geocode::GeocodedPlace {
                country: Some("中国".into()),
                country_code: Some("cn".into()),
                state: Some("北京市".into()),
                city: Some("北京市".into()),
                district: Some("东城区".into()),
                display_name: Some("东城区, 北京市, 中国".into()),
                raw_json: None,
            });

            // 自动分类（首次）：应调用一次地理编码并写入缓存
            let r1 = auto_tag_library_with_geocoder(&pool, false, Some(&mock))
                .await
                .unwrap();
            assert_eq!(r1.scanned, 2);
            assert_eq!(r1.tagged, 2);
            assert!(r1.tags_created >= 6);
            assert_eq!(mock.call_count(), 1);

            // 自动分类幂等（第二次不再新增，且命中缓存不重复请求）
            let r2 = auto_tag_library_with_geocoder(&pool, false, Some(&mock))
                .await
                .unwrap();
            assert_eq!(r2.scanned, 2);
            assert_eq!(r2.tagged, 0);
            assert_eq!(r2.tags_created, 0);
            assert_eq!(mock.call_count(), 1);

            // force=true 保留手打标签，重算自动标签，同样命中缓存不重复请求
            let r3 = auto_tag_library_with_geocoder(&pool, true, Some(&mock))
                .await
                .unwrap();
            assert_eq!(r3.scanned, 2);
            assert_eq!(r3.tagged, 2);
            assert_eq!(mock.call_count(), 1);

            let all_tags = list_tags_with_counts(&pool).await.unwrap();
            assert!(all_tags.iter().any(|t| t.name == "旅行" && t.photo_count == 2));
            assert!(all_tags.iter().any(|t| t.name == "截图" && t.kind == "system"));
            assert!(all_tags.iter().any(|t| t.name == "相机:Sony"));
            assert!(all_tags.iter().any(|t| t.name == "地点:北京市·东城区"));
            assert!(!all_tags.iter().any(|t| t.name == "地点:有坐标"));
            assert!(all_tags.iter().any(|t| t.name == "广角"));

            // 重命名、移除单张、删除标签
            rename_tag(&pool, trip.id, "2024旅行").await.unwrap();
            remove_tag_from_photos(&pool, &[ids[0]], trip.id).await.unwrap();
            let remain = photos_by_tag(&pool, trip.id, 0, 10).await.unwrap();
            assert_eq!(remain.len(), 1);

            let p_tags = tags_for_photo(&pool, ids[1]).await.unwrap();
            assert!(p_tags.iter().any(|t| t.name == "2024旅行"));

            delete_tag(&pool, trip.id).await.unwrap();
            let after_del = list_tags_with_counts(&pool).await.unwrap();
            assert!(!after_del.iter().any(|t| t.id == trip.id));

            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    struct CountingMockGeocoder {
        calls: std::sync::atomic::AtomicUsize,
        mode: MockGeocodeMode,
    }

    enum MockGeocodeMode {
        Fixed(geocode::GeocodedPlace),
        Empty,
        FailNetwork,
        FailRateLimit,
    }

    impl CountingMockGeocoder {
        fn with_place(place: geocode::GeocodedPlace) -> Self {
            Self {
                calls: std::sync::atomic::AtomicUsize::new(0),
                mode: MockGeocodeMode::Fixed(place),
            }
        }

        fn failing_network() -> Self {
            Self {
                calls: std::sync::atomic::AtomicUsize::new(0),
                mode: MockGeocodeMode::FailNetwork,
            }
        }

        fn failing_rate_limit() -> Self {
            Self {
                calls: std::sync::atomic::AtomicUsize::new(0),
                mode: MockGeocodeMode::FailRateLimit,
            }
        }

        fn empty() -> Self {
            Self {
                calls: std::sync::atomic::AtomicUsize::new(0),
                mode: MockGeocodeMode::Empty,
            }
        }

        fn call_count(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl ReverseGeocoder for CountingMockGeocoder {
        fn provider_id(&self) -> &str {
            "mock"
        }

        fn reverse(
            &self,
            _lat: f64,
            _lon: f64,
        ) -> geocode::BoxFuture<'_, Result<Option<geocode::GeocodedPlace>, geocode::GeocodeError>> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let res = match &self.mode {
                MockGeocodeMode::Fixed(p) => Ok(Some(p.clone())),
                MockGeocodeMode::Empty => Ok(None),
                MockGeocodeMode::FailNetwork => {
                    Err(geocode::GeocodeError::Network("simulated timeout".into()))
                }
                MockGeocodeMode::FailRateLimit => Err(geocode::GeocodeError::RateLimited),
            };
            Box::pin(async move { res })
        }
    }

    #[test]
    fn geocode_cache_persists_across_restart_and_force_without_repeat_requests() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-geo-cache-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("geo_cache.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();
            let mut p1 = make_new_photo("/lib/sz1.jpg", "sz1.jpg", "h_sz1", Some(1715000000));
            p1.gps_latitude = Some(22.5431);
            p1.gps_longitude = Some(114.0579);
            insert_photos(&pool, &[p1]).await.unwrap();

            let mock1 = CountingMockGeocoder::with_place(geocode::GeocodedPlace {
                country: Some("中国".into()),
                country_code: Some("cn".into()),
                state: Some("广东省".into()),
                city: Some("深圳市".into()),
                district: Some("福田区".into()),
                display_name: Some("福田区, 深圳市, 广东省, 中国".into()),
                raw_json: Some("{\"ok\":true}".into()),
            });

            auto_tag_library_with_geocoder(&pool, false, Some(&mock1))
                .await
                .unwrap();
            assert_eq!(mock1.call_count(), 1);
            pool.close().await;

            // 模拟应用重启：重新打开 SQLite，即使强制重算也不应再次请求网络
            let reopened = init(&db_path).await.unwrap();
            let mock2 = CountingMockGeocoder::failing_network();
            auto_tag_library_with_geocoder(&reopened, true, Some(&mock2))
                .await
                .unwrap();
            assert_eq!(mock2.call_count(), 0, "命中永久缓存后重启重算不得再次请求网络");

            let tags = list_tags_with_counts(&reopened).await.unwrap();
            assert!(tags.iter().any(|t| t.name == "地点:深圳市·福田区"));
            assert!(!tags.iter().any(|t| t.name == "地点:有坐标"));
            reopened.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn geocode_failure_degrades_and_force_replaces_fallback_without_coexistence() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-geo-fail-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("geo_fail.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();
            let mut p1 = make_new_photo("/lib/sh.jpg", "sh.jpg", "h_sh", Some(1715000000));
            p1.gps_latitude = Some(31.2304);
            p1.gps_longitude = Some(121.4737);

            let mut p2 = make_new_photo("/lib/ocean.jpg", "ocean.jpg", "h_oc", Some(1715000001));
            p2.gps_latitude = Some(0.0);
            p2.gps_longitude = Some(0.0);
            insert_photos(&pool, &[p1, p2]).await.unwrap();

            // 1. 网络失败/限流：不报错、降级为「地点:有坐标」，且不写失败缓存
            let rate_limited = CountingMockGeocoder::failing_rate_limit();
            let r_fail = auto_tag_library_with_geocoder(&pool, false, Some(&rate_limited))
                .await
                .unwrap();
            assert_eq!(r_fail.scanned, 2);
            // 触发限流熔断后只请求了 1 次，第二个桶直接降级不阻塞
            assert_eq!(rate_limited.call_count(), 1);
            let tags_after_fail = list_tags_with_counts(&pool).await.unwrap();
            assert!(tags_after_fail
                .iter()
                .any(|t| t.name == "地点:有坐标" && t.photo_count == 2));
            let cache_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM geocode_cache")
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(cache_rows, 0, "网络/限流失败不得污染 geocode_cache");

            // 2. 查无结果（Empty）同样降级为「地点:有坐标」，但会写入空缓存避免重复请求
            let empty_geo = CountingMockGeocoder::empty();
            let _ = auto_tag_library_with_geocoder(&pool, false, Some(&empty_geo))
                .await
                .unwrap();
            assert_eq!(empty_geo.call_count(), 2);
            let _ = auto_tag_library_with_geocoder(&pool, false, Some(&empty_geo))
                .await
                .unwrap();
            assert_eq!(empty_geo.call_count(), 2, "已缓存的空结果不应重复查询");

            // 清空缓存后模拟网络恢复，force=true 必须完全替换旧的「地点:有坐标」
            sqlx::query("DELETE FROM geocode_cache")
                .execute(&pool)
                .await
                .unwrap();
            let recovered = CountingMockGeocoder::with_place(geocode::GeocodedPlace {
                country: Some("中国".into()),
                country_code: Some("cn".into()),
                state: Some("上海市".into()),
                city: Some("上海市".into()),
                district: Some("黄浦区".into()),
                display_name: Some("黄浦区, 上海市, 中国".into()),
                raw_json: None,
            });

            // 3. force=false 时也应平滑把旧的「地点:有坐标」升级为真实地名且不共存
            auto_tag_library_with_geocoder(&pool, false, Some(&recovered))
                .await
                .unwrap();
            let tags_after_upgrade = list_tags_with_counts(&pool).await.unwrap();
            assert!(tags_after_upgrade
                .iter()
                .any(|t| t.name == "地点:上海市·黄浦区" && t.photo_count == 2));
            assert!(
                !tags_after_upgrade.iter().any(|t| t.name == "地点:有坐标"),
                "force=false 升级后旧的「地点:有坐标」也应被清理，不得共存"
            );

            // 4. 手动制造旧的「地点:有坐标」后执行 force=true，验证完全替换且命中缓存不再请求网络
            let calls_before_force = recovered.call_count();
            add_tag_to_photos(&pool, &[1, 2], "地点:有坐标").await.ok();
            sqlx::query("UPDATE tags SET kind = 'auto' WHERE name = '地点:有坐标'")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "UPDATE photo_tags SET source = 'auto' WHERE tag_id = (SELECT id FROM tags WHERE name = '地点:有坐标')",
            )
            .execute(&pool)
            .await
            .unwrap();

            auto_tag_library_with_geocoder(&pool, true, Some(&recovered))
                .await
                .unwrap();
            assert_eq!(
                recovered.call_count(),
                calls_before_force,
                "force=true 重算时应全部命中 geocode_cache"
            );
            let tags_after_force = list_tags_with_counts(&pool).await.unwrap();
            assert!(tags_after_force
                .iter()
                .any(|t| t.name == "地点:上海市·黄浦区" && t.photo_count == 2));
            assert!(
                !tags_after_force.iter().any(|t| t.name == "地点:有坐标"),
                "force=true 后旧的「地点:有坐标」必须被替换，不得与真实地名共存"
            );

            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn geocode_clusters_nearby_photos_into_single_request_and_reads_config() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-geo-cluster-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("geo_cluster.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();

            // 验证配置可从 user_settings 读取（不硬编码 URL）
            set_setting(&pool, geocode::SETTING_GEOCODE_ENDPOINT, "https://geo.example.internal/reverse")
                .await
                .unwrap();
            set_setting(&pool, geocode::SETTING_GEOCODE_LANGUAGE, "en-US")
                .await
                .unwrap();
            set_setting(&pool, geocode::SETTING_GEOCODE_MIN_INTERVAL_MS, "1500")
                .await
                .unwrap();
            let cfg = geocode::load_config_from_db(&pool).await.unwrap();
            assert_eq!(cfg.endpoint, "https://geo.example.internal/reverse");
            assert_eq!(cfg.language, "en-US");
            assert_eq!(cfg.min_interval_ms, 1500);

            // 三张在深圳南山同一 0.01° 桶内的照片 + 一张不同桶的照片
            let mut a = make_new_photo("/lib/a.jpg", "a.jpg", "ha", Some(1715000001));
            a.gps_latitude = Some(22.5311);
            a.gps_longitude = Some(113.9312);

            let mut b = make_new_photo("/lib/b.jpg", "b.jpg", "hb", Some(1715000002));
            b.gps_latitude = Some(22.5348);
            b.gps_longitude = Some(113.9349);

            let mut c = make_new_photo("/lib/c.jpg", "c.jpg", "hc", Some(1715000003));
            c.gps_latitude = Some(22.5302);
            c.gps_longitude = Some(113.9301);

            let mut d = make_new_photo("/lib/d.jpg", "d.jpg", "hd", Some(1715000004));
            d.gps_latitude = Some(39.9042);
            d.gps_longitude = Some(116.4074);

            insert_photos(&pool, &[a, b, c, d]).await.unwrap();

            let mock = CountingMockGeocoder::with_place(geocode::GeocodedPlace {
                country: Some("中国".into()),
                country_code: Some("cn".into()),
                state: Some("广东省".into()),
                city: Some("深圳市".into()),
                district: Some("南山区".into()),
                display_name: None,
                raw_json: None,
            });
            auto_tag_library_with_geocoder(&pool, false, Some(&mock))
                .await
                .unwrap();
            // 4 张照片聚类为 2 个桶（22.53,113.93 与 39.90,116.41），仅发 2 次请求
            assert_eq!(mock.call_count(), 2);

            let tags = list_tags_with_counts(&pool).await.unwrap();
            assert!(tags
                .iter()
                .any(|t| t.name == "地点:深圳市·南山区" && t.photo_count == 4));
            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn existing_stale_hk_cache_and_tags_self_heal_without_wiping_db() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-hk-heal-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("hk_heal.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // 1. 构造模拟用户老库：包含 2 条旧格式错误缓存、1 条正常廊坊缓存、1 条空负缓存，以及已生成的错自动标签
            let pool = init(&db_path).await.unwrap();

            let mut kowloon_1 = make_new_photo("/lib/hk_kl1.jpg", "hk_kl1.jpg", "h_kl1", Some(1716000001));
            kowloon_1.gps_latitude = Some(22.2932);
            kowloon_1.gps_longitude = Some(114.1721);

            let mut kowloon_2 = make_new_photo("/lib/hk_kl2.jpg", "hk_kl2.jpg", "h_kl2", Some(1716000002));
            kowloon_2.gps_latitude = Some(22.2911);
            kowloon_2.gps_longitude = Some(114.1691);

            let mut nt_1 = make_new_photo("/lib/hk_nt1.jpg", "hk_nt1.jpg", "h_nt1", Some(1716000003));
            nt_1.gps_latitude = Some(22.4012);
            nt_1.gps_longitude = Some(114.2015);

            let mut langfang = make_new_photo("/lib/lf.jpg", "lf.jpg", "h_lf", Some(1716000004));
            langfang.gps_latitude = Some(39.5201);
            langfang.gps_longitude = Some(116.7011);

            insert_photos(&pool, &[kowloon_1, kowloon_2, nt_1, langfang])
                .await
                .unwrap();

            let now = chrono::Utc::now().timestamp();
            // 写入旧版错 label 缓存（完全复刻用户真实库 geocode_cache 字段值）
            sqlx::query(
                r#"INSERT INTO geocode_cache
                     (coord_key, lat, lon, provider, country, country_code, state, city, district, display_name, label, raw_json, created_at)
                   VALUES
                     ('22.29,114.17', 22.29, 114.17, 'nominatim', '中国', 'cn', '九龍', '香港', NULL, '九龍, 香港, 中国', '九龍·香港', NULL, ?),
                     ('22.40,114.20', 22.40, 114.20, 'nominatim', '中国', 'cn', '新界', '香港', NULL, '新界, 香港, 中国', '新界·香港', NULL, ?),
                     ('39.52,116.70', 39.52, 116.70, 'nominatim', '中国', 'cn', '河北省', '廊坊市', NULL, '廊坊市, 河北省, 中国', '河北省·廊坊市', NULL, ?),
                     ('0.00,0.00', 0.00, 0.00, 'nominatim', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, ?)"#,
            )
            .bind(now)
            .bind(now)
            .bind(now)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();

            // 写入旧版自动分类已产出的错标签 + 一条用户手打标签（用于验证不误删手动标签）
            for (name, kind, photo_ids, source) in [
                ("地点:九龍·香港", "auto", vec![1i64, 2i64], "auto"),
                ("地点:新界·香港", "auto", vec![3i64], "auto"),
                ("地点:河北省·廊坊市", "auto", vec![4i64], "auto"),
                ("香港旅行", "custom", vec![1i64], "manual"),
            ] {
                let res = sqlx::query(
                    "INSERT INTO tags (name, kind, color, created_at) VALUES (?, ?, NULL, ?)",
                )
                .bind(name)
                .bind(kind)
                .bind(now)
                .execute(&pool)
                .await
                .unwrap();
                let tid = res.last_insert_rowid();
                for pid in photo_ids {
                    sqlx::query(
                        "INSERT INTO photo_tags (photo_id, tag_id, source, confidence, created_at) VALUES (?, ?, ?, NULL, ?)",
                    )
                    .bind(pid)
                    .bind(tid)
                    .bind(source)
                    .bind(now)
                    .execute(&pool)
                    .await
                    .unwrap();
                }
            }
            pool.close().await;

            // 2. 不删库直接重启 init(&db_path)：验证缓存与自动标签自动自愈
            let pool = init(&db_path).await.unwrap();

            let kl_label: Option<String> = sqlx::query_scalar(
                "SELECT label FROM geocode_cache WHERE coord_key = '22.29,114.17'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            let nt_label: Option<String> = sqlx::query_scalar(
                "SELECT label FROM geocode_cache WHERE coord_key = '22.40,114.20'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            let lf_label: Option<String> = sqlx::query_scalar(
                "SELECT label FROM geocode_cache WHERE coord_key = '39.52,116.70'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(kl_label.as_deref(), Some("香港·九龍"));
            assert_eq!(nt_label.as_deref(), Some("香港·新界"));
            assert_eq!(lf_label.as_deref(), Some("河北省·廊坊市"));
            // 空负缓存仍命中且保持 None（不触发重复请求）
            assert_eq!(
                geocode::get_cached_label(&pool, "0.00,0.00").await.unwrap(),
                Some(None)
            );

            let tags_after_init = list_tags_with_counts(&pool).await.unwrap();
            assert!(tags_after_init
                .iter()
                .any(|t| t.name == "地点:香港·九龍" && t.photo_count == 2));
            assert!(tags_after_init
                .iter()
                .any(|t| t.name == "地点:香港·新界" && t.photo_count == 1));
            assert!(tags_after_init
                .iter()
                .any(|t| t.name == "地点:河北省·廊坊市" && t.photo_count == 1));
            assert!(tags_after_init
                .iter()
                .any(|t| t.name == "香港旅行" && t.kind == "custom" && t.photo_count == 1));
            assert!(!tags_after_init.iter().any(|t| t.name == "地点:九龍·香港"));
            assert!(!tags_after_init.iter().any(|t| t.name == "地点:新界·香港"));

            // 3. 再次执行自动分类（force=false）验证 0 网络请求且幂等
            let offline_mock = CountingMockGeocoder::failing_network();
            auto_tag_library_with_geocoder(&pool, false, Some(&offline_mock))
                .await
                .unwrap();
            assert_eq!(offline_mock.call_count(), 0);

            // 4. 绕过 init：手动回灌一条错缓存 + 错自动标签，验证 get_cached_label 读取重算 + auto_tag(force=false) 替换旧标签
            sqlx::query("UPDATE geocode_cache SET label = '新界·香港' WHERE coord_key = '22.40,114.20'")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("UPDATE tags SET name = '地点:新界·香港' WHERE name = '地点:香港·新界'")
                .execute(&pool)
                .await
                .unwrap();

            // 仅调用 get_cached_label 即可按结构化字段重算并回写
            assert_eq!(
                geocode::get_cached_label(&pool, "22.40,114.20").await.unwrap(),
                Some(Some("香港·新界".to_string()))
            );
            let refreshed: Option<String> = sqlx::query_scalar(
                "SELECT label FROM geocode_cache WHERE coord_key = '22.40,114.20'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(refreshed.as_deref(), Some("香港·新界"));

            // 再次 force=false 自动分类：旧的「地点:新界·香港」被干净替换，不共存，且 0 网络请求
            auto_tag_library_with_geocoder(&pool, false, Some(&offline_mock))
                .await
                .unwrap();
            assert_eq!(offline_mock.call_count(), 0);
            let tags_final = list_tags_with_counts(&pool).await.unwrap();
            assert!(tags_final
                .iter()
                .any(|t| t.name == "地点:香港·新界" && t.photo_count == 1));
            assert!(!tags_final.iter().any(|t| t.name == "地点:新界·香港"));

            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn list_places_aggregates_counts_covers_and_separates_fallback() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-db-places-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("places.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();

            // 1. 空库：地点为空、无需首次自动分类
            let empty = list_places(&pool).await.unwrap();
            assert!(empty.places.is_empty());
            assert!(empty.fallback.is_none());
            assert_eq!(empty.gps_photo_count, 0);
            assert_eq!(empty.resolved_photo_count, 0);
            assert!(!needs_initial_auto_tag(&pool).await.unwrap());

            // 2. 插入 5 张照片：3 张深圳（其中最新一张无缩略图，验证封面回退到有缩略图的最新张）、1 张无 GPS、1 张离线降级坐标
            let mut sz_old = make_new_photo("/lib/sz1.jpg", "sz1.jpg", "h_sz1", Some(1700000100));
            sz_old.gps_latitude = Some(22.531);
            sz_old.gps_longitude = Some(113.931);
            sz_old.thumb_path = Some("/thumbs/sz1.jpg".into());

            let mut sz_mid = make_new_photo("/lib/sz2.jpg", "sz2.jpg", "h_sz2", Some(1700000200));
            sz_mid.gps_latitude = Some(22.532);
            sz_mid.gps_longitude = Some(113.932);
            sz_mid.thumb_path = Some("/thumbs/sz2.jpg".into());

            let mut sz_latest_no_thumb =
                make_new_photo("/lib/sz3.jpg", "sz3.jpg", "h_sz3", Some(1700000300));
            sz_latest_no_thumb.gps_latitude = Some(22.533);
            sz_latest_no_thumb.gps_longitude = Some(113.933);
            sz_latest_no_thumb.thumb_path = None;

            let mut no_gps = make_new_photo("/lib/nogps.jpg", "nogps.jpg", "h_ng", Some(1700000400));
            no_gps.thumb_path = Some("/thumbs/ng.jpg".into());

            insert_photos(&pool, &[sz_old, sz_mid, sz_latest_no_thumb, no_gps])
                .await
                .unwrap();

            // 分类前：有 3 张 GPS 照片，尚未分类
            let before_tag = list_places(&pool).await.unwrap();
            assert!(before_tag.places.is_empty());
            assert!(before_tag.fallback.is_none());
            assert_eq!(before_tag.gps_photo_count, 3);
            assert_eq!(before_tag.resolved_photo_count, 0);
            assert!(needs_initial_auto_tag(&pool).await.unwrap());

            // 跑一次自动分类解析深圳
            let mock_sz = CountingMockGeocoder::with_place(geocode::GeocodedPlace {
                country: Some("中国".into()),
                country_code: Some("cn".into()),
                state: Some("广东省".into()),
                city: Some("深圳市".into()),
                district: Some("南山区".into()),
                display_name: Some("南山区, 深圳市, 广东省, 中国".into()),
                raw_json: None,
            });
            auto_tag_library_with_geocoder(&pool, false, Some(&mock_sz))
                .await
                .unwrap();
            assert!(!needs_initial_auto_tag(&pool).await.unwrap());

            // 再追加 1 张新坐标照片并在断网情况下自动分类 → 产生降级「地点:有坐标」，已有深圳命中缓存不受影响
            let mut offline_gps =
                make_new_photo("/lib/off.jpg", "off.jpg", "h_off", Some(1700000500));
            offline_gps.gps_latitude = Some(39.9042);
            offline_gps.gps_longitude = Some(116.4074);
            offline_gps.thumb_path = Some("/thumbs/off.jpg".into());
            insert_photos(&pool, &[offline_gps]).await.unwrap();

            let offline_mock = CountingMockGeocoder::failing_network();
            auto_tag_library_with_geocoder(&pool, false, Some(&offline_mock))
                .await
                .unwrap();

            let overview = list_places(&pool).await.unwrap();
            assert_eq!(overview.gps_photo_count, 4);
            assert_eq!(overview.resolved_photo_count, 3);
            assert_eq!(overview.places.len(), 1);

            let sz = &overview.places[0];
            assert_eq!(sz.name, "深圳市·南山区");
            assert_eq!(sz.tag_name, "地点:深圳市·南山区");
            assert!(!sz.is_fallback);
            assert_eq!(sz.photo_count, 3);
            assert_eq!(sz.cover_thumb_path.as_deref(), Some("/thumbs/sz2.jpg"));
            assert_eq!(sz.earliest_taken_at, Some(1700000100));
            assert_eq!(sz.latest_taken_at, Some(1700000300));

            // 核对 photos_by_tag 返回张数与 PlaceSummary.photo_count 完全一致
            let sz_photos = photos_by_tag(&pool, sz.tag_id, 0, 100).await.unwrap();
            assert_eq!(sz_photos.len() as i64, sz.photo_count);

            // 降级分组单独存在，不混入 places 主列表
            let fb = overview.fallback.as_ref().expect("应存在降级分组");
            assert!(fb.is_fallback);
            assert_eq!(fb.tag_name, "地点:有坐标");
            assert_eq!(fb.photo_count, 1);
            assert_eq!(fb.cover_thumb_path.as_deref(), Some("/thumbs/off.jpg"));
            let fb_photos = photos_by_tag(&pool, fb.tag_id, 0, 100).await.unwrap();
            assert_eq!(fb_photos.len(), 1);

            // 删除离线照片后，降级分组应自动消失（不展示 0 张空地点）
            delete_photos_by_ids(&pool, &[fb_photos[0].id]).await.unwrap();
            let after_del = list_places(&pool).await.unwrap();
            assert!(after_del.fallback.is_none());
            assert_eq!(after_del.gps_photo_count, 3);
            assert_eq!(after_del.resolved_photo_count, 3);
            assert_eq!(after_del.places.len(), 1);

            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 真实 Nominatim 端到端冒烟测试：打印 请求 URL → 返回 → 写入缓存 → 生成的标签名
    /// 显式执行：cargo test -- --ignored real_nominatim_end_to_end_smoke --nocapture
    #[test]
    #[ignore]
    fn real_nominatim_end_to_end_smoke() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-real-nominatim-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("real_geo.db");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();
            let lat = 22.5431;
            let lon = 114.0579;
            let mut photo = make_new_photo("/lib/sz_real.jpg", "sz_real.jpg", "h_real_sz", Some(1715000000));
            photo.gps_latitude = Some(lat);
            photo.gps_longitude = Some(lon);
            insert_photos(&pool, &[photo]).await.unwrap();

            let cfg = geocode::load_config_from_db(&pool).await.unwrap();
            let nominatim = geocode::NominatimGeocoder::new(cfg.clone()).unwrap();
            let req_url = nominatim.build_request_url(lat, lon).unwrap();
            eprintln!("[E2E] 请求 URL: {req_url}");

            let report = auto_tag_library_with_geocoder(&pool, false, Some(&nominatim))
                .await
                .unwrap();
            eprintln!("[E2E] auto_tag_library(force=false) report: {:?}", report);

            let row = sqlx::query(
                "SELECT coord_key, provider, country, state, city, district, label, raw_json FROM geocode_cache LIMIT 1",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            let coord_key: String = row.get("coord_key");
            let provider: String = row.get("provider");
            let label: Option<String> = row.get("label");
            let raw_json: Option<String> = row.get("raw_json");
            eprintln!("[E2E] 原始返回 JSON: {}", raw_json.as_deref().unwrap_or("<none>"));
            eprintln!(
                "[E2E] 写入缓存 geocode_cache: coord_key={}, provider={}, state={:?}, city={:?}, district={:?}, label={:?}",
                coord_key,
                provider,
                row.get::<Option<String>, _>("state"),
                row.get::<Option<String>, _>("city"),
                row.get::<Option<String>, _>("district"),
                label
            );

            let tags = list_tags_with_counts(&pool).await.unwrap();
            let loc_tags: Vec<String> = tags
                .iter()
                .filter(|t| t.name.starts_with("地点:"))
                .map(|t| t.name.clone())
                .collect();
            eprintln!("[E2E] 生成的地点标签: {:?}", loc_tags);
            assert_eq!(loc_tags, vec!["地点:深圳市·福田区"]);

            // 第二次 force=true 使用断网 mock 验证完全离线命中缓存
            let offline_mock = CountingMockGeocoder::failing_network();
            auto_tag_library_with_geocoder(&pool, true, Some(&offline_mock))
                .await
                .unwrap();
            assert_eq!(offline_mock.call_count(), 0);
            eprintln!("[E2E] 二次 force=true 离线验证通过（网络请求次数 = 0）");

            pool.close().await;
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 开发辅助：把 D:\Photos 扫描并写入真实应用库（%APPDATA%\com.timereel.app\time-reel.db）
    /// 显式执行：cargo test -- --ignored seed_dev_library --nocapture
    #[test]
    #[ignore]
    fn seed_dev_library() {
        let appdata = std::env::var("APPDATA").expect("APPDATA");
        let app_dir = std::path::Path::new(&appdata).join("com.timereel.app");
        std::fs::create_dir_all(&app_dir).unwrap();
        let db_path = app_dir.join("time-reel.db");
        let thumbs = app_dir.join("thumbs");
        let root = std::path::Path::new("D:\\Photos");

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();
            let existing: std::collections::HashSet<String> =
                sqlx::query_scalar::<_, String>("SELECT content_hash FROM photos")
                    .fetch_all(&pool)
                    .await
                    .unwrap()
                    .into_iter()
                    .collect();
            let outcome =
                crate::scanner::scan_dir(root, &thumbs, &existing, |_| {}).unwrap();
            insert_photos(&pool, &outcome.photos).await.unwrap();
            upsert_library_folder(&pool, &root.to_string_lossy(), outcome.video_skipped as i64)
                .await
                .unwrap();
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM photos")
                .fetch_one(&pool)
                .await
                .unwrap();
            eprintln!(
                "seed 完成: 新增 {} 张（失败 {}），库内合计 {} 张，db={}",
                outcome.result.imported,
                outcome.result.failed + outcome.failed_files.len() as usize * 0,
                n,
                db_path.display()
            );
            assert!(n >= 70, "库内照片数异常: {n}");
        });
    }

    /// 针对真实用户库副本验证完整 HEIC 恢复流水线（由环境变量 TIME_REEL_VERIFY_DB 和 TIME_REEL_VERIFY_THUMBS_DIR 指定副本路径，绝不触碰线上库）
    #[test]
    #[ignore]
    fn verify_real_db_heic_recovery_snapshot() {
        let db_path = std::path::PathBuf::from(
            std::env::var("TIME_REEL_VERIFY_DB").expect("TIME_REEL_VERIFY_DB not set"),
        );
        let thumbs_dir = std::path::PathBuf::from(
            std::env::var("TIME_REEL_VERIFY_THUMBS_DIR")
                .expect("TIME_REEL_VERIFY_THUMBS_DIR not set"),
        );
        std::fs::create_dir_all(&thumbs_dir).unwrap();

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let pool = init(&db_path).await.unwrap();

            let before: Vec<(String, String, i64, i64)> = sqlx::query_as(
                r#"SELECT decode_status, file_status, COUNT(*),
                          SUM(CASE WHEN thumb_path IS NULL OR TRIM(thumb_path) = '' THEN 1 ELSE 0 END)
                   FROM photos GROUP BY 1, 2 ORDER BY 1, 2"#,
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            eprintln!("=== BEFORE RECOVERY ===");
            for (ds, fs, cnt, no_thumb) in &before {
                eprintln!("  decode_status={ds:11} file_status={fs:8} count={cnt:4} no_thumb={no_thumb:4}");
            }

            let jobs = list_recoverable_heic_jobs(&pool).await.unwrap();
            eprintln!("recoverable HEIC jobs found: {}", jobs.len());
            assert!(!jobs.is_empty(), "应发现待恢复的在线历史 HEIC 记录");

            let mut recovered = 0usize;
            let mut missing = 0usize;
            let mut failed = 0usize;
            let mut sample_thumbs: Vec<(i64, String, String, u32, u32)> = Vec::new();

            for job in &jobs {
                let fp = std::path::Path::new(&job.file_path);
                match crate::scanner::recover_photo(fp, &thumbs_dir, &job.content_hash) {
                    Ok(rec) => {
                        update_recovered_photo(&pool, job.id, &rec).await.unwrap();
                        recovered += 1;
                        if sample_thumbs.len() < 10 {
                            let (tw, th) = image::image_dimensions(&rec.thumb_path).unwrap();
                            sample_thumbs.push((
                                job.id,
                                job.file_path.clone(),
                                rec.thumb_path.clone(),
                                tw,
                                th,
                            ));
                        }
                    }
                    Err(crate::scanner::DecodeError::MissingSource(_)) => {
                        mark_photo_offline_preserving_decode_status(&pool, job.id)
                            .await
                            .unwrap();
                        missing += 1;
                    }
                    Err(crate::scanner::DecodeError::Failed(e)) => {
                        let code = crate::heic::format_decode_error(&format!("{e:#}"));
                        mark_photo_decode_failed_with_reason(&pool, job.id, &code)
                            .await
                            .unwrap();
                        failed += 1;
                        eprintln!("  FAILED id={} path={} code={code}: {e:#}", job.id, job.file_path);
                    }
                    Err(crate::scanner::DecodeError::CodecUnavailable(r)) => {
                        panic!("CodecUnavailable unexpectedly on Windows host: {r}");
                    }
                }
            }

            let after: Vec<(String, String, i64, i64)> = sqlx::query_as(
                r#"SELECT decode_status, file_status, COUNT(*),
                          SUM(CASE WHEN thumb_path IS NULL OR TRIM(thumb_path) = '' THEN 1 ELSE 0 END)
                   FROM photos GROUP BY 1, 2 ORDER BY 1, 2"#,
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            eprintln!("=== AFTER RECOVERY (recovered={recovered}, missing={missing}, failed={failed}) ===");
            for (ds, fs, cnt, no_thumb) in &after {
                eprintln!("  decode_status={ds:11} file_status={fs:8} count={cnt:4} no_thumb={no_thumb:4}");
            }

            let remaining = list_recoverable_heic_jobs(&pool).await.unwrap();
            eprintln!("remaining recoverable jobs on second pass: {}", remaining.len());
            assert_eq!(remaining.len(), 0, "二次运行待恢复数应为 0（不反复重试）");

            eprintln!("=== SAMPLE RECOVERED THUMBS ===");
            for (id, src_p, tp, tw, th) in &sample_thumbs {
                let long_edge = (*tw).max(*th);
                eprintln!("  id={id} dims={tw}x{th} long_edge={long_edge} thumb={tp} src={src_p}");
                assert_eq!(long_edge, crate::scanner::THUMB_LONG_EDGE);
            }
            pool.close().await;
        });
    }
}
