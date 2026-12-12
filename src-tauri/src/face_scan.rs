//! 人脸扫描任务：模型下载 → 检测+特征（多线程推理）→ 落库 → 聚类 → 同步人物标签
//!
//! - **可后台**：由 `commands::start_face_scan` 用 `tauri::async_runtime::spawn` 启动，推理在 `spawn_blocking`
//!   线程池里跑，UI 线程和 tokio 工作线程都不会被占住
//! - **可中断/续跑**：逐张照片落库并写 `face_scans`；取消只是不再派发新照片，已在途的照片处理完再停；
//!   下次启动只处理没有 `face_scans` 记录的照片
//! - **不依赖 Tauri**：进度通过回调抛出，便于在测试里端到端跑

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context};
use image::{imageops::FilterType, DynamicImage, RgbImage};
use sqlx::SqlitePool;
use tokio::task::JoinSet;

use crate::face::{self, AnalyzedFace, FaceEngine};
use crate::face_cluster;
use crate::face_db::{self, NewFace, PendingPhoto, DETECT_MIN_SCORE};
use crate::models::{FaceScanProgress, FaceScanReport};

/// 送入检测前的最长边（预览图本来就是 1600；回退到原图时先缩小，避免 40MP 图拖慢推理）
const MAX_ANALYZE_EDGE: u32 = 1600;
/// 头像 JPEG 质量
const AVATAR_JPEG_QUALITY: u8 = 88;

pub type ProgressFn = Arc<dyn Fn(&FaceScanProgress) + Send + Sync>;

/// 一个需要下载的模型文件
pub struct ModelFile {
    pub file: &'static str,
    pub urls: &'static [&'static str],
    pub size: u64,
    pub blake3: &'static str,
}

/// buffalo_l（SCRFD-10G 检测 + ArcFace ResNet50 识别，insightface 官方权重，与 immich 默认一致）
pub const MODEL_FILES: [ModelFile; 2] = [
    ModelFile {
        file: face::DET_MODEL_FILE,
        urls: &[
            "https://huggingface.co/public-data/insightface/resolve/main/models/buffalo_l/det_10g.onnx",
            "https://hf-mirror.com/public-data/insightface/resolve/main/models/buffalo_l/det_10g.onnx",
        ],
        size: 16_923_827,
        blake3: "fa3e5d8c62722a7b7122dc185245236589dcf0b3b5c9c5561cc742ce356fba56",
    },
    ModelFile {
        file: face::REC_MODEL_FILE,
        urls: &[
            "https://huggingface.co/public-data/insightface/resolve/main/models/buffalo_l/w600k_r50.onnx",
            "https://hf-mirror.com/public-data/insightface/resolve/main/models/buffalo_l/w600k_r50.onnx",
        ],
        size: 174_383_860,
        blake3: "c9cc033a308d5cbe0006b8f2d695f13fe716c985cc4b676ad5c0a20a497a07cc",
    },
];

/// 自动下载失败时给用户的手动安装指引
pub fn manual_install_help(model_dir: &Path) -> String {
    let mut s = format!(
        "自动下载失败时，可手动下载两个模型文件并放到目录：\n{}\n",
        model_dir.display()
    );
    for m in &MODEL_FILES {
        s.push_str(&format!(
            "\n· 保存为 {}（约 {:.0} MB）\n  {}",
            m.file,
            m.size as f64 / 1_048_576.0,
            m.urls[0]
        ));
    }
    s.push_str("\n\n放好后回到「人物」页点击「开始识别」即可。也可通过环境变量 TIME_REEL_FACE_MODEL_DIR 指向其他目录。");
    s
}

/// 扫描任务协调器：互斥、取消标志与最新进度快照
pub struct FaceScanCoordinator {
    running: AtomicBool,
    cancel: AtomicBool,
    progress: Mutex<FaceScanProgress>,
}

impl FaceScanCoordinator {
    pub fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            progress: Mutex::new(FaceScanProgress {
                phase: "idle".into(),
                ..Default::default()
            }),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// 抢占运行权；已有任务在跑返回 false
    pub fn try_start(&self) -> bool {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        self.cancel.store(false, Ordering::SeqCst);
        true
    }

    pub fn finish(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> FaceScanProgress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }

    fn publish(&self, emit: &ProgressFn, p: FaceScanProgress) {
        if let Ok(mut g) = self.progress.lock() {
            *g = p.clone();
        }
        emit(&p);
    }
}

impl Default for FaceScanCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

/// 扫描所需目录
#[derive(Clone)]
pub struct ScanDirs {
    pub model_dir: PathBuf,
    pub faces_dir: PathBuf,
}

/// 推理线程数：默认取 CPU 核数一半（1..=4），可用 `TIME_REEL_FACE_WORKERS` 覆盖
fn worker_count() -> usize {
    if let Some(n) = std::env::var("TIME_REEL_FACE_WORKERS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
    {
        return n.min(16);
    }
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    (cpus / 2).clamp(1, 4)
}

/// 确保模型文件齐全；缺哪个下哪个（`.part` 临时文件 + 大小/BLAKE3 校验后原子改名）
pub async fn ensure_models(
    dir: &Path,
    coord: &FaceScanCoordinator,
    emit: &ProgressFn,
    base: &FaceScanProgress,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("无法创建模型目录 {}", dir.display()))?;
    for m in &MODEL_FILES {
        let target = dir.join(m.file);
        if target.is_file() {
            continue;
        }
        let mut last_err: Option<anyhow::Error> = None;
        let mut ok = false;
        for url in m.urls {
            if coord.is_cancelled() {
                return Err(anyhow!("已取消"));
            }
            match download_one(url, &target, m, coord, emit, base).await {
                Ok(()) => {
                    ok = true;
                    break;
                }
                Err(e) => {
                    tracing::warn!("下载模型 {} 失败（{url}）: {e:#}", m.file);
                    last_err = Some(e);
                }
            }
        }
        if !ok {
            return Err(last_err.unwrap_or_else(|| anyhow!("下载失败")));
        }
    }
    Ok(())
}

async fn download_one(
    url: &str,
    target: &Path,
    m: &ModelFile,
    coord: &FaceScanCoordinator,
    emit: &ProgressFn,
    base: &FaceScanProgress,
) -> anyhow::Result<()> {
    use std::io::Write;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .user_agent("TimeReel/0.1 (face model downloader)")
        .build()?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("连接失败: {url}"))?
        .error_for_status()
        .with_context(|| format!("服务器返回错误: {url}"))?;
    let total = resp.content_length().unwrap_or(m.size);

    let part = target.with_extension("onnx.part");
    let mut file = std::fs::File::create(&part)
        .with_context(|| format!("无法写入 {}", part.display()))?;
    let mut hasher = blake3::Hasher::new();
    let mut received: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    let result: anyhow::Result<()> = async {
        loop {
            // 单次读取 60 秒无数据视为断流，避免卡死
            let chunk = tokio::time::timeout(Duration::from_secs(60), resp.chunk())
                .await
                .map_err(|_| anyhow!("下载超时（60 秒没有收到数据）"))??;
            let Some(chunk) = chunk else { break };
            if coord.is_cancelled() {
                return Err(anyhow!("已取消"));
            }
            file.write_all(&chunk)?;
            hasher.update(&chunk);
            received += chunk.len() as u64;
            if last_emit.elapsed() >= Duration::from_millis(250) {
                last_emit = Instant::now();
                coord.publish(
                    emit,
                    FaceScanProgress {
                        phase: "downloading".into(),
                        download_file: Some(m.file.to_string()),
                        download_received: received,
                        download_total: total,
                        message: Some(format!("正在下载识别模型 {}", m.file)),
                        ..base.clone()
                    },
                );
            }
        }
        file.flush()?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }

    if received != m.size {
        let _ = std::fs::remove_file(&part);
        return Err(anyhow!("文件大小不符：下载 {received} 字节，期望 {}", m.size));
    }
    let digest = hasher.finalize().to_hex().to_string();
    if digest != m.blake3 {
        let _ = std::fs::remove_file(&part);
        return Err(anyhow!("文件校验失败（BLAKE3 不一致），已丢弃"));
    }
    std::fs::rename(&part, target)
        .with_context(|| format!("无法写入模型文件 {}", target.display()))?;
    Ok(())
}

/// 读取用于检测的 RGB 图：优先预览图（已校正方向、≤1600px），否则解码原图并按 EXIF 方向旋转
fn load_rgb(photo: &PendingPhoto) -> anyhow::Result<RgbImage> {
    if let Some(p) = photo.preview_path.as_deref() {
        if Path::new(p).is_file() {
            return Ok(image::open(p)
                .with_context(|| format!("解码预览图失败: {p}"))?
                .to_rgb8());
        }
    }
    let img = image::open(&photo.file_path)
        .with_context(|| format!("解码原图失败（HEIC 需先生成预览图）: {}", photo.file_path))?;
    let img = crate::scanner::apply_orientation(img, photo.orientation.map(|o| o as u32));
    let (w, h) = (img.width(), img.height());
    let img: DynamicImage = if w.max(h) > MAX_ANALYZE_EDGE {
        let scale = MAX_ANALYZE_EDGE as f32 / w.max(h) as f32;
        img.resize(
            ((w as f32 * scale) as u32).max(1),
            ((h as f32 * scale) as u32).max(1),
            FilterType::Triangle,
        )
    } else {
        img
    };
    Ok(img.to_rgb8())
}

fn save_avatar(avatar: &RgbImage, path: &Path) -> anyhow::Result<()> {
    let file = std::fs::File::create(path)?;
    let mut w = std::io::BufWriter::new(file);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, AVATAR_JPEG_QUALITY)
        .encode_image(avatar)?;
    Ok(())
}

/// 分析一张照片（阻塞，跑在 blocking 线程）：检测 + 特征 + 写头像文件
fn analyze_photo(
    engine: &FaceEngine,
    photo: &PendingPhoto,
    faces_dir: &Path,
) -> anyhow::Result<Vec<NewFace>> {
    let img = load_rgb(photo)?;
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let analyzed: Vec<AnalyzedFace> = engine.analyze(&img, DETECT_MIN_SCORE)?;
    let mut out = Vec::with_capacity(analyzed.len());
    for (i, a) in analyzed.into_iter().enumerate() {
        let crop = faces_dir.join(format!("p{}_f{}.jpg", photo.id, i));
        let crop_path = match save_avatar(&a.avatar, &crop) {
            Ok(()) => Some(crop.to_string_lossy().into_owned()),
            Err(e) => {
                tracing::warn!("保存头像失败 {}: {e:#}", crop.display());
                None
            }
        };
        let kps_norm: Vec<[f32; 2]> = a.face.kps.iter().map(|k| [k[0] / iw, k[1] / ih]).collect();
        out.push(NewFace {
            box_norm: [
                (a.face.x1 / iw).clamp(0.0, 1.0),
                (a.face.y1 / ih).clamp(0.0, 1.0),
                (a.face.x2 / iw).clamp(0.0, 1.0),
                (a.face.y2 / ih).clamp(0.0, 1.0),
            ],
            img_width: img.width(),
            img_height: img.height(),
            score: a.face.score,
            landmarks_json: serde_json::to_string(&kps_norm).unwrap_or_else(|_| "[]".into()),
            embedding: a.embedding,
            crop_path,
        });
    }
    Ok(out)
}

/// 聚类阶段：读取全部合格人脸 → 制定方案 → 落库 → 清理空人物 → 同步人物标签。返回人物总数
pub async fn run_clustering(pool: &SqlitePool) -> anyhow::Result<i64> {
    let settings = face_db::load_settings(pool).await?;
    let faces = face_db::load_cluster_faces(pool, &settings).await?;
    let params = settings.cluster;
    let plan = tokio::task::spawn_blocking(move || face_cluster::plan_clustering(&faces, params))
        .await
        .map_err(|e| anyhow!("聚类线程异常: {e}"))?;
    let touched = face_db::apply_cluster_plan(pool, &plan).await?;
    let removed = face_db::cleanup_empty_people(pool).await?;
    face_db::sync_all_named_people(pool).await?;
    let stats = face_db::face_stats(pool).await?;
    tracing::info!(
        "人脸聚类完成：新建 {} 个人物，{} 个人物有新成员，{} 张脸新归属，清理空人物 {} 个；现有 {} 个人物",
        plan.new_people,
        touched.len(),
        plan.assignments.len(),
        removed,
        stats.person_total
    );
    Ok(stats.person_total)
}

/// 跑一次完整的人脸扫描（永不返回 Err，失败写进报告）
pub async fn run_scan(
    pool: SqlitePool,
    dirs: ScanDirs,
    coord: Arc<FaceScanCoordinator>,
    emit: ProgressFn,
) -> FaceScanReport {
    let started = Instant::now();
    let mut report = FaceScanReport {
        status: "done".into(),
        ..Default::default()
    };
    let outcome = run_scan_inner(&pool, &dirs, &coord, &emit, &mut report).await;
    report.elapsed_ms = started.elapsed().as_millis();
    match outcome {
        Ok(()) => {
            if coord.is_cancelled() {
                report.status = "cancelled".into();
            }
        }
        Err(e) => {
            let msg = format!("{e:#}");
            if coord.is_cancelled() && msg.contains("已取消") {
                report.status = "cancelled".into();
            } else {
                tracing::warn!("人脸扫描失败: {msg}");
                report.status = "error".into();
                report.error = Some(msg);
            }
        }
    }
    if let Ok(stats) = face_db::face_stats(&pool).await {
        report.people_total = stats.person_total;
    }
    let final_progress = FaceScanProgress {
        phase: report.status.clone(),
        total: report.scanned + report.failed,
        done: report.scanned + report.failed,
        faces_found: report.faces_found,
        failed: report.failed,
        message: report.error.clone(),
        ..Default::default()
    };
    coord.publish(&emit, final_progress);
    report
}

async fn run_scan_inner(
    pool: &SqlitePool,
    dirs: &ScanDirs,
    coord: &Arc<FaceScanCoordinator>,
    emit: &ProgressFn,
    report: &mut FaceScanReport,
) -> anyhow::Result<()> {
    let base = FaceScanProgress::default();

    // 1. 模型
    if !face::models_present(&dirs.model_dir) {
        coord.publish(
            emit,
            FaceScanProgress {
                phase: "downloading".into(),
                message: Some("首次使用，正在下载人脸识别模型（约 190 MB）".into()),
                ..base.clone()
            },
        );
        ensure_models(&dirs.model_dir, coord, emit, &base)
            .await
            .map_err(|e| {
                if coord.is_cancelled() {
                    return anyhow!("已取消");
                }
                anyhow!(
                    "下载人脸识别模型失败：{e:#}\n\n{}",
                    manual_install_help(&dirs.model_dir)
                )
            })?;
    }
    coord.publish(
        emit,
        FaceScanProgress {
            phase: "loading".into(),
            message: Some("正在加载模型".into()),
            ..base.clone()
        },
    );
    let model_dir = dirs.model_dir.clone();
    let engine = tokio::task::spawn_blocking(move || FaceEngine::load(&model_dir))
        .await
        .map_err(|e| anyhow!("模型加载线程异常: {e}"))??;

    std::fs::create_dir_all(&dirs.faces_dir)
        .with_context(|| format!("无法创建头像目录 {}", dirs.faces_dir.display()))?;

    // 2. 检测 + 特征
    let pending = face_db::pending_photos(pool).await?;
    let total = pending.len();
    let workers = worker_count();
    tracing::info!("人脸扫描开始：待处理 {total} 张，{workers} 个推理线程");
    let mut progress = FaceScanProgress {
        phase: "scanning".into(),
        total,
        ..Default::default()
    };
    coord.publish(emit, progress.clone());

    let mut iter = pending.into_iter();
    let mut set: JoinSet<(PendingPhoto, anyhow::Result<Vec<NewFace>>)> = JoinSet::new();
    loop {
        while set.len() < workers && !coord.is_cancelled() {
            let Some(photo) = iter.next() else { break };
            let engine = engine.clone();
            let faces_dir = dirs.faces_dir.clone();
            set.spawn_blocking(move || {
                // 推理库 panic 也只算这一张失败，不拖垮整个任务
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    analyze_photo(&engine, &photo, &faces_dir)
                }))
                .unwrap_or_else(|_| Err(anyhow!("推理线程异常")));
                (photo, res)
            });
        }
        let Some(joined) = set.join_next().await else {
            break;
        };
        let (photo, result) = match joined {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("人脸推理任务异常: {e}");
                report.failed += 1;
                continue;
            }
        };
        let (faces, err_text) = match result {
            Ok(f) => (f, None),
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        };
        match face_db::save_scan_result(pool, photo.id, &faces, err_text.as_deref()).await {
            Ok(stale) => {
                for p in stale {
                    let _ = std::fs::remove_file(p);
                }
                if let Some(e) = &err_text {
                    tracing::warn!("人脸检测失败 {}: {e}", photo.file_name);
                    report.failed += 1;
                } else {
                    report.scanned += 1;
                    report.faces_found += faces.len();
                }
            }
            Err(e) => {
                // 常见原因：扫描期间照片被删除（外键失败）。清理刚写的头像，记为失败
                tracing::warn!("保存人脸结果失败 {}: {e:#}", photo.file_name);
                for f in &faces {
                    if let Some(p) = &f.crop_path {
                        let _ = std::fs::remove_file(p);
                    }
                }
                report.failed += 1;
            }
        }
        progress.done = report.scanned + report.failed;
        progress.faces_found = report.faces_found;
        progress.failed = report.failed;
        progress.current = photo.file_name.clone();
        coord.publish(emit, progress.clone());
    }

    // 3. 聚类（取消时也聚一次，让已识别的部分立刻可见）
    coord.publish(
        emit,
        FaceScanProgress {
            phase: "clustering".into(),
            message: Some("正在把相似的脸归为同一个人".into()),
            ..progress.clone()
        },
    );
    run_clustering(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    /// 端到端：真实模型 + 真实照片 → 入库 → 聚类 → 人物/照片查询 → 命名同步标签 → 续跑不重复处理。
    /// 需要 `TIME_REEL_FACE_MODEL_DIR` 与 `TIME_REEL_FACE_SAMPLES`，缺失则跳过。
    #[test]
    fn end_to_end_scan_cluster_and_query() {
        let (Ok(model_dir), Ok(samples)) = (
            std::env::var("TIME_REEL_FACE_MODEL_DIR"),
            std::env::var("TIME_REEL_FACE_SAMPLES"),
        ) else {
            eprintln!("跳过：未设置 TIME_REEL_FACE_MODEL_DIR / TIME_REEL_FACE_SAMPLES");
            return;
        };
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let base = std::env::temp_dir().join(format!("time-reel-face-e2e-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).unwrap();
            let pool = db::init(&base.join("t.db")).await.unwrap();

            // 把样例目录里的图片登记成 photos（preview_path 直接指向原图）
            let mut files: Vec<PathBuf> = std::fs::read_dir(&samples)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")))
                .collect();
            files.sort();
            let now = chrono::Utc::now().timestamp();
            for (i, f) in files.iter().enumerate() {
                sqlx::query(
                    r#"INSERT INTO photos (file_path, file_name, file_size, content_hash, format, taken_at,
                                           decode_status, preview_path, created_at, updated_at)
                       VALUES (?, ?, 1, ?, 'jpg', ?, 'ok', ?, ?, ?)"#,
                )
                .bind(f.to_string_lossy().as_ref())
                .bind(f.file_name().unwrap().to_string_lossy().as_ref())
                .bind(format!("hash{i}"))
                .bind(1_700_000_000i64 + i as i64 * 86400)
                .bind(f.to_string_lossy().as_ref())
                .bind(now)
                .bind(now)
                .execute(&pool)
                .await
                .unwrap();
            }
            let dirs = ScanDirs {
                model_dir: PathBuf::from(&model_dir),
                faces_dir: base.join("faces"),
            };
            let coord = Arc::new(FaceScanCoordinator::new());
            let events = Arc::new(Mutex::new(Vec::<FaceScanProgress>::new()));
            let ev = events.clone();
            let emit: ProgressFn = Arc::new(move |p| ev.lock().unwrap().push(p.clone()));

            assert!(coord.try_start());
            let t0 = Instant::now();
            let report = run_scan(pool.clone(), dirs.clone(), coord.clone(), emit.clone()).await;
            coord.finish();
            eprintln!("扫描报告: {report:?}（{:?}）", t0.elapsed());
            assert_eq!(report.status, "done", "{report:?}");
            assert_eq!(report.scanned, files.len());
            assert!(report.faces_found > 0);

            let stats = face_db::face_stats(&pool).await.unwrap();
            eprintln!("统计: {stats:?}");
            assert_eq!(stats.photo_pending, 0);
            assert_eq!(stats.face_total as usize, report.faces_found);
            let phases: Vec<String> = events.lock().unwrap().iter().map(|p| p.phase.clone()).collect();
            assert!(phases.contains(&"scanning".to_string()) && phases.contains(&"clustering".to_string()));

            let people = face_db::list_people(&pool).await.unwrap();
            eprintln!("共 {} 张脸 → {} 个人物", stats.face_total, people.len());
            for p in &people {
                eprintln!(
                    "  {} | 照片 {} 张 | 脸 {} 张 | 封面 {:?}",
                    p.display_name, p.photo_count, p.face_count, p.cover_path
                );
                assert!(p.cover_path.as_deref().is_some_and(|c| Path::new(c).is_file()));
            }
            assert!(!people.is_empty(), "样例里应至少聚出一个人物");

            // 人物详情照片 + 命名同步标签
            let top = &people[0];
            let photos = face_db::photos_by_person(&pool, top.id, 0, 100).await.unwrap();
            assert_eq!(photos.len() as i64, top.photo_count);
            face_db::rename_person(&pool, top.id, "测试人物").await.unwrap();
            let tag_hits: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM photo_tags pt JOIN tags t ON t.id = pt.tag_id WHERE t.name = '人物:测试人物'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(tag_hits, top.photo_count);
            let renamed = face_db::get_person(&pool, top.id).await.unwrap().unwrap();
            assert_eq!(renamed.display_name, "测试人物");
            assert_eq!(renamed.tag_name.as_deref(), Some("人物:测试人物"));

            // 续跑：没有新照片就不该再处理任何一张
            assert!(coord.try_start());
            let again = run_scan(pool.clone(), dirs, coord.clone(), emit).await;
            coord.finish();
            assert_eq!(again.scanned + again.failed, 0, "已处理照片不应重复处理: {again:?}");
            let people_again = face_db::list_people(&pool).await.unwrap();
            assert_eq!(people_again.len(), people.len(), "重复聚类应幂等");

            let _ = std::fs::remove_dir_all(&base);
        });
    }
}
