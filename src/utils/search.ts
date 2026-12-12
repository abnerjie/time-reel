import type {
  CameraFilter,
  DateRangeFilter,
  MatchReason,
  ParsedSearchQuery,
  ParseSpan,
  PersonAlias,
  PersonFilter,
  PlaceFilter,
  RelaxHint,
  SearchHit,
  SearchSort,
  StructuredFilters,
  TagFilter,
  TagWithCount,
} from "@/types";
import {
  groupPhotosByMonth,
  groupTimelineByYear,
  type TimelineGroup,
  type TimelineYearSection,
} from "@/utils/timeline";

export const LOCATION_TAG_PREFIX = "地点:";
export const FALLBACK_LOCATION_TAG = "地点:有坐标";

export function createEmptyFilters(): StructuredFilters {
  return {
    date_range: null,
    places: [],
    people: [],
    min_faces: null,
    tags: [],
    orientation: null,
    is_favorite: null,
    camera: null,
  };
}

export function isEmptyStructuredFilters(filters: StructuredFilters): boolean {
  return (
    !filters.date_range &&
    filters.places.length === 0 &&
    filters.people.length === 0 &&
    filters.min_faces == null &&
    filters.tags.length === 0 &&
    !filters.orientation &&
    filters.is_favorite == null &&
    !filters.camera
  );
}

export function hasActiveSearchCriteria(
  filters: StructuredFilters,
  semanticText?: string | null,
): boolean {
  return !isEmptyStructuredFilters(filters) || Boolean(semanticText?.trim());
}

// ───────────────────────── 前端轻量预览解析器（与 Rust RuleQueryParser 规则对齐） ─────────────────────────

export interface PreviewPlaceEntry {
  key: string;
  display: string;
  tagNames: string[];
}

export interface PreviewSearchDictionary {
  places: PreviewPlaceEntry[];
  people: PersonFilter[];
  aliases: PersonAlias[];
  customTags: TagFilter[];
  allTagsByName: Map<string, TagFilter>;
  cameras: string[];
}

const TRAD_TO_SIMP: Record<string, string> = {
  門: "门",
  島: "岛",
  龍: "龙",
  區: "区",
  灣: "湾",
  臺: "台",
  廣: "广",
  東: "东",
  國: "国",
  陽: "阳",
  華: "华",
  縣: "县",
  鎮: "镇",
  鄉: "乡",
  莊: "庄",
  園: "园",
  橋: "桥",
  濱: "滨",
  寧: "宁",
  蘇: "苏",
  溫: "温",
  廈: "厦",
  蘭: "兰",
  慶: "庆",
  漢: "汉",
  瀋: "沈",
  長: "长",
  萬: "万",
  豐: "丰",
  雲: "云",
  貴: "贵",
  陝: "陕",
  遼: "辽",
  齊: "齐",
  魯: "鲁",
  滬: "沪",
  粵: "粤",
  瓊: "琼",
};

export function normalizeTradToSimp(input: string): string {
  let out = "";
  for (const ch of input) {
    out += TRAD_TO_SIMP[ch] ?? ch;
  }
  return out;
}

const ADMIN_SUFFIXES = [
  "特别行政区",
  "自治区",
  "自治州",
  "自治县",
  "地区",
  "省",
  "市",
  "区",
  "县",
];

function stripAdminSuffix(term: string): string | null {
  for (const suf of ADMIN_SUFFIXES) {
    if (term.endsWith(suf)) {
      const stem = term.slice(0, term.length - suf.length);
      if (Array.from(stem).length >= 2) {
        return stem;
      }
    }
  }
  return null;
}

function registerPlaceTerm(
  map: Map<string, { display: string; tagNames: Set<string> }>,
  rawTerm: string,
  tagName: string,
): void {
  const trimmed = rawTerm.trim();
  if (Array.from(trimmed).length < 2) return;
  const simp = normalizeTradToSimp(trimmed);
  const key = simp.toLowerCase();
  const entry = map.get(key) ?? { display: simp, tagNames: new Set<string>() };
  entry.tagNames.add(tagName);
  map.set(key, entry);

  const stem = stripAdminSuffix(simp);
  if (stem) {
    const sk = stem.toLowerCase();
    const sEntry = map.get(sk) ?? { display: stem, tagNames: new Set<string>() };
    sEntry.tagNames.add(tagName);
    map.set(sk, sEntry);
  }
}

export function buildPreviewDictionary(opts: {
  tags?: readonly TagWithCount[];
  places?: readonly string[];
  people?: readonly PersonFilter[];
  aliases?: readonly PersonAlias[];
  cameras?: readonly string[];
}): PreviewSearchDictionary {
  const placeMap = new Map<string, { display: string; tagNames: Set<string> }>();
  const customTags: TagFilter[] = [];
  const allTagsByName = new Map<string, TagFilter>();

  for (const t of opts.tags ?? []) {
    const tf: TagFilter = { tag_id: t.id, name: t.name };
    allTagsByName.set(t.name, tf);
    if (t.kind === "custom") {
      customTags.push(tf);
    } else if (t.name.startsWith(LOCATION_TAG_PREFIX) && t.name !== FALLBACK_LOCATION_TAG) {
      const label = t.name.slice(LOCATION_TAG_PREFIX.length);
      registerPlaceTerm(placeMap, label, t.name);
      for (const seg of label.split(/[·\s,，/]+/)) {
        if (seg) registerPlaceTerm(placeMap, seg, t.name);
      }
    }
  }

  for (const p of opts.places ?? []) {
    const tagName = p.startsWith(LOCATION_TAG_PREFIX) ? p : `${LOCATION_TAG_PREFIX}${p}`;
    const label = tagName.slice(LOCATION_TAG_PREFIX.length);
    registerPlaceTerm(placeMap, label, tagName);
    for (const seg of label.split(/[·\s,，/]+/)) {
      if (seg) registerPlaceTerm(placeMap, seg, tagName);
    }
  }

  const places: PreviewPlaceEntry[] = Array.from(placeMap.entries())
    .map(([key, v]) => ({
      key,
      display: v.display,
      tagNames: Array.from(v.tagNames).sort(),
    }))
    .sort((a, b) => Array.from(b.key).length - Array.from(a.key).length || a.key.localeCompare(b.key));

  const people = [...(opts.people ?? [])].sort(
    (a, b) => Array.from(b.display_name).length - Array.from(a.display_name).length,
  );
  const aliases = [...(opts.aliases ?? [])].sort(
    (a, b) => Array.from(b.alias).length - Array.from(a.alias).length,
  );
  customTags.sort((a, b) => Array.from(b.name).length - Array.from(a.name).length);
  const cameras = [...new Set(opts.cameras ?? [])].sort(
    (a, b) => b.length - a.length,
  );

  return { places, people, aliases, customTags, allTagsByName, cameras };
}

const ZH_DIGITS: Record<string, number> = {
  零: 0,
  〇: 0,
  一: 1,
  二: 2,
  两: 2,
  三: 3,
  四: 4,
  五: 5,
  六: 6,
  七: 7,
  八: 8,
  九: 9,
};

function parseSmallZhNum(s: string): number | null {
  if (!s || s.length > 3) return null;
  if (s === "十") return 10;
  if (s.length === 1) return ZH_DIGITS[s] ?? null;
  if (s.length === 2) {
    if (s[0] === "十" && ZH_DIGITS[s[1]] !== undefined) return 10 + ZH_DIGITS[s[1]];
    if (s[1] === "十" && ZH_DIGITS[s[0]] !== undefined) return ZH_DIGITS[s[0]] * 10;
    return null;
  }
  if (s.length === 3 && s[1] === "十") {
    const t = ZH_DIGITS[s[0]];
    const o = ZH_DIGITS[s[2]];
    if (t !== undefined && o !== undefined) return t * 10 + o;
  }
  return null;
}

export function normalizeQueryText(raw: string): string {
  let half = "";
  for (const ch of raw) {
    const code = ch.charCodeAt(0);
    if (code === 0x3000) {
      half += " ";
    } else if (code >= 0xff01 && code <= 0xff5e) {
      half += String.fromCharCode(code - 0xfee0);
    } else if (ch === "—" || ch === "–") {
      half += "-";
    } else {
      half += ch;
    }
  }

  // 四位中文年份（如 二零二五年 -> 2025年）
  half = half.replace(/([零〇一二两三四五六七八九]{4})(?=年)/g, (m) => {
    return Array.from(m)
      .map((c) => String(ZH_DIGITS[c] ?? c))
      .join("");
  });

  // 中文小数字 + 时间单位（如 八月 -> 8月，近三个月 -> 近3个月）
  half = half.replace(
    /([一二两三四五六七八九十]{1,3})(?=[月日号天周]|个月)/g,
    (m) => {
      const n = parseSmallZhNum(m);
      return n !== null && n >= 1 && n <= 31 ? String(n) : m;
    },
  );

  return half.replace(/\s+/g, " ").trim();
}

function localDayStartSec(year: number, month: number, day: number): number {
  return Math.floor(new Date(year, month - 1, day, 0, 0, 0).getTime() / 1000);
}

function localDayEndSec(year: number, month: number, day: number): number {
  return Math.floor(new Date(year, month - 1, day, 23, 59, 59).getTime() / 1000);
}

function daysInMonth(year: number, month: number): number {
  return new Date(year, month, 0).getDate();
}

function seasonBounds(
  baseYear: number,
  season: "spring" | "summer" | "autumn" | "winter",
): { start: number; end: number; labelSuffix: string } {
  if (season === "spring") {
    return {
      start: localDayStartSec(baseYear, 3, 1),
      end: localDayEndSec(baseYear, 5, 31),
      labelSuffix: "春天",
    };
  }
  if (season === "summer") {
    return {
      start: localDayStartSec(baseYear, 6, 1),
      end: localDayEndSec(baseYear, 8, 31),
      labelSuffix: "夏天",
    };
  }
  if (season === "autumn") {
    return {
      start: localDayStartSec(baseYear, 9, 1),
      end: localDayEndSec(baseYear, 11, 30),
      labelSuffix: "秋天",
    };
  }
  const febEnd = daysInMonth(baseYear + 1, 2);
  return {
    start: localDayStartSec(baseYear, 12, 1),
    end: localDayEndSec(baseYear + 1, 2, febEnd),
    labelSuffix: "冬天",
  };
}

function seasonCode(word: string): "spring" | "summer" | "autumn" | "winter" {
  if (word.startsWith("春")) return "spring";
  if (word.startsWith("夏")) return "summer";
  if (word.startsWith("秋")) return "autumn";
  return "winter";
}

function markRange(used: boolean[], start: number, end: number): void {
  for (let i = start; i < end; i++) used[i] = true;
}

function isRangeFree(used: boolean[], start: number, end: number): boolean {
  if (start < 0 || end > used.length || start >= end) return false;
  for (let i = start; i < end; i++) {
    if (used[i]) return false;
  }
  return true;
}

function isAsciiBoundary(text: string, start: number, end: number): boolean {
  const left = start === 0 || !/[a-zA-Z0-9]/.test(text[start - 1]);
  const right = end >= text.length || !/[a-zA-Z0-9]/.test(text[end]);
  return left && right;
}

const BUILTIN_RELATION_WORDS = [
  "老婆",
  "妻子",
  "太太",
  "爱人",
  "老公",
  "丈夫",
  "爸爸",
  "父亲",
  "妈妈",
  "母亲",
  "儿子",
  "女儿",
  "爷爷",
  "奶奶",
  "外公",
  "外婆",
  "哥哥",
  "姐姐",
  "弟弟",
  "妹妹",
  "闺蜜",
];

const GROUP_PHOTO_WORDS = ["一起拍", "合照", "合影", "同框", "一起"];

const SCENE_NON_PLACE_WORDS = [
  "海边",
  "海滩",
  "山上",
  "山顶",
  "山里",
  "室内",
  "室外",
  "户外",
  "家里",
  "家中",
  "屋里",
  "路上",
  "街上",
  "街头",
  "车上",
  "阳台",
  "窗边",
  "草地",
  "树下",
  "水里",
  "河边",
  "湖边",
  "公园",
  "学校",
  "办公室",
  "咖啡馆",
  "餐厅",
  "夜里",
  "晚上",
  "雨中",
  "雪中",
];

const CAMERA_BRAND_ALIASES: ReadonlyArray<[string, string, string]> = [
  ["hasselblad", "Hasselblad", "哈苏 (Hasselblad)"],
  ["panasonic", "Panasonic", "松下 (Panasonic)"],
  ["fujifilm", "FUJIFILM", "富士 (Fujifilm)"],
  ["olympus", "OLYMPUS", "奥林巴斯 (Olympus)"],
  ["samsung", "samsung", "三星 (Samsung)"],
  ["iphone", "iPhone", "iPhone"],
  ["xiaomi", "Xiaomi", "小米 (Xiaomi)"],
  ["huawei", "HUAWEI", "华为 (Huawei)"],
  ["canon", "Canon", "佳能 (Canon)"],
  ["nikon", "Nikon", "尼康 (Nikon)"],
  ["apple", "Apple", "Apple"],
  ["leica", "Leica", "徕卡 (Leica)"],
  ["ricoh", "RICOH", "理光 (Ricoh)"],
  ["sony", "Sony", "索尼 (Sony)"],
  ["fuji", "FUJIFILM", "富士 (Fujifilm)"],
  ["dji", "DJI", "大疆 (DJI)"],
  ["奥林巴斯", "OLYMPUS", "奥林巴斯 (Olympus)"],
  ["佳能", "Canon", "佳能 (Canon)"],
  ["索尼", "Sony", "索尼 (Sony)"],
  ["尼康", "Nikon", "尼康 (Nikon)"],
  ["苹果", "Apple", "Apple"],
  ["富士", "FUJIFILM", "富士 (Fujifilm)"],
  ["徕卡", "Leica", "徕卡 (Leica)"],
  ["华为", "HUAWEI", "华为 (Huawei)"],
  ["小米", "Xiaomi", "小米 (Xiaomi)"],
  ["三星", "samsung", "三星 (Samsung)"],
  ["大疆", "DJI", "大疆 (DJI)"],
  ["理光", "RICOH", "理光 (Ricoh)"],
  ["松下", "Panasonic", "松下 (Panasonic)"],
];

function extractDatePreview(
  text: string,
  now: Date,
): { filter: DateRangeFilter; span: ParseSpan } | null {
  const curY = now.getFullYear();
  const curM = now.getMonth() + 1;
  const curD = now.getDate();

  const tryRegex = (
    re: RegExp,
    build: (m: RegExpExecArray) => { filter: DateRangeFilter; ruleId: string } | null,
  ) => {
    const m = re.exec(text);
    if (!m) return null;
    const built = build(m);
    if (!built) return null;
    return {
      filter: built.filter,
      span: {
        text: m[0],
        start: m.index,
        end: m.index + m[0].length,
        kind: "date",
        rule_id: built.ruleId,
      },
    };
  };

  // 1) YYYY年M月D日/号
  const ymdZh = tryRegex(/(\d{4})\s*年\s*(\d{1,2})\s*月\s*(\d{1,2})\s*[日号]?/, (m) => {
    const y = Number(m[1]);
    const mo = Number(m[2]);
    const d = Number(m[3]);
    if (y < 1970 || y > 2099 || mo < 1 || mo > 12 || d < 1 || d > daysInMonth(y, mo)) {
      return null;
    }
    return {
      filter: {
        start: localDayStartSec(y, mo, d),
        end: localDayEndSec(y, mo, d),
        label: `${y}年${mo}月${d}日`,
      },
      ruleId: "date_ymd_zh",
    };
  });
  if (ymdZh) return ymdZh;

  // 2) YYYY年M月
  const ymZh = tryRegex(/(\d{4})\s*年\s*(\d{1,2})\s*月/, (m) => {
    const y = Number(m[1]);
    const mo = Number(m[2]);
    if (y < 1970 || y > 2099 || mo < 1 || mo > 12) return null;
    return {
      filter: {
        start: localDayStartSec(y, mo, 1),
        end: localDayEndSec(y, mo, daysInMonth(y, mo)),
        label: `${y}年${mo}月`,
      },
      ruleId: "date_ym_zh",
    };
  });
  if (ymZh) return ymZh;

  // 3) YYYY-MM-DD / YYYY/MM/DD / YYYY.MM.DD
  const ymdIso = tryRegex(/(?<!\d)(\d{4})([-/.])(\d{1,2})\2(\d{1,2})(?!\d)/, (m) => {
    const y = Number(m[1]);
    const mo = Number(m[3]);
    const d = Number(m[4]);
    if (y < 1970 || y > 2099 || mo < 1 || mo > 12 || d < 1 || d > daysInMonth(y, mo)) {
      return null;
    }
    return {
      filter: {
        start: localDayStartSec(y, mo, d),
        end: localDayEndSec(y, mo, d),
        label: `${y}年${mo}月${d}日`,
      },
      ruleId: "date_ymd_iso",
    };
  });
  if (ymdIso) return ymdIso;

  // 4) YYYY-MM / YYYY/MM / YYYY.MM
  const ymIso = tryRegex(/(?<!\d)(\d{4})[-/.](\d{1,2})(?!\d)/, (m) => {
    const y = Number(m[1]);
    const mo = Number(m[2]);
    if (y < 1970 || y > 2099 || mo < 1 || mo > 12) return null;
    return {
      filter: {
        start: localDayStartSec(y, mo, 1),
        end: localDayEndSec(y, mo, daysInMonth(y, mo)),
        label: `${y}年${mo}月`,
      },
      ruleId: "date_ym_iso",
    };
  });
  if (ymIso) return ymIso;

  // 5) YYYY年 + 季节
  const ySeason = tryRegex(/(\d{4})\s*年\s*(春天|春季|夏天|夏季|秋天|秋季|冬天|冬季)/, (m) => {
    const y = Number(m[1]);
    if (y < 1970 || y > 2099) return null;
    const b = seasonBounds(y, seasonCode(m[2]));
    return {
      filter: { start: b.start, end: b.end, label: `${y}年${b.labelSuffix}` },
      ruleId: "date_year_season",
    };
  });
  if (ySeason) return ySeason;

  // 6) 相对年 + 季节（如 去年冬天、今年夏天）
  const relSeason = tryRegex(/(今年|去年|前年)\s*(春天|春季|夏天|夏季|秋天|秋季|冬天|冬季)/, (m) => {
    const offset = m[1] === "今年" ? 0 : m[1] === "去年" ? -1 : -2;
    const b = seasonBounds(curY + offset, seasonCode(m[2]));
    return {
      filter: { start: b.start, end: b.end, label: `${m[1]}${b.labelSuffix}` },
      ruleId: "date_rel_year_season",
    };
  });
  if (relSeason) return relSeason;

  // 7) 相对年 + M月（如 去年8月）
  const relMonth = tryRegex(/(今年|去年|前年)\s*(\d{1,2})\s*月/, (m) => {
    const offset = m[1] === "今年" ? 0 : m[1] === "去年" ? -1 : -2;
    const y = curY + offset;
    const mo = Number(m[2]);
    if (mo < 1 || mo > 12) return null;
    return {
      filter: {
        start: localDayStartSec(y, mo, 1),
        end: localDayEndSec(y, mo, daysInMonth(y, mo)),
        label: `${y}年${mo}月`,
      },
      ruleId: "date_rel_year_month",
    };
  });
  if (relMonth) return relMonth;

  // 8) 最近N天 / 近N周 / 最近N个月
  const recent = tryRegex(/最?近\s*(\d{1,3})\s*(天|周|个月)/, (m) => {
    const num = Number(m[1]);
    if (num <= 0) return null;
    const unit = m[2];
    const end = localDayEndSec(curY, curM, curD);
    if (unit === "天") {
      const startDate = new Date(curY, curM - 1, curD - (num - 1));
      return {
        filter: {
          start: localDayStartSec(
            startDate.getFullYear(),
            startDate.getMonth() + 1,
            startDate.getDate(),
          ),
          end,
          label: `最近${num}天`,
        },
        ruleId: "date_recent_days",
      };
    }
    if (unit === "周") {
      const startDate = new Date(curY, curM - 1, curD - (num * 7 - 1));
      return {
        filter: {
          start: localDayStartSec(
            startDate.getFullYear(),
            startDate.getMonth() + 1,
            startDate.getDate(),
          ),
          end,
          label: `最近${num}周`,
        },
        ruleId: "date_recent_weeks",
      };
    }
    const startDate = new Date(curY, curM - 1 - num, curD);
    return {
      filter: {
        start: localDayStartSec(
          startDate.getFullYear(),
          startDate.getMonth() + 1,
          startDate.getDate(),
        ),
        end,
        label: `最近${num}个月`,
      },
      ruleId: "date_recent_months",
    };
  });
  if (recent) return recent;

  // 9) 固定相对时间词
  const relFixed = tryRegex(
    /(这个星期|上个星期|这个月|上个月|今天|今日|昨天|昨日|前天|本周|这周|上周|本月|上月|今年|去年|前年)/,
    (m) => {
      const kw = m[1];
      if (kw === "今天" || kw === "今日") {
        return {
          filter: {
            start: localDayStartSec(curY, curM, curD),
            end: localDayEndSec(curY, curM, curD),
            label: "今天",
          },
          ruleId: "date_relative",
        };
      }
      if (kw === "昨天" || kw === "昨日") {
        const d = new Date(curY, curM - 1, curD - 1);
        return {
          filter: {
            start: localDayStartSec(d.getFullYear(), d.getMonth() + 1, d.getDate()),
            end: localDayEndSec(d.getFullYear(), d.getMonth() + 1, d.getDate()),
            label: "昨天",
          },
          ruleId: "date_relative",
        };
      }
      if (kw === "前天") {
        const d = new Date(curY, curM - 1, curD - 2);
        return {
          filter: {
            start: localDayStartSec(d.getFullYear(), d.getMonth() + 1, d.getDate()),
            end: localDayEndSec(d.getFullYear(), d.getMonth() + 1, d.getDate()),
            label: "前天",
          },
          ruleId: "date_relative",
        };
      }
      if (kw === "本周" || kw === "这周" || kw === "这个星期") {
        const wd = (now.getDay() + 6) % 7;
        const mon = new Date(curY, curM - 1, curD - wd);
        return {
          filter: {
            start: localDayStartSec(mon.getFullYear(), mon.getMonth() + 1, mon.getDate()),
            end: localDayEndSec(curY, curM, curD),
            label: "本周",
          },
          ruleId: "date_relative",
        };
      }
      if (kw === "上周" || kw === "上个星期") {
        const wd = (now.getDay() + 6) % 7;
        const mon = new Date(curY, curM - 1, curD - wd - 7);
        const sun = new Date(curY, curM - 1, curD - wd - 1);
        return {
          filter: {
            start: localDayStartSec(mon.getFullYear(), mon.getMonth() + 1, mon.getDate()),
            end: localDayEndSec(sun.getFullYear(), sun.getMonth() + 1, sun.getDate()),
            label: "上周",
          },
          ruleId: "date_relative",
        };
      }
      if (kw === "本月" || kw === "这个月") {
        return {
          filter: {
            start: localDayStartSec(curY, curM, 1),
            end: localDayEndSec(curY, curM, daysInMonth(curY, curM)),
            label: `${curY}年${curM}月`,
          },
          ruleId: "date_relative",
        };
      }
      if (kw === "上个月" || kw === "上月") {
        const y = curM === 1 ? curY - 1 : curY;
        const mo = curM === 1 ? 12 : curM - 1;
        return {
          filter: {
            start: localDayStartSec(y, mo, 1),
            end: localDayEndSec(y, mo, daysInMonth(y, mo)),
            label: `${y}年${mo}月`,
          },
          ruleId: "date_relative",
        };
      }
      const offset = kw === "今年" ? 0 : kw === "去年" ? -1 : -2;
      const y = curY + offset;
      return {
        filter: {
          start: localDayStartSec(y, 1, 1),
          end: localDayEndSec(y, 12, 31),
          label: `${y}年`,
        },
        ruleId: "date_relative",
      };
    },
  );
  if (relFixed) return relFixed;

  // 10) 裸年份 YYYY年 或 独立 4 位年份
  const bareYear = tryRegex(/(?<![a-zA-Z0-9])(199\d|20\d{2})(?![a-zA-Z0-9])(?:\s*年)?/, (m) => {
    const y = Number(m[1]);
    return {
      filter: {
        start: localDayStartSec(y, 1, 1),
        end: localDayEndSec(y, 12, 31),
        label: `${y}年`,
      },
      ruleId: "date_year",
    };
  });
  if (bareYear) return bareYear;

  // 11) 裸季节
  const bareSeason = tryRegex(/(春天|春季|夏天|夏季|秋天|秋季|冬天|冬季)/, (m) => {
    const code = seasonCode(m[1]);
    const baseY = code === "winter" && curM <= 2 ? curY - 1 : curY;
    const b = seasonBounds(baseY, code);
    return {
      filter: { start: b.start, end: b.end, label: `${baseY}年${b.labelSuffix}` },
      ruleId: "date_season",
    };
  });
  if (bareSeason) return bareSeason;

  // 12) 裸月份
  const bareMonth = tryRegex(/(?<!\d)(\d{1,2})\s*月/, (m) => {
    const mo = Number(m[1]);
    if (mo < 1 || mo > 12) return null;
    return {
      filter: {
        start: localDayStartSec(curY, mo, 1),
        end: localDayEndSec(curY, mo, daysInMonth(curY, mo)),
        label: `${curY}年${mo}月`,
      },
      ruleId: "date_month_only",
    };
  });
  return bareMonth;
}

const PHRASE_STOPWORDS = [
  "帮我找一下",
  "帮我查一下",
  "帮我搜一下",
  "帮我找",
  "帮我查",
  "帮我搜",
  "查一下",
  "搜一下",
  "找一下",
  "拍摄的照片",
  "拍的照片",
  "拍过的照片",
  "拍摄的",
  "拍过的",
  "拍的",
  "拍过",
  "有哪些",
  "照片",
  "图片",
  "相片",
  "影像",
  "记忆",
  "相机",
  "手机",
  "搜索",
  "查找",
  "所有",
  "全部",
  "的时候",
  "时候",
  "里的",
  "中的",
  "和我",
  "跟我",
  "与我",
  "我的",
  "我和",
  "我跟",
  "我与",
];

const EDGE_PARTICLES = new Set(
  Array.from("的在和与跟我拍过了吗呢啊吧里中有是看找"),
);

function stripResidualStopwords(piece: string): string {
  let s = piece.trim();
  while (true) {
    const before = s;
    for (const stop of PHRASE_STOPWORDS) {
      s = s.split(stop).join(" ");
    }
    s = s.replace(/\s+/g, " ").trim();
    const chars = Array.from(s);
    while (chars.length > 0 && (chars[0] === " " || EDGE_PARTICLES.has(chars[0]))) {
      chars.shift();
    }
    while (
      chars.length > 0 &&
      (chars[chars.length - 1] === " " || EDGE_PARTICLES.has(chars[chars.length - 1]))
    ) {
      chars.pop();
    }
    s = chars.join("").trim();
    if (s === before) break;
  }
  return s;
}

function isKnownAttrOrCamera(word: string): boolean {
  const lower = word.toLowerCase();
  if (
    [
      "收藏",
      "喜欢",
      "最爱",
      "横向",
      "横屏",
      "横图",
      "竖向",
      "竖屏",
      "竖图",
      "截图",
      "截屏",
      "广角",
      "长焦",
      "夜景",
      "日落",
      "日出",
      "合照",
      "合影",
    ].includes(lower)
  ) {
    return true;
  }
  return CAMERA_BRAND_ALIASES.some(([k]) => k === lower);
}

/** 前端本地快速预览解析（零 IPC 延迟，与 Rust `RuleQueryParser` 语义一致） */
export function previewParseSearchQuery(
  rawQuery: string,
  dict?: PreviewSearchDictionary,
  now: Date = new Date(),
): ParsedSearchQuery {
  const normalized = normalizeQueryText(rawQuery);
  const filters = createEmptyFilters();
  if (!normalized) {
    return {
      raw_query: rawQuery,
      normalized_query: "",
      filters,
      semantic_text: null,
      unresolved_aliases: [],
      spans: [],
    };
  }

  const lowerSimp = normalizeTradToSimp(normalized).toLowerCase();
  const used = new Array<boolean>(normalized.length).fill(false);
  const spans: ParseSpan[] = [];
  const unresolvedAliases: string[] = [];

  // 1. 时间抽取
  const dateHit = extractDatePreview(normalized, now);
  if (dateHit) {
    markRange(used, dateHit.span.start, dateHit.span.end);
    filters.date_range = dateHit.filter;
    spans.push(dateHit.span);
  }

  // 2. 人物与合影抽取
  for (const kw of GROUP_PHOTO_WORDS) {
    const idx = lowerSimp.indexOf(kw);
    if (idx >= 0 && isRangeFree(used, idx, idx + kw.length)) {
      markRange(used, idx, idx + kw.length);
      filters.min_faces = Math.max(filters.min_faces ?? 2, 2);
      spans.push({
        text: normalized.slice(idx, idx + kw.length),
        start: idx,
        end: idx + kw.length,
        kind: "group_photo",
        rule_id: "group_photo_keyword",
      });
      break;
    }
  }

  const matchedPersonIds = new Set<number>();
  const matchedAliasKeys = new Set<string>();
  const selfAlias = (dict?.aliases ?? []).find((a) => a.is_self);

  for (const alias of dict?.aliases ?? []) {
    if (alias.is_self) continue;
    const key = normalizeTradToSimp(alias.alias).toLowerCase();
    if (!key) continue;
    const idx = lowerSimp.indexOf(key);
    if (idx >= 0 && isRangeFree(used, idx, idx + key.length)) {
      markRange(used, idx, idx + key.length);
      matchedAliasKeys.add(key);
      if (!matchedPersonIds.has(alias.person_id)) {
        matchedPersonIds.add(alias.person_id);
        filters.people.push({
          person_id: alias.person_id,
          display_name: alias.person_display_name,
          matched_alias: alias.alias,
        });
      }
      spans.push({
        text: normalized.slice(idx, idx + key.length),
        start: idx,
        end: idx + key.length,
        kind: "person",
        rule_id: "person_alias",
      });
    }
  }

  for (const person of dict?.people ?? []) {
    const key = normalizeTradToSimp(person.display_name).toLowerCase();
    if (!key) continue;
    const idx = lowerSimp.indexOf(key);
    if (idx >= 0 && isRangeFree(used, idx, idx + key.length)) {
      markRange(used, idx, idx + key.length);
      if (!matchedPersonIds.has(person.person_id)) {
        matchedPersonIds.add(person.person_id);
        filters.people.push({
          person_id: person.person_id,
          display_name: person.display_name,
          matched_alias: null,
        });
      }
      spans.push({
        text: normalized.slice(idx, idx + key.length),
        start: idx,
        end: idx + key.length,
        kind: "person",
        rule_id: "person_name",
      });
    }
  }

  if (
    selfAlias &&
    filters.people.length > 0 &&
    /(和我|跟我|与我|我和|我跟|我与)/.test(lowerSimp) &&
    !matchedPersonIds.has(selfAlias.person_id)
  ) {
    matchedPersonIds.add(selfAlias.person_id);
    filters.people.unshift({
      person_id: selfAlias.person_id,
      display_name: selfAlias.person_display_name,
      matched_alias: "我",
    });
  }

  for (const rel of BUILTIN_RELATION_WORDS) {
    if (matchedAliasKeys.has(rel)) continue;
    const idx = lowerSimp.indexOf(rel);
    if (idx >= 0 && isRangeFree(used, idx, idx + rel.length)) {
      markRange(used, idx, idx + rel.length);
      if (!unresolvedAliases.includes(rel)) {
        unresolvedAliases.push(rel);
      }
      spans.push({
        text: normalized.slice(idx, idx + rel.length),
        start: idx,
        end: idx + rel.length,
        kind: "unresolved_alias",
        rule_id: "person_unresolved_alias",
      });
    }
  }

  // 3. 地点抽取（先介词锚定，再本库词典）
  const seenPlaces = new Set<string>();
  const dictPlaces = dict?.places ?? [];
  for (let i = 0; i < normalized.length; i++) {
    if (used[i] || !"在去到于".includes(normalized[i])) continue;
    let p = i + 1;
    while (p < normalized.length && normalized[p] === " ") p++;
    if (p >= normalized.length || used[p]) continue;

    let dictMatched: { entry: PreviewPlaceEntry; end: number } | null = null;
    for (const entry of dictPlaces) {
      if (
        lowerSimp.startsWith(entry.key, p) &&
        isRangeFree(used, p, p + entry.key.length)
      ) {
        let end = p + entry.key.length;
        if (end < normalized.length && !used[end] && "市省区县".includes(normalized[end])) {
          end++;
        }
        dictMatched = { entry, end };
        break;
      }
    }

    if (dictMatched) {
      markRange(used, i, dictMatched.end);
      if (!seenPlaces.has(dictMatched.entry.display)) {
        seenPlaces.add(dictMatched.entry.display);
        filters.places.push({
          term: dictMatched.entry.display,
          matched_tag_names: [...dictMatched.entry.tagNames],
          known_in_library: true,
        });
      }
      spans.push({
        text: normalized.slice(i, dictMatched.end),
        start: i,
        end: dictMatched.end,
        kind: "place",
        rule_id: "place_prep_dict",
      });
      i = dictMatched.end - 1;
      continue;
    }

    let end = p;
    while (end < normalized.length && !used[end] && end - p < 8) {
      const ch = normalized[end];
      if (ch === " " || "的拍照图相和与跟里中,，。、".includes(ch)) break;
      if (!/[\u4e00-\u9fffA-Za-z]/.test(ch)) break;
      end++;
    }
    if (end > p) {
      const cand = normalizeTradToSimp(normalized.slice(p, end));
      const isScene = SCENE_NON_PLACE_WORDS.some((w) => cand === w || cand.startsWith(w));
      if (Array.from(cand).length >= 2 && !isScene && !isKnownAttrOrCamera(cand)) {
        markRange(used, i, end);
        if (!seenPlaces.has(cand)) {
          seenPlaces.add(cand);
          filters.places.push({
            term: cand,
            matched_tag_names: [],
            known_in_library: false,
          });
        }
        spans.push({
          text: normalized.slice(i, end),
          start: i,
          end,
          kind: "place",
          rule_id: "place_prep_unknown",
        });
        i = end - 1;
      }
    }
  }

  for (const entry of dictPlaces) {
    if (Array.from(entry.key).length < 2) continue;
    let pos = 0;
    while (pos <= normalized.length - entry.key.length) {
      const idx = lowerSimp.indexOf(entry.key, pos);
      if (idx < 0) break;
      let end = idx + entry.key.length;
      if (isRangeFree(used, idx, end)) {
        if (end < normalized.length && !used[end] && "市省区县".includes(normalized[end])) {
          end++;
        }
        markRange(used, idx, end);
        if (!seenPlaces.has(entry.display)) {
          seenPlaces.add(entry.display);
          filters.places.push({
            term: entry.display,
            matched_tag_names: [...entry.tagNames],
            known_in_library: true,
          });
        }
        spans.push({
          text: normalized.slice(idx, end),
          start: idx,
          end,
          kind: "place",
          rule_id: "place_dict",
        });
        pos = end;
      } else {
        pos = idx + 1;
      }
    }
  }

  // 4. 属性 / 相机 / 自定义标签
  for (const w of ["收藏的", "收藏", "最爱", "星标", "喜欢"]) {
    const idx = lowerSimp.indexOf(w);
    if (idx >= 0 && isRangeFree(used, idx, idx + w.length)) {
      markRange(used, idx, idx + w.length);
      filters.is_favorite = true;
      spans.push({
        text: normalized.slice(idx, idx + w.length),
        start: idx,
        end: idx + w.length,
        kind: "attribute",
        rule_id: "attr_favorite",
      });
      break;
    }
  }

  for (const [w, code] of [
    ["横构图", "landscape"],
    ["横屏", "landscape"],
    ["横向", "landscape"],
    ["横图", "landscape"],
    ["竖构图", "portrait"],
    ["竖屏", "portrait"],
    ["竖向", "portrait"],
    ["竖图", "portrait"],
  ] as const) {
    const idx = lowerSimp.indexOf(w);
    if (idx >= 0 && isRangeFree(used, idx, idx + w.length)) {
      markRange(used, idx, idx + w.length);
      filters.orientation = code;
      spans.push({
        text: normalized.slice(idx, idx + w.length),
        start: idx,
        end: idx + w.length,
        kind: "attribute",
        rule_id: "attr_orientation",
      });
      break;
    }
  }

  const seenTagNames = new Set<string>();
  for (const [kw, tagName] of [
    ["截图", "截图"],
    ["截屏", "截图"],
    ["广角", "广角"],
    ["长焦", "长焦"],
  ] as const) {
    const idx = lowerSimp.indexOf(kw);
    if (idx >= 0 && isRangeFree(used, idx, idx + kw.length)) {
      markRange(used, idx, idx + kw.length);
      if (!seenTagNames.has(tagName)) {
        seenTagNames.add(tagName);
        filters.tags.push(
          dict?.allTagsByName.get(tagName) ?? { tag_id: 0, name: tagName },
        );
      }
      spans.push({
        text: normalized.slice(idx, idx + kw.length),
        start: idx,
        end: idx + kw.length,
        kind: "tag",
        rule_id: "attr_auto_tag",
      });
    }
  }

  for (const cam of dict?.cameras ?? []) {
    const key = cam.toLowerCase();
    if (key.length < 3) continue;
    const idx = lowerSimp.indexOf(key);
    if (
      idx >= 0 &&
      isRangeFree(used, idx, idx + key.length) &&
      isAsciiBoundary(lowerSimp, idx, idx + key.length)
    ) {
      markRange(used, idx, idx + key.length);
      filters.camera = { query: cam, label: cam };
      spans.push({
        text: normalized.slice(idx, idx + key.length),
        start: idx,
        end: idx + key.length,
        kind: "camera",
        rule_id: "camera_model_dict",
      });
      break;
    }
  }

  if (!filters.camera) {
    for (const [alias, query, label] of CAMERA_BRAND_ALIASES) {
      const idx = lowerSimp.indexOf(alias);
      if (idx < 0 || !isRangeFree(used, idx, idx + alias.length)) continue;
      if (/^[a-z0-9]+$/.test(alias) && !isAsciiBoundary(lowerSimp, idx, idx + alias.length)) {
        continue;
      }
      markRange(used, idx, idx + alias.length);
      filters.camera = { query, label } as CameraFilter;
      spans.push({
        text: normalized.slice(idx, idx + alias.length),
        start: idx,
        end: idx + alias.length,
        kind: "camera",
        rule_id: "camera_brand",
      });
      break;
    }
  }

  for (const tag of dict?.customTags ?? []) {
    const key = normalizeTradToSimp(tag.name).toLowerCase();
    if (!key) continue;
    const idx = lowerSimp.indexOf(key);
    if (idx >= 0 && isRangeFree(used, idx, idx + key.length)) {
      markRange(used, idx, idx + key.length);
      if (!seenTagNames.has(tag.name)) {
        seenTagNames.add(tag.name);
        filters.tags.push(tag);
      }
      spans.push({
        text: normalized.slice(idx, idx + key.length),
        start: idx,
        end: idx + key.length,
        kind: "tag",
        rule_id: "custom_tag",
      });
    }
  }

  // 5. 残余词清洗
  const residualParts: string[] = [];
  let cur = "";
  for (let i = 0; i < normalized.length; i++) {
    if (used[i]) {
      if (cur.trim()) {
        residualParts.push(cur.trim());
        cur = "";
      }
    } else {
      cur += normalized[i];
    }
  }
  if (cur.trim()) residualParts.push(cur.trim());

  const cleanedTokens: string[] = [];
  for (const part of residualParts) {
    for (const piece of part.split(/[\s,，。、;；!！?？·]+/)) {
      const cleaned = stripResidualStopwords(piece);
      if (cleaned) cleanedTokens.push(cleaned);
    }
  }
  const semanticText = cleanedTokens.join(" ").trim() || null;

  spans.sort((a, b) => a.start - b.start);

  return {
    raw_query: rawQuery,
    normalized_query: normalized,
    filters,
    semantic_text: semanticText,
    unresolved_aliases: unresolvedAliases,
    spans,
  };
}

// ───────────────────────── 可编辑筛选芯片 ─────────────────────────

export type FilterChipKind =
  | "date"
  | "place"
  | "person"
  | "min_faces"
  | "tag"
  | "orientation"
  | "favorite"
  | "camera"
  | "keyword";

export interface SearchFilterChip {
  id: string;
  kind: FilterChipKind;
  key: string;
  icon: string;
  label: string;
  tone: "default" | "gold" | "warning" | "accent";
}

export function buildFilterChips(
  filters: StructuredFilters,
  semanticText?: string | null,
): SearchFilterChip[] {
  const chips: SearchFilterChip[] = [];

  if (filters.date_range) {
    chips.push({
      id: "date",
      kind: "date",
      key: "date",
      icon: "◷",
      label: filters.date_range.label,
      tone: "gold",
    });
  }

  for (const pl of filters.places) {
    chips.push({
      id: `place:${pl.term}`,
      kind: "place",
      key: pl.term,
      icon: "◇",
      label: pl.known_in_library ? pl.term : `${pl.term}（库中无记录）`,
      tone: pl.known_in_library ? "default" : "warning",
    });
  }

  for (const person of filters.people) {
    const label = person.matched_alias
      ? `${person.display_name}（${person.matched_alias}）`
      : person.display_name;
    chips.push({
      id: `person:${person.person_id}`,
      kind: "person",
      key: String(person.person_id),
      icon: "◌",
      label,
      tone: "default",
    });
  }

  if (filters.min_faces != null) {
    chips.push({
      id: "min_faces",
      kind: "min_faces",
      key: "min_faces",
      icon: "◎",
      label: `合影（≥${filters.min_faces}人）`,
      tone: "default",
    });
  }

  if (filters.is_favorite === true) {
    chips.push({
      id: "favorite",
      kind: "favorite",
      key: "favorite",
      icon: "★",
      label: "仅收藏",
      tone: "gold",
    });
  }

  if (filters.orientation) {
    chips.push({
      id: "orientation",
      kind: "orientation",
      key: "orientation",
      icon: filters.orientation === "landscape" ? "▭" : "▯",
      label: filters.orientation === "landscape" ? "横向" : "竖向",
      tone: "default",
    });
  }

  if (filters.camera) {
    chips.push({
      id: "camera",
      kind: "camera",
      key: "camera",
      icon: "◈",
      label: filters.camera.label,
      tone: "default",
    });
  }

  for (const tag of filters.tags) {
    chips.push({
      id: `tag:${tag.name}`,
      kind: "tag",
      key: tag.name,
      icon: "#",
      label: tag.name,
      tone: "default",
    });
  }

  const trimmedSem = semanticText?.trim();
  if (trimmedSem) {
    chips.push({
      id: "keyword",
      kind: "keyword",
      key: "keyword",
      icon: "✦",
      label: `关键词：${trimmedSem}`,
      tone: "accent",
    });
  }

  return chips;
}

/** 不可变地移除单个筛选芯片，返回新的 filters 与 semanticText */
export function removeFilterChip(
  filters: StructuredFilters,
  semanticText: string | null | undefined,
  chip: Pick<SearchFilterChip, "kind" | "key">,
): { filters: StructuredFilters; semanticText: string | null } {
  const next: StructuredFilters = {
    ...filters,
    places: [...filters.places],
    people: [...filters.people],
    tags: [...filters.tags],
  };
  let nextSem = semanticText?.trim() || null;

  switch (chip.kind) {
    case "date":
      next.date_range = null;
      break;
    case "place":
      next.places = next.places.filter((p) => p.term !== chip.key);
      break;
    case "person":
      next.people = next.people.filter((p) => String(p.person_id) !== chip.key);
      break;
    case "min_faces":
      next.min_faces = null;
      break;
    case "tag":
      next.tags = next.tags.filter((t) => t.name !== chip.key);
      break;
    case "orientation":
      next.orientation = null;
      break;
    case "favorite":
      next.is_favorite = null;
      break;
    case "camera":
      next.camera = null;
      break;
    case "keyword":
      nextSem = null;
      break;
  }

  return { filters: next, semanticText: nextSem };
}

/** 应用空结果放宽建议（支持移除指定条件，或将未知地点转为关键词检索） */
export function applyRelaxHint(
  filters: StructuredFilters,
  semanticText: string | null | undefined,
  hint: Pick<RelaxHint, "kind" | "key">,
  convertPlaceToKeyword = false,
): { filters: StructuredFilters; semanticText: string | null } {
  const removed = removeFilterChip(filters, semanticText, {
    kind: hint.kind as FilterChipKind,
    key: hint.key,
  });
  if (convertPlaceToKeyword && hint.kind === "place") {
    const merged = [removed.semanticText, hint.key].filter(Boolean).join(" ").trim();
    return { filters: removed.filters, semanticText: merged || null };
  }
  return removed;
}

// ───────────────────────── 搜索结果排序与时间轴分组 ─────────────────────────

function compareTakenDesc(a: SearchHit, b: SearchHit): number {
  const ta = a.photo.taken_at;
  const tb = b.photo.taken_at;
  const aValid = typeof ta === "number" && Number.isFinite(ta);
  const bValid = typeof tb === "number" && Number.isFinite(tb);
  if (aValid && bValid && ta !== tb) return (tb as number) - (ta as number);
  if (aValid !== bValid) return aValid ? -1 : 1;
  return b.photo.id - a.photo.id;
}

function compareTakenAsc(a: SearchHit, b: SearchHit): number {
  const ta = a.photo.taken_at;
  const tb = b.photo.taken_at;
  const aValid = typeof ta === "number" && Number.isFinite(ta);
  const bValid = typeof tb === "number" && Number.isFinite(tb);
  if (aValid && bValid && ta !== tb) return (ta as number) - (tb as number);
  if (aValid !== bValid) return aValid ? -1 : 1;
  return a.photo.id - b.photo.id;
}

export function sortSearchHits(
  hits: readonly SearchHit[],
  sort: SearchSort,
  hasKeyword: boolean,
): SearchHit[] {
  const copy = [...hits];
  if (sort === "relevance" && hasKeyword) {
    copy.sort((a, b) => (b.score !== a.score ? b.score - a.score : compareTakenDesc(a, b)));
    return copy;
  }
  if (sort === "taken_asc") {
    copy.sort(compareTakenAsc);
    return copy;
  }
  copy.sort(compareTakenDesc);
  return copy;
}

export function groupSearchHitsByMonth(hits: readonly SearchHit[]): {
  groups: TimelineGroup[];
  yearSections: TimelineYearSection[];
} {
  const photos = hits.map((h) => h.photo);
  const groups = groupPhotosByMonth(photos);
  const yearSections = groupTimelineByYear(groups);
  return { groups, yearSections };
}

export function formatMatchReason(reason: MatchReason): string {
  switch (reason.kind) {
    case "date_match":
      return `时间命中：${reason.label}`;
    case "place_match":
      return `地点命中：${reason.label}`;
    case "person_match":
      return `人物命中：${reason.name}`;
    case "group_photo_match":
      return `合影命中：检测到 ${reason.face_count} 张人脸`;
    case "tag_match":
      return `标签命中：${reason.name}`;
    case "favorite_match":
      return "已收藏照片";
    case "orientation_match":
      return `构图方向：${reason.label}`;
    case "camera_match":
      return `相机设备：${reason.label}`;
    case "keyword_match":
      return `关键词命中「${reason.query}」（${reason.channel === "fts5" ? "FTS5" : "子串检索"}）`;
    case "semantic": {
      const lowConf = Boolean(reason.low_confidence);
      const tier = lowConf
        ? "low"
        : (reason.confidence ??
          (reason.score >= 0.5 ? "high" : reason.score >= 0.465 ? "medium" : "low"));
      const tierLabel = tier === "high" ? "高匹配" : tier === "medium" ? "中匹配" : "低匹配";
      const approxTag = lowConf ? "·近似候选" : "";
      const rankPart =
        reason.rank != null && reason.rank >= 1 ? `最接近 #${reason.rank} · ` : "";
      const ver = reason.model_version ? ` v${reason.model_version}` : "";
      return `画面语义：${tierLabel}${approxTag}（${rankPart}余弦 ${reason.score.toFixed(3)} · ${reason.model_id}${ver}）`;
    }
  }
}
