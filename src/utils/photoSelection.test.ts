import { describe, expect, it } from "vitest";
import {
  createEmptySelection,
  invertSelection,
  pruneSelection,
  resolveContextMenuSelection,
  selectAllPhotos,
  selectOnlyPhoto,
  selectRangeToPhoto,
  toggleSelectPhoto,
} from "./photoSelection";

describe("photoSelection", () => {
  const ordered = [10, 20, 30, 40, 50];

  it("supports Ctrl toggle selection and updates anchor", () => {
    let s = createEmptySelection();
    s = toggleSelectPhoto(s, 20);
    expect([...s.selectedIds]).toEqual([20]);
    expect(s.anchorId).toBe(20);

    s = toggleSelectPhoto(s, 40);
    expect([...s.selectedIds]).toEqual([20, 40]);
    expect(s.anchorId).toBe(40);

    s = toggleSelectPhoto(s, 20);
    expect([...s.selectedIds]).toEqual([40]);
    expect(s.anchorId).toBe(20);
  });

  it("supports Shift range selection (forward, backward, and additive)", () => {
    const start = selectOnlyPhoto(20);
    const forward = selectRangeToPhoto(start, ordered, 40);
    expect([...forward.selectedIds]).toEqual([20, 30, 40]);
    expect(forward.anchorId).toBe(20);

    // 反向 Shift 范围选（从锚点 20 回到 10）
    const backward = selectRangeToPhoto(forward, ordered, 10);
    expect([...backward.selectedIds]).toEqual([10, 20]);
    expect(backward.anchorId).toBe(20);

    // Ctrl+Shift 追加区间
    const withAnchor = toggleSelectPhoto(selectOnlyPhoto(10), 40);
    const additive = selectRangeToPhoto(withAnchor, ordered, 50, true);
    expect([...additive.selectedIds].sort((a, b) => a - b)).toEqual([10, 40, 50]);
  });

  it("supports select all and invert selection", () => {
    const all = selectAllPhotos(ordered);
    expect([...all.selectedIds]).toEqual(ordered);
    expect(all.anchorId).toBe(10);

    const partial = toggleSelectPhoto(selectOnlyPhoto(10), 30);
    const inverted = invertSelection(partial, ordered);
    expect([...inverted.selectedIds]).toEqual([20, 40, 50]);
  });

  it("resolves context menu selection like digiKam / Explorer", () => {
    const multi = selectRangeToPhoto(selectOnlyPhoto(20), ordered, 40);

    // 右键已在选区中的照片 -> 保留多选，按视觉顺序返回全部已选
    const onSelected = resolveContextMenuSelection(multi, ordered, 30);
    expect(onSelected.targetIds).toEqual([20, 30, 40]);
    expect([...onSelected.nextSelection.selectedIds]).toEqual([20, 30, 40]);

    // 右键不在选区中的照片 -> 切换为单选该张
    const onOutside = resolveContextMenuSelection(multi, ordered, 50);
    expect(onOutside.targetIds).toEqual([50]);
    expect([...onOutside.nextSelection.selectedIds]).toEqual([50]);
    expect(onOutside.nextSelection.anchorId).toBe(50);
  });

  it("prunes removed IDs after deletion or view switch", () => {
    const multi = selectRangeToPhoto(selectOnlyPhoto(10), ordered, 30);
    const pruned = pruneSelection(multi, new Set([20, 40, 50]));
    expect([...pruned.selectedIds]).toEqual([20]);
    expect(pruned.anchorId).toBeNull();
  });
});
