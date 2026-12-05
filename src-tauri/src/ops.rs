//! 照片文件操作模块（安全写操作：移到回收站、无静默覆盖复制/移动、系统剪贴板、缓存清理）

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::db::PhotoFileRecord;
use crate::models::{
    BatchTransferResult, ClipboardCopyResult, ConflictPolicy, PhotoOpFailure, TransferConflict,
    TransferPreflight, TransferredPhoto,
};

/// 校验目标文件夹存在且为目录，返回规范路径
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

/// 比较两个路径是否指向同一位置（Windows 下大小写与分隔符不敏感）
pub fn is_same_path(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        if ca == cb {
            return true;
        }
    }
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\");
        let s = s.trim_end_matches('\\').to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    norm(a) == norm(b)
}

/// 区分“文件确实不存在（NotFound）”与“权限/磁盘离线等其他 I/O 异常”
#[derive(Debug)]
pub enum FilePresence {
    Exists,
    Missing,
    Error(String),
}

pub fn check_file_presence(path: &Path) -> FilePresence {
    match fs::symlink_metadata(path) {
        Ok(_) => FilePresence::Exists,
        Err(e) if e.kind() == io::ErrorKind::NotFound => FilePresence::Missing,
        Err(e) => FilePresence::Error(format!("无法访问文件：{e}")),
    }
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

fn candidate_key(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// 在目标目录中按策略解析最终写入路径，保证不与现有文件或同批次已占用路径冲突
fn pick_non_conflicting_dest(
    target_dir: &Path,
    file_name: &str,
    reserved: &HashSet<String>,
) -> Result<(PathBuf, String, bool), String> {
    let base_key = candidate_key(file_name);
    let base_dest = target_dir.join(file_name);
    if !reserved.contains(&base_key) && matches!(check_file_presence(&base_dest), FilePresence::Missing)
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
            FilePresence::Error(e) => return Err(e),
        }
    }
    Err(format!("无法为「{file_name}」生成不冲突的新文件名"))
}

/// 传输前只读预检：统计有效文件、丢失文件、同目录文件和同名冲突文件
pub fn inspect_transfer_conflicts(
    records: &[PhotoFileRecord],
    target_dir: &Path,
) -> Result<TransferPreflight, String> {
    let target = validate_target_dir(target_dir)?;
    let mut preflight = TransferPreflight {
        total: records.len(),
        valid_count: 0,
        conflicts: Vec::new(),
        missing: Vec::new(),
        same_dir: Vec::new(),
    };
    let mut seen_names: HashSet<String> = HashSet::new();

    for rec in records {
        let src = Path::new(&rec.file_path);
        match check_file_presence(src) {
            FilePresence::Missing => {
                preflight.missing.push(PhotoOpFailure {
                    photo_id: rec.id,
                    file_name: rec.file_name.clone(),
                    file_path: rec.file_path.clone(),
                    reason: "原文件已丢失，磁盘上找不到该文件".into(),
                });
                continue;
            }
            FilePresence::Error(reason) => {
                preflight.missing.push(PhotoOpFailure {
                    photo_id: rec.id,
                    file_name: rec.file_name.clone(),
                    file_path: rec.file_path.clone(),
                    reason,
                });
                continue;
            }
            FilePresence::Exists => {}
        }

        let file_name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| rec.file_name.clone());
        let dest = target.join(&file_name);

        if is_same_path(src, &dest) {
            preflight.same_dir.push(PhotoOpFailure {
                photo_id: rec.id,
                file_name,
                file_path: rec.file_path.clone(),
                reason: "文件已在目标文件夹中".into(),
            });
            continue;
        }

        preflight.valid_count += 1;
        let name_key = candidate_key(&file_name);
        let exists_on_disk = !matches!(check_file_presence(&dest), FilePresence::Missing);
        let dup_in_batch = !seen_names.insert(name_key);
        if exists_on_disk || dup_in_batch {
            preflight.conflicts.push(TransferConflict {
                photo_id: rec.id,
                file_name,
                target_path: dest.to_string_lossy().into_owned(),
            });
        }
    }

    Ok(preflight)
}

/// 原子不覆盖复制：使用 `create_new(true)`，绝不静默覆盖目标文件
fn copy_file_no_overwrite(src: &Path, dest: &Path) -> io::Result<u64> {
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
        Ok(bytes) => Ok(bytes),
        Err(e) => {
            drop(writer);
            let _ = fs::remove_file(dest);
            Err(e)
        }
    }
}

/// 原子不覆盖移动：优先硬链接+删除源文件（同卷零拷贝且绝不覆盖）；跨卷回退为原子复制+校验+删源
pub fn move_file_no_overwrite(src: &Path, dest: &Path) -> io::Result<()> {
    match fs::hard_link(src, dest) {
        Ok(()) => {
            if let Err(remove_err) = fs::remove_file(src) {
                let _ = fs::remove_file(dest);
                return Err(remove_err);
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => {
            // 跨磁盘分区、FAT32/exFAT、SMB 或无硬链接权限：回退到原子不覆盖复制 + 校验 + 删除源
            let src_len = fs::metadata(src)?.len();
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
            Ok(())
        }
    }
}

/// 批量复制照片到目标文件夹（带严格冲突处理，绝不静默覆盖）
pub fn copy_photos_to_dir(
    records: &[PhotoFileRecord],
    target_dir: &Path,
    policy: ConflictPolicy,
) -> Result<BatchTransferResult, String> {
    let target = validate_target_dir(target_dir)?;
    let mut result = BatchTransferResult {
        succeeded: Vec::new(),
        skipped: Vec::new(),
        missing: Vec::new(),
        failed: Vec::new(),
    };
    let mut reserved: HashSet<String> = HashSet::new();

    for rec in records {
        let src = Path::new(&rec.file_path);
        match check_file_presence(src) {
            FilePresence::Missing => {
                result.missing.push(PhotoOpFailure {
                    photo_id: rec.id,
                    file_name: rec.file_name.clone(),
                    file_path: rec.file_path.clone(),
                    reason: "原文件已丢失，无法复制".into(),
                });
                continue;
            }
            FilePresence::Error(reason) => {
                result.failed.push(PhotoOpFailure {
                    photo_id: rec.id,
                    file_name: rec.file_name.clone(),
                    file_path: rec.file_path.clone(),
                    reason,
                });
                continue;
            }
            FilePresence::Exists => {}
        }

        let file_name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| rec.file_name.clone());
        let direct_dest = target.join(&file_name);

        if is_same_path(src, &direct_dest) {
            result.skipped.push(PhotoOpFailure {
                photo_id: rec.id,
                file_name,
                file_path: rec.file_path.clone(),
                reason: "原文件已在目标文件夹中，已跳过".into(),
            });
            continue;
        }

        let mut attempts = 0usize;
        loop {
            attempts += 1;
            if attempts > 32 {
                result.failed.push(PhotoOpFailure {
                    photo_id: rec.id,
                    file_name,
                    file_path: rec.file_path.clone(),
                    reason: "并发写入冲突过多，复制中止".into(),
                });
                break;
            }

            let (dest, final_name, renamed) = match policy {
                ConflictPolicy::Skip => {
                    let key = candidate_key(&file_name);
                    if reserved.contains(&key)
                        || !matches!(check_file_presence(&direct_dest), FilePresence::Missing)
                    {
                        result.skipped.push(PhotoOpFailure {
                            photo_id: rec.id,
                            file_name,
                            file_path: rec.file_path.clone(),
                            reason: "目标文件夹已存在同名文件，已跳过".into(),
                        });
                        break;
                    }
                    (direct_dest.clone(), file_name.clone(), false)
                }
                ConflictPolicy::Rename => {
                    match pick_non_conflicting_dest(&target, &file_name, &reserved) {
                        Ok(v) => v,
                        Err(reason) => {
                            result.failed.push(PhotoOpFailure {
                                photo_id: rec.id,
                                file_name,
                                file_path: rec.file_path.clone(),
                                reason,
                            });
                            break;
                        }
                    }
                }
            };

            match copy_file_no_overwrite(src, &dest) {
                Ok(_) => {
                    reserved.insert(candidate_key(&final_name));
                    result.succeeded.push(TransferredPhoto {
                        photo_id: rec.id,
                        new_path: dest.to_string_lossy().into_owned(),
                        new_file_name: final_name,
                        renamed,
                    });
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    if policy == ConflictPolicy::Skip {
                        result.skipped.push(PhotoOpFailure {
                            photo_id: rec.id,
                            file_name,
                            file_path: rec.file_path.clone(),
                            reason: "目标文件夹已存在同名文件，已跳过".into(),
                        });
                        break;
                    }
                    // Rename 策略下遇并发碰撞则重试寻找下一个可用名
                    continue;
                }
                Err(e) => {
                    result.failed.push(PhotoOpFailure {
                        photo_id: rec.id,
                        file_name,
                        file_path: rec.file_path.clone(),
                        reason: format!("复制失败：{e}"),
                    });
                    break;
                }
            }
        }
    }

    Ok(result)
}

/// 单张照片物理移动结果（由命令层配合 DB 事务/更新与回滚使用）
#[derive(Debug)]
pub enum SingleMoveOutcome {
    Moved {
        new_path: PathBuf,
        new_file_name: String,
        renamed: bool,
    },
    Missing(PhotoOpFailure),
    Skipped(PhotoOpFailure),
    Failed(PhotoOpFailure),
}

/// 物理移动单张照片到目标目录（严格遵循冲突策略，绝不静默覆盖）
pub fn move_single_photo(
    rec: &PhotoFileRecord,
    target_dir: &Path,
    policy: ConflictPolicy,
    reserved: &mut HashSet<String>,
) -> SingleMoveOutcome {
    let src = Path::new(&rec.file_path);
    match check_file_presence(src) {
        FilePresence::Missing => {
            return SingleMoveOutcome::Missing(PhotoOpFailure {
                photo_id: rec.id,
                file_name: rec.file_name.clone(),
                file_path: rec.file_path.clone(),
                reason: "原文件已丢失，无法移动".into(),
            });
        }
        FilePresence::Error(reason) => {
            return SingleMoveOutcome::Failed(PhotoOpFailure {
                photo_id: rec.id,
                file_name: rec.file_name.clone(),
                file_path: rec.file_path.clone(),
                reason,
            });
        }
        FilePresence::Exists => {}
    }

    let file_name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| rec.file_name.clone());
    let direct_dest = target_dir.join(&file_name);

    if is_same_path(src, &direct_dest) {
        return SingleMoveOutcome::Skipped(PhotoOpFailure {
            photo_id: rec.id,
            file_name,
            file_path: rec.file_path.clone(),
            reason: "原文件已在目标文件夹中，已跳过".into(),
        });
    }

    for _ in 0..32 {
        let (dest, final_name, renamed) = match policy {
            ConflictPolicy::Skip => {
                let key = candidate_key(&file_name);
                if reserved.contains(&key)
                    || !matches!(check_file_presence(&direct_dest), FilePresence::Missing)
                {
                    return SingleMoveOutcome::Skipped(PhotoOpFailure {
                        photo_id: rec.id,
                        file_name,
                        file_path: rec.file_path.clone(),
                        reason: "目标文件夹已存在同名文件，已跳过".into(),
                    });
                }
                (direct_dest.clone(), file_name.clone(), false)
            }
            ConflictPolicy::Rename => match pick_non_conflicting_dest(target_dir, &file_name, reserved) {
                Ok(v) => v,
                Err(reason) => {
                    return SingleMoveOutcome::Failed(PhotoOpFailure {
                        photo_id: rec.id,
                        file_name,
                        file_path: rec.file_path.clone(),
                        reason,
                    });
                }
            },
        };

        match move_file_no_overwrite(src, &dest) {
            Ok(()) => {
                reserved.insert(candidate_key(&final_name));
                return SingleMoveOutcome::Moved {
                    new_path: dest,
                    new_file_name: final_name,
                    renamed,
                };
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if policy == ConflictPolicy::Skip {
                    return SingleMoveOutcome::Skipped(PhotoOpFailure {
                        photo_id: rec.id,
                        file_name,
                        file_path: rec.file_path.clone(),
                        reason: "目标文件夹已存在同名文件，已跳过".into(),
                    });
                }
                continue;
            }
            Err(e) => {
                return SingleMoveOutcome::Failed(PhotoOpFailure {
                    photo_id: rec.id,
                    file_name,
                    file_path: rec.file_path.clone(),
                    reason: format!("移动失败：{e}"),
                });
            }
        }
    }

    SingleMoveOutcome::Failed(PhotoOpFailure {
        photo_id: rec.id,
        file_name,
        file_path: rec.file_path.clone(),
        reason: "并发写入冲突过多，移动中止".into(),
    })
}

/// 批量送入回收站的逐项分类结果（供命令层在确认后清理 DB 与缩略图）
#[derive(Debug)]
pub struct TrashExecutionPlan {
    pub trashed_ids: Vec<i64>,
    pub missing_cleaned_ids: Vec<i64>,
    pub cache_paths_to_clean: Vec<String>,
    pub failed: Vec<PhotoOpFailure>,
}

/// 执行回收站阶段（依赖注入 `trash_fn`，生产环境使用 `trash::delete`）
pub fn execute_trash_stage<F>(records: &[PhotoFileRecord], trash_fn: F) -> TrashExecutionPlan
where
    F: Fn(&Path) -> Result<(), String>,
{
    let mut plan = TrashExecutionPlan {
        trashed_ids: Vec::new(),
        missing_cleaned_ids: Vec::new(),
        cache_paths_to_clean: Vec::new(),
        failed: Vec::new(),
    };

    for rec in records {
        let src = Path::new(&rec.file_path);
        match check_file_presence(src) {
            FilePresence::Exists => match trash_fn(src) {
                Ok(()) => {
                    plan.trashed_ids.push(rec.id);
                    if let Some(t) = &rec.thumb_path {
                        plan.cache_paths_to_clean.push(t.clone());
                    }
                    if let Some(p) = &rec.preview_path {
                        plan.cache_paths_to_clean.push(p.clone());
                    }
                }
                Err(reason) => {
                    // 安全边界：移入回收站失败时，绝不删除 DB 行和缩略图
                    plan.failed.push(PhotoOpFailure {
                        photo_id: rec.id,
                        file_name: rec.file_name.clone(),
                        file_path: rec.file_path.clone(),
                        reason: format!("移入系统回收站失败：{reason}"),
                    });
                }
            },
            FilePresence::Missing => {
                // 原文件已不存在：无法再放入回收站，但允许清理失效 DB 行与残余缩略图
                plan.missing_cleaned_ids.push(rec.id);
                if let Some(t) = &rec.thumb_path {
                    plan.cache_paths_to_clean.push(t.clone());
                }
                if let Some(p) = &rec.preview_path {
                    plan.cache_paths_to_clean.push(p.clone());
                }
            }
            FilePresence::Error(reason) => {
                plan.failed.push(PhotoOpFailure {
                    photo_id: rec.id,
                    file_name: rec.file_name.clone(),
                    file_path: rec.file_path.clone(),
                    reason,
                });
            }
        }
    }

    plan
}

/// 安全清理位于 `thumbs_dir` 内的缩略图/预览图缓存文件；返回非 fatal 警告列表
pub fn cleanup_cached_thumb_files(thumbs_dir: &Path, cache_paths: &[String]) -> Vec<String> {
    let mut warnings = Vec::new();
    let canon_root = fs::canonicalize(thumbs_dir).ok();
    let mut seen: HashSet<String> = HashSet::new();

    for raw in cache_paths {
        if raw.trim().is_empty() || !seen.insert(raw.clone()) {
            continue;
        }
        let path = Path::new(raw);
        if matches!(check_file_presence(path), FilePresence::Missing) {
            continue;
        }

        // 安全校验：只允许清理 thumbs_dir 内部的缓存文件，杜绝误删用户原文件
        let is_inside = match (&canon_root, fs::canonicalize(path).ok()) {
            (Some(root), Some(target)) => target.starts_with(root),
            _ => path.starts_with(thumbs_dir),
        };
        if !is_inside {
            warnings.push(format!("跳过非缩略图缓存目录内的路径：{raw}"));
            continue;
        }

        if let Err(e) = fs::remove_file(path) {
            if e.kind() != io::ErrorKind::NotFound {
                warnings.push(format!("清理缓存文件失败 {raw}：{e}"));
            }
        }
    }
    warnings
}

/// 调用系统回收站移除单个路径（生产实现）
pub fn move_path_to_system_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

/// 将存在的照片文件复制到系统文件剪贴板（Windows 使用 CF_HDROP，可直接在资源管理器 Ctrl+V 粘贴）
pub fn copy_files_to_system_clipboard(
    records: &[PhotoFileRecord],
) -> Result<ClipboardCopyResult, String> {
    let mut existing_paths: Vec<PathBuf> = Vec::new();
    let mut missing: Vec<PhotoOpFailure> = Vec::new();

    for rec in records {
        let p = PathBuf::from(&rec.file_path);
        match check_file_presence(&p) {
            FilePresence::Exists => existing_paths.push(p),
            FilePresence::Missing => missing.push(PhotoOpFailure {
                photo_id: rec.id,
                file_name: rec.file_name.clone(),
                file_path: rec.file_path.clone(),
                reason: "原文件已丢失".into(),
            }),
            FilePresence::Error(reason) => missing.push(PhotoOpFailure {
                photo_id: rec.id,
                file_name: rec.file_name.clone(),
                file_path: rec.file_path.clone(),
                reason,
            }),
        }
    }

    if existing_paths.is_empty() {
        return Err("所选照片的原文件均已丢失或无法访问，无法复制文件".into());
    }

    write_file_list_to_clipboard(&existing_paths)?;
    Ok(ClipboardCopyResult {
        copied_count: existing_paths.len(),
        missing,
    })
}

#[cfg(windows)]
fn write_file_list_to_clipboard(paths: &[PathBuf]) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::copy_nonoverlapping;
    use std::thread;
    use std::time::Duration;

    use windows::core::BOOL;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, POINT};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::Win32::UI::Shell::DROPFILES;

    let mut wide_chars: Vec<u16> = Vec::new();
    for path in paths {
        let os: &OsStr = path.as_os_str();
        wide_chars.extend(os.encode_wide());
        wide_chars.push(0);
    }
    wide_chars.push(0); // 双空终止

    let header_size = size_of::<DROPFILES>();
    let total_bytes = header_size + wide_chars.len() * size_of::<u16>();

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes)
            .map_err(|e| format!("分配剪贴板内存失败：{e}"))?;

        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return Err("锁定剪贴板内存失败".into());
        }

        let drop_files = DROPFILES {
            pFiles: header_size as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        copy_nonoverlapping(
            (&drop_files as *const DROPFILES) as *const u8,
            ptr,
            header_size,
        );
        copy_nonoverlapping(
            wide_chars.as_ptr() as *const u8,
            ptr.add(header_size),
            wide_chars.len() * size_of::<u16>(),
        );
        let _ = GlobalUnlock(hmem);

        let mut opened = false;
        let mut last_err = String::new();
        for _ in 0..3 {
            match OpenClipboard(None) {
                Ok(()) => {
                    opened = true;
                    break;
                }
                Err(e) => {
                    last_err = e.to_string();
                    thread::sleep(Duration::from_millis(30));
                }
            }
        }
        if !opened {
            let _ = GlobalFree(Some(hmem));
            return Err(format!("无法打开系统剪贴板（可能正被其他程序占用）：{last_err}"));
        }

        if let Err(e) = EmptyClipboard() {
            let _ = CloseClipboard();
            let _ = GlobalFree(Some(hmem));
            return Err(format!("清空系统剪贴板失败：{e}"));
        }

        match SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hmem.0))) {
            Ok(_) => {
                // SetClipboardData 成功后内存所有权移交系统，不能再 GlobalFree
                let _ = CloseClipboard();
                Ok(())
            }
            Err(e) => {
                let _ = CloseClipboard();
                let _ = GlobalFree(Some(hmem));
                Err(format!("写入文件到系统剪贴板失败：{e}"))
            }
        }
    }
}

#[cfg(not(windows))]
fn write_file_list_to_clipboard(_paths: &[PathBuf]) -> Result<(), String> {
    Err("当前非 Windows 平台暂不支持复制文件对象到剪贴板，请使用「复制文件路径」或「复制到文件夹…」".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "time-reel-ops-{tag}-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_record(
        id: i64,
        file_path: &Path,
        thumb_path: Option<&Path>,
        preview_path: Option<&Path>,
    ) -> PhotoFileRecord {
        PhotoFileRecord {
            id,
            file_path: file_path.to_string_lossy().into_owned(),
            file_name: file_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            thumb_path: thumb_path.map(|p| p.to_string_lossy().into_owned()),
            preview_path: preview_path.map(|p| p.to_string_lossy().into_owned()),
        }
    }

    #[test]
    fn copy_handles_conflicts_without_overwriting_and_handles_missing() {
        let base = temp_dir("copy");
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src_a = src_dir.join("a.jpg");
        let src_missing = src_dir.join("gone.jpg");
        fs::write(&src_a, b"NEW_CONTENT").unwrap();
        // 目标目录已有同名文件
        let dst_existing = dst_dir.join("a.jpg");
        fs::write(&dst_existing, b"ORIGINAL_DO_NOT_OVERWRITE").unwrap();

        let records = vec![
            make_record(1, &src_a, None, None),
            make_record(2, &src_missing, None, None),
        ];

        // 1. 预检能发现冲突和缺失
        let preflight = inspect_transfer_conflicts(&records, &dst_dir).unwrap();
        assert_eq!(preflight.total, 2);
        assert_eq!(preflight.valid_count, 1);
        assert_eq!(preflight.conflicts.len(), 1);
        assert_eq!(preflight.missing.len(), 1);

        // 2. Skip 策略跳过同名文件，绝不覆盖目标原文件
        let skip_res = copy_photos_to_dir(&records, &dst_dir, ConflictPolicy::Skip).unwrap();
        assert_eq!(skip_res.succeeded.len(), 0);
        assert_eq!(skip_res.skipped.len(), 1);
        assert_eq!(skip_res.missing.len(), 1);
        assert_eq!(fs::read(&dst_existing).unwrap(), b"ORIGINAL_DO_NOT_OVERWRITE");

        // 3. Rename 策略自动改名为 a (1).jpg，保留两者
        let rename_res = copy_photos_to_dir(&records, &dst_dir, ConflictPolicy::Rename).unwrap();
        assert_eq!(rename_res.succeeded.len(), 1);
        assert_eq!(rename_res.succeeded[0].new_file_name, "a (1).jpg");
        assert!(rename_res.succeeded[0].renamed);
        assert_eq!(fs::read(&dst_existing).unwrap(), b"ORIGINAL_DO_NOT_OVERWRITE");
        assert_eq!(fs::read(dst_dir.join("a (1).jpg")).unwrap(), b"NEW_CONTENT");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn move_preserves_existing_file_on_conflict_and_renames_when_requested() {
        let base = temp_dir("move");
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src_a = src_dir.join("trip.jpg");
        fs::write(&src_a, b"MOVED_DATA").unwrap();
        let dst_existing = dst_dir.join("trip.jpg");
        fs::write(&dst_existing, b"EXISTING_DATA").unwrap();

        let rec = make_record(10, &src_a, None, None);
        let mut reserved = HashSet::new();

        // Skip 策略：不覆盖、原文件还在
        match move_single_photo(&rec, &dst_dir, ConflictPolicy::Skip, &mut reserved) {
            SingleMoveOutcome::Skipped(_) => {}
            other => panic!("expected Skipped, got {other:?}"),
        }
        assert!(src_a.exists());
        assert_eq!(fs::read(&dst_existing).unwrap(), b"EXISTING_DATA");

        // Rename 策略：移动到 trip (1).jpg，原文件消失，目标原文件未被覆盖
        match move_single_photo(&rec, &dst_dir, ConflictPolicy::Rename, &mut reserved) {
            SingleMoveOutcome::Moved {
                new_path,
                new_file_name,
                renamed,
            } => {
                assert!(renamed);
                assert_eq!(new_file_name, "trip (1).jpg");
                assert_eq!(fs::read(&new_path).unwrap(), b"MOVED_DATA");
            }
            other => panic!("expected Moved, got {other:?}"),
        }
        assert!(!src_a.exists());
        assert_eq!(fs::read(&dst_existing).unwrap(), b"EXISTING_DATA");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn trash_stage_keeps_failed_records_and_cleans_only_thumbs_inside_root() {
        let base = temp_dir("trash");
        let photos_dir = base.join("photos");
        let thumbs_dir = base.join("thumbs");
        fs::create_dir_all(&photos_dir).unwrap();
        fs::create_dir_all(&thumbs_dir).unwrap();

        let ok_file = photos_dir.join("ok.jpg");
        let fail_file = photos_dir.join("locked.jpg");
        let missing_file = photos_dir.join("missing.jpg");
        fs::write(&ok_file, b"ok").unwrap();
        fs::write(&fail_file, b"locked").unwrap();

        let ok_thumb = thumbs_dir.join("ok_t2.jpg");
        let missing_thumb = thumbs_dir.join("missing_t2.jpg");
        let outside_file = base.join("important.txt");
        fs::write(&ok_thumb, b"t").unwrap();
        fs::write(&missing_thumb, b"t").unwrap();
        fs::write(&outside_file, b"keep").unwrap();

        let records = vec![
            make_record(1, &ok_file, Some(&ok_thumb), Some(&outside_file)),
            make_record(2, &fail_file, None, None),
            make_record(3, &missing_file, Some(&missing_thumb), None),
        ];

        let plan = execute_trash_stage(&records, |p| {
            if p.file_name().unwrap() == "locked.jpg" {
                Err("文件被占用".into())
            } else {
                fs::remove_file(p).map_err(|e| e.to_string())
            }
        });

        assert_eq!(plan.trashed_ids, vec![1]);
        assert_eq!(plan.missing_cleaned_ids, vec![3]);
        assert_eq!(plan.failed.len(), 1);
        assert_eq!(plan.failed[0].photo_id, 2);
        assert!(fail_file.exists(), "失败的记录绝不应被移除");

        let warnings = cleanup_cached_thumb_files(&thumbs_dir, &plan.cache_paths_to_clean);
        assert!(!ok_thumb.exists());
        assert!(!missing_thumb.exists());
        assert!(outside_file.exists(), "缓存目录之外的文件绝不应被误删");
        assert_eq!(warnings.len(), 1);

        let _ = fs::remove_dir_all(&base);
    }
}
