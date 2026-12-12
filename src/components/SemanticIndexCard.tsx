import { useCallback, useEffect, useState } from "react";
import clsx from "clsx";
import * as api from "@/services/api";
import { extractErrorMessage } from "@/utils/importFeedback";
import { deriveSemanticCardViewModel } from "@/utils/semanticIndex";
import type { SemanticIndexStatus } from "@/types";

interface Props {
  variant?: "full" | "compact";
  /** 索引或下载完成后触发（例如搜索页自动刷新结果） */
  onIndexComplete?: () => void;
}

const TONE_BADGE: Record<string, string> = {
  muted: "border-white/15 bg-white/[0.06] text-moon-muted",
  gold: "border-gold/45 bg-gold/15 text-gold",
  sky: "border-sky-400/40 bg-sky-500/15 text-sky-200",
  emerald: "border-emerald-400/40 bg-emerald-500/15 text-emerald-200",
  amber: "border-amber-400/45 bg-amber-500/15 text-amber-200",
  red: "border-red-400/45 bg-red-500/15 text-red-200",
};

export function SemanticIndexCard({ variant = "full", onIndexComplete }: Props) {
  const [status, setStatus] = useState<SemanticIndexStatus | null>(null);
  const [offlineFallback, setOfflineFallback] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [actionMsg, setActionMsg] = useState<{ kind: "error" | "notice"; text: string } | null>(
    null,
  );
  const [showHelp, setShowHelp] = useState(false);
  const [showDownloadUrlInput, setShowDownloadUrlInput] = useState(false);
  const [downloadUrlDraft, setDownloadUrlDraft] = useState("");
  const [confirmRebuild, setConfirmRebuild] = useState(false);
  const [thresholdDraft, setThresholdDraft] = useState<string>("0.25");
  const [marginDraft, setMarginDraft] = useState<string>("0.035");

  const refreshStatus = useCallback(async (reverify = false) => {
    try {
      const next = await api.getSearchIndexStatus(reverify);
      setStatus(next);
      setOfflineFallback(false);
      setThresholdDraft(next.min_similarity.toFixed(2));
      if (typeof next.relative_margin === "number" && Number.isFinite(next.relative_margin)) {
        setMarginDraft(next.relative_margin.toFixed(3));
      }
      if (next.download_base_url) {
        setDownloadUrlDraft(next.download_base_url);
      }
    } catch {
      // 离线/非 Tauri 环境或后端不可达时温和展示「模型未就绪」而非抛错
      setOfflineFallback(true);
    }
  }, []);

  useEffect(() => {
    void refreshStatus(false);

    let alive = true;
    const unlisteners: Array<() => void> = [];

    void api
      .onSearchIndexProgress((prog) => {
        if (!alive) return;
        setStatus((prev) => {
          if (!prev) return prev;
          const isRunning =
            prog.phase === "downloading" ||
            prog.phase === "loading" ||
            prog.phase === "indexing";
          return {
            ...prev,
            running: isRunning,
            paused: prog.phase === "paused",
            progress: prog,
          };
        });
      })
      .then((un) => {
        if (alive) unlisteners.push(un);
        else un();
      })
      .catch(() => {});

    void api
      .onSearchIndexComplete(() => {
        if (!alive) return;
        void refreshStatus(false);
        onIndexComplete?.();
      })
      .then((un) => {
        if (alive) unlisteners.push(un);
        else un();
      })
      .catch(() => {});

    return () => {
      alive = false;
      for (const un of unlisteners) un();
    };
  }, [onIndexComplete, refreshStatus]);

  // 任务运行期间定期同步 DB 统计，确保 done/total 与已落库数一致
  useEffect(() => {
    if (!status?.running) return;
    const timer = window.setInterval(() => {
      void refreshStatus(false);
    }, 2000);
    return () => window.clearInterval(timer);
  }, [refreshStatus, status?.running]);

  const vm = deriveSemanticCardViewModel(status, offlineFallback);

  const handleStart = async (rebuild = false) => {
    setActionMsg(null);
    setConfirmRebuild(false);
    setBusyAction(rebuild ? "rebuild" : "start");
    try {
      const next = await api.startSearchIndex(rebuild);
      setStatus(next);
    } catch (err) {
      setActionMsg({ kind: "error", text: extractErrorMessage(err) });
      void refreshStatus(false);
    } finally {
      setBusyAction(null);
    }
  };

  const handlePause = async () => {
    setActionMsg(null);
    setBusyAction("pause");
    try {
      await api.pauseSearchIndex();
      setActionMsg({ kind: "notice", text: "已请求暂停，当前在途照片完成后将安全保存进度…" });
    } catch (err) {
      setActionMsg({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleCancel = async () => {
    setActionMsg(null);
    setBusyAction("cancel");
    try {
      await api.cancelSearchIndex();
      setActionMsg({ kind: "notice", text: "已请求取消，已完成的索引结果会保留。" });
    } catch (err) {
      setActionMsg({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleDownload = async () => {
    setActionMsg(null);
    const url = downloadUrlDraft.trim();
    if (!url && !status?.download_url_configured) {
      setShowDownloadUrlInput(true);
      setShowHelp(true);
      setActionMsg({
        kind: "notice",
        text: "模型默认随安装包离线分发；如需联网下载，请先填写镜像基础 URL 后再次点击「下载模型」。",
      });
      return;
    }
    setBusyAction("download");
    try {
      const next = await api.downloadSearchModels(url || null);
      setStatus(next);
    } catch (err) {
      setActionMsg({ kind: "error", text: extractErrorMessage(err) });
      void refreshStatus(false);
    } finally {
      setBusyAction(null);
    }
  };

  const handleReverify = async () => {
    setActionMsg(null);
    setBusyAction("reverify");
    try {
      await refreshStatus(true);
    } finally {
      setBusyAction(null);
    }
  };

  const handleToggleEnabled = async (nextEnabled: boolean) => {
    setActionMsg(null);
    setBusyAction("settings");
    try {
      const next = await api.updateSearchSettings({ enabled: nextEnabled });
      setStatus(next);
    } catch (err) {
      setActionMsg({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleToggleAutoIndex = async (nextAuto: boolean) => {
    setActionMsg(null);
    setBusyAction("settings");
    try {
      const next = await api.updateSearchSettings({ auto_index_on_import: nextAuto });
      setStatus(next);
    } catch (err) {
      setActionMsg({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleCommitThreshold = async () => {
    const val = Number(thresholdDraft);
    const margin = Number(marginDraft);
    if (!Number.isFinite(val) || val < 0 || val > 0.99) {
      setActionMsg({ kind: "error", text: "最低相似度底线需在 0.00 ~ 0.99 之间（默认 0.25）" });
      return;
    }
    if (!Number.isFinite(margin) || margin < 0.005 || margin > 0.5) {
      setActionMsg({ kind: "error", text: "相对容差窗口需在 0.005 ~ 0.500 之间（默认 0.035）" });
      return;
    }
    setActionMsg(null);
    setBusyAction("settings");
    try {
      const next = await api.updateSearchSettings({
        min_similarity: val,
        relative_margin: margin,
      });
      setStatus(next);
      setActionMsg({
        kind: "notice",
        text: `已更新语义检索参数：底线 ${val.toFixed(2)} · 相对窗口 Δ=${margin.toFixed(3)}`,
      });
    } catch (err) {
      setActionMsg({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setBusyAction(null);
    }
  };

  const isCompact = variant === "compact";

  return (
    <section
      aria-label="画面语义索引状态"
      data-semantic-card={vm.kind}
      className={clsx(
        "rounded-lg border border-[var(--border)] bg-ink-navy/45",
        isCompact ? "px-3.5 py-2.5" : "space-y-3.5 p-4",
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className={clsx("font-serif text-moon", isCompact ? "text-sm" : "text-lg")}>
              画面语义索引
            </h3>
            <span
              className={clsx(
                "inline-flex items-center rounded-full border px-2 py-0.5 font-mono text-[11px]",
                TONE_BADGE[vm.tone] ?? TONE_BADGE.muted,
              )}
            >
              {vm.badgeText}
            </span>
            {status && (
              <span className="font-mono text-[10px] text-moon-muted/70">
                {status.model_id} v{status.model_version}
              </span>
            )}
          </div>
          <p className="mt-1 text-xs text-moon-muted">{vm.summary}</p>
          {vm.detail && (
            <p className="mt-0.5 break-all text-[11px] text-moon-muted/80">{vm.detail}</p>
          )}
        </div>

        {/* 操作按钮区：下载模型 / 开始索引 / 暂停 / 取消 / 重建 */}
        <div className="flex shrink-0 flex-wrap items-center gap-1.5">
          {vm.canDownload && (
            <button
              type="button"
              disabled={busyAction !== null}
              onClick={() => void handleDownload()}
              className="rounded-md border border-sky-400/45 bg-sky-500/15 px-3 py-1.5 text-xs text-sky-200 transition-colors hover:bg-sky-500/25 disabled:opacity-45"
            >
              {busyAction === "download" ? "启动下载…" : "下载模型"}
            </button>
          )}

          {!status?.models_ready && !offlineFallback && (
            <button
              type="button"
              disabled={busyAction !== null}
              onClick={() => void handleReverify()}
              className="rounded-md border border-[var(--border)] px-2.5 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-45"
            >
              {busyAction === "reverify" ? "校验中…" : "重新校验"}
            </button>
          )}

          {vm.canStart && (
            <button
              type="button"
              disabled={busyAction !== null}
              onClick={() => void handleStart(false)}
              className="rounded-md bg-gold px-3 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:opacity-45"
            >
              {busyAction === "start" ? "启动中…" : vm.startLabel}
            </button>
          )}

          {vm.canPause && (
            <button
              type="button"
              disabled={busyAction !== null}
              onClick={() => void handlePause()}
              className="rounded-md border border-amber-400/45 bg-amber-500/15 px-3 py-1.5 text-xs text-amber-200 transition-colors hover:bg-amber-500/25 disabled:opacity-45"
            >
              暂停
            </button>
          )}

          {vm.canCancel && (
            <button
              type="button"
              disabled={busyAction !== null}
              onClick={() => void handleCancel()}
              className="rounded-md border border-red-400/40 bg-red-500/15 px-3 py-1.5 text-xs text-red-200 transition-colors hover:bg-red-500/25 disabled:opacity-45"
            >
              取消
            </button>
          )}

          {vm.canRebuild && !confirmRebuild && (
            <button
              type="button"
              disabled={busyAction !== null}
              onClick={() => setConfirmRebuild(true)}
              className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-45"
            >
              重建
            </button>
          )}

          {confirmRebuild && (
            <div className="flex items-center gap-1.5 rounded-md border border-amber-400/40 bg-amber-500/10 px-2 py-1 text-[11px]">
              <span className="text-amber-200">清空并重算全部向量？</span>
              <button
                type="button"
                disabled={busyAction !== null}
                onClick={() => void handleStart(true)}
                className="rounded bg-amber-400 px-2 py-0.5 font-medium text-ink hover:bg-amber-300"
              >
                确认重建
              </button>
              <button
                type="button"
                onClick={() => setConfirmRebuild(false)}
                className="text-moon-muted hover:text-moon"
              >
                取消
              </button>
            </div>
          )}

          {status && !status.models_ready && (
            <button
              type="button"
              onClick={() => setShowHelp((v) => !v)}
              className="rounded-md border border-[var(--border)] px-2.5 py-1.5 text-[11px] text-moon-muted hover:border-gold/40 hover:text-moon"
            >
              {showHelp ? "收起放置说明" : "模型放置说明"}
            </button>
          )}
        </div>
      </div>

      {/* 进度条（下载中或索引中） */}
      {(vm.kind === "downloading" || vm.kind === "loading_model" || vm.kind === "indexing") && (
        <div className="mt-2.5">
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/10">
            {vm.progressPercent !== null ? (
              <div
                className={clsx(
                  "h-full rounded-full transition-[width] duration-200",
                  vm.kind === "downloading" ? "bg-sky-400" : "bg-gold",
                )}
                style={{ width: `${vm.progressPercent}%` }}
              />
            ) : (
              <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
            )}
          </div>
        </div>
      )}

      {/* 操作反馈消息 */}
      {actionMsg && (
        <div
          role={actionMsg.kind === "error" ? "alert" : "status"}
          className={clsx(
            "mt-2.5 rounded-md border px-3 py-2 text-xs",
            actionMsg.kind === "error"
              ? "border-red-400/35 bg-red-500/15 text-red-200"
              : "border-gold/30 bg-gold/10 text-moon",
          )}
        >
          {actionMsg.text}
        </div>
      )}

      {/* 可选下载 URL 输入栏（默认关闭，仅在模型缺失且用户点下载模型时展开） */}
      {showDownloadUrlInput && !status?.models_ready && (
        <div className="mt-2.5 flex flex-wrap items-center gap-2 rounded-md border border-sky-400/25 bg-sky-500/[0.06] p-2.5 text-xs">
          <input
            type="url"
            value={downloadUrlDraft}
            onChange={(e) => setDownloadUrlDraft(e.target.value)}
            placeholder="可选镜像基础 URL（如 https://mirror.example.com/cn-clip-rn50）"
            aria-label="模型下载基础 URL"
            className="min-w-[240px] flex-1 rounded border border-[var(--border)] bg-ink px-2.5 py-1 text-xs text-moon placeholder:text-moon-muted/50 focus:border-sky-400 focus:outline-none"
          />
          <button
            type="button"
            disabled={busyAction !== null || !downloadUrlDraft.trim()}
            onClick={() => void handleDownload()}
            className="rounded-md bg-sky-400 px-3 py-1 text-xs font-medium text-ink hover:bg-sky-300 disabled:opacity-40"
          >
            开始下载
          </button>
          <button
            type="button"
            onClick={() => setShowDownloadUrlInput(false)}
            className="text-moon-muted hover:text-moon"
          >
            关闭
          </button>
        </div>
      )}

      {/* 离线模型目录说明 */}
      {showHelp && status && (
        <pre className="mt-2.5 whitespace-pre-wrap rounded-md border border-[var(--border)] bg-ink/70 p-3 font-mono text-[11px] leading-relaxed text-moon-muted">
          {status.model_help}
        </pre>
      )}

      {/* 完整设置页扩展区：统计摘要、开关与相似度阈值覆盖 */}
      {!isCompact && status && (
        <div className="space-y-3 border-t border-[var(--border)] pt-3 text-xs">
          <div className="flex flex-wrap items-center gap-x-5 gap-y-1 text-moon-muted">
            <span>
              已索引{" "}
              <span className="font-mono text-gold">
                {status.stats.photo_indexed}/{status.stats.photo_total}
              </span>
            </span>
            <span>
              待索引 <span className="font-mono text-moon">{status.stats.photo_pending}</span>
            </span>
            {status.stats.photo_skipped > 0 && (
              <span>
                已跳过 <span className="font-mono text-moon">{status.stats.photo_skipped}</span>
              </span>
            )}
            {status.stats.photo_failed > 0 && (
              <span>
                失败 <span className="font-mono text-red-200">{status.stats.photo_failed}</span>
              </span>
            )}
            <span className="truncate font-mono text-[11px] text-moon-muted/75" title={status.model_dir}>
              模型目录：{status.model_dir}
              {status.model_source ? `（${status.model_source}）` : ""}
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-5">
            <label className="inline-flex cursor-pointer items-center gap-2 text-moon">
              <input
                type="checkbox"
                checked={status.enabled}
                disabled={busyAction !== null}
                onChange={(e) => void handleToggleEnabled(e.target.checked)}
                className="accent-gold"
              />
              <span>启用画面语义搜索</span>
            </label>

            <label className="inline-flex cursor-pointer items-center gap-2 text-moon">
              <input
                type="checkbox"
                checked={status.auto_index_on_import}
                disabled={busyAction !== null}
                onChange={(e) => void handleToggleAutoIndex(e.target.checked)}
                className="accent-gold"
              />
              <span>新照片导入后自动增量索引</span>
            </label>

            <div className="flex flex-wrap items-center gap-2 text-moon-muted">
              <label
                htmlFor="semantic-threshold-input"
                title="仅用于过滤明显无关向量；若全部候选均低于此值，自动降级展示最接近候选（默认 0.25）"
              >
                最低底线
              </label>
              <input
                id="semantic-threshold-input"
                type="number"
                min={0}
                max={0.99}
                step={0.01}
                value={thresholdDraft}
                onChange={(e) => setThresholdDraft(e.target.value)}
                className="w-16 rounded border border-[var(--border)] bg-ink px-1.5 py-0.5 font-mono text-xs text-moon focus:border-gold focus:outline-none"
              />
              <label
                htmlFor="semantic-margin-input"
                title="相对最优分容差 Δ：保留与最高分差距在 Δ 内的核心候选（默认 0.035）"
              >
                相对窗口 Δ
              </label>
              <input
                id="semantic-margin-input"
                type="number"
                min={0.005}
                max={0.5}
                step={0.005}
                value={marginDraft}
                onChange={(e) => setMarginDraft(e.target.value)}
                className="w-18 rounded border border-[var(--border)] bg-ink px-1.5 py-0.5 font-mono text-xs text-moon focus:border-gold focus:outline-none"
              />
              <button
                type="button"
                disabled={busyAction !== null}
                onClick={() => void handleCommitThreshold()}
                className="rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-moon-muted hover:border-gold/50 hover:text-gold disabled:opacity-45"
              >
                应用
              </button>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
