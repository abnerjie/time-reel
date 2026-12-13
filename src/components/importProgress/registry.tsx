import type { ComponentType } from "react";
import { FilmStripProgress } from "./FilmStripProgress";
import { CaterpillarProgress } from "./CaterpillarProgress";
import { PlainBarProgress } from "./PlainBarProgress";
import type { ImportVisualProps } from "./types";

export interface ImportVisualEntry {
  /** 注册 id：切换样式时改这里引用的字符串 */
  id: string;
  /** 给人看的名字 */
  label: string;
  /** 一句话说明适用场景 */
  hint: string;
  Component: ComponentType<ImportVisualProps>;
}

/**
 * 导入等待动效注册表。
 *
 * 加新样式：
 *   1. 复制一个 *Progress.tsx 实现 ImportVisualProps；
 *   2. 在下面数组里加一行；
 *   3. 把 DEFAULT_IMPORT_VISUAL_ID 改成新 id（或调用处传 visualId）。
 * 所有调用点都是 `<ImportProgress />`，不需要改页面。
 */
export const IMPORT_VISUALS: ImportVisualEntry[] = [
  {
    id: "film-strip",
    label: "胶片跑带",
    hint: "金色显影长度=真实百分比，齿孔常跑表示还在动；与「映卷」主题同源",
    Component: FilmStripProgress,
  },
  {
    id: "caterpillar",
    label: "毛毛虫啃胶片",
    hint: "更可爱、更慢节奏；适合大库长时间导入，但偏装饰",
    Component: CaterpillarProgress,
  },
  {
    id: "plain-bar",
    label: "极简细条",
    hint: "改造前的老样式，最保守的兜底",
    Component: PlainBarProgress,
  },
];

/** 默认使用哪一种（想全局换样式只改这一行） */
export const DEFAULT_IMPORT_VISUAL_ID = "film-strip";

/** 按 id 取样式；id 不存在时回落到默认样式，绝不让界面空掉 */
export function getImportVisual(id: string = DEFAULT_IMPORT_VISUAL_ID): ImportVisualEntry {
  return (
    IMPORT_VISUALS.find((v) => v.id === id) ??
    IMPORT_VISUALS.find((v) => v.id === DEFAULT_IMPORT_VISUAL_ID) ??
    IMPORT_VISUALS[IMPORT_VISUALS.length - 1]
  );
}
