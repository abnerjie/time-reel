/** 照片网格多选状态与交互计算（纯函数，支持 Ctrl 点选 / Shift 范围选 / 全选 / 右键智能选区） */

export interface SelectionState {
  selectedIds: Set<number>;
  anchorId: number | null;
}

export function createEmptySelection(): SelectionState {
  return { selectedIds: new Set<number>(), anchorId: null };
}

/** 仅选中单张照片，并将其设为新的范围选锚点 */
export function selectOnlyPhoto(photoId: number): SelectionState {
  return {
    selectedIds: new Set<number>([photoId]),
    anchorId: photoId,
  };
}

/** Ctrl/Meta 点选或点击勾选角标：切换单张选中状态 */
export function toggleSelectPhoto(state: SelectionState, photoId: number): SelectionState {
  const next = new Set(state.selectedIds);
  if (next.has(photoId)) {
    next.delete(photoId);
  } else {
    next.add(photoId);
  }
  return {
    selectedIds: next,
    anchorId: photoId,
  };
}

/**
 * Shift 范围选择：从锚点（若锚点不在当前列表则从目标自身）到目标照片的闭区间。
 * - additive=false（普通 Shift+点击）：用新区间替换当前选区（与 digiKam / 资源管理器一致）
 * - additive=true（Ctrl+Shift+点击）：在现有选区基础上追加该区间
 */
export function selectRangeToPhoto(
  state: SelectionState,
  orderedIds: number[],
  targetId: number,
  additive = false,
): SelectionState {
  const targetIdx = orderedIds.indexOf(targetId);
  if (targetIdx < 0) {
    return state;
  }

  const anchorIdx = state.anchorId != null ? orderedIds.indexOf(state.anchorId) : -1;
  if (anchorIdx < 0) {
    const next = additive ? new Set(state.selectedIds) : new Set<number>();
    next.add(targetId);
    return { selectedIds: next, anchorId: targetId };
  }

  const start = Math.min(anchorIdx, targetIdx);
  const end = Math.max(anchorIdx, targetIdx);
  const next = additive ? new Set(state.selectedIds) : new Set<number>();
  for (let i = start; i <= end; i++) {
    next.add(orderedIds[i]);
  }
  return {
    selectedIds: next,
    anchorId: state.anchorId,
  };
}

/** 全选当前网格内的所有照片 */
export function selectAllPhotos(orderedIds: number[]): SelectionState {
  return {
    selectedIds: new Set<number>(orderedIds),
    anchorId: orderedIds.length > 0 ? orderedIds[0] : null,
  };
}

/** 反选当前网格内的照片 */
export function invertSelection(state: SelectionState, orderedIds: number[]): SelectionState {
  const next = new Set<number>();
  for (const id of orderedIds) {
    if (!state.selectedIds.has(id)) {
      next.add(id);
    }
  }
  return {
    selectedIds: next,
    anchorId: next.size > 0 ? orderedIds.find((id) => next.has(id)) ?? null : null,
  };
}

/**
 * 右键菜单打开时解析目标照片集合（对齐 digiKam / 资源管理器习惯）：
 * - 右键点击的照片已在当前选区中：保留现有多选，对全部已选照片生效
 * - 右键点击的照片不在当前选区中：切换为仅选中该张照片，对其单独生效
 */
export function resolveContextMenuSelection(
  state: SelectionState,
  orderedIds: number[],
  clickedId: number,
): { nextSelection: SelectionState; targetIds: number[] } {
  if (state.selectedIds.has(clickedId)) {
    const orderedSelected = orderedIds.filter((id) => state.selectedIds.has(id));
    return {
      nextSelection: state,
      targetIds: orderedSelected.length > 0 ? orderedSelected : [clickedId],
    };
  }
  return {
    nextSelection: selectOnlyPhoto(clickedId),
    targetIds: [clickedId],
  };
}

/** 列表变化（删除/切换月份/取消收藏）后移除已不在视图中的 ID */
export function pruneSelection(
  state: SelectionState,
  validIds: Set<number>,
): SelectionState {
  if (state.selectedIds.size === 0 && state.anchorId === null) {
    return state;
  }
  let changed = false;
  const next = new Set<number>();
  for (const id of state.selectedIds) {
    if (validIds.has(id)) {
      next.add(id);
    } else {
      changed = true;
    }
  }
  const nextAnchor = state.anchorId !== null && validIds.has(state.anchorId) ? state.anchorId : null;
  if (nextAnchor !== state.anchorId) {
    changed = true;
  }
  if (!changed) {
    return state;
  }
  return { selectedIds: next, anchorId: nextAnchor };
}
