import { create } from "zustand";
import type { LibraryStats, PhotoSummary, ScanProgress, ScanResult } from "@/types";
import * as api from "@/services/api";

interface LibraryState {
  libraryPath: string | null;
  photos: PhotoSummary[];
  stats: LibraryStats | null;
  scanning: boolean;
  progress: ScanProgress | null;
  lastScan: ScanResult | null;
  initialized: boolean;

  init: () => Promise<void>;
  startScan: (path: string) => Promise<void>;
  refresh: () => Promise<void>;
  toggleFavorite: (id: number) => Promise<void>;
  _onProgress: (p: ScanProgress) => void;
  _onComplete: (r: ScanResult) => void;
}

export const useLibrary = create<LibraryState>((set, get) => ({
  libraryPath: null,
  photos: [],
  stats: null,
  scanning: false,
  progress: null,
  lastScan: null,
  initialized: false,

  init: async () => {
    if (get().initialized) return;
    const libraryPath = await api.getLibraryPath();
    set({ libraryPath, initialized: true });
    await get().refresh();
  },

  startScan: async (path) => {
    set({ scanning: true, progress: null, lastScan: null, libraryPath: path });
    await api.scanLibrary(path);
  },

  refresh: async () => {
    const [photos, stats] = await Promise.all([api.listFilmstrip(), api.getStats()]);
    set({ photos, stats });
  },

  toggleFavorite: async (id) => {
    const fav = await api.toggleFavorite(id);
    set((s) => ({
      photos: s.photos.map((p) => (p.id === id ? { ...p, is_favorite: fav } : p)),
    }));
  },

  _onProgress: (progress) => set({ progress }),
  _onComplete: (lastScan) => {
    set({ lastScan, scanning: false, progress: null });
    void get().refresh();
  },
}));

/** 在 App 挂载时调用一次：初始化 + 订阅扫描事件 */
export async function bootstrapLibrary(): Promise<() => void> {
  const [unProg, unDone] = await Promise.all([
    api.onScanProgress((p) => useLibrary.getState()._onProgress(p)),
    api.onScanComplete((r) => useLibrary.getState()._onComplete(r)),
  ]);
  await useLibrary.getState().init();
  return () => {
    unProg();
    unDone();
  };
}
