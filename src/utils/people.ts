import type {
  FaceScanStatus,
  OrganizeSource,
  PersonMergeNameRule,
  PersonMergePreview,
  PersonSummary,
  RenameDuplicateMatch,
} from "@/types";
import type { OrganizeTemplateSample } from "@/utils/organize";

const ACTIVE_PHASES = new Set(["downloading", "loading", "scanning", "clustering"]);

export interface FormattedFaceProgress {
  label: string;
  percent: number | null;
  indeterminate: boolean;
}

export type PeopleEmptyState =
  | "none"
  | "scanning"
  | "error"
  | "empty-after-scan"
  | "never-scanned";

/** 判断进度阶段是否处于运行中 */
export function isActiveFaceScanPhase(phase: string): boolean {
  return ACTIVE_PHASES.has(phase);
}

/** 判断人脸扫描是否正在进行（兼容 start_face_scan 刚返回时 running=true 但 phase 尚未刷新的窗口） */
export function isFaceScanRunning(status: FaceScanStatus | null): boolean {
  if (!status) return false;
  return status.running || isActiveFaceScanPhase(status.progress.phase);
}

/** 格式化顶部工具条中的人脸扫描进度文案与进度百分比 */
export function formatFaceScanProgress(
  status: FaceScanStatus | null,
): FormattedFaceProgress | null {
  if (!status || !isFaceScanRunning(status)) {
    return null;
  }

  const { progress } = status;
  switch (progress.phase) {
    case "downloading": {
      const percent =
        progress.download_total > 0
          ? Math.min(
              100,
              Math.max(
                0,
                Math.round((progress.download_received / progress.download_total) * 100),
              ),
            )
          : null;
      const file = progress.download_file?.trim();
      let label: string;
      if (percent != null && file) {
        label = `下载模型 ${percent}% (${file})`;
      } else if (file) {
        label = `下载模型 (${file})`;
      } else if (percent != null) {
        label = `下载模型 ${percent}%`;
      } else {
        label = "下载模型中…";
      }
      return { label, percent, indeterminate: percent == null };
    }

    case "loading":
      return { label: "加载模型中…", percent: null, indeterminate: true };

    case "scanning": {
      const percent =
        progress.total > 0
          ? Math.min(100, Math.max(0, Math.round((progress.done / progress.total) * 100)))
          : null;
      return {
        label: `已处理 ${progress.done}/${progress.total}`,
        percent,
        indeterminate: progress.total <= 0,
      };
    }

    case "clustering":
      return { label: "聚类中", percent: null, indeterminate: true };

    default:
      return { label: "准备扫描…", percent: null, indeterminate: true };
  }
}

/** 提取后端返回的人脸扫描错误原文（保留手动安装指引等多行信息） */
export function getFaceScanError(status: FaceScanStatus | null): string | null {
  if (!status || status.running) return null;
  if (status.progress.phase !== "error") return null;
  const msg = status.progress.message?.trim();
  if (msg) return msg;
  const help = status.model_help?.trim();
  if (help) return help;
  return "人脸扫描失败，请稍后重试";
}

/** 人物列表排序：已命名在前，其次按照片数倒序，最后按 ID 升序 */
export function sortPeople(people: PersonSummary[]): PersonSummary[] {
  return [...people].sort((a, b) => {
    if (a.is_named !== b.is_named) {
      return a.is_named ? -1 : 1;
    }
    if (a.photo_count !== b.photo_count) {
      return b.photo_count - a.photo_count;
    }
    return a.id - b.id;
  });
}

/** 头像缺失时的占位字符：已命名人物取首字符，未命名人物显示 ◌ */
export function getPersonAvatarFallback(person: PersonSummary): {
  text: string;
  isInitial: boolean;
} {
  if (person.is_named) {
    const raw = (person.name ?? person.display_name).trim();
    const firstChar = Array.from(raw)[0];
    if (firstChar) {
      return { text: firstChar.toUpperCase(), isInitial: true };
    }
  }
  return { text: "◌", isInitial: false };
}

/** 计算顶部统计文案所需的人数与含人脸照片数 */
export function summarizePeopleHeader(people: PersonSummary[]): {
  personCount: number;
  facePhotoCount: number;
} {
  let facePhotoCount = 0;
  for (const person of people) {
    facePhotoCount += Math.max(0, person.photo_count);
  }
  return {
    personCount: people.length,
    facePhotoCount,
  };
}

/** 解析当前人物网格空态类型 */
export function resolvePeopleEmptyState(
  status: FaceScanStatus | null,
  peopleCount: number,
): PeopleEmptyState {
  if (peopleCount > 0) return "none";
  if (isFaceScanRunning(status)) return "scanning";
  if (getFaceScanError(status)) return "error";
  if (!status) return "never-scanned";
  if (status.progress.phase === "done") return "empty-after-scan";
  if (status.progress.phase === "cancelled" && status.stats.photo_scanned > 0) {
    return "empty-after-scan";
  }
  if (
    status.progress.phase === "idle" &&
    status.stats.photo_scanned > 0 &&
    status.stats.photo_pending === 0
  ) {
    return "empty-after-scan";
  }
  return "never-scanned";
}

/** 根据 URL 中的 person 参数定位人物 */
export function findSelectedPerson(
  people: PersonSummary[],
  personIdParam: string | null,
): PersonSummary | null {
  if (!personIdParam) return null;
  const id = Number(personIdParam);
  if (!Number.isInteger(id) || id <= 0) return null;
  return people.find((p) => p.id === id) ?? null;
}

/** 切换单个人物的勾选状态（纯函数） */
export function togglePersonSelection(
  selectedPersonIds: readonly number[],
  personId: number,
): number[] {
  if (selectedPersonIds.includes(personId)) {
    return selectedPersonIds.filter((id) => id !== personId);
  }
  return [...selectedPersonIds, personId];
}

/** 获取全部可导出的人物 ID（仅包含 photo_count > 0 的人物；可选只选已命名人物） */
export function selectExportablePersonIds(
  people: readonly PersonSummary[],
  namedOnly = false,
): number[] {
  return people
    .filter((p) => p.photo_count > 0 && (!namedOnly || p.is_named))
    .map((p) => p.id);
}

export interface PeopleExportSelection {
  selectedPeople: PersonSummary[];
  personIds: number[];
  hasUnnamed: boolean;
  estimatedPhotoCount: number;
  source: OrganizeSource;
  sourceLabel: string;
  templateSample: OrganizeTemplateSample;
}

/** 根据已勾选人物构造整理导出上下文与动态模板样例；无有效人物时返回 null */
export function buildPeopleExportSelection(
  people: readonly PersonSummary[],
  selectedPersonIds: readonly number[],
): PeopleExportSelection | null {
  if (people.length === 0 || selectedPersonIds.length === 0) return null;

  const lookup = new Map<number, PersonSummary>();
  for (const p of people) {
    if (p.photo_count > 0) lookup.set(p.id, p);
  }

  const seen = new Set<number>();
  const selectedPeople: PersonSummary[] = [];
  for (const id of selectedPersonIds) {
    if (seen.has(id)) continue;
    const person = lookup.get(id);
    if (!person) continue;
    seen.add(id);
    selectedPeople.push(person);
  }

  if (selectedPeople.length === 0) return null;

  const personIds = selectedPeople.map((p) => p.id);
  const hasUnnamed = selectedPeople.some((p) => !p.is_named);
  const estimatedPhotoCount = selectedPeople.reduce((sum, p) => sum + p.photo_count, 0);
  const names = selectedPeople
    .slice(0, 3)
    .map((p) => p.display_name)
    .join("、");
  const more = selectedPeople.length > 3 ? ` 等 ${selectedPeople.length} 位人物` : "";
  const sourceLabel = `来自人物 · 已选「${names}」${more}（约 ${estimatedPhotoCount} 张，合照去重张数以预览为准）`;

  const first = selectedPeople[0];
  const templateSample: OrganizeTemplateSample = {
    category: "人物",
    tag: first.display_name,
    person: first.display_name,
  };

  return {
    selectedPeople,
    personIds,
    hasUnnamed,
    estimatedPhotoCount,
    source: { kind: "person_ids", person_ids: personIds },
    sourceLabel,
    templateSample,
  };
}

// ───────────────────────── 人物合并纯函数 ─────────────────────────

/** 规范化人物展示名（未命名使用「未命名 N」，空串兜底「未命名 #id」） */
export function getPersonDisplayLabel(person: PersonSummary): string {
  const display = person.display_name?.trim();
  if (display) return display;
  const rawName = person.name?.trim();
  if (rawName) return rawName;
  return `未命名 #${person.id}`;
}

/** 格式化人物标签：名字（M 张 / F 张脸） */
export function formatPersonBadgeLabel(person: PersonSummary): string {
  const label = getPersonDisplayLabel(person);
  const photos = Math.max(0, person.photo_count);
  const faces = Math.max(0, person.face_count);
  return `${label}（${photos} 张 / ${faces} 张脸）`;
}

/** 从人物列表中过滤出可选的合并目标（严格排除所有源人物 ID） */
export function getMergeTargetCandidates(
  people: readonly PersonSummary[],
  excludedSourceIds: readonly number[],
): PersonSummary[] {
  const excluded = new Set(excludedSourceIds);
  return people.filter((p) => !excluded.has(p.id));
}

/**
 * 解析多选合并方案：
 * - 必须已选 >= 2 个人物，且显式选择其中一个作为目标（targetId != null）；
 * - 其余全部作为源，按列表展示顺序并入所选目标。
 */
export function resolveMultiMergePlan(
  selectedPeople: readonly PersonSummary[],
  targetId: number | null,
): { target: PersonSummary; sources: PersonSummary[] } | null {
  if (selectedPeople.length < 2 || targetId == null) {
    return null;
  }
  const target = selectedPeople.find((p) => p.id === targetId);
  if (!target) return null;
  const sources = selectedPeople.filter((p) => p.id !== targetId);
  if (sources.length === 0) return null;
  return { target, sources };
}

/** 构造人物合并确认预览与文案（涵盖命名/未命名全部 4 种组合与 N = M + K 计数） */
export function buildPersonMergePreview(
  sources: readonly PersonSummary[],
  target: PersonSummary | null,
): PersonMergePreview | null {
  if (!target) return null;
  const seen = new Set<number>([target.id]);
  const validSources: PersonSummary[] = [];
  for (const s of sources) {
    if (seen.has(s.id)) continue;
    seen.add(s.id);
    validSources.push(s);
  }
  if (validSources.length === 0) return null;

  const sourcePhotoTotal = validSources.reduce(
    (sum, s) => sum + Math.max(0, s.photo_count),
    0,
  );
  const sourceFaceTotal = validSources.reduce(
    (sum, s) => sum + Math.max(0, s.face_count),
    0,
  );
  const targetPhotoCount = Math.max(0, target.photo_count);
  const targetFaceCount = Math.max(0, target.face_count);
  const estimatedTotalPhotos = targetPhotoCount + sourcePhotoTotal;
  const estimatedTotalFaces = targetFaceCount + sourceFaceTotal;

  const targetTrimmedName =
    target.is_named && target.name?.trim() ? target.name.trim() : null;
  const namedSources = validSources
    .map((s) => (s.is_named && s.name?.trim() ? s.name.trim() : null))
    .filter((n): n is string => Boolean(n));
  const firstNamedSource = namedSources[0] ?? null;

  let nameRule: PersonMergeNameRule;
  let resultingName: string;
  let nameNoticeText: string;

  if (!targetTrimmedName && firstNamedSource) {
    nameRule = "inherit-source";
    resultingName = firstNamedSource;
    const distinctSourceNames = new Set(namedSources);
    nameNoticeText =
      distinctSourceNames.size > 1
        ? `合并后保留源名字「${resultingName}」，可在合并后重命名`
        : `合并后保留源名字「${resultingName}」`;
  } else if (targetTrimmedName && firstNamedSource) {
    resultingName = targetTrimmedName;
    const hasDifferentSourceName = namedSources.some((n) => n !== targetTrimmedName);
    if (hasDifferentSourceName) {
      nameRule = "both-named-keep-target";
      nameNoticeText = `合并后保留目标名字「${resultingName}」，可在合并后重命名`;
    } else {
      nameRule = "keep-target";
      nameNoticeText = `合并后保留目标名字「${resultingName}」`;
    }
  } else if (targetTrimmedName) {
    nameRule = "keep-target";
    resultingName = targetTrimmedName;
    nameNoticeText = `合并后保留目标名字「${resultingName}」`;
  } else {
    nameRule = "both-unnamed";
    resultingName = getPersonDisplayLabel(target);
    nameNoticeText = `合并后仍为「${resultingName}」，可在合并后重命名`;
  }

  const targetBadge = formatPersonBadgeLabel(target);
  const targetLabel = getPersonDisplayLabel(target);
  let summaryText: string;
  if (validSources.length === 1) {
    const src = validSources[0];
    const srcBadge = formatPersonBadgeLabel(src);
    const srcLabel = getPersonDisplayLabel(src);
    summaryText = `把 ${srcBadge} 并入 ${targetBadge}；合并后 ${srcLabel} 组消失，${srcLabel} 的照片和脸会归到 ${targetLabel}，共 ${estimatedTotalPhotos} 张`;
  } else {
    const srcBadges = validSources.map(formatPersonBadgeLabel).join("、");
    summaryText = `把 ${srcBadges} 并入 ${targetBadge}；合并后这 ${validSources.length} 组消失，它们的照片和脸会归到 ${targetLabel}，共 ${estimatedTotalPhotos} 张`;
  }

  return {
    sources: validSources,
    target,
    sourcePhotoTotal,
    sourceFaceTotal,
    targetPhotoCount,
    targetFaceCount,
    estimatedTotalPhotos,
    estimatedTotalFaces,
    resultingName,
    nameRule,
    summaryText,
    nameNoticeText,
  };
}

/** 校验合并弹窗是否允许提交（必须有有效预览、勾选不可撤销确认、且非执行中） */
export function canSubmitMerge(
  preview: PersonMergePreview | null,
  acknowledgedIrreversible: boolean,
  busy: boolean,
): boolean {
  return preview !== null && acknowledgedIrreversible && !busy;
}

/** 格式化合并完成后的成功提示文案 */
export function formatMergeSuccessToast(
  sources: readonly PersonSummary[],
  targetDisplayName: string,
  finalPhotoCount: number,
): string {
  const sourceLabels = sources.map(getPersonDisplayLabel).join("、");
  return `已把 ${sourceLabels} 并入 ${targetDisplayName}，现在共 ${Math.max(0, finalPhotoCount)} 张`;
}

const RENAME_DUPLICATE_RE = /已有人物叫「([^」]+)」/;

/**
 * 识别 `rename_person` 返回的撞名错误（如「已有人物叫「妈妈」。如果是同一个人，请使用「合并」…」）
 * 并定位对应的目标人物。非撞名错误返回 null。
 */
export function detectRenameDuplicateConflict(
  errorMessage: string | null | undefined,
  people: readonly PersonSummary[],
  currentPersonId: number,
): RenameDuplicateMatch | null {
  if (!errorMessage) return null;
  const match = errorMessage.match(RENAME_DUPLICATE_RE);
  if (!match) return null;
  const conflictName = match[1].trim();
  if (!conflictName) return null;

  const targetPerson =
    people.find(
      (p) =>
        p.id !== currentPersonId &&
        ((p.is_named && p.name?.trim() === conflictName) ||
          p.display_name.trim() === conflictName),
    ) ?? null;

  return { conflictName, targetPerson };
}

/** 判断重命名撞名错误是否具备直接展示「合并到「X」」按钮的条件 */
export function shouldShowRenameMergeAction(
  conflict: RenameDuplicateMatch | null,
): conflict is RenameDuplicateMatch & { targetPerson: PersonSummary } {
  return Boolean(conflict && conflict.targetPerson);
}
