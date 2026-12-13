-- Time Reel schema v8: 记录明确的解码失败原因（decode_failed:<原因>）
-- NULL 表示正常或历史未记录明确原因（在线历史记录可自动重新尝试恢复一次；
-- 确认失败后写入 decode_failed:<原因>，缩略图重建与启动恢复不再反复重试）。

ALTER TABLE photos ADD COLUMN decode_error TEXT;
