-- Time Reel schema v2: 支持多文件夹追加导入
-- 保留 photos / favorites / user_settings 完整数据，平滑迁移旧版单目录配置。

CREATE TABLE IF NOT EXISTS library_folders (
  id              INTEGER PRIMARY KEY,
  path            TEXT NOT NULL UNIQUE,
  added_at        INTEGER NOT NULL,
  last_scanned_at INTEGER,
  video_skipped   INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_library_folders_added_at ON library_folders(added_at ASC);

-- 平滑迁移老库 user_settings 中的单目录 library_path，不丢失已有配置
INSERT OR IGNORE INTO library_folders (path, added_at, last_scanned_at, video_skipped)
SELECT
  TRIM(us.value),
  us.updated_at,
  us.updated_at,
  COALESCE(
    (SELECT CAST(v.value AS INTEGER) FROM user_settings v WHERE v.key = 'video_skipped'),
    0
  )
FROM user_settings us
WHERE us.key = 'library_path' AND TRIM(us.value) != '';
