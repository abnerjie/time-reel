import type { AutoTagReport, ScanProgress, ScanResult } from "@/types";

export interface ScanFeedback {
  kind: "success" | "notice" | "error";
  text: string;
}

/** 将 Tauri invoke 或运行时异常转为可读的错误文本 */
export function extractErrorMessage(err: unknown): string {
  if (typeof err === "string" && err.trim()) {
    return err.trim();
  }
  if (err instanceof Error && err.message.trim()) {
    return err.message.trim();
  }
  if (err && typeof err === "object" && "message" in err) {
    const msg = (err as { message?: unknown }).message;
    if (typeof msg === "string" && msg.trim()) {
      return msg.trim();
    }
  }
  return "导入过程中发生未知错误，请稍后重试";
}

/** 计算扫描进度百分比（0-100）；尚未统计出总数时返回 null */
export function formatProgressPercent(progress: ScanProgress | null): number | null {
  if (!progress || progress.total <= 0) {
    return null;
  }
  const ratio = Math.max(0, Math.min(1, progress.done / progress.total));
  return Math.round(ratio * 100);
}

/** 将扫描结果或错误状态格式化为用户可读反馈 */
export function formatScanFeedback(
  result: ScanResult | null,
  scanError: string | null,
): ScanFeedback | null {
  const errorText = scanError?.trim() || result?.error?.trim();
  if (errorText) {
    return { kind: "error", text: errorText };
  }
  if (!result) {
    return null;
  }

  if (result.imported > 0) {
    const parts: string[] = [`已导入 ${result.imported} 张新照片`];
    if ((result.suspected_moved ?? 0) > 0) {
      parts.push(`发现 ${result.suspected_moved} 张疑似已移动`);
    }
    if (result.skipped_duplicate > 0) {
      parts.push(`跳过 ${result.skipped_duplicate} 张重复`);
    }
    if (result.unsupported > 0) {
      parts.push(`${result.unsupported} 个暂不支持`);
    }
    if (result.failed > 0) {
      parts.push(`${result.failed} 个失败`);
    }
    if (result.notice?.trim()) {
      parts.push(result.notice.trim());
    }
    return { kind: "success", text: parts.join(" · ") };
  }

  if ((result.suspected_moved ?? 0) > 0) {
    return {
      kind: "notice",
      text:
        result.notice?.trim() ||
        `发现 ${result.suspected_moved} 张疑似已移动的照片（原路径已失效），请前往「设置 → 照片库健康检查」修复路径`,
    };
  }

  if (result.notice?.trim()) {
    return { kind: "notice", text: result.notice.trim() };
  }

  if (result.failed > 0) {
    return {
      kind: "error",
      text: `导入失败：${result.failed} 个图片文件无法解码`,
    };
  }

  if (result.unsupported > 0) {
    const parts: string[] = [`登记 ${result.unsupported} 个暂不支持的格式`];
    if (result.skipped_duplicate > 0) {
      parts.push(`跳过 ${result.skipped_duplicate} 张重复`);
    }
    return { kind: "notice", text: parts.join(" · ") };
  }

  if (result.skipped_duplicate > 0) {
    return {
      kind: "notice",
      text: `未发现新照片，已跳过 ${result.skipped_duplicate} 张重复照片`,
    };
  }

  return {
    kind: "notice",
    text: "该文件夹为空或未找到支持的图片文件",
  };
}

/** 将自动分类结果格式化为顶栏反馈文案（导入后后台触发时可合并展示新导入张数） */
export function formatAutoTagFeedback(
  report: AutoTagReport,
  importedCount?: number,
): ScanFeedback {
  const createdSuffix =
    report.tags_created > 0 ? `（新增 ${report.tags_created} 个标签）` : "";

  if (importedCount && importedCount > 0) {
    if (report.tagged > 0) {
      return {
        kind: "success",
        text: `已导入 ${importedCount} 张新照片 · 自动分类已为 ${report.tagged} 张打标签${createdSuffix}`,
      };
    }
    return {
      kind: "success",
      text: `已导入 ${importedCount} 张新照片 · 自动分类完成`,
    };
  }

  if (report.tagged > 0) {
    return {
      kind: "success",
      text: `自动分类完成：已为 ${report.tagged} 张照片打标签${createdSuffix}`,
    };
  }

  return {
    kind: "notice",
    text: `自动分类完成：已检查 ${report.scanned} 张照片，无新增标签`,
  };
}
