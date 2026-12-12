-- Time Reel schema v7: 照片原文件可用性标记（ok / offline）
-- 原则：原文件在磁盘路径下不存在时仅标记为 offline，绝不删除 photos 记录与缩略图缓存。

ALTER TABLE photos ADD COLUMN file_status TEXT NOT NULL DEFAULT 'ok';
ALTER TABLE photos ADD COLUMN last_verified_at INTEGER;

CREATE INDEX IF NOT EXISTS idx_photos_file_status ON photos(file_status);
