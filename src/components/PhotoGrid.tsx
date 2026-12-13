import { useCallback, useEffect, useMemo, useState } from "react";
import type {
  ConflictPolicy,
  OrganizeSource,
  PhotoSummary,
  TransferPreflight,
} from "@/types";
import * as api from "@/services/api";
import { thumbUrl } from "@/services/api";
import { useLibrary } from "@/stores/library";
import { groupPhotosByMonth } from "@/utils/timeline";
import { extractErrorMessage } from "@/utils/importFeedback";
import { formatDecodeFailureDisplay, getOfflineBadgeInfo } from "@/utils/libraryHealth";
import {
  createEmptySelection,
  invertSelection,
  pruneSelection,
  resolveContextMenuSelection,
  selectAllPhotos,
  selectRangeToPhoto,
  toggleSelectPhoto,
  type SelectionState,
} from "@/utils/photoSelection";
import {
  formatClipboardCopyFeedback,
  formatFavoriteFeedback,
  formatTransferFeedback,
  formatTrashFeedback,
} from "@/utils/photoOpsFeedback";
import {
  combineTaggedPhotos,
  isLongTagName,
  tagChipClass,
  tagDotClass,
  type TagFilterMode,
} from "@/utils/tags";
import {
  PhotoContextMenu,
  type ContextMenuItem,
  type ContextMenuSection,
} from "@/components/PhotoContextMenu";
import { BatchActionBar } from "@/components/BatchActionBar";
import {
  TransferConflictModal,
  TrashConfirmModal,
} from "@/components/PhotoOpsModals";
import { OrganizeExportModal } from "@/components/OrganizeExportModal";
import clsx from "clsx";

interface Props {
  photos: PhotoSummary[];
  /** 当前筛选标签 ID（兼容单选旧调用） */
  activeTagId?: number | null;
  /** 当前筛选标签 ID 列表（支持 Ctrl/⌘ 多选） */
  activeTagIds?: number[];
  /** 多选标签时的组合方式：and=交集 / or=并集 */
  tagFilterMode?: TagFilterMode;
  onOpen: (photo: PhotoSummary) => void;
  /** 空库状态下可触发导入文件夹 */
  onImport?: () => void;
  /** 是否按拍摄年-月分组展示时间轴（默认平铺） */
  grouped?: boolean;
  /** 可选：按照片 ID 展示左下角低饱和度徽标（如搜索页的「画面匹配分档」徽标） */
  badgeByPhotoId?: ReadonlyMap<
    number,
    { label: string; title: string; tone?: "emerald" | "sky" | "amber" }
  >;
}

const GRID_CLASS = "grid grid-cols-[repeat(auto-fill,minmax(180px,1fr))] gap-3";
const TAG_PAGE_SIZE = 200;

async function fetchAllPhotosByTag(
  tagId: number,
  isAlive: () => boolean,
): Promise<PhotoSummary[]> {
  const collected: PhotoSummary[] = [];
  const seen = new Set<number>();
  let offset = 0;
  while (isAlive()) {
    const batch = await api.photosByTag(tagId, offset, TAG_PAGE_SIZE);
    for (const item of batch) {
      if (!seen.has(item.id)) {
        seen.add(item.id);
        collected.push(item);
      }
    }
    if (batch.length < TAG_PAGE_SIZE) break;
    offset += batch.length;
  }
  return collected;
}

async function copyTextToClipboard(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }
  const textarea = document.createElement("textarea");
  textarea.value = text;
  textarea.style.position = "fixed";
  textarea.style.opacity = "0";
  document.body.appendChild(textarea);
  textarea.select();
  const ok = document.execCommand("copy");
  document.body.removeChild(textarea);
  if (!ok) {
    throw new Error("无法写入剪贴板");
  }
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

function PhotoCard({
  photo,
  selected,
  selectionMode,
  badge,
  onClick,
  onDoubleClick,
  onToggleSelect,
  onContextMenu,
  onToggleFavorite,
}: {
  photo: PhotoSummary;
  selected: boolean;
  selectionMode: boolean;
  badge?: { label: string; title: string; tone?: "emerald" | "sky" | "amber" };
  onClick: (e: React.MouseEvent, photo: PhotoSummary) => void;
  onDoubleClick: (photo: PhotoSummary) => void;
  onToggleSelect: (photo: PhotoSummary) => void;
  onContextMenu: (e: React.MouseEvent, photo: PhotoSummary) => void;
  onToggleFavorite: (id: number) => Promise<void>;
}) {
  const thumbCacheRevision = useLibrary((s) => s.thumbCacheRevision);
  const src = thumbUrl(photo.thumb_path, thumbCacheRevision);
  const offlineBadge = getOfflineBadgeInfo(photo);
  const failureDisplay = !src ? formatDecodeFailureDisplay(photo) : null;
  const aspect =
    photo.width && photo.height && photo.width > 0 && photo.height > 0
      ? photo.width / photo.height
      : 4 / 3;

  return (
    <figure
      data-photo-card="true"
      data-photo-offline={offlineBadge ? "true" : undefined}
      aria-selected={selected}
      className={clsx(
        "group relative cursor-pointer select-none overflow-hidden rounded-md bg-black transition-shadow",
        selected
          ? "ring-2 ring-gold ring-offset-2 ring-offset-ink"
          : offlineBadge && "ring-1 ring-red-400/45",
      )}
      style={{ aspectRatio: String(aspect) }}
      onClick={(e) => onClick(e, photo)}
      onDoubleClick={() => onDoubleClick(photo)}
      onContextMenu={(e) => onContextMenu(e, photo)}
      title={
        offlineBadge
          ? `${photo.file_name}（离线：原文件路径失效）\n右键：操作菜单 · Ctrl/Shift 点击：多选`
          : failureDisplay && photo.decode_status !== "ok"
            ? `${photo.file_name}（${failureDisplay.detail}）\n右键：操作菜单 · Ctrl/Shift 点击：多选`
            : `${photo.file_name}\n右键：操作菜单 · Ctrl/Shift 点击：多选`
      }
    >
      {src ? (
        <img
          src={src}
          alt={photo.file_name}
          loading="lazy"
          draggable={false}
          className={clsx(
            "h-full w-full object-cover transition-transform duration-300 ease-cinema",
            selected ? "scale-[0.97] brightness-95" : "group-hover:scale-[1.03]",
          )}
        />
      ) : (
        <div className="flex h-full w-full flex-col items-center justify-center gap-1 text-moon-muted/60">
          <span className="text-xl">🎞</span>
          <span className="px-2 text-center text-[10px]">
            {failureDisplay?.label ?? "暂无缩略图"}
          </span>
        </div>
      )}

      {selected && (
        <div className="pointer-events-none absolute inset-0 bg-gold/10" aria-hidden="true" />
      )}

      {/* 左上角多选勾选角标 */}
      <button
        type="button"
        onClick={(e) => {
          e.stopPropagation();
          onToggleSelect(photo);
        }}
        aria-label={selected ? `取消选择 ${photo.file_name}` : `选择 ${photo.file_name}`}
        aria-pressed={selected}
        className={clsx(
          "absolute left-2 top-2 flex h-5 w-5 items-center justify-center rounded-full border text-[11px] font-bold backdrop-blur transition-opacity",
          selected
            ? "border-gold bg-gold text-ink opacity-100"
            : selectionMode
              ? "border-white/50 bg-black/55 text-transparent opacity-85 hover:border-gold"
              : "border-white/50 bg-black/55 text-transparent opacity-0 group-hover:opacity-100 hover:border-gold",
        )}
      >
        ✓
      </button>

      {/* 右上角收藏星标 */}
      <button
        type="button"
        className={clsx(
          "absolute right-2 top-2 rounded-full bg-black/50 px-1.5 py-0.5 text-xs backdrop-blur transition-opacity",
          photo.is_favorite
            ? "text-gold opacity-100"
            : "text-white/70 opacity-0 group-hover:opacity-100",
        )}
        onClick={(e) => {
          e.stopPropagation();
          void onToggleFavorite(photo.id);
        }}
        aria-label="收藏"
      >
        {photo.is_favorite ? "★" : "☆"}
      </button>

      {/* 左下角画面匹配分档徽标（仅搜索页语义命中时展示） */}
      {badge && (
        <span
          data-semantic-badge="true"
          data-semantic-tone={badge.tone ?? "sky"}
          title={badge.title}
          className={clsx(
            "pointer-events-none absolute bottom-2 left-2 inline-flex items-center gap-1 rounded-full border bg-black/65 px-2 py-0.5 font-mono text-[10px] backdrop-blur-sm",
            badge.tone === "emerald"
              ? "border-emerald-300/35 text-emerald-200"
              : badge.tone === "amber"
                ? "border-amber-300/35 text-amber-200"
                : "border-sky-300/30 text-sky-200",
          )}
        >
          <span aria-hidden="true">✦</span>
          <span>{badge.label}</span>
        </span>
      )}

      {/* 右下角离线角标（原文件路径失效时常驻展示，避免用户误以为文件在库里） */}
      {offlineBadge && (
        <span
          data-offline-badge="true"
          title={offlineBadge.title}
          className="pointer-events-none absolute bottom-2 right-2 inline-flex items-center gap-1 rounded-full border border-red-400/55 bg-red-950/85 px-2 py-0.5 text-[10px] font-medium text-red-100 shadow-sm backdrop-blur-sm"
        >
          <span className="h-1.5 w-1.5 rounded-full bg-red-400" aria-hidden="true" />
          <span>{offlineBadge.label}</span>
        </span>
      )}
    </figure>
  );
}

/** 照片网格：支持平铺或按拍摄年-月分组的时间轴视图，内置多选、右键菜单与批量操作 */
export function PhotoGrid({
  photos,
  activeTagId = null,
  activeTagIds,
  tagFilterMode = "and",
  onOpen,
  onImport,
  grouped = false,
  badgeByPhotoId,
}: Props) {
  const toggleFavorite = useLibrary((s) => s.toggleFavorite);
  const setFavoritesBatch = useLibrary((s) => s.setFavoritesBatch);
  const trashPhotos = useLibrary((s) => s.trashPhotos);
  const copyPhotosToDir = useLibrary((s) => s.copyPhotosToDir);
  const movePhotosToDir = useLibrary((s) => s.movePhotosToDir);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);
  const tags = useLibrary((s) => s.tags);
  const tagsRevision = useLibrary((s) => s.tagsRevision);
  const clearTagFilter = useLibrary((s) => s.clearTagFilter);
  const toggleTagFilterMode = useLibrary((s) => s.toggleTagFilterMode);
  const setSelectedPhotoIds = useLibrary((s) => s.setSelectedPhotoIds);
  const addTagToPhotos = useLibrary((s) => s.addTagToPhotos);

  const effectiveTagIds = useMemo(() => {
    if (activeTagIds && activeTagIds.length > 0) return activeTagIds;
    if (activeTagId != null) return [activeTagId];
    return [];
  }, [activeTagId, activeTagIds]);
  const effectiveTagKey = effectiveTagIds.join(",");
  const isTagFiltered = effectiveTagIds.length > 0;
  const isMultiTag = effectiveTagIds.length > 1;
  const singleTagId = effectiveTagIds.length === 1 ? effectiveTagIds[0] : null;

  const [taggedPhotos, setTaggedPhotos] = useState<PhotoSummary[]>([]);
  const [multiTagPhotoLists, setMultiTagPhotoLists] = useState<PhotoSummary[][]>([]);
  const [tagLoading, setTagLoading] = useState(false);
  const [tagLoadingMore, setTagLoadingMore] = useState(false);
  const [tagHasMore, setTagHasMore] = useState(false);

  useEffect(() => {
    if (effectiveTagIds.length === 0) {
      setTaggedPhotos([]);
      setMultiTagPhotoLists([]);
      setTagLoading(false);
      setTagHasMore(false);
      return;
    }

    let alive = true;
    setTagLoading(true);

    if (effectiveTagIds.length === 1) {
      const targetId = effectiveTagIds[0];
      setMultiTagPhotoLists([]);
      api
        .photosByTag(targetId, 0, TAG_PAGE_SIZE)
        .then((list) => {
          if (!alive) return;
          setTaggedPhotos(list);
          setTagHasMore(list.length === TAG_PAGE_SIZE);
        })
        .catch((err) => {
          if (!alive) return;
          setTaggedPhotos([]);
          setTagHasMore(false);
          setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
        })
        .finally(() => {
          if (alive) setTagLoading(false);
        });
    } else {
      setTaggedPhotos([]);
      setTagHasMore(false);
      Promise.all(
        effectiveTagIds.map((id) => fetchAllPhotosByTag(id, () => alive)),
      )
        .then((lists) => {
          if (!alive) return;
          setMultiTagPhotoLists(lists);
        })
        .catch((err) => {
          if (!alive) return;
          setMultiTagPhotoLists([]);
          setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
        })
        .finally(() => {
          if (alive) setTagLoading(false);
        });
    }

    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [effectiveTagKey, tagsRevision, photos.length, setOpFeedback]);

  const handleLoadMoreTagged = useCallback(async () => {
    if (singleTagId == null || tagLoadingMore || !tagHasMore) return;
    setTagLoadingMore(true);
    try {
      const next = await api.photosByTag(singleTagId, taggedPhotos.length, TAG_PAGE_SIZE);
      setTaggedPhotos((prev) => {
        const seen = new Set(prev.map((p) => p.id));
        const merged = [...prev];
        for (const item of next) {
          if (!seen.has(item.id)) merged.push(item);
        }
        return merged;
      });
      setTagHasMore(next.length === TAG_PAGE_SIZE);
    } catch (err) {
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setTagLoadingMore(false);
    }
  }, [setOpFeedback, singleTagId, tagHasMore, tagLoadingMore, taggedPhotos.length]);

  const activeTags = useMemo(() => {
    const byId = new Map(tags.map((t) => [t.id, t]));
    return effectiveTagIds.map((id) => ({ id, tag: byId.get(id) ?? null }));
  }, [effectiveTagIds, tags]);

  const singleActiveTag = activeTags.length === 1 ? activeTags[0].tag : null;

  // 标签筛选模式下，与最新全量照片状态（收藏、路径、缩略图）即时同步
  const livePhotoById = useMemo(() => new Map(photos.map((p) => [p.id, p])), [photos]);
  const displayPhotos = useMemo(() => {
    if (!isTagFiltered) return photos;
    const raw = isMultiTag
      ? combineTaggedPhotos(multiTagPhotoLists, tagFilterMode)
      : taggedPhotos;
    return raw.map((p) => livePhotoById.get(p.id) ?? p);
  }, [
    isMultiTag,
    isTagFiltered,
    livePhotoById,
    multiTagPhotoLists,
    photos,
    tagFilterMode,
    taggedPhotos,
  ]);

  const [selection, setSelection] = useState<SelectionState>(() => createEmptySelection());
  const [organizeModal, setOrganizeModal] = useState<{
    source: OrganizeSource;
    label: string;
  } | null>(null);
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    targetIds: number[];
  } | null>(null);
  const [trashConfirmPhotos, setTrashConfirmPhotos] = useState<PhotoSummary[] | null>(null);
  const [conflictModal, setConflictModal] = useState<{
    mode: "copy" | "move";
    targetDir: string;
    targetIds: number[];
    preflight: TransferPreflight;
  } | null>(null);
  const [busy, setBusy] = useState(false);

  const groups = useMemo(
    () => (grouped ? groupPhotosByMonth(displayPhotos) : []),
    [grouped, displayPhotos],
  );

  // 视觉展示顺序（确保 Shift 范围选与界面所见严格一致）
  const orderedPhotos = useMemo(
    () => (grouped ? groups.flatMap((g) => g.photos) : displayPhotos),
    [grouped, groups, displayPhotos],
  );
  const orderedIds = useMemo(
    () => orderedPhotos.map((p) => p.id),
    [orderedPhotos],
  );
  const photoMap = useMemo(
    () => new Map(orderedPhotos.map((p) => [p.id, p])),
    [orderedPhotos],
  );

  // 列表变动（删除、切换月份等）时清理已不在当前视图内的选中 ID
  useEffect(() => {
    const valid = new Set(orderedIds);
    setSelection((prev) => pruneSelection(prev, valid));
  }, [orderedIds]);

  const selectedPhotos = useMemo(
    () => orderedPhotos.filter((p) => selection.selectedIds.has(p.id)),
    [orderedPhotos, selection.selectedIds],
  );
  const selectedIdsList = useMemo(
    () => selectedPhotos.map((p) => p.id),
    [selectedPhotos],
  );
  const selectionMode = selection.selectedIds.size > 0;

  // 同步选中 ID 到全局 store，供侧边栏批量打标签使用
  useEffect(() => {
    setSelectedPhotoIds(selectedIdsList);
  }, [selectedIdsList, setSelectedPhotoIds]);

  useEffect(() => {
    return () => {
      setSelectedPhotoIds([]);
    };
  }, [setSelectedPhotoIds]);

  const resolvePhotosByIds = useCallback(
    (ids: number[]) =>
      ids
        .map((id) => photoMap.get(id))
        .filter((p): p is PhotoSummary => Boolean(p)),
    [photoMap],
  );

  const clearSelection = useCallback(() => {
    setSelection(createEmptySelection());
  }, []);

  const handleSelectAll = useCallback(() => {
    setSelection(selectAllPhotos(orderedIds));
  }, [orderedIds]);

  const handleInvertSelection = useCallback(() => {
    setSelection((prev) => invertSelection(prev, orderedIds));
  }, [orderedIds]);

  const handleCardClick = useCallback(
    (e: React.MouseEvent, photo: PhotoSummary) => {
      e.stopPropagation();
      setContextMenu(null);
      if (e.shiftKey) {
        setSelection((prev) =>
          selectRangeToPhoto(prev, orderedIds, photo.id, e.ctrlKey || e.metaKey),
        );
        return;
      }
      if (e.ctrlKey || e.metaKey) {
        setSelection((prev) => toggleSelectPhoto(prev, photo.id));
        return;
      }
      if (selectionMode) {
        setSelection((prev) => toggleSelectPhoto(prev, photo.id));
        return;
      }
      onOpen(photo);
    },
    [onOpen, orderedIds, selectionMode],
  );

  const handleToggleSelectCard = useCallback((photo: PhotoSummary) => {
    setContextMenu(null);
    setSelection((prev) => toggleSelectPhoto(prev, photo.id));
  }, []);

  const handleCardContextMenu = useCallback(
    (e: React.MouseEvent, photo: PhotoSummary) => {
      e.preventDefault();
      e.stopPropagation();
      const { nextSelection, targetIds } = resolveContextMenuSelection(
        selection,
        orderedIds,
        photo.id,
      );
      setSelection(nextSelection);
      setContextMenu({ x: e.clientX, y: e.clientY, targetIds });
    },
    [orderedIds, selection],
  );

  const handleOpenExternal = useCallback(
    async (photo: PhotoSummary) => {
      try {
        await api.openPhotoFile(photo.id);
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      }
    },
    [setOpFeedback],
  );

  const handleRevealInFolder = useCallback(
    async (photo: PhotoSummary) => {
      try {
        await api.revealPhotoInFolder(photo.id);
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      }
    },
    [setOpFeedback],
  );

  const handleCopyFiles = useCallback(
    async (ids: number[]) => {
      if (ids.length === 0) return;
      setBusy(true);
      try {
        const res = await api.copyPhotosToClipboard(ids);
        setOpFeedback(formatClipboardCopyFeedback(res));
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      } finally {
        setBusy(false);
      }
    },
    [setOpFeedback],
  );

  const handleCopyPaths = useCallback(
    async (ids: number[]) => {
      const items = resolvePhotosByIds(ids);
      if (items.length === 0) return;
      try {
        await copyTextToClipboard(items.map((p) => p.file_path).join("\n"));
        setOpFeedback({
          kind: "success",
          text:
            items.length === 1
              ? `已复制路径：${items[0].file_path}`
              : `已复制 ${items.length} 条照片文件路径到剪贴板`,
        });
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      }
    },
    [resolvePhotosByIds, setOpFeedback],
  );

  const handleBatchFavorite = useCallback(
    async (ids: number[], favorite: boolean) => {
      if (ids.length === 0) return;
      setBusy(true);
      try {
        const res = await setFavoritesBatch(ids, favorite);
        setOpFeedback(formatFavoriteFeedback(res.updated_ids.length, res.favorite));
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      } finally {
        setBusy(false);
      }
    },
    [setFavoritesBatch, setOpFeedback],
  );

  const executeTransfer = useCallback(
    async (
      mode: "copy" | "move",
      ids: number[],
      targetDir: string,
      policy: ConflictPolicy,
    ) => {
      setBusy(true);
      try {
        const res =
          mode === "copy"
            ? await copyPhotosToDir(ids, targetDir, policy)
            : await movePhotosToDir(ids, targetDir, policy);
        setOpFeedback(formatTransferFeedback(mode, res));
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      } finally {
        setBusy(false);
        setConflictModal(null);
      }
    },
    [copyPhotosToDir, movePhotosToDir, setOpFeedback],
  );

  const handleTransferStart = useCallback(
    async (mode: "copy" | "move", ids: number[]) => {
      if (ids.length === 0 || busy) return;
      let targetDir: string | null = null;
      try {
        targetDir = await api.pickFolder(
          mode === "copy" ? "选择要复制到的目标文件夹" : "选择要移动（剪切）到的目标文件夹",
        );
      } catch (err) {
        setOpFeedback({
          kind: "error",
          text: `无法打开系统文件夹选择器：${extractErrorMessage(err)}`,
        });
        return;
      }
      if (!targetDir) return;

      setBusy(true);
      try {
        const preflight = await api.inspectTransferConflicts(ids, targetDir);
        if (preflight.valid_count === 0) {
          const parts: string[] = [];
          if (preflight.missing.length > 0) {
            parts.push(`${preflight.missing.length} 张原文件已丢失`);
          }
          if (preflight.same_dir.length > 0) {
            parts.push(`${preflight.same_dir.length} 张已在目标文件夹中`);
          }
          setOpFeedback({
            kind: preflight.missing.length > 0 ? "error" : "notice",
            text:
              parts.length > 0
                ? `未执行${mode === "copy" ? "复制" : "移动"}：${parts.join(" · ")}`
                : "没有可操作的文件",
            details: [
              ...preflight.missing.slice(0, 3).map((m) => `${m.file_name}：${m.reason}`),
              ...preflight.same_dir.slice(0, 2).map((s) => `${s.file_name}：${s.reason}`),
            ],
          });
          setBusy(false);
          return;
        }

        if (preflight.conflicts.length > 0) {
          setBusy(false);
          setConflictModal({ mode, targetDir, targetIds: ids, preflight });
          return;
        }
      } catch (err) {
        setBusy(false);
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
        return;
      }

      await executeTransfer(mode, ids, targetDir, "skip");
    },
    [busy, executeTransfer, setOpFeedback],
  );

  const requestTrashConfirm = useCallback(
    (ids: number[]) => {
      const items = resolvePhotosByIds(ids);
      if (items.length === 0) return;
      setTrashConfirmPhotos(items);
    },
    [resolvePhotosByIds],
  );

  const handleConfirmTrash = useCallback(async () => {
    if (!trashConfirmPhotos || trashConfirmPhotos.length === 0) return;
    const ids = trashConfirmPhotos.map((p) => p.id);
    setBusy(true);
    try {
      const res = await trashPhotos(ids);
      setOpFeedback(formatTrashFeedback(res));
      setTrashConfirmPhotos(null);
      if (res.removed_ids.length > 0) {
        const removedSet = new Set(res.removed_ids);
        setSelection((prev) => {
          const next = new Set(prev.selectedIds);
          for (const id of removedSet) next.delete(id);
          return {
            selectedIds: next,
            anchorId: prev.anchorId && removedSet.has(prev.anchorId) ? null : prev.anchorId,
          };
        });
      }
    } catch (err) {
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusy(false);
    }
  }, [setOpFeedback, trashConfirmPhotos, trashPhotos]);

  // 给当前选中的照片批量打标签（标签不存在则新建）
  const handleBatchAddTag = useCallback(
    async (name: string): Promise<boolean> => {
      const ids = selectedIdsList;
      if (ids.length === 0) {
        setOpFeedback({ kind: "notice", text: "请先选中要打标签的照片" });
        return false;
      }
      try {
        const tag = await addTagToPhotos(ids, name);
        setOpFeedback({
          kind: "success",
          text: `已为 ${ids.length} 张照片添加标签「${tag.name}」`,
        });
        return true;
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
        return false;
      }
    },
    [addTagToPhotos, selectedIdsList, setOpFeedback],
  );

  // 键盘快捷键：Ctrl+A 全选 / Esc 取消选择 / Delete 移到回收站 / Ctrl+C 复制文件
  useEffect(() => {
    if (orderedIds.length === 0) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (trashConfirmPhotos || conflictModal) return;
      if (isEditableElement(e.target)) return;

      const mod = e.ctrlKey || e.metaKey;
      if (mod && e.key.toLowerCase() === "a") {
        e.preventDefault();
        setContextMenu(null);
        setSelection(selectAllPhotos(orderedIds));
        return;
      }
      if (e.key === "Escape") {
        if (contextMenu) {
          setContextMenu(null);
        } else if (selection.selectedIds.size > 0) {
          setSelection(createEmptySelection());
        }
        return;
      }
      if (e.key === "Delete" && selection.selectedIds.size > 0 && !busy) {
        e.preventDefault();
        setContextMenu(null);
        requestTrashConfirm(selectedIdsList);
        return;
      }
      if (mod && e.key.toLowerCase() === "c" && selection.selectedIds.size > 0 && !busy) {
        const textSelection = window.getSelection()?.toString();
        if (!textSelection) {
          e.preventDefault();
          void handleCopyFiles(selectedIdsList);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    busy,
    conflictModal,
    contextMenu,
    handleCopyFiles,
    orderedIds,
    requestTrashConfirm,
    selectedIdsList,
    selection.selectedIds.size,
    trashConfirmPhotos,
  ]);

  // 构造右键菜单分区（参考 digiKam ItemIconView 上下文菜单结构）
  const menuData = useMemo(() => {
    if (!contextMenu) return null;
    const targets = resolvePhotosByIds(contextMenu.targetIds);
    if (targets.length === 0) return null;
    const isMulti = targets.length > 1;
    const single = targets[0];
    const targetIds = targets.map((p) => p.id);
    const hasUnfav = targets.some((p) => !p.is_favorite);
    const hasFav = targets.some((p) => p.is_favorite);

    const sections: ContextMenuSection[] = [];

    // 1. 查看与定位区（单张）
    if (!isMulti) {
      const viewItems: ContextMenuItem[] = [
        {
          id: "open-internal",
          label: "打开查看",
          shortcut: "Enter",
          onSelect: () => onOpen(single),
        },
        {
          id: "open-external",
          label: "用默认程序打开",
          onSelect: () => void handleOpenExternal(single),
        },
        {
          id: "reveal-in-folder",
          label: "在资源管理器中显示",
          onSelect: () => void handleRevealInFolder(single),
        },
      ];
      sections.push({ id: "view", items: viewItems });
    }

    // 2. 剪贴板与文件转移区（复制/剪切移动）
    sections.push({
      id: "file-ops",
      items: [
        {
          id: "copy-files",
          label: isMulti ? `复制文件 (${targets.length} 张)` : "复制文件",
          shortcut: "Ctrl+C",
          disabled: busy,
          onSelect: () => void handleCopyFiles(targetIds),
        },
        {
          id: "copy-paths",
          label: isMulti ? `复制文件路径 (${targets.length} 条)` : "复制文件路径",
          onSelect: () => void handleCopyPaths(targetIds),
        },
        {
          id: "copy-to-dir",
          label: isMulti ? `复制到文件夹… (${targets.length} 张)` : "复制到文件夹…",
          disabled: busy,
          onSelect: () => void handleTransferStart("copy", targetIds),
        },
        {
          id: "move-to-dir",
          label: isMulti
            ? `移动到文件夹（剪切）… (${targets.length} 张)`
            : "移动到文件夹（剪切）…",
          disabled: busy,
          onSelect: () => void handleTransferStart("move", targetIds),
        },
        {
          id: "organize-export",
          label: isMulti
            ? `按分类整理导出… (${targets.length} 张)`
            : "按分类整理导出…",
          disabled: busy,
          onSelect: () =>
            setOrganizeModal({
              source: {
                kind: "photo_ids",
                ids: targetIds,
                preferred_tag_ids: effectiveTagIds,
              },
              label: `已选 ${targetIds.length} 张照片`,
            }),
        },
      ],
    });

    // 3. 收藏区
    const favItems = isMulti
      ? [
          ...(hasUnfav
            ? [
                {
                  id: "fav-all",
                  label: `全部加入收藏 (${targets.length} 张)`,
                  disabled: busy,
                  onSelect: () => void handleBatchFavorite(targetIds, true),
                },
              ]
            : []),
          ...(hasFav
            ? [
                {
                  id: "unfav-all",
                  label: `全部取消收藏 (${targets.length} 张)`,
                  disabled: busy,
                  onSelect: () => void handleBatchFavorite(targetIds, false),
                },
              ]
            : []),
        ]
      : [
          {
            id: "toggle-fav",
            label: single.is_favorite ? "★ 取消收藏" : "☆ 加入收藏",
            disabled: busy,
            onSelect: () => void toggleFavorite(single.id),
          },
        ];
    sections.push({ id: "favorites", items: favItems });

    // 4. 选择辅助区
    sections.push({
      id: "selection",
      items: [
        {
          id: "select-all",
          label: `全选 (${orderedIds.length} 张)`,
          shortcut: "Ctrl+A",
          onSelect: handleSelectAll,
        },
        ...(selection.selectedIds.size > 0
          ? [
              {
                id: "clear-selection",
                label: "取消选择",
                shortcut: "Esc",
                onSelect: clearSelection,
              },
            ]
          : []),
      ],
    });

    // 5. 危险区（置底，仅移到系统回收站）
    sections.push({
      id: "danger",
      items: [
        {
          id: "trash",
          label: isMulti ? `移到回收站 (${targets.length} 张)…` : "移到回收站…",
          shortcut: "Delete",
          danger: true,
          disabled: busy,
          onSelect: () => requestTrashConfirm(targetIds),
        },
      ],
    });

    const headerText = isMulti
      ? `已选中 ${targets.length} 张照片`
      : single.decode_status === "failed"
        ? `${single.file_name}（异常/可能缺失）`
        : single.file_name;

    return { headerText, sections };
  }, [
    busy,
    clearSelection,
    contextMenu,
    effectiveTagIds,
    handleBatchFavorite,
    handleCopyFiles,
    handleCopyPaths,
    handleOpenExternal,
    handleRevealInFolder,
    handleSelectAll,
    handleTransferStart,
    onOpen,
    orderedIds.length,
    requestTrashConfirm,
    resolvePhotosByIds,
    selection.selectedIds.size,
    toggleFavorite,
  ]);

  if (isTagFiltered && tagLoading && displayPhotos.length === 0) {
    return (
      <div className="flex h-full items-center justify-center text-xs text-moon-muted">
        正在加载标签照片…
      </div>
    );
  }

  if (displayPhotos.length === 0) {
    if (isTagFiltered) {
      return (
        <div className="flex h-full flex-col items-center justify-center gap-3 text-moon-muted">
          <span className="text-3xl opacity-40">🏷</span>
          <p className="font-serif text-lg text-moon">
            {isMultiTag
              ? tagFilterMode === "and"
                ? `同时包含所选 ${effectiveTagIds.length} 个标签的照片暂无结果`
                : `所选 ${effectiveTagIds.length} 个标签下暂无照片`
              : singleActiveTag
                ? `标签「${singleActiveTag.name}」下暂无照片`
                : "该标签下暂无照片"}
          </p>
          <div className="mt-1 flex items-center gap-2">
            {isMultiTag && tagFilterMode === "and" && (
              <button
                type="button"
                onClick={toggleTagFilterMode}
                className="rounded-full border border-[var(--border)] bg-white/[0.04] px-4 py-1.5 text-xs text-moon transition-colors hover:border-gold/50 hover:text-gold active:bg-white/[0.08]"
              >
                切换为「或」筛选
              </button>
            )}
            <button
              type="button"
              onClick={clearTagFilter}
              className="rounded-full border border-gold/40 bg-gold/10 px-4 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20 active:bg-gold/30"
            >
              查看全部照片
            </button>
          </div>
        </div>
      );
    }
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 text-moon-muted">
        <span className="text-4xl opacity-40">🎞</span>
        <p className="font-serif text-lg text-moon">将你的第一卷记忆放入映卷</p>
        <p className="text-xs">导入文件夹后，照片会自动按拍摄年月整理</p>
        {onImport && (
          <button
            type="button"
            onClick={onImport}
            className="mt-2 rounded-full bg-gold px-4 py-1.5 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e]"
          >
            + 导入文件夹
          </button>
        )}
      </div>
    );
  }

  const failedSelectedCount = selectedPhotos.filter(
    (p) => p.decode_status === "failed",
  ).length;
  const hasUnfavorited = selectedPhotos.some((p) => !p.is_favorite);
  const hasFavorited = selectedPhotos.some((p) => p.is_favorite);

  const renderCard = (p: PhotoSummary) => (
    <PhotoCard
      key={p.id}
      photo={p}
      selected={selection.selectedIds.has(p.id)}
      selectionMode={selectionMode}
      badge={badgeByPhotoId?.get(p.id)}
      onClick={handleCardClick}
      onDoubleClick={onOpen}
      onToggleSelect={handleToggleSelectCard}
      onContextMenu={handleCardContextMenu}
      onToggleFavorite={toggleFavorite}
    />
  );

  return (
    <div
      className="min-h-full"
      onClick={() => {
        if (contextMenu) setContextMenu(null);
        else if (selectionMode) clearSelection();
      }}
    >
      <BatchActionBar
        selectedCount={selectedPhotos.length}
        totalCount={orderedPhotos.length}
        failedSelectedCount={failedSelectedCount}
        hasUnfavorited={hasUnfavorited}
        hasFavorited={hasFavorited}
        busy={busy}
        onSelectAll={handleSelectAll}
        onInvertSelection={handleInvertSelection}
        onClearSelection={clearSelection}
        onFavoriteAll={() => void handleBatchFavorite(selectedIdsList, true)}
        onUnfavoriteAll={() => void handleBatchFavorite(selectedIdsList, false)}
        onCopyFiles={() => void handleCopyFiles(selectedIdsList)}
        onCopyPaths={() => void handleCopyPaths(selectedIdsList)}
        onCopyToFolder={() => void handleTransferStart("copy", selectedIdsList)}
        onMoveToFolder={() => void handleTransferStart("move", selectedIdsList)}
        onOrganizeExport={() =>
          setOrganizeModal({
            source: {
              kind: "photo_ids",
              ids: selectedIdsList,
              preferred_tag_ids: effectiveTagIds,
            },
            label: `已选 ${selectedIdsList.length} 张照片`,
          })
        }
        onTrash={() => requestTrashConfirm(selectedIdsList)}
        onAddTag={handleBatchAddTag}
      />

      {isTagFiltered && (
        <div
          className="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--border)] bg-ink-navy/60 px-6 py-2.5 text-xs"
          onClick={(e) => e.stopPropagation()}
        >
          <div className="flex flex-wrap items-center gap-2 text-moon">
            <span className="text-moon-muted">标签筛选：</span>
            {activeTags.map(({ id, tag }) => {
              const label = tag?.name ?? `#${id}`;
              return (
                <span
                  key={id}
                  title={label}
                  className={clsx(
                    "inline-flex items-center gap-1.5 rounded border px-2 py-0.5 text-[11px]",
                    tagChipClass(tag?.kind ?? "auto"),
                  )}
                >
                  <span
                    className={clsx(
                      "h-1.5 w-1.5 shrink-0 rounded-full",
                      tagDotClass(tag?.kind ?? "auto"),
                    )}
                    aria-hidden="true"
                  />
                  <span className={clsx("truncate", isLongTagName(label) && "max-w-[14ch]")}>
                    {label}
                  </span>
                </span>
              );
            })}
            {isMultiTag && (
              <button
                type="button"
                onClick={toggleTagFilterMode}
                title="切换多标签组合逻辑：与（同时具备全部标签）/ 或（具备任一标签）"
                className="rounded border border-gold/35 bg-gold/10 px-2 py-0.5 text-[11px] text-gold transition-colors hover:bg-gold/20 active:bg-gold/30"
              >
                {tagFilterMode === "and" ? "逻辑：与（交集）" : "逻辑：或（并集）"}
              </button>
            )}
            <span className="font-mono text-moon-muted">
              {displayPhotos.length}
              {!isMultiTag && singleActiveTag && singleActiveTag.photo_count > displayPhotos.length
                ? ` / ${singleActiveTag.photo_count}`
                : ""}{" "}
              张
            </span>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => {
                if (singleTagId != null && !isMultiTag) {
                  setOrganizeModal({
                    source: { kind: "tag_ids", tag_ids: [singleTagId] },
                    label: `来自标签筛选 · ${singleActiveTag?.name ?? `#${singleTagId}`}（全部照片）`,
                  });
                } else {
                  setOrganizeModal({
                    source: {
                      kind: "photo_ids",
                      ids: displayPhotos.map((p) => p.id),
                      preferred_tag_ids: effectiveTagIds,
                    },
                    label: `来自标签组合筛选 · 共 ${displayPhotos.length} 张照片`,
                  });
                }
              }}
              className="rounded border border-gold/45 bg-gold/12 px-2.5 py-0.5 text-xs text-gold transition-colors hover:bg-gold/22"
            >
              ✦ 整理导出…
            </button>
            <button
              type="button"
              onClick={clearTagFilter}
              className="rounded border border-[var(--border)] px-2.5 py-0.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold active:bg-white/[0.06]"
            >
              {isMultiTag ? "清除筛选" : "取消筛选"}
            </button>
          </div>
        </div>
      )}

      {!grouped ? (
        <div className={clsx(GRID_CLASS, "p-6")}>
          {displayPhotos.map(renderCard)}
        </div>
      ) : (
        <div className="pb-6">
          {groups.map((group, idx) => {
            const showYearDivider = idx > 0 && group.isYearStart && group.year !== null;
            return (
              <section
                key={group.key}
                aria-label={group.label}
                className={clsx(idx > 0 && !showYearDivider && "pt-2")}
              >
                {showYearDivider && (
                  <div
                    className="flex items-center gap-3 px-6 pb-1 pt-5"
                    aria-hidden="true"
                  >
                    <span className="font-mono text-[11px] tracking-[0.25em] text-gold/75">
                      {group.year}
                    </span>
                    <div className="h-px flex-1 bg-gradient-to-r from-gold/25 via-white/10 to-transparent" />
                  </div>
                )}
                <header
                  className={clsx(
                    "sticky z-10 flex items-baseline justify-between border-b border-[var(--border)] bg-ink/85 px-6 py-3 backdrop-blur-md",
                    selectionMode ? "top-[49px]" : "top-0",
                  )}
                >
                  <div className="flex items-center gap-2.5">
                    <span
                      className={clsx(
                        "h-3.5 w-0.5 rounded-full",
                        group.year !== null ? "bg-gold/80" : "bg-moon-muted/50",
                      )}
                    />
                    <h2 className="font-serif text-lg tracking-wide text-moon">
                      {group.label}
                    </h2>
                  </div>
                  <span className="font-mono text-xs text-moon-muted">
                    {group.photos.length} 张
                  </span>
                </header>
                <div className={clsx(GRID_CLASS, "px-6 pb-4 pt-4")}>
                  {group.photos.map(renderCard)}
                </div>
              </section>
            );
          })}
        </div>
      )}

      {singleTagId != null && tagHasMore && (
        <div
          className="flex justify-center pb-8 pt-2"
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            disabled={tagLoadingMore}
            onClick={() => void handleLoadMoreTagged()}
            className="rounded-full border border-gold/40 bg-gold/10 px-5 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20 disabled:opacity-45"
          >
            {tagLoadingMore ? "加载中…" : "加载更多"}
          </button>
        </div>
      )}

      {contextMenu && menuData && (
        <PhotoContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          headerText={menuData.headerText}
          sections={menuData.sections}
          onClose={() => setContextMenu(null)}
        />
      )}

      {trashConfirmPhotos && (
        <TrashConfirmModal
          photos={trashConfirmPhotos}
          busy={busy}
          onCancel={() => setTrashConfirmPhotos(null)}
          onConfirm={() => void handleConfirmTrash()}
        />
      )}

      {conflictModal && (
        <TransferConflictModal
          mode={conflictModal.mode}
          targetDir={conflictModal.targetDir}
          preflight={conflictModal.preflight}
          busy={busy}
          onCancel={() => setConflictModal(null)}
          onResolve={(policy) =>
            void executeTransfer(
              conflictModal.mode,
              conflictModal.targetIds,
              conflictModal.targetDir,
              policy,
            )
          }
        />
      )}

      <OrganizeExportModal
        open={Boolean(organizeModal)}
        source={organizeModal?.source ?? null}
        sourceLabel={organizeModal?.label ?? ""}
        onClose={() => setOrganizeModal(null)}
      />
    </div>
  );
}
