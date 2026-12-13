import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import clsx from "clsx";
import * as api from "@/services/api";
import { thumbUrl } from "@/services/api";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import { OrganizeExportModal } from "@/components/OrganizeExportModal";
import { PhotoContextMenu, type ContextMenuSection } from "@/components/PhotoContextMenu";
import {
  MergePeopleModal,
  type MergePeopleSession,
} from "@/components/MergePeopleModal";
import { extractErrorMessage } from "@/utils/importFeedback";
import { formatPlaceDateSpan } from "@/utils/places";
import {
  buildPeopleExportSelection,
  detectRenameDuplicateConflict,
  findSelectedPerson,
  formatFaceScanProgress,
  formatMergeSuccessToast,
  getFaceScanError,
  getPersonAvatarFallback,
  getPersonDisplayLabel,
  isFaceScanRunning,
  resolvePeopleEmptyState,
  selectExportablePersonIds,
  shouldShowRenameMergeAction,
  sortPeople,
  summarizePeopleHeader,
  togglePersonSelection,
} from "@/utils/people";
import type {
  FaceScanStatus,
  PersonSummary,
  PhotoSummary,
  RenameDuplicateMatch,
} from "@/types";

const PERSON_PHOTOS_PAGE_SIZE = 200;
const FACE_POLL_INTERVAL_MS = 1500;
const SKELETON_COUNT = 8;

function PersonAvatar({
  person,
  sizeClass,
  fallbackTextClass,
}: {
  person: PersonSummary;
  sizeClass: string;
  fallbackTextClass: string;
}) {
  const thumbCacheRevision = useLibrary((s) => s.thumbCacheRevision);
  const coverSrc = thumbUrl(person.cover_path, thumbCacheRevision);
  const [imgFailed, setImgFailed] = useState(false);

  useEffect(() => {
    setImgFailed(false);
  }, [person.cover_path, thumbCacheRevision]);

  const fallback = getPersonAvatarFallback(person);

  return (
    <div
      className={`relative shrink-0 overflow-hidden rounded-full border border-[var(--border)] bg-black/50 ${sizeClass}`}
    >
      {coverSrc && !imgFailed ? (
        <img
          src={coverSrc}
          alt={person.display_name}
          loading="lazy"
          draggable={false}
          onError={() => setImgFailed(true)}
          className="h-full w-full object-cover transition-transform duration-300 ease-cinema group-hover:scale-[1.04]"
        />
      ) : (
        <div className="flex h-full w-full items-center justify-center bg-gradient-to-br from-ink-navy via-ink to-black">
          <span
            className={
              fallback.isInitial
                ? `font-serif text-gold/85 ${fallbackTextClass}`
                : `text-moon-muted/55 ${fallbackTextClass}`
            }
            aria-hidden="true"
          >
            {fallback.text}
          </span>
        </div>
      )}
    </div>
  );
}

function PeopleSkeletonGrid() {
  return (
    <div
      aria-label="人物加载中"
      className="grid grid-cols-[repeat(auto-fill,minmax(176px,1fr))] gap-5"
    >
      {Array.from({ length: SKELETON_COUNT }).map((_, idx) => (
        <div
          key={idx}
          className="flex animate-pulse flex-col items-center rounded-xl border border-[var(--border)] bg-white/[0.04] px-4 py-5"
        >
          <div className="h-24 w-24 rounded-full bg-white/[0.08]" />
          <div className="mt-4 h-4 w-24 rounded bg-white/[0.08]" />
          <div className="mt-2 h-3 w-12 rounded bg-white/[0.05]" />
        </div>
      ))}
    </div>
  );
}

function PersonCard({
  person,
  checked,
  editing,
  canMerge,
  savingRename,
  renameError,
  renameDuplicate,
  onToggleCheck,
  onSelect,
  onStartRename,
  onStartMerge,
  onStartMergeToTarget,
  onContextMenu,
  onCancelRename,
  onCommitRename,
}: {
  person: PersonSummary;
  checked: boolean;
  editing: boolean;
  canMerge: boolean;
  savingRename: boolean;
  renameError: string | null;
  renameDuplicate: RenameDuplicateMatch | null;
  onToggleCheck: (personId: number) => void;
  onSelect: (personId: number) => void;
  onStartRename: (person: PersonSummary) => void;
  onStartMerge: (person: PersonSummary) => void;
  onStartMergeToTarget: (source: PersonSummary, target: PersonSummary) => void;
  onContextMenu: (e: MouseEvent<HTMLDivElement>, person: PersonSummary) => void;
  onCancelRename: () => void;
  onCommitRename: (personId: number, nextName: string) => Promise<void>;
}) {
  const [draft, setDraft] = useState(person.is_named ? (person.name ?? "") : "");
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (editing) {
      setDraft(person.is_named ? (person.name ?? "") : "");
      requestAnimationFrame(() => {
        inputRef.current?.focus();
        inputRef.current?.select();
      });
    }
  }, [editing, person.is_named, person.name]);

  const handleCardActivate = (e?: MouseEvent<HTMLDivElement>) => {
    if (editing) return;
    if (e && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      onToggleCheck(person.id);
      return;
    }
    onSelect(person.id);
  };

  return (
    <div
      role="button"
      tabIndex={0}
      aria-label={`${person.display_name}，共 ${person.photo_count} 张照片，${person.face_count} 张脸`}
      onClick={(e) => handleCardActivate(e)}
      onContextMenu={(e) => {
        if (editing) return;
        e.preventDefault();
        onContextMenu(e, person);
      }}
      onKeyDown={(e) => {
        if (editing) return;
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          handleCardActivate();
        }
      }}
      className={clsx(
        "group relative flex cursor-pointer flex-col items-center rounded-xl border px-4 py-5 text-center transition-all duration-200 ease-cinema focus:outline-none focus:ring-2 focus:ring-gold/60",
        checked
          ? "border-gold/75 bg-gold/12 shadow-[0_0_0_1px_rgba(212,175,122,0.25),0_14px_36px_rgba(0,0,0,0.4)]"
          : "border-[var(--border)] bg-white/[0.04] hover:border-gold/50 hover:bg-white/[0.07] hover:shadow-[0_14px_36px_rgba(0,0,0,0.4)]",
      )}
    >
      {!editing && (
        <>
          <label
            onClick={(e) => e.stopPropagation()}
            onKeyDown={(e) => e.stopPropagation()}
            title={
              checked
                ? `取消选择「${person.display_name}」`
                : `勾选「${person.display_name}」（可 Ctrl/⌘ 点击多选合并或整理导出）`
            }
            className={clsx(
              "absolute left-2.5 top-2.5 z-10 flex h-6 w-6 cursor-pointer items-center justify-center rounded-md border backdrop-blur-sm transition-all",
              checked
                ? "border-gold/80 bg-ink/90 opacity-100"
                : "border-[var(--border)] bg-ink/75 opacity-80 hover:border-gold/60 hover:opacity-100",
            )}
          >
            <input
              type="checkbox"
              checked={checked}
              onChange={() => onToggleCheck(person.id)}
              aria-label={`选择人物 ${person.display_name}`}
              className="h-3.5 w-3.5 cursor-pointer accent-[#d4af7a]"
            />
          </label>
          <div className="absolute right-2.5 top-2.5 z-10 flex items-center gap-1 opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100">
            {canMerge && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onStartMerge(person);
                }}
                title={`把「${person.display_name}」合并到其他人物`}
                className="rounded-full border border-[var(--border)] bg-ink/85 px-2 py-0.5 text-[11px] text-moon-muted backdrop-blur-sm transition-colors hover:border-gold/50 hover:text-gold"
              >
                合并到…
              </button>
            )}
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                onStartRename(person);
              }}
              className="rounded-full border border-[var(--border)] bg-ink/85 px-2 py-0.5 text-[11px] text-moon-muted backdrop-blur-sm transition-colors hover:border-gold/50 hover:text-gold"
            >
              重命名
            </button>
          </div>
        </>
      )}

      <PersonAvatar
        person={person}
        sizeClass="h-24 w-24"
        fallbackTextClass="text-3xl"
      />

      <div className="mt-3.5 w-full">
        {editing ? (
          <div
            onClick={(e) => e.stopPropagation()}
            onKeyDown={(e) => e.stopPropagation()}
            className="space-y-1.5"
          >
            <input
              ref={inputRef}
              type="text"
              value={draft}
              disabled={savingRename}
              maxLength={40}
              placeholder="输入姓名，留空清除"
              aria-label={`重命名 ${person.display_name}`}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void onCommitRename(person.id, draft);
                } else if (e.key === "Escape") {
                  e.preventDefault();
                  onCancelRename();
                }
              }}
              className="w-full rounded-md border border-gold/60 bg-ink px-2.5 py-1 text-center text-sm text-moon placeholder:text-moon-muted/50 focus:outline-none focus:ring-1 focus:ring-gold"
            />
            <div className="flex items-center justify-center gap-2 text-[10px] text-moon-muted">
              <span>Enter 保存</span>
              <span>·</span>
              <button
                type="button"
                disabled={savingRename}
                onClick={onCancelRename}
                className="text-moon-muted transition-colors hover:text-moon"
              >
                Esc 取消
              </button>
            </div>
            {renameError && (
              <div className="space-y-1.5">
                <p className="break-words text-[11px] leading-snug text-red-200">
                  {renameError}
                </p>
                {shouldShowRenameMergeAction(renameDuplicate) && (
                  <button
                    type="button"
                    disabled={savingRename}
                    onClick={() =>
                      onStartMergeToTarget(person, renameDuplicate.targetPerson)
                    }
                    className="w-full rounded-md border border-gold/55 bg-gold/15 px-2.5 py-1 text-[11px] font-medium text-gold transition-colors hover:bg-gold/25 disabled:opacity-45"
                  >
                    合并到「{renameDuplicate.conflictName}」
                  </button>
                )}
              </div>
            )}
          </div>
        ) : (
          <>
            <h3
              className="truncate font-serif text-base tracking-wide text-moon transition-colors group-hover:text-gold"
              title={person.display_name}
            >
              {person.display_name}
            </h3>
            <p className="mt-1 font-mono text-xs tabular-nums text-moon-muted">
              {person.photo_count} 张 · {person.face_count} 张脸
            </p>
          </>
        )}
      </div>
    </div>
  );
}

/** 「人物」页面：人脸扫描进度控制、人物网格、行内重命名与按人物浏览照片 */
export function PeoplePage() {
  const photos = useLibrary((s) => s.photos);
  const loadTags = useLibrary((s) => s.loadTags);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);

  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const detailScrollRef = useRef<HTMLDivElement>(null);

  const personParam = searchParams.get("person");
  const selectedPersonId = useMemo(() => {
    if (!personParam) return null;
    const n = Number(personParam);
    return Number.isInteger(n) && n > 0 ? n : null;
  }, [personParam]);

  const [scanStatus, setScanStatus] = useState<FaceScanStatus | null>(null);
  const [people, setPeople] = useState<PersonSummary[]>([]);
  const [initialLoading, setInitialLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [startingScan, setStartingScan] = useState(false);
  const [cancellingScan, setCancellingScan] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [peopleRevision, setPeopleRevision] = useState(0);

  // 行内重命名状态（网格卡片与详情顶栏共用）
  const [renamingId, setRenamingId] = useState<number | null>(null);
  const [savingRename, setSavingRename] = useState(false);
  const [renameError, setRenameError] = useState<string | null>(null);
  const [detailRenameDraft, setDetailRenameDraft] = useState("");
  const detailRenameInputRef = useRef<HTMLInputElement>(null);

  // 人物详情照片状态
  const [fetchedSelectedPerson, setFetchedSelectedPerson] =
    useState<PersonSummary | null>(null);
  const [personPhotos, setPersonPhotos] = useState<PhotoSummary[]>([]);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailLoadingMore, setDetailLoadingMore] = useState(false);
  const [detailHasMore, setDetailHasMore] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [exportOpen, setExportOpen] = useState(false);

  // 列表层多选状态（用于多选合并与批量整理导出）
  const [checkedPersonIds, setCheckedPersonIds] = useState<number[]>([]);
  const [batchExportOpen, setBatchExportOpen] = useState(false);

  // 人物卡右键菜单状态
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    person: PersonSummary;
  } | null>(null);

  // 人物合并弹窗状态
  const [mergeSession, setMergeSession] = useState<MergePeopleSession | null>(null);
  const [merging, setMerging] = useState(false);
  const [mergeProgressText, setMergeProgressText] = useState<string | null>(null);
  const [mergeError, setMergeError] = useState<string | null>(null);

  const refreshPeople = useCallback(async (): Promise<PersonSummary[]> => {
    const list = await api.listPeople();
    const sorted = sortPeople(list);
    setPeople(sorted);
    setPeopleRevision((v) => v + 1);
    return sorted;
  }, []);

  // 初始加载：获取扫描状态与人物列表
  useEffect(() => {
    let alive = true;
    setInitialLoading((prev) => (scanStatus === null ? true : prev));
    setLoadError(null);
    Promise.all([api.getFaceScanStatus(), api.listPeople()])
      .then(([status, list]) => {
        if (!alive) return;
        setScanStatus(status);
        setPeople(sortPeople(list));
      })
      .catch((err) => {
        if (!alive) return;
        setLoadError(extractErrorMessage(err));
      })
      .finally(() => {
        if (alive) setInitialLoading(false);
      });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reloadNonce, photos.length]);

  const scanRunning = isFaceScanRunning(scanStatus);

  // 进度轮询：扫描启动或恢复时每 1.5s 轮询一次 get_face_scan_status，结束后刷新人物列表
  useEffect(() => {
    if (!scanRunning) return;

    let alive = true;
    let inFlight = false;

    const poll = async () => {
      if (!alive || inFlight) return;
      inFlight = true;
      try {
        const nextStatus = await api.getFaceScanStatus();
        if (!alive) return;
        setScanStatus(nextStatus);
        if (!isFaceScanRunning(nextStatus)) {
          setCancellingScan(false);
          try {
            await refreshPeople();
            await loadTags();
          } catch (refreshErr) {
            if (alive) {
              setActionError(extractErrorMessage(refreshErr));
            }
          }
        }
      } catch (err) {
        if (alive) {
          setActionError(extractErrorMessage(err));
        }
      } finally {
        inFlight = false;
      }
    };

    const timerId = window.setInterval(() => {
      void poll();
    }, FACE_POLL_INTERVAL_MS);

    return () => {
      alive = false;
      window.clearInterval(timerId);
    };
  }, [loadTags, refreshPeople, scanRunning]);

  const selectedPerson = useMemo(() => {
    const fromList = findSelectedPerson(people, personParam);
    if (fromList) return fromList;
    if (fetchedSelectedPerson && fetchedSelectedPerson.id === selectedPersonId) {
      return fetchedSelectedPerson;
    }
    return null;
  }, [fetchedSelectedPerson, people, personParam, selectedPersonId]);

  const exportablePersonIds = useMemo(
    () => selectExportablePersonIds(people, false),
    [people],
  );
  const exportableNamedPersonIds = useMemo(
    () => selectExportablePersonIds(people, true),
    [people],
  );
  const allPersonIds = useMemo(() => people.map((p) => p.id), [people]);

  // 人物列表刷新时自动剔除已不存在的已选人物 ID
  useEffect(() => {
    const valid = new Set(allPersonIds);
    setCheckedPersonIds((prev) => {
      const next = prev.filter((id) => valid.has(id));
      return next.length === prev.length ? prev : next;
    });
  }, [allPersonIds]);

  const checkedPersonSet = useMemo(
    () => new Set(checkedPersonIds),
    [checkedPersonIds],
  );
  const checkedPeople = useMemo(() => {
    if (checkedPersonIds.length === 0) return [];
    const byId = new Map(people.map((p) => [p.id, p]));
    const out: PersonSummary[] = [];
    const seen = new Set<number>();
    for (const id of checkedPersonIds) {
      if (seen.has(id)) continue;
      const p = byId.get(id);
      if (!p) continue;
      seen.add(id);
      out.push(p);
    }
    return out;
  }, [checkedPersonIds, people]);

  const allPeopleSelected =
    allPersonIds.length > 0 &&
    allPersonIds.every((id) => checkedPersonSet.has(id));

  const peopleExportSelection = useMemo(
    () => buildPeopleExportSelection(people, checkedPersonIds),
    [people, checkedPersonIds],
  );

  const handleTogglePersonCheck = useCallback((personId: number) => {
    setCheckedPersonIds((prev) => togglePersonSelection(prev, personId));
  }, []);

  const handleToggleSelectAllPeople = useCallback(() => {
    setCheckedPersonIds((prev) => {
      const prevSet = new Set(prev);
      const isAll =
        allPersonIds.length > 0 &&
        allPersonIds.every((id) => prevSet.has(id));
      return isAll ? [] : [...allPersonIds];
    });
  }, [allPersonIds]);

  const handleSelectNamedPeople = useCallback(() => {
    setCheckedPersonIds([...exportableNamedPersonIds]);
  }, [exportableNamedPersonIds]);

  const handleClearPeopleSelection = useCallback(() => {
    setCheckedPersonIds([]);
  }, []);

  const openSingleMerge = useCallback(
    (source: PersonSummary, initialTarget?: PersonSummary | null, originHint?: string) => {
      setContextMenu(null);
      setRenamingId(null);
      setRenameError(null);
      setMergeError(null);
      setMergeProgressText(null);
      setMergeSession({
        mode: "single",
        source,
        initialTargetId: initialTarget?.id ?? null,
        originHint,
      });
    },
    [],
  );

  const openMultiMerge = useCallback(() => {
    if (checkedPeople.length < 2) return;
    setContextMenu(null);
    setRenamingId(null);
    setRenameError(null);
    setMergeError(null);
    setMergeProgressText(null);
    setMergeSession({
      mode: "multi",
      selectedPeople: checkedPeople,
    });
  }, [checkedPeople]);

  const handleStartMergeFromRenameConflict = useCallback(
    (source: PersonSummary, target: PersonSummary) => {
      openSingleMerge(
        source,
        target,
        `目标名称「${getPersonDisplayLabel(target)}」已存在，可直接将两组人物合并为一处。`,
      );
    },
    [openSingleMerge],
  );

  const handleCloseMergeModal = useCallback(() => {
    if (merging) return;
    setMergeSession(null);
    setMergeError(null);
    setMergeProgressText(null);
  }, [merging]);

  const handleConfirmMerge = useCallback(
    async (sources: PersonSummary[], target: PersonSummary) => {
      if (merging || sources.length === 0) return;
      setMerging(true);
      setMergeError(null);
      const targetLabel = getPersonDisplayLabel(target);
      const mergedSources: PersonSummary[] = [];

      try {
        for (let idx = 0; idx < sources.length; idx++) {
          const src = sources[idx];
          const srcLabel = getPersonDisplayLabel(src);
          setMergeProgressText(
            sources.length === 1
              ? `正在把 ${srcLabel} 并入 ${targetLabel}…`
              : `正在合并第 ${idx + 1}/${sources.length} 组（把 ${srcLabel} 并入 ${targetLabel}）…`,
          );
          await api.mergePeople(src.id, target.id);
          mergedSources.push(src);
        }

        setMergeProgressText("正在刷新人物列表与统计…");
        const freshPeople = await refreshPeople();
        await Promise.allSettled([
          api.getFaceScanStatus().then((s) => setScanStatus(s)),
          loadTags(),
        ]);

        const updatedTarget = freshPeople.find((p) => p.id === target.id) ?? null;
        if (updatedTarget) {
          setFetchedSelectedPerson((prev) =>
            prev?.id === updatedTarget.id ? updatedTarget : prev,
          );
        }

        const mergedSourceIds = new Set(mergedSources.map((s) => s.id));
        if (selectedPersonId != null && mergedSourceIds.has(selectedPersonId)) {
          if (updatedTarget) {
            setSearchParams({ person: String(updatedTarget.id) });
          } else {
            setSearchParams({});
          }
        }

        setCheckedPersonIds([]);
        setMergeSession(null);
        setMergeProgressText(null);

        const finalName = updatedTarget
          ? getPersonDisplayLabel(updatedTarget)
          : target.is_named && target.name?.trim()
            ? target.name.trim()
            : sources.find((s) => s.is_named && s.name?.trim())?.name?.trim() ??
              targetLabel;
        const finalPhotoCount =
          updatedTarget?.photo_count ??
          target.photo_count + sources.reduce((sum, s) => sum + s.photo_count, 0);

        setOpFeedback({
          kind: "success",
          text: formatMergeSuccessToast(mergedSources, finalName, finalPhotoCount),
        });
      } catch (err) {
        const rawMsg = extractErrorMessage(err);
        const partialNote =
          mergedSources.length > 0
            ? `（已合并 ${mergedSources.map(getPersonDisplayLabel).join("、")}，后续合并中止）`
            : "";
        const fullMsg = `${rawMsg}${partialNote}`;
        setMergeError(fullMsg);
        setMergeProgressText(null);
        setOpFeedback({ kind: "error", text: fullMsg });

        // 即使部分失败也刷新列表与统计，避免界面残留已消失的源人物
        await Promise.allSettled([
          refreshPeople(),
          api.getFaceScanStatus().then((s) => setScanStatus(s)),
          loadTags(),
        ]);
      } finally {
        setMerging(false);
      }
    },
    [loadTags, merging, refreshPeople, selectedPersonId, setOpFeedback, setSearchParams],
  );

  const activeRenameDuplicate = useMemo(() => {
    if (renamingId == null || !renameError) return null;
    return detectRenameDuplicateConflict(renameError, people, renamingId);
  }, [people, renameError, renamingId]);

  const handlePersonContextMenu = useCallback(
    (e: MouseEvent<HTMLDivElement>, person: PersonSummary) => {
      setContextMenu({ x: e.clientX, y: e.clientY, person });
    },
    [],
  );

  // 直接打开 ?person=ID 时，如果列表里还没找到，单独拉一次 get_person
  useEffect(() => {
    if (selectedPersonId == null) {
      setFetchedSelectedPerson(null);
      return;
    }
    if (people.some((p) => p.id === selectedPersonId)) {
      setFetchedSelectedPerson(null);
      return;
    }
    let alive = true;
    api
      .getPerson(selectedPersonId)
      .then((p) => {
        if (alive) setFetchedSelectedPerson(p);
      })
      .catch((err) => {
        if (alive) setDetailError(extractErrorMessage(err));
      });
    return () => {
      alive = false;
    };
  }, [people, selectedPersonId]);

  // 加载当前选中人物的照片（先取 200 张）
  useEffect(() => {
    if (selectedPersonId == null) {
      setPersonPhotos([]);
      setDetailLoading(false);
      setDetailHasMore(false);
      setDetailError(null);
      return;
    }
    let alive = true;
    setDetailLoading(true);
    setDetailError(null);
    api
      .photosByPerson(selectedPersonId, 0, PERSON_PHOTOS_PAGE_SIZE)
      .then((list) => {
        if (!alive) return;
        setPersonPhotos(list);
        setDetailHasMore(list.length === PERSON_PHOTOS_PAGE_SIZE);
      })
      .catch((err) => {
        if (!alive) return;
        const msg = extractErrorMessage(err);
        setPersonPhotos([]);
        setDetailHasMore(false);
        setDetailError(msg);
        setOpFeedback({ kind: "error", text: msg });
      })
      .finally(() => {
        if (alive) setDetailLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [selectedPersonId, photos.length, peopleRevision, setOpFeedback]);

  useEffect(() => {
    if (detailScrollRef.current) {
      detailScrollRef.current.scrollTop = 0;
    }
  }, [selectedPersonId]);

  const handleLoadMore = useCallback(async () => {
    if (selectedPersonId == null || detailLoadingMore || !detailHasMore) return;
    setDetailLoadingMore(true);
    try {
      const next = await api.photosByPerson(
        selectedPersonId,
        personPhotos.length,
        PERSON_PHOTOS_PAGE_SIZE,
      );
      setPersonPhotos((prev) => {
        const seen = new Set(prev.map((p) => p.id));
        const merged = [...prev];
        for (const item of next) {
          if (!seen.has(item.id)) merged.push(item);
        }
        return merged;
      });
      setDetailHasMore(next.length === PERSON_PHOTOS_PAGE_SIZE);
    } catch (err) {
      setOpFeedback({ kind: "error", text: extractErrorMessage(err) });
    } finally {
      setDetailLoadingMore(false);
    }
  }, [detailHasMore, detailLoadingMore, personPhotos.length, selectedPersonId, setOpFeedback]);

  const handleStartScan = useCallback(async () => {
    if (startingScan || scanRunning) return;
    setStartingScan(true);
    setActionError(null);
    setCancellingScan(false);
    try {
      const nextStatus = await api.startFaceScan();
      setScanStatus(nextStatus);
    } catch (err) {
      const msg = extractErrorMessage(err);
      setActionError(msg);
      setOpFeedback({ kind: "error", text: msg });
    } finally {
      setStartingScan(false);
    }
  }, [scanRunning, setOpFeedback, startingScan]);

  const handleCancelScan = useCallback(async () => {
    if (cancellingScan) return;
    setCancellingScan(true);
    setActionError(null);
    try {
      await api.cancelFaceScan();
    } catch (err) {
      setCancellingScan(false);
      const msg = extractErrorMessage(err);
      setActionError(msg);
      setOpFeedback({ kind: "error", text: msg });
    }
  }, [cancellingScan, setOpFeedback]);

  const handleStartRename = useCallback((person: PersonSummary) => {
    setRenamingId(person.id);
    setRenameError(null);
    setDetailRenameDraft(person.is_named ? (person.name ?? "") : "");
    requestAnimationFrame(() => {
      detailRenameInputRef.current?.focus();
      detailRenameInputRef.current?.select();
    });
  }, []);

  const handleCancelRename = useCallback(() => {
    setRenamingId(null);
    setRenameError(null);
  }, []);

  const handleCommitRename = useCallback(
    async (personId: number, nextName: string) => {
      if (savingRename) return;
      setSavingRename(true);
      setRenameError(null);
      try {
        const updated = await api.renamePerson(personId, nextName);
        if (updated) {
          setFetchedSelectedPerson((prev) => (prev?.id === personId ? updated : prev));
        }
        await refreshPeople();
        await loadTags().catch(() => {
          // 标签同步失败不阻断重命名成功反馈
        });
        setRenamingId(null);
        const trimmed = nextName.trim();
        setOpFeedback({
          kind: "success",
          text: trimmed ? `已将人物命名为「${trimmed}」` : "已清除人物名称",
        });
      } catch (err) {
        const msg = extractErrorMessage(err);
        setRenameError(msg);
        setOpFeedback({ kind: "error", text: msg });
      } finally {
        setSavingRename(false);
      }
    },
    [loadTags, refreshPeople, savingRename, setOpFeedback],
  );

  // 与全局照片 store 即时同步收藏、路径与缩略图状态
  const livePhotoById = useMemo(() => new Map(photos.map((p) => [p.id, p])), [photos]);
  const livePersonPhotos = useMemo(
    () => personPhotos.map((p) => livePhotoById.get(p.id) ?? p),
    [livePhotoById, personPhotos],
  );

  const openPerson = useCallback(
    (personId: number) => {
      setRenamingId(null);
      setRenameError(null);
      setSearchParams({ person: String(personId) });
    },
    [setSearchParams],
  );

  const backToPeople = useCallback(() => {
    setRenamingId(null);
    setRenameError(null);
    setSearchParams({});
  }, [setSearchParams]);

  const openPlayer = useCallback(
    (photo: PhotoSummary) => navigate(`/player/${photo.id}`),
    [navigate],
  );

  // 详情模式：展示某个人物的照片网格
  if (selectedPersonId != null) {
    const isDetailEditing = renamingId === selectedPersonId;
    const dateSpan = selectedPerson
      ? formatPlaceDateSpan(
          selectedPerson.earliest_taken_at,
          selectedPerson.latest_taken_at,
        )
      : null;

    return (
      <div className="flex h-full min-h-0 flex-col">
        <header className="flex shrink-0 flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] bg-ink/60 px-6 py-4 backdrop-blur-sm">
          <div className="flex min-w-0 items-center gap-4">
            <button
              type="button"
              onClick={backToPeople}
              className="shrink-0 rounded-full border border-[var(--border)] px-3 py-1.5 text-xs text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
            >
              ← 返回人物列表
            </button>

            {selectedPerson && (
              <PersonAvatar
                person={selectedPerson}
                sizeClass="h-11 w-11"
                fallbackTextClass="text-lg"
              />
            )}

            <div className="min-w-0">
              {isDetailEditing && selectedPerson ? (
                <div className="space-y-1">
                  <div className="flex items-center gap-2">
                    <input
                      ref={detailRenameInputRef}
                      type="text"
                      value={detailRenameDraft}
                      disabled={savingRename}
                      maxLength={40}
                      placeholder="输入姓名，留空清除"
                      aria-label={`重命名 ${selectedPerson.display_name}`}
                      onChange={(e) => setDetailRenameDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          void handleCommitRename(selectedPerson.id, detailRenameDraft);
                        } else if (e.key === "Escape") {
                          e.preventDefault();
                          handleCancelRename();
                        }
                      }}
                      className="w-48 rounded-md border border-gold/60 bg-ink px-2.5 py-1 text-sm text-moon placeholder:text-moon-muted/50 focus:outline-none focus:ring-1 focus:ring-gold"
                    />
                    <button
                      type="button"
                      disabled={savingRename}
                      onClick={() =>
                        void handleCommitRename(selectedPerson.id, detailRenameDraft)
                      }
                      className="rounded-full bg-gold px-3 py-1 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:opacity-45"
                    >
                      保存
                    </button>
                    <button
                      type="button"
                      disabled={savingRename}
                      onClick={handleCancelRename}
                      className="rounded-full border border-[var(--border)] px-2.5 py-1 text-xs text-moon-muted transition-colors hover:text-moon"
                    >
                      取消
                    </button>
                  </div>
                  {renameError && (
                    <div className="flex flex-wrap items-center gap-2">
                      <p className="text-xs text-red-200">{renameError}</p>
                      {shouldShowRenameMergeAction(activeRenameDuplicate) && (
                        <button
                          type="button"
                          disabled={savingRename}
                          onClick={() =>
                            handleStartMergeFromRenameConflict(
                              selectedPerson,
                              activeRenameDuplicate.targetPerson,
                            )
                          }
                          className="rounded-full border border-gold/55 bg-gold/15 px-2.5 py-0.5 text-[11px] font-medium text-gold transition-colors hover:bg-gold/25 disabled:opacity-45"
                        >
                          合并到「{activeRenameDuplicate.conflictName}」
                        </button>
                      )}
                    </div>
                  )}
                </div>
              ) : (
                <div className="flex flex-wrap items-center gap-2.5">
                  <h2 className="truncate font-serif text-2xl tracking-wide text-moon">
                    {selectedPerson ? selectedPerson.display_name : "人物照片"}
                  </h2>
                  {selectedPerson && (
                    <>
                      <button
                        type="button"
                        onClick={() => handleStartRename(selectedPerson)}
                        className="shrink-0 rounded-full border border-[var(--border)] px-2.5 py-0.5 text-[11px] text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
                      >
                        重命名
                      </button>
                      {people.length >= 2 && (
                        <button
                          type="button"
                          onClick={() => openSingleMerge(selectedPerson)}
                          className="shrink-0 rounded-full border border-[var(--border)] px-2.5 py-0.5 text-[11px] text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
                        >
                          合并到…
                        </button>
                      )}
                    </>
                  )}
                </div>
              )}

              <p className="mt-1 text-xs text-moon-muted">
                共{" "}
                <span className="font-mono text-gold">
                  {selectedPerson ? selectedPerson.photo_count : livePersonPhotos.length}
                </span>{" "}
                张照片
                {selectedPerson && (
                  <>
                    {" "}
                    · <span className="font-mono text-gold">{selectedPerson.face_count}</span> 张脸
                  </>
                )}
                {dateSpan && ` · ${dateSpan}`}
              </p>
            </div>
          </div>

          {(selectedPerson?.photo_count ?? livePersonPhotos.length) > 0 && (
            <button
              type="button"
              onClick={() => setExportOpen(true)}
              className="shrink-0 rounded-full border border-gold/45 bg-gold/12 px-3.5 py-1.5 text-xs font-medium text-gold transition-colors hover:bg-gold/22"
            >
              ✦ 整理导出…
            </button>
          )}
        </header>

        <div ref={detailScrollRef} className="min-h-0 flex-1 overflow-y-auto">
          {detailLoading && livePersonPhotos.length === 0 ? (
            <div className="flex h-full items-center justify-center text-xs text-moon-muted">
              正在加载该人物的照片…
            </div>
          ) : detailError && livePersonPhotos.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center text-moon-muted">
              <p className="max-w-lg whitespace-pre-wrap break-words text-xs text-red-200">
                {detailError}
              </p>
              <button
                type="button"
                onClick={() => setPeopleRevision((v) => v + 1)}
                className="rounded-full border border-gold/40 bg-gold/10 px-4 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20"
              >
                重试
              </button>
            </div>
          ) : livePersonPhotos.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-3 text-moon-muted">
              <span className="text-3xl opacity-40" aria-hidden="true">
                ◌
              </span>
              <p className="font-serif text-lg text-moon">该人物暂无关联照片</p>
              <button
                type="button"
                onClick={backToPeople}
                className="mt-1 rounded-full border border-gold/40 bg-gold/10 px-4 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20"
              >
                返回人物列表
              </button>
            </div>
          ) : (
            <>
              <PhotoGrid photos={livePersonPhotos} grouped onOpen={openPlayer} />
              {detailHasMore && (
                <div className="flex justify-center pb-8 pt-2">
                  <button
                    type="button"
                    disabled={detailLoadingMore}
                    onClick={() => void handleLoadMore()}
                    className="rounded-full border border-gold/40 bg-gold/10 px-5 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20 disabled:opacity-45"
                  >
                    {detailLoadingMore ? "加载中…" : "加载更多"}
                  </button>
                </div>
              )}
            </>
          )}
        </div>

        <OrganizeExportModal
          open={exportOpen}
          source={{ kind: "person_id", person_id: selectedPersonId }}
          sourceLabel={`来自人物「${selectedPerson ? selectedPerson.display_name : `人物#${selectedPersonId}`}」 · 共 ${selectedPerson ? selectedPerson.photo_count : livePersonPhotos.length} 张照片`}
          templateSample={{
            category: "人物",
            tag: selectedPerson ? selectedPerson.display_name : `人物#${selectedPersonId}`,
            person: selectedPerson ? selectedPerson.display_name : `人物#${selectedPersonId}`,
          }}
          selectedCategories={["人物"]}
          selectedItemCount={1}
          onClose={() => setExportOpen(false)}
        />

        <MergePeopleModal
          session={mergeSession}
          allPeople={people}
          busy={merging}
          progressText={mergeProgressText}
          errorText={mergeError}
          onCancel={handleCloseMergeModal}
          onConfirm={handleConfirmMerge}
        />
      </div>
    );
  }

  // 总览模式：人物网格与扫描控制
  const { personCount, facePhotoCount } = summarizePeopleHeader(people);
  const progressInfo = formatFaceScanProgress(scanStatus);
  const scanError = getFaceScanError(scanStatus);
  const emptyState = resolvePeopleEmptyState(scanStatus, people.length);
  const combinedError = actionError ?? scanError;

  const contextMenuSections: ContextMenuSection[] = contextMenu
    ? [
        {
          id: "primary",
          items: [
            {
              id: "open",
              label: "查看照片",
              onSelect: () => openPerson(contextMenu.person.id),
            },
            {
              id: "rename",
              label: "重命名",
              onSelect: () => handleStartRename(contextMenu.person),
            },
            {
              id: "merge",
              label: "合并到…",
              disabled: people.length < 2,
              onSelect: () => openSingleMerge(contextMenu.person),
            },
          ],
        },
        {
          id: "selection",
          items: [
            {
              id: "toggle-select",
              label: checkedPersonSet.has(contextMenu.person.id)
                ? "取消勾选此人物"
                : "勾选此人物（多选合并/导出）",
              onSelect: () => handleTogglePersonCheck(contextMenu.person.id),
            },
          ],
        },
      ]
    : [];

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] bg-ink/60 px-6 py-4 backdrop-blur-sm">
        <div>
          <h2 className="font-serif text-2xl tracking-wide text-moon">人物</h2>
          <p className="mt-1 text-xs text-moon-muted">
            共 <span className="font-mono text-gold">{personCount}</span> 人 /{" "}
            <span className="font-mono text-gold">{facePhotoCount}</span> 张含人脸照片
            {!scanRunning &&
              scanStatus?.progress.phase === "cancelled" &&
              " · 扫描已取消（已识别结果已保留）"}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-3">
          {exportablePersonIds.length > 0 && (
            <button
              type="button"
              onClick={handleToggleSelectAllPeople}
              className={clsx(
                "shrink-0 rounded-full border px-3.5 py-1.5 text-xs transition-colors",
                allPeopleSelected
                  ? "border-gold/55 bg-gold/15 text-gold hover:bg-gold/25"
                  : "border-[var(--border)] bg-white/[0.03] text-moon-muted hover:border-gold/45 hover:text-gold",
              )}
            >
              {allPeopleSelected ? "取消全选人物" : "全选人物"}
            </button>
          )}
          {scanRunning && progressInfo ? (
            <>
              <div className="flex min-w-[200px] flex-col gap-1.5 rounded-lg border border-[var(--border)] bg-white/[0.04] px-3 py-1.5">
                <div className="flex items-center justify-between gap-3 text-xs text-moon">
                  <span className="flex items-center gap-2">
                    <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-gold" />
                    <span>{progressInfo.label}</span>
                  </span>
                  {progressInfo.percent != null && (
                    <span className="font-mono text-[11px] tabular-nums text-gold">
                      {progressInfo.percent}%
                    </span>
                  )}
                </div>
                <div className="h-1 w-full overflow-hidden rounded-full bg-white/[0.08]">
                  {progressInfo.percent != null ? (
                    <div
                      className="h-full rounded-full bg-gold transition-[width] duration-300"
                      style={{ width: `${progressInfo.percent}%` }}
                    />
                  ) : (
                    <div className="h-full w-2/5 animate-pulse rounded-full bg-gold/75" />
                  )}
                </div>
              </div>

              <button
                type="button"
                disabled={cancellingScan}
                onClick={() => void handleCancelScan()}
                className="shrink-0 rounded-full border border-[var(--border)] bg-white/[0.04] px-4 py-1.5 text-xs text-moon transition-colors hover:border-red-400/50 hover:text-red-200 disabled:cursor-not-allowed disabled:opacity-45"
              >
                {cancellingScan ? "正在取消…" : "取消"}
              </button>
            </>
          ) : (
            <button
              type="button"
              disabled={startingScan}
              onClick={() => void handleStartScan()}
              className="shrink-0 rounded-full bg-gold px-4 py-1.5 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:cursor-not-allowed disabled:opacity-45"
            >
              {startingScan ? "正在启动…" : "扫描人脸"}
            </button>
          )}
        </div>
      </header>

      <div className="min-h-0 flex-1 overflow-y-auto px-6 py-6">
        {initialLoading && scanStatus === null ? (
          <PeopleSkeletonGrid />
        ) : loadError ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 px-4 text-center text-moon-muted">
            <pre className="max-w-2xl whitespace-pre-wrap break-words rounded-lg border border-red-400/30 bg-red-950/35 p-4 text-left font-mono text-xs leading-relaxed text-red-100">
              {loadError}
            </pre>
            <button
              type="button"
              onClick={() => setReloadNonce((n) => n + 1)}
              className="rounded-full border border-gold/40 bg-gold/10 px-4 py-1.5 text-xs text-gold transition-colors hover:bg-gold/20"
            >
              重试
            </button>
          </div>
        ) : people.length === 0 ? (
          emptyState === "scanning" ? (
            <div className="space-y-4">
              {progressInfo && (
                <p className="text-xs text-moon-muted">
                  正在后台识别人物：{progressInfo.label}，你可以随时切换或浏览其他页面
                </p>
              )}
              <PeopleSkeletonGrid />
            </div>
          ) : emptyState === "error" || combinedError ? (
            <div className="flex h-full flex-col items-center justify-center gap-4 px-4 text-center">
              <span className="text-3xl text-red-300/80" aria-hidden="true">
                ⚠
              </span>
              <p className="font-serif text-lg text-moon">人脸扫描出错</p>
              <pre className="max-h-[50vh] w-full max-w-2xl overflow-y-auto whitespace-pre-wrap break-words rounded-lg border border-red-400/30 bg-red-950/35 p-4 text-left font-mono text-xs leading-relaxed text-red-100 select-text">
                {combinedError}
              </pre>
              <button
                type="button"
                disabled={startingScan}
                onClick={() => void handleStartScan()}
                className="rounded-full bg-gold px-4 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:opacity-45"
              >
                重新扫描
              </button>
            </div>
          ) : emptyState === "empty-after-scan" ? (
            <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-moon-muted">
              <span className="text-4xl opacity-40" aria-hidden="true">
                ◌
              </span>
              <p className="font-serif text-lg text-moon">
                没有检测到人脸，可能照片里没有清晰正脸
              </p>
              <p className="max-w-sm text-xs leading-relaxed">
                导入新照片后，可再次点击右上角「扫描人脸」增量识别
              </p>
            </div>
          ) : (
            <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-moon-muted">
              <span className="text-4xl opacity-40" aria-hidden="true">
                ◌
              </span>
              <p className="max-w-md font-serif text-lg leading-relaxed text-moon">
                还没有人物。点右上角『扫描人脸』开始，首次会下载约 100MB 模型
              </p>
              <button
                type="button"
                disabled={startingScan}
                onClick={() => void handleStartScan()}
                className="mt-2 rounded-full bg-gold px-5 py-2 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-45"
              >
                {startingScan ? "正在启动…" : "扫描人脸"}
              </button>
            </div>
          )
        ) : (
          <div className="space-y-5">
            {combinedError && (
              <div
                role="alert"
                className="rounded-lg border border-red-400/30 bg-red-950/35 p-4"
              >
                <div className="mb-2 flex items-center justify-between gap-2">
                  <span className="text-xs font-medium text-red-200">
                    最近一次人脸扫描出错
                  </span>
                  {actionError && (
                    <button
                      type="button"
                      onClick={() => setActionError(null)}
                      className="text-[11px] text-red-200/70 hover:text-red-100"
                    >
                      关闭
                    </button>
                  )}
                </div>
                <pre className="max-h-48 overflow-y-auto whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-red-100 select-text">
                  {combinedError}
                </pre>
              </div>
            )}

            <section aria-label="人物列表">
              <div className="grid grid-cols-[repeat(auto-fill,minmax(176px,1fr))] gap-5">
                {people.map((person) => (
                  <PersonCard
                    key={person.id}
                    person={person}
                    checked={checkedPersonSet.has(person.id)}
                    editing={renamingId === person.id}
                    canMerge={people.length >= 2}
                    savingRename={savingRename}
                    renameError={renamingId === person.id ? renameError : null}
                    renameDuplicate={renamingId === person.id ? activeRenameDuplicate : null}
                    onToggleCheck={handleTogglePersonCheck}
                    onSelect={openPerson}
                    onStartRename={handleStartRename}
                    onStartMerge={(p) => openSingleMerge(p)}
                    onStartMergeToTarget={handleStartMergeFromRenameConflict}
                    onContextMenu={handlePersonContextMenu}
                    onCancelRename={handleCancelRename}
                    onCommitRename={handleCommitRename}
                  />
                ))}
              </div>
            </section>
          </div>
        )}
      </div>

      {/* 底部批量操作条：多选人物（Ctrl/⌘ 点击或勾选）时展示；选 >= 2 个时出现「合并…」 */}
      {checkedPeople.length > 0 && (
        <div
          role="toolbar"
          aria-label="人物批量操作栏"
          className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-t border-gold/25 bg-ink-navy/95 px-6 py-3 shadow-[0_-8px_30px_rgba(0,0,0,0.45)] backdrop-blur-md"
        >
          <div className="flex flex-wrap items-center gap-2.5 text-xs">
            <span className="inline-flex items-center gap-1.5 rounded-full bg-gold/15 px-2.5 py-0.5 font-medium text-gold">
              已选 <span className="font-mono">{checkedPeople.length}</span> 位人物
            </span>
            {checkedPeople.length === 1 && people.length >= 2 && (
              <span className="text-[11px] text-moon-muted">
                再选至少 1 位人物即可批量合并（可 Ctrl/⌘ 点击卡片）
              </span>
            )}
            {checkedPeople.length >= 2 && (
              <span className="text-[11px] text-moon-muted">
                点击「合并…」后可先选保留哪一个作为目标
              </span>
            )}
            {exportableNamedPersonIds.length > 0 &&
              exportableNamedPersonIds.length < allPersonIds.length && (
                <button
                  type="button"
                  onClick={handleSelectNamedPeople}
                  className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-gold"
                >
                  仅选已命名 ({exportableNamedPersonIds.length})
                </button>
              )}
            <button
              type="button"
              onClick={handleToggleSelectAllPeople}
              className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-gold"
            >
              {allPeopleSelected ? "取消全选" : "全选全部"}
            </button>
            <button
              type="button"
              onClick={handleClearPeopleSelection}
              className="px-1.5 py-0.5 text-moon-muted transition-colors hover:text-moon"
            >
              取消选择
            </button>
          </div>
          <div className="flex items-center gap-2">
            {checkedPeople.length >= 2 && (
              <button
                type="button"
                onClick={openMultiMerge}
                className="rounded-md border border-gold/60 bg-gold/15 px-3.5 py-1.5 text-xs font-medium text-gold transition-colors hover:bg-gold/25"
              >
                合并…
              </button>
            )}
            {peopleExportSelection && (
              <button
                type="button"
                onClick={() => setBatchExportOpen(true)}
                className="rounded-md bg-gold px-3.5 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e]"
              >
                ✦ 整理导出…
              </button>
            )}
          </div>
        </div>
      )}

      {contextMenu && (
        <PhotoContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          headerText={`${contextMenu.person.display_name}（${contextMenu.person.photo_count} 张 / ${contextMenu.person.face_count} 张脸）`}
          sections={contextMenuSections}
          onClose={() => setContextMenu(null)}
        />
      )}

      <OrganizeExportModal
        open={batchExportOpen && Boolean(peopleExportSelection)}
        source={peopleExportSelection?.source ?? null}
        sourceLabel={peopleExportSelection?.sourceLabel ?? ""}
        templateSample={peopleExportSelection?.templateSample}
        selectedCategories={["人物"]}
        selectedItemCount={peopleExportSelection?.personIds.length ?? 0}
        onClose={() => setBatchExportOpen(false)}
      />

      <MergePeopleModal
        session={mergeSession}
        allPeople={people}
        busy={merging}
        progressText={mergeProgressText}
        errorText={mergeError}
        onCancel={handleCloseMergeModal}
        onConfirm={handleConfirmMerge}
      />
    </div>
  );
}
