import { describe, expect, it } from "vitest";
import { findSelectedPlace, formatPlaceDateSpan } from "./places";
import type { PlacesOverview } from "@/types";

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
