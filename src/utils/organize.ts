import type {
  ConflictPolicy,
  OrganizeExportReport,
  OrganizeMode,
  OrganizePreview,
  OrganizeSkipBreakdown,
  PhotoOpFailure,
} from "@/types";
import type { OpFeedback } from "@/utils/photoOpsFeedback";

export interface OrganizeTemplatePreset {
  id: string;
  label: string;
  template: string;
  hint: string;
}

/** 后端主分类优先级顺序（与 `src-tauri/src/organize.rs` 的 `category_priority` 严格一致） */
export const ORGANIZE_CATEGORY_PRIORITY: readonly string[] = [
  "我的标签",
  "场景",
  "地点",
  "人物",
  "相机",
  "镜头",
  "方向",
  "其他自动标签",
  "时间",
] as const;

export function getOrganizeCategoryPriority(category: string): number {
  const idx = ORGANIZE_CATEGORY_PRIORITY.indexOf(category.trim());
  return idx === -1 ? ORGANIZE_CATEGORY_PRIORITY.length : idx;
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

/** 渲染相对目录（不含文件名），供预设模板示例实时展示 */
export function renderOrganizeDirPreview(
  template: string,
  sample?: OrganizeTemplateSample,
): string {
  const full = renderOrganizeTemplatePreview(template, sample);
  if (!full) return "";
  const idx = full.lastIndexOf("/");
  return idx >= 0 ? `${full.slice(0, idx)}/` : "";
}

/** 根据当前选中维度的样例动态生成模板预设提示（避免写死示例文案） */
export function getOrganizeTemplatePresets(
  sample?: OrganizeTemplateSample,
): OrganizeTemplatePreset[] {
  return ORGANIZE_TEMPLATE_PRESETS.map((preset) => {
    const dir = renderOrganizeDirPreview(preset.template, sample);
    return {
      ...preset,
      hint: dir ? `如 ${dir}` : preset.hint,
    };
  });
}

export interface OrganizeMixRuleHint {
  kind: "same_dimension_multi" | "cross_dimension";
  /** 按后端主分类优先级排序后的已选维度名称 */
  orderedCategories: string[];
  title: string;
  description: string;
}

/**
 * 构造跨维度混选 / 同维度多选的归类规则提示文案。
 * 与后端 `resolve_primary_category_and_tag` 规则完全一致：每张照片只落单一目录，不重复复制。
 */
export function buildOrganizeMixRuleHint(params: {
  categories?: readonly string[];
  selectedItemCount?: number;
}): OrganizeMixRuleHint | null {
  const rawCategories = params.categories ?? [];
  const uniqueCategories: string[] = [];
  const seen = new Set<string>();
  for (const cat of rawCategories) {
    const trimmed = cat.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    uniqueCategories.push(trimmed);
  }

  if (uniqueCategories.length === 0) return null;

  const orderedCategories = [...uniqueCategories].sort((a, b) => {
    const diff = getOrganizeCategoryPriority(a) - getOrganizeCategoryPriority(b);
    return diff !== 0 ? diff : a.localeCompare(b, "zh-CN");
  });

  if (orderedCategories.length >= 2) {
    const priorityChain = orderedCategories.join(" > ");
    return {
      kind: "cross_dimension",
      orderedCategories,
      title: "混选归类规则：每张照片只会落入 1 个主分类目录",
      description: `当前同时选择了「${orderedCategories.join("、")}」共 ${orderedCategories.length} 个维度。为避免重复复制并保证移动模式一致，同一张照片若同时命中多个已选维度，将按主分类优先级（${priorityChain}）归入优先级最高的目录，不会同时进入多个文件夹。如需在分类目录下再按拍摄时间细分，可选用 <分类>/<标签>/<年>-<月>/ 模板。`,
    };
  }

  const count = params.selectedItemCount ?? 0;
  if (count < 2) return null;

  const onlyCat = orderedCategories[0];
  let description: string;
  switch (onlyCat) {
    case "地点":
      description =
        "多选地点时，各地区照片将分别落入「地点/<地名>/」；每张照片只导出一次，若同时命中多个地点标签，将按勾选顺序归入首个匹配目录。";
      break;
    case "人物":
      description =
        "多选人物时，各人物照片将分别落入「人物/<姓名>/」；若同一张合照同时包含多位已选人物，每张照片仅导出一次，按勾选顺序归入首个匹配人物目录。";
      break;
    case "时间":
      description =
        "多选时间分组时，各年月照片将分别落入对应目录（如「时间/2026-08/」）；若同时选中整年与该年下的具体月份，照片会优先归入更具体的月份目录，不会重复导出。";
      break;
    default:
      description = `当前在「${onlyCat}」下选择了 ${count} 项，每张照片仅导出一次；若单张照片同时命中多项，将按勾选顺序归入首个匹配目录。`;
      break;
  }

  return {
    kind: "same_dimension_multi",
    orderedCategories,
    title: `多选归类说明：每张照片仅导出 1 份（${onlyCat}）`,
    description,
  };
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

export interface SkipBreakdownItem {
  key: "missing" | "conflict_skip" | "video" | "permission_denied" | "decode_failed" | "same_path";
  label: string;
  count: number;
  tone: "danger" | "warn" | "muted";
}

/** 将跳过分类统计拆成带语义分级的展示标签（源文件缺失 / 同名冲突 / 视频跳过 / 无权限 / 解码失败 / 同路径） */
export function formatSkipBreakdownItems(
  breakdown?: OrganizeSkipBreakdown | null,
): SkipBreakdownItem[] {
  if (!breakdown) return [];
  const items: SkipBreakdownItem[] = [];
  if (breakdown.missing > 0) {
    items.push({
      key: "missing",
      label: `源文件缺失 ${breakdown.missing}`,
      count: breakdown.missing,
      tone: "danger",
    });
  }
  if ((breakdown.permission_denied ?? 0) > 0) {
    const n = breakdown.permission_denied ?? 0;
    items.push({
      key: "permission_denied",
      label: `无权限 ${n}`,
      count: n,
      tone: "danger",
    });
  }
  if (breakdown.conflict_skip > 0) {
    items.push({
      key: "conflict_skip",
      label: `同名冲突 ${breakdown.conflict_skip}`,
      count: breakdown.conflict_skip,
      tone: "warn",
    });
  }
  if (breakdown.video > 0) {
    items.push({
      key: "video",
      label: `视频跳过 ${breakdown.video}`,
      count: breakdown.video,
      tone: "muted",
    });
  }
  if (breakdown.decode_failed > 0) {
    items.push({
      key: "decode_failed",
      label: `解码失败 ${breakdown.decode_failed}`,
      count: breakdown.decode_failed,
      tone: "warn",
    });
  }
  if (breakdown.same_path > 0) {
    items.push({
      key: "same_path",
      label: `已在目标位置 ${breakdown.same_path}`,
      count: breakdown.same_path,
      tone: "muted",
    });
  }
  return items;
}

/** 将跳过明细拼接为一行紧凑摘要（用于顶部通知条与报告摘要） */
export function formatSkipBreakdownSummary(breakdown?: OrganizeSkipBreakdown | null): string {
  const items = formatSkipBreakdownItems(breakdown);
  return items.map((i) => i.label).join(" / ");
}

export interface PreviewStatsSummary {
  headline: string;
  sizeText: string;
  skipReasons: string[];
  skipItems: SkipBreakdownItem[];
  missingCount: number;
  missingSamples: PhotoOpFailure[];
  needsRelocateHint: boolean;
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
  if ((b.permission_denied ?? 0) > 0) skipReasons.push(`无权限 ${b.permission_denied} 张`);
  if (b.same_path > 0) skipReasons.push(`已在目标位置 ${b.same_path} 张`);
  if (b.conflict_skip > 0) skipReasons.push(`同名冲突跳过 ${b.conflict_skip} 张`);

  const skipItems = formatSkipBreakdownItems(b);
  const missingSamples = (preview.missing_samples ?? []).slice(0, 10);

  return {
    headline,
    sizeText,
    skipReasons,
    skipItems,
    missingCount: b.missing,
    missingSamples,
    needsRelocateHint: b.missing > 0,
  };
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
    const breakdownText = formatSkipBreakdownSummary(report.skip_breakdown);
    parts.push(
      breakdownText ? `跳过 ${report.skipped} 张（${breakdownText}）` : `跳过 ${report.skipped} 张`,
    );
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
  if ((report.missing_samples?.length ?? 0) > 0 && details.length < 5) {
    const remain = 5 - details.length;
    for (const m of (report.missing_samples ?? []).slice(0, remain)) {
      details.push(`源文件缺失：${m.file_path}`);
    }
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
