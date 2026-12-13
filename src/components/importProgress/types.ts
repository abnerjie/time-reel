import type { ScanProgress } from "@/types";

/**
 * 导入/扫描等待动效的统一接口。
 *
 * 想加一种新样式：新建一个文件实现这个接口，然后到 `registry.tsx` 里注册一行即可，
 * 不要在 Onboarding / SettingsPage 里写具体的动画代码。
 */
export interface ImportVisualProps {
  /** 0–100 的整数；null 表示总数还没拿到（不确定性阶段） */
  percent: number | null;
  /** 原始进度快照，样式需要文件名/计数时可以读 */
  progress: ScanProgress | null;
  /** 可选：张/秒。给出后样式可以据此调节动画节奏（目前实现忽略） */
  rate?: number | null;
  /** 可选：预计剩余秒数（同上） */
  etaSeconds?: number | null;
  /** 可选：done 长时间没有变化，界面应给出"还在跑"的呼吸感而不是静止 */
  stalled?: boolean;
  className?: string;
}
