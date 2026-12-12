import { describe, expect, it } from "vitest";
import {
  extractErrorMessage,
  formatAutoTagFeedback,
  formatProgressPercent,
  formatScanFeedback,
} from "./importFeedback";
import type { ScanResult } from "@/types";

function makeResult(partial: Partial<ScanResult> = {}): ScanResult {
  return {
    imported: 0,
    skipped_duplicate: 0,
    unsupported: 0,
    failed: 0,
    elapsed_ms: 100,
    ...partial,
  };
}

describe("extractErrorMessage", () => {
  it("提取字符串错误与 Error 实例", () => {
    expect(extractErrorMessage("  没有权限读取该文件夹  ")).toBe("没有权限读取该文件夹");
    expect(extractErrorMessage(new Error("目录不存在"))).toBe("目录不存在");
    expect(extractErrorMessage({ message: "磁盘不可用" })).toBe("磁盘不可用");
    expect(extractErrorMessage(null)).toContain("未知错误");
  });
});

describe("formatProgressPercent", () => {
  it("正确计算百分比并处理总数为空的遍历阶段", () => {
    expect(formatProgressPercent(null)).toBeNull();
    expect(formatProgressPercent({ total: 0, done: 0, current: "正在扫描目录…" })).toBeNull();
    expect(formatProgressPercent({ total: 10, done: 5, current: "a.jpg" })).toBe(50);
    expect(formatProgressPercent({ total: 4, done: 6, current: "b.jpg" })).toBe(100);
  });
});

describe("formatScanFeedback", () => {
  it("无结果无错误时返回 null", () => {
    expect(formatScanFeedback(null, null)).toBeNull();
  });

  it("优先展示错误信息", () => {
    expect(formatScanFeedback(makeResult({ imported: 3 }), "无权限读取")).toEqual({
      kind: "error",
      text: "无权限读取",
    });
    expect(formatScanFeedback(makeResult({ error: "目录不存在" }), null)).toEqual({
      kind: "error",
      text: "目录不存在",
    });
  });

  it("成功导入时拼接重复、不支持与失败明细", () => {
    const fb = formatScanFeedback(
      makeResult({
        imported: 12,
        skipped_duplicate: 3,
        unsupported: 2,
        failed: 1,
      }),
      null,
    );
    expect(fb).toEqual({
      kind: "success",
      text: "已导入 12 张新照片 · 跳过 3 张重复 · 2 个暂不支持 · 1 个失败",
    });
  });

  it("空目录或全部重复时展示可读提示", () => {
    expect(
      formatScanFeedback(
        makeResult({
          notice: "该文件夹为空或未找到支持的图片文件（支持 JPG、PNG、WebP、TIFF、HEIC）",
        }),
        null,
      ),
    ).toEqual({
      kind: "notice",
      text: "该文件夹为空或未找到支持的图片文件（支持 JPG、PNG、WebP、TIFF、HEIC）",
    });

    expect(
      formatScanFeedback(makeResult({ skipped_duplicate: 8 }), null),
    ).toEqual({
      kind: "notice",
      text: "未发现新照片，已跳过 8 张重复照片",
    });
  });

  it("全部解码失败时返回 error", () => {
    expect(formatScanFeedback(makeResult({ failed: 4 }), null)).toEqual({
      kind: "error",
      text: "导入失败：4 个图片文件无法解码",
    });
  });

  it("扫描发现疑似移动的文件时明确提示而非静默当作重复", () => {
    const fb = formatScanFeedback(
      makeResult({ imported: 0, skipped_duplicate: 2, suspected_moved: 3 }),
      null,
    );
    expect(fb?.kind).toBe("notice");
    expect(fb?.text).toContain("3 张疑似已移动");
    expect(fb?.text).toContain("照片库健康检查");

    const mixed = formatScanFeedback(
      makeResult({ imported: 2, skipped_duplicate: 1, suspected_moved: 4 }),
      null,
    );
    expect(mixed?.kind).toBe("success");
    expect(mixed?.text).toContain("已导入 2 张新照片");
    expect(mixed?.text).toContain("发现 4 张疑似已移动");
  });
});

describe("formatAutoTagFeedback", () => {
  it("导入后自动分类完成时合并新导入张数与打标签数", () => {
    expect(
      formatAutoTagFeedback(
        { scanned: 20, tagged: 5, tags_created: 3, elapsed_ms: 120 },
        5,
      ),
    ).toEqual({
      kind: "success",
      text: "已导入 5 张新照片 · 自动分类已为 5 张打标签（新增 3 个标签）",
    });

    expect(
      formatAutoTagFeedback(
        { scanned: 20, tagged: 5, tags_created: 0, elapsed_ms: 80 },
        5,
      ),
    ).toEqual({
      kind: "success",
      text: "已导入 5 张新照片 · 自动分类已为 5 张打标签",
    });
  });

  it("手动或无新增导入时展示清晰的分类结果", () => {
    expect(
      formatAutoTagFeedback({
        scanned: 419,
        tagged: 128,
        tags_created: 9,
        elapsed_ms: 350,
      }),
    ).toEqual({
      kind: "success",
      text: "自动分类完成：已为 128 张照片打标签（新增 9 个标签）",
    });

    expect(
      formatAutoTagFeedback({
        scanned: 419,
        tagged: 0,
        tags_created: 0,
        elapsed_ms: 25,
      }),
    ).toEqual({
      kind: "notice",
      text: "自动分类完成：已检查 419 张照片，无新增标签",
    });
  });
});
