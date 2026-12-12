import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import clsx from "clsx";
import * as api from "@/services/api";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import { InfoPanel } from "@/components/InfoPanel";
import { SemanticIndexCard } from "@/components/SemanticIndexCard";
import { OrganizeExportModal } from "@/components/OrganizeExportModal";
import { extractErrorMessage } from "@/utils/importFeedback";
import {
  describeSemanticQueryStatus,
  extractSemanticMatch,
  formatSemanticBadge,
} from "@/utils/semanticIndex";
import {
  applyRelaxHint,
  buildFilterChips,
  createEmptyFilters,
  groupSearchHitsByMonth,
  hasActiveSearchCriteria,
  removeFilterChip,
  type SearchFilterChip,
} from "@/utils/search";
import type {
  PersonSummary,
  PhotoSummary,
  RelaxHint,
  SearchHit,
  SearchResponse,
  SearchSort,
  SearchSuggestions,
  StructuredFilters,
} from "@/types";

type SearchViewMode = "grid" | "timeline";

const QUICK_EXAMPLES = [
  "2026年",
  "深圳",
  "香港",
  "佳能",
  "横向",
  "收藏",
];

export function SearchPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const navigate = useNavigate();
  const queryParam = (searchParams.get("q") ?? "").trim();

  const libraryPhotos = useLibrary((s) => s.photos);
  const selectedPhotoIds = useLibrary((s) => s.selectedPhotoIds);
  const tagsRevision = useLibrary((s) => s.tagsRevision);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);

  const [viewMode, setViewMode] = useState<SearchViewMode>("grid");
  const [sort, setSort] = useState<SearchSort>("relevance");
  const [activeMonthKey, setActiveMonthKey] = useState<string | null>(null);

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [response, setResponse] = useState<SearchResponse | null>(null);

  // 当前可编辑筛选状态（与后端 parsed 同步，用户删改芯片后以此为准重查）
  const [filters, setFilters] = useState<StructuredFilters>(() => createEmptyFilters());
  const [semanticText, setSemanticText] = useState<string | null>(null);
  const [filtersDirty, setFiltersDirty] = useState(false);

  // 语义模型提示条可关闭
  const [dismissSemanticBanner, setDismissSemanticBanner] = useState(false);

  // 亲属称谓未绑定引导
  const [peopleList, setPeopleList] = useState<PersonSummary[]>([]);
  const [aliasSelections, setAliasSelections] = useState<Record<string, string>>({});
  const [bindingAlias, setBindingAlias] = useState<string | null>(null);

  // 空白引导态的真实联想数据
  const [suggestions, setSuggestions] = useState<SearchSuggestions | null>(null);
  const [exportOpen, setExportOpen] = useState(false);

  const reqSeqRef = useRef(0);

  const runSearch = useCallback(
    async (opts: {
      query: string;
      overrideFilters?: StructuredFilters | null;
      overrideSemantic?: string | null;
      nextSort: SearchSort;
      recordHistory: boolean;
    }) => {
      const seq = ++reqSeqRef.current;
      const hasOverride = opts.overrideFilters != null;
      const hasQuery = Boolean(opts.query.trim());
      if (
        !hasQuery &&
        (!hasOverride || !hasActiveSearchCriteria(opts.overrideFilters!, opts.overrideSemantic))
      ) {
        setResponse(null);
        setError(null);
        setLoading(false);
        return;
      }

      setLoading(true);
      setError(null);
      try {
        const res = await api.searchPhotos({
          query: opts.query,
          filters: hasOverride ? opts.overrideFilters : undefined,
          semantic_text: hasOverride ? opts.overrideSemantic : undefined,
          sort: opts.nextSort,
          limit: 1000,
          record_history: opts.recordHistory,
        });
        if (seq !== reqSeqRef.current) return;
        setResponse(res);
        setFilters(res.parsed.filters);
        setSemanticText(res.parsed.semantic_text ?? null);
        setActiveMonthKey(null);
      } catch (err) {
        if (seq !== reqSeqRef.current) return;
        setError(extractErrorMessage(err));
      } finally {
        if (seq === reqSeqRef.current) {
          setLoading(false);
        }
      }
    },
    [],
  );

  // 当 URL ?q=... 变化时，按新自然语言解析并执行搜索
  useEffect(() => {
    setFiltersDirty(false);
    setDismissSemanticBanner(false);
    if (!queryParam) {
      setFilters(createEmptyFilters());
      setSemanticText(null);
      setResponse(null);
      setError(null);
      api
        .getSearchSuggestions()
        .then(setSuggestions)
        .catch(() => {});
      return;
    }
    void runSearch({
      query: queryParam,
      overrideFilters: null,
      overrideSemantic: null,
      nextSort: sort,
      recordHistory: true,
    });
    // 仅在 queryParam 或 tagsRevision 变化时重新解析；排序切换由专门回调触发
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [queryParam, tagsRevision]);

  // 出现未绑定称谓时按需加载真实人物列表供绑定
  const unresolvedAliases = response?.parsed.unresolved_aliases ?? [];
  useEffect(() => {
    if (unresolvedAliases.length === 0) return;
    let alive = true;
    api
      .listPeople()
      .then((list) => {
        if (alive) setPeopleList(list);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [unresolvedAliases.length]);

  const applyEditedFilters = useCallback(
    (nextFilters: StructuredFilters, nextSem: string | null, nextSort: SearchSort = sort) => {
      setFilters(nextFilters);
      setSemanticText(nextSem);
      setFiltersDirty(true);
      if (!hasActiveSearchCriteria(nextFilters, nextSem)) {
        setResponse(null);
        setError(null);
        if (queryParam) {
          setSearchParams({}, { replace: true });
        }
        return;
      }
      void runSearch({
        query: queryParam,
        overrideFilters: nextFilters,
        overrideSemantic: nextSem,
        nextSort,
        recordHistory: false,
      });
    },
    [queryParam, runSearch, setSearchParams, sort],
  );

  const handleRemoveChip = useCallback(
    (chip: SearchFilterChip) => {
      const updated = removeFilterChip(filters, semanticText, chip);
      applyEditedFilters(updated.filters, updated.semanticText);
    },
    [applyEditedFilters, filters, semanticText],
  );

  const handleApplyRelaxHint = useCallback(
    (hint: RelaxHint, convertPlaceToKeyword = false) => {
      const updated = applyRelaxHint(filters, semanticText, hint, convertPlaceToKeyword);
      applyEditedFilters(updated.filters, updated.semanticText);
    },
    [applyEditedFilters, filters, semanticText],
  );

  const handleToggleFavoriteFilter = useCallback(() => {
    const next: StructuredFilters = {
      ...filters,
      is_favorite: filters.is_favorite ? null : true,
    };
    applyEditedFilters(next, semanticText);
  }, [applyEditedFilters, filters, semanticText]);

  const handleToggleOrientation = useCallback(
    (target: "landscape" | "portrait") => {
      const next: StructuredFilters = {
        ...filters,
        orientation: filters.orientation === target ? null : target,
      };
      applyEditedFilters(next, semanticText);
    },
    [applyEditedFilters, filters, semanticText],
  );

  const handleSortChange = useCallback(
    (nextSort: SearchSort) => {
      setSort(nextSort);
      if (!hasActiveSearchCriteria(filters, semanticText) && !queryParam) return;
      void runSearch({
        query: queryParam,
        overrideFilters: filtersDirty ? filters : null,
        overrideSemantic: filtersDirty ? semanticText : null,
        nextSort,
        recordHistory: false,
      });
    },
    [filters, filtersDirty, queryParam, runSearch, semanticText],
  );

  const handleBindAlias = useCallback(
    async (alias: string) => {
      const rawId = aliasSelections[alias];
      const personId = Number(rawId);
      if (!personId || Number.isNaN(personId)) {
        setOpFeedback({ kind: "notice", text: `请先为「${alias}」选择对应的人物` });
        return;
      }
      setBindingAlias(alias);
      try {
        await api.upsertPersonAlias(alias, personId, false);
        setOpFeedback({ kind: "success", text: `已将称谓「${alias}」绑定到该人物` });
        setFiltersDirty(false);
        await runSearch({
          query: queryParam,
          overrideFilters: null,
          overrideSemantic: null,
          nextSort: sort,
          recordHistory: false,
        });
      } catch (err) {
        setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
      } finally {
        setBindingAlias(null);
      }
    },
    [aliasSelections, queryParam, runSearch, setOpFeedback, sort],
  );

  const handleClearAll = useCallback(() => {
    setFilters(createEmptyFilters());
    setSemanticText(null);
    setFiltersDirty(false);
    setResponse(null);
    setError(null);
    setSearchParams({}, { replace: true });
  }, [setSearchParams]);

  // 与全局照片库实时同步（收藏、删图、移动路径即时反映在搜索结果中）
  const livePhotoById = useMemo(
    () => new Map(libraryPhotos.map((p) => [p.id, p])),
    [libraryPhotos],
  );
  const liveHits: SearchHit[] = useMemo(() => {
    if (!response) return [];
    const out: SearchHit[] = [];
    for (const hit of response.items) {
      const live = livePhotoById.get(hit.photo.id);
      if (libraryPhotos.length > 0 && !live) {
        // 已被移入回收站的照片实时过滤掉
        continue;
      }
      out.push(live ? { ...hit, photo: live } : hit);
    }
    return out;
  }, [libraryPhotos.length, livePhotoById, response]);

  const resultPhotos = useMemo(() => liveHits.map((h) => h.photo), [liveHits]);
  const hitById = useMemo(
    () => new Map(liveHits.map((h) => [h.photo.id, h])),
    [liveHits],
  );
  const semanticBadgeByPhotoId = useMemo(() => {
    const map = new Map<
      number,
      { label: string; title: string; tone: "emerald" | "sky" | "amber" }
    >();
    for (const hit of liveHits) {
      const sem = extractSemanticMatch(hit.match_reasons);
      if (sem) {
        const badge = formatSemanticBadge(sem);
        map.set(hit.photo.id, {
          label: badge.label,
          title: badge.title,
          tone: badge.tone,
        });
      }
    }
    return map;
  }, [liveHits]);
  const semanticStatusInfo = useMemo(
    () =>
      response
        ? describeSemanticQueryStatus(
            response.semantic_status,
            semanticText,
            Boolean(response.semantic_low_confidence),
            response.semantic_low_confidence_reason ?? null,
          )
        : null,
    [response, semanticText],
  );

  // 时间轴分组（复用 utils/timeline.ts）
  const { groups: timelineGroups, yearSections } = useMemo(
    () => groupSearchHitsByMonth(liveHits),
    [liveHits],
  );

  const displayedTimelinePhotos = useMemo(() => {
    if (!activeMonthKey) return resultPhotos;
    const grp = timelineGroups.find((g) => g.key === activeMonthKey);
    return grp ? grp.photos : resultPhotos;
  }, [activeMonthKey, resultPhotos, timelineGroups]);

  const activePhotoIds = useMemo(
    () => (viewMode === "timeline" ? displayedTimelinePhotos : resultPhotos).map((p) => p.id),
    [displayedTimelinePhotos, resultPhotos, viewMode],
  );

  const openPlayer = useCallback(
    (photo: PhotoSummary) => {
      navigate(`/player/${photo.id}`, {
        state: { photoIds: activePhotoIds },
      });
    },
    [activePhotoIds, navigate],
  );

  // 单选时右侧联动 InfoPanel 并展示命中依据
  const selectedHit = useMemo(() => {
    if (selectedPhotoIds.length !== 1) return null;
    return hitById.get(selectedPhotoIds[0]) ?? null;
  }, [hitById, selectedPhotoIds]);

  const handleSemanticIndexComplete = useCallback(() => {
    if (!hasActiveSearchCriteria(filters, semanticText) && !queryParam) return;
    void runSearch({
      query: queryParam,
      overrideFilters: filtersDirty ? filters : null,
      overrideSemantic: filtersDirty ? semanticText : null,
      nextSort: sort,
      recordHistory: false,
    });
  }, [filters, filtersDirty, queryParam, runSearch, semanticText, sort]);

  const chips = useMemo(
    () => buildFilterChips(filters, semanticText),
    [filters, semanticText],
  );

  const hasCriteria = hasActiveSearchCriteria(filters, semanticText);
  const hasKeyword = Boolean(semanticText?.trim());
  const isEmptyState = !loading && !error && !hasCriteria && !queryParam;

  const triggerQuickQuery = (q: string) => {
    setSearchParams({ q });
  };

  return (
    <div className="relative flex h-full min-h-0">
      <div className="flex min-w-0 flex-1 flex-col">
        {/* 1. 可编辑筛选芯片栏 */}
        <section
          aria-label="当前搜索条件"
          className="shrink-0 border-b border-[var(--border)] bg-ink-navy/35 px-6 py-3"
        >
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[11px] uppercase tracking-wider text-moon-muted/75">
              筛选条件
            </span>

            {chips.map((chip) => (
              <span
                key={chip.id}
                data-filter-chip={chip.id}
                className={clsx(
                  "inline-flex items-center gap-1.5 rounded-full border px-3 py-1 text-xs transition-colors",
                  chip.tone === "gold" && "border-gold/45 bg-gold/15 text-gold",
                  chip.tone === "warning" &&
                    "border-amber-400/45 bg-amber-500/15 text-amber-200",
                  chip.tone === "accent" &&
                    "border-sky-400/40 bg-sky-500/15 text-sky-200",
                  chip.tone === "default" &&
                    "border-white/15 bg-white/[0.06] text-moon",
                )}
              >
                <span aria-hidden="true">{chip.icon}</span>
                <span>{chip.label}</span>
                <button
                  type="button"
                  onClick={() => handleRemoveChip(chip)}
                  aria-label={`移除条件 ${chip.label}`}
                  title={`移除「${chip.label}」`}
                  className="ml-0.5 rounded-full px-1 text-[11px] opacity-70 transition-opacity hover:bg-white/10 hover:opacity-100"
                >
                  ×
                </button>
              </span>
            ))}

            {/* 快捷补充条件按钮 */}
            <div className="ml-auto flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={handleToggleFavoriteFilter}
                aria-pressed={Boolean(filters.is_favorite)}
                className={clsx(
                  "rounded-full border px-2.5 py-1 text-[11px] transition-colors",
                  filters.is_favorite
                    ? "border-gold/50 bg-gold/20 text-gold"
                    : "border-[var(--border)] text-moon-muted hover:border-gold/40 hover:text-moon",
                )}
              >
                ★ 仅收藏
              </button>
              <button
                type="button"
                onClick={() => handleToggleOrientation("landscape")}
                aria-pressed={filters.orientation === "landscape"}
                className={clsx(
                  "rounded-full border px-2.5 py-1 text-[11px] transition-colors",
                  filters.orientation === "landscape"
                    ? "border-gold/50 bg-gold/20 text-gold"
                    : "border-[var(--border)] text-moon-muted hover:border-gold/40 hover:text-moon",
                )}
              >
                ▭ 横向
              </button>
              <button
                type="button"
                onClick={() => handleToggleOrientation("portrait")}
                aria-pressed={filters.orientation === "portrait"}
                className={clsx(
                  "rounded-full border px-2.5 py-1 text-[11px] transition-colors",
                  filters.orientation === "portrait"
                    ? "border-gold/50 bg-gold/20 text-gold"
                    : "border-[var(--border)] text-moon-muted hover:border-gold/40 hover:text-moon",
                )}
              >
                ▯ 竖向
              </button>
              {(hasCriteria || queryParam) && (
                <button
                  type="button"
                  onClick={handleClearAll}
                  className="rounded-full border border-[var(--border)] px-2.5 py-1 text-[11px] text-moon-muted transition-colors hover:border-red-400/40 hover:text-red-200"
                >
                  清空
                </button>
              )}
            </div>
          </div>

          {/* 未绑定亲属称谓一键引导 */}
          {unresolvedAliases.length > 0 && (
            <div className="mt-2.5 flex flex-wrap items-center gap-2 rounded-lg border border-gold/35 bg-gold/10 px-3 py-2 text-xs text-moon">
              {unresolvedAliases.map((alias) => (
                <div key={alias} className="flex flex-wrap items-center gap-2">
                  <span className="text-gold">
                    ◌ 指定「{alias}」对应哪位人物？
                  </span>
                  {peopleList.length > 0 ? (
                    <>
                      <select
                        value={aliasSelections[alias] ?? ""}
                        onChange={(e) =>
                          setAliasSelections((prev) => ({
                            ...prev,
                            [alias]: e.target.value,
                          }))
                        }
                        aria-label={`选择「${alias}」对应的人物`}
                        className="rounded border border-gold/35 bg-ink px-2 py-1 text-xs text-moon focus:border-gold focus:outline-none"
                      >
                        <option value="">选择库中人物…</option>
                        {peopleList.map((p) => (
                          <option key={p.id} value={String(p.id)}>
                            {p.display_name}（{p.photo_count} 张）
                          </option>
                        ))}
                      </select>
                      <button
                        type="button"
                        disabled={bindingAlias === alias}
                        onClick={() => void handleBindAlias(alias)}
                        className="rounded-full bg-gold px-3 py-1 text-[11px] font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:opacity-40"
                      >
                        {bindingAlias === alias ? "绑定中…" : "绑定并重搜"}
                      </button>
                    </>
                  ) : (
                    <span className="text-moon-muted">
                      请先在「人物」页完成人脸识别并命名人物，即可绑定称谓
                    </span>
                  )}
                </div>
              ))}
            </div>
          )}

          {/* 语义检索通道状态提示（模型未就绪 / 损坏 / 部分索引 / 低置信度降级 / 异常降级） */}
          {semanticStatusInfo?.banner && !dismissSemanticBanner && (
            <div
              role={response?.semantic_low_confidence ? "status" : undefined}
              data-semantic-low-confidence={response?.semantic_low_confidence ? "true" : "false"}
              className={clsx(
                "mt-2.5 flex items-center justify-between gap-3 rounded-lg border px-3 py-1.5 text-xs",
                semanticStatusInfo.pillTone === "red"
                  ? "border-red-400/35 bg-red-500/10 text-red-200"
                  : semanticStatusInfo.pillTone === "amber"
                    ? "border-amber-400/35 bg-amber-500/12 text-amber-100"
                    : "border-sky-400/25 bg-sky-500/10 text-sky-100/90",
              )}
            >
              <span>✦ {semanticStatusInfo.banner}</span>
              <button
                type="button"
                onClick={() => setDismissSemanticBanner(true)}
                aria-label="关闭语义提示"
                className="shrink-0 opacity-70 hover:opacity-100"
              >
                ✕
              </button>
            </div>
          )}

          {/* 搜索页语义索引状态卡（离线模型未就绪时温和提示，不报错） */}
          <div className="mt-2.5">
            <SemanticIndexCard
              variant="compact"
              onIndexComplete={handleSemanticIndexComplete}
            />
          </div>
        </section>

        {/* 2. 结果工具栏（计数 + 网格/时间轴切换 + 排序） */}
        {!isEmptyState && (
          <div className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-[var(--border)] bg-ink/50 px-6 py-2.5">
            <div className="flex items-center gap-3 text-xs text-moon-muted">
              {loading ? (
                <span>正在检索记忆…</span>
              ) : response ? (
                <>
                  <span>
                    找到{" "}
                    <span className="font-mono text-sm font-medium text-gold">
                      {liveHits.length}
                    </span>{" "}
                    张记忆
                  </span>
                  <span className="font-mono text-[11px] text-moon-muted/70">
                    · {response.elapsed_ms} ms
                  </span>
                  <span
                    className="rounded border border-[var(--border)] px-1.5 py-0.5 font-mono text-[10px] text-moon-muted/70"
                    title={
                      response.fts_enabled
                        ? "已启用 SQLite FTS5 trigram 全文检索"
                        : "当前使用 SQL LIKE 降级检索"
                    }
                  >
                    {response.fts_enabled ? "FTS5" : "LIKE"}
                  </span>
                  {semanticStatusInfo?.pill && (
                    <span
                      className={clsx(
                        "rounded border px-1.5 py-0.5 font-mono text-[10px]",
                        semanticStatusInfo.pillTone === "emerald" &&
                          "border-emerald-400/40 bg-emerald-500/10 text-emerald-200",
                        semanticStatusInfo.pillTone === "gold" &&
                          "border-gold/40 bg-gold/10 text-gold",
                        semanticStatusInfo.pillTone === "amber" &&
                          "border-amber-400/40 bg-amber-500/10 text-amber-200",
                        semanticStatusInfo.pillTone === "red" &&
                          "border-red-400/40 bg-red-500/10 text-red-200",
                        semanticStatusInfo.pillTone === "muted" &&
                          "border-[var(--border)] text-moon-muted/70",
                      )}
                    >
                      {semanticStatusInfo.pill}
                    </span>
                  )}
                </>
              ) : null}
            </div>

            <div className="flex items-center gap-3">
              {liveHits.length > 0 && (
                <button
                  type="button"
                  onClick={() => setExportOpen(true)}
                  title="将当前检索命中的照片按分类目录整理导出到文件夹（支持复制或移动）"
                  className="shrink-0 rounded-full border border-gold/45 bg-gold/12 px-3 py-1 text-xs font-medium text-gold transition-colors hover:bg-gold/22"
                >
                  ✦ 整理导出 ({liveHits.length} 张)…
                </button>
              )}
              {/* 排序切换 */}
              <div className="flex items-center gap-1 text-xs">
                <span className="text-moon-muted/70">排序</span>
                <select
                  value={sort}
                  onChange={(e) => handleSortChange(e.target.value as SearchSort)}
                  aria-label="搜索结果排序"
                  className="rounded border border-[var(--border)] bg-ink-navy px-2 py-1 text-xs text-moon focus:border-gold/60 focus:outline-none"
                >
                  {hasKeyword && <option value="relevance">相关度优先</option>}
                  <option value="taken_desc">拍摄时间倒序</option>
                  <option value="taken_asc">拍摄时间正序</option>
                </select>
              </div>

              {/* 网格 / 时间轴 视图切换（无胶片视图） */}
              <div
                role="tablist"
                aria-label="搜索结果视图切换"
                className="inline-flex rounded-full border border-[var(--border)] bg-white/[0.03] p-0.5 text-xs"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={viewMode === "grid"}
                  onClick={() => setViewMode("grid")}
                  className={clsx(
                    "rounded-full px-3 py-1 transition-colors",
                    viewMode === "grid"
                      ? "bg-gold text-ink font-medium"
                      : "text-moon-muted hover:text-moon",
                  )}
                >
                  网格模式
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={viewMode === "timeline"}
                  onClick={() => setViewMode("timeline")}
                  className={clsx(
                    "rounded-full px-3 py-1 transition-colors",
                    viewMode === "timeline"
                      ? "bg-gold text-ink font-medium"
                      : "text-moon-muted hover:text-moon",
                  )}
                >
                  时间轴模式
                </button>
              </div>
            </div>
          </div>
        )}

        {/* 3. 主内容区 */}
        <div className="min-h-0 flex-1 overflow-hidden">
          {error ? (
            <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center">
              <p className="font-serif text-lg text-red-200">搜索请求暂时出错</p>
              <p className="max-w-md text-xs text-moon-muted">{error}</p>
              <p className="text-[11px] text-moon-muted/70">
                你的照片库与文件完全不受影响，可调整条件后重试
              </p>
            </div>
          ) : isEmptyState ? (
            <div className="flex h-full flex-col items-center justify-center gap-5 px-6 text-center">
              <span className="text-4xl opacity-40" aria-hidden="true">
                ⌕
              </span>
              <div>
                <h2 className="font-serif text-xl text-moon">探索你的时间记忆</h2>
                <p className="mt-1 text-xs text-moon-muted">
                  支持自然中文组合检索：时间 · 地点 · 人物 · 相机 · 收藏 · 画面内容（猫 / 火锅 / 海边日落）
                </p>
              </div>

              <div className="flex max-w-xl flex-wrap justify-center gap-2">
                {QUICK_EXAMPLES.map((ex) => (
                  <button
                    key={ex}
                    type="button"
                    onClick={() => triggerQuickQuery(ex)}
                    className="rounded-full border border-[var(--border)] bg-white/[0.04] px-3.5 py-1.5 text-xs text-moon transition-colors hover:border-gold/55 hover:text-gold"
                  >
                    {ex}
                  </button>
                ))}
              </div>

              {suggestions && suggestions.places.length > 0 && (
                <div className="max-w-xl">
                  <p className="mb-2 text-[11px] text-moon-muted/75">按库内真实地点快速搜索</p>
                  <div className="flex flex-wrap justify-center gap-1.5">
                    {suggestions.places.map((pl) => (
                      <button
                        key={pl}
                        type="button"
                        onClick={() => triggerQuickQuery(pl)}
                        className="rounded-full border border-gold/25 bg-gold/[0.07] px-3 py-1 text-xs text-gold/90 transition-colors hover:bg-gold/15"
                      >
                        ◇ {pl}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>
          ) : !loading && response && liveHits.length === 0 ? (
            /* 4. 空结果与逐条件诊断 */
            <div className="flex h-full flex-col items-center justify-center gap-4 overflow-y-auto px-6 py-10 text-center">
              <span className="text-4xl opacity-40" aria-hidden="true">
                🎞
              </span>
              <div>
                <p className="font-serif text-lg text-moon">
                  未找到同时满足全部条件的照片
                </p>
                {response.facet_counts.length > 0 && (
                  <p className="mt-1.5 text-xs text-moon-muted">
                    {response.facet_counts
                      .map((f) => `${f.label} 有 ${f.individual_count} 张`)
                      .join(" · ")}
                  </p>
                )}
              </div>

              {response.relax_hints.length > 0 && (
                <div className="mt-1 flex max-w-xl flex-col gap-2">
                  {response.relax_hints.map((hint) => {
                    const isUnknownPlace =
                      hint.kind === "place" &&
                      filters.places.some(
                        (p) => p.term === hint.key && !p.known_in_library,
                      );
                    return (
                      <div
                        key={`${hint.kind}:${hint.key}`}
                        className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-[var(--border)] bg-white/[0.03] px-4 py-2.5 text-left text-xs"
                      >
                        <span className="text-moon-muted">{hint.suggestion}</span>
                        <div className="flex shrink-0 items-center gap-2">
                          <button
                            type="button"
                            onClick={() => handleApplyRelaxHint(hint, false)}
                            className="rounded-full border border-gold/45 bg-gold/15 px-3 py-1 text-[11px] text-gold transition-colors hover:bg-gold/25"
                          >
                            移除「{hint.label}」重试
                          </button>
                          {isUnknownPlace && (
                            <button
                              type="button"
                              onClick={() => handleApplyRelaxHint(hint, true)}
                              className="rounded-full border border-sky-400/40 bg-sky-500/15 px-3 py-1 text-[11px] text-sky-200 transition-colors hover:bg-sky-500/25"
                            >
                              改按关键词搜「{hint.key}」
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}

              <button
                type="button"
                onClick={handleClearAll}
                className="mt-2 rounded-full border border-[var(--border)] px-4 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
              >
                清空所有条件重新搜索
              </button>
            </div>
          ) : viewMode === "grid" ? (
            <div className="h-full overflow-y-auto">
              <PhotoGrid
                photos={resultPhotos}
                grouped={false}
                badgeByPhotoId={semanticBadgeByPhotoId}
                onOpen={openPlayer}
              />
            </div>
          ) : (
            /* 时间轴模式：左侧年月快速目录 + 右侧按月分组网格（复用 PhotoGrid grouped & utils/timeline.ts） */
            <div className="flex h-full min-h-0">
              <aside
                aria-label="搜索结果年月目录"
                className="flex w-52 shrink-0 flex-col border-r border-[var(--border)] bg-ink-navy/25"
              >
                <div className="shrink-0 border-b border-[var(--border)] px-4 py-3">
                  <button
                    type="button"
                    onClick={() => setActiveMonthKey(null)}
                    className={clsx(
                      "flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-xs transition-colors",
                      activeMonthKey === null
                        ? "bg-gold/15 font-medium text-gold"
                        : "text-moon-muted hover:bg-white/[0.04] hover:text-moon",
                    )}
                  >
                    <span>全部月份</span>
                    <span className="font-mono tabular-nums">{resultPhotos.length}</span>
                  </button>
                </div>
                <nav className="min-h-0 flex-1 overflow-y-auto px-2.5 py-2.5">
                  {yearSections.map((section, sIdx) => (
                    <div key={section.year ?? "unknown"} className={clsx(sIdx > 0 && "mt-3")}>
                      {section.year !== null && (
                        <div className="mb-1 flex items-center gap-2 px-2">
                          <span className="font-mono text-[10px] tracking-[0.2em] text-gold/75">
                            {section.year}
                          </span>
                          <div className="h-px flex-1 bg-white/10" />
                          <span className="font-mono text-[10px] text-moon-muted/60">
                            {section.totalCount}
                          </span>
                        </div>
                      )}
                      <div className="space-y-0.5">
                        {section.months.map((grp) => {
                          const selected = activeMonthKey === grp.key;
                          return (
                            <button
                              key={grp.key}
                              type="button"
                              onClick={() => setActiveMonthKey(grp.key)}
                              className={clsx(
                                "flex w-full items-center justify-between rounded-md border-l-2 px-2.5 py-1.5 text-left text-xs transition-colors",
                                selected
                                  ? "border-gold bg-gold/10 text-moon font-medium"
                                  : "border-transparent text-moon-muted hover:bg-white/[0.04] hover:text-moon",
                              )}
                            >
                              <span className="truncate">{grp.label}</span>
                              <span className="shrink-0 font-mono text-[11px] tabular-nums opacity-75">
                                {grp.photos.length}
                              </span>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  ))}
                </nav>
              </aside>
              <div className="min-w-0 flex-1 overflow-y-auto">
                <PhotoGrid
                  photos={displayedTimelinePhotos}
                  grouped
                  badgeByPhotoId={semanticBadgeByPhotoId}
                  onOpen={openPlayer}
                />
              </div>
            </div>
          )}
        </div>
      </div>

      {/* 单选搜索结果照片时，右侧展示详情与搜索命中依据 */}
      {selectedHit && (
        <InfoPanel
          photoId={selectedHit.photo.id}
          refreshKey={selectedHit.photo.file_path}
          matchReasons={selectedHit.match_reasons}
        />
      )}

      <OrganizeExportModal
        open={exportOpen}
        source={
          liveHits.length > 0
            ? {
                kind: "photo_ids",
                ids: liveHits.map((h) => h.photo.id),
                preferred_tag_ids: filters.tags.map((t) => t.tag_id),
                context_category: semanticText || queryParam ? "搜索结果" : null,
                context_label: (semanticText || queryParam || "").trim() || null,
              }
            : null
        }
        sourceLabel={`来自智能搜索${queryParam ? `「${queryParam}」` : ""} · 共 ${liveHits.length} 张照片`}
        templateSample={
          semanticText || queryParam
            ? { category: "搜索结果", tag: (semanticText || queryParam).trim() }
            : undefined
        }
        onClose={() => setExportOpen(false)}
      />
    </div>
  );
}
