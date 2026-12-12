import { useCallback, useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import { OrganizeExportModal } from "@/components/OrganizeExportModal";
import { extractErrorMessage, formatAutoTagFeedback } from "@/utils/importFeedback";
import {
  buildCollectionsExportSelection,
  collectionTagLabel,
  countCollectionTags,
  filterCollectionGroups,
  groupCollectionTags,
} from "@/utils/collections";
import type { TagWithCount } from "@/types";

function CollectionTagChip({
  tag,
  active,
  checked,
  onToggleCheck,
  onSelect,
  onRename,
  onDelete,
}: {
  tag: TagWithCount;
  active: boolean;
  checked: boolean;
  onToggleCheck: (tagId: number) => void;
  onSelect: (tag: TagWithCount) => void;
  onRename: (tag: TagWithCount, newName: string) => Promise<void>;
  onDelete: (tag: TagWithCount) => Promise<void>;
}) {
  const label = collectionTagLabel(tag);
  const [editing, setEditing] = useState(false);
  const [editingName, setEditingName] = useState(tag.name);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const commitRename = async () => {
    const trimmed = editingName.trim();
    setEditing(false);
    if (!trimmed || trimmed === tag.name) return;
    await onRename(tag, trimmed);
  };

  const confirmDelete = async () => {
    if (deleting) return;
    setDeleting(true);
    try {
      await onDelete(tag);
    } finally {
      setDeleting(false);
      setConfirmingDelete(false);
    }
  };

  if (editing) {
    return (
      <div className="flex items-center rounded-lg border border-gold/50 bg-ink-navy/80 px-3 py-2.5">
        <input
          type="text"
          value={editingName}
          autoFocus
          aria-label={`重命名标签 ${tag.name}`}
          onChange={(e) => setEditingName(e.target.value)}
          onBlur={() => void commitRename()}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              void commitRename();
            } else if (e.key === "Escape") {
              e.stopPropagation();
              setEditing(false);
            }
          }}
          className="min-w-0 flex-1 rounded border border-gold/60 bg-ink px-2 py-1 text-sm text-moon focus:outline-none"
        />
      </div>
    );
  }

  if (confirmingDelete) {
    return (
      <div
        role="alertdialog"
        aria-label={`确认删除标签 ${tag.name}`}
        className="flex items-center justify-between gap-2 rounded-lg border border-red-400/40 bg-red-500/10 px-4 py-3 text-xs"
      >
        <span className="min-w-0 truncate text-red-200" title={tag.name}>
          删除「{label}」？
        </span>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            disabled={deleting}
            onClick={() => void confirmDelete()}
            className="rounded border border-red-400/50 bg-red-500/25 px-2 py-0.5 text-red-100 transition-colors hover:bg-red-500/40 disabled:opacity-45"
          >
            {deleting ? "…" : "确认"}
          </button>
          <button
            type="button"
            disabled={deleting}
            onClick={() => setConfirmingDelete(false)}
            className="rounded border border-[var(--border)] bg-white/[0.04] px-2 py-0.5 text-moon-muted transition-colors hover:text-moon disabled:opacity-45"
          >
            取消
          </button>
        </div>
      </div>
    );
  }

  return (
    <div
      className={clsx(
        "group relative flex items-stretch rounded-lg border transition-all duration-200 ease-cinema focus-within:ring-2 focus-within:ring-gold/60",
        checked
          ? "border-gold/75 bg-gold/15 shadow-[0_0_0_1px_rgba(212,175,122,0.25)]"
          : active
            ? "border-gold/50 bg-gold/10"
            : "border-[var(--border)] bg-ink-navy/50 hover:border-gold/50 hover:bg-ink-navy/80",
      )}
    >
      <label
        className="flex shrink-0 cursor-pointer items-center pl-3 pr-1"
        onClick={(e) => e.stopPropagation()}
        title={checked ? `取消选择「${label}」` : `勾选「${label}」用于整理导出`}
      >
        <input
          type="checkbox"
          checked={checked}
          onChange={() => onToggleCheck(tag.id)}
          aria-label={`选择标签 ${tag.name}`}
          className="h-3.5 w-3.5 cursor-pointer accent-[#d4af7a]"
        />
      </label>
      <button
        type="button"
        onClick={() => onSelect(tag)}
        aria-pressed={active}
        aria-label={`${tag.name}，共 ${tag.photo_count} 张照片`}
        title={`${tag.name} · 点击查看 ${tag.photo_count} 张照片`}
        className="flex min-w-0 flex-1 items-center justify-between gap-3 rounded-lg py-3 pl-2 pr-3 text-left focus:outline-none"
      >
        <span
          className={clsx(
            "min-w-0 truncate font-serif text-base tracking-wide transition-colors group-hover:text-gold",
            checked || active ? "text-gold" : "text-moon",
          )}
        >
          {label}
        </span>
        <span className="shrink-0 font-mono text-xs tabular-nums text-moon-muted">
          {tag.photo_count} 张
        </span>
      </button>
      <div className="flex shrink-0 items-center pr-1.5 opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100">
        <button
          type="button"
          onClick={() => {
            setEditingName(tag.name);
            setEditing(true);
          }}
          title="重命名标签"
          aria-label={`重命名标签 ${tag.name}`}
          className="rounded px-1.5 py-1 text-xs text-moon-muted transition-colors hover:bg-white/[0.08] hover:text-gold"
        >
          ✎
        </button>
        <button
          type="button"
          onClick={() => setConfirmingDelete(true)}
          title="删除标签"
          aria-label={`删除标签 ${tag.name}`}
          className="rounded px-1.5 py-1 text-xs text-moon-muted transition-colors hover:bg-red-500/15 hover:text-red-300"
        >
          ×
        </button>
      </div>
    </div>
  );
}

/** 「智能分类」页：按地点 / 人物 / 时间 / 相机 / 方向 / 镜头 / 场景等分组展示标签，支持多选混选导出与筛选 */
export function CollectionsPage() {
  const tags = useLibrary((s) => s.tags);
  const activeTagIds = useLibrary((s) => s.activeTagIds);
  const stats = useLibrary((s) => s.stats);
  const photosCount = useLibrary((s) => s.photos.length);
  const autoTagging = useLibrary((s) => s.autoTagging);
  const scanning = useLibrary((s) => s.scanning);
  const autoTagLibrary = useLibrary((s) => s.autoTagLibrary);
  const filterByTag = useLibrary((s) => s.filterByTag);
  const clearTagFilter = useLibrary((s) => s.clearTagFilter);
  const renameTag = useLibrary((s) => s.renameTag);
  const deleteTag = useLibrary((s) => s.deleteTag);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);
  const pickAndImportFolder = useLibrary((s) => s.pickAndImportFolder);

  const navigate = useNavigate();
  const [query, setQuery] = useState("");
  const [showAllDimensions, setShowAllDimensions] = useState(true);
  const [selectedTagIds, setSelectedTagIds] = useState<number[]>([]);
  const [exportOpen, setExportOpen] = useState(false);

  const groups = useMemo(
    () => groupCollectionTags(tags, { includeAllDimensions: showAllDimensions }),
    [tags, showAllDimensions],
  );
  const visibleGroups = useMemo(() => filterCollectionGroups(groups, query), [groups, query]);
  const tagTotal = useMemo(() => countCollectionTags(groups), [groups]);
  const activeSet = useMemo(() => new Set(activeTagIds), [activeTagIds]);
  const totalPhotos = stats?.photo_count ?? photosCount;

  // 标签列表或维度开关变化时自动剔除无效已选 ID
  useEffect(() => {
    const validIds = new Set(groups.flatMap((g) => g.tags.map((t) => t.id)));
    setSelectedTagIds((prev) => {
      const next = prev.filter((id) => validIds.has(id));
      return next.length === prev.length ? prev : next;
    });
  }, [groups]);

  const selectedTagSet = useMemo(() => new Set(selectedTagIds), [selectedTagIds]);

  const exportSelection = useMemo(
    () => buildCollectionsExportSelection(groups, selectedTagIds),
    [groups, selectedTagIds],
  );

  const handleToggleTagCheck = useCallback((tagId: number) => {
    setSelectedTagIds((prev) =>
      prev.includes(tagId) ? prev.filter((id) => id !== tagId) : [...prev, tagId],
    );
  }, []);

  const handleToggleGroupSelection = useCallback((groupTagIds: number[]) => {
    setSelectedTagIds((prev) => {
      const prevSet = new Set(prev);
      const allSelected = groupTagIds.every((id) => prevSet.has(id));
      if (allSelected) {
        const drop = new Set(groupTagIds);
        return prev.filter((id) => !drop.has(id));
      }
      const next = [...prev];
      for (const id of groupTagIds) {
        if (!prevSet.has(id)) next.push(id);
      }
      return next;
    });
  }, []);

  const handleSelectAllVisible = useCallback(() => {
    const allVisibleIds = visibleGroups.flatMap((g) => g.tags.map((t) => t.id));
    setSelectedTagIds((prev) => {
      const set = new Set(prev);
      const next = [...prev];
      for (const id of allVisibleIds) {
        if (!set.has(id)) next.push(id);
      }
      return next;
    });
  }, [visibleGroups]);

  const handleClearTagSelection = useCallback(() => {
    setSelectedTagIds([]);
  }, []);

  const handleSelect = useCallback(
    (tag: TagWithCount) => {
      filterByTag(tag.id);
      navigate("/");
    },
    [filterByTag, navigate],
  );

  const handleRename = useCallback(
    async (tag: TagWithCount, newName: string) => {
      try {
        await renameTag(tag.id, newName);
        setOpFeedback({ kind: "success", text: `已重命名标签为「${newName}」` });
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      }
    },
    [renameTag, setOpFeedback],
  );

  const handleDelete = useCallback(
    async (tag: TagWithCount) => {
      try {
        await deleteTag(tag.id);
        setOpFeedback({ kind: "notice", text: `已删除标签「${tag.name}」` });
      } catch (err) {
        setOpFeedback({
          kind: "error",
          text: `删除标签失败：${extractErrorMessage(err)}`,
        });
      }
    },
    [deleteTag, setOpFeedback],
  );

  const handleRunAutoTag = useCallback(async () => {
    if (autoTagging) return;
    try {
      const report = await autoTagLibrary(false);
      setOpFeedback(formatAutoTagFeedback(report));
    } catch (err) {
      const raw = extractErrorMessage(err);
      setOpFeedback({
        kind: "error",
        text: raw.startsWith("自动分类失败") ? raw : `自动分类失败：${raw}`,
      });
    }
  }, [autoTagLibrary, autoTagging, setOpFeedback]);

  const runButtonClass =
    "shrink-0 rounded-full border border-gold/40 bg-gold/10 px-3.5 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20 disabled:cursor-not-allowed disabled:opacity-45";

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] bg-ink/60 px-6 py-4 backdrop-blur-sm">
        <div>
          <h2 className="font-serif text-2xl tracking-wide text-moon">智能分类</h2>
          <p className="mt-1 text-xs text-moon-muted">
            {groups.length > 0 ? (
              <>
                共 <span className="font-mono text-gold">{tagTotal}</span> 个分类标签 ·{" "}
                <span className="font-mono text-gold">{groups.length}</span> 个分组
                {showAllDimensions
                  ? "（已含地点 / 人物 / 时间，支持跨维度多选导出）"
                  : "（已隐藏时间 / 地点 / 人物，可点击右侧切换显示全部维度）"}
              </>
            ) : (
              "按地点、人物、时间、相机、方向、镜头、场景等自动整理你的照片"
            )}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-3">
          {autoTagging && (
            <div className="flex items-center gap-2 rounded-full border border-gold/30 bg-gold/10 px-3 py-1 text-xs text-gold">
              <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-gold" />
              <span>正在自动分类…</span>
            </div>
          )}
          {tags.length > 0 && (
            <button
              type="button"
              aria-pressed={showAllDimensions}
              onClick={() => setShowAllDimensions((v) => !v)}
              title="切换是否在智能分类页中一并展示「地点 / 人物 / 时间」分组"
              className={clsx(
                "shrink-0 rounded-full border px-3 py-1.5 text-xs transition-colors",
                showAllDimensions
                  ? "border-gold/55 bg-gold/15 text-gold hover:bg-gold/25"
                  : "border-[var(--border)] bg-white/[0.03] text-moon-muted hover:border-gold/45 hover:text-gold",
              )}
            >
              {showAllDimensions ? "✓ 显示全部维度" : "显示全部维度"}
            </button>
          )}
          {activeTagIds.length > 0 && (
            <button
              type="button"
              onClick={clearTagFilter}
              title="清除当前的标签筛选，首页恢复显示全部照片"
              className="shrink-0 rounded-full border border-[var(--border)] px-3.5 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
            >
              清除标签筛选
            </button>
          )}
          {groups.length > 0 && (
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索分类标签…"
              aria-label="搜索分类标签"
              className="w-44 rounded border border-[var(--border)] bg-white/[0.04] px-2.5 py-1.5 text-xs text-moon placeholder:text-moon-muted/50 focus:border-gold/60 focus:outline-none"
            />
          )}
          <button
            type="button"
            disabled={autoTagging || totalPhotos === 0}
            onClick={() => void handleRunAutoTag()}
            title="按规则为照片库重新自动生成分类标签（GPS 地点将解析为地名并永久缓存到本地）"
            className={runButtonClass}
          >
            {autoTagging ? "分类中…" : "重新自动分类"}
          </button>
        </div>
      </header>

      {/* 多选分类标签时的吸顶整理操作栏 */}
      {exportSelection && (
        <div
          role="toolbar"
          aria-label="分类整理导出操作栏"
          className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-gold/25 bg-ink-navy/95 px-6 py-2.5 shadow-[0_8px_30px_rgba(0,0,0,0.45)] backdrop-blur-md"
        >
          <div className="flex flex-wrap items-center gap-2.5 text-xs">
            <span className="inline-flex items-center gap-1.5 rounded-full bg-gold/15 px-2.5 py-0.5 font-medium text-gold">
              已选 <span className="font-mono">{exportSelection.tagIds.length}</span> 个标签
            </span>
            {exportSelection.categories.length >= 2 && (
              <span
                className="rounded-full border border-amber-400/35 bg-amber-500/12 px-2.5 py-0.5 text-[11px] text-amber-200"
                title="一次导出里混选多个维度时，单张照片只按主分类优先级落入 1 个目录，不会重复复制"
              >
                跨维度混选（{exportSelection.categories.join(" + ")}）· 单张唯一落盘
              </span>
            )}
            <button
              type="button"
              onClick={handleSelectAllVisible}
              className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-gold"
            >
              全选当前可见
            </button>
            <button
              type="button"
              onClick={handleClearTagSelection}
              className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-moon"
            >
              取消选择
            </button>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => setExportOpen(true)}
              className="rounded-md bg-gold px-3.5 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e]"
            >
              ✦ 整理导出…
            </button>
          </div>
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto px-6 py-6">
        {groups.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-moon-muted">
            <span className="text-4xl opacity-40" aria-hidden="true">
              ✦
            </span>
            {autoTagging ? (
              <>
                <p className="font-serif text-lg text-moon">正在自动分类…</p>
                <p className="max-w-sm text-xs leading-relaxed">
                  后台分类进行中，界面可正常浏览，完成后这里会自动展示所有分类
                </p>
              </>
            ) : totalPhotos === 0 ? (
              <>
                <p className="font-serif text-lg text-moon">还没有照片</p>
                <p className="max-w-sm text-xs leading-relaxed">
                  导入照片后，映卷会按相机、方向、镜头等自动分类
                </p>
                <button
                  type="button"
                  disabled={scanning}
                  onClick={() => void pickAndImportFolder()}
                  className="mt-2 rounded-full bg-gold px-4 py-1.5 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
                >
                  + 导入文件夹
                </button>
              </>
            ) : (
              <>
                <p className="font-serif text-lg text-moon">
                  {tags.length === 0 ? "还没有分类标签" : "暂无其他分类"}
                </p>
                <p className="max-w-sm text-xs leading-relaxed">
                  {tags.length === 0
                    ? "运行自动分类，即可按相机、方向、镜头、截图等整理你的照片"
                    : "现有标签只有时间、地点等类型；重新运行自动分类可补充相机、方向、镜头等分类"}
                </p>
                <button
                  type="button"
                  disabled={autoTagging}
                  onClick={() => void handleRunAutoTag()}
                  className="mt-2 rounded-full bg-gold px-4 py-1.5 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
                >
                  立即自动分类
                </button>
              </>
            )}
          </div>
        ) : visibleGroups.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-moon-muted">
            <p className="font-serif text-lg text-moon">未找到包含「{query.trim()}」的分类</p>
            <button
              type="button"
              onClick={() => setQuery("")}
              className="rounded-full border border-[var(--border)] px-4 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
            >
              清除搜索
            </button>
          </div>
        ) : (
          <div className="space-y-8">
            {visibleGroups.map((group) => {
              const groupTagIds = group.tags.map((t) => t.id);
              const selectedInGroup = groupTagIds.filter((id) => selectedTagSet.has(id)).length;
              const allGroupSelected =
                groupTagIds.length > 0 && selectedInGroup === groupTagIds.length;
              return (
                <section key={group.id} aria-label={group.title}>
                  <div className="mb-3 flex flex-wrap items-center justify-between gap-3">
                    <div className="flex items-baseline gap-3">
                      <h3 className="font-serif text-lg text-moon">{group.title}</h3>
                      <span className="text-xs text-moon-muted/75">{group.hint}</span>
                      {selectedInGroup > 0 && (
                        <span className="font-mono text-[11px] text-gold">
                          已选 {selectedInGroup} / {groupTagIds.length}
                        </span>
                      )}
                    </div>
                    <button
                      type="button"
                      onClick={() => handleToggleGroupSelection(groupTagIds)}
                      className={clsx(
                        "rounded-full border px-3 py-1 text-[11px] transition-colors",
                        allGroupSelected
                          ? "border-gold/55 bg-gold/15 text-gold hover:bg-gold/25"
                          : "border-[var(--border)] bg-white/[0.03] text-moon-muted hover:border-gold/45 hover:text-gold",
                      )}
                    >
                      {allGroupSelected ? "取消全选本组" : "全选本组"}
                    </button>
                  </div>
                  <div className="grid grid-cols-[repeat(auto-fill,minmax(200px,1fr))] gap-3">
                    {group.tags.map((tag) => (
                      <CollectionTagChip
                        key={tag.id}
                        tag={tag}
                        active={activeSet.has(tag.id)}
                        checked={selectedTagSet.has(tag.id)}
                        onToggleCheck={handleToggleTagCheck}
                        onSelect={handleSelect}
                        onRename={handleRename}
                        onDelete={handleDelete}
                      />
                    ))}
                  </div>
                </section>
              );
            })}
          </div>
        )}
      </div>

      <OrganizeExportModal
        open={exportOpen && Boolean(exportSelection)}
        source={exportSelection?.source ?? null}
        sourceLabel={exportSelection?.sourceLabel ?? ""}
        templateSample={exportSelection?.templateSample}
        selectedCategories={exportSelection?.categories}
        selectedItemCount={exportSelection?.tagIds.length}
        onClose={() => setExportOpen(false)}
      />
    </div>
  );
}
