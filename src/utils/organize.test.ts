import { describe, expect, it } from "vitest";
import {
  formatByteSize,
  formatConflictPreviewText,
  formatOrganizeReportFeedback,
  formatPreviewStats,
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
