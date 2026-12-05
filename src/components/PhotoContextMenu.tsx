import { useEffect, useLayoutEffect, useRef, useState } from "react";
import clsx from "clsx";

export interface ContextMenuItem {
  id: string;
  label: string;
  shortcut?: string;
  danger?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}

export interface ContextMenuSection {
  id: string;
  items: ContextMenuItem[];
}

interface PhotoContextMenuProps {
  x: number;
  y: number;
  headerText?: string;
  sections: ContextMenuSection[];
  onClose: () => void;
}

/**
 * 照片右键上下文菜单（参照 digiKam ItemIconView 分组结构）：
 * 查看/打开 -> 文件剪贴板与转移 -> 收藏 -> 选择辅助 -> 移到回收站（置底危险区）
 */
export function PhotoContextMenu({
  x,
  y,
  headerText,
  sections,
  onClose,
}: PhotoContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: x, top: y });

  // 测量菜单尺寸，防止在屏幕右侧/底部溢出视口
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const maxLeft = Math.max(pad, window.innerWidth - rect.width - pad);
    const maxTop = Math.max(pad, window.innerHeight - rect.height - pad);
    setPos({
      left: Math.min(x, maxLeft),
      top: Math.min(y, maxTop),
    });
  }, [x, y, sections]);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    const onBlurOrScroll = () => onClose();

    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("blur", onBlurOrScroll);
    window.addEventListener("scroll", onBlurOrScroll, true);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("blur", onBlurOrScroll);
      window.removeEventListener("scroll", onBlurOrScroll, true);
    };
  }, [onClose]);

  const nonEmptySections = sections.filter((s) => s.items.length > 0);

  return (
    <div
      ref={menuRef}
      role="menu"
      aria-label="照片操作菜单"
      style={{ left: pos.left, top: pos.top }}
      className="fixed z-50 min-w-[232px] max-w-[280px] select-none rounded-lg border border-white/15 bg-ink-navy/95 py-1.5 text-xs text-moon shadow-[0_18px_60px_rgba(0,0,0,0.75)] backdrop-blur-md"
      onContextMenu={(e) => e.preventDefault()}
    >
      {headerText && (
        <div className="border-b border-[var(--border)] px-3 pb-1.5 pt-1 text-[11px] font-medium text-gold/90">
          <span className="block truncate" title={headerText}>
            {headerText}
          </span>
        </div>
      )}

      {nonEmptySections.map((section, idx) => (
        <div
          key={section.id}
          className={clsx(idx > 0 && "mt-1 border-t border-[var(--border)] pt-1")}
        >
          {section.items.map((item) => (
            <button
              key={item.id}
              type="button"
              role="menuitem"
              disabled={item.disabled}
              onClick={() => {
                onClose();
                item.onSelect();
              }}
              className={clsx(
                "flex w-full items-center justify-between gap-4 px-3 py-1.5 text-left transition-colors",
                item.disabled
                  ? "cursor-not-allowed text-moon-muted/40"
                  : item.danger
                    ? "text-red-300 hover:bg-red-500/20 hover:text-red-100"
                    : "text-moon hover:bg-gold/15 hover:text-gold",
              )}
            >
              <span className="truncate">{item.label}</span>
              {item.shortcut && (
                <span className="shrink-0 font-mono text-[10px] text-moon-muted/75">
                  {item.shortcut}
                </span>
              )}
            </button>
          ))}
        </div>
      ))}
    </div>
  );
}
