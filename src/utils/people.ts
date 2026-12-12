import type { FaceScanStatus, OrganizeSource, PersonSummary } from "@/types";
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
