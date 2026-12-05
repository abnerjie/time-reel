import { useCallback, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import { InfoPanel } from "@/components/InfoPanel";
import { Filmstrip } from "@/features/filmstrip/Filmstrip";
import type { PhotoSummary } from "@/types";

export function HomePage() {
  const photos = useLibrary((s) => s.photos);
  const navigate = useNavigate();
  const [centerPhoto, setCenterPhoto] = useState<PhotoSummary | null>(null);
  const [focusId, setFocusId] = useState<number | null>(null);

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
            grouped
            onOpen={openPlayer}
            onLocate={locate}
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
      <InfoPanel photoId={centerPhoto?.id ?? null} />
    </div>
  );
}
