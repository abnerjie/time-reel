import { describe, expect, it } from "vitest";
import { ReelPhysics } from "./physics";

function make(opts: Partial<ConstructorParameters<typeof ReelPhysics>[0]> = {}) {
  return new ReelPhysics({ minX: -5000, maxX: 0, ...opts });
}

/** 以固定 dt 驱动直到静止，返回消耗的总时长 ms */
function runUntilIdle(p: ReelPhysics, dt = 16.67, maxMs = 10_000): number {
  let t = 0;
  while (t < maxMs && p.tick(dt)) t += dt;
  return t;
}

describe("ReelPhysics", () => {
  it("惯性滚动在摩擦下停止，且停止于界内", () => {
    const p = make();
    p.jumpTo(-100);
    p.release(-2); // 向左猛甩
    runUntilIdle(p);
    expect(p.state).toBe("idle");
    expect(p.v).toBe(0);
    expect(p.x).toBeGreaterThanOrEqual(-5000);
    expect(p.x).toBeLessThanOrEqual(0);
  });

  it("拖拽越界产生橡皮筋阻尼", () => {
    const p = make();
    p.jumpTo(0);
    p.beginDrag();
    p.dragBy(100); // 向右拖出右边界
    expect(p.x).toBeGreaterThan(0);
    expect(p.x).toBeLessThan(40); // 0 + 100*0.3
    p.release(0);
    expect(p.state).toBe("snapping");
    runUntilIdle(p);
    expect(p.x).toBe(0); // 回弹到边界
  });

  it("惯性出界后吸附回边界", () => {
    const p = make();
    p.jumpTo(-10);
    p.release(4); // 向右甩出界
    runUntilIdle(p);
    expect(p.x).toBe(0);
    expect(p.state).toBe("idle");
  });

  it("snapTo 收敛到目标位置", () => {
    const p = make();
    p.jumpTo(-3000);
    p.snapTo(-1234.5);
    runUntilIdle(p);
    expect(p.x).toBeCloseTo(-1234.5, 3);
  });

  it("帧率无关：60Hz 与 120Hz 模拟的位移近似一致", () => {
    const a = make();
    a.jumpTo(-100);
    a.release(-2);
    const b = make();
    b.jumpTo(-100);
    b.release(-2);
    // a: 60Hz × 60帧 = 1s；b: 120Hz × 120帧 = 1s
    for (let i = 0; i < 60; i++) a.tick(16.6667);
    for (let i = 0; i < 120; i++) b.tick(8.3333);
    expect(Math.abs(a.x - b.x)).toBeLessThan(1); // 1px 容差
  });

  it("滚轮冲量累积并被速度上限截断", () => {
    const p = make({ maxVelocity: 4 });
    p.jumpTo(-2500);
    for (let i = 0; i < 50; i++) p.impulse(-1);
    expect(Math.abs(p.v)).toBeLessThanOrEqual(4);
    p.tick(16.67);
    expect(p.x).toBeLessThan(-2500);
  });

  it("jumpTo 立即定位且清除运动状态", () => {
    const p = make();
    p.release(-3);
    p.tick(16.67);
    p.jumpTo(-400);
    expect(p.x).toBe(-400);
    expect(p.v).toBe(0);
    expect(p.state).toBe("idle");
  });
});
