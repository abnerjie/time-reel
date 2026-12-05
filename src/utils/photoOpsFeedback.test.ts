import { describe, expect, it } from "vitest";
import {
  formatClipboardCopyFeedback,
  formatFavoriteFeedback,
  formatTransferFeedback,
  formatTrashFeedback,
} from "./photoOpsFeedback";

describe("photoOpsFeedback", () => {
  it("formats trash feedback for normal, missing-only, and partial failure cases", () => {
    const ok = formatTrashFeedback({
      trashed_count: 3,
      missing_cleaned_count: 0,
      removed_ids: [1, 2, 3],
      failed: [],
      thumb_cleanup_warnings: [],
    });
    expect(ok.kind).toBe("success");
    expect(ok.text).toContain("3 张照片移入系统回收站");

    const missingOnly = formatTrashFeedback({
      trashed_count: 0,
      missing_cleaned_count: 4,
      removed_ids: [10, 11, 12, 13],
      failed: [],
      thumb_cleanup_warnings: [],
    });
    expect(missingOnly.kind).toBe("notice");
    expect(missingOnly.text).toContain("4 条原文件已丢失的失效记录");

    const partialFail = formatTrashFeedback({
      trashed_count: 1,
      missing_cleaned_count: 1,
      removed_ids: [1, 2],
      failed: [
        {
          photo_id: 3,
          file_name: "locked.jpg",
          file_path: "D:\\locked.jpg",
          reason: "文件被占用",
        },
      ],
      thumb_cleanup_warnings: [],
    });
    expect(partialFail.kind).toBe("error");
    expect(partialFail.text).toContain("1 张失败");
    expect(partialFail.details?.[0]).toContain("locked.jpg：文件被占用");
  });

  it("formats transfer feedback with rename, skip, missing, and failure details", () => {
    const copyRes = formatTransferFeedback("copy", {
      succeeded: [
        { photo_id: 1, new_path: "D:\\out\\a (1).jpg", new_file_name: "a (1).jpg", renamed: true },
      ],
      skipped: [
        { photo_id: 2, file_name: "b.jpg", file_path: "D:\\b.jpg", reason: "同名已跳过" },
      ],
      missing: [
        { photo_id: 3, file_name: "gone.jpg", file_path: "D:\\gone.jpg", reason: "原文件已丢失" },
      ],
      failed: [],
    });
    expect(copyRes.kind).toBe("notice");
    expect(copyRes.text).toContain("已复制 1 张照片（其中 1 张自动重命名避免覆盖）");
    expect(copyRes.text).toContain("跳过 1 张");
    expect(copyRes.text).toContain("1 张原文件已丢失");

    const moveAllMissing = formatTransferFeedback("move", {
      succeeded: [],
      skipped: [],
      missing: [
        { photo_id: 9, file_name: "lost.jpg", file_path: "D:\\lost.jpg", reason: "原文件已丢失" },
      ],
      failed: [],
    });
    expect(moveAllMissing.kind).toBe("error");
    expect(moveAllMissing.text).toContain("1 张原文件已丢失");
  });

  it("formats clipboard copy and batch favorite feedback", () => {
    const clip = formatClipboardCopyFeedback({
      copied_count: 2,
      missing: [
        { photo_id: 5, file_name: "old.jpg", file_path: "D:\\old.jpg", reason: "原文件已丢失" },
      ],
    });
    expect(clip.kind).toBe("notice");
    expect(clip.text).toContain("已复制 2 个文件到剪贴板");
    expect(clip.text).toContain("跳过 1 个原文件已丢失");

    expect(formatFavoriteFeedback(5, true).text).toBe("已收藏 5 张照片");
    expect(formatFavoriteFeedback(2, false).text).toBe("已取消收藏 2 张照片");
  });
});
