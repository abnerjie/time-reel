import type { PhotoSummary } from "@/types";

export type TagFilterMode = "and" | "or";

export const TAG_NAME_TRUNCATE_THRESHOLD = 14;

/**
 * 合并多个标签下的照片列表：
 * - "and"：交集（同时具备所有选中标签）
 * - "or"：并集（具备任一选中标签，按拍摄时间倒序去重）
 */
export function combineTaggedPhotos(
  photoLists: readonly (readonly PhotoSummary[])[],
  mode: TagFilterMode,
): PhotoSummary[] {
  if (photoLists.length === 0) return [];
  if (photoLists.length === 1) return [...photoLists[0]];

  if (mode === "and") {
    const idSets = photoLists.slice(1).map((list) => new Set(list.map((p) => p.id)));
    const seen = new Set<number>();
    const result: PhotoSummary[] = [];
    for (const photo of photoLists[0]) {
      if (seen.has(photo.id)) continue;
      if (idSets.every((set) => set.has(photo.id))) {
        seen.add(photo.id);
        result.push(photo);
      }
    }
    return result;
  }

  const byId = new Map<number, PhotoSummary>();
  for (const list of photoLists) {
    for (const photo of list) {
      if (!byId.has(photo.id)) {
        byId.set(photo.id, photo);
      }
    }
  }
  return Array.from(byId.values()).sort((a, b) => {
    const ta = a.taken_at;
    const tb = b.taken_at;
    if (ta != null && tb != null && tb !== ta) return tb - ta;
    if (ta != null && tb == null) return -1;
    if (ta == null && tb != null) return 1;
    return b.id - a.id;
  });
}

/** 名称字符数超过阈值（14）时触发截断样式 */
export function isLongTagName(name: string): boolean {
  return Array.from(name).length > TAG_NAME_TRUNCATE_THRESHOLD;
}

/** 统一的标签色点样式（custom 金色圆点 / system 天蓝 / auto 柔和月灰） */
export function tagDotClass(kind: string): string {
  if (kind === "custom") return "bg-gold shadow-[0_0_5px_rgba(212,175,122,0.55)]";
  if (kind === "system") return "bg-sky-300/80";
  return "bg-moon/35";
}

/** 统一的标签 chip 样式（InfoPanel、PhotoGrid 筛选条共用） */
export function tagChipClass(kind: string): string {
  if (kind === "custom") {
    return "border-gold/45 bg-gold/15 text-gold";
  }
  if (kind === "system") {
    return "border-sky-300/30 bg-sky-400/10 text-sky-200";
  }
  return "border-white/[0.10] bg-white/[0.04] text-moon/80";
}
