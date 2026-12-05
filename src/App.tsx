import { useEffect } from "react";
import { HashRouter, Route, Routes, Navigate, Outlet } from "react-router-dom";
import { bootstrapLibrary, useLibrary } from "@/stores/library";
import { Sidebar } from "@/components/Sidebar";
import { TopBar } from "@/components/TopBar";
import { HomePage } from "@/pages/HomePage";
import { PlayerPage } from "@/pages/PlayerPage";
import { Onboarding } from "@/pages/Onboarding";
import { FavoritesPage } from "@/pages/FavoritesPage";
import { TimelinePage } from "@/pages/TimelinePage";

/** 带侧栏/顶栏的应用壳（布局路由，内容经 Outlet 渲染） */
function ShellLayout() {
  const libraryPath = useLibrary((s) => s.libraryPath);
  const startScan = useLibrary((s) => s.startScan);
  return (
    <div className="relative flex h-full">
      <Sidebar />
      <div className="flex min-w-0 flex-1 flex-col">
        <TopBar onRescan={() => libraryPath && void startScan(libraryPath)} />
        <main className="min-h-0 flex-1">
          <Outlet />
        </main>
      </div>
      <div className="cinema-grain" />
      <div className="cinema-vignette" />
    </div>
  );
}

export default function App() {
  const initialized = useLibrary((s) => s.initialized);
  const libraryPath = useLibrary((s) => s.libraryPath);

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

  if (!libraryPath) {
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
          <Route path="/favorites" element={<FavoritesPage />} />
        </Route>
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </HashRouter>
  );
}
