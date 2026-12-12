//! 语义向量持久化与内存紧凑检索索引（`VectorIndex` trait + `SqliteMemoryVectorIndex`）
//!
//! 设计原则：
//! - 严格按 `(model_id, model_version)` 隔离，绝不跨模型或跨版本混算余弦相似度；
//! - SQLite `photo_embeddings` 存 L2 归一化小端 `f32` BLOB；
//! - 内存使用连续扁平 `Vec<f32>` + `photo_id -> slot` 映射：
//!   - 有结构化候选集时只对候选集内照片算点积（O(|candidates| * dim)）；
//!   - 全库无结构化条件时顺序扫描扁平数组（极高缓存命中率）；
//! - 支持边索引边增量热更新，以及删除照片时即时剔除。

use std::collections::{HashMap, HashSet};
use std::sync::RwLock;

use anyhow::Result;
use sqlx::{Row, SqlitePool};

use super::encoder::{decode_embedding_f32_le, dot_f32, encode_embedding_f32_le};
use super::indexer::{
    DEFAULT_LOW_CONFIDENCE_BEST_SIM, DEFAULT_MIN_SIMILARITY, DEFAULT_RELATIVE_MARGIN,
    DEFAULT_SEMANTIC_TOP_K, LOW_CONFIDENCE_FALLBACK_K, SEMANTIC_TIER_HIGH, SEMANTIC_TIER_MEDIUM,
    STRUCTURED_SOFT_RANK_CAP,
};
use super::types::{SemanticConfidence, SemanticIndexStats};

/// 单张照片的索引写入记录（供批量事务落库）
#[derive(Debug, Clone)]
pub struct PendingIndexWrite {
    pub photo_id: i64,
    pub model_id: String,
    pub model_version: i64,
    pub status: String, // "ok" | "failed" | "skipped"
    pub error: Option<String>,
    pub input_source: Option<String>, // "thumb" | "preview" | "original"
    pub embedding: Option<Vec<f32>>,
}

/// 可插拔向量检索索引抽象（默认 `SqliteMemoryVectorIndex`，后续可替换为 `SqliteVecIndex`）
pub trait VectorIndex: Send + Sync {
    /// 计算候选集（或全库）内全部已索引向量的余弦相似度并按降序返回（不做硬阈值过滤）
    fn score_candidates(
        &self,
        model_id: &str,
        model_version: i64,
        query_vec: &[f32],
        candidate_ids: Option<&HashSet<i64>>,
    ) -> Vec<(i64, f32)>;

    fn search_top_k(
        &self,
        model_id: &str,
        model_version: i64,
        query_vec: &[f32],
        candidate_ids: Option<&HashSet<i64>>,
        min_sim: f32,
        top_k: usize,
    ) -> Vec<(i64, f32)>;

    fn loaded_count(&self, model_id: &str, model_version: i64) -> usize;
}

/// 语义召回截断与低置信度降级策略参数
#[derive(Debug, Clone)]
pub struct SemanticSelectionPolicy {
    /// 绝对相似度底线（默认 0.25，仅用于过滤明显无关向量）
    pub min_similarity: f32,
    /// 相对最优分容差 delta（主策略保留 sim >= best - delta，默认 0.035）
    pub relative_margin: f32,
    /// 主策略返回上限 Top-K（默认 150）
    pub top_k: usize,
    /// 低置信度降级时的返回数量上限（默认 20）
    pub fallback_top_k: usize,
    /// 最高分低于此值时判定为整体低置信度（默认 0.465）
    pub low_confidence_best_sim: f32,
    /// 是否存在结构化硬过滤条件（已收窄候选集时不做激进截断，避免把候选砍光）
    pub has_structured_filter: bool,
    /// 同一次查询中关键词通道（FTS5/LIKE）是否已有命中（若已有精确关键词命中，全部低于底线时不强塞低分向量）
    pub has_keyword_hits: bool,
}

impl Default for SemanticSelectionPolicy {
    fn default() -> Self {
        Self {
            min_similarity: DEFAULT_MIN_SIMILARITY,
            relative_margin: DEFAULT_RELATIVE_MARGIN,
            top_k: DEFAULT_SEMANTIC_TOP_K,
            fallback_top_k: LOW_CONFIDENCE_FALLBACK_K,
            low_confidence_best_sim: DEFAULT_LOW_CONFIDENCE_BEST_SIM,
            has_structured_filter: false,
            has_keyword_hits: false,
        }
    }
}

/// 语义召回策略执行结果
#[derive(Debug, Clone, Default)]
pub struct SemanticSelectionResult {
    /// 最终保留的 `(photo_id, cosine)` 列表（按余弦降序排列）
    pub hits: Vec<(i64, f32)>,
    /// 候选集中最高余弦值
    pub best_score: Option<f32>,
    /// 是否属于低置信度结果（全部低于底线降级，或最高分低于可靠区间）
    pub low_confidence: bool,
    /// 是否因为全部候选低于 `min_similarity` 而触发空结果降级
    pub fallback_triggered: bool,
    /// 面向 UI 提示条的可读说明（仅 `low_confidence == true` 时为 `Some`）
    pub low_confidence_reason: Option<String>,
}

/// 根据 Chinese-CLIP RN50 在 300 张跨相册实测分布将余弦值映射为分档标签（高/中/低）
pub fn classify_semantic_confidence(score: f32, low_confidence: bool) -> SemanticConfidence {
    if low_confidence || !score.is_finite() {
        return SemanticConfidence::Low;
    }
    if score >= SEMANTIC_TIER_HIGH {
        SemanticConfidence::High
    } else if score >= SEMANTIC_TIER_MEDIUM {
        SemanticConfidence::Medium
    } else {
        SemanticConfidence::Low
    }
}

/// 执行「Top-K + 相对 margin + 低绝对底线 + 结构化保护 + 空结果降级」语义筛选策略
pub fn select_semantic_candidates(
    mut scored: Vec<(i64, f32)>,
    policy: &SemanticSelectionPolicy,
) -> SemanticSelectionResult {
    scored.retain(|(_, s)| s.is_finite());
    if scored.is_empty() {
        return SemanticSelectionResult::default();
    }
    scored.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.cmp(&a.0))
    });

    let best = scored[0].1;
    let min_sim = if policy.min_similarity.is_finite() {
        policy.min_similarity.clamp(0.0, 0.99)
    } else {
        DEFAULT_MIN_SIMILARITY
    };
    let margin = if policy.relative_margin.is_finite() {
        policy.relative_margin.clamp(0.005, 0.50)
    } else {
        DEFAULT_RELATIVE_MARGIN
    };
    let top_k = policy.top_k.max(1);
    let fallback_k = policy.fallback_top_k.max(1).min(top_k);

    let above_floor: Vec<(i64, f32)> = scored
        .iter()
        .copied()
        .filter(|(_, s)| *s >= min_sim)
        .collect();

    // 分支 A：全部候选均低于绝对下限 → 空结果降级（若有精确关键词命中则不强行污染）
    if above_floor.is_empty() {
        if policy.has_keyword_hits {
            return SemanticSelectionResult {
                hits: Vec::new(),
                best_score: Some(best),
                low_confidence: false,
                fallback_triggered: false,
                low_confidence_reason: None,
            };
        }
        let hits: Vec<(i64, f32)> = scored.into_iter().take(fallback_k).collect();
        let reason = format!(
            "未找到达到最低相似度（{min_sim:.2}）的画面，已按接近度展示最相近的 {} 张候选照片（最高余弦 {best:.3}）",
            hits.len()
        );
        return SemanticSelectionResult {
            hits,
            best_score: Some(best),
            low_confidence: true,
            fallback_triggered: true,
            low_confidence_reason: Some(reason),
        };
    }

    let overall_low = best < policy.low_confidence_best_sim;

    // 分支 B1：存在结构化硬过滤条件（结构化已收窄范围，语义负责排序，避免把结果砍光）
    if policy.has_structured_filter {
        let hits: Vec<(i64, f32)> = if above_floor.len() <= STRUCTURED_SOFT_RANK_CAP {
            above_floor.into_iter().take(top_k).collect()
        } else {
            let wide_cutoff = (best - margin * 2.0).max(min_sim);
            let mut filtered: Vec<(i64, f32)> = above_floor
                .iter()
                .copied()
                .filter(|(_, s)| *s >= wide_cutoff)
                .take(top_k)
                .collect();
            let min_keep = above_floor.len().min(fallback_k);
            if filtered.len() < min_keep {
                filtered = above_floor.into_iter().take(min_keep).collect();
            }
            filtered
        };
        let reason = overall_low.then(|| {
            format!(
                "当前筛选范围内缺少高度匹配的画面（最高余弦 {best:.3}），已按画面接近度排序展示 {} 张候选照片",
                hits.len()
            )
        });
        return SemanticSelectionResult {
            hits,
            best_score: Some(best),
            low_confidence: overall_low,
            fallback_triggered: false,
            low_confidence_reason: reason,
        };
    }

    // 分支 B2：纯语义全库检索 → 主策略 Top-K + 相对 margin
    let cutoff = (best - margin).max(min_sim);
    if overall_low {
        // 整体低置信度（库中可能缺少该主体）：返回最接近的 fallback_k 张并标记低置信度，
        // 既避免空结果，也避免在平缓分数分布下铺开上百张无关照片
        let keep = above_floor.len().min(fallback_k);
        let hits: Vec<(i64, f32)> = above_floor.into_iter().take(keep).collect();
        let reason = format!(
            "库中可能缺少高度匹配的画面（最高余弦 {best:.3}），已按接近度展示最相近的 {} 张候选照片",
            hits.len()
        );
        return SemanticSelectionResult {
            hits,
            best_score: Some(best),
            low_confidence: true,
            fallback_triggered: false,
            low_confidence_reason: Some(reason),
        };
    }

    let hits: Vec<(i64, f32)> = above_floor
        .into_iter()
        .filter(|(_, s)| *s >= cutoff)
        .take(top_k)
        .collect();

    SemanticSelectionResult {
        hits,
        best_score: Some(best),
        low_confidence: false,
        fallback_triggered: false,
        low_confidence_reason: None,
    }
}

#[derive(Debug, Default)]
struct CachedMatrix {
    loaded: bool,
    model_id: String,
    model_version: i64,
    dim: usize,
    photo_ids: Vec<i64>,
    id_to_slot: HashMap<i64, usize>,
    /// 连续扁平存储 `[slot * dim .. (slot + 1) * dim]`，均为已 L2 归一化的 f32
    vectors: Vec<f32>,
}

impl CachedMatrix {
    fn reset_for(&mut self, model_id: &str, model_version: i64, dim: usize) {
        self.loaded = true;
        self.model_id = model_id.to_string();
        self.model_version = model_version;
        self.dim = dim;
        self.photo_ids.clear();
        self.id_to_slot.clear();
        self.vectors.clear();
    }

    fn matches(&self, model_id: &str, model_version: i64, dim: usize) -> bool {
        self.loaded
            && self.model_id == model_id
            && self.model_version == model_version
            && self.dim == dim
    }

    fn upsert(&mut self, photo_id: i64, vec: &[f32]) {
        if vec.len() != self.dim || self.dim == 0 {
            return;
        }
        if let Some(&slot) = self.id_to_slot.get(&photo_id) {
            let start = slot * self.dim;
            self.vectors[start..start + self.dim].copy_from_slice(vec);
        } else {
            let slot = self.photo_ids.len();
            self.photo_ids.push(photo_id);
            self.id_to_slot.insert(photo_id, slot);
            self.vectors.extend_from_slice(vec);
        }
    }

    fn remove(&mut self, photo_id: i64) {
        let Some(slot) = self.id_to_slot.remove(&photo_id) else {
            return;
        };
        let last_slot = self.photo_ids.len() - 1;
        let dim = self.dim;
        if slot != last_slot {
            let moved_id = self.photo_ids[last_slot];
            self.photo_ids[slot] = moved_id;
            self.id_to_slot.insert(moved_id, slot);
            let src_start = last_slot * dim;
            let dst_start = slot * dim;
            for i in 0..dim {
                self.vectors[dst_start + i] = self.vectors[src_start + i];
            }
        }
        self.photo_ids.pop();
        self.vectors.truncate(self.photo_ids.len() * dim);
    }
}

/// 基于 SQLite `photo_embeddings` + 进程内扁平向量的默认实现
pub struct SqliteMemoryVectorIndex {
    cache: RwLock<CachedMatrix>,
}

impl Default for SqliteMemoryVectorIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl SqliteMemoryVectorIndex {
    pub fn new() -> Self {
        Self {
            cache: RwLock::new(CachedMatrix::default()),
        }
    }

    /// 懒加载：仅当尚未加载或 `(model_id, model_version, dim)` 变化时才全量读取 SQLite
    pub async fn ensure_loaded(
        &self,
        pool: &SqlitePool,
        model_id: &str,
        model_version: i64,
        dim: usize,
    ) -> Result<usize> {
        if let Ok(guard) = self.cache.read() {
            if guard.matches(model_id, model_version, dim) {
                return Ok(guard.photo_ids.len());
            }
        }
        self.reload_from_db(pool, model_id, model_version, dim).await
    }

    /// 强制从 SQLite 重新加载指定 `(model_id, model_version, dim)` 的全部向量（严格拒绝旧版本混入）
    pub async fn reload_from_db(
        &self,
        pool: &SqlitePool,
        model_id: &str,
        model_version: i64,
        dim: usize,
    ) -> Result<usize> {
        let rows = sqlx::query(
            r#"SELECT e.photo_id, e.dtype, e.embedding
               FROM photo_embeddings e
               INNER JOIN photos p ON p.id = e.photo_id
               WHERE e.model_id = ?1
                 AND e.model_version = ?2
                 AND e.dim = ?3"#,
        )
        .bind(model_id)
        .bind(model_version)
        .bind(dim as i64)
        .fetch_all(pool)
        .await?;

        let mut photo_ids = Vec::with_capacity(rows.len());
        let mut id_to_slot = HashMap::with_capacity(rows.len());
        let mut vectors = Vec::with_capacity(rows.len() * dim);

        for row in rows {
            let photo_id: i64 = row.get("photo_id");
            let dtype: String = row.get("dtype");
            let blob: Vec<u8> = row.get("embedding");
            if dtype != "f32" {
                tracing::warn!(
                    "跳过不支持的向量 dtype={dtype} (photo_id={photo_id}, model_id={model_id})"
                );
                continue;
            }
            match decode_embedding_f32_le(&blob, dim) {
                Ok(vec) => {
                    let slot = photo_ids.len();
                    photo_ids.push(photo_id);
                    id_to_slot.insert(photo_id, slot);
                    vectors.extend_from_slice(&vec);
                }
                Err(e) => {
                    tracing::warn!("跳过损坏的向量记录 photo_id={photo_id}: {e:#}");
                }
            }
        }

        let count = photo_ids.len();
        if let Ok(mut guard) = self.cache.write() {
            guard.loaded = true;
            guard.model_id = model_id.to_string();
            guard.model_version = model_version;
            guard.dim = dim;
            guard.photo_ids = photo_ids;
            guard.id_to_slot = id_to_slot;
            guard.vectors = vectors;
        }
        Ok(count)
    }

    /// 边索引边热更新内存缓存（仅在缓存与当前模型版本一致时写入，避免跨版本混算）
    pub fn upsert_in_memory(
        &self,
        model_id: &str,
        model_version: i64,
        dim: usize,
        photo_id: i64,
        embedding: &[f32],
    ) {
        if let Ok(mut guard) = self.cache.write() {
            if !guard.loaded {
                // 尚未从 DB 加载时不做局部缓存，避免下次搜索误以为全库已加载
                return;
            }
            if guard.model_id != model_id || guard.model_version != model_version || guard.dim != dim
            {
                guard.reset_for(model_id, model_version, dim);
            }
            guard.upsert(photo_id, embedding);
        }
    }

    /// 删除照片后同步从内存索引中移除
    pub fn remove_photo_ids(&self, photo_ids: &[i64]) {
        if photo_ids.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.cache.write() {
            if !guard.loaded {
                return;
            }
            for &pid in photo_ids {
                guard.remove(pid);
            }
        }
    }

    /// 清空内存缓存（重建索引或切换模型版本时调用）
    pub fn clear_memory(&self) {
        if let Ok(mut guard) = self.cache.write() {
            *guard = CachedMatrix::default();
        }
    }
}

impl VectorIndex for SqliteMemoryVectorIndex {
    fn score_candidates(
        &self,
        model_id: &str,
        model_version: i64,
        query_vec: &[f32],
        candidate_ids: Option<&HashSet<i64>>,
    ) -> Vec<(i64, f32)> {
        if query_vec.is_empty() {
            return Vec::new();
        }
        let Ok(guard) = self.cache.read() else {
            return Vec::new();
        };
        if !guard.matches(model_id, model_version, query_vec.len()) {
            return Vec::new();
        }
        let dim = guard.dim;
        let mut scored: Vec<(i64, f32)> = Vec::new();

        match candidate_ids {
            Some(cands) => {
                if cands.is_empty() {
                    return Vec::new();
                }
                scored.reserve(cands.len());
                for &pid in cands {
                    if let Some(&slot) = guard.id_to_slot.get(&pid) {
                        let start = slot * dim;
                        let sim = dot_f32(query_vec, &guard.vectors[start..start + dim]);
                        if sim.is_finite() {
                            scored.push((pid, sim));
                        }
                    }
                }
            }
            None => {
                scored.reserve(guard.photo_ids.len());
                for (slot, &pid) in guard.photo_ids.iter().enumerate() {
                    let start = slot * dim;
                    let sim = dot_f32(query_vec, &guard.vectors[start..start + dim]);
                    if sim.is_finite() {
                        scored.push((pid, sim));
                    }
                }
            }
        }

        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.0.cmp(&a.0))
        });
        scored
    }

    fn search_top_k(
        &self,
        model_id: &str,
        model_version: i64,
        query_vec: &[f32],
        candidate_ids: Option<&HashSet<i64>>,
        min_sim: f32,
        top_k: usize,
    ) -> Vec<(i64, f32)> {
        if top_k == 0 {
            return Vec::new();
        }
        let mut scored = self.score_candidates(model_id, model_version, query_vec, candidate_ids);
        scored.retain(|(_, sim)| *sim >= min_sim);
        scored.truncate(top_k);
        scored
    }

    fn loaded_count(&self, model_id: &str, model_version: i64) -> usize {
        self.cache
            .read()
            .ok()
            .filter(|g| g.loaded && g.model_id == model_id && g.model_version == model_version)
            .map(|g| g.photo_ids.len())
            .unwrap_or(0)
    }
}

/// 批量事务写入 `photo_embeddings` 与 `semantic_scans`（逐批落库减少 WAL 锁争用）
pub async fn save_index_batch(
    pool: &SqlitePool,
    writes: &[PendingIndexWrite],
    vector_index: Option<&SqliteMemoryVectorIndex>,
) -> Result<()> {
    if writes.is_empty() {
        return Ok(());
    }
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;

    for item in writes {
        if item.status == "ok" {
            if let Some(vec) = &item.embedding {
                let blob = encode_embedding_f32_le(vec);
                sqlx::query(
                    r#"INSERT INTO photo_embeddings
                         (photo_id, model_id, model_version, dim, dtype, embedding, indexed_at)
                       VALUES (?1, ?2, ?3, ?4, 'f32', ?5, ?6)
                       ON CONFLICT(photo_id, model_id) DO UPDATE SET
                         model_version = excluded.model_version,
                         dim = excluded.dim,
                         dtype = excluded.dtype,
                         embedding = excluded.embedding,
                         indexed_at = excluded.indexed_at"#,
                )
                .bind(item.photo_id)
                .bind(&item.model_id)
                .bind(item.model_version)
                .bind(vec.len() as i64)
                .bind(&blob)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
            sqlx::query(
                r#"INSERT INTO semantic_scans
                     (photo_id, model_id, model_version, status, error, retry_count, input_source, indexed_at)
                   VALUES (?1, ?2, ?3, 'ok', NULL, 0, ?4, ?5)
                   ON CONFLICT(photo_id, model_id) DO UPDATE SET
                     model_version = excluded.model_version,
                     status = 'ok',
                     error = NULL,
                     retry_count = 0,
                     input_source = excluded.input_source,
                     indexed_at = excluded.indexed_at"#,
            )
            .bind(item.photo_id)
            .bind(&item.model_id)
            .bind(item.model_version)
            .bind(item.input_source.as_deref())
            .bind(now)
            .execute(&mut *tx)
            .await?;
        } else if item.status == "skipped" {
            sqlx::query(
                r#"INSERT INTO semantic_scans
                     (photo_id, model_id, model_version, status, error, retry_count, input_source, indexed_at)
                   VALUES (?1, ?2, ?3, 'skipped', ?4, 0, ?5, ?6)
                   ON CONFLICT(photo_id, model_id) DO UPDATE SET
                     model_version = excluded.model_version,
                     status = 'skipped',
                     error = excluded.error,
                     retry_count = 0,
                     input_source = excluded.input_source,
                     indexed_at = excluded.indexed_at"#,
            )
            .bind(item.photo_id)
            .bind(&item.model_id)
            .bind(item.model_version)
            .bind(item.error.as_deref())
            .bind(item.input_source.as_deref())
            .bind(now)
            .execute(&mut *tx)
            .await?;
        } else {
            // status == "failed"：同版本累加 retry_count，换版本则重置为 1
            sqlx::query(
                r#"INSERT INTO semantic_scans
                     (photo_id, model_id, model_version, status, error, retry_count, input_source, indexed_at)
                   VALUES (?1, ?2, ?3, 'failed', ?4, 1, ?5, ?6)
                   ON CONFLICT(photo_id, model_id) DO UPDATE SET
                     model_version = excluded.model_version,
                     status = 'failed',
                     error = excluded.error,
                     retry_count = CASE
                       WHEN semantic_scans.model_version = excluded.model_version THEN semantic_scans.retry_count + 1
                       ELSE 1
                     END,
                     input_source = excluded.input_source,
                     indexed_at = excluded.indexed_at"#,
            )
            .bind(item.photo_id)
            .bind(&item.model_id)
            .bind(item.model_version)
            .bind(item.error.as_deref())
            .bind(item.input_source.as_deref())
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
    }

    tx.commit().await?;

    // 事务提交成功后热更新内存向量索引
    if let Some(vi) = vector_index {
        for item in writes {
            if item.status == "ok" {
                if let Some(vec) = &item.embedding {
                    vi.upsert_in_memory(
                        &item.model_id,
                        item.model_version,
                        vec.len(),
                        item.photo_id,
                        vec,
                    );
                }
            }
        }
    }

    Ok(())
}

/// 重建索引时清理指定模型的全部向量与扫描状态
pub async fn clear_model_index(
    pool: &SqlitePool,
    model_id: &str,
    vector_index: Option<&SqliteMemoryVectorIndex>,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM photo_embeddings WHERE model_id = ?1")
        .bind(model_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM semantic_scans WHERE model_id = ?1")
        .bind(model_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if let Some(vi) = vector_index {
        vi.clear_memory();
    }
    Ok(())
}

/// 查询当前模型版本的语义索引统计（严格按 `model_id` 与 `model_version` 统计）
pub async fn query_semantic_stats(
    pool: &SqlitePool,
    model_id: &str,
    model_version: i64,
    max_retries: i64,
) -> Result<SemanticIndexStats> {
    let photo_total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM photos WHERE decode_status = 'ok'")
            .fetch_one(pool)
            .await?;

    let row = sqlx::query(
        r#"SELECT
             COALESCE(SUM(CASE WHEN s.status = 'ok' THEN 1 ELSE 0 END), 0) AS ok_cnt,
             COALESCE(SUM(CASE WHEN s.status = 'failed' THEN 1 ELSE 0 END), 0) AS failed_cnt,
             COALESCE(SUM(CASE WHEN s.status = 'skipped' THEN 1 ELSE 0 END), 0) AS skipped_cnt
           FROM semantic_scans s
           INNER JOIN photos p ON p.id = s.photo_id
           WHERE p.decode_status = 'ok'
             AND s.model_id = ?1
             AND s.model_version = ?2"#,
    )
    .bind(model_id)
    .bind(model_version)
    .fetch_one(pool)
    .await?;

    let photo_indexed: i64 = row.get("ok_cnt");
    let photo_failed: i64 = row.get("failed_cnt");
    let photo_skipped: i64 = row.get("skipped_cnt");

    let photo_pending: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)
           FROM photos p
           WHERE p.decode_status = 'ok'
             AND NOT EXISTS (
               SELECT 1 FROM semantic_scans s
               WHERE s.photo_id = p.id
                 AND s.model_id = ?1
                 AND s.model_version = ?2
                 AND (s.status IN ('ok', 'skipped') OR s.retry_count >= ?3)
             )"#,
    )
    .bind(model_id)
    .bind(model_version)
    .bind(max_retries)
    .fetch_one(pool)
    .await?;

    let embedding_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)
           FROM photo_embeddings e
           INNER JOIN photos p ON p.id = e.photo_id
           WHERE e.model_id = ?1
             AND e.model_version = ?2"#,
    )
    .bind(model_id)
    .bind(model_version)
    .fetch_one(pool)
    .await?;

    Ok(SemanticIndexStats {
        photo_total,
        photo_indexed,
        photo_pending,
        photo_failed,
        photo_skipped,
        embedding_count,
    })
}
