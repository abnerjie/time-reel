import { useLibrary } from "@/stores/library";

export function TopBar({ onRescan }: { onRescan: () => void }) {
  const { stats, scanning, progress, libraryPath, lastScan } = useLibrary();

  return (
    <header className="flex h-14 shrink-0 items-center gap-4 border-b border-[var(--border)] px-6">
      <div className="relative flex-1 max-w-xl">
        <input
          disabled
          placeholder="搜索记忆…（Phase 3 开放）"
          className="w-full cursor-not-allowed rounded-full border border-[var(--border)] bg-white/[0.03] px-4 py-1.5 text-sm text-moon placeholder:text-moon-muted/50"
        />
      </div>
      <div className="flex-1" />
      {scanning && progress ? (
        <div className="flex items-center gap-3 text-xs text-moon-muted">
          <div className="h-1 w-40 overflow-hidden rounded-full bg-white/10">
            <div
              className="h-full rounded-full bg-gold transition-[width] duration-200"
              style={{
                width: `${progress.total > 0 ? (progress.done / progress.total) * 100 : 0}%`,
              }}
            />
          </div>
          <span className="font-mono">
            {progress.done}/{progress.total}
          </span>
        </div>
      ) : lastScan ? (
        <span className="text-xs text-moon-muted">
          导入 {lastScan.imported}
          {lastScan.unsupported > 0 && ` · ${lastScan.unsupported} 个暂不支持`}
          {lastScan.failed > 0 && ` · ${lastScan.failed} 个失败`}
        </span>
      ) : null}
      {stats && (
        <span className="text-xs text-moon-muted">
          共 <span className="text-gold">{stats.photo_count}</span> 张照片
        </span>
      )}
      {libraryPath && (
        <button
          onClick={onRescan}
          disabled={scanning}
          className="rounded-full border border-[var(--border)] px-3 py-1 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
        >
          {scanning ? "扫描中…" : "重新扫描"}
        </button>
      )}
    </header>
  );
}
