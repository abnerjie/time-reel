import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AutoTagCompleteEvent,
  AutoTagReport,
  AutoTagStartEvent,
  BatchFavoriteResult,
  BatchTransferResult,
  BatchTrashResult,
  ClipboardCopyResult,
  ConflictPolicy,
  ConvertToPortableReport,
  DataStorageInfo,
  FaceScanStatus,
  LibraryAvailabilityReport,
  LibraryFolder,
  LibraryHealthSummary,
  LibraryStats,
  OfflinePhotoExportReport,
  OrganizeExportReport,
  OrganizePreview,
  OrganizeProgress,
  OrganizeRequest,
  ParsedSearchQuery,
  PersonAlias,
  PersonSummary,
  PhotoDetail,
  PhotoSummary,
  PlacesOverview,
  PurgeOfflinePreview,
  PurgeOfflineResult,
  RelocateApplyReport,
  RelocateMissingSample,
  RelocatePreview,
  ResolveAmbiguousResult,
  ScanProgress,
  ScanResult,
  SearchRequest,
  SearchResponse,
  SearchSuggestions,
  SemanticIndexProgress,
  SemanticIndexReport,
  SemanticIndexStatus,
  SemanticSettingsPatch,
  TagWithCount,
  ThumbComplete,
  ThumbRebuildResult,
  ThumbStaleSummary,
  TransferPreflight,
} from "@/types";

/** 扫描照片库（后台任务，进度经事件推送；保留向后兼容） */
export function scanLibrary(path: string): Promise<void> {
  return invoke("scan_library", { path });
}

/** 增量导入单个照片文件夹（不覆盖已有库） */
export function importFolder(path: string): Promise<void> {
  return invoke("import_folder", { path });
}

/** 重新扫描所有已导入的照片文件夹 */
export function rescanAllFolders(): Promise<void> {
  return invoke("rescan_all_folders");
}

/** 获取所有已导入的照片文件夹列表 */
export function listLibraryFolders(): Promise<LibraryFolder[]> {
  return invoke("list_library_folders");
}

/** 打开系统原生文件夹选择框；取消选择返回 null */
export async function pickFolder(title = "选择要导入的照片文件夹"): Promise<string | null> {
  const selected = await open({
    directory: true,
    multiple: false,
    title,
  });
  if (typeof selected === "string" && selected.trim()) {
    return selected;
  }
  return null;
}

const ALL_PHOTOS_PAGE_SIZE = 5000;

export function listPhotos(offset: number, limit: number): Promise<PhotoSummary[]> {
  return invoke("list_photos", { offset, limit });
}

/** 分页拉取全部照片摘要（按拍摄时间倒序） */
export async function listAllPhotos(): Promise<PhotoSummary[]> {
  const all: PhotoSummary[] = [];
  let offset = 0;
  while (true) {
    const batch = await listPhotos(offset, ALL_PHOTOS_PAGE_SIZE);
    all.push(...batch);
    if (batch.length < ALL_PHOTOS_PAGE_SIZE) {
      break;
    }
    offset += batch.length;
  }
  return all;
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

export function setFavorites(ids: number[], favorite: boolean): Promise<BatchFavoriteResult> {
  return invoke("set_favorites", { ids, favorite });
}

export function openPhotoFile(id: number): Promise<void> {
  return invoke("open_photo_file", { id });
}

export function revealPhotoInFolder(id: number): Promise<void> {
  return invoke("reveal_photo_in_folder", { id });
}

export function copyPhotosToClipboard(ids: number[]): Promise<ClipboardCopyResult> {
  return invoke("copy_photos_to_clipboard", { ids });
}

export function inspectTransferConflicts(
  ids: number[],
  targetDir: string,
): Promise<TransferPreflight> {
  return invoke("inspect_transfer_conflicts", { ids, targetDir });
}

export function copyPhotosToDir(
  ids: number[],
  targetDir: string,
  conflictPolicy: ConflictPolicy,
): Promise<BatchTransferResult> {
  return invoke("copy_photos_to_dir", { ids, targetDir, conflictPolicy });
}

export function movePhotosToDir(
  ids: number[],
  targetDir: string,
  conflictPolicy: ConflictPolicy,
): Promise<BatchTransferResult> {
  return invoke("move_photos_to_dir", { ids, targetDir, conflictPolicy });
}

export function trashPhotos(ids: number[]): Promise<BatchTrashResult> {
  return invoke("trash_photos", { ids });
}

export function listTagsWithCounts(): Promise<TagWithCount[]> {
  return invoke("list_tags_with_counts");
}

export function photosByTag(
  tagId: number,
  offset: number,
  limit: number,
): Promise<PhotoSummary[]> {
  return invoke("photos_by_tag", { tagId, offset, limit });
}

export function addTagToPhotos(
  photoIds: number[],
  name: string,
): Promise<TagWithCount> {
  return invoke("add_tag_to_photos", { photoIds, name });
}

export function removeTagFromPhotos(
  photoIds: number[],
  tagId: number,
): Promise<void> {
  return invoke("remove_tag_from_photos", { photoIds, tagId });
}

export function renameTag(tagId: number, newName: string): Promise<void> {
  return invoke("rename_tag", { tagId, newName });
}

export function deleteTag(tagId: number): Promise<void> {
  return invoke("delete_tag", { tagId });
}

export function tagsForPhoto(photoId: number): Promise<TagWithCount[]> {
  return invoke("tags_for_photo", { photoId });
}

export function autoTagLibrary(force = false): Promise<AutoTagReport> {
  return invoke("auto_tag_library", { force });
}

export function listPlaces(): Promise<PlacesOverview> {
  return invoke("list_places");
}

export function getFaceScanStatus(): Promise<FaceScanStatus> {
  return invoke("get_face_scan_status");
}

export function startFaceScan(): Promise<FaceScanStatus> {
  return invoke("start_face_scan");
}

export function cancelFaceScan(): Promise<void> {
  return invoke("cancel_face_scan");
}

export function listPeople(): Promise<PersonSummary[]> {
  return invoke("list_people");
}

export function getPerson(personId: number): Promise<PersonSummary | null> {
  return invoke("get_person", { personId });
}

export function photosByPerson(
  personId: number,
  offset: number,
  limit: number,
): Promise<PhotoSummary[]> {
  return invoke("photos_by_person", { personId, offset, limit });
}

export function renamePerson(
  personId: number,
  name: string,
): Promise<PersonSummary | null> {
  return invoke("rename_person", { personId, name });
}

export function mergePeople(sourceId: number, targetId: number): Promise<void> {
  return invoke("merge_people", { sourceId, targetId });
}

export function addTagToPersonPhotos(
  personId: number,
  photoIds: number[],
  name: string,
): Promise<TagWithCount> {
  return invoke("add_tag_to_person_photos", { personId, photoIds, name });
}

export function getLibraryPath(): Promise<string | null> {
  return invoke("get_library_path");
}

// ───────────────────────── 智能搜索（Phase S1） ─────────────────────────

export function parseSearchQuery(query: string): Promise<ParsedSearchQuery> {
  return invoke("parse_search_query", { query });
}

export function searchPhotos(req: SearchRequest): Promise<SearchResponse> {
  return invoke("search_photos", { req });
}

export function getSearchSuggestions(): Promise<SearchSuggestions> {
  return invoke("get_search_suggestions");
}

export function listSearchHistory(limit = 10): Promise<string[]> {
  return invoke("list_search_history", { limit });
}

export function listPersonAliases(): Promise<PersonAlias[]> {
  return invoke("list_person_aliases");
}

export function upsertPersonAlias(
  alias: string,
  personId: number,
  isSelf = false,
): Promise<void> {
  return invoke("upsert_person_alias", { alias, personId, isSelf });
}

export function deletePersonAlias(alias: string): Promise<void> {
  return invoke("delete_person_alias", { alias });
}

// ───────────────────────── 语义索引引擎（Phase S2.1） ─────────────────────────

export function getSearchIndexStatus(reverify = false): Promise<SemanticIndexStatus> {
  return invoke("get_search_index_status", { reverify });
}

export function startSearchIndex(rebuild = false): Promise<SemanticIndexStatus> {
  return invoke("start_search_index", { rebuild });
}

export function pauseSearchIndex(): Promise<void> {
  return invoke("pause_search_index");
}

export function cancelSearchIndex(): Promise<void> {
  return invoke("cancel_search_index");
}

export function downloadSearchModels(baseUrl?: string | null): Promise<SemanticIndexStatus> {
  return invoke("download_search_models", { baseUrl: baseUrl ?? null });
}

export function updateSearchSettings(patch: SemanticSettingsPatch): Promise<SemanticIndexStatus> {
  return invoke("update_search_settings", { patch });
}

export function onSearchIndexProgress(
  cb: (p: SemanticIndexProgress) => void,
): Promise<UnlistenFn> {
  return listen<SemanticIndexProgress>("search://index-progress", (e) => cb(e.payload));
}

export function onSearchIndexComplete(
  cb: (r: SemanticIndexReport) => void,
): Promise<UnlistenFn> {
  return listen<SemanticIndexReport>("search://index-complete", (e) => cb(e.payload));
}

export function onScanProgress(cb: (p: ScanProgress) => void): Promise<UnlistenFn> {
  return listen<ScanProgress>("scan://progress", (e) => cb(e.payload));
}

export function onScanComplete(cb: (r: ScanResult) => void): Promise<UnlistenFn> {
  return listen<ScanResult>("scan://complete", (e) => cb(e.payload));
}

export function onThumbsProgress(cb: (p: ScanProgress) => void): Promise<UnlistenFn> {
  return listen<ScanProgress>("thumbs://progress", (e) => cb(e.payload));
}

export function onThumbsComplete(cb: (r: ThumbComplete) => void): Promise<UnlistenFn> {
  return listen<ThumbComplete>("thumbs://complete", (e) => cb(e.payload));
}

export function inspectStaleThumbnails(): Promise<ThumbStaleSummary> {
  return invoke("inspect_stale_thumbnails");
}

export function rebuildThumbnails(): Promise<ThumbRebuildResult> {
  return invoke("rebuild_thumbnails");
}

export function onThumbsStaleDetected(
  cb: (s: ThumbStaleSummary) => void,
): Promise<UnlistenFn> {
  return listen<ThumbStaleSummary>("thumbs://stale-detected", (e) => cb(e.payload));
}

export function onAutoTagStart(cb: (e: AutoTagStartEvent) => void): Promise<UnlistenFn> {
  return listen<AutoTagStartEvent>("autotag://start", (e) => cb(e.payload));
}

export function onAutoTagComplete(cb: (e: AutoTagCompleteEvent) => void): Promise<UnlistenFn> {
  return listen<AutoTagCompleteEvent>("autotag://complete", (e) => cb(e.payload));
}

// ───────────────────────── 按智能分类整理导出 ─────────────────────────

export function previewOrganizeExport(req: OrganizeRequest): Promise<OrganizePreview> {
  return invoke("preview_organize_export", { req });
}

export function startOrganizeExport(req: OrganizeRequest): Promise<OrganizeProgress> {
  return invoke("start_organize_export", { req });
}

export function cancelOrganizeExport(): Promise<void> {
  return invoke("cancel_organize_export");
}

export function openDirectoryInExplorer(path: string): Promise<void> {
  return invoke("open_directory_in_explorer", { path });
}

export function onOrganizeProgress(cb: (p: OrganizeProgress) => void): Promise<UnlistenFn> {
  return listen<OrganizeProgress>("organize://progress", (e) => cb(e.payload));
}

export function onOrganizeComplete(cb: (r: OrganizeExportReport) => void): Promise<UnlistenFn> {
  return listen<OrganizeExportReport>("organize://complete", (e) => cb(e.payload));
}

// ───────────────────────── 照片库健康检查与自动重定位 ─────────────────────────

export function getLibraryHealthSummary(): Promise<LibraryHealthSummary> {
  return invoke("get_library_health_summary");
}

export function verifyLibraryAvailability(): Promise<LibraryAvailabilityReport> {
  return invoke("verify_library_availability");
}

export function previewRelocateMissing(): Promise<RelocatePreview> {
  return invoke("preview_relocate_missing");
}

export function applyRelocateMissing(): Promise<RelocateApplyReport> {
  return invoke("apply_relocate_missing");
}

export function resolveAmbiguousRelocate(
  photoId: number,
  chosenPath: string,
): Promise<ResolveAmbiguousResult> {
  return invoke("resolve_ambiguous_relocate", { photoId, chosenPath });
}

export function listOfflinePhotos(): Promise<RelocateMissingSample[]> {
  return invoke("list_offline_photos");
}

export function exportOfflinePhotosList(targetPath: string): Promise<OfflinePhotoExportReport> {
  return invoke("export_offline_photos_list", { targetPath });
}

export function previewPurgeOffline(): Promise<PurgeOfflinePreview> {
  return invoke("preview_purge_offline");
}

export function purgeOfflinePhotos(): Promise<PurgeOfflineResult> {
  return invoke("purge_offline_photos");
}

export async function pickOfflineManifestSavePath(
  defaultPath = "time-reel-offline-photos.csv",
): Promise<string | null> {
  const selected = await save({
    title: "导出离线照片清单",
    defaultPath,
    filters: [{ name: "CSV 清单", extensions: ["csv"] }],
  });
  if (typeof selected === "string" && selected.trim()) {
    return selected;
  }
  return null;
}

export function onLibraryAvailabilityUpdated(
  cb: (r: LibraryAvailabilityReport) => void,
): Promise<UnlistenFn> {
  return listen<LibraryAvailabilityReport>("library://availability-updated", (e) => cb(e.payload));
}

// ───────────────────────── 数据与存储（便携模式） ─────────────────────────

export function getDataStorageInfo(): Promise<DataStorageInfo> {
  return invoke("get_data_storage_info");
}

export function convertToPortableMode(): Promise<ConvertToPortableReport> {
  return invoke("convert_to_portable_mode");
}

/** 本地缩略图路径 → WebView 可加载的 asset:// URL（可选版本参数用于重建后绕过旧图缓存） */
export function thumbUrl(
  path: string | null,
  cacheVersion?: string | number | null,
): string | null {
  if (!path) return null;
  const base = convertFileSrc(path);
  if (
    cacheVersion === undefined ||
    cacheVersion === null ||
    cacheVersion === "" ||
    cacheVersion === 0
  ) {
    return base;
  }
  const sep = base.includes("?") ? "&" : "?";
  return `${base}${sep}v=${encodeURIComponent(String(cacheVersion))}`;
}
