import { Link } from "react-router-dom";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import { formatProgressPercent, formatScanFeedback } from "@/utils/importFeedback";

interface TopBarProps {
  onImport: () => void;
  onRescan: () => void;
}

export function TopBar({ onImport, onRescan }: TopBarProps) {
  const stats = useLibrary((s) => s.stats);
  const scanning = useLibrary((s) => s.scanning);
  const progress = useLibrary((s) => s.progress);
  const thumbMaintenance = useLibrary((s) => s.thumbMaintenance);
  const autoTagging = useLibrary((s) => s.autoTagging);
  const libraryPath = useLibrary((s) => s.libraryPath);
  const folders = useLibrary((s) => s.folders);
  const lastScan = useLibrary((s) => s.lastScan);
  const scanError = useLibrary((s) => s.scanError);
  const opFeedback = useLibrary((s) => s.opFeedback);
  const clearFeedback = useLibrary((s) => s.clearFeedback);

  const activeProgress = scanning ? progress : thumbMaintenance;
  const percent = formatProgressPercent(activeProgress);
  const scanFeedback = formatScanFeedback(lastScan, scanError);
  const feedback =
    scanning || thumbMaintenance || autoTagging ? null : (opFeedback ?? scanFeedback);
  const feedbackDetails =
    !scanning && !thumbMaintenance && !autoTagging && opFeedback
      ? opFeedback.details
      : undefined;
  const feedbackTitle =
    feedback && feedbackDetails && feedbackDetails.length > 0
      ? `${feedback.text}\n${feedbackDetails.join("\n")}`
      : feedback?.text;
  const hasAnyFolder = folders.length > 0 || Boolean(libraryPath);

  return (
    <header className="flex h-14 shrink-0 items-center gap-3 border-b border-[var(--border)] px-6">
      <div className="relative max-w-md flex-1">
        <input
          disabled
          placeholder="搜索记忆…（Phase 3 开放）"
          className="w-full cursor-not-allowed rounded-full border border-[var(--border)] bg-white/[0.03] px-4 py-1.5 text-sm text-moon placeholder:text-moon-muted/50"
        />
      </div>

      <div className="min-w-0 flex-1" />

      {scanning || thumbMaintenance ? (
        <div
          className="flex items-center gap-3 text-xs text-moon-muted"
          aria-live="polite"
        >
          <div className="h-1.5 w-36 overflow-hidden rounded-full bg-white/10">
            {percent !== null ? (
              <div
                className="h-full rounded-full bg-gold transition-[width] duration-200"
                style={{ width: `${percent}%` }}
              />
            ) : (
              <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
            )}
          </div>
          <span className="shrink-0 font-mono tabular-nums">
            {activeProgress && activeProgress.total > 0
              ? `${scanning ? "" : "生成缩略图 "}${activeProgress.done}/${activeProgress.total}`
              : scanning
                ? "扫描中…"
                : "生成缩略图中…"}
          </span>
          {activeProgress?.current && (
            <span
              className="hidden max-w-[140px] truncate font-mono text-[11px] text-moon-muted/75 xl:inline"
              title={activeProgress.current}
            >
              {activeProgress.current}
            </span>
          )}
        </div>
      ) : autoTagging ? (
        <div
          className="flex items-center gap-3 text-xs text-moon-muted"
          aria-live="polite"
          title="正在后台自动生成分类与地点标签，界面可正常浏览"
        >
          <div className="h-1.5 w-28 overflow-hidden rounded-full bg-white/10">
            <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
          </div>
          <span className="shrink-0 text-gold">
            {lastScan && lastScan.imported > 0
              ? `已导入 ${lastScan.imported} 张 · 自动分类中…`
              : "自动分类中…"}
          </span>
        </div>
      ) : feedback ? (
        <div
          role={feedback.kind === "error" ? "alert" : "status"}
          className={clsx(
            "flex max-w-md items-center gap-2 rounded-full border px-3 py-1 text-xs",
            feedback.kind === "error" &&
              "border-red-400/35 bg-red-500/15 text-red-200",
            feedback.kind === "notice" &&
              "border-gold/30 bg-gold/10 text-moon",
            feedback.kind === "success" &&
              "border-gold/35 bg-gold/15 text-gold",
          )}
        >
          <span className="truncate" title={feedbackTitle}>
            {feedback.text}
          </span>
          <button
            type="button"
            onClick={clearFeedback}
            aria-label="关闭提示"
            className="shrink-0 opacity-70 transition-opacity hover:opacity-100"
          >
            ✕
          </button>
        </div>
      ) : null}

      {stats && (
        <div className="flex shrink-0 items-center gap-2 text-xs text-moon-muted">
          <span>
            共 <span className="font-mono text-gold">{stats.photo_count}</span> 张照片
          </span>
          {folders.length > 0 && (
            <Link
              to="/settings"
              title="查看和管理已导入的照片文件夹"
              className="hidden text-moon-muted/75 transition-colors hover:text-gold lg:inline"
            >
              · {folders.length} 个文件夹
            </Link>
          )}
        </div>
      )}

      <button
        type="button"
        onClick={onImport}
        disabled={scanning}
        title="选择一个新文件夹并追加导入照片（不会覆盖已有库）"
        className="shrink-0 rounded-full bg-gold px-3.5 py-1.5 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
      >
        + 导入文件夹
      </button>

      {hasAnyFolder && (
        <button
          type="button"
          onClick={onRescan}
          disabled={scanning}
          title={
            folders.length > 1
              ? `重新扫描全部 ${folders.length} 个已导入文件夹`
              : "重新扫描已导入的文件夹以发现新照片"
          }
          className="shrink-0 rounded-full border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
        >
          {scanning ? "扫描中…" : "重新扫描"}
        </button>
      )}
    </header>
  );
}
