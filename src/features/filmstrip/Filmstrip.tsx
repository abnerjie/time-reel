import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import clsx from "clsx";
import type { PhotoSummary } from "@/types";
import { thumbUrl } from "@/services/api";
import { ReelPhysics, clamp } from "./physics";

/** 齿孔带背景（圆角矩形孔，repeat-x） */
const SPROCKET_BG =
  "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='26' height='20'%3E%3Crect x='7' y='4' width='12' height='12' rx='2.5' fill='%23000000'/%3E%3Crect x='7' y='4' width='12' height='1' rx='0.5' fill='rgba(245,241,232,0.10)'/%3E%3C/svg%3E\")";

const SPROCKET_H = 20; // 上下齿孔带高度
const GAP = 10; // 画幅间距
const CLICK_SLOP = 5; // 位移小于此值视为点击
const CENTER_SYNC_MS = 100; // 当前帧同步节流
const MIN_ASPECT = 0.66; // 竖图最窄（约 2:3）
const MAX_ASPECT = 2.4; // 横图最宽

export interface FilmstripProps {
  photos: PhotoSummary[];
  height?: number;
  /** 点击画幅（进入全屏） */
  onPhotoClick?: (photo: PhotoSummary) => void;
  /** 当前居中帧变化（≤10Hz 节流，供信息面板） */
  onCenterChange?: (photo: PhotoSummary) => void;
  /** 外部定位请求：变化时滚动到该照片 */
  focusId?: number | null;
  autoPlay?: boolean;
  playSpeed?: number; // 0.5 | 1 | 2 | 4
  keyboard?: boolean;
  className?: string;
}

interface FrameGeom {
  left: number; // 画幅左缘在轨道内容中的 x
  width: number;
  center: number;
}

export function Filmstrip({
  photos,
  height = 168,
  onPhotoClick,
  onCenterChange,
  focusId = null,
  autoPlay = false,
  playSpeed = 1,
  keyboard = true,
  className,
}: FilmstripProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const reelRef = useRef<HTMLDivElement>(null);
  const topBandRef = useRef<HTMLDivElement>(null);
  const bottomBandRef = useRef<HTMLDivElement>(null);
  const frameEls = useRef(new Map<number, HTMLDivElement>());
  const physicsRef = useRef<ReelPhysics | null>(null);
  const rafRef = useRef(0);
  const lastTsRef = useRef(0);
  const dragSamples = useRef<{ t: number; x: number }[]>([]);
  const dragMoved = useRef(0);
  const pointerDown = useRef(false);
  const lastCenterSync = useRef(0);
  const lastCenterIdx = useRef(-1);

  const [viewportW, setViewportW] = useState(0);
  const [playing, setPlaying] = useState(autoPlay);
  const [speed, setSpeed] = useState(playSpeed);
  const [view, setView] = useState<{ start: number; end: number }>({
    start: 0,
    end: 0,
  });

  const trackH = height - SPROCKET_H * 2 - 12; // 画幅区高度（上下留 6px 片基）

  /** 画幅几何：宽高比 × 轨道高，前缀和定位（aspect 夹紧避免超窄/超宽帧） */
  const frames = useMemo<FrameGeom[]>(() => {
    let cursor = GAP;
    return photos.map((p) => {
      const rawAspect =
        p.width && p.height && p.width > 0 && p.height > 0
          ? p.width / p.height
          : 4 / 3;
      // 极端竖图不压成线，极端横图不撑满屏
      const aspect = Math.min(Math.max(rawAspect, MIN_ASPECT), MAX_ASPECT);
      const width = Math.round(aspect * trackH);
      const g = { left: cursor, width, center: cursor + width / 2 };
      cursor += width + GAP;
      return g;
    });
  }, [photos, trackH]);

  const totalW = frames.length > 0 ? cursor_end(frames) : 0;

  /** 重建物理边界 */
  useEffect(() => {
    if (viewportW <= 0 || frames.length === 0) return;
    const vc = viewportW / 2;
    const minX = vc - frames[frames.length - 1].center;
    const maxX = vc - frames[0].center;
    if (!physicsRef.current) {
      physicsRef.current = new ReelPhysics({ minX, maxX });
    } else {
      physicsRef.current.setBounds(minX, maxX);
    }
    updateWindow();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [frames, viewportW]);

  /** 监听容器尺寸 */
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setViewportW(el.clientWidth));
    ro.observe(el);
    setViewportW(el.clientWidth);
    return () => ro.disconnect();
  }, []);

  /** 二分查找可视窗口（±2 帧） */
  const updateWindow = useCallback(() => {
    const p = physicsRef.current;
    if (!p || frames.length === 0 || viewportW <= 0) return;
    const left = -p.x - 2 * (trackH + GAP);
    const right = -p.x + viewportW + 2 * (trackH + GAP);
    let lo = 0;
    let hi = frames.length - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (frames[mid].center < left) lo = mid + 1;
      else hi = mid;
    }
    const start = lo;
    lo = start;
    hi = frames.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (frames[mid].center > right) hi = mid - 1;
      else lo = mid;
    }
    setView((w) => (w.start === start && w.end === lo ? w : { start, end: lo }));
  }, [frames, viewportW, trackH]);

  /** 应用 x 到 DOM（只写 style，不触发 React 渲染） */
  const applyX = useCallback(
    (x: number) => {
      if (reelRef.current) {
        reelRef.current.style.transform = `translate3d(${x}px,0,0)`;
      }
      // 齿孔随胶片移动
      for (const band of [topBandRef.current, bottomBandRef.current]) {
        if (band) band.style.backgroundPositionX = `${x % 26}px`;
      }
      // 中心高亮：与视口中心距离 → scale/亮度插值
      const vc = viewportW / 2;
      const falloff = viewportW * 0.5;
      frameEls.current.forEach((el, idx) => {
        const f = frames[idx];
        if (!f) return;
        const d = Math.abs(f.center + x - vc);
        const t = clamp(d / falloff, 0, 1);
        const scale = 1 - t * 0.15;
        const bright = 1 - t * 0.45;
        el.style.transform = `scale(${scale.toFixed(3)})`;
        el.style.filter = `brightness(${bright.toFixed(3)})`;
        el.style.zIndex = d < 1 ? "2" : "1";
      });
    },
    [frames, viewportW],
  );

  /** rAF 主循环：仅在运动时运行 */
  const loop = useCallback(
    (ts: number) => {
      const p = physicsRef.current;
      if (!p) return;
      const dt = lastTsRef.current ? ts - lastTsRef.current : 16.67;
      lastTsRef.current = ts;
      const moving = p.tick(Math.min(dt, 50)); // 防后台标签页 dt 爆炸
      applyX(p.x);
      updateWindow();
      // 当前帧节流同步
      const now = performance.now();
      if (onCenterChange && now - lastCenterSync.current > CENTER_SYNC_MS) {
        lastCenterSync.current = now;
        const idx = nearestFrame(frames, -p.x + viewportW / 2);
        if (idx >= 0 && idx !== lastCenterIdx.current) {
          lastCenterIdx.current = idx;
          onCenterChange(photos[idx]);
        }
      }
      if (moving) {
        rafRef.current = requestAnimationFrame(loop);
      } else {
        lastTsRef.current = 0;
      }
    },
    [applyX, updateWindow, frames, photos, viewportW, onCenterChange],
  );

  const kick = useCallback(() => {
    cancelAnimationFrame(rafRef.current);
    lastTsRef.current = 0;
    rafRef.current = requestAnimationFrame(loop);
  }, [loop]);

  /** 拖拽：Pointer Events 统一鼠标/触控 */
  const onPointerDown = useCallback(
    (e: React.PointerEvent) => {
      const p = physicsRef.current;
      if (!p) return;
      pointerDown.current = true;
      dragMoved.current = 0;
      dragSamples.current = [{ t: performance.now(), x: e.clientX }];
      p.beginDrag();
      (e.target as HTMLElement).setPointerCapture?.(e.pointerId);
    },
    [],
  );

  const onPointerMove = useCallback(
    (e: React.PointerEvent) => {
      const p = physicsRef.current;
      if (!p || !pointerDown.current) return;
      const samples = dragSamples.current;
      const last = samples[samples.length - 1];
      const dx = e.clientX - last.x;
      dragMoved.current += Math.abs(dx);
      p.dragBy(dx);
      const now = performance.now();
      samples.push({ t: now, x: e.clientX });
      while (samples.length > 2 && now - samples[0].t > 100) samples.shift();
      applyX(p.x);
      updateWindow();
    },
    [applyX, updateWindow],
  );

  const onPointerUp = useCallback(
    (e: React.PointerEvent) => {
      const p = physicsRef.current;
      if (!p || !pointerDown.current) return;
      pointerDown.current = false;
      // 末速度：最近 100ms 样本加权
      const samples = dragSamples.current;
      let v = 0;
      if (samples.length >= 2) {
        const first = samples[0];
        const last = samples[samples.length - 1];
        const dt = last.t - first.t;
        if (dt > 0) v = ((e.clientX - first.x) / dt) * 0.8;
      }
      p.release(v);
      // 松手后吸附到最近画幅中心
      if (p.state === "flinging" || p.state === "idle") {
        const idx = nearestFrame(frames, -p.x - p.v * 240 + viewportW / 2);
        if (idx >= 0) p.snapTarget = viewportW / 2 - frames[idx].center;
      }
      kick();
      // 点击判定：坐标必须相对轨道容器（offsetX 是相对内层 img 的，会错位）
      if (dragMoved.current < CLICK_SLOP && onPhotoClick) {
        const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
        const localX = e.clientX - rect.left;
        const idx = frameAt(frames, -p.x + localX);
        if (idx >= 0) onPhotoClick(photos[idx]);
      }
    },
    [frames, photos, viewportW, kick, onPhotoClick],
  );

  /** 滚轮 → 横向冲量（非 passive 监听以 preventDefault） */
  useEffect(() => {
    const el = containerRef.current;
    const p = physicsRef.current;
    if (!el || !p) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
      physicsRef.current?.impulse(-delta * 0.0022);
      kick();
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [kick]);

  /** 键盘 ←/→ 切帧 */
  useEffect(() => {
    if (!keyboard) return;
    const onKey = (e: KeyboardEvent) => {
      const p = physicsRef.current;
      if (!p || frames.length === 0) return;
      if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
      const vc = viewportW / 2;
      const cur = nearestFrame(frames, -p.x + vc);
      const next = clamp(cur + (e.key === "ArrowRight" ? 1 : -1), 0, frames.length - 1);
      p.snapTo(vc - frames[next].center);
      kick();
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [keyboard, frames, viewportW, kick]);

  /** 自动播放：按速度推进到下一帧 */
  useEffect(() => {
    if (!playing || frames.length === 0) return;
    const interval = 2400 / speed;
    const id = window.setInterval(() => {
      const p = physicsRef.current;
      if (!p || p.isDragging) return;
      const vc = viewportW / 2;
      const cur = nearestFrame(frames, -p.x + vc);
      const next = cur + 1 >= frames.length ? 0 : cur + 1; // 循环
      p.snapTo(vc - frames[next].center);
      kick();
    }, interval);
    return () => window.clearInterval(id);
  }, [playing, speed, frames, viewportW, kick]);

  /** 外部定位请求 */
  useEffect(() => {
    if (focusId == null) return;
    const idx = photos.findIndex((p) => p.id === focusId);
    if (idx < 0) return;
    const p = physicsRef.current;
    if (!p || frames.length === 0) return;
    p.jumpTo(viewportW / 2 - frames[idx].center);
    applyX(p.x);
    updateWindow();
  }, [focusId, photos, frames, viewportW, applyX, updateWindow]);

  /** 卸载清理 */
  useEffect(() => () => cancelAnimationFrame(rafRef.current), []);

  /** 初始布局完成后：应用初始位移并同步居中帧（信息面板首屏即有效） */
  useEffect(() => {
    const p = physicsRef.current;
    if (!p || viewportW <= 0 || frames.length === 0) return;
    applyX(p.x);
    const idx = nearestFrame(frames, -p.x + viewportW / 2);
    if (idx >= 0) {
      lastCenterIdx.current = idx;
      onCenterChange?.(photos[idx]);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [viewportW, frames.length]);

  const visible = frames.slice(view.start, view.end + 1);

  return (
    <div
      ref={containerRef}
      className={clsx(
        "relative w-full select-none overflow-hidden",
        "cursor-grab active:cursor-grabbing",
        className,
      )}
      style={{ height }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={() => {
        pointerDown.current = false;
        physicsRef.current?.release(0);
        kick();
      }}
      role="region"
      aria-label="胶片浏览器"
    >
      {/* 轨道底 */}
      <div className="absolute inset-0 bg-[#050607]" />
      {/* 上齿孔带 */}
      <div
        ref={topBandRef}
        className="absolute inset-x-0 top-0 border-b border-white/[0.07]"
        style={{
          height: SPROCKET_H,
          backgroundColor: "#151a22",
          backgroundImage: SPROCKET_BG,
          backgroundRepeat: "repeat-x",
        }}
      />
      {/* 下齿孔带 */}
      <div
        ref={bottomBandRef}
        className="absolute inset-x-0 bottom-0 border-t border-white/[0.07]"
        style={{
          height: SPROCKET_H,
          backgroundColor: "#151a22",
          backgroundImage: SPROCKET_BG,
          backgroundRepeat: "repeat-x",
        }}
      />

      {/* 画幅层（虚拟化：仅可视窗口 ±2 帧） */}
      <div
        ref={reelRef}
        className="absolute will-change-transform"
        style={{ top: SPROCKET_H + 6, height: trackH, width: totalW }}
      >
        {visible.map((f, i) => {
          const idx = view.start + i;
          const photo = photos[idx];
          const src = thumbUrl(photo.thumb_path);
          return (
            <div
              key={photo.id}
              ref={(el) => {
                if (el) frameEls.current.set(idx, el);
                else frameEls.current.delete(idx);
              }}
              className="absolute rounded-[2px] bg-black transition-[filter] duration-75"
              style={{ left: f.left, width: f.width, height: trackH }}
            >
              {src ? (
                <img
                  src={src}
                  alt={photo.file_name}
                  draggable={false}
                  className="h-full w-full object-cover"
                  loading="lazy"
                />
              ) : (
                <div className="flex h-full w-full flex-col items-center justify-center gap-1.5 px-2 text-moon-muted/80">
                  <span className="text-2xl opacity-60">🎞</span>
                  <span className="line-clamp-2 max-w-full break-all text-center text-[9px] leading-tight">
                    {photo.decode_status === "unsupported"
                      ? `HEIC 暂不支持\n${photo.file_name}`
                      : photo.file_name}
                  </span>
                </div>
              )}
              {/* 编号底衬 + 胶片编号 */}
              <div className="pointer-events-none absolute inset-x-0 bottom-0 h-8 bg-gradient-to-t from-black/70 to-transparent" />
              <span className="pointer-events-none absolute bottom-[3px] right-[4px] font-mono text-[10px] font-medium tracking-wider text-gold drop-shadow-[0_1px_2px_rgba(0,0,0,0.9)]">
                {String(idx + 1).padStart(4, "0")}A
              </span>
            </div>
          );
        })}
      </div>

      {/* 中心指示线 */}
      <div className="pointer-events-none absolute inset-y-0 left-1/2 z-[3] w-px bg-gold/50" />

      {/* 左右渐隐暗角 */}
      <div className="pointer-events-none absolute inset-y-0 left-0 z-[4] w-24 bg-gradient-to-r from-ink to-transparent" />
      <div className="pointer-events-none absolute inset-y-0 right-0 z-[4] w-24 bg-gradient-to-l from-ink to-transparent" />

      {/* 播放控制（悬停显现） */}
      <div className="absolute bottom-7 right-3 z-[6] flex items-center gap-2 opacity-0 transition-opacity duration-200 hover:opacity-100 focus-within:opacity-100 [div:hover>&]:opacity-100">
        <button
          className="rounded-full border border-white/10 bg-ink/80 px-3 py-1 text-xs text-moon backdrop-blur hover:border-gold/50 hover:text-gold"
          onClick={(e) => {
            e.stopPropagation();
            setPlaying((v) => !v);
          }}
          onPointerDown={(e) => e.stopPropagation()}
        >
          {playing ? "⏸ 暂停" : "▶ 播放"}
        </button>
        <select
          className="rounded-full border border-white/10 bg-ink/80 px-2 py-1 text-xs text-moon backdrop-blur"
          value={speed}
          onChange={(e) => setSpeed(Number(e.target.value))}
          onPointerDown={(e) => e.stopPropagation()}
          aria-label="播放速度"
        >
          {[0.5, 1, 2, 4].map((s) => (
            <option key={s} value={s}>
              {s}×
            </option>
          ))}
        </select>
      </div>
    </div>
  );
}

function cursor_end(frames: FrameGeom[]): number {
  const last = frames[frames.length - 1];
  return last.left + last.width + GAP;
}

/** 二分：最接近 x 的画幅索引 */
function nearestFrame(frames: FrameGeom[], x: number): number {
  if (frames.length === 0) return -1;
  let lo = 0;
  let hi = frames.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (frames[mid].center < x) lo = mid + 1;
    else hi = mid;
  }
  if (lo > 0 && Math.abs(frames[lo - 1].center - x) < Math.abs(frames[lo].center - x)) {
    return lo - 1;
  }
  return lo;
}

/** x 落在哪个画幅内（点击判定），未命中返回 -1 */
function frameAt(frames: FrameGeom[], x: number): number {
  const idx = nearestFrame(frames, x);
  if (idx < 0) return -1;
  const f = frames[idx];
  return x >= f.left && x <= f.left + f.width ? idx : -1;
}
