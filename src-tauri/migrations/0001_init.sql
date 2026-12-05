-- Time Reel MVP schema (v1)
-- 与 docs/DATABASE.md 对齐的子集：photos / favorites / user_settings
-- 多库、相册、标签、人物、地点、AI 任务在后续 Phase 增量迁移加入。

CREATE TABLE IF NOT EXISTS photos (
  id              INTEGER PRIMARY KEY,
  file_path       TEXT NOT NULL UNIQUE,          -- 绝对路径（引用模式）
  file_name       TEXT NOT NULL,
  file_size       INTEGER NOT NULL,
  content_hash    TEXT NOT NULL UNIQUE,          -- blake3 hex，查重
  format          TEXT NOT NULL,                 -- jpg|png|webp|tiff|heic
  width           INTEGER,
  height          INTEGER,
  orientation     INTEGER DEFAULT 1,             -- EXIF orientation 1-8
  taken_at        INTEGER,                       -- unix 秒（本地时间解释）
  taken_at_source TEXT,                          -- exif|mtime
  camera_make     TEXT,
  camera_model    TEXT,
  lens_model      TEXT,
  iso             INTEGER,
  aperture        REAL,
  shutter_speed   TEXT,
  focal_length    REAL,
  gps_latitude    REAL,
  gps_longitude   REAL,
  decode_status   TEXT NOT NULL DEFAULT 'ok',    -- ok|unsupported|failed
  thumb_path      TEXT,                          -- 256px JPEG 缓存绝对路径
  preview_path    TEXT,                          -- 1600px JPEG 缓存绝对路径
  created_at      INTEGER NOT NULL,
  updated_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_photos_taken_at ON photos(taken_at DESC);
CREATE INDEX IF NOT EXISTS idx_photos_hash ON photos(content_hash);

CREATE TABLE IF NOT EXISTS favorites (
  photo_id   INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS user_settings (
  key        TEXT PRIMARY KEY,
  value      TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
