import type {
  LibraryAvailabilityReport,
  LibraryHealthSummary,
  PhotoSummary,
  RelocateApplyReport,
  RelocatePreview,
} from "@/types";

export interface OfflineBadgeInfo {
  label: string;
  title: string;
}

export interface HealthCardStats {
  totalPhotos: number;
  onlineCount: number;
  invalidCount: number;
  fixableCount: number | null;
  ambiguousCount: number | null;
  unfoundCount: number | null;
  hasPreview: boolean;
}

export interface HealthHeadline {
  tone: "ok" | "warn" | "info";
  title: string;
  subtitle: string;
}

/** 判定照片原文件是否处于离线（路径失效）状态 */
export function isPhotoOffline(
  photo: Pick<PhotoSummary, "file_status"> | null | undefined,
): boolean {
  return (photo?.file_status ?? "ok").toLowerCase() === "offline";
}

/** 构造离线角标文案；在线照片返回 null */
export function getOfflineBadgeInfo(
  photo: Pick<PhotoSummary, "file_status"> | null | undefined,
): OfflineBadgeInfo | null {
  if (!isPhotoOffline(photo)) return null;
  return {
    label: "离线",
    title: "原文件在记录路径下不存在（可能被移动或改名），可到「设置 → 照片库健康检查」修复路径",
  };
}

/** 统计一组照片中离线照片数量 */
export function countOfflinePhotos(
  photos: ReadonlyArray<Pick<PhotoSummary, "file_status">>,
): number {
  let count = 0;
  for (const photo of photos) {
    if (isPhotoOffline(photo)) count += 1;
  }
  return count;
}

/** 计算设置页「照片库健康检查」卡片的四格统计数据 */
export function computeHealthCardStats(
  summary: LibraryHealthSummary | null,
  preview: RelocatePreview | null,
): HealthCardStats {
  if (preview) {
    const onlineCount = Math.max(0, preview.total_photos - preview.missing_count);
    return {
      totalPhotos: preview.total_photos,
      onlineCount,
      invalidCount: preview.missing_count,
      fixableCount: preview.fixable_count,
      ambiguousCount: preview.ambiguous_count,
      unfoundCount: preview.unfound_count,
      hasPreview: true,
    };
  }
  return {
    totalPhotos: summary?.total_photos ?? 0,
    onlineCount: summary?.online_count ?? 0,
    invalidCount: summary?.offline_count ?? 0,
    fixableCount: null,
    ambiguousCount: null,
    unfoundCount: null,
    hasPreview: false,
  };
}

/** 生成健康检查卡片顶部状态主文案 */
export function formatHealthHeadline(
  summary: LibraryHealthSummary | null,
  preview: RelocatePreview | null,
  applyReport: RelocateApplyReport | null,
): HealthHeadline {
  if (applyReport) {
    const parts: string[] = [];
    if (applyReport.relocated_count > 0) {
      parts.push(`已重定位 ${applyReport.relocated_count} 条`);
    }
    if (applyReport.ambiguous_count > 0) {
      parts.push(`待确认 ${applyReport.ambiguous_count} 条（未自动改）`);
    }
    if (applyReport.unfound_count > 0) {
      parts.push(`找不到 ${applyReport.unfound_count} 条（已标离线，未删除）`);
    }
    if (parts.length === 0) {
      return {
        tone: "ok",
        title: "路径全部正常，无需修复",
        subtitle: "库中所有照片的原文件均在当前记录路径下可访问。",
      };
    }
    return {
      tone:
        applyReport.ambiguous_count > 0 || applyReport.unfound_count > 0 ? "warn" : "ok",
      title: `路径修复完成：${parts.join(" · ")}`,
      subtitle:
        "只更新了唯一哈希匹配记录的路径与检索索引，未移动或删除任何磁盘文件，缩略图缓存保持不变。",
    };
  }

  if (preview) {
    if (preview.missing_count === 0) {
      return {
        tone: "ok",
        title: `全部 ${preview.total_photos} 条照片路径均正常`,
        subtitle: "未发现原文件缺失或失效路径。",
      };
    }
    const parts: string[] = [`发现 ${preview.missing_count} 条失效路径`];
    if (preview.fixable_count > 0) parts.push(`可自动修复 ${preview.fixable_count} 条`);
    if (preview.ambiguous_count > 0) parts.push(`待确认 ${preview.ambiguous_count} 条`);
    if (preview.unfound_count > 0) parts.push(`找不到 ${preview.unfound_count} 条`);
    return {
      tone: "warn",
      title: parts.join(" · "),
      subtitle: `已通过 BLAKE3 内容哈希扫描 ${preview.scanned_files} 个文件（大小快筛后仅校验 ${preview.hashed_files} 个），确认无误后点击「执行修复」。`,
    };
  }

  if (!summary || summary.total_photos === 0) {
    return {
      tone: "info",
      title: "尚未导入照片",
      subtitle: "导入文件夹后可在此检查原文件路径可用性并一键修复移动后的路径。",
    };
  }

  if (summary.offline_count > 0) {
    return {
      tone: "warn",
      title: `检测到 ${summary.offline_count} 条照片路径失效（离线）`,
      subtitle:
        "点击「预览修复」可在已注册库目录中按 BLAKE3 内容哈希自动查找被移动的照片，不移动或删除文件。",
    };
  }

  if (!summary.last_verified_at) {
    return {
      tone: "info",
      title: `库内共 ${summary.total_photos} 条照片记录（尚未校验路径）`,
      subtitle: "点击「检查」仅核对路径存在性，不读取文件内容；若移动过文件夹可直接点「预览修复」。",
    };
  }

  return {
    tone: "ok",
    title: `路径健康：全部 ${summary.total_photos} 条照片原文件在线`,
    subtitle: "若你在资源管理器中整理移动了照片文件夹，可随时再次检查或预览修复。",
  };
}

/** 格式化轻量 stat 校验反馈文案 */
export function formatAvailabilityReportFeedback(report: LibraryAvailabilityReport): string {
  if (report.offline_count === 0) {
    if (report.newly_restored_online > 0) {
      return `检查完成：${report.newly_restored_online} 张照片已恢复在线，全部 ${report.total_photos} 张均正常（${report.elapsed_ms} ms）`;
    }
    return `检查完成：全部 ${report.total_photos} 张照片原文件均在线（${report.elapsed_ms} ms）`;
  }
  const delta: string[] = [];
  if (report.newly_marked_offline > 0) delta.push(`新增离线 ${report.newly_marked_offline} 条`);
  if (report.newly_restored_online > 0) delta.push(`恢复在线 ${report.newly_restored_online} 条`);
  const suffix = delta.length > 0 ? `（${delta.join("，")}）` : "";
  return `检查完成：共发现 ${report.offline_count} 条路径失效（离线）${suffix}，可点击「预览修复」按内容哈希自动重定位`;
}

/** 格式化重定位执行结果反馈文案 */
export function formatRelocateApplyFeedback(report: RelocateApplyReport): string {
  const parts: string[] = [];
  if (report.relocated_count > 0) {
    parts.push(`成功修复 ${report.relocated_count} 条路径`);
  }
  if (report.ambiguous_count > 0) {
    parts.push(`待确认 ${report.ambiguous_count} 条（保持原路径并标离线）`);
  }
  if (report.unfound_count > 0) {
    parts.push(`找不到 ${report.unfound_count} 条（已标离线，未删除记录）`);
  }
  if (report.skipped_conflicts > 0) {
    parts.push(`路径冲突跳过 ${report.skipped_conflicts} 条`);
  }
  if (parts.length === 0) {
    return "路径检查完成：全部照片路径均正常";
  }
  return parts.join(" · ");
}
