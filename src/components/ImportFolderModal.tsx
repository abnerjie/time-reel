import { useEffect, useState } from "react";
import { useLibrary } from "@/stores/library";
import * as api from "@/services/api";

/** 导入文件夹弹窗：支持系统目录选择器与手动路径输入（追加导入，不覆盖已有库） */
export function ImportFolderModal() {
  const open = useLibrary((s) => s.importModalOpen);
  const close = useLibrary((s) => s.closeImportModal);
  const importFolder = useLibrary((s) => s.importFolder);
  const scanning = useLibrary((s) => s.scanning);
  const [path, setPath] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setLocalError(null);
    }
  }, [open]);

  if (!open) return null;

  const handleBrowse = async () => {
    setLocalError(null);
    try {
      const selected = await api.pickFolder("选择要导入的照片文件夹");
      if (selected) {
        setPath(selected);
      }
    } catch {
      setLocalError("当前环境无法打开系统文件夹选择框，请直接输入或粘贴目录路径");
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = path.trim();
    if (!trimmed) {
      setLocalError("请选择或输入有效的文件夹路径");
      return;
    }
    setLocalError(null);
    const ok = await importFolder(trimmed);
    if (ok) {
      setPath("");
      close();
    } else {
      setLocalError(useLibrary.getState().scanError);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 px-4 backdrop-blur-sm"
      role="dialog"
      aria-modal="true"
      aria-labelledby="import-folder-title"
      onClick={() => !scanning && close()}
    >
      <div
        className="w-full max-w-lg rounded-xl border border-[var(--border)] bg-ink-navy/95 p-6 shadow-[0_30px_120px_rgba(0,0,0,0.75)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-4">
          <div>
            <h2 id="import-folder-title" className="font-serif text-xl text-moon">
              导入照片文件夹
            </h2>
            <p className="mt-1 text-xs leading-relaxed text-moon-muted">
              以<span className="text-gold">引用模式</span>追加到当前照片库：不覆盖已有照片、不移动或修改原文件；导入后自动按拍摄时间归入时间轴年-月分组。
            </p>
          </div>
          <button
            type="button"
            onClick={close}
            disabled={scanning}
            aria-label="关闭"
            className="rounded-md px-2 py-1 text-sm text-moon-muted transition-colors hover:bg-white/[0.06] hover:text-moon disabled:opacity-40"
          >
            ✕
          </button>
        </div>

        <form onSubmit={(e) => void handleSubmit(e)} className="mt-5">
          <label className="block text-xs text-moon-muted" htmlFor="import-folder-input">
            文件夹路径
          </label>
          <div className="mt-1.5 flex gap-2">
            <input
              id="import-folder-input"
              value={path}
              onChange={(e) => {
                setPath(e.target.value);
                if (localError) setLocalError(null);
              }}
              placeholder="例如 D:\旅行照片"
              autoFocus
              className="min-w-0 flex-1 rounded-md border border-[var(--border)] bg-black/40 px-3 py-2 font-mono text-sm text-moon outline-none focus:border-gold/50"
            />
            <button
              type="button"
              disabled={scanning}
              onClick={() => void handleBrowse()}
              className="shrink-0 rounded-md border border-[var(--border)] bg-white/[0.04] px-3 py-2 text-xs text-moon transition-colors hover:border-gold/50 hover:text-gold disabled:opacity-40"
            >
              浏览…
            </button>
          </div>

          {localError && (
            <p
              role="alert"
              className="mt-3 rounded-md border border-red-400/30 bg-red-500/10 px-3 py-2 text-xs text-red-200"
            >
              {localError}
            </p>
          )}

          <div className="mt-6 flex items-center justify-end gap-2">
            <button
              type="button"
              onClick={close}
              disabled={scanning}
              className="rounded-md border border-[var(--border)] px-4 py-2 text-xs text-moon-muted transition-colors hover:text-moon disabled:opacity-40"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={scanning || !path.trim()}
              className="rounded-md bg-gold px-4 py-2 text-xs font-medium text-ink transition-colors duration-200 ease-cinema hover:bg-[#e3c08e] disabled:opacity-40"
            >
              {scanning ? "导入中…" : "开始导入"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
