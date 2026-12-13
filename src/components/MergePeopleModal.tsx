import { useEffect, useMemo, useState } from "react";
import clsx from "clsx";
import { thumbUrl } from "@/services/api";
import { useLibrary } from "@/stores/library";
import type { PersonSummary } from "@/types";
import {
  buildPersonMergePreview,
  canSubmitMerge,
  formatPersonBadgeLabel,
  getMergeTargetCandidates,
  getPersonAvatarFallback,
  getPersonDisplayLabel,
  resolveMultiMergePlan,
} from "@/utils/people";

export type MergePeopleSession =
  | {
      mode: "single";
      source: PersonSummary;
      /** 预设目标（如重命名撞名时直接带入同名人物） */
      initialTargetId?: number | null;
      /** 可选提示来源（例如重命名撞名触发） */
      originHint?: string;
    }
  | {
      mode: "multi";
      /** 用户在列表多选的人物（>= 2 个），必须先选保留哪一个作为目标 */
      selectedPeople: PersonSummary[];
    };

interface MergePeopleModalProps {
  session: MergePeopleSession | null;
  allPeople: readonly PersonSummary[];
  busy: boolean;
  progressText: string | null;
  errorText: string | null;
  onCancel: () => void;
  onConfirm: (sources: PersonSummary[], target: PersonSummary) => Promise<void>;
}

function MiniPersonAvatar({ person }: { person: PersonSummary }) {
  const thumbCacheRevision = useLibrary((s) => s.thumbCacheRevision);
  const coverSrc = thumbUrl(person.cover_path, thumbCacheRevision);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    setFailed(false);
  }, [person.cover_path, thumbCacheRevision]);

  const fallback = getPersonAvatarFallback(person);

  return (
    <div className="relative h-9 w-9 shrink-0 overflow-hidden rounded-full border border-[var(--border)] bg-black/50">
      {coverSrc && !failed ? (
        <img
          src={coverSrc}
          alt={getPersonDisplayLabel(person)}
          draggable={false}
          onError={() => setFailed(true)}
          className="h-full w-full object-cover"
        />
      ) : (
        <div className="flex h-full w-full items-center justify-center bg-gradient-to-br from-ink-navy via-ink to-black text-sm">
          <span className={fallback.isInitial ? "font-serif text-gold/85" : "text-moon-muted/55"}>
            {fallback.text}
          </span>
        </div>
      )}
    </div>
  );
}

/**
 * 人物合并确认弹窗：
 * - single 模式：源固定，用户从其余人物中选择目标（或由重命名撞名预选目标）
 * - multi 模式：从已选的 >=2 个人物中先选定保留的目标，其余全部并入目标
 * - 强制展示不可撤销说明与必选确认勾选
 */
export function MergePeopleModal({
  session,
  allPeople,
  busy,
  progressText,
  errorText,
  onCancel,
  onConfirm,
}: MergePeopleModalProps) {
  const [targetId, setTargetId] = useState<number | null>(null);
  const [searchTerm, setSearchTerm] = useState("");
  const [acknowledged, setAcknowledged] = useState(false);

  // 每次打开或切换会话时重置表单状态
  useEffect(() => {
    if (!session) {
      setTargetId(null);
      setSearchTerm("");
      setAcknowledged(false);
      return;
    }
    if (session.mode === "single") {
      const preset =
        session.initialTargetId != null && session.initialTargetId !== session.source.id
          ? session.initialTargetId
          : null;
      setTargetId(preset);
    } else {
      // 多选合并强制用户显式选择保留哪个作为目标
      setTargetId(null);
    }
    setSearchTerm("");
    setAcknowledged(false);
  }, [session]);

  // 切换目标时重置不可撤销勾选，避免误操作
  const handleSelectTarget = (nextTargetId: number) => {
    if (busy) return;
    setTargetId(nextTargetId);
    setAcknowledged(false);
  };

  // Esc 关闭（执行中禁用）
  useEffect(() => {
    if (!session) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) {
        e.preventDefault();
        onCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [busy, onCancel, session]);

  const singleTargetCandidates = useMemo(() => {
    if (!session || session.mode !== "single") return [];
    return getMergeTargetCandidates(allPeople, [session.source.id]);
  }, [allPeople, session]);

  const filteredSingleCandidates = useMemo(() => {
    const q = searchTerm.trim().toLowerCase();
    if (!q) return singleTargetCandidates;
    return singleTargetCandidates.filter((p) => {
      const display = getPersonDisplayLabel(p).toLowerCase();
      const raw = (p.name ?? "").toLowerCase();
      return display.includes(q) || raw.includes(q);
    });
  }, [searchTerm, singleTargetCandidates]);

  const resolvedPlan = useMemo(() => {
    if (!session) return null;
    if (session.mode === "single") {
      if (targetId == null) return null;
      const target = singleTargetCandidates.find((p) => p.id === targetId) ?? null;
      if (!target) return null;
      return { sources: [session.source], target };
    }
    return resolveMultiMergePlan(session.selectedPeople, targetId);
  }, [session, singleTargetCandidates, targetId]);

  const preview = useMemo(() => {
    if (!resolvedPlan) return null;
    return buildPersonMergePreview(resolvedPlan.sources, resolvedPlan.target);
  }, [resolvedPlan]);

  if (!session) return null;

  const submitAllowed = canSubmitMerge(preview, acknowledged, busy);

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 px-4 py-6 backdrop-blur-sm"
      role="dialog"
      aria-modal="true"
      aria-labelledby="merge-people-modal-title"
      onClick={() => !busy && onCancel()}
    >
      <div
        className="flex max-h-[88vh] w-full max-w-xl flex-col overflow-hidden rounded-xl border border-gold/30 bg-ink-navy/95 shadow-[0_30px_120px_rgba(0,0,0,0.85)]"
        onClick={(e) => e.stopPropagation()}
      >
        <header className="flex shrink-0 items-start justify-between gap-4 border-b border-[var(--border)] px-6 py-4">
          <div>
            <h2
              id="merge-people-modal-title"
              className="font-serif text-xl tracking-wide text-moon"
            >
              {session.mode === "multi"
                ? `合并已选的 ${session.selectedPeople.length} 组人物`
                : "合并人物"}
            </h2>
            <p className="mt-1 text-xs text-moon-muted">
              {session.mode === "multi"
                ? "先选择要保留哪一个作为目标人物，其余选中人物的照片、人脸和别名将全部并入目标。"
                : session.originHint ??
                  "把当前人物的所有照片、人脸和别名归入另一个人物，适用于同一个人被拆成多组的情况。"}
            </p>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={onCancel}
            aria-label="关闭合并弹窗"
            className="rounded-md px-2 py-1 text-xs text-moon-muted transition-colors hover:bg-white/[0.06] hover:text-moon disabled:opacity-40"
          >
            ✕
          </button>
        </header>

        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-6 py-4">
          {session.mode === "single" ? (
            <>
              {/* 源人物展示 */}
              <section className="space-y-1.5">
                <p className="text-[11px] font-medium text-moon-muted">
                  源人物（合并后该组消失）
                </p>
                <div className="flex items-center gap-3 rounded-lg border border-[var(--border)] bg-white/[0.04] px-3.5 py-2.5">
                  <MiniPersonAvatar person={session.source} />
                  <div className="min-w-0 flex-1">
                    <p className="truncate font-serif text-sm text-moon">
                      {getPersonDisplayLabel(session.source)}
                    </p>
                    <p className="font-mono text-[11px] tabular-nums text-moon-muted">
                      {session.source.photo_count} 张照片 · {session.source.face_count} 张脸
                    </p>
                  </div>
                  <span className="shrink-0 rounded-full border border-amber-400/30 bg-amber-500/10 px-2 py-0.5 text-[10px] text-amber-200">
                    将被并入
                  </span>
                </div>
              </section>

              {/* 目标人物选择（排除源） */}
              <section className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <p className="text-[11px] font-medium text-moon-muted">
                    选择目标人物（保留该组，共 {singleTargetCandidates.length} 个可选）
                  </p>
                  {singleTargetCandidates.length > 6 && (
                    <input
                      type="text"
                      value={searchTerm}
                      disabled={busy}
                      onChange={(e) => setSearchTerm(e.target.value)}
                      placeholder="按名字筛选…"
                      aria-label="筛选目标人物"
                      className="w-36 rounded-md border border-[var(--border)] bg-ink px-2 py-1 text-[11px] text-moon placeholder:text-moon-muted/50 focus:border-gold/60 focus:outline-none disabled:opacity-45"
                    />
                  )}
                </div>

                {singleTargetCandidates.length === 0 ? (
                  <p className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-4 text-center text-xs text-moon-muted">
                    当前没有其他可合并的目标人物。
                  </p>
                ) : filteredSingleCandidates.length === 0 ? (
                  <p className="rounded-lg border border-[var(--border)] bg-black/25 px-3 py-4 text-center text-xs text-moon-muted">
                    没有匹配「{searchTerm.trim()}」的人物。
                  </p>
                ) : (
                  <div
                    role="radiogroup"
                    aria-label="选择合并目标人物"
                    className="max-h-52 space-y-1.5 overflow-y-auto pr-1"
                  >
                    {filteredSingleCandidates.map((candidate) => {
                      const selected = candidate.id === targetId;
                      return (
                        <button
                          key={candidate.id}
                          type="button"
                          role="radio"
                          aria-checked={selected}
                          disabled={busy}
                          onClick={() => handleSelectTarget(candidate.id)}
                          className={clsx(
                            "flex w-full items-center gap-3 rounded-lg border px-3 py-2 text-left transition-all disabled:cursor-not-allowed disabled:opacity-50",
                            selected
                              ? "border-gold/75 bg-gold/14 shadow-[0_0_0_1px_rgba(212,175,122,0.2)]"
                              : "border-[var(--border)] bg-white/[0.03] hover:border-gold/45 hover:bg-white/[0.06]",
                          )}
                        >
                          <span
                            aria-hidden="true"
                            className={clsx(
                              "flex h-4 w-4 shrink-0 items-center justify-center rounded-full border",
                              selected
                                ? "border-gold bg-gold"
                                : "border-moon-muted/50 bg-transparent",
                            )}
                          >
                            {selected && <span className="h-1.5 w-1.5 rounded-full bg-ink" />}
                          </span>
                          <MiniPersonAvatar person={candidate} />
                          <div className="min-w-0 flex-1">
                            <p className="truncate font-serif text-sm text-moon">
                              {getPersonDisplayLabel(candidate)}
                            </p>
                            <p className="font-mono text-[11px] tabular-nums text-moon-muted">
                              {candidate.photo_count} 张照片 · {candidate.face_count} 张脸
                            </p>
                          </div>
                          {selected && (
                            <span className="shrink-0 rounded-full bg-gold/20 px-2 py-0.5 text-[10px] font-medium text-gold">
                              保留为目标
                            </span>
                          )}
                        </button>
                      );
                    })}
                  </div>
                )}
              </section>
            </>
          ) : (
            /* multi 模式：先从已选的 >=2 个人物中选择保留的目标 */
            <section className="space-y-2">
              <p className="text-[11px] font-medium text-moon-muted">
                第一步：选择要保留哪一个作为目标人物（其余将全部并入该人物）
              </p>
              <div
                role="radiogroup"
                aria-label="选择要保留的目标人物"
                className="max-h-56 space-y-1.5 overflow-y-auto pr-1"
              >
                {session.selectedPeople.map((candidate) => {
                  const selected = candidate.id === targetId;
                  return (
                    <button
                      key={candidate.id}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      disabled={busy}
                      onClick={() => handleSelectTarget(candidate.id)}
                      className={clsx(
                        "flex w-full items-center gap-3 rounded-lg border px-3 py-2 text-left transition-all disabled:cursor-not-allowed disabled:opacity-50",
                        selected
                          ? "border-gold/75 bg-gold/14 shadow-[0_0_0_1px_rgba(212,175,122,0.2)]"
                          : "border-[var(--border)] bg-white/[0.03] hover:border-gold/45 hover:bg-white/[0.06]",
                      )}
                    >
                      <span
                        aria-hidden="true"
                        className={clsx(
                          "flex h-4 w-4 shrink-0 items-center justify-center rounded-full border",
                          selected
                            ? "border-gold bg-gold"
                            : "border-moon-muted/50 bg-transparent",
                        )}
                      >
                        {selected && <span className="h-1.5 w-1.5 rounded-full bg-ink" />}
                      </span>
                      <MiniPersonAvatar person={candidate} />
                      <div className="min-w-0 flex-1">
                        <p className="truncate font-serif text-sm text-moon">
                          {getPersonDisplayLabel(candidate)}
                        </p>
                        <p className="font-mono text-[11px] tabular-nums text-moon-muted">
                          {candidate.photo_count} 张照片 · {candidate.face_count} 张脸
                        </p>
                      </div>
                      <span
                        className={clsx(
                          "shrink-0 rounded-full px-2 py-0.5 text-[10px]",
                          selected
                            ? "bg-gold/20 font-medium text-gold"
                            : targetId != null
                              ? "border border-amber-400/30 bg-amber-500/10 text-amber-200"
                              : "text-moon-muted/70",
                        )}
                      >
                        {selected ? "保留为目标" : targetId != null ? "将被并入" : "可选"}
                      </span>
                    </button>
                  );
                })}
              </div>
            </section>
          )}

          {/* 合并结果预览与不可撤销确认 */}
          {preview ? (
            <section className="space-y-3 rounded-lg border border-amber-400/35 bg-amber-500/[0.08] p-4">
              <div className="flex items-start gap-2.5">
                <span className="mt-0.5 text-sm text-amber-300" aria-hidden="true">
                  ⚠
                </span>
                <div className="min-w-0 space-y-1.5 text-xs leading-relaxed">
                  <p className="font-medium text-moon">{preview.summaryText}</p>
                  <p className="text-gold/95">{preview.nameNoticeText}</p>
                  <p className="text-[11px] text-moon-muted">
                    合并后共约 {preview.estimatedTotalPhotos} 张照片 / {preview.estimatedTotalFaces}{" "}
                    张脸（若存在同一张合照同时含两组人脸，照片张数将自动去重）。关联的称谓别名与「人物:名字」标签会同步归入目标，原照片文件不会被改动或删除。
                  </p>
                </div>
              </div>

              {preview.sources.length > 1 && (
                <div className="rounded-md border border-[var(--border)] bg-black/25 px-3 py-2 text-[11px] text-moon-muted">
                  <p className="mb-1 text-moon/85">以下 {preview.sources.length} 组将被并入并移除：</p>
                  <ul className="space-y-0.5 font-mono">
                    {preview.sources.map((src) => (
                      <li key={src.id} className="truncate">
                        • {formatPersonBadgeLabel(src)}
                      </li>
                    ))}
                  </ul>
                </div>
              )}

              <label className="flex cursor-pointer select-none items-center gap-2.5 rounded-md border border-amber-400/30 bg-black/30 px-3 py-2 text-xs text-amber-100">
                <input
                  type="checkbox"
                  checked={acknowledged}
                  disabled={busy}
                  onChange={(e) => setAcknowledged(e.target.checked)}
                  className="h-4 w-4 cursor-pointer accent-[#d4af7a] disabled:cursor-not-allowed"
                />
                <span>我知道合并后不能撤销</span>
              </label>
            </section>
          ) : (
            <div className="rounded-lg border border-dashed border-[var(--border)] bg-white/[0.02] px-4 py-3 text-xs text-moon-muted">
              {session.mode === "multi"
                ? "请先在上方选择一个保留的目标人物，以预览合并结果。"
                : "请先选择一个目标人物，以预览合并结果。"}
            </div>
          )}

          {progressText && (
            <div className="flex items-center gap-2 rounded-md border border-gold/30 bg-gold/10 px-3 py-2 text-xs text-gold">
              <span className="h-2 w-2 animate-pulse rounded-full bg-gold" />
              <span>{progressText}</span>
            </div>
          )}

          {errorText && (
            <div
              role="alert"
              className="rounded-md border border-red-400/35 bg-red-950/40 px-3 py-2 text-xs text-red-200"
            >
              {errorText}
            </div>
          )}
        </div>

        <footer className="flex shrink-0 items-center justify-end gap-2.5 border-t border-[var(--border)] bg-ink/60 px-6 py-3.5">
          <button
            type="button"
            disabled={busy}
            onClick={onCancel}
            className="rounded-md border border-[var(--border)] px-4 py-2 text-xs text-moon-muted transition-colors hover:text-moon disabled:cursor-not-allowed disabled:opacity-40"
          >
            取消
          </button>
          <button
            type="button"
            disabled={!submitAllowed}
            onClick={() => {
              if (!resolvedPlan || !submitAllowed) return;
              void onConfirm(resolvedPlan.sources, resolvedPlan.target);
            }}
            className="rounded-md bg-gold px-4 py-2 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:cursor-not-allowed disabled:opacity-40"
          >
            {busy
              ? "正在合并…"
              : preview && preview.sources.length > 1
                ? `确认合并 (${preview.sources.length} → 1)`
                : "确认合并"}
          </button>
        </footer>
      </div>
    </div>
  );
}
