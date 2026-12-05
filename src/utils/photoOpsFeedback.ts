import type {
  BatchTransferResult,
  BatchTrashResult,
  ClipboardCopyResult,
  PhotoOpFailure,
} from "@/types";

export interface OpFeedback {
  kind: "success" | "notice" | "error";
  text: string;
  details?: string[];
}

function summarizeFailures(items: PhotoOpFailure[], limit = 3): string[] {
  const lines = items.slice(0, limit).map((f) => `${f.file_name}：${f.reason}`);
  if (items.length > limit) {
    lines.push(`其余 ${items.length - limit} 项同理`);
  }
  return lines;
}

/** 格式化「移到回收站」的批量结果 */
export function formatTrashFeedback(res: BatchTrashResult): OpFeedback {
  const parts: string[] = [];
  if (res.trashed_count > 0) {
    parts.push(`已将 ${res.trashed_count} 张照片移入系统回收站（可恢复）`);
  }
  if (res.missing_cleaned_count > 0) {
    parts.push(`清理 ${res.missing_cleaned_count} 条原文件已丢失的失效记录`);
  }
  if (res.failed.length > 0) {
    parts.push(`${res.failed.length} 张失败（已保留记录）`);
  }

  const details: string[] = [];
  if (res.failed.length > 0) {
    details.push(...summarizeFailures(res.failed));
  }
  if (res.thumb_cleanup_warnings.length > 0) {
    details.push(`缩略图缓存清理警告 ${res.thumb_cleanup_warnings.length} 条`);
  }

  if (res.failed.length > 0) {
    return {
      kind: "error",
      text: parts.join(" · ") || "移入回收站失败",
      details,
    };
  }
  if (res.trashed_count === 0 && res.missing_cleaned_count > 0) {
    return {
      kind: "notice",
      text: `已清理 ${res.missing_cleaned_count} 条原文件已丢失的失效记录（原文件已不存在）`,
      details: details.length > 0 ? details : undefined,
    };
  }
  return {
    kind: res.thumb_cleanup_warnings.length > 0 ? "notice" : "success",
    text: parts.join(" · ") || "未移除任何照片",
    details: details.length > 0 ? details : undefined,
  };
}

/** 格式化「复制到文件夹 / 移动到文件夹」的批量结果 */
export function formatTransferFeedback(
  mode: "copy" | "move",
  res: BatchTransferResult,
): OpFeedback {
  const verb = mode === "copy" ? "复制" : "移动";
  const parts: string[] = [];

  if (res.succeeded.length > 0) {
    const renamedCount = res.succeeded.filter((s) => s.renamed).length;
    parts.push(
      renamedCount > 0
        ? `已${verb} ${res.succeeded.length} 张照片（其中 ${renamedCount} 张自动重命名避免覆盖）`
        : `已${verb} ${res.succeeded.length} 张照片`,
    );
  }
  if (res.skipped.length > 0) {
    parts.push(`跳过 ${res.skipped.length} 张`);
  }
  if (res.missing.length > 0) {
    parts.push(`${res.missing.length} 张原文件已丢失`);
  }
  if (res.failed.length > 0) {
    parts.push(`${res.failed.length} 张失败`);
  }

  const details: string[] = [
    ...summarizeFailures(res.failed),
    ...summarizeFailures(res.missing, 2),
    ...summarizeFailures(res.skipped, 2),
  ];

  if (res.failed.length > 0) {
    return {
      kind: "error",
      text: parts.join(" · "),
      details,
    };
  }
  if (res.succeeded.length === 0) {
    return {
      kind: res.missing.length > 0 ? "error" : "notice",
      text: parts.join(" · ") || `未${verb}任何照片`,
      details: details.length > 0 ? details : undefined,
    };
  }
  return {
    kind: res.missing.length > 0 || res.skipped.length > 0 ? "notice" : "success",
    text: parts.join(" · "),
    details: details.length > 0 ? details : undefined,
  };
}

/** 格式化「复制文件到系统剪贴板」结果 */
export function formatClipboardCopyFeedback(res: ClipboardCopyResult): OpFeedback {
  if (res.missing.length > 0) {
    return {
      kind: "notice",
      text: `已复制 ${res.copied_count} 个文件到剪贴板 · 跳过 ${res.missing.length} 个原文件已丢失的记录`,
      details: summarizeFailures(res.missing),
    };
  }
  return {
    kind: "success",
    text:
      res.copied_count === 1
        ? "已复制照片文件到系统剪贴板，可在资源管理器中粘贴"
        : `已复制 ${res.copied_count} 个照片文件到系统剪贴板，可在资源管理器中粘贴`,
  };
}

/** 格式化批量收藏 / 取消收藏结果 */
export function formatFavoriteFeedback(count: number, favorite: boolean): OpFeedback {
  return {
    kind: "success",
    text: favorite ? `已收藏 ${count} 张照片` : `已取消收藏 ${count} 张照片`,
  };
}
