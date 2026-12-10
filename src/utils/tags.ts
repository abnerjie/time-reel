import type { AutoTagReport, PhotoSummary, TagWithCount } from "@/types";

export type TagSortMode = "count" | "name" | "recent";
export type TagFilterMode = "and" | "or";

export const TAG_SORT_CYCLE: readonly TagSortMode[] = ["count", "name", "recent"];

export const TAG_SORT_LABELS: Record<TagSortMode, string> = {
  count: "数量↓",
  name: "名称 A-Z",
  recent: "最近使用",
};

export const TAG_NAME_TRUNCATE_THRESHOLD = 14;
export const TAG_LIST_COLLAPSED_STORAGE_KEY = "time-reel:tag-list-collapsed";

/** 切换到下一个排序方式：数量↓ → 名称 A-Z → 最近使用 → 数量↓ */
export function nextTagSortMode(current: TagSortMode): TagSortMode {
  const idx = TAG_SORT_CYCLE.indexOf(current);
  if (idx === -1) return "count";
  return TAG_SORT_CYCLE[(idx + 1) % TAG_SORT_CYCLE.length];
}

/** 按名称关键字过滤标签（不区分大小写，支持中文子串）；不改变原计数 */
export function filterTagsByQuery(
  tags: readonly TagWithCount[],
  query: string,
): TagWithCount[] {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return [...tags];
  return tags.filter((tag) => tag.name.toLocaleLowerCase().includes(needle));
}

/** 按选定规则对标签列表排序（纯函数，不修改原数组） */
export function sortTags(
  tags: readonly TagWithCount[],
  mode: TagSortMode,
  lastUsedAt: Readonly<Record<number, number>> = {},
): TagWithCount[] {
  const copy = [...tags];
  copy.sort((a, b) => {
    if (mode === "name") {
      const byName = a.name.localeCompare(b.name, "zh-CN", {
        sensitivity: "base",
        numeric: true,
      });
      if (byName !== 0) return byName;
      if (b.photo_count !== a.photo_count) return b.photo_count - a.photo_count;
      return a.id - b.id;
    }

    if (mode === "recent") {
      const timeA = lastUsedAt[a.id] ?? 0;
      const timeB = lastUsedAt[b.id] ?? 0;
      if (timeB !== timeA) return timeB - timeA;
      if (b.photo_count !== a.photo_count) return b.photo_count - a.photo_count;
      const byName = a.name.localeCompare(b.name, "zh-CN", { sensitivity: "base" });
      if (byName !== 0) return byName;
      return a.id - b.id;
    }

    // 默认：数量↓
    if (b.photo_count !== a.photo_count) return b.photo_count - a.photo_count;
    const byName = a.name.localeCompare(b.name, "zh-CN", { sensitivity: "base" });
    if (byName !== 0) return byName;
    return a.id - b.id;
  });
  return copy;
}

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

/** 键盘 ↑/↓ 在可见标签列表中移动高亮索引（循环首尾） */
export function moveHighlightIndex(
  currentIndex: number,
  delta: 1 | -1,
  length: number,
): number {
  if (length <= 0) return -1;
  if (currentIndex < 0 || currentIndex >= length) {
    return delta > 0 ? 0 : length - 1;
  }
  return (currentIndex + delta + length) % length;
}

/** 名称字符数超过阈值（14）时触发截断样式 */
export function isLongTagName(name: string): boolean {
  return Array.from(name).length > TAG_NAME_TRUNCATE_THRESHOLD;
}

/** 侧栏自动分类完成后的简洁摘要文案 */
export function formatTagListAutoTagSummary(report: AutoTagReport): string {
  return `新增 ${report.tags_created} 个标签 / ${report.tagged} 张照片`;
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

/** 侧栏标签行视觉分层样式 */
export function tagRowClass(
  kind: string,
  isActive: boolean,
  isHighlighted: boolean,
): string {
  const base = "group flex items-center gap-1 rounded-md border border-l-2 pr-1 transition-colors duration-150";
  const highlightRing = isHighlighted ? "ring-1 ring-gold/60" : "";

  if (isActive) {
    return `${base} border-gold/40 border-l-gold bg-gold/15 text-moon ${highlightRing}`.trim();
  }

  if (kind === "auto") {
    return `${base} border-white/[0.06] border-l-transparent bg-white/[0.02] text-moon-muted/90 hover:border-white/[0.12] hover:bg-white/[0.05] hover:text-moon active:bg-white/[0.08] ${highlightRing}`.trim();
  }

  if (kind === "system") {
    return `${base} border-sky-300/10 border-l-transparent bg-sky-400/[0.03] text-moon-muted hover:border-sky-300/25 hover:bg-sky-400/[0.08] hover:text-moon active:bg-sky-400/[0.12] ${highlightRing}`.trim();
  }

  // custom
  return `${base} border-transparent border-l-transparent text-moon/90 hover:bg-white/[0.04] hover:text-moon active:bg-white/[0.08] ${highlightRing}`.trim();
}

export function readTagListCollapsed(): boolean {
  try {
    return window.localStorage.getItem(TAG_LIST_COLLAPSED_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

export function writeTagListCollapsed(collapsed: boolean): void {
  try {
    window.localStorage.setItem(TAG_LIST_COLLAPSED_STORAGE_KEY, collapsed ? "1" : "0");
  } catch {
    // 忽略受限环境下的 localStorage 写入失败
  }
}
