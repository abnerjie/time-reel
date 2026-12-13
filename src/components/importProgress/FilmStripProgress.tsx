import clsx from "clsx";
import type { ImportVisualProps } from "./types";

/** 方案 A：胶片跑带 —— 金色"显影"长度 = 真实百分比，齿孔常跑表示还在动 */
export function FilmStripProgress({ percent, className }: ImportVisualProps) {
  const known = percent !== null;
  const p = known ? Math.min(100, Math.max(0, percent)) : 0;

  return (
    <div className={clsx("ip-film", !known && "ip-film--unknown", className)}>
      <span className="ip-film__holes ip-film__holes--top" aria-hidden />
      <span className="ip-film__frames" aria-hidden />
      <span className="ip-film__developed" style={{ width: `${p}%` }} aria-hidden />
      <span
        className="ip-film__gate"
        style={known ? { left: `${p}%` } : undefined}
        aria-hidden
      />
      <span className="ip-film__holes ip-film__holes--bottom" aria-hidden />
      <span className="ip-film__mark font-mono" aria-hidden>
        LET YOUR MEMORIES ROLL
      </span>
    </div>
  );
}
