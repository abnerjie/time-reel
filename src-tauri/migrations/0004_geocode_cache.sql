-- Time Reel schema v4: 反向地理编码永久本地缓存

CREATE TABLE IF NOT EXISTS geocode_cache (
  coord_key    TEXT PRIMARY KEY,              -- 量化后的坐标桶键，例如 "22.54,114.06"（0.01° 精度）
  lat          REAL NOT NULL,                 -- 采样/桶纬度
  lon          REAL NOT NULL,                 -- 采样/桶经度
  provider     TEXT NOT NULL,                 -- 数据源标识，如 "nominatim"
  country      TEXT,
  country_code TEXT,
  state        TEXT,
  city         TEXT,
  district     TEXT,
  display_name TEXT,
  label        TEXT,                          -- 格式化后的地名（不含 "地点:" 前缀），NULL 表示已查无结果
  raw_json     TEXT,                          -- 原始返回 JSON（便于排障与将来重新格式化）
  created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_geocode_cache_provider ON geocode_cache(provider);
