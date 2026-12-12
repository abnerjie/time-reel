import type { TagWithCount } from "@/types";

/** 标签所属的大类：time/place/person 不在「智能分类」页展示（已有独立页面） */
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
  id: Exclude<TagCategory, "time" | "place" | "person">;
  title: string;
  hint: string;
  tags: TagWithCount[];
}

const YEAR_TAG_RE = /^年份:\d{4}$/;
const YEAR_MONTH_TAG_RE = /^\d{4}-\d{2}$/;
const ORIENTATION_TAGS = new Set(["横向", "竖向"]);
const LENS_TAGS = new Set(["广角", "长焦"]);
const SCENE_TAGS = new Set(["截图"]);

/** 展示顺序与文案 */
const GROUP_META: ReadonlyArray<Pick<CollectionGroup, "id" | "title" | "hint">> = [
  { id: "camera", title: "相机", hint: "按拍摄设备" },
  { id: "orientation", title: "方向", hint: "横向 / 竖向画幅" },
  { id: "lens", title: "镜头", hint: "按焦距：广角、长焦" },
  { id: "scene", title: "场景", hint: "截图等特殊类型" },
  { id: "other", title: "其他自动标签", hint: "自动分类生成的其他标签" },
  { id: "custom", title: "我的标签", hint: "手动添加的标签" },
];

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

/** 展示用名称：去掉「相机:」前缀（分组标题已表明含义） */
export function collectionTagLabel(tag: Pick<TagWithCount, "name">): string {
  const name = tag.name.trim();
  return name.startsWith("相机:") ? name.slice("相机:".length) || name : name;
}

function compareTags(a: TagWithCount, b: TagWithCount): number {
  if (b.photo_count !== a.photo_count) return b.photo_count - a.photo_count;
  const byName = a.name.localeCompare(b.name, "zh-CN", { sensitivity: "base" });
  if (byName !== 0) return byName;
  return a.id - b.id;
}

/**
 * 把标签按大类分组，排除时间 / 地点 / 人物标签与照片数为 0 的标签；
 * 空分组不返回，组内按照片数降序。纯函数，不修改入参。
 */
export function groupCollectionTags(tags: readonly TagWithCount[]): CollectionGroup[] {
  const buckets = new Map<CollectionGroup["id"], TagWithCount[]>();
  for (const tag of tags) {
    if (tag.photo_count <= 0) continue;
    const category = classifyTag(tag);
    if (category === "time" || category === "place" || category === "person") continue;
    const list = buckets.get(category);
    if (list) list.push(tag);
    else buckets.set(category, [tag]);
  }
  const groups: CollectionGroup[] = [];
  for (const meta of GROUP_META) {
    const list = buckets.get(meta.id);
    if (list && list.length > 0) {
      groups.push({ ...meta, tags: [...list].sort(compareTags) });
    }
  }
  return groups;
}

/** 按关键字过滤分组（匹配标签名，不区分大小写）；过滤后为空的分组被丢弃 */
export function filterCollectionGroups(
  groups: readonly CollectionGroup[],
  query: string,
): CollectionGroup[] {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return [...groups];
  const result: CollectionGroup[] = [];
  for (const group of groups) {
    const tags = group.tags.filter((t) => t.name.toLocaleLowerCase().includes(needle));
    if (tags.length > 0) result.push({ ...group, tags });
  }
  return result;
}

/** 所有分组里的标签总数，用于概览文案 */
export function countCollectionTags(groups: readonly CollectionGroup[]): number {
  return groups.reduce((sum, g) => sum + g.tags.length, 0);
}
