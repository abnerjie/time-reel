use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use image::imageops::FilterType;
use serde::{Deserialize, Serialize};
use tract_onnx::prelude::*;

const IMG_SIZE: usize = 224;
const CONTEXT_LEN: usize = 52;
const CLIP_MEAN: [f32; 3] = [0.48145466, 0.4578275, 0.40821073];
const CLIP_STD: [f32; 3] = [0.26862954, 0.26130258, 0.27577711];

type RunnablePlan = std::sync::Arc<TypedRunnableModel>;

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct RefOutputs {
    images: Vec<RefImage>,
    texts: Vec<RefText>,
    #[serde(default)]
    pytorch_topk: HashMap<String, Vec<TopKItem>>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct RefImage {
    filename: String,
    width: u32,
    height: u32,
    tensor_file: String,
    preprocess_ms: f64,
    infer_ms: f64,
    dim: usize,
    raw_norm: f32,
    embedding_norm: Vec<f32>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct RefText {
    text: String,
    token_ids: Vec<i64>,
    infer_ms: f64,
    dim: usize,
    raw_norm: f32,
    embedding_norm: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TopKItem {
    filename: String,
    cosine: f64,
}

#[derive(Debug, Serialize)]
struct ImageBenchResult {
    filename: String,
    width: u32,
    height: u32,
    preprocess_ms: f64,
    infer_ms: f64,
    dim: usize,
    raw_norm: f64,
    l2_norm_after: f64,
    cosine_same_tensor_vs_pytorch: Option<f64>,
    cosine_e2e_vs_pytorch: Option<f64>,
    max_abs_diff_same_tensor: Option<f64>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct TextBenchResult {
    text: String,
    token_ids_exact_match: Option<bool>,
    infer_ms: f64,
    dim: usize,
    raw_norm: f64,
    l2_norm_after: f64,
    cosine_vs_pytorch: Option<f64>,
    max_abs_diff: Option<f64>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct ParallelBenchResult {
    threads: usize,
    images: usize,
    wall_ms: f64,
    images_per_sec: f64,
    ms_per_image: f64,
}

#[derive(Debug, Serialize)]
struct MemoryStats {
    vm_rss_mib: Option<f64>,
    vm_hwm_mib: Option<f64>,
}

#[derive(Debug, Serialize)]
struct SmokeReport {
    vision_model: Option<String>,
    text_model: Option<String>,
    vision_load_ms: Option<f64>,
    vision_load_error: Option<String>,
    text_load_ms: Option<f64>,
    text_load_error: Option<String>,
    mem_before_load: MemoryStats,
    mem_after_vision_load: Option<MemoryStats>,
    mem_after_text_load: Option<MemoryStats>,
    mem_after_run: MemoryStats,
    parallel_bench: Option<ParallelBenchResult>,
    image_count: usize,
    image_succeeded: usize,
    image_infer_median_ms: Option<f64>,
    image_infer_mean_ms: Option<f64>,
    image_infer_max_ms: Option<f64>,
    image_infer_min_ms: Option<f64>,
    image_preprocess_median_ms: Option<f64>,
    image_cosine_same_tensor_min: Option<f64>,
    image_cosine_same_tensor_mean: Option<f64>,
    image_cosine_e2e_min: Option<f64>,
    image_cosine_e2e_mean: Option<f64>,
    text_infer_median_ms: Option<f64>,
    text_infer_max_ms: Option<f64>,
    text_cosine_min: Option<f64>,
    text_cosine_mean: Option<f64>,
    images: Vec<ImageBenchResult>,
    texts: Vec<TextBenchResult>,
    tract_topk: HashMap<String, Vec<TopKItem>>,
}

struct BertTokenizer {
    vocab: HashMap<String, i64>,
    cls_id: i64,
    sep_id: i64,
    unk_id: i64,
}

impl BertTokenizer {
    fn from_vocab_file(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("读取 vocab.txt 失败: {}", path.display()))?;
        let mut vocab = HashMap::new();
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
            || matches!(c, '，' | '。' | '！' | '？' | '、' | '；' | '：' | '“' | '”' | '‘' | '’' | '（' | '）' | '《' | '》')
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

    fn encode(&self, text: &str, context_len: usize) -> Vec<i64> {
        let mut ids = vec![0i64; context_len];
        let mut seq = Vec::with_capacity(context_len);
        seq.push(self.cls_id);
        for tok in self.tokenize_basic(text) {
            for id in self.wordpiece(&tok) {
                if seq.len() < context_len - 1 {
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

fn read_memory_stats() -> MemoryStats {
    let mut vm_rss_mib = None;
    let mut vm_hwm_mib = None;
    if let Ok(text) = fs::read_to_string("/proc/self/status") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()) {
                    vm_rss_mib = Some((kb / 1024.0 * 100.0).round() / 100.0);
                }
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()) {
                    vm_hwm_mib = Some((kb / 1024.0 * 100.0).round() / 100.0);
                }
            }
        }
    }
    MemoryStats {
        vm_rss_mib,
        vm_hwm_mib,
    }
}

fn load_vision_plan(path: &Path) -> Result<RunnablePlan> {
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

fn load_text_plan(path: &Path) -> Result<RunnablePlan> {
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

fn preprocess_image_rust(path: &Path) -> Result<(u32, u32, Vec<f32>)> {
    let dyn_img = image::open(path).with_context(|| format!("解码图片失败: {}", path.display()))?;
    let (w, h) = (dyn_img.width(), dyn_img.height());
    let rgb = dyn_img.to_rgb8();
    // 对齐 cn_clip.clip.utils.image_transform(224): Resize((224, 224), BICUBIC)
    let resized = image::imageops::resize(&rgb, IMG_SIZE as u32, IMG_SIZE as u32, FilterType::CatmullRom);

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
    Ok((w, h, data))
}

fn load_f32_bin(path: &Path) -> Result<Vec<f32>> {
    let bytes = fs::read(path).with_context(|| format!("读取参考张量失败: {}", path.display()))?;
    if bytes.len() != 3 * IMG_SIZE * IMG_SIZE * 4 {
        anyhow::bail!("参考张量字节数不匹配: got {}, expected {}", bytes.len(), 3 * IMG_SIZE * IMG_SIZE * 4);
    }
    let mut out = Vec::with_capacity(3 * IMG_SIZE * IMG_SIZE);
    for chunk in bytes.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
}

fn run_vision(plan: &RunnablePlan, data: &[f32]) -> Result<Vec<f32>> {
    let input = Tensor::from_shape(&[1, 3, IMG_SIZE, IMG_SIZE], data)?;
    let outputs = plan.run(tvec!(input.into()))?;
    let view = outputs[0].to_plain_array_view::<f32>()?;
    Ok(view.iter().copied().collect())
}

fn run_text(plan: &RunnablePlan, ids: &[i64]) -> Result<Vec<f32>> {
    let input = Tensor::from_shape(&[1, CONTEXT_LEN], ids)?;
    let outputs = plan.run(tvec!(input.into()))?;
    let view = outputs[0].to_plain_array_view::<f32>()?;
    Ok(view.iter().copied().collect())
}

fn l2_norm(v: &[f32]) -> f64 {
    v.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>().sqrt()
}

fn l2_normalize(v: &[f32]) -> (Vec<f32>, f64) {
    let n = l2_norm(v);
    let denom = n.max(1e-12) as f32;
    (v.iter().map(|&x| x / denom).collect(), n)
}

fn cosine_sim(a: &[f32], b: &[f32]) -> f64 {
    assert_eq!(a.len(), b.len());
    let dot: f64 = a.iter().zip(b.iter()).map(|(&x, &y)| (x as f64) * (y as f64)).sum();
    let na = l2_norm(a).max(1e-12);
    let nb = l2_norm(b).max(1e-12);
    dot / (na * nb)
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| ((x as f64) - (y as f64)).abs())
        .fold(0.0f64, f64::max)
}

fn median(mut xs: Vec<f64>) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = xs.len();
    if n % 2 == 1 {
        Some(xs[n / 2])
    } else {
        Some((xs[n / 2 - 1] + xs[n / 2]) / 2.0)
    }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

struct Args {
    vision: Option<PathBuf>,
    text: Option<PathBuf>,
    thumbs: Option<PathBuf>,
    vocab: Option<PathBuf>,
    ref_json: Option<PathBuf>,
    out_json: Option<PathBuf>,
    texts: Vec<String>,
    bench_threads: Option<usize>,
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        vision: None,
        text: None,
        thumbs: None,
        vocab: None,
        ref_json: None,
        out_json: None,
        texts: vec!["猫".into(), "火锅".into(), "海边日落".into()],
        bench_threads: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--vision" => args.vision = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--vision 缺少参数"))?)),
            "--text" => args.text = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--text 缺少参数"))?)),
            "--thumbs" => args.thumbs = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--thumbs 缺少参数"))?)),
            "--vocab" => args.vocab = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--vocab 缺少参数"))?)),
            "--ref-json" => args.ref_json = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--ref-json 缺少参数"))?)),
            "--out-json" => args.out_json = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--out-json 缺少参数"))?)),
            "--bench-threads" => {
                let s = it.next().ok_or_else(|| anyhow!("--bench-threads 缺少参数"))?;
                args.bench_threads = Some(s.parse::<usize>().context("--bench-threads 必须是正整数")?);
            }
            "--texts" => {
                let s = it.next().ok_or_else(|| anyhow!("--texts 缺少参数"))?;
                args.texts = s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
            }
            other => anyhow::bail!("未知参数: {}", other),
        }
    }
    Ok(args)
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let mem_before_load = read_memory_stats();

    let ref_data: Option<RefOutputs> = if let Some(ref p) = args.ref_json {
        let s = fs::read_to_string(p).with_context(|| format!("读取 ref_json 失败: {}", p.display()))?;
        Some(serde_json::from_str(&s).context("解析 ref_json 失败")?)
    } else {
        None
    };

    let mut vision_plan = None;
    let mut vision_load_ms = None;
    let mut vision_load_error = None;
    let mut mem_after_vision_load = None;

    if let Some(ref vp) = args.vision {
        println!("[LOAD] Vision model: {}", vp.display());
        let t0 = Instant::now();
        match load_vision_plan(vp) {
            Ok(plan) => {
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                vision_load_ms = Some(round3(ms));
                mem_after_vision_load = Some(read_memory_stats());
                println!(
                    "[OK] Vision loaded in {:.1} ms | VmRSS={:?} MiB, VmHWM={:?} MiB",
                    ms,
                    mem_after_vision_load.as_ref().unwrap().vm_rss_mib,
                    mem_after_vision_load.as_ref().unwrap().vm_hwm_mib
                );
                vision_plan = Some(plan);
            }
            Err(e) => {
                let err_str = format!("{:#}", e);
                println!("[FAIL] Vision load error:\n{}", err_str);
                vision_load_error = Some(err_str);
            }
        }
    }

    let mut text_plan = None;
    let mut text_load_ms = None;
    let mut text_load_error = None;
    let mut mem_after_text_load = None;

    if let Some(ref tp) = args.text {
        println!("[LOAD] Text model: {}", tp.display());
        let t0 = Instant::now();
        match load_text_plan(tp) {
            Ok(plan) => {
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                text_load_ms = Some(round3(ms));
                mem_after_text_load = Some(read_memory_stats());
                println!(
                    "[OK] Text loaded in {:.1} ms | VmRSS={:?} MiB, VmHWM={:?} MiB",
                    ms,
                    mem_after_text_load.as_ref().unwrap().vm_rss_mib,
                    mem_after_text_load.as_ref().unwrap().vm_hwm_mib
                );
                text_plan = Some(plan);
            }
            Err(e) => {
                let err_str = format!("{:#}", e);
                println!("[FAIL] Text load error:\n{}", err_str);
                text_load_error = Some(err_str);
            }
        }
    }

    let ref_img_map: HashMap<String, &RefImage> = ref_data
        .as_ref()
        .map(|r| r.images.iter().map(|im| (im.filename.clone(), im)).collect())
        .unwrap_or_default();

    let ref_txt_map: HashMap<String, &RefText> = ref_data
        .as_ref()
        .map(|r| r.texts.iter().map(|t| (t.text.clone(), t)).collect())
        .unwrap_or_default();

    let mut image_results = Vec::new();
    let mut image_embs_e2e: Vec<(String, Vec<f32>)> = Vec::new();

    if let (Some(plan), Some(ref thumbs_dir)) = (&vision_plan, &args.thumbs) {
        let mut files: Vec<PathBuf> = fs::read_dir(thumbs_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && matches!(
                        p.extension().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()).as_deref(),
                        Some("jpg" | "jpeg" | "png" | "webp")
                    )
            })
            .collect();
        files.sort();
        println!("[RUN] Vision inference on {} images...", files.len());

        for p in files {
            let fname = p.file_name().unwrap().to_string_lossy().to_string();
            let t_pre = Instant::now();
            let pre_res = preprocess_image_rust(&p);
            let pre_ms = t_pre.elapsed().as_secs_f64() * 1000.0;

            match pre_res {
                Err(e) => {
                    image_results.push(ImageBenchResult {
                        filename: fname,
                        width: 0,
                        height: 0,
                        preprocess_ms: round3(pre_ms),
                        infer_ms: 0.0,
                        dim: 0,
                        raw_norm: 0.0,
                        l2_norm_after: 0.0,
                        cosine_same_tensor_vs_pytorch: None,
                        cosine_e2e_vs_pytorch: None,
                        max_abs_diff_same_tensor: None,
                        error: Some(format!("{:#}", e)),
                    });
                }
                Ok((w, h, rust_tensor)) => {
                    let t_inf = Instant::now();
                    let inf_res = run_vision(plan, &rust_tensor);
                    let inf_ms = t_inf.elapsed().as_secs_f64() * 1000.0;

                    match inf_res {
                        Err(e) => {
                            image_results.push(ImageBenchResult {
                                filename: fname,
                                width: w,
                                height: h,
                                preprocess_ms: round3(pre_ms),
                                infer_ms: round3(inf_ms),
                                dim: 0,
                                raw_norm: 0.0,
                                l2_norm_after: 0.0,
                                cosine_same_tensor_vs_pytorch: None,
                                cosine_e2e_vs_pytorch: None,
                                max_abs_diff_same_tensor: None,
                                error: Some(format!("{:#}", e)),
                            });
                        }
                        Ok(raw_feat) => {
                            let (norm_feat, raw_n) = l2_normalize(&raw_feat);
                            let after_n = l2_norm(&norm_feat);

                            let mut cos_e2e = None;
                            let mut cos_same = None;
                            let mut mad_same = None;

                            if let Some(ref_im) = ref_img_map.get(&fname) {
                                cos_e2e = Some(round6(cosine_sim(&norm_feat, &ref_im.embedding_norm)));
                                if let Ok(py_tensor) = load_f32_bin(Path::new(&ref_im.tensor_file)) {
                                    if let Ok(same_raw) = run_vision(plan, &py_tensor) {
                                        let (same_norm, _) = l2_normalize(&same_raw);
                                        cos_same = Some(round6(cosine_sim(&same_norm, &ref_im.embedding_norm)));
                                        mad_same = Some(round6(max_abs_diff(&same_norm, &ref_im.embedding_norm)));
                                    }
                                }
                            }

                            image_embs_e2e.push((fname.clone(), norm_feat));
                            image_results.push(ImageBenchResult {
                                filename: fname,
                                width: w,
                                height: h,
                                preprocess_ms: round3(pre_ms),
                                infer_ms: round3(inf_ms),
                                dim: raw_feat.len(),
                                raw_norm: round6(raw_n),
                                l2_norm_after: round6(after_n),
                                cosine_same_tensor_vs_pytorch: cos_same,
                                cosine_e2e_vs_pytorch: cos_e2e,
                                max_abs_diff_same_tensor: mad_same,
                                error: None,
                            });
                        }
                    }
                }
            }
        }
    }

    let mut text_results = Vec::new();
    let mut text_embs: Vec<(String, Vec<f32>)> = Vec::new();

    if let (Some(plan), Some(ref vocab_path)) = (&text_plan, &args.vocab) {
        let tokenizer = BertTokenizer::from_vocab_file(vocab_path)?;
        println!("[RUN] Text inference on {} texts...", args.texts.len());
        for text in &args.texts {
            let ids = tokenizer.encode(text, CONTEXT_LEN);
            let ids_match = ref_txt_map.get(text).map(|rt| rt.token_ids == ids);
            let t_inf = Instant::now();
            match run_text(plan, &ids) {
                Err(e) => {
                    text_results.push(TextBenchResult {
                        text: text.clone(),
                        token_ids_exact_match: ids_match,
                        infer_ms: round3(t_inf.elapsed().as_secs_f64() * 1000.0),
                        dim: 0,
                        raw_norm: 0.0,
                        l2_norm_after: 0.0,
                        cosine_vs_pytorch: None,
                        max_abs_diff: None,
                        error: Some(format!("{:#}", e)),
                    });
                }
                Ok(raw_feat) => {
                    let inf_ms = t_inf.elapsed().as_secs_f64() * 1000.0;
                    let (norm_feat, raw_n) = l2_normalize(&raw_feat);
                    let after_n = l2_norm(&norm_feat);
                    let (cos_py, mad_py) = if let Some(rt) = ref_txt_map.get(text) {
                        (
                            Some(round6(cosine_sim(&norm_feat, &rt.embedding_norm))),
                            Some(round6(max_abs_diff(&norm_feat, &rt.embedding_norm))),
                        )
                    } else {
                        (None, None)
                    };
                    text_embs.push((text.clone(), norm_feat));
                    text_results.push(TextBenchResult {
                        text: text.clone(),
                        token_ids_exact_match: ids_match,
                        infer_ms: round3(inf_ms),
                        dim: raw_feat.len(),
                        raw_norm: round6(raw_n),
                        l2_norm_after: round6(after_n),
                        cosine_vs_pytorch: cos_py,
                        max_abs_diff: mad_py,
                        error: None,
                    });
                }
            }
        }
    }

    // 计算图文相似度 Top-5
    let mut tract_topk: HashMap<String, Vec<TopKItem>> = HashMap::new();
    if !image_embs_e2e.is_empty() && !text_embs.is_empty() {
        for (txt, tvec) in &text_embs {
            let mut scored: Vec<TopKItem> = image_embs_e2e
                .iter()
                .map(|(fname, ivec)| TopKItem {
                    filename: fname.clone(),
                    cosine: round6(cosine_sim(ivec, tvec)),
                })
                .collect();
            scored.sort_by(|a, b| b.cosine.partial_cmp(&a.cosine).unwrap());
            scored.truncate(5);
            tract_topk.insert(txt.clone(), scored);
        }
    }

    let mut parallel_bench = None;
    if let (Some(plan), Some(ref thumbs_dir), Some(n_threads)) = (&vision_plan, &args.thumbs, args.bench_threads) {
        let mut files: Vec<PathBuf> = fs::read_dir(thumbs_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && matches!(
                        p.extension().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()).as_deref(),
                        Some("jpg" | "jpeg" | "png" | "webp")
                    )
            })
            .collect();
        files.sort();
        let n_threads = n_threads.max(1).min(files.len().max(1));
        let idx_counter = std::sync::atomic::AtomicUsize::new(0);
        let t_par = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..n_threads {
                let plan_ref = plan.clone();
                let files_ref = &files;
                let counter_ref = &idx_counter;
                s.spawn(move || loop {
                    let i = counter_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= files_ref.len() {
                        break;
                    }
                    if let Ok((_, _, tensor)) = preprocess_image_rust(&files_ref[i]) {
                        let _ = run_vision(&plan_ref, &tensor);
                    }
                });
            }
        });
        let wall_ms = t_par.elapsed().as_secs_f64() * 1000.0;
        let imgs = files.len();
        let ips = imgs as f64 / (wall_ms / 1000.0);
        println!(
            "[PARALLEL] {} threads x {} images (decode+preprocess+infer): wall={:.1} ms ({:.2} img/s, {:.1} ms/img)",
            n_threads, imgs, wall_ms, ips, wall_ms / imgs as f64
        );
        parallel_bench = Some(ParallelBenchResult {
            threads: n_threads,
            images: imgs,
            wall_ms: round3(wall_ms),
            images_per_sec: round3(ips),
            ms_per_image: round3(wall_ms / imgs as f64),
        });
    }

    let mem_after_run = read_memory_stats();

    let ok_imgs: Vec<&ImageBenchResult> = image_results.iter().filter(|r| r.error.is_none()).collect();
    let img_inf_ms: Vec<f64> = ok_imgs.iter().map(|r| r.infer_ms).collect();
    let img_pre_ms: Vec<f64> = ok_imgs.iter().map(|r| r.preprocess_ms).collect();
    let cos_same_vals: Vec<f64> = ok_imgs.iter().filter_map(|r| r.cosine_same_tensor_vs_pytorch).collect();
    let cos_e2e_vals: Vec<f64> = ok_imgs.iter().filter_map(|r| r.cosine_e2e_vs_pytorch).collect();

    let ok_txts: Vec<&TextBenchResult> = text_results.iter().filter(|r| r.error.is_none()).collect();
    let txt_inf_ms: Vec<f64> = ok_txts.iter().map(|r| r.infer_ms).collect();
    let txt_cos_vals: Vec<f64> = ok_txts.iter().filter_map(|r| r.cosine_vs_pytorch).collect();

    let report = SmokeReport {
        vision_model: args.vision.as_ref().map(|p| p.display().to_string()),
        text_model: args.text.as_ref().map(|p| p.display().to_string()),
        vision_load_ms,
        vision_load_error,
        text_load_ms,
        text_load_error,
        mem_before_load,
        mem_after_vision_load,
        mem_after_text_load,
        mem_after_run,
        parallel_bench,
        image_count: image_results.len(),
        image_succeeded: ok_imgs.len(),
        image_infer_median_ms: median(img_inf_ms.clone()).map(round3),
        image_infer_mean_ms: (!img_inf_ms.is_empty()).then(|| round3(img_inf_ms.iter().sum::<f64>() / img_inf_ms.len() as f64)),
        image_infer_max_ms: img_inf_ms.iter().copied().reduce(f64::max).map(round3),
        image_infer_min_ms: img_inf_ms.iter().copied().reduce(f64::min).map(round3),
        image_preprocess_median_ms: median(img_pre_ms).map(round3),
        image_cosine_same_tensor_min: cos_same_vals.iter().copied().reduce(f64::min).map(round6),
        image_cosine_same_tensor_mean: (!cos_same_vals.is_empty()).then(|| round6(cos_same_vals.iter().sum::<f64>() / cos_same_vals.len() as f64)),
        image_cosine_e2e_min: cos_e2e_vals.iter().copied().reduce(f64::min).map(round6),
        image_cosine_e2e_mean: (!cos_e2e_vals.is_empty()).then(|| round6(cos_e2e_vals.iter().sum::<f64>() / cos_e2e_vals.len() as f64)),
        text_infer_median_ms: median(txt_inf_ms.clone()).map(round3),
        text_infer_max_ms: txt_inf_ms.iter().copied().reduce(f64::max).map(round3),
        text_cosine_min: txt_cos_vals.iter().copied().reduce(f64::min).map(round6),
        text_cosine_mean: (!txt_cos_vals.is_empty()).then(|| round6(txt_cos_vals.iter().sum::<f64>() / txt_cos_vals.len() as f64)),
        images: image_results,
        texts: text_results,
        tract_topk,
    };

    println!("\n=== SUMMARY ===");
    println!("Vision load: {:?} ms | err: {:?}", report.vision_load_ms, report.vision_load_error);
    println!("Text load:   {:?} ms | err: {:?}", report.text_load_ms, report.text_load_error);
    println!(
        "Images: {}/{} ok | infer median={:?} ms, mean={:?} ms, min={:?} ms, max={:?} ms | pre median={:?} ms",
        report.image_succeeded,
        report.image_count,
        report.image_infer_median_ms,
        report.image_infer_mean_ms,
        report.image_infer_min_ms,
        report.image_infer_max_ms,
        report.image_preprocess_median_ms
    );
    println!(
        "Image cosine vs PyTorch: same_tensor min={:?} mean={:?} | e2e min={:?} mean={:?}",
        report.image_cosine_same_tensor_min,
        report.image_cosine_same_tensor_mean,
        report.image_cosine_e2e_min,
        report.image_cosine_e2e_mean
    );
    println!(
        "Texts: median={:?} ms, max={:?} ms | cosine vs PyTorch min={:?} mean={:?}",
        report.text_infer_median_ms,
        report.text_infer_max_ms,
        report.text_cosine_min,
        report.text_cosine_mean
    );
    for t in &report.texts {
        println!(
            "  text={:?} dim={} token_match={:?} infer={:.2} ms cos={:?} norm={:.4}->{:.6} err={:?}",
            t.text, t.dim, t.token_ids_exact_match, t.infer_ms, t.cosine_vs_pytorch, t.raw_norm, t.l2_norm_after, t.error
        );
    }
    println!(
        "Memory peak (VmHWM): {:?} MiB | final VmRSS: {:?} MiB",
        report.mem_after_run.vm_hwm_mib, report.mem_after_run.vm_rss_mib
    );
    if !report.tract_topk.is_empty() {
        println!("Top-3 image matches (tract e2e):");
        for (k, items) in &report.tract_topk {
            let s: Vec<String> = items.iter().take(3).map(|it| format!("{} ({:.4})", it.filename, it.cosine)).collect();
            println!("  {}: {}", k, s.join(", "));
        }
    }

    if let Some(ref out_p) = args.out_json {
        fs::write(out_p, serde_json::to_string_pretty(&report)?)?;
        println!("[SAVED] {}", out_p.display());
    }

    Ok(())
}
