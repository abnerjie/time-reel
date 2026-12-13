import clsx from "clsx";
import type { ImportVisualProps } from "./types";

/** 备选：毛毛虫啃胶片 —— 分节身体蠕动 + 眨眼，身后是被"啃过"的金线和碎屑 */
export function CaterpillarProgress({ percent, className }: ImportVisualProps) {
  const known = percent !== null;
  const p = known ? Math.min(100, Math.max(0, percent)) : 0;

  return (
    <div className={clsx("ip-cat", className)}>
      <span className="ip-cat__rail" aria-hidden />
      <span className="ip-cat__crumbs" style={{ width: `${p}%` }} aria-hidden />
      <span className="ip-cat__eaten" style={{ width: `${p}%` }} aria-hidden />
      <div
        className="ip-cat__bug"
        style={known ? { left: `calc(${p}% - 14px)` } : undefined}
        aria-hidden
      >
        <span className="ip-cat__seg ip-cat__seg--1" />
        <span className="ip-cat__seg ip-cat__seg--2" />
        <span className="ip-cat__seg ip-cat__seg--3" />
        <span className="ip-cat__seg ip-cat__seg--4" />
        <span className="ip-cat__ant" />
        <span className="ip-cat__ant ip-cat__ant--2" />
        <span className="ip-cat__foot" style={{ left: 4 }} />
        <span className="ip-cat__foot" style={{ left: 16 }} />
        <span className="ip-cat__foot" style={{ left: 28 }} />
        <span className="ip-cat__head">
          <span className="ip-cat__eye ip-cat__eye--l" />
          <span className="ip-cat__eye ip-cat__eye--r" />
        </span>
      </div>
    </div>
  );
}
