import { useEffect, useState, type FormEvent } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import { extractErrorMessage } from "@/utils/importFeedback";
import type { TagWithCount } from "@/types";

function tagDotClass(kind: string): string {
  if (kind === "custom") return "bg-gold";
  if (kind === "system") return "bg-sky-300/80";
  return "bg-moon/45";
}

export function TagList() {
  const tags = useLibrary((s) => s.tags);
  const activeTagId = useLibrary((s) => s.activeTagId);
  const stats = useLibrary((s) => s.stats);
  const photosCount = useLibrary((s) => s.photos.length);
  const selectedPhotoIds = useLibrary((s) => s.selectedPhotoIds);
  const loadTags = useLibrary((s) => s.loadTags);
  const filterByTag = useLibrary((s) => s.filterByTag);
  const addTagToPhotos = useLibrary((s) => s.addTagToPhotos);
  const renameTag = useLibrary((s) => s.renameTag);
  const deleteTag = useLibrary((s) => s.deleteTag);
  const autoTagLibrary = useLibrary((s) => s.autoTagLibrary);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);

  const navigate = useNavigate();
  const location = useLocation();

  const [tagInput, setTagInput] = useState("");
  const [tagging, setTagging] = useState(false);
  const [autoTagging, setAutoTagging] = useState(false);
  const [hint, setHint] = useState<{ kind: "info" | "error"; text: string } | null>(null);
  const [editingTagId, setEditingTagId] = useState<number | null>(null);
  const [editingName, setEditingName] = useState("");

  useEffect(() => {
    void loadTags().catch(() => {
      // 忽略初始化前瞬态错误，待 refresh 时重试
    });
  }, [loadTags]);

  useEffect(() => {
    if (!hint) return;
    const t = window.setTimeout(() => setHint(null), 4000);
    return () => window.clearTimeout(t);
  }, [hint]);

  const totalCount = stats?.photo_count ?? photosCount;

  const ensureHomeRoute = () => {
    if (location.pathname !== "/") {
      navigate("/");
    }
  };

  const handleSelectAll = () => {
    filterByTag(null);
    ensureHomeRoute();
  };

  const handleToggleTag = (tag: TagWithCount) => {
    if (activeTagId === tag.id) {
      filterByTag(null);
    } else {
      filterByTag(tag.id);
      ensureHomeRoute();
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
      setOpFeedback({
        kind: "success",
        text: `已为 ${selectedPhotoIds.length} 张照片添加标签「${tag.name}」`,
      });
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
    setAutoTagging(true);
    setHint(null);
    try {
      const report = await autoTagLibrary(false);
      const summary = `新增 ${report.tags_created} 个标签，${report.tagged} 张照片`;
      setOpFeedback({ kind: "success", text: summary });
      setHint({ kind: "info", text: summary });
    } catch (err) {
      const msg = extractErrorMessage(err);
      setHint({ kind: "error", text: msg });
      setOpFeedback({ kind: "error", text: msg });
    } finally {
      setAutoTagging(false);
    }
  };

  const startRename = (tag: TagWithCount) => {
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
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setEditingTagId(null);
    }
  };

  const handleDeleteTag = async (tag: TagWithCount) => {
    try {
      await deleteTag(tag.id);
      setOpFeedback({ kind: "notice", text: `已删除标签「${tag.name}」` });
    } catch (err) {
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    }
  };

  return (
    <section
      aria-label="标签筛选"
      className="flex min-h-0 flex-1 flex-col border-t border-[var(--border)] px-3 pt-3"
    >
      <div className="mb-2 flex items-center justify-between px-1">
        <span className="text-[11px] font-medium tracking-wider text-moon-muted">
          标签
        </span>
        <button
          type="button"
          onClick={() => void handleAutoTag()}
          disabled={autoTagging}
          title="按规则为照片库自动生成分类标签（GPS 地点将解析为地名并永久缓存到本地）"
          className="rounded border border-gold/35 bg-gold/10 px-2 py-0.5 text-[11px] text-gold transition-colors hover:bg-gold/20 disabled:cursor-not-allowed disabled:opacity-45"
        >
          {autoTagging ? "分类中…" : "自动分类"}
        </button>
      </div>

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
          className="shrink-0 rounded border border-gold/40 bg-gold/15 px-2 py-1 text-xs text-gold transition-colors hover:bg-gold/25 disabled:opacity-45"
        >
          {tagging ? "…" : "打标签"}
        </button>
      </form>

      {hint && (
        <p
          role={hint.kind === "error" ? "alert" : "status"}
          className={clsx(
            "mb-2 rounded px-2 py-1 text-[11px] leading-snug",
            hint.kind === "error"
              ? "bg-red-500/15 text-red-200"
              : "bg-gold/10 text-gold/90",
          )}
        >
          {hint.text}
        </p>
      )}

      {/* 「全部照片」+ 标签列表 */}
      <div className="min-h-0 flex-1 space-y-0.5 overflow-y-auto pb-2 pr-0.5">
        <button
          type="button"
          onClick={handleSelectAll}
          aria-pressed={activeTagId === null}
          className={clsx(
            "flex w-full items-center justify-between gap-2 rounded-md border-l-2 px-2.5 py-1.5 text-left text-xs transition-colors duration-150",
            activeTagId === null
              ? "border-gold bg-white/[0.06] font-medium text-moon"
              : "border-transparent text-moon-muted hover:bg-white/[0.03] hover:text-moon",
          )}
        >
          <span className="truncate">全部照片 ({totalCount})</span>
        </button>

        {tags.length === 0 ? (
          <p className="px-2.5 py-2 text-[11px] text-moon-muted/60">
            暂无标签，可点击「自动分类」或选中照片手动打标签
          </p>
        ) : (
          tags.map((tag) => {
            const isActive = activeTagId === tag.id;
            const isEditing = editingTagId === tag.id;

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
                        setEditingTagId(null);
                      }
                    }}
                    className="min-w-0 flex-1 rounded border border-gold/60 bg-ink px-2 py-0.5 text-xs text-moon focus:outline-none"
                  />
                </div>
              );
            }

            return (
              <div
                key={tag.id}
                className={clsx(
                  "group flex items-center gap-1 rounded-md border-l-2 pr-1 transition-colors duration-150",
                  isActive
                    ? "border-gold bg-gold/15 text-moon"
                    : "border-transparent text-moon-muted hover:bg-white/[0.04] hover:text-moon",
                )}
              >
                <button
                  type="button"
                  onClick={() => handleToggleTag(tag)}
                  aria-pressed={isActive}
                  title={`${tag.name} (${tag.photo_count}) · 点击筛选，再点一次取消`}
                  className="flex min-w-0 flex-1 items-center gap-2 px-2.5 py-1.5 text-left text-xs"
                >
                  <span
                    className={clsx(
                      "h-1.5 w-1.5 shrink-0 rounded-full",
                      tagDotClass(tag.kind),
                    )}
                    aria-hidden="true"
                  />
                  <span className={clsx("truncate", isActive && "font-medium text-gold")}>
                    {tag.name} ({tag.photo_count})
                  </span>
                </button>
                <div className="flex shrink-0 items-center opacity-0 transition-opacity group-hover:opacity-100">
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      startRename(tag);
                    }}
                    title="重命名标签"
                    aria-label={`重命名标签 ${tag.name}`}
                    className="rounded px-1 py-0.5 text-[10px] text-moon-muted hover:text-gold"
                  >
                    ✎
                  </button>
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      void handleDeleteTag(tag);
                    }}
                    title="删除标签"
                    aria-label={`删除标签 ${tag.name}`}
                    className="rounded px-1 py-0.5 text-[10px] text-moon-muted hover:text-red-300"
                  >
                    ×
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>
    </section>
  );
}
