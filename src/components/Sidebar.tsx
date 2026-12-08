import { NavLink } from "react-router-dom";
import clsx from "clsx";
import { TagList } from "@/components/TagList";

const NAV = [
  { to: "/", label: "首页", icon: "◈", ready: true },
  { to: "/timeline", label: "时间轴", icon: "◷", ready: true },
  { to: "/places", label: "地点", icon: "◇", ready: false },
  { to: "/people", label: "人物", icon: "◌", ready: false },
  { to: "/collections", label: "智能分类", icon: "✦", ready: false },
  { to: "/favorites", label: "我的收藏", icon: "★", ready: true },
  { to: "/memories", label: "时光胶囊", icon: "❖", ready: false },
  { to: "/settings", label: "设置", icon: "⚙", ready: true },
];

export function Sidebar() {
  return (
    <aside className="flex w-60 shrink-0 flex-col border-r border-[var(--border)] bg-ink-navy/60">
      <div className="px-6 pb-5 pt-6">
        <h1 className="font-serif text-2xl tracking-wide text-moon">
          时光映卷
        </h1>
        <p className="mt-1 font-mono text-[10px] uppercase tracking-[0.3em] text-gold/70">
          Time Reel
        </p>
      </div>
      <nav className="shrink-0 space-y-0.5 px-3 pb-3">
        {NAV.map((item) =>
          item.ready ? (
            <NavLink
              key={item.to}
              to={item.to}
              end={item.to === "/"}
              className={({ isActive }) =>
                clsx(
                  "group flex items-center gap-3 rounded-md px-3 py-2 text-sm transition-colors duration-150",
                  isActive
                    ? "border-l-2 border-gold bg-white/[0.04] text-moon"
                    : "border-l-2 border-transparent text-moon-muted hover:text-moon",
                )
              }
            >
              <span className="w-4 text-center text-xs opacity-70">{item.icon}</span>
              {item.label}
            </NavLink>
          ) : (
            <div
              key={item.to}
              title="后续 Phase 提供"
              className="flex cursor-not-allowed items-center gap-3 rounded-md border-l-2 border-transparent px-3 py-2 text-sm text-moon-muted/40"
            >
              <span className="w-4 text-center text-xs opacity-50">{item.icon}</span>
              {item.label}
            </div>
          ),
        )}
      </nav>
      <TagList />
      <div className="shrink-0 border-t border-[var(--border)] px-6 py-3 text-[10px] text-moon-muted/50">
        Let Your Memories Roll.
      </div>
    </aside>
  );
}
