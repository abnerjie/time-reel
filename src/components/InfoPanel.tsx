import { useEffect, useState } from "react";
import type { PhotoDetail } from "@/types";
import { getPhoto } from "@/services/api";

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
}: {
  photoId: number | null;
  refreshKey?: string;
}) {
  const [detail, setDetail] = useState<PhotoDetail | null>(null);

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

  if (photoId == null) {
    return (
      <aside className="flex w-72 shrink-0 flex-col border-l border-[var(--border)] bg-ink-navy/40 p-5">
        <p className="text-xs text-moon-muted/60">拖动胶片，照片信息将在此显现</p>
      </aside>
    );
  }

  return (
    <aside className="w-72 shrink-0 overflow-y-auto border-l border-[var(--border)] bg-ink-navy/40 p-5">
      <h3 className="mb-1 truncate font-serif text-lg text-moon" title={detail?.file_name}>
        {detail?.file_name ?? "…"}
      </h3>
      <p className="mb-4 text-xs text-gold/80">{fmtTime(detail?.taken_at ?? null)}</p>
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
