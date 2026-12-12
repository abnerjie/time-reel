import { describe, expect, it } from "vitest";
import {
  classifyTag,
  collectionTagLabel,
  countCollectionTags,
  filterCollectionGroups,
  groupCollectionTags,
} from "@/utils/collections";
import type { TagWithCount } from "@/types";

let nextId = 1;
function tag(name: string, photo_count: number, kind = "auto"): TagWithCount {
  return { id: nextId++, name, kind, color: null, photo_count };
}

// 取自真实库的标签名
const REAL_TAGS: TagWithCount[] = [
  tag("年份:2026", 916),
  tag("年份:2025", 3),
  tag("2026-08", 430),
  tag("2026-11", 288),
  tag("地点:深圳市·南山区", 42),
  tag("地点:香港·香港島", 235),
  tag("人物:小明", 12, "custom"),
  tag("相机:Apple", 593),
  tag("相机:Canon", 1),
  tag("横向", 197),
  tag("竖向", 575),
  tag("广角", 599, "auto"),
  tag("截图", 146, "system"),
];

describe("classifyTag", () => {
  it("识别时间 / 地点 / 人物标签", () => {
    expect(classifyTag({ name: "年份:2026", kind: "auto" })).toBe("time");
    expect(classifyTag({ name: "2026-08", kind: "auto" })).toBe("time");
    expect(classifyTag({ name: "地点:香港·香港島", kind: "auto" })).toBe("place");
    expect(classifyTag({ name: "人物:小明", kind: "custom" })).toBe("person");
  });

  it("识别相机 / 方向 / 镜头 / 场景", () => {
    expect(classifyTag({ name: "相机:Apple", kind: "auto" })).toBe("camera");
    expect(classifyTag({ name: "横向", kind: "auto" })).toBe("orientation");
    expect(classifyTag({ name: "竖向", kind: "auto" })).toBe("orientation");
    expect(classifyTag({ name: "广角", kind: "auto" })).toBe("lens");
    expect(classifyTag({ name: "长焦", kind: "auto" })).toBe("lens");
    expect(classifyTag({ name: "截图", kind: "system" })).toBe("scene");
  });

  it("未知名称按 kind 归入「我的标签」或「其他」", () => {
    expect(classifyTag({ name: "旅行", kind: "custom" })).toBe("custom");
    expect(classifyTag({ name: "夜景", kind: "auto" })).toBe("other");
    // 不是纯年月格式的自定义标签不会被误判为时间
    expect(classifyTag({ name: "2026-08 旅行", kind: "custom" })).toBe("custom");
  });
});

describe("groupCollectionTags", () => {
  it("排除时间、地点、人物标签，其余按分类分组并保持固定顺序", () => {
    const groups = groupCollectionTags(REAL_TAGS);
    expect(groups.map((g) => g.id)).toEqual(["camera", "orientation", "lens", "scene"]);
    const names = groups.flatMap((g) => g.tags.map((t) => t.name));
    expect(names).toEqual(["相机:Apple", "相机:Canon", "竖向", "横向", "广角", "截图"]);
    expect(names.some((n) => n.startsWith("年份:") || n.startsWith("地点:") || n.startsWith("人物:"))).toBe(false);
    expect(names).not.toContain("2026-08");
  });

  it("组内按照片数降序，保留每个标签的照片数", () => {
    const orientation = groupCollectionTags(REAL_TAGS).find((g) => g.id === "orientation");
    expect(orientation?.tags.map((t) => [t.name, t.photo_count])).toEqual([
      ["竖向", 575],
      ["横向", 197],
    ]);
  });

  it("忽略照片数为 0 的标签，空分组不出现", () => {
    const groups = groupCollectionTags([tag("广角", 0), tag("横向", 3)]);
    expect(groups.map((g) => g.id)).toEqual(["orientation"]);
  });

  it("自定义标签与其他自动标签各自成组且排在末尾", () => {
    const groups = groupCollectionTags([
      tag("旅行", 5, "custom"),
      tag("夜景", 2, "auto"),
      tag("横向", 3),
    ]);
    expect(groups.map((g) => g.id)).toEqual(["orientation", "other", "custom"]);
  });

  it("只有时间 / 地点标签或无标签时返回空数组，且不修改入参", () => {
    expect(groupCollectionTags([])).toEqual([]);
    const input = [tag("年份:2026", 10), tag("地点:北京市·东城区", 4)];
    const snapshot = JSON.stringify(input);
    expect(groupCollectionTags(input)).toEqual([]);
    expect(JSON.stringify(input)).toBe(snapshot);
  });
});

describe("filterCollectionGroups / countCollectionTags / collectionTagLabel", () => {
  const groups = groupCollectionTags(REAL_TAGS);

  it("按关键字过滤并丢弃空分组（大小写不敏感）", () => {
    const filtered = filterCollectionGroups(groups, "apple");
    expect(filtered.map((g) => g.id)).toEqual(["camera"]);
    expect(filtered[0].tags.map((t) => t.name)).toEqual(["相机:Apple"]);
    expect(filterCollectionGroups(groups, "不存在")).toEqual([]);
    expect(filterCollectionGroups(groups, "  ")).toHaveLength(groups.length);
  });

  it("统计标签总数", () => {
    expect(countCollectionTags(groups)).toBe(6);
    expect(countCollectionTags([])).toBe(0);
  });

  it("相机标签展示时去掉前缀", () => {
    expect(collectionTagLabel({ name: "相机:Apple" })).toBe("Apple");
    expect(collectionTagLabel({ name: "横向" })).toBe("横向");
    expect(collectionTagLabel({ name: "相机:" })).toBe("相机:");
  });
});
