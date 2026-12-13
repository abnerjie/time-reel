import type { ImportVisualProps } from "./types";

/** 备选：极简细条 —— 改造前的老样式，保留它作为最保守的兜底 */
export function PlainBarProgress({ percent, className }: ImportVisualProps) {
  const p = percent !== null ? Math.min(100, Math.max(0, percent)) : null;

  return (
    <div className={className}>
      <div className="h-1 w-full overflow-hidden rounded-full bg-white/10">
        {p !== null ? (
          <div
            className="h-full rounded-full bg-gold transition-[width] duration-200"
            style={{ width: `${p}%` }}
          />
        ) : (
          <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
        )}
      </div>
    </div>
  );
}
