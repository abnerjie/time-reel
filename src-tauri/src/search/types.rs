//! 智能搜索前后端共享数据结构（不依赖 tauri）

use serde::{Deserialize, Serialize};

use crate::models::PhotoSummary;

/// 时间区间筛选条件（本地时间 unix 秒，闭区间 [start, end]）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DateRangeFilter {
    pub start: i64,
    pub end: i64,
    pub label: String,
}

/// 地点筛选条件
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaceFilter {
    /// 展示名（如 "深圳"、"香港"、"东京"）
    pub term: String,
    /// 本库命中的地点标签全名（如 ["地点:深圳市·南山区", "地点:深圳市·龙岗区"]）
    #[serde(default)]
    pub matched_tag_names: Vec<String>,
    /// 本库是否有对应地点记录；false 时前端可给出降级建议
    pub known_in_library: bool,
}

/// 人物筛选条件
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonFilter {
    pub person_id: i64,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_alias: Option<String>,
}

/// 显式标签筛选条件（手打标签或自动属性标签）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagFilter {
    pub tag_id: i64,
    pub name: String,
}

/// 相机设备筛选条件
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CameraFilter {
    /// 实际匹配字段的关键词（如 "Canon" / "Apple" / "iPhone 17"）
    pub query: String,
    /// 前端展示名称（如 "佳能 (Canon)"）
    pub label: String,
}

/// 结构化硬条件集合
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct StructuredFilters {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_range: Option<DateRangeFilter>,
    #[serde(default)]
    pub places: Vec<PlaceFilter>,
    #[serde(default)]
    pub people: Vec<PersonFilter>,
    /// 合影人数下限（例如「合照」→ Some(2)）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_faces: Option<i64>,
    #[serde(default)]
    pub tags: Vec<TagFilter>,
    /// 方向快捷筛选："landscape" | "portrait"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_favorite: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraFilter>,
}

impl StructuredFilters {
    pub fn is_empty(&self) -> bool {
        self.date_range.is_none()
            && self.places.is_empty()
            && self.people.is_empty()
            && self.min_faces.is_none()
            && self.tags.is_empty()
            && self.orientation.is_none()
            && self.is_favorite.is_none()
            && self.camera.is_none()
    }
}

/// 解析命中的原文片段溯源
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParseSpan {
    pub text: String,
    /// 规范化字符串中的字符起止位置（char index）
    pub start: usize,
    pub end: usize,
    /// date | place | person | group_photo | tag | attribute | camera | unresolved_alias
    pub kind: String,
    pub rule_id: String,
}

/// 查询理解结果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ParsedSearchQuery {
    pub raw_query: String,
    pub normalized_query: String,
    pub filters: StructuredFilters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_text: Option<String>,
    /// 命中内置亲属称谓但尚未在 person_aliases 中绑定的词（如 ["老婆"]）
    #[serde(default)]
    pub unresolved_aliases: Vec<String>,
    #[serde(default)]
    pub spans: Vec<ParseSpan>,
}

/// 排序方式
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchSort {
    #[default]
    Relevance,
    TakenDesc,
    TakenAsc,
}

/// 搜索请求
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SearchRequest {
    #[serde(default)]
    pub query: String,
    /// 若提供结构化条件，则以用户编辑后的条件为准（不再覆盖删改）
    #[serde(default)]
    pub filters: Option<StructuredFilters>,
    /// 当 filters 为 Some 时生效的残余/关键词文本
    #[serde(default)]
    pub semantic_text: Option<String>,
    #[serde(default)]
    pub sort: SearchSort,
    #[serde(default)]
    pub offset: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub record_history: bool,
}

/// 语义匹配分档标签（避免将原始余弦如 0.43 直接展示为「43%」造成误读）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SemanticConfidence {
    High,
    Medium,
    #[default]
    Low,
}

/// 单张照片的命中溯源依据
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MatchReason {
    DateMatch { label: String },
    PlaceMatch { label: String },
    PersonMatch { name: String },
    GroupPhotoMatch { face_count: i64 },
    TagMatch { name: String },
    FavoriteMatch,
    OrientationMatch { label: String },
    CameraMatch { label: String },
    KeywordMatch { query: String, channel: String },
    Semantic {
        score: f32,
        model_id: String,
        model_version: i64,
        /// 画面匹配分档（high / medium / low）
        #[serde(default)]
        confidence: SemanticConfidence,
        /// 是否属于低置信度降级候选（全部低于阈值或最高分偏低时）
        #[serde(default)]
        low_confidence: bool,
        /// 本次语义排序中的 1-based 名次（便于展示「最接近的第 N 张」等相对指标）
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rank: Option<usize>,
    },
}

/// 单条搜索命中结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub photo: PhotoSummary,
    pub score: f32,
    pub match_reasons: Vec<MatchReason>,
}

/// 语义检索通道状态（精确反映已启用 / 部分索引 / 模型缺失或损坏 / 禁用 / 运行异常）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SemanticQueryStatus {
    /// 纯结构化查询，无需语义通道
    NotNeeded,
    /// 语义通道已启用并参与召回（全部照片已索引）
    Used {
        model_id: String,
        indexed: usize,
        total: usize,
    },
    /// 语义通道已参与召回，但仍有照片未索引
    PartialIndexed {
        model_id: String,
        indexed: usize,
        total: usize,
    },
    /// 模型已就绪但尚未建立任何向量索引（已自动降级为关键词检索）
    NotIndexed { total: usize },
    /// 模型文件缺失（自动关闭语义通道，降级为结构化 + FTS5/LIKE）
    ModelMissing,
    /// 模型文件校验损坏（自动关闭语义通道，降级为结构化 + FTS5/LIKE）
    ModelCorrupted { reason: String },
    /// 已显式关闭语义检索
    Disabled,
    /// 语义检索运行时报错（已自动降级为关键词检索）
    Error { message: String },
}

/// 语义索引库内统计（按当前 model_id + model_version）
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SemanticIndexStats {
    pub photo_total: i64,
    pub photo_indexed: i64,
    pub photo_pending: i64,
    pub photo_failed: i64,
    pub photo_skipped: i64,
    pub embedding_count: i64,
}

/// 语义索引实时进度（通过 `search://index-progress` 事件推送）
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SemanticIndexProgress {
    /// idle | downloading | loading | indexing | paused | done | cancelled | error
    pub phase: String,
    pub total: usize,
    pub done: usize,
    pub indexed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub current: String,
    #[serde(default)]
    pub download_file: Option<String>,
    pub download_received: u64,
    pub download_total: u64,
    #[serde(default)]
    pub message: Option<String>,
}

/// 语义索引完成报告（通过 `search://index-complete` 事件推送）
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SemanticIndexReport {
    /// done | paused | cancelled | error
    pub status: String,
    pub indexed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub total_indexed_in_db: i64,
    pub elapsed_ms: u128,
    #[serde(default)]
    pub error: Option<String>,
}

/// 语义索引与模型完整状态（供设置页/搜索页状态卡渲染）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticIndexStatus {
    pub running: bool,
    pub paused: bool,
    pub enabled: bool,
    pub auto_index_on_import: bool,
    /// 绝对相似度底线（默认 0.25，仅拦截明显无关向量；全部低于此值时降级展示最接近候选）
    pub min_similarity: f32,
    /// 相对最优分容差 delta（默认 0.035，主策略保留 sim >= best - delta）
    pub relative_margin: f32,
    /// 主策略语义召回上限 Top-K（默认 150）
    pub top_k: usize,
    pub model_id: String,
    pub model_version: i64,
    /// ready | missing | corrupted
    pub models_state: String,
    pub models_ready: bool,
    #[serde(default)]
    pub model_source: Option<String>,
    pub model_dir: String,
    #[serde(default)]
    pub model_error: Option<String>,
    pub model_help: String,
    pub download_url_configured: bool,
    #[serde(default)]
    pub download_base_url: Option<String>,
    pub progress: SemanticIndexProgress,
    pub stats: SemanticIndexStats,
}

/// 设置页更新语义搜索参数的补丁结构
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SemanticSettingsPatch {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub auto_index_on_import: Option<bool>,
    #[serde(default)]
    pub min_similarity: Option<f32>,
    #[serde(default)]
    pub relative_margin: Option<f32>,
    #[serde(default)]
    pub top_k: Option<usize>,
    #[serde(default)]
    pub download_base_url: Option<String>,
}

/// 空结果逐条件计数诊断
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FacetCount {
    /// date | place | person | min_faces | tag | orientation | favorite | camera | keyword
    pub kind: String,
    pub key: String,
    pub label: String,
    /// 仅保留该单项条件时的命中数
    pub individual_count: i64,
    /// 移除该条件、保留其余条件时的命中数
    pub without_count: i64,
}

/// 空结果一键放宽建议
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelaxHint {
    pub kind: String,
    pub key: String,
    pub label: String,
    pub relaxed_count: i64,
    pub suggestion: String,
}

/// 搜索响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub parsed: ParsedSearchQuery,
    pub items: Vec<SearchHit>,
    pub total: usize,
    pub elapsed_ms: u64,
    pub fts_enabled: bool,
    pub semantic_status: SemanticQueryStatus,
    /// 语义通道是否处于低置信度降级模式（例如全部低于阈值或最高分偏低，当前展示最接近候选）
    #[serde(default)]
    pub semantic_low_confidence: bool,
    /// 低置信度降级说明（仅在 `semantic_low_confidence == true` 时填充）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_low_confidence_reason: Option<String>,
    pub facet_counts: Vec<FacetCount>,
    pub relax_hints: Vec<RelaxHint>,
}

/// 人物称谓别名
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonAlias {
    pub alias: String,
    pub person_id: i64,
    pub person_display_name: String,
    pub is_self: bool,
    pub created_at: i64,
}

/// 顶栏搜索联想数据（零 AI 推理，直接读取本地 SQLite）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SearchSuggestions {
    pub history: Vec<String>,
    pub places: Vec<String>,
    pub people: Vec<PersonFilter>,
    pub tags: Vec<TagFilter>,
    pub cameras: Vec<String>,
}
