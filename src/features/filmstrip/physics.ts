/**
 * 胶片滚动物理引擎（自研，不依赖第三方惯性库）
 *
 * 状态机: idle → dragging → flinging → snapping → idle
 * 帧率无关: 所有积分基于 dt(ms)，120Hz 与 60Hz 手感一致。
 */

export type ReelState = "idle" | "dragging" | "flinging" | "snapping";

export interface ReelPhysicsOptions {
  /** 滚动边界（px）。x 为轨道内容位移，取值 [minX, maxX] */
  minX: number;
  maxX: number;
  /** 每 16.67ms 的速度保留系数，默认 0.94 */
  friction?: number;
  /** 速度上限 px/ms，默认 4 */
  maxVelocity?: number;
  /** 低于该速度(px/ms)转入吸附，默认 0.05 */
  stopVelocity?: number;
  /** 橡皮筋阻尼 0..1，默认 0.3 */
  rubberBand?: number;
  /** 吸附时间常数 ms，默认 90（越小越快） */
  snapTau?: number;
}

export class ReelPhysics {
  x = 0;
  v = 0;
  state: ReelState = "idle";
  /** 吸附目标（由外部根据最近画幅中心设置） */
  snapTarget: number | null = null;

  private minX: number;
  private maxX: number;
  private friction: number;
  private maxV: number;
  private stopV: number;
  private rubber: number;
  private snapTau: number;

  constructor(opts: ReelPhysicsOptions) {
    this.minX = opts.minX;
    this.maxX = opts.maxX;
    this.friction = opts.friction ?? 0.94;
    this.maxV = opts.maxVelocity ?? 4;
    this.stopV = opts.stopVelocity ?? 0.05;
    this.rubber = opts.rubberBand ?? 0.3;
    this.snapTau = opts.snapTau ?? 90;
    this.x = this.maxX; // 默认停在起点
  }

  setBounds(minX: number, maxX: number): void {
    this.minX = minX;
    this.maxX = maxX;
    this.x = clamp(this.x, this.minX, this.maxX);
  }

  /** 直接定位（无动画），用于跳转指定照片 */
  jumpTo(x: number): void {
    this.x = clamp(x, this.minX, this.maxX);
    this.v = 0;
    this.state = "idle";
    this.snapTarget = null;
  }

  beginDrag(): void {
    this.state = "dragging";
    this.v = 0;
    this.snapTarget = null;
  }

  /** 拖拽位移增量；越界时按橡皮筋阻尼 */
  dragBy(delta: number): void {
    if (this.state !== "dragging") this.beginDrag();
    const next = this.x + delta;
    if (next > this.maxX) {
      this.x = this.maxX + (next - this.maxX) * this.rubber;
    } else if (next < this.minX) {
      this.x = this.minX + (next - this.minX) * this.rubber;
    } else {
      this.x = next;
    }
  }

  /** 松手：以末速度进入惯性（速度截断到上限） */
  release(velocity: number): void {
    this.v = clamp(velocity, -this.maxV, this.maxV);
    // 橡皮筋拉伸状态下松手：直接吸附回界内
    if (this.x > this.maxX) {
      this.snapTarget = this.maxX;
      this.state = "snapping";
    } else if (this.x < this.minX) {
      this.snapTarget = this.minX;
      this.state = "snapping";
    } else {
      this.state = Math.abs(this.v) > 1e-4 ? "flinging" : "idle";
    }
  }

  /** 滚轮冲量注入（drag 中不应调用） */
  impulse(velocity: number): void {
    if (this.state === "dragging") return;
    this.v = clamp(this.v + velocity, -this.maxV, this.maxV);
    this.snapTarget = null;
    if (this.state !== "snapping") this.state = "flinging";
  }

  /** 请求吸附到指定位置（如键盘 ←/→ 切帧） */
  snapTo(target: number): void {
    this.snapTarget = clamp(target, this.minX, this.maxX);
    this.state = "snapping";
  }

  /**
   * 推进一帧。返回是否仍在运动（调用方据此决定是否继续 rAF）。
   */
  tick(dtMs: number): boolean {
    if (dtMs <= 0) return this.state !== "idle";
    switch (this.state) {
      case "idle":
      case "dragging":
        return this.state === "dragging";

      case "flinging": {
        // 摩擦视为连续指数衰减，解析积分 —— 与步长无关，严格帧率无关
        const lam = -Math.log(this.friction) / 16.67; // 每 ms 衰减率
        const decay = Math.exp(-lam * dtMs);
        this.x += (this.v * (1 - decay)) / lam;
        this.v *= decay;
        if (this.x > this.maxX || this.x < this.minX) {
          // 出界 → 吸附回边界
          this.snapTarget = this.x > this.maxX ? this.maxX : this.minX;
          this.state = "snapping";
          break;
        }
        if (Math.abs(this.v) < this.stopV) {
          this.v = 0;
          this.state = this.snapTarget != null ? "snapping" : "idle";
        }
        return true;
      }

      case "snapping": {
        if (this.snapTarget == null) {
          this.state = "idle";
          return false;
        }
        const k = 1 - Math.exp(-dtMs / this.snapTau);
        this.x += (this.snapTarget - this.x) * k;
        if (Math.abs(this.snapTarget - this.x) < 0.5) {
          this.x = this.snapTarget;
          this.snapTarget = null;
          this.v = 0;
          this.state = "idle";
          return false;
        }
        return true;
      }
    }
    // 只有 flinging 的出界 break 能走到这里，此时必为 snapping（仍在运动）
    return true;
  }

  get isDragging(): boolean {
    return this.state === "dragging";
  }
}

export function clamp(v: number, lo: number, hi: number): number {
  return v < lo ? lo : v > hi ? hi : v;
}
