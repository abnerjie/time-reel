//! SQLite 连接与查询（sqlx，WAL 模式）

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};

use crate::auto_tag::{self, AutoTagPhotoRow};
use crate::models::{
    AutoTagReport, LibraryFolder, LibraryStats, PhotoDetail, PhotoSummary, TagWithCount,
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
    Ok(pool)
}

pub async fn list_photos(
    pool: &SqlitePool,
    offset: i64,
    limit: i64,
) -> anyhow::Result<Vec<PhotoSummary>> {
    let rows = sqlx::query(
        r#"SELECT p.id, p.file_path, p.file_name, p.width, p.height, p.taken_at,
                  p.thumb_path, p.decode_status,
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

pub async fn list_filmstrip(pool: &SqlitePool) -> anyhow::Result<Vec<PhotoSummary>> {
    let rows = sqlx::query(
        r#"SELECT p.id, p.file_path, p.file_name, p.width, p.height, p.taken_at,
                  p.thumb_path, p.decode_status,
                  EXISTS(SELECT 1 FROM favorites f WHERE f.photo_id = p.id) AS is_favorite
           FROM photos p
           ORDER BY p.taken_at DESC NULLS LAST, p.id DESC"#,
    )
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
        "SELECT COUNT(*) AS c, MIN(taken_at) AS earliest, MAX(taken_at) AS latest FROM photos",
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

/// 列出所有历史上标记为 `unsupported` 且现已支持解码的 HEIC/HEIF 照片，用于启动自动恢复
pub async fn list_recoverable_heic_jobs(pool: &SqlitePool) -> anyhow::Result<Vec<ThumbJob>> {
    let rows = sqlx::query(
        r#"SELECT id, file_path, content_hash
           FROM photos
           WHERE decode_status = 'unsupported'
             AND LOWER(format) IN ('heic', 'heif')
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

/// 恢复单张历史 `unsupported` 照片：补全尺寸、EXIF 元数据与缩略图路径，并将状态置为 `ok`
pub async fn update_recovered_photo(
    pool: &SqlitePool,
    id: i64,
    recovered: &crate::scanner::RecoveredPhoto,
) -> anyhow::Result<()> {
    sqlx::query(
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
           WHERE id = ?"#,
    )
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

/// 将确认损坏或丢失的历史照片标记为 `failed`，避免每次启动重复失败
pub async fn mark_photo_decode_failed(pool: &SqlitePool, id: i64) -> anyhow::Result<()> {
    sqlx::query("UPDATE photos SET decode_status = 'failed', updated_at = ? WHERE id = ?")
        .bind(chrono::Utc::now().timestamp())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 更新单张照片的缩略图与预览图路径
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

fn row_to_summary(r: &sqlx::sqlite::SqliteRow) -> PhotoSummary {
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
                  p.thumb_path, p.decode_status,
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

/// 按本地规则批量自动打标签（幂等；force=true 时先清空旧的自动/系统关联再重算，保留用户手打标签）
pub async fn auto_tag_library(pool: &SqlitePool, force: bool) -> anyhow::Result<AutoTagReport> {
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

    let mut rule_hits: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut tagged = 0usize;
    let mut tags_created = 0usize;

    for photo in &photos {
        let generated = auto_tag::evaluate_photo(photo, &mut rule_hits);
        let mut photo_newly_tagged = false;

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

            let all = list_filmstrip(&pool).await.unwrap();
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
            let photos = list_filmstrip(&pool).await.unwrap();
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

            // 自动分类（首次）
            let r1 = auto_tag_library(&pool, false).await.unwrap();
            assert_eq!(r1.scanned, 2);
            assert_eq!(r1.tagged, 2);
            assert!(r1.tags_created >= 6);

            // 自动分类幂等（第二次不再新增）
            let r2 = auto_tag_library(&pool, false).await.unwrap();
            assert_eq!(r2.scanned, 2);
            assert_eq!(r2.tagged, 0);
            assert_eq!(r2.tags_created, 0);

            // force=true 保留手打标签，重算自动标签
            let r3 = auto_tag_library(&pool, true).await.unwrap();
            assert_eq!(r3.scanned, 2);
            assert_eq!(r3.tagged, 2);

            let all_tags = list_tags_with_counts(&pool).await.unwrap();
            assert!(all_tags.iter().any(|t| t.name == "旅行" && t.photo_count == 2));
            assert!(all_tags.iter().any(|t| t.name == "截图" && t.kind == "system"));
            assert!(all_tags.iter().any(|t| t.name == "相机:Sony"));
            assert!(all_tags.iter().any(|t| t.name == "地点:有坐标"));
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

    /// 开发辅助：把 D:\照片 扫描并写入真实应用库（%APPDATA%\com.timereel.app\time-reel.db）
    /// 显式执行：cargo test -- --ignored seed_dev_library --nocapture
    #[test]
    #[ignore]
    fn seed_dev_library() {
        let appdata = std::env::var("APPDATA").expect("APPDATA");
        let app_dir = std::path::Path::new(&appdata).join("com.timereel.app");
        std::fs::create_dir_all(&app_dir).unwrap();
        let db_path = app_dir.join("time-reel.db");
        let thumbs = app_dir.join("thumbs");
        let root = std::path::Path::new("D:\\照片");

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
}
