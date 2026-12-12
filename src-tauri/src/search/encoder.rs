//! 跨模态语义编码器（Phase S2.1：OFA-Sys Chinese-CLIP RN50 + 纯 Rust `tract-onnx 0.23`）
//!
//! 本模块不依赖 `tauri` 与 `sqlx`，同时被主工程 `src-tauri/src/search` 与独立冒烟工具
//! `tools/clip-smoke` 直接复用，避免预处理与 WordPiece 分词逻辑出现双份维护。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::{anyhow, Context, Result};
use image::imageops::FilterType;
use image::{DynamicImage, RgbImage};
use tract_onnx::prelude::*;

pub const CN_CLIP_RN50_MODEL_ID: &str = "cn-clip-rn50";
/// 更换权重导出形态、预处理或分词规则时必须递增此版本号，绝不跨版本混算向量
pub const CN_CLIP_RN50_MODEL_VERSION: i64 = 1;
pub const CN_CLIP_RN50_DIM: usize = 1024;

pub const IMG_SIZE: usize = 224;
pub const CONTEXT_LEN: usize = 52;
pub const CLIP_MEAN: [f32; 3] = [0.48145466, 0.4578275, 0.40821073];
pub const CLIP_STD: [f32; 3] = [0.26862954, 0.26130258, 0.27577711];

/// 官方 cn_clip 1.6.0 BERT 中文词表（MIT 许可，21,128 词条，109 KB 纯文本）
/// 允许模型目录内放置外部 `vocab.txt` 覆盖；缺失时自动回退内嵌词表，使随包分发只需两个 ONNX 文件。
const BUILTIN_CN_CLIP_VOCAB: &str = include_str!("cn_clip_vocab.txt");

pub type RunnablePlan = Arc<TypedRunnableModel>;

/// 纯 Rust BERT WordPiece 中文分词器（与官方 `cn_clip.clip.tokenize` 逐位一致）
#[derive(Debug, Clone)]
pub struct BertTokenizer {
    vocab: HashMap<String, i64>,
    cls_id: i64,
    sep_id: i64,
    unk_id: i64,
}

impl BertTokenizer {
    pub fn builtin() -> Result<Self> {
        Self::from_vocab_str(BUILTIN_CN_CLIP_VOCAB)
    }

    pub fn from_vocab_file(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("读取 vocab.txt 失败: {}", path.display()))?;
        Self::from_vocab_str(&content)
    }

    pub fn from_vocab_str(content: &str) -> Result<Self> {
        let mut vocab = HashMap::with_capacity(22_000);
        for (idx, line) in content.lines().enumerate() {
            let tok = line.trim();
            if !tok.is_empty() {
                vocab.insert(tok.to_string(), idx as i64);
            }
        }
        let cls_id = *vocab.get("[CLS]").ok_or_else(|| anyhow!("vocab 缺少 [CLS]"))?;
        let sep_id = *vocab.get("[SEP]").ok_or_else(|| anyhow!("vocab 缺少 [SEP]"))?;
        let unk_id = *vocab.get("[UNK]").ok_or_else(|| anyhow!("vocab 缺少 [UNK]"))?;
        Ok(Self {
            vocab,
            cls_id,
            sep_id,
            unk_id,
        })
    }

    fn is_cjk(c: char) -> bool {
        let cp = c as u32;
        (0x4E00..=0x9FFF).contains(&cp)
            || (0x3400..=0x4DBF).contains(&cp)
            || (0x20000..=0x2A6DF).contains(&cp)
            || (0x2A700..=0x2B73F).contains(&cp)
            || (0x2B740..=0x2B81F).contains(&cp)
            || (0x2B820..=0x2CEAF).contains(&cp)
            || (0xF900..=0xFAFF).contains(&cp)
            || (0x2F800..=0x2FA1F).contains(&cp)
    }

    fn is_punct(c: char) -> bool {
        let cp = c as u32;
        (33..=47).contains(&cp)
            || (58..=64).contains(&cp)
            || (91..=96).contains(&cp)
            || (123..=126).contains(&cp)
            || c.is_ascii_punctuation()
            || matches!(
                c,
                '，' | '。'
                    | '！'
                    | '？'
                    | '、'
                    | '；'
                    | '：'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '（'
                    | '）'
                    | '《'
                    | '》'
            )
    }

    fn tokenize_basic(&self, text: &str) -> Vec<String> {
        let mut spaced = String::with_capacity(text.len() * 2);
        for c in text.chars() {
            if c == '\0' || c == '\u{FFFD}' || (c.is_control() && !c.is_whitespace()) {
                continue;
            }
            if c.is_whitespace() {
                spaced.push(' ');
            } else if Self::is_cjk(c) {
                spaced.push(' ');
                spaced.push(c);
                spaced.push(' ');
            } else {
                spaced.push(c);
            }
        }
        let mut out = Vec::new();
        for tok in spaced.split_whitespace() {
            let lower = tok.to_lowercase();
            let mut buf = String::new();
            for c in lower.chars() {
                if Self::is_punct(c) {
                    if !buf.is_empty() {
                        out.push(std::mem::take(&mut buf));
                    }
                    out.push(c.to_string());
                } else {
                    buf.push(c);
                }
            }
            if !buf.is_empty() {
                out.push(buf);
            }
        }
        out
    }

    fn wordpiece(&self, token: &str) -> Vec<i64> {
        let chars: Vec<char> = token.chars().collect();
        if chars.len() > 200 {
            return vec![self.unk_id];
        }
        let mut sub_ids = Vec::new();
        let mut start = 0usize;
        while start < chars.len() {
            let mut end = chars.len();
            let mut found = None;
            while start < end {
                let mut piece = String::new();
                if start > 0 {
                    piece.push_str("##");
                }
                for &c in &chars[start..end] {
                    piece.push(c);
                }
                if let Some(&id) = self.vocab.get(&piece) {
                    found = Some(id);
                    break;
                }
                end -= 1;
            }
            if let Some(id) = found {
                sub_ids.push(id);
                start = end;
            } else {
                return vec![self.unk_id];
            }
        }
        sub_ids
    }

    pub fn encode(&self, text: &str, context_len: usize) -> Vec<i64> {
        let mut ids = vec![0i64; context_len];
        let mut seq = Vec::with_capacity(context_len);
        seq.push(self.cls_id);
        for tok in self.tokenize_basic(text) {
            for id in self.wordpiece(&tok) {
                if seq.len() < context_len.saturating_sub(1) {
                    seq.push(id);
                }
            }
        }
        seq.push(self.sep_id);
        for (i, &id) in seq.iter().take(context_len).enumerate() {
            ids[i] = id;
        }
        ids
    }
}

/// EXIF Orientation 校正（与 `scanner::apply_orientation` 等价，独立保留避免模块耦合）
#[allow(dead_code)]
pub fn apply_exif_orientation(img: DynamicImage, orientation: Option<u32>) -> DynamicImage {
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

/// 对齐 `cn_clip.clip.utils.image_transform(224)`:
/// 直接 `Resize((224, 224), BICUBIC)`（非 CenterCrop）+ CLIP mean/std 归一化，输出 CHW `[3,224,224]`。
pub fn preprocess_rgb_image(rgb: &RgbImage) -> Vec<f32> {
    let resized =
        image::imageops::resize(rgb, IMG_SIZE as u32, IMG_SIZE as u32, FilterType::CatmullRom);
    let plane = IMG_SIZE * IMG_SIZE;
    let mut data = vec![0.0f32; 3 * plane];
    for y in 0..IMG_SIZE {
        for x in 0..IMG_SIZE {
            let p = resized.get_pixel(x as u32, y as u32);
            let idx = y * IMG_SIZE + x;
            data[idx] = (p[0] as f32 / 255.0 - CLIP_MEAN[0]) / CLIP_STD[0];
            data[plane + idx] = (p[1] as f32 / 255.0 - CLIP_MEAN[1]) / CLIP_STD[1];
            data[2 * plane + idx] = (p[2] as f32 / 255.0 - CLIP_MEAN[2]) / CLIP_STD[2];
        }
    }
    data
}

/// 从磁盘解码并预处理图片（原图路径可传 EXIF orientation；缩略图/预览图传 `None`）
pub fn preprocess_image_path(
    path: &Path,
    orientation: Option<u32>,
) -> Result<(u32, u32, Vec<f32>)> {
    let dyn_img =
        image::open(path).with_context(|| format!("解码图片失败: {}", path.display()))?;
    let dyn_img = apply_exif_orientation(dyn_img, orientation);
    let (w, h) = (dyn_img.width(), dyn_img.height());
    let rgb = dyn_img.to_rgb8();
    Ok((w, h, preprocess_rgb_image(&rgb)))
}

pub fn load_vision_plan(path: &Path) -> Result<RunnablePlan> {
    let model = onnx()
        .model_for_path(path)
        .with_context(|| format!("解析视觉 ONNX 失败: {}", path.display()))?
        .with_input_fact(0, f32::fact([1, 3, IMG_SIZE, IMG_SIZE]).into())
        .context("设置视觉模型静态输入 [1,3,224,224] f32 失败")?
        .into_optimized()
        .context("视觉模型 into_optimized() 失败")?
        .into_runnable()
        .context("视觉模型 into_runnable() 失败")?;
    Ok(model)
}

pub fn load_text_plan(path: &Path) -> Result<RunnablePlan> {
    let model = onnx()
        .model_for_path(path)
        .with_context(|| format!("解析文本 ONNX 失败: {}", path.display()))?
        .with_input_fact(0, i64::fact([1, CONTEXT_LEN]).into())
        .context("设置文本模型静态输入 [1,52] i64 失败")?
        .into_optimized()
        .context("文本模型 into_optimized() 失败")?
        .into_runnable()
        .context("文本模型 into_runnable() 失败")?;
    Ok(model)
}

pub fn run_vision_tensor(plan: &RunnablePlan, data: &[f32]) -> Result<Vec<f32>> {
    let input = Tensor::from_shape(&[1, 3, IMG_SIZE, IMG_SIZE], data)?;
    let outputs = plan.run(tvec!(input.into()))?;
    let view = outputs[0].to_plain_array_view::<f32>()?;
    Ok(view.iter().copied().collect())
}

pub fn run_text_tokens(plan: &RunnablePlan, ids: &[i64]) -> Result<Vec<f32>> {
    let input = Tensor::from_shape(&[1, CONTEXT_LEN], ids)?;
    let outputs = plan.run(tvec!(input.into()))?;
    let view = outputs[0].to_plain_array_view::<f32>()?;
    Ok(view.iter().copied().collect())
}

pub fn l2_norm(v: &[f32]) -> f64 {
    v.iter()
        .map(|&x| (x as f64) * (x as f64))
        .sum::<f64>()
        .sqrt()
}

pub fn l2_normalize(v: &[f32]) -> (Vec<f32>, f64) {
    let n = l2_norm(v);
    let denom = n.max(1e-12) as f32;
    (v.iter().map(|&x| x / denom).collect(), n)
}

pub fn cosine_sim_f64(a: &[f32], b: &[f32]) -> f64 {
    assert_eq!(a.len(), b.len());
    let dot: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| (x as f64) * (y as f64))
        .sum();
    let na = l2_norm(a).max(1e-12);
    let nb = l2_norm(b).max(1e-12);
    dot / (na * nb)
}

#[allow(dead_code)]
#[inline]
pub fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let mut sum = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        sum += x * y;
    }
    sum
}

#[allow(dead_code)]
pub fn encode_embedding_f32_le(v: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(v.len() * 4);
    for &x in v {
        bytes.extend_from_slice(&x.to_le_bytes());
    }
    bytes
}

#[allow(dead_code)]
pub fn decode_embedding_f32_le(blob: &[u8], expected_dim: usize) -> Result<Vec<f32>> {
    let expected_bytes = expected_dim * 4;
    if blob.len() != expected_bytes {
        anyhow::bail!(
            "向量 BLOB 字节数异常: got {}, expected {} (dim={})",
            blob.len(),
            expected_bytes,
            expected_dim
        );
    }
    let mut out = Vec::with_capacity(expected_dim);
    for chunk in blob.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
}

/// 可插拔跨模态语义编码器抽象（默认实现为 `ChineseClipTractEncoder`，未来可替换为 SigLIP 2 等）
#[allow(dead_code)]
pub trait SemanticEncoder: Send + Sync {
    fn model_id(&self) -> &str;
    fn model_version(&self) -> i64;
    fn dim(&self) -> usize;

    /// 将 RGB 图像编码为 L2 归一化的单位向量
    fn encode_image_rgb(&self, rgb: &RgbImage) -> Result<Vec<f32>>;

    /// 从路径解码并编码为 L2 归一化的单位向量
    fn encode_image_path(&self, path: &Path, orientation: Option<u32>) -> Result<Vec<f32>> {
        let dyn_img =
            image::open(path).with_context(|| format!("解码图片失败: {}", path.display()))?;
        let dyn_img = apply_exif_orientation(dyn_img, orientation);
        self.encode_image_rgb(&dyn_img.to_rgb8())
    }

    /// 将中文/英文文本编码为 L2 归一化的单位向量
    fn encode_text(&self, text: &str) -> Result<Vec<f32>>;

    /// 主动卸载视觉塔以释放常驻内存（批量索引结束后调用）
    fn unload_vision(&self) {}

    /// 主动卸载文本塔以释放常驻内存
    fn unload_text(&self) {}
}

/// 基于 `tract-onnx 0.23` 的 OFA-Sys Chinese-CLIP RN50 双塔编码器（按需单塔懒加载、支持卸载释放内存）
#[allow(dead_code)]
pub struct ChineseClipTractEncoder {
    vision_path: PathBuf,
    text_path: PathBuf,
    tokenizer: BertTokenizer,
    vision_plan: RwLock<Option<RunnablePlan>>,
    text_plan: RwLock<Option<RunnablePlan>>,
    vision_load_lock: Mutex<()>,
    text_load_lock: Mutex<()>,
}

#[allow(dead_code)]
impl ChineseClipTractEncoder {
    pub fn new(vision_path: PathBuf, text_path: PathBuf, vocab_path: Option<&Path>) -> Result<Self> {
        let tokenizer = match vocab_path {
            Some(p) if p.is_file() => BertTokenizer::from_vocab_file(p)?,
            _ => BertTokenizer::builtin()?,
        };
        Ok(Self {
            vision_path,
            text_path,
            tokenizer,
            vision_plan: RwLock::new(None),
            text_plan: RwLock::new(None),
            vision_load_lock: Mutex::new(()),
            text_load_lock: Mutex::new(()),
        })
    }

    /// 预热视觉塔（在多线程建库前单次加载，避免多线程竞争）
    pub fn ensure_vision_loaded(&self) -> Result<RunnablePlan> {
        if let Ok(guard) = self.vision_plan.read() {
            if let Some(plan) = guard.as_ref() {
                return Ok(plan.clone());
            }
        }
        let _load_guard = self
            .vision_load_lock
            .lock()
            .map_err(|_| anyhow!("视觉模型加载锁异常"))?;
        if let Ok(guard) = self.vision_plan.read() {
            if let Some(plan) = guard.as_ref() {
                return Ok(plan.clone());
            }
        }
        let plan = load_vision_plan(&self.vision_path)?;
        if let Ok(mut guard) = self.vision_plan.write() {
            *guard = Some(plan.clone());
        }
        Ok(plan)
    }

    /// 预热文本塔（日常搜索常驻内存仅 ~164 MiB）
    pub fn ensure_text_loaded(&self) -> Result<RunnablePlan> {
        if let Ok(guard) = self.text_plan.read() {
            if let Some(plan) = guard.as_ref() {
                return Ok(plan.clone());
            }
        }
        let _load_guard = self
            .text_load_lock
            .lock()
            .map_err(|_| anyhow!("文本模型加载锁异常"))?;
        if let Ok(guard) = self.text_plan.read() {
            if let Some(plan) = guard.as_ref() {
                return Ok(plan.clone());
            }
        }
        let plan = load_text_plan(&self.text_path)?;
        if let Ok(mut guard) = self.text_plan.write() {
            *guard = Some(plan.clone());
        }
        Ok(plan)
    }

    pub fn vision_path(&self) -> &Path {
        &self.vision_path
    }

    pub fn text_path(&self) -> &Path {
        &self.text_path
    }
}

impl SemanticEncoder for ChineseClipTractEncoder {
    fn model_id(&self) -> &str {
        CN_CLIP_RN50_MODEL_ID
    }

    fn model_version(&self) -> i64 {
        CN_CLIP_RN50_MODEL_VERSION
    }

    fn dim(&self) -> usize {
        CN_CLIP_RN50_DIM
    }

    fn encode_image_rgb(&self, rgb: &RgbImage) -> Result<Vec<f32>> {
        let plan = self.ensure_vision_loaded()?;
        let tensor_data = preprocess_rgb_image(rgb);
        let raw = run_vision_tensor(&plan, &tensor_data)?;
        if raw.len() != CN_CLIP_RN50_DIM {
            anyhow::bail!(
                "视觉编码输出维度异常: got {}, expected {}",
                raw.len(),
                CN_CLIP_RN50_DIM
            );
        }
        let (norm, _) = l2_normalize(&raw);
        Ok(norm)
    }

    fn encode_text(&self, text: &str) -> Result<Vec<f32>> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            anyhow::bail!("待编码语义文本不能为空");
        }
        let plan = self.ensure_text_loaded()?;
        let ids = self.tokenizer.encode(trimmed, CONTEXT_LEN);
        let raw = run_text_tokens(&plan, &ids)?;
        if raw.len() != CN_CLIP_RN50_DIM {
            anyhow::bail!(
                "文本编码输出维度异常: got {}, expected {}",
                raw.len(),
                CN_CLIP_RN50_DIM
            );
        }
        let (norm, _) = l2_normalize(&raw);
        Ok(norm)
    }

    fn unload_vision(&self) {
        if let Ok(mut guard) = self.vision_plan.write() {
            *guard = None;
        }
    }

    fn unload_text(&self) {
        if let Ok(mut guard) = self.text_plan.write() {
            *guard = None;
        }
    }
}
