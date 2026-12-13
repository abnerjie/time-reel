//! 人脸/人物的数据库层（faces / people / face_scans，以及人物 ↔ tags 的同步）

use std::collections::HashSet;

use sqlx::{Row, SqlitePool};

use crate::face::{blob_to_embedding, embedding_to_blob};
use crate::face_cluster::{ClusterParams, ClusterPlan, FaceVec, Target};
use crate::models::{FaceStats, PersonSummary, PhotoSummary};

/// 人物标签前缀：命名为「妈妈」的人物对应标签「人物:妈妈」
pub const PERSON_TAG_PREFIX: &str = "人物:";
/// `photo_tags.source` 取值：由人物命名同步出来的关联，force 自动分类不会清掉，也不会和手打标签混淆
pub const PERSON_TAG_SOURCE: &str = "face";

/// 当前人脸流水线版本（检测模型 + 识别模型 + 预处理）。变更后旧 embedding 不可与新的混比，
/// 版本不同的照片会被视为「未处理」重新扫描。
pub const PIPELINE_VERSION: i64 = 1;
/// 入库的最低检测置信度（低于它的基本是误检）
pub const DETECT_MIN_SCORE: f32 = 0.5;

pub const SETTING_MIN_SCORE: &str = "face_min_score";
pub const SETTING_MIN_SIZE_PX: &str = "face_min_size_px";
pub const SETTING_MAX_DISTANCE: &str = "face_cluster_max_distance";
pub const SETTING_MIN_FACES: &str = "face_cluster_min_faces";
/// 人物合并审计日志写入 `user_settings` 的键（JSON 数组，按时间追加，最多保留 200 条）
pub const SETTING_MERGE_AUDIT: &str = "people_merge_audit";
const MAX_MERGE_AUDIT_ENTRIES: usize = 200;

/// 聚类与质量过滤参数（可由 `user_settings` 覆盖）
#[derive(Debug, Clone, Copy)]
pub struct FaceSettings {
    /// 参与聚类的最低检测置信度
    pub min_score: f32,
    /// 参与聚类的最小人脸边长（像素，按检测所用图像计）
    pub min_size_px: f32,
    pub cluster: ClusterParams,
}

impl Default for FaceSettings {
    fn default() -> Self {
        Self {
            min_score: 0.7,
            min_size_px: 32.0,
            cluster: ClusterParams::default(),
        }
    }
}

pub async fn load_settings(pool: &SqlitePool) -> anyhow::Result<FaceSettings> {
    let mut s = FaceSettings::default();
    if let Some(v) = crate::db::get_setting(pool, SETTING_MIN_SCORE).await? {
        if let Ok(x) = v.trim().parse::<f32>() {
            if (0.0..=1.0).contains(&x) {
                s.min_score = x;
            }
        }
    }
    if let Some(v) = crate::db::get_setting(pool, SETTING_MIN_SIZE_PX).await? {
        if let Ok(x) = v.trim().parse::<f32>() {
            if x >= 0.0 {
                s.min_size_px = x;
            }
        }
    }
    if let Some(v) = crate::db::get_setting(pool, SETTING_MAX_DISTANCE).await? {
        if let Ok(x) = v.trim().parse::<f32>() {
            if x > 0.0 && x < 1.5 {
                s.cluster.max_distance = x;
            }
        }
    }
    if let Some(v) = crate::db::get_setting(pool, SETTING_MIN_FACES).await? {
        if let Ok(x) = v.trim().parse::<usize>() {
            if x >= 1 {
                s.cluster.min_faces = x;
            }
        }
    }
    Ok(s)
}

/// 待检测照片
#[derive(Debug, Clone)]
pub struct PendingPhoto {
    pub id: i64,
    pub file_path: String,
    pub file_name: String,
    pub preview_path: Option<String>,
    pub orientation: Option<i64>,
}

/// 待入库的人脸
#[derive(Debug, Clone)]
pub struct NewFace {
    pub box_norm: [f32; 4],
    pub img_width: u32,
    pub img_height: u32,
    pub score: f32,
    /// 5 点关键点 JSON（0..1 比例）
    pub landmarks_json: String,
    pub embedding: Vec<f32>,
    pub crop_path: Option<String>,
}

/// 尚未按当前流水线版本处理过的照片（`decode_status = 'ok'`），按 ID 升序
pub async fn pending_photos(pool: &SqlitePool) -> anyhow::Result<Vec<PendingPhoto>> {
    let rows = sqlx::query(
        r#"SELECT p.id, p.file_path, p.file_name, p.preview_path, p.orientation
           FROM photos p
           WHERE p.decode_status = 'ok'
             AND NOT EXISTS (
                 SELECT 1 FROM face_scans s
                 WHERE s.photo_id = p.id AND s.model_version = ?)
           ORDER BY p.id ASC"#,
    )
    .bind(PIPELINE_VERSION)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| PendingPhoto {
            id: r.get("id"),
            file_path: r.get("file_path"),
            file_name: r.get("file_name"),
            preview_path: r.get("preview_path"),
            orientation: r.get("orientation"),
        })
        .collect())
}

/// 保存一张照片的扫描结果：替换该照片旧的人脸并记录扫描状态。返回被替换掉的旧头像路径（调用方负责删文件）
pub async fn save_scan_result(
    pool: &SqlitePool,
    photo_id: i64,
    faces: &[NewFace],
    error: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;

    let old_crops: Vec<String> = sqlx::query_scalar(
        "SELECT crop_path FROM faces WHERE photo_id = ? AND crop_path IS NOT NULL",
    )
    .bind(photo_id)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM faces WHERE photo_id = ?")
        .bind(photo_id)
        .execute(&mut *tx)
        .await?;

    for f in faces {
        sqlx::query(
            r#"INSERT INTO faces
               (photo_id, person_id, box_x1, box_y1, box_x2, box_y2, img_width, img_height,
                score, landmarks, embedding, embedding_dim, model_version, crop_path, created_at)
               VALUES (?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(photo_id)
        .bind(f.box_norm[0] as f64)
        .bind(f.box_norm[1] as f64)
        .bind(f.box_norm[2] as f64)
        .bind(f.box_norm[3] as f64)
        .bind(f.img_width as i64)
        .bind(f.img_height as i64)
        .bind(f.score as f64)
        .bind(&f.landmarks_json)
        .bind(embedding_to_blob(&f.embedding))
        .bind(f.embedding.len() as i64)
        .bind(PIPELINE_VERSION)
        .bind(&f.crop_path)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        r#"INSERT INTO face_scans (photo_id, status, face_count, model_version, error, scanned_at)
           VALUES (?, ?, ?, ?, ?, ?)
           ON CONFLICT(photo_id) DO UPDATE SET
             status = excluded.status, face_count = excluded.face_count,
             model_version = excluded.model_version, error = excluded.error,
             scanned_at = excluded.scanned_at"#,
    )
    .bind(photo_id)
    .bind(if error.is_some() { "failed" } else { "ok" })
    .bind(faces.len() as i64)
    .bind(PIPELINE_VERSION)
    .bind(error)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    let keep: HashSet<&str> = faces.iter().filter_map(|f| f.crop_path.as_deref()).collect();
    Ok(old_crops
        .into_iter()
        .filter(|p| !keep.contains(p.as_str()))
        .collect())
}

/// 读取参与聚类的人脸（达到质量门槛、版本一致、向量维度一致）
pub async fn load_cluster_faces(
    pool: &SqlitePool,
    settings: &FaceSettings,
) -> anyhow::Result<Vec<FaceVec>> {
    let rows = sqlx::query(
        r#"SELECT id, person_id, embedding, embedding_dim
           FROM faces
           WHERE model_version = ?
             AND score >= ?
             AND (box_x2 - box_x1) * img_width  >= ?
             AND (box_y2 - box_y1) * img_height >= ?
           ORDER BY id ASC"#,
    )
    .bind(PIPELINE_VERSION)
    .bind(settings.min_score as f64)
    .bind(settings.min_size_px as f64)
    .bind(settings.min_size_px as f64)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    let mut dim: Option<usize> = None;
    for r in rows {
        let blob: Vec<u8> = r.get("embedding");
        let emb = blob_to_embedding(&blob);
        let d = *dim.get_or_insert(emb.len());
        if emb.len() != d || emb.len() != r.get::<i64, _>("embedding_dim") as usize {
            continue;
        }
        out.push(FaceVec {
            id: r.get("id"),
            person_id: r.get("person_id"),
            embedding: emb,
        });
    }
    Ok(out)
}

/// 把聚类方案落库，返回受影响（新建或有新成员）的人物 ID
pub async fn apply_cluster_plan(
    pool: &SqlitePool,
    plan: &ClusterPlan,
) -> anyhow::Result<Vec<i64>> {
    if plan.assignments.is_empty() {
        return Ok(Vec::new());
    }
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;
    let mut new_ids = Vec::with_capacity(plan.new_people);
    for _ in 0..plan.new_people {
        let res = sqlx::query("INSERT INTO people (name, tag_id, created_at, updated_at) VALUES (NULL, NULL, ?, ?)")
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        new_ids.push(res.last_insert_rowid());
    }
    let mut touched: HashSet<i64> = HashSet::new();
    for (face_id, target) in &plan.assignments {
        let person_id = match target {
            Target::Existing(id) => *id,
            Target::New(n) => new_ids[*n],
        };
        sqlx::query("UPDATE faces SET person_id = ? WHERE id = ? AND person_id IS NULL")
            .bind(person_id)
            .bind(face_id)
            .execute(&mut *tx)
            .await?;
        touched.insert(person_id);
    }
    tx.commit().await?;
    let mut v: Vec<i64> = touched.into_iter().collect();
    v.sort_unstable();
    Ok(v)
}

/// 删除已经没有任何人脸的人物（例如照片被删光），并清理它们的人物标签；返回删除个数
pub async fn cleanup_empty_people(pool: &SqlitePool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM people WHERE NOT EXISTS (SELECT 1 FROM faces f WHERE f.person_id = people.id)",
    )
    .fetch_all(pool)
    .await?;
    for id in &ids {
        clear_person_tag(pool, *id).await?;
        sqlx::query("DELETE FROM people WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(ids.len())
}

/// 人物页统计
pub async fn face_stats(pool: &SqlitePool) -> anyhow::Result<FaceStats> {
    let photo_total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM photos WHERE decode_status = 'ok'")
            .fetch_one(pool)
            .await?;
    let photo_scanned: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM photos p
           WHERE p.decode_status = 'ok'
             AND EXISTS (SELECT 1 FROM face_scans s WHERE s.photo_id = p.id AND s.model_version = ?)"#,
    )
    .bind(PIPELINE_VERSION)
    .fetch_one(pool)
    .await?;
    let face_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM faces")
        .fetch_one(pool)
        .await?;
    let person_total: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT person_id) FROM faces WHERE person_id IS NOT NULL",
    )
    .fetch_one(pool)
    .await?;
    let unassigned_faces: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM faces WHERE person_id IS NULL")
            .fetch_one(pool)
            .await?;
    Ok(FaceStats {
        photo_total,
        photo_scanned,
        photo_pending: (photo_total - photo_scanned).max(0),
        face_total,
        person_total,
        unassigned_faces,
    })
}

/// 列出所有人物（有名字的在前；其余按照片数倒序，「未命名 N」按展示顺序编号）
pub async fn list_people(pool: &SqlitePool) -> anyhow::Result<Vec<PersonSummary>> {
    let rows = sqlx::query(
        r#"SELECT p.id, p.name, p.tag_id, t.name AS tag_name,
                  COUNT(DISTINCT f.photo_id) AS photo_count,
                  COUNT(f.id) AS face_count,
                  MIN(ph.taken_at) AS earliest_taken_at,
                  MAX(ph.taken_at) AS latest_taken_at,
                  (SELECT f2.crop_path FROM faces f2
                   WHERE f2.person_id = p.id AND f2.crop_path IS NOT NULL
                   ORDER BY f2.score * (f2.box_x2 - f2.box_x1) * f2.img_width DESC, f2.id ASC
                   LIMIT 1) AS cover_path
           FROM people p
           JOIN faces f ON f.person_id = p.id
           JOIN photos ph ON ph.id = f.photo_id
           LEFT JOIN tags t ON t.id = p.tag_id
           GROUP BY p.id
           ORDER BY (p.name IS NULL) ASC, photo_count DESC, p.id ASC"#,
    )
    .fetch_all(pool)
    .await?;

    let mut unnamed_seq = 0usize;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let name: Option<String> = r.get("name");
        let is_named = name.as_deref().is_some_and(|n| !n.trim().is_empty());
        let display_name = if is_named {
            name.clone().unwrap_or_default()
        } else {
            unnamed_seq += 1;
            format!("未命名 {unnamed_seq}")
        };
        out.push(PersonSummary {
            id: r.get("id"),
            name: if is_named { name } else { None },
            display_name,
            is_named,
            photo_count: r.get("photo_count"),
            face_count: r.get("face_count"),
            cover_path: r.get("cover_path"),
            tag_id: r.get("tag_id"),
            tag_name: r.get("tag_name"),
            earliest_taken_at: r.get("earliest_taken_at"),
            latest_taken_at: r.get("latest_taken_at"),
        });
    }
    Ok(out)
}

pub async fn get_person(pool: &SqlitePool, person_id: i64) -> anyhow::Result<Option<PersonSummary>> {
    Ok(list_people(pool)
        .await?
        .into_iter()
        .find(|p| p.id == person_id))
}

/// 某人物出现过的照片（去重，与 list_photos 同样的排序）
pub async fn photos_by_person(
    pool: &SqlitePool,
    person_id: i64,
    offset: i64,
    limit: i64,
) -> anyhow::Result<Vec<PhotoSummary>> {
    let rows = sqlx::query(
        r#"SELECT p.id, p.file_path, p.file_name, p.width, p.height, p.taken_at,
                  p.thumb_path, p.decode_status,
                  EXISTS(SELECT 1 FROM favorites fv WHERE fv.photo_id = p.id) AS is_favorite
           FROM photos p
           WHERE p.id IN (SELECT photo_id FROM faces WHERE person_id = ?)
           ORDER BY p.taken_at DESC NULLS LAST, p.id DESC
           LIMIT ? OFFSET ?"#,
    )
    .bind(person_id)
    .bind(limit.max(0))
    .bind(offset.max(0))
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(crate::db::row_to_summary).collect())
}

/// 某人物的全部照片 ID
pub async fn person_photo_ids(pool: &SqlitePool, person_id: i64) -> anyhow::Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT photo_id FROM faces WHERE person_id = ? ORDER BY photo_id",
    )
    .bind(person_id)
    .fetch_all(pool)
    .await?)
}

/// 人物改名（空串 = 清除名字回到「未命名」），并同步「人物:名字」标签
pub async fn rename_person(
    pool: &SqlitePool,
    person_id: i64,
    new_name: &str,
) -> anyhow::Result<()> {
    let trimmed = new_name.trim();
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM people WHERE id = ?)")
        .bind(person_id)
        .fetch_one(pool)
        .await?;
    if !exists {
        anyhow::bail!("人物不存在");
    }
    if trimmed.chars().count() > 40 {
        anyhow::bail!("名字太长（最多 40 个字符）");
    }
    if !trimmed.is_empty() {
        let dup: Option<i64> =
            sqlx::query_scalar("SELECT id FROM people WHERE name = ? AND id != ? LIMIT 1")
                .bind(trimmed)
                .bind(person_id)
                .fetch_optional(pool)
                .await?;
        if dup.is_some() {
            anyhow::bail!("已有人物叫「{trimmed}」。如果是同一个人，请使用「合并」把两组照片归到一起");
        }
    }
    let now = chrono::Utc::now().timestamp();
    sqlx::query("UPDATE people SET name = ?, updated_at = ? WHERE id = ?")
        .bind(if trimmed.is_empty() { None } else { Some(trimmed) })
        .bind(now)
        .bind(person_id)
        .execute(pool)
        .await?;
    sync_person_tag(pool, person_id).await
}

/// 把 `source` 并入 `target`：
/// - 合并前在 `user_settings(people_merge_audit)` 写入可追溯审计记录；
/// - 转移 `faces.person_id` 与 `person_aliases.person_id`；
/// - 源人物有名字而目标没有时，目标继承名字；
/// - 清理源人物 `face` 标签并删除源 `people` 行；
/// - 幂等同步目标人物 `photo_tags`（`INSERT OR IGNORE` 去重，同一照片同标签不重复）。
/// 全部在单个数据库事务内完成，任一步失败则整体回滚。
pub async fn merge_people(pool: &SqlitePool, source_id: i64, target_id: i64) -> anyhow::Result<()> {
    if source_id == target_id {
        anyhow::bail!("不能把人物合并到自己");
    }

    let now_dt = chrono::Utc::now();
    let now = now_dt.timestamp();
    let mut tx = pool.begin().await?;

    let src = sqlx::query("SELECT name FROM people WHERE id = ?")
        .bind(source_id)
        .fetch_optional(&mut *tx)
        .await?;
    let tgt = sqlx::query("SELECT name FROM people WHERE id = ?")
        .bind(target_id)
        .fetch_optional(&mut *tx)
        .await?;
    let (src, tgt) = match (src, tgt) {
        (Some(s), Some(t)) => (s, t),
        (None, None) => anyhow::bail!("源人物(#{source_id})与目标人物(#{target_id})均不存在"),
        (None, Some(_)) => anyhow::bail!("源人物(#{source_id})不存在，可能已被合并或删除"),
        (Some(_), None) => anyhow::bail!("目标人物(#{target_id})不存在，可能已被合并或删除"),
    };

    let src_name: Option<String> = src
        .get::<Option<String>, _>("name")
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty());
    let tgt_name: Option<String> = tgt
        .get::<Option<String>, _>("name")
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty());

    let (src_photo_count, src_face_count): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(DISTINCT photo_id), COUNT(*) FROM faces WHERE person_id = ?",
    )
    .bind(source_id)
    .fetch_one(&mut *tx)
    .await?;
    let (tgt_photo_count, tgt_face_count): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(DISTINCT photo_id), COUNT(*) FROM faces WHERE person_id = ?",
    )
    .bind(target_id)
    .fetch_one(&mut *tx)
    .await?;

    let inherit_source_name = tgt_name.is_none() && src_name.is_some();
    let result_name = if inherit_source_name {
        src_name.clone()
    } else {
        tgt_name.clone()
    };

    // 合并前写入审计记录到 user_settings（JSON 数组追加，便于事后追溯）
    let existing_audit: Option<String> =
        sqlx::query_scalar("SELECT value FROM user_settings WHERE key = ?")
            .bind(SETTING_MERGE_AUDIT)
            .fetch_optional(&mut *tx)
            .await?;
    let mut audit_entries: Vec<serde_json::Value> = existing_audit
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<serde_json::Value>>(raw).ok())
        .unwrap_or_default();
    audit_entries.push(serde_json::json!({
        "at": now,
        "at_iso": now_dt.to_rfc3339(),
        "source_id": source_id,
        "source_name": src_name,
        "source_photo_count": src_photo_count,
        "source_face_count": src_face_count,
        "target_id": target_id,
        "target_name": tgt_name,
        "target_photo_count": tgt_photo_count,
        "target_face_count": tgt_face_count,
        "result_name": result_name,
    }));
    if audit_entries.len() > MAX_MERGE_AUDIT_ENTRIES {
        let drop_n = audit_entries.len() - MAX_MERGE_AUDIT_ENTRIES;
        audit_entries.drain(0..drop_n);
    }
    let audit_json = serde_json::to_string(&audit_entries)?;
    sqlx::query(
        r#"INSERT INTO user_settings (key, value, updated_at) VALUES (?, ?, ?)
           ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at"#,
    )
    .bind(SETTING_MERGE_AUDIT)
    .bind(&audit_json)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    // 先清掉源人物的标签关联（目标随后会按自己的名字重新同步）
    clear_person_tag_tx(&mut tx, source_id).await?;

    // 转移全部人脸（photos 无 person_id 列，照片归属均通过 faces.person_id 关联）
    sqlx::query("UPDATE faces SET person_id = ? WHERE person_id = ?")
        .bind(target_id)
        .bind(source_id)
        .execute(&mut *tx)
        .await?;

    // 转移指向源人物的口语称谓别名，避免删除源人物时触发 ON DELETE CASCADE 丢失别名
    let aliases_table_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='person_aliases')",
    )
    .fetch_one(&mut *tx)
    .await?;
    if aliases_table_exists {
        sqlx::query("UPDATE person_aliases SET person_id = ? WHERE person_id = ?")
            .bind(target_id)
            .bind(source_id)
            .execute(&mut *tx)
            .await?;
    }

    if inherit_source_name {
        if let Some(n) = src_name {
            sqlx::query("UPDATE people SET name = ?, updated_at = ? WHERE id = ?")
                .bind(n)
                .bind(now)
                .bind(target_id)
                .execute(&mut *tx)
                .await?;
        }
    } else {
        sqlx::query("UPDATE people SET updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(target_id)
            .execute(&mut *tx)
            .await?;
    }

    sqlx::query("DELETE FROM people WHERE id = ?")
        .bind(source_id)
        .execute(&mut *tx)
        .await?;

    sync_person_tag_tx(&mut tx, target_id, now).await?;
    tx.commit().await?;
    Ok(())
}

/// 事务内移除人物对应的标签关联（`source='face'`）；标签若因此没人用了就一并删除；`people.tag_id` 置空
async fn clear_person_tag_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    person_id: i64,
) -> anyhow::Result<()> {
    let tag_id: Option<i64> = sqlx::query_scalar("SELECT tag_id FROM people WHERE id = ?")
        .bind(person_id)
        .fetch_optional(&mut **tx)
        .await?
        .flatten();
    let Some(tag_id) = tag_id else {
        return Ok(());
    };
    sqlx::query("DELETE FROM photo_tags WHERE tag_id = ? AND source = ?")
        .bind(tag_id)
        .bind(PERSON_TAG_SOURCE)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE people SET tag_id = NULL WHERE id = ?")
        .bind(person_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "DELETE FROM tags WHERE id = ? AND NOT EXISTS (SELECT 1 FROM photo_tags pt WHERE pt.tag_id = tags.id)",
    )
    .bind(tag_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// 移除人物对应的标签关联（`source='face'`）；标签若因此没人用了就一并删除；`people.tag_id` 置空
async fn clear_person_tag(pool: &SqlitePool, person_id: i64) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    clear_person_tag_tx(&mut tx, person_id).await?;
    tx.commit().await?;
    Ok(())
}

/// 事务内同步「人物:名字」标签与人物当前名字/照片（幂等，`INSERT OR IGNORE` 保证无重复）
async fn sync_person_tag_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    person_id: i64,
    now: i64,
) -> anyhow::Result<()> {
    let row = sqlx::query("SELECT name, tag_id FROM people WHERE id = ?")
        .bind(person_id)
        .fetch_optional(&mut **tx)
        .await?;
    let Some(row) = row else {
        return Ok(());
    };
    let name: Option<String> = row.get("name");
    let bound_tag: Option<i64> = row.get("tag_id");
    let Some(name) = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) else {
        return clear_person_tag_tx(tx, person_id).await;
    };
    let tag_name = format!("{PERSON_TAG_PREFIX}{name}");

    // 目标标签：同名已存在就用它；否则改名/新建
    let by_name: Option<i64> = sqlx::query_scalar("SELECT id FROM tags WHERE name = ? LIMIT 1")
        .bind(&tag_name)
        .fetch_optional(&mut **tx)
        .await?;
    let bound_exists: Option<i64> = match bound_tag {
        Some(id) => sqlx::query_scalar("SELECT id FROM tags WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?,
        None => None,
    };
    let tag_id = match (by_name, bound_exists) {
        (Some(id), Some(old)) if id != old => {
            // 旧绑定标签作废：清理其 face 关联，没人用了就删
            sqlx::query("DELETE FROM photo_tags WHERE tag_id = ? AND source = ?")
                .bind(old)
                .bind(PERSON_TAG_SOURCE)
                .execute(&mut **tx)
                .await?;
            sqlx::query(
                "DELETE FROM tags WHERE id = ? AND NOT EXISTS (SELECT 1 FROM photo_tags pt WHERE pt.tag_id = tags.id)",
            )
            .bind(old)
            .execute(&mut **tx)
            .await?;
            id
        }
        (Some(id), _) => id,
        (None, Some(old)) => {
            sqlx::query("UPDATE tags SET name = ? WHERE id = ?")
                .bind(&tag_name)
                .bind(old)
                .execute(&mut **tx)
                .await?;
            old
        }
        (None, None) => {
            sqlx::query("INSERT INTO tags (name, kind, color, created_at) VALUES (?, 'custom', NULL, ?)")
                .bind(&tag_name)
                .bind(now)
                .execute(&mut **tx)
                .await?
                .last_insert_rowid()
        }
    };
    sqlx::query("UPDATE people SET tag_id = ? WHERE id = ?")
        .bind(tag_id)
        .bind(person_id)
        .execute(&mut **tx)
        .await?;

    sqlx::query(
        r#"INSERT OR IGNORE INTO photo_tags (photo_id, tag_id, source, confidence, created_at)
           SELECT DISTINCT f.photo_id, ?, ?, NULL, ? FROM faces f WHERE f.person_id = ?"#,
    )
    .bind(tag_id)
    .bind(PERSON_TAG_SOURCE)
    .bind(now)
    .bind(person_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"DELETE FROM photo_tags
           WHERE tag_id = ? AND source = ?
             AND photo_id NOT IN (SELECT photo_id FROM faces WHERE person_id = ?)"#,
    )
    .bind(tag_id)
    .bind(PERSON_TAG_SOURCE)
    .bind(person_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// 让「人物:名字」标签与人物当前的名字和照片保持一致（幂等）
///
/// - 未命名：清掉标签关联
/// - 已命名：确保标签存在（沿用已绑定的标签并改名；同名标签已存在就直接采用），
///   把该人物所有照片以 `source='face'` 关联上，并移除已不属于该人物的旧关联。
///   用户手打（`source='user'`）的同名标签关联不受影响。
pub async fn sync_person_tag(pool: &SqlitePool, person_id: i64) -> anyhow::Result<()> {
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;
    sync_person_tag_tx(&mut tx, person_id, now).await?;
    tx.commit().await?;
    Ok(())
}

/// 同步所有已命名人物的标签（聚类后调用，保证新并入的照片带上人物标签）
pub async fn sync_all_named_people(pool: &SqlitePool) -> anyhow::Result<()> {
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM people WHERE name IS NOT NULL")
        .fetch_all(pool)
        .await?;
    for id in ids {
        sync_person_tag(pool, id).await?;
    }
    Ok(())
}
