import { useState } from "react";
import { useLibrary } from "@/stores/library";

/** 首次启动引导：选择照片目录（引用模式，原文件不动） */
export function Onboarding() {
  const startScan = useLibrary((s) => s.startScan);
  const scanning = useLibrary((s) => s.scanning);
  const progress = useLibrary((s) => s.progress);
  const [path, setPath] = useState("D:\\照片");
  const [mode] = useState<"reference">("reference");

  return (
    <div className="relative flex h-full items-center justify-center">
      <div className="w-full max-w-md rounded-xl border border-[var(--border)] bg-ink-navy/70 p-8 shadow-[0_30px_120px_rgba(0,0,0,0.6)] backdrop-blur">
        <h1 className="font-serif text-3xl text-moon">时光映卷</h1>
        <p className="mt-1 font-mono text-[10px] uppercase tracking-[0.3em] text-gold/70">
          Time Reel — Let Your Memories Roll
        </p>
        <p className="mt-6 text-sm leading-relaxed text-moon-muted">
          选择你的照片目录。映卷以
          <span className="text-gold">「引用模式」</span>
          工作：只读取并建立索引，绝不移动、修改或删除你的原始照片。
        </p>
        <label className="mt-6 block text-xs text-moon-muted">照片目录</label>
        <input
          value={path}
          onChange={(e) => setPath(e.target.value)}
          className="mt-1 w-full rounded-md border border-[var(--border)] bg-black/40 px-3 py-2 font-mono text-sm text-moon outline-none focus:border-gold/50"
          placeholder="D:\照片"
        />
        <input type="hidden" value={mode} />
        <button
          disabled={scanning || !path.trim()}
          onClick={() => void startScan(path.trim())}
          className="mt-6 w-full rounded-md bg-gold py-2.5 text-sm font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
        >
          {scanning ? "正在导入…" : "开始扫描"}
        </button>
        {scanning && progress && (
          <div className="mt-4">
            <div className="h-1 w-full overflow-hidden rounded-full bg-white/10">
              <div
                className="h-full rounded-full bg-gold transition-[width] duration-200"
                style={{
                  width: `${progress.total > 0 ? (progress.done / progress.total) * 100 : 0}%`,
                }}
              />
            </div>
            <p className="mt-2 truncate font-mono text-[10px] text-moon-muted">
              {progress.done}/{progress.total} · {progress.current}
            </p>
          </div>
        )}
      </div>
    </div>
  );
}
