import { useMemo } from "react";
import type { PhotoSummary } from "@/types";
import { thumbUrl } from "@/services/api";
import { useLibrary } from "@/stores/library";
import { groupPhotosByMonth } from "@/utils/timeline";
import clsx from "clsx";

interface Props {
  photos: PhotoSummary[];
  onOpen: (photo: PhotoSummary) => void;
  onLocate?: (photo: PhotoSummary) => void;
  /** 是否按拍摄年-月分组展示时间轴（默认平铺） */
  grouped?: boolean;
}

const GRID_CLASS = "grid grid-cols-[repeat(auto-fill,minmax(180px,1fr))] gap-3";

function PhotoCard({
  photo,
  onOpen,
  onLocate,
  onToggleFavorite,
}: {
  photo: PhotoSummary;
  onOpen: (photo: PhotoSummary) => void;
  onLocate?: (photo: PhotoSummary) => void;
  onToggleFavorite: (id: number) => Promise<void>;
}) {
  const src = thumbUrl(photo.thumb_path);
  const aspect =
    photo.width && photo.height && photo.width > 0 && photo.height > 0
      ? photo.width / photo.height
      : 4 / 3;

  return (
    <figure
      className="group relative cursor-pointer overflow-hidden rounded-md bg-black"
      style={{ aspectRatio: String(aspect) }}
      onClick={() => onOpen(photo)}
      onContextMenu={(e) => {
        e.preventDefault();
        onLocate?.(photo);
      }}
      title={`${photo.file_name}${onLocate ? "\n右键：在胶片中定位" : ""}`}
    >
      {src ? (
        <img
          src={src}
          alt={photo.file_name}
          loading="lazy"
          className="h-full w-full object-cover transition-transform duration-300 ease-cinema group-hover:scale-[1.03]"
        />
      ) : (
        <div className="flex h-full w-full flex-col items-center justify-center gap-1 text-moon-muted/60">
          <span className="text-xl">🎞</span>
          <span className="px-2 text-center text-[10px]">
            {photo.decode_status === "unsupported" ? "暂不支持该格式" : "解码失败"}
          </span>
        </div>
      )}
      <button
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
    </figure>
  );
}

/** 照片网格：支持平铺或按拍摄年-月分组的时间轴视图，原生懒加载 */
export function PhotoGrid({ photos, onOpen, onLocate, grouped = false }: Props) {
  const toggleFavorite = useLibrary((s) => s.toggleFavorite);

  const groups = useMemo(
    () => (grouped ? groupPhotosByMonth(photos) : []),
    [grouped, photos],
  );

  if (photos.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 text-moon-muted">
        <span className="text-4xl opacity-40">🎞</span>
        <p className="font-serif text-lg">将你的第一卷记忆放入映卷</p>
        <p className="text-xs">点击下方「开始扫描」导入照片</p>
      </div>
    );
  }

  if (!grouped) {
    return (
      <div className={clsx(GRID_CLASS, "p-6")}>
        {photos.map((p) => (
          <PhotoCard
            key={p.id}
            photo={p}
            onOpen={onOpen}
            onLocate={onLocate}
            onToggleFavorite={toggleFavorite}
          />
        ))}
      </div>
    );
  }

  return (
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
            <header className="sticky top-0 z-10 flex items-baseline justify-between border-b border-[var(--border)] bg-ink/85 px-6 py-3 backdrop-blur-md">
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
              {group.photos.map((p) => (
                <PhotoCard
                  key={p.id}
                  photo={p}
                  onOpen={onOpen}
                  onLocate={onLocate}
                  onToggleFavorite={toggleFavorite}
                />
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}
