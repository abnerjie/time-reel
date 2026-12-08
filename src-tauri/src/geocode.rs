//! 反向地理编码（可插拔数据源 + 坐标聚类去重 + SQLite 永久缓存 + Nominatim 限速）
//!
//! 设计要点：
//! - 通过 [`ReverseGeocoder`] trait 抽象数据源，未来可平滑替换为 GeoNames 离线库或在线地理服务；
//! - 请求地址、语言、User-Agent、超时、限速间隔全部通过 [`GeocodeConfig`] 注入（优先读 `user_settings`，
//!   其次读环境变量，最后回退默认值），不在请求逻辑里硬编码 URL；
//! - 坐标按 0.01°（约 1.1km）量化分桶聚类去重，同一地点只请求一次并永久写入 SQLite `geocode_cache`；
//! - 网络失败 / 超时 / 限流 (429) 不写入失败缓存，且触发批内熔断，防止离线时阻塞整个自动分类。

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};
use tokio::sync::Mutex;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// `user_settings` 中可配置的地理编码键名
pub const SETTING_GEOCODE_PROVIDER: &str = "geocode_provider";
pub const SETTING_GEOCODE_ENDPOINT: &str = "geocode_endpoint";
pub const SETTING_GEOCODE_LANGUAGE: &str = "geocode_language";
pub const SETTING_GEOCODE_USER_AGENT: &str = "geocode_user_agent";
pub const SETTING_GEOCODE_TIMEOUT_MS: &str = "geocode_timeout_ms";
pub const SETTING_GEOCODE_MIN_INTERVAL_MS: &str = "geocode_min_interval_ms";
pub const SETTING_GEOCODE_ZOOM: &str = "geocode_zoom";

pub const DEFAULT_GEOCODE_PROVIDER: &str = "nominatim";
pub const DEFAULT_NOMINATIM_ENDPOINT: &str = "https://nominatim.openstreetmap.org/reverse";
pub const DEFAULT_GEOCODE_LANGUAGE: &str = "zh-CN";
pub const DEFAULT_GEOCODE_TIMEOUT_MS: u64 = 8_000;
/// Nominatim 使用政策要求 ≤ 1 请求/秒，默认留 100ms 安全余量
pub const DEFAULT_GEOCODE_MIN_INTERVAL_MS: u64 = 1_100;
pub const DEFAULT_GEOCODE_ZOOM: u8 = 14;
/// 连续网络错误达到该次数后在本次批处理内熔断，剩余未命中缓存坐标直接降级
pub const DEFAULT_MAX_CONSECUTIVE_FAILURES: usize = 3;

/// 地理编码配置（全部可从 `user_settings` 或环境变量覆盖）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeocodeConfig {
    pub provider: String,
    pub endpoint: String,
    pub language: String,
    pub user_agent: String,
    pub timeout_ms: u64,
    pub min_interval_ms: u64,
    pub zoom: u8,
}

impl Default for GeocodeConfig {
    fn default() -> Self {
        Self {
            provider: DEFAULT_GEOCODE_PROVIDER.to_string(),
            endpoint: DEFAULT_NOMINATIM_ENDPOINT.to_string(),
            language: DEFAULT_GEOCODE_LANGUAGE.to_string(),
            user_agent: format!(
                "TimeReel/{} (local photo manager; reverse-geocoding cache)",
                env!("CARGO_PKG_VERSION")
            ),
            timeout_ms: DEFAULT_GEOCODE_TIMEOUT_MS,
            min_interval_ms: DEFAULT_GEOCODE_MIN_INTERVAL_MS,
            zoom: DEFAULT_GEOCODE_ZOOM,
        }
    }
}

/// 地理编码错误类型（用于区分可重试网络错误与限流）
#[derive(Debug, thiserror::Error)]
pub enum GeocodeError {
    #[error("请求超时或网络失败: {0}")]
    Network(String),
    #[error("地理编码服务限流 (HTTP 429)")]
    RateLimited,
    #[error("地理编码服务返回异常状态码 {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("地理编码响应解析失败: {0}")]
    Parse(String),
    #[error("地理编码配置无效: {0}")]
    Config(String),
}

impl GeocodeError {
    pub fn is_rate_limited(&self) -> bool {
        matches!(self, Self::RateLimited)
    }
}

/// 数据源无关的结构化地点信息
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeocodedPlace {
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub state: Option<String>,
    pub city: Option<String>,
    pub district: Option<String>,
    pub display_name: Option<String>,
    pub raw_json: Option<String>,
}

/// 可插拔反向地理编码数据源抽象
pub trait ReverseGeocoder: Send + Sync {
    /// 数据源标识（写入缓存表 `provider` 列）
    fn provider_id(&self) -> &str;

    /// 将经纬度解析为结构化地点：
    /// - `Ok(Some(place))`：成功解析
    /// - `Ok(None)`：服务端确认该坐标无可用地名（例如海面）
    /// - `Err(err)`：网络失败 / 超时 / 限流 / 协议错误（不写入缓存，应降级）
    fn reverse(
        &self,
        lat: f64,
        lon: f64,
    ) -> BoxFuture<'_, Result<Option<GeocodedPlace>, GeocodeError>>;
}

/// 聚类后的坐标桶（0.01° 网格，约 1.1km）
#[derive(Debug, Clone, PartialEq)]
pub struct CoordBucket {
    pub key: String,
    pub bucket_lat: f64,
    pub bucket_lon: f64,
    pub sample_lat: f64,
    pub sample_lon: f64,
}

/// 批量解析统计信息（便于日志与单测断言）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolveStats {
    pub unique_buckets: usize,
    pub cache_hits: usize,
    pub remote_requests: usize,
    pub remote_resolved: usize,
    pub remote_empty: usize,
    pub remote_failed: usize,
    pub circuit_broken: bool,
}

/// 校验经纬度是否合法（有限值且在地理范围内）
pub fn is_valid_gps(lat: f64, lon: f64) -> bool {
    lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
}

fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// 将经纬度量化到 0.01° 网格桶键（如 `"22.54,114.06"`），并处理 `-0.0` 归一化
pub fn quantize_coord(lat: f64, lon: f64) -> Option<(String, f64, f64)> {
    if !is_valid_gps(lat, lon) {
        return None;
    }
    let q_lat = normalize_zero((lat * 100.0).round() / 100.0);
    let q_lon = normalize_zero((lon * 100.0).round() / 100.0);
    let key = format!("{q_lat:.2},{q_lon:.2}");
    Some((key, q_lat, q_lon))
}

/// 对一批照片坐标进行聚类去重，同一 0.01° 桶仅保留一个代表坐标
pub fn cluster_coordinates<I>(coords: I) -> Vec<CoordBucket>
where
    I: IntoIterator<Item = (f64, f64)>,
{
    let mut buckets: BTreeMap<String, CoordBucket> = BTreeMap::new();
    for (lat, lon) in coords {
        let Some((key, bucket_lat, bucket_lon)) = quantize_coord(lat, lon) else {
            continue;
        };
        buckets.entry(key.clone()).or_insert(CoordBucket {
            key,
            bucket_lat,
            bucket_lon,
            sample_lat: lat,
            sample_lon: lon,
        });
    }
    buckets.into_values().collect()
}

/// 从 `user_settings` 表与环境变量加载地理编码配置
///
/// 优先级：`user_settings`（非空） > 环境变量 `TIME_REEL_GEOCODE_*`（非空） > 默认值
pub async fn load_config_from_db(pool: &SqlitePool) -> anyhow::Result<GeocodeConfig> {
    let mut cfg = GeocodeConfig::default();

    let rows = sqlx::query("SELECT key, value FROM user_settings WHERE key LIKE 'geocode_%'")
        .fetch_all(pool)
        .await?;
    let mut db_settings: HashMap<String, String> = HashMap::with_capacity(rows.len());
    for row in rows {
        let k: String = row.get("key");
        let v: String = row.get("value");
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            db_settings.insert(k, trimmed.to_string());
        }
    }

    let pick_str = |setting_key: &str, env_key: &str| -> Option<String> {
        if let Some(v) = db_settings.get(setting_key) {
            return Some(v.clone());
        }
        std::env::var(env_key)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    if let Some(v) = pick_str(SETTING_GEOCODE_PROVIDER, "TIME_REEL_GEOCODE_PROVIDER") {
        cfg.provider = v.to_ascii_lowercase();
    }
    if let Some(v) = pick_str(SETTING_GEOCODE_ENDPOINT, "TIME_REEL_GEOCODE_ENDPOINT") {
        cfg.endpoint = v;
    }
    if let Some(v) = pick_str(SETTING_GEOCODE_LANGUAGE, "TIME_REEL_GEOCODE_LANGUAGE") {
        cfg.language = v;
    }
    if let Some(v) = pick_str(SETTING_GEOCODE_USER_AGENT, "TIME_REEL_GEOCODE_USER_AGENT") {
        cfg.user_agent = v;
    }
    if let Some(v) = pick_str(SETTING_GEOCODE_TIMEOUT_MS, "TIME_REEL_GEOCODE_TIMEOUT_MS") {
        if let Ok(parsed) = v.parse::<u64>() {
            if parsed > 0 {
                cfg.timeout_ms = parsed;
            }
        }
    }
    if let Some(v) = pick_str(
        SETTING_GEOCODE_MIN_INTERVAL_MS,
        "TIME_REEL_GEOCODE_MIN_INTERVAL_MS",
    ) {
        if let Ok(parsed) = v.parse::<u64>() {
            cfg.min_interval_ms = parsed;
        }
    }
    if let Some(v) = pick_str(SETTING_GEOCODE_ZOOM, "TIME_REEL_GEOCODE_ZOOM") {
        if let Ok(parsed) = v.parse::<u8>() {
            if (3..=18).contains(&parsed) {
                cfg.zoom = parsed;
            }
        }
    }

    Ok(cfg)
}

/// 根据配置构造可插拔地理编码器；若配置禁用或初始化失败返回 `None`（由调用方降级为本地标签）
pub fn build_geocoder(config: &GeocodeConfig) -> Option<Arc<dyn ReverseGeocoder>> {
    match config.provider.as_str() {
        "nominatim" => match NominatimGeocoder::new(config.clone()) {
            Ok(g) => Some(Arc::new(g)),
            Err(e) => {
                tracing::warn!("初始化 Nominatim 地理编码器失败，将降级为本地坐标标签: {e}");
                None
            }
        },
        "disabled" | "none" | "off" => {
            tracing::info!("地理编码已通过配置禁用 (provider={})", config.provider);
            None
        }
        other => {
            tracing::warn!("未知的地理编码数据源 provider={other}，将降级为本地坐标标签");
            None
        }
    }
}

/// Nominatim 反向地理编码实现（遵守 1 req/s 限速与自定义 User-Agent 政策）
pub struct NominatimGeocoder {
    endpoint: String,
    language: String,
    zoom: u8,
    min_interval: Duration,
    client: reqwest::Client,
    last_request: Mutex<Option<Instant>>,
}

impl NominatimGeocoder {
    pub fn new(config: GeocodeConfig) -> Result<Self, GeocodeError> {
        let endpoint = config.endpoint.trim().to_string();
        let parsed_url = reqwest::Url::parse(&endpoint)
            .map_err(|e| GeocodeError::Config(format!("无效的 endpoint `{endpoint}`: {e}")))?;

        let user_agent = config.user_agent.trim();
        if user_agent.is_empty() {
            return Err(GeocodeError::Config(
                "Nominatim 要求必须配置非空 User-Agent".into(),
            ));
        }

        let mut builder = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(Duration::from_millis(config.timeout_ms.max(500)));
        if matches!(
            parsed_url.host_str(),
            Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
        ) {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|e| GeocodeError::Config(format!("创建 HTTP 客户端失败: {e}")))?;

        Ok(Self {
            endpoint,
            language: config.language,
            zoom: config.zoom,
            min_interval: Duration::from_millis(config.min_interval_ms),
            client,
            last_request: Mutex::new(None),
        })
    }

    /// 按配置构造完整的反向地理编码请求 URL（无硬编码域名）
    pub fn build_request_url(&self, lat: f64, lon: f64) -> Result<reqwest::Url, GeocodeError> {
        let mut url = reqwest::Url::parse(&self.endpoint)
            .map_err(|e| GeocodeError::Config(format!("无效的 endpoint: {e}")))?;
        url.query_pairs_mut()
            .append_pair("format", "jsonv2")
            .append_pair("lat", &format!("{lat:.6}"))
            .append_pair("lon", &format!("{lon:.6}"))
            .append_pair("accept-language", &self.language)
            .append_pair("zoom", &self.zoom.to_string())
            .append_pair("addressdetails", "1");
        Ok(url)
    }

    async fn wait_rate_limit(&self) {
        if self.min_interval.is_zero() {
            return;
        }
        let mut guard = self.last_request.lock().await;
        if let Some(prev) = *guard {
            let elapsed = prev.elapsed();
            if elapsed < self.min_interval {
                tokio::time::sleep(self.min_interval - elapsed).await;
            }
        }
        *guard = Some(Instant::now());
    }
}

impl ReverseGeocoder for NominatimGeocoder {
    fn provider_id(&self) -> &str {
        "nominatim"
    }

    fn reverse(
        &self,
        lat: f64,
        lon: f64,
    ) -> BoxFuture<'_, Result<Option<GeocodedPlace>, GeocodeError>> {
        Box::pin(async move {
            let url = self.build_request_url(lat, lon)?;
            self.wait_rate_limit().await;

            tracing::debug!("nominatim reverse request: {}", url);
            let resp = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|e| GeocodeError::Network(e.to_string()))?;

            let status = resp.status();
            let body = resp
                .text()
                .await
                .map_err(|e| GeocodeError::Network(format!("读取响应体失败: {e}")))?;

            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Err(GeocodeError::RateLimited);
            }
            if !status.is_success() {
                let snippet: String = body.chars().take(200).collect();
                return Err(GeocodeError::HttpStatus {
                    status: status.as_u16(),
                    body: snippet,
                });
            }

            let parsed: NominatimResponse = serde_json::from_str(&body)
                .map_err(|e| GeocodeError::Parse(format!("{e}: {}", &body.chars().take(160).collect::<String>())))?;

            if parsed.error.is_some() {
                return Ok(None);
            }

            Ok(parse_nominatim_response(&parsed, Some(body)))
        })
    }
}

/// Nominatim `jsonv2` 响应体结构
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NominatimResponse {
    pub error: Option<String>,
    pub display_name: Option<String>,
    pub address: Option<NominatimAddress>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NominatimAddress {
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub state: Option<String>,
    pub province: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub town: Option<String>,
    pub municipality: Option<String>,
    pub village: Option<String>,
    pub city_district: Option<String>,
    pub district: Option<String>,
    pub county: Option<String>,
    pub borough: Option<String>,
    pub suburb: Option<String>,
    pub quarter: Option<String>,
    pub neighbourhood: Option<String>,
    #[serde(rename = "ISO3166-2-lvl4")]
    pub iso3166_2_lvl4: Option<String>,
}

fn clean_part(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 处理双语斜杠，如 "东京都/東京都" → 取前者
    let primary = trimmed
        .split('/')
        .map(str::trim)
        .find(|part| !part.is_empty())
        .unwrap_or(trimmed);
    if primary.is_empty() {
        None
    } else {
        Some(primary.to_string())
    }
}

fn clean_opt(opt: Option<&str>) -> Option<String> {
    opt.and_then(clean_part)
}

fn is_postcode_like(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b' ')
}

fn is_china(country_code: Option<&str>, country: Option<&str>) -> bool {
    if let Some(cc) = country_code {
        if cc.eq_ignore_ascii_case("cn") {
            return true;
        }
    }
    if let Some(c) = country {
        let c = c.trim();
        if c == "中国" || c == "中國" || c.eq_ignore_ascii_case("china") {
            return true;
        }
    }
    false
}

fn cn_municipality_from_iso(iso: Option<&str>) -> Option<&'static str> {
    match iso.map(str::trim) {
        Some("CN-BJ") => Some("北京市"),
        Some("CN-SH") => Some("上海市"),
        Some("CN-TJ") => Some("天津市"),
        Some("CN-CQ") => Some("重庆市"),
        Some("CN-HK") => Some("香港"),
        Some("CN-MO") => Some("澳门"),
        _ => None,
    }
}

fn is_cn_non_admin_zone(s: &str) -> bool {
    matches!(s, "首都功能核心区" | "功能核心区" | "核心区")
        || s.ends_with("功能区")
        || s.ends_with("示范区")
}

fn is_cn_district_name(s: &str) -> bool {
    !is_cn_non_admin_zone(s)
        && (s.ends_with('区') || s.ends_with('县') || s.ends_with('旗'))
        && !s.ends_with("自治区")
        && !s.ends_with("特别行政区")
        && !s.ends_with("地区")
}

fn is_cn_city_name(s: &str) -> bool {
    s.ends_with('市') || s.ends_with("自治州") || s.ends_with("地区") || s.ends_with('盟')
}

fn is_cn_province_name(s: &str) -> bool {
    s.ends_with('省') || s.ends_with("自治区") || s.ends_with("特别行政区")
}

fn is_hk_mo_city(s: &str) -> bool {
    matches!(
        s,
        "香港"
            | "香港特别行政区"
            | "香港特別行政區"
            | "澳门"
            | "澳門"
            | "澳门特别行政区"
            | "澳門特別行政區"
    ) || s.eq_ignore_ascii_case("hong kong")
        || s.eq_ignore_ascii_case("hong kong sar")
        || s.eq_ignore_ascii_case("macau")
        || s.eq_ignore_ascii_case("macao")
        || s.eq_ignore_ascii_case("macau sar")
        || s.eq_ignore_ascii_case("macao sar")
}

/// 将 Nominatim 原始响应归一化为 [`GeocodedPlace`]
///
/// 针对中国大陆地址常见不规整情形做专门兜底：
/// - 深圳样本：`address.city = "南山区"/"福田区"`，真正地级市 `"深圳市"` 仅出现在 `display_name`；
/// - 上海样本：`address.state == address.city == "上海市"`，区名 `"黄浦区"` 在 `display_name`；
/// - 北京样本：`address.state` 缺失且 `address.city = "东城区"`，`"北京市"` 在 `display_name` 或 `ISO3166-2-lvl4`。
pub fn parse_nominatim_response(
    resp: &NominatimResponse,
    raw_json: Option<String>,
) -> Option<GeocodedPlace> {
    let addr = resp.address.as_ref();
    let display_name = clean_opt(resp.display_name.as_deref());

    let country = addr.and_then(|a| clean_opt(a.country.as_deref()));
    let country_code = addr
        .and_then(|a| a.country_code.as_deref())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let iso_lvl4 = addr.and_then(|a| a.iso3166_2_lvl4.as_deref());

    let raw_state = addr.and_then(|a| {
        clean_opt(a.state.as_deref())
            .or_else(|| clean_opt(a.province.as_deref()))
            .or_else(|| clean_opt(a.region.as_deref()))
    });
    let raw_city = addr.and_then(|a| {
        clean_opt(a.city.as_deref())
            .or_else(|| clean_opt(a.town.as_deref()))
            .or_else(|| clean_opt(a.municipality.as_deref()))
            .or_else(|| clean_opt(a.village.as_deref()))
    });
    let raw_district = addr.and_then(|a| {
        clean_opt(a.city_district.as_deref())
            .or_else(|| clean_opt(a.district.as_deref()))
            .or_else(|| clean_opt(a.county.as_deref()))
            .or_else(|| clean_opt(a.borough.as_deref()))
    });
    let raw_suburb = addr.and_then(|a| {
        clean_opt(a.suburb.as_deref())
            .or_else(|| clean_opt(a.quarter.as_deref()))
            .or_else(|| clean_opt(a.neighbourhood.as_deref()))
    });

    // 拆解 display_name（过滤邮编和国家名）
    let display_tokens: Vec<String> = resp
        .display_name
        .as_deref()
        .map(|dn| {
            dn.split([',', '，'])
                .filter_map(clean_part)
                .filter(|t| !is_postcode_like(t))
                .filter(|t| country.as_deref() != Some(t.as_str()))
                .filter(|t| t != "中国" && t != "中國")
                .collect()
        })
        .unwrap_or_default();

    let (state, city, district) = if is_china(country_code.as_deref(), country.as_deref()) {
        let mut state = raw_state;
        let mut city: Option<String> = None;
        let mut district = raw_district;

        // Nominatim 常把中国“区/县”塞进 address.city（例如 深圳福田区/南山区、北京东城区）
        if let Some(rc) = raw_city {
            if is_cn_district_name(&rc) {
                if district.is_none() {
                    district = Some(rc);
                }
            } else {
                city = Some(rc);
            }
        }

        // 从粗到细扫描 display_name 补全缺失的省 / 市 / 区
        for tok in display_tokens.iter().rev() {
            if state.is_none() && is_cn_province_name(tok) {
                state = Some(tok.clone());
                continue;
            }
            if is_cn_city_name(tok) {
                if city.is_none() {
                    city = Some(tok.clone());
                } else if city.as_deref() != Some(tok.as_str())
                    && state.as_deref() != Some(tok.as_str())
                    && district.is_none()
                {
                    // 例如 display_name 同时出现 地级市(苏州市) 与 县级市(昆山市)
                    district = Some(tok.clone());
                }
                continue;
            }
            if district.is_none()
                && is_cn_district_name(tok)
                && city.as_deref() != Some(tok.as_str())
                && state.as_deref() != Some(tok.as_str())
            {
                district = Some(tok.clone());
            }
        }

        // 若 display_name 中也未找到直辖市名（如仅提供 address），用 ISO3166-2-lvl4 补全
        if city.is_none() {
            if let Some(muni) = cn_municipality_from_iso(iso_lvl4) {
                city = Some(muni.to_string());
                if state.is_none() {
                    state = Some(muni.to_string());
                }
            }
        }

        if city.is_none() && district.is_none() {
            district = raw_suburb;
        }

        (state, city, district)
    } else {
        let mut state = raw_state;
        let city = raw_city;
        let district = raw_district.or(raw_suburb);
        if city.is_none() && state.is_none() {
            state = display_tokens.last().cloned();
        }
        (state, city, district)
    };

    let place = GeocodedPlace {
        country,
        country_code,
        state,
        city,
        district,
        display_name,
        raw_json,
    };

    if format_place_label(&place).is_none() {
        None
    } else {
        Some(place)
    }
}

/// 将结构化 [`GeocodedPlace`] 拼接为简洁无重复的地名（不含 `"地点:"` 前缀）
///
/// - 中国大陆与港澳：优先「市·区」（如 `深圳市·南山区`、`上海市·黄浦区`、`北京市·东城区`、`香港·香港島`）；
///   无区时，港澳地区若 `city` 为香港/澳门且 `state` 为下属区域（如 `state=九龍, city=香港`），
///   输出「city·state」（如 `香港·九龍`、`香港·新界`），其余地区回退「省·市」（自动去重）；
///   无市时回退「省·区」或单一有效层级。
/// - 海外地区：优先「国家·城市」（无城市则「国家·州/省」），自动去重。
pub fn format_place_label(place: &GeocodedPlace) -> Option<String> {
    let country = clean_opt(place.country.as_deref());
    let state = clean_opt(place.state.as_deref());
    let city = clean_opt(place.city.as_deref());
    let district = clean_opt(place.district.as_deref());

    let mut parts: Vec<String> = Vec::with_capacity(2);
    fn push_unique(parts: &mut Vec<String>, cand: Option<String>) {
        if let Some(val) = cand {
            if !parts.iter().any(|existing| existing == &val) {
                parts.push(val);
            }
        }
    }

    if is_china(place.country_code.as_deref(), country.as_deref()) {
        match (state, city, district) {
            (_, Some(c), Some(d)) if c != d => {
                push_unique(&mut parts, Some(c));
                push_unique(&mut parts, Some(d));
            }
            (Some(s), Some(c), _) => {
                if is_hk_mo_city(&c) {
                    // OSM 对港澳常把城市名放 city、下属区域名放 state（如 city="香港", state="九龍"/"新界"）
                    push_unique(&mut parts, Some(c));
                    if !is_hk_mo_city(&s) && !is_cn_province_name(&s) {
                        push_unique(&mut parts, Some(s));
                    }
                } else {
                    push_unique(&mut parts, Some(s));
                    push_unique(&mut parts, Some(c));
                }
            }
            (Some(s), None, Some(d)) => {
                push_unique(&mut parts, Some(s));
                push_unique(&mut parts, Some(d));
            }
            (s, c, d) => {
                push_unique(&mut parts, c);
                push_unique(&mut parts, s);
                push_unique(&mut parts, d);
                if parts.is_empty() {
                    push_unique(&mut parts, country);
                }
            }
        }
    } else {
        push_unique(&mut parts, country);
        push_unique(&mut parts, city.or(state).or(district));
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("·"))
    }
}

/// 基于 `geocode_cache` 的结构化列按最新格式化规则重算地名；
/// 若缓存行不含任何结构化地点列（例如确认无地名的空缓存），则保持原 `stored_label`。
pub fn format_cached_row_label(
    country: Option<&str>,
    country_code: Option<&str>,
    state: Option<&str>,
    city: Option<&str>,
    district: Option<&str>,
    display_name: Option<&str>,
    stored_label: Option<&str>,
) -> Option<String> {
    let has_structured = country.and_then(clean_part).is_some()
        || state.and_then(clean_part).is_some()
        || city.and_then(clean_part).is_some()
        || district.and_then(clean_part).is_some();
    if !has_structured {
        return stored_label.map(str::to_string);
    }
    let place = GeocodedPlace {
        country: country.map(str::to_string),
        country_code: country_code.map(str::to_string),
        state: state.map(str::to_string),
        city: city.map(str::to_string),
        district: district.map(str::to_string),
        display_name: display_name.map(str::to_string),
        raw_json: None,
    };
    format_place_label(&place)
}

/// 查询 SQLite `geocode_cache` 中指定 `coord_key` 的缓存项
///
/// 读取时优先使用缓存行中的结构化地点字段按当前 [`format_place_label`] 规则重新格式化，
/// 若与库内旧 `label` 不一致则自动回写更新，确保格式化规则升级后不清库、不重发网络请求也能得到正确地名。
///
/// - `Ok(None)`：缓存未命中
/// - `Ok(Some(None))`：缓存命中，但该坐标已确认无地名（应降级且不重复请求）
/// - `Ok(Some(Some(label)))`：缓存命中，返回按最新规则格式化后的地名
pub async fn get_cached_label(
    pool: &SqlitePool,
    coord_key: &str,
) -> anyhow::Result<Option<Option<String>>> {
    let row = sqlx::query(
        r#"SELECT country, country_code, state, city, district, display_name, label
           FROM geocode_cache
           WHERE coord_key = ?"#,
    )
    .bind(coord_key)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };

    let country: Option<String> = r.get("country");
    let country_code: Option<String> = r.get("country_code");
    let state: Option<String> = r.get("state");
    let city: Option<String> = r.get("city");
    let district: Option<String> = r.get("district");
    let display_name: Option<String> = r.get("display_name");
    let stored_label: Option<String> = r.get("label");

    let current_label = format_cached_row_label(
        country.as_deref(),
        country_code.as_deref(),
        state.as_deref(),
        city.as_deref(),
        district.as_deref(),
        display_name.as_deref(),
        stored_label.as_deref(),
    );

    if current_label != stored_label {
        if let Err(e) = sqlx::query("UPDATE geocode_cache SET label = ? WHERE coord_key = ?")
            .bind(current_label.as_deref())
            .bind(coord_key)
            .execute(pool)
            .await
        {
            tracing::warn!("刷新 geocode_cache.label 失败 ({coord_key}): {e:#}");
        }
    }

    Ok(Some(current_label))
}

/// 将单条解析结果永久写入 SQLite `geocode_cache`
pub async fn save_cache_entry(
    pool: &SqlitePool,
    bucket: &CoordBucket,
    provider: &str,
    place: Option<&GeocodedPlace>,
    label: Option<&str>,
) -> anyhow::Result<()> {
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        r#"INSERT OR REPLACE INTO geocode_cache
             (coord_key, lat, lon, provider, country, country_code, state, city, district,
              display_name, label, raw_json, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(&bucket.key)
    .bind(bucket.bucket_lat)
    .bind(bucket.bucket_lon)
    .bind(provider)
    .bind(place.and_then(|p| p.country.as_deref()))
    .bind(place.and_then(|p| p.country_code.as_deref()))
    .bind(place.and_then(|p| p.state.as_deref()))
    .bind(place.and_then(|p| p.city.as_deref()))
    .bind(place.and_then(|p| p.district.as_deref()))
    .bind(place.and_then(|p| p.display_name.as_deref()))
    .bind(label)
    .bind(place.and_then(|p| p.raw_json.as_deref()))
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// 批量解析聚类后的坐标桶：优先读 SQLite 永久缓存，仅对未命中项调用 `geocoder`
///
/// 返回 `(coord_key -> Option<label>, ResolveStats)`。
/// 任何网络错误 / 超时 / 限流都不会向上抛出，而是记录日志并降级（`None`），确保分类流程永不失败。
pub async fn resolve_buckets(
    pool: &SqlitePool,
    buckets: &[CoordBucket],
    geocoder: Option<&dyn ReverseGeocoder>,
    max_consecutive_failures: usize,
) -> anyhow::Result<(HashMap<String, Option<String>>, ResolveStats)> {
    let mut stats = ResolveStats {
        unique_buckets: buckets.len(),
        ..Default::default()
    };
    let mut resolved: HashMap<String, Option<String>> = HashMap::with_capacity(buckets.len());

    if buckets.is_empty() {
        return Ok((resolved, stats));
    }

    // 1. 先查本地 SQLite 缓存
    let mut misses: Vec<&CoordBucket> = Vec::new();
    for bucket in buckets {
        match get_cached_label(pool, &bucket.key).await? {
            Some(cached_label) => {
                stats.cache_hits += 1;
                resolved.insert(bucket.key.clone(), cached_label);
            }
            None => {
                misses.push(bucket);
            }
        }
    }

    // 2. 仅对未命中缓存的唯一坐标桶调用可插拔数据源
    let Some(provider) = geocoder else {
        for bucket in misses {
            resolved.insert(bucket.key.clone(), None);
        }
        return Ok((resolved, stats));
    };

    let failure_limit = max_consecutive_failures.max(1);
    let mut consecutive_failures = 0usize;

    for bucket in misses {
        if stats.circuit_broken {
            resolved.insert(bucket.key.clone(), None);
            continue;
        }

        stats.remote_requests += 1;
        match provider.reverse(bucket.sample_lat, bucket.sample_lon).await {
            Ok(Some(place)) => {
                consecutive_failures = 0;
                let label = format_place_label(&place);
                if label.is_some() {
                    stats.remote_resolved += 1;
                } else {
                    stats.remote_empty += 1;
                }
                if let Err(e) = save_cache_entry(
                    pool,
                    bucket,
                    provider.provider_id(),
                    Some(&place),
                    label.as_deref(),
                )
                .await
                {
                    tracing::warn!("写入 geocode_cache 失败 ({}): {e:#}", bucket.key);
                }
                resolved.insert(bucket.key.clone(), label);
            }
            Ok(None) => {
                consecutive_failures = 0;
                stats.remote_empty += 1;
                // 服务端明确返回查无结果，写入 label=NULL 缓存避免重复请求
                if let Err(e) =
                    save_cache_entry(pool, bucket, provider.provider_id(), None, None).await
                {
                    tracing::warn!("写入 geocode_cache 空结果失败 ({}): {e:#}", bucket.key);
                }
                resolved.insert(bucket.key.clone(), None);
            }
            Err(err) => {
                stats.remote_failed += 1;
                consecutive_failures += 1;
                tracing::warn!(
                    "反向地理编码失败，将降级为「地点:有坐标」 (bucket={}, provider={}): {}",
                    bucket.key,
                    provider.provider_id(),
                    err
                );
                if err.is_rate_limited() || consecutive_failures >= failure_limit {
                    stats.circuit_broken = true;
                    tracing::warn!(
                        "地理编码连续失败 {} 次或触发限流，本轮剩余未缓存坐标直接降级为「地点:有坐标」",
                        consecutive_failures
                    );
                }
                // 网络/限流失败绝不写缓存，方便下次联网时自动补全
                resolved.insert(bucket.key.clone(), None);
            }
        }
    }

    tracing::info!(
        "geocode resolve completed: buckets={}, cache_hits={}, remote_req={}, resolved={}, empty={}, failed={}, circuit_broken={}",
        stats.unique_buckets,
        stats.cache_hits,
        stats.remote_requests,
        stats.remote_resolved,
        stats.remote_empty,
        stats.remote_failed,
        stats.circuit_broken
    );

    Ok((resolved, stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn coord_clustering_deduplicates_nearby_points_and_normalizes_zero() {
        let coords = vec![
            (22.5431, 114.0579),  // 桶 22.54,114.06
            (22.5449, 114.0551),  // 同桶 22.54,114.06
            (22.5333, 113.9304),  // 桶 22.53,113.93
            (-0.001, -0.002),     // 归一化为 0.00,0.00（避免 -0.00）
            (f64::NAN, 114.0),    // 非法，忽略
            (95.0, 114.0),        // 越界，忽略
        ];
        let buckets = cluster_coordinates(coords);
        assert_eq!(buckets.len(), 3);
        assert!(buckets.iter().any(|b| b.key == "0.00,0.00"));
        assert!(buckets.iter().any(|b| b.key == "22.53,113.93"));
        let futian = buckets.iter().find(|b| b.key == "22.54,114.06").unwrap();
        // 保留首个样本的精确坐标用于查询
        assert!((futian.sample_lat - 22.5431).abs() < 1e-6);
        assert!((futian.sample_lon - 114.0579).abs() < 1e-6);
    }

    #[test]
    fn format_irregular_chinese_nominatim_samples() {
        // 样本 1a：深圳福田（address.city = "福田区"，深圳市在 display_name）
        let sz_futian: NominatimResponse = serde_json::from_str(
            r#"{
                "address": {
                    "suburb": "莲花街道",
                    "city": "福田区",
                    "state": "广东省",
                    "ISO3166-2-lvl4": "CN-GD",
                    "country": "中国",
                    "country_code": "cn"
                },
                "display_name": "福中社区, 莲花街道, 福田区, 深圳市, 广东省, 518000, 中国"
            }"#,
        )
        .unwrap();
        let p = parse_nominatim_response(&sz_futian, None).unwrap();
        assert_eq!(format_place_label(&p).as_deref(), Some("深圳市·福田区"));

        // 样本 1b：深圳南山（address.city = "南山区"，深圳市在 display_name）
        let sz_nanshan: NominatimResponse = serde_json::from_str(
            r#"{
                "address": {
                    "neighbourhood": "深大社区",
                    "suburb": "粤海街道",
                    "city": "南山区",
                    "state": "广东省",
                    "ISO3166-2-lvl4": "CN-GD",
                    "country": "中国",
                    "country_code": "cn"
                },
                "display_name": "深大社区, 粤海街道, 南山区, 深圳市, 广东省, 518000, 中国"
            }"#,
        )
        .unwrap();
        let p = parse_nominatim_response(&sz_nanshan, None).unwrap();
        assert_eq!(format_place_label(&p).as_deref(), Some("深圳市·南山区"));

        // 样本 1c：深圳南山缺失 display_name 时仍不崩溃且无重复
        let sz_no_dn = NominatimResponse {
            display_name: None,
            ..sz_nanshan
        };
        let p = parse_nominatim_response(&sz_no_dn, None).unwrap();
        assert_eq!(format_place_label(&p).as_deref(), Some("广东省·南山区"));

        // 样本 2a：上海（state 和 city 都是「上海市」，区名在 display_name）
        let shanghai: NominatimResponse = serde_json::from_str(
            r#"{
                "address": {
                    "quarter": "均乐社区",
                    "suburb": "南京东路街道",
                    "city": "上海市",
                    "state": "上海市",
                    "ISO3166-2-lvl4": "CN-SH",
                    "country": "中国",
                    "country_code": "cn"
                },
                "display_name": "均乐社区, 南京东路街道, 上海市, 黄浦区, 上海市, 中国"
            }"#,
        )
        .unwrap();
        let p = parse_nominatim_response(&shanghai, None).unwrap();
        assert_eq!(format_place_label(&p).as_deref(), Some("上海市·黄浦区"));

        // 样本 2b：上海缺失 display_name 时必须去重，绝不出现「上海市·上海市」
        let shanghai_no_dn = NominatimResponse {
            display_name: None,
            ..shanghai
        };
        let p = parse_nominatim_response(&shanghai_no_dn, None).unwrap();
        assert_eq!(format_place_label(&p).as_deref(), Some("上海市"));

        // 样本 3a：北京（state 缺失，city 是「东城区」，北京市在 display_name）
        let beijing: NominatimResponse = serde_json::from_str(
            r#"{
                "address": {
                    "quarter": "台基厂社区",
                    "suburb": "东华门街道",
                    "city": "东城区",
                    "ISO3166-2-lvl4": "CN-BJ",
                    "country": "中国",
                    "country_code": "cn"
                },
                "display_name": "台基厂社区, 东华门街道, 首都功能核心区, 东城区, 北京市, 100010, 中国"
            }"#,
        )
        .unwrap();
        let p = parse_nominatim_response(&beijing, None).unwrap();
        assert_eq!(format_place_label(&p).as_deref(), Some("北京市·东城区"));

        // 样本 3b：北京缺失 display_name 但有 ISO3166-2-lvl4="CN-BJ"
        let beijing_iso_only = NominatimResponse {
            display_name: None,
            ..beijing.clone()
        };
        let p = parse_nominatim_response(&beijing_iso_only, None).unwrap();
        assert_eq!(format_place_label(&p).as_deref(), Some("北京市·东城区"));

        // 样本 4：海外样本（日本东京，双语斜杠与国家·城市）
        let tokyo: NominatimResponse = serde_json::from_str(
            r#"{
                "address": {
                    "neighbourhood": "和泉二丁目",
                    "city": "杉並區",
                    "country": "日本",
                    "country_code": "jp"
                },
                "display_name": "和泉二丁目, 和泉, 杉並區, 东京都/東京都, 168-0063, 日本"
            }"#,
        )
        .unwrap();
        let p = parse_nominatim_response(&tokyo, None).unwrap();
        assert_eq!(format_place_label(&p).as_deref(), Some("日本·杉並區"));

        // 样本 5：完全空地址 → 返回 None（触发降级）
        let empty = NominatimResponse::default();
        assert!(parse_nominatim_response(&empty, None).is_none());
    }

    #[test]
    fn format_hk_macau_inverted_hierarchy_and_regression_baselines() {
        let make_cn = |state: Option<&str>, city: Option<&str>, district: Option<&str>| {
            GeocodedPlace {
                country: Some("中国".into()),
                country_code: Some("cn".into()),
                state: state.map(str::to_string),
                city: city.map(str::to_string),
                district: district.map(str::to_string),
                display_name: None,
                raw_json: None,
            }
        };

        // 真实缓存字段值：港澳反转（city=香港, state=九龍/新界, district=NULL）
        assert_eq!(
            format_place_label(&make_cn(Some("九龍"), Some("香港"), None)).as_deref(),
            Some("香港·九龍")
        );
        assert_eq!(
            format_place_label(&make_cn(Some("新界"), Some("香港"), None)).as_deref(),
            Some("香港·新界")
        );
        // 简体与澳门同类反转、以及特别行政区重复去重
        assert_eq!(
            format_place_label(&make_cn(Some("九龙"), Some("香港"), None)).as_deref(),
            Some("香港·九龙")
        );
        assert_eq!(
            format_place_label(&make_cn(Some("氹仔"), Some("澳門"), None)).as_deref(),
            Some("澳門·氹仔")
        );
        assert_eq!(
            format_place_label(&make_cn(Some("香港特別行政區"), Some("香港"), None)).as_deref(),
            Some("香港")
        );

        // 5 个必须保持不变的对照样本
        assert_eq!(
            format_place_label(&make_cn(Some("香港"), Some("香港"), Some("香港島"))).as_deref(),
            Some("香港·香港島")
        );
        assert_eq!(
            format_place_label(&make_cn(Some("澳門"), Some("澳門"), None)).as_deref(),
            Some("澳門")
        );
        assert_eq!(
            format_place_label(&make_cn(Some("澳門"), None, Some("路氹填海區"))).as_deref(),
            Some("澳門·路氹填海區")
        );
        assert_eq!(
            format_place_label(&make_cn(Some("广东省"), Some("深圳市"), Some("南山区"))).as_deref(),
            Some("深圳市·南山区")
        );
        assert_eq!(
            format_place_label(&make_cn(Some("河北省"), Some("廊坊市"), None)).as_deref(),
            Some("河北省·廊坊市")
        );
    }

    #[test]
    fn nominatim_client_uses_configurable_endpoint_user_agent_and_rate_limit() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let req_count = Arc::new(AtomicUsize::new(0));
            let seen_ua = Arc::new(Mutex::new(String::new()));
            let seen_path = Arc::new(Mutex::new(String::new()));

            let req_count_srv = req_count.clone();
            let seen_ua_srv = seen_ua.clone();
            let seen_path_srv = seen_path.clone();

            let server = tokio::spawn(async move {
                for _ in 0..2 {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut buf = [0u8; 2048];
                    let n = socket.read(&mut buf).await.unwrap();
                    let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first_line = req_text.lines().next().unwrap_or("").to_string();
                    *seen_path_srv.lock().await = first_line;
                    for line in req_text.lines() {
                        if let Some(rest) = line.strip_prefix("user-agent:")
                            .or_else(|| line.strip_prefix("User-Agent:"))
                        {
                            *seen_ua_srv.lock().await = rest.trim().to_string();
                        }
                    }
                    let idx = req_count_srv.fetch_add(1, Ordering::SeqCst);
                    let resp = if idx == 0 {
                        let body = r#"{"address":{"city":"福田区","state":"广东省","country":"中国","country_code":"cn"},"display_name":"福田区, 深圳市, 广东省, 中国"}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    } else {
                        let body = "rate limited";
                        format!(
                            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    };
                    socket.write_all(resp.as_bytes()).await.unwrap();
                }
            });

            let cfg = GeocodeConfig {
                provider: "nominatim".into(),
                endpoint: format!("http://{addr}/custom/reverse"),
                language: "zh-CN".into(),
                user_agent: "TimeReelTest/9.9 (unit-test)".into(),
                timeout_ms: 5000,
                min_interval_ms: 120,
                zoom: 14,
            };
            let geocoder = NominatimGeocoder::new(cfg).unwrap();

            let t0 = Instant::now();
            let place = geocoder.reverse(22.5431, 114.0579).await.unwrap().unwrap();
            assert_eq!(format_place_label(&place).as_deref(), Some("深圳市·福田区"));

            let path = seen_path.lock().await.clone();
            assert!(path.contains("/custom/reverse?"), "path={path}");
            assert!(path.contains("accept-language=zh-CN"), "path={path}");
            assert!(path.contains("zoom=14"), "path={path}");
            assert_eq!(*seen_ua.lock().await, "TimeReelTest/9.9 (unit-test)");

            // 第二次请求应受限速保护（间隔 >= 100ms）且正确识别 HTTP 429
            let err = geocoder.reverse(31.2304, 121.4737).await.unwrap_err();
            assert!(err.is_rate_limited());
            assert!(t0.elapsed() >= Duration::from_millis(100));

            server.await.unwrap();
            assert_eq!(req_count.load(Ordering::SeqCst), 2);
        });
    }
}
