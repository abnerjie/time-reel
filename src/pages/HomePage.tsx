import { useCallback, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import { InfoPanel } from "@/components/InfoPanel";
import { Filmstrip } from "@/features/filmstrip/Filmstrip";
import type { PhotoSummary } from "@/types";

export function HomePage() {
  const photos = useLibrary((s) => s.photos);
  const activeTagIds = useLibrary((s) => s.activeTagIds);
  const tagFilterMode = useLibrary((s) => s.tagFilterMode);
  const selectedPhotoIds = useLibrary((s) => s.selectedPhotoIds);
  const pickAndImportFolder = useLibrary((s) => s.pickAndImportFolder);
  const navigate = useNavigate();
  const [centerPhoto, setCenterPhoto] = useState<PhotoSummary | null>(null);
  const [focusId, setFocusId] = useState<number | null>(null);

  // 确保删除或移动后，右侧信息面板立即同步最新记录（已删除则清空）
  const activeCenterPhoto = useMemo(
    () => (centerPhoto ? photos.find((p) => p.id === centerPhoto.id) ?? null : null),
    [centerPhoto, photos],
  );

  // 单选网格照片时优先在右侧展示该照片信息与标签，否则沿用底部胶片中心照片
  const infoPhoto = useMemo(() => {
    if (selectedPhotoIds.length === 1) {
      return photos.find((p) => p.id === selectedPhotoIds[0]) ?? activeCenterPhoto;
    }
    return activeCenterPhoto;
  }, [activeCenterPhoto, photos, selectedPhotoIds]);

  const openPlayer = useCallback(
    (p: PhotoSummary) => navigate(`/player/${p.id}`),
    [navigate],
  );

  const locate = useCallback((p: PhotoSummary) => setFocusId(p.id), []);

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
            onLocate={locate}
            onImport={() => void pickAndImportFolder()}
          />
        </div>
        {photos.length > 0 && (
          <div className="shrink-0 border-t border-[var(--border)]">
            <Filmstrip
              photos={photos}
              height={168}
              onPhotoClick={openPlayer}
              onCenterChange={setCenterPhoto}
              focusId={focusId}
            />
          </div>
        )}
      </div>
      <InfoPanel
        photoId={infoPhoto?.id ?? null}
        refreshKey={infoPhoto?.file_path}
      />
    </div>
  );
}
