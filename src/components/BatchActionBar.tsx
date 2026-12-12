import { useState, type FormEvent } from "react";
import clsx from "clsx";

interface BatchActionBarProps {
  selectedCount: number;
  totalCount: number;
  failedSelectedCount: number;
  hasUnfavorited: boolean;
  hasFavorited: boolean;
  busy: boolean;
  onSelectAll: () => void;
  onInvertSelection: () => void;
  onClearSelection: () => void;
  onFavoriteAll: () => void;
  onUnfavoriteAll: () => void;
  onCopyFiles: () => void;
  onCopyPaths: () => void;
  onCopyToFolder: () => void;
  onMoveToFolder: () => void;
  onOrganizeExport?: () => void;
  onTrash: () => void;
  /** 给当前选中的照片添加标签；成功返回 true（输入框随之清空），失败返回 false（保留输入） */
  onAddTag: (name: string) => Promise<boolean>;
}

/** 网格多选时的批量操作栏（参考 digiKam 批量操作划分，常驻网格顶部） */
export function BatchActionBar({
  selectedCount,
  totalCount,
  failedSelectedCount,
  hasUnfavorited,
  hasFavorited,
  busy,
  onSelectAll,
  onInvertSelection,
  onClearSelection,
  onFavoriteAll,
  onUnfavoriteAll,
  onCopyFiles,
  onCopyPaths,
  onCopyToFolder,
  onMoveToFolder,
  onOrganizeExport,
  onTrash,
  onAddTag,
}: BatchActionBarProps) {
  const [tagInput, setTagInput] = useState("");
  const [tagging, setTagging] = useState(false);

  if (selectedCount === 0) return null;

  const handleTagSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const name = tagInput.trim();
    if (!name || tagging) return;
    setTagging(true);
    try {
      if (await onAddTag(name)) setTagInput("");
    } finally {
      setTagging(false);
    }
  };

  const allSelected = selectedCount >= totalCount && totalCount > 0;
  const btnBase =
    "rounded-md border border-[var(--border)] bg-white/[0.04] px-2.5 py-1 text-xs text-moon transition-colors hover:border-gold/50 hover:text-gold disabled:cursor-not-allowed disabled:opacity-40";

  return (
    <div
      role="toolbar"
      aria-label="批量操作栏"
      className="sticky top-0 z-20 flex flex-wrap items-center justify-between gap-2 border-b border-gold/25 bg-ink-navy/95 px-6 py-2.5 shadow-[0_8px_30px_rgba(0,0,0,0.45)] backdrop-blur-md"
    >
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <span className="inline-flex items-center gap-1.5 rounded-full bg-gold/15 px-2.5 py-0.5 font-medium text-gold">
          已选 <span className="font-mono">{selectedCount}</span> / {totalCount} 张
        </span>
        {failedSelectedCount > 0 && (
          <span
            className="rounded-full border border-amber-400/30 bg-amber-500/10 px-2 py-0.5 text-[11px] text-amber-200"
            title="包含解码失败或原文件可能已丢失的记录，批量操作时会自动识别并给出提示"
          >
            含 {failedSelectedCount} 条异常/可能缺失
          </span>
        )}
        <button
          type="button"
          disabled={busy || allSelected}
          onClick={onSelectAll}
          className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-gold disabled:opacity-40"
        >
          全选 (Ctrl+A)
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={onInvertSelection}
          className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-gold disabled:opacity-40"
        >
          反选
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={onClearSelection}
          className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-moon disabled:opacity-40"
        >
          取消选择 (Esc)
        </button>
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        {/* 给已选照片打标签：不依赖现有标签，空标签库也可直接新建 */}
        <form
          onSubmit={(e) => void handleTagSubmit(e)}
          onClick={(e) => e.stopPropagation()}
          className="flex items-center gap-1"
        >
          <input
            type="text"
            value={tagInput}
            onChange={(e) => setTagInput(e.target.value)}
            disabled={busy || tagging}
            placeholder={`给已选 ${selectedCount} 张打标签…`}
            aria-label="给选中照片打标签"
            className="w-40 rounded-md border border-[var(--border)] bg-white/[0.04] px-2 py-1 text-xs text-moon placeholder:text-moon-muted/50 focus:border-gold/60 focus:outline-none disabled:opacity-40"
          />
          <button
            type="submit"
            disabled={busy || tagging || tagInput.trim() === ""}
            title={`为已选 ${selectedCount} 张照片添加标签（不存在则新建）`}
            className={btnBase}
          >
            {tagging ? "…" : "打标签"}
          </button>
        </form>
        {hasUnfavorited && (
          <button type="button" disabled={busy} onClick={onFavoriteAll} className={btnBase}>
            ★ 收藏
          </button>
        )}
        {hasFavorited && (
          <button type="button" disabled={busy} onClick={onUnfavoriteAll} className={btnBase}>
            ☆ 取消收藏
          </button>
        )}
        <button
          type="button"
          disabled={busy}
          onClick={onCopyFiles}
          title="将原文件复制到系统剪贴板，可在资源管理器中 Ctrl+V 粘贴"
          className={btnBase}
        >
          复制文件
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={onCopyPaths}
          title="将所选照片的绝对路径复制到剪贴板"
          className={btnBase}
        >
          复制路径
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={onCopyToFolder}
          title="复制所选照片到指定文件夹（遇到同名文件会提示冲突处理）"
          className={btnBase}
        >
          复制到…
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={onMoveToFolder}
          title="将所选照片剪切并移动到指定文件夹，同时更新库索引路径"
          className={btnBase}
        >
          移动到…
        </button>
        {onOrganizeExport && (
          <button
            type="button"
            disabled={busy}
            onClick={onOrganizeExport}
            title="按分类/标签/年月目录结构将所选照片整理导出到文件夹（支持复制或移动）"
            className="rounded-md border border-gold/45 bg-gold/12 px-2.5 py-1 text-xs font-medium text-gold transition-colors hover:bg-gold/22 disabled:cursor-not-allowed disabled:opacity-40"
          >
            ✦ 整理导出…
          </button>
        )}
        <button
          type="button"
          disabled={busy}
          onClick={onTrash}
          title="将所选照片移入系统回收站（可恢复），并同步移除库索引与缩略图"
          className={clsx(
            "rounded-md border border-red-400/40 bg-red-500/15 px-2.5 py-1 text-xs font-medium text-red-200 transition-colors hover:bg-red-500/25 hover:text-red-100 disabled:cursor-not-allowed disabled:opacity-40",
          )}
        >
          {busy ? "处理中…" : `移到回收站 (${selectedCount})`}
        </button>
      </div>
    </div>
  );
}
