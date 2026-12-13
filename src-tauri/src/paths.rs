//! 单一应用数据目录解析器（便携模式 / 用户配置模式唯一真源）
//!
//! 判定顺序（严格不依赖当前工作目录 CWD）：
//! 1. 环境变量 `TIMEREEL_DATA_DIR`（设置且去除首尾空白后非空）→ 使用该目录
//! 2. exe 同级存在标记文件 `portable.flag` **或** 已存在 `data/` 目录 → `exe目录/data`
//! 3. 否则 → 系统用户配置目录（Windows 为 `%APPDATA%\com.timereel.app`）
//!
//! 若目标便携目录无法创建或不可写（例如 exe 放在 Program Files 或只读目录），
//! 自动回退到用户配置目录并记录清晰的 `fallback_reason`，绝不静默失败或崩溃。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

pub const ENV_DATA_DIR: &str = "TIMEREEL_DATA_DIR";
pub const PORTABLE_FLAG_FILE: &str = "portable.flag";
pub const PORTABLE_DATA_DIR_NAME: &str = "data";
pub const DB_FILE_NAME: &str = "time-reel.db";
pub const THUMBS_DIR_NAME: &str = "thumbs";
pub const FACES_DIR_NAME: &str = "faces";
pub const MODELS_DIR_NAME: &str = "models";
pub const LOGS_DIR_NAME: &str = "logs";
pub const STARTUP_LOG_FILE_NAME: &str = "startup.log";
#[allow(dead_code)]
pub const EXPORTS_DIR_NAME: &str = "exports";
pub const WEBVIEW2_DIR_NAME: &str = "webview2";

static PROBE_SEQ: AtomicU64 = AtomicU64::new(1);

/// 存储模式：便携（随程序目录或环境变量）| 用户配置（%APPDATA%）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    Portable,
    Profile,
}

impl StorageMode {
    pub fn as_str(self) -> &'static str {
        match self {
            StorageMode::Portable => "portable",
            StorageMode::Profile => "profile",
        }
    }
}

/// 数据目录命中来源（便于日志排查与设置页展示）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataDirSource {
    EnvOverride,
    PortableFlag,
    PortableDataDir,
    ProfileDefault,
    ProfileFallback,
}

impl DataDirSource {
    pub fn as_str(self) -> &'static str {
        match self {
            DataDirSource::EnvOverride => "env",
            DataDirSource::PortableFlag => "portable_flag",
            DataDirSource::PortableDataDir => "portable_data_dir",
            DataDirSource::ProfileDefault => "profile_default",
            DataDirSource::ProfileFallback => "profile_fallback",
        }
    }
}

/// 应用全局数据目录解析结果（通过 Tauri state 注入，所有模块统一由此派生路径）
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_root: PathBuf,
    pub mode: StorageMode,
    pub source: DataDirSource,
    pub exe_dir: Option<PathBuf>,
    pub profile_dir: PathBuf,
    pub portable_data_dir: Option<PathBuf>,
    pub portable_flag_path: Option<PathBuf>,
    pub fallback_reason: Option<String>,
    pub attempted_dir: Option<PathBuf>,
}

/// 暴露给前端设置页与全局提示条的数据存储信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataStorageInfo {
    pub data_root: String,
    pub mode: StorageMode,
    pub source: DataDirSource,
    pub exe_dir: Option<String>,
    pub portable_data_dir: Option<String>,
    pub profile_dir: String,
    pub fallback_occurred: bool,
    pub fallback_reason: Option<String>,
    pub attempted_dir: Option<String>,
    pub can_convert_to_portable: bool,
    pub portable_already_prepared: bool,
}

/// 从「用户配置」转为「便携」模式（仅复制，绝不删原库）的执行结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertToPortableReport {
    pub target_data_dir: String,
    pub flag_path: String,
    pub source_data_dir: String,
    pub copied_files: usize,
    pub copied_bytes: u64,
    pub rebased_cache_rows: usize,
    pub original_preserved: bool,
    pub message: String,
}

impl AppPaths {
    /// 生产运行期入口：读取 `TIMEREEL_DATA_DIR` 与 `current_exe().parent()`，不依赖 CWD
    pub fn resolve_runtime(profile_dir: &Path) -> Result<Self> {
        let env_val = std::env::var(ENV_DATA_DIR).ok();
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        Self::resolve_with_inputs(env_val.as_deref(), exe_dir.as_deref(), profile_dir)
    }

    /// 读取真实 `TIMEREEL_DATA_DIR` 环境变量但允许注入 `exe_dir` 与 `profile_dir`（便于集成测试）
    #[allow(dead_code)]
    pub fn resolve_from_env_and_dirs(
        exe_dir: Option<&Path>,
        profile_dir: &Path,
    ) -> Result<Self> {
        let env_val = std::env::var(ENV_DATA_DIR).ok();
        Self::resolve_with_inputs(env_val.as_deref(), exe_dir, profile_dir)
    }

    /// 纯输入解析入口（完全可预测、可隔离单测，不触碰 CWD 或全局环境变量）
    pub fn resolve_with_inputs(
        env_data_dir: Option<&str>,
        exe_dir: Option<&Path>,
        profile_dir: &Path,
    ) -> Result<Self> {
        let exe_dir_owned = exe_dir.map(|p| p.to_path_buf());
        let portable_data_dir = exe_dir.map(|d| d.join(PORTABLE_DATA_DIR_NAME));
        let portable_flag_path = exe_dir.map(|d| d.join(PORTABLE_FLAG_FILE));

        // 1. 环境变量 TIMEREEL_DATA_DIR（若设置且非空）
        if let Some(raw) = env_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
            let candidate = PathBuf::from(raw);
            match ensure_writable_dir(&candidate) {
                Ok(()) => {
                    return Ok(Self {
                        data_root: candidate,
                        mode: StorageMode::Portable,
                        source: DataDirSource::EnvOverride,
                        exe_dir: exe_dir_owned,
                        profile_dir: profile_dir.to_path_buf(),
                        portable_data_dir,
                        portable_flag_path,
                        fallback_reason: None,
                        attempted_dir: None,
                    });
                }
                Err(err) => {
                    ensure_writable_dir(profile_dir).map_err(|pe| {
                        anyhow!(
                            "环境变量 {ENV_DATA_DIR} 目录不可写（{err}），且回退用户配置目录 {} 也失败（{pe}）",
                            profile_dir.display()
                        )
                    })?;
                    return Ok(Self {
                        data_root: profile_dir.to_path_buf(),
                        mode: StorageMode::Profile,
                        source: DataDirSource::ProfileFallback,
                        exe_dir: exe_dir_owned,
                        profile_dir: profile_dir.to_path_buf(),
                        portable_data_dir,
                        portable_flag_path,
                        fallback_reason: Some(format!(
                            "环境变量 {ENV_DATA_DIR} 指定的目录 {} 不可写（{err}），已自动回退到用户配置目录 {}",
                            candidate.display(),
                            profile_dir.display()
                        )),
                        attempted_dir: Some(candidate),
                    });
                }
            }
        }

        // 2. exe 同级存在 portable.flag 或已存在 data/ 目录 → exe目录/data
        if let Some(ed) = exe_dir {
            let flag_path = ed.join(PORTABLE_FLAG_FILE);
            let data_dir = ed.join(PORTABLE_DATA_DIR_NAME);
            let has_flag = flag_path.is_file();
            let has_data_dir = data_dir.is_dir();

            if has_flag || has_data_dir {
                let source = if has_flag {
                    DataDirSource::PortableFlag
                } else {
                    DataDirSource::PortableDataDir
                };
                match ensure_writable_dir(&data_dir) {
                    Ok(()) => {
                        return Ok(Self {
                            data_root: data_dir,
                            mode: StorageMode::Portable,
                            source,
                            exe_dir: exe_dir_owned,
                            profile_dir: profile_dir.to_path_buf(),
                            portable_data_dir,
                            portable_flag_path,
                            fallback_reason: None,
                            attempted_dir: None,
                        });
                    }
                    Err(err) => {
                        ensure_writable_dir(profile_dir).map_err(|pe| {
                            anyhow!(
                                "便携数据目录 {} 不可写（{err}），且回退用户配置目录 {} 也失败（{pe}）",
                                data_dir.display(),
                                profile_dir.display()
                            )
                        })?;
                        return Ok(Self {
                            data_root: profile_dir.to_path_buf(),
                            mode: StorageMode::Profile,
                            source: DataDirSource::ProfileFallback,
                            exe_dir: exe_dir_owned,
                            profile_dir: profile_dir.to_path_buf(),
                            portable_data_dir,
                            portable_flag_path,
                            fallback_reason: Some(format!(
                                "便携数据目录 {} 不可写（{err}），已自动回退到用户配置目录 {}",
                                data_dir.display(),
                                profile_dir.display()
                            )),
                            attempted_dir: Some(data_dir),
                        });
                    }
                }
            }
        }

        // 3. 默认回退到用户配置目录（保持老用户库兼容）
        ensure_writable_dir(profile_dir).map_err(|pe| {
            anyhow!(
                "无法创建或写入用户配置目录 {}：{pe}",
                profile_dir.display()
            )
        })?;
        Ok(Self {
            data_root: profile_dir.to_path_buf(),
            mode: StorageMode::Profile,
            source: DataDirSource::ProfileDefault,
            exe_dir: exe_dir_owned,
            profile_dir: profile_dir.to_path_buf(),
            portable_data_dir,
            portable_flag_path,
            fallback_reason: None,
            attempted_dir: None,
        })
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    pub fn is_portable(&self) -> bool {
        self.mode == StorageMode::Portable
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_root.join(DB_FILE_NAME)
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.data_root.join(THUMBS_DIR_NAME)
    }

    pub fn faces_dir(&self) -> PathBuf {
        self.data_root.join(FACES_DIR_NAME)
    }

    pub fn face_models_dir(&self) -> PathBuf {
        self.data_root.join(MODELS_DIR_NAME).join("face")
    }

    #[allow(dead_code)]
    pub fn search_models_root(&self) -> PathBuf {
        self.data_root.join(MODELS_DIR_NAME).join("search")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_root.join(LOGS_DIR_NAME)
    }

    pub fn startup_log_path(&self) -> PathBuf {
        self.logs_dir().join(STARTUP_LOG_FILE_NAME)
    }

    #[allow(dead_code)]
    pub fn exports_dir(&self) -> PathBuf {
        self.data_root.join(EXPORTS_DIR_NAME)
    }

    /// 便携模式下用于承载 WebView2 浏览器/GPU 缓存的目录（`<data_root>/webview2`）
    pub fn webview_data_dir(&self) -> PathBuf {
        self.data_root.join(WEBVIEW2_DIR_NAME)
    }

    /// 生成固定格式的启动日志行：`data_root=... mode=portable|profile source=...`
    pub fn format_startup_log_line(&self) -> String {
        format!(
            "data_root={} mode={} source={}",
            self.data_root.display(),
            self.mode.as_str(),
            self.source.as_str()
        )
    }

    /// 将启动判定结果追加写入 `<data_root>/logs/startup.log`（非致命，失败仅打日志不阻断启动）
    pub fn append_startup_log(&self) {
        let log_dir = self.logs_dir();
        if let Err(e) = fs::create_dir_all(&log_dir) {
            tracing::warn!("创建日志目录 {} 失败: {e}", log_dir.display());
            return;
        }
        let log_path = self.startup_log_path();
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let mut line = format!("[{ts}] {}", self.format_startup_log_line());
        if let Some(reason) = &self.fallback_reason {
            line.push_str(&format!(" fallback=\"{reason}\""));
        }
        line.push('\n');
        match OpenOptions::new().create(true).append(true).open(&log_path) {
            Ok(mut f) => {
                let _ = f.write_all(line.as_bytes());
            }
            Err(e) => {
                tracing::warn!("写入启动日志 {} 失败: {e}", log_path.display());
            }
        }
    }

    /// 转换为前端可消费的存储信息快照
    pub fn to_storage_info(&self) -> DataStorageInfo {
        let portable_already_prepared = self
            .portable_flag_path
            .as_ref()
            .map(|p| p.is_file())
            .unwrap_or(false)
            && self
                .portable_data_dir
                .as_ref()
                .map(|d| d.join(DB_FILE_NAME).is_file())
                .unwrap_or(false);

        DataStorageInfo {
            data_root: self.data_root.to_string_lossy().into_owned(),
            mode: self.mode,
            source: self.source,
            exe_dir: self
                .exe_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            portable_data_dir: self
                .portable_data_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            profile_dir: self.profile_dir.to_string_lossy().into_owned(),
            fallback_occurred: self.fallback_reason.is_some(),
            fallback_reason: self.fallback_reason.clone(),
            attempted_dir: self
                .attempted_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            can_convert_to_portable: self.mode == StorageMode::Profile && self.exe_dir.is_some(),
            portable_already_prepared,
        }
    }
}

/// 校验目录可创建且真正可写（通过创建并立即删除探针文件，规避 Windows 只读目录 / Program Files ACL 误判）
pub fn ensure_writable_dir(dir: &Path) -> std::result::Result<(), String> {
    if dir.exists() && !dir.is_dir() {
        return Err(format!("路径已存在但不是文件夹：{}", dir.display()));
    }
    fs::create_dir_all(dir).map_err(|e| format!("无法创建目录：{}", e))?;

    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe = dir.join(format!(".tr-dir-probe-{}-{seq}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|e| format!("目录无写入权限：{}", e))?;
    let write_res = file.write_all(b"ok");
    drop(file);
    let _ = fs::remove_file(&probe);
    write_res.map_err(|e| format!("目录写入测试失败：{}", e))?;
    Ok(())
}

/// 从路径字符串中提取文件名（同时兼容 Windows `\` 与 Unix `/` 分隔符）
fn extract_leaf_file_name(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
}

/// 启动时或便携复制后，将指向旧数据目录的缩略图/预览图/人脸头像缓存路径平滑重锚定到当前 `data_root`
///
/// 仅当目标缓存文件确实存在于当前 `thumbs_dir` / `faces_dir` 且原记录路径不在当前目录下时更新，
/// 不会破坏不存在于磁盘的合成测试路径，也绝不修改原照片 `file_path`。
pub async fn reanchor_db_cache_paths(
    pool: &SqlitePool,
    thumbs_dir: &Path,
    faces_dir: &Path,
) -> Result<usize> {
    let mut updated = 0usize;

    // 1. 照片缩略图 & 预览图
    let photo_rows = sqlx::query(
        r#"SELECT id, thumb_path, preview_path
           FROM photos
           WHERE thumb_path IS NOT NULL OR preview_path IS NOT NULL"#,
    )
    .fetch_all(pool)
    .await?;

    let mut photo_updates: Vec<(i64, Option<String>, Option<String>)> = Vec::new();
    for r in photo_rows {
        let id: i64 = r.get("id");
        let thumb_path: Option<String> = r.get("thumb_path");
        let preview_path: Option<String> = r.get("preview_path");

        let next_thumb = reanchor_single_cache_path(thumb_path.as_deref(), thumbs_dir);
        let next_preview = reanchor_single_cache_path(preview_path.as_deref(), thumbs_dir);

        if next_thumb.is_some() || next_preview.is_some() {
            photo_updates.push((
                id,
                next_thumb.or(thumb_path),
                next_preview.or(preview_path),
            ));
        }
    }

    // 2. 人脸头像裁剪（表可能尚未建立，若查询失败则跳过）
    let mut face_updates: Vec<(i64, String)> = Vec::new();
    if let Ok(face_rows) =
        sqlx::query("SELECT id, crop_path FROM faces WHERE crop_path IS NOT NULL")
            .fetch_all(pool)
            .await
    {
        for r in face_rows {
            let id: i64 = r.get("id");
            let crop_path: Option<String> = r.get("crop_path");
            if let Some(next_crop) = reanchor_single_cache_path(crop_path.as_deref(), faces_dir) {
                face_updates.push((id, next_crop));
            }
        }
    }

    if photo_updates.is_empty() && face_updates.is_empty() {
        return Ok(0);
    }

    let mut tx = pool.begin().await?;
    for (id, t, p) in photo_updates {
        sqlx::query("UPDATE photos SET thumb_path = ?, preview_path = ? WHERE id = ?")
            .bind(t)
            .bind(p)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        updated += 1;
    }
    for (id, crop) in face_updates {
        sqlx::query("UPDATE faces SET crop_path = ? WHERE id = ?")
            .bind(crop)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        updated += 1;
    }
    tx.commit().await?;
    Ok(updated)
}

fn reanchor_single_cache_path(current: Option<&str>, target_dir: &Path) -> Option<String> {
    let raw = current?.trim();
    if raw.is_empty() {
        return None;
    }
    let cur_path = Path::new(raw);
    if cur_path.parent() == Some(target_dir) {
        return None;
    }
    let file_name = extract_leaf_file_name(raw)?;
    let candidate = target_dir.join(file_name);
    if candidate.is_file() {
        let candidate_str = candidate.to_string_lossy().into_owned();
        if candidate_str != raw {
            return Some(candidate_str);
        }
    }
    None
}

/// 递归复制目录（只读源目录，绝不修改或删除任何源文件）
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(usize, u64)> {
    if !src.is_dir() {
        return Ok((0, 0));
    }
    fs::create_dir_all(dst)
        .with_context(|| format!("无法创建目标目录 {}", dst.display()))?;
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in fs::read_dir(src).with_context(|| format!("读取目录失败 {}", src.display()))? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            let (f, b) = copy_dir_recursive(&src_path, &dst_path)?;
            files += f;
            bytes += b;
        } else if file_type.is_file() {
            let copied = fs::copy(&src_path, &dst_path).with_context(|| {
                format!(
                    "复制文件失败 {} -> {}",
                    src_path.display(),
                    dst_path.display()
                )
            })?;
            files += 1;
            bytes += copied;
        }
    }
    Ok((files, bytes))
}

/// 从「用户配置」模式转为「便携」模式：
/// 1. 校验程序目录与目标 `data/` 可写（绝不修改或删除原库任何文件）
/// 2. 使用 SQLite `VACUUM INTO` 将当前在线库完整快照复制到 `exe目录/data/time-reel.db`
/// 3. 递归复制 `thumbs/`、`faces/`、`models/`（若存在）到 `exe目录/data/`
/// 4. 在新复制的 `data/time-reel.db` 内重锚定缩略图与头像路径（原库零修改）
/// 5. 在 exe 同级写入空标记文件 `portable.flag`
pub async fn convert_profile_to_portable(
    pool: &SqlitePool,
    paths: &AppPaths,
) -> Result<ConvertToPortableReport> {
    if paths.mode == StorageMode::Portable {
        return Err(anyhow!("当前已是便携模式，无需重复转换"));
    }
    let exe_dir = paths
        .exe_dir
        .as_deref()
        .ok_or_else(|| anyhow!("无法定位程序所在目录，暂不支持自动转为便携模式"))?;
    let target_data_dir = exe_dir.join(PORTABLE_DATA_DIR_NAME);
    let flag_path = exe_dir.join(PORTABLE_FLAG_FILE);

    if paths.data_root == target_data_dir {
        return Err(anyhow!("当前数据目录已是目标 data 目录"));
    }

    // 先检查程序目录与目标 data 目录均具备写权限，避免半途失败
    ensure_writable_dir(exe_dir).map_err(|e| {
        anyhow!(
            "程序所在目录 {} 不可写（{e}），请先将整个程序文件夹复制到非系统保护目录（如 D:\\TimeReel）后再转为便携模式",
            exe_dir.display()
        )
    })?;
    ensure_writable_dir(&target_data_dir).map_err(|e| {
        anyhow!(
            "无法写入便携数据目录 {}（{e}）",
            target_data_dir.display()
        )
    })?;

    // 1. 使用 SQLite VACUUM INTO 导出事务一致的单文件快照到临时文件再原子替换
    let target_db = target_data_dir.join(DB_FILE_NAME);
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_db = target_data_dir.join(format!(
        "{DB_FILE_NAME}.portable-tmp-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_file(&tmp_db);

    let tmp_db_str = tmp_db.to_string_lossy().into_owned();
    sqlx::query("VACUUM INTO ?")
        .bind(&tmp_db_str)
        .execute(pool)
        .await
        .with_context(|| format!("复制数据库快照到 {} 失败", tmp_db.display()))?;

    let db_bytes = fs::metadata(&tmp_db).map(|m| m.len()).unwrap_or(0);

    // 清理目标目录可能残留的旧 wal/shm（仅目标目录，绝不碰原库）
    let _ = fs::remove_file(target_data_dir.join(format!("{DB_FILE_NAME}-wal")));
    let _ = fs::remove_file(target_data_dir.join(format!("{DB_FILE_NAME}-shm")));
    if target_db.exists() {
        fs::remove_file(&target_db)
            .with_context(|| format!("无法替换目标库文件 {}", target_db.display()))?;
    }
    fs::rename(&tmp_db, &target_db)
        .with_context(|| format!("无法落盘目标库文件 {}", target_db.display()))?;

    let mut copied_files = 1usize;
    let mut copied_bytes = db_bytes;

    // 2. 复制缓存与模型子目录（thumbs / faces / models），原目录只读不删
    let src_root = paths.data_root.clone();
    let dst_root = target_data_dir.clone();
    let (sub_files, sub_bytes) = tokio::task::spawn_blocking(move || -> Result<(usize, u64)> {
        let mut total_f = 0usize;
        let mut total_b = 0u64;
        for sub in [THUMBS_DIR_NAME, FACES_DIR_NAME, MODELS_DIR_NAME] {
            let s = src_root.join(sub);
            if s.is_dir() {
                let d = dst_root.join(sub);
                let (f, b) = copy_dir_recursive(&s, &d)?;
                total_f += f;
                total_b += b;
            }
        }
        Ok((total_f, total_b))
    })
    .await
    .map_err(|e| anyhow!("复制缓存文件任务异常中断：{e}"))??;

    copied_files += sub_files;
    copied_bytes += sub_bytes;

    // 3. 在新复制的 data/time-reel.db 中重锚定 thumbs/ 与 faces/ 路径（绝不改动原库）
    let target_opts = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&target_db)
        .foreign_keys(true);
    let target_pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(target_opts)
        .await
        .with_context(|| format!("打开复制后的便携库 {} 失败", target_db.display()))?;
    let rebased_cache_rows = reanchor_db_cache_paths(
        &target_pool,
        &target_data_dir.join(THUMBS_DIR_NAME),
        &target_data_dir.join(FACES_DIR_NAME),
    )
    .await
    .unwrap_or(0);
    target_pool.close().await;

    // 4. 全部复制与校验完成后，再写入空 portable.flag（确保下次启动进入便携模式）
    if !flag_path.exists() {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&flag_path)
            .with_context(|| format!("写入便携标记文件 {} 失败", flag_path.display()))?;
    }

    Ok(ConvertToPortableReport {
        target_data_dir: target_data_dir.to_string_lossy().into_owned(),
        flag_path: flag_path.to_string_lossy().into_owned(),
        source_data_dir: paths.data_root.to_string_lossy().into_owned(),
        copied_files,
        copied_bytes,
        rebased_cache_rows,
        original_preserved: true,
        message: "已复制到 data\\，重启后生效".to_string(),
    })
}
