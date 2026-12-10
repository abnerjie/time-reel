import { describe, expect, it } from "vitest";
import {
  combineTaggedPhotos,
  filterTagsByQuery,
  formatTagListAutoTagSummary,
  isLongTagName,
  moveHighlightIndex,
  nextTagSortMode,
  sortTags,
  tagDotClass,
  tagRowClass,
} from "./tags";
import type { PhotoSummary, TagWithCount } from "@/types";

function makeTag(
  id: number,
  name: string,
  photo_count: number,
  kind: TagWithCount["kind"] = "auto",
): TagWithCount {
  return { id, name, kind, color: null, photo_count };
}

function makePhoto(id: number, taken_at: number | null): PhotoSummary {
  return {
    id,
    file_path: `/photos/${id}.jpg`,
    file_name: `${id}.jpg`,
    width: 1000,
    height: 800,
    taken_at,
    thumb_path: null,
    decode_status: "ok",
    is_favorite: false,
  };
}

describe("nextTagSortMode", () => {
  it("按 数量↓ -> 名称 A-Z -> 最近使用 循环切换", () => {
    expect(nextTagSortMode("count")).toBe("name");
    expect(nextTagSortMode("name")).toBe("recent");
    expect(nextTagSortMode("recent")).toBe("count");
  });
});

describe("filterTagsByQuery", () => {
  const sample = [
    makeTag(1, "日本旅行", 12, "custom"),
    makeTag(2, "Sony A7M4", 8, "auto"),
    makeTag(3, "2024 夏", 20, "auto"),
  ];

  it("支持不区分大小写和中文子串过滤且不改变计数", () => {
    expect(filterTagsByQuery(sample, "")).toHaveLength(3);
    expect(filterTagsByQuery(sample, "   ")).toHaveLength(3);
    const byEn = filterTagsByQuery(sample, "sony");
    expect(byEn.map((t) => t.id)).toEqual([2]);
    expect(byEn[0].photo_count).toBe(8);

    const byZh = filterTagsByQuery(sample, "旅行");
    expect(byZh.map((t) => t.id)).toEqual([1]);
    expect(byZh[0].photo_count).toBe(12);
  });
});

describe("sortTags", () => {
  const sample = [
    makeTag(1, "Beta", 5, "custom"),
    makeTag(2, "alpha", 12, "auto"),
    makeTag(3, "Gamma", 12, "auto"),
    makeTag(4, "北京", 3, "auto"),
  ];

  it("按数量降序排列", () => {
    const sorted = sortTags(sample, "count");
    expect(sorted.map((t) => t.id)).toEqual([2, 3, 1, 4]);
  });

  it("按名称 A-Z 排列（不区分大小写，支持中文拼音）", () => {
    const latin = [
      makeTag(1, "Beta", 5, "custom"),
      makeTag(2, "alpha", 12, "auto"),
      makeTag(3, "Gamma", 12, "auto"),
    ];
    expect(sortTags(latin, "name").map((t) => t.id)).toEqual([2, 1, 3]);

    const zh = [
      makeTag(10, "上海", 3, "auto"),
      makeTag(11, "北京", 8, "auto"),
      makeTag(12, "成都", 1, "auto"),
    ];
    expect(sortTags(zh, "name").map((t) => t.id)).toEqual([11, 12, 10]);
  });

  it("按最近使用时间降序排列，未使用过的退回按数量降序", () => {
    const sorted = sortTags(sample, "recent", { 4: 2000, 1: 3000 });
    expect(sorted.map((t) => t.id)).toEqual([1, 4, 2, 3]);
  });
});

describe("combineTaggedPhotos", () => {
  const p1 = makePhoto(1, 100);
  const p2 = makePhoto(2, 300);
  const p3 = makePhoto(3, 200);
  const p4 = makePhoto(4, null);

  it("与模式取多个标签列表的交集", () => {
    const res = combineTaggedPhotos(
      [
        [p2, p3, p1],
        [p3, p1, p4],
        [p1, p3],
      ],
      "and",
    );
    expect(res.map((p) => p.id)).toEqual([3, 1]);
  });

  it("或模式取并集去重并按拍摄时间倒序（无时间置后）", () => {
    const res = combineTaggedPhotos(
      [
        [p1, p4],
        [p2, p1, p3],
      ],
      "or",
    );
    expect(res.map((p) => p.id)).toEqual([2, 3, 1, 4]);
  });

  it("空列表安全返回空数组", () => {
    expect(combineTaggedPhotos([], "and")).toEqual([]);
    expect(combineTaggedPhotos([], "or")).toEqual([]);
  });
});

describe("moveHighlightIndex", () => {
  it("支持首尾循环与初始未高亮状态", () => {
    expect(moveHighlightIndex(-1, 1, 3)).toBe(0);
    expect(moveHighlightIndex(-1, -1, 3)).toBe(2);
    expect(moveHighlightIndex(0, 1, 3)).toBe(1);
    expect(moveHighlightIndex(2, 1, 3)).toBe(0);
    expect(moveHighlightIndex(0, -1, 3)).toBe(2);
    expect(moveHighlightIndex(0, 1, 0)).toBe(-1);
  });
});

describe("visual & formatting helpers", () => {
  it("判断超过 14 个字符的长标签名", () => {
    expect(isLongTagName("12345678901234")).toBe(false);
    expect(isLongTagName("123456789012345")).toBe(true);
    expect(isLongTagName("一二三四五六七八九十十一十二十三")).toBe(true);
  });

  it("格式化自动分类结果摘要", () => {
    expect(
      formatTagListAutoTagSummary({
        scanned: 50,
        tagged: 18,
        tags_created: 4,
        elapsed_ms: 90,
      }),
    ).toBe("新增 4 个标签 / 18 张照片");
  });

  it("区分 custom 金色圆点与 auto 细边框样式以及选中左侧竖条", () => {
    expect(tagDotClass("custom")).toContain("bg-gold");
    expect(tagRowClass("auto", false, false)).toContain("border-white/");
    expect(tagRowClass("custom", true, false)).toContain("border-l-gold");
    expect(tagRowClass("custom", true, false)).toContain("border-l-2");
  });
});
