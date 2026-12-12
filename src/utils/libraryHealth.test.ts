import { describe, expect, it } from "vitest";
import {
  computeHealthCardStats,
  countOfflinePhotos,
  formatAvailabilityReportFeedback,
  formatHealthHeadline,
  formatRelocateApplyFeedback,
  getOfflineBadgeInfo,
  isPhotoOffline,
} from "@/utils/libraryHealth";
import type {
  LibraryAvailabilityReport,
  LibraryHealthSummary,
  RelocateApplyReport,
  RelocatePreview,
} from "@/types";

function makeSummary(overrides: Partial<LibraryHealthSummary> = {}): LibraryHealthSummary {
  return {
    total_photos: 910,
    online_count: 740,
    offline_count: 170,
    last_verified_at: 1765500000,
    ...overrides,
  };
}

function makePreview(overrides: Partial<RelocatePreview> = {}): RelocatePreview {
  return {
    total_photos: 910,
    missing_count: 170,
    fixable_count: 115,
    ambiguous_count: 3,
    unfound_count: 52,
    scanned_roots: ["D:\\照片"],
    unreadable_roots: [],
    scanned_files: 1200,
    hashed_files: 140,
    elapsed_ms: 85,
    fixable_samples: [],
    ambiguous_samples: [],
    unfound_samples: [],
    ...overrides,
  };
}

describe("offline badge & counting predicates", () => {
  it("detects offline photos and defaults undefined/ok to online", () => {
    expect(isPhotoOffline({ file_status: "offline" })).toBe(true);
    expect(isPhotoOffline({ file_status: "OFFLINE" })).toBe(true);
    expect(isPhotoOffline({ file_status: "ok" })).toBe(false);
    expect(isPhotoOffline({})).toBe(false);
    expect(isPhotoOffline(null)).toBe(false);

    const badge = getOfflineBadgeInfo({ file_status: "offline" });
    expect(badge).not.toBeNull();
    expect(badge?.label).toBe("离线");
    expect(badge?.title).toContain("照片库健康检查");
    expect(getOfflineBadgeInfo({ file_status: "ok" })).toBeNull();
  });

  it("counts offline photos in a batch", () => {
    expect(
      countOfflinePhotos([
        { file_status: "ok" },
        { file_status: "offline" },
        {},
        { file_status: "offline" },
      ]),
    ).toBe(2);
  });
});

describe("library health card stats & copy", () => {
  it("derives card stats before and after dry-run preview", () => {
    const before = computeHealthCardStats(makeSummary(), null);
    expect(before).toEqual({
      totalPhotos: 910,
      onlineCount: 740,
      invalidCount: 170,
      fixableCount: null,
      ambiguousCount: null,
      unfoundCount: null,
      hasPreview: false,
    });

    const after = computeHealthCardStats(makeSummary(), makePreview());
    expect(after).toEqual({
      totalPhotos: 910,
      onlineCount: 740,
      invalidCount: 170,
      fixableCount: 115,
      ambiguousCount: 3,
      unfoundCount: 52,
      hasPreview: true,
    });
  });

  it("formats clear headlines for healthy, offline, preview, and applied states", () => {
    const healthy = formatHealthHeadline(
      makeSummary({ online_count: 910, offline_count: 0 }),
      null,
      null,
    );
    expect(healthy.tone).toBe("ok");
    expect(healthy.title).toContain("910 条照片原文件在线");

    const unverified = formatHealthHeadline(
      makeSummary({ online_count: 910, offline_count: 0, last_verified_at: null }),
      null,
      null,
    );
    expect(unverified.tone).toBe("info");
    expect(unverified.title).toContain("尚未校验路径");

    const previewHead = formatHealthHeadline(makeSummary(), makePreview(), null);
    expect(previewHead.tone).toBe("warn");
    expect(previewHead.title).toContain("170 条失效路径");
    expect(previewHead.title).toContain("可自动修复 115 条");
    expect(previewHead.title).toContain("待确认 3 条");
    expect(previewHead.title).toContain("找不到 52 条");
    expect(previewHead.subtitle).toContain("BLAKE3");

    const applyRep: RelocateApplyReport = {
      relocated_count: 115,
      ambiguous_count: 3,
      unfound_count: 52,
      marked_offline_count: 55,
      restored_online_count: 115,
      skipped_conflicts: 0,
      updated_ids: [1, 2],
      elapsed_ms: 120,
      samples: [],
      ambiguous_samples: [],
      unfound_samples: [],
    };
    const appliedHead = formatHealthHeadline(makeSummary(), null, applyRep);
    expect(appliedHead.tone).toBe("warn");
    expect(appliedHead.title).toContain("已重定位 115 条");
    expect(appliedHead.title).toContain("待确认 3 条");
    expect(appliedHead.title).toContain("找不到 52 条");
  });

  it("formats availability and apply feedback messages", () => {
    const avail: LibraryAvailabilityReport = {
      total_photos: 910,
      online_count: 740,
      offline_count: 170,
      newly_marked_offline: 170,
      newly_restored_online: 0,
      verified_at: 1765500000,
      elapsed_ms: 18,
    };
    expect(formatAvailabilityReportFeedback(avail)).toContain("170 条路径失效");
    expect(formatAvailabilityReportFeedback(avail)).toContain("新增离线 170 条");

    const cleanAvail: LibraryAvailabilityReport = {
      ...avail,
      online_count: 910,
      offline_count: 0,
      newly_marked_offline: 0,
      newly_restored_online: 5,
    };
    expect(formatAvailabilityReportFeedback(cleanAvail)).toContain("5 张照片已恢复在线");

    const applyText = formatRelocateApplyFeedback({
      relocated_count: 115,
      ambiguous_count: 0,
      unfound_count: 55,
      marked_offline_count: 55,
      restored_online_count: 115,
      skipped_conflicts: 0,
      updated_ids: [],
      elapsed_ms: 90,
      samples: [],
      ambiguous_samples: [],
      unfound_samples: [],
    });
    expect(applyText).toContain("成功修复 115 条路径");
    expect(applyText).toContain("找不到 55 条");
  });
});
