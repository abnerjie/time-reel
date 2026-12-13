import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import "./styles/index.css";
import { IMPORT_VISUALS } from "@/components/importProgress/ImportProgress";
import { ImportProgress } from "@/components/importProgress/ImportProgress";
import { Onboarding } from "@/pages/Onboarding";
import { useLibrary } from "@/stores/library";

function Gallery() {
  const [percent, setPercent] = useState<number | null>(null);
  const [unknown, setUnknown] = useState(true);

  useEffect(() => {
    let p = 0;
    const id = window.setInterval(() => {
      p += 1.5;
      if (p > 100) p = 0;
      setPercent(Math.round(p));
      setUnknown(p < 8);
    }, 90);
    return () => window.clearInterval(id);
  }, []);

  const forcedUnknown = new URLSearchParams(window.location.search).has("unknown");

  return (
    <div style={{ padding: 24, display: "grid", gap: 22, maxWidth: 460 }}>
      {IMPORT_VISUALS.map((v) => (
        <div key={v.id}>
          <div style={{ fontSize: 11, color: "var(--fg-muted)", marginBottom: 6 }}>
            {v.id} · {v.label}
          </div>
          <ImportProgress
            percent={forcedUnknown || unknown ? null : percent}
            progress={{ total: 892, done: Math.round(((percent ?? 0) / 100) * 892), current: "IMG_0816.HEIC" }}
            visualId={v.id}
          />
        </div>
      ))}
    </div>
  );
}

/** 把真实 Onboarding 页面按"正在导入"的状态渲染出来（不连 Tauri） */
function OnboardingPreview() {
  useLibrary.setState({
    scanning: true,
    progress: { total: 892, done: 67, current: "IMG_0816.HEIC" },
    storageInfo: null,
    lastScan: null,
    scanError: null,
  });
  return (
    <div style={{ height: "100vh" }}>
      <Onboarding />
    </div>
  );
}

const page = new URLSearchParams(window.location.search).get("page");
createRoot(document.getElementById("root")!).render(
  page === "onboarding" ? <OnboardingPreview /> : <Gallery />,
);
