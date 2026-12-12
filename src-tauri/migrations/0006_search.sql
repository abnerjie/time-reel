-- Time Reel schema v6: 智能搜索（语义向量预留、后台索引状态、人物称谓别名、搜索历史）
--
-- 设计原则：
-- 1. 与现有 photos / tags / people / geocode_cache 松耦合关联，删除照片/人物自动级联清理；
-- 2. photo_embeddings 以 (photo_id, model_id) 为主键，预留 Phase S2+ 多模型共存与平滑切换；
-- 3. semantic_scans 记录每张照片的语义索引状态（ok / failed / skipped），支持断点续跑；
-- 4. person_aliases 把口语称谓（如「老婆」「妈妈」）显式映射到 people.id；
-- 5. FTS5 虚表 photos_fts 不在此静态迁移中直接创建，而由 Rust 启动守卫检测
--    PRAGMA compile_options 是否包含 ENABLE_FTS5 后按需创建，未启用时自动跳过并降级为 LIKE。

-- 1. 照片语义向量表（Phase S1 仅建表备用，不写入模型向量）
CREATE TABLE IF NOT EXISTS photo_embeddings (
  photo_id      INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
  model_id      TEXT    NOT NULL,                 -- 如 'cn-clip-rn50' / 'siglip2-base-patch16-224'
  model_version INTEGER NOT NULL DEFAULT 1,       -- 同一 model_id 的预处理/权重修订号
  dim           INTEGER NOT NULL,                 -- 如 1024 / 768 / 512
  dtype         TEXT    NOT NULL DEFAULT 'f32',   -- 'f32' | 'f16'（小端序存储，已 L2 归一化）
  embedding     BLOB    NOT NULL,
  indexed_at    INTEGER NOT NULL,
  PRIMARY KEY (photo_id, model_id)
);
CREATE INDEX IF NOT EXISTS idx_photo_embeddings_model
  ON photo_embeddings(model_id, model_version);

-- 2. 语义索引状态表（未在表内=待索引；ok=已索引；failed=失败；skipped=不支持/跳过）
CREATE TABLE IF NOT EXISTS semantic_scans (
  photo_id      INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
  model_id      TEXT    NOT NULL,
  model_version INTEGER NOT NULL,
  status        TEXT    NOT NULL,                 -- 'ok' | 'failed' | 'skipped'
  error         TEXT,                             -- 失败原因（便于排障与可追溯）
  retry_count   INTEGER NOT NULL DEFAULT 0,       -- 连续失败次数
  input_source  TEXT,                             -- 'thumb' | 'preview' | 'original'
  indexed_at    INTEGER NOT NULL,
  PRIMARY KEY (photo_id, model_id)
);
CREATE INDEX IF NOT EXISTS idx_semantic_scans_status
  ON semantic_scans(model_id, model_version, status);

-- 3. 人物称谓别名表（支持「老婆」「爸爸」「妈妈」等口语称谓直接映射 people）
CREATE TABLE IF NOT EXISTS person_aliases (
  alias      TEXT    PRIMARY KEY,                 -- 规范化后的称谓（去首尾空白、小写）
  person_id  INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
  is_self    INTEGER NOT NULL DEFAULT 0,          -- 1 表示「我/本人」，用于「和我老婆的合照」
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_person_aliases_person
  ON person_aliases(person_id);

-- 4. 最近搜索历史（轻量本地记录，最多保留最近 50 条）
CREATE TABLE IF NOT EXISTS search_history (
  id         INTEGER PRIMARY KEY,
  raw_query  TEXT    NOT NULL UNIQUE,
  used_count INTEGER NOT NULL DEFAULT 1,
  last_used  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_search_history_last_used
  ON search_history(last_used DESC);
