//! 人脸检测 + 特征提取引擎（纯 Rust，tract-onnx 推理，无外部动态库）
//!
//! 流水线与 immich / insightface 一致：
//! 1. **检测**：SCRFD（`det_*.onnx`），图像等比缩放后贴到 640×640 画布左上角，输出 3 个 FPN 层
//!    （stride 8/16/32，每格 2 个 anchor）的 score / bbox / 5 点关键点，解码后 NMS(0.4)
//! 2. **对齐**：5 点关键点 → ArcFace 112×112 标准模板的相似变换（2D Umeyama 闭式解），双线性采样
//! 3. **特征**：ArcFace（`w600k_*.onnx`）输出 512 维向量，L2 归一化后用余弦相似度比较
//!
//! 本模块不碰数据库和 Tauri，便于单测与在命令行里直接跑。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context};
use image::{imageops::FilterType, RgbImage};
use tract_onnx::prelude::*;

/// 检测网络固定输入边长（与 insightface / immich 默认一致）
pub const DET_SIZE: usize = 640;
/// ArcFace 对齐后输入边长
pub const ALIGNED_SIZE: usize = 112;
/// 头像裁剪输出边长（前端以圆形展示）
pub const AVATAR_SIZE: u32 = 192;
/// SCRFD 的三个 FPN 步长
const DET_STRIDES: [usize; 3] = [8, 16, 32];
const ANCHORS_PER_CELL: usize = 2;
const NMS_IOU: f32 = 0.4;

/// ArcFace 112×112 标准 5 点模板（左眼、右眼、鼻尖、左嘴角、右嘴角）
const ARCFACE_DST: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// 模型文件名（放在模型目录下）
pub const DET_MODEL_FILE: &str = "det.onnx";
pub const REC_MODEL_FILE: &str = "rec.onnx";

type Plan = Arc<TypedRunnableModel>;

/// 检测到的单张人脸（坐标为输入图像像素坐标）
#[derive(Debug, Clone)]
pub struct DetectedFace {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub score: f32,
    /// 5 个关键点（左眼、右眼、鼻尖、左嘴角、右嘴角）
    pub kps: [[f32; 2]; 5],
}

impl DetectedFace {
    pub fn width(&self) -> f32 {
        self.x2 - self.x1
    }
    pub fn height(&self) -> f32 {
        self.y2 - self.y1
    }
}

/// 一张人脸的完整分析结果
pub struct AnalyzedFace {
    pub face: DetectedFace,
    /// L2 归一化后的特征向量
    pub embedding: Vec<f32>,
    /// 方形头像（`AVATAR_SIZE`×`AVATAR_SIZE`）
    pub avatar: RgbImage,
}

/// 检测 + 识别引擎。内部模型是只读的 `Arc`，可跨线程共享（`Clone` 很便宜）。
#[derive(Clone)]
pub struct FaceEngine {
    det: Plan,
    rec: Plan,
}

/// 模型目录里两个文件是否都存在
pub fn models_present(dir: &Path) -> bool {
    dir.join(DET_MODEL_FILE).is_file() && dir.join(REC_MODEL_FILE).is_file()
}

impl FaceEngine {
    /// 从模型目录加载（`det.onnx` + `rec.onnx`），失败时错误信息里带路径
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let det_path = dir.join(DET_MODEL_FILE);
        let rec_path = dir.join(REC_MODEL_FILE);
        let det = load_plan(&det_path, DET_SIZE, DET_SIZE)
            .with_context(|| format!("加载人脸检测模型失败: {}", det_path.display()))?;
        let rec = load_plan(&rec_path, ALIGNED_SIZE, ALIGNED_SIZE)
            .with_context(|| format!("加载人脸识别模型失败: {}", rec_path.display()))?;
        Ok(Self { det, rec })
    }

    /// 检测人脸。`min_score` 为置信度下限，结果按置信度降序
    pub fn detect(&self, img: &RgbImage, min_score: f32) -> anyhow::Result<Vec<DetectedFace>> {
        let (w, h) = (img.width() as usize, img.height() as usize);
        if w < 16 || h < 16 {
            return Ok(Vec::new());
        }
        // 等比缩放 + 贴左上角（与 insightface 一致，空白处填 0 即归一化后的 -0.996）
        let ratio = h as f32 / w as f32;
        let (new_w, new_h) = if ratio > 1.0 {
            (((DET_SIZE as f32 / ratio) as usize).max(1), DET_SIZE)
        } else {
            (DET_SIZE, ((DET_SIZE as f32 * ratio) as usize).max(1))
        };
        let det_scale = new_h as f32 / h as f32;
        let resized = image::imageops::resize(img, new_w as u32, new_h as u32, FilterType::Triangle);

        let mut data = vec![0f32; 3 * DET_SIZE * DET_SIZE];
        let plane = DET_SIZE * DET_SIZE;
        // 画布空白区域：像素值 0 → (0-127.5)/128
        let blank = -127.5 / 128.0;
        data.iter_mut().for_each(|v| *v = blank);
        for y in 0..new_h {
            for x in 0..new_w {
                let p = resized.get_pixel(x as u32, y as u32).0;
                let idx = y * DET_SIZE + x;
                for c in 0..3 {
                    data[c * plane + idx] = (p[c] as f32 - 127.5) / 128.0;
                }
            }
        }
        let input = Tensor::from_shape(&[1, 3, DET_SIZE, DET_SIZE], &data)?;
        let outputs = self.det.run(tvec!(input.into()))?;
        if outputs.len() != 9 {
            bail!(
                "检测模型输出 {} 个张量，期望 9 个（3 层 × score/bbox/kps），请确认是带关键点的 SCRFD 模型",
                outputs.len()
            );
        }

        let mut cands: Vec<DetectedFace> = Vec::new();
        for (level, &stride) in DET_STRIDES.iter().enumerate() {
            let scores = tensor_f32(&outputs[level])?;
            let bboxes = tensor_f32(&outputs[level + 3])?;
            let kpss = tensor_f32(&outputs[level + 6])?;
            let grid = DET_SIZE / stride;
            let n = grid * grid * ANCHORS_PER_CELL;
            if scores.len() != n || bboxes.len() != n * 4 || kpss.len() != n * 10 {
                bail!(
                    "检测模型输出形状与预期不符 (stride {stride}: score={} bbox={} kps={}, 期望 {n}/{}/{})",
                    scores.len(),
                    bboxes.len(),
                    kpss.len(),
                    n * 4,
                    n * 10
                );
            }
            for i in 0..n {
                let score = scores[i];
                if score < min_score {
                    continue;
                }
                let cell = i / ANCHORS_PER_CELL;
                let cx = ((cell % grid) * stride) as f32;
                let cy = ((cell / grid) * stride) as f32;
                let s = stride as f32;
                let b = &bboxes[i * 4..i * 4 + 4];
                let k = &kpss[i * 10..i * 10 + 10];
                let mut kps = [[0f32; 2]; 5];
                for (j, kp) in kps.iter_mut().enumerate() {
                    kp[0] = (cx + k[j * 2] * s) / det_scale;
                    kp[1] = (cy + k[j * 2 + 1] * s) / det_scale;
                }
                cands.push(DetectedFace {
                    x1: (cx - b[0] * s) / det_scale,
                    y1: (cy - b[1] * s) / det_scale,
                    x2: (cx + b[2] * s) / det_scale,
                    y2: (cy + b[3] * s) / det_scale,
                    score,
                    kps,
                });
            }
        }
        Ok(nms(cands, NMS_IOU))
    }

    /// 对齐到 112×112 后提取 L2 归一化的特征向量
    pub fn embed(&self, img: &RgbImage, face: &DetectedFace) -> anyhow::Result<Vec<f32>> {
        let aligned = align_face(img, &face.kps);
        let plane = ALIGNED_SIZE * ALIGNED_SIZE;
        let mut data = vec![0f32; 3 * plane];
        for y in 0..ALIGNED_SIZE {
            for x in 0..ALIGNED_SIZE {
                let p = aligned.get_pixel(x as u32, y as u32).0;
                let idx = y * ALIGNED_SIZE + x;
                for c in 0..3 {
                    data[c * plane + idx] = (p[c] as f32 - 127.5) / 127.5;
                }
            }
        }
        let input = Tensor::from_shape(&[1, 3, ALIGNED_SIZE, ALIGNED_SIZE], &data)?;
        let outputs = self.rec.run(tvec!(input.into()))?;
        let out = tensor_f32(outputs.first().ok_or_else(|| anyhow!("识别模型没有输出"))?)?;
        if out.len() < 64 {
            bail!("识别模型输出维度异常: {}", out.len());
        }
        Ok(l2_normalize(&out))
    }

    /// 检测 + 特征 + 头像裁剪
    pub fn analyze(&self, img: &RgbImage, min_score: f32) -> anyhow::Result<Vec<AnalyzedFace>> {
        let faces = self.detect(img, min_score)?;
        let mut out = Vec::with_capacity(faces.len());
        for face in faces {
            let embedding = self.embed(img, &face)?;
            let avatar = crop_avatar(img, &face);
            out.push(AnalyzedFace {
                face,
                embedding,
                avatar,
            });
        }
        Ok(out)
    }
}

/// 把 tract 输出张量拷成连续的 `Vec<f32>`
fn tensor_f32(t: &Tensor) -> anyhow::Result<Vec<f32>> {
    Ok(t.to_plain_array_view::<f32>()?.iter().copied().collect())
}

fn load_plan(path: &Path, h: usize, w: usize) -> anyhow::Result<Plan> {
    let model = tract_onnx::onnx()
        .model_for_path(path)?
        .with_input_fact(0, f32::fact([1, 3, h, w]).into())?
        .into_optimized()?
        .into_runnable()?;
    Ok(model)
}

pub fn l2_normalize(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    v.iter().map(|x| x / norm).collect()
}

fn iou(a: &DetectedFace, b: &DetectedFace) -> f32 {
    let ix1 = a.x1.max(b.x1);
    let iy1 = a.y1.max(b.y1);
    let ix2 = a.x2.min(b.x2);
    let iy2 = a.y2.min(b.y2);
    let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
    let union = a.width() * a.height() + b.width() * b.height() - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// 非极大值抑制，返回按分数降序的保留框
pub fn nms(mut cands: Vec<DetectedFace>, iou_thr: f32) -> Vec<DetectedFace> {
    cands.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    let mut keep: Vec<DetectedFace> = Vec::new();
    for c in cands {
        if keep.iter().all(|k| iou(k, &c) <= iou_thr) {
            keep.push(c);
        }
    }
    keep
}

/// 5 点 → ArcFace 模板的 2D 相似变换（旋转 + 均匀缩放 + 平移，无镜像）
///
/// 返回 `[a, b, tx, ty]`，对应 `dst = [[a, -b], [b, a]] · src + [tx, ty]`
pub fn similarity_transform(src: &[[f32; 2]; 5], dst: &[[f32; 2]; 5]) -> [f32; 4] {
    let n = 5.0f32;
    let (mut smx, mut smy, mut dmx, mut dmy) = (0.0, 0.0, 0.0, 0.0);
    for i in 0..5 {
        smx += src[i][0];
        smy += src[i][1];
        dmx += dst[i][0];
        dmy += dst[i][1];
    }
    smx /= n;
    smy /= n;
    dmx /= n;
    dmy /= n;
    let (mut num_a, mut num_b, mut den) = (0.0, 0.0, 0.0);
    for i in 0..5 {
        let (sx, sy) = (src[i][0] - smx, src[i][1] - smy);
        let (dx, dy) = (dst[i][0] - dmx, dst[i][1] - dmy);
        num_a += sx * dx + sy * dy;
        num_b += sx * dy - sy * dx;
        den += sx * sx + sy * sy;
    }
    let den = den.max(1e-12);
    let a = num_a / den;
    let b = num_b / den;
    let tx = dmx - (a * smx - b * smy);
    let ty = dmy - (b * smx + a * smy);
    [a, b, tx, ty]
}

/// 用相似变换把人脸仿射到 112×112（双线性采样，越界填黑，与 cv2.warpAffine 默认行为一致）
pub fn align_face(img: &RgbImage, kps: &[[f32; 2]; 5]) -> RgbImage {
    let [a, b, tx, ty] = similarity_transform(kps, &ARCFACE_DST);
    // 逆变换：src = M⁻¹ (dst - t)
    let det = (a * a + b * b).max(1e-12);
    let (ia, ib) = (a / det, b / det);
    let mut out = RgbImage::new(ALIGNED_SIZE as u32, ALIGNED_SIZE as u32);
    for v in 0..ALIGNED_SIZE {
        for u in 0..ALIGNED_SIZE {
            let (dx, dy) = (u as f32 - tx, v as f32 - ty);
            let sx = ia * dx + ib * dy;
            let sy = -ib * dx + ia * dy;
            out.put_pixel(u as u32, v as u32, image::Rgb(sample_bilinear(img, sx, sy)));
        }
    }
    out
}

fn sample_bilinear(img: &RgbImage, x: f32, y: f32) -> [u8; 3] {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let x0 = x.floor();
    let y0 = y.floor();
    let fx = x - x0;
    let fy = y - y0;
    let (xi, yi) = (x0 as i64, y0 as i64);
    let px = |xx: i64, yy: i64| -> [f32; 3] {
        if xx < 0 || yy < 0 || xx >= w || yy >= h {
            [0.0; 3]
        } else {
            let p = img.get_pixel(xx as u32, yy as u32).0;
            [p[0] as f32, p[1] as f32, p[2] as f32]
        }
    };
    let (p00, p10, p01, p11) = (px(xi, yi), px(xi + 1, yi), px(xi, yi + 1), px(xi + 1, yi + 1));
    let mut out = [0u8; 3];
    for c in 0..3 {
        let top = p00[c] * (1.0 - fx) + p10[c] * fx;
        let bot = p01[c] * (1.0 - fx) + p11[c] * fx;
        out[c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// 以人脸框为中心裁剪方形头像（放大 1.6 倍留出头发/下巴，必要时平移以保证不越界）
pub fn crop_avatar(img: &RgbImage, face: &DetectedFace) -> RgbImage {
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let cx = (face.x1 + face.x2) / 2.0;
    let cy = (face.y1 + face.y2) / 2.0;
    let side = (face.width().max(face.height()) * 1.6).clamp(8.0, iw.min(ih));
    let x0 = (cx - side / 2.0).clamp(0.0, (iw - side).max(0.0));
    let y0 = (cy - side / 2.0).clamp(0.0, (ih - side).max(0.0));
    let (x0, y0, s) = (x0 as u32, y0 as u32, side as u32);
    let s = s.min(img.width() - x0).min(img.height() - y0).max(1);
    let cropped = image::imageops::crop_imm(img, x0, y0, s, s).to_image();
    image::imageops::resize(&cropped, AVATAR_SIZE, AVATAR_SIZE, FilterType::Triangle)
}

/// 两个已归一化向量的余弦相似度
#[inline]
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// 特征向量与 SQLite BLOB（小端 f32）互转
pub fn embedding_to_blob(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub fn blob_to_embedding(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// 解析模型目录：环境变量 > 传入的默认目录
pub fn resolve_model_dir(default_dir: PathBuf) -> PathBuf {
    match std::env::var("TIME_REEL_FACE_MODEL_DIR") {
        Ok(v) if !v.trim().is_empty() => PathBuf::from(v.trim()),
        _ => default_dir,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(x1: f32, y1: f32, x2: f32, y2: f32, score: f32) -> DetectedFace {
        DetectedFace {
            x1,
            y1,
            x2,
            y2,
            score,
            kps: [[0.0; 2]; 5],
        }
    }

    #[test]
    fn nms_suppresses_overlaps_and_keeps_best() {
        let kept = nms(
            vec![
                face(0.0, 0.0, 100.0, 100.0, 0.8),
                face(5.0, 5.0, 105.0, 105.0, 0.95),
                face(300.0, 300.0, 400.0, 400.0, 0.7),
            ],
            0.4,
        );
        assert_eq!(kept.len(), 2);
        assert!((kept[0].score - 0.95).abs() < 1e-6);
        assert!((kept[1].score - 0.7).abs() < 1e-6);
    }

    #[test]
    fn similarity_transform_recovers_known_transform() {
        // 构造：scale=2 旋转 30°，平移 (10,-5)
        let theta = 30f32.to_radians();
        let (a, b) = (2.0 * theta.cos(), 2.0 * theta.sin());
        let (tx, ty) = (10.0, -5.0);
        let mut src = [[0f32; 2]; 5];
        let mut dst = [[0f32; 2]; 5];
        for i in 0..5 {
            src[i] = [ARCFACE_DST[i][0] * 0.7 + 3.0, ARCFACE_DST[i][1] * 1.0 - 8.0 + i as f32];
            dst[i] = [
                a * src[i][0] - b * src[i][1] + tx,
                b * src[i][0] + a * src[i][1] + ty,
            ];
        }
        let [ra, rb, rtx, rty] = similarity_transform(&src, &dst);
        assert!((ra - a).abs() < 1e-3 && (rb - b).abs() < 1e-3);
        assert!((rtx - tx).abs() < 1e-2 && (rty - ty).abs() < 1e-2);
    }

    #[test]
    fn embedding_blob_roundtrip_and_normalize() {
        let v = l2_normalize(&[3.0, 4.0, 0.0]);
        assert!((v[0] - 0.6).abs() < 1e-6 && (v[1] - 0.8).abs() < 1e-6);
        let back = blob_to_embedding(&embedding_to_blob(&v));
        assert_eq!(v, back);
        assert!((dot(&v, &v) - 1.0).abs() < 1e-6);
    }

    /// 真实模型 + 真实照片的冒烟测试。需要环境变量：
    /// `TIME_REEL_FACE_MODEL_DIR`（含 det.onnx / rec.onnx）、`TIME_REEL_FACE_SAMPLES`（照片目录）。
    /// 没设置就跳过，不影响常规 `cargo test`。
    #[test]
    fn engine_smoke_on_sample_photos() {
        let (Ok(model_dir), Ok(samples)) = (
            std::env::var("TIME_REEL_FACE_MODEL_DIR"),
            std::env::var("TIME_REEL_FACE_SAMPLES"),
        ) else {
            eprintln!("跳过：未设置 TIME_REEL_FACE_MODEL_DIR / TIME_REEL_FACE_SAMPLES");
            return;
        };
        let t0 = std::time::Instant::now();
        let engine = FaceEngine::load(Path::new(&model_dir)).expect("加载模型");
        eprintln!("模型加载 {:?}", t0.elapsed());
        let mut files: Vec<_> = std::fs::read_dir(&samples)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png"))
            })
            .collect();
        files.sort();
        let out_dir = std::env::temp_dir().join("time-reel-face-smoke");
        let _ = std::fs::create_dir_all(&out_dir);
        let mut all: Vec<(String, usize, Vec<f32>)> = Vec::new();
        for f in &files {
            let img = image::open(f).unwrap().to_rgb8();
            let t = std::time::Instant::now();
            let faces = engine.analyze(&img, 0.5).unwrap();
            eprintln!(
                "{} ({}x{}): {} 张脸, 耗时 {:?}",
                f.file_name().unwrap().to_string_lossy(),
                img.width(),
                img.height(),
                faces.len(),
                t.elapsed()
            );
            for (i, a) in faces.iter().enumerate() {
                eprintln!(
                    "   #{i} score={:.3} box=({:.0},{:.0},{:.0},{:.0}) 边长={:.0}px dim={}",
                    a.face.score,
                    a.face.x1,
                    a.face.y1,
                    a.face.x2,
                    a.face.y2,
                    a.face.width().min(a.face.height()),
                    a.embedding.len()
                );
                let stem = f.file_stem().unwrap().to_string_lossy().to_string();
                let _ = a.avatar.save(out_dir.join(format!("{stem}_{i}.jpg")));
                all.push((format!("{stem}#{i}"), i, a.embedding.clone()));
            }
        }
        eprintln!("共 {} 张脸；头像输出在 {}", all.len(), out_dir.display());
        assert!(files.is_empty() || !all.is_empty(), "样例里一张脸都没检出");
        // 打印相似度分布（不同照片间最高相似度），用于调阈值
        let mut best_cross: Vec<f32> = Vec::new();
        for (i, (na, _, ea)) in all.iter().enumerate() {
            let mut best = -1.0f32;
            let mut who = String::new();
            for (j, (nb, _, eb)) in all.iter().enumerate() {
                if i == j || na.split('#').next() == nb.split('#').next() {
                    continue;
                }
                let s = dot(ea, eb);
                if s > best {
                    best = s;
                    who = nb.clone();
                }
            }
            best_cross.push(best);
            eprintln!("  {na} 在其他照片中最像 {who}: {best:.3}");
        }

        // 用生产聚类参数跑一遍，并把头像按人物重命名，便于肉眼核对
        let max_distance = std::env::var("TIME_REEL_MAXDIST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.5f32);
        let min_faces = std::env::var("TIME_REEL_MINFACES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2usize);
        let fvs: Vec<crate::face_cluster::FaceVec> = all
            .iter()
            .enumerate()
            .map(|(i, (_, _, e))| crate::face_cluster::FaceVec {
                id: i as i64,
                person_id: None,
                embedding: e.clone(),
            })
            .collect();
        let plan = crate::face_cluster::plan_clustering(
            &fvs,
            crate::face_cluster::ClusterParams {
                max_distance,
                min_faces,
            },
        );
        let mut groups: std::collections::BTreeMap<usize, Vec<String>> = Default::default();
        let mut unassigned: Vec<String> = Vec::new();
        for (i, (name, _, _)) in all.iter().enumerate() {
            match plan.assignments.iter().find(|(id, _)| *id == i as i64) {
                Some((_, crate::face_cluster::Target::New(n))) => {
                    groups.entry(*n).or_default().push(name.clone())
                }
                _ => unassigned.push(name.clone()),
            }
        }
        eprintln!(
            "聚类(max_distance={max_distance}, min_faces={min_faces}): {} 张脸 → {} 个人物，{} 张未归属",
            all.len(),
            plan.new_people,
            unassigned.len()
        );
        for (n, names) in &groups {
            eprintln!("  人物{n}: {}", names.join(", "));
        }
        eprintln!("  未归属: {}", unassigned.join(", "));
    }

    #[test]
    fn crop_avatar_stays_inside_image_and_is_square() {
        let img = RgbImage::from_pixel(200, 100, image::Rgb([10, 20, 30]));
        // 脸贴着右上角
        let f = face(170.0, 0.0, 200.0, 40.0, 0.9);
        let av = crop_avatar(&img, &f);
        assert_eq!((av.width(), av.height()), (AVATAR_SIZE, AVATAR_SIZE));
    }
}
