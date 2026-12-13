//! 与前端 `src/types/index.ts` 对齐的数据结构

use serde::{Deserialize, Serialize};

fn default_file_status() -> String {
    "ok".to_string()
}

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
    /// 原文件可用性状态：`ok`（存在）| `offline`（路径失效/缺失）
    #[serde(default = "default_file_status")]
    pub file_status: String,
    /// 明确的解码失败原因（`decode_failed:<原因>`）；正常或历史未记录原因时为 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decode_error: Option<String>,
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
    /// 哈希已存在但记录的原路径已失效且本次在新路径发现的文件数（疑似用户手动移动了目录）
    #[serde(default)]
    pub suspected_moved: usize,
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
    #[serde(default)]
    pub offline_count: i64,
}

/// 移动/复制/整理导出遇到同名文件时的冲突策略（默认禁止静默覆盖；仅当用户显式选择 Overwrite 时才原子替换）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    Skip,
    Overwrite,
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

// ───────────────────────── 按智能分类整理导出（复制 / 移动） ─────────────────────────

/// 整理导出模式：复制（保留原文件）或移动（更改原文件位置并同步更新库索引）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrganizeMode {
    Copy,
    Move,
}

/// 整理导出的照片来源
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OrganizeSource {
    /// 指定照片 ID 批次（来自首页多选、搜索结果等）
    PhotoIds {
        ids: Vec<i64>,
        #[serde(default)]
        preferred_tag_ids: Vec<i64>,
        #[serde(default)]
        context_category: Option<String>,
        #[serde(default)]
        context_label: Option<String>,
    },
    /// 按选中的标签 ID 集合整理导出（来自「智能分类」多选或「地点」单选/多选）
    TagIds {
        tag_ids: Vec<i64>,
    },
    /// 按单个人物 ID 整理导出（来自「人物」详情，保留兼容）
    PersonId {
        person_id: i64,
    },
    /// 按多个人物 ID 整理导出（来自「人物」列表多选）
    PersonIds {
        person_ids: Vec<i64>,
    },
    /// 按时间分组桶整理导出（来自「时间轴」多选：支持 `YYYY-MM`、`年份:YYYY`/`YYYY`、`unknown`）
    TimeBuckets {
        buckets: Vec<String>,
    },
}

/// 整理导出请求（预览与执行共用同一结构）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrganizeRequest {
    pub source: OrganizeSource,
    pub target_root: String,
    pub mode: OrganizeMode,
    pub template: String,
    pub conflict_policy: ConflictPolicy,
}

/// 预览与执行阶段跳过条目的分类统计
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrganizeSkipBreakdown {
    pub video: usize,
    pub decode_failed: usize,
    pub missing: usize,
    #[serde(default)]
    pub permission_denied: usize,
    pub same_path: usize,
    pub conflict_skip: usize,
}

impl OrganizeSkipBreakdown {
    pub fn total(&self) -> usize {
        self.video
            + self.decode_failed
            + self.missing
            + self.permission_denied
            + self.same_path
            + self.conflict_skip
    }
}

/// 预览阶段将生成的子目录摘要
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrganizeFolderPreview {
    pub relative_dir: String,
    pub photo_count: usize,
    pub bytes: u64,
}

/// 预览阶段的单张照片目标映射样例
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrganizeItemPreview {
    pub photo_id: i64,
    pub file_name: String,
    pub relative_target: String,
    /// write | rename | overwrite | skip
    pub action: String,
    pub conflict: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    pub file_size: u64,
}

/// Dry-run 预览统计结果（只读，不创建目录、不写入文件）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrganizePreview {
    pub target_root: String,
    pub mode: OrganizeMode,
    pub template: String,
    pub conflict_policy: ConflictPolicy,
    pub total_photos: usize,
    pub will_write_count: usize,
    pub will_rename_count: usize,
    pub will_overwrite_count: usize,
    pub conflict_count: usize,
    pub skipped_count: usize,
    pub skip_breakdown: OrganizeSkipBreakdown,
    /// 源文件缺失样例路径（最多前 10 条，便于用户直接定位与修复）
    #[serde(default)]
    pub missing_samples: Vec<PhotoOpFailure>,
    pub total_bytes: u64,
    pub folder_count: usize,
    pub folders: Vec<OrganizeFolderPreview>,
    pub sample_items: Vec<OrganizeItemPreview>,
}

/// 后台整理导出进度事件载荷（`organize://progress`）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrganizeProgress {
    /// idle | preparing | running | done | cancelled | error
    pub phase: String,
    pub mode: OrganizeMode,
    pub total: usize,
    pub done: usize,
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub written_bytes: u64,
    pub current_file: String,
    pub current_target: String,
}

impl Default for OrganizeProgress {
    fn default() -> Self {
        Self {
            phase: "idle".into(),
            mode: OrganizeMode::Copy,
            total: 0,
            done: 0,
            succeeded: 0,
            skipped: 0,
            failed: 0,
            written_bytes: 0,
            current_file: String::new(),
            current_target: String::new(),
        }
    }
}

/// 后台整理导出最终报告（`organize://complete`）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrganizeExportReport {
    /// done | cancelled | error
    pub status: String,
    pub mode: OrganizeMode,
    pub target_root: String,
    pub total: usize,
    pub succeeded: usize,
    pub renamed: usize,
    pub overwritten: usize,
    pub skipped: usize,
    #[serde(default)]
    pub skip_breakdown: OrganizeSkipBreakdown,
    /// 源文件缺失样例路径（最多前 10 条）
    #[serde(default)]
    pub missing_samples: Vec<PhotoOpFailure>,
    pub failed: usize,
    pub written_bytes: u64,
    pub elapsed_ms: u128,
    pub failures: Vec<PhotoOpFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ───────────────────────── 照片库健康检查与自动重定位 ─────────────────────────

/// 照片库当前可用性摘要（纯 DB 读取，用于设置页卡片初始展示）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryHealthSummary {
    pub total_photos: usize,
    pub online_count: usize,
    pub offline_count: usize,
    pub last_verified_at: Option<i64>,
}

/// 轻量可用性校验报告（仅执行 `stat`，不读文件内容、绝不删除记录）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryAvailabilityReport {
    pub total_photos: usize,
    pub online_count: usize,
    pub offline_count: usize,
    pub newly_marked_offline: usize,
    pub newly_restored_online: usize,
    pub verified_at: i64,
    pub elapsed_ms: u128,
}

/// 唯一 content_hash 匹配的可自动修复样例
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelocateMatchSample {
    pub photo_id: i64,
    pub old_path: String,
    pub new_path: String,
    pub old_file_name: String,
    pub new_file_name: String,
    pub content_hash: String,
    /// 修复前是否处于 `offline` 状态（为 true 表示本次路径修复将其恢复在线）
    #[serde(default)]
    pub was_offline: bool,
}

/// 同一 content_hash 命中多个候选文件的待确认样例（不自动改路径）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelocateAmbiguousSample {
    pub photo_id: i64,
    pub old_path: String,
    pub file_name: String,
    pub content_hash: String,
    pub candidate_paths: Vec<String>,
}

/// 在已注册库根中找不到的失效记录样例（标为 offline，绝不删除）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelocateMissingSample {
    pub photo_id: i64,
    pub old_path: String,
    pub file_name: String,
    pub file_size: i64,
    pub content_hash: String,
    pub taken_at: Option<i64>,
    /// 失败原因分类码：missing_in_roots | ambiguous_candidates | permission_denied | unregistered_root | decode_failed | path_conflict | root_unreadable | io_error
    #[serde(default)]
    pub reason_code: String,
    /// 面向用户的中文失败原因说明
    #[serde(default)]
    pub reason: String,
}

/// 自动重定位 Dry-run 预览报告（只读，不修改数据库路径、不移动/删除任何文件）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelocatePreview {
    pub total_photos: usize,
    pub missing_count: usize,
    pub fixable_count: usize,
    pub ambiguous_count: usize,
    pub unfound_count: usize,
    pub scanned_roots: Vec<String>,
    pub unreadable_roots: Vec<String>,
    pub scanned_files: usize,
    pub hashed_files: usize,
    pub elapsed_ms: u128,
    pub fixable_samples: Vec<RelocateMatchSample>,
    pub ambiguous_samples: Vec<RelocateAmbiguousSample>,
    pub unfound_samples: Vec<RelocateMissingSample>,
}

/// 自动重定位执行报告（仅更新唯一匹配项的路径并将找不到项标为 offline）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelocateApplyReport {
    pub relocated_count: usize,
    pub ambiguous_count: usize,
    pub unfound_count: usize,
    pub marked_offline_count: usize,
    pub restored_online_count: usize,
    pub skipped_conflicts: usize,
    pub updated_ids: Vec<i64>,
    pub elapsed_ms: u128,
    pub samples: Vec<RelocateMatchSample>,
    pub ambiguous_samples: Vec<RelocateAmbiguousSample>,
    pub unfound_samples: Vec<RelocateMissingSample>,
    #[serde(default)]
    pub scanned_roots: Vec<String>,
    #[serde(default)]
    pub unreadable_roots: Vec<String>,
    /// 因目标路径已被库内其他记录占用而按安全策略跳过的明细
    #[serde(default)]
    pub conflict_samples: Vec<RelocateMissingSample>,
    /// 原本为 offline、本次原路径重新可用而恢复在线的明细
    #[serde(default)]
    pub restored_in_place_samples: Vec<RelocateMatchSample>,
}

/// 多义（同哈希多候选）人工确认落库结果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolveAmbiguousResult {
    /// `"updated"`（成功更新路径）| `"conflict_skipped"`（目标路径已被其他记录占用，按冲突策略跳过不覆盖）
    pub status: String,
    pub photo_id: i64,
    pub old_path: String,
    pub new_path: String,
    pub new_file_name: String,
    pub was_offline: bool,
    pub conflict_photo_id: Option<i64>,
    pub message: String,
}

/// 导出离线清单结果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfflinePhotoExportReport {
    pub exported_count: usize,
    pub target_path: String,
}

/// 清理离线条目样例（供 dry-run 预览与二次确认弹窗展示）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PurgeOfflineSample {
    pub photo_id: i64,
    pub file_name: String,
    pub old_path: String,
    pub decode_status: String,
    pub reason_code: String,
    pub reason: String,
}

/// 清理离线条目 Dry-run 预览报告（只读，不修改任何数据库记录或磁盘文件）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PurgeOfflinePreview {
    pub offline_count: usize,
    pub decode_failed_count: usize,
    pub cache_file_count: usize,
    pub cache_total_bytes: u64,
    pub samples: Vec<PurgeOfflineSample>,
}

/// 清理离线条目过程中单条缓存清理失败记录（非 fatal，不影响已提交的数据库清理）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PurgeOfflineFailure {
    pub photo_id: Option<i64>,
    pub file_name: String,
    pub path: String,
    pub reason: String,
}

/// 清理离线条目执行报告（严格仅删 file_status='offline' 的库记录与 thumbs 目录内缓存，绝不删用户原文件）
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PurgeOfflineResult {
    pub deleted_count: usize,
    pub deleted_cache_files: usize,
    pub freed_cache_bytes: u64,
    pub deleted_ids: Vec<i64>,
    pub failures: Vec<PurgeOfflineFailure>,
}

// ───────────────────────── 缩略图陈旧检测与强制重建 ─────────────────────────

/// 缩略图陈旧检测摘要（不依赖全局 thumb_version，基于版本后缀 + 实际像素长边双重判定）
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThumbStaleSummary {
    /// 参与检查的可解码照片总数（decode_status = 'ok'）
    pub total_checked: usize,
    /// 陈旧缩略图总数（= rebuildable_count + missing_source_count）
    pub stale_count: usize,
    /// 其中源文件存在、当前可直接重建的数量
    pub rebuildable_count: usize,
    /// 其中源文件缺失的数量（路径修复后可重建，不会反复重试）
    pub missing_source_count: usize,
    /// 细分：缩略图文件名版本后缀低于 THUMB_VERSION（如 `_t.jpg`）
    pub outdated_version_count: usize,
    /// 细分：版本后缀达标但实际像素长边低于期望值
    pub undersized_count: usize,
    /// 细分：缩略图缓存文件缺失或无法读取尺寸
    pub missing_cache_count: usize,
}

/// 单张缩略图重建失败/跳过记录
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThumbRebuildFailure {
    pub photo_id: i64,
    pub file_name: String,
    pub file_path: String,
    /// missing_source | decode_failed | db_error | io_error
    pub kind: String,
    pub reason: String,
}

/// 缩略图重建结果（也是 `thumbs://complete` 事件载荷）
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThumbRebuildResult {
    pub rebuilt: usize,
    pub failed: usize,
    pub still_stale: usize,
    pub missing_source: usize,
    #[serde(default)]
    pub cleaned_old_files: usize,
    #[serde(default)]
    pub failures: Vec<ThumbRebuildFailure>,
}
