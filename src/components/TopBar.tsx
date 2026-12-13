import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import * as api from "@/services/api";
import type { SearchSuggestions } from "@/types";
import { formatProgressPercent, formatScanFeedback } from "@/utils/importFeedback";
import { formatStaleThumbPrompt } from "@/utils/thumbMaintenance";
import { formatStorageFallbackNotice } from "@/utils/storageMode";
import {
  buildFilterChips,
  buildPreviewDictionary,
  previewParseSearchQuery,
} from "@/utils/search";

interface TopBarProps {
  onImport: () => void;
  onRescan: () => void;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return (
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    target.isContentEditable
  );
}

export function TopBar({ onImport, onRescan }: TopBarProps) {
  const stats = useLibrary((s) => s.stats);
  const tags = useLibrary((s) => s.tags);
  const scanning = useLibrary((s) => s.scanning);
  const progress = useLibrary((s) => s.progress);
  const thumbMaintenance = useLibrary((s) => s.thumbMaintenance);
  const staleThumbs = useLibrary((s) => s.staleThumbs);
  const staleThumbsBannerDismissed = useLibrary((s) => s.staleThumbsBannerDismissed);
  const dismissStaleThumbsBanner = useLibrary((s) => s.dismissStaleThumbsBanner);
  const autoTagging = useLibrary((s) => s.autoTagging);
  const libraryPath = useLibrary((s) => s.libraryPath);
  const folders = useLibrary((s) => s.folders);
  const lastScan = useLibrary((s) => s.lastScan);
  const scanError = useLibrary((s) => s.scanError);
  const opFeedback = useLibrary((s) => s.opFeedback);
  const clearFeedback = useLibrary((s) => s.clearFeedback);
  const storageInfo = useLibrary((s) => s.storageInfo);
  const storageFallbackDismissed = useLibrary((s) => s.storageFallbackDismissed);
  const dismissStorageFallbackBanner = useLibrary((s) => s.dismissStorageFallbackBanner);

  const navigate = useNavigate();
  const location = useLocation();
  const inputRef = useRef<HTMLInputElement>(null);
  const dropdownRef = useRef<HTMLDivElement>(null);

  const [queryText, setQueryText] = useState("");
  const [open, setOpen] = useState(false);
  const [suggestions, setSuggestions] = useState<SearchSuggestions | null>(null);

  // 路由处于 /search?q=... 时自动同步顶栏输入框文本
  useEffect(() => {
    if (location.pathname === "/search") {
      const params = new URLSearchParams(location.search);
      const q = params.get("q") ?? "";
      setQueryText(q);
    }
  }, [location.pathname, location.search]);

  const loadSuggestions = useCallback(() => {
    api
      .getSearchSuggestions()
      .then((s) => setSuggestions(s))
      .catch(() => {
        // 联想读取失败静默降级，不影响搜索提交与照片浏览
      });
  }, []);

  // 全局快捷键 Ctrl+K / ⌘+K / '/' 聚焦搜索框
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        inputRef.current?.focus();
        inputRef.current?.select();
        setOpen(true);
        loadSuggestions();
        return;
      }
      if (e.key === "/" && !e.ctrlKey && !e.metaKey && !e.altKey && !isEditableElement(e.target)) {
        e.preventDefault();
        inputRef.current?.focus();
        setOpen(true);
        loadSuggestions();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [loadSuggestions]);

  // 点击搜索框外区域收起下拉
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (dropdownRef.current && !dropdownRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [open]);

  const previewDict = useMemo(
    () =>
      buildPreviewDictionary({
        tags,
        places: suggestions?.places,
        people: suggestions?.people,
        cameras: suggestions?.cameras,
      }),
    [tags, suggestions],
  );

  const previewParsed = useMemo(
    () => previewParseSearchQuery(queryText, previewDict),
    [queryText, previewDict],
  );

  const previewChips = useMemo(
    () => buildFilterChips(previewParsed.filters, previewParsed.semantic_text),
    [previewParsed],
  );

  const submitQuery = useCallback(
    (raw: string) => {
      const trimmed = raw.trim();
      setOpen(false);
      if (!trimmed) {
        navigate("/search");
        return;
      }
      setQueryText(trimmed);
      navigate(`/search?q=${encodeURIComponent(trimmed)}`);
    },
    [navigate],
  );

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    submitQuery(queryText);
  };

  const appendToken = (token: string) => {
    const cur = queryText.trim();
    const next = cur ? `${cur} ${token}` : token;
    setQueryText(next);
    inputRef.current?.focus();
  };

  const storageFallbackNotice = storageFallbackDismissed
    ? null
    : formatStorageFallbackNotice(storageInfo);

  const activeProgress = scanning ? progress : thumbMaintenance;
  const percent = formatProgressPercent(activeProgress);
  const scanFeedback = formatScanFeedback(lastScan, scanError);
  const feedback =
    scanning || thumbMaintenance || autoTagging ? null : (opFeedback ?? scanFeedback);
  const staleThumbPrompt =
    !scanning && !thumbMaintenance && !autoTagging && !staleThumbsBannerDismissed
      ? formatStaleThumbPrompt(staleThumbs)
      : null;
  const feedbackDetails =
    !scanning && !thumbMaintenance && !autoTagging && opFeedback
      ? opFeedback.details
      : undefined;
  const feedbackTitle =
    feedback && feedbackDetails && feedbackDetails.length > 0
      ? `${feedback.text}\n${feedbackDetails.join("\n")}`
      : feedback?.text;
  const hasAnyFolder = folders.length > 0 || Boolean(libraryPath);

  const hasDropdownContent =
    previewChips.length > 0 ||
    previewParsed.unresolved_aliases.length > 0 ||
    (suggestions &&
      (suggestions.history.length > 0 ||
        suggestions.places.length > 0 ||
        suggestions.people.length > 0 ||
        suggestions.tags.length > 0 ||
        suggestions.cameras.length > 0));

  return (
    <header className="relative z-30 flex h-14 shrink-0 items-center gap-3 border-b border-[var(--border)] px-6">
      <div ref={dropdownRef} className="relative max-w-lg flex-1">
        <form onSubmit={handleSubmit} className="relative flex items-center">
          <span
            className="pointer-events-none absolute left-3.5 text-xs text-moon-muted/70"
            aria-hidden="true"
          >
            ⌕
          </span>
          <input
            ref={inputRef}
            type="text"
            value={queryText}
            onChange={(e) => {
              setQueryText(e.target.value);
              if (!open) setOpen(true);
            }}
            onFocus={() => {
              setOpen(true);
              loadSuggestions();
            }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                if (open) {
                  setOpen(false);
                } else if (queryText) {
                  setQueryText("");
                } else {
                  inputRef.current?.blur();
                }
              }
            }}
            placeholder="搜索记忆：如「2026年 深圳」「香港」「佳能 横向」…（Ctrl+K）"
            aria-label="搜索记忆"
            className="w-full rounded-full border border-[var(--border)] bg-white/[0.04] py-1.5 pl-9 pr-16 text-sm text-moon placeholder:text-moon-muted/55 transition-colors focus:border-gold/60 focus:bg-white/[0.06] focus:outline-none"
          />
          {queryText && (
            <button
              type="button"
              onClick={() => {
                setQueryText("");
                inputRef.current?.focus();
              }}
              aria-label="清空搜索词"
              className="absolute right-12 rounded-full px-1.5 py-0.5 text-xs text-moon-muted hover:text-moon"
            >
              ✕
            </button>
          )}
          <button
            type="submit"
            aria-label="执行搜索"
            className="absolute right-1.5 rounded-full bg-gold/15 px-2.5 py-1 text-[11px] font-medium text-gold transition-colors hover:bg-gold/25"
          >
            搜索
          </button>
        </form>

        {/* 轻量实时预览与联想下拉 */}
        {open && hasDropdownContent && (
          <div
            role="listbox"
            aria-label="搜索建议与条件预览"
            className="absolute left-0 right-0 top-full mt-2 max-h-[70vh] overflow-y-auto rounded-xl border border-[var(--border)] bg-ink-navy/95 p-3 shadow-2xl backdrop-blur-md"
          >
            {/* 实时槽位预览 */}
            {(previewChips.length > 0 || previewParsed.unresolved_aliases.length > 0) && (
              <div className="mb-3 border-b border-[var(--border)] pb-2.5">
                <p className="mb-1.5 text-[10px] uppercase tracking-widest text-moon-muted/70">
                  识别到的筛选条件（按回车搜索）
                </p>
                <div className="flex flex-wrap gap-1.5">
                  {previewChips.map((chip) => (
                    <span
                      key={chip.id}
                      className={clsx(
                        "inline-flex items-center gap-1 rounded-full border px-2.5 py-0.5 text-[11px]",
                        chip.tone === "gold" && "border-gold/40 bg-gold/15 text-gold",
                        chip.tone === "warning" &&
                          "border-amber-400/40 bg-amber-500/15 text-amber-200",
                        chip.tone === "accent" &&
                          "border-sky-400/35 bg-sky-500/10 text-sky-200",
                        chip.tone === "default" &&
                          "border-white/15 bg-white/[0.06] text-moon",
                      )}
                    >
                      <span aria-hidden="true">{chip.icon}</span>
                      <span>{chip.label}</span>
                    </span>
                  ))}
                  {previewParsed.unresolved_aliases.map((alias) => (
                    <span
                      key={`alias:${alias}`}
                      className="inline-flex items-center gap-1 rounded-full border border-gold/45 bg-gold/15 px-2.5 py-0.5 text-[11px] text-gold"
                    >
                      ◌ 「{alias}」待绑定人物
                    </span>
                  ))}
                </div>
              </div>
            )}

            {/* 最近搜索历史 */}
            {suggestions && suggestions.history.length > 0 && (
              <div className="mb-2.5">
                <p className="mb-1 text-[10px] uppercase tracking-widest text-moon-muted/70">
                  最近搜索
                </p>
                <div className="flex flex-wrap gap-1.5">
                  {suggestions.history.map((item) => (
                    <button
                      key={item}
                      type="button"
                      onClick={() => submitQuery(item)}
                      className="rounded-full border border-[var(--border)] bg-white/[0.03] px-2.5 py-1 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
                    >
                      ◷ {item}
                    </button>
                  ))}
                </div>
              </div>
            )}

            {/* 高频地点 */}
            {suggestions && suggestions.places.length > 0 && (
              <div className="mb-2.5">
                <p className="mb-1 text-[10px] uppercase tracking-widest text-moon-muted/70">
                  常去地点
                </p>
                <div className="flex flex-wrap gap-1.5">
                  {suggestions.places.map((pl) => (
                    <button
                      key={pl}
                      type="button"
                      onClick={() => appendToken(pl)}
                      className="rounded-full border border-[var(--border)] bg-white/[0.03] px-2.5 py-0.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-moon"
                    >
                      ◇ {pl}
                    </button>
                  ))}
                </div>
              </div>
            )}

            {/* 人物与手打标签 */}
            {suggestions && suggestions.people.length > 0 && (
              <div className="mb-2.5">
                <p className="mb-1 text-[10px] uppercase tracking-widest text-moon-muted/70">
                  人物
                </p>
                <div className="flex flex-wrap gap-1.5">
                  {suggestions.people.map((person) => (
                    <button
                      key={person.person_id}
                      type="button"
                      onClick={() => appendToken(person.display_name)}
                      className="rounded-full border border-[var(--border)] bg-white/[0.03] px-2.5 py-0.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-moon"
                    >
                      ◌ {person.display_name}
                    </button>
                  ))}
                </div>
              </div>
            )}

            {suggestions && (suggestions.tags.length > 0 || suggestions.cameras.length > 0) && (
              <div>
                <p className="mb-1 text-[10px] uppercase tracking-widest text-moon-muted/70">
                  标签与设备
                </p>
                <div className="flex flex-wrap gap-1.5">
                  {suggestions.tags.map((tag) => (
                    <button
                      key={tag.tag_id}
                      type="button"
                      onClick={() => appendToken(tag.name)}
                      className="rounded-full border border-[var(--border)] bg-white/[0.03] px-2.5 py-0.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-moon"
                    >
                      # {tag.name}
                    </button>
                  ))}
                  {suggestions.cameras.map((cam) => (
                    <button
                      key={cam}
                      type="button"
                      onClick={() => appendToken(cam)}
                      className="rounded-full border border-[var(--border)] bg-white/[0.03] px-2.5 py-0.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-moon"
                    >
                      ◈ {cam}
                    </button>
                  ))}
                </div>
              </div>
            )}
          </div>
        )}
      </div>

      <div className="min-w-0 flex-1" />

      {scanning || thumbMaintenance ? (
        <div
          className="flex items-center gap-3 text-xs text-moon-muted"
          aria-live="polite"
        >
          <div className="h-1.5 w-36 overflow-hidden rounded-full bg-white/10">
            {percent !== null ? (
              <div
                className="h-full rounded-full bg-gold transition-[width] duration-200"
                style={{ width: `${percent}%` }}
              />
            ) : (
              <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
            )}
          </div>
          <span className="shrink-0 font-mono tabular-nums">
            {activeProgress && activeProgress.total > 0
              ? `${scanning ? "" : "生成缩略图 "}${activeProgress.done}/${activeProgress.total}`
              : scanning
                ? "扫描中…"
                : "生成缩略图中…"}
          </span>
          {activeProgress?.current && (
            <span
              className="hidden max-w-[140px] truncate font-mono text-[11px] text-moon-muted/75 xl:inline"
              title={activeProgress.current}
            >
              {activeProgress.current}
            </span>
          )}
        </div>
      ) : autoTagging ? (
        <div
          className="flex items-center gap-3 text-xs text-moon-muted"
          aria-live="polite"
          title="正在后台自动生成分类与地点标签，界面可正常浏览"
        >
          <div className="h-1.5 w-28 overflow-hidden rounded-full bg-white/10">
            <div className="h-full w-1/2 animate-pulse rounded-full bg-gold/80" />
          </div>
          <span className="shrink-0 text-gold">
            {lastScan && lastScan.imported > 0
              ? `已导入 ${lastScan.imported} 张 · 自动分类中…`
              : "自动分类中…"}
          </span>
        </div>
      ) : feedback ? (
        <div
          role={feedback.kind === "error" ? "alert" : "status"}
          className={clsx(
            "flex max-w-md items-center gap-2 rounded-full border px-3 py-1 text-xs",
            feedback.kind === "error" &&
              "border-red-400/35 bg-red-500/15 text-red-200",
            feedback.kind === "notice" &&
              "border-gold/30 bg-gold/10 text-moon",
            feedback.kind === "success" &&
              "border-gold/35 bg-gold/15 text-gold",
          )}
        >
          <span className="truncate" title={feedbackTitle}>
            {feedback.text}
          </span>
          <button
            type="button"
            onClick={clearFeedback}
            aria-label="关闭提示"
            className="shrink-0 opacity-70 transition-opacity hover:opacity-100"
          >
            ✕
          </button>
        </div>
      ) : null}

      {storageFallbackNotice && (
        <div
          role="alert"
          className="flex max-w-md items-center gap-2 rounded-full border border-amber-400/45 bg-amber-500/15 px-3 py-1 text-xs text-amber-100"
        >
          <button
            type="button"
            onClick={() => navigate("/settings")}
            title={`${storageFallbackNotice.detail}（点击前往设置页查看）`}
            className="truncate text-left transition-colors hover:text-gold"
          >
            {storageFallbackNotice.compactText}
          </button>
          <button
            type="button"
            onClick={dismissStorageFallbackBanner}
            aria-label="关闭便携回退提示"
            className="shrink-0 opacity-70 transition-opacity hover:opacity-100"
          >
            ✕
          </button>
        </div>
      )}

      {staleThumbPrompt && (
        <div
          role="status"
          className="flex max-w-md items-center gap-2 rounded-full border border-amber-400/40 bg-amber-500/15 px-3 py-1 text-xs text-amber-100"
        >
          <button
            type="button"
            onClick={() => navigate("/settings?thumbs=1")}
            title={`${staleThumbPrompt}（点击前往设置页重建）`}
            className="truncate text-left transition-colors hover:text-gold"
          >
            {feedback && staleThumbs
              ? `${staleThumbs.stale_count} 张缩略图陈旧`
              : staleThumbPrompt}
          </button>
          <button
            type="button"
            onClick={dismissStaleThumbsBanner}
            aria-label="暂不提示"
            className="shrink-0 opacity-70 transition-opacity hover:opacity-100"
          >
            ✕
          </button>
        </div>
      )}

      {stats && (
        <div className="flex shrink-0 items-center gap-2 text-xs text-moon-muted">
          <span>
            共 <span className="font-mono text-gold">{stats.photo_count}</span> 张照片
          </span>
          {folders.length > 0 && (
            <Link
              to="/settings"
              title="查看和管理已导入的照片文件夹"
              className="hidden text-moon-muted/75 transition-colors hover:text-gold lg:inline"
            >
              · {folders.length} 个文件夹
            </Link>
          )}
        </div>
      )}

      <button
        type="button"
        onClick={onImport}
        disabled={scanning}
        title="选择一个新文件夹并追加导入照片（不会覆盖已有库）"
        className="shrink-0 rounded-full bg-gold px-3.5 py-1.5 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
      >
        + 导入文件夹
      </button>

      {hasAnyFolder && (
        <button
          type="button"
          onClick={onRescan}
          disabled={scanning}
          title={
            folders.length > 1
              ? `重新扫描全部 ${folders.length} 个已导入文件夹`
              : "重新扫描已导入的文件夹以发现新照片"
          }
          className="shrink-0 rounded-full border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
        >
          {scanning ? "扫描中…" : "重新扫描"}
        </button>
      )}
    </header>
  );
}
