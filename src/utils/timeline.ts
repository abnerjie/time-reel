import type { OrganizeSource, PhotoSummary } from "@/types";
import type { OrganizeTemplateSample } from "@/utils/organize";

export const UNKNOWN_GROUP_KEY = "unknown";
export const UNKNOWN_GROUP_LABEL = "未知时间";

/** 时间轴按年-月归类后的分组结构 */
export interface TimelineGroup {
  /** 稳定唯一键：有效时间为 "YYYY-MM"（月份补零），未知时间为 "unknown" */
  key: string;
  /** 本地年份；未知时间组为 null */
  year: number | null;
  /** 本地月份（1-12）；未知时间组为 null */
  month: number | null;
  /** 展示标题，如 "2026 年 12 月" 或 "未知时间" */
  label: string;
  /** 是否为该年份在降序时间轴中首次出现的分组（用于跨年分隔显示） */
  isYearStart: boolean;
  /** 分组内的照片列表（按拍摄时间倒序、同时间按 id 倒序） */
  photos: PhotoSummary[];
}

/** 校验并解析 unix 秒级时间戳到本地年月；无效或缺失返回 null */
function parseLocalYearMonth(
  takenAt: number | null | undefined,
): { year: number; month: number } | null {
  if (typeof takenAt !== "number" || !Number.isFinite(takenAt)) {
    return null;
  }
  const date = new Date(takenAt * 1000);
  if (Number.isNaN(date.getTime())) {
    return null;
  }
  return {
    year: date.getFullYear(),
    month: date.getMonth() + 1,
  };
}

/** 生成稳定的年月键，如 2026-01 */
function makeMonthKey(year: number, month: number): string {
  return `${year}-${String(month).padStart(2, "0")}`;
}

/** 同组内照片排序：拍摄时间倒序，缺失置后，再按 id 倒序（与后端 SQL 对齐） */
function comparePhotosDesc(a: PhotoSummary, b: PhotoSummary): number {
  const aValid = typeof a.taken_at === "number" && Number.isFinite(a.taken_at);
  const bValid = typeof b.taken_at === "number" && Number.isFinite(b.taken_at);
  if (aValid && bValid && a.taken_at !== b.taken_at) {
    return (b.taken_at as number) - (a.taken_at as number);
  }
  if (aValid !== bValid) {
    return aValid ? -1 : 1;
  }
  return b.id - a.id;
}

/**
 * 将扁平照片列表按本地时区的「年-月」自动归类。
 *
 * - 有效时间分组按 (year DESC, month DESC) 排序；
 * - 同月内照片按 taken_at DESC, id DESC 排序；
 * - taken_at 为 null 或非法数值的照片归入末尾「未知时间」分组，不丢弃、不错位；
 * - 不修改输入数组。
 */
export function groupPhotosByMonth(
  photos: readonly PhotoSummary[],
): TimelineGroup[] {
  if (photos.length === 0) return [];

  const buckets = new Map<
    string,
    { year: number; month: number; photos: PhotoSummary[] }
  >();
  const unknownPhotos: PhotoSummary[] = [];

  for (const photo of photos) {
    const ym = parseLocalYearMonth(photo.taken_at);
    if (!ym) {
      unknownPhotos.push(photo);
      continue;
    }
    const key = makeMonthKey(ym.year, ym.month);
    let bucket = buckets.get(key);
    if (!bucket) {
      bucket = { year: ym.year, month: ym.month, photos: [] };
      buckets.set(key, bucket);
    }
    bucket.photos.push(photo);
  }

  const sortedDated = Array.from(buckets.entries()).sort(([, a], [, b]) => {
    if (a.year !== b.year) return b.year - a.year;
    return b.month - a.month;
  });

  const groups: TimelineGroup[] = [];
  let prevYear: number | null = null;

  for (const [key, bucket] of sortedDated) {
    bucket.photos.sort(comparePhotosDesc);
    const isYearStart = prevYear !== bucket.year;
    prevYear = bucket.year;
    groups.push({
      key,
      year: bucket.year,
      month: bucket.month,
      label: `${bucket.year} 年 ${bucket.month} 月`,
      isYearStart,
      photos: bucket.photos,
    });
  }

  if (unknownPhotos.length > 0) {
    unknownPhotos.sort(comparePhotosDesc);
    groups.push({
      key: UNKNOWN_GROUP_KEY,
      year: null,
      month: null,
      label: UNKNOWN_GROUP_LABEL,
      isYearStart: false,
      photos: unknownPhotos,
    });
  }

  return groups;
}

/** 时间子栏按年份归拢后的展示分组 */
export interface TimelineYearSection {
  /** 年份数字；未知时间组为 null */
  year: number | null;
  /** 该年份下按月倒序排列的分组 */
  months: TimelineGroup[];
  /** 该年份下照片总数 */
  totalCount: number;
}

/**
 * 解析当前应选中的时间分组 key。
 *
 * - 空列表返回 null；
 * - 若 preferredKey 命中现有分组则沿用（保持用户选择）；
 * - 否则默认选中第一个包含照片的分组（即最新年月），若所有分组均为空则回退到首项。
 */
export function resolveSelectedGroupKey(
  groups: readonly TimelineGroup[],
  preferredKey?: string | null,
): string | null {
  if (groups.length === 0) return null;
  if (preferredKey && groups.some((g) => g.key === preferredKey)) {
    return preferredKey;
  }
  const firstNonEmpty = groups.find((g) => g.photos.length > 0);
  return (firstNonEmpty ?? groups[0]).key;
}

/**
 * 将按月分组的 TimelineGroup 列表按年份聚拢，供时间子栏展示跨年分隔。
 * 保持输入顺序不变；未知时间（year === null）独立归为末尾一段。
 */
export function groupTimelineByYear(
  groups: readonly TimelineGroup[],
): TimelineYearSection[] {
  if (groups.length === 0) return [];

  const sections: TimelineYearSection[] = [];
  for (const group of groups) {
    const last = sections[sections.length - 1];
    if (last && last.year === group.year) {
      last.months.push(group);
      last.totalCount += group.photos.length;
    } else {
      sections.push({
        year: group.year,
        months: [group],
        totalCount: group.photos.length,
      });
    }
  }
  return sections;
}

export type TimelineExportGranularity = "month" | "year";
export type TimelineYearSelectionState = "none" | "partial" | "all";

/** 切换单个月份/未知时间分组的选中状态（纯函数，不修改入参） */
export function toggleTimelineMonthSelection(
  selectedKeys: readonly string[],
  key: string,
): string[] {
  if (selectedKeys.includes(key)) {
    return selectedKeys.filter((k) => k !== key);
  }
  return [...selectedKeys, key];
}

/** 计算某年份下各月份的勾选状态 */
export function getTimelineYearSelectionState(
  selectedKeys: readonly string[],
  section: TimelineYearSection,
): TimelineYearSelectionState {
  const nonEmpty = section.months.filter((g) => g.photos.length > 0);
  if (nonEmpty.length === 0) return "none";
  const selectedSet = new Set(selectedKeys);
  const count = nonEmpty.filter((g) => selectedSet.has(g.key)).length;
  if (count === 0) return "none";
  if (count === nonEmpty.length) return "all";
  return "partial";
}

/** 一键勾选/取消勾选某个年份下的所有有照片月份（纯函数） */
export function toggleTimelineYearSelection(
  selectedKeys: readonly string[],
  section: TimelineYearSection,
): string[] {
  const monthKeys = section.months.filter((g) => g.photos.length > 0).map((g) => g.key);
  if (monthKeys.length === 0) return [...selectedKeys];
  const prevSet = new Set(selectedKeys);
  const allSelected = monthKeys.every((k) => prevSet.has(k));
  if (allSelected) {
    const drop = new Set(monthKeys);
    return selectedKeys.filter((k) => !drop.has(k));
  }
  const next = [...selectedKeys];
  for (const k of monthKeys) {
    if (!prevSet.has(k)) next.push(k);
  }
  return next;
}

/** 选出所有包含照片的时间分组键 */
export function selectAllTimelineKeys(groups: readonly TimelineGroup[]): string[] {
  return groups.filter((g) => g.photos.length > 0).map((g) => g.key);
}

export interface TimelineExportSelection {
  /** 实际参与导出的有效分组（按时间轴顺序） */
  selectedGroups: TimelineGroup[];
  /** 传给后端 `OrganizeSource::TimeBuckets` 的桶键（如 `2026-08`、`年份:2026`、`unknown`） */
  buckets: string[];
  /** 是否存在整年全选且含 ≥ 2 个月的情况（供 UI 显示「按月 / 按年」目录粒度切换） */
  canAggregateByYear: boolean;
  totalPhotoCount: number;
  source: OrganizeSource;
  sourceLabel: string;
  templateSample: OrganizeTemplateSample;
}

/**
 * 根据时间轴选中的月份键计算导出来源、桶键、来源说明与动态模板样例。
 * - `granularity = "month"`：所有选中月份各自落 `时间/YYYY-MM/`（未知时间落 `时间/未知时间/`）；
 * - `granularity = "year"`：若某年份下全部有照片月份均已选中，则折叠为 `年份:YYYY`（落 `时间/YYYY/`）。
 * - 若没有任何有效照片，返回 `null`，避免触发空导出。
 */
export function buildTimelineExportSelection(
  groups: readonly TimelineGroup[],
  selectedKeys: readonly string[],
  granularity: TimelineExportGranularity = "month",
): TimelineExportSelection | null {
  if (groups.length === 0 || selectedKeys.length === 0) return null;

  const selectedSet = new Set(selectedKeys);
  const selectedGroups = groups.filter((g) => g.photos.length > 0 && selectedSet.has(g.key));
  if (selectedGroups.length === 0) return null;

  const yearSections = groupTimelineByYear(groups);
  const fullSelectedYears = new Set<number>();
  let canAggregateByYear = false;

  for (const sec of yearSections) {
    if (sec.year === null) continue;
    const nonEmpty = sec.months.filter((m) => m.photos.length > 0);
    if (nonEmpty.length === 0) continue;
    if (nonEmpty.every((m) => selectedSet.has(m.key))) {
      fullSelectedYears.add(sec.year);
      if (nonEmpty.length >= 2) {
        canAggregateByYear = true;
      }
    }
  }

  const buckets: string[] = [];
  const labelTokens: string[] = [];
  const emittedYears = new Set<number>();

  for (const group of selectedGroups) {
    if (group.year !== null && granularity === "year" && fullSelectedYears.has(group.year)) {
      if (!emittedYears.has(group.year)) {
        emittedYears.add(group.year);
        buckets.push(`年份:${group.year}`);
        labelTokens.push(`${group.year} 年`);
      }
      continue;
    }
    buckets.push(group.key);
    labelTokens.push(group.year === null ? UNKNOWN_GROUP_LABEL : group.key);
  }

  const totalPhotoCount = selectedGroups.reduce((sum, g) => sum + g.photos.length, 0);
  const previewNames = labelTokens.slice(0, 3).join("、");
  const moreSuffix = labelTokens.length > 3 ? ` 等 ${labelTokens.length} 个时间分组` : "";
  const sourceLabel = `来自时间轴 · 已选「${previewNames}」${moreSuffix}（共 ${totalPhotoCount} 张照片）`;

  const firstGroup = selectedGroups[0];
  const firstBucket = buckets[0];
  let templateSample: OrganizeTemplateSample;
  if (firstBucket === UNKNOWN_GROUP_KEY || firstGroup.year === null) {
    templateSample = {
      category: "时间",
      tag: UNKNOWN_GROUP_LABEL,
      year: "",
      month: "",
    };
  } else if (firstBucket.startsWith("年份:")) {
    const yearStr = String(firstGroup.year);
    const monthStr =
      firstGroup.month !== null ? String(firstGroup.month).padStart(2, "0") : "01";
    templateSample = {
      category: "时间",
      tag: yearStr,
      year: yearStr,
      month: monthStr,
    };
  } else {
    const yearStr = String(firstGroup.year);
    const monthStr =
      firstGroup.month !== null ? String(firstGroup.month).padStart(2, "0") : "01";
    templateSample = {
      category: "时间",
      tag: `${yearStr}-${monthStr}`,
      year: yearStr,
      month: monthStr,
    };
  }

  return {
    selectedGroups,
    buckets,
    canAggregateByYear,
    totalPhotoCount,
    source: { kind: "time_buckets", buckets },
    sourceLabel,
    templateSample,
  };
}
