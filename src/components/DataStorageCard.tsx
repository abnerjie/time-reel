import { useEffect, useState } from "react";
import clsx from "clsx";
import * as api from "@/services/api";
import { useLibrary } from "@/stores/library";
import type { ConvertToPortableReport } from "@/types";
import { extractErrorMessage } from "@/utils/importFeedback";
import {
  buildConvertToPortableGuard,
  formatConvertToPortableFeedback,
  formatStorageFallbackNotice,
  formatStorageModeLabel,
  getPortableModeHint,
} from "@/utils/storageMode";

/** 设置页「数据与存储」卡片：展示当前数据目录、模式（便携 / 用户配置）、打开目录与一键转为便携模式 */
export function DataStorageCard() {
  const storageInfo = useLibrary((s) => s.storageInfo);
  const refreshStorageInfo = useLibrary((s) => s.refreshStorageInfo);
  const scanning = useLibrary((s) => s.scanning);

  const [loading, setLoading] = useState(!storageInfo);
  const [openingDir, setOpeningDir] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [converting, setConverting] = useState(false);
  const [convertReport, setConvertReport] = useState<ConvertToPortableReport | null>(null);
  const [localFeedback, setLocalFeedback] = useState<{
    kind: "success" | "error";
    text: string;
  } | null>(null);

  useEffect(() => {
    let active = true;
    setLoading(!storageInfo);
    refreshStorageInfo()
      .catch(() => {
        // 加载失败时展示轻量占位，不阻断设置页其余操作
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [refreshStorageInfo]);

  const modeInfo = storageInfo
    ? formatStorageModeLabel(
        storageInfo.mode,
        storageInfo.source,
        storageInfo.fallback_occurred,
      )
    : null;
  const portableHint = getPortableModeHint(storageInfo);
  const fallbackNotice = formatStorageFallbackNotice(storageInfo);
  const convertGuard = buildConvertToPortableGuard(storageInfo);

  const handleOpenDataDir = async () => {
    if (!storageInfo || openingDir) return;
    setOpeningDir(true);
    setLocalFeedback(null);
    try {
      await api.openDirectoryInExplorer(storageInfo.data_root);
    } catch (err) {
      setLocalFeedback({
        kind: "error",
        text: `打开数据目录失败：${extractErrorMessage(err)}`,
      });
    } finally {
      setOpeningDir(false);
    }
  };

  const handleConfirmConvert = async () => {
    if (converting || !convertGuard.allowed) return;
    setConverting(true);
    setLocalFeedback(null);
    try {
      const report = await api.convertToPortableMode();
      setConvertReport(report);
      setConfirmOpen(false);
      setLocalFeedback(formatConvertToPortableFeedback(report));
      await refreshStorageInfo();
    } catch (err) {
      setLocalFeedback({
        kind: "error",
        text: extractErrorMessage(err),
      });
    } finally {
      setConverting(false);
    }
  };

  return (
    <section
      aria-label="数据与存储"
      className="space-y-3 rounded-lg border border-[var(--border)] bg-ink-navy/45 p-4"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="font-serif text-lg text-moon">数据与存储</h3>
            {modeInfo && (
              <span
                className={clsx(
                  "rounded-full border px-2.5 py-0.5 text-[11px] font-medium",
                  modeInfo.tone === "portable" &&
                    "border-gold/45 bg-gold/15 text-gold",
                  modeInfo.tone === "profile" &&
                    "border-[var(--border)] bg-white/[0.05] text-moon-muted",
                  modeInfo.tone === "fallback" &&
                    "border-amber-400/45 bg-amber-500/15 text-amber-200",
                )}
              >
                模式：{modeInfo.shortLabel}
              </span>
            )}
          </div>
          {modeInfo && (
            <p className="mt-1 text-xs text-moon-muted">{modeInfo.sourceDescription}</p>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={!storageInfo || openingDir}
            onClick={() => void handleOpenDataDir()}
            className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
          >
            {openingDir ? "打开中…" : "打开所在文件夹"}
          </button>

          {storageInfo && storageInfo.mode === "profile" && (
            <button
              type="button"
              disabled={!convertGuard.allowed || converting || scanning}
              onClick={() => {
                setLocalFeedback(null);
                setConfirmOpen((v) => !v);
              }}
              title={convertGuard.blockedReason ?? convertGuard.confirmTitle}
              className="rounded-md border border-gold/40 bg-gold/10 px-3 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20 disabled:cursor-not-allowed disabled:opacity-40"
            >
              {converting ? "正在复制…" : convertGuard.actionLabel}
            </button>
          )}
        </div>
      </div>

      {loading && !storageInfo ? (
        <p className="text-xs text-moon-muted">正在读取数据目录信息…</p>
      ) : storageInfo ? (
        <div className="space-y-2.5">
          <div className="rounded-md border border-[var(--border)] bg-black/25 px-3 py-2">
            <p className="text-[11px] text-moon-muted">当前数据目录</p>
            <p
              className="mt-0.5 break-all font-mono text-xs text-moon select-all"
              title={storageInfo.data_root}
            >
              {storageInfo.data_root}
            </p>
          </div>

          {portableHint && (
            <p className="rounded-md border border-gold/25 bg-gold/[0.07] px-3 py-2 text-xs text-moon">
              {portableHint}
            </p>
          )}

          {fallbackNotice && (
            <div
              role="alert"
              className="rounded-md border border-amber-400/40 bg-amber-500/15 px-3 py-2.5 text-xs text-amber-100"
            >
              <p className="font-medium text-amber-200">{fallbackNotice.title}</p>
              <p className="mt-1 leading-relaxed text-amber-100/90">{fallbackNotice.detail}</p>
            </div>
          )}

          {storageInfo.mode === "profile" &&
            storageInfo.portable_already_prepared &&
            !convertReport && (
              <p className="rounded-md border border-gold/30 bg-gold/10 px-3 py-2 text-xs text-gold">
                检测到程序旁已准备好便携数据（data\ 与 portable.flag），重启软件后将自动切换为便携模式；当前原库文件完好保留。
              </p>
            )}

          {confirmOpen && convertGuard.allowed && (
            <div className="space-y-3 rounded-md border border-gold/35 bg-black/35 p-3 text-xs">
              <div>
                <p className="font-medium text-gold">{convertGuard.confirmTitle}</p>
                <p className="mt-1 leading-relaxed text-moon-muted">
                  {convertGuard.confirmDescription}
                </p>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  disabled={converting || scanning}
                  onClick={() => void handleConfirmConvert()}
                  className="rounded-md bg-gold px-3.5 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:opacity-45"
                >
                  {converting ? "正在复制到 data\\…" : "确认复制到 data\\（保留原库）"}
                </button>
                <button
                  type="button"
                  disabled={converting}
                  onClick={() => setConfirmOpen(false)}
                  className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:text-moon disabled:opacity-45"
                >
                  取消
                </button>
              </div>
            </div>
          )}

          {localFeedback && (
            <div
              role={localFeedback.kind === "error" ? "alert" : "status"}
              className={clsx(
                "rounded-md border px-3 py-2 text-xs leading-relaxed",
                localFeedback.kind === "error"
                  ? "border-red-400/35 bg-red-500/15 text-red-200"
                  : "border-gold/35 bg-gold/15 text-gold",
              )}
            >
              {localFeedback.text}
            </div>
          )}
        </div>
      ) : (
        <p className="text-xs text-moon-muted">
          暂未能读取数据目录信息（非桌面运行环境或后端未就绪）。
        </p>
      )}
    </section>
  );
}
