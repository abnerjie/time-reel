/** 与 Rust 侧 serde 结构对齐的类型定义 */

export interface PhotoSummary {
  id: number;
  file_path: string;
  file_name: string;
  width: number | null;
  height: number | null;
  taken_at: number | null; // unix 秒
  thumb_path: string | null; // 256px 缩略图绝对路径
  decode_status: "ok" | "unsupported" | "failed";
  is_favorite: boolean;
  /** 原文件可用性状态：`ok`（存在）| `offline`（路径失效/缺失） */
  file_status?: "ok" | "offline" | string;
  /** 明确的解码失败原因（`decode_failed:<原因>`） */
  decode_error?: string | null;
}

export interface PhotoDetail extends PhotoSummary {
  preview_path: string | null; // 1600px 预览绝对路径
  file_size: number;
  format: string;
  camera_make: string | null;
  camera_model: string | null;
  lens_model: string | null;
  iso: number | null;
  aperture: number | null;
  shutter_speed: string | null;
  focal_length: number | null;
  gps_latitude: number | null;
  gps_longitude: number | null;
  content_hash: string;
}

export interface ScanProgress {
  total: number;
  done: number;
  current: string;
}

export interface ThumbStaleSummary {
  total_checked: number;
  stale_count: number;
  rebuildable_count: number;
  missing_source_count: number;
  outdated_version_count: number;
  undersized_count: number;
  missing_cache_count: number;
}

export interface ThumbRebuildFailure {
  photo_id: number;
  file_name: string;
  file_path: string;
  kind: "missing_source" | "decode_failed" | "db_error" | "io_error" | string;
  reason: string;
}

export interface ThumbRebuildResult {
  rebuilt: number;
  failed: number;
  still_stale: number;
  missing_source: number;
  cleaned_old_files?: number;
  failures?: ThumbRebuildFailure[];
}

export type ThumbComplete = ThumbRebuildResult;

export interface ScanResult {
  imported: number;
  skipped_duplicate: number;
  unsupported: number;
  failed: number;
  elapsed_ms: number;
  video_skipped?: number;
  suspected_moved?: number;
  total_files?: number;
  folder_path?: string;
  error?: string;
  notice?: string;
}

export interface LibraryFolder {
  id: number;
  path: string;
  added_at: number;
  last_scanned_at: number | null;
  video_skipped: number;
}

export interface LibraryStats {
  photo_count: number;
  video_skipped: number;
  earliest_taken_at: number | null;
  latest_taken_at: number | null;
  offline_count?: number;
}

export type ConflictPolicy = "skip" | "overwrite" | "rename";

export interface PhotoOpFailure {
  photo_id: number;
  file_name: string;
  file_path: string;
  reason: string;
}

export interface TransferConflict {
  photo_id: number;
  file_name: string;
  target_path: string;
}

export interface TransferPreflight {
  total: number;
  valid_count: number;
  conflicts: TransferConflict[];
  missing: PhotoOpFailure[];
  same_dir: PhotoOpFailure[];
}

export interface TransferredPhoto {
  photo_id: number;
  new_path: string;
  new_file_name: string;
  renamed: boolean;
}

export interface BatchTransferResult {
  succeeded: TransferredPhoto[];
  skipped: PhotoOpFailure[];
  missing: PhotoOpFailure[];
  failed: PhotoOpFailure[];
}

export interface BatchTrashResult {
  trashed_count: number;
  missing_cleaned_count: number;
  removed_ids: number[];
  failed: PhotoOpFailure[];
  thumb_cleanup_warnings: string[];
}

export interface ClipboardCopyResult {
  copied_count: number;
  missing: PhotoOpFailure[];
}

export interface BatchFavoriteResult {
  updated_ids: number[];
  favorite: boolean;
}

export type TagKind = "custom" | "auto" | "system";

export interface TagWithCount {
  id: number;
  name: string;
  kind: TagKind | string;
  color: string | null;
  photo_count: number;
}

export interface AutoTagReport {
  scanned: number;
  tagged: number;
  tags_created: number;
  elapsed_ms: number;
}

export interface PlaceSummary {
  tag_id: number;
  tag_name: string;
  name: string;
  is_fallback: boolean;
  photo_count: number;
  cover_thumb_path: string | null;
  earliest_taken_at: number | null;
  latest_taken_at: number | null;
}

export interface PlacesOverview {
  places: PlaceSummary[];
  fallback: PlaceSummary | null;
  gps_photo_count: number;
  resolved_photo_count: number;
}

export interface AutoTagStartEvent {
  trigger: string;
}

export interface AutoTagCompleteEvent {
  trigger: string;
  report?: AutoTagReport | null;
  error?: string | null;
}

export interface PersonSummary {
  id: number;
  name: string | null;
  display_name: string;
  is_named: boolean;
  photo_count: number;
  face_count: number;
  cover_path: string | null;
  tag_id: number | null;
  tag_name: string | null;
  earliest_taken_at: number | null;
  latest_taken_at: number | null;
}

export type PersonMergeNameRule =
  | "keep-target"
  | "inherit-source"
  | "both-named-keep-target"
  | "both-unnamed";

export interface PersonMergePreview {
  sources: PersonSummary[];
  target: PersonSummary;
  sourcePhotoTotal: number;
  sourceFaceTotal: number;
  targetPhotoCount: number;
  targetFaceCount: number;
  estimatedTotalPhotos: number;
  estimatedTotalFaces: number;
  resultingName: string;
  nameRule: PersonMergeNameRule;
  summaryText: string;
  nameNoticeText: string;
}

export interface RenameDuplicateMatch {
  conflictName: string;
  targetPerson: PersonSummary | null;
}

export interface FaceStats {
  photo_total: number;
  photo_scanned: number;
  photo_pending: number;
  face_total: number;
  person_total: number;
  unassigned_faces: number;
}

export type FaceScanPhase =
  | "idle"
  | "downloading"
  | "loading"
  | "scanning"
  | "clustering"
  | "done"
  | "cancelled"
  | "error";

export interface FaceScanProgress {
  phase: FaceScanPhase | string;
  total: number;
  done: number;
  faces_found: number;
  failed: number;
  current: string;
  download_file: string | null;
  download_received: number;
  download_total: number;
  message: string | null;
}

export interface FaceScanReport {
  status: "done" | "cancelled" | "error" | string;
  scanned: number;
  faces_found: number;
  failed: number;
  people_total: number;
  elapsed_ms: number;
  error: string | null;
}

export interface FaceScanStatus {
  running: boolean;
  progress: FaceScanProgress;
  stats: FaceStats;
  models_ready: boolean;
  model_dir: string;
  model_help: string;
}

// ───────────────────────── 智能搜索（Phase S1） ─────────────────────────

export interface DateRangeFilter {
  start: number;
  end: number;
  label: string;
}

export interface PlaceFilter {
  term: string;
  matched_tag_names: string[];
  known_in_library: boolean;
}

export interface PersonFilter {
  person_id: number;
  display_name: string;
  matched_alias?: string | null;
}

export interface TagFilter {
  tag_id: number;
  name: string;
}

export interface CameraFilter {
  query: string;
  label: string;
}

export interface StructuredFilters {
  date_range?: DateRangeFilter | null;
  places: PlaceFilter[];
  people: PersonFilter[];
  min_faces?: number | null;
  tags: TagFilter[];
  orientation?: "landscape" | "portrait" | string | null;
  is_favorite?: boolean | null;
  camera?: CameraFilter | null;
}

export interface ParseSpan {
  text: string;
  start: number;
  end: number;
  kind: string;
  rule_id: string;
}

export interface ParsedSearchQuery {
  raw_query: string;
  normalized_query: string;
  filters: StructuredFilters;
  semantic_text?: string | null;
  unresolved_aliases: string[];
  spans: ParseSpan[];
}

export type SearchSort = "relevance" | "taken_desc" | "taken_asc";

export interface SearchRequest {
  query: string;
  filters?: StructuredFilters | null;
  semantic_text?: string | null;
  sort?: SearchSort;
  offset?: number;
  limit?: number;
  record_history?: boolean;
}

export type SemanticConfidence = "high" | "medium" | "low";

export type MatchReason =
  | { kind: "date_match"; label: string }
  | { kind: "place_match"; label: string }
  | { kind: "person_match"; name: string }
  | { kind: "group_photo_match"; face_count: number }
  | { kind: "tag_match"; name: string }
  | { kind: "favorite_match" }
  | { kind: "orientation_match"; label: string }
  | { kind: "camera_match"; label: string }
  | { kind: "keyword_match"; query: string; channel: string }
  | {
      kind: "semantic";
      score: number;
      model_id: string;
      model_version?: number;
      confidence?: SemanticConfidence;
      low_confidence?: boolean;
      rank?: number | null;
    };

export interface SearchHit {
  photo: PhotoSummary;
  score: number;
  match_reasons: MatchReason[];
}

export type SemanticQueryStatus =
  | { status: "not_needed" }
  | { status: "used"; model_id: string; indexed: number; total: number }
  | { status: "partial_indexed"; model_id: string; indexed: number; total: number }
  | { status: "not_indexed"; total: number }
  | { status: "model_missing" }
  | { status: "model_corrupted"; reason: string }
  | { status: "disabled" }
  | { status: "error"; message: string };

export interface SemanticIndexStats {
  photo_total: number;
  photo_indexed: number;
  photo_pending: number;
  photo_failed: number;
  photo_skipped: number;
  embedding_count: number;
}

export type SemanticIndexPhase =
  | "idle"
  | "downloading"
  | "loading"
  | "indexing"
  | "paused"
  | "done"
  | "cancelled"
  | "error";

export interface SemanticIndexProgress {
  phase: SemanticIndexPhase | string;
  total: number;
  done: number;
  indexed: number;
  failed: number;
  skipped: number;
  current: string;
  download_file: string | null;
  download_received: number;
  download_total: number;
  message: string | null;
}

export interface SemanticIndexReport {
  status: "done" | "paused" | "cancelled" | "error" | string;
  indexed: number;
  failed: number;
  skipped: number;
  total_indexed_in_db: number;
  elapsed_ms: number;
  error: string | null;
}

export interface SemanticIndexStatus {
  running: boolean;
  paused: boolean;
  enabled: boolean;
  auto_index_on_import: boolean;
  min_similarity: number;
  relative_margin?: number;
  top_k?: number;
  model_id: string;
  model_version: number;
  models_state: "ready" | "missing" | "corrupted" | string;
  models_ready: boolean;
  model_source: string | null;
  model_dir: string;
  model_error: string | null;
  model_help: string;
  download_url_configured: boolean;
  download_base_url: string | null;
  progress: SemanticIndexProgress;
  stats: SemanticIndexStats;
}

export interface SemanticSettingsPatch {
  enabled?: boolean;
  auto_index_on_import?: boolean;
  min_similarity?: number;
  relative_margin?: number;
  top_k?: number;
  download_base_url?: string;
}

export interface FacetCount {
  kind: string;
  key: string;
  label: string;
  individual_count: number;
  without_count: number;
}

export interface RelaxHint {
  kind: string;
  key: string;
  label: string;
  relaxed_count: number;
  suggestion: string;
}

export interface SearchResponse {
  parsed: ParsedSearchQuery;
  items: SearchHit[];
  total: number;
  elapsed_ms: number;
  fts_enabled: boolean;
  semantic_status: SemanticQueryStatus;
  semantic_low_confidence?: boolean;
  semantic_low_confidence_reason?: string | null;
  facet_counts: FacetCount[];
  relax_hints: RelaxHint[];
}

export interface PersonAlias {
  alias: string;
  person_id: number;
  person_display_name: string;
  is_self: boolean;
  created_at: number;
}

export interface SearchSuggestions {
  history: string[];
  places: string[];
  people: PersonFilter[];
  tags: TagFilter[];
  cameras: string[];
}

// ───────────────────────── 按智能分类整理导出（复制 / 移动） ─────────────────────────

export type OrganizeMode = "copy" | "move";

export type OrganizeSource =
  | {
      kind: "photo_ids";
      ids: number[];
      preferred_tag_ids?: number[];
      context_category?: string | null;
      context_label?: string | null;
    }
  | {
      kind: "tag_ids";
      tag_ids: number[];
    }
  | {
      kind: "person_id";
      person_id: number;
    }
  | {
      kind: "person_ids";
      person_ids: number[];
    }
  | {
      kind: "time_buckets";
      buckets: string[];
    };

export interface OrganizeRequest {
  source: OrganizeSource;
  target_root: string;
  mode: OrganizeMode;
  template: string;
  conflict_policy: ConflictPolicy;
}

export interface OrganizeSkipBreakdown {
  video: number;
  decode_failed: number;
  missing: number;
  permission_denied?: number;
  same_path: number;
  conflict_skip: number;
}

export interface OrganizeFolderPreview {
  relative_dir: string;
  photo_count: number;
  bytes: number;
}

export interface OrganizeItemPreview {
  photo_id: number;
  file_name: string;
  relative_target: string;
  action: "write" | "rename" | "overwrite" | "skip" | string;
  conflict: boolean;
  skip_reason?: string | null;
  file_size: number;
}

export interface OrganizePreview {
  target_root: string;
  mode: OrganizeMode;
  template: string;
  conflict_policy: ConflictPolicy;
  total_photos: number;
  will_write_count: number;
  will_rename_count: number;
  will_overwrite_count: number;
  conflict_count: number;
  skipped_count: number;
  skip_breakdown: OrganizeSkipBreakdown;
  missing_samples?: PhotoOpFailure[];
  total_bytes: number;
  folder_count: number;
  folders: OrganizeFolderPreview[];
  sample_items: OrganizeItemPreview[];
}

export interface OrganizeProgress {
  phase: "idle" | "preparing" | "running" | "done" | "cancelled" | "error" | string;
  mode: OrganizeMode;
  total: number;
  done: number;
  succeeded: number;
  skipped: number;
  failed: number;
  written_bytes: number;
  current_file: string;
  current_target: string;
}

export interface OrganizeExportReport {
  status: "done" | "cancelled" | "error" | string;
  mode: OrganizeMode;
  target_root: string;
  total: number;
  succeeded: number;
  renamed: number;
  overwritten: number;
  skipped: number;
  skip_breakdown?: OrganizeSkipBreakdown;
  missing_samples?: PhotoOpFailure[];
  failed: number;
  written_bytes: number;
  elapsed_ms: number;
  failures: PhotoOpFailure[];
  error?: string | null;
}

// ───────────────────────── 照片库健康检查与自动重定位 ─────────────────────────

export interface LibraryHealthSummary {
  total_photos: number;
  online_count: number;
  offline_count: number;
  last_verified_at: number | null;
}

export interface LibraryAvailabilityReport {
  total_photos: number;
  online_count: number;
  offline_count: number;
  newly_marked_offline: number;
  newly_restored_online: number;
  verified_at: number;
  elapsed_ms: number;
}

export interface RelocateMatchSample {
  photo_id: number;
  old_path: string;
  new_path: string;
  old_file_name: string;
  new_file_name: string;
  content_hash: string;
  /** 修复前是否处于 offline 状态（为 true 表示本次路径修复将其恢复在线） */
  was_offline?: boolean;
}

export interface RelocateAmbiguousSample {
  photo_id: number;
  old_path: string;
  file_name: string;
  content_hash: string;
  candidate_paths: string[];
}

export interface RelocateMissingSample {
  photo_id: number;
  old_path: string;
  file_name: string;
  file_size: number;
  content_hash: string;
  taken_at: number | null;
  /** 失败原因分类码：missing_in_roots | ambiguous_candidates | permission_denied | unregistered_root | decode_failed | path_conflict | root_unreadable | io_error */
  reason_code?: string;
  /** 面向用户的中文失败原因说明 */
  reason?: string;
}

export interface RelocatePreview {
  total_photos: number;
  missing_count: number;
  fixable_count: number;
  ambiguous_count: number;
  unfound_count: number;
  scanned_roots: string[];
  unreadable_roots: string[];
  scanned_files: number;
  hashed_files: number;
  elapsed_ms: number;
  fixable_samples: RelocateMatchSample[];
  ambiguous_samples: RelocateAmbiguousSample[];
  unfound_samples: RelocateMissingSample[];
}

export interface RelocateApplyReport {
  relocated_count: number;
  ambiguous_count: number;
  unfound_count: number;
  marked_offline_count: number;
  restored_online_count: number;
  skipped_conflicts: number;
  updated_ids: number[];
  elapsed_ms: number;
  samples: RelocateMatchSample[];
  ambiguous_samples: RelocateAmbiguousSample[];
  unfound_samples: RelocateMissingSample[];
  scanned_roots?: string[];
  unreadable_roots?: string[];
  conflict_samples?: RelocateMissingSample[];
  restored_in_place_samples?: RelocateMatchSample[];
}

export interface ResolveAmbiguousResult {
  status: "updated" | "conflict_skipped" | string;
  photo_id: number;
  old_path: string;
  new_path: string;
  new_file_name: string;
  was_offline: boolean;
  conflict_photo_id: number | null;
  message: string;
}

export interface OfflinePhotoExportReport {
  exported_count: number;
  target_path: string;
}

export interface PurgeOfflineSample {
  photo_id: number;
  file_name: string;
  old_path: string;
  decode_status: string;
  reason_code: string;
  reason: string;
}

export interface PurgeOfflinePreview {
  offline_count: number;
  decode_failed_count: number;
  cache_file_count: number;
  cache_total_bytes: number;
  samples: PurgeOfflineSample[];
}

export interface PurgeOfflineFailure {
  photo_id: number | null;
  file_name: string;
  path: string;
  reason: string;
}

export interface PurgeOfflineResult {
  deleted_count: number;
  deleted_cache_files: number;
  freed_cache_bytes: number;
  deleted_ids: number[];
  failures: PurgeOfflineFailure[];
}

// ───────────────────────── 数据与存储（便携模式） ─────────────────────────

export type StorageMode = "portable" | "profile";

export type DataDirSource =
  | "env_override"
  | "portable_flag"
  | "portable_data_dir"
  | "profile_default"
  | "profile_fallback";

export interface DataStorageInfo {
  data_root: string;
  mode: StorageMode;
  source: DataDirSource | string;
  exe_dir: string | null;
  portable_data_dir: string | null;
  profile_dir: string;
  fallback_occurred: boolean;
  fallback_reason: string | null;
  attempted_dir: string | null;
  can_convert_to_portable: boolean;
  portable_already_prepared: boolean;
}

export interface ConvertToPortableReport {
  target_data_dir: string;
  flag_path: string;
  source_data_dir: string;
  copied_files: number;
  copied_bytes: number;
  rebased_cache_rows: number;
  original_preserved: boolean;
  message: string;
}
