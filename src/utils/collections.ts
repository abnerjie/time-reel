import type { OrganizeSource, TagWithCount } from "@/types";
import { getOrganizeCategoryPriority, type OrganizeTemplateSample } from "@/utils/organize";

/** 标签所属的大类 */
export type TagCategory =
  | "time"
  | "place"
  | "person"
  | "camera"
  | "orientation"
  | "lens"
  | "scene"
  | "custom"
  | "other";

export interface CollectionGroup {
  id: TagCategory;
  title: string;
  hint: string;
  tags: TagWithCount[];
}

export interface GroupCollectionTagsOptions {
  /** 是否把 时间 / 地点 / 人物 三个维度也作为独立分组纳入展示（默认 false 保持向后兼容） */
  includeAllDimensions?: boolean;
}

const YEAR_TAG_RE = /^年份:\d{4}$/;
const YEAR_MONTH_TAG_RE = /^\d{4}-\d{2}$/;
const ORIENTATION_TAGS = new Set(["横向", "竖向"]);
const LENS_TAGS = new Set(["广角", "长焦"]);
const SCENE_TAGS = new Set(["截图"]);

/** 维度分组顺序与文案（时间 / 地点 / 人物各自成组，绝不混入「其他自动标签」） */
const ALL_GROUP_META: ReadonlyArray<Pick<CollectionGroup, "id" | "title" | "hint">> = [
  { id: "place", title: "地点", hint: "按拍摄地点（也可在「地点」页按地区卡片多选导出）" },
  { id: "person", title: "人物", hint: "已命名人物标签（未命名人物可在「人物」页多选导出）" },
  { id: "time", title: "时间", hint: "按拍摄年份与月份（也可在「时间轴」页按年月多选导出）" },
  { id: "camera", title: "相机", hint: "按拍摄设备" },
  { id: "orientation", title: "方向", hint: "横向 / 竖向画幅" },
  { id: "lens", title: "镜头", hint: "按焦距：广角、长焦" },
  { id: "scene", title: "场景", hint: "截图等特殊类型" },
  { id: "other", title: "其他自动标签", hint: "自动分类生成的其他标签" },
  { id: "custom", title: "我的标签", hint: "手动添加的标签" },
];

const DIMENSION_CATEGORIES = new Set<TagCategory>(["time", "place", "person"]);

/** 判断一个标签属于哪个大类（依据后端自动分类的命名约定 + kind） */
export function classifyTag(tag: Pick<TagWithCount, "name" | "kind">): TagCategory {
  const name = tag.name.trim();
  if (YEAR_TAG_RE.test(name) || YEAR_MONTH_TAG_RE.test(name)) return "time";
  if (name.startsWith("地点:")) return "place";
  if (name.startsWith("人物:")) return "person";
  if (name.startsWith("相机:")) return "camera";
  if (ORIENTATION_TAGS.has(name)) return "orientation";
  if (LENS_TAGS.has(name)) return "lens";
  if (SCENE_TAGS.has(name)) return "scene";
  return tag.kind === "custom" ? "custom" : "other";
}

/** 展示用名称：去掉分类前缀（分组标题已表明含义）；年份标签展示为「YYYY 年」 */
export function collectionTagLabel(tag: Pick<TagWithCount, "name">): string {
  const name = tag.name.trim();
  if (YEAR_TAG_RE.test(name)) {
    return `${name.slice("年份:".length)} 年`;
  }
  for (const prefix of ["相机:", "地点:", "人物:"]) {
    if (name.startsWith(prefix)) {
      return name.slice(prefix.length) || name;
    }
  }
  return name;
}

/** 模板渲染用标签名：与后端 `classify_tag_for_export` 输出完全一致 */
export function collectionTagTemplateLabel(tag: Pick<TagWithCount, "name">): string {
  const name = tag.name.trim();
  for (const prefix of ["年份:", "相机:", "地点:", "人物:"]) {
    if (name.startsWith(prefix)) {
      return name.slice(prefix.length) || name;
    }
  }
  return name;
}

function compareTags(a: TagWithCount, b: TagWithCount): number {
  if (b.photo_count !== a.photo_count) return b.photo_count - a.photo_count;
  const byName = a.name.localeCompare(b.name, "zh-CN", { sensitivity: "base" });
  if (byName !== 0) return byName;
  return a.id - b.id;
}

/** 时间分组排序：年份标签在前（按年倒序），年月标签在后（按年月倒序） */
function compareTimeTags(a: TagWithCount, b: TagWithCount): number {
  const aIsYear = YEAR_TAG_RE.test(a.name.trim());
  const bIsYear = YEAR_TAG_RE.test(b.name.trim());
  if (aIsYear !== bIsYear) return aIsYear ? -1 : 1;
  const aKey = collectionTagTemplateLabel(a);
  const bKey = collectionTagTemplateLabel(b);
  const byKeyDesc = bKey.localeCompare(aKey);
  if (byKeyDesc !== 0) return byKeyDesc;
  return a.id - b.id;
}

/**
 * 把标签按大类分组，忽略照片数为 0 的标签；
 * 默认排除时间 / 地点 / 人物标签，传入 `{ includeAllDimensions: true }` 时将这三类作为独立分组纳入。
 * 空分组不返回；纯函数，不修改入参。
 */
export function groupCollectionTags(
  tags: readonly TagWithCount[],
  options?: GroupCollectionTagsOptions,
): CollectionGroup[] {
  const includeAll = Boolean(options?.includeAllDimensions);
  const buckets = new Map<TagCategory, TagWithCount[]>();
  for (const tag of tags) {
    if (tag.photo_count <= 0) continue;
    const category = classifyTag(tag);
    if (!includeAll && DIMENSION_CATEGORIES.has(category)) continue;
    const list = buckets.get(category);
    if (list) list.push(tag);
    else buckets.set(category, [tag]);
  }
  const groups: CollectionGroup[] = [];
  for (const meta of ALL_GROUP_META) {
    const list = buckets.get(meta.id);
    if (list && list.length > 0) {
      const comparator = meta.id === "time" ? compareTimeTags : compareTags;
      groups.push({ ...meta, tags: [...list].sort(comparator) });
    }
  }
  return groups;
}

/** 按关键字过滤分组（匹配原标签名或去前缀展示名，不区分大小写）；过滤后为空的分组被丢弃 */
export function filterCollectionGroups(
  groups: readonly CollectionGroup[],
  query: string,
): CollectionGroup[] {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return [...groups];
  const result: CollectionGroup[] = [];
  for (const group of groups) {
    const groupMatched = group.title.toLocaleLowerCase().includes(needle);
    const tags = groupMatched
      ? [...group.tags]
      : group.tags.filter(
          (t) =>
            t.name.toLocaleLowerCase().includes(needle) ||
            collectionTagLabel(t).toLocaleLowerCase().includes(needle),
        );
    if (tags.length > 0) result.push({ ...group, tags });
  }
  return result;
}

/** 所有分组里的标签总数，用于概览文案 */
export function countCollectionTags(groups: readonly CollectionGroup[]): number {
  return groups.reduce((sum, g) => sum + g.tags.length, 0);
}

export interface CollectionsExportSelection {
  tagIds: number[];
  selectedItems: Array<{ tag: TagWithCount; groupTitle: string; category: TagCategory }>;
  categories: string[];
  source: OrganizeSource;
  sourceLabel: string;
  templateSample: OrganizeTemplateSample;
}

/** 根据已勾选的分类标签计算导出上下文、混选维度列表与动态模板样例 */
export function buildCollectionsExportSelection(
  groups: readonly CollectionGroup[],
  selectedTagIds: readonly number[],
): CollectionsExportSelection | null {
  if (selectedTagIds.length === 0) return null;

  const lookup = new Map<
    number,
    { tag: TagWithCount; groupTitle: string; category: TagCategory }
  >();
  for (const group of groups) {
    for (const tag of group.tags) {
      if (tag.photo_count > 0) {
        lookup.set(tag.id, { tag, groupTitle: group.title, category: group.id });
      }
    }
  }

  const seen = new Set<number>();
  const selectedItems: Array<{ tag: TagWithCount; groupTitle: string; category: TagCategory }> = [];
  for (const id of selectedTagIds) {
    if (seen.has(id)) continue;
    const info = lookup.get(id);
    if (!info) continue;
    seen.add(id);
    selectedItems.push(info);
  }

  if (selectedItems.length === 0) return null;

  const tagIds = selectedItems.map((item) => item.tag.id);
  const categories = Array.from(new Set(selectedItems.map((item) => item.groupTitle)));

  const names = selectedItems
    .slice(0, 3)
    .map((x) => collectionTagLabel(x.tag))
    .join("、");
  const more = selectedItems.length > 3 ? ` 等 ${selectedItems.length} 个分类标签` : "";
  const sourceLabel = `来自智能分类 · 已选「${names}」${more}（去重张数将在预览阶段精确统计）`;

  // 按后端主分类优先级选出最具代表性的首项生成模板样例（同时间组优先月标签）
  const sortedForSample = [...selectedItems].sort((a, b) => {
    const prioDiff =
      getOrganizeCategoryPriority(a.groupTitle) - getOrganizeCategoryPriority(b.groupTitle);
    if (prioDiff !== 0) return prioDiff;
    if (a.category === "time" && b.category === "time") {
      const aIsYear = YEAR_TAG_RE.test(a.tag.name.trim()) ? 1 : 0;
      const bIsYear = YEAR_TAG_RE.test(b.tag.name.trim()) ? 1 : 0;
      if (aIsYear !== bIsYear) return aIsYear - bIsYear;
    }
    return 0;
  });

  const primary = sortedForSample[0];
  const primaryLabel = collectionTagTemplateLabel(primary.tag);
  const templateSample: OrganizeTemplateSample = {
    category: primary.groupTitle,
    tag: primaryLabel,
  };

  // 从全部已选标签中顺带填充 地点 / 人物 / 相机 / 年月 样例，让自定义占位符也实时真实
  for (const item of selectedItems) {
    const label = collectionTagTemplateLabel(item.tag);
    if (item.category === "place" && !templateSample.place) {
      templateSample.place = label;
    } else if (item.category === "person" && !templateSample.person) {
      templateSample.person = label;
    } else if (item.category === "camera" && !templateSample.camera) {
      templateSample.camera = label;
    } else if (item.category === "time") {
      if (YEAR_MONTH_TAG_RE.test(label) && !templateSample.year) {
        const [y, m] = label.split("-");
        templateSample.year = y;
        templateSample.month = m;
      } else if (/^\d{4}$/.test(label) && !templateSample.year) {
        templateSample.year = label;
      }
    }
  }

  return {
    tagIds,
    selectedItems,
    categories,
    source: { kind: "tag_ids", tag_ids: tagIds },
    sourceLabel,
    templateSample,
  };
}
