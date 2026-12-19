import { describe, expect, it } from "vitest";
import {
  buildOrganizeMixRuleHint,
  formatByteSize,
  formatConflictPreviewText,
  formatOrganizeReportFeedback,
  formatPreviewStats,
  formatSkipBreakdownItems,
  formatSkipBreakdownSummary,
  getOrganizeTemplatePresets,
  renderOrganizeDirPreview,
  renderOrganizeTemplatePreview,
  validateOrganizeTemplate,
} from "@/utils/organize";
import type { OrganizeExportReport, OrganizePreview } from "@/types";

function makePreview(overrides: Partial<OrganizePreview> = {}): OrganizePreview {
  return {
    target_root: "D:\\Exports",
    mode: "copy",
    template: "<分类>/<标签>/",
    conflict_policy: "rename",
    total_photos: 10,
    will_write_count: 7,
    will_rename_count: 2,
    will_overwrite_count: 0,
    conflict_count: 2,
    skipped_count: 3,
    skip_breakdown: {
      video: 1,
      decode_failed: 1,
      missing: 1,
      same_path: 0,
      conflict_skip: 0,
    },
    total_bytes: 15 * 1024 * 1024,
    folder_count: 3,
    folders: [],
    sample_items: [],
    ...overrides,
  };
}

describe("organize template validation & rendering", () => {
  it("validates presets and custom templates and rejects unsafe paths", () => {
    expect(validateOrganizeTemplate("<分类>/<标签>/").valid).toBe(true);
    expect(validateOrganizeTemplate("<年>/<月>/").valid).toBe(true);
    expect(validateOrganizeTemplate("<分类>/<标签>/<年>-<月>/").valid).toBe(true);
    expect(validateOrganizeTemplate("精选/<地点>/<相机>/<人物>").valid).toBe(true);

    expect(validateOrganizeTemplate("").valid).toBe(false);
    expect(validateOrganizeTemplate("/etc/passwd").valid).toBe(false);
    expect(validateOrganizeTemplate("C:\\Users\\export").valid).toBe(false);
    expect(validateOrganizeTemplate("../escape/<标签>").valid).toBe(false);
    expect(validateOrganizeTemplate("<分类>/<不存在>").valid).toBe(false);
    expect(validateOrganizeTemplate("<分类/<标签>").valid).toBe(false);
    expect(validateOrganizeTemplate("<分类>>").valid).toBe(false);
  });

  it("renders template preview with sanitization and missing date fallback", () => {
    expect(renderOrganizeTemplatePreview("<分类>/<标签>/<年>-<月>/")).toBe(
      "相机/Apple/2026-08/IMG_2048.HEIC",
    );
    expect(
      renderOrganizeTemplatePreview("<分类>/<标签>/<年>-<月>/", {
        category: "地点",
        tag: "香港:香港島?",
        year: "",
        month: "",
        fileName: "a.jpg",
      }),
    ).toBe("地点/香港_香港島_/未知时间/a.jpg");
    expect(renderOrganizeTemplatePreview("<分类>/<未知>")).toBe("");
  });
});

describe("organize preview & conflict formatting", () => {
  it("formats byte sizes cleanly", () => {
    expect(formatByteSize(0)).toBe("0 B");
    expect(formatByteSize(512)).toBe("512 B");
    expect(formatByteSize(1536)).toBe("1.50 KB");
    expect(formatByteSize(15 * 1024 * 1024)).toBe("15.0 MB");
    expect(formatByteSize(2.5 * 1024 * 1024 * 1024)).toBe("2.50 GB");
  });

  it("produces clear conflict preview texts for all 3 strategies", () => {
    expect(
      formatConflictPreviewText(makePreview({ conflict_count: 0 })),
    ).toContain("未检测到同名文件冲突");

    expect(
      formatConflictPreviewText(
        makePreview({ conflict_policy: "rename", conflict_count: 2, will_rename_count: 2 }),
      ),
    ).toContain("自动重命名");

    expect(
      formatConflictPreviewText(
        makePreview({ conflict_policy: "skip", conflict_count: 2 }),
      ),
    ).toContain("跳过同名");

    expect(
      formatConflictPreviewText(
        makePreview({
          conflict_policy: "overwrite",
          conflict_count: 2,
          will_overwrite_count: 2,
        }),
      ),
    ).toContain("原子替换");
  });

  it("formats preview summary stats and skip breakdowns", () => {
    const stats = formatPreviewStats(makePreview());
    expect(stats.headline).toContain("复制写入 7 张照片");
    expect(stats.sizeText).toBe("15.0 MB");
    expect(stats.skipReasons).toEqual([
      "视频文件 1 条",
      "解码失败/损坏 1 张",
      "原文件缺失 1 张",
    ]);

    const emptyStats = formatPreviewStats(
      makePreview({ will_write_count: 0, total_bytes: 0 }),
    );
    expect(emptyStats.headline).toContain("没有可写入的照片");
  });

  it("formats final organize report into top bar feedback", () => {
    const okReport: OrganizeExportReport = {
      status: "done",
      mode: "copy",
      target_root: "D:\\Exports",
      total: 5,
      succeeded: 5,
      renamed: 1,
      overwritten: 0,
      skipped: 0,
      failed: 0,
      written_bytes: 2 * 1024 * 1024,
      elapsed_ms: 120,
      failures: [],
    };
    const okFb = formatOrganizeReportFeedback(okReport);
    expect(okFb.kind).toBe("success");
    expect(okFb.text).toContain("成功 5 张（重命名 1）");

    const failReport: OrganizeExportReport = {
      ...okReport,
      mode: "move",
      succeeded: 3,
      failed: 2,
      failures: [
        {
          photo_id: 1,
          file_name: "a.jpg",
          file_path: "D:\\a.jpg",
          reason: "权限不足",
        },
      ],
    };
    const failFb = formatOrganizeReportFeedback(failReport);
    expect(failFb.kind).toBe("error");
    expect(failFb.details?.[0]).toContain("a.jpg：权限不足");
  });
});

describe("dynamic template presets & mixed dimension rule hints", () => {
  it("adapts preset hints to selected place / person / time dimension", () => {
    const placePresets = getOrganizeTemplatePresets({
      category: "地点",
      tag: "深圳市·南山区",
      place: "深圳市·南山区",
      year: "2026",
      month: "08",
    });
    expect(placePresets[0].hint).toBe("如 地点/深圳市·南山区/");
    expect(placePresets[2].hint).toBe("如 地点/深圳市·南山区/2026-08/");

    const personPresets = getOrganizeTemplatePresets({
      category: "人物",
      tag: "小明",
      person: "小明",
    });
    expect(personPresets[0].hint).toBe("如 人物/小明/");

    const timePresets = getOrganizeTemplatePresets({
      category: "时间",
      tag: "2026-05",
      year: "2026",
      month: "05",
    });
    expect(timePresets[0].hint).toBe("如 时间/2026-05/");
    expect(timePresets[1].hint).toBe("如 2026/05/");
    expect(renderOrganizeDirPreview("<分类>/<标签>/", { category: "时间", tag: "2026" })).toBe(
      "时间/2026/",
    );
  });

  it("produces cross-dimension priority hint when mixing place + person + time", () => {
    const hint = buildOrganizeMixRuleHint({
      categories: ["时间", "人物", "地点", "时间"],
      selectedItemCount: 3,
    });
    expect(hint).not.toBeNull();
    expect(hint?.kind).toBe("cross_dimension");
    expect(hint?.orderedCategories).toEqual(["地点", "人物", "时间"]);
    expect(hint?.title).toContain("1 个主分类目录");
    expect(hint?.description).toContain("地点 > 人物 > 时间");
    expect(hint?.description).toContain("不会同时进入多个文件夹");
  });

  it("produces single-dimension multi-select hint and returns null for single item or empty", () => {
    const peopleHint = buildOrganizeMixRuleHint({
      categories: ["人物"],
      selectedItemCount: 2,
    });
    expect(peopleHint?.kind).toBe("same_dimension_multi");
    expect(peopleHint?.description).toContain("合照");

    const timeHint = buildOrganizeMixRuleHint({
      categories: ["时间"],
      selectedItemCount: 3,
    });
    expect(timeHint?.kind).toBe("same_dimension_multi");
    expect(timeHint?.description).toContain("时间/2026-08/");

    expect(
      buildOrganizeMixRuleHint({ categories: ["地点"], selectedItemCount: 1 }),
    ).toBeNull();
    expect(buildOrganizeMixRuleHint({ categories: [], selectedItemCount: 0 })).toBeNull();
  });
});

describe("export skip reason breakdown & missing path guidance", () => {
  it("splits missing, permission_denied, conflict_skip, and video skip reasons clearly", () => {
    const items = formatSkipBreakdownItems({
      missing: 2,
      permission_denied: 1,
      conflict_skip: 3,
      video: 4,
      decode_failed: 0,
      same_path: 0,
    });
    expect(items.map((i) => i.label)).toEqual([
      "源文件缺失 2",
      "无权限 1",
      "同名冲突 3",
      "视频跳过 4",
    ]);
    expect(formatSkipBreakdownSummary({
      missing: 1,
      permission_denied: 0,
      conflict_skip: 2,
      video: 0,
      decode_failed: 0,
      same_path: 0,
    })).toBe("源文件缺失 1 / 同名冲突 2");
  });

  it("caps missing samples to 10 in preview stats and flags relocate hint", () => {
    const samples = Array.from({ length: 12 }, (_, idx) => ({
      photo_id: idx + 1,
      file_name: `m_${idx + 1}.jpg`,
      file_path: `D:\\Photos\\m_${idx + 1}.jpg`,
      reason: "源文件缺失",
    }));
    const stats = formatPreviewStats(
      makePreview({
        skip_breakdown: {
          video: 0,
          decode_failed: 0,
          missing: 12,
          permission_denied: 1,
          same_path: 0,
          conflict_skip: 0,
        },
        missing_samples: samples,
      }),
    );
    expect(stats.needsRelocateHint).toBe(true);
    expect(stats.missingCount).toBe(12);
    expect(stats.missingSamples).toHaveLength(10);
    expect(stats.skipItems.map((i) => i.label)).toEqual(["源文件缺失 12", "无权限 1"]);
  });

  it("includes skip breakdown and missing file path in final organize feedback", () => {
    const report: OrganizeExportReport = {
      status: "done",
      mode: "copy",
      target_root: "D:\\导出测试",
      total: 30,
      succeeded: 29,
      renamed: 0,
      overwritten: 0,
      skipped: 1,
      skip_breakdown: {
        video: 0,
        decode_failed: 0,
        missing: 1,
        permission_denied: 0,
        same_path: 0,
        conflict_skip: 0,
      },
      missing_samples: [
        {
          photo_id: 3,
          file_name: "2f2bb57d.jpg",
          file_path: "D:\\Photos\\2f2bb57d.jpg",
          reason: "源文件缺失",
        },
      ],
      failed: 0,
      written_bytes: 50 * 1024 * 1024,
      elapsed_ms: 420,
      failures: [],
    };
    const fb = formatOrganizeReportFeedback(report);
    expect(fb.kind).toBe("notice");
    expect(fb.text).toContain("成功 29 张");
    expect(fb.text).toContain("跳过 1 张（源文件缺失 1）");
    expect(fb.details?.[0]).toContain("D:\\Photos\\2f2bb57d.jpg");
  });
});
