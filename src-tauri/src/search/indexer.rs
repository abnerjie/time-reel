//! 语义索引协调器与后台并发索引管线（Phase S2.1）
//!
//! 并发与故障隔离架构直接复刻 `face_scan.rs`：
//! - `(cpus / 2).clamp(1, 4)` 工作线程（`TIME_REEL_SEARCH_WORKERS` 可覆盖）
//! - `AtomicBool` 互斥 / 暂停 / 取消，`Mutex<SemanticIndexProgress>` 快照
//! - `JoinSet::spawn_blocking` + `catch_unwind` 单图隔离
//! - 优先 640px `thumb_path` → 回退 `preview_path` → 回退原图；HEIC 无法解码记 `skipped`
//! - 每 N 张（或 500ms）批量事务落库 `photo_embeddings` + `semantic_scans`，并热更新内存向量缓存
//! - 建库完成/暂停/取消后主动卸载视觉塔，降低常驻内存

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use sqlx::{Row, SqlitePool};
use tokio::task::JoinSet;

use super::encoder::{
    ChineseClipTractEncoder, SemanticEncoder, CN_CLIP_RN50_DIM, CN_CLIP_RN50_MODEL_ID,
    CN_CLIP_RN50_MODEL_VERSION,
};
use super::model_store::{
    download_models_from_base_url, resolve_and_verify_models, ModelReadyState, ModelResolution,
    ModelSearchPaths, ENV_DOWNLOAD_BASE_URL, SETTING_DOWNLOAD_BASE_URL,
};
use super::types::{
    SemanticIndexProgress, SemanticIndexReport, SemanticIndexStatus, SemanticSettingsPatch,
};
use super::vector_index::{
    clear_model_index, query_semantic_stats, save_index_batch, PendingIndexWrite,
    SqliteMemoryVectorIndex,
};

pub const MAX_RETRY_COUNT: i64 = 3;
const FLUSH_BATCH_SIZE: usize = 8;
const FLUSH_INTERVAL: Duration = Duration::from_millis(500);

/// Chinese-CLIP RN50 在 300 张跨相册真实缩略图（15 条中文查询）实测标定的默认语义检索参数：
/// - 全部 300 张图 × 15 查询的余弦分布：min 0.348–0.403，p50 0.400–0.479，真实命中 top1 0.487–0.530，
///   不同查询基线漂移高达 ~0.08，因此不再使用单一绝对阈值（旧版 0.44）做硬过滤；
/// - 主策略：Top-K（默认 150）+ 相对最优分容差 `sim >= best - 0.035`；
/// - 绝对底线 `DEFAULT_MIN_SIMILARITY = 0.25` 仅用来过滤明显无关/异常向量（可在 `user_settings` 覆盖）；
/// - 当全部候选低于 `min_similarity` 或最高分 `< 0.465` 时，触发低置信度降级，保留最接近的 20 张候选并标记。
pub const DEFAULT_MIN_SIMILARITY: f32 = 0.25;
pub const DEFAULT_RELATIVE_MARGIN: f32 = 0.035;
pub const DEFAULT_SEMANTIC_TOP_K: usize = 150;
pub const DEFAULT_HIGH_SIMILARITY: f32 = 0.53;
pub const DEFAULT_LOW_CONFIDENCE_BEST_SIM: f32 = 0.465;
pub const LOW_CONFIDENCE_FALLBACK_K: usize = 20;
pub const STRUCTURED_SOFT_RANK_CAP: usize = 40;
pub const SEMANTIC_TIER_HIGH: f32 = 0.50;
pub const SEMANTIC_TIER_MEDIUM: f32 = 0.465;

pub const SETTING_SEMANTIC_ENABLED: &str = "search_semantic_enabled";
pub const SETTING_AUTO_INDEX_ON_IMPORT: &str = "search_auto_index_on_import";
pub const SETTING_MIN_SIMILARITY: &str = "search_min_similarity";
pub const SETTING_RELATIVE_MARGIN: &str = "search_relative_margin";
pub const SETTING_SEMANTIC_TOP_K: &str = "search_semantic_top_k";
pub const SETTING_HIGH_SIMILARITY: &str = "search_high_similarity";

pub type SemanticProgressFn = Arc<dyn Fn(&SemanticIndexProgress) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct SemanticSettings {
    pub enabled: bool,
    pub auto_index_on_import: bool,
    /// 绝对相似度底线（仅过滤明显无关向量；全部低于该值时自动降级展示最接近候选）
    pub min_similarity: f32,
    /// 相对最优分容差 delta（主策略保留 sim >= best - relative_margin）
    pub relative_margin: f32,
    /// 主策略 Top-K 返回上限
    pub top_k: usize,
    /// 融合归一化高分参考上限
    pub high_similarity: f32,
    pub download_base_url: Option<String>,
}

impl Default for SemanticSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_index_on_import: false,
            min_similarity: DEFAULT_MIN_SIMILARITY,
            relative_margin: DEFAULT_RELATIVE_MARGIN,
            top_k: DEFAULT_SEMANTIC_TOP_K,
            high_similarity: DEFAULT_HIGH_SIMILARITY,
            download_base_url: None,
        }
    }
}

async fn read_setting_opt(pool: &SqlitePool, key: &str) -> Option<String> {
    sqlx::query_scalar("SELECT value FROM user_settings WHERE key = ?1")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
}

pub async fn write_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        r#"INSERT INTO user_settings (key, value, updated_at)
           VALUES (?1, ?2, ?3)
           ON CONFLICT(key) DO UPDATE SET
             value = excluded.value,
             updated_at = excluded.updated_at"#,
    )
    .bind(key)
    .bind(value)
    .bind(chrono::Utc::now().timestamp())
    .execute(pool)
    .await?;
    Ok(())
}

fn parse_bool_setting(raw: Option<String>, default: bool) -> bool {
    match raw.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref s) if matches!(s.as_str(), "1" | "true" | "yes" | "on") => true,
        Some(ref s) if matches!(s.as_str(), "0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

pub async fn load_semantic_settings(pool: &SqlitePool) -> SemanticSettings {
    let enabled = parse_bool_setting(read_setting_opt(pool, SETTING_SEMANTIC_ENABLED).await, true);
    let auto_index_on_import = parse_bool_setting(
        read_setting_opt(pool, SETTING_AUTO_INDEX_ON_IMPORT).await,
        false,
    );
    let min_similarity = read_setting_opt(pool, SETTING_MIN_SIMILARITY)
        .await
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 0.99))
        .unwrap_or(DEFAULT_MIN_SIMILARITY);
    let relative_margin = read_setting_opt(pool, SETTING_RELATIVE_MARGIN)
        .await
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.005, 0.50))
        .unwrap_or(DEFAULT_RELATIVE_MARGIN);
    let top_k = read_setting_opt(pool, SETTING_SEMANTIC_TOP_K)
        .await
        .and_then(|s| s.trim().parse::<usize>().ok())
        .map(|v| v.clamp(10, 500))
        .unwrap_or(DEFAULT_SEMANTIC_TOP_K);
    let high_similarity = read_setting_opt(pool, SETTING_HIGH_SIMILARITY)
        .await
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(min_similarity + 0.05, 1.0))
        .unwrap_or_else(|| DEFAULT_HIGH_SIMILARITY.max(min_similarity + 0.05).min(1.0));

    let db_url = read_setting_opt(pool, SETTING_DOWNLOAD_BASE_URL)
        .await
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let env_url = std::env::var(ENV_DOWNLOAD_BASE_URL)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    SemanticSettings {
        enabled,
        auto_index_on_import,
        min_similarity,
        relative_margin,
        top_k,
        high_similarity,
        download_base_url: db_url.or(env_url),
    }
}

pub async fn apply_semantic_settings_patch(
    pool: &SqlitePool,
    patch: &SemanticSettingsPatch,
) -> Result<SemanticSettings> {
    if let Some(enabled) = patch.enabled {
        write_setting(pool, SETTING_SEMANTIC_ENABLED, if enabled { "1" } else { "0" }).await?;
    }
    if let Some(auto) = patch.auto_index_on_import {
        write_setting(
            pool,
            SETTING_AUTO_INDEX_ON_IMPORT,
            if auto { "1" } else { "0" },
        )
        .await?;
    }
    if let Some(min_sim) = patch.min_similarity {
        if !min_sim.is_finite() || !(0.0..=0.99).contains(&min_sim) {
            anyhow::bail!("最低相似度底线必须在 0.00 ~ 0.99 之间");
        }
        write_setting(pool, SETTING_MIN_SIMILARITY, &format!("{min_sim:.3}")).await?;
    }
    if let Some(margin) = patch.relative_margin {
        if !margin.is_finite() || !(0.005..=0.50).contains(&margin) {
            anyhow::bail!("相对相似度窗口必须在 0.005 ~ 0.500 之间");
        }
        write_setting(pool, SETTING_RELATIVE_MARGIN, &format!("{margin:.4}")).await?;
    }
    if let Some(top_k) = patch.top_k {
        if !(10..=500).contains(&top_k) {
            anyhow::bail!("语义召回上限 Top-K 必须在 10 ~ 500 之间");
        }
        write_setting(pool, SETTING_SEMANTIC_TOP_K, &top_k.to_string()).await?;
    }
    if let Some(url) = &patch.download_base_url {
        let trimmed = url.trim();
        if !trimmed.is_empty()
            && !(trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        {
            anyhow::bail!("模型下载 URL 必须以 http:// 或 https:// 开头");
        }
        write_setting(pool, SETTING_DOWNLOAD_BASE_URL, trimmed).await?;
    }
    Ok(load_semantic_settings(pool).await)
}

#[derive(Debug, Clone)]
struct PendingSemanticPhoto {
    id: i64,
    file_path: String,
    file_name: String,
    format: String,
    thumb_path: Option<String>,
    preview_path: Option<String>,
    orientation: Option<i64>,
}

enum SinglePhotoOutcome {
    Ok {
        embedding: Vec<f32>,
        input_source: &'static str,
    },
    Skipped {
        reason: String,
        input_source: Option<&'static str>,
    },
    Failed {
        reason: String,
        input_source: Option<&'static str>,
    },
}

fn is_heic_photo(photo: &PendingSemanticPhoto) -> bool {
    let fmt = photo.format.trim().to_ascii_lowercase();
    if fmt == "heic" || fmt == "heif" {
        return true;
    }
    Path::new(&photo.file_path)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .is_some_and(|ext| ext == "heic" || ext == "heif")
}

/// 推理线程数：默认 `(cpus / 2).clamp(1, 4)`，可用 `TIME_REEL_SEARCH_WORKERS` 覆盖
fn worker_count() -> usize {
    if let Some(n) = std::env::var("TIME_REEL_SEARCH_WORKERS")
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

/// 单张照片解码并编码（优先 640px `thumb_path` → `preview_path` → 原图；HEIC 无法解码记 `skipped`）
fn encode_single_photo(
    encoder: &dyn SemanticEncoder,
    photo: &PendingSemanticPhoto,
) -> SinglePhotoOutcome {
    let mut last_decode_err: Option<(String, &'static str)> = None;

    // 1. 优先 640px 缩略图（已校正 EXIF 方向，~4.8ms 解码预处理且余弦一致度 0.9988）
    if let Some(tp) = photo.thumb_path.as_deref().filter(|s| !s.trim().is_empty()) {
        let p = Path::new(tp);
        if p.is_file() {
            match encoder.encode_image_path(p, None) {
                Ok(emb) => {
                    return SinglePhotoOutcome::Ok {
                        embedding: emb,
                        input_source: "thumb",
                    };
                }
                Err(e) => {
                    last_decode_err = Some((format!("缩略图编码失败: {e:#}"), "thumb"));
                }
            }
        }
    }

    // 2. 回退 2048px 预览图（同样已校正 EXIF 方向）
    if let Some(pp) = photo
        .preview_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let p = Path::new(pp);
        if p.is_file() {
            match encoder.encode_image_path(p, None) {
                Ok(emb) => {
                    return SinglePhotoOutcome::Ok {
                        embedding: emb,
                        input_source: "preview",
                    };
                }
                Err(e) => {
                    last_decode_err = Some((format!("预览图编码失败: {e:#}"), "preview"));
                }
            }
        }
    }

    // 3. 最后回退原图（需要应用 EXIF orientation）
    let orig = Path::new(&photo.file_path);
    if orig.is_file() {
        let orient = photo.orientation.and_then(|o| u32::try_from(o).ok());
        match encoder.encode_image_path(orig, orient) {
            Ok(emb) => {
                return SinglePhotoOutcome::Ok {
                    embedding: emb,
                    input_source: "original",
                };
            }
            Err(e) => {
                if is_heic_photo(photo) {
                    return SinglePhotoOutcome::Skipped {
                        reason: format!("HEIC 缺少缩略图/预览图且无法直接解码，已跳过（{e:#}）"),
                        input_source: Some("original"),
                    };
                }
                return SinglePhotoOutcome::Failed {
                    reason: format!("原图编码失败: {e:#}"),
                    input_source: Some("original"),
                };
            }
        }
    }

    if is_heic_photo(photo) {
        return SinglePhotoOutcome::Skipped {
            reason: "HEIC 缺少缩略图/预览图且原文件不可读，已跳过".to_string(),
            input_source: Some("original"),
        };
    }

    if let Some((err, src)) = last_decode_err {
        SinglePhotoOutcome::Failed {
            reason: err,
            input_source: Some(src),
        }
    } else {
        SinglePhotoOutcome::Failed {
            reason: format!("图片文件不存在或不可读: {}", photo.file_path),
            input_source: None,
        }
    }
}

/// 语义索引与检索协调器（全局单例，注册在 Tauri `app.manage` 中，不依赖 `tauri`）
pub struct SemanticIndexCoordinator {
    running: AtomicBool,
    cancel: AtomicBool,
    pause: AtomicBool,
    progress: Mutex<SemanticIndexProgress>,
    vector_index: Arc<SqliteMemoryVectorIndex>,
    model_paths: ModelSearchPaths,
    model_resolution: RwLock<Option<ModelResolution>>,
    encoder: RwLock<Option<Arc<dyn SemanticEncoder>>>,
    /// 测试注入自定义编码器时为 true，绕过磁盘 ONNX 路径解析
    custom_encoder_mode: bool,
}

impl SemanticIndexCoordinator {
    pub fn new(model_paths: ModelSearchPaths) -> Self {
        Self {
            running: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            progress: Mutex::new(SemanticIndexProgress {
                phase: "idle".into(),
                ..Default::default()
            }),
            vector_index: Arc::new(SqliteMemoryVectorIndex::new()),
            model_paths,
            model_resolution: RwLock::new(None),
            encoder: RwLock::new(None),
            custom_encoder_mode: false,
        }
    }

    /// 供单测注入自定义 `SemanticEncoder`（如 MockEncoder 或真实 FP16 编码器）
    pub fn with_custom_encoder(
        encoder: Arc<dyn SemanticEncoder>,
        model_paths: ModelSearchPaths,
    ) -> Self {
        let ready = ModelResolution {
            state: ModelReadyState::Ready,
            source: Some("custom".into()),
            active_dir: Some(model_paths.primary_display_dir()),
            vision_path: None,
            text_path: None,
            vocab_path: None,
            error: None,
            help: String::new(),
        };
        Self {
            running: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            progress: Mutex::new(SemanticIndexProgress {
                phase: "idle".into(),
                ..Default::default()
            }),
            vector_index: Arc::new(SqliteMemoryVectorIndex::new()),
            model_paths,
            model_resolution: RwLock::new(Some(ready)),
            encoder: RwLock::new(Some(encoder)),
            custom_encoder_mode: true,
        }
    }

    pub fn model_paths(&self) -> &ModelSearchPaths {
        &self.model_paths
    }

    pub fn vector_index(&self) -> &Arc<SqliteMemoryVectorIndex> {
        &self.vector_index
    }

    pub fn active_model_id(&self) -> String {
        if let Ok(guard) = self.encoder.read() {
            if let Some(enc) = guard.as_ref() {
                return enc.model_id().to_string();
            }
        }
        CN_CLIP_RN50_MODEL_ID.to_string()
    }

    pub fn active_model_version(&self) -> i64 {
        if let Ok(guard) = self.encoder.read() {
            if let Some(enc) = guard.as_ref() {
                return enc.model_version();
            }
        }
        CN_CLIP_RN50_MODEL_VERSION
    }

    pub fn active_dim(&self) -> usize {
        if let Ok(guard) = self.encoder.read() {
            if let Some(enc) = guard.as_ref() {
                return enc.dim();
            }
        }
        CN_CLIP_RN50_DIM
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn is_paused_state(&self) -> bool {
        !self.is_running() && self.snapshot().phase == "paused"
    }

    pub fn try_start(&self) -> bool {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        self.cancel.store(false, Ordering::SeqCst);
        self.pause.store(false, Ordering::SeqCst);
        true
    }

    pub fn finish(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn request_pause(&self) {
        self.pause.store(true, Ordering::SeqCst);
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn should_stop_dispatch(&self) -> bool {
        self.cancel.load(Ordering::SeqCst) || self.pause.load(Ordering::SeqCst)
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn is_pause_requested(&self) -> bool {
        self.pause.load(Ordering::SeqCst) && !self.cancel.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> SemanticIndexProgress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }

    fn publish(&self, emit: &SemanticProgressFn, p: SemanticIndexProgress) {
        if let Ok(mut g) = self.progress.lock() {
            *g = p.clone();
        }
        emit(&p);
    }

    /// 强制重新扫描并执行字节数 + BLAKE3 校验（启动时、下载后或手动刷新调用）
    pub fn refresh_model_verification(&self) -> ModelResolution {
        if self.custom_encoder_mode {
            return self
                .model_resolution
                .read()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| resolve_and_verify_models(&self.model_paths));
        }
        let res = resolve_and_verify_models(&self.model_paths);
        if !res.is_ready() {
            if let Ok(mut eg) = self.encoder.write() {
                *eg = None;
            }
        }
        if let Ok(mut g) = self.model_resolution.write() {
            *g = Some(res.clone());
        }
        res
    }

    /// 获取已缓存的模型校验结果；若尚未校验过，则执行一次校验并缓存
    pub fn model_resolution(&self) -> ModelResolution {
        if let Ok(g) = self.model_resolution.read() {
            if let Some(res) = g.as_ref() {
                return res.clone();
            }
        }
        self.refresh_model_verification()
    }

    /// 获取或惰性创建编码器实例（仅当模型通过大小 + BLAKE3 校验时返回 Ok）
    pub fn get_or_create_encoder(&self) -> Result<Arc<dyn SemanticEncoder>> {
        if let Ok(g) = self.encoder.read() {
            if let Some(enc) = g.as_ref() {
                return Ok(enc.clone());
            }
        }
        let res = self.model_resolution();
        if !res.is_ready() {
            let reason = res
                .error
                .unwrap_or_else(|| "模型文件缺失或损坏".to_string());
            return Err(anyhow!(reason));
        }
        let vision = res
            .vision_path
            .ok_or_else(|| anyhow!("视觉模型路径缺失"))?;
        let text = res.text_path.ok_or_else(|| anyhow!("文本模型路径缺失"))?;
        let enc: Arc<dyn SemanticEncoder> = Arc::new(ChineseClipTractEncoder::new(
            vision,
            text,
            res.vocab_path.as_deref(),
        )?);
        if let Ok(mut g) = self.encoder.write() {
            *g = Some(enc.clone());
        }
        Ok(enc)
    }

    /// 删除照片后同步剔除内存向量
    pub fn remove_photo_ids(&self, photo_ids: &[i64]) {
        self.vector_index.remove_photo_ids(photo_ids);
    }

    /// 构建前端状态卡所需的完整状态快照
    pub async fn build_status(
        &self,
        pool: &SqlitePool,
        reverify_models: bool,
    ) -> Result<SemanticIndexStatus> {
        let resolution = if reverify_models {
            self.refresh_model_verification()
        } else {
            self.model_resolution()
        };
        let settings = load_semantic_settings(pool).await;
        let model_id = self.active_model_id();
        let model_version = self.active_model_version();
        let stats = query_semantic_stats(pool, &model_id, model_version, MAX_RETRY_COUNT).await?;
        let progress = self.snapshot();

        Ok(SemanticIndexStatus {
            running: self.is_running(),
            paused: self.is_paused_state(),
            enabled: settings.enabled,
            auto_index_on_import: settings.auto_index_on_import,
            min_similarity: settings.min_similarity,
            relative_margin: settings.relative_margin,
            top_k: settings.top_k,
            model_id,
            model_version,
            models_state: resolution.state.as_str().to_string(),
            models_ready: resolution.is_ready(),
            model_source: resolution.source,
            model_dir: resolution
                .active_dir
                .unwrap_or_else(|| self.model_paths.primary_display_dir())
                .to_string_lossy()
                .into_owned(),
            model_error: resolution.error,
            model_help: resolution.help,
            download_url_configured: settings.download_base_url.is_some(),
            download_base_url: settings.download_base_url,
            progress,
            stats,
        })
    }
}

/// 查询当前模型版本下待索引的照片列表（按拍摄时间倒序，优先索引近期照片）
async fn list_pending_photos(
    pool: &SqlitePool,
    model_id: &str,
    model_version: i64,
) -> Result<Vec<PendingSemanticPhoto>> {
    let rows = sqlx::query(
        r#"SELECT p.id, p.file_path, p.file_name, p.format, p.thumb_path, p.preview_path, p.orientation
           FROM photos p
           WHERE p.decode_status = 'ok'
             AND NOT EXISTS (
               SELECT 1 FROM semantic_scans s
               WHERE s.photo_id = p.id
                 AND s.model_id = ?1
                 AND s.model_version = ?2
                 AND (s.status IN ('ok', 'skipped') OR s.retry_count >= ?3)
             )
           ORDER BY p.taken_at DESC, p.id DESC"#,
    )
    .bind(model_id)
    .bind(model_version)
    .bind(MAX_RETRY_COUNT)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| PendingSemanticPhoto {
            id: r.get("id"),
            file_path: r.get("file_path"),
            file_name: r.get("file_name"),
            format: r.get("format"),
            thumb_path: r.get("thumb_path"),
            preview_path: r.get("preview_path"),
            orientation: r.get("orientation"),
        })
        .collect())
}

/// 执行一轮语义索引（调用前需已通过 `coord.try_start()` 抢占运行权；永不返回 Err，异常写入报告）
pub async fn run_semantic_index(
    pool: SqlitePool,
    coord: Arc<SemanticIndexCoordinator>,
    rebuild: bool,
    emit: SemanticProgressFn,
) -> SemanticIndexReport {
    let started = Instant::now();
    let mut report = SemanticIndexReport {
        status: "done".into(),
        ..Default::default()
    };

    let outcome = run_semantic_index_inner(&pool, &coord, rebuild, &emit, &mut report).await;
    report.elapsed_ms = started.elapsed().as_millis();

    match outcome {
        Ok(()) => {
            if coord.is_cancelled() {
                report.status = "cancelled".into();
            } else if coord.is_pause_requested() {
                report.status = "paused".into();
            } else {
                report.status = "done".into();
            }
        }
        Err(e) => {
            let msg = format!("{e:#}");
            if coord.is_cancelled() && msg.contains("已取消") {
                report.status = "cancelled".into();
            } else {
                tracing::warn!("语义索引任务失败: {msg}");
                report.status = "error".into();
                report.error = Some(msg);
            }
        }
    }

    // 无论成功、暂停、取消或出错，都主动释放视觉塔权重以节省 ~186 MiB 常驻内存
    if let Ok(g) = coord.encoder.read() {
        if let Some(enc) = g.as_ref() {
            enc.unload_vision();
        }
    }

    let model_id = coord.active_model_id();
    let model_version = coord.active_model_version();
    if let Ok(stats) = query_semantic_stats(&pool, &model_id, model_version, MAX_RETRY_COUNT).await
    {
        report.total_indexed_in_db = stats.photo_indexed;
    }

    let prev = coord.snapshot();
    let final_progress = SemanticIndexProgress {
        phase: report.status.clone(),
        total: prev.total.max(report.indexed + report.failed + report.skipped),
        done: report.indexed + report.failed + report.skipped,
        indexed: report.indexed,
        failed: report.failed,
        skipped: report.skipped,
        current: String::new(),
        download_file: None,
        download_received: 0,
        download_total: 0,
        message: report.error.clone().or_else(|| match report.status.as_str() {
            "paused" => Some("索引已暂停，已处理结果已保存，可随时继续".into()),
            "cancelled" => Some("索引已取消，已处理结果已保留".into()),
            "done" => Some(format!(
                "索引完成：本次新增 {} 张（库内已索引 {} 张）",
                report.indexed, report.total_indexed_in_db
            )),
            _ => None,
        }),
    };
    coord.publish(&emit, final_progress);
    report
}

async fn run_semantic_index_inner(
    pool: &SqlitePool,
    coord: &Arc<SemanticIndexCoordinator>,
    rebuild: bool,
    emit: &SemanticProgressFn,
    report: &mut SemanticIndexReport,
) -> Result<()> {
    // 1. 校验模型完整性（离线随包 / APPDATA）
    coord.publish(
        emit,
        SemanticIndexProgress {
            phase: "loading".into(),
            message: Some("正在校验并加载语义视觉模型…".into()),
            ..Default::default()
        },
    );

    let coord_for_load = coord.clone();
    let encoder = tokio::task::spawn_blocking(move || -> Result<Arc<dyn SemanticEncoder>> {
        if !coord_for_load.custom_encoder_mode {
            let res = coord_for_load.refresh_model_verification();
            if !res.is_ready() {
                return Err(anyhow!(
                    res.error
                        .unwrap_or_else(|| "模型文件缺失或损坏".to_string())
                ));
            }
        }
        let enc = coord_for_load.get_or_create_encoder()?;
        Ok(enc)
    })
    .await
    .map_err(|e| anyhow!("模型加载线程异常: {e}"))??;

    let model_id = encoder.model_id().to_string();
    let model_version = encoder.model_version();

    // 2. 若请求重建，先清理该模型旧向量与扫描状态
    if rebuild {
        clear_model_index(pool, &model_id, Some(coord.vector_index())).await?;
    }

    // 3. 查询待索引照片
    let pending = list_pending_photos(pool, &model_id, model_version).await?;
    let total = pending.len();
    if total == 0 {
        tracing::info!("语义索引：当前无待处理照片 (model={model_id} v{model_version})");
        return Ok(());
    }

    let workers = worker_count();
    tracing::info!(
        "语义索引开始：待处理 {total} 张，{workers} 个推理线程 (model={model_id} v{model_version})"
    );

    let mut progress = SemanticIndexProgress {
        phase: "indexing".into(),
        total,
        message: Some(format!("正在为 {total} 张照片建立画面语义索引…")),
        ..Default::default()
    };
    coord.publish(emit, progress.clone());

    let mut iter = pending.into_iter();
    let mut set: JoinSet<(PendingSemanticPhoto, SinglePhotoOutcome)> = JoinSet::new();
    let mut write_buf: Vec<PendingIndexWrite> = Vec::with_capacity(FLUSH_BATCH_SIZE);
    let mut last_flush = Instant::now();

    loop {
        while set.len() < workers && !coord.should_stop_dispatch() {
            let Some(photo) = iter.next() else { break };
            let enc = encoder.clone();
            set.spawn_blocking(move || {
                // 单图推理 panic 隔离：绝不影响整批索引任务
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    encode_single_photo(enc.as_ref(), &photo)
                }))
                .unwrap_or_else(|_| SinglePhotoOutcome::Failed {
                    reason: "推理线程发生未预期异常（已隔离）".to_string(),
                    input_source: None,
                });
                (photo, outcome)
            });
        }

        let Some(joined) = set.join_next().await else {
            break;
        };

        let (photo, outcome) = match joined {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("语义推理 worker join 异常: {e}");
                report.failed += 1;
                progress.done = report.indexed + report.failed + report.skipped;
                progress.failed = report.failed;
                coord.publish(emit, progress.clone());
                continue;
            }
        };

        match outcome {
            SinglePhotoOutcome::Ok {
                embedding,
                input_source,
            } => {
                report.indexed += 1;
                write_buf.push(PendingIndexWrite {
                    photo_id: photo.id,
                    model_id: model_id.clone(),
                    model_version,
                    status: "ok".into(),
                    error: None,
                    input_source: Some(input_source.into()),
                    embedding: Some(embedding),
                });
            }
            SinglePhotoOutcome::Skipped {
                reason,
                input_source,
            } => {
                tracing::info!("语义索引跳过 {}: {reason}", photo.file_name);
                report.skipped += 1;
                write_buf.push(PendingIndexWrite {
                    photo_id: photo.id,
                    model_id: model_id.clone(),
                    model_version,
                    status: "skipped".into(),
                    error: Some(reason),
                    input_source: input_source.map(ToString::to_string),
                    embedding: None,
                });
            }
            SinglePhotoOutcome::Failed {
                reason,
                input_source,
            } => {
                tracing::warn!("语义索引失败 {}: {reason}", photo.file_name);
                report.failed += 1;
                write_buf.push(PendingIndexWrite {
                    photo_id: photo.id,
                    model_id: model_id.clone(),
                    model_version,
                    status: "failed".into(),
                    error: Some(reason),
                    input_source: input_source.map(ToString::to_string),
                    embedding: None,
                });
            }
        }

        progress.done = report.indexed + report.failed + report.skipped;
        progress.indexed = report.indexed;
        progress.failed = report.failed;
        progress.skipped = report.skipped;
        progress.current = photo.file_name.clone();
        coord.publish(emit, progress.clone());

        if write_buf.len() >= FLUSH_BATCH_SIZE || last_flush.elapsed() >= FLUSH_INTERVAL {
            if let Err(e) = save_index_batch(pool, &write_buf, Some(coord.vector_index())).await {
                tracing::warn!("批量写入语义索引失败（降级逐条写入）: {e:#}");
                for item in &write_buf {
                    let _ = save_index_batch(
                        pool,
                        std::slice::from_ref(item),
                        Some(coord.vector_index()),
                    )
                    .await;
                }
            }
            write_buf.clear();
            last_flush = Instant::now();
        }
    }

    if !write_buf.is_empty() {
        if let Err(e) = save_index_batch(pool, &write_buf, Some(coord.vector_index())).await {
            tracing::warn!("尾部写入语义索引失败（降级逐条写入）: {e:#}");
            for item in &write_buf {
                let _ = save_index_batch(
                    pool,
                    std::slice::from_ref(item),
                    Some(coord.vector_index()),
                )
                .await;
            }
        }
    }

    Ok(())
}

/// 可选的可配置 URL 兜底下载任务（默认不开启；调用前需通过 `coord.try_start()` 抢占运行权）
pub async fn run_model_download(
    pool: SqlitePool,
    coord: Arc<SemanticIndexCoordinator>,
    base_url: String,
    emit: SemanticProgressFn,
) -> SemanticIndexReport {
    let started = Instant::now();
    coord.publish(
        &emit,
        SemanticIndexProgress {
            phase: "downloading".into(),
            message: Some("正在从配置的镜像下载离线语义模型…".into()),
            ..Default::default()
        },
    );

    let target_dir = coord.model_paths().appdata_models_dir.clone();
    let coord_for_cb = coord.clone();
    let emit_for_cb = emit.clone();
    let res = download_models_from_base_url(&base_url, &target_dir, &coord.cancel, move |tick| {
        coord_for_cb.publish(
            &emit_for_cb,
            SemanticIndexProgress {
                phase: "downloading".into(),
                download_file: Some(tick.file.clone()),
                download_received: tick.received,
                download_total: tick.total,
                message: Some(format!("正在下载模型文件 {}", tick.file)),
                ..Default::default()
            },
        );
    })
    .await;

    let mut report = SemanticIndexReport {
        elapsed_ms: started.elapsed().as_millis(),
        ..Default::default()
    };

    match res {
        Ok(()) => {
            let verified = coord.refresh_model_verification();
            if verified.is_ready() {
                report.status = "done".into();
                coord.publish(
                    &emit,
                    SemanticIndexProgress {
                        phase: "done".into(),
                        message: Some("语义模型下载并校验通过，可以开始索引".into()),
                        ..Default::default()
                    },
                );
            } else {
                let msg = verified
                    .error
                    .unwrap_or_else(|| "下载完成后校验失败".to_string());
                report.status = "error".into();
                report.error = Some(msg.clone());
                coord.publish(
                    &emit,
                    SemanticIndexProgress {
                        phase: "error".into(),
                        message: Some(msg),
                        ..Default::default()
                    },
                );
            }
        }
        Err(e) => {
            let msg = format!("{e:#}");
            if coord.is_cancelled() && msg.contains("已取消") {
                report.status = "cancelled".into();
            } else {
                report.status = "error".into();
                report.error = Some(msg.clone());
            }
            coord.publish(
                &emit,
                SemanticIndexProgress {
                    phase: report.status.clone(),
                    message: Some(msg),
                    ..Default::default()
                },
            );
        }
    }

    let model_id = coord.active_model_id();
    let model_version = coord.active_model_version();
    if let Ok(stats) = query_semantic_stats(&pool, &model_id, model_version, MAX_RETRY_COUNT).await
    {
        report.total_indexed_in_db = stats.photo_indexed;
    }
    report
}
