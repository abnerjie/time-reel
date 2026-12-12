import { describe, expect, it } from "vitest";
import { combineTaggedPhotos, isLongTagName, tagDotClass } from "./tags";
import type { PhotoSummary } from "@/types";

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

describe("visual & formatting helpers", () => {
  it("判断超过 14 个字符的长标签名", () => {
    expect(isLongTagName("12345678901234")).toBe(false);
    expect(isLongTagName("123456789012345")).toBe(true);
    expect(isLongTagName("一二三四五六七八九十十一十二十三")).toBe(true);
  });

  it("custom 标签使用金色圆点", () => {
    expect(tagDotClass("custom")).toContain("bg-gold");
  });
});
