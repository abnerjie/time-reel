import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import clsx from "clsx";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import { OrganizeExportModal } from "@/components/OrganizeExportModal";
import { countOfflinePhotos } from "@/utils/libraryHealth";
import {
  buildTimelineExportSelection,
  getTimelineYearSelectionState,
  groupPhotosByMonth,
  groupTimelineByYear,
  resolveSelectedGroupKey,
  selectAllTimelineKeys,
  toggleTimelineMonthSelection,
  toggleTimelineYearSelection,
  type TimelineExportGranularity,
  type TimelineExportSelection,
  type TimelineYearSection,
} from "@/utils/timeline";
import type { PhotoSummary } from "@/types";

function YearCheckbox({
  state,
  label,
  onToggle,
}: {
  state: "none" | "partial" | "all";
  label: string;
  onToggle: () => void;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (inputRef.current) {
      inputRef.current.indeterminate = state === "partial";
    }
  }, [state]);

  return (
    <input
      ref={inputRef}
      type="checkbox"
      checked={state === "all"}
      onChange={onToggle}
      aria-label={label}
      className="h-3.5 w-3.5 shrink-0 cursor-pointer accent-[#d4af7a]"
    />
  );
}

/** 时间轴页面：左侧按「年-月」排列的时间子栏（支持多选年月导出） + 右侧所选月份的照片主网格 */
export function TimelinePage() {
  const photos = useLibrary((s) => s.photos);
  const pickAndImportFolder = useLibrary((s) => s.pickAndImportFolder);
  const scanning = useLibrary((s) => s.scanning);
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const contentScrollRef = useRef<HTMLDivElement>(null);

  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const [granularity, setGranularity] = useState<TimelineExportGranularity>("month");
  const [exportSelectionModal, setExportSelectionModal] =
    useState<TimelineExportSelection | null>(null);

  const groups = useMemo(() => groupPhotosByMonth(photos), [photos]);
  const yearSections = useMemo(() => groupTimelineByYear(groups), [groups]);

  // 照片列表变化时自动剔除已失效或无照片的选中分组键
  useEffect(() => {
    const valid = new Set(selectAllTimelineKeys(groups));
    setSelectedKeys((prev) => {
      const next = prev.filter((k) => valid.has(k));
      return next.length === prev.length ? prev : next;
    });
  }, [groups]);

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

  const allExportableKeys = useMemo(() => selectAllTimelineKeys(groups), [groups]);
  const selectedKeySet = useMemo(() => new Set(selectedKeys), [selectedKeys]);
  const allSelected =
    allExportableKeys.length > 0 && allExportableKeys.every((k) => selectedKeySet.has(k));

  const batchExportSelection = useMemo(
    () => buildTimelineExportSelection(groups, selectedKeys, granularity),
    [groups, selectedKeys, granularity],
  );

  const selectMonth = useCallback(
    (key: string) => {
      setSearchParams({ month: key }, { replace: true });
    },
    [setSearchParams],
  );

  const handleToggleMonthCheck = useCallback((key: string) => {
    setSelectedKeys((prev) => toggleTimelineMonthSelection(prev, key));
  }, []);

  const handleToggleYearCheck = useCallback((section: TimelineYearSection) => {
    setSelectedKeys((prev) => toggleTimelineYearSelection(prev, section));
  }, []);

  const handleToggleSelectAll = useCallback(() => {
    setSelectedKeys((prev) => {
      const prevSet = new Set(prev);
      const isAll =
        allExportableKeys.length > 0 && allExportableKeys.every((k) => prevSet.has(k));
      return isAll ? [] : [...allExportableKeys];
    });
  }, [allExportableKeys]);

  const handleClearSelection = useCallback(() => {
    setSelectedKeys([]);
  }, []);

  const handleExportCurrentGroup = useCallback(() => {
    if (!activeGroup || activeGroup.photos.length === 0) return;
    const single = buildTimelineExportSelection(groups, [activeGroup.key], "month");
    if (single) {
      setExportSelectionModal(single);
    }
  }, [activeGroup, groups]);

  const handleExportBatch = useCallback(() => {
    if (!batchExportSelection) return;
    setExportSelectionModal(batchExportSelection);
  }, [batchExportSelection]);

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

  const activeGroupOfflineCount = useMemo(
    () => (activeGroup ? countOfflinePhotos(activeGroup.photos) : 0),
    [activeGroup],
  );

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
        className="flex w-64 shrink-0 flex-col border-r border-[var(--border)] bg-ink-navy/30"
      >
        <div className="shrink-0 border-b border-[var(--border)] px-5 py-4">
          <div className="flex items-center justify-between gap-2">
            <h2 className="font-serif text-lg tracking-wide text-moon">时间轴</h2>
            {allExportableKeys.length > 0 && (
              <button
                type="button"
                onClick={handleToggleSelectAll}
                className={clsx(
                  "rounded-full border px-2.5 py-0.5 text-[11px] transition-colors",
                  allSelected
                    ? "border-gold/55 bg-gold/15 text-gold hover:bg-gold/25"
                    : "border-[var(--border)] bg-white/[0.03] text-moon-muted hover:border-gold/45 hover:text-gold",
                )}
              >
                {allSelected ? "取消全选" : "全选"}
              </button>
            )}
          </div>
          <p className="mt-0.5 text-xs text-moon-muted">{summaryText}</p>
          <p className="mt-1 text-[10px] text-moon-muted/70">
            勾选年份或月份可批量整理导出
          </p>
        </div>

        <nav
          aria-label="按年月筛选"
          className="min-h-0 flex-1 overflow-y-auto px-3 py-3"
        >
          {yearSections.map((section, sectionIdx) => {
            const yearState = getTimelineYearSelectionState(selectedKeys, section);
            return (
              <div
                key={section.year ?? "unknown"}
                className={clsx(sectionIdx > 0 && "mt-4")}
              >
                {section.year !== null ? (
                  <div className="mb-1.5 flex items-center gap-2 px-2">
                    <label
                      className="flex cursor-pointer items-center gap-1.5"
                      title={
                        yearState === "all"
                          ? `取消勾选 ${section.year} 年全部月份`
                          : `勾选 ${section.year} 年全部月份用于导出`
                      }
                    >
                      <YearCheckbox
                        state={yearState}
                        label={`选择 ${section.year} 年全部月份`}
                        onToggle={() => handleToggleYearCheck(section)}
                      />
                      <span className="font-mono text-[11px] tracking-[0.2em] text-gold/85">
                        {section.year}
                      </span>
                    </label>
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
                    const isActive = group.key === activeGroup.key;
                    const isChecked = selectedKeySet.has(group.key);
                    const canExportGroup = group.photos.length > 0;
                    return (
                      <div
                        key={group.key}
                        className={clsx(
                          "flex items-center rounded-md border-l-2 transition-colors duration-150",
                          isChecked
                            ? "border-gold bg-gold/[0.14] text-moon"
                            : isActive
                              ? "border-gold bg-gold/[0.1] text-moon"
                              : "border-transparent text-moon-muted hover:bg-white/[0.04] hover:text-moon",
                        )}
                      >
                        <label
                          className={clsx(
                            "flex shrink-0 items-center py-2 pl-2.5 pr-1",
                            canExportGroup ? "cursor-pointer" : "cursor-not-allowed opacity-40",
                          )}
                          title={
                            isChecked
                              ? `取消勾选「${group.label}」`
                              : `勾选「${group.label}」用于整理导出`
                          }
                        >
                          <input
                            type="checkbox"
                            disabled={!canExportGroup}
                            checked={isChecked}
                            onChange={() => handleToggleMonthCheck(group.key)}
                            aria-label={`选择时间分组 ${group.label}`}
                            className="h-3.5 w-3.5 cursor-pointer accent-[#d4af7a] disabled:cursor-not-allowed"
                          />
                        </label>
                        <button
                          type="button"
                          onClick={() => selectMonth(group.key)}
                          aria-current={isActive ? "true" : undefined}
                          aria-label={`${group.label}，共 ${group.photos.length} 张照片`}
                          className="flex min-w-0 flex-1 items-center justify-between gap-2 py-2 pl-1.5 pr-3 text-left text-sm focus:outline-none"
                        >
                          <span
                            className={clsx(
                              "truncate",
                              (isActive || isChecked) && "font-medium",
                            )}
                          >
                            {group.label}
                          </span>
                          <span
                            className={clsx(
                              "shrink-0 font-mono text-xs tabular-nums",
                              isActive || isChecked ? "text-gold" : "text-moon-muted/70",
                            )}
                          >
                            {group.photos.length}
                          </span>
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>
            );
          })}
        </nav>
      </aside>

      {/* 右侧照片主区域 */}
      <section
        aria-label={activeGroup.label}
        className="flex min-w-0 flex-1 flex-col"
      >
        <header className="flex shrink-0 flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] bg-ink/60 px-6 py-4 backdrop-blur-sm">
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
              {activeGroupOfflineCount > 0 && (
                <span className="ml-1.5 text-red-300">
                  · 其中 {activeGroupOfflineCount} 张离线
                </span>
              )}
            </p>
          </div>

          <div className="flex shrink-0 flex-wrap items-center gap-2">
            <button
              type="button"
              disabled={activeGroup.photos.length === 0}
              onClick={handleExportCurrentGroup}
              title={
                activeGroup.photos.length > 0
                  ? `整理导出「${activeGroup.label}」的 ${activeGroup.photos.length} 张照片`
                  : "当前分组暂无可导出照片"
              }
              className="rounded-full border border-gold/45 bg-gold/12 px-3.5 py-1.5 text-xs font-medium text-gold transition-colors hover:bg-gold/22 disabled:cursor-not-allowed disabled:opacity-40"
            >
              ✦ 导出本组…
            </button>

            {groups.length > 1 && (
              <>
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
              </>
            )}
          </div>
        </header>

        {/* 多选时间分组时的吸顶批量导出操作栏 */}
        {batchExportSelection && (
          <div
            role="toolbar"
            aria-label="时间轴整理导出操作栏"
            className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-gold/25 bg-ink-navy/95 px-6 py-2.5 shadow-[0_8px_30px_rgba(0,0,0,0.45)] backdrop-blur-md"
          >
            <div className="flex flex-wrap items-center gap-2.5 text-xs">
              <span className="inline-flex items-center gap-1.5 rounded-full bg-gold/15 px-2.5 py-0.5 font-medium text-gold">
                已选{" "}
                <span className="font-mono">
                  {batchExportSelection.selectedGroups.length}
                </span>{" "}
                个时间分组 ·{" "}
                <span className="font-mono">
                  {batchExportSelection.totalPhotoCount}
                </span>{" "}
                张
              </span>

              {batchExportSelection.canAggregateByYear && (
                <div
                  className="inline-flex items-center rounded-full border border-[var(--border)] bg-ink/80 p-0.5 text-[11px]"
                  role="group"
                  aria-label="整年导出目录粒度"
                >
                  <button
                    type="button"
                    aria-pressed={granularity === "month"}
                    onClick={() => setGranularity("month")}
                    className={clsx(
                      "rounded-full px-2.5 py-0.5 transition-colors",
                      granularity === "month"
                        ? "bg-gold/20 text-gold"
                        : "text-moon-muted hover:text-moon",
                    )}
                  >
                    按月目录
                  </button>
                  <button
                    type="button"
                    aria-pressed={granularity === "year"}
                    onClick={() => setGranularity("year")}
                    className={clsx(
                      "rounded-full px-2.5 py-0.5 transition-colors",
                      granularity === "year"
                        ? "bg-gold/20 text-gold"
                        : "text-moon-muted hover:text-moon",
                    )}
                  >
                    整年合并
                  </button>
                </div>
              )}

              <button
                type="button"
                onClick={handleToggleSelectAll}
                className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-gold"
              >
                {allSelected ? "取消全选" : "全选全部"}
              </button>
              <button
                type="button"
                onClick={handleClearSelection}
                className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-moon"
              >
                取消选择
              </button>
            </div>

            <button
              type="button"
              onClick={handleExportBatch}
              className="rounded-md bg-gold px-3.5 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e]"
            >
              ✦ 整理导出…
            </button>
          </div>
        )}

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

      <OrganizeExportModal
        open={Boolean(exportSelectionModal)}
        source={exportSelectionModal?.source ?? null}
        sourceLabel={exportSelectionModal?.sourceLabel ?? ""}
        templateSample={exportSelectionModal?.templateSample}
        selectedCategories={["时间"]}
        selectedItemCount={exportSelectionModal?.buckets.length ?? 0}
        onClose={() => setExportSelectionModal(null)}
      />
    </div>
  );
}
