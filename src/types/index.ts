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

export interface ThumbComplete {
  rebuilt: number;
  failed: number;
}

export interface ScanResult {
  imported: number;
  skipped_duplicate: number;
  unsupported: number;
  failed: number;
  elapsed_ms: number;
  video_skipped?: number;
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
}

export type ConflictPolicy = "skip" | "rename";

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
