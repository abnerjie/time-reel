import type {
  LibraryAvailabilityReport,
  LibraryHealthSummary,
  PhotoSummary,
  PurgeOfflinePreview,
  PurgeOfflineResult,
  PurgeOfflineSample,
  RelocateAmbiguousSample,
  RelocateApplyReport,
  RelocateMissingSample,
  RelocatePreview,
  ResolveAmbiguousResult,
  ThumbRebuildFailure,
} from "@/types";

export interface OfflineBadgeInfo {
  label: string;
  title: string;
}

export type HealthFailureReasonCode =
  | "missing_in_roots"
  | "ambiguous_candidates"
  | "permission_denied"
  | "unregistered_root"
  | "decode_failed"
  | "path_conflict"
  | "root_unreadable"
  | "io_error";

export interface FailureReasonMeta {
  code: HealthFailureReasonCode;
  label: string;
  description: string;
}

export interface RelocateFixedItem {
  photo_id: number;
  file_name: string;
  old_file_name: string;
  old_path: string;
  new_path: string;
  was_offline: boolean;
  source: "auto" | "manual" | "in_place";
}

export interface RelocateFailureItem {
  photo_id: number;
  file_name: string;
  old_path: string;
  reasonCode: HealthFailureReasonCode;
  reasonLabel: string;
  reasonDetail: string;
  candidateCount?: number;
}

export interface FailureReasonGroup {
  code: HealthFailureReasonCode;
  label: string;
  description: string;
  count: number;
  items: RelocateFailureItem[];
}

export interface RelocateResultGroups {
  fixedCount: number;
  fixedItems: RelocateFixedItem[];
  restoredOnlineCount: number;
  restoredViaRelocateCount: number;
  restoredInPlaceItems: RelocateFixedItem[];
  ambiguousCount: number;
  ambiguousItems: RelocateAmbiguousSample[];
  conflictCount: number;
  unfoundCount: number;
  failedCount: number;
  failureItems: RelocateFailureItem[];
  failureGroups: FailureReasonGroup[];
  hasFixed: boolean;
  hasRestoredOnline: boolean;
  hasAmbiguous: boolean;
  hasFailures: boolean;
}

export interface HealthCardStats {
  mode: "summary" | "preview" | "applied";
  totalPhotos: number;
  onlineCount: number;
  invalidCount: number;
  fixableCount: number | null;
  ambiguousCount: number | null;
  unfoundCount: number | null;
  relocatedCount: number | null;
  restoredOnlineCount: number | null;
  failedCount: number | null;
  hasPreview: boolean;
  hasApplied: boolean;
}

export interface HealthHeadline {
  tone: "ok" | "warn" | "info";
  title: string;
  subtitle: string;
}

const FAILURE_REASON_CATALOG: Record<HealthFailureReasonCode, FailureReasonMeta> = {
  missing_in_roots: {
    code: "missing_in_roots",
    label: "源文件在已注册库根中不存在",
    description:
      "已按 BLAKE3 内容哈希扫描全部可读库目录，未找到匹配文件（原记录与缩略图均已保留，未删除）",
  },
  ambiguous_candidates: {
    code: "ambiguous_candidates",
    label: "找到多个同哈希候选，需人工确认",
    description: "同一内容哈希匹配到多份副本，系统不会自动猜测路径，请在下方点选确认目标路径",
  },
  permission_denied: {
    code: "permission_denied",
    label: "目录无读取权限",
    description: "当前账户无权读取原文件或所在文件夹，请检查系统文件夹权限后重试",
  },
  unregistered_root: {
    code: "unregistered_root",
    label: "所在磁盘未注册为库根",
    description: "原路径不在任何已导入的库目录内，请先通过「导入新文件夹」添加对应目录或磁盘后再扫描",
  },
  decode_failed: {
    code: "decode_failed",
    label: "解码失败",
    description: "图片文件损坏、格式异常或缺少内容哈希，无法按内容哈希重定位或重建缩略图",
  },
  path_conflict: {
    code: "path_conflict",
    label: "目标路径已被库中其他照片占用",
    description: "目标路径已存在其他库记录，按安全策略已跳过，绝不覆盖已有记录",
  },
  root_unreadable: {
    code: "root_unreadable",
    label: "已注册库目录当前无法访问",
    description: "所在已注册库目录不可访问（可能移动硬盘未连接或盘符已变更），连接磁盘后重试即可",
  },
  io_error: {
    code: "io_error",
    label: "文件读写异常",
    description: "读取磁盘文件元数据或校验内容哈希时发生 I/O 异常",
  },
};

/** 归一化失败原因码（兼容后端 reason_code、缩略图 kind 以及历史无码数据的文案兜底） */
export function normalizeFailureReasonCode(
  code?: string | null,
  rawReason?: string | null,
): HealthFailureReasonCode {
  const norm = (code ?? "").trim().toLowerCase();
  if (norm in FAILURE_REASON_CATALOG) {
    return norm as HealthFailureReasonCode;
  }
  if (norm === "missing_source") return "missing_in_roots";
  if (norm === "db_error") return "io_error";

  const text = (rawReason ?? "").trim();
  if (text) {
    if (text.includes("权限")) return "permission_denied";
    if (text.includes("未注册")) return "unregistered_root";
    if (text.includes("多个") || text.includes("多义") || text.includes("多份")) {
      return "ambiguous_candidates";
    }
    if (text.includes("解码") || text.includes("损坏")) return "decode_failed";
    if (text.includes("占用") || text.includes("冲突")) return "path_conflict";
    if (text.includes("无法访问") || text.includes("移动硬盘")) return "root_unreadable";
  }
  return "missing_in_roots";
}

/** 获取标准失败原因中文标签与说明 */
export function getFailureReasonMeta(
  code?: string | null,
  rawReason?: string | null,
): FailureReasonMeta {
  const resolvedCode = normalizeFailureReasonCode(code, rawReason);
  return FAILURE_REASON_CATALOG[resolvedCode];
}

function normalizeManualResolvedMap(
  manualResolved?:
    | ReadonlyMap<number, ResolveAmbiguousResult>
    | ReadonlyArray<ResolveAmbiguousResult>
    | null,
): Map<number, ResolveAmbiguousResult> {
  const map = new Map<number, ResolveAmbiguousResult>();
  if (!manualResolved) return map;
  if (Array.isArray(manualResolved)) {
    for (const item of manualResolved) {
      map.set(item.photo_id, item);
    }
    return map;
  }
  for (const [id, item] of (manualResolved as ReadonlyMap<number, ResolveAmbiguousResult>).entries()) {
    map.set(id, item);
  }
  return map;
}

/** 将扁平失败项按原因分类聚合（按每类条数降序排列，便于同类折叠/计数） */
export function groupFailureItemsByReason(
  items: ReadonlyArray<RelocateFailureItem>,
): FailureReasonGroup[] {
  if (items.length === 0) return [];
  const bucketMap = new Map<HealthFailureReasonCode, RelocateFailureItem[]>();
  for (const item of items) {
    const existing = bucketMap.get(item.reasonCode);
    if (existing) {
      existing.push(item);
    } else {
      bucketMap.set(item.reasonCode, [item]);
    }
  }
  const groups: FailureReasonGroup[] = [];
  for (const [code, list] of bucketMap.entries()) {
    const meta = FAILURE_REASON_CATALOG[code];
    groups.push({
      code,
      label: meta.label,
      description: meta.description,
      count: list.length,
      items: list,
    });
  }
  groups.sort((a, b) => b.count - a.count || a.label.localeCompare(b.label, "zh-CN"));
  return groups;
}

function missingSampleToFailureItem(sample: RelocateMissingSample): RelocateFailureItem {
  const meta = getFailureReasonMeta(sample.reason_code, sample.reason);
  const trimmedRaw = (sample.reason ?? "").trim();
  const detail =
    trimmedRaw && trimmedRaw !== meta.label ? trimmedRaw : meta.label;
  return {
    photo_id: sample.photo_id,
    file_name: sample.file_name,
    old_path: sample.old_path,
    reasonCode: meta.code,
    reasonLabel: meta.label,
    reasonDetail: detail,
  };
}

function ambiguousSampleToFailureItem(sample: RelocateAmbiguousSample): RelocateFailureItem {
  const meta = FAILURE_REASON_CATALOG.ambiguous_candidates;
  return {
    photo_id: sample.photo_id,
    file_name: sample.file_name,
    old_path: sample.old_path,
    reasonCode: "ambiguous_candidates",
    reasonLabel: meta.label,
    reasonDetail: `${meta.label}（发现 ${sample.candidate_paths.length} 处候选路径）`,
    candidateCount: sample.candidate_paths.length,
  };
}

/**
 * 将「执行修复」返回报告与当次人工确认结果整理为分区视图：
 * - 已修复（含原路径 → 新路径 & 是否原本 offline）
 * - 已恢复在线（单独统计，含重定位修回与原位恢复在线）
 * - 待人工确认（剩余未解决的多义项）
 * - 仍失败（含找不到 / 未解决多义 / 冲突跳过，按原因分组计数）
 */
export function buildRelocateResultGroups(
  report: RelocateApplyReport,
  manualResolved?:
    | ReadonlyMap<number, ResolveAmbiguousResult>
    | ReadonlyArray<ResolveAmbiguousResult>
    | null,
): RelocateResultGroups {
  const resolvedMap = normalizeManualResolvedMap(manualResolved);
  const updatedManual: ResolveAmbiguousResult[] = [];
  const updatedManualIds = new Set<number>();

  for (const res of resolvedMap.values()) {
    if (res.status === "updated") {
      updatedManual.push(res);
      updatedManualIds.add(res.photo_id);
    }
  }

  const fixedItems: RelocateFixedItem[] = report.samples.map((s) => ({
    photo_id: s.photo_id,
    file_name: s.new_file_name || s.old_file_name,
    old_file_name: s.old_file_name,
    old_path: s.old_path,
    new_path: s.new_path,
    was_offline: Boolean(s.was_offline),
    source: "auto",
  }));

  const seenFixedIds = new Set(fixedItems.map((item) => item.photo_id));
  for (const manual of updatedManual) {
    if (seenFixedIds.has(manual.photo_id)) continue;
    seenFixedIds.add(manual.photo_id);
    fixedItems.push({
      photo_id: manual.photo_id,
      file_name: manual.new_file_name,
      old_file_name: extractFileName(manual.old_path) || manual.new_file_name,
      old_path: manual.old_path,
      new_path: manual.new_path,
      was_offline: manual.was_offline,
      source: "manual",
    });
  }

  const restoredInPlaceItems: RelocateFixedItem[] = (
    report.restored_in_place_samples ?? []
  ).map((s) => ({
    photo_id: s.photo_id,
    file_name: s.new_file_name || s.old_file_name,
    old_file_name: s.old_file_name,
    old_path: s.old_path,
    new_path: s.new_path,
    was_offline: true,
    source: "in_place",
  }));

  const manualResolvedAmbiguousCount = report.ambiguous_samples.filter((a) =>
    updatedManualIds.has(a.photo_id),
  ).length;
  const remainingAmbiguousItems = report.ambiguous_samples.filter(
    (a) => !updatedManualIds.has(a.photo_id),
  );
  const remainingAmbiguousCount = Math.max(
    remainingAmbiguousItems.length,
    report.ambiguous_count - manualResolvedAmbiguousCount,
  );

  const manualRestoredOnlineDelta = updatedManual.filter((m) => m.was_offline).length;
  const fixedCount = report.relocated_count + updatedManual.length;
  const restoredOnlineCount = report.restored_online_count + manualRestoredOnlineDelta;
  const restoredViaRelocateCount = fixedItems.filter((i) => i.was_offline).length;

  const conflictItems = (report.conflict_samples ?? []).map(missingSampleToFailureItem);
  const unfoundItems = report.unfound_samples.map(missingSampleToFailureItem);
  const ambiguousFailureItems = remainingAmbiguousItems.map(ambiguousSampleToFailureItem);

  const failureItems: RelocateFailureItem[] = [
    ...unfoundItems,
    ...ambiguousFailureItems,
    ...conflictItems,
  ];
  const failureGroups = groupFailureItemsByReason(failureItems);

  const conflictCount = Math.max(report.skipped_conflicts, conflictItems.length);
  const unfoundCount = Math.max(report.unfound_count, unfoundItems.length);
  const failedCount = unfoundCount + remainingAmbiguousCount + conflictCount;

  return {
    fixedCount,
    fixedItems,
    restoredOnlineCount,
    restoredViaRelocateCount,
    restoredInPlaceItems,
    ambiguousCount: remainingAmbiguousCount,
    ambiguousItems: remainingAmbiguousItems,
    conflictCount,
    unfoundCount,
    failedCount,
    failureItems,
    failureGroups,
    hasFixed: fixedCount > 0 || restoredInPlaceItems.length > 0,
    hasRestoredOnline: restoredOnlineCount > 0,
    hasAmbiguous: remainingAmbiguousCount > 0,
    hasFailures: failedCount > 0,
  };
}

/** 预览阶段同样按原因分组展示预计失败的条目（含找不到项与多义待确认项） */
export function buildPreviewFailureGroups(
  preview: RelocatePreview,
  manualResolved?:
    | ReadonlyMap<number, ResolveAmbiguousResult>
    | ReadonlyArray<ResolveAmbiguousResult>
    | null,
): FailureReasonGroup[] {
  const resolvedMap = normalizeManualResolvedMap(manualResolved);
  const unfoundItems = preview.unfound_samples.map(missingSampleToFailureItem);
  const remainingAmbiguous = preview.ambiguous_samples
    .filter((item) => resolvedMap.get(item.photo_id)?.status !== "updated")
    .map(ambiguousSampleToFailureItem);
  return groupFailureItemsByReason([...unfoundItems, ...remainingAmbiguous]);
}

/** 将缩略图重建失败明细按标准原因分类聚合 */
export function groupThumbFailuresByReason(
  failures: ReadonlyArray<ThumbRebuildFailure>,
): FailureReasonGroup[] {
  const items: RelocateFailureItem[] = failures.map((f) => {
    const meta = getFailureReasonMeta(f.kind, f.reason);
    const trimmed = f.reason.trim();
    return {
      photo_id: f.photo_id,
      file_name: f.file_name,
      old_path: f.file_path,
      reasonCode: meta.code,
      reasonLabel: meta.label,
      reasonDetail: trimmed && trimmed !== meta.label ? `${meta.label}：${trimmed}` : meta.label,
    };
  });
  return groupFailureItemsByReason(items);
}

/** 从跨平台路径提取文件名 */
export function extractFileName(filePath: string): string {
  const normalized = filePath.replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  return idx >= 0 ? normalized.slice(idx + 1) : filePath;
}

/** 超长路径中间省略（保留前缀根路径与末尾文件名，防止界面错位） */
export function truncatePathMiddle(path: string, maxLen = 64): string {
  if (path.length <= maxLen || maxLen < 16) return path;
  const keepTail = Math.min(Math.floor(maxLen * 0.55), Math.max(18, extractFileName(path).length + 6));
  const keepHead = Math.max(8, maxLen - keepTail - 1);
  if (keepHead + keepTail + 1 >= path.length) return path;
  return `${path.slice(0, keepHead)}…${path.slice(path.length - keepTail)}`;
}

/** 格式化「已修复清单」为可粘贴的 TSV 文本 */
export function formatFixedItemsForCopy(items: ReadonlyArray<RelocateFixedItem>): string {
  const header = "文件名\t原路径\t新路径\t状态";
  const lines = items.map((item) => {
    const status =
      item.source === "in_place"
        ? "原路径已恢复在线"
        : item.was_offline
          ? item.source === "manual"
            ? "人工确认·已恢复在线"
            : "已修复·已恢复在线"
          : item.source === "manual"
            ? "人工确认已修复"
            : "已修复";
    return `${item.file_name}\t${item.old_path}\t${item.new_path}\t${status}`;
  });
  return [header, ...lines].join("\n");
}

/** 格式化「仍失败清单」为可粘贴的 TSV 文本 */
export function formatFailureItemsForCopy(items: ReadonlyArray<RelocateFailureItem>): string {
  const header = "文件名\t失败原因\t原路径";
  const lines = items.map(
    (item) => `${item.file_name}\t${item.reasonDetail}\t${item.old_path}`,
  );
  return [header, ...lines].join("\n");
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
  applyReport: RelocateApplyReport | null = null,
  manualResolved?:
    | ReadonlyMap<number, ResolveAmbiguousResult>
    | ReadonlyArray<ResolveAmbiguousResult>
    | null,
): HealthCardStats {
  if (applyReport) {
    const groups = buildRelocateResultGroups(applyReport, manualResolved);
    return {
      mode: "applied",
      totalPhotos: summary?.total_photos ?? 0,
      onlineCount: summary?.online_count ?? 0,
      invalidCount: summary?.offline_count ?? groups.failedCount,
      fixableCount: null,
      ambiguousCount: groups.ambiguousCount,
      unfoundCount: groups.unfoundCount,
      relocatedCount: groups.fixedCount,
      restoredOnlineCount: groups.restoredOnlineCount,
      failedCount: groups.failedCount,
      hasPreview: false,
      hasApplied: true,
    };
  }
  if (preview) {
    const onlineCount = Math.max(0, preview.total_photos - preview.missing_count);
    const resolvedMap = normalizeManualResolvedMap(manualResolved);
    const manualUpdatedInPreview = preview.ambiguous_samples.filter(
      (a) => resolvedMap.get(a.photo_id)?.status === "updated",
    ).length;
    const remainingAmbiguous = Math.max(0, preview.ambiguous_count - manualUpdatedInPreview);
    const remainingMissing = Math.max(0, preview.missing_count - manualUpdatedInPreview);
    return {
      mode: "preview",
      totalPhotos: preview.total_photos,
      onlineCount: Math.min(preview.total_photos, onlineCount + manualUpdatedInPreview),
      invalidCount: remainingMissing,
      fixableCount: preview.fixable_count,
      ambiguousCount: remainingAmbiguous,
      unfoundCount: preview.unfound_count,
      relocatedCount: null,
      restoredOnlineCount: null,
      failedCount: preview.unfound_count + remainingAmbiguous,
      hasPreview: true,
      hasApplied: false,
    };
  }
  return {
    mode: "summary",
    totalPhotos: summary?.total_photos ?? 0,
    onlineCount: summary?.online_count ?? 0,
    invalidCount: summary?.offline_count ?? 0,
    fixableCount: null,
    ambiguousCount: null,
    unfoundCount: null,
    relocatedCount: null,
    restoredOnlineCount: null,
    failedCount: null,
    hasPreview: false,
    hasApplied: false,
  };
}

/** 生成健康检查卡片顶部状态主文案 */
export function formatHealthHeadline(
  summary: LibraryHealthSummary | null,
  preview: RelocatePreview | null,
  applyReport: RelocateApplyReport | null,
  manualResolved?:
    | ReadonlyMap<number, ResolveAmbiguousResult>
    | ReadonlyArray<ResolveAmbiguousResult>
    | null,
): HealthHeadline {
  if (applyReport) {
    const groups = buildRelocateResultGroups(applyReport, manualResolved);
    const parts: string[] = [];
    if (groups.fixedCount > 0) {
      parts.push(`已修复 ${groups.fixedCount} 张`);
    }
    if (groups.restoredOnlineCount > 0) {
      parts.push(`已恢复在线 ${groups.restoredOnlineCount} 张`);
    }
    if (groups.ambiguousCount > 0) {
      parts.push(`待人工确认 ${groups.ambiguousCount} 张`);
    }
    if (groups.failedCount > 0) {
      parts.push(`仍失败 ${groups.failedCount} 张（已标离线，未删除）`);
    }
    if (parts.length === 0) {
      return {
        tone: "ok",
        title: "路径全部正常，无需修复",
        subtitle: "库中所有照片的原文件均在当前记录路径下可访问。",
      };
    }
    return {
      tone: groups.hasFailures ? "warn" : "ok",
      title: `路径修复完成：${parts.join(" · ")}`,
      subtitle: groups.hasFailures
        ? "下方已分区列出本次修复明细与每条失败原因；离线记录与缩略图缓存均完整保留，不会删除。"
        : "全部失效路径已成功修回并同步更新检索索引与照片列表，未移动或删除任何磁盘文件。",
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
    if (preview.fixable_count > 0) parts.push(`可自动修复 ${preview.fixable_count} 张`);
    if (preview.ambiguous_count > 0) parts.push(`待人工确认 ${preview.ambiguous_count} 张`);
    if (preview.unfound_count > 0) parts.push(`预计仍失败 ${preview.unfound_count} 张`);
    return {
      tone: "warn",
      title: parts.join(" · "),
      subtitle: `已按 BLAKE3 内容哈希扫描 ${preview.scanned_files} 个文件（大小快筛后仅校验 ${preview.hashed_files} 个），可先展开下方明细核对后点击「执行修复」。`,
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
        "点击「预览修复」可在已注册库目录中按 BLAKE3 内容哈希查找被移动的照片，并查看每条失败原因。",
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
export function formatRelocateApplyFeedback(
  report: RelocateApplyReport,
  manualResolved?:
    | ReadonlyMap<number, ResolveAmbiguousResult>
    | ReadonlyArray<ResolveAmbiguousResult>
    | null,
): string {
  const groups = buildRelocateResultGroups(report, manualResolved);
  const parts: string[] = [];
  if (groups.fixedCount > 0) {
    parts.push(`已修复 ${groups.fixedCount} 张路径`);
  }
  if (groups.restoredOnlineCount > 0) {
    parts.push(`已恢复在线 ${groups.restoredOnlineCount} 张`);
  }
  if (groups.ambiguousCount > 0) {
    parts.push(`待人工确认 ${groups.ambiguousCount} 张`);
  }
  if (groups.unfoundCount > 0) {
    parts.push(`仍失败 ${groups.unfoundCount} 张（已标离线，未删除记录）`);
  }
  if (groups.conflictCount > 0) {
    parts.push(`路径冲突跳过 ${groups.conflictCount} 张`);
  }
  if (parts.length === 0) {
    return "路径检查完成：全部照片路径均正常";
  }
  return parts.join(" · ");
}

export interface DecodeFailureDisplay {
  label: string;
  detail: string;
}

const DECODE_ERROR_LABELS: Record<string, string> = {
  empty_file: "解码失败：文件为空（0 字节）",
  permission_denied: "解码失败：无读取权限",
  invalid_dimensions: "解码失败：图像尺寸异常",
  wic_convert_failed: "解码失败：像素格式转换失败",
  wic_frame_failed: "解码失败：无法读取图像帧",
  corrupt_or_unsupported_container: "解码失败：文件损坏或格式异常",
  corrupt_file: "解码失败：文件已损坏",
  codec_unavailable: "缺少系统 HEIF/HEVC 解码扩展",
  decode_error: "解码失败：无法解析图像",
};

/** 将照片的 `decode_status` / `decode_error` / `file_status` 转为明确的用户可读状态说明 */
export function formatDecodeFailureDisplay(photo: {
  decode_status: string;
  file_status?: string | null;
  decode_error?: string | null;
}): DecodeFailureDisplay {
  if (photo.decode_status === "unsupported") {
    return {
      label: "暂不支持该格式",
      detail: "当前系统暂不支持解码该图像格式（可安装 Windows HEIF/HEVC 扩展后自动恢复）",
    };
  }
  if (photo.file_status === "offline") {
    return {
      label: "文件离线 / 路径失效",
      detail: "原文件不在记录路径，请在「设置 → 照片库健康检查」中扫描修复或导出离线清单",
    };
  }
  const raw = (photo.decode_error ?? "").trim();
  if (raw) {
    const reasonKey = raw.startsWith("decode_failed:")
      ? raw.slice("decode_failed:".length).trim()
      : raw;
    const friendly =
      DECODE_ERROR_LABELS[reasonKey] ?? `解码失败（${reasonKey || "未知原因"}）`;
    return {
      label: friendly,
      detail: `${friendly} [${raw}]`,
    };
  }
  if (photo.decode_status === "failed") {
    return {
      label: "待恢复缩略图",
      detail: "历史未生成缩略图，重启应用或在「设置 → 缩略图维护」点击重建即可恢复",
    };
  }
  return {
    label: "暂无缩略图",
    detail: "暂无缩略图缓存",
  };
}

// ───────────────────────── 清理离线条目（按钮显示条件 / 确认弹窗文案 / 结果反馈） ─────────────────────────

export const PURGE_OFFLINE_CONFIRM_CHECKBOX_LABEL =
  "我知道这些记录会被删除，但磁盘上的原文件不会被删除";

export const PURGE_OFFLINE_EXPORT_HINT =
  "可先导出离线清单留档；清理仅删除软件内的离线记录与缩略图缓存，绝不删除磁盘上的任何原文件。";

export const PURGE_OFFLINE_MODAL_SAMPLE_LIMIT = 10;

export interface PurgeOfflineConfirmCopy {
  title: string;
  count: number;
  summary: string;
  checkboxLabel: string;
  exportHint: string;
  previewSamples: PurgeOfflineSample[];
  remainingCount: number;
  confirmButtonLabel: string;
}

/** 仅当离线记录数 N > 0 时显示「清理离线条目（N）」按钮；N = 0 或非法值时隐藏 */
export function shouldShowPurgeOfflineButton(
  offlineCount: number | null | undefined,
): boolean {
  return typeof offlineCount === "number" && Number.isFinite(offlineCount) && offlineCount > 0;
}

/** 构造「清理离线条目（N）」按钮文案 */
export function formatPurgeOfflineButtonLabel(offlineCount: number, busy = false): string {
  if (busy) return "清理离线条目中…";
  const count = Number.isFinite(offlineCount) && offlineCount > 0 ? Math.floor(offlineCount) : 0;
  return `清理离线条目（${count}）`;
}

/** 将缓存字节数格式化为 MB 数值字符串（保留两位小数，便于区分几十 KB 与 0 MB） */
export function formatCacheBytesToMb(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0.00";
  return (bytes / (1024 * 1024)).toFixed(2);
}

/** 构造二次确认弹窗所需的标题、摘要、前 10 条样例、勾选文案与导出提示 */
export function buildPurgeOfflineConfirmCopy(
  preview: PurgeOfflinePreview | null,
  fallbackCount: number,
  sampleLimit = PURGE_OFFLINE_MODAL_SAMPLE_LIMIT,
): PurgeOfflineConfirmCopy {
  const safeLimit = Math.max(1, Math.floor(sampleLimit));
  const count = preview
    ? Math.max(0, preview.offline_count)
    : Number.isFinite(fallbackCount) && fallbackCount > 0
      ? Math.floor(fallbackCount)
      : 0;
  const previewSamples = preview ? preview.samples.slice(0, safeLimit) : [];
  const remainingCount = preview
    ? Math.max(0, preview.offline_count - previewSamples.length)
    : 0;

  const summary = preview
    ? preview.offline_count > 0
      ? `即将从照片库中移除 ${preview.offline_count} 条离线记录（仅限状态为「离线」的条目，不影响在线照片），并清理 ${preview.cache_file_count} 个应用缩略图缓存文件（预计释放 ${formatCacheBytesToMb(preview.cache_total_bytes)} MB）。`
      : "当前库中没有需要清理的离线条目。"
    : `正在核对 ${count} 条离线条目及可释放的缩略图缓存…`;

  return {
    title: "清理离线条目",
    count,
    summary,
    checkboxLabel: PURGE_OFFLINE_CONFIRM_CHECKBOX_LABEL,
    exportHint: PURGE_OFFLINE_EXPORT_HINT,
    previewSamples,
    remainingCount,
    confirmButtonLabel: `确认清理（${count} 条）`,
  };
}

/** 判断二次确认弹窗的「确认清理」按钮是否允许提交 */
export function canSubmitPurgeOfflineConfirm(opts: {
  preview: PurgeOfflinePreview | null;
  acknowledged: boolean;
  busy: boolean;
  loadingPreview: boolean;
}): boolean {
  if (opts.busy || opts.loadingPreview) return false;
  if (!opts.preview || opts.preview.offline_count <= 0) return false;
  return opts.acknowledged;
}

/** 格式化清理离线条目执行完成后的用户反馈文案 */
export function formatPurgeOfflineResultFeedback(result: PurgeOfflineResult): string {
  if (result.deleted_count <= 0) {
    return "当前没有需要清理的离线条目";
  }
  const base = `已清理 ${result.deleted_count} 条记录，释放缓存 ${formatCacheBytesToMb(result.freed_cache_bytes)} MB`;
  if (result.failures.length > 0) {
    return `${base}（另有 ${result.failures.length} 个缓存文件清理失败，不影响库记录清理）`;
  }
  return base;
}
