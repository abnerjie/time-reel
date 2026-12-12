import type { ThumbRebuildResult, ThumbStaleSummary } from "@/types";

export interface ThumbRebuildFeedback {
  kind: "success" | "notice" | "error";
  text: string;
}

/** 是否存在陈旧缩略图（陈旧数量为 0 或未知时一律返回 false） */
export function hasStaleThumbs(
  summary: Pick<ThumbStaleSummary, "stale_count"> | null | undefined,
): boolean {
  return (summary?.stale_count ?? 0) > 0;
}

/**
 * 设置页「重建缩略图」按钮旁的陈旧数量徽章文案；
 * 陈旧数量为 0 时返回 null（不显示）。
 */
export function formatStaleThumbBadge(
  summary: Pick<ThumbStaleSummary, "stale_count" | "missing_source_count"> | null | undefined,
): string | null {
  if (!summary || summary.stale_count <= 0) {
    return null;
  }
  if (summary.missing_source_count > 0) {
    return `${summary.stale_count} 张陈旧（${summary.missing_source_count} 张缺失）`;
  }
  return `${summary.stale_count} 张陈旧`;
}

/**
 * 顶栏/扫描后可点击提示条文案；
 * 陈旧数量为 0 时返回 null（不显示任何提示）。
 */
export function formatStaleThumbPrompt(
  summary: Pick<ThumbStaleSummary, "stale_count" | "missing_source_count"> | null | undefined,
): string | null {
  if (!summary || summary.stale_count <= 0) {
    return null;
  }
  if (summary.missing_source_count > 0) {
    return `${summary.stale_count} 张缩略图陈旧（其中 ${summary.missing_source_count} 张源文件缺失，路径修复后可重建）`;
  }
  return `${summary.stale_count} 张缩略图陈旧，点击重建`;
}

/**
 * 设置页「缩略图缓存」卡片说明文案
 */
export function formatStaleThumbDetailText(
  summary: ThumbStaleSummary | null | undefined,
): string {
  if (!summary) {
    return "按 640px 长边规格缓存网格缩略图；若存在旧版低清缓存可在此检测并重建（不修改原图）。";
  }
  if (summary.stale_count <= 0) {
    if (summary.total_checked <= 0) {
      return "导入照片后可在此检测缩略图清晰度并按需重建。";
    }
    return `全部 ${summary.total_checked} 张缩略图均已达标（640px 长边），无需重建。`;
  }
  if (summary.missing_source_count > 0) {
    const base = `${summary.stale_count} 张缩略图陈旧（其中 ${summary.missing_source_count} 张源文件缺失，路径修复后可重建）`;
    if (summary.rebuildable_count > 0) {
      return `${base}；当前可直接重建 ${summary.rebuildable_count} 张。`;
    }
    return `${base}。请先在上方「照片库健康检查」修复路径后再重建。`;
  }
  return `检测到 ${summary.stale_count} 张缩略图陈旧，点击「重建缩略图」即可升级并自动清理旧缓存。`;
}

/**
 * 将 `rebuild_thumbnails` 返回的结构化结果格式化为界面反馈文案
 */
export function formatThumbRebuildFeedback(result: ThumbRebuildResult): ThumbRebuildFeedback {
  const { rebuilt, failed, still_stale, missing_source } = result;
  const cleaned = result.cleaned_old_files ?? 0;

  if (rebuilt === 0 && failed === 0 && still_stale === 0 && missing_source === 0) {
    return {
      kind: "notice",
      text: "缩略图均已达标，无需重建",
    };
  }

  if (rebuilt > 0 && failed === 0 && still_stale === 0 && missing_source === 0) {
    const cleanSuffix = cleaned > 0 ? `，已清理 ${cleaned} 个旧缓存` : "";
    return {
      kind: "success",
      text: `缩略图重建完成：已重建 ${rebuilt} 张${cleanSuffix}`,
    };
  }

  const parts: string[] = [];
  if (rebuilt > 0) {
    parts.push(`已重建 ${rebuilt} 张`);
  }
  if (still_stale > 0) {
    if (missing_source > 0) {
      parts.push(
        `${still_stale} 张缩略图陈旧（其中 ${missing_source} 张源文件缺失，路径修复后可重建）`,
      );
    } else {
      parts.push(`仍有 ${still_stale} 张缩略图陈旧`);
    }
  } else if (missing_source > 0) {
    parts.push(`${missing_source} 张源文件缺失，路径修复后可重建`);
  }
  if (failed > 0) {
    parts.push(`${failed} 张重建失败`);
  }

  return {
    kind: failed > 0 && rebuilt === 0 ? "error" : "notice",
    text: parts.join(" · "),
  };
}
