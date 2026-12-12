import { describe, expect, it } from "vitest";
import type { PhotoSummary } from "@/types";
import {
  UNKNOWN_GROUP_KEY,
  UNKNOWN_GROUP_LABEL,
  buildTimelineExportSelection,
  getTimelineYearSelectionState,
  groupPhotosByMonth,
  groupTimelineByYear,
  resolveSelectedGroupKey,
  selectAllTimelineKeys,
  toggleTimelineMonthSelection,
  toggleTimelineYearSelection,
  type TimelineGroup,
} from "./timeline";

/** 按本地时区构造 unix 秒级时间戳，避免测试受运行环境时区差异影响 */
function localSec(
  year: number,
  month: number,
  day: number,
  hour = 12,
  minute = 0,
  second = 0,
): number {
  return Math.floor(
    new Date(year, month - 1, day, hour, minute, second).getTime() / 1000,
  );
}

function makePhoto(
  id: number,
  taken_at: number | null,
  overrides: Partial<PhotoSummary> = {},
): PhotoSummary {
  return {
    id,
    file_path: `/photos/img_${id}.jpg`,
    file_name: `img_${id}.jpg`,
    width: 4000,
    height: 3000,
    taken_at,
    thumb_path: `/thumbs/${id}.jpg`,
    decode_status: "ok",
    is_favorite: false,
    ...overrides,
  };
}

describe("groupPhotosByMonth", () => {
  it("空数组返回空分组", () => {
    expect(groupPhotosByMonth([])).toEqual([]);
  });

  it("按年月归类并按年月倒序排列", () => {
    const photos = [
      makePhoto(1, localSec(2026, 12, 5, 20, 0)),
      makePhoto(2, localSec(2026, 12, 1, 8, 30)),
      makePhoto(3, localSec(2026, 11, 28, 15, 0)),
      makePhoto(4, localSec(2026, 11, 2, 9, 0)),
    ];

    const groups = groupPhotosByMonth(photos);
    expect(groups.map((g) => g.key)).toEqual(["2026-12", "2026-11"]);
    expect(groups.map((g) => g.label)).toEqual(["2026 年 12 月", "2026 年 11 月"]);
    expect(groups[0].photos.map((p) => p.id)).toEqual([1, 2]);
    expect(groups[1].photos.map((p) => p.id)).toEqual([3, 4]);
    expect(groups[0].isYearStart).toBe(true);
    expect(groups[1].isYearStart).toBe(false);
  });

  it("跨年边界（12 月 31 日与次年 1 月 1 日）正确分组并标记 isYearStart", () => {
    const photos = [
      makePhoto(10, localSec(2026, 1, 1, 0, 0, 1)),
      makePhoto(9, localSec(2025, 12, 31, 23, 59, 59)),
      makePhoto(8, localSec(2025, 5, 10, 12, 0, 0)),
      makePhoto(7, localSec(2023, 2, 14, 18, 0, 0)),
    ];

    const groups = groupPhotosByMonth(photos);
    expect(groups.map((g) => ({ key: g.key, year: g.year, month: g.month, isYearStart: g.isYearStart }))).toEqual([
      { key: "2026-01", year: 2026, month: 1, isYearStart: true },
      { key: "2025-12", year: 2025, month: 12, isYearStart: true },
      { key: "2025-05", year: 2025, month: 5, isYearStart: false },
      { key: "2023-02", year: 2023, month: 2, isYearStart: true },
    ]);
  });

  it("单张照片正常生成单个分组", () => {
    const groups = groupPhotosByMonth([makePhoto(42, localSec(2026, 7, 19))]);
    expect(groups).toHaveLength(1);
    expect(groups[0]).toMatchObject({
      key: "2026-07",
      year: 2026,
      month: 7,
      label: "2026 年 7 月",
      isYearStart: true,
    });
    expect(groups[0].photos.map((p) => p.id)).toEqual([42]);
  });

  it("taken_at 为 null 的照片不丢失且固定排在末尾未知时间组", () => {
    const photos = [
      makePhoto(1, null),
      makePhoto(2, localSec(2026, 10, 1)),
      makePhoto(3, null),
      makePhoto(4, localSec(2026, 9, 15)),
    ];

    const groups = groupPhotosByMonth(photos);
    expect(groups.map((g) => g.key)).toEqual(["2026-10", "2026-09", UNKNOWN_GROUP_KEY]);
    const unknown = groups[2];
    expect(unknown.label).toBe(UNKNOWN_GROUP_LABEL);
    expect(unknown.year).toBeNull();
    expect(unknown.month).toBeNull();
    expect(unknown.isYearStart).toBe(false);
    expect(unknown.photos.map((p) => p.id)).toEqual([3, 1]);
  });

  it("全部照片 taken_at 为 null 时仅返回未知时间分组", () => {
    const groups = groupPhotosByMonth([makePhoto(1, null), makePhoto(5, null)]);
    expect(groups).toHaveLength(1);
    expect(groups[0].key).toBe(UNKNOWN_GROUP_KEY);
    expect(groups[0].photos.map((p) => p.id)).toEqual([5, 1]);
  });

  it("乱序输入能聚拢同月且组内按 taken_at DESC, id DESC 排序，不修改原数组", () => {
    const sameTs = localSec(2026, 8, 10, 10, 0, 0);
    const input = [
      makePhoto(1, localSec(2026, 8, 1)),
      makePhoto(2, localSec(2026, 12, 3)),
      makePhoto(3, sameTs),
      makePhoto(5, sameTs),
      makePhoto(4, localSec(2026, 8, 20)),
    ];
    const snapshot = [...input];

    const groups = groupPhotosByMonth(input);
    expect(input).toEqual(snapshot);
    expect(groups.map((g) => g.key)).toEqual(["2026-12", "2026-08"]);
    expect(groups[1].photos.map((p) => p.id)).toEqual([4, 5, 3, 1]);
  });

  it("兼容异常时间戳（NaN/Infinity/越界）及 unsupported/failed 解码状态照片", () => {
    const photos = [
      makePhoto(1, 0),
      makePhoto(2, Number.NaN, { decode_status: "unsupported", thumb_path: null }),
      makePhoto(3, Number.POSITIVE_INFINITY, { decode_status: "failed", thumb_path: null }),
      makePhoto(4, 1e16),
      makePhoto(5, localSec(2026, 3, 8), { decode_status: "unsupported", thumb_path: null }),
    ];

    const groups = groupPhotosByMonth(photos);
    const totalCount = groups.reduce((acc, g) => acc + g.photos.length, 0);
    expect(totalCount).toBe(5);
    expect(groups[0].key).toBe("2026-03");
    expect(groups[0].photos[0].id).toBe(5);
    // taken_at === 0 归入有效时间组（1970 或 1969，取决于本地时区）
    expect(groups[1].year).not.toBeNull();
    expect(groups[1].photos[0].id).toBe(1);
    // 非法数值归入未知时间组
    expect(groups[2].key).toBe(UNKNOWN_GROUP_KEY);
    expect(groups[2].photos.map((p) => p.id)).toEqual([4, 3, 2]);
  });
});

describe("resolveSelectedGroupKey", () => {
  it("空分组返回 null", () => {
    expect(resolveSelectedGroupKey([], null)).toBeNull();
    expect(resolveSelectedGroupKey([], "2026-11")).toBeNull();
  });

  it("未指定或无效 preferredKey 时默认选中最新月份（首项）", () => {
    const groups = groupPhotosByMonth([
      makePhoto(1, localSec(2026, 12, 1)),
      makePhoto(2, localSec(2026, 11, 20)),
      makePhoto(3, null),
    ]);

    expect(resolveSelectedGroupKey(groups, null)).toBe("2026-12");
    expect(resolveSelectedGroupKey(groups, "1999-01")).toBe("2026-12");
  });

  it("存在有效 preferredKey 时保持当前选择（含未知时间组）", () => {
    const groups = groupPhotosByMonth([
      makePhoto(1, localSec(2026, 12, 1)),
      makePhoto(2, localSec(2026, 11, 20)),
      makePhoto(3, null),
    ]);

    expect(resolveSelectedGroupKey(groups, "2026-11")).toBe("2026-11");
    expect(resolveSelectedGroupKey(groups, UNKNOWN_GROUP_KEY)).toBe(UNKNOWN_GROUP_KEY);
  });

  it("只有一个月或全部为未知时间时均正确默认选中唯一分组", () => {
    const singleMonth = groupPhotosByMonth([makePhoto(1, localSec(2026, 11, 15))]);
    expect(resolveSelectedGroupKey(singleMonth, null)).toBe("2026-11");

    const unknownOnly = groupPhotosByMonth([makePhoto(1, null), makePhoto(2, null)]);
    expect(resolveSelectedGroupKey(unknownOnly, null)).toBe(UNKNOWN_GROUP_KEY);
  });

  it("存在 0 张照片的分组时不崩溃：默认跳过空组选首非空组，全空时回退首项", () => {
    const emptyMonth: TimelineGroup = {
      key: "2026-12",
      year: 2026,
      month: 12,
      label: "2026 年 12 月",
      isYearStart: true,
      photos: [],
    };
    const nonEmptyMonth: TimelineGroup = {
      key: "2026-11",
      year: 2026,
      month: 11,
      label: "2026 年 11 月",
      isYearStart: false,
      photos: [makePhoto(1, localSec(2026, 11, 2))],
    };

    expect(resolveSelectedGroupKey([emptyMonth, nonEmptyMonth], null)).toBe("2026-11");
    expect(resolveSelectedGroupKey([emptyMonth, nonEmptyMonth], "2026-12")).toBe("2026-12");
    expect(resolveSelectedGroupKey([emptyMonth], null)).toBe("2026-12");
  });
});

describe("groupTimelineByYear", () => {
  it("空数组返回空数组", () => {
    expect(groupTimelineByYear([])).toEqual([]);
  });

  it("将同年份月份聚拢并累计总数，未知时间独立成段", () => {
    const groups = groupPhotosByMonth([
      makePhoto(1, localSec(2026, 12, 1)),
      makePhoto(2, localSec(2026, 11, 15)),
      makePhoto(3, localSec(2026, 11, 2)),
      makePhoto(4, localSec(2025, 8, 9)),
      makePhoto(5, null),
      makePhoto(6, null),
    ]);

    const sections = groupTimelineByYear(groups);
    expect(
      sections.map((s) => ({
        year: s.year,
        keys: s.months.map((m) => m.key),
        totalCount: s.totalCount,
      })),
    ).toEqual([
      { year: 2026, keys: ["2026-12", "2026-11"], totalCount: 3 },
      { year: 2025, keys: ["2025-08"], totalCount: 1 },
      { year: null, keys: [UNKNOWN_GROUP_KEY], totalCount: 2 },
    ]);
  });
});

describe("timeline export selection helpers", () => {
  const groups = groupPhotosByMonth([
    makePhoto(1, localSec(2026, 12, 1)),
    makePhoto(2, localSec(2026, 11, 15)),
    makePhoto(3, localSec(2026, 11, 2)),
    makePhoto(4, localSec(2025, 8, 9)),
    makePhoto(5, null),
  ]);
  const sections = groupTimelineByYear(groups);

  it("支持单月勾选、整年勾选/半选状态与全选计算", () => {
    let selected: string[] = [];
    selected = toggleTimelineMonthSelection(selected, "2026-12");
    expect(selected).toEqual(["2026-12"]);
    expect(getTimelineYearSelectionState(selected, sections[0])).toBe("partial");

    // 点击整年复选框：补全该年剩余月份
    selected = toggleTimelineYearSelection(selected, sections[0]);
    expect(selected).toEqual(["2026-12", "2026-11"]);
    expect(getTimelineYearSelectionState(selected, sections[0])).toBe("all");

    // 再次点击整年复选框：取消该年全部月份
    selected = toggleTimelineYearSelection(selected, sections[0]);
    expect(selected).toEqual([]);
    expect(getTimelineYearSelectionState(selected, sections[0])).toBe("none");

    expect(selectAllTimelineKeys(groups)).toEqual([
      "2026-12",
      "2026-11",
      "2025-08",
      UNKNOWN_GROUP_KEY,
    ]);
  });

  it("按月 / 整年合并两种粒度生成 TimeBuckets 与动态模板样例", () => {
    // 单月选择
    const single = buildTimelineExportSelection(groups, ["2026-11"], "month");
    expect(single?.source).toEqual({ kind: "time_buckets", buckets: ["2026-11"] });
    expect(single?.totalPhotoCount).toBe(2);
    expect(single?.canAggregateByYear).toBe(false);
    expect(single?.templateSample).toEqual({
      category: "时间",
      tag: "2026-11",
      year: "2026",
      month: "11",
    });

    // 整年全选（2026 下 2 个月）+ 未知时间
    const fullYearByMonth = buildTimelineExportSelection(
      groups,
      ["2026-12", "2026-11", UNKNOWN_GROUP_KEY],
      "month",
    );
    expect(fullYearByMonth?.canAggregateByYear).toBe(true);
    expect(fullYearByMonth?.buckets).toEqual(["2026-12", "2026-11", UNKNOWN_GROUP_KEY]);
    expect(fullYearByMonth?.totalPhotoCount).toBe(4);

    const fullYearMerged = buildTimelineExportSelection(
      groups,
      ["2026-12", "2026-11", UNKNOWN_GROUP_KEY],
      "year",
    );
    expect(fullYearMerged?.buckets).toEqual(["年份:2026", UNKNOWN_GROUP_KEY]);
    expect(fullYearMerged?.templateSample).toEqual({
      category: "时间",
      tag: "2026",
      year: "2026",
      month: "12",
    });

    // 仅选未知时间
    const unknownOnly = buildTimelineExportSelection(groups, [UNKNOWN_GROUP_KEY], "month");
    expect(unknownOnly?.templateSample).toEqual({
      category: "时间",
      tag: UNKNOWN_GROUP_LABEL,
      year: "",
      month: "",
    });

    // 空选择或无照片不产生空导出
    expect(buildTimelineExportSelection(groups, [])).toBeNull();
    expect(buildTimelineExportSelection([], ["2026-11"])).toBeNull();
  });
});
