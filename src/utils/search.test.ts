import { describe, expect, it } from "vitest";
import type { PhotoSummary, SearchHit, TagWithCount } from "@/types";
import {
  applyRelaxHint,
  buildFilterChips,
  buildPreviewDictionary,
  formatMatchReason,
  groupSearchHitsByMonth,
  hasActiveSearchCriteria,
  previewParseSearchQuery,
  removeFilterChip,
  sortSearchHits,
} from "./search";

const FIXED_NOW = new Date(2026, 11, 12, 12, 0, 0); // 2026-12-12 12:00:00 local

function localSec(y: number, m: number, d: number, hh = 0, mm = 0, ss = 0): number {
  return Math.floor(new Date(y, m - 1, d, hh, mm, ss).getTime() / 1000);
}

const SAMPLE_TAGS: TagWithCount[] = [
  { id: 1, name: "地点:深圳市·南山区", kind: "auto", color: null, photo_count: 42 },
  { id: 2, name: "地点:深圳市·龙岗区", kind: "auto", color: null, photo_count: 2 },
  { id: 3, name: "地点:香港·香港島", kind: "auto", color: null, photo_count: 235 },
  { id: 4, name: "地点:香港·九龍", kind: "auto", color: null, photo_count: 38 },
  { id: 5, name: "地点:澳門·路氹填海區", kind: "auto", color: null, photo_count: 17 },
  { id: 6, name: "截图", kind: "system", color: null, photo_count: 146 },
  { id: 7, name: "广角", kind: "auto", color: null, photo_count: 599 },
  { id: 8, name: "旅行", kind: "custom", color: null, photo_count: 10 },
];

const SAMPLE_DICT = buildPreviewDictionary({
  tags: SAMPLE_TAGS,
  people: [{ person_id: 10, display_name: "林小雨" }],
  cameras: ["iPhone 17 Pro Max", "Canon EOS 5D Mark III", "Canon", "Apple"],
});

describe("previewParseSearchQuery (中文自然语言解析 >= 18 组用例)", () => {
  it("1. 绝对年月：2025年8月", () => {
    const res = previewParseSearchQuery("2025年8月", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("2025年8月");
    expect(res.filters.date_range?.start).toBe(localSec(2025, 8, 1, 0, 0, 0));
    expect(res.filters.date_range?.end).toBe(localSec(2025, 8, 31, 23, 59, 59));
    expect(res.semantic_text).toBeNull();
  });

  it("2. 中文数字年月：二零二五年八月", () => {
    const res = previewParseSearchQuery("二零二五年八月", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("2025年8月");
    expect(res.semantic_text).toBeNull();
  });

  it("3. 相对季节跨年：去年冬天（2026年视角 -> 2025-12-01 ~ 2026-02-28）", () => {
    const res = previewParseSearchQuery("去年冬天", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("去年冬天");
    expect(res.filters.date_range?.start).toBe(localSec(2025, 12, 1, 0, 0, 0));
    expect(res.filters.date_range?.end).toBe(localSec(2026, 2, 28, 23, 59, 59));
    expect(res.semantic_text).toBeNull();
  });

  it("4. 介词锚定地点：在深圳", () => {
    const res = previewParseSearchQuery("在深圳", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.places).toHaveLength(1);
    expect(res.filters.places[0].term).toBe("深圳");
    expect(res.filters.places[0].known_in_library).toBe(true);
    expect(res.filters.places[0].matched_tag_names).toContain("地点:深圳市·南山区");
    expect(res.filters.places[0].matched_tag_names).toContain("地点:深圳市·龙岗区");
  });

  it("5. 时间+地点+停用词剥离：2025年8月在深圳拍的照片", () => {
    const res = previewParseSearchQuery("2025年8月在深圳拍的照片", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("2025年8月");
    expect(res.filters.places[0]?.term).toBe("深圳");
    expect(res.semantic_text).toBeNull();
  });

  it("6. 无介词命中本库地名：香港", () => {
    const res = previewParseSearchQuery("香港", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.places).toHaveLength(1);
    expect(res.filters.places[0].term).toBe("香港");
    expect(res.filters.places[0].known_in_library).toBe(true);
    expect(res.filters.places[0].matched_tag_names).toContain("地点:香港·香港島");
  });

  it("7. 简繁归一命中：香港岛 & 澳门", () => {
    const hk = previewParseSearchQuery("香港岛", SAMPLE_DICT, FIXED_NOW);
    expect(hk.filters.places[0]?.known_in_library).toBe(true);
    const mo = previewParseSearchQuery("澳门", SAMPLE_DICT, FIXED_NOW);
    expect(mo.filters.places[0]?.known_in_library).toBe(true);
  });

  it("8. 相机品牌 + 方向属性：佳能 横向", () => {
    const res = previewParseSearchQuery("佳能 横向", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.camera?.query).toBe("Canon");
    expect(res.filters.orientation).toBe("landscape");
    expect(res.semantic_text).toBeNull();
  });

  it("9. 未命名/库外地点降级：去年冬天在东京的夜景", () => {
    const res = previewParseSearchQuery("去年冬天在东京的夜景", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("去年冬天");
    expect(res.filters.places).toHaveLength(1);
    expect(res.filters.places[0].term).toBe("东京");
    expect(res.filters.places[0].known_in_library).toBe(false);
    expect(res.semantic_text).toBe("夜景");
  });

  it("10. 亲属称谓未绑定引导：和我老婆的合照", () => {
    const res = previewParseSearchQuery("和我老婆的合照", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.min_faces).toBe(2);
    expect(res.unresolved_aliases).toEqual(["老婆"]);
    expect(res.filters.people).toHaveLength(0);
    expect(res.semantic_text).toBeNull();
  });

  it("11. 亲属称谓已绑定 + 本人交集：和我老婆的合照", () => {
    const boundDict = buildPreviewDictionary({
      tags: SAMPLE_TAGS,
      people: [
        { person_id: 1, display_name: "阿楠" },
        { person_id: 10, display_name: "林小雨" },
      ],
      aliases: [
        {
          alias: "我",
          person_id: 1,
          person_display_name: "阿楠",
          is_self: true,
          created_at: 1,
        },
        {
          alias: "老婆",
          person_id: 10,
          person_display_name: "林小雨",
          is_self: false,
          created_at: 1,
        },
      ],
    });
    const res = previewParseSearchQuery("和我老婆的合照", boundDict, FIXED_NOW);
    expect(res.filters.min_faces).toBe(2);
    expect(res.unresolved_aliases).toEqual([]);
    expect(res.filters.people.map((p) => p.person_id)).toEqual([1, 10]);
  });

  it("12. 纯视觉残余词剥离停用词：拍过的猫", () => {
    const res = previewParseSearchQuery("拍过的猫", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range).toBeNull();
    expect(res.filters.places).toHaveLength(0);
    expect(res.semantic_text).toBe("猫");
  });

  it("13. 场景词不误判为未知城市：在海边日落", () => {
    const res = previewParseSearchQuery("在海边日落", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.places).toHaveLength(0);
    expect(res.semantic_text).toBe("海边日落");
  });

  it("14. 收藏 + 竖向 + 系统标签：收藏 竖向 截图", () => {
    const res = previewParseSearchQuery("收藏 竖向 截图", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.is_favorite).toBe(true);
    expect(res.filters.orientation).toBe("portrait");
    expect(res.filters.tags.map((t) => t.name)).toContain("截图");
  });

  it("15. 相对时间：最近7天", () => {
    const res = previewParseSearchQuery("最近7天", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("最近7天");
    expect(res.filters.date_range?.start).toBe(localSec(2026, 12, 6, 0, 0, 0));
    expect(res.filters.date_range?.end).toBe(localSec(2026, 12, 12, 23, 59, 59));
  });

  it("16. 相对月份：上个月", () => {
    const res = previewParseSearchQuery("上个月", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("2026年11月");
    expect(res.filters.date_range?.start).toBe(localSec(2026, 11, 1, 0, 0, 0));
    expect(res.filters.date_range?.end).toBe(localSec(2026, 11, 30, 23, 59, 59));
  });

  it("17. ISO 具体日期：2025-08-15", () => {
    const res = previewParseSearchQuery("2025-08-15", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("2025年8月15日");
    expect(res.filters.date_range?.start).toBe(localSec(2025, 8, 15, 0, 0, 0));
    expect(res.filters.date_range?.end).toBe(localSec(2025, 8, 15, 23, 59, 59));
  });

  it("18. 组合：裸年份 + 已命名人物 + 自定义标签（2026年 林小雨 旅行）", () => {
    const res = previewParseSearchQuery("2026年 林小雨 旅行", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.date_range?.label).toBe("2026年");
    expect(res.filters.people[0]?.display_name).toBe("林小雨");
    expect(res.filters.tags[0]?.name).toBe("旅行");
    expect(res.semantic_text).toBeNull();
  });

  it("19. 具体机型 + 地点：iPhone 17 Pro Max 香港", () => {
    const res = previewParseSearchQuery("iPhone 17 Pro Max 香港", SAMPLE_DICT, FIXED_NOW);
    expect(res.filters.camera?.query).toBe("iPhone 17 Pro Max");
    expect(res.filters.places[0]?.term).toBe("香港");
  });
});

describe("filter chips & relax hints", () => {
  it("builds chips and removes individual chips immutably", () => {
    const parsed = previewParseSearchQuery("2025年8月 在深圳 佳能 横向 收藏 夜景", SAMPLE_DICT, FIXED_NOW);
    const chips = buildFilterChips(parsed.filters, parsed.semantic_text);
    const kinds = chips.map((c) => c.kind);
    expect(kinds).toEqual([
      "date",
      "place",
      "favorite",
      "orientation",
      "camera",
      "keyword",
    ]);

    // 删除地点芯片，原 filters 保持不变
    const placeChip = chips.find((c) => c.kind === "place")!;
    const afterPlace = removeFilterChip(parsed.filters, parsed.semantic_text, placeChip);
    expect(parsed.filters.places).toHaveLength(1);
    expect(afterPlace.filters.places).toHaveLength(0);
    expect(afterPlace.filters.date_range?.label).toBe("2025年8月");
    expect(afterPlace.semanticText).toBe("夜景");

    // 继续删除关键词芯片
    const kwChip = chips.find((c) => c.kind === "keyword")!;
    const afterKw = removeFilterChip(afterPlace.filters, afterPlace.semanticText, kwChip);
    expect(afterKw.semanticText).toBeNull();
    expect(hasActiveSearchCriteria(afterKw.filters, afterKw.semanticText)).toBe(true);
  });

  it("applies relax hint to remove unknown place or convert it to keyword", () => {
    const parsed = previewParseSearchQuery("去年冬天在东京的夜景", SAMPLE_DICT, FIXED_NOW);
    const removed = applyRelaxHint(
      parsed.filters,
      parsed.semantic_text,
      { kind: "place", key: "东京" },
      false,
    );
    expect(removed.filters.places).toHaveLength(0);
    expect(removed.semanticText).toBe("夜景");

    const converted = applyRelaxHint(
      parsed.filters,
      parsed.semantic_text,
      { kind: "place", key: "东京" },
      true,
    );
    expect(converted.filters.places).toHaveLength(0);
    expect(converted.semanticText).toBe("夜景 东京");
  });
});

describe("sorting, timeline grouping, and match reason formatting", () => {
  const makePhoto = (id: number, taken_at: number | null): PhotoSummary => ({
    id,
    file_path: `/p/${id}.jpg`,
    file_name: `P_${id}.jpg`,
    width: 4000,
    height: 3000,
    taken_at,
    thumb_path: null,
    decode_status: "ok",
    is_favorite: false,
  });

  const hits: SearchHit[] = [
    { photo: makePhoto(1, localSec(2025, 8, 10)), score: 0.9, match_reasons: [] },
    { photo: makePhoto(2, localSec(2026, 11, 5)), score: 0.5, match_reasons: [] },
    { photo: makePhoto(3, localSec(2026, 11, 20)), score: 0.7, match_reasons: [] },
    { photo: makePhoto(4, null), score: 0.8, match_reasons: [] },
  ];

  it("sorts by relevance when keyword exists, or taken_desc / taken_asc", () => {
    expect(sortSearchHits(hits, "relevance", true).map((h) => h.photo.id)).toEqual([1, 4, 3, 2]);
    expect(sortSearchHits(hits, "taken_desc", false).map((h) => h.photo.id)).toEqual([3, 2, 1, 4]);
    expect(sortSearchHits(hits, "taken_asc", false).map((h) => h.photo.id)).toEqual([1, 2, 3, 4]);
  });

  it("groups search hits by year and month reusing timeline utils", () => {
    const { groups, yearSections } = groupSearchHitsByMonth(hits);
    expect(groups.map((g) => g.key)).toEqual(["2026-11", "2025-08", "unknown"]);
    expect(groups[0].photos.map((p) => p.id)).toEqual([3, 2]);
    expect(yearSections.map((s) => s.year)).toEqual([2026, 2025, null]);
    expect(yearSections[0].totalCount).toBe(2);
  });

  it("formats match reasons into readable Chinese labels", () => {
    expect(formatMatchReason({ kind: "date_match", label: "2026年" })).toBe("时间命中：2026年");
    expect(formatMatchReason({ kind: "place_match", label: "深圳" })).toBe("地点命中：深圳");
    expect(
      formatMatchReason({ kind: "keyword_match", query: "火锅", channel: "fts5" }),
    ).toContain("FTS5");
    expect(
      formatMatchReason({
        kind: "semantic",
        score: 0.512,
        model_id: "cn-clip-rn50",
        model_version: 1,
        confidence: "high",
        low_confidence: false,
        rank: 1,
      }),
    ).toBe("画面语义：高匹配（最接近 #1 · 余弦 0.512 · cn-clip-rn50 v1）");
    expect(
      formatMatchReason({
        kind: "semantic",
        score: 0.43,
        model_id: "cn-clip-rn50",
        model_version: 1,
        confidence: "low",
        low_confidence: true,
        rank: 2,
      }),
    ).toBe("画面语义：低匹配·近似候选（最接近 #2 · 余弦 0.430 · cn-clip-rn50 v1）");
  });
});
