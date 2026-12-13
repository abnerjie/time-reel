import { describe, expect, it } from "vitest";
import { DEFAULT_IMPORT_VISUAL_ID, IMPORT_VISUALS, getImportVisual } from "./registry";

describe("importProgress registry", () => {
  it("默认样式在注册表里", () => {
    expect(IMPORT_VISUALS.some((v) => v.id === DEFAULT_IMPORT_VISUAL_ID)).toBe(true);
  });

  it("id 唯一", () => {
    const ids = IMPORT_VISUALS.map((v) => v.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("每个样式都有 label/hint 和组件", () => {
    for (const v of IMPORT_VISUALS) {
      expect(v.label.length).toBeGreaterThan(0);
      expect(v.hint.length).toBeGreaterThan(0);
      expect(typeof v.Component).toBe("function");
    }
  });

  it("未知 id 回落到默认样式而不是抛错", () => {
    expect(getImportVisual("nope-not-registered").id).toBe(DEFAULT_IMPORT_VISUAL_ID);
    expect(getImportVisual().id).toBe(DEFAULT_IMPORT_VISUAL_ID);
  });
});
