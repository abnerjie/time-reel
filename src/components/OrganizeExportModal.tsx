import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import clsx from "clsx";
import * as api from "@/services/api";
import { useLibrary } from "@/stores/library";
import { extractErrorMessage } from "@/utils/importFeedback";
import {
  buildOrganizeMixRuleHint,
  formatByteSize,
  formatConflictPolicyLabel,
  formatConflictPreviewText,
  formatOrganizeReportFeedback,
  formatPreviewStats,
  formatSkipBreakdownItems,
  getOrganizeTemplatePresets,
  ORGANIZE_PLACEHOLDERS,
  ORGANIZE_TEMPLATE_PRESETS,
  renderOrganizeTemplatePreview,
  validateOrganizeTemplate,
  type OrganizeTemplateSample,
} from "@/utils/organize";
import type {
  ConflictPolicy,
  OrganizeExportReport,
  OrganizeMode,
  OrganizePreview,
  OrganizeProgress,
  OrganizeRequest,
  OrganizeSource,
} from "@/types";

export interface OrganizeExportModalProps {
  open: boolean;
  source: OrganizeSource | null;
  /** 顶部展示的来源说明，例如「来自智能分类 · 已选 3 个标签」 */
  sourceLabel: string;
  /** 用于实时模板样例预览的字段 */
  templateSample?: OrganizeTemplateSample;
  /** 本次导出涉及的分类维度名称（如 ["地点", "人物", "时间"]），用于渲染混选归类规则提示 */
  selectedCategories?: string[];
  /** 本次导出勾选的条目数（用于同维度多选时提示去重落盘规则） */
  selectedItemCount?: number;
  onClose: () => void;
}

type ModalStep = 1 | 2 | 3;

const STEP_LABELS: ReadonlyArray<{ step: ModalStep; title: string }> = [
  { step: 1, title: "配置规则" },
  { step: 2, title: "预览确认" },
  { step: 3, title: "执行整理" },
];

export function OrganizeExportModal({
  open,
  source,
  sourceLabel,
  templateSample,
  selectedCategories,
  selectedItemCount,
  onClose,
}: OrganizeExportModalProps) {
  const refreshLibrary = useLibrary((s) => s.refresh);
  const setOpFeedback = useLibrary((s) => s.setOpFeedback);
  const navigate = useNavigate();

  const [step, setStep] = useState<ModalStep>(1);
  const [targetRoot, setTargetRoot] = useState("");
  const [mode, setMode] = useState<OrganizeMode>("copy");
  const [presetId, setPresetId] = useState<string>(ORGANIZE_TEMPLATE_PRESETS[0].id);
  const [customTemplate, setCustomTemplate] = useState("<分类>/<标签>/<年>-<月>/");
  const [conflictPolicy, setConflictPolicy] = useState<ConflictPolicy>("rename");

  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [preview, setPreview] = useState<OrganizePreview | null>(null);
  const [moveConfirmed, setMoveConfirmed] = useState(false);

  const [running, setRunning] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [progress, setProgress] = useState<OrganizeProgress | null>(null);
  const [report, setReport] = useState<OrganizeExportReport | null>(null);
  const [execError, setExecError] = useState<string | null>(null);
  const [showAllFailures, setShowAllFailures] = useState(false);
  const [openDirError, setOpenDirError] = useState<string | null>(null);

  const unlistenRef = useRef<Array<() => void>>([]);
  const customInputRef = useRef<HTMLInputElement>(null);

  const cleanupListeners = useCallback(() => {
    for (const fn of unlistenRef.current) {
      try {
        fn();
      } catch {
        // 忽略重复取消监听
      }
    }
    unlistenRef.current = [];
  }, []);

  // 每次重新打开模态时重置状态（保留目标根目录以便连续操作）
  useEffect(() => {
    if (!open) {
      cleanupListeners();
      return;
    }
    setStep(1);
    setMode("copy");
    setPresetId(ORGANIZE_TEMPLATE_PRESETS[0].id);
    setConflictPolicy("rename");
    setPreviewLoading(false);
    setPreviewError(null);
    setPreview(null);
    setMoveConfirmed(false);
    setRunning(false);
    setCancelling(false);
    setProgress(null);
    setReport(null);
    setExecError(null);
    setShowAllFailures(false);
    setOpenDirError(null);
  }, [open, source, cleanupListeners]);

  useEffect(() => cleanupListeners, [cleanupListeners]);

  // Esc 快捷键关闭（运行中禁止误关闭）
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !running && !previewLoading) {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, running, previewLoading, onClose]);

  const templatePresets = useMemo(
    () => getOrganizeTemplatePresets(templateSample),
    [templateSample],
  );

  const mixRuleHint = useMemo(
    () =>
      buildOrganizeMixRuleHint({
        categories: selectedCategories,
        selectedItemCount,
      }),
    [selectedCategories, selectedItemCount],
  );

  const activeTemplate = useMemo(() => {
    if (presetId === "custom") return customTemplate;
    return (
      templatePresets.find((p) => p.id === presetId)?.template ??
      templatePresets[0].template
    );
  }, [presetId, customTemplate, templatePresets]);

  const templateCheck = useMemo(
    () => validateOrganizeTemplate(activeTemplate),
    [activeTemplate],
  );

  const examplePath = useMemo(
    () => renderOrganizeTemplatePreview(activeTemplate, templateSample),
    [activeTemplate, templateSample],
  );

  const handlePickTargetDir = useCallback(async () => {
    setPreviewError(null);
    try {
      const picked = await api.pickFolder("选择整理导出的目标根目录");
      if (picked) {
        setTargetRoot(picked);
      }
    } catch (err) {
      setPreviewError(`无法打开系统文件夹选择器：${extractErrorMessage(err)}`);
    }
  }, []);

  const handleInsertPlaceholder = useCallback((token: string) => {
    setPresetId("custom");
    setCustomTemplate((prev) => {
      const trimmed = prev.trim();
      if (!trimmed) return `${token}/`;
      const needsSlash = !trimmed.endsWith("/") && !trimmed.endsWith("-") && !trimmed.endsWith("_");
      return `${trimmed}${needsSlash ? "/" : ""}${token}/`;
    });
    customInputRef.current?.focus();
  }, []);

  const buildRequest = useCallback((): OrganizeRequest | null => {
    if (!source) return null;
    return {
      source,
      target_root: targetRoot.trim(),
      mode,
      template: activeTemplate.trim(),
      conflict_policy: conflictPolicy,
    };
  }, [source, targetRoot, mode, activeTemplate, conflictPolicy]);

  const handleGeneratePreview = useCallback(async () => {
    const req = buildRequest();
    if (!req) {
      setPreviewError("未选择任何待整理的照片或分类");
      return;
    }
    if (!req.target_root) {
      setPreviewError("请先选择一个目标根目录");
      return;
    }
    if (!templateCheck.valid) {
      setPreviewError(templateCheck.error ?? "目录结构模板格式不正确");
      return;
    }

    setPreviewLoading(true);
    setPreviewError(null);
    try {
      const res = await api.previewOrganizeExport(req);
      setPreview(res);
      setMoveConfirmed(false);
      setStep(2);
    } catch (err) {
      setPreviewError(extractErrorMessage(err));
    } finally {
      setPreviewLoading(false);
    }
  }, [buildRequest, templateCheck]);

  const handleStartExport = useCallback(async () => {
    const req = buildRequest();
    if (!req || !preview || preview.will_write_count === 0) return;
    if (req.mode === "move" && !moveConfirmed) return;

    cleanupListeners();
    setStep(3);
    setRunning(true);
    setCancelling(false);
    setReport(null);
    setExecError(null);
    setOpenDirError(null);
    setProgress({
      phase: "preparing",
      mode: req.mode,
      total: preview.total_photos,
      done: 0,
      succeeded: 0,
      skipped: 0,
      failed: 0,
      written_bytes: 0,
      current_file: "",
      current_target: "",
    });

    try {
      const [unProg, unDone] = await Promise.all([
        api.onOrganizeProgress((p) => {
          setProgress(p);
        }),
        api.onOrganizeComplete((rep) => {
          setReport(rep);
          setRunning(false);
          setCancelling(false);
          cleanupListeners();
          setOpFeedback(formatOrganizeReportFeedback(rep));
          if (rep.mode === "move" && rep.succeeded > 0) {
            void refreshLibrary();
          }
        }),
      ]);
      unlistenRef.current = [unProg, unDone];

      const initial = await api.startOrganizeExport(req);
      setProgress(initial);
    } catch (err) {
      cleanupListeners();
      setRunning(false);
      setCancelling(false);
      setExecError(extractErrorMessage(err));
    }
  }, [
    buildRequest,
    cleanupListeners,
    moveConfirmed,
    preview,
    refreshLibrary,
    setOpFeedback,
  ]);

  const handleCancelRunning = useCallback(async () => {
    if (!running || cancelling) return;
    setCancelling(true);
    try {
      await api.cancelOrganizeExport();
    } catch (err) {
      setExecError(`取消任务失败：${extractErrorMessage(err)}`);
      setCancelling(false);
    }
  }, [running, cancelling]);

  const handleOpenTargetFolder = useCallback(async () => {
    const dir = report?.target_root || targetRoot.trim();
    if (!dir) return;
    setOpenDirError(null);
    try {
      await api.openDirectoryInExplorer(dir);
    } catch (err) {
      setOpenDirError(extractErrorMessage(err));
    }
  }, [report, targetRoot]);

  const handleJumpToRelocate = useCallback(() => {
    onClose();
    navigate("/settings?health=preview");
  }, [navigate, onClose]);

  if (!open || !source) return null;

  const canClose = !running && !previewLoading;
  const previewSummary = preview ? formatPreviewStats(preview) : null;
  const reportSkipItems = report ? formatSkipBreakdownItems(report.skip_breakdown) : [];
  const reportMissingSamples = (report?.missing_samples ?? []).slice(0, 10);
  const progressPct =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.done / progress.total) * 100))
      : 0;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 px-4 py-6 backdrop-blur-sm"
      role="dialog"
      aria-modal="true"
      aria-labelledby="organize-export-title"
      onClick={() => canClose && onClose()}
    >
      <div
        className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-gold/30 bg-ink-navy/95 shadow-[0_30px_120px_rgba(0,0,0,0.85)]"
        onClick={(e) => e.stopPropagation()}
      >
        {/* 顶栏：标题 + 来源摘要 + 三步指示器 */}
        <header className="shrink-0 border-b border-[var(--border)] bg-ink/70 px-6 py-4">
          <div className="flex items-start justify-between gap-4">
            <div className="min-w-0">
              <h2
                id="organize-export-title"
                className="font-serif text-xl tracking-wide text-moon"
              >
                按分类整理导出
              </h2>
              <p className="mt-1 truncate text-xs text-moon-muted" title={sourceLabel}>
                {sourceLabel}
              </p>
            </div>
            {canClose && (
              <button
                type="button"
                onClick={onClose}
                aria-label="关闭整理导出窗口"
                className="rounded-md px-2 py-1 text-sm text-moon-muted transition-colors hover:bg-white/[0.06] hover:text-moon"
              >
                ✕
              </button>
            )}
          </div>

          <ol className="mt-4 flex items-center gap-2 text-xs" aria-label="整理导出步骤">
            {STEP_LABELS.map((item, idx) => {
              const isCurrent = step === item.step;
              const isCompleted = step > item.step;
              return (
                <li key={item.step} className="flex items-center gap-2">
                  <span
                    className={clsx(
                      "inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 transition-colors",
                      isCurrent
                        ? "border-gold/60 bg-gold/15 text-gold"
                        : isCompleted
                          ? "border-gold/30 bg-gold/10 text-moon"
                          : "border-[var(--border)] bg-white/[0.02] text-moon-muted/70",
                    )}
                  >
                    <span className="font-mono text-[11px]">
                      {isCompleted ? "✓" : item.step}
                    </span>
                    <span>{item.title}</span>
                  </span>
                  {idx < STEP_LABELS.length - 1 && (
                    <span className="text-moon-muted/40" aria-hidden="true">
                      →
                    </span>
                  )}
                </li>
              );
            })}
          </ol>
        </header>

        {/* 主体内容区（可滚动） */}
        <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
          {step === 1 && (
            <div className="space-y-5">
              {/* 1. 目标根目录 */}
              <section>
                <label
                  htmlFor="organize-target-root"
                  className="block text-xs font-medium text-moon"
                >
                  目标根目录
                </label>
                <p className="mt-0.5 text-[11px] text-moon-muted">
                  整理后的分类子文件夹将创建在此目录下（不允许选择照片库目录内部，以防扫描递归）
                </p>
                <div className="mt-2 flex items-center gap-2">
                  <input
                    id="organize-target-root"
                    type="text"
                    value={targetRoot}
                    onChange={(e) => {
                      setTargetRoot(e.target.value);
                      setPreviewError(null);
                    }}
                    placeholder="点击右侧按钮选择目标文件夹…"
                    className="min-w-0 flex-1 rounded-md border border-[var(--border)] bg-ink px-3 py-2 font-mono text-xs text-moon placeholder:text-moon-muted/50 focus:border-gold/60 focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={() => void handlePickTargetDir()}
                    className="shrink-0 rounded-md border border-gold/45 bg-gold/10 px-3.5 py-2 text-xs font-medium text-gold transition-colors hover:bg-gold/20"
                  >
                    选择文件夹…
                  </button>
                </div>
              </section>

              {/* 2. 整理模式：复制（默认） vs 移动 */}
              <section>
                <span className="block text-xs font-medium text-moon">导出模式</span>
                <div className="mt-2 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                  <button
                    type="button"
                    aria-pressed={mode === "copy"}
                    onClick={() => setMode("copy")}
                    className={clsx(
                      "rounded-lg border p-3.5 text-left transition-all",
                      mode === "copy"
                        ? "border-gold/65 bg-gold/12 shadow-[0_0_0_1px_rgba(212,175,122,0.2)]"
                        : "border-[var(--border)] bg-white/[0.02] hover:border-gold/35",
                    )}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-serif text-sm text-moon">复制照片</span>
                      <span className="rounded-full border border-emerald-400/35 bg-emerald-500/10 px-2 py-0.5 text-[10px] text-emerald-200">
                        默认 · 安全
                      </span>
                    </div>
                    <p className="mt-1.5 text-[11px] leading-relaxed text-moon-muted">
                      原文件保持不动，仅按分类目录复制一份到目标文件夹。
                    </p>
                  </button>

                  <button
                    type="button"
                    aria-pressed={mode === "move"}
                    onClick={() => setMode("move")}
                    className={clsx(
                      "rounded-lg border p-3.5 text-left transition-all",
                      mode === "move"
                        ? "border-amber-400/70 bg-amber-500/12 shadow-[0_0_0_1px_rgba(251,191,36,0.2)]"
                        : "border-[var(--border)] bg-white/[0.02] hover:border-amber-400/40",
                    )}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-serif text-sm text-moon">移动照片</span>
                      <span className="rounded-full border border-amber-400/35 bg-amber-500/15 px-2 py-0.5 text-[10px] text-amber-200">
                        需二次确认
                      </span>
                    </div>
                    <p className="mt-1.5 text-[11px] leading-relaxed text-moon-muted">
                      会改变原文件位置，移动后库索引会同步更新（跨盘复制校验成功后才删源）。
                    </p>
                  </button>
                </div>
              </section>

              {/* 3. 目录结构模板 */}
              <section>
                <span className="block text-xs font-medium text-moon">目录结构模板</span>
                <div className="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-2">
                  {templatePresets.map((preset) => {
                    const active = presetId === preset.id;
                    return (
                      <button
                        key={preset.id}
                        type="button"
                        aria-pressed={active}
                        onClick={() => {
                          setPresetId(preset.id);
                          setPreviewError(null);
                        }}
                        className={clsx(
                          "rounded-lg border px-3 py-2.5 text-left transition-colors",
                          active
                            ? "border-gold/60 bg-gold/12"
                            : "border-[var(--border)] bg-white/[0.02] hover:border-gold/35",
                        )}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="text-xs font-medium text-moon">{preset.label}</span>
                          <span className="font-mono text-[11px] text-gold">{preset.template}</span>
                        </div>
                        <p
                          className="mt-1 truncate text-[11px] text-moon-muted/85"
                          title={preset.hint}
                        >
                          {preset.hint}
                        </p>
                      </button>
                    );
                  })}

                  <button
                    type="button"
                    aria-pressed={presetId === "custom"}
                    onClick={() => {
                      setPresetId("custom");
                      setPreviewError(null);
                    }}
                    className={clsx(
                      "rounded-lg border px-3 py-2.5 text-left transition-colors",
                      presetId === "custom"
                        ? "border-gold/60 bg-gold/12"
                        : "border-[var(--border)] bg-white/[0.02] hover:border-gold/35",
                    )}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-xs font-medium text-moon">自定义模板</span>
                      <span className="font-mono text-[11px] text-moon-muted">自由组合</span>
                    </div>
                    <p className="mt-1 text-[11px] text-moon-muted/85">
                      支持分类、标签、年月、相机、地点、人物占位符
                    </p>
                  </button>
                </div>

                {presetId === "custom" && (
                  <div className="mt-2.5 rounded-lg border border-[var(--border)] bg-ink/70 p-3">
                    <input
                      ref={customInputRef}
                      type="text"
                      value={customTemplate}
                      onChange={(e) => {
                        setCustomTemplate(e.target.value);
                        setPreviewError(null);
                      }}
                      aria-label="自定义目录结构模板"
                      placeholder="例如：<分类>/<标签>/<年>-<月>/"
                      className="w-full rounded-md border border-[var(--border)] bg-ink px-3 py-1.5 font-mono text-xs text-moon focus:border-gold/60 focus:outline-none"
                    />
                    <div className="mt-2 flex flex-wrap items-center gap-1.5">
                      <span className="text-[11px] text-moon-muted/80">插入占位符：</span>
                      {ORGANIZE_PLACEHOLDERS.map((token) => (
                        <button
                          key={token}
                          type="button"
                          onClick={() => handleInsertPlaceholder(token)}
                          className="rounded border border-[var(--border)] bg-white/[0.04] px-2 py-0.5 font-mono text-[11px] text-moon-muted transition-colors hover:border-gold/50 hover:text-gold"
                        >
                          {token}
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {/* 样例路径实时渲染 */}
                <div className="mt-2.5 rounded-md border border-[var(--border)] bg-black/30 px-3 py-2 text-[11px]">
                  {templateCheck.valid ? (
                    <div className="flex flex-wrap items-center gap-1.5 text-moon-muted">
                      <span>路径样例：</span>
                      <code className="break-all font-mono text-gold">
                        {(targetRoot.trim() || "<目标根目录>").replace(/[\\/]+$/, "")}/{examplePath}
                      </code>
                    </div>
                  ) : (
                    <p className="text-red-300">{templateCheck.error}</p>
                  )}
                </div>

                {/* 混选 / 多选归类规则提示 */}
                {mixRuleHint && (
                  <div
                    role="note"
                    className={clsx(
                      "mt-2.5 rounded-lg border px-3.5 py-2.5 text-[11px] leading-relaxed",
                      mixRuleHint.kind === "cross_dimension"
                        ? "border-amber-400/45 bg-amber-500/10 text-amber-100"
                        : "border-gold/30 bg-gold/[0.06] text-moon-muted",
                    )}
                  >
                    <p
                      className={clsx(
                        "font-medium",
                        mixRuleHint.kind === "cross_dimension" ? "text-amber-200" : "text-moon",
                      )}
                    >
                      {mixRuleHint.title}
                    </p>
                    <p className="mt-1">{mixRuleHint.description}</p>
                  </div>
                )}
              </section>

              {/* 4. 文件名冲突策略 */}
              <section>
                <span className="block text-xs font-medium text-moon">同名文件冲突策略</span>
                <div className="mt-2 grid grid-cols-3 gap-2">
                  {(
                    [
                      {
                        value: "rename",
                        title: "自动重命名",
                        badge: "推荐",
                        desc: "追加 (1)、(2) 保留两者",
                      },
                      {
                        value: "skip",
                        title: "跳过同名",
                        badge: null,
                        desc: "保留目标原有文件不动",
                      },
                      {
                        value: "overwrite",
                        title: "覆盖已有",
                        badge: "谨慎",
                        desc: "原子替换目标同名文件",
                      },
                    ] as const
                  ).map((opt) => {
                    const active = conflictPolicy === opt.value;
                    return (
                      <button
                        key={opt.value}
                        type="button"
                        aria-pressed={active}
                        onClick={() => setConflictPolicy(opt.value)}
                        className={clsx(
                          "rounded-lg border px-3 py-2 text-left transition-colors",
                          active
                            ? opt.value === "overwrite"
                              ? "border-amber-400/65 bg-amber-500/12"
                              : "border-gold/60 bg-gold/12"
                            : "border-[var(--border)] bg-white/[0.02] hover:border-gold/35",
                        )}
                      >
                        <div className="flex items-center justify-between gap-1">
                          <span className="text-xs font-medium text-moon">{opt.title}</span>
                          {opt.badge && (
                            <span
                              className={clsx(
                                "rounded px-1.5 py-0.5 text-[10px]",
                                opt.value === "overwrite"
                                  ? "bg-amber-500/15 text-amber-200"
                                  : "bg-gold/15 text-gold",
                              )}
                            >
                              {opt.badge}
                            </span>
                          )}
                        </div>
                        <p className="mt-1 text-[10px] leading-snug text-moon-muted">{opt.desc}</p>
                      </button>
                    );
                  })}
                </div>
              </section>

              {previewError && (
                <div
                  role="alert"
                  className="rounded-lg border border-red-400/40 bg-red-500/10 px-3.5 py-2.5 text-xs leading-relaxed text-red-200"
                >
                  {previewError}
                </div>
              )}
            </div>
          )}

          {step === 2 && preview && previewSummary && (
            <div className="space-y-4">
              {/* 顶部摘要 + 4 格统计卡片 */}
              <div className="rounded-lg border border-gold/25 bg-ink/70 px-4 py-3">
                <p className="font-serif text-sm text-moon">{previewSummary.headline}</p>
                <p className="mt-1 break-all font-mono text-[11px] text-moon-muted">
                  目标：{preview.target_root} · 模板：{preview.template} · 冲突策略：
                  {formatConflictPolicyLabel(preview.conflict_policy)}
                </p>
                {mixRuleHint && mixRuleHint.kind === "cross_dimension" && (
                  <p className="mt-1.5 text-[11px] text-amber-200/90">
                    混选规则：每张照片仅落入 1 个主分类目录（当前优先级：
                    {mixRuleHint.orderedCategories.join(" > ")}），不会重复写入多个目录。
                  </p>
                )}
              </div>

              <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
                <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] px-3 py-2.5">
                  <div className="text-[11px] text-moon-muted">将写入</div>
                  <div className="mt-1 font-mono text-lg font-semibold text-gold">
                    {preview.will_write_count}
                    <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
                  </div>
                </div>
                <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] px-3 py-2.5">
                  <div className="text-[11px] text-moon-muted">同名冲突</div>
                  <div
                    className={clsx(
                      "mt-1 font-mono text-lg font-semibold",
                      preview.conflict_count > 0 ? "text-amber-300" : "text-moon",
                    )}
                  >
                    {preview.conflict_count}
                    <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
                  </div>
                </div>
                <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] px-3 py-2.5">
                  <div className="text-[11px] text-moon-muted">将被跳过</div>
                  <div className="mt-1 font-mono text-lg font-semibold text-moon">
                    {preview.skipped_count}
                    <span className="ml-1 text-xs font-normal text-moon-muted">张</span>
                  </div>
                </div>
                <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] px-3 py-2.5">
                  <div className="text-[11px] text-moon-muted">预计写入量</div>
                  <div className="mt-1 font-mono text-base font-semibold text-moon">
                    {previewSummary.sizeText}
                  </div>
                </div>
              </div>

              {/* 冲突与跳过说明 */}
              <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3.5 py-2.5 text-xs text-moon-muted">
                <p>{formatConflictPreviewText(preview)}</p>
                {previewSummary.skipItems.length > 0 && (
                  <div className="mt-2 flex flex-wrap items-center gap-1.5">
                    <span className="text-[11px] text-moon-muted/80">跳过原因：</span>
                    {previewSummary.skipItems.map((item) => (
                      <span
                        key={item.key}
                        className={clsx(
                          "rounded-full border px-2 py-0.5 text-[11px]",
                          item.tone === "danger" &&
                            "border-red-400/35 bg-red-500/15 text-red-200",
                          item.tone === "warn" &&
                            "border-amber-400/30 bg-amber-500/12 text-amber-200",
                          item.tone === "muted" &&
                            "border-[var(--border)] bg-white/[0.05] text-moon-muted",
                        )}
                      >
                        {item.label}
                      </span>
                    ))}
                  </div>
                )}
              </div>

              {/* 源文件缺失单独列出前 10 条路径并提供修复引导 */}
              {previewSummary.needsRelocateHint && (
                <div className="rounded-lg border border-red-400/35 bg-red-500/10 px-3.5 py-3 text-xs">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <p className="font-medium text-red-200">
                      发现 {previewSummary.missingCount} 张照片源文件缺失（离线），导出时将自动跳过
                    </p>
                    <button
                      type="button"
                      onClick={handleJumpToRelocate}
                      className="rounded-md border border-gold/50 bg-gold/15 px-2.5 py-1 text-[11px] font-medium text-gold transition-colors hover:bg-gold/25"
                    >
                      先去修复失效路径 →
                    </button>
                  </div>
                  <p className="mt-1 text-[11px] text-red-100/80">
                    若你在磁盘中把照片移动到了子文件夹，可前往「照片库健康检查」按 BLAKE3 内容哈希预览并一键修复路径后再导出。
                  </p>
                  {previewSummary.missingSamples.length > 0 && (
                    <ul className="mt-2 max-h-32 space-y-1 overflow-y-auto rounded border border-red-400/20 bg-black/35 px-2.5 py-1.5 font-mono text-[11px] text-red-100/90">
                      {previewSummary.missingSamples.map((m) => (
                        <li key={`${m.photo_id}-${m.file_path}`} className="break-all">
                          • {m.file_path}
                        </li>
                      ))}
                      {previewSummary.missingCount > previewSummary.missingSamples.length && (
                        <li className="text-moon-muted">
                          …仅列出前 {previewSummary.missingSamples.length} /{" "}
                          {previewSummary.missingCount} 条缺失路径
                        </li>
                      )}
                    </ul>
                  )}
                </div>
              )}

              {/* 将生成的分类目录预览 */}
              {preview.folders.length > 0 && (
                <div>
                  <div className="mb-1.5 flex items-center justify-between text-xs">
                    <span className="font-medium text-moon">
                      目标目录分布（共 {preview.folder_count} 个目录）
                    </span>
                    {preview.folder_count > preview.folders.length && (
                      <span className="text-[11px] text-moon-muted">
                        仅展示前 {preview.folders.length} 个目录
                      </span>
                    )}
                  </div>
                  <ul className="max-h-36 space-y-1 overflow-y-auto rounded-lg border border-[var(--border)] bg-black/35 px-3 py-2 font-mono text-[11px]">
                    {preview.folders.map((folder) => (
                      <li
                        key={folder.relative_dir}
                        className="flex items-center justify-between gap-3 text-moon/90"
                      >
                        <span className="min-w-0 truncate" title={folder.relative_dir}>
                          📁 {folder.relative_dir}/
                        </span>
                        <span className="shrink-0 text-moon-muted">
                          {folder.photo_count} 张 · {formatByteSize(folder.bytes)}
                        </span>
                      </li>
                    ))}
                  </ul>
                </div>
              )}

              {/* 文件映射样例（截断防卡顿） */}
              {preview.sample_items.length > 0 && (
                <div>
                  <div className="mb-1.5 flex items-center justify-between text-xs">
                    <span className="font-medium text-moon">
                      文件映射样例
                      {preview.total_photos > preview.sample_items.length &&
                        `（展示前 ${preview.sample_items.length} / ${preview.total_photos} 条）`}
                    </span>
                  </div>
                  <ul className="max-h-40 space-y-1 overflow-y-auto rounded-lg border border-[var(--border)] bg-black/35 px-3 py-2 font-mono text-[11px]">
                    {preview.sample_items.map((item) => (
                      <li
                        key={`${item.photo_id}-${item.relative_target}`}
                        className="flex items-center justify-between gap-2"
                      >
                        <span
                          className={clsx(
                            "min-w-0 truncate",
                            item.action === "skip" ? "text-moon-muted/70" : "text-moon/90",
                          )}
                          title={
                            item.skip_reason
                              ? `${item.file_name}：${item.skip_reason}`
                              : `${item.file_name} → ${item.relative_target}`
                          }
                        >
                          {item.action === "skip"
                            ? `${item.file_name}（${item.skip_reason ?? "跳过"}）`
                            : `${item.file_name} → ${item.relative_target}`}
                        </span>
                        <span
                          className={clsx(
                            "shrink-0 rounded px-1.5 py-0.5 text-[10px]",
                            item.action === "write" && "bg-emerald-500/15 text-emerald-200",
                            item.action === "rename" && "bg-gold/15 text-gold",
                            item.action === "overwrite" && "bg-amber-500/20 text-amber-200",
                            item.action === "skip" && "bg-white/[0.06] text-moon-muted",
                          )}
                        >
                          {item.action === "write"
                            ? "写入"
                            : item.action === "rename"
                              ? "重命名"
                              : item.action === "overwrite"
                                ? "覆盖"
                                : "跳过"}
                        </span>
                      </li>
                    ))}
                  </ul>
                </div>
              )}

              {/* 移动模式二次确认 */}
              {mode === "move" && (
                <label className="flex cursor-pointer items-start gap-2.5 rounded-lg border border-amber-400/45 bg-amber-500/10 px-3.5 py-3 text-xs text-amber-100">
                  <input
                    type="checkbox"
                    checked={moveConfirmed}
                    onChange={(e) => setMoveConfirmed(e.target.checked)}
                    className="mt-0.5 h-4 w-4 shrink-0 accent-[#d4af7a]"
                  />
                  <span className="leading-relaxed">
                    <strong className="font-medium text-amber-200">移动模式二次确认：</strong>
                    我已知晓移动模式会改变原文件位置，移动后库索引会同步更新；单张失败时会自动保留原文件并回滚。
                  </span>
                </label>
              )}
            </div>
          )}

          {step === 3 && (
            <div className="space-y-4">
              {execError && (
                <div
                  role="alert"
                  className="rounded-lg border border-red-400/40 bg-red-500/10 px-4 py-3 text-xs text-red-200"
                >
                  启动整理导出失败：{execError}
                </div>
              )}

              {/* 进行中状态 */}
              {running && progress && (
                <div className="space-y-4 py-2">
                  <div className="flex items-baseline justify-between gap-3">
                    <span className="font-serif text-base text-moon">
                      {cancelling
                        ? "正在安全停止，已完成的文件不受影响…"
                        : mode === "copy"
                          ? "正在按分类复制照片…"
                          : "正在按分类移动照片并同步库索引…"}
                    </span>
                    <span className="font-mono text-xs text-gold">
                      {progress.done} / {progress.total} ({progressPct}%)
                    </span>
                  </div>

                  <div className="h-2 w-full overflow-hidden rounded-full bg-white/10">
                    <div
                      className="h-full rounded-full bg-gradient-to-r from-gold-dim via-gold to-[#e6c89a] transition-all duration-150"
                      style={{ width: `${progressPct}%` }}
                    />
                  </div>

                  <div className="grid grid-cols-3 gap-2.5 text-center">
                    <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] py-2">
                      <div className="text-[11px] text-moon-muted">成功</div>
                      <div className="mt-0.5 font-mono text-sm font-semibold text-emerald-300">
                        {progress.succeeded}
                      </div>
                    </div>
                    <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] py-2">
                      <div className="text-[11px] text-moon-muted">跳过</div>
                      <div className="mt-0.5 font-mono text-sm font-semibold text-moon">
                        {progress.skipped}
                      </div>
                    </div>
                    <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] py-2">
                      <div className="text-[11px] text-moon-muted">失败</div>
                      <div className="mt-0.5 font-mono text-sm font-semibold text-red-300">
                        {progress.failed}
                      </div>
                    </div>
                  </div>

                  {progress.current_file && (
                    <div className="rounded-md border border-[var(--border)] bg-black/30 px-3 py-2 font-mono text-[11px] text-moon-muted">
                      <div className="truncate text-moon/90">当前：{progress.current_file}</div>
                      {progress.current_target && (
                        <div className="mt-0.5 truncate text-gold/85">
                          → {progress.current_target}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              )}

              {/* 完成 / 取消 汇总报告 */}
              {!running && report && (
                <div className="space-y-4">
                  <div
                    className={clsx(
                      "rounded-lg border px-4 py-3",
                      report.status === "error" || report.failed > 0
                        ? "border-amber-400/40 bg-amber-500/10"
                        : report.status === "cancelled"
                          ? "border-gold/35 bg-gold/10"
                          : "border-emerald-400/35 bg-emerald-500/10",
                    )}
                  >
                    <p className="font-serif text-base text-moon">
                      {report.status === "done"
                        ? report.mode === "copy"
                          ? "分类复制整理完成"
                          : "分类移动整理完成"
                        : report.status === "cancelled"
                          ? "整理任务已安全取消"
                          : "整理任务发生异常"}
                    </p>
                    <p className="mt-1 text-xs text-moon-muted">
                      耗时{" "}
                      <span className="font-mono text-moon">
                        {report.elapsed_ms >= 1000
                          ? `${(report.elapsed_ms / 1000).toFixed(2)} 秒`
                          : `${report.elapsed_ms} ms`}
                      </span>
                      {" · "}累计写入{" "}
                      <span className="font-mono text-gold">
                        {formatByteSize(report.written_bytes)}
                      </span>
                      {report.mode === "move" && report.succeeded > 0 && " · 照片库索引已同步更新"}
                    </p>
                    {report.error && (
                      <p className="mt-1.5 text-xs text-red-200">{report.error}</p>
                    )}
                  </div>

                  <div className="grid grid-cols-3 gap-2.5 text-center">
                    <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] px-3 py-2.5">
                      <div className="text-[11px] text-moon-muted">成功</div>
                      <div className="mt-0.5 font-mono text-lg font-semibold text-emerald-300">
                        {report.succeeded}
                      </div>
                      {(report.renamed > 0 || report.overwritten > 0) && (
                        <div className="mt-0.5 text-[10px] text-moon-muted">
                          {[
                            report.renamed > 0 ? `重命名 ${report.renamed}` : "",
                            report.overwritten > 0 ? `覆盖 ${report.overwritten}` : "",
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        </div>
                      )}
                    </div>
                    <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] px-3 py-2.5">
                      <div className="text-[11px] text-moon-muted">跳过</div>
                      <div className="mt-0.5 font-mono text-lg font-semibold text-moon">
                        {report.skipped}
                      </div>
                    </div>
                    <div className="rounded-lg border border-[var(--border)] bg-white/[0.03] px-3 py-2.5">
                      <div className="text-[11px] text-moon-muted">失败</div>
                      <div
                        className={clsx(
                          "mt-0.5 font-mono text-lg font-semibold",
                          report.failed > 0 ? "text-red-300" : "text-moon-muted",
                        )}
                      >
                        {report.failed}
                      </div>
                    </div>
                  </div>

                  {/* 跳过原因分类统计 + 缺失项前 10 条路径 */}
                  {report.skipped > 0 && reportSkipItems.length > 0 && (
                    <div className="rounded-lg border border-[var(--border)] bg-black/25 px-3.5 py-2.5 text-xs">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-[11px] text-moon-muted">跳过原因明细：</span>
                          {reportSkipItems.map((item) => (
                            <span
                              key={item.key}
                              className={clsx(
                                "rounded-full border px-2 py-0.5 text-[11px]",
                                item.tone === "danger" &&
                                  "border-red-400/35 bg-red-500/15 text-red-200",
                                item.tone === "warn" &&
                                  "border-amber-400/30 bg-amber-500/12 text-amber-200",
                                item.tone === "muted" &&
                                  "border-[var(--border)] bg-white/[0.05] text-moon-muted",
                              )}
                            >
                              {item.label}
                            </span>
                          ))}
                        </div>
                        {(report.skip_breakdown?.missing ?? 0) > 0 && (
                          <button
                            type="button"
                            onClick={handleJumpToRelocate}
                            className="rounded-md border border-gold/45 bg-gold/12 px-2.5 py-1 text-[11px] font-medium text-gold transition-colors hover:bg-gold/22"
                          >
                            去修复失效路径 →
                          </button>
                        )}
                      </div>

                      {reportMissingSamples.length > 0 && (
                        <div className="mt-2">
                          <p className="mb-1 text-[11px] text-red-200">
                            源文件缺失路径（前 {reportMissingSamples.length} 条）：
                          </p>
                          <ul className="max-h-32 space-y-1 overflow-y-auto rounded border border-red-400/20 bg-black/35 px-2.5 py-1.5 font-mono text-[11px] text-red-100/90">
                            {reportMissingSamples.map((m) => (
                              <li key={`${m.photo_id}-${m.file_path}`} className="break-all">
                                • {m.file_path}
                              </li>
                            ))}
                          </ul>
                        </div>
                      )}
                    </div>
                  )}

                  {report.failures.length > 0 && (
                    <div>
                      <div className="mb-1.5 flex items-center justify-between text-xs">
                        <span className="font-medium text-red-200">
                          失败明细（已保留原文件与库记录）
                        </span>
                        {report.failures.length > 8 && (
                          <button
                            type="button"
                            onClick={() => setShowAllFailures((v) => !v)}
                            className="text-[11px] text-gold hover:underline"
                          >
                            {showAllFailures
                              ? "收起"
                              : `展开全部 ${report.failures.length} 条`}
                          </button>
                        )}
                      </div>
                      <ul className="max-h-40 space-y-1 overflow-y-auto rounded-lg border border-red-400/25 bg-black/35 px-3 py-2 font-mono text-[11px] text-red-200/90">
                        {(showAllFailures
                          ? report.failures
                          : report.failures.slice(0, 8)
                        ).map((f, idx) => (
                          <li key={`${f.photo_id}-${idx}`} className="break-all">
                            • {f.file_name}：{f.reason}
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}

                  {openDirError && (
                    <p className="text-xs text-red-300">{openDirError}</p>
                  )}
                </div>
              )}
            </div>
          )}
        </div>

        {/* 底栏按钮 */}
        <footer className="flex shrink-0 items-center justify-between gap-3 border-t border-[var(--border)] bg-ink/70 px-6 py-3.5">
          <div>
            {step === 2 && (
              <button
                type="button"
                onClick={() => setStep(1)}
                className="rounded-md border border-[var(--border)] px-3.5 py-2 text-xs text-moon-muted transition-colors hover:border-gold/45 hover:text-moon"
              >
                ← 返回修改配置
              </button>
            )}
            {step === 3 && !running && report && report.succeeded > 0 && (
              <button
                type="button"
                onClick={() => void handleOpenTargetFolder()}
                className="rounded-md border border-gold/40 bg-gold/10 px-3.5 py-2 text-xs text-gold transition-colors hover:bg-gold/20"
              >
                打开目标文件夹
              </button>
            )}
          </div>

          <div className="flex items-center gap-2">
            {step === 1 && (
              <>
                <button
                  type="button"
                  disabled={previewLoading}
                  onClick={onClose}
                  className="rounded-md border border-[var(--border)] px-4 py-2 text-xs text-moon-muted transition-colors hover:text-moon disabled:opacity-40"
                >
                  取消
                </button>
                <button
                  type="button"
                  disabled={previewLoading || !targetRoot.trim() || !templateCheck.valid}
                  onClick={() => void handleGeneratePreview()}
                  className="rounded-md bg-gold px-4 py-2 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:cursor-not-allowed disabled:opacity-40"
                >
                  {previewLoading ? "正在生成预览…" : "下一步：生成预览 →"}
                </button>
              </>
            )}

            {step === 2 && preview && (
              <>
                <button
                  type="button"
                  onClick={onClose}
                  className="rounded-md border border-[var(--border)] px-4 py-2 text-xs text-moon-muted transition-colors hover:text-moon"
                >
                  取消
                </button>
                <button
                  type="button"
                  disabled={
                    preview.will_write_count === 0 || (mode === "move" && !moveConfirmed)
                  }
                  onClick={() => void handleStartExport()}
                  className={clsx(
                    "rounded-md px-4 py-2 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40",
                    mode === "move"
                      ? "bg-amber-400 text-ink hover:bg-amber-300"
                      : "bg-gold text-ink hover:bg-[#e3c08e]",
                  )}
                >
                  {mode === "copy"
                    ? `开始复制整理 (${preview.will_write_count} 张)`
                    : `确认移动整理 (${preview.will_write_count} 张)`}
                </button>
              </>
            )}

            {step === 3 && running && (
              <button
                type="button"
                disabled={cancelling}
                onClick={() => void handleCancelRunning()}
                className="rounded-md border border-red-400/45 bg-red-500/15 px-4 py-2 text-xs font-medium text-red-200 transition-colors hover:bg-red-500/25 disabled:opacity-40"
              >
                {cancelling ? "正在停止…" : "取消整理"}
              </button>
            )}

            {step === 3 && !running && (
              <>
                {execError && (
                  <button
                    type="button"
                    onClick={() => setStep(2)}
                    className="rounded-md border border-[var(--border)] px-4 py-2 text-xs text-moon-muted transition-colors hover:text-moon"
                  >
                    返回预览
                  </button>
                )}
                <button
                  type="button"
                  onClick={onClose}
                  className="rounded-md bg-gold px-4 py-2 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e]"
                >
                  完成
                </button>
              </>
            )}
          </div>
        </footer>
      </div>
    </div>
  );
}
