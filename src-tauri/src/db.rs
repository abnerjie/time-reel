//! SQLite 连接与查询（sqlx，WAL 模式）

use std::path::Path;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};

use crate::models::{LibraryStats, PhotoDetail, PhotoSummary};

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
    let video_skipped: i64 = get_setting(pool, "video_skipped")
        .await?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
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

/// 批量写入扫描结果（事务，忽略哈希/路径冲突）
pub async fn insert_photos(pool: &SqlitePool, photos: &[crate::scanner::NewPhoto]) -> anyhow::Result<()> {
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;
    for p in photos {
        sqlx::query(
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
    }
    tx.commit().await?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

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
            set_setting(&pool, "library_path", &root.to_string_lossy()).await.unwrap();
            set_setting(&pool, "video_skipped", &outcome.video_skipped.to_string()).await.unwrap();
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
