//! 智能搜索引擎（Phase S1：结构化 SQL 组合 + FTS5/LIKE 关键词兜底 + 空结果逐条件诊断）

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, Local};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::models::PhotoSummary;

use super::fts;
use super::indexer::{
    load_semantic_settings, SemanticIndexCoordinator, DEFAULT_HIGH_SIMILARITY,
    DEFAULT_LOW_CONFIDENCE_BEST_SIM, DEFAULT_MIN_SIMILARITY, DEFAULT_RELATIVE_MARGIN,
    DEFAULT_SEMANTIC_TOP_K, LOW_CONFIDENCE_FALLBACK_K,
};
use super::model_store::ModelReadyState;
use super::parser::{QueryParser, RuleQueryParser, SearchDictionary, LOCATION_TAG_PREFIX};
use super::types::{
    FacetCount, MatchReason, ParsedSearchQuery, PersonAlias, PersonFilter, RelaxHint, SearchHit,
    SearchRequest, SearchResponse, SearchSort, SearchSuggestions, SemanticConfidence,
    SemanticQueryStatus, StructuredFilters, TagFilter,
};
use super::vector_index::{
    classify_semantic_confidence, select_semantic_candidates, SemanticSelectionPolicy, VectorIndex,
};

const DEFAULT_SEARCH_LIMIT: i64 = 500;
const MAX_SEARCH_LIMIT: i64 = 2000;
const MAX_HISTORY_ENTRIES: i64 = 50;

pub struct SearchEngine {
    parser: Box<dyn QueryParser>,
    /// 供测试强制走 LIKE 降级路径（生产默认 false，由 FTS5 自检决定）
    pub force_like_fallback: bool,
}

impl Default for SearchEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchEngine {
    pub fn new() -> Self {
        Self {
            parser: Box::new(RuleQueryParser),
            force_like_fallback: false,
        }
    }

    pub fn with_parser(parser: Box<dyn QueryParser>) -> Self {
        Self {
            parser,
            force_like_fallback: false,
        }
    }

    pub fn with_force_like_fallback(mut self, force: bool) -> Self {
        self.force_like_fallback = force;
        self
    }

    /// 仅解析自然语言查询（不执行检索）
    pub async fn parse_query(
        &self,
        pool: &SqlitePool,
        raw_query: &str,
    ) -> anyhow::Result<ParsedSearchQuery> {
        let dict = SearchDictionary::load_from_db(pool).await?;
        Ok(self.parser.parse_now(raw_query, &dict))
    }

    /// 带固定参考时间的解析（便于确定性测试）
    pub async fn parse_query_at(
        &self,
        pool: &SqlitePool,
        raw_query: &str,
        now: DateTime<Local>,
    ) -> anyhow::Result<ParsedSearchQuery> {
        let dict = SearchDictionary::load_from_db(pool).await?;
        Ok(self.parser.parse(raw_query, &dict, now))
    }

    /// 执行搜索（纯结构化 + FTS5/LIKE，不启用语义通道；保留兼容旧调用与单测）
    pub async fn search(
        &self,
        pool: &SqlitePool,
        req: &SearchRequest,
    ) -> anyhow::Result<SearchResponse> {
        self.search_with_semantic_at(pool, req, None, Local::now())
            .await
    }

    /// 执行混合搜索（结构化硬过滤 + FTS5/LIKE 关键词 + Chinese-CLIP 语义向量召回与融合重排）
    pub async fn search_with_semantic(
        &self,
        pool: &SqlitePool,
        req: &SearchRequest,
        semantic: Option<&SemanticIndexCoordinator>,
    ) -> anyhow::Result<SearchResponse> {
        self.search_with_semantic_at(pool, req, semantic, Local::now())
            .await
    }

    /// 带固定参考时间的搜索执行（便于单元测试）
    pub async fn search_at(
        &self,
        pool: &SqlitePool,
        req: &SearchRequest,
        now: DateTime<Local>,
    ) -> anyhow::Result<SearchResponse> {
        self.search_with_semantic_at(pool, req, None, now).await
    }

    /// 带固定参考时间与可选语义协调器的混合搜索执行
    pub async fn search_with_semantic_at(
        &self,
        pool: &SqlitePool,
        req: &SearchRequest,
        semantic: Option<&SemanticIndexCoordinator>,
        now: DateTime<Local>,
    ) -> anyhow::Result<SearchResponse> {
        let started = Instant::now();
        let dict = SearchDictionary::load_from_db(pool).await?;

        // 1. 解析或采用用户编辑后的条件
        let parsed = if let Some(edited_filters) = &req.filters {
            let base = if !req.query.trim().is_empty() {
                self.parser.parse(&req.query, &dict, now)
            } else {
                ParsedSearchQuery::default()
            };
            let cleaned_sem = req
                .semantic_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            ParsedSearchQuery {
                raw_query: req.query.clone(),
                normalized_query: base.normalized_query,
                filters: edited_filters.clone(),
                semantic_text: cleaned_sem,
                unresolved_aliases: base.unresolved_aliases,
                spans: base.spans,
            }
        } else {
            self.parser.parse(&req.query, &dict, now)
        };

        let filters = &parsed.filters;
        let semantic_text = parsed
            .semantic_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let fts_enabled = !self.force_like_fallback && fts::fts_table_exists(pool).await;

        // 若搜索历史需要落库且原始词非空，静默记录（失败不影响搜索结果）
        if req.record_history && !req.query.trim().is_empty() {
            if let Err(e) = record_search_history(pool, req.query.trim()).await {
                tracing::warn!("记录搜索历史失败（不影响搜索）: {e:#}");
            }
        }

        // 若没有任何有效条件且没有关键词，直接返回空结果
        if filters.is_empty() && semantic_text.is_none() {
            return Ok(SearchResponse {
                parsed,
                items: Vec::new(),
                total: 0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                fts_enabled,
                semantic_status: SemanticQueryStatus::NotNeeded,
                semantic_low_confidence: false,
                semantic_low_confidence_reason: None,
                facet_counts: Vec::new(),
                relax_hints: Vec::new(),
            });
        }

        // 2. 阶段 1：结构化硬条件过滤
        let structured_ids: Option<HashSet<i64>> = if !filters.is_empty() {
            let ids = query_matching_photo_ids(pool, filters).await?;
            Some(ids.into_iter().collect())
        } else {
            None
        };
        let hard_filter_empty = structured_ids.as_ref().is_some_and(|s| s.is_empty());

        // 3. 阶段 2A：关键词通道（FTS5 / LIKE）
        let (keyword_scores, keyword_channel): (Option<HashMap<i64, f32>>, String) =
            if let Some(kw) = semantic_text {
                if hard_filter_empty {
                    (Some(HashMap::new()), "skipped".into())
                } else {
                    let (map, ch) =
                        fts::search_keywords(pool, kw, self.force_like_fallback).await?;
                    (Some(map), ch)
                }
            } else {
                (None, "none".into())
            };

        let has_keyword_hits = keyword_scores.as_ref().is_some_and(|kw_map| {
            kw_map.keys().any(|pid| {
                structured_ids
                    .as_ref()
                    .map(|s| s.contains(pid))
                    .unwrap_or(true)
            })
        });

        // 4. 阶段 2B：跨模态语义向量通道（结构化预过滤缩小候选集 → 候选集内算余弦 + Top-K/相对 margin + 空结果降级）
        struct SemanticChannelOutcome {
            status: SemanticQueryStatus,
            /// photo_id -> (cosine_sim, 1-based rank in semantic channel)
            scores: HashMap<i64, (f32, usize)>,
            model_id: String,
            model_version: i64,
            min_sim: f32,
            relative_margin: f32,
            top_k: usize,
            high_sim: f32,
            used: bool,
            low_confidence: bool,
            low_confidence_reason: Option<String>,
            /// 全库语义诊断用查询向量（仅在空结果诊断时按需使用）
            query_vec: Option<Vec<f32>>,
        }

        let sem_outcome = if let Some(kw) = semantic_text {
            match semantic {
                None => SemanticChannelOutcome {
                    status: SemanticQueryStatus::ModelMissing,
                    scores: HashMap::new(),
                    model_id: String::new(),
                    model_version: 0,
                    min_sim: DEFAULT_MIN_SIMILARITY,
                    relative_margin: DEFAULT_RELATIVE_MARGIN,
                    top_k: DEFAULT_SEMANTIC_TOP_K,
                    high_sim: DEFAULT_HIGH_SIMILARITY,
                    used: false,
                    low_confidence: false,
                    low_confidence_reason: None,
                    query_vec: None,
                },
                Some(coord) => {
                    let settings = load_semantic_settings(pool).await;
                    if !settings.enabled {
                        SemanticChannelOutcome {
                            status: SemanticQueryStatus::Disabled,
                            scores: HashMap::new(),
                            model_id: coord.active_model_id(),
                            model_version: coord.active_model_version(),
                            min_sim: settings.min_similarity,
                            relative_margin: settings.relative_margin,
                            top_k: settings.top_k,
                            high_sim: settings.high_similarity,
                            used: false,
                            low_confidence: false,
                            low_confidence_reason: None,
                            query_vec: None,
                        }
                    } else {
                        let resolution = coord.model_resolution();
                        match resolution.state {
                            ModelReadyState::Missing => SemanticChannelOutcome {
                                status: SemanticQueryStatus::ModelMissing,
                                scores: HashMap::new(),
                                model_id: coord.active_model_id(),
                                model_version: coord.active_model_version(),
                                min_sim: settings.min_similarity,
                                relative_margin: settings.relative_margin,
                                top_k: settings.top_k,
                                high_sim: settings.high_similarity,
                                used: false,
                                low_confidence: false,
                                low_confidence_reason: None,
                                query_vec: None,
                            },
                            ModelReadyState::Corrupted => SemanticChannelOutcome {
                                status: SemanticQueryStatus::ModelCorrupted {
                                    reason: resolution
                                        .error
                                        .unwrap_or_else(|| "模型文件缺失或损坏".into()),
                                },
                                scores: HashMap::new(),
                                model_id: coord.active_model_id(),
                                model_version: coord.active_model_version(),
                                min_sim: settings.min_similarity,
                                relative_margin: settings.relative_margin,
                                top_k: settings.top_k,
                                high_sim: settings.high_similarity,
                                used: false,
                                low_confidence: false,
                                low_confidence_reason: None,
                                query_vec: None,
                            },
                            ModelReadyState::Ready => match coord.get_or_create_encoder() {
                                Err(e) => SemanticChannelOutcome {
                                    status: SemanticQueryStatus::Error {
                                        message: format!("{e:#}"),
                                    },
                                    scores: HashMap::new(),
                                    model_id: coord.active_model_id(),
                                    model_version: coord.active_model_version(),
                                    min_sim: settings.min_similarity,
                                    relative_margin: settings.relative_margin,
                                    top_k: settings.top_k,
                                    high_sim: settings.high_similarity,
                                    used: false,
                                    low_confidence: false,
                                    low_confidence_reason: None,
                                    query_vec: None,
                                },
                                Ok(encoder) => {
                                    let model_id = encoder.model_id().to_string();
                                    let model_version = encoder.model_version();
                                    let dim = encoder.dim();

                                    let load_res = coord
                                        .vector_index()
                                        .ensure_loaded(pool, &model_id, model_version, dim)
                                        .await;

                                    let total_ok: usize = sqlx::query_scalar::<_, i64>(
                                        "SELECT COUNT(*) FROM photos WHERE decode_status = 'ok'",
                                    )
                                    .fetch_one(pool)
                                    .await
                                    .unwrap_or(0)
                                    .max(0)
                                        as usize;

                                    match load_res {
                                        Err(e) => SemanticChannelOutcome {
                                            status: SemanticQueryStatus::Error {
                                                message: format!("加载向量缓存失败: {e:#}"),
                                            },
                                            scores: HashMap::new(),
                                            model_id,
                                            model_version,
                                            min_sim: settings.min_similarity,
                                            relative_margin: settings.relative_margin,
                                            top_k: settings.top_k,
                                            high_sim: settings.high_similarity,
                                            used: false,
                                            low_confidence: false,
                                            low_confidence_reason: None,
                                            query_vec: None,
                                        },
                                        Ok(0) => SemanticChannelOutcome {
                                            status: SemanticQueryStatus::NotIndexed {
                                                total: total_ok,
                                            },
                                            scores: HashMap::new(),
                                            model_id,
                                            model_version,
                                            min_sim: settings.min_similarity,
                                            relative_margin: settings.relative_margin,
                                            top_k: settings.top_k,
                                            high_sim: settings.high_similarity,
                                            used: false,
                                            low_confidence: false,
                                            low_confidence_reason: None,
                                            query_vec: None,
                                        },
                                        Ok(indexed_count) => {
                                            let status = if total_ok > 0 && indexed_count >= total_ok {
                                                SemanticQueryStatus::Used {
                                                    model_id: model_id.clone(),
                                                    indexed: indexed_count,
                                                    total: total_ok,
                                                }
                                            } else {
                                                SemanticQueryStatus::PartialIndexed {
                                                    model_id: model_id.clone(),
                                                    indexed: indexed_count,
                                                    total: total_ok,
                                                }
                                            };

                                            if hard_filter_empty {
                                                // 仍按需编码查询向量以供空结果放宽诊断统计全库语义命中数
                                                let kw_owned = kw.to_string();
                                                let enc_clone = encoder.clone();
                                                let qvec = tokio::task::spawn_blocking(move || {
                                                    enc_clone.encode_text(&kw_owned)
                                                })
                                                .await
                                                .ok()
                                                .and_then(|r| r.ok());
                                                SemanticChannelOutcome {
                                                    status,
                                                    scores: HashMap::new(),
                                                    model_id,
                                                    model_version,
                                                    min_sim: settings.min_similarity,
                                                    relative_margin: settings.relative_margin,
                                                    top_k: settings.top_k,
                                                    high_sim: settings.high_similarity,
                                                    used: true,
                                                    low_confidence: false,
                                                    low_confidence_reason: None,
                                                    query_vec: qvec,
                                                }
                                            } else {
                                                let kw_owned = kw.to_string();
                                                let enc_clone = encoder.clone();
                                                let encode_res = tokio::task::spawn_blocking(move || {
                                                    enc_clone.encode_text(&kw_owned)
                                                })
                                                .await;

                                                match encode_res {
                                                    Ok(Ok(qvec)) => {
                                                        let raw_scored = coord
                                                            .vector_index()
                                                            .score_candidates(
                                                                &model_id,
                                                                model_version,
                                                                &qvec,
                                                                structured_ids.as_ref(),
                                                            );
                                                        let policy = SemanticSelectionPolicy {
                                                            min_similarity: settings.min_similarity,
                                                            relative_margin: settings.relative_margin,
                                                            top_k: settings.top_k,
                                                            fallback_top_k: LOW_CONFIDENCE_FALLBACK_K,
                                                            low_confidence_best_sim:
                                                                DEFAULT_LOW_CONFIDENCE_BEST_SIM,
                                                            has_structured_filter: !filters.is_empty(),
                                                            has_keyword_hits,
                                                        };
                                                        let selection = select_semantic_candidates(
                                                            raw_scored,
                                                            &policy,
                                                        );
                                                        let scores: HashMap<i64, (f32, usize)> =
                                                            selection
                                                                .hits
                                                                .into_iter()
                                                                .enumerate()
                                                                .map(|(idx, (pid, sim))| {
                                                                    (pid, (sim, idx + 1))
                                                                })
                                                                .collect();
                                                        SemanticChannelOutcome {
                                                            status,
                                                            scores,
                                                            model_id,
                                                            model_version,
                                                            min_sim: settings.min_similarity,
                                                            relative_margin: settings.relative_margin,
                                                            top_k: settings.top_k,
                                                            high_sim: settings.high_similarity,
                                                            used: true,
                                                            low_confidence: selection.low_confidence,
                                                            low_confidence_reason: selection
                                                                .low_confidence_reason,
                                                            query_vec: Some(qvec),
                                                        }
                                                    }
                                                    Ok(Err(e)) => {
                                                        tracing::warn!(
                                                            "语义文本编码失败（自动降级关键词检索）: {e:#}"
                                                        );
                                                        SemanticChannelOutcome {
                                                            status: SemanticQueryStatus::Error {
                                                                message: format!("{e:#}"),
                                                            },
                                                            scores: HashMap::new(),
                                                            model_id,
                                                            model_version,
                                                            min_sim: settings.min_similarity,
                                                            relative_margin: settings.relative_margin,
                                                            top_k: settings.top_k,
                                                            high_sim: settings.high_similarity,
                                                            used: false,
                                                            low_confidence: false,
                                                            low_confidence_reason: None,
                                                            query_vec: None,
                                                        }
                                                    }
                                                    Err(e) => {
                                                        tracing::warn!(
                                                            "语义文本编码线程异常（自动降级关键词检索）: {e}"
                                                        );
                                                        SemanticChannelOutcome {
                                                            status: SemanticQueryStatus::Error {
                                                                message: format!("编码线程异常: {e}"),
                                                            },
                                                            scores: HashMap::new(),
                                                            model_id,
                                                            model_version,
                                                            min_sim: settings.min_similarity,
                                                            relative_margin: settings.relative_margin,
                                                            top_k: settings.top_k,
                                                            high_sim: settings.high_similarity,
                                                            used: false,
                                                            low_confidence: false,
                                                            low_confidence_reason: None,
                                                            query_vec: None,
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            },
                        }
                    }
                }
            }
        } else {
            SemanticChannelOutcome {
                status: SemanticQueryStatus::NotNeeded,
                scores: HashMap::new(),
                model_id: String::new(),
                model_version: 0,
                min_sim: DEFAULT_MIN_SIMILARITY,
                relative_margin: DEFAULT_RELATIVE_MARGIN,
                top_k: DEFAULT_SEMANTIC_TOP_K,
                high_sim: DEFAULT_HIGH_SIMILARITY,
                used: false,
                low_confidence: false,
                low_confidence_reason: None,
                query_vec: None,
            }
        };

        let semantic_status = sem_outcome.status.clone();
        let semantic_low_confidence = sem_outcome.low_confidence;
        let semantic_low_confidence_reason = sem_outcome.low_confidence_reason.clone();

        // 5. 阶段 3：混合融合打分（Hard Filter 交集 + 语义/关键词并集 + 精确手打标签加权）
        struct CandidateEntry {
            final_score: f32,
            semantic_cos: Option<f32>,
            semantic_rank: Option<usize>,
            keyword_hit: bool,
        }

        let exact_tag_ids: HashSet<i64> = if let Some(kw) = semantic_text {
            if sem_outcome.used && !hard_filter_empty {
                fetch_exact_tag_photo_ids(pool, kw)
                    .await
                    .unwrap_or_default()
            } else {
                HashSet::new()
            }
        } else {
            HashSet::new()
        };

        let mut candidates: HashMap<i64, CandidateEntry> = HashMap::new();
        if semantic_text.is_some() {
            // 关键词命中（若存在结构化过滤则先取交集）
            if let Some(kw_map) = &keyword_scores {
                for (&pid, &lex) in kw_map {
                    if let Some(s_ids) = &structured_ids {
                        if !s_ids.contains(&pid) {
                            continue;
                        }
                    }
                    let score = if sem_outcome.used {
                        let bonus = if exact_tag_ids.contains(&pid) { 0.25 } else { 0.0 };
                        0.28 * lex.clamp(0.0, 1.0) + bonus
                    } else {
                        lex
                    };
                    candidates.insert(
                        pid,
                        CandidateEntry {
                            final_score: score,
                            semantic_cos: None,
                            semantic_rank: None,
                            keyword_hit: true,
                        },
                    );
                }
            }

            // 语义命中（score_candidates 已在 structured_ids 内预过滤）
            if sem_outcome.used {
                let denom = (sem_outcome.high_sim - sem_outcome.min_sim).max(0.05);
                for (&pid, &(cos_sim, rank)) in &sem_outcome.scores {
                    let norm_sem = ((cos_sim - sem_outcome.min_sim) / denom).clamp(0.0, 1.0);
                    let bonus = if exact_tag_ids.contains(&pid) { 0.25 } else { 0.0 };
                    candidates
                        .entry(pid)
                        .and_modify(|e| {
                            let lex = keyword_scores
                                .as_ref()
                                .and_then(|m| m.get(&pid).copied())
                                .unwrap_or(0.0)
                                .clamp(0.0, 1.0);
                            e.final_score = 0.72 * norm_sem + 0.28 * lex + bonus;
                            e.semantic_cos = Some(cos_sim);
                            e.semantic_rank = Some(rank);
                        })
                        .or_insert_with(|| CandidateEntry {
                            final_score: 0.72 * norm_sem + bonus,
                            semantic_cos: Some(cos_sim),
                            semantic_rank: Some(rank),
                            keyword_hit: false,
                        });
                }
            }
        } else if let Some(s_ids) = &structured_ids {
            for &pid in s_ids {
                candidates.insert(
                    pid,
                    CandidateEntry {
                        final_score: 1.0,
                        semantic_cos: None,
                        semantic_rank: None,
                        keyword_hit: false,
                    },
                );
            }
        }

        let total = candidates.len();

        // 6. 若结果为空，执行逐条件诊断与一键放宽建议
        if total == 0 {
            // 若开启了语义通道且有编码好的查询向量，把全库语义命中集也纳入诊断
            let full_sem_ids: Option<HashSet<i64>> = match (semantic, sem_outcome.query_vec.as_ref())
            {
                (Some(coord), Some(qvec)) if sem_outcome.used => {
                    let full_raw = coord.vector_index().score_candidates(
                        &sem_outcome.model_id,
                        sem_outcome.model_version,
                        qvec,
                        None,
                    );
                    let diag_policy = SemanticSelectionPolicy {
                        min_similarity: sem_outcome.min_sim,
                        relative_margin: sem_outcome.relative_margin,
                        top_k: sem_outcome.top_k,
                        fallback_top_k: LOW_CONFIDENCE_FALLBACK_K,
                        low_confidence_best_sim: DEFAULT_LOW_CONFIDENCE_BEST_SIM,
                        has_structured_filter: false,
                        has_keyword_hits: false,
                    };
                    let full_sel = select_semantic_candidates(full_raw, &diag_policy);
                    Some(full_sel.hits.into_iter().map(|(pid, _)| pid).collect())
                }
                _ => None,
            };

            let (facet_counts, relax_hints) = diagnose_empty_result(
                pool,
                filters,
                semantic_text,
                self.force_like_fallback,
                full_sem_ids.as_ref(),
            )
            .await
            .unwrap_or_default();
            return Ok(SearchResponse {
                parsed,
                items: Vec::new(),
                total: 0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                fts_enabled,
                semantic_status,
                semantic_low_confidence: false,
                semantic_low_confidence_reason: None,
                facet_counts,
                relax_hints,
            });
        }

        // 7. 拉取照片摘要并排序分页
        let ids_vec: Vec<i64> = candidates.keys().copied().collect();
        let summaries = fetch_photo_summaries_by_ids(pool, &ids_vec).await?;

        // 若有合影条件，查询每张图的实际人脸数用于可追溯原因
        let face_counts: HashMap<i64, i64> = if filters.min_faces.is_some() {
            fetch_face_counts(pool, &ids_vec).await.unwrap_or_default()
        } else {
            HashMap::new()
        };

        let mut scored_hits: Vec<(SearchHit, f32)> = summaries
            .into_iter()
            .map(|photo| {
                let entry = candidates.get(&photo.id);
                let score = entry.map(|e| e.final_score).unwrap_or(1.0);
                let sem_cos = entry.and_then(|e| e.semantic_cos);
                let sem_rank = entry.and_then(|e| e.semantic_rank);
                let kw_hit = entry.map(|e| e.keyword_hit).unwrap_or(false);
                let sem_reason_info = sem_cos.map(|c| {
                    let conf = classify_semantic_confidence(c, semantic_low_confidence);
                    SemanticReasonInfo {
                        score: c,
                        model_id: sem_outcome.model_id.as_str(),
                        model_version: sem_outcome.model_version,
                        confidence: conf,
                        low_confidence: semantic_low_confidence,
                        rank: sem_rank,
                    }
                });
                let reasons = build_match_reasons(
                    filters,
                    if kw_hit { semantic_text } else { None },
                    &keyword_channel,
                    sem_reason_info,
                    face_counts.get(&photo.id).copied(),
                );
                (
                    SearchHit {
                        photo,
                        score,
                        match_reasons: reasons,
                    },
                    sem_cos.unwrap_or(-1.0),
                )
            })
            .collect();

        // 排序（相关度优先时：融合分降序 → 原始余弦相似度降序 → 拍摄时间降序）
        match req.sort {
            SearchSort::Relevance if semantic_text.is_some() => {
                scored_hits.sort_by(|a, b| {
                    b.0.score
                        .partial_cmp(&a.0.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| {
                            b.1.partial_cmp(&a.1)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| compare_taken_desc(&a.0.photo, &b.0.photo))
                });
            }
            SearchSort::TakenAsc => {
                scored_hits.sort_by(|a, b| compare_taken_asc(&a.0.photo, &b.0.photo));
            }
            SearchSort::Relevance | SearchSort::TakenDesc => {
                scored_hits.sort_by(|a, b| compare_taken_desc(&a.0.photo, &b.0.photo));
            }
        }

        // 分页切片
        let offset = req.offset.unwrap_or(0).max(0) as usize;
        let limit = req
            .limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT) as usize;
        let paged: Vec<SearchHit> = scored_hits
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(h, _)| h)
            .collect();

        Ok(SearchResponse {
            parsed,
            items: paged,
            total,
            elapsed_ms: started.elapsed().as_millis() as u64,
            fts_enabled,
            semantic_status,
            semantic_low_confidence,
            semantic_low_confidence_reason,
            facet_counts: Vec::new(),
            relax_hints: Vec::new(),
        })
    }
}

fn compare_taken_desc(a: &PhotoSummary, b: &PhotoSummary) -> std::cmp::Ordering {
    match (a.taken_at, b.taken_at) {
        (Some(ta), Some(tb)) if ta != tb => tb.cmp(&ta),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        _ => b.id.cmp(&a.id),
    }
}

fn compare_taken_asc(a: &PhotoSummary, b: &PhotoSummary) -> std::cmp::Ordering {
    match (a.taken_at, b.taken_at) {
        (Some(ta), Some(tb)) if ta != tb => ta.cmp(&tb),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        _ => a.id.cmp(&b.id),
    }
}

struct SemanticReasonInfo<'a> {
    score: f32,
    model_id: &'a str,
    model_version: i64,
    confidence: SemanticConfidence,
    low_confidence: bool,
    rank: Option<usize>,
}

fn build_match_reasons(
    filters: &StructuredFilters,
    keyword_text: Option<&str>,
    keyword_channel: &str,
    semantic_match: Option<SemanticReasonInfo<'_>>,
    face_count: Option<i64>,
) -> Vec<MatchReason> {
    let mut reasons = Vec::new();
    if let Some(dr) = &filters.date_range {
        reasons.push(MatchReason::DateMatch {
            label: dr.label.clone(),
        });
    }
    for pl in &filters.places {
        reasons.push(MatchReason::PlaceMatch {
            label: pl.term.clone(),
        });
    }
    for person in &filters.people {
        let label = match &person.matched_alias {
            Some(alias) => format!("{}（{}）", person.display_name, alias),
            None => person.display_name.clone(),
        };
        reasons.push(MatchReason::PersonMatch { name: label });
    }
    if let Some(min_f) = filters.min_faces {
        reasons.push(MatchReason::GroupPhotoMatch {
            face_count: face_count.unwrap_or(min_f),
        });
    }
    for tag in &filters.tags {
        reasons.push(MatchReason::TagMatch {
            name: tag.name.clone(),
        });
    }
    if filters.is_favorite == Some(true) {
        reasons.push(MatchReason::FavoriteMatch);
    }
    if let Some(ori) = &filters.orientation {
        let label = if ori == "landscape" { "横向" } else { "竖向" };
        reasons.push(MatchReason::OrientationMatch {
            label: label.to_string(),
        });
    }
    if let Some(cam) = &filters.camera {
        reasons.push(MatchReason::CameraMatch {
            label: cam.label.clone(),
        });
    }
    if let Some(info) = semantic_match {
        reasons.push(MatchReason::Semantic {
            score: info.score,
            model_id: info.model_id.to_string(),
            model_version: info.model_version,
            confidence: info.confidence,
            low_confidence: info.low_confidence,
            rank: info.rank,
        });
    }
    if let Some(kw) = keyword_text {
        reasons.push(MatchReason::KeywordMatch {
            query: kw.to_string(),
            channel: keyword_channel.to_string(),
        });
    }
    reasons
}

async fn fetch_exact_tag_photo_ids(
    pool: &SqlitePool,
    keyword: &str,
) -> anyhow::Result<HashSet<i64>> {
    let lower = keyword.trim().to_lowercase();
    if lower.is_empty() {
        return Ok(HashSet::new());
    }
    let rows = sqlx::query(
        r#"SELECT DISTINCT pt.photo_id
           FROM photo_tags pt
           INNER JOIN tags t ON t.id = pt.tag_id
           WHERE LOWER(t.name) = ?1"#,
    )
    .bind(lower)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.get::<i64, _>("photo_id")).collect())
}

/// 将 `StructuredFilters` 编译为参数化 WHERE 子句并返回全部匹配 photo_id
async fn query_matching_photo_ids(
    pool: &SqlitePool,
    filters: &StructuredFilters,
) -> anyhow::Result<Vec<i64>> {
    let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new("SELECT p.id FROM photos p WHERE 1=1");
    append_structured_filters(&mut qb, filters);
    let rows = qb.build().fetch_all(pool).await?;
    Ok(rows.into_iter().map(|r| r.get::<i64, _>("id")).collect())
}

fn append_structured_filters<'a>(
    qb: &mut QueryBuilder<'a, Sqlite>,
    filters: &'a StructuredFilters,
) {
    if let Some(dr) = &filters.date_range {
        qb.push(" AND p.taken_at IS NOT NULL AND p.taken_at >= ");
        qb.push_bind(dr.start);
        qb.push(" AND p.taken_at <= ");
        qb.push_bind(dr.end);
    }

    for place in &filters.places {
        if !place.known_in_library && place.matched_tag_names.is_empty() {
            // 未知地点显式置空，便于触发空结果诊断与放宽提示
            qb.push(" AND 1 = 0");
        } else if !place.matched_tag_names.is_empty() {
            qb.push(" AND EXISTS (SELECT 1 FROM photo_tags pt INNER JOIN tags t ON t.id = pt.tag_id WHERE pt.photo_id = p.id AND t.name IN (");
            let mut sep = qb.separated(", ");
            for tag_name in &place.matched_tag_names {
                sep.push_bind(tag_name.as_str());
            }
            qb.push("))");
        } else {
            let pat = format!("{LOCATION_TAG_PREFIX}%{}%", place.term);
            qb.push(" AND EXISTS (SELECT 1 FROM photo_tags pt INNER JOIN tags t ON t.id = pt.tag_id WHERE pt.photo_id = p.id AND t.name LIKE ");
            qb.push_bind(pat);
            qb.push(")");
        }
    }

    for person in &filters.people {
        qb.push(" AND EXISTS (SELECT 1 FROM faces f WHERE f.photo_id = p.id AND f.person_id = ");
        qb.push_bind(person.person_id);
        qb.push(")");
    }

    if let Some(min_faces) = filters.min_faces {
        qb.push(" AND (SELECT COUNT(*) FROM faces f WHERE f.photo_id = p.id) >= ");
        qb.push_bind(min_faces);
    }

    for tag in &filters.tags {
        if tag.tag_id > 0 {
            qb.push(" AND EXISTS (SELECT 1 FROM photo_tags pt WHERE pt.photo_id = p.id AND pt.tag_id = ");
            qb.push_bind(tag.tag_id);
            qb.push(")");
        } else {
            qb.push(" AND EXISTS (SELECT 1 FROM photo_tags pt INNER JOIN tags t ON t.id = pt.tag_id WHERE pt.photo_id = p.id AND t.name = ");
            qb.push_bind(tag.name.as_str());
            qb.push(")");
        }
    }

    if let Some(ori) = &filters.orientation {
        if ori == "landscape" {
            qb.push(
                " AND ((p.width IS NOT NULL AND p.height IS NOT NULL AND p.width > p.height) OR EXISTS (SELECT 1 FROM photo_tags pt INNER JOIN tags t ON t.id = pt.tag_id WHERE pt.photo_id = p.id AND t.name = '横向'))",
            );
        } else if ori == "portrait" {
            qb.push(
                " AND ((p.width IS NOT NULL AND p.height IS NOT NULL AND p.height > p.width) OR EXISTS (SELECT 1 FROM photo_tags pt INNER JOIN tags t ON t.id = pt.tag_id WHERE pt.photo_id = p.id AND t.name = '竖向'))",
            );
        }
    }

    if let Some(fav) = filters.is_favorite {
        if fav {
            qb.push(" AND EXISTS (SELECT 1 FROM favorites fav WHERE fav.photo_id = p.id)");
        } else {
            qb.push(" AND NOT EXISTS (SELECT 1 FROM favorites fav WHERE fav.photo_id = p.id)");
        }
    }

    if let Some(cam) = &filters.camera {
        let lower_q = cam.query.trim().to_lowercase();
        let pat = format!("%{lower_q}%");
        let tag_pat = format!("相机:%{lower_q}%");
        qb.push(" AND (LOWER(COALESCE(p.camera_make, '')) LIKE ");
        qb.push_bind(pat.clone());
        qb.push(" OR LOWER(COALESCE(p.camera_model, '')) LIKE ");
        qb.push_bind(pat.clone());
        qb.push(" OR LOWER(COALESCE(p.camera_make, '') || ' ' || COALESCE(p.camera_model, '')) LIKE ");
        qb.push_bind(pat);
        qb.push(" OR EXISTS (SELECT 1 FROM photo_tags pt INNER JOIN tags t ON t.id = pt.tag_id WHERE pt.photo_id = p.id AND LOWER(t.name) LIKE ");
        qb.push_bind(tag_pat);
        qb.push("))");
    }
}

async fn fetch_photo_summaries_by_ids(
    pool: &SqlitePool,
    ids: &[i64],
) -> anyhow::Result<Vec<PhotoSummary>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(400) {
        let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            r#"SELECT p.*,
                      EXISTS(SELECT 1 FROM favorites f WHERE f.photo_id = p.id) AS is_favorite
               FROM photos p
               WHERE p.id IN ("#,
        );
        let mut sep = qb.separated(", ");
        for &id in chunk {
            sep.push_bind(id);
        }
        qb.push(")");
        let rows = qb.build().fetch_all(pool).await?;
        for r in rows {
            out.push(PhotoSummary {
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
            });
        }
    }
    Ok(out)
}

async fn fetch_face_counts(pool: &SqlitePool, ids: &[i64]) -> anyhow::Result<HashMap<i64, i64>> {
    let mut counts = HashMap::new();
    for chunk in ids.chunks(400) {
        let mut qb: QueryBuilder<'_, Sqlite> =
            QueryBuilder::new("SELECT photo_id, COUNT(*) AS c FROM faces WHERE photo_id IN (");
        let mut sep = qb.separated(", ");
        for &id in chunk {
            sep.push_bind(id);
        }
        qb.push(") GROUP BY photo_id");
        let rows = qb.build().fetch_all(pool).await?;
        for r in rows {
            counts.insert(r.get::<i64, _>("photo_id"), r.get::<i64, _>("c"));
        }
    }
    Ok(counts)
}

/// 空结果逐条件诊断：统计每个单项条件的独立命中数与移除该条件后的命中数
async fn diagnose_empty_result(
    pool: &SqlitePool,
    filters: &StructuredFilters,
    semantic_text: Option<&str>,
    force_like_fallback: bool,
    full_semantic_ids: Option<&HashSet<i64>>,
) -> anyhow::Result<(Vec<FacetCount>, Vec<RelaxHint>)> {
    let mut facets: Vec<FacetCount> = Vec::new();
    let mut hints: Vec<RelaxHint> = Vec::new();

    // 预计算关键词 + 语义并集命中集（若有）
    let kw_ids: Option<HashSet<i64>> = if let Some(kw) = semantic_text {
        let (map, _) = fts::search_keywords(pool, kw, force_like_fallback).await?;
        let mut set: HashSet<i64> = map.into_keys().collect();
        if let Some(sem_ids) = full_semantic_ids {
            set.extend(sem_ids.iter().copied());
        }
        Some(set)
    } else {
        None
    };

    let count_combined = |s_ids: Option<HashSet<i64>>, kw: &Option<HashSet<i64>>| -> i64 {
        match (s_ids, kw) {
            (Some(s), Some(k)) => s.intersection(k).count() as i64,
            (Some(s), None) => s.len() as i64,
            (None, Some(k)) => k.len() as i64,
            (None, None) => 0,
        }
    };

    // 1. 时间条件
    if let Some(dr) = &filters.date_range {
        let only = StructuredFilters {
            date_range: Some(dr.clone()),
            ..Default::default()
        };
        let indiv = query_matching_photo_ids(pool, &only).await?.len() as i64;
        let mut without = filters.clone();
        without.date_range = None;
        let without_ids = if without.is_empty() {
            None
        } else {
            Some(query_matching_photo_ids(pool, &without).await?.into_iter().collect())
        };
        let without_cnt = count_combined(without_ids, &kw_ids);
        let label = format!("时间: {}", dr.label);
        facets.push(FacetCount {
            kind: "date".into(),
            key: "date".into(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "date".into(),
                key: "date".into(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    // 2. 地点条件
    for pl in &filters.places {
        let only = StructuredFilters {
            places: vec![pl.clone()],
            ..Default::default()
        };
        let indiv = query_matching_photo_ids(pool, &only).await?.len() as i64;
        let mut without = filters.clone();
        without.places.retain(|p| p.term != pl.term);
        let without_ids = if without.is_empty() {
            None
        } else {
            Some(query_matching_photo_ids(pool, &without).await?.into_iter().collect())
        };
        let without_cnt = count_combined(without_ids, &kw_ids);
        let label = format!("地点: {}", pl.term);
        facets.push(FacetCount {
            kind: "place".into(),
            key: pl.term.clone(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if !pl.known_in_library {
            let suggestion = if without_cnt > 0 {
                format!(
                    "照片库中暂无「{}」的 GPS 地点记录，移除地点后可找到 {} 张照片",
                    pl.term, without_cnt
                )
            } else {
                format!(
                    "照片库中暂无「{}」的 GPS 地点记录，可移除该地点条件或改为关键词搜索",
                    pl.term
                )
            };
            hints.push(RelaxHint {
                kind: "place".into(),
                key: pl.term.clone(),
                label,
                relaxed_count: without_cnt,
                suggestion,
            });
        } else if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "place".into(),
                key: pl.term.clone(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    // 3. 人物条件
    for person in &filters.people {
        let only = StructuredFilters {
            people: vec![person.clone()],
            ..Default::default()
        };
        let indiv = query_matching_photo_ids(pool, &only).await?.len() as i64;
        let mut without = filters.clone();
        without.people.retain(|p| p.person_id != person.person_id);
        let without_ids = if without.is_empty() {
            None
        } else {
            Some(query_matching_photo_ids(pool, &without).await?.into_iter().collect())
        };
        let without_cnt = count_combined(without_ids, &kw_ids);
        let label = format!("人物: {}", person.display_name);
        facets.push(FacetCount {
            kind: "person".into(),
            key: person.person_id.to_string(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "person".into(),
                key: person.person_id.to_string(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    // 4. 合影条件
    if let Some(min_f) = filters.min_faces {
        let only = StructuredFilters {
            min_faces: Some(min_f),
            ..Default::default()
        };
        let indiv = query_matching_photo_ids(pool, &only).await?.len() as i64;
        let mut without = filters.clone();
        without.min_faces = None;
        let without_ids = if without.is_empty() {
            None
        } else {
            Some(query_matching_photo_ids(pool, &without).await?.into_iter().collect())
        };
        let without_cnt = count_combined(without_ids, &kw_ids);
        let label = format!("合影（≥{min_f}人）");
        facets.push(FacetCount {
            kind: "min_faces".into(),
            key: "min_faces".into(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "min_faces".into(),
                key: "min_faces".into(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    // 5. 标签条件
    for tag in &filters.tags {
        let only = StructuredFilters {
            tags: vec![tag.clone()],
            ..Default::default()
        };
        let indiv = query_matching_photo_ids(pool, &only).await?.len() as i64;
        let mut without = filters.clone();
        without.tags.retain(|t| t.name != tag.name);
        let without_ids = if without.is_empty() {
            None
        } else {
            Some(query_matching_photo_ids(pool, &without).await?.into_iter().collect())
        };
        let without_cnt = count_combined(without_ids, &kw_ids);
        let label = format!("标签: {}", tag.name);
        facets.push(FacetCount {
            kind: "tag".into(),
            key: tag.name.clone(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "tag".into(),
                key: tag.name.clone(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    // 6. 方向条件
    if let Some(ori) = &filters.orientation {
        let only = StructuredFilters {
            orientation: Some(ori.clone()),
            ..Default::default()
        };
        let indiv = query_matching_photo_ids(pool, &only).await?.len() as i64;
        let mut without = filters.clone();
        without.orientation = None;
        let without_ids = if without.is_empty() {
            None
        } else {
            Some(query_matching_photo_ids(pool, &without).await?.into_iter().collect())
        };
        let without_cnt = count_combined(without_ids, &kw_ids);
        let label = if ori == "landscape" { "横向" } else { "竖向" }.to_string();
        facets.push(FacetCount {
            kind: "orientation".into(),
            key: "orientation".into(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "orientation".into(),
                key: "orientation".into(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    // 7. 收藏条件
    if let Some(fav) = filters.is_favorite {
        let only = StructuredFilters {
            is_favorite: Some(fav),
            ..Default::default()
        };
        let indiv = query_matching_photo_ids(pool, &only).await?.len() as i64;
        let mut without = filters.clone();
        without.is_favorite = None;
        let without_ids = if without.is_empty() {
            None
        } else {
            Some(query_matching_photo_ids(pool, &without).await?.into_iter().collect())
        };
        let without_cnt = count_combined(without_ids, &kw_ids);
        let label = if fav { "仅收藏" } else { "未收藏" }.to_string();
        facets.push(FacetCount {
            kind: "favorite".into(),
            key: "favorite".into(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "favorite".into(),
                key: "favorite".into(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    // 8. 相机条件
    if let Some(cam) = &filters.camera {
        let only = StructuredFilters {
            camera: Some(cam.clone()),
            ..Default::default()
        };
        let indiv = query_matching_photo_ids(pool, &only).await?.len() as i64;
        let mut without = filters.clone();
        without.camera = None;
        let without_ids = if without.is_empty() {
            None
        } else {
            Some(query_matching_photo_ids(pool, &without).await?.into_iter().collect())
        };
        let without_cnt = count_combined(without_ids, &kw_ids);
        let label = format!("相机: {}", cam.label);
        facets.push(FacetCount {
            kind: "camera".into(),
            key: "camera".into(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "camera".into(),
                key: "camera".into(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    // 9. 关键词条件
    if let Some(kw) = semantic_text {
        let indiv = kw_ids.as_ref().map(|s| s.len() as i64).unwrap_or(0);
        let without_cnt = if filters.is_empty() {
            0
        } else {
            query_matching_photo_ids(pool, filters).await?.len() as i64
        };
        let label = format!("关键词: {kw}");
        facets.push(FacetCount {
            kind: "keyword".into(),
            key: "keyword".into(),
            label: label.clone(),
            individual_count: indiv,
            without_count: without_cnt,
        });
        if without_cnt > 0 {
            hints.push(RelaxHint {
                kind: "keyword".into(),
                key: "keyword".into(),
                label: label.clone(),
                relaxed_count: without_cnt,
                suggestion: format!("移除「{label}」后可找到 {without_cnt} 张照片"),
            });
        }
    }

    hints.sort_by(|a, b| b.relaxed_count.cmp(&a.relaxed_count));
    Ok((facets, hints))
}

// ───────────────────────── 搜索历史 / 人物称谓别名 / 联想词 ─────────────────────────

pub async fn record_search_history(pool: &SqlitePool, raw_query: &str) -> anyhow::Result<()> {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        r#"INSERT INTO search_history (raw_query, used_count, last_used)
           VALUES (?, 1, ?)
           ON CONFLICT(raw_query) DO UPDATE SET
             used_count = used_count + 1,
             last_used = excluded.last_used"#,
    )
    .bind(trimmed)
    .bind(now)
    .execute(pool)
    .await?;

    // 裁剪仅保留最近 MAX_HISTORY_ENTRIES 条
    sqlx::query(
        r#"DELETE FROM search_history
           WHERE id NOT IN (
             SELECT id FROM search_history ORDER BY last_used DESC, id DESC LIMIT ?
           )"#,
    )
    .bind(MAX_HISTORY_ENTRIES)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_search_history(pool: &SqlitePool, limit: i64) -> anyhow::Result<Vec<String>> {
    let safe_limit = limit.clamp(1, MAX_HISTORY_ENTRIES);
    let rows = sqlx::query(
        "SELECT raw_query FROM search_history ORDER BY last_used DESC, id DESC LIMIT ?",
    )
    .bind(safe_limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.get::<String, _>("raw_query")).collect())
}

pub async fn list_person_aliases(pool: &SqlitePool) -> anyhow::Result<Vec<PersonAlias>> {
    let rows = sqlx::query(
        r#"SELECT pa.alias, pa.person_id, pa.is_self, pa.created_at, p.name AS person_name
           FROM person_aliases pa
           INNER JOIN people p ON p.id = pa.person_id
           ORDER BY pa.is_self DESC, pa.created_at DESC"#,
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let person_id: i64 = r.get("person_id");
            let pname: Option<String> = r.get("person_name");
            let display = pname
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("人物 #{person_id}"));
            PersonAlias {
                alias: r.get("alias"),
                person_id,
                person_display_name: display,
                is_self: r.get::<i64, _>("is_self") != 0,
                created_at: r.get("created_at"),
            }
        })
        .collect())
}

pub async fn upsert_person_alias(
    pool: &SqlitePool,
    alias: &str,
    person_id: i64,
    is_self: bool,
) -> anyhow::Result<()> {
    let norm = alias.trim().to_lowercase();
    if norm.is_empty() {
        anyhow::bail!("称谓不能为空");
    }
    let person_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM people WHERE id = ?)")
            .bind(person_id)
            .fetch_one(pool)
            .await?;
    if !person_exists {
        anyhow::bail!("指定的人物不存在");
    }

    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;
    if is_self {
        sqlx::query("UPDATE person_aliases SET is_self = 0 WHERE is_self = 1")
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        r#"INSERT INTO person_aliases (alias, person_id, is_self, created_at)
           VALUES (?, ?, ?, ?)
           ON CONFLICT(alias) DO UPDATE SET
             person_id = excluded.person_id,
             is_self = excluded.is_self"#,
    )
    .bind(&norm)
    .bind(person_id)
    .bind(if is_self { 1_i64 } else { 0_i64 })
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    // 增量刷新该人物关联照片的 FTS 索引
    let photo_ids: Vec<i64> =
        sqlx::query_scalar("SELECT DISTINCT photo_id FROM faces WHERE person_id = ?")
            .bind(person_id)
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    if !photo_ids.is_empty() {
        let _ = fts::sync_photos_fts(pool, Some(&photo_ids)).await;
    }
    Ok(())
}

pub async fn delete_person_alias(pool: &SqlitePool, alias: &str) -> anyhow::Result<()> {
    let norm = alias.trim().to_lowercase();
    sqlx::query("DELETE FROM person_aliases WHERE alias = ?")
        .bind(norm)
        .execute(pool)
        .await?;
    Ok(())
}

/// 顶栏搜索框联想数据（纯本地 SQLite 查询，< 5 ms）
pub async fn get_search_suggestions(pool: &SqlitePool) -> anyhow::Result<SearchSuggestions> {
    let history = list_search_history(pool, 8).await.unwrap_or_default();

    // 高频地点（取前 8 个真实地名）
    let place_rows = sqlx::query(
        r#"SELECT t.name, COUNT(pt.photo_id) AS c
           FROM tags t
           INNER JOIN photo_tags pt ON pt.tag_id = t.id
           WHERE t.name LIKE '地点:%' AND t.name != '地点:有坐标'
           GROUP BY t.id
           ORDER BY c DESC, t.name ASC
           LIMIT 8"#,
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let places: Vec<String> = place_rows
        .into_iter()
        .map(|r| {
            r.get::<String, _>("name")
                .trim_start_matches(LOCATION_TAG_PREFIX)
                .to_string()
        })
        .collect();

    // 已命名人物（取前 8 个）
    let people_rows = sqlx::query(
        r#"SELECT p.id, p.name, COUNT(DISTINCT f.photo_id) AS c
           FROM people p
           INNER JOIN faces f ON f.person_id = p.id
           WHERE p.name IS NOT NULL AND TRIM(p.name) != ''
           GROUP BY p.id
           ORDER BY c DESC, p.name ASC
           LIMIT 8"#,
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let people: Vec<PersonFilter> = people_rows
        .into_iter()
        .map(|r| PersonFilter {
            person_id: r.get("id"),
            display_name: r.get("name"),
            matched_alias: None,
        })
        .collect();

    // 高频手打标签（取前 8 个）
    let tag_rows = sqlx::query(
        r#"SELECT t.id, t.name, COUNT(pt.photo_id) AS c
           FROM tags t
           INNER JOIN photo_tags pt ON pt.tag_id = t.id
           WHERE t.kind = 'custom'
           GROUP BY t.id
           ORDER BY c DESC, t.name ASC
           LIMIT 8"#,
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let tags: Vec<TagFilter> = tag_rows
        .into_iter()
        .map(|r| TagFilter {
            tag_id: r.get("id"),
            name: r.get("name"),
        })
        .collect();

    // 高频相机品牌
    let cam_rows = sqlx::query(
        r#"SELECT camera_make, COUNT(*) AS c
           FROM photos
           WHERE camera_make IS NOT NULL AND TRIM(camera_make) != ''
           GROUP BY camera_make
           ORDER BY c DESC
           LIMIT 6"#,
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let cameras: Vec<String> = cam_rows
        .into_iter()
        .map(|r| r.get::<String, _>("camera_make"))
        .collect();

    Ok(SearchSuggestions {
        history,
        places,
        people,
        tags,
        cameras,
    })
}
