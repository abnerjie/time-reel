import type { ConflictPolicy, PhotoSummary, TransferPreflight } from "@/types";

interface TrashConfirmModalProps {
  photos: PhotoSummary[];
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}

/** 二次确认弹窗：将选中照片移到系统回收站（可恢复），明确展示影响条数与安全链路 */
export function TrashConfirmModal({
  photos,
  busy,
  onCancel,
  onConfirm,
}: TrashConfirmModalProps) {
  if (photos.length === 0) return null;

  const previewItems = photos.slice(0, 5);
  const remaining = photos.length - previewItems.length;
  const failedCount = photos.filter((p) => p.decode_status === "failed").length;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 px-4 backdrop-blur-sm"
      role="dialog"
      aria-modal="true"
      aria-labelledby="trash-confirm-title"
      onClick={() => !busy && onCancel()}
    >
      <div
        className="w-full max-w-md rounded-xl border border-red-400/30 bg-ink-navy/95 p-6 shadow-[0_30px_120px_rgba(0,0,0,0.8)]"
        onClick={(e) => e.stopPropagation()}
      >
        <h2 id="trash-confirm-title" className="font-serif text-xl text-moon">
          移到系统回收站
        </h2>
        <p className="mt-2 text-xs leading-relaxed text-moon-muted">
          即将把{" "}
          <span className="font-mono text-sm font-semibold text-red-300">
            {photos.length}
          </span>{" "}
          张照片移入系统回收站（可从回收站恢复，不做不可恢复的物理粉碎），并同步从照片库索引及缩略图缓存中移除。
        </p>

        <ul className="mt-3 max-h-36 space-y-1 overflow-y-auto rounded-md border border-[var(--border)] bg-black/35 px-3 py-2 font-mono text-[11px] text-moon/90">
          {previewItems.map((p) => (
            <li key={p.id} className="truncate" title={p.file_path}>
              • {p.file_name}
              {p.decode_status === "failed" && (
                <span className="ml-1.5 text-amber-300/90">[异常/可能已丢失]</span>
              )}
            </li>
          ))}
          {remaining > 0 && (
            <li className="text-moon-muted">… 以及其余 {remaining} 张照片</li>
          )}
        </ul>

        {failedCount > 0 && (
          <p className="mt-2.5 rounded-md border border-amber-400/25 bg-amber-500/10 px-3 py-2 text-[11px] text-amber-200">
            其中有 {failedCount} 条状态异常的记录：若原文件已不在磁盘上，将自动清理失效的库记录与残余缩略图，不会中断操作。
          </p>
        )}

        <div className="mt-6 flex items-center justify-end gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={onCancel}
            className="rounded-md border border-[var(--border)] px-4 py-2 text-xs text-moon-muted transition-colors hover:text-moon disabled:opacity-40"
          >
            取消
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={onConfirm}
            className="rounded-md bg-red-500/85 px-4 py-2 text-xs font-medium text-white transition-colors hover:bg-red-500 disabled:opacity-40"
          >
            {busy ? "正在移入回收站…" : `确认移到回收站 (${photos.length} 张)`}
          </button>
        </div>
      </div>
    </div>
  );
}

interface TransferConflictModalProps {
  mode: "copy" | "move";
  targetDir: string;
  preflight: TransferPreflight;
  busy: boolean;
  onCancel: () => void;
  onResolve: (policy: ConflictPolicy) => void;
}

/** 移动/复制同名冲突处理弹窗（禁止静默覆盖已有文件） */
export function TransferConflictModal({
  mode,
  targetDir,
  preflight,
  busy,
  onCancel,
  onResolve,
}: TransferConflictModalProps) {
  const verb = mode === "copy" ? "复制" : "移动";
  const previewConflicts = preflight.conflicts.slice(0, 6);
  const extraConflicts = preflight.conflicts.length - previewConflicts.length;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 px-4 backdrop-blur-sm"
      role="dialog"
      aria-modal="true"
      aria-labelledby="transfer-conflict-title"
      onClick={() => !busy && onCancel()}
    >
      <div
        className="w-full max-w-lg rounded-xl border border-gold/30 bg-ink-navy/95 p-6 shadow-[0_30px_120px_rgba(0,0,0,0.8)]"
        onClick={(e) => e.stopPropagation()}
      >
        <h2 id="transfer-conflict-title" className="font-serif text-xl text-moon">
          发现 {preflight.conflicts.length} 个同名文件冲突
        </h2>
        <p className="mt-1.5 break-all font-mono text-[11px] text-moon-muted">
          目标文件夹：{targetDir}
        </p>
        <p className="mt-2 text-xs leading-relaxed text-moon-muted">
          为防止意外覆盖原有文件，{verb}操作不会静默替换目标目录中的同名文件。请选择处理方式：
        </p>

        <ul className="mt-3 max-h-36 space-y-1 overflow-y-auto rounded-md border border-[var(--border)] bg-black/35 px-3 py-2 font-mono text-[11px] text-moon/90">
          {previewConflicts.map((c, idx) => (
            <li key={`${c.photo_id}-${idx}`} className="truncate" title={c.target_path}>
              • {c.file_name}
            </li>
          ))}
          {extraConflicts > 0 && (
            <li className="text-moon-muted">… 以及其余 {extraConflicts} 个冲突文件</li>
          )}
        </ul>

        {(preflight.missing.length > 0 || preflight.same_dir.length > 0) && (
          <p className="mt-2.5 text-[11px] text-amber-200/90">
            {preflight.missing.length > 0 && `另有 ${preflight.missing.length} 张原文件已丢失将自动跳过`}
            {preflight.missing.length > 0 && preflight.same_dir.length > 0 && "；"}
            {preflight.same_dir.length > 0 && `${preflight.same_dir.length} 张已在目标目录中将自动跳过`}
          </p>
        )}

        <div className="mt-6 flex flex-wrap items-center justify-end gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={onCancel}
            className="rounded-md border border-[var(--border)] px-3.5 py-2 text-xs text-moon-muted transition-colors hover:text-moon disabled:opacity-40"
          >
            取消
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => onResolve("skip")}
            className="rounded-md border border-[var(--border)] bg-white/[0.05] px-3.5 py-2 text-xs text-moon transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
          >
            跳过同名文件
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => onResolve("rename")}
            className="rounded-md bg-gold px-4 py-2 text-xs font-medium text-ink transition-colors hover:bg-[#e3c08e] disabled:opacity-40"
          >
            {busy ? `正在${verb}…` : "自动重命名并保留两者"}
          </button>
        </div>
      </div>
    </div>
  );
}
