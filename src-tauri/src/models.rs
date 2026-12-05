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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryStats {
    pub photo_count: i64,
    pub video_skipped: i64,
    pub earliest_taken_at: Option<i64>,
    pub latest_taken_at: Option<i64>,
}
