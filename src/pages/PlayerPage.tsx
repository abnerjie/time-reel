import { useCallback, useEffect, useMemo, useState } from "react";
import { useLocation, useNavigate, useParams } from "react-router-dom";
import { useLibrary } from "@/stores/library";
import { getPhoto, thumbUrl } from "@/services/api";
import { isPhotoOffline } from "@/utils/libraryHealth";
import type { PhotoDetail } from "@/types";

interface PlayerLocationState {
  photoIds?: number[];
}

/** 全屏照片播放器：大图展示、键盘左右切换与自动放映控制 */
export function PlayerPage() {
  const { id } = useParams<{ id: string }>();
  const photoId = Number(id);
  const photos = useLibrary((s) => s.photos);
  const thumbCacheRevision = useLibrary((s) => s.thumbCacheRevision);
  const navigate = useNavigate();
  const location = useLocation();

  const [detail, setDetail] = useState<PhotoDetail | null>(null);
  const [playing, setPlaying] = useState(false);

  const locationState = location.state as PlayerLocationState | null;
  const scopedIds = useMemo(() => {
    const passed = locationState?.photoIds;
    if (Array.isArray(passed) && passed.length > 0 && passed.includes(photoId)) {
      return passed;
    }
    return photos.map((p) => p.id);
  }, [locationState?.photoIds, photoId, photos]);

  const index = useMemo(
    () => scopedIds.findIndex((pid) => pid === photoId),
    [scopedIds, photoId],
  );

  const currentSummary = useMemo(
    () => photos.find((p) => p.id === photoId),
    [photos, photoId],
  );
  const currentThumbPath = currentSummary?.thumb_path ?? null;

  useEffect(() => {
    let alive = true;
    getPhoto(photoId)
      .then((d) => alive && setDetail(d))
      .catch(() => alive && setDetail(null));
    return () => {
      alive = false;
    };
  }, [photoId, currentThumbPath]);

  const go = useCallback(
    (delta: number) => {
      if (scopedIds.length === 0) return;
      const base = index >= 0 ? index : 0;
      const next = (base + delta + scopedIds.length) % scopedIds.length;
      navigate(`/player/${scopedIds[next]}`, {
        replace: true,
        state: locationState ?? undefined,
      });
    },
    [index, scopedIds, navigate, locationState],
  );

  /** 自动播放 */
  useEffect(() => {
    if (!playing) return;
    const t = window.setInterval(() => go(1), 2600);
    return () => window.clearInterval(t);
  }, [playing, go]);

  /** 键盘控制 */
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") navigate(-1);
      else if (e.key === "ArrowLeft") go(-1);
      else if (e.key === "ArrowRight") go(1);
      else if (e.key === " ") {
        setPlaying((v) => !v);
        e.preventDefault();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [go, navigate]);

  const src = detail
    ? (thumbUrl(detail.preview_path, thumbCacheRevision) ??
        thumbUrl(detail.thumb_path, thumbCacheRevision))
    : null;
  const offline = isPhotoOffline(detail ?? currentSummary);

  return (
    <div className="relative flex h-full flex-col bg-black">
      {/* 顶部控制 */}
      <div className="absolute inset-x-0 top-0 z-10 flex items-center justify-between bg-gradient-to-b from-black/70 to-transparent px-5 py-3">
        <button
          onClick={() => navigate(-1)}
          className="rounded-full border border-white/15 bg-black/50 px-3 py-1 text-xs text-moon backdrop-blur transition-colors hover:border-gold/60 hover:text-gold"
        >
          ← 返回 (Esc)
        </button>
        <div className="text-center">
          <div className="flex items-center justify-center gap-2">
            <p className="truncate text-sm text-moon">{detail?.file_name ?? "…"}</p>
            {offline && (
              <span
                data-offline-badge="true"
                title="原文件离线（路径已失效），当前预览图来自本地缓存"
                className="shrink-0 rounded-full border border-red-400/50 bg-red-950/85 px-2 py-0.5 text-[10px] font-medium text-red-200"
              >
                离线
              </span>
            )}
          </div>
          <p className="font-mono text-[10px] text-gold/70">
            {index >= 0 ? index + 1 : 0} / {scopedIds.length}
          </p>
        </div>
        <button
          onClick={() => setPlaying((v) => !v)}
          className="rounded-full border border-white/15 bg-black/50 px-3 py-1 text-xs text-moon backdrop-blur transition-colors hover:border-gold/60 hover:text-gold"
        >
          {playing ? "⏸ 暂停 (Space)" : "▶ 放映 (Space)"}
        </button>
      </div>

      {/* 大图区 */}
      <div className="flex min-h-0 flex-1 items-center justify-center p-6">
        {src ? (
          <img
            key={photoId}
            src={src}
            alt={detail?.file_name}
            className="max-h-full max-w-full object-contain shadow-[0_20px_80px_rgba(0,0,0,0.8)]"
          />
        ) : (
          <div className="flex flex-col items-center gap-2 text-moon-muted">
            <span className="text-4xl">🎞</span>
            <p className="text-sm">该格式暂不支持预览（{detail?.format.toUpperCase()}）</p>
          </div>
        )}
      </div>
    </div>
  );
}
