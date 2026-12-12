import { useCallback, useEffect, useMemo } from "react";
import { useNavigate } from "react-router-dom";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import { InfoPanel } from "@/components/InfoPanel";
import type { PhotoSummary } from "@/types";

export function HomePage() {
  const photos = useLibrary((s) => s.photos);
  const activeTagIds = useLibrary((s) => s.activeTagIds);
  const tagFilterMode = useLibrary((s) => s.tagFilterMode);
  const selectedPhotoIds = useLibrary((s) => s.selectedPhotoIds);
  const pickAndImportFolder = useLibrary((s) => s.pickAndImportFolder);
  const clearTagFilter = useLibrary((s) => s.clearTagFilter);
  const navigate = useNavigate();

  // 单选网格照片时在右侧展示该照片信息与标签（删除或移动后自动同步）
  const infoPhoto = useMemo(() => {
    if (selectedPhotoIds.length === 1) {
      return photos.find((p) => p.id === selectedPhotoIds[0]) ?? null;
    }
    return null;
  }, [photos, selectedPhotoIds]);

  const openPlayer = useCallback(
    (p: PhotoSummary) => navigate(`/player/${p.id}`),
    [navigate],
  );

  // Esc 清除标签筛选（原侧栏标签面板的快捷键，现由首页承担）：
  // 输入框编辑、弹窗/菜单打开、或网格中有选中照片时，Esc 优先用于它们
  const hasTagFilter = activeTagIds.length > 0;
  useEffect(() => {
    if (!hasTagFilter) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const el = e.target;
      if (
        el instanceof HTMLElement &&
        (el.tagName === "INPUT" ||
          el.tagName === "TEXTAREA" ||
          el.tagName === "SELECT" ||
          el.isContentEditable)
      ) {
        return;
      }
      if (document.querySelector('[role="dialog"]') || document.querySelector('[role="menu"]')) {
        return;
      }
      if (useLibrary.getState().selectedPhotoIds.length > 0) return;
      clearTagFilter();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [hasTagFilter, clearTagFilter]);

  return (
    <div className="relative flex h-full">
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="min-h-0 flex-1 overflow-y-auto">
          <PhotoGrid
            photos={photos}
            activeTagIds={activeTagIds}
            tagFilterMode={tagFilterMode}
            grouped
            onOpen={openPlayer}
            onImport={() => void pickAndImportFolder()}
          />
        </div>
      </div>
      <InfoPanel
        photoId={infoPhoto?.id ?? null}
        refreshKey={infoPhoto?.file_path}
      />
    </div>
  );
}
