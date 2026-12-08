//! 规则自动打标签（可重复执行且幂等；GPS 地点由可插拔地理编码器解析并本地永久缓存，失败降级为「地点:有坐标」）
//!
//! 每条规则封装为独立函数并注册在 `RULES` 中，便于后续增量扩展。

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{Datelike, DateTime, Local};

pub const LOCATION_TAG_PREFIX: &str = "地点:";
pub const FALLBACK_LOCATION_TAG: &str = "地点:有坐标";

/// 自动打标签所需的照片只读字段快照
#[derive(Debug, Clone)]
pub struct AutoTagPhotoRow {
    pub id: i64,
    pub file_name: String,
    pub file_path: String,
    pub format: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub taken_at: Option<i64>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub focal_length: Option<f64>,
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
    pub decode_status: String,
}

/// 单条规则产生的标签描述
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedTag {
    pub name: String,
    pub kind: &'static str,
    pub source: &'static str,
}

/// 规则定义：独立函数 + 名称（用于命中统计日志）
pub struct AutoTagRule {
    pub id: &'static str,
    pub eval: fn(&AutoTagPhotoRow) -> Vec<GeneratedTag>,
}

/// 本地自动分类规则集合（新增规则只需在此追加）
pub const RULES: &[AutoTagRule] = &[
    AutoTagRule {
        id: "screenshot",
        eval: rule_screenshot,
    },
    AutoTagRule {
        id: "video",
        eval: rule_video,
    },
    AutoTagRule {
        id: "camera",
        eval: rule_camera,
    },
    AutoTagRule {
        id: "gps",
        eval: rule_gps,
    },
    AutoTagRule {
        id: "taken_date",
        eval: rule_taken_date,
    },
    AutoTagRule {
        id: "orientation",
        eval: rule_orientation,
    },
    AutoTagRule {
        id: "focal_length",
        eval: rule_focal_length,
    },
];

fn lowercase_ext(photo: &AutoTagPhotoRow) -> Option<String> {
    Path::new(&photo.file_name)
        .extension()
        .or_else(|| Path::new(&photo.file_path).extension())
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

fn non_empty_trimmed(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|v| !v.is_empty())
}

/// 规则 1：扩展名 png 且宽高比接近手机屏（9:16 ~ 9:20）且无相机信息 → `截图`
fn rule_screenshot(photo: &AutoTagPhotoRow) -> Vec<GeneratedTag> {
    let is_png = photo.format.eq_ignore_ascii_case("png")
        || lowercase_ext(photo).as_deref() == Some("png");
    if !is_png {
        return Vec::new();
    }

    let has_camera = non_empty_trimmed(photo.camera_make.as_deref()).is_some()
        || non_empty_trimmed(photo.camera_model.as_deref()).is_some();
    if has_camera {
        return Vec::new();
    }

    let (Some(w), Some(h)) = (photo.width, photo.height) else {
        return Vec::new();
    };
    if w <= 0 || h <= 0 || h <= w {
        return Vec::new();
    }

    // 9:20 = 0.45, 9:19.5 = 0.4615, 9:18 = 0.50, 9:16 = 0.5625；留少量容差覆盖常见机型分辨率
    let ratio = (w as f64) / (h as f64);
    if (0.43..=0.58).contains(&ratio) {
        vec![GeneratedTag {
            name: "截图".into(),
            kind: "system",
            source: "system",
        }]
    } else {
        Vec::new()
    }
}

/// 规则 2：decode_status 显示为视频格式或扩展名属于 mp4/mov/m4v → `视频`
fn rule_video(photo: &AutoTagPhotoRow) -> Vec<GeneratedTag> {
    let status_is_video = photo.decode_status.to_ascii_lowercase().contains("video");
    let fmt_lower = photo.format.to_ascii_lowercase();
    let fmt_is_video = matches!(fmt_lower.as_str(), "mp4" | "mov" | "m4v");
    let ext_is_video = matches!(
        lowercase_ext(photo).as_deref(),
        Some("mp4" | "mov" | "m4v")
    );

    if status_is_video || fmt_is_video || ext_is_video {
        vec![GeneratedTag {
            name: "视频".into(),
            kind: "system",
            source: "system",
        }]
    } else {
        Vec::new()
    }
}

/// 规则 3：有 camera_make / camera_model → `相机:<make>`（make 为空则用 model）
fn rule_camera(photo: &AutoTagPhotoRow) -> Vec<GeneratedTag> {
    let camera = non_empty_trimmed(photo.camera_make.as_deref())
        .or_else(|| non_empty_trimmed(photo.camera_model.as_deref()));
    match camera {
        Some(name) => vec![GeneratedTag {
            name: format!("相机:{name}"),
            kind: "auto",
            source: "auto",
        }],
        None => Vec::new(),
    }
}

/// 规则 4：有合法 GPS → 优先产出 `地点:<真实地名>`，未解析或失败则降级 `地点:有坐标`
pub fn rule_gps_with_location(
    photo: &AutoTagPhotoRow,
    resolved_location: Option<&str>,
) -> Vec<GeneratedTag> {
    match (photo.gps_latitude, photo.gps_longitude) {
        (Some(lat), Some(lon)) if crate::geocode::is_valid_gps(lat, lon) => {
            let name = match resolved_location.map(str::trim).filter(|s| !s.is_empty()) {
                Some(label) => format!("{LOCATION_TAG_PREFIX}{label}"),
                None => FALLBACK_LOCATION_TAG.into(),
            };
            vec![GeneratedTag {
                name,
                kind: "auto",
                source: "auto",
            }]
        }
        _ => Vec::new(),
    }
}

fn rule_gps(photo: &AutoTagPhotoRow) -> Vec<GeneratedTag> {
    rule_gps_with_location(photo, None)
}

/// 规则 5：按拍摄时间加年标签 `年份:YYYY`、月标签 `YYYY-MM`（本地时区，与时间轴一致）
fn rule_taken_date(photo: &AutoTagPhotoRow) -> Vec<GeneratedTag> {
    let Some(ts) = photo.taken_at else {
        return Vec::new();
    };
    let Some(utc) = DateTime::from_timestamp(ts, 0) else {
        return Vec::new();
    };
    let local = utc.with_timezone(&Local);
    let year = local.year();
    let month = local.month();
    vec![
        GeneratedTag {
            name: format!("年份:{year:04}"),
            kind: "auto",
            source: "auto",
        },
        GeneratedTag {
            name: format!("{year:04}-{month:02}"),
            kind: "auto",
            source: "auto",
        },
    ]
}

/// 规则 6：宽 > 高 → `横向`，否则 `竖向`
fn rule_orientation(photo: &AutoTagPhotoRow) -> Vec<GeneratedTag> {
    let (Some(w), Some(h)) = (photo.width, photo.height) else {
        return Vec::new();
    };
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    let name = if w > h { "横向" } else { "竖向" };
    vec![GeneratedTag {
        name: name.into(),
        kind: "auto",
        source: "auto",
    }]
}

/// 规则 7：焦距 < 35mm → `广角`，> 85mm → `长焦`（有 focal_length 时）
fn rule_focal_length(photo: &AutoTagPhotoRow) -> Vec<GeneratedTag> {
    let Some(fl) = photo.focal_length else {
        return Vec::new();
    };
    if !fl.is_finite() || fl <= 0.0 {
        return Vec::new();
    }
    if fl < 35.0 {
        vec![GeneratedTag {
            name: "广角".into(),
            kind: "auto",
            source: "auto",
        }]
    } else if fl > 85.0 {
        vec![GeneratedTag {
            name: "长焦".into(),
            kind: "auto",
            source: "auto",
        }]
    } else {
        Vec::new()
    }
}

/// 对单张照片执行全部规则（允许注入已解析的地名），并累加每条规则的命中计数
pub fn evaluate_photo_with_location(
    photo: &AutoTagPhotoRow,
    resolved_location: Option<&str>,
    rule_hits: &mut BTreeMap<&'static str, usize>,
) -> Vec<GeneratedTag> {
    let mut tags = Vec::new();
    for rule in RULES {
        let matched = if rule.id == "gps" {
            rule_gps_with_location(photo, resolved_location)
        } else {
            (rule.eval)(photo)
        };
        if !matched.is_empty() {
            *rule_hits.entry(rule.id).or_insert(0) += 1;
            tags.extend(matched);
        }
    }
    tags
}

/// 对单张照片执行全部纯本地规则（GPS 降级为 `地点:有坐标`）
#[allow(dead_code)]
pub fn evaluate_photo(
    photo: &AutoTagPhotoRow,
    rule_hits: &mut BTreeMap<&'static str, usize>,
) -> Vec<GeneratedTag> {
    evaluate_photo_with_location(photo, None, rule_hits)
}

/// 记录每条自动打标签规则的命中统计日志
pub fn log_rule_hits(
    scanned: usize,
    tagged: usize,
    tags_created: usize,
    elapsed_ms: u128,
    rule_hits: &BTreeMap<&'static str, usize>,
) {
    for rule in RULES {
        let hits = rule_hits.get(rule.id).copied().unwrap_or(0);
        tracing::info!("auto_tag_library rule={} hits={}", rule.id, hits);
    }
    tracing::info!(
        "auto_tag_library completed: scanned={}, tagged={}, tags_created={}, elapsed_ms={}",
        scanned,
        tagged,
        tags_created,
        elapsed_ms
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_photo() -> AutoTagPhotoRow {
        AutoTagPhotoRow {
            id: 1,
            file_name: "IMG_0001.jpg".into(),
            file_path: "/photos/IMG_0001.jpg".into(),
            format: "jpg".into(),
            width: Some(4000),
            height: Some(3000),
            taken_at: Some(1704067200),
            camera_make: Some("Canon".into()),
            camera_model: Some("EOS R5".into()),
            focal_length: Some(24.0),
            gps_latitude: Some(31.23),
            gps_longitude: Some(121.47),
            decode_status: "ok".into(),
        }
    }

    #[test]
    fn screenshot_rule_matches_phone_png_without_camera() {
        let mut p = sample_photo();
        p.file_name = "Screenshot_2025.png".into();
        p.format = "png".into();
        p.width = Some(1080);
        p.height = Some(2340); // 9:19.5
        p.camera_make = None;
        p.camera_model = None;
        let tags = rule_screenshot(&p);
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].name, "截图");
        assert_eq!(tags[0].kind, "system");

        // 有相机信息则不应判定为截图
        p.camera_model = Some("iPhone 15".into());
        assert!(rule_screenshot(&p).is_empty());
    }

    #[test]
    fn video_rule_matches_status_or_extension() {
        let mut p = sample_photo();
        p.file_name = "clip.MOV".into();
        p.format = "mov".into();
        assert_eq!(rule_video(&p)[0].name, "视频");

        let mut p2 = sample_photo();
        p2.decode_status = "video_unsupported".into();
        assert_eq!(rule_video(&p2)[0].name, "视频");
    }

    #[test]
    fn camera_gps_orientation_focal_rules_work() {
        let mut p = sample_photo();
        assert_eq!(rule_camera(&p)[0].name, "相机:Canon");
        assert_eq!(rule_gps(&p)[0].name, "地点:有坐标");
        assert_eq!(
            rule_gps_with_location(&p, Some("上海市·黄浦区"))[0].name,
            "地点:上海市·黄浦区"
        );
        assert_eq!(rule_gps_with_location(&p, Some("  "))[0].name, "地点:有坐标");
        assert_eq!(rule_orientation(&p)[0].name, "横向");
        assert_eq!(rule_focal_length(&p)[0].name, "广角");

        p.camera_make = Some("  ".into());
        assert_eq!(rule_camera(&p)[0].name, "相机:EOS R5");

        p.width = Some(3000);
        p.height = Some(4000);
        assert_eq!(rule_orientation(&p)[0].name, "竖向");

        p.focal_length = Some(135.0);
        assert_eq!(rule_focal_length(&p)[0].name, "长焦");

        p.focal_length = Some(50.0);
        assert!(rule_focal_length(&p).is_empty());
    }
}
