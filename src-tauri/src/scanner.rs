//! 照片扫描：遍历 → 查重哈希 → EXIF → 缩略图
//! 本模块不依赖 Tauri，可独立单元测试。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::heic::{self, HeicDecodeError};
use crate::models::{ScanProgress, ScanResult};

/// 可解码的位图扩展名（HEIC/HEIF 在 Windows 上经 WIC 解码，缺失扩展时自动降级为 unsupported）
const DECODE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "tif", "tiff", "heic", "heif"];
/// 登记但暂不解码的静态保留扩展名（运行时解码器不可用时也会动态降级为 unsupported）
const UNSUPPORTED_EXTS: &[&str] = &[];
/// 视频（MVP 跳过，仅计数）
const VIDEO_EXTS: &[&str] = &["mov", "mp4", "m4v", "avi"];

pub const THUMB_LONG_EDGE: u32 = 640;
pub const PREVIEW_LONG_EDGE: u32 = 2048;
pub const THUMB_JPEG_QUALITY: u8 = 90;
pub const PREVIEW_JPEG_QUALITY: u8 = 92;
/// 缓存版本号：修改缩略图尺寸/滤镜/质量时递增，确保老库升级后自动重建
pub const THUMB_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Unsupported,
    Video,
    Other,
}

/// 应跳过的目录/文件：隐藏目录（.dtrash/.git 等）、系统目录、macOS 资源叉（._*）、Thumbs.db
fn is_skipped(path: &Path) -> bool {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if name.starts_with('.') || name.eq_ignore_ascii_case("thumbs.db") {
            return true;
        }
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "$recycle.bin" | "system volume information"
        ) {
            return true;
        }
    }
    false
}

pub fn classify(path: &Path) -> FileKind {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some(e) if DECODE_EXTS.contains(&e) => FileKind::Image,
        Some(e) if UNSUPPORTED_EXTS.contains(&e) => FileKind::Unsupported,
        Some(e) if VIDEO_EXTS.contains(&e) => FileKind::Video,
        _ => FileKind::Other,
    }
}

/// 待入库的新照片（扫描阶段产物）
#[derive(Debug)]
pub struct NewPhoto {
    pub file_path: String,
    pub file_name: String,
    pub file_size: i64,
    pub content_hash: String,
    pub format: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub orientation: Option<i64>,
    pub taken_at: Option<i64>,
    pub taken_at_source: Option<String>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub iso: Option<i64>,
    pub aperture: Option<f64>,
    pub shutter_speed: Option<String>,
    pub focal_length: Option<f64>,
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
    pub decode_status: String,
    pub thumb_path: Option<String>,
    pub preview_path: Option<String>,
}

/// 扫描过程中发现的「疑似移动」条目（哈希已存在库中、记录的原路径已失效、在新路径找到同哈希文件）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuspectedMove {
    pub content_hash: String,
    pub old_path: String,
    pub new_path: String,
    pub file_name: String,
}

pub struct ScanOutcome {
    pub photos: Vec<NewPhoto>,
    pub result: ScanResult,
    pub video_skipped: usize,
    /// 疑似已移动的文件列表（哈希已存在且原路径已失效，交由重定位模块预览并确认更新）
    pub suspected_moves: Vec<SuspectedMove>,
    /// 解码失败的文件路径（供 UI 展示与排查）
    pub failed_files: Vec<String>,
    /// 遍历过程中因权限不足或其他 I/O 错误无法读取的条目数
    pub unreadable_entries: usize,
    /// 首条遍历错误信息（用于向用户解释权限/读取失败）
    pub first_walk_error: Option<String>,
    /// 本次扫描是否遇到因缺少系统 HEIF/HEVC 扩展而降级的 HEIC 文件
    pub heic_codec_unavailable: bool,
}

/// 单张照片解码错误（区分「源文件不存在」「缺少系统编解码器扩展」与「文件损坏/解码失败」）
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("{0}")]
    MissingSource(String),
    #[error("{0}")]
    CodecUnavailable(String),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// 已有照片恢复后的完整元数据与缩略图路径（用于自动恢复历史 unsupported HEIC 记录）
#[derive(Debug, Clone)]
pub struct RecoveredPhoto {
    pub width: i64,
    pub height: i64,
    pub orientation: Option<i64>,
    pub taken_at: Option<i64>,
    pub taken_at_source: Option<String>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub iso: Option<i64>,
    pub aperture: Option<f64>,
    pub shutter_speed: Option<String>,
    pub focal_length: Option<f64>,
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
    pub thumb_path: String,
    pub preview_path: String,
}

/// 规范化文件夹路径：去除首尾空白及非根目录尾部路径分隔符
pub fn normalize_folder_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed == "/" || trimmed == "\\" {
        return trimmed.to_string();
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() == 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return format!("{}:\\", bytes[0] as char);
    }
    let stripped = trimmed.trim_end_matches(['/', '\\']);
    let sb = stripped.as_bytes();
    if sb.len() == 2 && sb[0].is_ascii_alphabetic() && sb[1] == b':' {
        return format!("{stripped}\\");
    }
    if stripped.is_empty() {
        trimmed.chars().take(1).collect()
    } else {
        stripped.to_string()
    }
}

/// 校验目标文件夹存在、为目录且具备读取权限，返回可读的中文错误提示
pub fn validate_folder_readable(root: &Path) -> Result<(), String> {
    let display = root.display();
    if !root.exists() {
        return Err(format!("文件夹不存在：{display}"));
    }
    if !root.is_dir() {
        return Err(format!("所选路径不是文件夹：{display}"));
    }
    match std::fs::read_dir(root) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => Err(format!(
            "没有权限读取该文件夹：{display}，请检查文件夹访问权限"
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("文件夹不存在：{display}"))
        }
        Err(err) => Err(format!("无法读取该文件夹：{display}（{err}）")),
    }
}

/// 扫描目录，产出待入库照片列表（向后兼容入口）。
/// `existing_hashes`：库中已有哈希（查重）。
/// `on_progress`：每个文件处理后回调。
pub fn scan_dir(
    root: &Path,
    thumbs_dir: &Path,
    existing_hashes: &HashSet<String>,
    on_progress: impl Fn(ScanProgress),
) -> anyhow::Result<ScanOutcome> {
    let empty_paths = HashSet::new();
    scan_dir_with_paths(root, thumbs_dir, existing_hashes, &empty_paths, on_progress)
}

/// 扫描目录（同时支持按 content_hash 与 file_path 查重，并在解码前跳过重复文件）
pub fn scan_dir_with_paths(
    root: &Path,
    thumbs_dir: &Path,
    existing_hashes: &HashSet<String>,
    existing_paths: &HashSet<String>,
    on_progress: impl Fn(ScanProgress),
) -> anyhow::Result<ScanOutcome> {
    let empty_index: HashMap<String, String> = HashMap::new();
    scan_dir_internal(
        root,
        thumbs_dir,
        existing_hashes,
        existing_paths,
        &empty_index,
        on_progress,
    )
}

/// 扫描目录（传入 `content_hash -> recorded_file_path` 索引，精准区分「真实重复」与「原路径已失效的疑似移动」）
pub fn scan_dir_with_index(
    root: &Path,
    thumbs_dir: &Path,
    existing_by_hash: &HashMap<String, String>,
    existing_paths: &HashSet<String>,
    on_progress: impl Fn(ScanProgress),
) -> anyhow::Result<ScanOutcome> {
    let empty_hashes: HashSet<String> = HashSet::new();
    scan_dir_internal(
        root,
        thumbs_dir,
        &empty_hashes,
        existing_paths,
        existing_by_hash,
        on_progress,
    )
}

fn same_path_for_scan(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let na = normalize_folder_path(a).replace('\\', "/");
    let nb = normalize_folder_path(b).replace('\\', "/");
    if cfg!(windows)
        || (na.len() >= 2 && na.as_bytes()[1] == b':')
        || (nb.len() >= 2 && nb.as_bytes()[1] == b':')
    {
        na.eq_ignore_ascii_case(&nb)
    } else {
        na == nb
    }
}

enum ExistingMatch {
    New,
    Duplicate,
    SuspectedMove { old_path: String },
}

fn classify_existing_hash(
    hash: &str,
    path_str: &str,
    existing_hashes: &HashSet<String>,
    existing_paths: &HashSet<String>,
    existing_by_hash: &HashMap<String, String>,
) -> ExistingMatch {
    if let Some(old_path) = existing_by_hash.get(hash) {
        if same_path_for_scan(old_path, path_str) {
            return ExistingMatch::Duplicate;
        }
        // 原路径已经不在磁盘上 → 疑似用户把文件移到了新目录；若原路径仍在磁盘上 → 真实副本重复
        if !Path::new(old_path).exists() {
            return ExistingMatch::SuspectedMove {
                old_path: old_path.clone(),
            };
        }
        return ExistingMatch::Duplicate;
    }
    if existing_hashes.contains(hash) || existing_paths.contains(path_str) {
        return ExistingMatch::Duplicate;
    }
    ExistingMatch::New
}

fn scan_dir_internal(
    root: &Path,
    thumbs_dir: &Path,
    existing_hashes: &HashSet<String>,
    existing_paths: &HashSet<String>,
    existing_by_hash: &HashMap<String, String>,
    on_progress: impl Fn(ScanProgress),
) -> anyhow::Result<ScanOutcome> {
    validate_folder_readable(root).map_err(|msg| anyhow::anyhow!(msg))?;

    let started = std::time::Instant::now();
    on_progress(ScanProgress {
        total: 0,
        done: 0,
        current: "正在扫描目录…".into(),
    });

    let mut entries: Vec<PathBuf> = Vec::new();
    let mut unreadable_entries = 0usize;
    let mut first_walk_error: Option<String> = None;

    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_skipped(e.path()))
    {
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                unreadable_entries += 1;
                if first_walk_error.is_none() {
                    first_walk_error = Some(err.to_string());
                }
                tracing::warn!("walk error: {err}");
                continue;
            }
        };
        if entry.file_type().is_file() {
            entries.push(entry.into_path());
        }
    }
    entries.sort();

    let total = entries.len();
    let mut photos = Vec::new();
    let mut video_skipped = 0usize;
    let mut suspected_moves: Vec<SuspectedMove> = Vec::new();
    let mut seen_moved_hashes: HashSet<String> = HashSet::new();
    let mut failed_files: Vec<String> = Vec::new();
    let mut heic_codec_unavailable = false;
    let mut result = ScanResult {
        imported: 0,
        skipped_duplicate: 0,
        unsupported: 0,
        failed: 0,
        elapsed_ms: 0,
        video_skipped: 0,
        suspected_moved: 0,
        total_files: total,
        folder_path: Some(root.to_string_lossy().into_owned()),
        error: None,
        notice: None,
    };
    let mut seen_this_run: HashSet<String> = HashSet::new();

    for (i, path) in entries.iter().enumerate() {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path_str = path.to_string_lossy().into_owned();
        on_progress(ScanProgress {
            total,
            done: i + 1,
            current: file_name.clone(),
        });

        match classify(path) {
            FileKind::Video => {
                video_skipped += 1;
                continue;
            }
            FileKind::Other => continue,
            FileKind::Unsupported => {
                let hash = match hash_file(path) {
                    Ok(h) => h,
                    Err(err) => {
                        tracing::warn!("hash failed {}: {err:#}", path.display());
                        failed_files.push(path_str);
                        result.failed += 1;
                        continue;
                    }
                };
                match classify_existing_hash(
                    &hash,
                    &path_str,
                    existing_hashes,
                    existing_paths,
                    existing_by_hash,
                ) {
                    ExistingMatch::SuspectedMove { old_path } => {
                        if seen_moved_hashes.insert(hash.clone()) {
                            result.suspected_moved += 1;
                        }
                        suspected_moves.push(SuspectedMove {
                            content_hash: hash,
                            old_path,
                            new_path: path_str,
                            file_name,
                        });
                        continue;
                    }
                    ExistingMatch::Duplicate => {
                        result.skipped_duplicate += 1;
                        continue;
                    }
                    ExistingMatch::New => {
                        if !seen_this_run.insert(hash.clone()) {
                            result.skipped_duplicate += 1;
                            continue;
                        }
                    }
                }
                let meta = match std::fs::metadata(path) {
                    Ok(m) => m,
                    Err(err) => {
                        tracing::warn!("metadata failed {}: {err:#}", path.display());
                        failed_files.push(path_str);
                        result.failed += 1;
                        continue;
                    }
                };
                photos.push(NewPhoto {
                    file_path: path_str,
                    file_name,
                    file_size: meta.len() as i64,
                    content_hash: hash,
                    format: ext_of(path),
                    width: None,
                    height: None,
                    orientation: None,
                    taken_at: mtime_unix(&meta),
                    taken_at_source: Some("mtime".into()),
                    camera_make: None,
                    camera_model: None,
                    lens_model: None,
                    iso: None,
                    aperture: None,
                    shutter_speed: None,
                    focal_length: None,
                    gps_latitude: None,
                    gps_longitude: None,
                    decode_status: "unsupported".into(),
                    thumb_path: None,
                    preview_path: None,
                });
                result.unsupported += 1;
            }
            FileKind::Image => {
                // 先计算内容哈希查重，命中重复或疑似移动时跳过耗时的图像解码与缩略图生成
                let hash = match hash_file(path) {
                    Ok(h) => h,
                    Err(err) => {
                        tracing::warn!("hash failed {}: {err:#}", path.display());
                        failed_files.push(path_str);
                        result.failed += 1;
                        continue;
                    }
                };
                match classify_existing_hash(
                    &hash,
                    &path_str,
                    existing_hashes,
                    existing_paths,
                    existing_by_hash,
                ) {
                    ExistingMatch::SuspectedMove { old_path } => {
                        if seen_moved_hashes.insert(hash.clone()) {
                            result.suspected_moved += 1;
                        }
                        suspected_moves.push(SuspectedMove {
                            content_hash: hash,
                            old_path,
                            new_path: path_str,
                            file_name,
                        });
                        continue;
                    }
                    ExistingMatch::Duplicate => {
                        result.skipped_duplicate += 1;
                        continue;
                    }
                    ExistingMatch::New => {
                        if !seen_this_run.insert(hash.clone()) {
                            result.skipped_duplicate += 1;
                            continue;
                        }
                    }
                }
                match process_image_with_hash(path, thumbs_dir, hash.clone()) {
                    Ok(mut p) => {
                        p.file_name = file_name;
                        photos.push(p);
                        result.imported += 1;
                    }
                    Err(DecodeError::CodecUnavailable(reason)) => {
                        if !heic_codec_unavailable {
                            tracing::warn!("系统缺少 HEIF/HEVC 解码器扩展，降级登记: {reason}");
                        }
                        heic_codec_unavailable = true;
                        match build_unsupported_photo(path, file_name, hash) {
                            Ok(p) => {
                                photos.push(p);
                                result.unsupported += 1;
                            }
                            Err(err) => {
                                tracing::warn!("fallback metadata failed {}: {err:#}", path.display());
                                failed_files.push(path_str);
                                result.failed += 1;
                            }
                        }
                    }
                    Err(DecodeError::MissingSource(reason)) => {
                        tracing::warn!("source missing during scan {}: {reason}", path.display());
                        failed_files.push(path_str);
                        result.failed += 1;
                    }
                    Err(DecodeError::Failed(err)) => {
                        tracing::warn!("process failed {}: {err:#}", path.display());
                        failed_files.push(path_str);
                        result.failed += 1;
                    }
                }
            }
        }
    }

    result.video_skipped = video_skipped;
    result.elapsed_ms = started.elapsed().as_millis();
    Ok(ScanOutcome {
        photos,
        result,
        video_skipped,
        suspected_moves,
        failed_files,
        unreadable_entries,
        first_walk_error,
        heic_codec_unavailable,
    })
}

/// 统一解码位图并完成方向转正：
/// - HEIC/HEIF 走 Windows WIC 解码（WIC 已按容器 irot 转正，仅在 WIC 报告剩余方向 2..=8 时额外旋转）
/// - 其他格式走 `image::open` + EXIF `Orientation` 转正（保持原有行为不变）
fn decode_image_with_orientation(
    path: &Path,
    exif_orientation: Option<u32>,
) -> Result<image::DynamicImage, DecodeError> {
    if heic::is_heic_path(path) {
        let decoded = heic::decode_heic(path).map_err(|e| match e {
            HeicDecodeError::MissingSource(msg) => DecodeError::MissingSource(msg),
            HeicDecodeError::CodecUnavailable(msg) => DecodeError::CodecUnavailable(msg),
            HeicDecodeError::DecodeFailed(msg) => DecodeError::Failed(anyhow::anyhow!(msg)),
        })?;
        let img = match decoded.remaining_orientation {
            Some(o @ 2..=8) => apply_orientation(decoded.image, Some(o)),
            _ => decoded.image,
        };
        Ok(img)
    } else {
        let img = image::open(path).map_err(|e| DecodeError::Failed(e.into()))?;
        Ok(apply_orientation(img, exif_orientation))
    }
}

/// 无法获取系统解码器时降级构造 `unsupported` 照片记录，仍尽量提取 EXIF 拍摄时间与参数
fn build_unsupported_photo(
    path: &Path,
    file_name: String,
    content_hash: String,
) -> anyhow::Result<NewPhoto> {
    let meta = std::fs::metadata(path)?;
    let exif = read_exif(path);
    let orientation = exif.as_ref().and_then(|e| e.orientation);
    let (taken_at, taken_at_source) = match exif.as_ref().and_then(|e| e.taken_at) {
        Some(t) => (Some(t), Some("exif".to_string())),
        None => (mtime_unix(&meta), Some("mtime".to_string())),
    };
    let e = exif.unwrap_or_default();
    Ok(NewPhoto {
        file_path: path.to_string_lossy().into_owned(),
        file_name,
        file_size: meta.len() as i64,
        content_hash,
        format: ext_of(path),
        width: None,
        height: None,
        orientation: orientation.map(|o| o as i64),
        taken_at,
        taken_at_source,
        camera_make: e.camera_make,
        camera_model: e.camera_model,
        lens_model: e.lens_model,
        iso: e.iso,
        aperture: e.aperture,
        shutter_speed: e.shutter_speed,
        focal_length: e.focal_length,
        gps_latitude: e.gps_latitude,
        gps_longitude: e.gps_longitude,
        decode_status: "unsupported".into(),
        thumb_path: None,
        preview_path: None,
    })
}

/// 生成两档缩略图（若 `overwrite` 为 false 且已存在则跳过）
fn write_thumb_pair(
    img: &image::DynamicImage,
    thumbs_dir: &Path,
    content_hash: &str,
    overwrite: bool,
) -> anyhow::Result<(String, String)> {
    std::fs::create_dir_all(thumbs_dir)?;
    let thumb_path = thumbs_dir.join(thumb_file_name(content_hash, false));
    let preview_path = thumbs_dir.join(thumb_file_name(content_hash, true));

    let need_preview = overwrite || !preview_path.exists();
    let need_thumb = overwrite || !thumb_path.exists();

    if need_preview {
        let preview_rgb = resize_to_long_edge(img, PREVIEW_LONG_EDGE);
        save_jpeg(&preview_rgb, &preview_path, PREVIEW_JPEG_QUALITY)?;
        if need_thumb {
            // 先降采样到 2048 再降采样到 640，画质一致且大图缩放显著提速
            let preview_dyn = image::DynamicImage::ImageRgb8(preview_rgb);
            let thumb_rgb = resize_to_long_edge(&preview_dyn, THUMB_LONG_EDGE);
            save_jpeg(&thumb_rgb, &thumb_path, THUMB_JPEG_QUALITY)?;
        }
    } else if need_thumb {
        let thumb_rgb = resize_to_long_edge(img, THUMB_LONG_EDGE);
        save_jpeg(&thumb_rgb, &thumb_path, THUMB_JPEG_QUALITY)?;
    }

    Ok((
        thumb_path.to_string_lossy().into_owned(),
        preview_path.to_string_lossy().into_owned(),
    ))
}

fn process_image_with_hash(
    path: &Path,
    thumbs_dir: &Path,
    content_hash: String,
) -> Result<NewPhoto, DecodeError> {
    let meta = std::fs::metadata(path).map_err(|e| DecodeError::Failed(e.into()))?;
    let exif = read_exif(path);

    // 解码 + 方向转正
    let orientation = exif.as_ref().and_then(|e| e.orientation);
    let img = decode_image_with_orientation(path, orientation)?;
    let (w, h) = (img.width() as i64, img.height() as i64);

    // 缩略图两档（已存在则跳过）；JPEG 不支持 alpha，统一转 RGB8 并显式指定质量
    let (thumb_path, preview_path) = write_thumb_pair(&img, thumbs_dir, &content_hash, false)?;

    let (taken_at, taken_at_source) = match exif.as_ref().and_then(|e| e.taken_at) {
        Some(t) => (Some(t), Some("exif".to_string())),
        None => (mtime_unix(&meta), Some("mtime".to_string())),
    };

    let e = exif.unwrap_or_default();
    Ok(NewPhoto {
        file_path: path.to_string_lossy().into_owned(),
        file_name: String::new(), // 调用方填
        file_size: meta.len() as i64,
        content_hash,
        format: ext_of(path),
        width: Some(w),
        height: Some(h),
        orientation: orientation.map(|o| o as i64),
        taken_at,
        taken_at_source,
        camera_make: e.camera_make,
        camera_model: e.camera_model,
        lens_model: e.lens_model,
        iso: e.iso,
        aperture: e.aperture,
        shutter_speed: e.shutter_speed,
        focal_length: e.focal_length,
        gps_latitude: e.gps_latitude,
        gps_longitude: e.gps_longitude,
        decode_status: "ok".into(),
        thumb_path: Some(thumb_path),
        preview_path: Some(preview_path),
    })
}

/// 恢复单张历史 `unsupported` / 无原因误标 `failed` 照片：解码、补全 EXIF 与尺寸，并生成缩略图/预览图。
/// 明确区分源文件不存在（`DecodeError::MissingSource`）与真实解码失败（`DecodeError::Failed`），
/// 杜绝因文件暂时移走而永久误标为 `decode_status = 'failed'`。
pub fn recover_photo(
    file_path: &Path,
    thumbs_dir: &Path,
    content_hash: &str,
) -> Result<RecoveredPhoto, DecodeError> {
    let meta = match std::fs::metadata(file_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(DecodeError::MissingSource(format!(
                "源文件不存在：{}",
                file_path.display()
            )));
        }
        Err(e) => return Err(DecodeError::Failed(e.into())),
    };
    let exif = read_exif(file_path);
    let orientation = exif.as_ref().and_then(|e| e.orientation);
    let img = decode_image_with_orientation(file_path, orientation)?;
    let (w, h) = (img.width() as i64, img.height() as i64);

    let (thumb_path, preview_path) = write_thumb_pair(&img, thumbs_dir, content_hash, true)?;

    let (taken_at, taken_at_source) = match exif.as_ref().and_then(|e| e.taken_at) {
        Some(t) => (Some(t), Some("exif".to_string())),
        None => (mtime_unix(&meta), Some("mtime".to_string())),
    };

    let e = exif.unwrap_or_default();
    Ok(RecoveredPhoto {
        width: w,
        height: h,
        orientation: orientation.map(|o| o as i64),
        taken_at,
        taken_at_source,
        camera_make: e.camera_make,
        camera_model: e.camera_model,
        lens_model: e.lens_model,
        iso: e.iso,
        aperture: e.aperture,
        shutter_speed: e.shutter_speed,
        focal_length: e.focal_length,
        gps_latitude: e.gps_latitude,
        gps_longitude: e.gps_longitude,
        thumb_path,
        preview_path,
    })
}

/// 为单张已有照片重建缩略图/预览图，返回 (thumb_path, preview_path)
pub fn regenerate_thumbs(
    file_path: &Path,
    thumbs_dir: &Path,
    content_hash: &str,
) -> anyhow::Result<(String, String)> {
    let exif = read_exif(file_path);
    let orientation = exif.as_ref().and_then(|e| e.orientation);
    let img = decode_image_with_orientation(file_path, orientation)
        .map_err(|e| anyhow::anyhow!(e))?;
    write_thumb_pair(&img, thumbs_dir, content_hash, true)
}

/// 计算等比缩放后的目标尺寸：长边为 `min(原长边, long_edge)`，不放大，四舍五入且短边不小于 1。
pub fn thumb_target(w: u32, h: u32, long_edge: u32) -> (u32, u32) {
    if w == 0 || h == 0 || long_edge == 0 {
        return (w, h);
    }
    let max_side = w.max(h);
    if max_side <= long_edge {
        return (w, h);
    }
    if w >= h {
        let new_h = ((h as f64) * (long_edge as f64) / (w as f64))
            .round()
            .max(1.0) as u32;
        (long_edge, new_h)
    } else {
        let new_w = ((w as f64) * (long_edge as f64) / (h as f64))
            .round()
            .max(1.0) as u32;
        (new_w, long_edge)
    }
}

/// 生成带版本号的缩略图/预览图缓存文件名，参数升级后自动重建。
pub fn thumb_file_name(hash: &str, is_preview: bool) -> String {
    let suffix = if is_preview { "p" } else { "t" };
    format!("{hash}_{suffix}{THUMB_VERSION}.jpg")
}

/// 等比缩放到目标长边并转为 RGB8：原图不大于目标时保持原尺寸不放大；
/// 缩小时用 Lanczos3 替代快速三角滤波 thumbnail()，显著提升缩略图边缘锐度与细节。
fn resize_to_long_edge(img: &image::DynamicImage, long_edge: u32) -> image::RgbImage {
    let (src_w, src_h) = (img.width(), img.height());
    let (dst_w, dst_h) = thumb_target(src_w, src_h, long_edge);
    if (dst_w, dst_h) == (src_w, src_h) {
        return img.to_rgb8();
    }
    img.resize_exact(dst_w, dst_h, image::imageops::FilterType::Lanczos3)
        .into_rgb8()
}

/// 显式控制 JPEG 压缩质量写入磁盘（缩略图 90 / 预览图 92），避免默认质量 75 损失细节。
fn save_jpeg(img: &image::RgbImage, path: &Path, quality: u8) -> anyhow::Result<()> {
    use std::io::Write;
    let mut file = std::io::BufWriter::new(File::create(path)?);
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, quality);
    img.write_with_encoder(encoder)?;
    file.flush()?;
    Ok(())
}

fn hash_file(path: &Path) -> anyhow::Result<String> {
    let mut f = BufReader::new(File::open(path)?);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn mtime_unix(meta: &std::fs::Metadata) -> Option<i64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

// ---------------- EXIF ----------------

#[derive(Debug, Default)]
pub struct ExifData {
    pub orientation: Option<u32>,
    pub taken_at: Option<i64>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub iso: Option<i64>,
    pub aperture: Option<f64>,
    pub shutter_speed: Option<String>,
    pub focal_length: Option<f64>,
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
}

pub fn read_exif(path: &Path) -> Option<ExifData> {
    let ext = ext_of(path);
    if !matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "tif" | "tiff" | "heic" | "heif"
    ) {
        return None; // kamadak-exif 0.6 原生支持 JPEG/TIFF/HEIF(ISOBMFF) 容器
    }
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let exif = exif::Reader::new().read_from_container(&mut reader).ok()?;
    let mut out = ExifData::default();

    use exif::{In, Tag, Value};
    let get = |tag: Tag| exif.get_field(tag, In::PRIMARY).map(|f| &f.value);

    if let Some(Value::Short(v)) = get(Tag::Orientation) {
        out.orientation = v.first().copied().map(u32::from);
    }
    for dt_tag in [Tag::DateTimeOriginal, Tag::DateTimeDigitized, Tag::DateTime] {
        if let Some(Value::Ascii(v)) = get(dt_tag) {
            if let Some(s) = v.first() {
                if let Some(ts) = parse_exif_datetime(std::str::from_utf8(s).unwrap_or("")) {
                    out.taken_at = Some(ts);
                    break;
                }
            }
        }
    }
    out.camera_make = ascii_of(get(Tag::Make));
    out.camera_model = ascii_of(get(Tag::Model));
    out.lens_model = exif
        .get_field(Tag::LensModel, In::PRIMARY)
        .and_then(|f| ascii_of(Some(&f.value)));
    out.iso = match get(Tag::PhotographicSensitivity) {
        Some(Value::Short(v)) => v.first().map(|&x| i64::from(x)),
        Some(Value::Long(v)) => v.first().map(|&x| i64::from(x)),
        _ => None,
    };
    out.aperture = get(Tag::FNumber).and_then(rational_f64);
    out.shutter_speed = get(Tag::ExposureTime)
        .and_then(rational_pair)
        .map(|(n, d)| fmt_shutter(n, d));
    out.focal_length = get(Tag::FocalLength).and_then(rational_f64);
    out.gps_latitude = gps_coord(&exif, Tag::GPSLatitude, Tag::GPSLatitudeRef);
    out.gps_longitude = gps_coord(&exif, Tag::GPSLongitude, Tag::GPSLongitudeRef);
    Some(out)
}

fn ascii_of(v: Option<&exif::Value>) -> Option<String> {
    match v {
        Some(exif::Value::Ascii(vv)) => vv
            .first()
            .map(|s| String::from_utf8_lossy(s).trim().to_string())
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

fn rational_pair(v: &exif::Value) -> Option<(u64, u64)> {
    match v {
        exif::Value::Rational(r) => r.first().map(|x| (x.num as u64, x.denom as u64)),
        _ => None,
    }
}

fn rational_f64(v: &exif::Value) -> Option<f64> {
    rational_pair(v).and_then(|(n, d)| {
        if d == 0 {
            None
        } else {
            Some(n as f64 / d as f64)
        }
    })
}

fn gps_coord(exif_data: &exif::Exif, coord: exif::Tag, reff: exif::Tag) -> Option<f64> {
    use exif::{In, Value};
    let coord_v = match exif_data.get_field(coord, In::PRIMARY).map(|f| &f.value) {
        Some(Value::Rational(r)) if r.len() >= 3 => r,
        _ => return None,
    };
    let deg = coord_v[0].num as f64 / coord_v[0].denom.max(1) as f64;
    let min = coord_v[1].num as f64 / coord_v[1].denom.max(1) as f64;
    let sec = coord_v[2].num as f64 / coord_v[2].denom.max(1) as f64;
    let mut val = deg + min / 60.0 + sec / 3600.0;
    if let Some(Value::Ascii(a)) = exif_data.get_field(reff, In::PRIMARY).map(|f| &f.value) {
        if let Some(r) = a.first().and_then(|b| b.first()) {
            if *r == b'S' || *r == b'W' {
                val = -val;
            }
        }
    }
    Some(val)
}

/// "YYYY:MM:DD HH:MM:SS" → unix 秒（解释为本地时间；EXIF 无时区）
pub fn parse_exif_datetime(s: &str) -> Option<i64> {
    use chrono::TimeZone;
    let s = s.trim();
    let naive = chrono::NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S").ok()?;
    match chrono::Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => Some(dt.timestamp()),
        _ => Some(naive.and_utc().timestamp()),
    }
}

/// 快门速度有理数 → "1/250" 或 "2s"
pub fn fmt_shutter(num: u64, den: u64) -> String {
    if den == 0 {
        return "-".into();
    }
    if num == 0 {
        return "-".into();
    }
    if num >= den {
        let secs = num as f64 / den as f64;
        return format!("{secs:.1}s");
    }
    // 约分到 1/x 形式
    let ratio = den as f64 / num as f64;
    format!("1/{:.0}", ratio.round())
}

/// 按 EXIF Orientation 转正（1-8）
pub fn apply_orientation(img: image::DynamicImage, orientation: Option<u32>) -> image::DynamicImage {
    match orientation {
        Some(2) => img.fliph(),
        Some(3) => img.rotate180(),
        Some(4) => img.rotate180().fliph(),
        Some(5) => img.rotate90().fliph(),
        Some(6) => img.rotate90(),
        Some(7) => img.rotate270().fliph(),
        Some(8) => img.rotate270(),
        _ => img,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;

    #[test]
    fn classify_by_ext() {
        assert_eq!(classify(Path::new("a/JPG")), FileKind::Other); // 无扩展名语义
        assert_eq!(classify(Path::new("a/IMG_0314.JPG")), FileKind::Image);
        assert_eq!(classify(Path::new("a/照片.png")), FileKind::Image);
        assert_eq!(classify(Path::new("a/x.HEIC")), FileKind::Image);
        assert_eq!(classify(Path::new("a/x.heif")), FileKind::Image);
        assert_eq!(classify(Path::new("a/v.MOV")), FileKind::Video);
        assert_eq!(classify(Path::new("a/notes.txt")), FileKind::Other);
        assert_eq!(classify(Path::new("a/noext")), FileKind::Other);
    }

    #[test]
    fn scan_dir_handles_corrupt_heic_gracefully() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-corrupt-heic-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("photos");
        let thumbs = base.join("thumbs");
        std::fs::create_dir_all(&dir).unwrap();

        // 放一张正常 PNG + 一张损坏的 HEIC
        let ok_img = image::DynamicImage::new_rgb8(64, 48);
        ok_img.save(dir.join("good.png")).unwrap();
        std::fs::write(dir.join("broken.heic"), b"corrupt heic payload").unwrap();

        let out = scan_dir(&dir, &thumbs, &HashSet::new(), |_| {}).unwrap();
        assert_eq!(out.result.imported, 1, "正常图片不应受损坏 HEIC 影响");
        if heic::is_codec_available() {
            assert_eq!(out.result.failed, 1, "有扩展时损坏 HEIC 应计入 failed");
            assert_eq!(out.result.unsupported, 0);
        } else {
            assert_eq!(
                out.result.unsupported, 1,
                "无扩展环境下 HEIC 应优雅降级为 unsupported"
            );
            assert!(out.heic_codec_unavailable);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parse_datetime_ok() {
        let t = parse_exif_datetime("2023:05:01 12:34:56").unwrap();
        // 本地时间解释；转换为 UTC 后年份应落在合理区间
        let dt = chrono::DateTime::from_timestamp(t, 0).unwrap();
        let year = dt.naive_utc().year();
        assert!((2022..=2024).contains(&year));
        assert!(parse_exif_datetime("not a date").is_none());
        assert!(parse_exif_datetime("").is_none());
    }

    #[test]
    fn shutter_format() {
        assert_eq!(fmt_shutter(1, 250), "1/250");
        assert_eq!(fmt_shutter(10, 2500), "1/250");
        assert_eq!(fmt_shutter(2, 1), "2.0s");
        assert_eq!(fmt_shutter(0, 5), "-");
        assert_eq!(fmt_shutter(5, 0), "-");
    }

    #[test]
    fn orientation_swap() {
        let img = image::DynamicImage::new_rgb8(100, 50);
        let rotated = apply_orientation(img, Some(6));
        assert_eq!((rotated.width(), rotated.height()), (50, 100));
        let same = apply_orientation(rotated, Some(1));
        assert_eq!((same.width(), same.height()), (50, 100));
    }

    #[test]
    fn thumb_target_dimensions() {
        // 横图
        assert_eq!(thumb_target(4000, 3000, 640), (640, 480));
        // 竖图
        assert_eq!(thumb_target(3000, 4000, 640), (480, 640));
        // 方图小于目标：不放大
        assert_eq!(thumb_target(500, 500, 640), (500, 500));
        // 方图大于目标：等比缩小
        assert_eq!(thumb_target(2000, 2000, 640), (640, 640));
        // 极端细长：四舍五入且不小于 1
        assert_eq!(thumb_target(4000, 10, 640), (640, 2));
        assert_eq!(thumb_target(4000, 1, 640), (640, 1));
        assert_eq!(thumb_target(1, 4000, 640), (1, 640));
        // 刚好等于目标长边：保持原尺寸
        assert_eq!(thumb_target(640, 480, 640), (640, 480));
    }

    #[test]
    fn thumb_file_name_versioned() {
        assert_eq!(
            thumb_file_name("abc123", false),
            format!("abc123_t{THUMB_VERSION}.jpg")
        );
        assert_eq!(
            thumb_file_name("abc123", true),
            format!("abc123_p{THUMB_VERSION}.jpg")
        );
        assert_eq!(thumb_file_name("abc123", false), "abc123_t2.jpg");
        assert_eq!(thumb_file_name("abc123", true), "abc123_p2.jpg");
    }

    #[test]
    fn resize_no_upscale_and_jpeg_save() {
        let big = image::DynamicImage::new_rgb8(1000, 500);
        let resized = resize_to_long_edge(&big, THUMB_LONG_EDGE);
        assert_eq!((resized.width(), resized.height()), (640, 320));

        let small = image::DynamicImage::new_rgb8(300, 200);
        let kept = resize_to_long_edge(&small, THUMB_LONG_EDGE);
        assert_eq!((kept.width(), kept.height()), (300, 200));

        let out_path = std::env::temp_dir().join("time-reel-thumb-quality-test.jpg");
        save_jpeg(&resized, &out_path, THUMB_JPEG_QUALITY).unwrap();
        let decoded = image::open(&out_path).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (640, 320));
        let _ = std::fs::remove_file(&out_path);
    }

    #[test]
    fn regenerate_thumbs_creates_versioned_files() {
        let base = std::env::temp_dir().join("time-reel-regen-test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let src = base.join("source.png");
        let img = image::DynamicImage::new_rgb8(1200, 800);
        img.save(&src).unwrap();

        let thumbs_dir = base.join("thumbs");
        let (thumb, preview) = regenerate_thumbs(&src, &thumbs_dir, "deadbeef").unwrap();
        assert!(thumb.ends_with(&thumb_file_name("deadbeef", false)));
        assert!(preview.ends_with(&thumb_file_name("deadbeef", true)));

        let t_img = image::open(&thumb).unwrap();
        assert_eq!((t_img.width(), t_img.height()), (640, 427));
        let p_img = image::open(&preview).unwrap();
        assert_eq!((p_img.width(), p_img.height()), (1200, 800));

        // 不存在的文件应返回错误
        let missing = base.join("missing.jpg");
        assert!(regenerate_thumbs(&missing, &thumbs_dir, "deadbeef").is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn normalize_folder_path_cases() {
        assert_eq!(normalize_folder_path("  D:\\Photos\\  "), "D:\\Photos");
        assert_eq!(normalize_folder_path("D:\\Photos\\\\"), "D:\\Photos");
        assert_eq!(normalize_folder_path("D:\\"), "D:\\");
        assert_eq!(normalize_folder_path("D:/"), "D:\\");
        assert_eq!(normalize_folder_path("/home/user/photos/"), "/home/user/photos");
        assert_eq!(normalize_folder_path("/"), "/");
        assert_eq!(normalize_folder_path("   "), "");
    }

    #[test]
    fn validate_folder_handles_missing_and_non_dir() {
        let base = std::env::temp_dir().join("time-reel-validate-test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let missing = base.join("does-not-exist");
        let err = validate_folder_readable(&missing).unwrap_err();
        assert!(err.contains("不存在"), "实际错误: {err}");

        let file_path = base.join("sample.txt");
        std::fs::write(&file_path, b"hello").unwrap();
        let err = validate_folder_readable(&file_path).unwrap_err();
        assert!(err.contains("不是文件夹"), "实际错误: {err}");

        assert!(validate_folder_readable(&base).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_dir_empty_dedup_and_append_mtime_fallback() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-scan-append-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let dir_empty = base.join("empty");
        let dir_a = base.join("folder_a");
        let dir_b = base.join("folder_b");
        let thumbs = base.join("thumbs");
        std::fs::create_dir_all(&dir_empty).unwrap();
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();

        // 1. 空目录扫描
        let empty_out = scan_dir(&dir_empty, &thumbs, &HashSet::new(), |_| {}).unwrap();
        assert_eq!(empty_out.result.imported, 0);
        assert_eq!(empty_out.result.total_files, 0);

        // 2. 在 folder_a 放入两张不同图片（无 EXIF，应回退 mtime）
        let img1 = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            64,
            64,
            image::Rgb([10, 20, 30]),
        ));
        let img2 = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            64,
            64,
            image::Rgb([200, 100, 50]),
        ));
        let p1 = dir_a.join("a1.png");
        let p2 = dir_a.join("a2.png");
        img1.save(&p1).unwrap();
        img2.save(&p2).unwrap();

        // 测试闭包需要递增计数：用 Cell 绕开 `Fn` 只读捕获的限制（不改生产签名）
        let progress_count = std::cell::Cell::new(0usize);
        let out_a = scan_dir(&dir_a, &thumbs, &HashSet::new(), |_| {
            progress_count.set(progress_count.get() + 1);
        })
        .unwrap();
        assert_eq!(out_a.result.imported, 2);
        assert_eq!(out_a.result.skipped_duplicate, 0);
        assert!(progress_count.get() >= 2);
        assert!(out_a.photos.iter().all(|p| p.taken_at.is_some()));
        assert!(out_a
            .photos
            .iter()
            .all(|p| p.taken_at_source.as_deref() == Some("mtime")));

        let mut existing_hashes: HashSet<String> =
            out_a.photos.iter().map(|p| p.content_hash.clone()).collect();

        // 3. 同一文件夹重复导入：不产生重复照片
        let out_a_dup = scan_dir(&dir_a, &thumbs, &existing_hashes, |_| {}).unwrap();
        assert_eq!(out_a_dup.result.imported, 0);
        assert_eq!(out_a_dup.result.skipped_duplicate, 2);

        // 4. 追加第二个文件夹：含 1 张与 folder_a 内容相同的重复图 + 1 张新图
        std::fs::copy(&p1, dir_b.join("copy_of_a1.png")).unwrap();
        let img3 = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            80,
            40,
            image::Rgb([20, 220, 120]),
        ));
        img3.save(dir_b.join("b_new.png")).unwrap();

        let out_b = scan_dir(&dir_b, &thumbs, &existing_hashes, |_| {}).unwrap();
        assert_eq!(out_b.result.imported, 1);
        assert_eq!(out_b.result.skipped_duplicate, 1);
        for p in &out_b.photos {
            existing_hashes.insert(p.content_hash.clone());
        }
        assert_eq!(existing_hashes.len(), 3);

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 真实库验收：扫描 D:\Photos（仅在本机存在该目录时运行）
    /// 显式执行：cargo test -- --ignored scan_real_library
    #[test]
    #[ignore]
    fn scan_real_library() {
        let root = Path::new("D:\\Photos");
        if !root.is_dir() {
            eprintln!("跳过：无 D:\\Photos");
            return;
        }
        let thumbs = std::env::temp_dir().join("time-reel-test-thumbs");
        let outcome = scan_dir(root, &thumbs, &HashSet::new(), |_| {}).unwrap();
        let r = &outcome.result;
        eprintln!(
            "扫描结果: imported={} dup={} unsupported={} failed={} videos={} 耗时={}ms",
            r.imported, r.skipped_duplicate, r.unsupported, r.failed, outcome.video_skipped, r.elapsed_ms
        );
        for f in &outcome.failed_files {
            eprintln!("失败文件: {f}");
        }
        // D:\Photos 实测构成：74+ 张常规位图 + 280+ HEIC + 36 视频
        if heic::is_codec_available() {
            assert!(
                r.imported >= 300,
                "开启 WIC HEIC 解码后应导入 300+ 张照片（含 HEIC），实际 {}",
                r.imported
            );
            assert_eq!(r.unsupported, 0, "有 HEIF 扩展时不应有 unsupported");
        } else {
            assert!(r.imported >= 70, "应导入 70+ 张常规照片，实际 {}", r.imported);
            assert!(r.unsupported > 200, "无 HEIF 扩展时 HEIC 应优雅降级为 unsupported");
        }
        assert!(
            r.failed <= 2,
            "失败数应接近 0，实际 {}（见上方失败文件清单）",
            r.failed
        );
        assert!(outcome.video_skipped >= 30, "应跳过 30+ 视频");
        // EXIF 应至少在部分 JPEG 上生效
        let with_exif_time = outcome
            .photos
            .iter()
            .filter(|p| p.taken_at_source.as_deref() == Some("exif"))
            .count();
        assert!(with_exif_time > 0, "应有照片解析出 EXIF 拍摄时间");
        // 缩略图应真实落盘
        let thumbs_made = outcome
            .photos
            .iter()
            .filter(|p| p.thumb_path.as_ref().is_some_and(|t| Path::new(t).exists()))
            .count();
        assert_eq!(thumbs_made, r.imported, "每张成功导入的照片都应有缩略图");
    }
}
