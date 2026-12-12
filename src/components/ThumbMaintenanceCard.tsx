import { useCallback, useEffect, useRef, useState } from "react";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import { extractErrorMessage, formatProgressPercent } from "@/utils/importFeedback";
import {
  formatStaleThumbBadge,
  formatStaleThumbDetailText,
  formatThumbRebuildFeedback,
  hasStaleThumbs,
} from "@/utils/thumbMaintenance";

interface Props {
  /** 从顶栏可点提示跳转过来时自动滚动到本卡片 */
  autoScroll?: boolean;
  onAutoScrollConsumed?: () => void;
  /** 存在 missing_source 时快捷触发上方「照片库健康检查」预览 */
  onJumpToHealthPreview?: () => void;
}

/** 设置页「缩略图缓存」卡片：陈旧检测（版本后缀 + 实际像素长边）与按项重建 */
export function ThumbMaintenanceCard({
  autoScroll = false,
  onAutoScrollConsumed,
  onJumpToHealthPreview,
}: Props) {
  const stats = useLibrary((s) => s.stats);
  const scanning = useLibrary((s) => s.scanning);
  const thumbMaintenance = useLibrary((s) => s.thumbMaintenance);
  const staleThumbs = useLibrary((s) => s.staleThumbs);
  const rebuildingThumbs = useLibrary((s) => s.rebuildingThumbs);
  const lastThumbRebuild = useLibrary((s) => s.lastThumbRebuild);
  const refreshStaleThumbs = useLibrary((s) => s.refreshStaleThumbs);
  const rebuildThumbnails = useLibrary((s) => s.rebuildThumbnails);

  const cardRef = useRef<HTMLElement>(null);
  const autoScrolledRef = useRef(false);

  const [checking, setChecking] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [showFailures, setShowFailures] = useState(false);

  useEffect(() => {
    void refreshStaleThumbs(false);
  }, [refreshStaleThumbs]);

  useEffect(() => {
    if (!autoScroll) {
      autoScrolledRef.current = false;
      return;
    }
    if (autoScrolledRef.current) return;
    autoScrolledRef.current = true;
    cardRef.current?.scrollIntoView({ behavior: "smooth", block: "start" });
    onAutoScrollConsumed?.();
    void refreshStaleThumbs(false);
  }, [autoScroll, onAutoScrollConsumed, refreshStaleThumbs]);

  const handleCheck = useCallback(async () => {
    if (checking || scanning || rebuildingThumbs) return;
    setChecking(true);
    setErrorText(null);
    try {
      await refreshStaleThumbs(false);
    } finally {
      setChecking(false);
    }
  }, [checking, scanning, rebuildingThumbs, refreshStaleThumbs]);

  const handleRebuild = useCallback(async () => {
    if (scanning || rebuildingThumbs || Boolean(thumbMaintenance)) return;
    setErrorText(null);
    setShowFailures(false);
    try {
      await rebuildThumbnails();
    } catch (err) {
      setErrorText(extractErrorMessage(err));
    }
  }, [scanning, rebuildingThumbs, thumbMaintenance, rebuildThumbnails]);

  const photoCount = stats?.photo_count ?? 0;
  const isRunning = rebuildingThumbs || Boolean(thumbMaintenance);
  const isBusy = isRunning || scanning || checking;
  const staleBadge = formatStaleThumbBadge(staleThumbs);
  const hasStale = hasStaleThumbs(staleThumbs);
  const detailText = formatStaleThumbDetailText(staleThumbs);
  const percent = formatProgressPercent(thumbMaintenance);
  const rebuildFeedback = !isRunning && lastThumbRebuild
    ? formatThumbRebuildFeedback(lastThumbRebuild)
    : null;
  const failures = lastThumbRebuild?.failures ?? [];

  return (
    <section
      ref={cardRef}
      aria-label="缩略图缓存"
      className="space-y-3 rounded-lg border border-[var(--border)] bg-ink-navy/45 p-5"
    >
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="font-serif text-lg text-moon">缩略图缓存</h3>
            {staleThumbs && staleThumbs.total_checked > 0 && !hasStale && (
              <span className="rounded-full border border-emerald-400/35 bg-emerald-500/10 px-2 py-0.5 text-[10px] text-emerald-200">
                全部清晰
              </span>
            )}
          </div>
          <p className="mt-1.5 text-xs leading-relaxed text-moon-muted">{detailText}</p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {/* 陈旧数量仅在 > 0 时显示在「重建缩略图」按钮旁边 */}
          {staleBadge && (
            <span
              className="rounded-full border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-[11px] font-medium text-amber-200"
              title="按缩略图版本后缀与实际像素长边双重检测得出"
            >
              {staleBadge}
            </span>
          )}
          <button
            type="button"
            disabled={isBusy || photoCount === 0}
            onClick={() => void handleCheck()}
            className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:cursor-not-allowed disabled:opacity-40"
          >
            {checking ? "检测中…" : "检查"}
          </button>
          <button
            type="button"
            disabled={isBusy || photoCount === 0}
            onClick={() => void handleRebuild()}
            className={clsx(
              "rounded-md px-3.5 py-1.5 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40",
              hasStale
                ? "bg-gold text-ink hover:bg-[#e3c08e]"
                : "border border-gold/40 bg-gold/10 text-gold hover:bg-gold/20",
            )}
          >
            {isRunning ? "重建中…" : "重建缩略图"}
          </button>
        </div>
      </div>

      {/* 源文件缺失引导条：可联动照片库健康检查先修路径 */}
      {hasStale && (staleThumbs?.missing_source_count ?? 0) > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-400/35 bg-amber-500/10 px-3 py-2 text-xs text-amber-100">
          <span>
            {staleThumbs!.stale_count} 张缩略图陈旧（其中 {staleThumbs!.missing_source_count}{" "}
            张源文件缺失，路径修复后可重建）
          </span>
          {onJumpToHealthPreview && (
            <button
              type="button"
              onClick={onJumpToHealthPreview}
              className="shrink-0 rounded-md border border-amber-300/45 bg-amber-400/15 px-2.5 py-1 text-[11px] font-medium text-amber-100 transition-colors hover:bg-amber-400/25"
            >
              去修复路径
            </button>
          )}
        </div>
      )}

      {/* 重建进度条 */}
      {isRunning && (
        <div className="rounded-md border border-gold/25 bg-black/25 px-3 py-2.5">
          <div className="flex items-center justify-between text-xs text-moon">
            <span>正在重建陈旧缩略图…</span>
            <span className="font-mono text-gold">
              {thumbMaintenance && thumbMaintenance.total > 0
                ? `${thumbMaintenance.done}/${thumbMaintenance.total} (${percent ?? 0}%)`
                : "准备中…"}
            </span>
          </div>
          <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-white/10">
            {percent !== null ? (
              <div
                className="h-full rounded-full bg-gold transition-[width] duration-200"
                style={{ width: `${percent}%` }}
              />
            ) : (
              <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
            )}
          </div>
          {thumbMaintenance?.current && (
            <p className="mt-1.5 truncate font-mono text-[11px] text-moon-muted">
              {thumbMaintenance.current}
            </p>
          )}
        </div>
      )}

      {/* 错误提示 */}
      {errorText && (
        <div
          role="alert"
          className="rounded-md border border-red-400/35 bg-red-500/15 px-3 py-2 text-xs text-red-200"
        >
          {errorText}
        </div>
      )}

      {/* 结构化重建结果 */}
      {rebuildFeedback && (
        <div
          role={rebuildFeedback.kind === "error" ? "alert" : "status"}
          className={clsx(
            "space-y-2 rounded-md border px-3 py-2 text-xs leading-relaxed",
            rebuildFeedback.kind === "error" &&
              "border-red-400/35 bg-red-500/15 text-red-200",
            rebuildFeedback.kind === "notice" &&
              "border-amber-400/35 bg-amber-500/12 text-amber-100",
            rebuildFeedback.kind === "success" &&
              "border-emerald-400/35 bg-emerald-500/10 text-emerald-200",
          )}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span>{rebuildFeedback.text}</span>
            {failures.length > 0 && (
              <button
                type="button"
                onClick={() => setShowFailures((v) => !v)}
                className="text-[11px] underline decoration-current/60 underline-offset-2 opacity-85 hover:opacity-100"
              >
                {showFailures ? "收起明细" : `查看原因 (${failures.length})`}
              </button>
            )}
          </div>

          {showFailures && failures.length > 0 && (
            <ul className="max-h-40 space-y-1 overflow-y-auto rounded border border-white/10 bg-black/30 px-2.5 py-2 font-mono text-[11px]">
              {failures.slice(0, 30).map((f) => (
                <li key={`${f.photo_id}-${f.kind}`} className="break-all">
                  <span className="text-moon">{f.file_name}</span>
                  <span className="text-moon-muted"> — {f.reason}</span>
                </li>
              ))}
              {failures.length > 30 && (
                <li className="text-moon-muted">… 其余 {failures.length - 30} 条已省略</li>
              )}
            </ul>
          )}
        </div>
      )}
    </section>
  );
}
