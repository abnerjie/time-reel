import type {
  ConvertToPortableReport,
  DataDirSource,
  DataStorageInfo,
  StorageMode,
} from "@/types";

/** 便携模式设置页固定提示文案 */
export const PORTABLE_MODE_HINT =
  "本文件夹可整体拷走；删除 data\\ 等于清空索引，照片原图不受影响";

/** 用户配置切便携成功后的核心生效提示 */
export const CONVERT_PORTABLE_SUCCESS_CORE = "已复制到 data\\，重启后生效";

export interface StorageModeLabelInfo {
  /** 简短模式名：便携 / 用户配置 */
  shortLabel: string;
  /** 带来源说明的完整模式标签 */
  detailLabel: string;
  /** 来源说明 */
  sourceDescription: string;
  tone: "portable" | "profile" | "fallback";
}

/** 格式化存储模式与来源文案（便携 / 用户配置 / 只读回退） */
export function formatStorageModeLabel(
  mode: StorageMode,
  source?: DataDirSource | string,
  fallbackOccurred = false,
): StorageModeLabelInfo {
  if (mode === "portable") {
    let sourceDescription = "便携目录（exe 同级 data\\）";
    if (source === "env_override") {
      sourceDescription = "由环境变量 TIMEREEL_DATA_DIR 指定";
    } else if (source === "portable_flag") {
      sourceDescription = "由同级 portable.flag 启用";
    } else if (source === "portable_data_dir") {
      sourceDescription = "检测到同级 data\\ 目录自动启用";
    }
    return {
      shortLabel: "便携",
      detailLabel: "便携模式",
      sourceDescription,
      tone: "portable",
    };
  }

  if (fallbackOccurred || source === "profile_fallback") {
    return {
      shortLabel: "用户配置",
      detailLabel: "用户配置（只读回退）",
      sourceDescription: "便携目录不可写，已自动回退到系统用户配置目录",
      tone: "fallback",
    };
  }

  return {
    shortLabel: "用户配置",
    detailLabel: "用户配置模式",
    sourceDescription: "默认使用系统用户配置目录（%APPDATA%\\com.timereel.app）",
    tone: "profile",
  };
}

/**
 * 中间截断过长路径，保留盘符/根路径与末尾关键目录名（如 `D:\...\TimeReel\data`）。
 * 短路径原样返回；`maxLen` 小于 12 时按 12 处理，避免异常切片。
 */
export function truncateMiddlePath(fullPath: string, maxLen = 56): string {
  const normalized = fullPath.trim();
  const limit = Math.max(12, Math.floor(maxLen));
  if (normalized.length <= limit) {
    return normalized;
  }

  const sep = normalized.includes("\\") ? "\\" : "/";
  const parts = normalized.split(sep).filter(Boolean);
  const ellipsis = "...";

  // 尽量按路径段保留前缀与末尾目录，避免生硬切在中文或目录名中间
  if (parts.length >= 3) {
    const hasLeadingSep = normalized.startsWith(sep);
    const headBase = hasLeadingSep ? `${sep}${parts[0]}` : parts[0];
    const tailLast = parts[parts.length - 1];
    const tailPrev = parts[parts.length - 2];

    const twoTail = `${headBase}${sep}${ellipsis}${sep}${tailPrev}${sep}${tailLast}`;
    if (twoTail.length <= limit) {
      return twoTail;
    }

    const oneTail = `${headBase}${sep}${ellipsis}${sep}${tailLast}`;
    if (oneTail.length <= limit) {
      return oneTail;
    }
  }

  // 兜底按字符中段截断（保头保尾）
  const keep = limit - ellipsis.length;
  const headLen = Math.ceil(keep * 0.45);
  const tailLen = keep - headLen;
  return `${normalized.slice(0, headLen)}${ellipsis}${normalized.slice(normalized.length - tailLen)}`;
}

/** 格式化复制体量（B / KB / MB / GB） */
export function formatStorageBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let val = bytes;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return idx === 0 ? `${Math.round(val)} B` : `${val.toFixed(1)} ${units[idx]}`;
}

/** 便携模式下的说明文案；非便携模式返回 null */
export function getPortableModeHint(info: DataStorageInfo | null): string | null {
  if (!info || info.mode !== "portable") return null;
  return PORTABLE_MODE_HINT;
}

export interface ConvertToPortableGuard {
  /** 是否允许执行转换 */
  allowed: boolean;
  /** 不可执行时的原因说明 */
  blockedReason: string | null;
  /** 操作确认标题 */
  confirmTitle: string;
  /** 操作确认说明（明确强调仅复制、绝不删原库） */
  confirmDescription: string;
  /** 契约不变量：转换永远不删除原库 */
  deletesOriginalLibrary: false;
  /** 按钮文案 */
  actionLabel: string;
}

/** 构建「转为便携模式」的确认文案与安全不变量检查 */
export function buildConvertToPortableGuard(
  info: DataStorageInfo | null,
): ConvertToPortableGuard {
  const base = {
    confirmTitle: "转为便携模式（仅复制，不删原库）",
    deletesOriginalLibrary: false as const,
    actionLabel: "转为便携模式",
  };

  if (!info) {
    return {
      ...base,
      allowed: false,
      blockedReason: "正在读取当前数据目录状态",
      confirmDescription: "",
    };
  }

  if (info.mode === "portable") {
    return {
      ...base,
      allowed: false,
      blockedReason: "当前已是便携模式，无需重复转换",
      confirmDescription: "",
    };
  }

  if (!info.can_convert_to_portable || !info.portable_data_dir) {
    return {
      ...base,
      allowed: false,
      blockedReason: "无法定位程序所在目录，暂不支持自动转为便携模式",
      confirmDescription: "",
    };
  }

  return {
    ...base,
    allowed: true,
    blockedReason: null,
    confirmDescription:
      `将把当前数据库与缩略图/人脸缓存完整复制到 ${info.portable_data_dir}，并在程序旁写入 portable.flag。` +
      `原有用户配置目录（${info.profile_dir}）内的文件将被完整保留，绝不移动或删除原库；完成后需重启软件生效。`,
  };
}

/** 校验切便携返回报告满足「不删原库」约束 */
export function isPortableConversionSafe(report: ConvertToPortableReport): boolean {
  if (!report.original_preserved) return false;
  if (!report.source_data_dir.trim() || !report.target_data_dir.trim()) return false;
  if (report.source_data_dir.trim() === report.target_data_dir.trim()) return false;
  return true;
}

/** 格式化「转为便携模式」成功反馈（强制包含「已复制到 data\，重启后生效」与原库保留提示） */
export function formatConvertToPortableFeedback(report: ConvertToPortableReport): {
  kind: "success" | "error";
  text: string;
} {
  if (!isPortableConversionSafe(report)) {
    return {
      kind: "error",
      text: "便携转换结果校验未通过：未确认原库安全保留，请检查目标目录后重试",
    };
  }

  const core = report.message.includes(CONVERT_PORTABLE_SUCCESS_CORE)
    ? report.message
    : CONVERT_PORTABLE_SUCCESS_CORE;
  const stats =
    report.copied_files > 0
      ? `（共复制 ${report.copied_files} 个文件，${formatStorageBytes(report.copied_bytes)}；原库未删除）`
      : "（原库未删除）";
  return {
    kind: "success",
    text: `${core}${stats}`,
  };
}

export interface StorageFallbackNotice {
  title: string;
  detail: string;
  compactText: string;
}

/** 当便携目录不可写回退到 %APPDATA% 时，生成全局与设置页提示文案 */
export function formatStorageFallbackNotice(
  info: DataStorageInfo | null,
): StorageFallbackNotice | null {
  if (!info || !info.fallback_occurred) return null;
  const attempted = info.attempted_dir
    ? truncateMiddlePath(info.attempted_dir, 42)
    : "程序同级 data\\";
  const detail =
    info.fallback_reason?.trim() ||
    `便携数据目录（${attempted}）无法创建或写入，已自动回退到用户配置目录（${info.profile_dir}）。建议将整个程序文件夹移动到非系统保护目录（如 D:\\TimeReel）以启用便携模式。`;
  return {
    title: "便携目录不可写，已自动回退到用户配置目录",
    detail,
    compactText: `便携目录不可写，已回退至用户配置（${truncateMiddlePath(info.data_root, 32)}）`,
  };
}
