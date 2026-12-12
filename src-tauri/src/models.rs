//! 与前端 `src/types/index.ts` 对齐的数据结构

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoSummary {
    pub id: i64,
    pub file_path: String,
    pub file_name: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub taken_at: Option<i64>,
    pub thumb_path: Option<String>,
    pub decode_status: String,
    pub is_favorite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoDetail {
    #[serde(flatten)]
    pub summary: PhotoSummary,
    pub preview_path: Option<String>,
    pub file_size: i64,
    pub format: String,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub iso: Option<i64>,
    pub aperture: Option<f64>,
    pub shutter_speed: Option<String>,
    pub focal_length: Option<f64>,
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
    pub content_hash: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanProgress {
    pub total: usize,
    pub done: usize,
    pub current: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanResult {
    pub imported: usize,
    pub skipped_duplicate: usize,
    pub unsupported: usize,
    pub failed: usize,
    pub elapsed_ms: u128,
    #[serde(default)]
    pub video_skipped: usize,
    #[serde(default)]
    pub total_files: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryFolder {
    pub id: i64,
    pub path: String,
    pub added_at: i64,
    pub last_scanned_at: Option<i64>,
    pub video_skipped: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryStats {
    pub photo_count: i64,
    pub video_skipped: i64,
    pub earliest_taken_at: Option<i64>,
    pub latest_taken_at: Option<i64>,
}

/// 移动/复制遇到同名文件时的冲突策略（禁止静默覆盖）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    Skip,
    Rename,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PhotoOpFailure {
    pub photo_id: i64,
    pub file_name: String,
    pub file_path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransferConflict {
    pub photo_id: i64,
    pub file_name: String,
    pub target_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferPreflight {
    pub total: usize,
    pub valid_count: usize,
    pub conflicts: Vec<TransferConflict>,
    pub missing: Vec<PhotoOpFailure>,
    pub same_dir: Vec<PhotoOpFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransferredPhoto {
    pub photo_id: i64,
    pub new_path: String,
    pub new_file_name: String,
    pub renamed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchTransferResult {
    pub succeeded: Vec<TransferredPhoto>,
    pub skipped: Vec<PhotoOpFailure>,
    pub missing: Vec<PhotoOpFailure>,
    pub failed: Vec<PhotoOpFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchTrashResult {
    pub trashed_count: usize,
    pub missing_cleaned_count: usize,
    pub removed_ids: Vec<i64>,
    pub failed: Vec<PhotoOpFailure>,
    pub thumb_cleanup_warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardCopyResult {
    pub copied_count: usize,
    pub missing: Vec<PhotoOpFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchFavoriteResult {
    pub updated_ids: Vec<i64>,
    pub favorite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagWithCount {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub color: Option<String>,
    pub photo_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoTagReport {
    pub scanned: usize,
    pub tagged: usize,
    pub tags_created: usize,
    pub elapsed_ms: u128,
}

/// 地点页展示用的单个地点聚合摘要
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaceSummary {
    /// 对应的 `tags.id`，可直接传给 `photos_by_tag` 查看该地点照片
    pub tag_id: i64,
    /// 完整标签名（例如 `地点:香港·香港島` 或 `地点:有坐标`）
    pub tag_name: String,
    /// 去掉 `地点:` 前缀后的展示地名（例如 `香港·香港島`；降级组为 `有坐标`）
    pub name: String,
    /// 是否为地理编码降级分组（`地点:有坐标`）
    pub is_fallback: bool,
    /// 该地点关联的照片数（与 photo_tags 严格一致）
    pub photo_count: i64,
    /// 封面缩略图绝对路径（优先选最新拍摄且有缩略图的照片）
    pub cover_thumb_path: Option<String>,
    /// 该地点最早照片拍摄时间（unix 秒）
    pub earliest_taken_at: Option<i64>,
    /// 该地点最新照片拍摄时间（unix 秒）
    pub latest_taken_at: Option<i64>,
}

/// 「地点」页总览数据（已解析地点 + 降级组 + GPS 统计）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlacesOverview {
    /// 已解析出真实地名的地点列表（按 photo_count 倒序、最新拍摄倒序、名称正序）
    pub places: Vec<PlaceSummary>,
    /// 降级分组 `地点:有坐标`（仅当存在照片时为 Some）
    pub fallback: Option<PlaceSummary>,
    /// 库中带有合法 GPS 坐标的照片总数
    pub gps_photo_count: i64,
    /// 已归入真实地名标签的去重照片数
    pub resolved_photo_count: i64,
}

/// 自动分类开始事件载荷（`autotag://start`）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoTagStartEvent {
    pub trigger: String,
}

/// 自动分类完成事件载荷（`autotag://complete`）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoTagCompleteEvent {
    pub trigger: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<AutoTagReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 「人物」页单个人物摘要
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersonSummary {
    pub id: i64,
    /// 用户命名；`None` 表示未命名
    pub name: Option<String>,
    /// 界面展示名：已命名为 `name`，否则「未命名 N」（N 按照片数倒序从 1 编号）
    pub display_name: String,
    pub is_named: bool,
    /// 出现该人物的去重照片数
    pub photo_count: i64,
    /// 归入该人物的人脸数
    pub face_count: i64,
    /// 封面头像绝对路径（该人物质量最高的一张脸的方形裁剪）
    pub cover_path: Option<String>,
    /// 命名后对应的标签（`人物:名字`）
    pub tag_id: Option<i64>,
    pub tag_name: Option<String>,
    pub earliest_taken_at: Option<i64>,
    pub latest_taken_at: Option<i64>,
}

/// 人脸扫描整体状态（面板与「人物」页用）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FaceStats {
    /// 库内可检测的照片总数
    pub photo_total: i64,
    /// 已处理（含无脸/失败）的照片数
    pub photo_scanned: i64,
    /// 待处理照片数
    pub photo_pending: i64,
    /// 已检测到的人脸总数
    pub face_total: i64,
    /// 人物数（至少含一张脸）
    pub person_total: i64,
    /// 尚未归入人物的人脸数
    pub unassigned_faces: i64,
}

/// 人脸扫描进度（`faces://progress` 事件载荷，也是 `get_face_scan_status` 的一部分）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FaceScanProgress {
    /// idle | downloading | loading | scanning | clustering | done | cancelled | error
    pub phase: String,
    pub total: usize,
    pub done: usize,
    pub faces_found: usize,
    pub failed: usize,
    pub current: String,
    /// 下载模型时的当前文件与字节进度
    pub download_file: Option<String>,
    pub download_received: u64,
    pub download_total: u64,
    pub message: Option<String>,
}

/// 人脸扫描结束报告（`faces://complete` 事件载荷）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FaceScanReport {
    /// done | cancelled | error
    pub status: String,
    pub scanned: usize,
    pub faces_found: usize,
    pub failed: usize,
    pub people_total: i64,
    pub elapsed_ms: u128,
    pub error: Option<String>,
}

/// `get_face_scan_status` 返回值
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FaceScanStatus {
    pub running: bool,
    pub progress: FaceScanProgress,
    pub stats: FaceStats,
    /// 识别模型是否已就绪
    pub models_ready: bool,
    /// 模型目录（手动放置模型时用）
    pub model_dir: String,
    /// 手动安装指引（自动下载失败时展示）
    pub model_help: String,
}
