import { useEffect } from "react";
import { HashRouter, Route, Routes, Navigate, Outlet } from "react-router-dom";
import { bootstrapLibrary, useLibrary } from "@/stores/library";
import { Sidebar } from "@/components/Sidebar";
import { TopBar } from "@/components/TopBar";
import { ImportFolderModal } from "@/components/ImportFolderModal";
import { HomePage } from "@/pages/HomePage";
import { PlayerPage } from "@/pages/PlayerPage";
import { Onboarding } from "@/pages/Onboarding";
import { FavoritesPage } from "@/pages/FavoritesPage";
import { TimelinePage } from "@/pages/TimelinePage";
import { PlacesPage } from "@/pages/PlacesPage";
import { PeoplePage } from "@/pages/PeoplePage";
import { CollectionsPage } from "@/pages/CollectionsPage";
import { SettingsPage } from "@/pages/SettingsPage";
import { SearchPage } from "@/pages/SearchPage";

/** 带侧栏/顶栏的应用壳（布局路由，内容经 Outlet 渲染） */
function ShellLayout() {
  const pickAndImportFolder = useLibrary((s) => s.pickAndImportFolder);
  const rescanAll = useLibrary((s) => s.rescanAll);
  return (
    <div className="relative flex h-full">
      <Sidebar />
      <div className="flex min-w-0 flex-1 flex-col">
        <TopBar
          onImport={() => void pickAndImportFolder()}
          onRescan={() => void rescanAll()}
        />
        <main className="min-h-0 flex-1">
          <Outlet />
        </main>
      </div>
      <ImportFolderModal />
      <div className="cinema-grain" />
      <div className="cinema-vignette" />
    </div>
  );
}

export default function App() {
  const initialized = useLibrary((s) => s.initialized);
  const libraryPath = useLibrary((s) => s.libraryPath);
  const folders = useLibrary((s) => s.folders);
  const photoCount = useLibrary((s) => s.stats?.photo_count ?? 0);

  useEffect(() => {
    let dispose: (() => void) | undefined;
    bootstrapLibrary().then((d) => (dispose = d));
    return () => dispose?.();
  }, []);

  if (!initialized) {
    return (
      <div className="flex h-full items-center justify-center text-moon-muted">
        <span className="font-serif text-xl">映卷开启中…</span>
      </div>
    );
  }

  const hasLibrary = folders.length > 0 || Boolean(libraryPath) || photoCount > 0;
  if (!hasLibrary) {
    return (
      <>
        <Onboarding />
        <div className="cinema-grain" />
        <div className="cinema-vignette" />
      </>
    );
  }

  return (
    <HashRouter>
      <Routes>
        {/* 全屏播放器：脱离应用壳，沉浸式 */}
        <Route path="/player/:id" element={<PlayerPage />} />
        <Route element={<ShellLayout />}>
          <Route path="/" element={<HomePage />} />
          <Route path="/timeline" element={<TimelinePage />} />
          <Route path="/places" element={<PlacesPage />} />
          <Route path="/people" element={<PeoplePage />} />
          <Route path="/collections" element={<CollectionsPage />} />
          <Route path="/favorites" element={<FavoritesPage />} />
          <Route path="/search" element={<SearchPage />} />
          <Route path="/settings" element={<SettingsPage />} />
        </Route>
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </HashRouter>
  );
}
