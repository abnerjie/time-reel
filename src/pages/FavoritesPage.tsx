import { useMemo } from "react";
import { useNavigate } from "react-router-dom";
import { useLibrary } from "@/stores/library";
import { PhotoGrid } from "@/components/PhotoGrid";
import type { PhotoSummary } from "@/types";

export function FavoritesPage() {
  const photos = useLibrary((s) => s.photos);
  const navigate = useNavigate();
  const favorites = useMemo(() => photos.filter((p) => p.is_favorite), [photos]);

  return (
    <div className="h-full overflow-y-auto">
      <div className="px-6 pt-6">
        <h2 className="font-serif text-2xl text-moon">我的收藏</h2>
        <p className="mt-1 text-xs text-moon-muted">{favorites.length} 张</p>
      </div>
      <PhotoGrid
        photos={favorites}
        onOpen={(p: PhotoSummary) => navigate(`/player/${p.id}`)}
      />
    </div>
  );
}
