import { describe, expect, it } from "vitest";
import {
  formatStaleThumbBadge,
  formatStaleThumbDetailText,
  formatStaleThumbPrompt,
  formatThumbRebuildFeedback,
  hasStaleThumbs,
} from "./thumbMaintenance";
import type { ThumbStaleSummary } from "@/types";

function makeSummary(overrides: Partial<ThumbStaleSummary> = {}): ThumbStaleSummary {
  return {
    total_checked: 816,
    stale_count: 0,
    rebuildable_count: 0,
    missing_source_count: 0,
    outdated_version_count: 0,
    undersized_count: 0,
    missing_cache_count: 0,
    ...overrides,
  };
}

describe("thumbMaintenance pure helpers", () => {
  it("陈旧数量为 0 或空时返回 null / false，不显示任何提示", () => {
    expect(hasStaleThumbs(null)).toBe(false);
    expect(hasStaleThumbs(undefined)).toBe(false);
    expect(hasStaleThumbs(makeSummary({ stale_count: 0 }))).toBe(false);

    expect(formatStaleThumbBadge(null)).toBeNull();
    expect(formatStaleThumbBadge(makeSummary({ stale_count: 0 }))).toBeNull();

    expect(formatStaleThumbPrompt(null)).toBeNull();
    expect(formatStaleThumbPrompt(makeSummary({ stale_count: 0 }))).toBeNull();
  });

  it("存在陈旧缩略图且全部源文件在线时返回陈旧数量文案", () => {
    const s = makeSummary({
      stale_count: 57,
      rebuildable_count: 57,
      missing_source_count: 0,
      outdated_version_count: 57,
    });
    expect(hasStaleThumbs(s)).toBe(true);
    expect(formatStaleThumbBadge(s)).toBe("57 张陈旧");
    expect(formatStaleThumbPrompt(s)).toBe("57 张缩略图陈旧，点击重建");
    expect(formatStaleThumbDetailText(s)).toContain("57 张缩略图陈旧");
  });

  it("存在 missing_source 时精确输出「N 张缩略图陈旧（其中 M 张源文件缺失，路径修复后可重建）」", () => {
    const s = makeSummary({
      stale_count: 57,
      rebuildable_count: 44,
      missing_source_count: 13,
      outdated_version_count: 57,
    });
    expect(formatStaleThumbBadge(s)).toBe("57 张陈旧（13 张缺失）");
    expect(formatStaleThumbPrompt(s)).toBe(
      "57 张缩略图陈旧（其中 13 张源文件缺失，路径修复后可重建）",
    );
    expect(formatStaleThumbDetailText(s)).toBe(
      "57 张缩略图陈旧（其中 13 张源文件缺失，路径修复后可重建）；当前可直接重建 44 张。",
    );

    const allMissing = makeSummary({
      stale_count: 13,
      rebuildable_count: 0,
      missing_source_count: 13,
    });
    expect(formatStaleThumbPrompt(allMissing)).toBe(
      "13 张缩略图陈旧（其中 13 张源文件缺失，路径修复后可重建）",
    );
    expect(formatStaleThumbDetailText(allMissing)).toContain("照片库健康检查");
  });

  it("格式化结构化重建结果（全部成功 / 部分 missing_source / 解码失败 / 无需重建）", () => {
    expect(
      formatThumbRebuildFeedback({
        rebuilt: 0,
        failed: 0,
        still_stale: 0,
        missing_source: 0,
      }),
    ).toEqual({
      kind: "notice",
      text: "缩略图均已达标，无需重建",
    });

    expect(
      formatThumbRebuildFeedback({
        rebuilt: 57,
        failed: 0,
        still_stale: 0,
        missing_source: 0,
        cleaned_old_files: 57,
      }),
    ).toEqual({
      kind: "success",
      text: "缩略图重建完成：已重建 57 张，已清理 57 个旧缓存",
    });

    const partial = formatThumbRebuildFeedback({
      rebuilt: 44,
      failed: 0,
      still_stale: 13,
      missing_source: 13,
      cleaned_old_files: 44,
    });
    expect(partial.kind).toBe("notice");
    expect(partial.text).toBe(
      "已重建 44 张 · 13 张缩略图陈旧（其中 13 张源文件缺失，路径修复后可重建）",
    );

    const failedOnly = formatThumbRebuildFeedback({
      rebuilt: 0,
      failed: 2,
      still_stale: 2,
      missing_source: 0,
    });
    expect(failedOnly.kind).toBe("error");
    expect(failedOnly.text).toContain("2 张重建失败");
  });
});
