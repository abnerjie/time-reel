import { describe, expect, it } from "vitest";
import {
  buildPreviewFailureGroups,
  buildPurgeOfflineConfirmCopy,
  buildRelocateResultGroups,
  canSubmitPurgeOfflineConfirm,
  computeHealthCardStats,
  countOfflinePhotos,
  formatAvailabilityReportFeedback,
  formatCacheBytesToMb,
  formatDecodeFailureDisplay,
  formatFailureItemsForCopy,
  formatFixedItemsForCopy,
  formatHealthHeadline,
  formatPurgeOfflineButtonLabel,
  formatPurgeOfflineResultFeedback,
  formatRelocateApplyFeedback,
  getFailureReasonMeta,
  getOfflineBadgeInfo,
  groupThumbFailuresByReason,
  isPhotoOffline,
  normalizeFailureReasonCode,
  PURGE_OFFLINE_CONFIRM_CHECKBOX_LABEL,
  shouldShowPurgeOfflineButton,
  truncatePathMiddle,
} from "@/utils/libraryHealth";
import type {
  LibraryAvailabilityReport,
  LibraryHealthSummary,
  PurgeOfflinePreview,
  PurgeOfflineResult,
  RelocateApplyReport,
  RelocatePreview,
  ResolveAmbiguousResult,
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
    scanned_roots: ["D:\\Photos"],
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

function makeApplyReport(
  overrides: Partial<RelocateApplyReport> = {},
): RelocateApplyReport {
  return {
    relocated_count: 0,
    ambiguous_count: 0,
    unfound_count: 0,
    marked_offline_count: 0,
    restored_online_count: 0,
    skipped_conflicts: 0,
    updated_ids: [],
    elapsed_ms: 60,
    samples: [],
    ambiguous_samples: [],
    unfound_samples: [],
    scanned_roots: ["D:\\Photos"],
    unreadable_roots: [],
    conflict_samples: [],
    restored_in_place_samples: [],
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

describe("failure reason mapping & normalization", () => {
  it("maps all required failure reason codes to clear Chinese labels", () => {
    expect(getFailureReasonMeta("missing_in_roots").label).toBe(
      "源文件在已注册库根中不存在",
    );
    expect(getFailureReasonMeta("ambiguous_candidates").label).toBe(
      "找到多个同哈希候选，需人工确认",
    );
    expect(getFailureReasonMeta("permission_denied").label).toBe("目录无读取权限");
    expect(getFailureReasonMeta("unregistered_root").label).toBe(
      "所在磁盘未注册为库根",
    );
    expect(getFailureReasonMeta("decode_failed").label).toBe("解码失败");
    expect(getFailureReasonMeta("path_conflict").label).toBe(
      "目标路径已被库中其他照片占用",
    );
    expect(getFailureReasonMeta("root_unreadable").label).toBe(
      "已注册库目录当前无法访问",
    );
  });

  it("falls back gracefully on legacy thumb kinds or raw Chinese text", () => {
    expect(normalizeFailureReasonCode("missing_source")).toBe("missing_in_roots");
    expect(normalizeFailureReasonCode("", "无权限读取源文件")).toBe("permission_denied");
    expect(normalizeFailureReasonCode(undefined, "原路径所在盘未注册")).toBe(
      "unregistered_root",
    );
    expect(normalizeFailureReasonCode(null, "图片解码异常")).toBe("decode_failed");
    expect(normalizeFailureReasonCode(null, null)).toBe("missing_in_roots");
  });
});

describe("relocate result grouping, counts, empty states & manual resolution", () => {
  it("groups fixed, restored-online, ambiguous, and categorized failures accurately", () => {
    const report = makeApplyReport({
      relocated_count: 2,
      ambiguous_count: 1,
      unfound_count: 3,
      marked_offline_count: 5,
      restored_online_count: 2,
      skipped_conflicts: 1,
      updated_ids: [1, 2],
      samples: [
        {
          photo_id: 1,
          old_path: "D:\\Photos\\IMG_0001.PNG",
          new_path: "D:\\Photos\\工作\\IMG_0001.PNG",
          old_file_name: "IMG_0001.PNG",
          new_file_name: "IMG_0001.PNG",
          content_hash: "h1",
          was_offline: true,
        },
        {
          photo_id: 2,
          old_path: "D:\\Photos\\IMG_0002.JPG",
          new_path: "D:\\Photos\\生活\\IMG_0002.JPG",
          old_file_name: "IMG_0002.JPG",
          new_file_name: "IMG_0002.JPG",
          content_hash: "h2",
          was_offline: false,
        },
      ],
      restored_in_place_samples: [
        {
          photo_id: 9,
          old_path: "D:\\Photos\\IMG_0009.JPG",
          new_path: "D:\\Photos\\IMG_0009.JPG",
          old_file_name: "IMG_0009.JPG",
          new_file_name: "IMG_0009.JPG",
          content_hash: "h9",
          was_offline: true,
        },
      ],
      ambiguous_samples: [
        {
          photo_id: 3,
          old_path: "D:\\Photos\\dup.jpg",
          file_name: "dup.jpg",
          content_hash: "h3",
          candidate_paths: ["D:\\Photos\\游玩\\dup.jpg", "D:\\Photos\\备份\\dup.jpg"],
        },
      ],
      unfound_samples: [
        {
          photo_id: 4,
          old_path: "D:\\Photos\\IMG_1475.PNG",
          file_name: "IMG_1475.PNG",
          file_size: 1200,
          content_hash: "h4",
          taken_at: null,
          reason_code: "missing_in_roots",
          reason: "源文件在已注册库根中不存在",
        },
        {
          photo_id: 5,
          old_path: "E:\\旧盘\\a.jpg",
          file_name: "a.jpg",
          file_size: 800,
          content_hash: "h5",
          taken_at: null,
          reason_code: "unregistered_root",
          reason: "所在磁盘未注册为库根",
        },
        {
          photo_id: 6,
          old_path: "D:\\Photos\\私密\\b.jpg",
          file_name: "b.jpg",
          file_size: 900,
          content_hash: "h6",
          taken_at: null,
          reason_code: "permission_denied",
          reason: "目录无读取权限",
        },
      ],
      conflict_samples: [
        {
          photo_id: 7,
          old_path: "D:\\Photos\\conflict.jpg",
          file_name: "conflict.jpg",
          file_size: 0,
          content_hash: "h7",
          taken_at: null,
          reason_code: "path_conflict",
          reason: "目标路径已被库中其他照片（#88）占用",
        },
      ],
    });

    const groups = buildRelocateResultGroups(report);
    expect(groups.fixedCount).toBe(2);
    expect(groups.fixedItems).toHaveLength(2);
    expect(groups.restoredOnlineCount).toBe(2);
    expect(groups.restoredViaRelocateCount).toBe(1);
    expect(groups.restoredInPlaceItems).toHaveLength(1);
    expect(groups.ambiguousCount).toBe(1);
    expect(groups.failedCount).toBe(5);
    expect(groups.hasFixed).toBe(true);
    expect(groups.hasRestoredOnline).toBe(true);
    expect(groups.hasAmbiguous).toBe(true);
    expect(groups.hasFailures).toBe(true);

    const groupCodes = groups.failureGroups.map((g) => g.code);
    expect(groupCodes).toContain("missing_in_roots");
    expect(groupCodes).toContain("unregistered_root");
    expect(groupCodes).toContain("permission_denied");
    expect(groupCodes).toContain("ambiguous_candidates");
    expect(groupCodes).toContain("path_conflict");

    // 人工确认多义条目后：自动移入已修复 & 已恢复在线，剩余待确认归 0，失败总数 -1
    const manualRes: ResolveAmbiguousResult = {
      status: "updated",
      photo_id: 3,
      old_path: "D:\\Photos\\dup.jpg",
      new_path: "D:\\Photos\\游玩\\dup.jpg",
      new_file_name: "dup.jpg",
      was_offline: true,
      conflict_photo_id: null,
      message: "已确认目标路径并恢复在线",
    };
    const afterManual = buildRelocateResultGroups(report, [manualRes]);
    expect(afterManual.fixedCount).toBe(3);
    expect(afterManual.fixedItems.some((i) => i.photo_id === 3 && i.source === "manual")).toBe(
      true,
    );
    expect(afterManual.restoredOnlineCount).toBe(3);
    expect(afterManual.ambiguousCount).toBe(0);
    expect(afterManual.ambiguousItems).toHaveLength(0);
    expect(afterManual.failedCount).toBe(4);
    expect(afterManual.hasAmbiguous).toBe(false);
  });

  it("handles clean empty-failure state so failure section stays hidden", () => {
    const cleanReport = makeApplyReport({
      relocated_count: 12,
      restored_online_count: 12,
      samples: [
        {
          photo_id: 1,
          old_path: "D:\\Photos\\a.jpg",
          new_path: "D:\\Photos\\读书\\a.jpg",
          old_file_name: "a.jpg",
          new_file_name: "a.jpg",
          content_hash: "h1",
          was_offline: true,
        },
      ],
    });
    const groups = buildRelocateResultGroups(cleanReport);
    expect(groups.hasFixed).toBe(true);
    expect(groups.hasRestoredOnline).toBe(true);
    expect(groups.hasAmbiguous).toBe(false);
    expect(groups.hasFailures).toBe(false);
    expect(groups.failedCount).toBe(0);
    expect(groups.failureGroups).toEqual([]);
  });

  it("handles 50 offline unfound items cleanly in grouped failure list", () => {
    const fifty = Array.from({ length: 50 }, (_, idx) => ({
      photo_id: idx + 1,
      old_path: `D:\\Photos\\历史相册\\2025年非常长的文件夹名称\\IMG_${String(idx + 1).padStart(4, "0")}.PNG`,
      file_name: `IMG_${String(idx + 1).padStart(4, "0")}.PNG`,
      file_size: 4096,
      content_hash: `hash_${idx + 1}`,
      taken_at: null,
      reason_code: idx < 45 ? "missing_in_roots" : "unregistered_root",
      reason:
        idx < 45 ? "源文件在已注册库根中不存在" : "所在磁盘未注册为库根",
    }));

    const report = makeApplyReport({
      unfound_count: 50,
      marked_offline_count: 50,
      unfound_samples: fifty,
    });
    const groups = buildRelocateResultGroups(report);
    expect(groups.failedCount).toBe(50);
    expect(groups.failureItems).toHaveLength(50);
    expect(groups.failureGroups).toHaveLength(2);
    expect(groups.failureGroups[0].code).toBe("missing_in_roots");
    expect(groups.failureGroups[0].count).toBe(45);
    expect(groups.failureGroups[1].code).toBe("unregistered_root");
    expect(groups.failureGroups[1].count).toBe(5);

    const copied = formatFailureItemsForCopy(groups.failureItems);
    expect(copied.split("\n")).toHaveLength(51);
    expect(copied).toContain("IMG_0050.PNG\t所在磁盘未注册为库根");
  });

  it("groups preview failures and thumb rebuild failures by standard reason", () => {
    const preview = makePreview({
      ambiguous_count: 1,
      unfound_count: 1,
      ambiguous_samples: [
        {
          photo_id: 10,
          old_path: "D:\\Photos\\x.jpg",
          file_name: "x.jpg",
          content_hash: "hx",
          candidate_paths: ["D:\\Photos\\a\\x.jpg", "D:\\Photos\\b\\x.jpg"],
        },
      ],
      unfound_samples: [
        {
          photo_id: 11,
          old_path: "D:\\Photos\\y.jpg",
          file_name: "y.jpg",
          file_size: 100,
          content_hash: "hy",
          taken_at: null,
          reason_code: "missing_in_roots",
          reason: "源文件在已注册库根中不存在",
        },
      ],
    });
    const previewGroups = buildPreviewFailureGroups(preview);
    expect(previewGroups).toHaveLength(2);

    const thumbGroups = groupThumbFailuresByReason([
      {
        photo_id: 1,
        file_name: "IMG_1475.PNG",
        file_path: "D:\\Photos\\IMG_1475.PNG",
        kind: "missing_source",
        reason: "源文件缺失，路径修复后可重建",
      },
      {
        photo_id: 2,
        file_name: "broken.png",
        file_path: "D:\\Photos\\broken.png",
        kind: "decode_failed",
        reason: "invalid png header",
      },
    ]);
    expect(thumbGroups.map((g) => g.code).sort()).toEqual([
      "decode_failed",
      "missing_in_roots",
    ]);
  });
});

describe("library health card stats, copy & path formatting", () => {
  it("derives card stats for summary, preview, and applied modes without ambiguous blanks", () => {
    const before = computeHealthCardStats(makeSummary(), null);
    expect(before.mode).toBe("summary");
    expect(before.totalPhotos).toBe(910);
    expect(before.onlineCount).toBe(740);
    expect(before.invalidCount).toBe(170);
    expect(before.hasPreview).toBe(false);
    expect(before.hasApplied).toBe(false);

    const afterPreview = computeHealthCardStats(makeSummary(), makePreview());
    expect(afterPreview.mode).toBe("preview");
    expect(afterPreview.fixableCount).toBe(115);
    expect(afterPreview.ambiguousCount).toBe(3);
    expect(afterPreview.unfoundCount).toBe(52);
    expect(afterPreview.hasPreview).toBe(true);

    const applyRep = makeApplyReport({
      relocated_count: 120,
      restored_online_count: 120,
      ambiguous_count: 0,
      unfound_count: 50,
      marked_offline_count: 50,
    });
    const afterApply = computeHealthCardStats(
      makeSummary({ online_count: 855, offline_count: 50, total_photos: 905 }),
      null,
      applyRep,
    );
    expect(afterApply.mode).toBe("applied");
    expect(afterApply.relocatedCount).toBe(120);
    expect(afterApply.restoredOnlineCount).toBe(120);
    expect(afterApply.ambiguousCount).toBe(0);
    expect(afterApply.failedCount).toBe(50);
    expect(afterApply.hasApplied).toBe(true);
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
    expect(previewHead.title).toContain("可自动修复 115 张");
    expect(previewHead.title).toContain("待人工确认 3 张");
    expect(previewHead.title).toContain("预计仍失败 52 张");

    const applyRep = makeApplyReport({
      relocated_count: 115,
      ambiguous_count: 3,
      unfound_count: 52,
      marked_offline_count: 55,
      restored_online_count: 115,
    });
    const appliedHead = formatHealthHeadline(makeSummary(), null, applyRep);
    expect(appliedHead.tone).toBe("warn");
    expect(appliedHead.title).toContain("已修复 115 张");
    expect(appliedHead.title).toContain("已恢复在线 115 张");
    expect(appliedHead.title).toContain("待人工确认 3 张");
    expect(appliedHead.title).toContain("仍失败 55 张");
  });

  it("formats availability feedback, apply feedback, truncated path & copy list", () => {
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

    const applyText = formatRelocateApplyFeedback(
      makeApplyReport({
        relocated_count: 120,
        restored_online_count: 120,
        unfound_count: 50,
        marked_offline_count: 50,
      }),
    );
    expect(applyText).toContain("已修复 120 张路径");
    expect(applyText).toContain("已恢复在线 120 张");
    expect(applyText).toContain("仍失败 50 张");

    const longPath =
      "D:\\Photos\\归档备份\\2025年上半年工作与旅行整理目录\\特别长的子目录名称\\IMG_1943.PNG";
    const truncated = truncatePathMiddle(longPath, 42);
    expect(truncated.length).toBeLessThanOrEqual(42);
    expect(truncated).toContain("…");
    expect(truncated.endsWith("IMG_1943.PNG")).toBe(true);

    const copyText = formatFixedItemsForCopy([
      {
        photo_id: 1,
        file_name: "IMG_1943.PNG",
        old_file_name: "IMG_1943.PNG",
        old_path: "D:\\Photos\\IMG_1943.PNG",
        new_path: "D:\\Photos\\工作\\IMG_1943.PNG",
        was_offline: true,
        source: "auto",
      },
    ]);
    expect(copyText).toContain("IMG_1943.PNG\tD:\\Photos\\IMG_1943.PNG\tD:\\Photos\\工作\\IMG_1943.PNG\t已修复·已恢复在线");
  });

  it("formats explicit decode_failed:<reason>, offline, and legacy pending states clearly", () => {
    const corrupt = formatDecodeFailureDisplay({
      decode_status: "failed",
      file_status: "ok",
      decode_error: "decode_failed:corrupt_or_unsupported_container",
    });
    expect(corrupt.label).toBe("解码失败：文件损坏或格式异常");
    expect(corrupt.detail).toContain("decode_failed:corrupt_or_unsupported_container");

    const offline = formatDecodeFailureDisplay({
      decode_status: "failed",
      file_status: "offline",
      decode_error: null,
    });
    expect(offline.label).toBe("文件离线 / 路径失效");

    const legacyPending = formatDecodeFailureDisplay({
      decode_status: "failed",
      file_status: "ok",
      decode_error: null,
    });
    expect(legacyPending.label).toBe("待恢复缩略图");

    const unsupported = formatDecodeFailureDisplay({
      decode_status: "unsupported",
      file_status: "ok",
    });
    expect(unsupported.label).toBe("暂不支持该格式");
  });
});

describe("purge offline photos helpers (button visibility, confirm copy, result feedback)", () => {
  it("shows purge button strictly when offline count N > 0 and hides when N = 0", () => {
    expect(shouldShowPurgeOfflineButton(50)).toBe(true);
    expect(shouldShowPurgeOfflineButton(1)).toBe(true);
    expect(shouldShowPurgeOfflineButton(0)).toBe(false);
    expect(shouldShowPurgeOfflineButton(-1)).toBe(false);
    expect(shouldShowPurgeOfflineButton(null)).toBe(false);
    expect(shouldShowPurgeOfflineButton(undefined)).toBe(false);
    expect(shouldShowPurgeOfflineButton(Number.NaN)).toBe(false);

    expect(formatPurgeOfflineButtonLabel(50)).toBe("清理离线条目（50）");
    expect(formatPurgeOfflineButtonLabel(3, false)).toBe("清理离线条目（3）");
    expect(formatPurgeOfflineButtonLabel(50, true)).toBe("清理离线条目中…");
  });

  it("builds confirmation modal copy with top 10 filenames, required checkbox text, and export hint", () => {
    const samples = Array.from({ length: 20 }, (_, idx) => ({
      photo_id: idx + 1,
      file_name: `IMG_${String(754 + idx).padStart(4, "0")}.HEIC`,
      old_path: `D:\\Photos\\IMG_${String(754 + idx).padStart(4, "0")}.HEIC`,
      decode_status: idx < 19 ? "failed" : "ok",
      reason_code: "missing_in_roots",
      reason: "源文件在已注册库根中不存在",
    }));
    const preview: PurgeOfflinePreview = {
      offline_count: 50,
      decode_failed_count: 49,
      cache_file_count: 12,
      cache_total_bytes: Math.round(2.5 * 1024 * 1024),
      samples,
    };

    const copy = buildPurgeOfflineConfirmCopy(preview, 50);
    expect(copy.count).toBe(50);
    expect(copy.previewSamples).toHaveLength(10);
    expect(copy.previewSamples[0].file_name).toBe("IMG_0754.HEIC");
    expect(copy.previewSamples[9].file_name).toBe("IMG_0763.HEIC");
    expect(copy.remainingCount).toBe(40);
    expect(copy.checkboxLabel).toBe(PURGE_OFFLINE_CONFIRM_CHECKBOX_LABEL);
    expect(copy.checkboxLabel).toBe("我知道这些记录会被删除，但磁盘上的原文件不会被删除");
    expect(copy.exportHint).toContain("可先导出离线清单");
    expect(copy.summary).toContain("50 条离线记录");
    expect(copy.summary).toContain("12 个应用缩略图缓存文件");
    expect(copy.summary).toContain("2.50 MB");
    expect(copy.confirmButtonLabel).toBe("确认清理（50 条）");

    // 确认按钮仅在预览就绪、N>0、已勾选且非执行中时可提交
    expect(
      canSubmitPurgeOfflineConfirm({
        preview,
        acknowledged: false,
        busy: false,
        loadingPreview: false,
      }),
    ).toBe(false);
    expect(
      canSubmitPurgeOfflineConfirm({
        preview,
        acknowledged: true,
        busy: true,
        loadingPreview: false,
      }),
    ).toBe(false);
    expect(
      canSubmitPurgeOfflineConfirm({
        preview,
        acknowledged: true,
        busy: false,
        loadingPreview: true,
      }),
    ).toBe(false);
    expect(
      canSubmitPurgeOfflineConfirm({
        preview: { ...preview, offline_count: 0, samples: [] },
        acknowledged: true,
        busy: false,
        loadingPreview: false,
      }),
    ).toBe(false);
    expect(
      canSubmitPurgeOfflineConfirm({
        preview,
        acknowledged: true,
        busy: false,
        loadingPreview: false,
      }),
    ).toBe(true);
  });

  it("formats purge result feedback with exact count and freed cache MB", () => {
    expect(formatCacheBytesToMb(0)).toBe("0.00");
    expect(formatCacheBytesToMb(1024 * 1024)).toBe("1.00");
    expect(formatCacheBytesToMb(3 * 1024 * 1024 + 512 * 1024)).toBe("3.50");

    const okResult: PurgeOfflineResult = {
      deleted_count: 50,
      deleted_cache_files: 12,
      freed_cache_bytes: Math.round(1.25 * 1024 * 1024),
      deleted_ids: [1, 2],
      failures: [],
    };
    expect(formatPurgeOfflineResultFeedback(okResult)).toBe(
      "已清理 50 条记录，释放缓存 1.25 MB",
    );

    const zeroCacheResult: PurgeOfflineResult = {
      deleted_count: 50,
      deleted_cache_files: 0,
      freed_cache_bytes: 0,
      deleted_ids: [1],
      failures: [],
    };
    expect(formatPurgeOfflineResultFeedback(zeroCacheResult)).toBe(
      "已清理 50 条记录，释放缓存 0.00 MB",
    );

    const withFailureResult: PurgeOfflineResult = {
      deleted_count: 3,
      deleted_cache_files: 2,
      freed_cache_bytes: 512 * 1024,
      deleted_ids: [1, 2, 3],
      failures: [
        {
          photo_id: 3,
          file_name: "locked.jpg",
          path: "C:\\thumbs\\locked_t2.jpg",
          reason: "文件被占用",
        },
      ],
    };
    const warnText = formatPurgeOfflineResultFeedback(withFailureResult);
    expect(warnText).toContain("已清理 3 条记录，释放缓存 0.50 MB");
    expect(warnText).toContain("1 个缓存文件清理失败");

    const emptyResult: PurgeOfflineResult = {
      deleted_count: 0,
      deleted_cache_files: 0,
      freed_cache_bytes: 0,
      deleted_ids: [],
      failures: [],
    };
    expect(formatPurgeOfflineResultFeedback(emptyResult)).toBe("当前没有需要清理的离线条目");
  });
});
