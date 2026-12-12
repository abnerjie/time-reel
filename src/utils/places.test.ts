import { describe, expect, it } from "vitest";
import {
  buildPlaceDisplaySections,
  buildPlacesExportSelection,
  extractPlaceRegion,
  findSelectedPlace,
  formatPlaceDateSpan,
  groupPlacesByRegion,
  listExportablePlaceTagIds,
  togglePlaceGroupSelection,
  togglePlaceSelection,
} from "./places";
import type { PlaceSummary, PlacesOverview } from "@/types";

describe("formatPlaceDateSpan", () => {
  it("两端为空时返回 null", () => {
    expect(formatPlaceDateSpan(null, null)).toBeNull();
  });

  it("同一月份只展示单月", () => {
    const t1 = Math.floor(new Date(2024, 5, 2, 10, 0, 0).getTime() / 1000);
    const t2 = Math.floor(new Date(2024, 5, 28, 18, 0, 0).getTime() / 1000);
    expect(formatPlaceDateSpan(t1, t2)).toBe("2024年6月");
  });

  it("跨月时展示起止年月", () => {
    const t1 = Math.floor(new Date(2024, 5, 2, 10, 0, 0).getTime() / 1000);
    const t2 = Math.floor(new Date(2025, 0, 15, 18, 0, 0).getTime() / 1000);
    expect(formatPlaceDateSpan(t1, t2)).toBe("2024年6月 — 2025年1月");
  });
});

describe("findSelectedPlace", () => {
  const overview: PlacesOverview = {
    places: [
      {
        tag_id: 11,
        tag_name: "地点:香港·香港島",
        name: "香港·香港島",
        is_fallback: false,
        photo_count: 35,
        cover_thumb_path: "/thumbs/hk.jpg",
        earliest_taken_at: 1700000000,
        latest_taken_at: 1710000000,
      },
    ],
    fallback: {
      tag_id: 99,
      tag_name: "地点:有坐标",
      name: "有坐标",
      is_fallback: true,
      photo_count: 2,
      cover_thumb_path: null,
      earliest_taken_at: null,
      latest_taken_at: null,
    },
    gps_photo_count: 37,
    resolved_photo_count: 35,
  };

  it("能匹配已解析地点与降级分组", () => {
    expect(findSelectedPlace(overview, "11")?.name).toBe("香港·香港島");
    expect(findSelectedPlace(overview, "99")?.is_fallback).toBe(true);
  });

  it("无效或不存在的 tag 参数返回 null", () => {
    expect(findSelectedPlace(overview, null)).toBeNull();
    expect(findSelectedPlace(overview, "abc")).toBeNull();
    expect(findSelectedPlace(overview, "0")).toBeNull();
    expect(findSelectedPlace(overview, "404")).toBeNull();
    expect(findSelectedPlace(null, "11")).toBeNull();
  });
});

describe("places region grouping & multi-select export helpers", () => {
  const makePlace = (overrides: Partial<PlaceSummary>): PlaceSummary => ({
    tag_id: 1,
    tag_name: "地点:深圳市·南山区",
    name: "深圳市·南山区",
    is_fallback: false,
    photo_count: 10,
    cover_thumb_path: null,
    earliest_taken_at: null,
    latest_taken_at: null,
    ...overrides,
  });

  const richOverview: PlacesOverview = {
    places: [
      makePlace({ tag_id: 23, tag_name: "地点:香港·香港島", name: "香港·香港島", photo_count: 235 }),
      makePlace({ tag_id: 26, tag_name: "地点:香港·九龍", name: "香港·九龍", photo_count: 38 }),
      makePlace({ tag_id: 17, tag_name: "地点:深圳市·南山区", name: "深圳市·南山区", photo_count: 42 }),
      makePlace({ tag_id: 29, tag_name: "地点:深圳市·龙岗区", name: "深圳市·龙岗区", photo_count: 2 }),
      makePlace({ tag_id: 16, tag_name: "地点:河北省·廊坊市", name: "河北省·廊坊市", photo_count: 1 }),
      makePlace({ tag_id: 30, tag_name: "地点:空地点", name: "空地点", photo_count: 0 }),
    ],
    fallback: makePlace({
      tag_id: 99,
      tag_name: "地点:有坐标",
      name: "有坐标",
      is_fallback: true,
      photo_count: 3,
    }),
    gps_photo_count: 321,
    resolved_photo_count: 318,
  };

  it("按省/市前缀提取地区并构建展示分区（多地点省市独立成组，单地点聚入其他地区）", () => {
    expect(extractPlaceRegion("深圳市·南山区")).toBe("深圳市");
    expect(extractPlaceRegion("澳門")).toBe("澳門");
    expect(extractPlaceRegion("  ")).toBe("其他地区");

    const grouped = groupPlacesByRegion(richOverview.places);
    expect(grouped.map((g) => g.region)).toEqual(["香港", "深圳市", "河北省", "空地点"]);

    const sections = buildPlaceDisplaySections(richOverview.places);
    expect(sections.map((s) => s.region)).toEqual(["香港", "深圳市", "其他地区"]);
    expect(sections[0].places.map((p) => p.tag_id)).toEqual([23, 26]);
  });

  it("支持单选、全选本省/区、全选全部与导出样例计算，并屏蔽 0 照片与空选择", () => {
    let selected = togglePlaceSelection([], 17);
    expect(selected).toEqual([17]);
    selected = togglePlaceGroupSelection(selected, [23, 26]);
    expect(selected).toEqual([17, 23, 26]);
    // 再次切换香港整组则取消香港
    selected = togglePlaceGroupSelection(selected, [23, 26]);
    expect(selected).toEqual([17]);

    const exportable = listExportablePlaceTagIds(richOverview);
    expect(exportable).toEqual([23, 26, 17, 29, 16, 99]); // 排除了 photo_count === 0 的 tag_id 30

    const sel = buildPlacesExportSelection(richOverview, [17, 23, 30]);
    expect(sel?.tagIds).toEqual([17, 23]);
    expect(sel?.estimatedPhotoCount).toBe(277);
    expect(sel?.source).toEqual({ kind: "tag_ids", tag_ids: [17, 23] });
    expect(sel?.templateSample).toEqual({
      category: "地点",
      tag: "深圳市·南山区",
      place: "深圳市·南山区",
    });

    // 仅选降级组「有坐标」时，模板样例与后端目录 `地点/有坐标/` 对齐
    const fbSel = buildPlacesExportSelection(richOverview, [99]);
    expect(fbSel?.templateSample).toEqual({
      category: "地点",
      tag: "有坐标",
      place: "有坐标",
    });

    // 空选择或只选 0 照片项返回 null
    expect(buildPlacesExportSelection(richOverview, [])).toBeNull();
    expect(buildPlacesExportSelection(richOverview, [30])).toBeNull();
  });
});
