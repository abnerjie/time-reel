import type { OrganizeSource, PlaceSummary, PlacesOverview } from "@/types";
import type { OrganizeTemplateSample } from "@/utils/organize";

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

/** 从地名（如 `深圳市·南山区`、`香港·香港島`、`河北省·廊坊市`）提取省/市地区前缀 */
export function extractPlaceRegion(placeName: string): string {
  const trimmed = placeName.trim();
  if (!trimmed) return "其他地区";
  const sepIdx = trimmed.search(/[·/]/);
  const region = (sepIdx >= 0 ? trimmed.slice(0, sepIdx) : trimmed).trim();
  return region || "其他地区";
}

export interface PlaceRegionGroup {
  id: string;
  region: string;
  places: PlaceSummary[];
  totalPhotoCount: number;
}

/** 将已解析地点严格按省/市地区聚组（按地区总照片数倒序，组内保持原顺序） */
export function groupPlacesByRegion(places: readonly PlaceSummary[]): PlaceRegionGroup[] {
  if (places.length === 0) return [];
  const map = new Map<string, PlaceSummary[]>();
  for (const place of places) {
    const region = extractPlaceRegion(place.name);
    const list = map.get(region);
    if (list) list.push(place);
    else map.set(region, [place]);
  }
  const groups: PlaceRegionGroup[] = Array.from(map.entries()).map(([region, items]) => ({
    id: region,
    region,
    places: items,
    totalPhotoCount: items.reduce((sum, p) => sum + Math.max(0, p.photo_count), 0),
  }));
  groups.sort((a, b) => {
    if (b.totalPhotoCount !== a.totalPhotoCount) return b.totalPhotoCount - a.totalPhotoCount;
    return a.region.localeCompare(b.region, "zh-CN");
  });
  return groups;
}

/**
 * 构造地点页列表展示分区：
 * - 包含 ≥ 2 个地点的省/市各自独立成组（方便一键「全选本省/区」）；
 * - 只有 1 个地点的地区：若存在多地点地区则聚到末尾「其他地区」，否则全部合并平铺避免稀疏感。
 */
export function buildPlaceDisplaySections(places: readonly PlaceSummary[]): PlaceRegionGroup[] {
  const raw = groupPlacesByRegion(places);
  if (raw.length === 0) return [];

  const multi = raw.filter((g) => g.places.length >= 2);
  const singles = raw.filter((g) => g.places.length === 1);

  if (multi.length === 0) {
    return [
      {
        id: "__all__",
        region: "全部已解析地点",
        places: [...places],
        totalPhotoCount: places.reduce((sum, p) => sum + Math.max(0, p.photo_count), 0),
      },
    ];
  }

  if (singles.length === 0) return multi;

  const otherPlaces = singles.flatMap((g) => g.places);
  return [
    ...multi,
    {
      id: "__other__",
      region: "其他地区",
      places: otherPlaces,
      totalPhotoCount: otherPlaces.reduce((sum, p) => sum + Math.max(0, p.photo_count), 0),
    },
  ];
}

/** 切换单个地点卡片勾选状态（纯函数） */
export function togglePlaceSelection(selectedTagIds: readonly number[], tagId: number): number[] {
  if (selectedTagIds.includes(tagId)) {
    return selectedTagIds.filter((id) => id !== tagId);
  }
  return [...selectedTagIds, tagId];
}

/** 全选或取消勾选一组地点（如全选本省/地区、全选全部） */
export function togglePlaceGroupSelection(
  selectedTagIds: readonly number[],
  groupTagIds: readonly number[],
): number[] {
  if (groupTagIds.length === 0) return [...selectedTagIds];
  const prevSet = new Set(selectedTagIds);
  const allSelected = groupTagIds.every((id) => prevSet.has(id));
  if (allSelected) {
    const drop = new Set(groupTagIds);
    return selectedTagIds.filter((id) => !drop.has(id));
  }
  const next = [...selectedTagIds];
  for (const id of groupTagIds) {
    if (!prevSet.has(id)) next.push(id);
  }
  return next;
}

/** 获取地点总览中全部可导出的 tag_id（仅包含 photo_count > 0 的地点，含降级分组） */
export function listExportablePlaceTagIds(overview: PlacesOverview | null): number[] {
  if (!overview) return [];
  const ids = overview.places.filter((p) => p.photo_count > 0).map((p) => p.tag_id);
  if (overview.fallback && overview.fallback.photo_count > 0) {
    ids.push(overview.fallback.tag_id);
  }
  return ids;
}

export interface PlacesExportSelection {
  selectedPlaces: PlaceSummary[];
  tagIds: number[];
  estimatedPhotoCount: number;
  source: OrganizeSource;
  sourceLabel: string;
  templateSample: OrganizeTemplateSample;
}

/** 根据已勾选地点构造整理导出上下文与动态模板样例；无有效照片时返回 null */
export function buildPlacesExportSelection(
  overview: PlacesOverview | null,
  selectedTagIds: readonly number[],
): PlacesExportSelection | null {
  if (!overview || selectedTagIds.length === 0) return null;

  const lookup = new Map<number, PlaceSummary>();
  for (const p of overview.places) {
    if (p.photo_count > 0) lookup.set(p.tag_id, p);
  }
  if (overview.fallback && overview.fallback.photo_count > 0) {
    lookup.set(overview.fallback.tag_id, overview.fallback);
  }

  const seen = new Set<number>();
  const selectedPlaces: PlaceSummary[] = [];
  for (const id of selectedTagIds) {
    if (seen.has(id)) continue;
    const place = lookup.get(id);
    if (!place) continue;
    seen.add(id);
    selectedPlaces.push(place);
  }

  if (selectedPlaces.length === 0) return null;

  const tagIds = selectedPlaces.map((p) => p.tag_id);
  const estimatedPhotoCount = selectedPlaces.reduce((sum, p) => sum + p.photo_count, 0);
  const displayNames = selectedPlaces
    .slice(0, 3)
    .map((p) => (p.is_fallback ? "有坐标" : p.name))
    .join("、");
  const more = selectedPlaces.length > 3 ? ` 等 ${selectedPlaces.length} 个地点` : "";
  const sourceLabel = `来自地点 · 已选「${displayNames}」${more}（约 ${estimatedPhotoCount} 张，去重张数以预览为准）`;

  const first = selectedPlaces[0];
  const samplePlaceName = first.is_fallback ? "有坐标" : first.name;
  const templateSample: OrganizeTemplateSample = {
    category: "地点",
    tag: samplePlaceName,
    place: samplePlaceName,
  };

  return {
    selectedPlaces,
    tagIds,
    estimatedPhotoCount,
    source: { kind: "tag_ids", tag_ids: tagIds },
    sourceLabel,
    templateSample,
  };
}
