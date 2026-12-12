import { useCallback, useEffect, useRef, useState } from "react";
import clsx from "clsx";
import * as api from "@/services/api";
import { useLibrary } from "@/stores/library";
import { extractErrorMessage } from "@/utils/importFeedback";
import {
  computeHealthCardStats,
  formatAvailabilityReportFeedback,
  formatHealthHeadline,
  formatRelocateApplyFeedback,
} from "@/utils/libraryHealth";
import type {
  LibraryHealthSummary,
  RelocateApplyReport,
  RelocatePreview,
} from "@/types";

function fmtTime(unixSec: number | null): string {
  if (!unixSec) return "尚未检查";
  return new Date(unixSec * 1000).toLocaleString("zh-CN", { hour12: false });
}

interface Props {
  /** 从导出预览跳转过来时，自动滚动至本卡片并触发一次 dry-run 预览 */
  autoPreview?: boolean;
  onAutoPreviewConsumed?: () => void;
}

/** 设置页「照片库健康检查」卡片：轻量校验、BLAKE3 自动重定位 dry-run 预览与执行、离线清单导出 */
export function LibraryHealthCard({ autoPreview = false, onAutoPreviewConsumed }: Props) {
  const refreshLibrary = useLibrary((s) => s.refresh);
  const refreshStaleThumbs = useLibrary((s) => s.refreshStaleThumbs);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);
  const scanning = useLibrary((s) => s.scanning);

  const cardRef = useRef<HTMLElement>(null);
  const autoTriggeredRef = useRef(false);

  const [summary, setSummary] = useState<LibraryHealthSummary | null>(null);
  const [preview, setPreview] = useState<RelocatePreview | null>(null);
  const [applyReport, setApplyReport] = useState<RelocateApplyReport | null>(null);
  const [busyAction, setBusyAction] = useState<
    "check" | "preview" | "apply" | "export" | null
  >(null);
  const [statusMessage, setStatusMessage] = useState<{
    kind: "ok" | "warn" | "error";
    text: string;
  } | null>(null);
  const [showFixable, setShowFixable] = useState(true);
  const [showAmbiguous, setShowAmbiguous] = useState(true);
  const [showUnfound, setShowUnfound] = useState(false);

  const loadSummary = useCallback(async () => {
    try {
      const s = await api.getLibraryHealthSummary();
      setSummary(s);
    } catch {
      // 初始读取失败不阻断设置页展示
    }
  }, []);

  useEffect(() => {
    void loadSummary();
  }, [loadSummary]);

  const handleCheckAvailability = useCallback(async () => {
    if (busyAction || scanning) return;
    setBusyAction("check");
    setStatusMessage(null);
    setApplyReport(null);
    try {
      const report = await api.verifyLibraryAvailability();
      setSummary({
        total_photos: report.total_photos,
        online_count: report.online_count,
        offline_count: report.offline_count,
        last_verified_at: report.verified_at,
      });
      setPreview(null);
      const text = formatAvailabilityReportFeedback(report);
      setStatusMessage({
        kind: report.offline_count > 0 ? "warn" : "ok",
        text,
      });
      await refreshLibrary();
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  }, [busyAction, scanning, refreshLibrary]);

  const handlePreviewRelocate = useCallback(async () => {
    if (busyAction || scanning) return;
    setBusyAction("preview");
    setStatusMessage(null);
    setApplyReport(null);
    try {
      const res = await api.previewRelocateMissing();
      setPreview(res);
      setSummary((prev) => ({
        total_photos: res.total_photos,
        online_count: Math.max(0, res.total_photos - res.missing_count),
        offline_count: res.missing_count,
        last_verified_at: prev?.last_verified_at ?? Math.floor(Date.now() / 1000),
      }));
      setShowFixable(res.fixable_samples.length > 0);
      setShowAmbiguous(res.ambiguous_samples.length > 0);
      setShowUnfound(res.fixable_samples.length === 0 && res.unfound_samples.length > 0);
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  }, [busyAction, scanning]);

  useEffect(() => {
    if (!autoPreview || autoTriggeredRef.current) return;
    autoTriggeredRef.current = true;
    cardRef.current?.scrollIntoView({ behavior: "smooth", block: "start" });
    onAutoPreviewConsumed?.();
    void handlePreviewRelocate();
  }, [autoPreview, handlePreviewRelocate, onAutoPreviewConsumed]);

  const handleApplyRelocate = useCallback(async () => {
    if (busyAction || scanning) return;
    setBusyAction("apply");
    setStatusMessage(null);
    try {
      const rep = await api.applyRelocateMissing();
      setApplyReport(rep);
      setPreview(null);
      const nextSummary = await api.getLibraryHealthSummary();
      setSummary(nextSummary);
      const feedbackText = formatRelocateApplyFeedback(rep);
      setStatusMessage({
        kind: rep.unfound_count > 0 || rep.ambiguous_count > 0 ? "warn" : "ok",
        text: feedbackText,
      });
      setOpFeedback({
        kind: rep.relocated_count > 0 ? "success" : "notice",
        text: feedbackText,
      });
      await refreshLibrary();
      await refreshStaleThumbs(true);
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  }, [busyAction, scanning, refreshLibrary, refreshStaleThumbs, setOpFeedback]);

  const handleExportOfflineManifest = useCallback(async () => {
    if (busyAction) return;
    let targetPath: string | null = null;
    try {
      targetPath = await api.pickOfflineManifestSavePath();
    } catch (err) {
      setStatusMessage({
        kind: "error",
        text: `无法打开保存对话框：${extractErrorMessage(err)}`,
      });
      return;
    }
    if (!targetPath) return;

    setBusyAction("export");
    setStatusMessage(null);
    try {
      const res = await api.exportOfflinePhotosList(targetPath);
      setStatusMessage({
        kind: "ok",
        text: `已导出 ${res.exported_count} 条离线照片记录到：${res.target_path}`,
      });
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  }, [busyAction]);

  const stats = computeHealthCardStats(summary, preview);
  const headline = formatHealthHeadline(summary, preview, applyReport);
  const isBusy = busyAction !== null || scanning;
  const canApply =
    Boolean(preview) &&
    (preview!.fixable_count > 0 ||
      preview!.ambiguous_count > 0 ||
      preview!.unfound_count > 0);
  const offlineCountForExport = summary?.offline_count ?? stats.invalidCount;

  return (
    <section
      ref={cardRef}
      aria-label="照片库健康检查"
      className="space-y-4 rounded-lg border border-[var(--border)] bg-ink-navy/45 p-5"
    >
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="font-serif text-lg text-moon">照片库健康检查</h3>
            <span
              className={clsx(
                "rounded-full border px-2 py-0.5 text-[10px]",
                headline.tone === "ok" &&
                  "border-emerald-400/35 bg-emerald-500/10 text-emerald-200",
                headline.tone === "warn" &&
                  "border-amber-400/40 bg-amber-500/15 text-amber-200",
                headline.tone === "info" &&
                  "border-[var(--border)] bg-white/[0.04] text-moon-muted",
              )}
            >
              {stats.invalidCount > 0 ? `失效 ${stats.invalidCount} 条` : "路径健康"}
            </span>
          </div>
          <p className="mt-1.5 text-xs font-medium text-moon">{headline.title}</p>
          <p className="mt-1 text-[11px] leading-relaxed text-moon-muted">
            {headline.subtitle}
          </p>
          {summary?.last_verified_at && (
            <p className="mt-1 text-[10px] text-moon-muted/70">
              最近检查：{fmtTime(summary.last_verified_at)}
            </p>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={isBusy || stats.totalPhotos === 0}
            onClick={() => void handleCheckAvailability()}
            className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:cursor-not-allowed disabled:opacity-40"
          >
            {busyAction === "check" ? "检查中…" : "检查"}
          </button>
          <button
            type="button"
            disabled={isBusy || stats.totalPhotos === 0}
            onClick={() => void handlePreviewRelocate()}
            className="rounded-md border border-gold/45 bg-gold/10 px-3 py-1.5 text-xs font-medium text-gold transition-colors hover:bg-gold/20 disabled:cursor-not-allowed disabled:opacity-40"
          >
            {busyAction === "preview" ? "扫描预览中…" : "预览修复"}
          </button>
          <button
            type="button"
            disabled={isBusy || !canApply}
            onClick={() => void handleApplyRelocate()}
            title={
              canApply
                ? "仅更新唯一 BLAKE3 匹配项路径，多义项与找不到项标为离线，绝不删除记录"
                : "请先点击「预览修复」确认待修复清单"
            }
            className="rounded-md bg-gold px-3.5 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:cursor-not-allowed disabled:opacity-40"
          >
            {busyAction === "apply"
              ? "执行修复中…"
              : preview && preview.fixable_count > 0
                ? `执行修复 (${preview.fixable_count})`
                : "执行修复"}
          </button>
          {offlineCountForExport > 0 && (
            <button
              type="button"
              disabled={isBusy}
              onClick={() => void handleExportOfflineManifest()}
              className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-moon disabled:cursor-not-allowed disabled:opacity-40"
            >
              {busyAction === "export" ? "导出中…" : "导出离线清单"}
            </button>
          )}
        </div>
      </div>

      {/* 四格健康统计 */}
      <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
        <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
          <div className="text-[11px] text-moon-muted">路径失效</div>
          <div
            className={clsx(
              "mt-1 font-mono text-lg font-semibold",
              stats.invalidCount > 0 ? "text-red-300" : "text-emerald-300",
            )}
          >
            {stats.invalidCount}
            <span className="ml-1 text-xs font-normal text-moon-muted">条</span>
          </div>
        </div>
        <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
          <div className="text-[11px] text-moon-muted">可自动修复</div>
          <div
            className={clsx(
              "mt-1 font-mono text-lg font-semibold",
              (stats.fixableCount ?? 0) > 0 ? "text-gold" : "text-moon",
            )}
          >
            {stats.fixableCount ?? "—"}
            {stats.fixableCount !== null && (
              <span className="ml-1 text-xs font-normal text-moon-muted">条</span>
            )}
          </div>
        </div>
        <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
          <div className="text-[11px] text-moon-muted">待确认（多义）</div>
          <div
            className={clsx(
              "mt-1 font-mono text-lg font-semibold",
              (stats.ambiguousCount ?? 0) > 0 ? "text-amber-300" : "text-moon",
            )}
          >
            {stats.ambiguousCount ?? "—"}
            {stats.ambiguousCount !== null && (
              <span className="ml-1 text-xs font-normal text-moon-muted">条</span>
            )}
          </div>
        </div>
        <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
          <div className="text-[11px] text-moon-muted">找不到（标离线）</div>
          <div
            className={clsx(
              "mt-1 font-mono text-lg font-semibold",
              (stats.unfoundCount ?? 0) > 0 ? "text-red-300" : "text-moon",
            )}
          >
            {stats.unfoundCount ?? "—"}
            {stats.unfoundCount !== null && (
              <span className="ml-1 text-xs font-normal text-moon-muted">条</span>
            )}
          </div>
        </div>
      </div>

      {statusMessage && (
        <div
          role={statusMessage.kind === "error" ? "alert" : "status"}
          className={clsx(
            "rounded-md border px-3 py-2 text-xs leading-relaxed",
            statusMessage.kind === "error" &&
              "border-red-400/35 bg-red-500/15 text-red-200",
            statusMessage.kind === "warn" &&
              "border-amber-400/35 bg-amber-500/12 text-amber-100",
            statusMessage.kind === "ok" &&
              "border-emerald-400/35 bg-emerald-500/10 text-emerald-200",
          )}
        >
          {statusMessage.text}
        </div>
      )}

      {/* 不可访问库根警告 */}
      {preview && preview.unreadable_roots.length > 0 && (
        <div className="rounded-md border border-amber-400/35 bg-amber-500/10 px-3 py-2 text-[11px] text-amber-200">
          <p className="font-medium">
            以下已注册库目录当前无法访问（可能移动硬盘未连接），已跳过扫描：
          </p>
          <p className="mt-1 break-all font-mono text-amber-100/85">
            {preview.unreadable_roots.join(" · ")}
          </p>
        </div>
      )}

      {/* Dry-run 预览样例明细 */}
      {preview && preview.missing_count > 0 && (
        <div className="space-y-3 border-t border-[var(--border)] pt-3 text-xs">
          {preview.fixable_samples.length > 0 && (
            <div>
              <button
                type="button"
                onClick={() => setShowFixable((v) => !v)}
                className="flex w-full items-center justify-between text-left text-xs font-medium text-gold"
              >
                <span>
                  可自动修复样例（唯一 BLAKE3 匹配，展示前 {preview.fixable_samples.length} /{" "}
                  {preview.fixable_count} 条）
                </span>
                <span className="text-[11px] text-moon-muted">
                  {showFixable ? "收起" : "展开"}
                </span>
              </button>
              {showFixable && (
                <ul className="mt-1.5 max-h-48 space-y-1.5 overflow-y-auto rounded-md border border-[var(--border)] bg-black/35 px-3 py-2 font-mono text-[11px]">
                  {preview.fixable_samples.map((item) => (
                    <li
                      key={item.photo_id}
                      className="space-y-0.5 border-b border-white/[0.05] pb-1.5 last:border-none last:pb-0"
                    >
                      <div className="break-all text-moon-muted/75 line-through">
                        {item.old_path}
                      </div>
                      <div className="break-all text-emerald-200">→ {item.new_path}</div>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}

          {preview.ambiguous_samples.length > 0 && (
            <div>
              <button
                type="button"
                onClick={() => setShowAmbiguous((v) => !v)}
                className="flex w-full items-center justify-between text-left text-xs font-medium text-amber-200"
              >
                <span>
                  待确认列表（同一哈希匹配多份副本，不会自动改路径，展示前{" "}
                  {preview.ambiguous_samples.length} / {preview.ambiguous_count} 条）
                </span>
                <span className="text-[11px] text-moon-muted">
                  {showAmbiguous ? "收起" : "展开"}
                </span>
              </button>
              {showAmbiguous && (
                <ul className="mt-1.5 max-h-40 space-y-2 overflow-y-auto rounded-md border border-amber-400/25 bg-black/35 px-3 py-2 font-mono text-[11px]">
                  {preview.ambiguous_samples.map((item) => (
                    <li key={item.photo_id} className="space-y-0.5">
                      <div className="break-all text-amber-200">
                        原路径：{item.old_path}
                      </div>
                      {item.candidate_paths.map((cand) => (
                        <div key={cand} className="break-all pl-3 text-moon-muted">
                          • 候选：{cand}
                        </div>
                      ))}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}

          {preview.unfound_samples.length > 0 && (
            <div>
              <button
                type="button"
                onClick={() => setShowUnfound((v) => !v)}
                className="flex w-full items-center justify-between text-left text-xs font-medium text-red-200"
              >
                <span>
                  找不到原文件（将标记为离线，绝不删除库记录与缩略图，展示前{" "}
                  {preview.unfound_samples.length} / {preview.unfound_count} 条）
                </span>
                <span className="text-[11px] text-moon-muted">
                  {showUnfound ? "收起" : "展开"}
                </span>
              </button>
              {showUnfound && (
                <ul className="mt-1.5 max-h-40 space-y-1 overflow-y-auto rounded-md border border-red-400/25 bg-black/35 px-3 py-2 font-mono text-[11px] text-red-200/85">
                  {preview.unfound_samples.map((item) => (
                    <li key={item.photo_id} className="break-all">
                      • {item.old_path}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}

          <p className="text-[11px] text-moon-muted/80">
            安全保障：仅依据文件内容哈希（BLAKE3）唯一匹配时才更新路径，绝不按文件名猜测；不移动/删除任何文件，找不到的记录仅标记「离线」。
          </p>
        </div>
      )}
    </section>
  );
}
