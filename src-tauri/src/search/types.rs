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
}

/// 单条搜索命中结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub photo: PhotoSummary,
    pub score: f32,
    pub match_reasons: Vec<MatchReason>,
}

/// 语义检索通道状态（Phase S1 不引入模型，预留清晰状态给前端引导）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SemanticQueryStatus {
    /// 纯结构化查询，无需语义通道
    NotNeeded,
    /// 有视觉残余词，但当前未启用语义模型，已自动降级为 FTS5 / LIKE 关键词检索
    ModelMissing,
    /// 已显式关闭语义检索
    Disabled,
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
