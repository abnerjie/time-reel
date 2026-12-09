import type { PlaceSummary, PlacesOverview } from "@/types";

function formatYearMonth(unixSec: number): string {
  const d = new Date(unixSec * 1000);
  const y = d.getFullYear();
  const m = d.getMonth() + 1;
  return `${y}年${m}月`;
}

/** 格式化地点的时间跨度（同月只显示单月，跨月显示起止） */
export function formatPlaceDateSpan(
  earliest: number | null,
  latest: number | null,
): string | null {
  if (earliest == null && latest == null) return null;
  if (earliest == null) return formatYearMonth(latest!);
  if (latest == null) return formatYearMonth(earliest);
  const start = formatYearMonth(earliest);
  const end = formatYearMonth(latest);
  return start === end ? start : `${start} — ${end}`;
}

/** 根据 URL 中的 tag 参数在地点总览中定位选中的地点（含降级分组） */
export function findSelectedPlace(
  overview: PlacesOverview | null,
  tagIdParam: string | null,
): PlaceSummary | null {
  if (!overview || !tagIdParam) return null;
  const tagId = Number(tagIdParam);
  if (!Number.isInteger(tagId) || tagId <= 0) return null;
  const found = overview.places.find((p) => p.tag_id === tagId);
  if (found) return found;
  if (overview.fallback && overview.fallback.tag_id === tagId) {
    return overview.fallback;
  }
  return null;
}
