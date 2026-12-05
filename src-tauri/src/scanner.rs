//! 照片扫描：遍历 → 查重哈希 → EXIF → 缩略图
//! 本模块不依赖 Tauri，可独立单元测试。

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::models::{ScanProgress, ScanResult};

/// 可解码的位图扩展名
const DECODE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "tif", "tiff"];
/// 登记但暂不解码
const UNSUPPORTED_EXTS: &[&str] = &["heic", "heif"];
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

pub struct ScanOutcome {
    pub photos: Vec<NewPhoto>,
    pub result: ScanResult,
    pub video_skipped: usize,
    /// 解码失败的文件路径（供 UI 展示与排查）
    pub failed_files: Vec<String>,
}

/// 扫描目录，产出待入库照片列表。
/// `existing_hashes`：库中已有哈希（查重）。
/// `on_progress`：每个文件处理后回调。
pub fn scan_dir(
    root: &Path,
    thumbs_dir: &Path,
    existing_hashes: &HashSet<String>,
    on_progress: impl Fn(ScanProgress),
) -> anyhow::Result<ScanOutcome> {
    let started = std::time::Instant::now();
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_skipped(e.path()))
    {
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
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
    let mut failed_files: Vec<String> = Vec::new();
    let mut result = ScanResult {
        imported: 0,
        skipped_duplicate: 0,
        unsupported: 0,
        failed: 0,
        elapsed_ms: 0,
    };
    let mut seen_this_run: HashSet<String> = HashSet::new();

    for (i, path) in entries.iter().enumerate() {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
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
                    Err(_) => {
                        result.failed += 1;
                        continue;
                    }
                };
                if existing_hashes.contains(&hash) || !seen_this_run.insert(hash.clone()) {
                    result.skipped_duplicate += 1;
                    continue;
                }
                let meta = std::fs::metadata(path)?;
                photos.push(NewPhoto {
                    file_path: path.to_string_lossy().into_owned(),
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
            FileKind::Image => match process_image(path, thumbs_dir) {
                Ok(mut p) => {
                    if existing_hashes.contains(&p.content_hash)
                        || !seen_this_run.insert(p.content_hash.clone())
                    {
                        result.skipped_duplicate += 1;
                        continue;
                    }
                    p.file_name = file_name;
                    photos.push(p);
                    result.imported += 1;
                }
                Err(err) => {
                    tracing::warn!("process failed {}: {err:#}", path.display());
                    failed_files.push(path.to_string_lossy().into_owned());
                    result.failed += 1;
                }
            },
        }
    }

    result.elapsed_ms = started.elapsed().as_millis();
    Ok(ScanOutcome {
        photos,
        result,
        video_skipped,
        failed_files,
    })
}

fn process_image(path: &Path, thumbs_dir: &Path) -> anyhow::Result<NewPhoto> {
    let content_hash = hash_file(path)?;
    let meta = std::fs::metadata(path)?;
    let exif = read_exif(path);

    // 解码 + 按 EXIF 方向转正
    let img = image::open(path)?;
    let orientation = exif.as_ref().and_then(|e| e.orientation);
    let img = apply_orientation(img, orientation);
    let (w, h) = (img.width() as i64, img.height() as i64);

    // 缩略图两档（已存在则跳过）；JPEG 不支持 alpha，统一转 RGB8 并显式指定质量
    std::fs::create_dir_all(thumbs_dir)?;
    let thumb_path = thumbs_dir.join(thumb_file_name(&content_hash, false));
    let preview_path = thumbs_dir.join(thumb_file_name(&content_hash, true));
    if !thumb_path.exists() {
        let t = resize_to_long_edge(&img, THUMB_LONG_EDGE);
        save_jpeg(&t, &thumb_path, THUMB_JPEG_QUALITY)?;
    }
    if !preview_path.exists() {
        let p = resize_to_long_edge(&img, PREVIEW_LONG_EDGE);
        save_jpeg(&p, &preview_path, PREVIEW_JPEG_QUALITY)?;
    }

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
        thumb_path: Some(thumb_path.to_string_lossy().into_owned()),
        preview_path: Some(preview_path.to_string_lossy().into_owned()),
    })
}

/// 为单张已有照片重建缩略图/预览图，返回 (thumb_path, preview_path)
pub fn regenerate_thumbs(
    file_path: &Path,
    thumbs_dir: &Path,
    content_hash: &str,
) -> anyhow::Result<(String, String)> {
    let exif = read_exif(file_path);
    let img = image::open(file_path)?;
    let orientation = exif.as_ref().and_then(|e| e.orientation);
    let img = apply_orientation(img, orientation);

    std::fs::create_dir_all(thumbs_dir)?;
    let thumb_path = thumbs_dir.join(thumb_file_name(content_hash, false));
    let preview_path = thumbs_dir.join(thumb_file_name(content_hash, true));

    let t = resize_to_long_edge(&img, THUMB_LONG_EDGE);
    save_jpeg(&t, &thumb_path, THUMB_JPEG_QUALITY)?;

    let p = resize_to_long_edge(&img, PREVIEW_LONG_EDGE);
    save_jpeg(&p, &preview_path, PREVIEW_JPEG_QUALITY)?;

    Ok((
        thumb_path.to_string_lossy().into_owned(),
        preview_path.to_string_lossy().into_owned(),
    ))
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
    if !matches!(ext.as_str(), "jpg" | "jpeg" | "tif" | "tiff") {
        return None; // kamadak-exif 支持 JPEG/TIFF 容器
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
    if let Some(Value::Ascii(v)) = get(Tag::DateTimeOriginal) {
        if let Some(s) = v.first() {
            out.taken_at = parse_exif_datetime(std::str::from_utf8(s).unwrap_or(""));
        }
    }
    out.camera_make = ascii_of(get(Tag::Make));
    out.camera_model = ascii_of(get(Tag::Model));
    out.lens_model = exif
        .get_field(Tag::LensModel, In::PRIMARY)
        .and_then(|f| ascii_of(Some(&f.value)));
    if let Some(Value::Short(v)) = get(Tag::PhotographicSensitivity) {
        out.iso = v.first().map(|&x| i64::from(x));
    }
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
        assert_eq!(classify(Path::new("a/x.HEIC")), FileKind::Unsupported);
        assert_eq!(classify(Path::new("a/v.MOV")), FileKind::Video);
        assert_eq!(classify(Path::new("a/notes.txt")), FileKind::Other);
        assert_eq!(classify(Path::new("a/noext")), FileKind::Other);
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

    /// 真实库验收：扫描 D:\照片（仅在本机存在该目录时运行）
    /// 显式执行：cargo test -- --ignored scan_real_library
    #[test]
    #[ignore]
    fn scan_real_library() {
        let root = Path::new("D:\\照片");
        if !root.is_dir() {
            eprintln!("跳过：无 D:\\照片");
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
        // D:\照片 实测构成：74 张位图 + 287 HEIC + 36 视频
        assert!(r.imported >= 70, "应导入手写实测的 70+ 张照片，实际 {}", r.imported);
        assert!(
            r.failed <= 2,
            "失败数应接近 0，实际 {}（见上方失败文件清单）",
            r.failed
        );
        assert!(r.unsupported > 200, "库中大量 HEIC，应登记为 unsupported");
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
