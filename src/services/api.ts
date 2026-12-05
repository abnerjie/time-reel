import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { convertFileSrc } from "@tauri-apps/api/core";
import type {
  LibraryStats,
  PhotoDetail,
  PhotoSummary,
  ScanProgress,
  ScanResult,
} from "@/types";

/** 扫描照片库（后台任务，进度经事件推送） */
export function scanLibrary(path: string): Promise<void> {
  return invoke("scan_library", { path });
}

export function listPhotos(offset: number, limit: number): Promise<PhotoSummary[]> {
  return invoke("list_photos", { offset, limit });
}

/** 胶片轨道：一次取回全部摘要（MVP 量级 OK） */
export function listFilmstrip(): Promise<PhotoSummary[]> {
  return invoke("list_filmstrip");
}

export function getPhoto(id: number): Promise<PhotoDetail> {
  return invoke("get_photo", { id });
}

export function getStats(): Promise<LibraryStats> {
  return invoke("get_stats");
}

export function toggleFavorite(id: number): Promise<boolean> {
  return invoke("toggle_favorite", { id });
}

export function getLibraryPath(): Promise<string | null> {
  return invoke("get_library_path");
}

export function onScanProgress(cb: (p: ScanProgress) => void): Promise<UnlistenFn> {
  return listen<ScanProgress>("scan://progress", (e) => cb(e.payload));
}

export function onScanComplete(cb: (r: ScanResult) => void): Promise<UnlistenFn> {
  return listen<ScanResult>("scan://complete", (e) => cb(e.payload));
}

/** 本地缩略图路径 → WebView 可加载的 asset:// URL */
export function thumbUrl(path: string | null): string | null {
  return path ? convertFileSrc(path) : null;
}
