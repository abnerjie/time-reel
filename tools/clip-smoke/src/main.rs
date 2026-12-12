use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

#[path = "../../../src-tauri/src/search/encoder.rs"]
mod encoder;

use encoder::{
    cosine_sim_f64 as cosine_sim, l2_norm, l2_normalize, load_text_plan, load_vision_plan,
    preprocess_image_path, run_text_tokens as run_text, run_vision_tensor as run_vision,
    BertTokenizer, CONTEXT_LEN, IMG_SIZE,
};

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

#[derive(Debug, Serialize)]
struct QueryCalibrationStats {
    query: String,
    count: usize,
    top1: f64,
    top3: f64,
    top5: f64,
    top10: f64,
    top20: f64,
    p95: f64,
    p90: f64,
    p75: f64,
    p50: f64,
    p25: f64,
    min: f64,
    mean: f64,
    std_dev: f64,
    top20_items: Vec<TopKItem>,
    all_scores_desc: Vec<f64>,
}

#[derive(Debug, Serialize)]
struct CalibrationReport {
    vision_model: Option<String>,
    text_model: Option<String>,
    thumbs_dir: Option<String>,
    image_count: usize,
    image_succeeded: usize,
    threads: usize,
    wall_ms: f64,
    queries: Vec<QueryCalibrationStats>,
}

fn percentile_sorted_asc(sorted_asc: &[f64], p: f64) -> f64 {
    if sorted_asc.is_empty() {
        return 0.0;
    }
    let idx = ((sorted_asc.len() - 1) as f64 * p).round() as usize;
    sorted_asc[idx.min(sorted_asc.len() - 1)]
}

struct Args {
    vision: Option<PathBuf>,
    text: Option<PathBuf>,
    thumbs: Option<PathBuf>,
    vocab: Option<PathBuf>,
    ref_json: Option<PathBuf>,
    out_json: Option<PathBuf>,
    calibrate_json: Option<PathBuf>,
    threads: usize,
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
        calibrate_json: None,
        threads: 1,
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
            "--calibrate-json" => args.calibrate_json = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--calibrate-json 缺少参数"))?)),
            "--threads" => {
                let s = it.next().ok_or_else(|| anyhow!("--threads 缺少参数"))?;
                args.threads = s.parse::<usize>().context("--threads 必须是正整数")?.max(1);
            }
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
    let mut vision_wall_ms = 0.0;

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
        let t_vis_all = Instant::now();
        if args.threads > 1 && args.ref_json.is_none() {
            let n_threads = args.threads.min(files.len().max(1));
            println!(
                "[RUN] Vision inference on {} images ({} threads)...",
                files.len(),
                n_threads
            );
            let idx_counter = std::sync::atomic::AtomicUsize::new(0);
            let out_mu = std::sync::Mutex::new(Vec::<(usize, ImageBenchResult, Option<(String, Vec<f32>)>)>::with_capacity(files.len()));
            std::thread::scope(|s| {
                for _ in 0..n_threads {
                    let plan_ref = plan.clone();
                    let files_ref = &files;
                    let counter_ref = &idx_counter;
                    let out_ref = &out_mu;
                    s.spawn(move || loop {
                        let i = counter_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= files_ref.len() {
                            break;
                        }
                        let p = &files_ref[i];
                        let fname = p.file_name().unwrap().to_string_lossy().to_string();
                        let t_pre = Instant::now();
                        let pre_res = preprocess_image_path(p, None);
                        let pre_ms = t_pre.elapsed().as_secs_f64() * 1000.0;
                        let item = match pre_res {
                            Err(e) => (
                                i,
                                ImageBenchResult {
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
                                },
                                None,
                            ),
                            Ok((w, h, rust_tensor)) => {
                                let t_inf = Instant::now();
                                let inf_res = run_vision(&plan_ref, &rust_tensor);
                                let inf_ms = t_inf.elapsed().as_secs_f64() * 1000.0;
                                match inf_res {
                                    Err(e) => (
                                        i,
                                        ImageBenchResult {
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
                                        },
                                        None,
                                    ),
                                    Ok(raw_feat) => {
                                        let (norm_feat, raw_n) = l2_normalize(&raw_feat);
                                        let after_n = l2_norm(&norm_feat);
                                        (
                                            i,
                                            ImageBenchResult {
                                                filename: fname.clone(),
                                                width: w,
                                                height: h,
                                                preprocess_ms: round3(pre_ms),
                                                infer_ms: round3(inf_ms),
                                                dim: raw_feat.len(),
                                                raw_norm: round6(raw_n),
                                                l2_norm_after: round6(after_n),
                                                cosine_same_tensor_vs_pytorch: None,
                                                cosine_e2e_vs_pytorch: None,
                                                max_abs_diff_same_tensor: None,
                                                error: None,
                                            },
                                            Some((fname, norm_feat)),
                                        )
                                    }
                                }
                            }
                        };
                        out_ref.lock().unwrap().push(item);
                    });
                }
            });
            let mut collected = out_mu.into_inner().unwrap();
            collected.sort_by_key(|x| x.0);
            for (_, res, emb_opt) in collected {
                image_results.push(res);
                if let Some(e) = emb_opt {
                    image_embs_e2e.push(e);
                }
            }
        } else {
            println!("[RUN] Vision inference on {} images...", files.len());

            for p in files {
                let fname = p.file_name().unwrap().to_string_lossy().to_string();
                let t_pre = Instant::now();
                let pre_res = preprocess_image_path(&p, None);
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
        vision_wall_ms = t_vis_all.elapsed().as_secs_f64() * 1000.0;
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
                    if let Ok((_, _, tensor)) = preprocess_image_path(&files_ref[i], None) {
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

    if let Some(ref cal_p) = args.calibrate_json {
        let mut cal_queries = Vec::new();
        for (txt, tvec) in &text_embs {
            let mut scored: Vec<TopKItem> = image_embs_e2e
                .iter()
                .map(|(fname, ivec)| TopKItem {
                    filename: fname.clone(),
                    cosine: round6(cosine_sim(ivec, tvec)),
                })
                .collect();
            scored.sort_by(|a, b| b.cosine.partial_cmp(&a.cosine).unwrap());
            let n = scored.len();
            let desc_scores: Vec<f64> = scored.iter().map(|s| s.cosine).collect();
            let mut asc_scores = desc_scores.clone();
            asc_scores.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mean = if n > 0 {
                desc_scores.iter().sum::<f64>() / n as f64
            } else {
                0.0
            };
            let var = if n > 0 {
                desc_scores
                    .iter()
                    .map(|x| (x - mean) * (x - mean))
                    .sum::<f64>()
                    / n as f64
            } else {
                0.0
            };
            let at_rank = |r: usize| -> f64 {
                desc_scores
                    .get(r.saturating_sub(1))
                    .copied()
                    .unwrap_or_else(|| desc_scores.last().copied().unwrap_or(0.0))
            };
            cal_queries.push(QueryCalibrationStats {
                query: txt.clone(),
                count: n,
                top1: round6(at_rank(1)),
                top3: round6(at_rank(3)),
                top5: round6(at_rank(5)),
                top10: round6(at_rank(10)),
                top20: round6(at_rank(20)),
                p95: round6(percentile_sorted_asc(&asc_scores, 0.95)),
                p90: round6(percentile_sorted_asc(&asc_scores, 0.90)),
                p75: round6(percentile_sorted_asc(&asc_scores, 0.75)),
                p50: round6(percentile_sorted_asc(&asc_scores, 0.50)),
                p25: round6(percentile_sorted_asc(&asc_scores, 0.25)),
                min: round6(asc_scores.first().copied().unwrap_or(0.0)),
                mean: round6(mean),
                std_dev: round6(var.sqrt()),
                top20_items: scored.into_iter().take(20).collect(),
                all_scores_desc: desc_scores,
            });
        }
        let cal_report = CalibrationReport {
            vision_model: args.vision.as_ref().map(|p| p.display().to_string()),
            text_model: args.text.as_ref().map(|p| p.display().to_string()),
            thumbs_dir: args.thumbs.as_ref().map(|p| p.display().to_string()),
            image_count: report.image_count,
            image_succeeded: report.image_succeeded,
            threads: args.threads,
            wall_ms: round3(vision_wall_ms),
            queries: cal_queries,
        };
        println!("\n=== CALIBRATION SUMMARY ({} images) ===", cal_report.image_succeeded);
        println!("query | top1 | top3 | top10 | p90 | p50 | mean | std");
        for q in &cal_report.queries {
            println!(
                "{} | {:.4} | {:.4} | {:.4} | {:.4} | {:.4} | {:.4} | {:.4}",
                q.query, q.top1, q.top3, q.top10, q.p90, q.p50, q.mean, q.std_dev
            );
        }
        if let Some(parent) = cal_p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(cal_p, serde_json::to_string_pretty(&cal_report)?)?;
        println!("[SAVED CALIBRATION] {}", cal_p.display());
    }

    Ok(())
}
