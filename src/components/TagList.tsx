import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";
import { useLocation, useNavigate } from "react-router-dom";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import { extractErrorMessage } from "@/utils/importFeedback";
import {
  filterTagsByQuery,
  formatTagListAutoTagSummary,
  isLongTagName,
  moveHighlightIndex,
  nextTagSortMode,
  readTagListCollapsed,
  sortTags,
  TAG_SORT_LABELS,
  tagDotClass,
  tagRowClass,
  writeTagListCollapsed,
  type TagSortMode,
} from "@/utils/tags";
import type { TagWithCount } from "@/types";

interface LocalHint {
  kind: "info" | "success" | "error";
  text: string;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return (
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    target.isContentEditable
  );
}

export function TagList() {
  const tags = useLibrary((s) => s.tags);
  const activeTagIds = useLibrary((s) => s.activeTagIds);
  const tagFilterMode = useLibrary((s) => s.tagFilterMode);
  const tagLastUsedAt = useLibrary((s) => s.tagLastUsedAt);
  const stats = useLibrary((s) => s.stats);
  const photosCount = useLibrary((s) => s.photos.length);
  const selectedPhotoIds = useLibrary((s) => s.selectedPhotoIds);
  const loadTags = useLibrary((s) => s.loadTags);
  const toggleTagFilter = useLibrary((s) => s.toggleTagFilter);
  const toggleTagFilterMode = useLibrary((s) => s.toggleTagFilterMode);
  const clearTagFilter = useLibrary((s) => s.clearTagFilter);
  const addTagToPhotos = useLibrary((s) => s.addTagToPhotos);
  const renameTag = useLibrary((s) => s.renameTag);
  const deleteTag = useLibrary((s) => s.deleteTag);
  const autoTagLibrary = useLibrary((s) => s.autoTagLibrary);
  const autoTagging = useLibrary((s) => s.autoTagging);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);

  const navigate = useNavigate();
  const location = useLocation();

  const [collapsed, setCollapsed] = useState<boolean>(() => readTagListCollapsed());
  const [searchQuery, setSearchQuery] = useState("");
  const [sortMode, setSortMode] = useState<TagSortMode>("count");
  const [highlightedTagId, setHighlightedTagId] = useState<number | null>(null);

  const [tagInput, setTagInput] = useState("");
  const [tagging, setTagging] = useState(false);
  const [hint, setHint] = useState<LocalHint | null>(null);
  const [editingTagId, setEditingTagId] = useState<number | null>(null);
  const [editingName, setEditingName] = useState("");
  const [confirmDeleteTagId, setConfirmDeleteTagId] = useState<number | null>(null);
  const [deletingTagId, setDeletingTagId] = useState<number | null>(null);

  const searchInputRef = useRef<HTMLInputElement>(null);
  const rowRefs = useRef<Map<number, HTMLDivElement>>(new Map());
  const tagButtonRefs = useRef<Map<number, HTMLButtonElement>>(new Map());

  useEffect(() => {
    void loadTags().catch(() => {
      // 忽略初始化前瞬态错误，待 refresh 时重试
    });
  }, [loadTags]);

  useEffect(() => {
    if (!hint) return;
    const duration = hint.kind === "error" ? 6000 : 4500;
    const t = window.setTimeout(() => setHint(null), duration);
    return () => window.clearTimeout(t);
  }, [hint]);

  const activeTagSet = useMemo(() => new Set(activeTagIds), [activeTagIds]);

  const visibleTags = useMemo(() => {
    const filtered = filterTagsByQuery(tags, searchQuery);
    return sortTags(filtered, sortMode, tagLastUsedAt);
  }, [tags, searchQuery, sortMode, tagLastUsedAt]);

  const highlightedIndex = useMemo(() => {
    if (highlightedTagId == null) return -1;
    return visibleTags.findIndex((t) => t.id === highlightedTagId);
  }, [highlightedTagId, visibleTags]);

  // 高亮项变化时保持在滚动视口内
  useEffect(() => {
    if (highlightedTagId == null) return;
    const el = rowRefs.current.get(highlightedTagId);
    el?.scrollIntoView({ block: "nearest" });
  }, [highlightedTagId]);

  // 标签列表或过滤结果变动时，清理失效的高亮或删除确认状态
  useEffect(() => {
    if (highlightedTagId != null && !visibleTags.some((t) => t.id === highlightedTagId)) {
      setHighlightedTagId(null);
    }
    if (confirmDeleteTagId != null && !tags.some((t) => t.id === confirmDeleteTagId)) {
      setConfirmDeleteTagId(null);
    }
  }, [confirmDeleteTagId, highlightedTagId, tags, visibleTags]);

  const totalCount = stats?.photo_count ?? photosCount;

  const ensureHomeRoute = useCallback(() => {
    if (location.pathname !== "/") {
      navigate("/");
    }
  }, [location.pathname, navigate]);

  const handleToggleCollapse = () => {
    setCollapsed((prev) => {
      const next = !prev;
      writeTagListCollapsed(next);
      return next;
    });
  };

  const handleCycleSortMode = () => {
    setSortMode((prev) => nextTagSortMode(prev));
  };

  const handleSelectAll = useCallback(() => {
    clearTagFilter();
    setHighlightedTagId(null);
    ensureHomeRoute();
  }, [clearTagFilter, ensureHomeRoute]);

  const applyTagSelection = useCallback(
    (tag: TagWithCount, multi: boolean) => {
      const wasOnlyActive =
        !multi && activeTagIds.length === 1 && activeTagIds[0] === tag.id;
      const wasIncluded = activeTagSet.has(tag.id);
      toggleTagFilter(tag.id, multi);
      if (!wasOnlyActive && (!multi || !wasIncluded || activeTagIds.length > 1)) {
        ensureHomeRoute();
      }
    },
    [activeTagIds, activeTagSet, ensureHomeRoute, toggleTagFilter],
  );

  const handleTagClick = (e: ReactMouseEvent<HTMLButtonElement>, tag: TagWithCount) => {
    const isMulti = e.ctrlKey || e.metaKey;
    setHighlightedTagId(tag.id);
    applyTagSelection(tag, isMulti);
  };

  const moveHighlight = useCallback(
    (delta: 1 | -1, focusButton = false) => {
      if (visibleTags.length === 0) return;
      const nextIdx = moveHighlightIndex(highlightedIndex, delta, visibleTags.length);
      if (nextIdx >= 0) {
        const nextId = visibleTags[nextIdx].id;
        setHighlightedTagId(nextId);
        if (focusButton) {
          tagButtonRefs.current.get(nextId)?.focus();
        }
      }
    },
    [highlightedIndex, visibleTags],
  );

  // 全局 Esc：优先取消行内删除确认；无弹窗/菜单/照片多选时清除所有标签筛选
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (editingTagId != null) return;

      if (confirmDeleteTagId != null) {
        setConfirmDeleteTagId(null);
        return;
      }

      if (isEditableElement(e.target)) return;
      if (
        document.querySelector('[role="dialog"]') ||
        document.querySelector('[role="menu"]')
      ) {
        return;
      }
      if (selectedPhotoIds.length > 0) return;

      if (activeTagIds.length > 0 || highlightedTagId != null) {
        clearTagFilter();
        setHighlightedTagId(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    activeTagIds.length,
    clearTagFilter,
    confirmDeleteTagId,
    editingTagId,
    highlightedTagId,
    selectedPhotoIds.length,
  ]);

  const handleSearchKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      moveHighlight(1);
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      moveHighlight(-1);
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      if (visibleTags.length === 0) return;
      const target =
        highlightedIndex >= 0 ? visibleTags[highlightedIndex] : visibleTags[0];
      if (target) {
        setHighlightedTagId(target.id);
        applyTagSelection(target, e.ctrlKey || e.metaKey);
      }
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (confirmDeleteTagId != null) {
        setConfirmDeleteTagId(null);
      }
      if (activeTagIds.length > 0) {
        clearTagFilter();
      }
      if (searchQuery) {
        setSearchQuery("");
      }
      setHighlightedTagId(null);
    }
  };

  const handleListKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (editingTagId != null || confirmDeleteTagId != null) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      moveHighlight(1, true);
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      moveHighlight(-1, true);
      return;
    }
    if (e.key === "Enter" && highlightedIndex >= 0) {
      // 如果焦点已在具体按钮上，避免与按钮默认点击重复触发
      if (e.target instanceof HTMLButtonElement) return;
      e.preventDefault();
      const target = visibleTags[highlightedIndex];
      if (target) {
        applyTagSelection(target, e.ctrlKey || e.metaKey);
      }
    }
  };

  const handleBatchTagSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const name = tagInput.trim();
    if (selectedPhotoIds.length === 0) {
      const msg = "请先在右侧选中要打标签的照片";
      setHint({ kind: "info", text: msg });
      setOpFeedback({ kind: "notice", text: msg });
      return;
    }
    if (!name) {
      setHint({ kind: "info", text: "请输入标签名称" });
      return;
    }
    setTagging(true);
    setHint(null);
    try {
      const tag = await addTagToPhotos(selectedPhotoIds, name);
      setTagInput("");
      const msg = `已为 ${selectedPhotoIds.length} 张照片添加标签「${tag.name}」`;
      setHint({ kind: "success", text: msg });
      setOpFeedback({ kind: "success", text: msg });
    } catch (err) {
      const msg = extractErrorMessage(err);
      setHint({ kind: "error", text: msg });
      setOpFeedback({ kind: "error", text: msg });
    } finally {
      setTagging(false);
    }
  };

  const handleAutoTag = async () => {
    if (autoTagging) return;
    setHint(null);
    try {
      const report = await autoTagLibrary(false);
      const summary = formatTagListAutoTagSummary(report);
      const feedbackKind =
        report.tags_created > 0 || report.tagged > 0 ? "success" : "info";
      setHint({ kind: feedbackKind, text: summary });
      setOpFeedback({
        kind: feedbackKind === "success" ? "success" : "notice",
        text: `自动分类完成：${summary}`,
      });
    } catch (err) {
      const raw = extractErrorMessage(err);
      const msg = raw.startsWith("自动分类失败") ? raw : `自动分类失败：${raw}`;
      setHint({ kind: "error", text: msg });
      setOpFeedback({ kind: "error", text: msg });
    }
  };

  const startRename = (tag: TagWithCount) => {
    setConfirmDeleteTagId(null);
    setEditingTagId(tag.id);
    setEditingName(tag.name);
  };

  const commitRename = async (tagId: number) => {
    const trimmed = editingName.trim();
    if (!trimmed) {
      setEditingTagId(null);
      return;
    }
    try {
      await renameTag(tagId, trimmed);
      setOpFeedback({ kind: "success", text: `已重命名标签为「${trimmed}」` });
    } catch (err) {
      const msg = extractErrorMessage(err);
      setHint({ kind: "error", text: msg });
      setOpFeedback({ kind: "error", text: msg });
    } finally {
      setEditingTagId(null);
    }
  };

  const requestDeleteTag = (tag: TagWithCount) => {
    setEditingTagId(null);
    setConfirmDeleteTagId(tag.id);
  };

  const confirmDelete = async (tag: TagWithCount) => {
    if (deletingTagId != null) return;
    setDeletingTagId(tag.id);
    try {
      await deleteTag(tag.id);
      setConfirmDeleteTagId(null);
      const msg = `已删除标签「${tag.name}」`;
      setHint({ kind: "info", text: msg });
      setOpFeedback({ kind: "notice", text: msg });
    } catch (err) {
      const msg = `删除标签失败：${extractErrorMessage(err)}`;
      setHint({ kind: "error", text: msg });
      setOpFeedback({ kind: "error", text: msg });
    } finally {
      setDeletingTagId(null);
    }
  };

  const nextSortLabel = TAG_SORT_LABELS[nextTagSortMode(sortMode)];

  return (
    <section
      aria-label="标签筛选"
      className={clsx(
        "flex flex-col border-t border-[var(--border)] px-3 pt-3",
        collapsed ? "mb-auto shrink-0 pb-2.5" : "min-h-0 flex-1",
      )}
    >
      {/* 标题栏：折叠 chevron + 排序切换 + 自动分类 */}
      <div className={clsx("flex items-center justify-between gap-1 px-0.5", !collapsed && "mb-2")}>
        <button
          type="button"
          onClick={handleToggleCollapse}
          aria-expanded={!collapsed}
          title={collapsed ? "展开标签区" : "折叠标签区"}
          className="group flex min-w-0 items-center gap-1 rounded px-1 py-0.5 text-[11px] font-medium tracking-wider text-moon-muted transition-colors hover:bg-white/[0.04] hover:text-moon active:bg-white/[0.08]"
        >
          <span>标签</span>
          <svg
            viewBox="0 0 12 12"
            fill="none"
            aria-hidden="true"
            className={clsx(
              "h-3 w-3 shrink-0 text-moon-muted/80 transition-transform duration-150 group-hover:text-moon",
              collapsed ? "-rotate-90" : "rotate-0",
            )}
          >
            <path
              d="M3 4.5L6 7.5L9 4.5"
              stroke="currentColor"
              strokeWidth="1.4"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
          {collapsed && activeTagIds.length > 0 && (
            <span className="ml-0.5 rounded-full bg-gold/20 px-1.5 py-0 text-[10px] font-normal text-gold">
              {activeTagIds.length}
            </span>
          )}
        </button>

        <div className="flex shrink-0 items-center gap-1">
          {!collapsed && (
            <button
              type="button"
              onClick={handleCycleSortMode}
              title={`当前排序：${TAG_SORT_LABELS[sortMode]}（点击切换为「${nextSortLabel}」）`}
              aria-label={`切换标签排序，当前为 ${TAG_SORT_LABELS[sortMode]}`}
              className="rounded border border-[var(--border)] bg-white/[0.03] px-1.5 py-0.5 text-[10px] text-moon-muted transition-colors hover:border-gold/40 hover:bg-white/[0.06] hover:text-moon active:bg-white/[0.1]"
            >
              {TAG_SORT_LABELS[sortMode]}
            </button>
          )}
          <button
            type="button"
            onClick={() => void handleAutoTag()}
            disabled={autoTagging}
            title="按规则为照片库自动生成分类标签（GPS 地点将解析为地名并永久缓存到本地）"
            className="rounded border border-gold/35 bg-gold/10 px-2 py-0.5 text-[11px] text-gold transition-colors hover:bg-gold/20 active:bg-gold/30 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {autoTagging ? "分类中…" : "自动分类"}
          </button>
        </div>
      </div>

      {!collapsed && (
        <>
          {/* 顶部批量打标签输入区 */}
          <form onSubmit={(e) => void handleBatchTagSubmit(e)} className="mb-2 flex gap-1.5">
            <input
              type="text"
              value={tagInput}
              onChange={(e) => setTagInput(e.target.value)}
              disabled={tagging}
              placeholder={
                selectedPhotoIds.length > 0
                  ? `给已选 ${selectedPhotoIds.length} 张打标签`
                  : "输入标签名…"
              }
              aria-label="给选中照片批量打标签"
              className="min-w-0 flex-1 rounded border border-[var(--border)] bg-white/[0.04] px-2 py-1 text-xs text-moon placeholder:text-moon-muted/50 focus:border-gold/60 focus:outline-none"
            />
            <button
              type="submit"
              disabled={tagging}
              title={
                selectedPhotoIds.length > 0
                  ? `为已选 ${selectedPhotoIds.length} 张照片打标签`
                  : "请先选择照片再打标签"
              }
              className="shrink-0 rounded border border-gold/40 bg-gold/15 px-2 py-1 text-xs text-gold transition-colors hover:bg-gold/25 active:bg-gold/35 disabled:cursor-not-allowed disabled:opacity-45"
            >
              {tagging ? "…" : "打标签"}
            </button>
          </form>

          {/* 标签搜索框 */}
          <div className="relative mb-2">
            <svg
              viewBox="0 0 16 16"
              fill="none"
              aria-hidden="true"
              className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-moon-muted/55"
            >
              <circle cx="7" cy="7" r="4.5" stroke="currentColor" strokeWidth="1.4" />
              <path
                d="M10.5 10.5L13.5 13.5"
                stroke="currentColor"
                strokeWidth="1.4"
                strokeLinecap="round"
              />
            </svg>
            <input
              ref={searchInputRef}
              type="text"
              value={searchQuery}
              onChange={(e) => {
                setSearchQuery(e.target.value);
                setHighlightedTagId(null);
              }}
              onKeyDown={handleSearchKeyDown}
              placeholder="搜索标签… (↑↓ / Enter / Esc)"
              aria-label="搜索标签"
              className="w-full rounded border border-[var(--border)] bg-white/[0.04] py-1 pl-7 pr-6 text-xs text-moon placeholder:text-moon-muted/45 focus:border-gold/60 focus:outline-none"
            />
            {searchQuery && (
              <button
                type="button"
                onClick={() => {
                  setSearchQuery("");
                  setHighlightedTagId(null);
                  searchInputRef.current?.focus();
                }}
                aria-label="清空标签搜索"
                title="清空搜索"
                className="absolute right-1.5 top-1/2 -translate-y-1/2 rounded px-1 text-xs text-moon-muted transition-colors hover:bg-white/[0.08] hover:text-moon active:bg-white/[0.14]"
              >
                ×
              </button>
            )}
          </div>

          {/* 操作/自动分类反馈提示 */}
          {hint && (
            <div
              role={hint.kind === "error" ? "alert" : "status"}
              className={clsx(
                "mb-2 flex items-start justify-between gap-1.5 rounded border px-2 py-1 text-[11px] leading-snug",
                hint.kind === "error" &&
                  "border-red-400/35 bg-red-500/15 text-red-200",
                hint.kind === "success" &&
                  "border-gold/35 bg-gold/15 text-gold",
                hint.kind === "info" &&
                  "border-gold/25 bg-gold/10 text-moon/90",
              )}
            >
              <span className="min-w-0 break-words">{hint.text}</span>
              <button
                type="button"
                onClick={() => setHint(null)}
                aria-label="关闭提示"
                className="shrink-0 opacity-70 transition-opacity hover:opacity-100 active:opacity-50"
              >
                ×
              </button>
            </div>
          )}

          {/* 多选筛选状态条（Ctrl/⌘ 选中 2 个及以上标签时展示） */}
          {activeTagIds.length >= 2 && (
            <div className="mb-2 flex items-center justify-between gap-1 rounded-md border border-gold/30 bg-gold/10 px-2 py-1 text-[11px] text-moon">
              <span className="shrink-0 text-gold">已选 {activeTagIds.length} 个</span>
              <span className="text-moon-muted/50" aria-hidden="true">
                ·
              </span>
              <button
                type="button"
                onClick={toggleTagFilterMode}
                title={
                  tagFilterMode === "and"
                    ? "当前「与」：同时具备所有选中标签（点击切换为「或」）"
                    : "当前「或」：具备任一选中标签即可（点击切换为「与」）"
                }
                className="inline-flex shrink-0 items-center gap-0.5 rounded border border-gold/35 bg-ink/50 px-1.5 py-0.5 text-[10px] transition-colors hover:border-gold/70 active:bg-gold/20"
              >
                <span
                  className={clsx(
                    "rounded px-1",
                    tagFilterMode === "and"
                      ? "bg-gold/25 font-medium text-gold"
                      : "text-moon-muted/70",
                  )}
                >
                  与
                </span>
                <span className="text-moon-muted/40">/</span>
                <span
                  className={clsx(
                    "rounded px-1",
                    tagFilterMode === "or"
                      ? "bg-gold/25 font-medium text-gold"
                      : "text-moon-muted/70",
                  )}
                >
                  或
                </span>
              </button>
              <span className="text-moon-muted/50" aria-hidden="true">
                ·
              </span>
              <button
                type="button"
                onClick={handleSelectAll}
                title="清除所有已选标签筛选 (Esc)"
                className="shrink-0 rounded px-1 py-0.5 text-[11px] text-moon-muted transition-colors hover:bg-white/[0.08] hover:text-moon active:bg-white/[0.14]"
              >
                清除
              </button>
            </div>
          )}

          {/* 「全部照片」+ 标签列表 */}
          <div
            role="listbox"
            aria-label="标签列表"
            aria-multiselectable="true"
            onKeyDown={handleListKeyDown}
            className="min-h-0 flex-1 space-y-1 overflow-y-auto pb-2 pr-0.5"
          >
            <button
              type="button"
              onClick={handleSelectAll}
              aria-pressed={activeTagIds.length === 0}
              className={clsx(
                "flex w-full items-center justify-between gap-2 rounded-md border border-l-2 px-2.5 py-1.5 text-left text-xs transition-colors duration-150",
                activeTagIds.length === 0
                  ? "border-gold/30 border-l-gold bg-white/[0.06] font-medium text-moon"
                  : "border-transparent border-l-transparent text-moon-muted hover:bg-white/[0.04] hover:text-moon active:bg-white/[0.08]",
              )}
            >
              <span className="truncate">全部照片</span>
              <span className="shrink-0 font-mono text-[10px] tabular-nums text-moon-muted/80">
                {totalCount}
              </span>
            </button>

            {tags.length === 0 ? (
              <div className="mt-1 rounded-md border border-[var(--border)] bg-white/[0.02] px-3 py-4 text-center">
                <p className="text-[11px] leading-relaxed text-moon-muted/80">
                  暂无标签，自动分类可按时间、设备与地点整理你的照片
                </p>
                <button
                  type="button"
                  disabled={autoTagging}
                  onClick={() => void handleAutoTag()}
                  className="mt-2.5 rounded-full border border-gold/45 bg-gold/15 px-3 py-1 text-[11px] font-medium text-gold transition-colors hover:bg-gold/25 active:bg-gold/35 disabled:cursor-not-allowed disabled:opacity-50"
                >
                  {autoTagging ? "分类中…" : "立即自动分类"}
                </button>
              </div>
            ) : visibleTags.length === 0 ? (
              <div className="px-2 py-3 text-center">
                <p className="text-[11px] text-moon-muted/70">
                  未找到包含「{searchQuery.trim()}」的标签
                </p>
                <button
                  type="button"
                  onClick={() => {
                    setSearchQuery("");
                    setHighlightedTagId(null);
                    searchInputRef.current?.focus();
                  }}
                  className="mt-1.5 rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-moon-muted transition-colors hover:border-gold/45 hover:text-gold active:bg-white/[0.08]"
                >
                  清除搜索
                </button>
              </div>
            ) : (
              visibleTags.map((tag) => {
                const isActive = activeTagSet.has(tag.id);
                const isHighlighted = highlightedTagId === tag.id;
                const isEditing = editingTagId === tag.id;
                const isConfirmingDelete = confirmDeleteTagId === tag.id;
                const isDeleting = deletingTagId === tag.id;
                const longName = isLongTagName(tag.name);

                if (isEditing) {
                  return (
                    <div key={tag.id} className="flex items-center gap-1 px-1 py-0.5">
                      <input
                        type="text"
                        value={editingName}
                        autoFocus
                        onChange={(e) => setEditingName(e.target.value)}
                        onBlur={() => void commitRename(tag.id)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            void commitRename(tag.id);
                          } else if (e.key === "Escape") {
                            e.stopPropagation();
                            setEditingTagId(null);
                          }
                        }}
                        className="min-w-0 flex-1 rounded border border-gold/60 bg-ink px-2 py-0.5 text-xs text-moon focus:outline-none"
                      />
                    </div>
                  );
                }

                if (isConfirmingDelete) {
                  return (
                    <div
                      key={tag.id}
                      role="alertdialog"
                      aria-label={`确认删除标签 ${tag.name}`}
                      className="flex items-center justify-between gap-1.5 rounded-md border border-red-400/35 border-l-2 border-l-red-400 bg-red-500/10 px-2 py-1.5 text-[11px]"
                    >
                      <span
                        className="min-w-0 truncate text-red-200"
                        title={`删除标签「${tag.name}」？`}
                      >
                        删除？
                      </span>
                      <div className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          disabled={isDeleting}
                          onClick={() => void confirmDelete(tag)}
                          className="rounded border border-red-400/50 bg-red-500/25 px-1.5 py-0.5 text-[10px] font-medium text-red-100 transition-colors hover:bg-red-500/40 active:bg-red-500/50 disabled:cursor-not-allowed disabled:opacity-45"
                        >
                          {isDeleting ? "…" : "确认"}
                        </button>
                        <button
                          type="button"
                          disabled={isDeleting}
                          onClick={() => setConfirmDeleteTagId(null)}
                          className="rounded border border-[var(--border)] bg-white/[0.04] px-1.5 py-0.5 text-[10px] text-moon-muted transition-colors hover:bg-white/[0.1] hover:text-moon active:bg-white/[0.15] disabled:opacity-45"
                        >
                          取消
                        </button>
                      </div>
                    </div>
                  );
                }

                return (
                  <div
                    key={tag.id}
                    ref={(el) => {
                      if (el) rowRefs.current.set(tag.id, el);
                      else rowRefs.current.delete(tag.id);
                    }}
                    role="option"
                    aria-selected={isActive}
                    className={tagRowClass(tag.kind, isActive, isHighlighted)}
                  >
                    <button
                      ref={(el) => {
                        if (el) tagButtonRefs.current.set(tag.id, el);
                        else tagButtonRefs.current.delete(tag.id);
                      }}
                      type="button"
                      onClick={(e) => handleTagClick(e, tag)}
                      aria-pressed={isActive}
                      title={`${tag.name} (${tag.photo_count}) · 点击筛选，按住 Ctrl/⌘ 多选`}
                      className="flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-left text-xs"
                    >
                      <span
                        className={clsx(
                          "h-1.5 w-1.5 shrink-0 rounded-full",
                          tagDotClass(tag.kind),
                        )}
                        aria-hidden="true"
                      />
                      <span
                        title={tag.name}
                        className={clsx(
                          "min-w-0 flex-1 truncate",
                          isActive && "font-medium text-gold",
                          longName && "max-w-[14ch]",
                        )}
                      >
                        {tag.name}
                      </span>
                      <span
                        className={clsx(
                          "shrink-0 font-mono text-[10px] tabular-nums",
                          isActive ? "text-gold/85" : "text-moon-muted/75",
                        )}
                      >
                        {tag.photo_count}
                      </span>
                    </button>

                    <div className="flex shrink-0 items-center opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100">
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          startRename(tag);
                        }}
                        title="重命名标签"
                        aria-label={`重命名标签 ${tag.name}`}
                        className="rounded px-1 py-0.5 text-[10px] text-moon-muted transition-colors hover:bg-white/[0.08] hover:text-gold active:bg-white/[0.14]"
                      >
                        ✎
                      </button>
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          requestDeleteTag(tag);
                        }}
                        title="删除标签"
                        aria-label={`删除标签 ${tag.name}`}
                        className="rounded px-1 py-0.5 text-[10px] text-moon-muted transition-colors hover:bg-red-500/15 hover:text-red-300 active:bg-red-500/25"
                      >
                        ×
                      </button>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </>
      )}
    </section>
  );
}
