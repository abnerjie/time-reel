import { create } from "zustand";
import type {
  AutoTagCompleteEvent,
  AutoTagReport,
  AutoTagStartEvent,
  BatchFavoriteResult,
  BatchTransferResult,
  BatchTrashResult,
  ConflictPolicy,
  DataStorageInfo,
  LibraryFolder,
  LibraryStats,
  PhotoSummary,
  ScanProgress,
  ScanResult,
  TagWithCount,
  ThumbComplete,
  ThumbRebuildResult,
  ThumbStaleSummary,
} from "@/types";
import * as api from "@/services/api";
import { extractErrorMessage, formatAutoTagFeedback } from "@/utils/importFeedback";
import { formatThumbRebuildFeedback } from "@/utils/thumbMaintenance";
import type { OpFeedback } from "@/utils/photoOpsFeedback";
import type { TagFilterMode } from "@/utils/tags";

interface LibraryState {
  libraryPath: string | null;
  folders: LibraryFolder[];
  photos: PhotoSummary[];
  stats: LibraryStats | null;
  tags: TagWithCount[];
  /** 兼容单选旧调用：等于 activeTagIds[0] ?? null */
  activeTagId: number | null;
  /** 当前激活的标签筛选 ID 列表（支持 Ctrl/⌘ 多选） */
  activeTagIds: number[];
  /** 多选标签筛选模式：and=交集，or=并集 */
  tagFilterMode: TagFilterMode;
  /** 内存中记录的各标签最近点击筛选时间戳（用于「最近使用」排序） */
  tagLastUsedAt: Record<number, number>;
  selectedPhotoIds: number[];
  tagsRevision: number;
  scanning: boolean;
  progress: ScanProgress | null;
  /** 后台缩略图重建 / 历史 HEIC 自动恢复进度 */
  thumbMaintenance: ScanProgress | null;
  /** 全库陈旧缩略图检测摘要（不依赖全局 thumb_version） */
  staleThumbs: ThumbStaleSummary | null;
  /** 用户手动关闭当次顶栏陈旧缩略图可点提示 */
  staleThumbsBannerDismissed: boolean;
  /** 手动/自动触发缩略图重建运行中 */
  rebuildingThumbs: boolean;
  /** 最近一次缩略图重建结构化结果 */
  lastThumbRebuild: ThumbRebuildResult | null;
  /** 缩略图/预览图 URL 缓存版本号（重建缩略图或修复路径后递增，确保不重启即绕过旧图缓存） */
  thumbCacheRevision: number;
  /** 最近一次缩略图重建并刷新列表完成的时间戳（ms） */
  lastThumbRefreshedAt: number | null;
  /** 自动分类（含导入后后台自动分类与手动触发）运行中状态 */
  autoTagging: boolean;
  /** 自动分类触发来源（import / rescan / manual / heic_recovery） */
  autoTagTrigger: string | null;
  lastScan: ScanResult | null;
  scanError: string | null;
  /** 照片右键/批量文件操作后的反馈（成功/警告/错误） */
  opFeedback: OpFeedback | null;
  /** 当前数据目录与存储模式（便携 / 用户配置 / 只读回退） */
  storageInfo: DataStorageInfo | null;
  /** 用户手动关闭当次顶栏便携回退警告 */
  storageFallbackDismissed: boolean;
  importModalOpen: boolean;
  initialized: boolean;

  init: () => Promise<void>;
  /** 兼容旧调用：扫描/导入单个文件夹（增量追加，不覆盖已有库） */
  startScan: (path: string) => Promise<boolean>;
  /** 增量导入单个文件夹（追加到已有库） */
  importFolder: (path: string) => Promise<boolean>;
  /** 调用系统文件夹选择器并导入；若对话框不可用则回退打开手动路径弹窗 */
  pickAndImportFolder: () => Promise<boolean>;
  /** 重新扫描所有已导入的文件夹 */
  rescanAll: () => Promise<boolean>;
  refresh: () => Promise<void>;
  loadTags: () => Promise<void>;
  filterByTag: (tagId: number | null) => void;
  toggleTagFilter: (tagId: number, multi?: boolean) => void;
  setTagFilterMode: (mode: TagFilterMode) => void;
  toggleTagFilterMode: () => void;
  clearTagFilter: () => void;
  setSelectedPhotoIds: (ids: number[]) => void;
  addTagToPhotos: (photoIds: number[], name: string) => Promise<TagWithCount>;
  removeTagFromPhotos: (photoIds: number[], tagId: number) => Promise<void>;
  renameTag: (tagId: number, newName: string) => Promise<void>;
  deleteTag: (tagId: number) => Promise<void>;
  autoTagLibrary: (force?: boolean) => Promise<AutoTagReport>;
  toggleFavorite: (id: number) => Promise<void>;
  setFavoritesBatch: (ids: number[], favorite: boolean) => Promise<BatchFavoriteResult>;
  trashPhotos: (ids: number[]) => Promise<BatchTrashResult>;
  copyPhotosToDir: (
    ids: number[],
    targetDir: string,
    policy: ConflictPolicy,
  ) => Promise<BatchTransferResult>;
  movePhotosToDir: (
    ids: number[],
    targetDir: string,
    policy: ConflictPolicy,
  ) => Promise<BatchTransferResult>;
  setOpFeedback: (feedback: OpFeedback | null) => void;
  clearFeedback: () => void;
  refreshStaleThumbs: (resetDismiss?: boolean) => Promise<ThumbStaleSummary | null>;
  rebuildThumbnails: () => Promise<ThumbRebuildResult>;
  bumpThumbCacheRevision: () => void;
  dismissStaleThumbsBanner: () => void;
  refreshStorageInfo: () => Promise<DataStorageInfo | null>;
  dismissStorageFallbackBanner: () => void;
  openImportModal: () => void;
  closeImportModal: () => void;
  _onProgress: (p: ScanProgress) => void;
  _onComplete: (r: ScanResult) => void;
  _onThumbProgress: (p: ScanProgress) => void;
  _onThumbComplete: (r: ThumbComplete) => void;
  _onThumbsStaleDetected: (summary: ThumbStaleSummary) => void;
  _onAutoTagStart: (e: AutoTagStartEvent) => void;
  _onAutoTagComplete: (e: AutoTagCompleteEvent) => void;
}

const THUMB_REFRESH_INTERVAL_MS = 1500;
let lastThumbRefreshAt = 0;
let thumbRefreshInFlight = false;
let lastTagUsageClock = 0;

function nextTagUsageTimestamp(): number {
  const now = Date.now();
  lastTagUsageClock = now > lastTagUsageClock ? now : lastTagUsageClock + 1;
  return lastTagUsageClock;
}

function pruneActiveTagIds(activeTagIds: number[], tags: TagWithCount[]): number[] {
  if (activeTagIds.length === 0) return activeTagIds;
  const valid = new Set(tags.map((t) => t.id));
  const next = activeTagIds.filter((id) => valid.has(id));
  return next.length === activeTagIds.length ? activeTagIds : next;
}

export const useLibrary = create<LibraryState>((set, get) => ({
  libraryPath: null,
  folders: [],
  photos: [],
  stats: null,
  tags: [],
  activeTagId: null,
  activeTagIds: [],
  tagFilterMode: "and",
  tagLastUsedAt: {},
  selectedPhotoIds: [],
  tagsRevision: 0,
  scanning: false,
  progress: null,
  thumbMaintenance: null,
  staleThumbs: null,
  staleThumbsBannerDismissed: false,
  rebuildingThumbs: false,
  lastThumbRebuild: null,
  thumbCacheRevision: 0,
  lastThumbRefreshedAt: null,
  autoTagging: false,
  autoTagTrigger: null,
  lastScan: null,
  scanError: null,
  opFeedback: null,
  storageInfo: null,
  storageFallbackDismissed: false,
  importModalOpen: false,
  initialized: false,

  init: async () => {
    if (get().initialized) return;
    const [libraryPath, folders, storageInfo] = await Promise.all([
      api.getLibraryPath(),
      api.listLibraryFolders().catch(() => [] as LibraryFolder[]),
      api.getDataStorageInfo ? api.getDataStorageInfo().catch(() => null) : Promise.resolve(null),
    ]);
    set({
      libraryPath: libraryPath ?? folders[0]?.path ?? null,
      folders,
      storageInfo,
      initialized: true,
    });
    await get().refresh();
    // 启动后异步检测陈旧缩略图（不阻塞首屏渲染）
    void get().refreshStaleThumbs();
  },

  startScan: async (path) => get().importFolder(path),

  importFolder: async (path) => {
    const trimmed = path.trim();
    if (!trimmed) {
      set({ scanError: "请选择或输入有效的文件夹路径", lastScan: null });
      return false;
    }
    set({ scanning: true, progress: null, lastScan: null, scanError: null, opFeedback: null });
    try {
      await api.importFolder(trimmed);
      return true;
    } catch (err) {
      set({
        scanning: false,
        progress: null,
        scanError: extractErrorMessage(err),
      });
      return false;
    }
  },

  pickAndImportFolder: async () => {
    if (get().scanning) return false;
    let selected: string | null = null;
    try {
      selected = await api.pickFolder("选择要导入的照片文件夹");
    } catch {
      // 非 Tauri 环境或对话框插件不可用时，回退到手动路径弹窗
      set({ importModalOpen: true });
      return false;
    }
    if (!selected) {
      return false;
    }
    return get().importFolder(selected);
  },

  rescanAll: async () => {
    if (get().scanning) return false;
    set({ scanning: true, progress: null, lastScan: null, scanError: null, opFeedback: null });
    try {
      await api.rescanAllFolders();
      return true;
    } catch (err) {
      set({
        scanning: false,
        progress: null,
        scanError: extractErrorMessage(err),
      });
      return false;
    }
  },

  refresh: async () => {
    const [photos, stats, folders, libraryPath, tags] = await Promise.all([
      api.listAllPhotos(),
      api.getStats(),
      api.listLibraryFolders().catch(() => get().folders),
      api.getLibraryPath().catch(() => get().libraryPath),
      api.listTagsWithCounts().catch(() => get().tags),
    ]);
    const nextActiveTagIds = pruneActiveTagIds(get().activeTagIds, tags);
    set({
      photos,
      stats,
      folders,
      tags,
      activeTagIds: nextActiveTagIds,
      activeTagId: nextActiveTagIds[0] ?? null,
      libraryPath: libraryPath ?? folders[0]?.path ?? null,
    });
  },

  loadTags: async () => {
    const tags = await api.listTagsWithCounts();
    const nextActiveTagIds = pruneActiveTagIds(get().activeTagIds, tags);
    set({
      tags,
      activeTagIds: nextActiveTagIds,
      activeTagId: nextActiveTagIds[0] ?? null,
    });
  },

  filterByTag: (tagId) => {
    if (tagId == null) {
      set({ activeTagIds: [], activeTagId: null });
      return;
    }
    set((s) => ({
      activeTagIds: [tagId],
      activeTagId: tagId,
      tagLastUsedAt: {
        ...s.tagLastUsedAt,
        [tagId]: nextTagUsageTimestamp(),
      },
    }));
  },

  toggleTagFilter: (tagId, multi = false) => {
    set((s) => {
      if (!multi) {
        if (s.activeTagIds.length === 1 && s.activeTagIds[0] === tagId) {
          return { activeTagIds: [], activeTagId: null };
        }
        return {
          activeTagIds: [tagId],
          activeTagId: tagId,
          tagLastUsedAt: {
            ...s.tagLastUsedAt,
            [tagId]: nextTagUsageTimestamp(),
          },
        };
      }

      if (s.activeTagIds.includes(tagId)) {
        const next = s.activeTagIds.filter((id) => id !== tagId);
        return {
          activeTagIds: next,
          activeTagId: next[0] ?? null,
        };
      }

      const next = [...s.activeTagIds, tagId];
      return {
        activeTagIds: next,
        activeTagId: next[0] ?? null,
        tagLastUsedAt: {
          ...s.tagLastUsedAt,
          [tagId]: nextTagUsageTimestamp(),
        },
      };
    });
  },

  setTagFilterMode: (tagFilterMode) => set({ tagFilterMode }),

  toggleTagFilterMode: () =>
    set((s) => ({ tagFilterMode: s.tagFilterMode === "and" ? "or" : "and" })),

  clearTagFilter: () => set({ activeTagIds: [], activeTagId: null }),

  setSelectedPhotoIds: (selectedPhotoIds) => set({ selectedPhotoIds }),

  addTagToPhotos: async (photoIds, name) => {
    const tag = await api.addTagToPhotos(photoIds, name);
    await get().loadTags();
    set((s) => ({ tagsRevision: s.tagsRevision + 1 }));
    return tag;
  },

  removeTagFromPhotos: async (photoIds, tagId) => {
    await api.removeTagFromPhotos(photoIds, tagId);
    await get().loadTags();
    set((s) => ({ tagsRevision: s.tagsRevision + 1 }));
  },

  renameTag: async (tagId, newName) => {
    await api.renameTag(tagId, newName);
    await get().loadTags();
    set((s) => ({ tagsRevision: s.tagsRevision + 1 }));
  },

  deleteTag: async (tagId) => {
    await api.deleteTag(tagId);
    set((s) => {
      const nextIds = s.activeTagIds.filter((id) => id !== tagId);
      const { [tagId]: _removed, ...restLastUsed } = s.tagLastUsedAt;
      return {
        activeTagIds: nextIds,
        activeTagId: nextIds[0] ?? null,
        tagLastUsedAt: restLastUsed,
      };
    });
    await get().loadTags();
    set((s) => ({ tagsRevision: s.tagsRevision + 1 }));
  },

  autoTagLibrary: async (force = false) => {
    set({ autoTagging: true, autoTagTrigger: "manual" });
    try {
      const report = await api.autoTagLibrary(force);
      await get().loadTags();
      set((s) => ({ tagsRevision: s.tagsRevision + 1 }));
      return report;
    } finally {
      set({ autoTagging: false, autoTagTrigger: null });
    }
  },

  toggleFavorite: async (id) => {
    const fav = await api.toggleFavorite(id);
    set((s) => ({
      photos: s.photos.map((p) => (p.id === id ? { ...p, is_favorite: fav } : p)),
    }));
  },

  setFavoritesBatch: async (ids, favorite) => {
    const res = await api.setFavorites(ids, favorite);
    const updatedSet = new Set(res.updated_ids);
    set((s) => ({
      photos: s.photos.map((p) =>
        updatedSet.has(p.id) ? { ...p, is_favorite: res.favorite } : p,
      ),
    }));
    return res;
  },

  trashPhotos: async (ids) => {
    const res = await api.trashPhotos(ids);
    if (res.removed_ids.length > 0) {
      const removedSet = new Set(res.removed_ids);
      set((s) => ({
        photos: s.photos.filter((p) => !removedSet.has(p.id)),
        stats: s.stats
          ? {
              ...s.stats,
              photo_count: Math.max(0, s.stats.photo_count - res.removed_ids.length),
            }
          : s.stats,
      }));
      await get().refresh();
    }
    return res;
  },

  copyPhotosToDir: async (ids, targetDir, policy) => {
    return api.copyPhotosToDir(ids, targetDir, policy);
  },

  movePhotosToDir: async (ids, targetDir, policy) => {
    const res = await api.movePhotosToDir(ids, targetDir, policy);
    if (res.succeeded.length > 0) {
      const movedMap = new Map(res.succeeded.map((m) => [m.photo_id, m]));
      set((s) => ({
        photos: s.photos.map((p) => {
          const moved = movedMap.get(p.id);
          return moved
            ? { ...p, file_path: moved.new_path, file_name: moved.new_file_name }
            : p;
        }),
      }));
      await get().refresh();
    }
    return res;
  },

  setOpFeedback: (opFeedback) => set({ opFeedback }),

  clearFeedback: () => set({ lastScan: null, scanError: null, opFeedback: null }),

  refreshStaleThumbs: async (resetDismiss = false) => {
    try {
      const summary = await api.inspectStaleThumbnails();
      set((s) => ({
        staleThumbs: summary,
        staleThumbsBannerDismissed:
          resetDismiss || summary.stale_count === 0
            ? false
            : s.staleThumbs &&
                (s.staleThumbs.stale_count !== summary.stale_count ||
                  s.staleThumbs.missing_source_count !== summary.missing_source_count)
              ? false
              : s.staleThumbsBannerDismissed,
      }));
      return summary;
    } catch {
      return null;
    }
  },

  rebuildThumbnails: async () => {
    set({ rebuildingThumbs: true, lastThumbRebuild: null });
    try {
      const result = await api.rebuildThumbnails();
      set((s) => ({
        rebuildingThumbs: false,
        thumbMaintenance: null,
        lastThumbRebuild: result,
        thumbCacheRevision: s.thumbCacheRevision + 1,
        opFeedback: formatThumbRebuildFeedback(result),
      }));
      await get().refresh();
      await get().refreshStaleThumbs(false);
      set({ lastThumbRefreshedAt: Date.now() });
      return result;
    } catch (err) {
      set({ rebuildingThumbs: false, thumbMaintenance: null });
      throw err;
    }
  },

  bumpThumbCacheRevision: () =>
    set((s) => ({ thumbCacheRevision: s.thumbCacheRevision + 1 })),

  dismissStaleThumbsBanner: () => set({ staleThumbsBannerDismissed: true }),

  refreshStorageInfo: async () => {
    if (!api.getDataStorageInfo) return get().storageInfo;
    try {
      const info = await api.getDataStorageInfo();
      set({ storageInfo: info });
      return info;
    } catch {
      return get().storageInfo;
    }
  },

  dismissStorageFallbackBanner: () => set({ storageFallbackDismissed: true }),

  openImportModal: () => set({ importModalOpen: true }),
  closeImportModal: () => set({ importModalOpen: false }),

  _onProgress: (progress) => set({ progress }),
  _onComplete: (lastScan) => {
    set({
      lastScan,
      scanning: false,
      progress: null,
      scanError: lastScan.error ?? null,
    });
    void get().refresh();
    void get().refreshStaleThumbs(true);
  },
  _onThumbProgress: (thumbMaintenance) => {
    set({ thumbMaintenance });
    const now = Date.now();
    if (!thumbRefreshInFlight && now - lastThumbRefreshAt >= THUMB_REFRESH_INTERVAL_MS) {
      lastThumbRefreshAt = now;
      thumbRefreshInFlight = true;
      void get()
        .refresh()
        .finally(() => {
          thumbRefreshInFlight = false;
        });
    }
  },
  _onThumbComplete: (result) => {
    set((s) => ({
      thumbMaintenance: null,
      rebuildingThumbs: false,
      lastThumbRebuild: result,
      thumbCacheRevision:
        result.rebuilt > 0 ? s.thumbCacheRevision + 1 : s.thumbCacheRevision,
    }));
    void get()
      .refresh()
      .then(() => {
        set({ lastThumbRefreshedAt: Date.now() });
      });
    void get().refreshStaleThumbs(false);
  },
  _onThumbsStaleDetected: (summary) => {
    set((s) => ({
      staleThumbs: summary,
      staleThumbsBannerDismissed:
        summary.stale_count === 0
          ? false
          : s.staleThumbs &&
              (s.staleThumbs.stale_count !== summary.stale_count ||
                s.staleThumbs.missing_source_count !== summary.missing_source_count)
            ? false
            : s.staleThumbsBannerDismissed,
    }));
  },
  _onAutoTagStart: (event) => {
    set({ autoTagging: true, autoTagTrigger: event.trigger });
  },
  _onAutoTagComplete: (event) => {
    set((s) => ({
      autoTagging: false,
      autoTagTrigger: null,
      tagsRevision: s.tagsRevision + 1,
    }));
    void get()
      .loadTags()
      .catch(() => {
        // 忽略瞬态拉取异常，下次 refresh 会同步
      });
    if (event.trigger !== "manual") {
      if (event.report) {
        const importedCount =
          event.trigger === "import" || event.trigger === "rescan"
            ? get().lastScan?.imported
            : undefined;
        set({
          opFeedback: formatAutoTagFeedback(event.report, importedCount),
        });
      } else if (event.error) {
        // 后台自动分类失败不影响导入结果，仅记录警告日志不覆盖导入反馈
        console.warn("[auto-tag] background auto-tag failed:", event.error);
      }
    }
  },
}));

/** 在 App 挂载时调用一次：初始化 + 订阅扫描、缩略图恢复、可用性校验与自动分类事件 */
export async function bootstrapLibrary(): Promise<() => void> {
  const [
    unProg,
    unDone,
    unThumbProg,
    unThumbDone,
    unThumbStale,
    unAutoTagStart,
    unAutoTagDone,
    unAvailUpdated,
  ] = await Promise.all([
    api.onScanProgress((p) => useLibrary.getState()._onProgress(p)),
    api.onScanComplete((r) => useLibrary.getState()._onComplete(r)),
    api.onThumbsProgress((p) => useLibrary.getState()._onThumbProgress(p)),
    api.onThumbsComplete((r) => useLibrary.getState()._onThumbComplete(r)),
    api.onThumbsStaleDetected((s) => useLibrary.getState()._onThumbsStaleDetected(s)),
    api.onAutoTagStart((e) => useLibrary.getState()._onAutoTagStart(e)),
    api.onAutoTagComplete((e) => useLibrary.getState()._onAutoTagComplete(e)),
    api.onLibraryAvailabilityUpdated(() => {
      void useLibrary.getState().refresh();
    }),
  ]);
  await useLibrary.getState().init();
  return () => {
    unProg();
    unDone();
    unThumbProg();
    unThumbDone();
    unThumbStale();
    unAutoTagStart();
    unAutoTagDone();
    unAvailUpdated();
  };
}
