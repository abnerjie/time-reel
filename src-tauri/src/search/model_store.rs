//! 语义模型分发、路径解析、完整性校验（字节数 + BLAKE3）与可选 URL 兜底下载
//!
//! 分发策略（完全离线优先）：
//! 1. 可选环境变量 `TIME_REEL_SEARCH_MODEL_DIR`（开发/高级用户显式覆盖）
//! 2. `exe 同目录/models/`（便携发行包「发布-Windows」默认随包布局）
//! 3. Tauri `$RESOURCE/models/`（未来安装包布局，若与 exe/models 不同）
//! 4. `%APPDATA%\com.timereel.app\models\search\cn-clip-rn50\`（用户手动放置 / 升级覆盖 / 可选下载目标）
//! 5. 可选的可配置下载 URL 兜底（默认关闭，仅在用户显式配置 URL 并触发下载时启用）

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};

use super::encoder::CN_CLIP_RN50_MODEL_ID;

pub const VISION_MODEL_FILE: &str = "rn50_vision_fp16storage_opset14.onnx";
pub const TEXT_MODEL_FILE: &str = "rn50_text_fp16storage_opset14.onnx";
pub const VOCAB_FILE: &str = "vocab.txt";

pub const ENV_MODEL_DIR: &str = "TIME_REEL_SEARCH_MODEL_DIR";
pub const ENV_DOWNLOAD_BASE_URL: &str = "TIME_REEL_SEARCH_MODEL_BASE_URL";
pub const SETTING_DOWNLOAD_BASE_URL: &str = "search_model_download_base_url";

#[derive(Debug, Clone, Copy)]
pub struct ModelFileSpec {
    pub file: &'static str,
    pub size: u64,
    pub blake3: &'static str,
}

/// OFA-Sys/Chinese-CLIP RN50（Apache-2.0）opset 14 FP16 权重存储（Gather 后置 Cast）版
/// 双塔合计 154,085,209 字节（约 146.95 MiB），视觉余弦 0.999994+、文本 1.000000
pub const MODEL_FILES: [ModelFileSpec; 2] = [
    ModelFileSpec {
        file: VISION_MODEL_FILE,
        size: 76_647_003,
        blake3: "765dca04aa70bc29384bc32027a568dad330831aafac12c2b450f900f17fba32",
    },
    ModelFileSpec {
        file: TEXT_MODEL_FILE,
        size: 77_438_206,
        blake3: "5c76e38ffc98a3024f8ea6f81435dd5ccc8326e1b53a54017b6d6ebcdeb6e0ca",
    },
];

pub fn total_model_bytes() -> u64 {
    MODEL_FILES.iter().map(|m| m.size).sum()
}

#[derive(Debug, Clone)]
pub struct ModelSearchPaths {
    pub env_override_dir: Option<PathBuf>,
    pub exe_models_dir: Option<PathBuf>,
    pub resource_models_dir: Option<PathBuf>,
    pub appdata_models_dir: PathBuf,
}

impl ModelSearchPaths {
    /// 生产默认路径集合：按 `TIME_REEL_SEARCH_MODEL_DIR` → `exe同目录/models/` → `$RESOURCE/models/` → `%APPDATA%/.../models/search/cn-clip-rn50/` 解析
    pub fn from_runtime(
        exe_dir: Option<&Path>,
        resource_dir: Option<&Path>,
        app_data_dir: &Path,
    ) -> Self {
        let env_override_dir = std::env::var(ENV_MODEL_DIR)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let exe_models_dir = exe_dir.map(|d| d.join("models"));
        let resource_models_dir = resource_dir.map(|d| d.join("models")).filter(|rd| {
            exe_models_dir
                .as_ref()
                .map(|ed| ed != rd)
                .unwrap_or(true)
        });
        let appdata_models_dir = app_data_dir
            .join("models")
            .join("search")
            .join(CN_CLIP_RN50_MODEL_ID);
        Self {
            env_override_dir,
            exe_models_dir,
            resource_models_dir,
            appdata_models_dir,
        }
    }

    /// 供单测构造完全隔离的路径（不读取环境变量）
    pub fn for_dirs(exe_models_dir: Option<PathBuf>, appdata_models_dir: PathBuf) -> Self {
        Self {
            env_override_dir: None,
            exe_models_dir,
            resource_models_dir: None,
            appdata_models_dir,
        }
    }

    pub fn primary_display_dir(&self) -> PathBuf {
        if let Some(d) = &self.env_override_dir {
            return d.clone();
        }
        if let Some(d) = &self.exe_models_dir {
            return d.clone();
        }
        self.appdata_models_dir.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelReadyState {
    Ready,
    Missing,
    Corrupted,
}

impl ModelReadyState {
    pub fn as_str(self) -> &'static str {
        match self {
            ModelReadyState::Ready => "ready",
            ModelReadyState::Missing => "missing",
            ModelReadyState::Corrupted => "corrupted",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelResolution {
    pub state: ModelReadyState,
    pub source: Option<String>,
    pub active_dir: Option<PathBuf>,
    pub vision_path: Option<PathBuf>,
    pub text_path: Option<PathBuf>,
    pub vocab_path: Option<PathBuf>,
    pub error: Option<String>,
    pub help: String,
}

impl ModelResolution {
    pub fn is_ready(&self) -> bool {
        self.state == ModelReadyState::Ready
            && self.vision_path.is_some()
            && self.text_path.is_some()
    }
}

/// 流式计算文件字节数与 BLAKE3 十六进制摘要（恒定 ~64 KiB 内存）
pub fn compute_file_blake3(path: &Path) -> Result<(u64, String)> {
    let file = File::open(path).with_context(|| format!("打开文件失败: {}", path.display()))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .with_context(|| format!("读取文件失败: {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hasher.finalize().to_hex().to_string()))
}

/// 校验单个模型文件的存在性、精确字节数与 BLAKE3 摘要
pub fn verify_model_file(path: &Path, spec: &ModelFileSpec) -> std::result::Result<(), String> {
    let meta = std::fs::metadata(path)
        .map_err(|_| format!("缺少文件 {}", spec.file))?;
    if !meta.is_file() {
        return Err(format!("{} 不是有效文件", spec.file));
    }
    let len = meta.len();
    if len != spec.size {
        return Err(format!(
            "{} 大小不符（实际 {} 字节，期望 {} 字节）",
            spec.file, len, spec.size
        ));
    }
    let (read_len, digest) = compute_file_blake3(path)
        .map_err(|e| format!("读取 {} 校验失败：{e:#}", spec.file))?;
    if read_len != spec.size {
        return Err(format!(
            "{} 大小不符（读取 {} 字节，期望 {} 字节）",
            spec.file, read_len, spec.size
        ));
    }
    if digest != spec.blake3 {
        return Err(format!(
            "{} 校验和（BLAKE3）不一致，文件可能已损坏",
            spec.file
        ));
    }
    Ok(())
}

/// 生成面向离线便携包与手动放置的模型指引文案
pub fn manual_placement_help(paths: &ModelSearchPaths) -> String {
    let mut lines = Vec::new();
    lines.push("语义搜图使用离线 Chinese-CLIP RN50（FP16 权重存储版，共约 147 MB），无需联网。".to_string());
    lines.push("请确认以下两个模型文件完整放置在任一目录中：".to_string());
    if let Some(d) = &paths.exe_models_dir {
        lines.push(format!("  1. 随包目录（优先）：{}", d.display()));
    }
    lines.push(format!(
        "  2. 应用数据目录（手动放置/覆盖）：{}",
        paths.appdata_models_dir.display()
    ));
    for spec in &MODEL_FILES {
        lines.push(format!(
            "  · {}（{:.1} MiB，{} 字节）",
            spec.file,
            spec.size as f64 / 1_048_576.0,
            spec.size
        ));
    }
    lines.push(format!(
        "也可设置环境变量 {ENV_MODEL_DIR} 指定自定义模型目录，或在设置中填写可选镜像 URL 下载。"
    ));
    lines.join("\n")
}

/// 按既定优先级解析并校验模型文件；任意缺失/损坏绝不 panic，返回清晰状态供自动降级
pub fn resolve_and_verify_models(paths: &ModelSearchPaths) -> ModelResolution {
    let help = manual_placement_help(paths);

    let mut candidates: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(d) = &paths.env_override_dir {
        candidates.push(("env", d.clone()));
    }
    if let Some(d) = &paths.exe_models_dir {
        candidates.push(("exe_models", d.clone()));
    }
    if let Some(d) = &paths.resource_models_dir {
        candidates.push(("resource_models", d.clone()));
    }
    candidates.push(("appdata", paths.appdata_models_dir.clone()));

    let mut first_corruption: Option<(PathBuf, String)> = None;

    for (source, dir) in candidates {
        let vision = dir.join(VISION_MODEL_FILE);
        let text = dir.join(TEXT_MODEL_FILE);
        let any_exists = vision.exists() || text.exists();
        if !any_exists {
            continue;
        }

        let v_res = verify_model_file(&vision, &MODEL_FILES[0]);
        let t_res = verify_model_file(&text, &MODEL_FILES[1]);

        match (v_res, t_res) {
            (Ok(()), Ok(())) => {
                let vocab = dir.join(VOCAB_FILE);
                return ModelResolution {
                    state: ModelReadyState::Ready,
                    source: Some(source.to_string()),
                    active_dir: Some(dir),
                    vision_path: Some(vision),
                    text_path: Some(text),
                    vocab_path: vocab.is_file().then_some(vocab),
                    error: None,
                    help,
                };
            }
            (v_err, t_err) => {
                let mut errs = Vec::new();
                if let Err(e) = v_err {
                    errs.push(e);
                }
                if let Err(e) = t_err {
                    errs.push(e);
                }
                if first_corruption.is_none() {
                    first_corruption = Some((
                        dir,
                        format!("模型文件缺失或损坏：{}", errs.join("；")),
                    ));
                }
            }
        }
    }

    if let Some((dir, msg)) = first_corruption {
        ModelResolution {
            state: ModelReadyState::Corrupted,
            source: None,
            active_dir: Some(dir),
            vision_path: None,
            text_path: None,
            vocab_path: None,
            error: Some(msg),
            help,
        }
    } else {
        ModelResolution {
            state: ModelReadyState::Missing,
            source: None,
            active_dir: Some(paths.primary_display_dir()),
            vision_path: None,
            text_path: None,
            vocab_path: None,
            error: Some(
                "模型文件缺失或损坏：未找到 Chinese-CLIP RN50 离线模型，语义搜图已自动关闭（结构化与关键词搜索照常可用）"
                    .to_string(),
            ),
            help,
        }
    }
}

/// 可选的可配置下载 URL 兜底进度回调参数
#[derive(Debug, Clone)]
pub struct DownloadProgressTick {
    pub file: String,
    pub received: u64,
    pub total: u64,
}

/// 从用户显式配置的 base_url 流式下载缺失/损坏的 ONNX 文件到 `target_dir`（`.onnx.part` + 大小/BLAKE3 校验 + 原子改名）
pub async fn download_models_from_base_url<F>(
    base_url: &str,
    target_dir: &Path,
    cancel: &AtomicBool,
    on_progress: F,
) -> Result<()>
where
    F: Fn(DownloadProgressTick) + Send + Sync,
{
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(anyhow!(
            "当前未配置模型下载 URL（语义模型默认随安装包离线分发，无需联网下载）"
        ));
    }
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err(anyhow!("模型下载 URL 必须以 http:// 或 https:// 开头"));
    }

    std::fs::create_dir_all(target_dir)
        .with_context(|| format!("无法创建模型目录 {}", target_dir.display()))?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .user_agent("TimeReel/0.1 (semantic search model downloader)")
        .build()?;

    let total_all = total_model_bytes();
    let mut completed_bytes = 0u64;

    for spec in &MODEL_FILES {
        if cancel.load(Ordering::SeqCst) {
            return Err(anyhow!("已取消"));
        }
        let target = target_dir.join(spec.file);
        if verify_model_file(&target, spec).is_ok() {
            completed_bytes += spec.size;
            on_progress(DownloadProgressTick {
                file: spec.file.to_string(),
                received: completed_bytes,
                total: total_all,
            });
            continue;
        }

        let url = format!("{base}/{}", spec.file);
        let mut resp = client
            .get(&url)
            .send()
            .await
            .with_context(|| format!("连接模型下载源失败: {url}"))?
            .error_for_status()
            .with_context(|| format!("模型下载源返回错误状态: {url}"))?;

        let part = target.with_extension("onnx.part");
        let mut file = File::create(&part)
            .with_context(|| format!("无法创建临时文件 {}", part.display()))?;
        let mut hasher = blake3::Hasher::new();
        let mut file_received: u64 = 0;
        let mut last_emit = Instant::now() - Duration::from_secs(1);

        let dl_res: Result<()> = async {
            loop {
                let chunk = tokio::time::timeout(Duration::from_secs(60), resp.chunk())
                    .await
                    .map_err(|_| anyhow!("下载超时（60 秒未收到数据）"))??;
                let Some(chunk) = chunk else { break };
                if cancel.load(Ordering::SeqCst) {
                    return Err(anyhow!("已取消"));
                }
                file.write_all(&chunk)?;
                hasher.update(&chunk);
                file_received += chunk.len() as u64;
                if last_emit.elapsed() >= Duration::from_millis(200) {
                    last_emit = Instant::now();
                    on_progress(DownloadProgressTick {
                        file: spec.file.to_string(),
                        received: completed_bytes + file_received,
                        total: total_all,
                    });
                }
            }
            file.flush()?;
            Ok(())
        }
        .await;

        drop(file);
        if let Err(e) = dl_res {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }

        if file_received != spec.size {
            let _ = std::fs::remove_file(&part);
            return Err(anyhow!(
                "{} 下载大小不符（收到 {} 字节，期望 {} 字节）",
                spec.file,
                file_received,
                spec.size
            ));
        }
        let digest = hasher.finalize().to_hex().to_string();
        if digest != spec.blake3 {
            let _ = std::fs::remove_file(&part);
            return Err(anyhow!(
                "{} 校验失败（BLAKE3 不一致），已丢弃临时文件",
                spec.file
            ));
        }

        if target.exists() {
            let _ = std::fs::remove_file(&target);
        }
        std::fs::rename(&part, &target)
            .with_context(|| format!("无法写入模型文件 {}", target.display()))?;

        completed_bytes += spec.size;
        on_progress(DownloadProgressTick {
            file: spec.file.to_string(),
            received: completed_bytes,
            total: total_all,
        });
    }

    Ok(())
}
