import type {
  ConflictPolicy,
  OrganizeExportReport,
  OrganizeMode,
  OrganizePreview,
} from "@/types";
import type { OpFeedback } from "@/utils/photoOpsFeedback";

export interface OrganizeTemplatePreset {
  id: string;
  label: string;
  template: string;
  hint: string;
}

/** 精选目录结构模板（与后端 `src-tauri/src/organize.rs` 占位符完全对齐） */
export const ORGANIZE_TEMPLATE_PRESETS: readonly OrganizeTemplatePreset[] = [
  {
    id: "category_tag",
    label: "按分类与标签",
    template: "<分类>/<标签>/",
    hint: "如 相机/Apple/、场景/截图/",
  },
  {
    id: "year_month",
    label: "按拍摄年月",
    template: "<年>/<月>/",
    hint: "如 2026/08/、2025/12/",
  },
  {
    id: "category_tag_ym",
    label: "分类标签 + 年月",
    template: "<分类>/<标签>/<年>-<月>/",
    hint: "如 相机/Apple/2026-08/",
  },
] as const;

export const ORGANIZE_PLACEHOLDERS: readonly string[] = [
  "<分类>",
  "<标签>",
  "<年>",
  "<月>",
  "<相机>",
  "<地点>",
  "<人物>",
] as const;

const ALLOWED_TOKENS = new Set(["分类", "标签", "年", "月", "相机", "地点", "人物"]);

export interface OrganizeTemplateSample {
  category?: string;
  tag?: string;
  year?: string;
  month?: string;
  camera?: string;
  place?: string;
  person?: string;
  fileName?: string;
}

const DEFAULT_SAMPLE: Required<OrganizeTemplateSample> = {
  category: "相机",
  tag: "Apple",
  year: "2026",
  month: "08",
  camera: "Apple",
  place: "香港·香港島",
  person: "家人",
  fileName: "IMG_2048.HEIC",
};

const WINDOWS_RESERVED_RE = /^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)/i;

function sanitizeSegment(raw: string): string {
  const cleaned = raw
    .replace(/[\\/:*?"<>|\u0000-\u001f]/g, "_")
    .trim()
    .replace(/\.+$/, "")
    .trim();
  if (!cleaned || cleaned === "." || cleaned === "..") {
    return "未命名";
  }
  const truncated = [...cleaned].slice(0, 80).join("").replace(/\.+$/, "").trim();
  if (!truncated || truncated === "." || truncated === "..") {
    return "未命名";
  }
  return WINDOWS_RESERVED_RE.test(truncated) ? `${truncated}_` : truncated;
}

/** 校验目录结构模板语法（与后端 `validate_template` 规则一致） */
export function validateOrganizeTemplate(template: string): { valid: boolean; error?: string } {
  const raw = template.trim();
  if (!raw) {
    return { valid: false, error: "目录结构模板不能为空" };
  }
  if (raw.startsWith("/") || raw.startsWith("\\") || /^[A-Za-z]:/.test(raw)) {
    return { valid: false, error: "模板只能填写相对子目录，不能以根目录或盘符开头" };
  }

  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i];
    if (ch === "<") {
      const close = raw.indexOf(">", i + 1);
      const nextOpen = raw.indexOf("<", i + 1);
      if (close === -1 || (nextOpen !== -1 && nextOpen < close)) {
        return { valid: false, error: "模板中存在未闭合或嵌套的 `<` 占位符" };
      }
      const token = raw.slice(i + 1, close).trim();
      if (!ALLOWED_TOKENS.has(token)) {
        return {
          valid: false,
          error: `不支持的占位符 <${token}>，可用：${ORGANIZE_PLACEHOLDERS.join("、")}`,
        };
      }
      i = close;
    } else if (ch === ">") {
      return { valid: false, error: "模板中存在多余的 `>` 符号" };
    }
  }

  const segments = raw
    .replace(/\\/g, "/")
    .split("/")
    .map((s) => s.trim())
    .filter(Boolean);

  if (segments.length === 0) {
    return { valid: false, error: "模板至少需要包含一个有效目录段" };
  }
  for (const seg of segments) {
    if (seg === "." || seg === ".." || seg.includes("..")) {
      return { valid: false, error: "目录结构模板不允许包含 `..` 或 `.` 路径段" };
    }
  }

  return { valid: true };
}

/** 根据模板渲染实时样例路径（纯函数，用于配置步骤即时预览） */
export function renderOrganizeTemplatePreview(
  template: string,
  sample?: OrganizeTemplateSample,
): string {
  const check = validateOrganizeTemplate(template);
  if (!check.valid) return "";

  const data: Required<OrganizeTemplateSample> = {
    ...DEFAULT_SAMPLE,
    ...sample,
  };
  const hasDate = Boolean(sample?.year ?? DEFAULT_SAMPLE.year);

  const segments = template
    .trim()
    .replace(/\\/g, "/")
    .split("/")
    .map((s) => s.trim())
    .filter(Boolean)
    .map((seg) => {
      let out = seg;
      if (!hasDate && out.includes("<年>-<月>")) {
        out = out.replace(/<年>-<月>/g, "未知时间");
      }
      out = out
        .replace(/<分类>/g, data.category || "未分类")
        .replace(/<标签>/g, data.tag || "未标签")
        .replace(/<年>/g, data.year || "未知年份")
        .replace(/<月>/g, data.month || "未知月份")
        .replace(/<相机>/g, data.camera || "未知相机")
        .replace(/<地点>/g, data.place || "未知地点")
        .replace(/<人物>/g, data.person || "未识别人物");
      return sanitizeSegment(out);
    });

  return `${segments.join("/")}/${data.fileName}`;
}

/** 格式化字节数为人类可读文本 */
export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx += 1;
  }
  if (idx === 0) return `${Math.round(value)} B`;
  const precision = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(precision)} ${units[idx]}`;
}

export function formatConflictPolicyLabel(policy: ConflictPolicy): string {
  switch (policy) {
    case "skip":
      return "跳过同名";
    case "overwrite":
      return "覆盖已有";
    case "rename":
      return "自动重命名";
  }
}

export function formatOrganizeModeLabel(mode: OrganizeMode): string {
  return mode === "copy" ? "复制模式" : "移动模式";
}

/** 冲突预览解释文案：将冲突数量与策略结果翻译为清晰易懂的一句话 */
export function formatConflictPreviewText(preview: OrganizePreview): string {
  if (preview.conflict_count === 0) {
    return "未检测到同名文件冲突，所有可写入照片将直接落盘。";
  }
  switch (preview.conflict_policy) {
    case "skip":
      return `检测到 ${preview.conflict_count} 个同名冲突：按「跳过同名」策略，这些照片将被跳过，目标目录原文件保持不变。`;
    case "overwrite":
      return `检测到 ${preview.conflict_count} 个同名冲突：按「覆盖已有」策略，目标目录中的 ${preview.will_overwrite_count} 个同名文件将被原子替换（写入失败会自动保留原文件）。`;
    case "rename":
      return `检测到 ${preview.conflict_count} 个同名冲突：按「自动重命名」策略，将自动追加序号保留两者（预计重命名 ${preview.will_rename_count} 张）。`;
  }
}

export interface PreviewStatsSummary {
  headline: string;
  sizeText: string;
  skipReasons: string[];
}

/** 格式化 Dry-run 预览统计摘要与跳过明细 */
export function formatPreviewStats(preview: OrganizePreview): PreviewStatsSummary {
  const verb = preview.mode === "copy" ? "复制写入" : "移动整理";
  const sizeText = formatByteSize(preview.total_bytes);
  const headline =
    preview.will_write_count > 0
      ? `预计${verb} ${preview.will_write_count} 张照片到 ${preview.folder_count} 个分类目录（共 ${sizeText}）`
      : "当前没有可写入的照片（全部条目均被跳过）";

  const b = preview.skip_breakdown;
  const skipReasons: string[] = [];
  if (b.video > 0) skipReasons.push(`视频文件 ${b.video} 条`);
  if (b.decode_failed > 0) skipReasons.push(`解码失败/损坏 ${b.decode_failed} 张`);
  if (b.missing > 0) skipReasons.push(`原文件缺失 ${b.missing} 张`);
  if (b.same_path > 0) skipReasons.push(`已在目标位置 ${b.same_path} 张`);
  if (b.conflict_skip > 0) skipReasons.push(`同名冲突跳过 ${b.conflict_skip} 张`);

  return { headline, sizeText, skipReasons };
}

/** 将最终执行报告转为全局顶部反馈条 `OpFeedback` */
export function formatOrganizeReportFeedback(report: OrganizeExportReport): OpFeedback {
  const verb = report.mode === "copy" ? "复制整理" : "移动整理";
  if (report.status === "error") {
    return {
      kind: "error",
      text: `${verb}异常中止：${report.error || "发生未知错误"}`,
    };
  }

  const parts: string[] = [];
  if (report.status === "cancelled") {
    parts.push(`${verb}已取消`);
  }
  if (report.succeeded > 0) {
    const notes: string[] = [];
    if (report.renamed > 0) notes.push(`重命名 ${report.renamed}`);
    if (report.overwritten > 0) notes.push(`覆盖 ${report.overwritten}`);
    const suffix = notes.length > 0 ? `（${notes.join("，")}）` : "";
    parts.push(`成功 ${report.succeeded} 张${suffix}`);
  }
  if (report.skipped > 0) {
    parts.push(`跳过 ${report.skipped} 张`);
  }
  if (report.failed > 0) {
    parts.push(`失败 ${report.failed} 张`);
  }

  const details = report.failures
    .slice(0, 5)
    .map((f) => `${f.file_name}：${f.reason}`);
  if (report.failures.length > 5) {
    details.push(`其余 ${report.failures.length - 5} 条失败详见导出报告`);
  }

  if (report.failed > 0) {
    return {
      kind: "error",
      text: parts.join(" · ") || `${verb}失败`,
      details,
    };
  }
  if (report.status === "cancelled" || report.succeeded === 0 || report.skipped > 0) {
    return {
      kind: "notice",
      text: parts.join(" · ") || `未${verb}任何照片`,
      details: details.length > 0 ? details : undefined,
    };
  }
  return {
    kind: "success",
    text: `${verb}完成：${parts.join(" · ")}（${formatByteSize(report.written_bytes)}）`,
  };
}
