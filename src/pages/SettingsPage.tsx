import { useCallback } from "react";
import { useSearchParams } from "react-router-dom";
import clsx from "clsx";
import { DataStorageCard } from "@/components/DataStorageCard";
import { LibraryHealthCard } from "@/components/LibraryHealthCard";
import { SemanticIndexCard } from "@/components/SemanticIndexCard";
import { ThumbMaintenanceCard } from "@/components/ThumbMaintenanceCard";
import { useLibrary } from "@/stores/library";
import {
  extractErrorMessage,
  formatAutoTagFeedback,
  formatProgressPercent,
  formatScanFeedback,
} from "@/utils/importFeedback";

function fmtTimestamp(unixSec: number | null): string {
  if (!unixSec) return "尚未扫描";
  return new Date(unixSec * 1000).toLocaleString("zh-CN", { hour12: false });
}

/** 设置页：管理已导入的多个照片库文件夹，支持追加导入与单目录/全部重扫 */
export function SettingsPage() {
  const folders = useLibrary((s) => s.folders);
  const stats = useLibrary((s) => s.stats);
  const scanning = useLibrary((s) => s.scanning);
  const progress = useLibrary((s) => s.progress);
  const lastScan = useLibrary((s) => s.lastScan);
  const scanError = useLibrary((s) => s.scanError);
  const pickAndImportFolder = useLibrary((s) => s.pickAndImportFolder);
  const openImportModal = useLibrary((s) => s.openImportModal);
  const importFolder = useLibrary((s) => s.importFolder);
  const rescanAll = useLibrary((s) => s.rescanAll);
  const autoTagging = useLibrary((s) => s.autoTagging);
  const autoTagLibrary = useLibrary((s) => s.autoTagLibrary);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);

  const [searchParams, setSearchParams] = useSearchParams();
  const autoPreviewHealth = searchParams.get("health") === "preview";
  const autoScrollThumbs = searchParams.get("thumbs") === "1";
  const handleConsumeAutoPreview = useCallback(() => {
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        next.delete("health");
        return next;
      },
      { replace: true },
    );
  }, [setSearchParams]);
  const handleConsumeAutoScrollThumbs = useCallback(() => {
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        next.delete("thumbs");
        return next;
      },
      { replace: true },
    );
  }, [setSearchParams]);
  const handleJumpToHealthPreview = useCallback(() => {
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        next.set("health", "preview");
        return next;
      },
      { replace: true },
    );
  }, [setSearchParams]);

  const percent = formatProgressPercent(progress);
  const feedback = scanning ? null : formatScanFeedback(lastScan, scanError);

  const handleRunAutoTag = async () => {
    if (autoTagging) return;
    try {
      const report = await autoTagLibrary(false);
      setOpFeedback(formatAutoTagFeedback(report));
    } catch (err) {
      const raw = extractErrorMessage(err);
      setOpFeedback({
        kind: "error",
        text: raw.startsWith("自动分类失败") ? raw : `自动分类失败：${raw}`,
      });
    }
  };

  return (
    <div className="h-full overflow-y-auto px-8 py-6">
      <div className="mx-auto max-w-3xl space-y-6">
        <header className="flex flex-wrap items-end justify-between gap-4 border-b border-[var(--border)] pb-5">
          <div>
            <h2 className="font-serif text-2xl text-moon">照片库设置</h2>
            <p className="mt-1 text-xs text-moon-muted">
              支持多次追加导入不同文件夹，导入后自动按拍摄时间（EXIF 优先，缺失回退文件修改时间）归入时间轴年-月分组。
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              disabled={scanning}
              onClick={() => void pickAndImportFolder()}
              className="rounded-md bg-gold px-4 py-2 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
            >
              + 导入新文件夹
            </button>
            <button
              type="button"
              disabled={scanning}
              onClick={openImportModal}
              className="rounded-md border border-[var(--border)] px-3.5 py-2 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
            >
              手动输入路径
            </button>
            {folders.length > 0 && (
              <button
                type="button"
                disabled={scanning}
                onClick={() => void rescanAll()}
                className="rounded-md border border-[var(--border)] px-3.5 py-2 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
              >
                {scanning ? "扫描中…" : "重新扫描全部"}
              </button>
            )}
          </div>
        </header>

        {scanning && (
          <div className="rounded-lg border border-gold/25 bg-ink-navy/60 p-4">
            <div className="flex items-center justify-between text-xs text-moon">
              <span>正在导入照片…</span>
              <span className="font-mono text-gold">
                {progress && progress.total > 0
                  ? `${progress.done}/${progress.total} (${percent ?? 0}%)`
                  : "正在扫描目录…"}
              </span>
            </div>
            <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-white/10">
              {percent !== null ? (
                <div
                  className="h-full rounded-full bg-gold transition-[width] duration-200"
                  style={{ width: `${percent}%` }}
                />
              ) : (
                <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
              )}
            </div>
            {progress?.current && (
              <p className="mt-2 truncate font-mono text-[11px] text-moon-muted">
                {progress.current}
              </p>
            )}
          </div>
        )}

        {feedback && (
          <div
            role={feedback.kind === "error" ? "alert" : "status"}
            className={clsx(
              "rounded-lg border px-4 py-3 text-xs",
              feedback.kind === "error" &&
                "border-red-400/35 bg-red-500/15 text-red-200",
              feedback.kind === "notice" &&
                "border-gold/30 bg-gold/10 text-moon",
              feedback.kind === "success" &&
                "border-gold/35 bg-gold/15 text-gold",
            )}
          >
            {feedback.text}
          </div>
        )}

        <DataStorageCard />

        <section
          aria-label="自动分类"
          className="flex flex-wrap items-center justify-between gap-4 rounded-lg border border-[var(--border)] bg-ink-navy/45 px-4 py-3.5"
        >
          <div className="min-w-0 flex-1">
            <h3 className="font-serif text-lg text-moon">自动分类</h3>
            <p className="mt-1 text-xs text-moon-muted">
              导入照片时会自动分类；也可在此手动重新运行一次，补全相机、方向、镜头、地点等标签（结果见「智能分类」页）。
            </p>
          </div>
          <button
            type="button"
            disabled={autoTagging || scanning || (stats?.photo_count ?? 0) === 0}
            onClick={() => void handleRunAutoTag()}
            className="shrink-0 rounded-md border border-gold/40 bg-gold/10 px-3.5 py-2 text-xs text-gold transition-colors hover:bg-gold/20 disabled:cursor-not-allowed disabled:opacity-45"
          >
            {autoTagging ? "分类中…" : "重新自动分类"}
          </button>
        </section>

        <LibraryHealthCard
          autoPreview={autoPreviewHealth}
          onAutoPreviewConsumed={handleConsumeAutoPreview}
        />

        <ThumbMaintenanceCard
          autoScroll={autoScrollThumbs}
          onAutoScrollConsumed={handleConsumeAutoScrollThumbs}
          onJumpToHealthPreview={handleJumpToHealthPreview}
        />

        <SemanticIndexCard variant="full" />

        <section aria-label="已导入的照片文件夹" className="space-y-3">
          <div className="flex items-center justify-between">
            <h3 className="font-serif text-lg text-moon">
              已导入文件夹
              <span className="ml-2 font-mono text-xs text-gold">
                {folders.length}
              </span>
            </h3>
            {stats && (
              <span className="text-xs text-moon-muted">
                库内共 <span className="font-mono text-gold">{stats.photo_count}</span> 张照片
                {stats.video_skipped > 0 && ` · 已跳过 ${stats.video_skipped} 个视频`}
              </span>
            )}
          </div>

          {folders.length === 0 ? (
            <div className="rounded-lg border border-dashed border-[var(--border)] bg-ink-navy/30 p-8 text-center">
              <p className="font-serif text-base text-moon">尚未导入任何文件夹</p>
              <p className="mt-1 text-xs text-moon-muted">
                点击右上角「+ 导入新文件夹」选择照片所在目录，原文件不会被移动或修改
              </p>
            </div>
          ) : (
            <ul className="space-y-2">
              {folders.map((folder) => (
                <li
                  key={folder.id}
                  className="flex flex-wrap items-center justify-between gap-4 rounded-lg border border-[var(--border)] bg-ink-navy/45 px-4 py-3.5"
                >
                  <div className="min-w-0 flex-1">
                    <p
                      className="truncate font-mono text-sm text-moon"
                      title={folder.path}
                    >
                      {folder.path}
                    </p>
                    <p className="mt-1 text-[11px] text-moon-muted">
                      添加于 {fmtTimestamp(folder.added_at)} · 最近扫描{" "}
                      {fmtTimestamp(folder.last_scanned_at)}
                      {folder.video_skipped > 0 &&
                        ` · 跳过 ${folder.video_skipped} 个视频`}
                    </p>
                  </div>
                  <button
                    type="button"
                    disabled={scanning}
                    onClick={() => void importFolder(folder.path)}
                    className="shrink-0 rounded-full border border-[var(--border)] px-3 py-1 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
                  >
                    重新扫描
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="rounded-lg border border-[var(--border)] bg-ink-navy/30 p-4 text-xs leading-relaxed text-moon-muted">
          <p className="font-medium text-moon">导入规则说明</p>
          <ul className="mt-2 list-disc space-y-1 pl-4">
            <li>引用模式：仅读取原文件并在应用数据目录缓存缩略图，不移动、不改名、不修改原始照片。</li>
            <li>自动防重：按文件内容哈希（BLAKE3）查重，重复导入同一文件夹或跨目录重复照片均自动跳过。</li>
            <li>时间分类：优先读取 EXIF 拍摄时间，无 EXIF 时自动回退文件修改时间，并在首页与时间轴按「年-月」自动分组。</li>
          </ul>
        </section>
      </div>
    </div>
  );
}
