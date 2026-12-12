//! 智能搜索引擎（Phase S1：结构化 SQL 组合 + FTS5/LIKE 关键词兜底 + 空结果逐条件诊断）

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, Local};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::models::PhotoSummary;

use super::fts;
use super::parser::{QueryParser, RuleQueryParser, SearchDictionary, LOCATION_TAG_PREFIX};
use super::types::{
    FacetCount, MatchReason, ParsedSearchQuery, PersonAlias, PersonFilter, RelaxHint, SearchHit,
    SearchRequest, SearchResponse, SearchSort, SearchSuggestions, SemanticQueryStatus,
    StructuredFilters, TagFilter,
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

    /// 执行搜索（支持原始自然语言，也支持用户删改芯片后的结构化条件）
    pub async fn search(
        &self,
        pool: &SqlitePool,
        req: &SearchRequest,
    ) -> anyhow::Result<SearchResponse> {
        self.search_at(pool, req, Local::now()).await
    }

    /// 带固定参考时间的搜索执行（便于单元测试）
    pub async fn search_at(
        &self,
        pool: &SqlitePool,
        req: &SearchRequest,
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
                facet_counts: Vec::new(),
                relax_hints: Vec::new(),
            });
        }

        let semantic_status = if semantic_text.is_some() {
            SemanticQueryStatus::ModelMissing
        } else {
            SemanticQueryStatus::NotNeeded
        };

        // 2. 阶段 1：结构化硬条件过滤
        let structured_ids: Option<HashSet<i64>> = if !filters.is_empty() {
            let ids = query_matching_photo_ids(pool, filters).await?;
            Some(ids.into_iter().collect())
        } else {
            None
        };

        // 3. 阶段 2：关键词通道（当 semantic_text 非空时）
        let (keyword_scores, keyword_channel): (Option<HashMap<i64, f32>>, String) =
            if let Some(kw) = semantic_text {
                // 如果硬条件已经返回空集，直接跳过关键词扫描，进入空结果诊断
                if structured_ids.as_ref().is_some_and(|s| s.is_empty()) {
                    (Some(HashMap::new()), "skipped".into())
                } else {
                    let (map, ch) =
                        fts::search_keywords(pool, kw, self.force_like_fallback).await?;
                    (Some(map), ch)
                }
            } else {
                (None, "none".into())
            };

        // 4. 合并候选 ID 与打分
        let candidate_scores: HashMap<i64, f32> = match (&structured_ids, &keyword_scores) {
            (Some(s_ids), Some(kw_map)) => kw_map
                .iter()
                .filter(|(pid, _)| s_ids.contains(pid))
                .map(|(&pid, &sc)| (pid, sc))
                .collect(),
            (Some(s_ids), None) => s_ids.iter().map(|&pid| (pid, 1.0_f32)).collect(),
            (None, Some(kw_map)) => kw_map.clone(),
            (None, None) => HashMap::new(),
        };

        let total = candidate_scores.len();

        // 5. 若结果为空，执行逐条件诊断与一键放宽建议
        if total == 0 {
            let (facet_counts, relax_hints) =
                diagnose_empty_result(pool, filters, semantic_text, self.force_like_fallback)
                    .await
                    .unwrap_or_default();
            return Ok(SearchResponse {
                parsed,
                items: Vec::new(),
                total: 0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                fts_enabled,
                semantic_status,
                facet_counts,
                relax_hints,
            });
        }

        // 6. 拉取照片摘要并排序分页
        let ids_vec: Vec<i64> = candidate_scores.keys().copied().collect();
        let summaries = fetch_photo_summaries_by_ids(pool, &ids_vec).await?;

        // 若有合影条件，查询每张图的实际人脸数用于可追溯原因
        let face_counts: HashMap<i64, i64> = if filters.min_faces.is_some() {
            fetch_face_counts(pool, &ids_vec).await.unwrap_or_default()
        } else {
            HashMap::new()
        };

        let mut hits: Vec<SearchHit> = summaries
            .into_iter()
            .map(|photo| {
                let score = candidate_scores.get(&photo.id).copied().unwrap_or(1.0);
                let reasons = build_match_reasons(
                    filters,
                    semantic_text,
                    &keyword_channel,
                    face_counts.get(&photo.id).copied(),
                );
                SearchHit {
                    photo,
                    score,
                    match_reasons: reasons,
                }
            })
            .collect();

        // 排序
        match req.sort {
            SearchSort::Relevance if semantic_text.is_some() => {
                hits.sort_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| compare_taken_desc(&a.photo, &b.photo))
                });
            }
            SearchSort::TakenAsc => {
                hits.sort_by(|a, b| compare_taken_asc(&a.photo, &b.photo));
            }
            SearchSort::Relevance | SearchSort::TakenDesc => {
                hits.sort_by(|a, b| compare_taken_desc(&a.photo, &b.photo));
            }
        }

        // 分页切片
        let offset = req.offset.unwrap_or(0).max(0) as usize;
        let limit = req
            .limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT) as usize;
        let paged: Vec<SearchHit> = hits.into_iter().skip(offset).take(limit).collect();

        Ok(SearchResponse {
            parsed,
            items: paged,
            total,
            elapsed_ms: started.elapsed().as_millis() as u64,
            fts_enabled,
            semantic_status,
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

fn build_match_reasons(
    filters: &StructuredFilters,
    semantic_text: Option<&str>,
    keyword_channel: &str,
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
    if let Some(kw) = semantic_text {
        reasons.push(MatchReason::KeywordMatch {
            query: kw.to_string(),
            channel: keyword_channel.to_string(),
        });
    }
    reasons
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
            r#"SELECT p.id, p.file_path, p.file_name, p.width, p.height, p.taken_at,
                      p.thumb_path, p.decode_status,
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
) -> anyhow::Result<(Vec<FacetCount>, Vec<RelaxHint>)> {
    let mut facets: Vec<FacetCount> = Vec::new();
    let mut hints: Vec<RelaxHint> = Vec::new();

    // 预计算关键词命中集（若有）
    let kw_ids: Option<HashSet<i64>> = if let Some(kw) = semantic_text {
        let (map, _) = fts::search_keywords(pool, kw, force_like_fallback).await?;
        Some(map.into_keys().collect())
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
