import { useCallback, useEffect, useMemo, useRef } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import {
  groupPhotosByMonth,
  groupTimelineByYear,
  resolveSelectedGroupKey,
} from "@/utils/timeline";
import type { PhotoSummary } from "@/types";

/** 时间轴页面：左侧按「年-月」排列的时间子栏 + 右侧所选月份的照片主网格 */
export function TimelinePage() {
  const photos = useLibrary((s) => s.photos);
  const pickAndImportFolder = useLibrary((s) => s.pickAndImportFolder);
  const scanning = useLibrary((s) => s.scanning);
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const contentScrollRef = useRef<HTMLDivElement>(null);

  const groups = useMemo(() => groupPhotosByMonth(photos), [photos]);
  const yearSections = useMemo(() => groupTimelineByYear(groups), [groups]);

  const requestedKey = searchParams.get("month");
  const activeKey = useMemo(
    () => resolveSelectedGroupKey(groups, requestedKey),
    [groups, requestedKey],
  );

  const activeIndex = useMemo(
    () => (activeKey ? groups.findIndex((g) => g.key === activeKey) : -1),
    [groups, activeKey],
  );
  const activeGroup = activeIndex >= 0 ? groups[activeIndex] : null;

  const datedMonthCount = useMemo(
    () => groups.filter((g) => g.year !== null).length,
    [groups],
  );
  const hasUnknownGroup = useMemo(
    () => groups.some((g) => g.year === null),
    [groups],
  );

  const selectMonth = useCallback(
    (key: string) => {
      setSearchParams({ month: key }, { replace: true });
    },
    [setSearchParams],
  );

  const openPlayer = useCallback(
    (photo: PhotoSummary) => navigate(`/player/${photo.id}`),
    [navigate],
  );

  // 切换月份时将右侧照片主区滚回顶部
  useEffect(() => {
    if (contentScrollRef.current) {
      contentScrollRef.current.scrollTop = 0;
    }
  }, [activeKey]);

  if (groups.length === 0 || !activeGroup) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 text-moon-muted">
        <span className="text-4xl opacity-40" aria-hidden="true">
          ◷
        </span>
        <p className="font-serif text-lg text-moon">时间轴尚未展开</p>
        <p className="text-xs text-moon-muted">
          导入照片后，这里会按拍摄年月为你整理每一段记忆
        </p>
        <button
          type="button"
          disabled={scanning}
          onClick={() => void pickAndImportFolder()}
          className="mt-2 rounded-full bg-gold px-4 py-1.5 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
        >
          + 导入文件夹
        </button>
      </div>
    );
  }

  const prevGroup = activeIndex > 0 ? groups[activeIndex - 1] : null;
  const nextGroup =
    activeIndex >= 0 && activeIndex < groups.length - 1
      ? groups[activeIndex + 1]
      : null;

  const summaryText =
    datedMonthCount > 0
      ? hasUnknownGroup
        ? `${datedMonthCount} 个月份 · 含未知时间`
        : `${datedMonthCount} 个月份 · ${photos.length} 张`
      : `未知时间 · ${photos.length} 张`;

  return (
    <div className="flex h-full min-h-0">
      {/* 左侧年月子栏 */}
      <aside
        aria-label="时间轴年月目录"
        className="flex w-60 shrink-0 flex-col border-r border-[var(--border)] bg-ink-navy/30"
      >
        <div className="shrink-0 border-b border-[var(--border)] px-5 py-4">
          <h2 className="font-serif text-lg tracking-wide text-moon">时间轴</h2>
          <p className="mt-0.5 text-xs text-moon-muted">{summaryText}</p>
        </div>

        <nav
          aria-label="按年月筛选"
          className="min-h-0 flex-1 overflow-y-auto px-3 py-3"
        >
          {yearSections.map((section, sectionIdx) => (
            <div
              key={section.year ?? "unknown"}
              className={clsx(sectionIdx > 0 && "mt-4")}
            >
              {section.year !== null ? (
                <div className="mb-1.5 flex items-center gap-2 px-2">
                  <span className="font-mono text-[11px] tracking-[0.2em] text-gold/75">
                    {section.year}
                  </span>
                  <div className="h-px flex-1 bg-gradient-to-r from-gold/25 via-white/10 to-transparent" />
                  <span className="font-mono text-[10px] tabular-nums text-moon-muted/60">
                    {section.totalCount}
                  </span>
                </div>
              ) : sectionIdx > 0 ? (
                <div
                  className="mb-2 flex items-center gap-2 px-2"
                  aria-hidden="true"
                >
                  <div className="h-px flex-1 bg-white/10" />
                  <span className="text-[10px] text-moon-muted/60">未归档</span>
                  <div className="h-px flex-1 bg-white/10" />
                </div>
              ) : null}

              <div className="space-y-0.5">
                {section.months.map((group) => {
                  const isSelected = group.key === activeGroup.key;
                  return (
                    <button
                      key={group.key}
                      type="button"
                      onClick={() => selectMonth(group.key)}
                      aria-current={isSelected ? "true" : undefined}
                      aria-label={`${group.label}，共 ${group.photos.length} 张照片`}
                      className={clsx(
                        "flex w-full items-center justify-between gap-2 rounded-md border-l-2 px-3 py-2 text-left text-sm transition-colors duration-150",
                        isSelected
                          ? "border-gold bg-gold/[0.1] text-moon"
                          : "border-transparent text-moon-muted hover:bg-white/[0.04] hover:text-moon",
                      )}
                    >
                      <span
                        className={clsx(
                          "truncate",
                          isSelected && "font-medium",
                        )}
                      >
                        {group.label}
                      </span>
                      <span
                        className={clsx(
                          "shrink-0 font-mono text-xs tabular-nums",
                          isSelected ? "text-gold" : "text-moon-muted/70",
                        )}
                      >
                        {group.photos.length}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          ))}
        </nav>
      </aside>

      {/* 右侧照片主区域 */}
      <section
        aria-label={activeGroup.label}
        className="flex min-w-0 flex-1 flex-col"
      >
        <header className="flex shrink-0 items-center justify-between gap-4 border-b border-[var(--border)] bg-ink/60 px-6 py-4 backdrop-blur-sm">
          <div className="min-w-0">
            <div className="flex items-center gap-2.5">
              <span
                className={clsx(
                  "h-4 w-0.5 shrink-0 rounded-full",
                  activeGroup.year !== null ? "bg-gold/80" : "bg-moon-muted/50",
                )}
              />
              <h3 className="truncate font-serif text-2xl tracking-wide text-moon">
                {activeGroup.label}
              </h3>
            </div>
            <p className="mt-1 pl-3 text-xs text-moon-muted">
              共{" "}
              <span className="font-mono text-gold">
                {activeGroup.photos.length}
              </span>{" "}
              张照片
              {activeGroup.year === null && " · 未记录拍摄时间"}
            </p>
          </div>

          {groups.length > 1 && (
            <div className="flex shrink-0 items-center gap-2">
              <button
                type="button"
                disabled={!prevGroup}
                onClick={() => prevGroup && selectMonth(prevGroup.key)}
                title={prevGroup ? `切换到 ${prevGroup.label}` : "已是最新月份"}
                className="rounded-full border border-[var(--border)] px-3 py-1 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:cursor-not-allowed disabled:opacity-30"
              >
                ← 较新
              </button>
              <button
                type="button"
                disabled={!nextGroup}
                onClick={() => nextGroup && selectMonth(nextGroup.key)}
                title={nextGroup ? `切换到 ${nextGroup.label}` : "已是最后一组"}
                className="rounded-full border border-[var(--border)] px-3 py-1 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold disabled:cursor-not-allowed disabled:opacity-30"
              >
                较早 →
              </button>
            </div>
          )}
        </header>

        <div ref={contentScrollRef} className="min-h-0 flex-1 overflow-y-auto">
          {activeGroup.photos.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-2 text-moon-muted">
              <span className="text-3xl opacity-40" aria-hidden="true">
                🎞
              </span>
              <p className="font-serif text-base text-moon">该月份暂无照片</p>
              <p className="text-xs text-moon-muted">
                可在左侧切换到其他年月继续浏览
              </p>
            </div>
          ) : (
            <PhotoGrid photos={activeGroup.photos} onOpen={openPlayer} />
          )}
        </div>
      </section>
    </div>
  );
}
