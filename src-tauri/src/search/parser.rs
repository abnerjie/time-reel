//! 自然语言查询理解：`QueryParser` trait + `RuleQueryParser`（确定性规则 + 本库动态词典）
//!
//! 零模型依赖、零外部 C 依赖、全部按 Unicode 字符索引切分，确保中文不会产生 UTF-8 字节越界。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone};
use sqlx::{Row, SqlitePool};

use super::types::{
    CameraFilter, DateRangeFilter, ParseSpan, ParsedSearchQuery, PersonFilter, PlaceFilter,
    StructuredFilters, TagFilter,
};

pub const LOCATION_TAG_PREFIX: &str = "地点:";
pub const FALLBACK_LOCATION_TAG: &str = "地点:有坐标";

/// 可插拔查询解析器接口（Phase S1 默认 `RuleQueryParser`，后续可扩展 `SlmQueryParser`）
pub trait QueryParser: Send + Sync {
    fn parse(
        &self,
        raw_query: &str,
        dict: &SearchDictionary,
        now: DateTime<Local>,
    ) -> ParsedSearchQuery;

    fn parse_now(&self, raw_query: &str, dict: &SearchDictionary) -> ParsedSearchQuery {
        self.parse(raw_query, dict, Local::now())
    }
}

/// 词典中的地点条目（已做简繁归一与后缀剥离）
#[derive(Debug, Clone)]
pub struct PlaceDictEntry {
    /// 匹配键（简繁归一、小写）
    pub key: String,
    /// 展示名（如 "深圳"、"香港"）
    pub display: String,
    /// 该地名命中的本库 `地点:*` 标签全集（如 `["地点:深圳市·南山区", "地点:深圳市·龙岗区"]`）
    pub tag_names: Vec<String>,
}

/// 词典中的已命名人物
#[derive(Debug, Clone)]
pub struct PersonDictEntry {
    pub person_id: i64,
    pub name: String,
    pub normalized_key: String,
}

/// 词典中的人物称谓别名
#[derive(Debug, Clone)]
pub struct AliasDictEntry {
    pub alias: String,
    pub normalized_key: String,
    pub person_id: i64,
    pub person_display_name: String,
    pub is_self: bool,
}

/// 从本机 SQLite 动态加载的闭合实体词典
#[derive(Debug, Clone, Default)]
pub struct SearchDictionary {
    /// 按 key 字符长度倒序排列，便于最长优先匹配
    pub places: Vec<PlaceDictEntry>,
    pub people: Vec<PersonDictEntry>,
    pub aliases: Vec<AliasDictEntry>,
    pub self_person: Option<PersonFilter>,
    pub custom_tags: Vec<TagFilter>,
    /// 所有标签名 -> TagFilter（用于查找内置自动/系统标签 ID）
    pub all_tags_by_name: HashMap<String, TagFilter>,
    /// 本库实际出现过的相机型号/厂商列表（按长度倒序）
    pub cameras: Vec<String>,
}

impl SearchDictionary {
    /// 从真实数据库加载地点/人物/别名/标签/相机词典
    pub async fn load_from_db(pool: &SqlitePool) -> anyhow::Result<Self> {
        let mut dict = Self::default();

        // 1. 加载全部标签
        let tag_rows = sqlx::query("SELECT id, name, kind FROM tags ORDER BY id ASC")
            .fetch_all(pool)
            .await?;

        let mut existing_location_tags: HashSet<String> = HashSet::new();
        let mut place_map: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();

        for row in tag_rows {
            let id: i64 = row.get("id");
            let name: String = row.get("name");
            let kind: String = row.get("kind");

            let tf = TagFilter {
                tag_id: id,
                name: name.clone(),
            };
            dict.all_tags_by_name.insert(name.clone(), tf.clone());

            if kind == "custom" {
                dict.custom_tags.push(tf);
            } else if name.starts_with(LOCATION_TAG_PREFIX) && name != FALLBACK_LOCATION_TAG {
                existing_location_tags.insert(name.clone());
                let raw_label = name.trim_start_matches(LOCATION_TAG_PREFIX);
                register_place_variants(&mut place_map, raw_label, &name);
                for seg in raw_label.split(['·', ' ', ',', '，', '/']) {
                    let s = seg.trim();
                    if !s.is_empty() {
                        register_place_variants(&mut place_map, s, &name);
                    }
                }
            }
        }

        // 2. 加载 geocode_cache 的省/市/区/国家层级（使「广东」能命中「深圳市·南山区」等）
        let geo_rows = sqlx::query(
            r#"SELECT country, state, city, district, label
               FROM geocode_cache
               WHERE label IS NOT NULL AND TRIM(label) != ''"#,
        )
        .fetch_all(pool)
        .await?;

        for row in geo_rows {
            let label: String = row.get("label");
            let tag_name = format!("{LOCATION_TAG_PREFIX}{label}");
            if !existing_location_tags.is_empty() && !existing_location_tags.contains(&tag_name) {
                // 仅挂载库中实际存在关联标签的地点，避免缓存残留造成幽灵地点
                continue;
            }
            let fields: [Option<String>; 5] = [
                row.get("country"),
                row.get("state"),
                row.get("city"),
                row.get("district"),
                Some(label),
            ];
            for field in fields.into_iter().flatten() {
                let trimmed = field.trim();
                if !trimmed.is_empty() {
                    register_place_variants(&mut place_map, trimmed, &tag_name);
                }
            }
        }

        dict.places = place_map
            .into_iter()
            .map(|(key, (display, tags))| PlaceDictEntry {
                key,
                display,
                tag_names: tags.into_iter().collect(),
            })
            .collect();
        dict.places
            .sort_by(|a, b| b.key.chars().count().cmp(&a.key.chars().count()).then(a.key.cmp(&b.key)));

        // 3. 加载已命名人物
        let people_rows = sqlx::query(
            "SELECT id, name FROM people WHERE name IS NOT NULL AND TRIM(name) != '' ORDER BY id ASC",
        )
        .fetch_all(pool)
        .await?;
        let mut person_name_by_id: HashMap<i64, String> = HashMap::new();
        for row in people_rows {
            let id: i64 = row.get("id");
            let name: String = row.get::<String, _>("name").trim().to_string();
            if name.is_empty() {
                continue;
            }
            person_name_by_id.insert(id, name.clone());
            dict.people.push(PersonDictEntry {
                person_id: id,
                normalized_key: normalize_entity_key(&name),
                name,
            });
        }
        dict.people.sort_by(|a, b| {
            b.normalized_key
                .chars()
                .count()
                .cmp(&a.normalized_key.chars().count())
        });

        // 4. 加载 person_aliases（若表不存在则安全跳过，保证降级）
        let aliases_table_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='person_aliases')",
        )
        .fetch_one(pool)
        .await
        .unwrap_or(false);

        if aliases_table_exists {
            let alias_rows = sqlx::query(
                r#"SELECT pa.alias, pa.person_id, pa.is_self, p.name AS person_name
                   FROM person_aliases pa
                   INNER JOIN people p ON p.id = pa.person_id"#,
            )
            .fetch_all(pool)
            .await?;

            for row in alias_rows {
                let alias: String = row.get("alias");
                let person_id: i64 = row.get("person_id");
                let is_self: bool = row.get::<i64, _>("is_self") != 0;
                let person_name: Option<String> = row.get("person_name");
                let display_name = person_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .or_else(|| person_name_by_id.get(&person_id).cloned())
                    .unwrap_or_else(|| format!("人物 #{person_id}"));

                if is_self && dict.self_person.is_none() {
                    dict.self_person = Some(PersonFilter {
                        person_id,
                        display_name: display_name.clone(),
                        matched_alias: Some("我".into()),
                    });
                }

                let trimmed_alias = alias.trim();
                if !trimmed_alias.is_empty() {
                    dict.aliases.push(AliasDictEntry {
                        alias: trimmed_alias.to_string(),
                        normalized_key: normalize_entity_key(trimmed_alias),
                        person_id,
                        person_display_name: display_name,
                        is_self,
                    });
                }
            }
            dict.aliases.sort_by(|a, b| {
                b.normalized_key
                    .chars()
                    .count()
                    .cmp(&a.normalized_key.chars().count())
            });
        }

        // 5. 手打标签按长度倒序
        dict.custom_tags.sort_by(|a, b| {
            b.name
                .chars()
                .count()
                .cmp(&a.name.chars().count())
                .then(a.name.cmp(&b.name))
        });

        // 6. 加载相机型号与厂商
        let cam_rows = sqlx::query(
            r#"SELECT DISTINCT camera_make, camera_model FROM photos
               WHERE camera_make IS NOT NULL OR camera_model IS NOT NULL"#,
        )
        .fetch_all(pool)
        .await?;
        let mut cams: BTreeSet<String> = BTreeSet::new();
        for row in cam_rows {
            if let Some(m) = row.get::<Option<String>, _>("camera_model") {
                let t = m.trim();
                if t.chars().count() >= 2 {
                    cams.insert(t.to_string());
                }
            }
            if let Some(m) = row.get::<Option<String>, _>("camera_make") {
                let t = m.trim();
                if t.chars().count() >= 2 {
                    cams.insert(t.to_string());
                }
            }
        }
        dict.cameras = cams.into_iter().collect();
        dict.cameras
            .sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then(a.cmp(b)));

        Ok(dict)
    }

    /// 供单元测试手动注册地点
    pub fn add_place(&mut self, display: &str, tag_names: &[&str]) {
        let mut map: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();
        for existing in &self.places {
            map.insert(
                existing.key.clone(),
                (
                    existing.display.clone(),
                    existing.tag_names.iter().cloned().collect(),
                ),
            );
        }
        for &tag in tag_names {
            register_place_variants(&mut map, display, tag);
        }
        self.places = map
            .into_iter()
            .map(|(key, (display, tags))| PlaceDictEntry {
                key,
                display,
                tag_names: tags.into_iter().collect(),
            })
            .collect();
        self.places
            .sort_by(|a, b| b.key.chars().count().cmp(&a.key.chars().count()).then(a.key.cmp(&b.key)));
    }
}

/// 常见地名繁→简归一（覆盖港澳台与高频行政区划汉字）
pub fn normalize_trad_to_simp(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            '門' => '门',
            '島' => '岛',
            '龍' => '龙',
            '區' => '区',
            '灣' => '湾',
            '臺' => '台',
            '廣' => '广',
            '東' => '东',
            '國' => '国',
            '陽' => '阳',
            '華' => '华',
            '縣' => '县',
            '鎮' => '镇',
            '鄉' => '乡',
            '莊' => '庄',
            '園' => '园',
            '橋' => '桥',
            '濱' => '滨',
            '寧' => '宁',
            '蘇' => '苏',
            '溫' => '温',
            '廈' => '厦',
            '蘭' => '兰',
            '慶' => '庆',
            '漢' => '汉',
            '瀋' => '沈',
            '長' => '长',
            '萬' => '万',
            '豐' => '丰',
            '雲' => '云',
            '貴' => '贵',
            '陝' => '陕',
            '遼' => '辽',
            '齊' => '齐',
            '魯' => '鲁',
            '滬' => '沪',
            '粵' => '粤',
            '瓊' => '琼',
            '亞' => '亚',
            '歐' => '欧',
            '洲' => '洲',
            '興' => '兴',
            '寶' => '宝',
            '福' => '福',
            '羅' => '罗',
            '鹽' => '盐',
            '坪' => '坪',
            '鳳' => '凤',
            '黃' => '黄',
            '鶴' => '鹤',
            '嶺' => '岭',
            '關' => '关',
            '邊' => '边',
            '馬' => '马',
            '鳥' => '鸟',
            '漁' => '渔',
            '麗' => '丽',
            '恆' => '恒',
            '愛' => '爱',
            '樂' => '乐',
            '義' => '义',
            '禮' => '礼',
            '開' => '开',
            '發' => '发',
            '達' => '达',
            '進' => '进',
            '遠' => '远',
            '運' => '运',
            '過' => '过',
            '還' => '还',
            '這' => '这',
            '裡' => '里',
            '銀' => '银',
            '鐵' => '铁',
            '銅' => '铜',
            '錦' => '锦',
            '鍾' => '钟',
            '靜' => '静',
            '風' => '风',
            '飛' => '飞',
            '館' => '馆',
            '驛' => '驿',
            '雙' => '双',
            '雜' => '杂',
            '電' => '电',
            '青' => '青',
            '頭' => '头',
            '顆' => '颗',
            '點' => '点',
            '黨' => '党',
            _ => c,
        })
        .collect()
}

fn normalize_entity_key(s: &str) -> String {
    normalize_trad_to_simp(s.trim()).to_lowercase()
}

fn strip_admin_suffix(s: &str) -> Option<String> {
    const SUFFIXES: &[&str] = &[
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
    for suf in SUFFIXES {
        if let Some(stem) = s.strip_suffix(suf) {
            if stem.chars().count() >= 2 {
                return Some(stem.to_string());
            }
        }
    }
    None
}

fn register_place_variants(
    map: &mut BTreeMap<String, (String, BTreeSet<String>)>,
    raw_term: &str,
    tag_name: &str,
) {
    let trimmed = raw_term.trim();
    if trimmed.chars().count() < 2 {
        return;
    }
    let simp = normalize_trad_to_simp(trimmed);
    let key = simp.to_lowercase();
    map.entry(key)
        .or_insert_with(|| (simp.clone(), BTreeSet::new()))
        .1
        .insert(tag_name.to_string());

    if let Some(stem) = strip_admin_suffix(&simp) {
        let stem_key = stem.to_lowercase();
        map.entry(stem_key)
            .or_insert_with(|| (stem, BTreeSet::new()))
            .1
            .insert(tag_name.to_string());
    }
}

/// 规则 + 本库动态词典解析器
#[derive(Debug, Default, Clone)]
pub struct RuleQueryParser;

/// 内置亲属/关系称谓词表（未绑定 `person_aliases` 时触发引导芯片）
const BUILTIN_RELATION_WORDS: &[&str] = &[
    "老婆", "妻子", "太太", "爱人", "老公", "丈夫", "爸爸", "父亲", "妈妈", "母亲", "儿子",
    "女儿", "爷爷", "奶奶", "外公", "外婆", "哥哥", "姐姐", "弟弟", "妹妹", "闺蜜",
];

/// 合影/合照触发词
const GROUP_PHOTO_WORDS: &[&str] = &["一起拍", "合照", "合影", "同框", "一起"];

/// 常见非 GPS 场景词（避免「在海边」「在家里」被误判为未知城市名）
const SCENE_NON_PLACE_WORDS: &[&str] = &[
    "海边", "海滩", "山上", "山顶", "山里", "室内", "室外", "户外", "家里", "家中", "屋里",
    "路上", "街上", "街头", "车上", "船上", "飞机上", "阳台", "窗边", "草地", "树下", "水里",
    "水边", "河边", "湖边", "江边", "桌子上", "床上", "沙发上", "公园", "学校", "校园", "公司",
    "办公室", "咖啡馆", "餐厅", "饭店", "夜里", "晚上", "雨中", "雪中", "阳光下", "夕阳下",
    "花丛", "林间", "田野",
];

/// 相机品牌中文/英文别名映射（按匹配词长度倒序）
const CAMERA_BRAND_ALIASES: &[(&str, &str, &str)] = &[
    ("hasselblad", "Hasselblad", "哈苏 (Hasselblad)"),
    ("panasonic", "Panasonic", "松下 (Panasonic)"),
    ("fujifilm", "FUJIFILM", "富士 (Fujifilm)"),
    ("olympus", "OLYMPUS", "奥林巴斯 (Olympus)"),
    ("samsung", "samsung", "三星 (Samsung)"),
    ("iphone", "iPhone", "iPhone"),
    ("xiaomi", "Xiaomi", "小米 (Xiaomi)"),
    ("huawei", "HUAWEI", "华为 (Huawei)"),
    ("canon", "Canon", "佳能 (Canon)"),
    ("nikon", "Nikon", "尼康 (Nikon)"),
    ("apple", "Apple", "Apple"),
    ("leica", "Leica", "徕卡 (Leica)"),
    ("ricoh", "RICOH", "理光 (Ricoh)"),
    ("lumix", "Panasonic", "松下 (Lumix)"),
    ("olymp", "OLYMPUS", "奥林巴斯 (Olympus)"),
    ("sony", "Sony", "索尼 (Sony)"),
    ("fuji", "FUJIFILM", "富士 (Fujifilm)"),
    ("dji", "DJI", "大疆 (DJI)"),
    ("奥林巴斯", "OLYMPUS", "奥林巴斯 (Olympus)"),
    ("佳能", "Canon", "佳能 (Canon)"),
    ("索尼", "Sony", "索尼 (Sony)"),
    ("尼康", "Nikon", "尼康 (Nikon)"),
    ("苹果", "Apple", "Apple"),
    ("富士", "FUJIFILM", "富士 (Fujifilm)"),
    ("徕卡", "Leica", "徕卡 (Leica)"),
    ("华为", "HUAWEI", "华为 (Huawei)"),
    ("小米", "Xiaomi", "小米 (Xiaomi)"),
    ("三星", "samsung", "三星 (Samsung)"),
    ("大疆", "DJI", "大疆 (DJI)"),
    ("理光", "RICOH", "理光 (Ricoh)"),
    ("松下", "Panasonic", "松下 (Panasonic)"),
    ("哈苏", "Hasselblad", "哈苏 (Hasselblad)"),
];

impl QueryParser for RuleQueryParser {
    fn parse(
        &self,
        raw_query: &str,
        dict: &SearchDictionary,
        now: DateTime<Local>,
    ) -> ParsedSearchQuery {
        let normalized = normalize_query_text(raw_query);
        if normalized.is_empty() {
            return ParsedSearchQuery {
                raw_query: raw_query.to_string(),
                normalized_query: String::new(),
                ..Default::default()
            };
        }

        let chars: Vec<char> = normalized.chars().collect();
        let lower_simp: Vec<char> = normalize_trad_to_simp(&normalized)
            .to_lowercase()
            .chars()
            .collect();
        let mut used = vec![false; chars.len()];
        let mut filters = StructuredFilters::default();
        let mut spans: Vec<ParseSpan> = Vec::new();
        let mut unresolved_aliases: Vec<String> = Vec::new();

        // 第 2 步：时间与季节抽取
        if let Some((dr, span)) = extract_date_range(&chars, &used, now) {
            mark_used(&mut used, span.start, span.end);
            filters.date_range = Some(dr);
            spans.push(span);
        }

        // 第 3 步：人物、亲属别名与合影抽取
        extract_people_and_group(
            &chars,
            &lower_simp,
            &mut used,
            dict,
            &mut filters,
            &mut unresolved_aliases,
            &mut spans,
        );

        // 第 4 步：地点抽取（先介词锚定，再本库实体匹配）
        extract_places(&chars, &lower_simp, &mut used, dict, &mut filters, &mut spans);

        // 第 5 步：属性（收藏/方向/内置标签）、相机与用户自定义标签抽取
        extract_attributes_cameras_tags(
            &chars,
            &lower_simp,
            &mut used,
            dict,
            &mut filters,
            &mut spans,
        );

        // 第 6 步：残余词清洗 -> semantic_text
        let semantic_text = extract_residual_semantic_text(&chars, &used);

        spans.sort_by_key(|s| s.start);

        ParsedSearchQuery {
            raw_query: raw_query.to_string(),
            normalized_query: normalized,
            filters,
            semantic_text,
            unresolved_aliases,
            spans,
        }
    }
}

/// 第 1 步：全角转半角 + 中文数字日期规范化 + 多空白折叠
pub fn normalize_query_text(raw: &str) -> String {
    let mut half = String::with_capacity(raw.len());
    for c in raw.chars() {
        let mapped = match c {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '—' | '–' => '-',
            _ => c,
        };
        half.push(mapped);
    }

    let converted = normalize_chinese_date_numbers(&half);
    converted
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn zh_digit(c: char) -> Option<u32> {
    match c {
        '零' | '〇' => Some(0),
        '一' => Some(1),
        '二' | '两' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn parse_small_zh_number(slice: &[char]) -> Option<u32> {
    if slice.is_empty() || slice.len() > 3 {
        return None;
    }
    if slice.len() == 1 {
        if slice[0] == '十' {
            return Some(10);
        }
        return zh_digit(slice[0]);
    }
    if slice.len() == 2 {
        if slice[0] == '十' {
            let d = zh_digit(slice[1])?;
            return Some(10 + d);
        }
        if slice[1] == '十' {
            let d = zh_digit(slice[0])?;
            return Some(d * 10);
        }
    }
    if slice.len() == 3 && slice[1] == '十' {
        let tens = zh_digit(slice[0])?;
        let ones = zh_digit(slice[2])?;
        return Some(tens * 10 + ones);
    }
    None
}

/// 将日期/相对时间上下文中的中文数字转为阿拉伯数字（如「二零二五年八月」→「2025年8月」、「近三个月」→「近3个月」）
fn normalize_chinese_date_numbers(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < n {
        // 1) 四位中文年份（如 二零二五年 / 二〇二六）
        if i + 4 <= n {
            if let (Some(d0), Some(d1), Some(d2), Some(d3)) = (
                zh_digit(chars[i]),
                zh_digit(chars[i + 1]),
                zh_digit(chars[i + 2]),
                zh_digit(chars[i + 3]),
            ) {
                let year = d0 * 1000 + d1 * 100 + d2 * 10 + d3;
                let followed_by_year = i + 4 < n && chars[i + 4] == '年';
                if (1970..=2099).contains(&year) && followed_by_year {
                    out.push_str(&year.to_string());
                    i += 4;
                    continue;
                }
            }
        }

        // 2) 中文数字 1..=31 后接 月/日/号/天/周/个月
        let mut matched_small = false;
        for len in (1..=3).rev() {
            if i + len < n {
                if let Some(num) = parse_small_zh_number(&chars[i..i + len]) {
                    let next = chars[i + len];
                    let is_unit = matches!(next, '月' | '日' | '号' | '天' | '周')
                        || (next == '个' && i + len + 1 < n && chars[i + len + 1] == '月');
                    if is_unit && (1..=31).contains(&num) {
                        out.push_str(&num.to_string());
                        i += len;
                        matched_small = true;
                        break;
                    }
                }
            }
        }
        if matched_small {
            continue;
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn mark_used(used: &mut [bool], start: usize, end: usize) {
    for u in used.iter_mut().take(end).skip(start) {
        *u = true;
    }
}

fn range_free(used: &[bool], start: usize, end: usize) -> bool {
    start < end && end <= used.len() && used[start..end].iter().all(|&u| !u)
}

fn local_day_start(date: NaiveDate) -> i64 {
    let dt = date
        .and_hms_opt(0, 0, 0)
        .expect("valid 00:00:00");
    Local
        .from_local_datetime(&dt)
        .earliest()
        .map(|d| d.timestamp())
        .unwrap_or_else(|| dt.and_utc().timestamp())
}

fn local_day_end(date: NaiveDate) -> i64 {
    let dt = date
        .and_hms_opt(23, 59, 59)
        .expect("valid 23:59:59");
    Local
        .from_local_datetime(&dt)
        .latest()
        .map(|d| d.timestamp())
        .unwrap_or_else(|| dt.and_utc().timestamp())
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(28)
}

fn make_date_range(start: NaiveDate, end: NaiveDate, label: String) -> DateRangeFilter {
    DateRangeFilter {
        start: local_day_start(start),
        end: local_day_end(end),
        label,
    }
}

fn slice_str(chars: &[char], start: usize, end: usize) -> String {
    chars[start..end].iter().collect()
}

fn parse_ascii_uint(chars: &[char], start: usize, max_digits: usize) -> Option<(u32, usize)> {
    let mut end = start;
    let mut val: u32 = 0;
    while end < chars.len() && end - start < max_digits && chars[end].is_ascii_digit() {
        val = val * 10 + (chars[end] as u32 - '0' as u32);
        end += 1;
    }
    if end == start {
        None
    } else {
        Some((val, end))
    }
}

fn skip_spaces(chars: &[char], mut idx: usize) -> usize {
    while idx < chars.len() && chars[idx] == ' ' {
        idx += 1;
    }
    idx
}

fn matches_literal_at(haystack: &[char], pos: usize, needle: &[char]) -> bool {
    pos + needle.len() <= haystack.len() && &haystack[pos..pos + needle.len()] == needle
}

fn is_ascii_word_boundary(chars: &[char], start: usize, end: usize) -> bool {
    let left_ok = start == 0 || !chars[start - 1].is_ascii_alphanumeric();
    let right_ok = end >= chars.len() || !chars[end].is_ascii_alphanumeric();
    left_ok && right_ok
}

fn season_range(base_year: i32, season: &str) -> (NaiveDate, NaiveDate, &'static str) {
    match season {
        "spring" => (
            NaiveDate::from_ymd_opt(base_year, 3, 1).unwrap(),
            NaiveDate::from_ymd_opt(base_year, 5, 31).unwrap(),
            "春天",
        ),
        "summer" => (
            NaiveDate::from_ymd_opt(base_year, 6, 1).unwrap(),
            NaiveDate::from_ymd_opt(base_year, 8, 31).unwrap(),
            "夏天",
        ),
        "autumn" => (
            NaiveDate::from_ymd_opt(base_year, 9, 1).unwrap(),
            NaiveDate::from_ymd_opt(base_year, 11, 30).unwrap(),
            "秋天",
        ),
        _ => {
            let feb_end = days_in_month(base_year + 1, 2);
            (
                NaiveDate::from_ymd_opt(base_year, 12, 1).unwrap(),
                NaiveDate::from_ymd_opt(base_year + 1, 2, feb_end).unwrap(),
                "冬天",
            )
        }
    }
}

fn match_season_word(chars: &[char], pos: usize) -> Option<(&'static str, usize)> {
    const SEASONS: &[(&str, &str)] = &[
        ("春天", "spring"),
        ("春季", "spring"),
        ("夏天", "summer"),
        ("夏季", "summer"),
        ("秋天", "autumn"),
        ("秋季", "autumn"),
        ("冬天", "winter"),
        ("冬季", "winter"),
    ];
    for &(word, code) in SEASONS {
        let wc: Vec<char> = word.chars().collect();
        if matches_literal_at(chars, pos, &wc) {
            return Some((code, pos + wc.len()));
        }
    }
    None
}

fn extract_date_range(
    chars: &[char],
    used: &[bool],
    now: DateTime<Local>,
) -> Option<(DateRangeFilter, ParseSpan)> {
    let n = chars.len();
    let today = now.date_naive();
    let cur_year = today.year();

    // 1. 完整年月日：YYYY年M月D日/号 或 YYYY-MM-DD / YYYY/MM/DD / YYYY.MM.DD
    for i in 0..n {
        if used[i] || !chars[i].is_ascii_digit() {
            continue;
        }
        if i > 0 && chars[i - 1].is_ascii_digit() {
            continue;
        }
        let Some((year, after_y)) = parse_ascii_uint(chars, i, 4) else {
            continue;
        };
        if after_y - i != 4 || !(1970..=2099).contains(&year) {
            continue;
        }
        let p = skip_spaces(chars, after_y);
        if p < n && chars[p] == '年' {
            let p_m = skip_spaces(chars, p + 1);
            if let Some((month, after_m)) = parse_ascii_uint(chars, p_m, 2) {
                let p_mc = skip_spaces(chars, after_m);
                if (1..=12).contains(&month) && p_mc < n && chars[p_mc] == '月' {
                    // 检查是否有日/号
                    let p_d = skip_spaces(chars, p_mc + 1);
                    if let Some((day, after_d)) = parse_ascii_uint(chars, p_d, 2) {
                        let p_dc = skip_spaces(chars, after_d);
                        let end = if p_dc < n && matches!(chars[p_dc], '日' | '号') {
                            p_dc + 1
                        } else {
                            after_d
                        };
                        if let Some(d) = NaiveDate::from_ymd_opt(year as i32, month, day) {
                            if range_free(used, i, end) {
                                return Some((
                                    make_date_range(d, d, format!("{year}年{month}月{day}日")),
                                    ParseSpan {
                                        text: slice_str(chars, i, end),
                                        start: i,
                                        end,
                                        kind: "date".into(),
                                        rule_id: "date_ymd_zh".into(),
                                    },
                                ));
                            }
                        }
                    }
                    // 仅 YYYY年M月
                    let end = p_mc + 1;
                    if range_free(used, i, end) {
                        let s = NaiveDate::from_ymd_opt(year as i32, month, 1)?;
                        let e = NaiveDate::from_ymd_opt(
                            year as i32,
                            month,
                            days_in_month(year as i32, month),
                        )?;
                        return Some((
                            make_date_range(s, e, format!("{year}年{month}月")),
                            ParseSpan {
                                text: slice_str(chars, i, end),
                                start: i,
                                end,
                                kind: "date".into(),
                                rule_id: "date_ym_zh".into(),
                            },
                        ));
                    }
                }
            }
            // YYYY年 + 季节
            let p_s = skip_spaces(chars, p + 1);
            if let Some((season_code, end)) = match_season_word(chars, p_s) {
                if range_free(used, i, end) {
                    let (s, e, s_label) = season_range(year as i32, season_code);
                    return Some((
                        make_date_range(s, e, format!("{year}年{s_label}")),
                        ParseSpan {
                            text: slice_str(chars, i, end),
                            start: i,
                            end,
                            kind: "date".into(),
                            rule_id: "date_year_season".into(),
                        },
                    ));
                }
            }
        } else if p < n && matches!(chars[p], '-' | '/' | '.') {
            let sep = chars[p];
            if let Some((month, after_m)) = parse_ascii_uint(chars, p + 1, 2) {
                if (1..=12).contains(&month) {
                    if after_m < n && chars[after_m] == sep {
                        if let Some((day, after_d)) = parse_ascii_uint(chars, after_m + 1, 2) {
                            if (after_d >= n || !chars[after_d].is_ascii_digit())
                                && range_free(used, i, after_d)
                            {
                                if let Some(d) = NaiveDate::from_ymd_opt(year as i32, month, day) {
                                    return Some((
                                        make_date_range(d, d, format!("{year}年{month}月{day}日")),
                                        ParseSpan {
                                            text: slice_str(chars, i, after_d),
                                            start: i,
                                            end: after_d,
                                            kind: "date".into(),
                                            rule_id: "date_ymd_iso".into(),
                                        },
                                    ));
                                }
                            }
                        }
                    }
                    if (after_m >= n || !chars[after_m].is_ascii_digit())
                        && range_free(used, i, after_m)
                    {
                        let s = NaiveDate::from_ymd_opt(year as i32, month, 1)?;
                        let e = NaiveDate::from_ymd_opt(
                            year as i32,
                            month,
                            days_in_month(year as i32, month),
                        )?;
                        return Some((
                            make_date_range(s, e, format!("{year}年{month}月")),
                            ParseSpan {
                                text: slice_str(chars, i, after_m),
                                start: i,
                                end: after_m,
                                kind: "date".into(),
                                rule_id: "date_ym_iso".into(),
                            },
                        ));
                    }
                }
            }
        }
    }

    // 2. 相对年份 + 季节 / 月份（如 去年冬天、今年夏天、去年8月、今年春天）
    const REL_YEARS: &[(&str, i32)] = &[("今年", 0), ("去年", -1), ("前年", -2)];
    for i in 0..n {
        if used[i] {
            continue;
        }
        for &(yw, offset) in REL_YEARS {
            let yc: Vec<char> = yw.chars().collect();
            if !matches_literal_at(chars, i, &yc) {
                continue;
            }
            let target_year = cur_year + offset;
            let after_y = skip_spaces(chars, i + yc.len());

            // 相对年 + 季节
            if let Some((season_code, end)) = match_season_word(chars, after_y) {
                if range_free(used, i, end) {
                    let (s, e, s_label) = season_range(target_year, season_code);
                    return Some((
                        make_date_range(s, e, format!("{yw}{s_label}")),
                        ParseSpan {
                            text: slice_str(chars, i, end),
                            start: i,
                            end,
                            kind: "date".into(),
                            rule_id: "date_rel_year_season".into(),
                        },
                    ));
                }
            }

            // 相对年 + M月（如 去年8月）
            if let Some((month, after_m)) = parse_ascii_uint(chars, after_y, 2) {
                let p_mc = skip_spaces(chars, after_m);
                if (1..=12).contains(&month)
                    && p_mc < n
                    && chars[p_mc] == '月'
                    && range_free(used, i, p_mc + 1)
                {
                    let s = NaiveDate::from_ymd_opt(target_year, month, 1)?;
                    let e = NaiveDate::from_ymd_opt(
                        target_year,
                        month,
                        days_in_month(target_year, month),
                    )?;
                    return Some((
                        make_date_range(s, e, format!("{target_year}年{month}月")),
                        ParseSpan {
                            text: slice_str(chars, i, p_mc + 1),
                            start: i,
                            end: p_mc + 1,
                            kind: "date".into(),
                            rule_id: "date_rel_year_month".into(),
                        },
                    ));
                }
            }
        }
    }

    // 3. 最近N天 / 近N天 / 最近N周 / 最近N个月 / N个月前
    for i in 0..n {
        if used[i] {
            continue;
        }
        let prefix_len = if matches_literal_at(chars, i, &['最', '近']) {
            Some(2)
        } else if chars[i] == '近' {
            Some(1)
        } else {
            None
        };
        if let Some(plen) = prefix_len {
            let p = skip_spaces(chars, i + plen);
            if let Some((num, after_n)) = parse_ascii_uint(chars, p, 3) {
                let pu = skip_spaces(chars, after_n);
                if num > 0 && pu < n {
                    if chars[pu] == '天' && range_free(used, i, pu + 1) {
                        let start = today - Duration::days((num as i64 - 1).max(0));
                        return Some((
                            make_date_range(start, today, format!("最近{num}天")),
                            ParseSpan {
                                text: slice_str(chars, i, pu + 1),
                                start: i,
                                end: pu + 1,
                                kind: "date".into(),
                                rule_id: "date_recent_days".into(),
                            },
                        ));
                    }
                    if chars[pu] == '周' && range_free(used, i, pu + 1) {
                        let start = today - Duration::days((num as i64) * 7 - 1);
                        return Some((
                            make_date_range(start, today, format!("最近{num}周")),
                            ParseSpan {
                                text: slice_str(chars, i, pu + 1),
                                start: i,
                                end: pu + 1,
                                kind: "date".into(),
                                rule_id: "date_recent_weeks".into(),
                            },
                        ));
                    }
                    if matches_literal_at(chars, pu, &['个', '月']) && range_free(used, i, pu + 2)
                    {
                        let start = subtract_months(today, num);
                        return Some((
                            make_date_range(start, today, format!("最近{num}个月")),
                            ParseSpan {
                                text: slice_str(chars, i, pu + 2),
                                start: i,
                                end: pu + 2,
                                kind: "date".into(),
                                rule_id: "date_recent_months".into(),
                            },
                        ));
                    }
                }
            }
        }
    }

    // 4. 固定相对时间词
    const FIXED_REL: &[&str] = &[
        "这个星期",
        "上个星期",
        "这个月",
        "上个月",
        "今天",
        "今日",
        "昨天",
        "昨日",
        "前天",
        "本周",
        "这周",
        "上周",
        "本月",
        "上月",
        "今年",
        "去年",
        "前年",
    ];
    for i in 0..n {
        if used[i] {
            continue;
        }
        for &kw in FIXED_REL {
            let kc: Vec<char> = kw.chars().collect();
            if !matches_literal_at(chars, i, &kc) || !range_free(used, i, i + kc.len()) {
                continue;
            }
            let (s, e, label) = match kw {
                "今天" | "今日" => (today, today, "今天".to_string()),
                "昨天" | "昨日" => {
                    let y = today - Duration::days(1);
                    (y, y, "昨天".to_string())
                }
                "前天" => {
                    let d = today - Duration::days(2);
                    (d, d, "前天".to_string())
                }
                "本周" | "这周" | "这个星期" => {
                    let wd = today.weekday().num_days_from_monday() as i64;
                    let mon = today - Duration::days(wd);
                    (mon, today, "本周".to_string())
                }
                "上周" | "上个星期" => {
                    let wd = today.weekday().num_days_from_monday() as i64;
                    let this_mon = today - Duration::days(wd);
                    let prev_mon = this_mon - Duration::days(7);
                    let prev_sun = this_mon - Duration::days(1);
                    (prev_mon, prev_sun, "上周".to_string())
                }
                "本月" | "这个月" => {
                    let s = NaiveDate::from_ymd_opt(cur_year, today.month(), 1)?;
                    let e = NaiveDate::from_ymd_opt(
                        cur_year,
                        today.month(),
                        days_in_month(cur_year, today.month()),
                    )?;
                    (s, e, format!("{cur_year}年{}月", today.month()))
                }
                "上个月" | "上月" => {
                    let (y, m) = if today.month() == 1 {
                        (cur_year - 1, 12)
                    } else {
                        (cur_year, today.month() - 1)
                    };
                    let s = NaiveDate::from_ymd_opt(y, m, 1)?;
                    let e = NaiveDate::from_ymd_opt(y, m, days_in_month(y, m))?;
                    (s, e, format!("{y}年{m}月"))
                }
                "今年" => (
                    NaiveDate::from_ymd_opt(cur_year, 1, 1)?,
                    NaiveDate::from_ymd_opt(cur_year, 12, 31)?,
                    format!("{cur_year}年"),
                ),
                "去年" => (
                    NaiveDate::from_ymd_opt(cur_year - 1, 1, 1)?,
                    NaiveDate::from_ymd_opt(cur_year - 1, 12, 31)?,
                    format!("{}年", cur_year - 1),
                ),
                "前年" => (
                    NaiveDate::from_ymd_opt(cur_year - 2, 1, 1)?,
                    NaiveDate::from_ymd_opt(cur_year - 2, 12, 31)?,
                    format!("{}年", cur_year - 2),
                ),
                _ => continue,
            };
            let end = i + kc.len();
            return Some((
                make_date_range(s, e, label),
                ParseSpan {
                    text: slice_str(chars, i, end),
                    start: i,
                    end,
                    kind: "date".into(),
                    rule_id: "date_relative".into(),
                },
            ));
        }
    }

    // 5. 裸年份：YYYY年 或 独立 4 位年份（1990..=2099）
    for i in 0..n {
        if used[i] || !chars[i].is_ascii_digit() {
            continue;
        }
        if i > 0 && chars[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        let Some((year, after_y)) = parse_ascii_uint(chars, i, 4) else {
            continue;
        };
        if after_y - i != 4 || !(1990..=2099).contains(&year) {
            continue;
        }
        if after_y < n && chars[after_y].is_ascii_alphanumeric() {
            continue;
        }
        let p = skip_spaces(chars, after_y);
        let end = if p < n && chars[p] == '年' {
            p + 1
        } else {
            after_y
        };
        if range_free(used, i, end) {
            let s = NaiveDate::from_ymd_opt(year as i32, 1, 1)?;
            let e = NaiveDate::from_ymd_opt(year as i32, 12, 31)?;
            return Some((
                make_date_range(s, e, format!("{year}年")),
                ParseSpan {
                    text: slice_str(chars, i, end),
                    start: i,
                    end,
                    kind: "date".into(),
                    rule_id: "date_year".into(),
                },
            ));
        }
    }

    // 6. 裸季节（春天/夏天/秋天/冬天）
    for i in 0..n {
        if used[i] {
            continue;
        }
        if let Some((season_code, end)) = match_season_word(chars, i) {
            if range_free(used, i, end) {
                let base_year = if season_code == "winter" && today.month() <= 2 {
                    cur_year - 1
                } else {
                    cur_year
                };
                let (s, e, s_label) = season_range(base_year, season_code);
                return Some((
                    make_date_range(s, e, format!("{base_year}年{s_label}")),
                    ParseSpan {
                        text: slice_str(chars, i, end),
                        start: i,
                        end,
                        kind: "date".into(),
                        rule_id: "date_season".into(),
                    },
                ));
            }
        }
    }

    // 7. 裸月份（如 8月、12月 → 默认当年）
    for i in 0..n {
        if used[i] || !chars[i].is_ascii_digit() {
            continue;
        }
        if i > 0 && chars[i - 1].is_ascii_digit() {
            continue;
        }
        let Some((month, after_m)) = parse_ascii_uint(chars, i, 2) else {
            continue;
        };
        if !(1..=12).contains(&month) {
            continue;
        }
        let p = skip_spaces(chars, after_m);
        if p < n && chars[p] == '月' && range_free(used, i, p + 1) {
            let s = NaiveDate::from_ymd_opt(cur_year, month, 1)?;
            let e = NaiveDate::from_ymd_opt(cur_year, month, days_in_month(cur_year, month))?;
            return Some((
                make_date_range(s, e, format!("{cur_year}年{month}月")),
                ParseSpan {
                    text: slice_str(chars, i, p + 1),
                    start: i,
                    end: p + 1,
                    kind: "date".into(),
                    rule_id: "date_month_only".into(),
                },
            ));
        }
    }

    None
}

fn subtract_months(date: NaiveDate, months: u32) -> NaiveDate {
    let total = date.year() * 12 + (date.month() as i32 - 1) - months as i32;
    let y = total.div_euclid(12);
    let m = (total.rem_euclid(12) + 1) as u32;
    let d = date.day().min(days_in_month(y, m));
    NaiveDate::from_ymd_opt(y, m, d).unwrap_or(date)
}

fn extract_people_and_group(
    chars: &[char],
    lower_simp: &[char],
    used: &mut [bool],
    dict: &SearchDictionary,
    filters: &mut StructuredFilters,
    unresolved_aliases: &mut Vec<String>,
    spans: &mut Vec<ParseSpan>,
) {
    let n = chars.len();

    // 1. 合影关键词检测
    for &kw in GROUP_PHOTO_WORDS {
        let kc: Vec<char> = kw.chars().collect();
        for i in 0..n {
            if range_free(used, i, i + kc.len()) && matches_literal_at(lower_simp, i, &kc) {
                mark_used(used, i, i + kc.len());
                filters.min_faces = Some(filters.min_faces.unwrap_or(2).max(2));
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + kc.len()),
                    start: i,
                    end: i + kc.len(),
                    kind: "group_photo".into(),
                    rule_id: "group_photo_keyword".into(),
                });
                break;
            }
        }
    }

    let mut matched_person_ids: HashSet<i64> = HashSet::new();
    let mut matched_alias_keys: HashSet<String> = HashSet::new();

    // 2. 已绑定的 person_aliases（按长度倒序）
    for alias in &dict.aliases {
        if alias.is_self {
            // 「我」仅在搭配他人/合照语境时由下方逻辑附加，避免「我的照片」误触发
            continue;
        }
        let ac: Vec<char> = alias.normalized_key.chars().collect();
        if ac.is_empty() {
            continue;
        }
        for i in 0..n {
            if range_free(used, i, i + ac.len()) && matches_literal_at(lower_simp, i, &ac) {
                if ac.iter().all(|c| c.is_ascii_alphanumeric())
                    && !is_ascii_word_boundary(lower_simp, i, i + ac.len())
                {
                    continue;
                }
                mark_used(used, i, i + ac.len());
                matched_alias_keys.insert(alias.normalized_key.clone());
                if matched_person_ids.insert(alias.person_id) {
                    filters.people.push(PersonFilter {
                        person_id: alias.person_id,
                        display_name: alias.person_display_name.clone(),
                        matched_alias: Some(alias.alias.clone()),
                    });
                }
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + ac.len()),
                    start: i,
                    end: i + ac.len(),
                    kind: "person".into(),
                    rule_id: "person_alias".into(),
                });
                break;
            }
        }
    }

    // 3. 已命名人物（people.name）
    for person in &dict.people {
        let pc: Vec<char> = person.normalized_key.chars().collect();
        if pc.is_empty() {
            continue;
        }
        for i in 0..n {
            if range_free(used, i, i + pc.len()) && matches_literal_at(lower_simp, i, &pc) {
                if pc.iter().all(|c| c.is_ascii_alphanumeric())
                    && !is_ascii_word_boundary(lower_simp, i, i + pc.len())
                {
                    continue;
                }
                mark_used(used, i, i + pc.len());
                if matched_person_ids.insert(person.person_id) {
                    filters.people.push(PersonFilter {
                        person_id: person.person_id,
                        display_name: person.name.clone(),
                        matched_alias: None,
                    });
                }
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + pc.len()),
                    start: i,
                    end: i + pc.len(),
                    kind: "person".into(),
                    rule_id: "person_name".into(),
                });
                break;
            }
        }
    }

    // 4. 若句中含「和我/跟我/与我」且已绑定本人（is_self=1），自动加入本人做交集
    let mentions_with_me = contains_any_literal(lower_simp, &["和我", "跟我", "与我", "我和", "我跟", "我与"]);
    if mentions_with_me && !filters.people.is_empty() {
        if let Some(self_p) = &dict.self_person {
            if matched_person_ids.insert(self_p.person_id) {
                filters.people.insert(0, self_p.clone());
            }
        }
    }

    // 5. 未绑定的内置亲属称谓（触发前端一键绑定引导）
    for &rel in BUILTIN_RELATION_WORDS {
        let rc: Vec<char> = rel.chars().collect();
        if matched_alias_keys.contains(rel) {
            continue;
        }
        for i in 0..n {
            if range_free(used, i, i + rc.len()) && matches_literal_at(lower_simp, i, &rc) {
                mark_used(used, i, i + rc.len());
                if !unresolved_aliases.iter().any(|a| a == rel) {
                    unresolved_aliases.push(rel.to_string());
                }
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + rc.len()),
                    start: i,
                    end: i + rc.len(),
                    kind: "unresolved_alias".into(),
                    rule_id: "person_unresolved_alias".into(),
                });
                break;
            }
        }
    }
}

fn contains_any_literal(haystack: &[char], patterns: &[&str]) -> bool {
    for &p in patterns {
        let pc: Vec<char> = p.chars().collect();
        for i in 0..haystack.len() {
            if matches_literal_at(haystack, i, &pc) {
                return true;
            }
        }
    }
    false
}

fn is_cjk(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn extract_places(
    chars: &[char],
    lower_simp: &[char],
    used: &mut [bool],
    dict: &SearchDictionary,
    filters: &mut StructuredFilters,
    spans: &mut Vec<ParseSpan>,
) {
    let n = chars.len();
    let mut seen_terms: HashSet<String> = HashSet::new();

    // 1. 介词锚定地点：「在/去/到/于 + 地名」
    let mut i = 0;
    while i < n {
        if used[i] || !matches!(chars[i], '在' | '去' | '到' | '于') {
            i += 1;
            continue;
        }
        let p = skip_spaces(chars, i + 1);
        if p >= n || used[p] {
            i += 1;
            continue;
        }

        // 1a) 先尝试在本库地点词典中做最长前缀匹配
        let mut dict_hit: Option<(&PlaceDictEntry, usize)> = None;
        for entry in &dict.places {
            let ec: Vec<char> = entry.key.chars().collect();
            if ec.is_empty() {
                continue;
            }
            if range_free(used, p, p + ec.len()) && matches_literal_at(lower_simp, p, &ec) {
                if ec.iter().all(|c| c.is_ascii_alphanumeric())
                    && !is_ascii_word_boundary(lower_simp, p, p + ec.len())
                {
                    continue;
                }
                dict_hit = Some((entry, p + ec.len()));
                break;
            }
        }

        if let Some((entry, mut end)) = dict_hit {
            // 若紧随单个行政后缀（如「深圳市」匹配了「深圳」），顺带吸收
            if end < n && !used[end] && matches!(chars[end], '市' | '省' | '区' | '县') {
                end += 1;
            }
            mark_used(used, i, end);
            if seen_terms.insert(entry.display.clone()) {
                filters.places.push(PlaceFilter {
                    term: entry.display.clone(),
                    matched_tag_names: entry.tag_names.clone(),
                    known_in_library: true,
                });
            }
            spans.push(ParseSpan {
                text: slice_str(chars, i, end),
                start: i,
                end,
                kind: "place".into(),
                rule_id: "place_prep_dict".into(),
            });
            i = end;
            continue;
        }

        // 1b) 未命中本库词典：抽取未知地名（用于降级提示，如「在东京的夜景」「在巴黎拍的照片」）
        let mut end = p;
        while end < n && !used[end] && end - p < 8 {
            let c = chars[end];
            if c == ' '
                || matches!(
                    c,
                    '的' | '拍' | '照' | '图' | '相' | '和' | '与' | '跟' | '里' | '中' | ',' | '，' | '。' | '、'
                )
            {
                break;
            }
            if !is_cjk(c) && !c.is_ascii_alphabetic() {
                break;
            }
            end += 1;
        }

        if end > p {
            let candidate = slice_str(chars, p, end);
            let cand_simp = normalize_trad_to_simp(&candidate);
            let char_len = cand_simp.chars().count();
            let is_scene = SCENE_NON_PLACE_WORDS
                .iter()
                .any(|&w| cand_simp == w || cand_simp.starts_with(w));
            let is_reserved_attr = is_known_attribute_or_camera_word(&cand_simp);

            if char_len >= 2 && !is_scene && !is_reserved_attr {
                mark_used(used, i, end);
                if seen_terms.insert(cand_simp.clone()) {
                    filters.places.push(PlaceFilter {
                        term: cand_simp,
                        matched_tag_names: Vec::new(),
                        known_in_library: false,
                    });
                }
                spans.push(ParseSpan {
                    text: slice_str(chars, i, end),
                    start: i,
                    end,
                    kind: "place".into(),
                    rule_id: "place_prep_unknown".into(),
                });
                i = end;
                continue;
            }
        }

        i += 1;
    }

    // 2. 无介词直接命中本库地点词典（最长优先，仅匹配库内已有地点，零误判）
    for entry in &dict.places {
        let ec: Vec<char> = entry.key.chars().collect();
        if ec.len() < 2 {
            continue;
        }
        let mut pos = 0;
        while pos + ec.len() <= n {
            if range_free(used, pos, pos + ec.len()) && matches_literal_at(lower_simp, pos, &ec) {
                if ec.iter().all(|c| c.is_ascii_alphanumeric())
                    && !is_ascii_word_boundary(lower_simp, pos, pos + ec.len())
                {
                    pos += 1;
                    continue;
                }
                let mut end = pos + ec.len();
                if end < n && !used[end] && matches!(chars[end], '市' | '省' | '区' | '县') {
                    end += 1;
                }
                mark_used(used, pos, end);
                if seen_terms.insert(entry.display.clone()) {
                    filters.places.push(PlaceFilter {
                        term: entry.display.clone(),
                        matched_tag_names: entry.tag_names.clone(),
                        known_in_library: true,
                    });
                }
                spans.push(ParseSpan {
                    text: slice_str(chars, pos, end),
                    start: pos,
                    end,
                    kind: "place".into(),
                    rule_id: "place_dict".into(),
                });
                pos = end;
            } else {
                pos += 1;
            }
        }
    }
}

fn is_known_attribute_or_camera_word(word: &str) -> bool {
    let lower = word.to_lowercase();
    if matches!(
        lower.as_str(),
        "收藏" | "喜欢" | "最爱" | "横向" | "横屏" | "横图" | "竖向" | "竖屏" | "竖图" | "截图"
            | "截屏" | "广角" | "长焦" | "夜景" | "日落" | "日出" | "合照" | "合影"
    ) {
        return true;
    }
    CAMERA_BRAND_ALIASES.iter().any(|&(k, _, _)| k == lower)
}

fn extract_attributes_cameras_tags(
    chars: &[char],
    lower_simp: &[char],
    used: &mut [bool],
    dict: &SearchDictionary,
    filters: &mut StructuredFilters,
    spans: &mut Vec<ParseSpan>,
) {
    let n = chars.len();

    // 1. 收藏
    const FAV_WORDS: &[&str] = &["收藏的", "收藏", "最爱", "星标", "喜欢"];
    for &w in FAV_WORDS {
        let wc: Vec<char> = w.chars().collect();
        for i in 0..n {
            if range_free(used, i, i + wc.len()) && matches_literal_at(lower_simp, i, &wc) {
                mark_used(used, i, i + wc.len());
                filters.is_favorite = Some(true);
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + wc.len()),
                    start: i,
                    end: i + wc.len(),
                    kind: "attribute".into(),
                    rule_id: "attr_favorite".into(),
                });
                break;
            }
        }
        if filters.is_favorite.is_some() {
            break;
        }
    }

    // 2. 横向 / 竖向
    const ORIENT_WORDS: &[(&str, &str)] = &[
        ("横构图", "landscape"),
        ("横屏", "landscape"),
        ("横向", "landscape"),
        ("横图", "landscape"),
        ("竖构图", "portrait"),
        ("竖屏", "portrait"),
        ("竖向", "portrait"),
        ("竖图", "portrait"),
    ];
    for &(w, code) in ORIENT_WORDS {
        let wc: Vec<char> = w.chars().collect();
        for i in 0..n {
            if range_free(used, i, i + wc.len()) && matches_literal_at(lower_simp, i, &wc) {
                mark_used(used, i, i + wc.len());
                filters.orientation = Some(code.to_string());
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + wc.len()),
                    start: i,
                    end: i + wc.len(),
                    kind: "attribute".into(),
                    rule_id: "attr_orientation".into(),
                });
                break;
            }
        }
        if filters.orientation.is_some() {
            break;
        }
    }

    // 3. 自动/系统属性标签：截图、广角、长焦
    const AUTO_ATTR_TAGS: &[(&str, &str)] = &[
        ("截图", "截图"),
        ("截屏", "截图"),
        ("广角", "广角"),
        ("长焦", "长焦"),
    ];
    let mut seen_tag_names: HashSet<String> = HashSet::new();
    for &(kw, tag_name) in AUTO_ATTR_TAGS {
        let kc: Vec<char> = kw.chars().collect();
        for i in 0..n {
            if range_free(used, i, i + kc.len()) && matches_literal_at(lower_simp, i, &kc) {
                mark_used(used, i, i + kc.len());
                if seen_tag_names.insert(tag_name.to_string()) {
                    let tf = dict
                        .all_tags_by_name
                        .get(tag_name)
                        .cloned()
                        .unwrap_or(TagFilter {
                            tag_id: 0,
                            name: tag_name.to_string(),
                        });
                    filters.tags.push(tf);
                }
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + kc.len()),
                    start: i,
                    end: i + kc.len(),
                    kind: "tag".into(),
                    rule_id: "attr_auto_tag".into(),
                });
                break;
            }
        }
    }

    // 4. 相机：先匹配本库具体机型（如 iPhone 17 Pro Max / Canon EOS 5D Mark III），再匹配品牌别名
    for cam in &dict.cameras {
        let cc: Vec<char> = cam.to_lowercase().chars().collect();
        if cc.len() < 3 {
            continue;
        }
        for i in 0..n {
            if range_free(used, i, i + cc.len())
                && matches_literal_at(lower_simp, i, &cc)
                && is_ascii_word_boundary(lower_simp, i, i + cc.len())
            {
                mark_used(used, i, i + cc.len());
                filters.camera = Some(CameraFilter {
                    query: cam.clone(),
                    label: cam.clone(),
                });
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + cc.len()),
                    start: i,
                    end: i + cc.len(),
                    kind: "camera".into(),
                    rule_id: "camera_model_dict".into(),
                });
                break;
            }
        }
        if filters.camera.is_some() {
            break;
        }
    }

    if filters.camera.is_none() {
        for &(alias, query, label) in CAMERA_BRAND_ALIASES {
            let ac: Vec<char> = alias.chars().collect();
            for i in 0..n {
                if range_free(used, i, i + ac.len()) && matches_literal_at(lower_simp, i, &ac) {
                    if ac.iter().all(|c| c.is_ascii_alphanumeric())
                        && !is_ascii_word_boundary(lower_simp, i, i + ac.len())
                    {
                        continue;
                    }
                    mark_used(used, i, i + ac.len());
                    filters.camera = Some(CameraFilter {
                        query: query.to_string(),
                        label: label.to_string(),
                    });
                    spans.push(ParseSpan {
                        text: slice_str(chars, i, i + ac.len()),
                        start: i,
                        end: i + ac.len(),
                        kind: "camera".into(),
                        rule_id: "camera_brand".into(),
                    });
                    break;
                }
            }
            if filters.camera.is_some() {
                break;
            }
        }
    }

    // 5. 用户手打自定义标签（custom_tags，最长优先）
    for tag in &dict.custom_tags {
        let tc: Vec<char> = normalize_entity_key(&tag.name).chars().collect();
        if tc.is_empty() {
            continue;
        }
        for i in 0..n {
            if range_free(used, i, i + tc.len()) && matches_literal_at(lower_simp, i, &tc) {
                if tc.iter().all(|c| c.is_ascii_alphanumeric())
                    && !is_ascii_word_boundary(lower_simp, i, i + tc.len())
                {
                    continue;
                }
                mark_used(used, i, i + tc.len());
                if seen_tag_names.insert(tag.name.clone()) {
                    filters.tags.push(tag.clone());
                }
                spans.push(ParseSpan {
                    text: slice_str(chars, i, i + tc.len()),
                    start: i,
                    end: i + tc.len(),
                    kind: "tag".into(),
                    rule_id: "custom_tag".into(),
                });
                break;
            }
        }
    }
}

/// 第 6 步：剥离已消费 span 与常见中文停用词，产出残余词
fn extract_residual_semantic_text(chars: &[char], used: &[bool]) -> Option<String> {
    let mut raw_parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    for (idx, &ch) in chars.iter().enumerate() {
        if used[idx] {
            if !cur.trim().is_empty() {
                raw_parts.push(cur.trim().to_string());
                cur.clear();
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.trim().is_empty() {
        raw_parts.push(cur.trim().to_string());
    }

    let mut cleaned_tokens: Vec<String> = Vec::new();
    for part in raw_parts {
        for piece in part.split(|c: char| {
            c.is_whitespace() || matches!(c, ',' | '，' | '。' | '、' | ';' | '；' | '!' | '！' | '?' | '？' | '·')
        }) {
            let trimmed = strip_stopwords(piece);
            if !trimmed.is_empty() {
                cleaned_tokens.push(trimmed);
            }
        }
    }

    let joined = cleaned_tokens.join(" ").trim().to_string();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn strip_stopwords(input: &str) -> String {
    const PHRASE_STOPS: &[&str] = &[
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

    let mut s = input.trim().to_string();
    loop {
        let before = s.clone();
        for &stop in PHRASE_STOPS {
            s = s.replace(stop, " ");
        }
        s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        // 剥离边缘连接词
        let edge_trimmed = strip_edge_particles(&s);
        if edge_trimmed != s {
            s = edge_trimmed;
        }
        if s == before {
            break;
        }
    }
    s.trim().to_string()
}

fn strip_edge_particles(s: &str) -> String {
    const EDGE_CHARS: &[char] = &[
        '的', '在', '和', '与', '跟', '我', '拍', '过', '了', '吗', '呢', '啊', '吧', '里', '中',
        '有', '是', '看', '找',
    ];
    let mut chars: Vec<char> = s.chars().collect();
    while let Some(&first) = chars.first() {
        if first == ' ' || EDGE_CHARS.contains(&first) {
            chars.remove(0);
        } else {
            break;
        }
    }
    while let Some(&last) = chars.last() {
        if last == ' ' || EDGE_CHARS.contains(&last) {
            chars.pop();
        } else {
            break;
        }
    }
    chars.into_iter().collect()
}
