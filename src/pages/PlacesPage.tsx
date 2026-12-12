import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import clsx from "clsx";
import * as api from "@/services/api";
import { thumbUrl } from "@/services/api";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import { OrganizeExportModal } from "@/components/OrganizeExportModal";
import { extractErrorMessage, formatAutoTagFeedback } from "@/utils/importFeedback";
import {
  buildPlaceDisplaySections,
  buildPlacesExportSelection,
  findSelectedPlace,
  formatPlaceDateSpan,
  listExportablePlaceTagIds,
  togglePlaceGroupSelection,
  togglePlaceSelection,
} from "@/utils/places";
import type { PhotoSummary, PlaceSummary, PlacesOverview } from "@/types";

const PLACE_PHOTOS_PAGE_SIZE = 200;

function PlaceCard({
  place,
  checked,
  onToggleCheck,
  onSelect,
}: {
  place: PlaceSummary;
  checked: boolean;
  onToggleCheck: (tagId: number) => void;
  onSelect: (tagId: number) => void;
}) {
  const thumbCacheRevision = useLibrary((s) => s.thumbCacheRevision);
  const coverSrc = thumbUrl(place.cover_thumb_path, thumbCacheRevision);
  const dateSpan = formatPlaceDateSpan(place.earliest_taken_at, place.latest_taken_at);
  const title = place.is_fallback ? "未解析地点（有坐标）" : place.name;
  const canCheck = place.photo_count > 0;

  return (
    <div
      className={clsx(
        "group relative flex flex-col overflow-hidden rounded-lg border text-left transition-all duration-200 ease-cinema focus-within:ring-2 focus-within:ring-gold/60",
        checked
          ? "border-gold/75 bg-gold/12 shadow-[0_0_0_1px_rgba(212,175,122,0.25),0_14px_40px_rgba(0,0,0,0.45)]"
          : "border-[var(--border)] bg-ink-navy/50 hover:border-gold/50 hover:bg-ink-navy/80 hover:shadow-[0_14px_40px_rgba(0,0,0,0.45)]",
      )}
    >
      <label
        onClick={(e) => e.stopPropagation()}
        title={
          canCheck
            ? checked
              ? `取消选择「${title}」`
              : `勾选「${title}」用于整理导出`
            : "该地点暂无可导出照片"
        }
        className={clsx(
          "absolute left-2.5 top-2.5 z-10 flex h-6 w-6 items-center justify-center rounded-md border backdrop-blur-sm transition-all",
          checked
            ? "border-gold/80 bg-ink/90 opacity-100"
            : "border-white/20 bg-black/55 opacity-85 hover:border-gold/60 hover:opacity-100",
          canCheck ? "cursor-pointer" : "cursor-not-allowed opacity-35",
        )}
      >
        <input
          type="checkbox"
          disabled={!canCheck}
          checked={checked}
          onChange={() => onToggleCheck(place.tag_id)}
          aria-label={`选择地点 ${title}`}
          className="h-3.5 w-3.5 cursor-pointer accent-[#d4af7a] disabled:cursor-not-allowed"
        />
      </label>

      <button
        type="button"
        onClick={() => onSelect(place.tag_id)}
        aria-label={`${title}，共 ${place.photo_count} 张照片`}
        className="flex flex-1 flex-col text-left focus:outline-none"
      >
        <div className="relative aspect-[4/3] w-full overflow-hidden bg-black/50">
          {coverSrc ? (
            <img
              src={coverSrc}
              alt={title}
              loading="lazy"
              draggable={false}
              className="h-full w-full object-cover transition-transform duration-500 ease-cinema group-hover:scale-[1.04]"
            />
          ) : (
            <div className="flex h-full w-full flex-col items-center justify-center gap-1.5 bg-gradient-to-br from-ink-navy via-ink to-black text-moon-muted/50">
              <span className="text-3xl" aria-hidden="true">
                ◇
              </span>
              <span className="text-[11px]">暂无封面缩略图</span>
            </div>
          )}
          <div
            className="pointer-events-none absolute inset-x-0 bottom-0 h-14 bg-gradient-to-t from-black/75 via-black/25 to-transparent"
            aria-hidden="true"
          />
          <span className="absolute right-2.5 top-2.5 rounded-full border border-white/10 bg-black/60 px-2.5 py-0.5 font-mono text-[11px] tabular-nums text-gold backdrop-blur-sm">
            {place.photo_count} 张
          </span>
        </div>

        <div className="flex flex-1 flex-col justify-between px-4 py-3">
          <h3
            className={clsx(
              "truncate font-serif text-base tracking-wide transition-colors group-hover:text-gold",
              checked ? "text-gold" : "text-moon",
            )}
            title={title}
          >
            {title}
          </h3>
          <div className="mt-1 flex items-center justify-between gap-2 text-[11px] text-moon-muted">
            <span className="shrink-0 font-mono tabular-nums">
              {place.photo_count} 张照片
            </span>
            {dateSpan && <span className="truncate text-moon-muted/75">{dateSpan}</span>}
          </div>
        </div>
      </button>
    </div>
  );
}

/** 「地点」页面：展示已解析出的地点卡片网格，点击进入该地点的照片视图 */
export function PlacesPage() {
  const photos = useLibrary((s) => s.photos);
  const stats = useLibrary((s) => s.stats);
  const tagsRevision = useLibrary((s) => s.tagsRevision);
  const autoTagging = useLibrary((s) => s.autoTagging);
  const scanning = useLibrary((s) => s.scanning);
  const autoTagLibrary = useLibrary((s) => s.autoTagLibrary);
  const pickAndImportFolder = useLibrary((s) => s.pickAndImportFolder);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);

  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const detailScrollRef = useRef<HTMLDivElement>(null);

  const tagParam = searchParams.get("tag");
  const selectedTagId = useMemo(() => {
    if (!tagParam) return null;
    const n = Number(tagParam);
    return Number.isInteger(n) && n > 0 ? n : null;
  }, [tagParam]);

  const [overview, setOverview] = useState<PlacesOverview | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);

  const [placePhotos, setPlacePhotos] = useState<PhotoSummary[]>([]);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailLoadingMore, setDetailLoadingMore] = useState(false);
  const [detailHasMore, setDetailHasMore] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);

  // 列表层多选导出状态
  const [checkedPlaceTagIds, setCheckedPlaceTagIds] = useState<number[]>([]);
  const [batchExportOpen, setBatchExportOpen] = useState(false);

  // 拉取地点聚合总览（标签变化、导入或删除照片时自动刷新）
  useEffect(() => {
    let alive = true;
    setLoading((prev) => (overview === null ? true : prev));
    setLoadError(null);
    api
      .listPlaces()
      .then((data) => {
        if (!alive) return;
        setOverview(data);
      })
      .catch((err) => {
        if (!alive) return;
        setLoadError(extractErrorMessage(err));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tagsRevision, photos.length, reloadNonce]);

  const selectedPlace = useMemo(
    () => findSelectedPlace(overview, tagParam),
    [overview, tagParam],
  );

  // 地点列表变化时自动清理已失效或无照片的选中项
  const exportablePlaceTagIds = useMemo(
    () => listExportablePlaceTagIds(overview),
    [overview],
  );
  useEffect(() => {
    const valid = new Set(exportablePlaceTagIds);
    setCheckedPlaceTagIds((prev) => {
      const next = prev.filter((id) => valid.has(id));
      return next.length === prev.length ? prev : next;
    });
  }, [exportablePlaceTagIds]);

  const checkedPlaceSet = useMemo(
    () => new Set(checkedPlaceTagIds),
    [checkedPlaceTagIds],
  );

  const placeExportSelection = useMemo(
    () => buildPlacesExportSelection(overview, checkedPlaceTagIds),
    [overview, checkedPlaceTagIds],
  );

  const placeSections = useMemo(
    () => buildPlaceDisplaySections(overview?.places ?? []),
    [overview],
  );

  const handleTogglePlaceCheck = useCallback((tagId: number) => {
    setCheckedPlaceTagIds((prev) => togglePlaceSelection(prev, tagId));
  }, []);

  const handleToggleRegionCheck = useCallback((groupTagIds: number[]) => {
    setCheckedPlaceTagIds((prev) => togglePlaceGroupSelection(prev, groupTagIds));
  }, []);

  const handleToggleSelectAllPlaces = useCallback(() => {
    setCheckedPlaceTagIds((prev) =>
      togglePlaceGroupSelection(prev, exportablePlaceTagIds),
    );
  }, [exportablePlaceTagIds]);

  const handleClearPlaceSelection = useCallback(() => {
    setCheckedPlaceTagIds([]);
  }, []);

  // 选中地点后按 tag_id 加载照片（与标签筛选共用同一底层查询，确保张数与照片完全一致）
  useEffect(() => {
    if (selectedTagId == null) {
      setPlacePhotos([]);
      setDetailLoading(false);
      setDetailHasMore(false);
      return;
    }
    let alive = true;
    setDetailLoading(true);
    api
      .photosByTag(selectedTagId, 0, PLACE_PHOTOS_PAGE_SIZE)
      .then((list) => {
        if (!alive) return;
        setPlacePhotos(list);
        setDetailHasMore(list.length === PLACE_PHOTOS_PAGE_SIZE);
      })
      .catch((err) => {
        if (!alive) return;
        setPlacePhotos([]);
        setDetailHasMore(false);
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      })
      .finally(() => {
        if (alive) setDetailLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [selectedTagId, tagsRevision, photos.length, setOpFeedback]);

  useEffect(() => {
    if (detailScrollRef.current) {
      detailScrollRef.current.scrollTop = 0;
    }
  }, [selectedTagId]);

  const handleLoadMore = useCallback(async () => {
    if (selectedTagId == null || detailLoadingMore || !detailHasMore) return;
    setDetailLoadingMore(true);
    try {
      const next = await api.photosByTag(
        selectedTagId,
        placePhotos.length,
        PLACE_PHOTOS_PAGE_SIZE,
      );
      setPlacePhotos((prev) => {
        const seen = new Set(prev.map((p) => p.id));
        const merged = [...prev];
        for (const item of next) {
          if (!seen.has(item.id)) merged.push(item);
        }
        return merged;
      });
      setDetailHasMore(next.length === PLACE_PHOTOS_PAGE_SIZE);
    } catch (err) {
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setDetailLoadingMore(false);
    }
  }, [detailHasMore, detailLoadingMore, placePhotos.length, selectedTagId, setOpFeedback]);

  // 与全局照片 store 即时同步收藏、路径与缩略图状态
  const livePhotoById = useMemo(() => new Map(photos.map((p) => [p.id, p])), [photos]);
  const livePlacePhotos = useMemo(
    () => placePhotos.map((p) => livePhotoById.get(p.id) ?? p),
    [livePhotoById, placePhotos],
  );

  const openPlace = useCallback(
    (tagId: number) => {
      setSearchParams({ tag: String(tagId) });
    },
    [setSearchParams],
  );

  const backToPlaces = useCallback(() => {
    setSearchParams({});
  }, [setSearchParams]);

  const openPlayer = useCallback(
    (photo: PhotoSummary) => navigate(`/player/${photo.id}`),
    [navigate],
  );

  const handleRunAutoTag = useCallback(async () => {
    if (autoTagging) return;
    try {
      const report = await autoTagLibrary(false);
      setOpFeedback(formatAutoTagFeedback(report));
    } catch (err) {
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    }
  }, [autoTagLibrary, autoTagging, setOpFeedback]);

  // 详情模式：展示某个地点的照片网格
  if (selectedTagId != null) {
    const placeTitle = selectedPlace
      ? selectedPlace.is_fallback
        ? "未解析地点（有坐标）"
        : selectedPlace.name
      : "地点详情";
    const dateSpan = selectedPlace
      ? formatPlaceDateSpan(selectedPlace.earliest_taken_at, selectedPlace.latest_taken_at)
      : null;

    return (
      <div className="flex h-full min-h-0 flex-col">
        <header className="flex shrink-0 flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] bg-ink/60 px-6 py-4 backdrop-blur-sm">
          <div className="flex min-w-0 items-center gap-4">
            <button
              type="button"
              onClick={backToPlaces}
              className="shrink-0 rounded-full border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
            >
              ← 返回地点
            </button>
            <div className="min-w-0">
              <div className="flex items-center gap-2.5">
                <span className="h-4 w-0.5 shrink-0 rounded-full bg-gold/80" />
                <h2 className="truncate font-serif text-2xl tracking-wide text-moon">
                  {placeTitle}
                </h2>
              </div>
              <p className="mt-1 pl-3 text-xs text-moon-muted">
                共{" "}
                <span className="font-mono text-gold">
                  {selectedPlace ? selectedPlace.photo_count : livePlacePhotos.length}
                </span>{" "}
                张照片
                {dateSpan && ` · ${dateSpan}`}
                {selectedPlace?.is_fallback && " · 联网后可重新解析真实地名"}
              </p>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {(selectedPlace?.photo_count ?? livePlacePhotos.length) > 0 && (
              <button
                type="button"
                onClick={() => setExportOpen(true)}
                className="shrink-0 rounded-full border border-gold/45 bg-gold/12 px-3.5 py-1.5 text-xs font-medium text-gold transition-colors hover:bg-gold/22"
              >
                ✦ 整理导出…
              </button>
            )}
            {selectedPlace?.is_fallback && (
              <button
                type="button"
                disabled={autoTagging}
                onClick={() => void handleRunAutoTag()}
                className="shrink-0 rounded-full border border-gold/40 bg-gold/10 px-3.5 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20 disabled:cursor-not-allowed disabled:opacity-45"
              >
                {autoTagging ? "解析中…" : "重新解析地点"}
              </button>
            )}
          </div>
        </header>

        <div ref={detailScrollRef} className="min-h-0 flex-1 overflow-y-auto">
          {detailLoading && livePlacePhotos.length === 0 ? (
            <div className="flex h-full items-center justify-center text-xs text-moon-muted">
              正在加载该地点的照片…
            </div>
          ) : livePlacePhotos.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-3 text-moon-muted">
              <span className="text-3xl opacity-40" aria-hidden="true">
                ◇
              </span>
              <p className="font-serif text-lg text-moon">该地点已更新或暂无照片</p>
              <button
                type="button"
                onClick={backToPlaces}
                className="mt-1 rounded-full border border-gold/40 bg-gold/10 px-4 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20"
              >
                返回地点列表
              </button>
            </div>
          ) : (
            <>
              <PhotoGrid photos={livePlacePhotos} grouped onOpen={openPlayer} />
              {detailHasMore && (
                <div className="flex justify-center pb-8 pt-2">
                  <button
                    type="button"
                    disabled={detailLoadingMore}
                    onClick={() => void handleLoadMore()}
                    className="rounded-full border border-gold/40 bg-gold/10 px-5 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20 disabled:opacity-45"
                  >
                    {detailLoadingMore ? "加载中…" : "加载更多"}
                  </button>
                </div>
              )}
            </>
          )}
        </div>

        <OrganizeExportModal
          open={exportOpen}
          source={{ kind: "tag_ids", tag_ids: [selectedTagId] }}
          sourceLabel={`来自地点「${placeTitle}」 · 共 ${selectedPlace ? selectedPlace.photo_count : livePlacePhotos.length} 张照片`}
          templateSample={{
            category: "地点",
            tag: selectedPlace ? (selectedPlace.is_fallback ? "有坐标" : selectedPlace.name) : placeTitle,
            place: selectedPlace ? (selectedPlace.is_fallback ? "有坐标" : selectedPlace.name) : placeTitle,
          }}
          selectedCategories={["地点"]}
          selectedItemCount={1}
          onClose={() => setExportOpen(false)}
        />
      </div>
    );
  }

  // 总览模式：地点卡片网格
  const totalPhotoCount = stats?.photo_count ?? photos.length;
  const places = overview?.places ?? [];
  const fallback = overview?.fallback ?? null;
  const gpsPhotoCount = overview?.gps_photo_count ?? 0;
  const resolvedPhotoCount = overview?.resolved_photo_count ?? 0;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] bg-ink/60 px-6 py-4 backdrop-blur-sm">
        <div>
          <h2 className="font-serif text-2xl tracking-wide text-moon">地点</h2>
          <p className="mt-1 text-xs text-moon-muted">
            {places.length > 0 ? (
              <>
                共 <span className="font-mono text-gold">{places.length}</span> 个地点 ·{" "}
                <span className="font-mono text-gold">{resolvedPhotoCount}</span> 张照片
                {fallback && ` · ${fallback.photo_count} 张待解析`}
              </>
            ) : fallback ? (
              <>
                共 <span className="font-mono text-gold">{fallback.photo_count}</span>{" "}
                张带定位照片暂未解析出地名
              </>
            ) : gpsPhotoCount > 0 ? (
              <>
                发现 <span className="font-mono text-gold">{gpsPhotoCount}</span>{" "}
                张包含 GPS 定位的照片，尚未完成分类
              </>
            ) : (
              "按拍摄地点自动归档你的记忆"
            )}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          {exportablePlaceTagIds.length > 0 && (
            <button
              type="button"
              onClick={handleToggleSelectAllPlaces}
              className={clsx(
                "shrink-0 rounded-full border px-3.5 py-1.5 text-xs transition-colors",
                exportablePlaceTagIds.every((id) => checkedPlaceSet.has(id))
                  ? "border-gold/55 bg-gold/15 text-gold hover:bg-gold/25"
                  : "border-[var(--border)] bg-white/[0.03] text-moon-muted hover:border-gold/45 hover:text-gold",
              )}
            >
              {exportablePlaceTagIds.every((id) => checkedPlaceSet.has(id))
                ? "取消全选全部"
                : "全选全部地点"}
            </button>
          )}
          {autoTagging && (
            <div className="flex items-center gap-2 rounded-full border border-gold/30 bg-gold/10 px-3 py-1 text-xs text-gold">
              <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-gold" />
              <span>正在后台自动分类并解析地点…</span>
            </div>
          )}
        </div>
      </header>

      {/* 列表层多选地点时的吸顶批量导出操作栏 */}
      {placeExportSelection && (
        <div
          role="toolbar"
          aria-label="地点整理导出操作栏"
          className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-gold/25 bg-ink-navy/95 px-6 py-2.5 shadow-[0_8px_30px_rgba(0,0,0,0.45)] backdrop-blur-md"
        >
          <div className="flex flex-wrap items-center gap-2.5 text-xs">
            <span className="inline-flex items-center gap-1.5 rounded-full bg-gold/15 px-2.5 py-0.5 font-medium text-gold">
              已选 <span className="font-mono">{placeExportSelection.tagIds.length}</span> 个地点 · 约{" "}
              <span className="font-mono">{placeExportSelection.estimatedPhotoCount}</span> 张
            </span>
            <button
              type="button"
              onClick={handleToggleSelectAllPlaces}
              className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-gold"
            >
              {exportablePlaceTagIds.every((id) => checkedPlaceSet.has(id))
                ? "取消全选"
                : "全选全部"}
            </button>
            <button
              type="button"
              onClick={handleClearPlaceSelection}
              className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-moon"
            >
              取消选择
            </button>
          </div>
          <button
            type="button"
            onClick={() => setBatchExportOpen(true)}
            className="rounded-md bg-gold px-3.5 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e]"
          >
            ✦ 整理导出…
          </button>
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto px-6 py-6">
        {loading && overview === null ? (
          <div className="flex h-full items-center justify-center text-xs text-moon-muted">
            正在整理地点…
          </div>
        ) : loadError ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-moon-muted">
            <p className="text-xs text-red-200">{loadError}</p>
            <button
              type="button"
              onClick={() => setReloadNonce((n) => n + 1)}
              className="rounded-full border border-gold/40 bg-gold/10 px-4 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20"
            >
              重试
            </button>
          </div>
        ) : places.length === 0 && !fallback ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-moon-muted">
            <span className="text-4xl opacity-40" aria-hidden="true">
              ◇
            </span>
            {autoTagging ? (
              <>
                <p className="font-serif text-lg text-moon">正在为照片解析地点…</p>
                <p className="max-w-sm text-xs leading-relaxed">
                  后台自动分类进行中，界面可正常浏览，完成后这里会自动展示所有已识别的地点
                </p>
              </>
            ) : gpsPhotoCount > 0 ? (
              <>
                <p className="font-serif text-lg text-moon">尚未生成地点分类</p>
                <p className="max-w-sm text-xs leading-relaxed">
                  照片库中已有{" "}
                  <span className="font-mono text-gold">{gpsPhotoCount}</span>{" "}
                  张包含 GPS 定位信息的照片，运行自动分类即可按拍摄地点整理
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
            ) : totalPhotoCount === 0 ? (
              <>
                <p className="font-serif text-lg text-moon">还没有地点记忆</p>
                <p className="max-w-sm text-xs leading-relaxed">
                  导入包含定位信息的照片后，映卷会自动分类并按拍摄地点归档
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
                <p className="font-serif text-lg text-moon">暂无带定位信息的照片</p>
                <p className="max-w-sm text-xs leading-relaxed">
                  当前照片库中的照片未包含 EXIF GPS 坐标；导入带定位信息的照片后会自动解析并展示在此
                </p>
                <button
                  type="button"
                  disabled={scanning}
                  onClick={() => void pickAndImportFolder()}
                  className="mt-2 rounded-full border border-[var(--border)] px-4 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
                >
                  + 导入更多文件夹
                </button>
              </>
            )}
          </div>
        ) : (
          <div className="space-y-8">
            {placeSections.map((section) => {
              const sectionTagIds = section.places
                .filter((p) => p.photo_count > 0)
                .map((p) => p.tag_id);
              const selectedInSection = sectionTagIds.filter((id) =>
                checkedPlaceSet.has(id),
              ).length;
              const allSectionSelected =
                sectionTagIds.length > 0 && selectedInSection === sectionTagIds.length;
              const selectLabel =
                section.id === "__all__"
                  ? allSectionSelected
                    ? "取消全选全部"
                    : "全选全部"
                  : section.id === "__other__"
                    ? allSectionSelected
                      ? "取消全选本组"
                      : "全选本组"
                    : allSectionSelected
                      ? `取消全选${section.region}`
                      : `全选${section.region}`;

              return (
                <section key={section.id} aria-label={section.region}>
                  <div className="mb-3.5 flex flex-wrap items-center justify-between gap-3">
                    <div className="flex items-baseline gap-2.5">
                      <h3 className="font-serif text-lg text-moon">{section.region}</h3>
                      <span className="text-xs text-moon-muted">
                        {section.places.length} 个地点 ·{" "}
                        <span className="font-mono text-gold/90">
                          {section.totalPhotoCount}
                        </span>{" "}
                        张
                      </span>
                      {selectedInSection > 0 && (
                        <span className="font-mono text-[11px] text-gold">
                          已选 {selectedInSection} / {sectionTagIds.length}
                        </span>
                      )}
                    </div>
                    {sectionTagIds.length > 0 && (
                      <button
                        type="button"
                        onClick={() => handleToggleRegionCheck(sectionTagIds)}
                        className={clsx(
                          "rounded-full border px-3 py-1 text-[11px] transition-colors",
                          allSectionSelected
                            ? "border-gold/55 bg-gold/15 text-gold hover:bg-gold/25"
                            : "border-[var(--border)] bg-white/[0.03] text-moon-muted hover:border-gold/45 hover:text-gold",
                        )}
                      >
                        {selectLabel}
                      </button>
                    )}
                  </div>
                  <div className="grid grid-cols-[repeat(auto-fill,minmax(230px,1fr))] gap-5">
                    {section.places.map((place) => (
                      <PlaceCard
                        key={place.tag_id}
                        place={place}
                        checked={checkedPlaceSet.has(place.tag_id)}
                        onToggleCheck={handleTogglePlaceCheck}
                        onSelect={openPlace}
                      />
                    ))}
                  </div>
                </section>
              );
            })}

            {fallback && (
              <section
                aria-label="未解析地点"
                className={
                  places.length > 0
                    ? "border-t border-[var(--border)] pt-6"
                    : undefined
                }
              >
                <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
                  <div>
                    <h3 className="font-serif text-lg text-moon">未解析地点</h3>
                    <p className="mt-0.5 text-xs text-moon-muted">
                      以下照片包含 GPS 坐标，但在离线或地理编码暂不可用时归入此处，联网后可重新解析
                    </p>
                  </div>
                  <button
                    type="button"
                    disabled={autoTagging}
                    onClick={() => void handleRunAutoTag()}
                    className="shrink-0 rounded-full border border-gold/40 bg-gold/10 px-3.5 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20 disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    {autoTagging ? "解析中…" : "重新解析地点"}
                  </button>
                </div>
                <div className="grid grid-cols-[repeat(auto-fill,minmax(230px,1fr))] gap-5">
                  <PlaceCard
                    place={fallback}
                    checked={checkedPlaceSet.has(fallback.tag_id)}
                    onToggleCheck={handleTogglePlaceCheck}
                    onSelect={openPlace}
                  />
                </div>
              </section>
            )}
          </div>
        )}
      </div>

      <OrganizeExportModal
        open={batchExportOpen && Boolean(placeExportSelection)}
        source={placeExportSelection?.source ?? null}
        sourceLabel={placeExportSelection?.sourceLabel ?? ""}
        templateSample={placeExportSelection?.templateSample}
        selectedCategories={["地点"]}
        selectedItemCount={placeExportSelection?.tagIds.length ?? 0}
        onClose={() => setBatchExportOpen(false)}
      />
    </div>
  );
}
