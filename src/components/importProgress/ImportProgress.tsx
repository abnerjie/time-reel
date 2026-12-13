import { DEFAULT_IMPORT_VISUAL_ID, getImportVisual } from "./registry";
import type { ImportVisualProps } from "./types";

export interface ImportProgressProps extends ImportVisualProps {
  /** 覆盖默认样式；不传则用 registry 里的 DEFAULT_IMPORT_VISUAL_ID */
  visualId?: string;
}

/**
 * 导入等待动效的唯一入口。
 * 页面只关心"进度是什么"，具体画成胶片还是毛毛虫由 registry 决定。
 */
export function ImportProgress({ visualId = DEFAULT_IMPORT_VISUAL_ID, ...rest }: ImportProgressProps) {
  const { Component } = getImportVisual(visualId);
  return <Component {...rest} />;
}

export { IMPORT_VISUALS, DEFAULT_IMPORT_VISUAL_ID, getImportVisual } from "./registry";
export type { ImportVisualProps } from "./types";
export type { ImportVisualEntry } from "./registry";
