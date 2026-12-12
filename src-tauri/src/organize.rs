//! 按智能分类整理导出核心模块（零 tauri 依赖，纯逻辑 + 安全文件传输 + SQLite 读写）
//!
//! 职责：
//! 1. 公共安全文件操作原语（无静默覆盖复制、原子覆盖、跨盘回退移动、失败自动回滚）—— 供平铺传输 `ops.rs` 与分类整理复用
//! 2. 目录结构模板校验与渲染（`<分类>/<标签>/`、`<年>/<月>/`、`<分类>/<标签>/<年>-<月>/` 及自定义模板）
//! 3. 目标目录安全校验（存在性、可写探测、禁止导出到照片库内部造成扫描递归）
//! 4. Dry-run 预览规划（统计将写入、冲突、视频/解码失败/缺失/同路径跳过、总字节数与目录树）
//! 5. 后台执行与取消支持（逐张进度回调、移动模式同步更新库索引并在 DB 失败时自动回滚磁盘文件）

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::{Datelike, DateTime, Local};
use sqlx::{Row, SqlitePool};

use crate::models::{
    ConflictPolicy, OrganizeExportReport, OrganizeFolderPreview, OrganizeItemPreview,
    OrganizeMode, OrganizePreview, OrganizeProgress, OrganizeRequest, OrganizeSkipBreakdown,
    OrganizeSource, PhotoOpFailure,
};

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

const MAX_PREVIEW_FOLDERS: usize = 60;
const MAX_PREVIEW_SAMPLES: usize = 40;
const MAX_MISSING_SAMPLES: usize = 10;
const MAX_REPORT_FAILURES: usize = 50;

pub const SUPPORTED_PLACEHOLDERS: &[&str] = &[
    "分类", "标签", "年", "月", "相机", "地点", "人物",
];

// ───────────────────────── 公共文件状态与路径安全原语 ─────────────────────────

/// 区分“文件确实不存在（NotFound）”、“无权限访问（PermissionDenied）”与“磁盘离线等其他 I/O 异常”
#[derive(Debug)]
pub enum FilePresence {
    Exists,
    Missing,
    PermissionDenied(String),
    Error(String),
}

pub fn check_file_presence(path: &Path) -> FilePresence {
    match fs::symlink_metadata(path) {
        Ok(_) => FilePresence::Exists,
        Err(e) if e.kind() == io::ErrorKind::NotFound => FilePresence::Missing,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            FilePresence::PermissionDenied(format!("无权限访问文件：{e}"))
        }
        Err(e) => FilePresence::Error(format!("无法访问文件：{e}")),
    }
}

/// 校验源文件存在且具备读取权限（在 Unix/Windows 上补充探测 `File::open`，准确识别无权限文件）
pub fn check_source_readable(path: &Path) -> FilePresence {
    match check_file_presence(path) {
        FilePresence::Exists => match fs::File::open(path) {
            Ok(_) => FilePresence::Exists,
            Err(e) if e.kind() == io::ErrorKind::NotFound => FilePresence::Missing,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                FilePresence::PermissionDenied(format!("无权限读取源文件：{e}"))
            }
            Err(e) => FilePresence::Error(format!("无法读取源文件：{e}")),
        },
        other => other,
    }
}

/// 校验目标文件夹存在且为目录
pub fn validate_target_dir(target_dir: &Path) -> Result<PathBuf, String> {
    let raw = target_dir.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请选择有效的目标文件夹".into());
    }
    let path = PathBuf::from(trimmed);
    let meta = fs::metadata(&path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => format!("目标文件夹不存在：{trimmed}"),
        io::ErrorKind::PermissionDenied => format!("无权限访问目标文件夹：{trimmed}"),
        _ => format!("无法访问目标文件夹 {trimmed}：{e}"),
    })?;
    if !meta.is_dir() {
        return Err(format!("所选路径不是文件夹：{trimmed}"));
    }
    Ok(path)
}

fn strip_windows_verbatim_prefix(s: &str) -> &str {
    s.strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix("//?/"))
        .unwrap_or(s)
}

fn looks_like_windows_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// 规范化路径字符串以便跨平台比较（统一 `/` 分隔、剥离 `\\?\` 与多余尾斜杠）
pub fn normalize_path_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy();
    let stripped = strip_windows_verbatim_prefix(raw.trim());
    let mut norm = stripped.replace('\\', "/");
    while norm.contains("//") && !norm.starts_with("//") {
        norm = norm.replace("//", "/");
    }
    while norm.len() > 1 && norm.ends_with('/') {
        // 保留 Windows 盘符根目录如 `D:/`
        if norm.len() == 3 && looks_like_windows_path(&norm) {
            break;
        }
        norm.pop();
    }
    if cfg!(windows) || looks_like_windows_path(&norm) {
        norm.to_lowercase()
    } else {
        norm
    }
}

/// 比较两个路径是否指向同一位置（Windows 下大小写与分隔符不敏感）
pub fn is_same_path(a: &Path, b: &Path) -> bool {
    normalize_path_key(a) == normalize_path_key(b)
}

/// 判断 `candidate` 是否与 `root` 相同，或位于 `root` 目录内部
pub fn is_same_or_inside_dir(candidate: &Path, root: &Path) -> bool {
    let cand_key = normalize_path_key(candidate);
    let root_key = normalize_path_key(root);
    if cand_key.is_empty() || root_key.is_empty() {
        return false;
    }
    if cand_key == root_key {
        return true;
    }
    let prefix = if root_key.ends_with('/') {
        root_key
    } else {
        format!("{root_key}/")
    };
    cand_key.starts_with(&prefix)
}

/// 实际探测目标目录是否可写（创建并立即删除临时探测文件，不留垃圾）
pub fn probe_dir_writable(dir: &Path) -> Result<(), String> {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe = dir.join(format!(".tr-write-probe-{}-{seq}.tmp", std::process::id()));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|e| match e.kind() {
            io::ErrorKind::PermissionDenied => {
                format!("目标文件夹不可写或无写入权限：{}", dir.display())
            }
            _ => format!("目标文件夹无法写入（{}）：{e}", dir.display()),
        })?;
    let write_res = f.write_all(b"ok").and_then(|_| f.flush());
    drop(f);
    let _ = fs::remove_file(&probe);
    write_res.map_err(|e| format!("目标文件夹写入测试失败：{}（{e}）", dir.display()))
}

/// 校验整理导出目标根目录：存在且为目录、不在任何照片库目录内（防扫描递归）、且具备写权限
pub fn validate_export_target_root(
    target_root: &Path,
    library_folders: &[String],
) -> Result<PathBuf, String> {
    let target = validate_target_dir(target_root)?;
    for lib_dir in library_folders {
        let trimmed = lib_dir.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lib_path = Path::new(trimmed);
        if is_same_or_inside_dir(&target, lib_path) {
            return Err(format!(
                "不能将导出目录设在照片库目录「{trimmed}」内部，否则下次扫描会导致递归重复导入；请选择照片库之外的文件夹"
            ));
        }
    }
    probe_dir_writable(&target)?;
    Ok(target)
}

/// 构造不冲突的新文件名：`stem (1).ext`、`stem (2).ext` ...
pub fn make_numbered_filename(file_name: &str, index: usize) -> String {
    let p = Path::new(file_name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file_name.to_string());
    match p.extension().map(|e| e.to_string_lossy().into_owned()) {
        Some(ext) if !ext.is_empty() => format!("{stem} ({index}).{ext}"),
        _ => format!("{stem} ({index})"),
    }
}

pub fn candidate_key(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// 在目标目录中按策略解析最终写入路径，保证不与现有文件或同批次已占用路径冲突
pub fn pick_non_conflicting_dest(
    target_dir: &Path,
    file_name: &str,
    reserved: &HashSet<String>,
) -> Result<(PathBuf, String, bool), String> {
    let base_key = candidate_key(file_name);
    let base_dest = target_dir.join(file_name);
    if !reserved.contains(&base_key)
        && matches!(check_file_presence(&base_dest), FilePresence::Missing)
    {
        return Ok((base_dest, file_name.to_string(), false));
    }

    for idx in 1..=9999 {
        let candidate = make_numbered_filename(file_name, idx);
        let key = candidate_key(&candidate);
        if reserved.contains(&key) {
            continue;
        }
        let dest = target_dir.join(&candidate);
        match check_file_presence(&dest) {
            FilePresence::Missing => return Ok((dest, candidate, true)),
            FilePresence::Exists => continue,
            FilePresence::PermissionDenied(e) | FilePresence::Error(e) => return Err(e),
        }
    }
    Err(format!("无法为「{file_name}」生成不冲突的新文件名"))
}

fn make_sibling_temp_path(dest: &Path, tag: &str) -> PathBuf {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let base = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    parent.join(format!(".tr-{tag}-{}-{seq}-{base}", std::process::id()))
}

/// 原子不覆盖复制：使用 `create_new(true)` + 字节数校验，失败立即清理半份文件，绝不静默覆盖
pub fn copy_file_no_overwrite(src: &Path, dest: &Path) -> io::Result<u64> {
    let expected_len = fs::metadata(src)?.len();
    let mut reader = fs::File::open(src)?;
    let mut writer = OpenOptions::new().write(true).create_new(true).open(dest)?;
    let copy_res = (|| -> io::Result<u64> {
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            total += n as u64;
        }
        writer.flush()?;
        writer.sync_data()?;
        Ok(total)
    })();

    match copy_res {
        Ok(bytes) if bytes == expected_len => Ok(bytes),
        Ok(bytes) => {
            drop(writer);
            let _ = fs::remove_file(dest);
            Err(io::Error::new(
                io::ErrorKind::WriteZero,
                format!("复制字节数不一致（预期 {expected_len}，实际 {bytes}）"),
            ))
        }
        Err(e) => {
            drop(writer);
            let _ = fs::remove_file(dest);
            Err(e)
        }
    }
}

/// 安全原子覆盖复制：先写同目录临时文件并校验字节数，再备份原目标后替换，失败自动恢复原目标且不留半份文件
pub fn copy_file_overwrite_atomic(src: &Path, dest: &Path) -> io::Result<u64> {
    let tmp = make_sibling_temp_path(dest, "tmp");
    let bytes = copy_file_no_overwrite(src, &tmp)?;

    let existed = matches!(check_file_presence(dest), FilePresence::Exists);
    let backup = if existed {
        let bak = make_sibling_temp_path(dest, "bak");
        if let Err(e) = fs::rename(dest, &bak) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Some(bak)
    } else {
        None
    };

    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        if let Some(bak) = backup {
            let _ = fs::rename(&bak, dest);
        }
        return Err(e);
    }

    if let Some(bak) = backup {
        let _ = fs::remove_file(&bak);
    }
    Ok(bytes)
}

/// 原子不覆盖移动：同卷优先硬链接+删源（零拷贝）；跨卷/不支持硬链接时回退为安全复制+字节校验+删源
pub fn move_file_no_overwrite_impl(
    src: &Path,
    dest: &Path,
    allow_hard_link: bool,
) -> io::Result<u64> {
    let src_len = fs::metadata(src)?.len();
    if allow_hard_link {
        match fs::hard_link(src, dest) {
            Ok(()) => {
                if let Err(remove_err) = fs::remove_file(src) {
                    let _ = fs::remove_file(dest);
                    return Err(remove_err);
                }
                return Ok(src_len);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
            Err(_) => {
                // 跨磁盘分区、FAT32/exFAT、SMB 或无硬链接权限：安全回退为复制+校验+删源
            }
        }
    }

    let copied = copy_file_no_overwrite(src, dest)?;
    if copied != src_len {
        let _ = fs::remove_file(dest);
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            format!("复制字节数不一致（预期 {src_len}，实际 {copied}）"),
        ));
    }
    if let Err(remove_err) = fs::remove_file(src) {
        let _ = fs::remove_file(dest);
        return Err(remove_err);
    }
    Ok(copied)
}

/// 对外默认入口（允许同卷硬链接优化）
pub fn move_file_no_overwrite(src: &Path, dest: &Path) -> io::Result<()> {
    move_file_no_overwrite_impl(src, dest, true).map(|_| ())
}

/// 已完成物理移动但尚未提交备份清理的句柄（供 DB 更新失败时完整回滚）
#[derive(Debug)]
pub struct StagedMove {
    pub dest: PathBuf,
    pub bytes: u64,
    pub backup_path: Option<PathBuf>,
}

impl StagedMove {
    /// DB 更新成功后清理被覆盖目标的临时备份文件
    pub fn commit(self) {
        if let Some(bak) = self.backup_path {
            let _ = fs::remove_file(bak);
        }
    }

    /// DB 更新失败时完整回滚：把新目标移回原路径，并恢复被覆盖的旧目标（如有）
    pub fn rollback(self, original_src: &Path) -> Result<(), String> {
        move_file_no_overwrite(&self.dest, original_src)
            .map_err(|e| format!("将文件移回原位置失败：{e}"))?;
        if let Some(bak) = self.backup_path {
            if let Err(e) = fs::rename(&bak, &self.dest) {
                return Err(format!("原文件已恢复，但恢复旧目标文件失败：{e}"));
            }
        }
        Ok(())
    }
}

/// 原子覆盖移动（返回 `StagedMove`，调用方在 DB 同步成功后再 `commit`，失败可完整 `rollback`）
pub fn move_file_overwrite_staged(src: &Path, dest: &Path) -> io::Result<StagedMove> {
    let tmp = make_sibling_temp_path(dest, "tmp");
    let bytes = copy_file_no_overwrite(src, &tmp)?;

    let existed = matches!(check_file_presence(dest), FilePresence::Exists);
    let backup = if existed {
        let bak = make_sibling_temp_path(dest, "bak");
        if let Err(e) = fs::rename(dest, &bak) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Some(bak)
    } else {
        None
    };

    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        if let Some(bak) = backup {
            let _ = fs::rename(&bak, dest);
        }
        return Err(e);
    }

    if let Err(remove_err) = fs::remove_file(src) {
        // 删源失败：撤回 dest 并恢复旧目标，保证源文件与旧目标均无损
        let _ = fs::remove_file(dest);
        if let Some(bak) = backup {
            let _ = fs::rename(&bak, dest);
        }
        return Err(remove_err);
    }

    Ok(StagedMove {
        dest: dest.to_path_buf(),
        bytes,
        backup_path: backup,
    })
}

// ───────────────────────── 标签分类与目录结构模板引擎 ─────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganizeTagInfo {
    pub id: i64,
    pub name: String,
    pub kind: String,
}

/// 整理导出所需的照片元信息快照（纯数据，无 SQLite 耦合）
#[derive(Debug, Clone)]
pub struct OrganizePhotoRecord {
    pub id: i64,
    pub file_path: String,
    pub file_name: String,
    pub file_size: i64,
    pub format: String,
    pub decode_status: String,
    pub taken_at: Option<i64>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub tags: Vec<OrganizeTagInfo>,
    pub people: Vec<String>,
}

/// 渲染上下文（来源选中的优先标签、时间分组桶、人物多选或特定地点/人物上下文）
#[derive(Debug, Clone, Default)]
pub struct OrganizeRenderContext {
    pub preferred_tag_ids: Vec<i64>,
    pub context_category: Option<String>,
    pub context_label: Option<String>,
    /// 按时间维度导出时选中的时间桶（支持 `YYYY-MM`、`年份:YYYY`/`YYYY`、`unknown`）
    pub preferred_time_buckets: Vec<String>,
    /// 按人物维度多选导出时的人物列表（按选择顺序排列：`(person_id, display_name)`）
    pub preferred_people: Vec<(i64, String)>,
    /// 照片 ID → 所属人物 ID 列表（配合 `preferred_people` 精确归类已命名/未命名人物）
    pub photo_person_ids: HashMap<i64, Vec<i64>>,
}

/// 时间轴导出的时间分组桶
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedTimeBucket {
    YearMonth(i32, u32),
    Year(i32),
    Unknown,
}

/// 解析时间桶字符串：`YYYY-MM`、`年份:YYYY`/`YYYY`、`unknown`/`未知时间`
pub fn parse_time_bucket(raw: &str) -> Option<ParsedTimeBucket> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("unknown") || trimmed == "未知时间" {
        return Some(ParsedTimeBucket::Unknown);
    }
    if is_year_month_tag(trimmed) {
        let y = trimmed[..4].parse::<i32>().ok()?;
        let m = trimmed[5..7].parse::<u32>().ok()?;
        if (1..=12).contains(&m) {
            return Some(ParsedTimeBucket::YearMonth(y, m));
        }
        return None;
    }
    let year_str = trimmed.strip_prefix("年份:").unwrap_or(trimmed);
    if year_str.len() == 4 && year_str.chars().all(|c| c.is_ascii_digit()) {
        let y = year_str.parse::<i32>().ok()?;
        return Some(ParsedTimeBucket::Year(y));
    }
    None
}

fn time_bucket_canonical_key(bucket: &ParsedTimeBucket) -> String {
    match bucket {
        ParsedTimeBucket::YearMonth(y, m) => format!("{y:04}-{m:02}"),
        ParsedTimeBucket::Year(y) => format!("年份:{y:04}"),
        ParsedTimeBucket::Unknown => "unknown".into(),
    }
}

fn photo_matches_time_bucket(taken_at: Option<i64>, bucket: &ParsedTimeBucket) -> Option<String> {
    let local_ym = taken_at
        .and_then(|ts| DateTime::from_timestamp(ts, 0))
        .map(|utc| {
            let local = utc.with_timezone(&Local);
            (local.year(), local.month())
        });
    match (bucket, local_ym) {
        (ParsedTimeBucket::Unknown, None) => Some("未知时间".into()),
        (ParsedTimeBucket::YearMonth(y, m), Some((py, pm))) if *y == py && *m == pm => {
            Some(format!("{y:04}-{m:02}"))
        }
        (ParsedTimeBucket::Year(y), Some((py, _))) if *y == py => Some(format!("{y:04}")),
        _ => None,
    }
}

fn is_year_tag(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("年份:") else {
        return false;
    };
    rest.len() == 4 && rest.chars().all(|c| c.is_ascii_digit())
}

fn is_year_month_tag(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() == 7
        && bytes[4] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..].iter().all(u8::is_ascii_digit)
}

/// 将标签映射到「智能分类」大类名称及展示用标签名（与前端 `src/utils/collections.ts` 一致）
pub fn classify_tag_for_export(name: &str, kind: &str) -> (&'static str, String) {
    let trimmed = name.trim();
    if is_year_tag(trimmed) {
        let label = trimmed.strip_prefix("年份:").unwrap_or(trimmed).to_string();
        return ("时间", label);
    }
    if is_year_month_tag(trimmed) {
        return ("时间", trimmed.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("地点:") {
        return ("地点", if rest.is_empty() { trimmed } else { rest }.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("人物:") {
        return ("人物", if rest.is_empty() { trimmed } else { rest }.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("相机:") {
        return ("相机", if rest.is_empty() { trimmed } else { rest }.to_string());
    }
    if matches!(trimmed, "横向" | "竖向") {
        return ("方向", trimmed.to_string());
    }
    if matches!(trimmed, "广角" | "长焦") {
        return ("镜头", trimmed.to_string());
    }
    if matches!(trimmed, "截图" | "视频") {
        return ("场景", trimmed.to_string());
    }
    if kind == "custom" {
        return ("我的标签", trimmed.to_string());
    }
    ("其他自动标签", trimmed.to_string())
}

fn category_priority(category: &str) -> u8 {
    match category {
        "我的标签" => 1,
        "场景" => 2,
        "地点" => 3,
        "人物" => 4,
        "相机" => 5,
        "镜头" => 6,
        "方向" => 7,
        "其他自动标签" => 8,
        "时间" => 9,
        _ => 10,
    }
}

/// 为照片选出确定性的主 `(分类, 标签)` 对
///
/// 混选规则（单张照片只落一个目录，不重复复制）：
/// 1. 优先从显式选中条件中匹配（标签、人物、时间桶）；若同一张照片同时命中多个维度，
///    按 `category_priority`（我的标签 > 场景 > 地点 > 人物 > 相机 > 镜头 > 方向 > 其他自动标签 > 时间）
///    选取优先级最高的单一分类；同属「时间」时更细粒度的 `YYYY-MM` 优先于整年 `年份:YYYY`；
///    同优先级且同粒度时按选择顺序稳定归入首个命中项。
/// 2. 其次采用明确页面上下文（如单个人物详情 / 搜索结果）。
/// 3. 再从照片全部非时间标签中按分类优先级挑选。
/// 4. 最后安全回退为 `("未分类", "未标签")`。
pub fn resolve_primary_category_and_tag(
    photo: &OrganizePhotoRecord,
    ctx: &OrganizeRenderContext,
) -> (String, String) {
    // 1. 收集来自所有显式选中维度的候选：(priority, specificity, order_idx, category, label)
    let mut explicit_candidates: Vec<(u8, u8, usize, &'static str, String)> = Vec::new();
    let mut order_cursor = 0usize;

    if !ctx.preferred_tag_ids.is_empty() {
        for &tid in &ctx.preferred_tag_ids {
            if let Some(tag) = photo.tags.iter().find(|t| t.id == tid) {
                let (cat, label) = classify_tag_for_export(&tag.name, &tag.kind);
                let specificity = if cat == "时间" && is_year_tag(tag.name.trim()) {
                    1
                } else {
                    0
                };
                explicit_candidates.push((
                    category_priority(cat),
                    specificity,
                    order_cursor,
                    cat,
                    label,
                ));
            }
            order_cursor += 1;
        }
    }

    if !ctx.preferred_people.is_empty() {
        let photo_pids = ctx.photo_person_ids.get(&photo.id);
        for (pid, display_name) in &ctx.preferred_people {
            let trimmed = display_name.trim();
            if trimmed.is_empty() {
                order_cursor += 1;
                continue;
            }
            let matched = if let Some(pids) = photo_pids {
                pids.contains(pid)
            } else {
                // 兼容纯函数单测不填 photo_person_ids 时的名字匹配
                photo.people.iter().any(|p| p.trim() == trimmed)
                    || photo
                        .tags
                        .iter()
                        .any(|t| t.name.trim().strip_prefix("人物:") == Some(trimmed))
            };
            if matched {
                explicit_candidates.push((
                    category_priority("人物"),
                    0,
                    order_cursor,
                    "人物",
                    trimmed.to_string(),
                ));
            }
            order_cursor += 1;
        }
    }

    if !ctx.preferred_time_buckets.is_empty() {
        for raw_bucket in &ctx.preferred_time_buckets {
            if let Some(parsed) = parse_time_bucket(raw_bucket) {
                if let Some(label) = photo_matches_time_bucket(photo.taken_at, &parsed) {
                    let specificity = match parsed {
                        ParsedTimeBucket::Year(_) => 1,
                        ParsedTimeBucket::YearMonth(_, _) | ParsedTimeBucket::Unknown => 0,
                    };
                    explicit_candidates.push((
                        category_priority("时间"),
                        specificity,
                        order_cursor,
                        "时间",
                        label,
                    ));
                }
            }
            order_cursor += 1;
        }
    }

    if !explicit_candidates.is_empty() {
        explicit_candidates.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.4.cmp(&b.4))
        });
        let (_, _, _, cat, label) = &explicit_candidates[0];
        return ((*cat).to_string(), label.clone());
    }

    // 2. 其次采用明确页面上下文（如人物详情 / 地点详情）
    if let (Some(cat), Some(label)) = (&ctx.context_category, &ctx.context_label) {
        let c = cat.trim();
        let l = label.trim();
        if !c.is_empty() && !l.is_empty() {
            return (c.to_string(), l.to_string());
        }
    }

    // 3. 从照片全部非时间标签中按分类优先级挑选
    let mut candidates: Vec<(u8, &'static str, String)> = photo
        .tags
        .iter()
        .map(|t| {
            let (cat, label) = classify_tag_for_export(&t.name, &t.kind);
            (category_priority(cat), cat, label)
        })
        .filter(|(_, cat, _)| *cat != "时间")
        .collect();

    if !candidates.is_empty() {
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        let (_, cat, label) = &candidates[0];
        return ((*cat).to_string(), label.clone());
    }

    // 4. 没有任何分类标签时的安全回退
    ("未分类".into(), "未标签".into())
}

fn resolve_camera_label(photo: &OrganizePhotoRecord) -> String {
    if let Some(make) = photo
        .camera_make
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return make.to_string();
    }
    if let Some(model) = photo
        .camera_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return model.to_string();
    }
    for t in &photo.tags {
        if let Some(rest) = t.name.trim().strip_prefix("相机:") {
            if !rest.trim().is_empty() {
                return rest.trim().to_string();
            }
        }
    }
    "未知相机".into()
}

fn resolve_place_label(photo: &OrganizePhotoRecord, ctx: &OrganizeRenderContext) -> String {
    // 若用户显式勾选了地点标签，优先返回命中的选中地点
    for &tid in &ctx.preferred_tag_ids {
        if let Some(t) = photo.tags.iter().find(|tag| tag.id == tid) {
            if let Some(rest) = t.name.trim().strip_prefix("地点:") {
                let trimmed = rest.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    let mut fallback: Option<String> = None;
    for t in &photo.tags {
        if let Some(rest) = t.name.trim().strip_prefix("地点:") {
            let trimmed = rest.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "有坐标" {
                fallback = Some("有坐标".into());
            } else {
                return trimmed.to_string();
            }
        }
    }
    fallback.unwrap_or_else(|| "未知地点".into())
}

fn resolve_person_label(photo: &OrganizePhotoRecord, ctx: &OrganizeRenderContext) -> String {
    // 若用户从人物页多选导出，优先返回命中的人物展示名（含未命名人物）
    if !ctx.preferred_people.is_empty() {
        let photo_pids = ctx.photo_person_ids.get(&photo.id);
        for (pid, display_name) in &ctx.preferred_people {
            let trimmed = display_name.trim();
            if trimmed.is_empty() {
                continue;
            }
            let matched = if let Some(pids) = photo_pids {
                pids.contains(pid)
            } else {
                photo.people.iter().any(|p| p.trim() == trimmed)
            };
            if matched {
                return trimmed.to_string();
            }
        }
    }
    if ctx.context_category.as_deref().map(str::trim) == Some("人物") {
        if let Some(label) = ctx
            .context_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return label.to_string();
        }
    }
    for &tid in &ctx.preferred_tag_ids {
        if let Some(t) = photo.tags.iter().find(|tag| tag.id == tid) {
            if let Some(rest) = t.name.trim().strip_prefix("人物:") {
                if !rest.trim().is_empty() {
                    return rest.trim().to_string();
                }
            }
        }
    }
    if let Some(first) = photo
        .people
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
    {
        return first.to_string();
    }
    for t in &photo.tags {
        if let Some(rest) = t.name.trim().strip_prefix("人物:") {
            if !rest.trim().is_empty() {
                return rest.trim().to_string();
            }
        }
    }
    "未识别人物".into()
}

fn resolve_year_month(taken_at: Option<i64>) -> (String, String, bool) {
    let Some(ts) = taken_at else {
        return ("未知年份".into(), "未知月份".into(), false);
    };
    let Some(utc) = DateTime::from_timestamp(ts, 0) else {
        return ("未知年份".into(), "未知月份".into(), false);
    };
    let local = utc.with_timezone(&Local);
    (
        format!("{:04}", local.year()),
        format!("{:02}", local.month()),
        true,
    )
}

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// 跨平台安全清洗单个路径目录段（防止非法字符、Windows 保留名、路径穿越与过长目录名）
pub fn sanitize_path_segment(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control()
            || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "未命名".into();
    }
    let truncated: String = trimmed.chars().take(80).collect();
    let final_seg = truncated.trim_end_matches('.').trim();
    if final_seg.is_empty() || final_seg == "." || final_seg == ".." {
        return "未命名".into();
    }
    if is_windows_reserved_name(final_seg) {
        format!("{final_seg}_")
    } else {
        final_seg.to_string()
    }
}

/// 校验目录结构模板语法，返回拆解后的非空模板段
pub fn validate_template(template: &str) -> Result<Vec<String>, String> {
    let raw = template.trim();
    if raw.is_empty() {
        return Err("目录结构模板不能为空，请至少选择一个预设或填写模板".into());
    }
    if raw.starts_with('/') || raw.starts_with('\\') || looks_like_windows_path(raw) {
        return Err("目录结构模板只能填写相对子目录，不能以根目录或盘符开头".into());
    }

    // 校验占位符括号配对与白名单
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '<' => {
                let start = i + 1;
                let mut end = None;
                let mut j = start;
                while j < chars.len() {
                    if chars[j] == '<' {
                        return Err("模板中存在嵌套或未闭合的 `<` 符号".into());
                    }
                    if chars[j] == '>' {
                        end = Some(j);
                        break;
                    }
                    j += 1;
                }
                let Some(close_idx) = end else {
                    return Err("模板中存在未闭合的 `<` 占位符".into());
                };
                let token: String = chars[start..close_idx].iter().collect();
                let token_trimmed = token.trim();
                if !SUPPORTED_PLACEHOLDERS.contains(&token_trimmed) {
                    return Err(format!(
                        "不支持的占位符 `<{token_trimmed}>`，可用占位符：{}",
                        SUPPORTED_PLACEHOLDERS
                            .iter()
                            .map(|p| format!("<{p}>"))
                            .collect::<Vec<_>>()
                            .join("、")
                    ));
                }
                i = close_idx + 1;
            }
            '>' => {
                return Err("模板中存在多余的 `>` 符号".into());
            }
            _ => {
                i += 1;
            }
        }
    }

    let normalized = raw.replace('\\', "/");
    let mut segments = Vec::new();
    for part in normalized.split('/') {
        let seg = part.trim();
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." || seg.contains("..") {
            return Err("目录结构模板不允许包含 `..` 或 `.` 路径段".into());
        }
        segments.push(seg.to_string());
    }

    if segments.is_empty() {
        return Err("目录结构模板至少需要包含一个有效目录段".into());
    }
    Ok(segments)
}

/// 将模板按单张照片元数据渲染为相对子目录路径（所有段均已跨平台安全清洗）
pub fn render_relative_dir(
    template: &str,
    photo: &OrganizePhotoRecord,
    ctx: &OrganizeRenderContext,
) -> Result<PathBuf, String> {
    let raw_segments = validate_template(template)?;
    let (category, tag_label) = resolve_primary_category_and_tag(photo, ctx);
    let (year, month, has_date) = resolve_year_month(photo.taken_at);
    let camera = resolve_camera_label(photo);
    let place = resolve_place_label(photo, ctx);
    let person = resolve_person_label(photo, ctx);

    let mut rel = PathBuf::new();
    for seg_tpl in raw_segments {
        let mut rendered = seg_tpl;
        if !has_date && rendered.contains("<年>-<月>") {
            rendered = rendered.replace("<年>-<月>", "未知时间");
        }
        rendered = rendered
            .replace("<分类>", &category)
            .replace("<标签>", &tag_label)
            .replace("<年>", &year)
            .replace("<月>", &month)
            .replace("<相机>", &camera)
            .replace("<地点>", &place)
            .replace("<人物>", &person);
        rel.push(sanitize_path_segment(&rendered));
    }
    Ok(rel)
}

/// 检测记录是否为视频文件（自动跳过不导出）
pub fn is_video_record(photo: &OrganizePhotoRecord) -> bool {
    if photo.decode_status.to_ascii_lowercase().contains("video") {
        return true;
    }
    let fmt = photo.format.trim().to_ascii_lowercase();
    if matches!(fmt.as_str(), "mp4" | "mov" | "m4v" | "avi" | "mkv" | "webm") {
        return true;
    }
    let ext = Path::new(&photo.file_name)
        .extension()
        .or_else(|| Path::new(&photo.file_path).extension())
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("mp4" | "mov" | "m4v" | "avi" | "mkv" | "webm")
    )
}

// ───────────────────────── Dry-run 预览与执行计划 ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannedSkipKind {
    Video,
    DecodeFailed,
    Missing,
    PermissionDenied,
    SamePath,
    ConflictSkip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannedAction {
    Write,
    Rename,
    Overwrite,
    Skip(PlannedSkipKind),
}

#[derive(Debug, Clone)]
pub struct PlannedExportEntry {
    pub photo_id: i64,
    pub src_path: PathBuf,
    pub file_name: String,
    pub relative_dir: PathBuf,
    pub dest_path: PathBuf,
    pub final_file_name: String,
    pub action: PlannedAction,
    pub conflict: bool,
    pub skip_reason: Option<String>,
    pub file_size: u64,
}

#[derive(Debug, Clone)]
pub struct OrganizeExportPlan {
    pub target_root: PathBuf,
    pub mode: OrganizeMode,
    pub template: String,
    pub conflict_policy: ConflictPolicy,
    pub entries: Vec<PlannedExportEntry>,
    pub preview: OrganizePreview,
}

fn path_to_slash_string(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// 只读规划整理导出方案（绝不创建目录或修改磁盘），同时生成完整预览统计
pub fn plan_organize_export(
    photos: &[OrganizePhotoRecord],
    ctx: &OrganizeRenderContext,
    target_root: &Path,
    library_folders: &[String],
    mode: OrganizeMode,
    template: &str,
    conflict_policy: ConflictPolicy,
) -> Result<OrganizeExportPlan, String> {
    if photos.is_empty() {
        return Err("没有可整理的照片，请先选择标签或照片".into());
    }
    let validated_root = validate_export_target_root(target_root, library_folders)?;
    let _ = validate_template(template)?;

    let mut entries = Vec::with_capacity(photos.len());
    let mut skip_breakdown = OrganizeSkipBreakdown::default();
    let mut will_write_count = 0usize;
    let mut will_rename_count = 0usize;
    let mut will_overwrite_count = 0usize;
    let mut conflict_count = 0usize;
    let mut total_bytes = 0u64;

    // 按目录分组的已占用文件名集合，用于精确预测同批次同名冲突
    let mut reserved_by_dir: HashMap<String, HashSet<String>> = HashMap::new();
    let mut folder_stats: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut sample_items: Vec<OrganizeItemPreview> = Vec::new();
    let mut missing_samples: Vec<PhotoOpFailure> = Vec::new();

    for photo in photos {
        let src = PathBuf::from(&photo.file_path);
        let file_name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| photo.file_name.clone());
        let rel_dir = render_relative_dir(template, photo, ctx)?;
        let rel_dir_str = path_to_slash_string(&rel_dir);
        let dest_dir = validated_root.join(&rel_dir);
        let direct_dest = dest_dir.join(&file_name);
        let fallback_size = photo.file_size.max(0) as u64;

        // 1. 视频跳过
        if is_video_record(photo) {
            skip_breakdown.video += 1;
            let reason = "视频文件不参与照片整理，已跳过".to_string();
            let entry = PlannedExportEntry {
                photo_id: photo.id,
                src_path: src,
                file_name: file_name.clone(),
                relative_dir: rel_dir,
                dest_path: direct_dest,
                final_file_name: file_name.clone(),
                action: PlannedAction::Skip(PlannedSkipKind::Video),
                conflict: false,
                skip_reason: Some(reason.clone()),
                file_size: fallback_size,
            };
            if sample_items.len() < MAX_PREVIEW_SAMPLES {
                sample_items.push(OrganizeItemPreview {
                    photo_id: photo.id,
                    file_name,
                    relative_target: format!("{rel_dir_str}/{}", entry.final_file_name),
                    action: "skip".into(),
                    conflict: false,
                    skip_reason: Some(reason),
                    file_size: fallback_size,
                });
            }
            entries.push(entry);
            continue;
        }

        // 2. 解码失败跳过
        if photo.decode_status.eq_ignore_ascii_case("failed") {
            skip_breakdown.decode_failed += 1;
            let reason = "照片解码异常或已损坏，已跳过".to_string();
            let entry = PlannedExportEntry {
                photo_id: photo.id,
                src_path: src,
                file_name: file_name.clone(),
                relative_dir: rel_dir,
                dest_path: direct_dest,
                final_file_name: file_name.clone(),
                action: PlannedAction::Skip(PlannedSkipKind::DecodeFailed),
                conflict: false,
                skip_reason: Some(reason.clone()),
                file_size: fallback_size,
            };
            if sample_items.len() < MAX_PREVIEW_SAMPLES {
                sample_items.push(OrganizeItemPreview {
                    photo_id: photo.id,
                    file_name,
                    relative_target: format!("{rel_dir_str}/{}", entry.final_file_name),
                    action: "skip".into(),
                    conflict: false,
                    skip_reason: Some(reason),
                    file_size: fallback_size,
                });
            }
            entries.push(entry);
            continue;
        }

        // 3. 原文件存在性与读取权限检查
        let disk_size = match check_source_readable(&src) {
            FilePresence::Exists => fs::metadata(&src).map(|m| m.len()).unwrap_or(fallback_size),
            FilePresence::Missing => {
                skip_breakdown.missing += 1;
                let reason = "源文件缺失，磁盘上找不到该文件（可能被移动、改名或删除）".to_string();
                if missing_samples.len() < MAX_MISSING_SAMPLES {
                    missing_samples.push(PhotoOpFailure {
                        photo_id: photo.id,
                        file_name: file_name.clone(),
                        file_path: photo.file_path.clone(),
                        reason: reason.clone(),
                    });
                }
                let entry = PlannedExportEntry {
                    photo_id: photo.id,
                    src_path: src,
                    file_name: file_name.clone(),
                    relative_dir: rel_dir,
                    dest_path: direct_dest,
                    final_file_name: file_name.clone(),
                    action: PlannedAction::Skip(PlannedSkipKind::Missing),
                    conflict: false,
                    skip_reason: Some(reason.clone()),
                    file_size: fallback_size,
                };
                if sample_items.len() < MAX_PREVIEW_SAMPLES {
                    sample_items.push(OrganizeItemPreview {
                        photo_id: photo.id,
                        file_name,
                        relative_target: format!("{rel_dir_str}/{}", entry.final_file_name),
                        action: "skip".into(),
                        conflict: false,
                        skip_reason: Some(reason),
                        file_size: fallback_size,
                    });
                }
                entries.push(entry);
                continue;
            }
            FilePresence::PermissionDenied(reason) => {
                skip_breakdown.permission_denied += 1;
                let entry = PlannedExportEntry {
                    photo_id: photo.id,
                    src_path: src,
                    file_name: file_name.clone(),
                    relative_dir: rel_dir,
                    dest_path: direct_dest,
                    final_file_name: file_name.clone(),
                    action: PlannedAction::Skip(PlannedSkipKind::PermissionDenied),
                    conflict: false,
                    skip_reason: Some(reason.clone()),
                    file_size: fallback_size,
                };
                if sample_items.len() < MAX_PREVIEW_SAMPLES {
                    sample_items.push(OrganizeItemPreview {
                        photo_id: photo.id,
                        file_name,
                        relative_target: format!("{rel_dir_str}/{}", entry.final_file_name),
                        action: "skip".into(),
                        conflict: false,
                        skip_reason: Some(reason),
                        file_size: fallback_size,
                    });
                }
                entries.push(entry);
                continue;
            }
            FilePresence::Error(reason) => {
                skip_breakdown.missing += 1;
                if missing_samples.len() < MAX_MISSING_SAMPLES {
                    missing_samples.push(PhotoOpFailure {
                        photo_id: photo.id,
                        file_name: file_name.clone(),
                        file_path: photo.file_path.clone(),
                        reason: reason.clone(),
                    });
                }
                let entry = PlannedExportEntry {
                    photo_id: photo.id,
                    src_path: src,
                    file_name: file_name.clone(),
                    relative_dir: rel_dir,
                    dest_path: direct_dest,
                    final_file_name: file_name.clone(),
                    action: PlannedAction::Skip(PlannedSkipKind::Missing),
                    conflict: false,
                    skip_reason: Some(reason.clone()),
                    file_size: fallback_size,
                };
                if sample_items.len() < MAX_PREVIEW_SAMPLES {
                    sample_items.push(OrganizeItemPreview {
                        photo_id: photo.id,
                        file_name,
                        relative_target: format!("{rel_dir_str}/{}", entry.final_file_name),
                        action: "skip".into(),
                        conflict: false,
                        skip_reason: Some(reason),
                        file_size: fallback_size,
                    });
                }
                entries.push(entry);
                continue;
            }
        };

        // 4. 目标与源为同一路径
        if is_same_path(&src, &direct_dest) {
            skip_breakdown.same_path += 1;
            let reason = "原文件已在目标位置，已跳过".to_string();
            let entry = PlannedExportEntry {
                photo_id: photo.id,
                src_path: src,
                file_name: file_name.clone(),
                relative_dir: rel_dir,
                dest_path: direct_dest,
                final_file_name: file_name.clone(),
                action: PlannedAction::Skip(PlannedSkipKind::SamePath),
                conflict: false,
                skip_reason: Some(reason.clone()),
                file_size: disk_size,
            };
            if sample_items.len() < MAX_PREVIEW_SAMPLES {
                sample_items.push(OrganizeItemPreview {
                    photo_id: photo.id,
                    file_name,
                    relative_target: format!("{rel_dir_str}/{}", entry.final_file_name),
                    action: "skip".into(),
                    conflict: false,
                    skip_reason: Some(reason),
                    file_size: disk_size,
                });
            }
            entries.push(entry);
            continue;
        }

        // 5. 同名冲突检测（磁盘已有文件或同批次规划已占用）
        let dir_key = candidate_key(&rel_dir_str);
        let reserved = reserved_by_dir.entry(dir_key).or_default();
        let name_key = candidate_key(&file_name);
        let exists_on_disk = !matches!(check_file_presence(&direct_dest), FilePresence::Missing);
        let dup_in_batch = reserved.contains(&name_key);
        let is_conflict = exists_on_disk || dup_in_batch;

        if is_conflict {
            conflict_count += 1;
        }

        let (final_dest, final_name, action, skip_reason) = if !is_conflict {
            reserved.insert(name_key);
            (direct_dest, file_name.clone(), PlannedAction::Write, None)
        } else {
            match conflict_policy {
                ConflictPolicy::Skip => {
                    skip_breakdown.conflict_skip += 1;
                    (
                        direct_dest,
                        file_name.clone(),
                        PlannedAction::Skip(PlannedSkipKind::ConflictSkip),
                        Some("目标位置已有同名文件，按策略跳过".into()),
                    )
                }
                ConflictPolicy::Overwrite => {
                    reserved.insert(name_key);
                    (
                        direct_dest,
                        file_name.clone(),
                        PlannedAction::Overwrite,
                        None,
                    )
                }
                ConflictPolicy::Rename => {
                    let (renamed_dest, renamed_name, _) =
                        pick_non_conflicting_dest(&dest_dir, &file_name, reserved)?;
                    reserved.insert(candidate_key(&renamed_name));
                    (renamed_dest, renamed_name, PlannedAction::Rename, None)
                }
            }
        };

        let action_label = match action {
            PlannedAction::Write => {
                will_write_count += 1;
                total_bytes = total_bytes.saturating_add(disk_size);
                let stat = folder_stats.entry(rel_dir_str.clone()).or_insert((0, 0));
                stat.0 += 1;
                stat.1 = stat.1.saturating_add(disk_size);
                "write"
            }
            PlannedAction::Rename => {
                will_write_count += 1;
                will_rename_count += 1;
                total_bytes = total_bytes.saturating_add(disk_size);
                let stat = folder_stats.entry(rel_dir_str.clone()).or_insert((0, 0));
                stat.0 += 1;
                stat.1 = stat.1.saturating_add(disk_size);
                "rename"
            }
            PlannedAction::Overwrite => {
                will_write_count += 1;
                will_overwrite_count += 1;
                total_bytes = total_bytes.saturating_add(disk_size);
                let stat = folder_stats.entry(rel_dir_str.clone()).or_insert((0, 0));
                stat.0 += 1;
                stat.1 = stat.1.saturating_add(disk_size);
                "overwrite"
            }
            PlannedAction::Skip(_) => "skip",
        };

        if sample_items.len() < MAX_PREVIEW_SAMPLES {
            sample_items.push(OrganizeItemPreview {
                photo_id: photo.id,
                file_name: file_name.clone(),
                relative_target: format!("{rel_dir_str}/{final_name}"),
                action: action_label.into(),
                conflict: is_conflict,
                skip_reason: skip_reason.clone(),
                file_size: disk_size,
            });
        }

        entries.push(PlannedExportEntry {
            photo_id: photo.id,
            src_path: src,
            file_name,
            relative_dir: rel_dir,
            dest_path: final_dest,
            final_file_name: final_name,
            action,
            conflict: is_conflict,
            skip_reason,
            file_size: disk_size,
        });
    }

    let skipped_count = skip_breakdown.total();
    let folder_count = folder_stats.len();
    let folders = folder_stats
        .into_iter()
        .take(MAX_PREVIEW_FOLDERS)
        .map(|(relative_dir, (photo_count, bytes))| OrganizeFolderPreview {
            relative_dir,
            photo_count,
            bytes,
        })
        .collect();

    let preview = OrganizePreview {
        target_root: validated_root.to_string_lossy().into_owned(),
        mode,
        template: template.trim().to_string(),
        conflict_policy,
        total_photos: photos.len(),
        will_write_count,
        will_rename_count,
        will_overwrite_count,
        conflict_count,
        skipped_count,
        skip_breakdown,
        missing_samples,
        total_bytes,
        folder_count,
        folders,
        sample_items,
    };

    Ok(OrganizeExportPlan {
        target_root: validated_root,
        mode,
        template: template.trim().to_string(),
        conflict_policy,
        entries,
        preview,
    })
}

// ───────────────────────── 安全执行引擎（带进度、取消与回滚） ─────────────────────────

#[derive(Debug, Clone, Copy)]
pub struct ExecuteOptions {
    /// 是否允许同卷硬链接优化（单测可设为 false 以强制验证跨盘 copy+校验+删源 路径）
    pub allow_hard_link: bool,
}

impl Default for ExecuteOptions {
    fn default() -> Self {
        Self {
            allow_hard_link: true,
        }
    }
}

/// 同步执行整理导出计划（支持取消、实时进度回调、移动模式 DB 同步与失败自动回滚）
pub fn execute_organize_plan<P, U>(
    plan: &OrganizeExportPlan,
    cancel_flag: &AtomicBool,
    opts: ExecuteOptions,
    mut on_progress: P,
    mut on_db_move_update: U,
) -> OrganizeExportReport
where
    P: FnMut(&OrganizeProgress),
    U: FnMut(i64, &str, &str) -> Result<(), String>,
{
    let started = Instant::now();
    let total = plan.entries.len();
    let mut done = 0usize;
    let mut succeeded = 0usize;
    let mut renamed = 0usize;
    let mut overwritten = 0usize;
    let mut skipped = 0usize;
    let mut skip_breakdown = OrganizeSkipBreakdown::default();
    let mut missing_samples: Vec<PhotoOpFailure> = Vec::new();
    let mut failed = 0usize;
    let mut written_bytes = 0u64;
    let mut failures: Vec<PhotoOpFailure> = Vec::new();
    let mut cancelled = false;
    let mut runtime_reserved_by_dir: HashMap<String, HashSet<String>> = HashMap::new();

    let push_failure = |failures: &mut Vec<PhotoOpFailure>,
                        photo_id: i64,
                        file_name: &str,
                        file_path: &Path,
                        reason: String| {
        if failures.len() < MAX_REPORT_FAILURES {
            failures.push(PhotoOpFailure {
                photo_id,
                file_name: file_name.to_string(),
                file_path: file_path.to_string_lossy().into_owned(),
                reason,
            });
        }
    };

    for entry in &plan.entries {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }

        let rel_dir_str = path_to_slash_string(&entry.relative_dir);
        let rel_target_display = format!("{rel_dir_str}/{}", entry.final_file_name);

        if let PlannedAction::Skip(kind) = entry.action {
            match kind {
                PlannedSkipKind::Video => skip_breakdown.video += 1,
                PlannedSkipKind::DecodeFailed => skip_breakdown.decode_failed += 1,
                PlannedSkipKind::Missing => {
                    skip_breakdown.missing += 1;
                    if missing_samples.len() < MAX_MISSING_SAMPLES {
                        missing_samples.push(PhotoOpFailure {
                            photo_id: entry.photo_id,
                            file_name: entry.file_name.clone(),
                            file_path: entry.src_path.to_string_lossy().into_owned(),
                            reason: entry
                                .skip_reason
                                .clone()
                                .unwrap_or_else(|| "源文件缺失".into()),
                        });
                    }
                }
                PlannedSkipKind::PermissionDenied => skip_breakdown.permission_denied += 1,
                PlannedSkipKind::SamePath => skip_breakdown.same_path += 1,
                PlannedSkipKind::ConflictSkip => skip_breakdown.conflict_skip += 1,
            }
            skipped += 1;
            done += 1;
            on_progress(&OrganizeProgress {
                phase: "running".into(),
                mode: plan.mode,
                total,
                done,
                succeeded,
                skipped,
                failed,
                written_bytes,
                current_file: entry.file_name.clone(),
                current_target: rel_target_display,
            });
            continue;
        }

        // 执行前再次校验原文件仍在磁盘上且可读
        match check_source_readable(&entry.src_path) {
            FilePresence::Exists => {}
            FilePresence::Missing => {
                skip_breakdown.missing += 1;
                if missing_samples.len() < MAX_MISSING_SAMPLES {
                    missing_samples.push(PhotoOpFailure {
                        photo_id: entry.photo_id,
                        file_name: entry.file_name.clone(),
                        file_path: entry.src_path.to_string_lossy().into_owned(),
                        reason: "源文件缺失，磁盘上找不到该文件".into(),
                    });
                }
                skipped += 1;
                done += 1;
                on_progress(&OrganizeProgress {
                    phase: "running".into(),
                    mode: plan.mode,
                    total,
                    done,
                    succeeded,
                    skipped,
                    failed,
                    written_bytes,
                    current_file: entry.file_name.clone(),
                    current_target: rel_target_display,
                });
                continue;
            }
            FilePresence::PermissionDenied(_) => {
                skip_breakdown.permission_denied += 1;
                skipped += 1;
                done += 1;
                on_progress(&OrganizeProgress {
                    phase: "running".into(),
                    mode: plan.mode,
                    total,
                    done,
                    succeeded,
                    skipped,
                    failed,
                    written_bytes,
                    current_file: entry.file_name.clone(),
                    current_target: rel_target_display,
                });
                continue;
            }
            FilePresence::Error(reason) => {
                failed += 1;
                push_failure(
                    &mut failures,
                    entry.photo_id,
                    &entry.file_name,
                    &entry.src_path,
                    reason,
                );
                done += 1;
                on_progress(&OrganizeProgress {
                    phase: "running".into(),
                    mode: plan.mode,
                    total,
                    done,
                    succeeded,
                    skipped,
                    failed,
                    written_bytes,
                    current_file: entry.file_name.clone(),
                    current_target: rel_target_display,
                });
                continue;
            }
        }

        let dest_dir = plan.target_root.join(&entry.relative_dir);
        if let Err(e) = fs::create_dir_all(&dest_dir) {
            failed += 1;
            push_failure(
                &mut failures,
                entry.photo_id,
                &entry.file_name,
                &entry.src_path,
                format!("创建目标子目录失败：{e}"),
            );
            done += 1;
            on_progress(&OrganizeProgress {
                phase: "running".into(),
                mode: plan.mode,
                total,
                done,
                succeeded,
                skipped,
                failed,
                written_bytes,
                current_file: entry.file_name.clone(),
                current_target: rel_target_display,
            });
            continue;
        }

        let dir_key = candidate_key(&rel_dir_str);
        let reserved = runtime_reserved_by_dir.entry(dir_key).or_default();

        match plan.mode {
            OrganizeMode::Copy => {
                match execute_single_copy(
                    &entry.src_path,
                    &dest_dir,
                    &entry.file_name,
                    plan.conflict_policy,
                    reserved,
                ) {
                    SingleExecOutcome::Done {
                        bytes,
                        was_renamed,
                        was_overwritten,
                        final_name,
                    } => {
                        succeeded += 1;
                        if was_renamed {
                            renamed += 1;
                        }
                        if was_overwritten {
                            overwritten += 1;
                        }
                        written_bytes = written_bytes.saturating_add(bytes);
                        done += 1;
                        on_progress(&OrganizeProgress {
                            phase: "running".into(),
                            mode: plan.mode,
                            total,
                            done,
                            succeeded,
                            skipped,
                            failed,
                            written_bytes,
                            current_file: entry.file_name.clone(),
                            current_target: format!("{rel_dir_str}/{final_name}"),
                        });
                    }
                    SingleExecOutcome::Skipped(kind) => {
                        match kind {
                            PlannedSkipKind::SamePath => skip_breakdown.same_path += 1,
                            _ => skip_breakdown.conflict_skip += 1,
                        }
                        skipped += 1;
                        done += 1;
                        on_progress(&OrganizeProgress {
                            phase: "running".into(),
                            mode: plan.mode,
                            total,
                            done,
                            succeeded,
                            skipped,
                            failed,
                            written_bytes,
                            current_file: entry.file_name.clone(),
                            current_target: rel_target_display,
                        });
                    }
                    SingleExecOutcome::Failed(reason) => {
                        failed += 1;
                        push_failure(
                            &mut failures,
                            entry.photo_id,
                            &entry.file_name,
                            &entry.src_path,
                            reason,
                        );
                        done += 1;
                        on_progress(&OrganizeProgress {
                            phase: "running".into(),
                            mode: plan.mode,
                            total,
                            done,
                            succeeded,
                            skipped,
                            failed,
                            written_bytes,
                            current_file: entry.file_name.clone(),
                            current_target: rel_target_display,
                        });
                    }
                }
            }
            OrganizeMode::Move => {
                match execute_single_move_staged(
                    &entry.src_path,
                    &dest_dir,
                    &entry.file_name,
                    plan.conflict_policy,
                    reserved,
                    opts.allow_hard_link,
                ) {
                    SingleMoveStagedOutcome::Staged {
                        staged,
                        final_name,
                        was_renamed,
                        was_overwritten,
                    } => {
                        let new_path_str = staged.dest.to_string_lossy().into_owned();
                        match on_db_move_update(entry.photo_id, &new_path_str, &final_name) {
                            Ok(()) => {
                                let bytes = staged.bytes;
                                staged.commit();
                                succeeded += 1;
                                if was_renamed {
                                    renamed += 1;
                                }
                                if was_overwritten {
                                    overwritten += 1;
                                }
                                written_bytes = written_bytes.saturating_add(bytes);
                                done += 1;
                                on_progress(&OrganizeProgress {
                                    phase: "running".into(),
                                    mode: plan.mode,
                                    total,
                                    done,
                                    succeeded,
                                    skipped,
                                    failed,
                                    written_bytes,
                                    current_file: entry.file_name.clone(),
                                    current_target: format!("{rel_dir_str}/{final_name}"),
                                });
                            }
                            Err(db_err) => {
                                // DB 更新失败：自动把文件移回原路径并恢复旧目标（若有）
                                let rollback_note = match staged.rollback(&entry.src_path) {
                                    Ok(()) => "（已自动恢复原文件位置）".to_string(),
                                    Err(re) => format!("（自动回滚失败：{re}）"),
                                };
                                failed += 1;
                                push_failure(
                                    &mut failures,
                                    entry.photo_id,
                                    &entry.file_name,
                                    &entry.src_path,
                                    format!("更新库索引路径失败：{db_err}{rollback_note}"),
                                );
                                done += 1;
                                on_progress(&OrganizeProgress {
                                    phase: "running".into(),
                                    mode: plan.mode,
                                    total,
                                    done,
                                    succeeded,
                                    skipped,
                                    failed,
                                    written_bytes,
                                    current_file: entry.file_name.clone(),
                                    current_target: rel_target_display,
                                });
                            }
                        }
                    }
                    SingleMoveStagedOutcome::Skipped(kind) => {
                        match kind {
                            PlannedSkipKind::SamePath => skip_breakdown.same_path += 1,
                            _ => skip_breakdown.conflict_skip += 1,
                        }
                        skipped += 1;
                        done += 1;
                        on_progress(&OrganizeProgress {
                            phase: "running".into(),
                            mode: plan.mode,
                            total,
                            done,
                            succeeded,
                            skipped,
                            failed,
                            written_bytes,
                            current_file: entry.file_name.clone(),
                            current_target: rel_target_display,
                        });
                    }
                    SingleMoveStagedOutcome::Failed(reason) => {
                        failed += 1;
                        push_failure(
                            &mut failures,
                            entry.photo_id,
                            &entry.file_name,
                            &entry.src_path,
                            reason,
                        );
                        done += 1;
                        on_progress(&OrganizeProgress {
                            phase: "running".into(),
                            mode: plan.mode,
                            total,
                            done,
                            succeeded,
                            skipped,
                            failed,
                            written_bytes,
                            current_file: entry.file_name.clone(),
                            current_target: rel_target_display,
                        });
                    }
                }
            }
        }
    }

    let status = if cancelled { "cancelled" } else { "done" }.to_string();
    on_progress(&OrganizeProgress {
        phase: status.clone(),
        mode: plan.mode,
        total,
        done,
        succeeded,
        skipped,
        failed,
        written_bytes,
        current_file: String::new(),
        current_target: String::new(),
    });

    OrganizeExportReport {
        status,
        mode: plan.mode,
        target_root: plan.target_root.to_string_lossy().into_owned(),
        total,
        succeeded,
        renamed,
        overwritten,
        skipped,
        skip_breakdown,
        missing_samples,
        failed,
        written_bytes,
        elapsed_ms: started.elapsed().as_millis(),
        failures,
        error: None,
    }
}

enum SingleExecOutcome {
    Done {
        bytes: u64,
        was_renamed: bool,
        was_overwritten: bool,
        final_name: String,
    },
    Skipped(PlannedSkipKind),
    Failed(String),
}

fn execute_single_copy(
    src: &Path,
    dest_dir: &Path,
    file_name: &str,
    policy: ConflictPolicy,
    reserved: &mut HashSet<String>,
) -> SingleExecOutcome {
    let direct_dest = dest_dir.join(file_name);
    if is_same_path(src, &direct_dest) {
        return SingleExecOutcome::Skipped(PlannedSkipKind::SamePath);
    }

    if policy == ConflictPolicy::Overwrite {
        let existed = !matches!(check_file_presence(&direct_dest), FilePresence::Missing);
        return match copy_file_overwrite_atomic(src, &direct_dest) {
            Ok(bytes) => {
                reserved.insert(candidate_key(file_name));
                SingleExecOutcome::Done {
                    bytes,
                    was_renamed: false,
                    was_overwritten: existed,
                    final_name: file_name.to_string(),
                }
            }
            Err(e) => SingleExecOutcome::Failed(format!("复制覆盖失败：{e}")),
        };
    }

    for _ in 0..32 {
        let (dest, final_name, was_renamed) = match policy {
            ConflictPolicy::Skip => {
                let key = candidate_key(file_name);
                if reserved.contains(&key)
                    || !matches!(check_file_presence(&direct_dest), FilePresence::Missing)
                {
                    return SingleExecOutcome::Skipped(PlannedSkipKind::ConflictSkip);
                }
                (direct_dest.clone(), file_name.to_string(), false)
            }
            ConflictPolicy::Rename => match pick_non_conflicting_dest(dest_dir, file_name, reserved)
            {
                Ok(v) => v,
                Err(reason) => return SingleExecOutcome::Failed(reason),
            },
            ConflictPolicy::Overwrite => unreachable!(),
        };

        match copy_file_no_overwrite(src, &dest) {
            Ok(bytes) => {
                reserved.insert(candidate_key(&final_name));
                return SingleExecOutcome::Done {
                    bytes,
                    was_renamed,
                    was_overwritten: false,
                    final_name,
                };
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if policy == ConflictPolicy::Skip {
                    return SingleExecOutcome::Skipped(PlannedSkipKind::ConflictSkip);
                }
                continue;
            }
            Err(e) => return SingleExecOutcome::Failed(format!("复制失败：{e}")),
        }
    }

    SingleExecOutcome::Failed("并发写入冲突过多，复制中止".into())
}

enum SingleMoveStagedOutcome {
    Staged {
        staged: StagedMove,
        final_name: String,
        was_renamed: bool,
        was_overwritten: bool,
    },
    Skipped(PlannedSkipKind),
    Failed(String),
}

fn execute_single_move_staged(
    src: &Path,
    dest_dir: &Path,
    file_name: &str,
    policy: ConflictPolicy,
    reserved: &mut HashSet<String>,
    allow_hard_link: bool,
) -> SingleMoveStagedOutcome {
    let direct_dest = dest_dir.join(file_name);
    if is_same_path(src, &direct_dest) {
        return SingleMoveStagedOutcome::Skipped(PlannedSkipKind::SamePath);
    }

    if policy == ConflictPolicy::Overwrite {
        let existed = !matches!(check_file_presence(&direct_dest), FilePresence::Missing);
        return match move_file_overwrite_staged(src, &direct_dest) {
            Ok(staged) => {
                reserved.insert(candidate_key(file_name));
                SingleMoveStagedOutcome::Staged {
                    staged,
                    final_name: file_name.to_string(),
                    was_renamed: false,
                    was_overwritten: existed,
                }
            }
            Err(e) => SingleMoveStagedOutcome::Failed(format!("移动覆盖失败：{e}")),
        };
    }

    for _ in 0..32 {
        let (dest, final_name, was_renamed) = match policy {
            ConflictPolicy::Skip => {
                let key = candidate_key(file_name);
                if reserved.contains(&key)
                    || !matches!(check_file_presence(&direct_dest), FilePresence::Missing)
                {
                    return SingleMoveStagedOutcome::Skipped(PlannedSkipKind::ConflictSkip);
                }
                (direct_dest.clone(), file_name.to_string(), false)
            }
            ConflictPolicy::Rename => match pick_non_conflicting_dest(dest_dir, file_name, reserved)
            {
                Ok(v) => v,
                Err(reason) => return SingleMoveStagedOutcome::Failed(reason),
            },
            ConflictPolicy::Overwrite => unreachable!(),
        };

        match move_file_no_overwrite_impl(src, &dest, allow_hard_link) {
            Ok(bytes) => {
                reserved.insert(candidate_key(&final_name));
                return SingleMoveStagedOutcome::Staged {
                    staged: StagedMove {
                        dest,
                        bytes,
                        backup_path: None,
                    },
                    final_name,
                    was_renamed,
                    was_overwritten: false,
                };
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if policy == ConflictPolicy::Skip {
                    return SingleMoveStagedOutcome::Skipped(PlannedSkipKind::ConflictSkip);
                }
                continue;
            }
            Err(e) => return SingleMoveStagedOutcome::Failed(format!("移动失败：{e}")),
        }
    }

    SingleMoveStagedOutcome::Failed("并发写入冲突过多，移动中止".into())
}

// ───────────────────────── SQLite 数据加载与同步更新 ─────────────────────────

/// 读取所有已导入的照片库根目录（合并 `library_folders` 与 `user_settings.library_path`）
pub async fn load_library_folder_paths(pool: &SqlitePool) -> anyhow::Result<Vec<String>> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();

    if let Ok(rows) = sqlx::query("SELECT path FROM library_folders ORDER BY id ASC")
        .fetch_all(pool)
        .await
    {
        for r in rows {
            let p: String = r.get("path");
            let trimmed = p.trim().to_string();
            if !trimmed.is_empty() && seen.insert(normalize_path_key(Path::new(&trimmed))) {
                dirs.push(trimmed);
            }
        }
    }

    if let Ok(Some(legacy)) =
        sqlx::query_scalar::<_, String>("SELECT value FROM user_settings WHERE key = 'library_path'")
            .fetch_optional(pool)
            .await
    {
        let trimmed = legacy.trim().to_string();
        if !trimmed.is_empty() && seen.insert(normalize_path_key(Path::new(&trimmed))) {
            dirs.push(trimmed);
        }
    }

    Ok(dirs)
}

/// 读取全部人物的稳定展示名（已命名用姓名，未命名按与「人物」页一致的排序编号「未命名 N」）
async fn load_people_display_name_map(pool: &SqlitePool) -> anyhow::Result<HashMap<i64, String>> {
    let rows = sqlx::query(
        r#"SELECT p.id, p.name, COUNT(DISTINCT f.photo_id) AS photo_count
           FROM people p
           INNER JOIN faces f ON f.person_id = p.id
           INNER JOIN photos ph ON ph.id = f.photo_id
           GROUP BY p.id
           ORDER BY (p.name IS NULL OR TRIM(p.name) = '') ASC, photo_count DESC, p.id ASC"#,
    )
    .fetch_all(pool)
    .await?;

    let mut unnamed_seq = 0usize;
    let mut map = HashMap::with_capacity(rows.len());
    for r in rows {
        let id: i64 = r.get("id");
        let name: Option<String> = r.get("name");
        let trimmed = name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let display_name = if let Some(n) = trimmed {
            n
        } else {
            unnamed_seq += 1;
            format!("未命名 {unnamed_seq}")
        };
        map.insert(id, display_name);
    }
    Ok(map)
}

/// 按来源加载照片完整整理元数据（含标签、人物与渲染上下文）
pub async fn load_organize_photos(
    pool: &SqlitePool,
    source: &OrganizeSource,
) -> anyhow::Result<(Vec<OrganizePhotoRecord>, OrganizeRenderContext)> {
    let (photo_ids, ctx): (Vec<i64>, OrganizeRenderContext) = match source {
        OrganizeSource::PhotoIds {
            ids,
            preferred_tag_ids,
            context_category,
            context_label,
        } => {
            let mut seen = HashSet::with_capacity(ids.len());
            let dedup: Vec<i64> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
            (
                dedup,
                OrganizeRenderContext {
                    preferred_tag_ids: preferred_tag_ids.clone(),
                    context_category: context_category.clone(),
                    context_label: context_label.clone(),
                    ..Default::default()
                },
            )
        }
        OrganizeSource::TagIds { tag_ids } => {
            let mut seen_tags = HashSet::with_capacity(tag_ids.len());
            let clean_tags: Vec<i64> = tag_ids
                .iter()
                .copied()
                .filter(|id| *id > 0 && seen_tags.insert(*id))
                .collect();
            if clean_tags.is_empty() {
                return Ok((Vec::new(), OrganizeRenderContext::default()));
            }
            let placeholders = vec!["?"; clean_tags.len()].join(", ");
            let sql = format!(
                r#"SELECT DISTINCT p.id
                   FROM photos p
                   INNER JOIN photo_tags pt ON pt.photo_id = p.id
                   WHERE pt.tag_id IN ({placeholders})
                   ORDER BY p.taken_at DESC NULLS LAST, p.id DESC"#
            );
            let mut q = sqlx::query_scalar::<_, i64>(&sql);
            for tid in &clean_tags {
                q = q.bind(*tid);
            }
            let ids = q.fetch_all(pool).await?;
            (
                ids,
                OrganizeRenderContext {
                    preferred_tag_ids: clean_tags,
                    ..Default::default()
                },
            )
        }
        OrganizeSource::PersonId { person_id } => {
            let name_map = load_people_display_name_map(pool).await.unwrap_or_default();
            let display_label = name_map
                .get(person_id)
                .cloned()
                .unwrap_or_else(|| format!("人物#{person_id}"));

            let ids: Vec<i64> = sqlx::query_scalar(
                r#"SELECT DISTINCT p.id
                   FROM photos p
                   INNER JOIN faces f ON f.photo_id = p.id
                   WHERE f.person_id = ?
                   ORDER BY p.taken_at DESC NULLS LAST, p.id DESC"#,
            )
            .bind(person_id)
            .fetch_all(pool)
            .await?;

            (
                ids,
                OrganizeRenderContext {
                    context_category: Some("人物".into()),
                    context_label: Some(display_label),
                    ..Default::default()
                },
            )
        }
        OrganizeSource::PersonIds { person_ids } => {
            let mut seen_people = HashSet::with_capacity(person_ids.len());
            let clean_ids: Vec<i64> = person_ids
                .iter()
                .copied()
                .filter(|id| *id > 0 && seen_people.insert(*id))
                .collect();
            if clean_ids.is_empty() {
                return Ok((Vec::new(), OrganizeRenderContext::default()));
            }
            let name_map = load_people_display_name_map(pool).await.unwrap_or_default();
            let preferred_people: Vec<(i64, String)> = clean_ids
                .iter()
                .map(|pid| {
                    let label = name_map
                        .get(pid)
                        .cloned()
                        .unwrap_or_else(|| format!("人物#{pid}"));
                    (*pid, label)
                })
                .collect();

            let placeholders = vec!["?"; clean_ids.len()].join(", ");
            let id_sql = format!(
                r#"SELECT DISTINCT p.id
                   FROM photos p
                   INNER JOIN faces f ON f.photo_id = p.id
                   WHERE f.person_id IN ({placeholders})
                   ORDER BY p.taken_at DESC NULLS LAST, p.id DESC"#
            );
            let mut iq = sqlx::query_scalar::<_, i64>(&id_sql);
            for pid in &clean_ids {
                iq = iq.bind(*pid);
            }
            let ids = iq.fetch_all(pool).await?;

            let map_sql = format!(
                r#"SELECT DISTINCT photo_id, person_id
                   FROM faces
                   WHERE person_id IN ({placeholders})"#
            );
            let mut mq = sqlx::query(&map_sql);
            for pid in &clean_ids {
                mq = mq.bind(*pid);
            }
            let map_rows = mq.fetch_all(pool).await?;
            let mut photo_person_ids: HashMap<i64, Vec<i64>> = HashMap::new();
            for r in map_rows {
                let photo_id: i64 = r.get("photo_id");
                let person_id: i64 = r.get("person_id");
                photo_person_ids
                    .entry(photo_id)
                    .or_default()
                    .push(person_id);
            }

            (
                ids,
                OrganizeRenderContext {
                    preferred_people,
                    photo_person_ids,
                    ..Default::default()
                },
            )
        }
        OrganizeSource::TimeBuckets { buckets } => {
            let mut seen_buckets = HashSet::with_capacity(buckets.len());
            let mut parsed_buckets: Vec<ParsedTimeBucket> = Vec::new();
            let mut canonical_buckets: Vec<String> = Vec::new();
            for raw in buckets {
                if let Some(parsed) = parse_time_bucket(raw) {
                    let key = time_bucket_canonical_key(&parsed);
                    if seen_buckets.insert(key.clone()) {
                        parsed_buckets.push(parsed);
                        canonical_buckets.push(key);
                    }
                }
            }
            if parsed_buckets.is_empty() {
                return Ok((Vec::new(), OrganizeRenderContext::default()));
            }

            let rows = sqlx::query(
                "SELECT id, taken_at FROM photos ORDER BY taken_at DESC NULLS LAST, id DESC",
            )
            .fetch_all(pool)
            .await?;
            let mut ids = Vec::new();
            for r in rows {
                let pid: i64 = r.get("id");
                let taken_at: Option<i64> = r.get("taken_at");
                if parsed_buckets
                    .iter()
                    .any(|b| photo_matches_time_bucket(taken_at, b).is_some())
                {
                    ids.push(pid);
                }
            }

            (
                ids,
                OrganizeRenderContext {
                    preferred_time_buckets: canonical_buckets,
                    ..Default::default()
                },
            )
        }
    };

    if photo_ids.is_empty() {
        return Ok((Vec::new(), ctx));
    }

    // 分块查询照片基础信息、标签与人物，避免超过 SQLite 999 变量上限
    const CHUNK: usize = 400;
    let mut photo_map: HashMap<i64, OrganizePhotoRecord> = HashMap::with_capacity(photo_ids.len());

    for chunk in photo_ids.chunks(CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(", ");

        let photo_sql = format!(
            r#"SELECT id, file_path, file_name, file_size, format, decode_status,
                      taken_at, camera_make, camera_model
               FROM photos WHERE id IN ({placeholders})"#
        );
        let mut pq = sqlx::query(&photo_sql);
        for id in chunk {
            pq = pq.bind(*id);
        }
        let rows = pq.fetch_all(pool).await?;
        for r in rows {
            let id: i64 = r.get("id");
            photo_map.insert(
                id,
                OrganizePhotoRecord {
                    id,
                    file_path: r.get("file_path"),
                    file_name: r.get("file_name"),
                    file_size: r.get("file_size"),
                    format: r.get("format"),
                    decode_status: r.get("decode_status"),
                    taken_at: r.get("taken_at"),
                    camera_make: r.get("camera_make"),
                    camera_model: r.get("camera_model"),
                    tags: Vec::new(),
                    people: Vec::new(),
                },
            );
        }

        let tag_sql = format!(
            r#"SELECT pt.photo_id, t.id AS tag_id, t.name, t.kind
               FROM photo_tags pt
               INNER JOIN tags t ON t.id = pt.tag_id
               WHERE pt.photo_id IN ({placeholders})
               ORDER BY t.id ASC"#
        );
        let mut tq = sqlx::query(&tag_sql);
        for id in chunk {
            tq = tq.bind(*id);
        }
        let tag_rows = tq.fetch_all(pool).await?;
        for r in tag_rows {
            let pid: i64 = r.get("photo_id");
            if let Some(rec) = photo_map.get_mut(&pid) {
                rec.tags.push(OrganizeTagInfo {
                    id: r.get("tag_id"),
                    name: r.get("name"),
                    kind: r.get("kind"),
                });
            }
        }

        // 若库中含 faces / people 表，则加载已命名人物（兼容老库无表场景）
        let people_sql = format!(
            r#"SELECT DISTINCT f.photo_id, pe.name
               FROM faces f
               INNER JOIN people pe ON pe.id = f.person_id
               WHERE f.photo_id IN ({placeholders})
                 AND pe.name IS NOT NULL AND TRIM(pe.name) != ''
               ORDER BY pe.id ASC"#
        );
        let mut peq = sqlx::query(&people_sql);
        for id in chunk {
            peq = peq.bind(*id);
        }
        if let Ok(pe_rows) = peq.fetch_all(pool).await {
            for r in pe_rows {
                let pid: i64 = r.get("photo_id");
                let name: String = r.get("name");
                if let Some(rec) = photo_map.get_mut(&pid) {
                    if !rec.people.contains(&name) {
                        rec.people.push(name);
                    }
                }
            }
        }
    }

    let mut ordered = Vec::with_capacity(photo_ids.len());
    for id in photo_ids {
        if let Some(rec) = photo_map.remove(&id) {
            ordered.push(rec);
        }
    }

    Ok((ordered, ctx))
}

/// 移动照片后同步更新 SQLite 中 `photos.file_path` 与 `file_name`
pub async fn update_photo_location_in_db(
    pool: &SqlitePool,
    photo_id: i64,
    new_path: &str,
    new_file_name: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE photos SET file_path = ?, file_name = ?, updated_at = ? WHERE id = ?",
    )
    .bind(new_path)
    .bind(new_file_name)
    .bind(chrono::Utc::now().timestamp())
    .bind(photo_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 完整预览入口（从数据库读取照片与库目录，只读规划）
pub async fn build_organize_plan_from_db(
    pool: &SqlitePool,
    req: &OrganizeRequest,
) -> Result<OrganizeExportPlan, String> {
    let library_folders = load_library_folder_paths(pool)
        .await
        .map_err(|e| format!("读取照片库目录失败：{e}"))?;
    let (photos, ctx) = load_organize_photos(pool, &req.source)
        .await
        .map_err(|e| format!("查询待整理照片失败：{e}"))?;
    if photos.is_empty() {
        return Err("所选分类或批次下没有可整理的照片".into());
    }
    plan_organize_export(
        &photos,
        &ctx,
        Path::new(&req.target_root),
        &library_folders,
        req.mode,
        &req.template,
        req.conflict_policy,
    )
}

// ───────────────────────── 后台整理导出任务协调器 ─────────────────────────

pub struct OrganizeExportCoordinator {
    running: AtomicBool,
    cancel: Arc<AtomicBool>,
    progress: Mutex<OrganizeProgress>,
}

impl OrganizeExportCoordinator {
    pub fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Mutex::new(OrganizeProgress::default()),
        }
    }

    pub fn try_start(&self, mode: OrganizeMode, total: usize) -> Option<Arc<AtomicBool>> {
        if self.running.swap(true, Ordering::SeqCst) {
            return None;
        }
        self.cancel.store(false, Ordering::SeqCst);
        if let Ok(mut guard) = self.progress.lock() {
            *guard = OrganizeProgress {
                phase: "preparing".into(),
                mode,
                total,
                done: 0,
                succeeded: 0,
                skipped: 0,
                failed: 0,
                written_bytes: 0,
                current_file: String::new(),
                current_target: String::new(),
            };
        }
        Some(self.cancel.clone())
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn update_progress(&self, p: OrganizeProgress) {
        if let Ok(mut guard) = self.progress.lock() {
            *guard = p;
        }
    }

    pub fn finish(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn snapshot_progress(&self) -> OrganizeProgress {
        self.progress
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl Default for OrganizeExportCoordinator {
    fn default() -> Self {
        Self::new()
    }
}
