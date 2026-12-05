import { useCallback, useEffect, useMemo, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useLibrary } from "@/stores/library";
import { getPhoto, thumbUrl } from "@/services/api";
import { Filmstrip } from "@/features/filmstrip/Filmstrip";
import type { PhotoDetail, PhotoSummary } from "@/types";

/** 全屏胶片播放器：大图 + 底部胶片条，键盘/播放控制 */
export function PlayerPage() {
  const { id } = useParams<{ id: string }>();
  const photoId = Number(id);
  const photos = useLibrary((s) => s.photos);
  const navigate = useNavigate();

  const [detail, setDetail] = useState<PhotoDetail | null>(null);
  const [focusId, setFocusId] = useState<number | null>(photoId);
  const [playing, setPlaying] = useState(false);

  const index = useMemo(
    () => photos.findIndex((p) => p.id === photoId),
    [photos, photoId],
  );

  const currentSummary = index >= 0 ? photos[index] : undefined;
  const currentThumbPath = currentSummary?.thumb_path ?? null;

  useEffect(() => {
    let alive = true;
    getPhoto(photoId)
      .then((d) => alive && setDetail(d))
      .catch(() => alive && setDetail(null));
    setFocusId(photoId);
    return () => {
      alive = false;
    };
  }, [photoId, currentThumbPath]);

  const go = useCallback(
    (delta: number) => {
      if (photos.length === 0) return;
      const next = (index + delta + photos.length) % photos.length;
      navigate(`/player/${photos[next].id}`, { replace: true });
    },
    [index, photos, navigate],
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

  const src = detail ? (thumbUrl(detail.preview_path) ?? thumbUrl(detail.thumb_path)) : null;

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
          <p className="truncate text-sm text-moon">{detail?.file_name ?? "…"}</p>
          <p className="font-mono text-[10px] text-gold/70">
            {index + 1} / {photos.length}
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

      {/* 底部胶片条 */}
      <div className="shrink-0 border-t border-white/10">
        <Filmstrip
          photos={photos}
          height={120}
          keyboard={false}
          focusId={focusId}
          onPhotoClick={(p: PhotoSummary) => navigate(`/player/${p.id}`, { replace: true })}
        />
      </div>
    </div>
  );
}
