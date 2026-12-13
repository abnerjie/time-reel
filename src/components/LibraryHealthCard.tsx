import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import clsx from "clsx";
import * as api from "@/services/api";
import { useLibrary } from "@/stores/library";
import { extractErrorMessage } from "@/utils/importFeedback";
import {
  buildPreviewFailureGroups,
  buildPurgeOfflineConfirmCopy,
  buildRelocateResultGroups,
  canSubmitPurgeOfflineConfirm,
  computeHealthCardStats,
  formatAvailabilityReportFeedback,
  formatFailureItemsForCopy,
  formatFixedItemsForCopy,
  formatHealthHeadline,
  formatPurgeOfflineButtonLabel,
  formatPurgeOfflineResultFeedback,
  formatRelocateApplyFeedback,
  shouldShowPurgeOfflineButton,
  truncatePathMiddle,
  type FailureReasonGroup,
  type HealthFailureReasonCode,
  type RelocateFixedItem,
} from "@/utils/libraryHealth";
import type {
  LibraryHealthSummary,
  PurgeOfflinePreview,
  RelocateAmbiguousSample,
  RelocateApplyReport,
  RelocatePreview,
  ResolveAmbiguousResult,
} from "@/types";

const DEFAULT_VISIBLE_ROWS = 10;

function fmtTime(unixSec: number | null): string {
  if (!unixSec) return "尚未检查";
  return new Date(unixSec * 1000).toLocaleString("zh-CN", { hour12: false });
}

function fmtClock(ms: number): string {
  return new Date(ms).toLocaleTimeString("zh-CN", { hour12: false });
}

function extractParentDir(filePath: string): string {
  const idx = Math.max(filePath.lastIndexOf("\\"), filePath.lastIndexOf("/"));
  if (idx <= 0) return filePath;
  if (idx === 2 && filePath[1] === ":") return filePath.slice(0, 3);
  return filePath.slice(0, idx);
}

async function copyTextToClipboard(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }
  const textarea = document.createElement("textarea");
  textarea.value = text;
  textarea.style.position = "fixed";
  textarea.style.opacity = "0";
  document.body.appendChild(textarea);
  textarea.select();
  const ok = document.execCommand("copy");
  document.body.removeChild(textarea);
  if (!ok) {
    throw new Error("无法写入剪贴板");
  }
}

interface Props {
  /** 从导出预览或缩略图卡片跳转过来时，自动滚动至本卡片并触发一次 dry-run 预览 */
  autoPreview?: boolean;
  onAutoPreviewConsumed?: () => void;
}

/** 可展开/复制的路径行（默认超长中间省略，避免 50+ 条明细截断错位） */
function PathLine({
  prefix,
  path,
  tone = "muted",
  strike = false,
  expanded,
  copiedKey,
  copyId,
  onToggleExpand,
  onCopy,
}: {
  prefix?: string;
  path: string;
  tone?: "muted" | "success" | "warn" | "normal";
  strike?: boolean;
  expanded: boolean;
  copiedKey: string | null;
  copyId: string;
  onToggleExpand: () => void;
  onCopy: (id: string, text: string) => void;
}) {
  const needsTruncate = path.length > 68;
  const displayPath = expanded || !needsTruncate ? path : truncatePathMiddle(path, 68);
  const isCopied = copiedKey === copyId;

  return (
    <div className="flex min-w-0 items-start justify-between gap-2">
      <button
        type="button"
        onClick={onToggleExpand}
        title={expanded ? "点击收起路径" : `点击展开完整路径：${path}`}
        className={clsx(
          "min-w-0 flex-1 text-left font-mono text-[11px] leading-relaxed transition-colors",
          expanded ? "break-all" : "break-all sm:truncate",
          strike && "line-through",
          tone === "muted" && "text-moon-muted/80 hover:text-moon-muted",
          tone === "success" && "text-emerald-200/95 hover:text-emerald-200",
          tone === "warn" && "text-amber-200/90 hover:text-amber-100",
          tone === "normal" && "text-moon/90 hover:text-moon",
        )}
      >
        {prefix && <span className="mr-1 select-none opacity-80">{prefix}</span>}
        {displayPath}
      </button>
      <div className="flex shrink-0 items-center gap-1.5 pt-0.5">
        {needsTruncate && (
          <button
            type="button"
            onClick={onToggleExpand}
            className="rounded border border-white/10 px-1.5 py-0.5 text-[10px] text-moon-muted transition-colors hover:border-gold/40 hover:text-moon"
          >
            {expanded ? "收起" : "完整"}
          </button>
        )}
        <button
          type="button"
          onClick={() => onCopy(copyId, path)}
          className="rounded border border-white/10 px-1.5 py-0.5 text-[10px] text-moon-muted transition-colors hover:border-gold/40 hover:text-gold"
        >
          {isCopied ? "已复制" : "复制"}
        </button>
      </div>
    </div>
  );
}

/** 失败原因分组折叠面板（供预览态和修复结果态复用） */
function FailureReasonAccordion({
  groups,
  sectionTitle,
  totalCount,
  defaultExpanded,
  copiedKey,
  onCopy,
  onCopyAll,
}: {
  groups: FailureReasonGroup[];
  sectionTitle: string;
  totalCount: number;
  defaultExpanded: boolean;
  copiedKey: string | null;
  onCopy: (id: string, text: string) => void;
  onCopyAll: () => void;
}) {
  const [openCodes, setOpenCodes] = useState<Record<string, boolean>>(() => {
    const initial: Record<string, boolean> = {};
    groups.forEach((g, idx) => {
      initial[g.code] = defaultExpanded && idx === 0;
    });
    return initial;
  });
  const [showAllCodes, setShowAllCodes] = useState<Record<string, boolean>>({});
  const [expandedPaths, setExpandedPaths] = useState<Record<string, boolean>>({});

  useEffect(() => {
    setOpenCodes((prev) => {
      const next: Record<string, boolean> = {};
      groups.forEach((g, idx) => {
        next[g.code] = prev[g.code] ?? (defaultExpanded && idx === 0);
      });
      return next;
    });
  }, [groups, defaultExpanded]);

  if (groups.length === 0 || totalCount <= 0) return null;

  const allOpen = groups.every((g) => Boolean(openCodes[g.code]));
  const toggleAllGroups = () => {
    const target = !allOpen;
    const next: Record<string, boolean> = {};
    for (const g of groups) {
      next[g.code] = target;
    }
    setOpenCodes(next);
  };

  const toggleGroup = (code: HealthFailureReasonCode) => {
    setOpenCodes((prev) => ({ ...prev, [code]: !prev[code] }));
  };

  const toggleShowAll = (code: HealthFailureReasonCode) => {
    setShowAllCodes((prev) => ({ ...prev, [code]: !prev[code] }));
  };

  const togglePath = (key: string) => {
    setExpandedPaths((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  return (
    <div
      data-health-section="failures"
      className="space-y-2.5 rounded-lg border border-amber-400/25 bg-amber-500/[0.04] p-3.5"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="font-serif text-sm text-amber-200">{sectionTitle}</span>
          <span className="rounded-full border border-amber-400/35 bg-amber-500/12 px-2 py-0.5 font-mono text-[10px] text-amber-200">
            共 {totalCount} 张
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={toggleAllGroups}
            className="rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-moon-muted transition-colors hover:border-amber-300/45 hover:text-amber-100"
          >
            {allOpen ? "全部收起" : "全部展开"}
          </button>
          <button
            type="button"
            onClick={onCopyAll}
            className="rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
          >
            {copiedKey === "copy-all-failures" ? "已复制 ✓" : "复制失败清单"}
          </button>
        </div>
      </div>

      <div className="space-y-2">
        {groups.map((group) => {
          const isOpen = Boolean(openCodes[group.code]);
          const showAll = Boolean(showAllCodes[group.code]);
          const visibleItems = showAll
            ? group.items
            : group.items.slice(0, DEFAULT_VISIBLE_ROWS);
          const hiddenCount = Math.max(0, group.items.length - visibleItems.length);

          return (
            <div
              key={group.code}
              className="overflow-hidden rounded-md border border-amber-400/20 bg-black/30"
            >
              <button
                type="button"
                onClick={() => toggleGroup(group.code)}
                className="flex w-full items-center justify-between gap-3 px-3 py-2 text-left transition-colors hover:bg-white/[0.03]"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-xs font-medium text-amber-100">{group.label}</span>
                    <span className="rounded-full border border-amber-400/30 bg-amber-500/10 px-1.5 py-0.5 font-mono text-[10px] text-amber-200">
                      {group.count} 张
                    </span>
                  </div>
                  <p className="mt-0.5 text-[11px] leading-relaxed text-moon-muted">
                    {group.description}
                  </p>
                </div>
                <span className="shrink-0 text-[11px] text-moon-muted">
                  {isOpen ? "收起" : "展开"}
                </span>
              </button>

              {isOpen && (
                <div className="border-t border-white/[0.06] px-3 py-2">
                  <ul className="max-h-96 space-y-2 overflow-y-auto pr-1">
                    {visibleItems.map((item) => {
                      const pathKey = `fail-${group.code}-${item.photo_id}`;
                      return (
                        <li
                          key={pathKey}
                          className="space-y-1 border-b border-white/[0.05] pb-2 last:border-none last:pb-0"
                        >
                          <div className="flex min-w-0 flex-wrap items-baseline justify-between gap-2">
                            <span className="break-all text-xs font-medium text-moon">
                              {item.file_name}
                            </span>
                            <span className="rounded border border-amber-400/25 bg-amber-500/10 px-1.5 py-0.5 text-[10px] text-amber-200/95">
                              {item.reasonDetail}
                            </span>
                          </div>
                          <PathLine
                            prefix="原路径："
                            path={item.old_path}
                            tone="muted"
                            expanded={Boolean(expandedPaths[pathKey])}
                            copiedKey={copiedKey}
                            copyId={pathKey}
                            onToggleExpand={() => togglePath(pathKey)}
                            onCopy={onCopy}
                          />
                        </li>
                      );
                    })}
                  </ul>

                  {group.items.length > DEFAULT_VISIBLE_ROWS && (
                    <div className="mt-2 flex items-center justify-between border-t border-white/[0.05] pt-2 text-[11px]">
                      <span className="text-moon-muted">
                        当前展示 {visibleItems.length} / {group.items.length} 条
                      </span>
                      <button
                        type="button"
                        onClick={() => toggleShowAll(group.code)}
                        className="font-medium text-gold transition-colors hover:text-[#e3c08e]"
                      >
                        {showAll
                          ? `收起至前 ${DEFAULT_VISIBLE_ROWS} 条`
                          : `展开全部（其余 ${hiddenCount} 条）`}
                      </button>
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** 待人工确认（多义同哈希候选）交互区：列出每个候选路径并支持点选校验落库 */
function AmbiguousResolveSection({
  items,
  totalCount,
  resolvingKey,
  itemFeedback,
  copiedKey,
  onResolve,
  onCopy,
}: {
  items: RelocateAmbiguousSample[];
  totalCount: number;
  resolvingKey: string | null;
  itemFeedback: Record<number, { kind: "warn" | "error"; text: string }>;
  copiedKey: string | null;
  onResolve: (photoId: number, candidatePath: string) => void;
  onCopy: (id: string, text: string) => void;
}) {
  const [open, setOpen] = useState(true);
  const [showAll, setShowAll] = useState(false);
  const [expandedPaths, setExpandedPaths] = useState<Record<string, boolean>>({});

  if (items.length === 0) return null;

  const visible = showAll ? items : items.slice(0, DEFAULT_VISIBLE_ROWS);
  const togglePath = (key: string) =>
    setExpandedPaths((prev) => ({ ...prev, [key]: !prev[key] }));

  return (
    <div
      data-health-section="ambiguous"
      className="space-y-2.5 rounded-lg border border-amber-400/35 bg-amber-500/[0.06] p-3.5"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          onClick={() => setOpen((v) => !v)}
          className="flex min-w-0 flex-1 items-center gap-2 text-left"
        >
          <span className="font-serif text-sm text-amber-200">待人工确认（多义候选）</span>
          <span className="rounded-full border border-amber-400/40 bg-amber-500/15 px-2 py-0.5 font-mono text-[10px] text-amber-200">
            {totalCount} 张
          </span>
          <span className="text-[11px] text-moon-muted">
            找到多个同哈希候选，请点选目标路径（确认前将再次校验 BLAKE3 一致性）
          </span>
        </button>
        <button
          type="button"
          onClick={() => setOpen((v) => !v)}
          className="shrink-0 text-[11px] text-moon-muted hover:text-moon"
        >
          {open ? "收起" : "展开"}
        </button>
      </div>

      {open && (
        <div className="space-y-2.5">
          <ul className="max-h-96 space-y-2.5 overflow-y-auto pr-1">
            {visible.map((item) => {
              const feedback = itemFeedback[item.photo_id];
              const origKey = `amb-orig-${item.photo_id}`;
              return (
                <li
                  key={item.photo_id}
                  className="space-y-2 rounded-md border border-amber-400/20 bg-black/35 p-3"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="break-all text-xs font-medium text-moon">
                      {item.file_name}
                    </span>
                    <span className="rounded border border-amber-400/30 bg-amber-500/10 px-1.5 py-0.5 text-[10px] text-amber-200">
                      {item.candidate_paths.length} 处同哈希候选
                    </span>
                  </div>

                  <PathLine
                    prefix="原路径："
                    path={item.old_path}
                    tone="muted"
                    expanded={Boolean(expandedPaths[origKey])}
                    copiedKey={copiedKey}
                    copyId={origKey}
                    onToggleExpand={() => togglePath(origKey)}
                    onCopy={onCopy}
                  />

                  <div className="space-y-1.5 pl-2">
                    {item.candidate_paths.map((cand, idx) => {
                      const candKey = `amb-cand-${item.photo_id}-${idx}`;
                      const actionKey = `${item.photo_id}::${cand}`;
                      const isThisBusy = resolvingKey === actionKey;
                      const isAnyBusy = resolvingKey !== null;
                      return (
                        <div
                          key={cand}
                          className="flex flex-wrap items-center justify-between gap-2 rounded border border-white/[0.06] bg-white/[0.02] px-2.5 py-1.5"
                        >
                          <div className="min-w-0 flex-1">
                            <PathLine
                              prefix={`候选 ${idx + 1}：`}
                              path={cand}
                              tone="normal"
                              expanded={Boolean(expandedPaths[candKey])}
                              copiedKey={copiedKey}
                              copyId={candKey}
                              onToggleExpand={() => togglePath(candKey)}
                              onCopy={onCopy}
                            />
                          </div>
                          <button
                            type="button"
                            disabled={isAnyBusy}
                            onClick={() => onResolve(item.photo_id, cand)}
                            className="shrink-0 rounded-md border border-gold/45 bg-gold/12 px-2.5 py-1 text-[11px] font-medium text-gold transition-colors hover:bg-gold/25 disabled:cursor-not-allowed disabled:opacity-45"
                          >
                            {isThisBusy ? "校验并确认中…" : "确认使用此路径"}
                          </button>
                        </div>
                      );
                    })}
                  </div>

                  {feedback && (
                    <div
                      role={feedback.kind === "error" ? "alert" : "status"}
                      className={clsx(
                        "rounded border px-2.5 py-1.5 text-[11px] leading-relaxed",
                        feedback.kind === "error"
                          ? "border-red-400/35 bg-red-500/12 text-red-200"
                          : "border-amber-400/35 bg-amber-500/12 text-amber-100",
                      )}
                    >
                      {feedback.text}
                    </div>
                  )}
                </li>
              );
            })}
          </ul>

          {items.length > DEFAULT_VISIBLE_ROWS && (
            <div className="flex items-center justify-between border-t border-white/[0.06] pt-2 text-[11px]">
              <span className="text-moon-muted">
                当前展示 {visible.length} / {items.length} 条
              </span>
              <button
                type="button"
                onClick={() => setShowAll((v) => !v)}
                className="font-medium text-gold transition-colors hover:text-[#e3c08e]"
              >
                {showAll
                  ? `收起至前 ${DEFAULT_VISIBLE_ROWS} 条`
                  : `展开全部（共 ${items.length} 条）`}
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** 二次确认弹窗：清理状态为 offline 的库记录与应用缩略图缓存（绝不删除磁盘原文件） */
function PurgeOfflineConfirmModal({
  open,
  fallbackCount,
  preview,
  loadingPreview,
  previewError,
  acknowledged,
  purging,
  exporting,
  onToggleAcknowledged,
  onExportManifest,
  onCancel,
  onConfirm,
}: {
  open: boolean;
  fallbackCount: number;
  preview: PurgeOfflinePreview | null;
  loadingPreview: boolean;
  previewError: string | null;
  acknowledged: boolean;
  purging: boolean;
  exporting: boolean;
  onToggleAcknowledged: (checked: boolean) => void;
  onExportManifest: () => void;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  if (!open) return null;

  const copy = buildPurgeOfflineConfirmCopy(preview, fallbackCount);
  const canConfirm = canSubmitPurgeOfflineConfirm({
    preview,
    acknowledged,
    busy: purging,
    loadingPreview,
  });

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 px-4 backdrop-blur-sm"
      role="dialog"
      aria-modal="true"
      aria-labelledby="purge-offline-confirm-title"
      onClick={() => !purging && onCancel()}
    >
      <div
        className="w-full max-w-lg rounded-xl border border-red-400/35 bg-ink-navy/95 p-6 shadow-[0_30px_120px_rgba(0,0,0,0.8)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-2">
          <h2 id="purge-offline-confirm-title" className="font-serif text-xl text-moon">
            {copy.title}
          </h2>
          {preview && (
            <span className="rounded-full border border-red-400/40 bg-red-500/12 px-2.5 py-0.5 font-mono text-[11px] text-red-200">
              {preview.offline_count} 条离线
            </span>
          )}
        </div>

        <p className="mt-2.5 text-xs leading-relaxed text-moon-muted">{copy.summary}</p>

        {previewError && (
          <div
            role="alert"
            className="mt-3 rounded-md border border-red-400/35 bg-red-500/15 px-3 py-2 text-xs text-red-200"
          >
            读取待清理清单失败：{previewError}
          </div>
        )}

        {loadingPreview ? (
          <div className="mt-3 rounded-md border border-[var(--border)] bg-black/35 px-3 py-4 text-center text-xs text-moon-muted">
            正在统计离线条目与缓存大小…
          </div>
        ) : (
          copy.previewSamples.length > 0 && (
            <div className="mt-3 space-y-1.5">
              <div className="flex items-center justify-between text-[11px] text-moon-muted">
                <span>待清理样例（前 {copy.previewSamples.length} 条文件名）</span>
                {preview && preview.decode_failed_count > 0 && (
                  <span className="text-amber-200/90">
                    其中 {preview.decode_failed_count} 条解码失败
                  </span>
                )}
              </div>
              <ul className="max-h-44 space-y-1 overflow-y-auto rounded-md border border-[var(--border)] bg-black/35 px-3 py-2 font-mono text-[11px] text-moon/90">
                {copy.previewSamples.map((item) => (
                  <li
                    key={item.photo_id}
                    className="flex items-center justify-between gap-2 truncate"
                    title={`${item.old_path}（${item.reason}）`}
                  >
                    <span className="truncate">• {item.file_name}</span>
                    <span className="shrink-0 text-[10px] text-moon-muted">{item.reason}</span>
                  </li>
                ))}
                {copy.remainingCount > 0 && (
                  <li className="pt-0.5 text-moon-muted">
                    … 以及其余 {copy.remainingCount} 条离线条目
                  </li>
                )}
              </ul>
            </div>
          )
        )}

        <div className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-md border border-gold/30 bg-gold/[0.06] px-3 py-2 text-[11px] leading-relaxed text-amber-100/90">
          <span className="min-w-0 flex-1">{copy.exportHint}</span>
          <button
            type="button"
            disabled={purging || exporting}
            onClick={onExportManifest}
            className="shrink-0 rounded border border-gold/45 bg-gold/12 px-2.5 py-1 text-[11px] font-medium text-gold transition-colors hover:bg-gold/25 disabled:cursor-not-allowed disabled:opacity-45"
          >
            {exporting ? "导出中…" : "先导出离线清单"}
          </button>
        </div>

        <label className="mt-4 flex cursor-pointer items-start gap-2.5 rounded-md border border-white/10 bg-black/25 px-3 py-2.5 text-xs text-moon">
          <input
            type="checkbox"
            checked={acknowledged}
            disabled={purging || loadingPreview || (preview?.offline_count ?? 0) === 0}
            onChange={(e) => onToggleAcknowledged(e.target.checked)}
            className="mt-0.5 h-3.5 w-3.5 shrink-0 accent-red-500 disabled:cursor-not-allowed"
          />
          <span className="leading-relaxed">{copy.checkboxLabel}</span>
        </label>

        {purging && (
          <div
            role="status"
            className="mt-3 flex items-center gap-2 rounded-md border border-amber-400/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-100"
          >
            <span className="inline-block h-3 w-3 animate-spin rounded-full border-2 border-amber-300 border-t-transparent" />
            <span>正在清理离线记录与缩略图缓存，请稍候…</span>
          </div>
        )}

        <div className="mt-5 flex items-center justify-end gap-2">
          <button
            type="button"
            disabled={purging}
            onClick={onCancel}
            className="rounded-md border border-[var(--border)] px-4 py-2 text-xs text-moon-muted transition-colors hover:text-moon disabled:cursor-not-allowed disabled:opacity-40"
          >
            取消
          </button>
          <button
            type="button"
            disabled={!canConfirm}
            onClick={onConfirm}
            className="rounded-md bg-red-500/85 px-4 py-2 text-xs font-medium text-white transition-colors hover:bg-red-500 disabled:cursor-not-allowed disabled:opacity-40"
          >
            {purging ? "正在清理…" : copy.confirmButtonLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

/** 设置页「照片库健康检查」卡片：轻量校验、BLAKE3 自动重定位 dry-run 预览与执行、多义人工确认、离线清单导出、离线条目清理 */
export function LibraryHealthCard({ autoPreview = false, onAutoPreviewConsumed }: Props) {
  const refreshLibrary = useLibrary((s) => s.refresh);
  const refreshStaleThumbs = useLibrary((s) => s.refreshStaleThumbs);
  const bumpThumbCacheRevision = useLibrary((s) => s.bumpThumbCacheRevision);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);
  const scanning = useLibrary((s) => s.scanning);

  const cardRef = useRef<HTMLElement>(null);
  const autoTriggeredRef = useRef(false);
  const copyTimerRef = useRef<number | null>(null);

  const [summary, setSummary] = useState<LibraryHealthSummary | null>(null);
  const [dbOfflineCount, setDbOfflineCount] = useState<number>(0);
  const [preview, setPreview] = useState<RelocatePreview | null>(null);
  const [applyReport, setApplyReport] = useState<RelocateApplyReport | null>(null);
  const [manualResolved, setManualResolved] = useState<Map<number, ResolveAmbiguousResult>>(
    () => new Map(),
  );
  const [resolvingKey, setResolvingKey] = useState<string | null>(null);
  const [ambiguousFeedback, setAmbiguousFeedback] = useState<
    Record<number, { kind: "warn" | "error"; text: string }>
  >({});
  const [busyAction, setBusyAction] = useState<
    "check" | "preview" | "apply" | "export" | "purge" | null
  >(null);
  const [purgeModalOpen, setPurgeModalOpen] = useState(false);
  const [purgePreview, setPurgePreview] = useState<PurgeOfflinePreview | null>(null);
  const [purgePreviewLoading, setPurgePreviewLoading] = useState(false);
  const [purgePreviewError, setPurgePreviewError] = useState<string | null>(null);
  const [purgeAcknowledged, setPurgeAcknowledged] = useState(false);
  const [statusMessage, setStatusMessage] = useState<{
    kind: "ok" | "warn" | "error";
    text: string;
  } | null>(null);
  const [exportResult, setExportResult] = useState<{
    count: number;
    path: string;
  } | null>(null);
  const [lastRefreshedAt, setLastRefreshedAt] = useState<number | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  // 折叠与展开全部状态
  const [showPreviewFixable, setShowPreviewFixable] = useState(true);
  const [showAllPreviewFixable, setShowAllPreviewFixable] = useState(false);
  const [showAppliedFixed, setShowAppliedFixed] = useState(true);
  const [showAllAppliedFixed, setShowAllAppliedFixed] = useState(false);
  const [expandedPaths, setExpandedPaths] = useState<Record<string, boolean>>({});

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const handleCopy = useCallback(async (id: string, text: string) => {
    try {
      await copyTextToClipboard(text);
      setCopiedKey(id);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedKey((curr) => (curr === id ? null : curr));
      }, 1800);
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
    }
  }, []);

  const toggleExpandedPath = useCallback((key: string) => {
    setExpandedPaths((prev) => ({ ...prev, [key]: !prev[key] }));
  }, []);

  const loadSummary = useCallback(async () => {
    try {
      const s = await api.getLibraryHealthSummary();
      setSummary(s);
      setDbOfflineCount(s.offline_count);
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
    setManualResolved(new Map());
    setAmbiguousFeedback({});
    try {
      const report = await api.verifyLibraryAvailability();
      setSummary({
        total_photos: report.total_photos,
        online_count: report.online_count,
        offline_count: report.offline_count,
        last_verified_at: report.verified_at,
      });
      setDbOfflineCount(report.offline_count);
      setPreview(null);
      const text = formatAvailabilityReportFeedback(report);
      setStatusMessage({
        kind: report.offline_count > 0 ? "warn" : "ok",
        text,
      });
      await refreshLibrary();
      setLastRefreshedAt(Date.now());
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
    setManualResolved(new Map());
    setAmbiguousFeedback({});
    setShowAllPreviewFixable(false);
    try {
      const res = await api.previewRelocateMissing();
      setPreview(res);
      setSummary((prev) => ({
        total_photos: res.total_photos,
        online_count: Math.max(0, res.total_photos - res.missing_count),
        offline_count: res.missing_count,
        last_verified_at: prev?.last_verified_at ?? Math.floor(Date.now() / 1000),
      }));
      setShowPreviewFixable(res.fixable_samples.length > 0);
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
    setManualResolved(new Map());
    setAmbiguousFeedback({});
    setShowAllAppliedFixed(false);
    try {
      const rep = await api.applyRelocateMissing();
      setApplyReport(rep);
      setPreview(null);
      setShowAppliedFixed(true);
      const nextSummary = await api.getLibraryHealthSummary();
      setSummary(nextSummary);
      setDbOfflineCount(nextSummary.offline_count);
      const feedbackText = formatRelocateApplyFeedback(rep);
      setStatusMessage({
        kind:
          rep.unfound_count > 0 || rep.ambiguous_count > 0 || rep.skipped_conflicts > 0
            ? "warn"
            : "ok",
        text: feedbackText,
      });
      setOpFeedback({
        kind: rep.relocated_count > 0 || rep.restored_online_count > 0 ? "success" : "notice",
        text: feedbackText,
      });
      bumpThumbCacheRevision();
      await refreshLibrary();
      await refreshStaleThumbs(true);
      setLastRefreshedAt(Date.now());
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  }, [
    busyAction,
    scanning,
    bumpThumbCacheRevision,
    refreshLibrary,
    refreshStaleThumbs,
    setOpFeedback,
  ]);

  const handleResolveAmbiguous = useCallback(
    async (photoId: number, candidatePath: string) => {
      if (resolvingKey || busyAction || scanning) return;
      const key = `${photoId}::${candidatePath}`;
      setResolvingKey(key);
      setAmbiguousFeedback((prev) => {
        const next = { ...prev };
        delete next[photoId];
        return next;
      });
      try {
        const res = await api.resolveAmbiguousRelocate(photoId, candidatePath);
        if (res.status === "updated") {
          setManualResolved((prev) => {
            const next = new Map(prev);
            next.set(photoId, res);
            return next;
          });
          const nextSummary = await api.getLibraryHealthSummary();
          setSummary(nextSummary);
          setDbOfflineCount(nextSummary.offline_count);
          const msg = `${res.new_file_name}：${res.message}（${res.new_path}）`;
          setStatusMessage({ kind: "ok", text: msg });
          setOpFeedback({ kind: "success", text: msg });
          bumpThumbCacheRevision();
          await refreshLibrary();
          await refreshStaleThumbs(true);
          setLastRefreshedAt(Date.now());
        } else {
          setAmbiguousFeedback((prev) => ({
            ...prev,
            [photoId]: { kind: "warn", text: res.message },
          }));
        }
      } catch (err) {
        setAmbiguousFeedback((prev) => ({
          ...prev,
          [photoId]: { kind: "error", text: extractErrorMessage(err) },
        }));
      } finally {
        setResolvingKey(null);
      }
    },
    [
      resolvingKey,
      busyAction,
      scanning,
      bumpThumbCacheRevision,
      refreshLibrary,
      refreshStaleThumbs,
      setOpFeedback,
    ],
  );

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
      setExportResult({
        count: res.exported_count,
        path: res.target_path,
      });
      setStatusMessage({
        kind: "ok",
        text: `已导出 ${res.exported_count} 条离线/失败清单（含失败原因列）`,
      });
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  }, [busyAction]);

  const handleOpenExportFolder = useCallback(async (filePath: string) => {
    try {
      await api.openDirectoryInExplorer(extractParentDir(filePath));
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
    }
  }, []);

  const handleOpenPurgeModal = useCallback(async () => {
    if (busyAction || resolvingKey || scanning) return;
    setPurgeModalOpen(true);
    setPurgeAcknowledged(false);
    setPurgePreview(null);
    setPurgePreviewError(null);
    setPurgePreviewLoading(true);
    try {
      const res = await api.previewPurgeOffline();
      setPurgePreview(res);
      setDbOfflineCount(res.offline_count);
    } catch (err) {
      setPurgePreviewError(extractErrorMessage(err));
    } finally {
      setPurgePreviewLoading(false);
    }
  }, [busyAction, resolvingKey, scanning]);

  const handleClosePurgeModal = useCallback(() => {
    if (busyAction === "purge") return;
    setPurgeModalOpen(false);
    setPurgePreview(null);
    setPurgePreviewError(null);
    setPurgeAcknowledged(false);
  }, [busyAction]);

  const handleConfirmPurgeOffline = useCallback(async () => {
    if (busyAction || resolvingKey || scanning) return;
    setBusyAction("purge");
    setStatusMessage(null);
    try {
      const res = await api.purgeOfflinePhotos();
      const feedbackText = formatPurgeOfflineResultFeedback(res);
      setPurgeModalOpen(false);
      setPurgePreview(null);
      setPurgePreviewError(null);
      setPurgeAcknowledged(false);
      setPreview(null);
      setApplyReport(null);
      setManualResolved(new Map());
      setAmbiguousFeedback({});

      const nextSummary = await api.getLibraryHealthSummary();
      setSummary(nextSummary);
      setDbOfflineCount(nextSummary.offline_count);

      setStatusMessage({
        kind: res.failures.length > 0 ? "warn" : "ok",
        text: feedbackText,
      });
      setOpFeedback({
        kind: res.failures.length > 0 ? "notice" : "success",
        text: feedbackText,
      });
      bumpThumbCacheRevision();
      await refreshLibrary();
      await refreshStaleThumbs(true);
      setLastRefreshedAt(Date.now());
    } catch (err) {
      setStatusMessage({ kind: "error", text: extractErrorMessage(err) });
      setPurgePreviewError(extractErrorMessage(err));
    } finally {
      setBusyAction(null);
    }
  }, [
    busyAction,
    resolvingKey,
    scanning,
    bumpThumbCacheRevision,
    refreshLibrary,
    refreshStaleThumbs,
    setOpFeedback,
  ]);

  const appliedGroups = useMemo(
    () => (applyReport ? buildRelocateResultGroups(applyReport, manualResolved) : null),
    [applyReport, manualResolved],
  );

  const previewFailureGroups = useMemo(
    () => (preview ? buildPreviewFailureGroups(preview, manualResolved) : []),
    [preview, manualResolved],
  );

  const previewRemainingAmbiguous = useMemo(() => {
    if (!preview) return [];
    return preview.ambiguous_samples.filter(
      (item) => manualResolved.get(item.photo_id)?.status !== "updated",
    );
  }, [preview, manualResolved]);

  const previewManualFixedItems = useMemo<RelocateFixedItem[]>(() => {
    if (!preview || manualResolved.size === 0) return [];
    const list: RelocateFixedItem[] = [];
    for (const res of manualResolved.values()) {
      if (res.status === "updated") {
        list.push({
          photo_id: res.photo_id,
          file_name: res.new_file_name,
          old_file_name: res.new_file_name,
          old_path: res.old_path,
          new_path: res.new_path,
          was_offline: res.was_offline,
          source: "manual",
        });
      }
    }
    return list;
  }, [preview, manualResolved]);

  const stats = computeHealthCardStats(summary, preview, applyReport, manualResolved);
  const headline = formatHealthHeadline(summary, preview, applyReport, manualResolved);
  const isBusy = busyAction !== null || resolvingKey !== null || scanning;
  const canApply =
    Boolean(preview) &&
    (preview!.fixable_count > 0 ||
      previewRemainingAmbiguous.length > 0 ||
      preview!.unfound_count > 0);
  const offlineCountForExport =
    summary?.offline_count ??
    appliedGroups?.failedCount ??
    stats.invalidCount;
  const unreadableRoots =
    preview?.unreadable_roots ?? applyReport?.unreadable_roots ?? [];

  const allAppliedFixedForDisplay = useMemo<RelocateFixedItem[]>(() => {
    if (!appliedGroups) return [];
    return [...appliedGroups.fixedItems, ...appliedGroups.restoredInPlaceItems];
  }, [appliedGroups]);

  const visibleAppliedFixed = showAllAppliedFixed
    ? allAppliedFixedForDisplay
    : allAppliedFixedForDisplay.slice(0, DEFAULT_VISIBLE_ROWS);

  const visiblePreviewFixable = useMemo(() => {
    if (!preview) return [];
    return showAllPreviewFixable
      ? preview.fixable_samples
      : preview.fixable_samples.slice(0, DEFAULT_VISIBLE_ROWS);
  }, [preview, showAllPreviewFixable]);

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
            {lastRefreshedAt !== null && (
              <span className="rounded-full border border-emerald-400/30 bg-emerald-500/10 px-2 py-0.5 text-[10px] text-emerald-200">
                ✓ 已刷新照片列表与角标（{fmtClock(lastRefreshedAt)}）
              </span>
            )}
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
                ? "仅更新唯一 BLAKE3 匹配项路径，多义项保留人工确认、找不到项标为离线，绝不删除记录"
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
          {shouldShowPurgeOfflineButton(dbOfflineCount) && (
            <button
              type="button"
              disabled={isBusy}
              onClick={() => void handleOpenPurgeModal()}
              title="仅清理状态为「离线」的数据库记录与应用缩略图缓存，绝不删除磁盘上的用户原文件"
              className="rounded-md border border-red-400/40 bg-red-500/10 px-3 py-1.5 text-xs font-medium text-red-200 transition-colors hover:bg-red-500/20 disabled:cursor-not-allowed disabled:opacity-40"
            >
              {formatPurgeOfflineButtonLabel(dbOfflineCount, busyAction === "purge")}
            </button>
          )}
        </div>
      </div>

      {/* 四格状态总览（按当前阶段切换语义，杜绝无法解释的裸数字或无意义占位） */}
      {stats.mode === "applied" ? (
        <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
          <div className="rounded-lg border border-gold/25 bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">已修复路径</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                (stats.relocatedCount ?? 0) > 0 ? "text-gold" : "text-moon",
              )}
            >
              {stats.relocatedCount ?? 0}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
          <div className="rounded-lg border border-emerald-400/25 bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">已恢复在线</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                (stats.restoredOnlineCount ?? 0) > 0 ? "text-emerald-300" : "text-moon",
              )}
            >
              {stats.restoredOnlineCount ?? 0}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">待人工确认</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                (stats.ambiguousCount ?? 0) > 0 ? "text-amber-300" : "text-moon",
              )}
            >
              {stats.ambiguousCount ?? 0}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">仍失败（已标离线）</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                (stats.failedCount ?? 0) > 0 ? "text-amber-300" : "text-emerald-300",
              )}
            >
              {stats.failedCount ?? 0}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
        </div>
      ) : stats.mode === "preview" ? (
        <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">路径失效</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                stats.invalidCount > 0 ? "text-amber-300" : "text-emerald-300",
              )}
            >
              {stats.invalidCount}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
          <div className="rounded-lg border border-gold/25 bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">可自动修复</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                (stats.fixableCount ?? 0) > 0 ? "text-gold" : "text-moon",
              )}
            >
              {stats.fixableCount ?? 0}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">待人工确认（多义）</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                (stats.ambiguousCount ?? 0) > 0 ? "text-amber-300" : "text-moon",
              )}
            >
              {stats.ambiguousCount ?? 0}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">预计仍失败（标离线）</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                (stats.unfoundCount ?? 0) > 0 ? "text-amber-300" : "text-emerald-300",
              )}
            >
              {stats.unfoundCount ?? 0}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
        </div>
      ) : (
        <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">库内在线</div>
            <div className="mt-1 font-mono text-lg font-semibold text-emerald-300">
              {stats.onlineCount}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">路径失效（离线）</div>
            <div
              className={clsx(
                "mt-1 font-mono text-lg font-semibold",
                stats.invalidCount > 0 ? "text-amber-300" : "text-emerald-300",
              )}
            >
              {stats.invalidCount}
              <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
            </div>
          </div>
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">可自动修复</div>
            <div className="mt-1.5 text-xs text-moon-muted/85">点击「预览修复」计算</div>
          </div>
          <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-2.5">
            <div className="text-[11px] text-moon-muted">待确认 / 失败明细</div>
            <div className="mt-1.5 text-xs text-moon-muted/85">点击「预览修复」查看</div>
          </div>
        </div>
      )}

      {statusMessage && (
        <div
          role={statusMessage.kind === "error" ? "alert" : "status"}
          className={clsx(
            "rounded-md border px-3 py-2 text-xs leading-relaxed",
            statusMessage.kind === "error" &&
              "border-red-400/35 bg-red-500/15 text-red-200",
            statusMessage.kind === "warn" &&
              "border-amber-400/35 bg-amber-500/10 text-amber-100",
            statusMessage.kind === "ok" &&
              "border-emerald-400/35 bg-emerald-500/10 text-emerald-200",
          )}
        >
          {statusMessage.text}
        </div>
      )}

      {/* 导出离线清单路径回显（含复制路径与打开目录） */}
      {exportResult && (
        <div className="space-y-1.5 rounded-md border border-gold/30 bg-gold/[0.06] px-3 py-2.5 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="font-medium text-gold">
              已导出离线/失败清单（共 {exportResult.count} 条，含失败原因列）
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={() => void handleCopy("export-csv-path", exportResult.path)}
                className="rounded border border-gold/40 bg-gold/10 px-2 py-0.5 text-[11px] text-gold transition-colors hover:bg-gold/20"
              >
                {copiedKey === "export-csv-path" ? "已复制 ✓" : "复制路径"}
              </button>
              <button
                type="button"
                onClick={() => void handleOpenExportFolder(exportResult.path)}
                className="rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-moon-muted transition-colors hover:border-gold/45 hover:text-moon"
              >
                打开所在目录
              </button>
            </div>
          </div>
          <p className="break-all font-mono text-[11px] text-moon/90">{exportResult.path}</p>
        </div>
      )}

      {/* 不可访问库根警告 */}
      {unreadableRoots.length > 0 && (
        <div className="rounded-md border border-amber-400/35 bg-amber-500/10 px-3 py-2 text-[11px] text-amber-200">
          <p className="font-medium">
            以下已注册库目录当前无法访问（可能移动硬盘未连接或无读取权限），已跳过扫描：
          </p>
          <p className="mt-1 break-all font-mono text-amber-100/85">
            {unreadableRoots.join(" · ")}
          </p>
        </div>
      )}

      {/* ─────────────── 修复后分区明细（已修复 / 已恢复在线 / 待人工确认 / 仍失败） ─────────────── */}
      {applyReport && appliedGroups && (
        <div className="space-y-3 border-t border-[var(--border)] pt-3.5 text-xs">
          {/* 分区 1：已修复 & 已恢复在线 */}
          {appliedGroups.hasFixed && (
            <div
              data-health-section="fixed"
              className="space-y-2.5 rounded-lg border border-emerald-400/25 bg-emerald-500/[0.04] p-3.5"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <button
                  type="button"
                  onClick={() => setShowAppliedFixed((v) => !v)}
                  className="flex flex-wrap items-center gap-2 text-left"
                >
                  <span className="font-serif text-sm text-emerald-200">
                    已修复 {appliedGroups.fixedCount} 张
                  </span>
                  {appliedGroups.hasRestoredOnline && (
                    <span className="rounded-full border border-emerald-400/40 bg-emerald-500/15 px-2 py-0.5 text-[10px] font-medium text-emerald-200">
                      已恢复在线 {appliedGroups.restoredOnlineCount} 张
                    </span>
                  )}
                </button>
                <div className="flex items-center gap-2">
                  {allAppliedFixedForDisplay.length > 0 && (
                    <button
                      type="button"
                      onClick={() =>
                        void handleCopy(
                          "copy-all-fixed",
                          formatFixedItemsForCopy(allAppliedFixedForDisplay),
                        )
                      }
                      className="rounded border border-emerald-400/35 bg-emerald-500/10 px-2 py-0.5 text-[11px] text-emerald-200 transition-colors hover:bg-emerald-500/20"
                    >
                      {copiedKey === "copy-all-fixed" ? "已复制 ✓" : "复制清单"}
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => setShowAppliedFixed((v) => !v)}
                    className="text-[11px] text-moon-muted hover:text-moon"
                  >
                    {showAppliedFixed ? "收起" : "展开"}
                  </button>
                </div>
              </div>

              {showAppliedFixed && allAppliedFixedForDisplay.length > 0 && (
                <>
                  <ul className="max-h-80 space-y-2 overflow-y-auto rounded-md border border-white/[0.06] bg-black/35 px-3 py-2.5">
                    {visibleAppliedFixed.map((item) => {
                      const oldKey = `fixed-old-${item.source}-${item.photo_id}`;
                      const newKey = `fixed-new-${item.source}-${item.photo_id}`;
                      return (
                        <li
                          key={`${item.source}-${item.photo_id}`}
                          className="space-y-1 border-b border-white/[0.05] pb-2 last:border-none last:pb-0"
                        >
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="break-all text-xs font-medium text-moon">
                              {item.file_name}
                            </span>
                            {item.was_offline && (
                              <span className="rounded-full border border-emerald-400/35 bg-emerald-500/12 px-1.5 py-0.5 text-[10px] text-emerald-200">
                                已恢复在线
                              </span>
                            )}
                            {item.source === "manual" && (
                              <span className="rounded-full border border-gold/40 bg-gold/12 px-1.5 py-0.5 text-[10px] text-gold">
                                人工确认
                              </span>
                            )}
                            {item.source === "in_place" && (
                              <span className="rounded-full border border-emerald-400/30 bg-emerald-500/10 px-1.5 py-0.5 text-[10px] text-emerald-200">
                                原路径已恢复可用
                              </span>
                            )}
                          </div>
                          {item.source === "in_place" ? (
                            <PathLine
                              prefix="路径："
                              path={item.new_path}
                              tone="success"
                              expanded={Boolean(expandedPaths[newKey])}
                              copiedKey={copiedKey}
                              copyId={newKey}
                              onToggleExpand={() => toggleExpandedPath(newKey)}
                              onCopy={(id, text) => void handleCopy(id, text)}
                            />
                          ) : (
                            <div className="space-y-0.5">
                              <PathLine
                                prefix="原："
                                path={item.old_path}
                                tone="muted"
                                strike
                                expanded={Boolean(expandedPaths[oldKey])}
                                copiedKey={copiedKey}
                                copyId={oldKey}
                                onToggleExpand={() => toggleExpandedPath(oldKey)}
                                onCopy={(id, text) => void handleCopy(id, text)}
                              />
                              <PathLine
                                prefix="新："
                                path={item.new_path}
                                tone="success"
                                expanded={Boolean(expandedPaths[newKey])}
                                copiedKey={copiedKey}
                                copyId={newKey}
                                onToggleExpand={() => toggleExpandedPath(newKey)}
                                onCopy={(id, text) => void handleCopy(id, text)}
                              />
                            </div>
                          )}
                        </li>
                      );
                    })}
                  </ul>

                  {allAppliedFixedForDisplay.length > DEFAULT_VISIBLE_ROWS && (
                    <div className="flex items-center justify-between text-[11px]">
                      <span className="text-moon-muted">
                        当前展示 {visibleAppliedFixed.length} / {allAppliedFixedForDisplay.length}{" "}
                        条
                      </span>
                      <button
                        type="button"
                        onClick={() => setShowAllAppliedFixed((v) => !v)}
                        className="font-medium text-gold transition-colors hover:text-[#e3c08e]"
                      >
                        {showAllAppliedFixed
                          ? `收起至前 ${DEFAULT_VISIBLE_ROWS} 条`
                          : `展开全部（共 ${allAppliedFixedForDisplay.length} 条）`}
                      </button>
                    </div>
                  )}
                </>
              )}
            </div>
          )}

          {/* 分区 2：待人工确认（多义候选，可直接点选确认落库） */}
          <AmbiguousResolveSection
            items={appliedGroups.ambiguousItems}
            totalCount={appliedGroups.ambiguousCount}
            resolvingKey={resolvingKey}
            itemFeedback={ambiguousFeedback}
            copiedKey={copiedKey}
            onResolve={(pid, path) => void handleResolveAmbiguous(pid, path)}
            onCopy={(id, text) => void handleCopy(id, text)}
          />

          {/* 分区 3：仍失败（按原因分类折叠/计数；无失败项时不显示） */}
          {appliedGroups.hasFailures && (
            <FailureReasonAccordion
              groups={appliedGroups.failureGroups}
              sectionTitle="仍失败明细（已标离线，原记录与缩略图均保留）"
              totalCount={appliedGroups.failedCount}
              defaultExpanded={true}
              copiedKey={copiedKey}
              onCopy={(id, text) => void handleCopy(id, text)}
              onCopyAll={() =>
                void handleCopy(
                  "copy-all-failures",
                  formatFailureItemsForCopy(appliedGroups.failureItems),
                )
              }
            />
          )}

          <p className="text-[11px] text-moon-muted/80">
            安全保障：仅依据文件内容哈希（BLAKE3）校验一致后更新路径，绝不按文件名猜测；不移动或删除任何文件，离线记录与缩略图缓存均完整保留。
          </p>
        </div>
      )}

      {/* ─────────────── Dry-run 预览明细（同样支持前 N 条 + 展开全部 + 多义直接确认） ─────────────── */}
      {preview && (preview.missing_count > 0 || previewManualFixedItems.length > 0) && (
        <div className="space-y-3 border-t border-[var(--border)] pt-3.5 text-xs">
          {/* 预览阶段中已经人工确认的多义项回显 */}
          {previewManualFixedItems.length > 0 && (
            <div className="space-y-2 rounded-lg border border-emerald-400/25 bg-emerald-500/[0.04] p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="font-serif text-sm text-emerald-200">
                  本次已人工确认修复 {previewManualFixedItems.length} 张
                </span>
                <button
                  type="button"
                  onClick={() =>
                    void handleCopy(
                      "copy-preview-manual-fixed",
                      formatFixedItemsForCopy(previewManualFixedItems),
                    )
                  }
                  className="rounded border border-emerald-400/35 bg-emerald-500/10 px-2 py-0.5 text-[11px] text-emerald-200"
                >
                  {copiedKey === "copy-preview-manual-fixed" ? "已复制 ✓" : "复制清单"}
                </button>
              </div>
              <ul className="space-y-1.5 font-mono text-[11px]">
                {previewManualFixedItems.map((item) => (
                  <li key={item.photo_id} className="break-all text-emerald-200">
                    ✓ {item.file_name} → {item.new_path}
                  </li>
                ))}
              </ul>
            </div>
          )}

          {/* 预览：可自动修复明细 */}
          {preview.fixable_samples.length > 0 && (
            <div className="space-y-2 rounded-lg border border-gold/25 bg-gold/[0.04] p-3.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <button
                  type="button"
                  onClick={() => setShowPreviewFixable((v) => !v)}
                  className="flex items-center gap-2 text-left"
                >
                  <span className="font-serif text-sm text-gold">
                    可自动修复明细（唯一 BLAKE3 匹配）
                  </span>
                  <span className="rounded-full border border-gold/35 bg-gold/10 px-2 py-0.5 font-mono text-[10px] text-gold">
                    {preview.fixable_count} 张
                  </span>
                </button>
                <button
                  type="button"
                  onClick={() => setShowPreviewFixable((v) => !v)}
                  className="text-[11px] text-moon-muted hover:text-moon"
                >
                  {showPreviewFixable ? "收起" : "展开"}
                </button>
              </div>

              {showPreviewFixable && (
                <>
                  <ul className="max-h-72 space-y-2 overflow-y-auto rounded-md border border-[var(--border)] bg-black/35 px-3 py-2.5">
                    {visiblePreviewFixable.map((item) => {
                      const oldKey = `prev-old-${item.photo_id}`;
                      const newKey = `prev-new-${item.photo_id}`;
                      return (
                        <li
                          key={item.photo_id}
                          className="space-y-1 border-b border-white/[0.05] pb-2 last:border-none last:pb-0"
                        >
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="break-all text-xs font-medium text-moon">
                              {item.new_file_name || item.old_file_name}
                            </span>
                            {item.was_offline && (
                              <span className="rounded-full border border-emerald-400/30 bg-emerald-500/10 px-1.5 py-0.5 text-[10px] text-emerald-200">
                                修复后恢复在线
                              </span>
                            )}
                          </div>
                          <PathLine
                            prefix="原："
                            path={item.old_path}
                            tone="muted"
                            strike
                            expanded={Boolean(expandedPaths[oldKey])}
                            copiedKey={copiedKey}
                            copyId={oldKey}
                            onToggleExpand={() => toggleExpandedPath(oldKey)}
                            onCopy={(id, text) => void handleCopy(id, text)}
                          />
                          <PathLine
                            prefix="新："
                            path={item.new_path}
                            tone="success"
                            expanded={Boolean(expandedPaths[newKey])}
                            copiedKey={copiedKey}
                            copyId={newKey}
                            onToggleExpand={() => toggleExpandedPath(newKey)}
                            onCopy={(id, text) => void handleCopy(id, text)}
                          />
                        </li>
                      );
                    })}
                  </ul>

                  {preview.fixable_samples.length > DEFAULT_VISIBLE_ROWS && (
                    <div className="flex items-center justify-between text-[11px]">
                      <span className="text-moon-muted">
                        当前展示 {visiblePreviewFixable.length} / {preview.fixable_samples.length} 条
                      </span>
                      <button
                        type="button"
                        onClick={() => setShowAllPreviewFixable((v) => !v)}
                        className="font-medium text-gold transition-colors hover:text-[#e3c08e]"
                      >
                        {showAllPreviewFixable
                          ? `收起至前 ${DEFAULT_VISIBLE_ROWS} 条`
                          : `展开全部（共 ${preview.fixable_samples.length} 条）`}
                      </button>
                    </div>
                  )}
                </>
              )}
            </div>
          )}

          {/* 预览：待人工确认（多义） */}
          <AmbiguousResolveSection
            items={previewRemainingAmbiguous}
            totalCount={Math.max(
              previewRemainingAmbiguous.length,
              preview.ambiguous_count - previewManualFixedItems.length,
            )}
            resolvingKey={resolvingKey}
            itemFeedback={ambiguousFeedback}
            copiedKey={copiedKey}
            onResolve={(pid, path) => void handleResolveAmbiguous(pid, path)}
            onCopy={(id, text) => void handleCopy(id, text)}
          />

          {/* 预览：预计仍失败（按原因分类） */}
          {previewFailureGroups.length > 0 && (
            <FailureReasonAccordion
              groups={previewFailureGroups}
              sectionTitle="预计仍失败明细（执行后将标为离线，绝不删除）"
              totalCount={
                preview.unfound_count +
                Math.max(
                  previewRemainingAmbiguous.length,
                  preview.ambiguous_count - previewManualFixedItems.length,
                )
              }
              defaultExpanded={preview.fixable_samples.length === 0}
              copiedKey={copiedKey}
              onCopy={(id, text) => void handleCopy(id, text)}
              onCopyAll={() =>
                void handleCopy(
                  "copy-all-failures",
                  formatFailureItemsForCopy(previewFailureGroups.flatMap((g) => g.items)),
                )
              }
            />
          )}

          <p className="text-[11px] text-moon-muted/80">
            安全保障：仅依据文件内容哈希（BLAKE3）唯一匹配时才更新路径，绝不按文件名猜测；不移动/删除任何文件，找不到的记录仅标记「离线」。
          </p>
        </div>
      )}

      <PurgeOfflineConfirmModal
        open={purgeModalOpen}
        fallbackCount={dbOfflineCount}
        preview={purgePreview}
        loadingPreview={purgePreviewLoading}
        previewError={purgePreviewError}
        acknowledged={purgeAcknowledged}
        purging={busyAction === "purge"}
        exporting={busyAction === "export"}
        onToggleAcknowledged={setPurgeAcknowledged}
        onExportManifest={() => void handleExportOfflineManifest()}
        onCancel={handleClosePurgeModal}
        onConfirm={() => void handleConfirmPurgeOffline()}
      />
    </section>
  );
}
