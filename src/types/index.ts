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

export interface ScanResult {
  imported: number;
  skipped_duplicate: number;
  unsupported: number;
  failed: number;
  elapsed_ms: number;
}

export interface LibraryStats {
  photo_count: number;
  video_skipped: number;
  earliest_taken_at: number | null;
  latest_taken_at: number | null;
}
