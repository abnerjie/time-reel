import { useState } from "react";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import * as api from "@/services/api";
import { formatProgressPercent, formatScanFeedback } from "@/utils/importFeedback";
import { formatStorageFallbackNotice } from "@/utils/storageMode";

/** 首次启动引导：选择照片目录（引用模式，原文件不动） */
export function Onboarding() {
  const importFolder = useLibrary((s) => s.importFolder);
  const scanning = useLibrary((s) => s.scanning);
  const progress = useLibrary((s) => s.progress);
  const lastScan = useLibrary((s) => s.lastScan);
  const scanError = useLibrary((s) => s.scanError);
  const clearFeedback = useLibrary((s) => s.clearFeedback);
  const storageInfo = useLibrary((s) => s.storageInfo);
  const fallbackNotice = formatStorageFallbackNotice(storageInfo);

  const [path, setPath] = useState("D:\\照片");
  const [browseError, setBrowseError] = useState<string | null>(null);
  const [mode] = useState<"reference">("reference");

  const percent = formatProgressPercent(progress);
  const feedback = scanning ? null : formatScanFeedback(lastScan, browseError ?? scanError);

  const handleBrowse = async () => {
    setBrowseError(null);
    clearFeedback();
    try {
      const selected = await api.pickFolder("选择照片目录");
      if (selected) {
        setPath(selected);
      }
    } catch {
      setBrowseError("当前环境无法打开系统文件夹选择框，请直接输入目录路径");
    }
  };

  return (
    <div className="relative flex h-full items-center justify-center px-4">
      <div className="w-full max-w-md rounded-xl border border-[var(--border)] bg-ink-navy/70 p-8 shadow-[0_30px_120px_rgba(0,0,0,0.6)] backdrop-blur">
        <h1 className="font-serif text-3xl text-moon">时光映卷</h1>
        <p className="mt-1 font-mono text-[10px] uppercase tracking-[0.3em] text-gold/70">
          Time Reel — Let Your Memories Roll
        </p>
        <p className="mt-6 text-sm leading-relaxed text-moon-muted">
          选择你的照片目录。映卷以
          <span className="text-gold">「引用模式」</span>
          工作：只读取并建立索引，绝不移动、修改或删除你的原始照片；之后可随时继续追加导入更多文件夹，照片会自动按拍摄时间归入时间轴。
        </p>

        {fallbackNotice && (
          <div
            role="alert"
            className="mt-4 rounded-md border border-amber-400/40 bg-amber-500/15 px-3 py-2 text-xs leading-relaxed text-amber-100"
          >
            <p className="font-medium text-amber-200">{fallbackNotice.title}</p>
            <p className="mt-1 text-amber-100/90">{fallbackNotice.detail}</p>
          </div>
        )}

        <label className="mt-6 block text-xs text-moon-muted" htmlFor="onboarding-path">
          照片目录
        </label>
        <div className="mt-1 flex gap-2">
          <input
            id="onboarding-path"
            value={path}
            onChange={(e) => {
              setPath(e.target.value);
              if (browseError) setBrowseError(null);
            }}
            className="min-w-0 flex-1 rounded-md border border-[var(--border)] bg-black/40 px-3 py-2 font-mono text-sm text-moon outline-none focus:border-gold/50"
            placeholder="D:\照片"
          />
          <button
            type="button"
            disabled={scanning}
            onClick={() => void handleBrowse()}
            className="shrink-0 rounded-md border border-[var(--border)] bg-white/[0.04] px-3 py-2 text-xs text-moon transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
          >
            选择文件夹…
          </button>
        </div>

        <input type="hidden" value={mode} />
        <button
          type="button"
          disabled={scanning || !path.trim()}
          onClick={() => {
            setBrowseError(null);
            void importFolder(path.trim());
          }}
          className="mt-6 w-full rounded-md bg-gold py-2.5 text-sm font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
        >
          {scanning ? "正在导入…" : "开始导入"}
        </button>

        {scanning && (
          <div className="mt-4" aria-live="polite">
            <div className="h-1 w-full overflow-hidden rounded-full bg-white/10">
              {percent !== null ? (
                <div
                  className="h-full rounded-full bg-gold transition-[width] duration-200"
                  style={{ width: `${percent}%` }}
                />
              ) : (
                <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
              )}
            </div>
            <p className="mt-2 truncate font-mono text-[10px] text-moon-muted">
              {progress && progress.total > 0
                ? `${progress.done}/${progress.total} · ${progress.current}`
                : progress?.current || "正在扫描目录…"}
            </p>
          </div>
        )}

        {feedback && (
          <div
            role={feedback.kind === "error" ? "alert" : "status"}
            className={clsx(
              "mt-4 rounded-md border px-3 py-2 text-xs leading-relaxed",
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
      </div>
    </div>
  );
}
