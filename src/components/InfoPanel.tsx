import { useEffect, useState, type FormEvent } from "react";
import { useNavigate } from "react-router-dom";
import clsx from "clsx";
import type { MatchReason, PhotoDetail, TagWithCount } from "@/types";
import { getPhoto, tagsForPhoto } from "@/services/api";
import { useLibrary } from "@/stores/library";
import { extractErrorMessage } from "@/utils/importFeedback";
import { isPhotoOffline } from "@/utils/libraryHealth";
import { formatMatchReason } from "@/utils/search";
import { isLongTagName, tagChipClass, tagDotClass } from "@/utils/tags";

function fmtTime(unixSec: number | null): string {
  if (!unixSec) return "未知时间";
  const d = new Date(unixSec * 1000);
  return d.toLocaleString("zh-CN", { hour12: false });
}

function Row({ label, value }: { label: string; value: string | null | undefined }) {
  if (!value) return null;
  return (
    <div className="flex justify-between gap-3 text-xs">
      <span className="shrink-0 text-moon-muted">{label}</span>
      <span className="truncate text-right text-moon" title={value}>
        {value}
      </span>
    </div>
  );
}

export function InfoPanel({
  photoId,
  refreshKey,
  matchReasons,
}: {
  photoId: number | null;
  refreshKey?: string;
  matchReasons?: MatchReason[];
}) {
  const tagsRevision = useLibrary((s) => s.tagsRevision);
  const addTagToPhotos = useLibrary((s) => s.addTagToPhotos);
  const removeTagFromPhotos = useLibrary((s) => s.removeTagFromPhotos);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);
  const navigate = useNavigate();

  const [detail, setDetail] = useState<PhotoDetail | null>(null);
  const [photoTags, setPhotoTags] = useState<TagWithCount[]>([]);
  const [tagInput, setTagInput] = useState("");
  const [tagBusy, setTagBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    setDetail(null);
    if (photoId != null) {
      getPhoto(photoId)
        .then((d) => alive && setDetail(d))
        .catch(() => alive && setDetail(null));
    }
    return () => {
      alive = false;
    };
  }, [photoId, refreshKey]);

  useEffect(() => {
    let alive = true;
    if (photoId == null) {
      setPhotoTags([]);
      return;
    }
    tagsForPhoto(photoId)
      .then((list) => alive && setPhotoTags(list))
      .catch(() => alive && setPhotoTags([]));
    return () => {
      alive = false;
    };
  }, [photoId, refreshKey, tagsRevision]);

  const handleAddTag = async (e: FormEvent) => {
    e.preventDefault();
    if (photoId == null || tagBusy) return;
    const trimmed = tagInput.trim();
    if (!trimmed) return;
    setTagBusy(true);
    try {
      await addTagToPhotos([photoId], trimmed);
      setTagInput("");
    } catch (err) {
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setTagBusy(false);
    }
  };

  const handleRemoveTag = async (tagId: number) => {
    if (photoId == null || tagBusy) return;
    setTagBusy(true);
    try {
      await removeTagFromPhotos([photoId], tagId);
    } catch (err) {
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setTagBusy(false);
    }
  };

  if (photoId == null) {
    return (
      <aside className="flex w-72 shrink-0 flex-col border-l border-[var(--border)] bg-ink-navy/40 p-5">
        <p className="text-xs text-moon-muted/60">选择一张照片，详细信息将在此显现</p>
      </aside>
    );
  }

  const detailOffline = isPhotoOffline(detail);

  return (
    <aside className="w-72 shrink-0 overflow-y-auto border-l border-[var(--border)] bg-ink-navy/40 p-5">
      <div className="mb-1 flex items-center gap-2">
        <h3 className="min-w-0 flex-1 truncate font-serif text-lg text-moon" title={detail?.file_name}>
          {detail?.file_name ?? "…"}
        </h3>
        {detailOffline && (
          <span
            data-offline-badge="true"
            className="shrink-0 rounded-full border border-red-400/50 bg-red-950/80 px-2 py-0.5 text-[10px] font-medium text-red-200"
          >
            离线
          </span>
        )}
      </div>
      <p className="mb-4 text-xs text-gold/80">{fmtTime(detail?.taken_at ?? null)}</p>

      {detailOffline && (
        <div
          role="status"
          className="mb-4 rounded-lg border border-red-400/35 bg-red-500/10 p-2.5 text-[11px] leading-relaxed text-red-200"
        >
          <p className="font-medium">原文件离线（路径已失效）</p>
          <p className="mt-0.5 text-red-100/80">
            记录路径下找不到原文件，当前展示的缩略图来自本地缓存。
          </p>
          <button
            type="button"
            onClick={() => navigate("/settings?health=preview")}
            className="mt-2 rounded border border-gold/45 bg-gold/15 px-2 py-0.5 text-[11px] text-gold transition-colors hover:bg-gold/25"
          >
            去修复路径 →
          </button>
        </div>
      )}

      {/* 搜索命中依据（仅在搜索页单选照片时展示，满足可追溯约束） */}
      {matchReasons && matchReasons.length > 0 && (
        <section
          aria-label="搜索命中依据"
          className="mb-4 border-b border-[var(--border)] pb-4"
        >
          <p className="mb-2 text-[10px] uppercase tracking-widest text-gold/80">
            搜索命中依据
          </p>
          <ul className="space-y-1">
            {matchReasons.map((reason, idx) => (
              <li
                key={`${reason.kind}-${idx}`}
                className="rounded border border-gold/25 bg-gold/[0.08] px-2 py-1 text-[11px] text-moon"
              >
                {formatMatchReason(reason)}
              </li>
            ))}
          </ul>
        </section>
      )}

      {/* 标签区 */}
      <section aria-label="照片标签" className="mb-4 border-b border-[var(--border)] pb-4">
        <p className="mb-2 text-[10px] uppercase tracking-widest text-moon-muted/70">标签</p>
        {photoTags.length > 0 ? (
          <div className="mb-2.5 flex flex-wrap gap-1.5">
            {photoTags.map((tag) => (
              <span
                key={tag.id}
                className={clsx(
                  "inline-flex max-w-full items-center gap-1.5 rounded border px-2 py-0.5 text-[11px]",
                  tagChipClass(tag.kind),
                )}
              >
                <span
                  className={clsx(
                    "h-1.5 w-1.5 shrink-0 rounded-full",
                    tagDotClass(tag.kind),
                  )}
                  aria-hidden="true"
                />
                <span
                  className={clsx("truncate", isLongTagName(tag.name) && "max-w-[14ch]")}
                  title={tag.name}
                >
                  {tag.name}
                </span>
                <button
                  type="button"
                  disabled={tagBusy}
                  onClick={() => void handleRemoveTag(tag.id)}
                  aria-label={`移除标签 ${tag.name}`}
                  title="移除该标签"
                  className="shrink-0 rounded px-0.5 opacity-65 transition-all hover:bg-white/10 hover:opacity-100 active:scale-95 disabled:opacity-30"
                >
                  ×
                </button>
              </span>
            ))}
          </div>
        ) : (
          <p className="mb-2.5 text-[11px] text-moon-muted/60">暂无标签</p>
        )}

        <form onSubmit={(e) => void handleAddTag(e)} className="flex gap-1.5">
          <input
            type="text"
            value={tagInput}
            onChange={(e) => setTagInput(e.target.value)}
            disabled={tagBusy}
            placeholder="新增标签…"
            aria-label="为当前照片新增标签"
            className="min-w-0 flex-1 rounded border border-[var(--border)] bg-white/[0.04] px-2 py-1 text-xs text-moon placeholder:text-moon-muted/50 focus:border-gold/60 focus:outline-none"
          />
          <button
            type="submit"
            disabled={tagBusy || !tagInput.trim()}
            className="shrink-0 rounded border border-gold/40 bg-gold/15 px-2.5 py-1 text-xs text-gold transition-colors hover:bg-gold/25 disabled:cursor-not-allowed disabled:opacity-40"
          >
            添加
          </button>
        </form>
      </section>

      {detail ? (
        <div className="space-y-2">
          <Row label="相机" value={[detail.camera_make, detail.camera_model].filter(Boolean).join(" ") || null} />
          <Row label="镜头" value={detail.lens_model} />
          <Row label="ISO" value={detail.iso != null ? String(detail.iso) : null} />
          <Row label="光圈" value={detail.aperture != null ? `f/${detail.aperture}` : null} />
          <Row label="快门" value={detail.shutter_speed} />
          <Row label="焦距" value={detail.focal_length != null ? `${detail.focal_length}mm` : null} />
          <Row label="尺寸" value={detail.width && detail.height ? `${detail.width} × ${detail.height}` : null} />
          <Row label="格式" value={detail.format.toUpperCase()} />
          <Row label="大小" value={`${(detail.file_size / 1024 / 1024).toFixed(1)} MB`} />
          <Row
            label="位置"
            value={
              detail.gps_latitude != null && detail.gps_longitude != null
                ? `${detail.gps_latitude.toFixed(4)}, ${detail.gps_longitude.toFixed(4)}`
                : null
            }
          />
          <div className="pt-2">
            <p className="mb-1 text-[10px] uppercase tracking-widest text-moon-muted/60">文件</p>
            <p className="break-all font-mono text-[10px] leading-relaxed text-moon-muted">
              {detail.file_path}
            </p>
          </div>
        </div>
      ) : (
        <p className="text-xs text-moon-muted">加载中…</p>
      )}
    </aside>
  );
}
