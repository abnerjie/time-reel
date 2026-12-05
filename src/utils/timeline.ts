import type { PhotoSummary } from "@/types";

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
