-- Time Reel schema v5: 人脸检测 + 人物分组
--
-- 数据流：photos --(检测)--> faces(含 embedding) --(聚类)--> people
-- 人物命名后会同步成 tags 里的「人物:xxx」标签（people.tag_id），复用既有标签/批量打标签体系。

-- 人物：一组被判定为同一个人的脸
CREATE TABLE IF NOT EXISTS people (
  id         INTEGER PRIMARY KEY,
  name       TEXT,                                            -- NULL = 未命名（界面显示「未命名 N」）
  tag_id     INTEGER REFERENCES tags(id) ON DELETE SET NULL,  -- 命名后对应的「人物:名字」标签
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

-- 人脸：每张照片里检测到的每一张脸
CREATE TABLE IF NOT EXISTS faces (
  id            INTEGER PRIMARY KEY,
  photo_id      INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
  person_id     INTEGER REFERENCES people(id) ON DELETE SET NULL, -- NULL = 尚未归入任何人物
  box_x1        REAL NOT NULL,                                -- 人脸框，相对检测所用图像宽高的 0..1 比例
  box_y1        REAL NOT NULL,
  box_x2        REAL NOT NULL,
  box_y2        REAL NOT NULL,
  img_width     INTEGER NOT NULL,                             -- 检测所用图像的像素尺寸（用于换算人脸像素大小）
  img_height    INTEGER NOT NULL,
  score         REAL NOT NULL,                                -- 检测置信度
  landmarks     TEXT,                                         -- 5 点关键点 JSON：[[x,y]*5]，同样是 0..1 比例
  embedding     BLOB NOT NULL,                                -- L2 归一化 f32 小端向量
  embedding_dim INTEGER NOT NULL,
  model_version INTEGER NOT NULL,                             -- 产生该 embedding 的流水线版本，版本不同不可混比
  crop_path     TEXT,                                         -- 方形头像 JPEG 绝对路径（应用数据目录 faces/）
  created_at    INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_faces_photo  ON faces(photo_id);
CREATE INDEX IF NOT EXISTS idx_faces_person ON faces(person_id);

-- 人脸扫描记录：一张照片处理过（含「没有脸」「处理失败」）就记一行，续跑时据此跳过
CREATE TABLE IF NOT EXISTS face_scans (
  photo_id      INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
  status        TEXT NOT NULL,                                -- ok|failed
  face_count    INTEGER NOT NULL DEFAULT 0,
  model_version INTEGER NOT NULL,
  error         TEXT,
  scanned_at    INTEGER NOT NULL
);
