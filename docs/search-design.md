# 智能搜索技术方案（Time Reel）

> 文档日期：2026-12-12  
> 适用仓库：`/home/nan/Share/个人记忆博物馆`（基准 commit：`4bfeff6`）  
> 文档定位：**可施工的架构与实施方案**。本轮不改动 `src/`、`src-tauri/`、`package.json`、`Cargo.toml` 等业务与依赖文件；所有引用的仓库路径、表结构、字段、依赖版本与外部模型许可均经实际核验。

---

## 一、背景、需求与仓库现状基线

### 1.1 用户诉求与产品硬约束

用户希望在本地照片库中，用自然中文或半自然语言组合检索「时间 + 地点 + 人物 + 画面内容（宠物/美食/场景/氛围）」，典型查询示例：

- 「2025 年 8 月在深圳拍的照片」
- 「拍过的猫」「火锅」「海边日落」
- 「和我老婆的合照」
- 「去年冬天在东京的夜景」

必须同时满足产品原始硬约束：
1. 支持按 **时间 / 地点 / 人物 / 标签 / 图片内容 / 自然语言** 组合搜索；
2. 搜索结果支持 **网格模式** 与 **时间轴模式**（可点击进入既有全屏播放页 `PlayerPage`；胶片浏览器 `src/features/filmstrip` 已移除，本方案不设计胶片视图）；
3. **系统预留语义向量检索接口**，后端存储与模型编码器均可插拔替换；
4. **AI 识别结果可追溯、AI 模块可替换、失败不影响照片管理**；
5. **许可合规**：所有默认引入的模型与核心组件必须具备可核对的自由使用许可，若讨论许可受限的权重必须明确标注并给出替代。

### 1.2 仓库现状核对（HEAD `4bfeff6`）

| 维度 | 仓库真实位置 | 核实结论 |
|---|---|---|
| 搜索 UI | `src/components/TopBar.tsx:41-47` | 搜索框为 `disabled`，placeholder 为「搜索记忆…（Phase 3 开放）」；全仓库无 FTS、无语义检索、无搜索路由 |
| 数据库迁移 | `src-tauri/migrations/0001_init.sql` ~ `0005_faces.sql`（由 `src-tauri/src/db.rs:30` 自动执行） | 现有 10 张业务表：`photos`、`favorites`、`user_settings`、`library_folders`、`tags`、`photo_tags`、`geocode_cache`、`people`、`faces`、`face_scans`（另含 `_sqlx_migrations`） |
| 照片元数据 | `0001_init.sql:5-31`、`src-tauri/src/scanner.rs:21-24` | `photos` 已包含 `taken_at`（unix 秒本地时间解释）、`gps_latitude`/`gps_longitude`、`camera_make`/`camera_model`/`lens_model`/`focal_length`、`width`/`height`/`format`/`decode_status`、`thumb_path`（长边 640px JPEG，质量 90）、`preview_path`（长边 2048px JPEG，质量 92） |
| 地理与地点 | `0004_geocode_cache.sql:3-17`、`src-tauri/src/auto_tag.rs:10-11,158-177` | `geocode_cache` 存有结构化 `country`/`country_code`/`state`/`city`/`district`/`display_name`/`label`；标签形式为 `地点:<地名>`（降级为 `地点:有坐标`） |
| 人物与人脸 | `0005_faces.sql:7-45`、`src-tauri/src/face_db.rs:12-18` | `people(id, name, tag_id)` 命名后同步 `人物:<名字>` 标签（`photo_tags.source = 'face'`）；`faces` 存 512 维 L2 归一化小端 `f32` BLOB；`face_scans` 按 `(photo_id, model_version)` 实现断点续跑 |
| 自动标签 | `src-tauri/src/auto_tag.rs:46-75` | 仅 7 条 EXIF/文件规则（`screenshot`/`video`/`camera`/`gps`/`taken_date`/`orientation`/`focal_length`），输出 `年份:YYYY`、`YYYY-MM`、`相机:<make>`、`横向`/`竖向`、`广角`/`长焦`、`截图`/`视频`、`地点:*`，**无任何图像内容理解** |
| Rust 关键依赖 | `src-tauri/Cargo.toml:25-43` & `Cargo.lock` | `sqlx 0.8.6`（bundled SQLite，`libsqlite3-sys 0.30.1`）、`tract-onnx 0.23.11`（纯 Rust ONNX 推理，刻意不引入 `onnxruntime.dll`，兼容 Windows MinGW 构建）、`image 0.25`、`blake3 1`、`reqwest 0.12`、`chrono 0.4` |
| 后台任务模式 | `src-tauri/src/face_scan.rs:80-137,168-284,428-560`、`src-tauri/src/commands.rs:1354,1359` | `AtomicBool` 互斥+取消、`Mutex<Progress>` 快照、`.part` 临时文件+大小/BLAKE3 校验下载、`JoinSet::spawn_blocking`（核数一半 `1..=4` 线程）+ `catch_unwind` 单图隔离、逐张落库续跑、Tauri 事件推送 |
| 前端视图组件 | `src/App.tsx:72-87`、`src/components/PhotoGrid.tsx:47-60`、`src/pages/TimelinePage.tsx:14-24`、`src/utils/timeline.ts` | `HashRouter` 布局壳；`PhotoGrid` 已内置 `grouped` 年月分组；`timeline.ts` 已封装 `groupPhotosByMonth` / `groupTimelineByYear`；全屏播放页 `/player/:id`（`PlayerPage.tsx`）独立于壳外 |
| 验证与构建环境 | `package.json`、`BUILD.md` | 前端可在 Linux 执行 `npm run build:web`、`npx vitest run`；Linux 缺 `webkit2gtk` 无法编译 Tauri，Rust 构建与 `cargo test` 在 Windows 构建机（`C:\build\time-reel`，`CARGO_TARGET_DIR=C:\cargo-target-tr`，生产构建带 `--features custom-protocol`） |

---

## 二、总体架构总览

智能搜索采用**「结构化过滤 + 关键词兜底 + 跨模态语义召回」三路混合架构**，全部组件通过 Rust trait 解耦，任何 AI 子模块缺失或异常时自动降级，不影响其余搜索与照片管理能力：

```mermaid
flowchart LR
    Q["用户输入中文自然语言<br/>例：去年冬天在东京的夜景"] --> P["QueryParser (trait)<br/>默认：规则+本库词典解析器<br/>可选：本地 SLM 解析器"]
    P -->|"StructuredQuery<br/>可编辑筛选芯片"| UI["前端筛选芯片栏<br/>用户可直接删改槽位"]
    UI -->|"SearchRequest"| E["SearchEngine"]

    E --> H["Hard Filter (SQLite)<br/>时间 / 地点 / 人物 / 标签 / 收藏 / 设备"]
    E --> F["FTS5 关键词通道<br/>trigram 匹配文件名/地名/标签/人物"]
    E --> V["VectorIndex (trait)<br/>TextEncoder 编码语义残余词<br/>→ 余弦相似度召回"]

    H --> M["混合重排与可追溯归因<br/>Hard Filter 交集 + 融合打分 + MatchReasons"]
    F --> M
    V --> M
    M --> R["结果视图：网格模式 / 时间轴模式<br/>单选联动 InfoPanel · 双击进 PlayerPage"]
```

核心抽象边界（全部放于 `src-tauri/src/search/` 模块下，不污染既有 `db.rs` / `face*.rs`）：
- `trait QueryParser`：自然语言 → `ParsedQuery`（默认 `RuleQueryParser`，可插拔替换为 `SlmQueryParser`）
- `trait SemanticEncoder`：图像/中文文本 → L2 归一化向量（默认 `ChineseClipTractEncoder`，可插拔替换为 `SigLipEncoder` / `CandleEncoder` / 远端适配）
- `trait VectorIndex`：向量持久化与 Top-K / 候选集内打分（默认 `SqliteMemoryVectorIndex`，预留 `SqliteVecIndex` 实现）

---

## 三、查询理解（Query Understanding）

目标：把用户输入的中文口语（如「去年冬天在东京的夜景」「2025年8月在深圳拍的猫」「和我老婆的合照」）映射为：
- **结构化条件（`StructuredFilter`）**：时间范围、地点列表、人物 ID 列表、合影人数要求、标签、收藏/方向/焦段/相机；
- **语义查询文本（`semantic_text`）**：剔除上述结构化槽位与停用词后剩下的视觉描述（如「夜景」「猫」「火锅」「海边日落」）；
- **解析溯源（`parse_spans`）**：每个槽位对应的原文片段、命中来源与置信度，用于前端展示可编辑筛选芯片与排障。

### 3.1 两条技术路线对比

| 维度 | 路线 ①：确定性规则/词典 + 本库实体解析器 | 路线 ②：本地小语言模型（SLM，如 Qwen2.5-0.5B / Qwen3-0.6B）结构化抽取 |
|---|---|---|
| **模型依赖与体积** | **0 MB**，零外部模型、零额外 crate（纯 Rust + 正则/状态机） | 额外增加 **~380–550 MB**（Q4_K_M GGUF）权重 + 推理运行时（`llama-cpp-2` 需 C++/CMake，或 `candle` 需大幅增加编译与维护量；`tract-onnx` 对自回归 KV-cache LLM 生态不成熟） |
| **许可** | 自研代码，完全自主 | Qwen2.5-0.5B-Instruct / Qwen3-0.6B 均为 **Apache 2.0**（可自由使用，见第八节链接） |
| **单次解析延迟** | **< 1 ms**（打字实时防抖预览可行） | CPU 首 token + 80 token JSON 生成约 **400–1500 ms**（含冷启动加载 1–3 s），无法做输入实时预览 |
| **准确率与可控性** | 对日期/相对时间/本库地名/本库人物/常见属性 **接近 100% 确定性**，无幻觉；对极长隐喻句（如「那次下大雨很狼狈的露营」）无法拆分槽位，直接整体送入语义通道 | 对复杂长句、省略句、否定条件（「不是在深圳拍的」）理解更强；但 0.5B–1.5B 小模型易产生日期算错（「去年冬天」需注入当前日期）、JSON 格式抖动、编造库里不存在的标签名等幻觉 |
| **可追溯性** | 天然可追溯（精确到字符 span 与规则 ID） | 难以解释模型为何抽出某字段，出错时调优成本高 |
| **内存常驻开销** | 几乎为 0（本库地名+人物+标签词表 < 1 MB） | 常驻 RAM 需 **~600–900 MB**（叠加视觉模型会超过 1.2 GB，对 8 GB 内存轻薄本压力明显） |

### 3.2 推荐路线与详细设计

**强烈推荐：路线 ①（确定性规则 + 本库动态词典解析器）作为默认主路径，通过 `QueryParser` trait 预留路线 ② 为后期可选实验插件。**

理由：
1. 个人照片库的结构化查询 90% 以上落在**闭合实体域**——时间语法规则有限，地点/人物/标签的真实全集就在本机 SQLite 里（`geocode_cache`、`people`、`tags`），直接用库内实体做最长前缀/子串匹配比通用 LLM 更准、更快、零幻觉；
2. **「槽位剥离 → 残余词送语义检索」机制**天然补齐了规则解析器的语义覆盖短板：所有非结构化的视觉词（「猫」「火锅」「海边日落」「夜景」「蓝天」）无需枚举词表，直接由图文向量模型理解；
3. 保持桌面端轻量化，避免在已经有视觉模型的前提下再塞一个 500 MB 的 LLM 常驻内存。

#### 路线 ① 解析管线（6 步确定性流水线）

1. **文本规范化**：全角转半角、合并多余空白、中文数字转阿拉伯数字（「二零二五年八月」→「2025年8月」、「三个月前」→「3个月前」）、地名简繁归一化（用于匹配港澳台繁体缓存如 `香港島`、`路氹填海區`）。
2. **时间抽取（参考当前本地时间 `chrono::Local::now()`）**：
   - 绝对时间：`2025年8月`、`2025-08`、`2025.8`、`2025年`、`2025年8月15日`、`8月`（默认当年或跨年提示）
   - 相对时间：`今天`/`昨天`/`本周`/`上个月`/`今年`/`去年`/`前年`/`最近7天`/`近三个月`
   - 季节映射（按北半球气象习惯，可配置）：`春天`(3–5月)、`夏天`(6–8月)、`秋天`(9–11月)、`冬天`(12月–次年2月)。例：当前 2026 年，「去年冬天」→ `2025-12-01 00:00:00` ~ `2026-02-28 23:59:59`
   - 时段提示词（**双轨处理**）：「夜景/晚上/夜晚/日落/日出」——**不作为硬时间截断**（避免 EXIF 时区漂移误杀），保留在 `semantic_text` 中交给视觉向量召回，仅作可选软加权。
3. **人物与关系抽取（动态读取本库 `people` + `person_aliases`）**：
   - 精确/最长匹配已命名人物（`people.name`）与亲属别名（`person_aliases.alias`，如 `老婆` → `person_id=3`）；
   - 检测合影关键词（「合照」「合影」「一起」「同框」）：
     - 若句中抽出 1 个人物 +「合照」（如「和我老婆的合照」）：过滤「包含该人物 **且** 该照片 `faces` 数量 ≥ 2」（若用户已配置「我」对应的人物 ID，则直接做两人交集！）；
     - 若抽出 ≥ 2 个人物（如「张三和李四」）：过滤同时包含这两人的照片交集；
   - 若命中内置关系词表（`老婆/老公/妻子/丈夫/爸爸/妈妈/儿子/女儿/爷爷/奶奶`）但 `person_aliases` 无绑定：在解析结果中返回 `unresolved_aliases: ["老婆"]`，前端显示引导芯片一步绑定，同时降级尝试匹配标签名或语义检索。
4. **地点抽取（动态读取本库 `geocode_cache` + `地点:*` 标签）**：
   - 构建内存地名索引（来自 `geocode_cache` 的 `country`/`state`/`city`/`district`/`label` 去重并去掉「省/市/区/县/特别行政区」后缀，加上简繁映射）；
   - 支持介词锚定（「在深圳」「去东京」「深圳拍的」）与无介词实体命中（前提是命中库内已有地名，避免把普通词误判为地名）；
   - 若用户搜索的地名（如「东京」）在当前库里**没有任何对应 `geocode_cache` / `地点:*` 记录**：仍作为 `place_terms: ["东京"]` 记录（防止静默丢失条件），同时在 UI 明确提示「照片库中暂无『东京』的 GPS 地点记录，可移除地点条件改按画面语义搜索」。
5. **属性与已有标签抽取**：
   - 内置属性映射：`收藏/喜欢/最爱` → `is_favorite = true`；`横屏/横向/横图` → 标签 `横向`；`竖屏/竖向/竖图` → 标签 `竖向`；`截图` → 标签 `截图`；`广角`/`长焦` → 对应自动标签；`相机`（匹配本库 `camera_make`/`camera_model` 如 `Canon`/`佳能`/`iPhone`/`Sony`/`索尼`）；
   - 精确匹配用户手打标签（`tags.kind = 'custom'`）。
6. **残余词清洗 → `semantic_text`**：
   - 从原句剥离已命中的结构化 span，去掉连接停用词（`的`/`拍的`/`拍过`/`照片`/`图片`/`在`/`和`/`与`/`跟`/`帮我找`/`查一下`）；
   - 剩余非空文本（如「猫」「火锅」「海边日落」「夜景」）作为 `semantic_text` 送入语义向量检索 + FTS5 兜底；
   - **完全降级兜底**：若整句未能抽出任何结构化条件（例如「一只胖橘猫趴在阳台上晒太阳」），则 `filters` 为空、整句进入 `semantic_text` 进行纯语义检索 + FTS5 兜底，永不报错。

#### 典型示例解析结果对照

| 用户原句 | 抽出的结构化条件 | 残余 `semantic_text` | 特殊处理/降级 |
|---|---|---|---|
| `2025年8月在深圳拍的照片` | `date: [2025-08-01, 2025-08-31]`, `place: ["深圳"]` | `null`（纯结构化，无需调用视觉模型） | 直接走 SQL，耗时 < 5 ms |
| `拍过的猫` | 无 | `"猫"` | 纯语义召回 + FTS5 标签/文件名兜底 |
| `火锅` | 无 | `"火锅"` | 同上 |
| `海边日落` | 无 | `"海边日落"` | 同上 |
| `和我老婆的合照` | 若已绑定：`person_ids: [老婆ID]`, `min_faces: 2`（若已绑定「我」则 `[我ID, 老婆ID]`） | `null` | 未绑定时返回 `unresolved_aliases: ["老婆"]` 弹窗引导绑定 |
| `去年冬天在东京的夜景` | `date: [2025-12-01, 2026-02-28]`, `place: ["东京"]` | `"夜景"` | 若库中无东京 GPS，提示一键移除地点改搜语义 `"东京 夜景"` |

---

## 四、语义内容检索（图像-中文文本跨模态模型选型）

要实现「输入中文搜照片内容（猫/火锅/海边日落/夜景）」，核心要求是**双塔跨模态模型（Image Encoder + Text Encoder）把图片和中文文本投影到同一个向量空间**：
- 后台索引时：只跑 **Image Encoder**，为每张照片存 1 条定长向量（如 1024 / 768 / 512 维）；
- 用户搜索时：只跑 1 次 **Text Encoder**，把中文查询词变成 1 条同维向量，与照片向量算余弦相似度。

### 4.1 候选模型全面对比表（全部核实官方许可链接）

| 候选模型 | 官方来源与许可核验链接 | 许可与**能否自由使用** | 参数与权重体积（FP32 / INT8） | 向量维度 & 输入 | CPU 单张耗时量级（桌面 4 核参考） | 原生中文图文对齐 | `tract-onnx 0.23` 兼容性评估（不引入 ORT） |
|---|---|---|---|---|---|---|---|
| **1. OFA-Sys Chinese-CLIP `RN50`** ⭐ **默认首选推荐** | GitHub: https://github.com/OFA-Sys/Chinese-CLIP<br>License: https://github.com/OFA-Sys/Chinese-CLIP/blob/master/MIT-LICENSE.txt<br>HF 权重: https://huggingface.co/OFA-Sys/chinese-clip-rn50 | 代码 **MIT** / HF 权重 **Apache 2.0**（README frontmatter 明写 `apache-2.0`）<br>**✅ 可自由使用** | 总 ~77M（ResNet-50 38M + 3 层 RBT3 39M）<br>FP32 ONNX: ~310 MB<br>INT8 量化: **~85 MB** | **1024 维**<br>图像 `224×224`<br>文本 `max_len=52`（BERT WordPiece 21K 词表） | FP32: ~80–140 ms/张<br>INT8: ~35–70 ms/张<br>（文本单次 ~10–25 ms） | **强**（2 亿中文图文对原生训练，懂「火锅/橘猫/糖葫芦/夜景」，细粒度召回略低于 ViT-B/16） | **高**：ResNet-50 CNN 主干与现有 `w600k_r50.onnx` 高度同构，3 层 BERT 文本塔结构简单；官方提供 `cn_clip/deploy/pytorch_to_onnx.py` 可导静态图；导出时需实测 `attn_pool` 与 INT8 量化算子兼容 |
| **2. Google SigLIP 2 `siglip2-base-patch16-224`** ⭐ **高精度备选** | HF 权重: https://huggingface.co/google/siglip2-base-patch16-224 | **Apache 2.0**<br>**✅ 可自由使用** | 总 **~375M**（Vision ViT-B/16 ~86M + 256K 词表多语言文本塔 ~289M）<br>FP32: **~1.5 GB**<br>INT8: ~380–450 MB | **768 维**<br>图像 `224×224`<br>SentencePiece 256K 词表 | Vision 约 ~180–320 ms/张（FP32）；文本塔内存与冷启动显著偏重 | **强**（多语言 WebLI + Sigmoid 损失，`patch16` 细节分辨强，长尾英文/中英混输更优） | **中（风险略高）**：文本塔含 256K 词表大 Embedding 表 + SentencePiece 分词器，导出图含新版注意力/位置编码算子，对 `tract-onnx` 内存与算子压力大于 Chinese-CLIP，更适合搭配 `candle` 后端 |
| **3. OFA-Sys Chinese-CLIP `ViT-B-16`** ⚠️ **仅自用 / 待授权确认** | GitHub: https://github.com/OFA-Sys/Chinese-CLIP<br>License: https://github.com/OFA-Sys/Chinese-CLIP/blob/master/MIT-LICENSE.txt<br>HF 权重: https://huggingface.co/OFA-Sys/chinese-clip-vit-base-patch16 | 代码 **MIT**；**权重无公开许可声明**（2026-12-12 实测 HF API `cardData.license=null`、无 `LICENSE` 文件、README 无许可说明）<br>**❌ 不可默认免费对外**（🔴 高风险：无明确授权 = 公开发行不能用） | 总 ~188M（Vision 86M + Text RoBERTa-wwm-base 102M）<br>FP32 ONNX: ~750 MB（视觉 ~345 MB + 文本 ~408 MB）<br>INT8 量化: **~195 MB**（视觉 ~90 MB + 文本 ~105 MB） | **512 维**<br>图像 `224×224`<br>文本 `max_len=52`（BERT WordPiece 21K 词表） | FP32: ~180–320 ms/张<br>INT8: ~70–150 ms/张<br>（文本单次 ~20–50 ms） | **极强**（原生中文 + `patch16` 细粒度优） | **中高（仅作自用或获书面授权后备选）**：需验证 ViT 静态图与 INT8 量化算子（`DynamicQuantizeLinear`）在 `tract-onnx 0.23` 上的兼容性 |
| **4. Google SigLIP v1 Multilingual `siglip-base-patch16-256-multilingual`** | HF 权重: https://huggingface.co/google/siglip-base-patch16-256-multilingual | **Apache 2.0**<br>**✅ 可自由使用** | 总 ~371M<br>FP32: ~1.48 GB<br>INT8: ~380 MB | **768 维**<br>图像 `256×256`<br>250K 词表 | Vision 较 224×224 慢 ~30%（token 数 256 vs 196） | **较强**（已被 SigLIP 2 全面超越） | **中**：同 SigLIP 2，体积大且性价比不如 SigLIP 2 / Chinese-CLIP |
| **5. OpenCLIP 多语言 `laion/CLIP-ViT-B-32-xlm-roberta-base-laion5B-s13B-b90k`** | HF 权重: https://huggingface.co/laion/CLIP-ViT-B-32-xlm-roberta-base-laion5B-s13B-b90k | **MIT License**<br>**✅ 可自由使用** | 总 ~366M（ViT-B/32 ~88M + XLM-R-base ~278M）<br>FP32: ~1.45 GB<br>INT8: ~370 MB | **512 维**<br>图像 `224×224`<br>XLM-R 250K 词表 | Vision 很快（patch32 仅 50 token，~50–90 ms FP32）；但文本塔沉重 | **中等**（中文专有生活词不如 Chinese-CLIP） | **中**：ViT-B/32 图像细节分辨弱于 patch16（小宠物/菜品细节易丢） |
| **6. BAAI `AltCLIP`** | HF 权重: https://huggingface.co/BAAI/AltCLIP | **CreativeML OpenRAIL-M**（允许使用但附使用限制条款）<br>**⚠️ 需法务复核** | 总 ~600M+（ViT-L/14 + XLM-R）<br>FP32: > 2.4 GB | **768 维**<br>图像 `224×224` | CPU 单张 > 600 ms（过重） | **强** | **低**：模型过大，不适合普通桌面端 CPU 批量索引 |
| **7. Jina AI `jina-clip-v2`**（反面避坑） | HF 权重: https://huggingface.co/jinaai/jina-clip-v2 | **CC-BY-NC-4.0**<br>**❌ 不可自由使用**（自托管对外使用须另购授权） | ~865M（FP32 > 3 GB） | 支持 Matryoshka 64–1024 维 | CPU 单张 > 500 ms | 强（89 语言） | 不采用（非对外 + 过重） |
| **8. Apple `MobileCLIP` / `MobileCLIP2`**（反面避坑） | GitHub: https://github.com/apple/ml-mobileclip<br>模型条款: https://github.com/apple/ml-mobileclip/blob/main/LICENSE_MODELS | **Apple ML Research Model License**<br>**❌ 仅限研究用途** | 轻量（S0/S1/S2 约 50–150 MB） | 512 维 | 极快（~30–60 ms） | **❌ 官方仅英文**（不支持原生中文搜图） | 不采用（非对外 + 无原生中文） |
| **9. OpenAI `clip-vit-base-patch32`**（参照基线） | HF 权重: https://huggingface.co/openai/clip-vit-base-patch32<br>GitHub: https://github.com/openai/CLIP/blob/main/LICENSE | **MIT License**<br>**✅ 可自由使用** | ~151M（FP32 ~605 MB） | 512 维 | ~60–100 ms | **❌ 仅英文** | 不采用（不支持中文直接搜图） |

### 4.2 推荐选型结论与 `tract-onnx` 落地策略

1. **默认首选模型：`OFA-Sys/Chinese-CLIP` (`RN50`)**
   - **许可清晰**：仓库代码采用 MIT，HF 权重仓库 `OFA-Sys/chinese-clip-rn50` 在 README frontmatter 中明写 **`apache-2.0`**，零灰区；
   - **原生中文 + 轻量高速**：基于 2 亿中文图文对原生训练，对家庭相册高频中文词（「火锅」「猫」「日落」「夜景」）理解直接；总参数仅 ~77M（INT8 ~85 MB / FP32 ~310 MB），桌面 CPU 首次建库负担显著低于 ViT 家族；
   - **`tract-onnx` 工程最稳 + 纯 Rust 零 C 依赖**：ResNet-50 CNN 主干与仓库已验证稳定的 `w600k_r50.onnx` 高度同构；文本侧为 3 层 RBT3 + BERT WordPiece（`vocab.txt` ~21K 词表），纯 Rust 即可实现，无需 SentencePiece C++ 绑定，Windows MinGW 编译零痛点；
   - **维度权衡（1024 维）**：输出为 1024 维（高于 ViT-B-16 的 512 维），因此大库场景推荐直接配合 `f16` 向量缓存（10 万张仅 ~205 MB，详见第五节）。

2. **高精度升级备选：`Google SigLIP 2` (`siglip2-base-patch16-224`)**
   - 当未来对细粒度视觉召回（小宠物、菜品细节、中英混输长尾词）有更高要求且坚持「权重许可明确」时，升级至 **Apache 2.0** 的 `SigLIP 2`（ViT-B/16 主干，768 维）。
   - 不将其作为默认首发档位的原因：FP32 体积 ~1.5 GB（INT8 ~380–450 MB）、256K 词表 SentencePiece 分词与新版注意力算子对 `tract-onnx 0.23` 与低配机压力较大，更适合作为高配机或搭配 `candle` 后端的进阶档位。

3. **降级项：`OFA-Sys/Chinese-CLIP` (`ViT-B-16`) — 仅限个人自用 / 须先确认权重授权**
   - **合规风险评级（🔴 高风险 / 不纳入默认）**：2026-12-12 实测 HF API (`OFA-Sys/chinese-clip-vit-base-patch16`) 显示 `cardData.license` 为 `null`、tags 无 `license:*`、仓库无 `LICENSE` 文件、README 全文无任何许可说明；GitHub `OFA-Sys/Chinese-CLIP` 的 `MIT-LICENSE.txt` 仅覆盖代码。遵循同一条合规底线——**没有明确许可的权重不纳入默认**。
   - **定位**：仅限个人自用，或待向版权方（OFA-Sys）确认该权重明确采用 Apache 2.0 / MIT 许可后，再通过 `SemanticEncoder` trait 启用为高配中文档位。

4. **必须正视的 `tract-onnx 0.23` 工程风险与两级门禁**：
   - `tract-onnx` 擅长标准 CNN，但 `Chinese-CLIP RN50` 仍包含 `attn_pool`（注意力池化）与 3 层 Transformer 文本塔，导出图中的 **动态维度、新版 opset 复合算子、`DynamicQuantizeLinear` / `MatMulInteger` 量化算子** 仍可能存在不支持或性能退化问题。
   - **强制前置验证门禁（Phase S2.0，投入 1 天）**：在写正式搜索代码之前，先用 `cn_clip/deploy/pytorch_to_onnx.py` 导出 **`Chinese-CLIP RN50`** 固定静态输入形状（Vision `[1, 3, 224, 224]`、Text `[1, 52]`，opset 14）的 FP32 与 INT8 模型，在 Windows 构建机上写一条类似 `face.rs:449` `engine_smoke_on_sample_photos` 的单测，实测：
     1. `tract-onnx 0.23` 能否无报错加载并输出与 PyTorch 误差 `< 1e-4`（FP32）/ `< 1e-2`（INT8）的 **1024 维**向量；
     2. 单张图像编码耗时、单次文本编码耗时、峰值内存占用。
   - **若 `tract-onnx` 在 `RN50` INT8 或算子上卡壳的备选退路**（仍保持「不引入 `onnxruntime.dll`」原则）：
     - 退路 A：使用 `RN50` FP32 静态图（放弃 ONNX INT8 算子，总体积仅 ~310 MB，分 `vision.onnx` 与 `text.onnx` 按需加载、空闲 5 分钟卸载释放内存）；
     - 退路 B：通过 `SemanticEncoder` trait 接入纯 Rust **`candle-core` + `candle-transformers`**（Hugging Face 出品，Apache 2.0 / MIT 双许可，直接读 `.safetensors` / 量化权重，原生支持 ViT/BERT/SigLIP，同样无外部 DLL，并可顺势解锁 `SigLIP 2` 高精度可自由使用档位）；
     - 退路 C：仅当确认纯 Rust CPU 吞吐无法满足预期时，再放宽约束讨论 `ort`（需随 Windows 分发 `onnxruntime.dll`）。

---

## 五、存储与检索设计（含 10 万张量级容量与延迟估算）

### 5.1 向量存储方案选型

| 方案 | 原理 | 优点 | 缺点 | 结论 |
|---|---|---|---|---|
| **方案 A：SQLite BLOB 持久化 + Rust 进程内紧凑向量缓存（暴力点积）** | `photo_embeddings` 表存 L2 归一化向量 BLOB；首次搜索时懒加载到内存连续数组（`Vec<u16>` f16 或 `Vec<f32>`），支持先按结构化 `photo_id` 集合预过滤再并行算点积 | **零 C 扩展、零构建风险**（与 MinGW 100% 兼容）；支持任意 SQL 结构化前置过滤；10 万张级极快；增删照片增量同步简单 | 内存占用随照片数线性增长（10 万张 1024 维 `f16` ≈ 205 MB / `f32` ≈ 410 MB）；超过 50–100 万张需分片或换 ANN | **✅ 默认首选**（完美覆盖个人/家庭 1 千 ~ 20 万张场景） |
| **方案 B：`sqlite-vec` 静态链接进 `sqlx`** | `asg017/sqlite-vec`（MIT/Apache 2.0）通过 `sqlite3_auto_extension` 注册 `vec0` 虚表 | 查询全在 SQL 内完成，内存占用可控 | `sqlite-vec` 当前亦以暴力扫描为主；与 `sqlx` 0.8 + `libsqlite3-sys` 0.30.1 在 Windows MinGW 下静态绑定需对齐版本、避免符号冲突，且与复杂多表 JOIN 预过滤配合不如内存过滤灵活 | **预留为 `VectorIndex` trait 第二实现**（> 20 万张或极低内存机器再启用） |
| **方案 C：独立向量数据库（Qdrant / Milvus / FAISS）** | 外部进程或大型 C++ 绑定 | 百万～亿级 ANN 检索 | 违背单机轻量桌面软件定位，运维/打包/杀软误报成本高 | **❌ 排除** |

### 5.2 10 万张照片量级容量与延迟精确估算

基准假设：**100,000 张照片**，默认模型为 **`Chinese-CLIP RN50`（1024 维**，已 L2 归一化，余弦相似度等价于向量点积）。（注：若切换为高精度备选 `SigLIP 2` 768 维，下列容量与点积计算量按 `0.75×` 折算。）

#### 1）磁盘与内存占用

| 存储精度 | 单张向量字节（1024 维） | 10 万张纯数据量 | SQLite 含页与索引开销 | 进程内存缓存占用 | 检索精度影响 |
|---|---|---|---|---|---|
| **`f32`**（Phase S2 起步可选） | 4,096 B | 409.6 MB | ~470 MB | ~410 MB | 无损（基准） |
| **`f16`**（**推荐**：1024 维默认或 Phase S4 升级） | 2,048 B | 204.8 MB | ~240 MB | ~205 MB（计算时按块转 `f32`） | Top-50 重合率 > 99.8%，肉眼无感 |
| `int8` 标量量化（可选极限压缩） | 1,024 B + 8 B scale | 103.2 MB | ~125 MB | ~104 MB | Top-50 重合率 ~97–98% |

> 对比参考：当前 919 张照片库，`f32` 仅占 **3.76 MB**（`f16` 仅 **1.88 MB**）；10,000 张库 `f32` 占 **41.0 MB**（`f16` 占 **20.5 MB**）。

#### 2）10 万张查询延迟估算

- **纯结构化查询**（如「2025年8月在深圳拍的照片」）：仅走 SQLite 索引（`idx_photos_taken_at` + `photo_tags` / `geocode_cache`），耗时 **< 5 ms**。
- **结构化 + 语义组合查询**（如「去年冬天在东京的夜景」）：
  - SQL 预过滤先将 10 万张缩小到候选子集（假设 500–2,000 张）；
  - 文本编码 1 次（RN50 3 层 RBT3）：`10–25 ms`；
  - 对 2,000 条 1024 维向量算点积：`2,000 × 1,024 ≈ 2.05M` 次乘加，耗时 **< 1 ms**；
  - 端到端：**~15–35 ms**。
- **全库无结构化条件的纯语义查询**（如「火锅」扫全库 10 万张）：
  - 文本编码 1 次（RN50 3 层 RBT3）：`10–25 ms`；
  - 10 万 × 1024 维点积总计算量 = `102.4M` 乘加（Memory-Bandwidth Bound：按 `f16` 顺序扫描 205 MB / 25 GB/s ≈ **8.2 ms** 理论下限；若用 `f32` 扫描 410 MB 下限 ≈ 16.4 ms）；
  - Rust `--release`（仓库 `Cargo.toml:66-68` 已开启 `lto = true`、`codegen-units = 1`）4 线程分块并行（每块 25,000 条）实测预期：`f16` **18–40 ms**（`f32` 25–55 ms）；
  - FTS5 兜底查询 + Top-200 照片摘要拉取：`3–10 ms`；
  - **端到端总延迟：`f16` ~35–75 ms / `f32` ~45–90 ms**（完全满足交互式搜索 < 200 ms 体验红线）。
- **冷启动加载向量缓存耗时**：首次触发语义搜索时顺序 `SELECT photo_id, embedding FROM photo_embeddings WHERE model_id = ?` 读 205 MB（`f16`）~ 410 MB（`f32`）SQLite 顺序页，SSD 上约 **200–700 ms**（仅首次搜索一次，之后常驻内存并随新图增量更新，超过 10 分钟无搜索可按配置释放）。

### 5.3 FTS5 关键词兜底设计

- **必要性**：语义模型擅长「猫」「火锅」「海边日落」，但**不擅长**精确文件名（`IMG_20250815_1234`）、相机型号（`EOS R5`）、用户私有专有标签（`2025年会`、`项目A验收`）。FTS5 与语义检索天然互补。
- **中文分词零依赖方案**：采用 SQLite FTS5 内置的 **`trigram` 分词器**（SQLite 3.34+ 原生内置；`libsqlite3-sys 0.30.1` 打包的 SQLite 3.46+ 支持），对任意 ≥ 3 字符的中文/英文子串直接命中索引；对 1–2 字短中文词（如「猫」「深圳」），同时结合 `tags.name LIKE '%词%'` / `people.name` / `geocode_cache` 精确查表，彻底省去第三方中文 C 分词插件。
- **FTS5 编译选项兜底**：虽然 `sqlx 0.8.6` 的 bundled `libsqlite3-sys` 默认编译 FTS5，但启动时仍需执行 `PRAGMA compile_options` 自检 `ENABLE_FTS5`；若某构建环境缺失，则自动回退到 `LIKE` 子串检索，绝不导致应用启动崩溃。

### 5.4 混合召回与重排策略（附可追溯解释）

执行顺序如下：

1. **阶段 1：硬条件过滤（Hard Filter）**
   - 根据用户确认的结构化条件（`date_range`、`places`、`person_ids`、`min_faces`、`tag_ids`、`is_favorite`、`camera`）在 SQLite 中求出候选 `candidate_ids: Option<HashSet<i64>>`。
   - 若没有任何硬条件，则 `candidate_ids = None`（全库参与）。
   - 若有硬条件且 `candidate_ids` 为空，立即返回空结果 + **逐条件计数诊断**（见第七节空结果提示），跳过向量推理。

2. **阶段 2：多路召回（仅当 `semantic_text` 非空时触发）**
   - **A 路（精确元数据/FTS5 召回）**：命中 `tags.name`、`people.name`、`geocode_cache`、`photos.file_name`、`photos.camera_model`，给出基础分 `lexical_score ∈ (0, 1]`。
   - **B 路（语义向量召回）**：调用 `SemanticEncoder::encode_text(semantic_text)` 得单位向量 `q`，在 `candidate_ids`（或全库）中计算余弦相似度 `cos_sim`，过滤低于阈值 `min_sim`（Chinese-CLIP RN50 初始建议 `0.22`，后续在真实库标定，可由 `user_settings` 覆盖）的结果，取 Top-K（默认 `K = 500`）。

3. **阶段 3：融合重排（Hybrid Scoring）**
   - 若无 `semantic_text`（纯结构化）：直接按 `taken_at DESC, id DESC` 排序，输出全部匹配结果（分页）。
   - 若有 `semantic_text`：
     - 归一化语义分：`norm_sem = clamp((cos_sim - min_sim) / (high_sim - min_sim), 0.0, 1.0)`（`high_sim` 默认 `0.38`）；
     - 综合分：`final_score = 0.72 * norm_sem + 0.28 * lexical_score + bonus_exact_tag`（精确命中手打标签时 `+0.25`，保证用户手打的「猫」标签必排前列）；
     - 同时为每条命中生成可追溯结构 `match_reasons: Vec<MatchReason>`（例如 `DateMatch`, `PlaceMatch("深圳市·福田区")`, `PersonMatch("林小雨")`, `TagMatch("美食")`, `SemanticMatch { score: 0.31, model_id: "cn-clip-rn50-v1" }`），前端可悬停或点击 `InfoPanel` 查看「为什么搜出这张图」。

---

## 六、数据模型与迁移草案（`0006_search.sql`）

紧接仓库现有 `0005_faces.sql`，新增 **`src-tauri/migrations/0006_search.sql`**。核心设计原则：
- 严格遵循现有 `ON DELETE CASCADE` 外键约束，删照片/删人物自动清理索引，不留孤儿记录；
- 所有语义向量均携带 `model_id` 与 `model_version`，**更换模型或升级版本时绝不把不同空间的向量混算**（吸取向量空间不能混算的经验教训）；
- `semantic_scans` 复用 `face_scans` 的状态表设计，天然支持「已索引 / 待索引 / 失败 / 重试次数」与断点续跑。

```sql
-- Time Reel schema v6: 智能搜索（语义向量、后台索引状态、人物称谓别名、全文检索）
--
-- 设计原则：
-- 1. 与现有 photos / tags / people / geocode_cache 松耦合关联，删除照片自动级联清理；
-- 2. photo_embeddings 以 (photo_id, model_id) 为主键，预留多模型共存与平滑切换能力；
-- 3. semantic_scans 记录每张照片的索引状态（ok / failed / skipped），支持断点续跑与失败隔离；
-- 4. person_aliases 把口语称谓（如「老婆」「妈妈」）显式映射到 people.id。

-- 1. 照片语义向量表（预留语义向量检索接口的持久化层）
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

-- 2. 语义索引状态表（精确区分：未在表内=待索引；ok=已索引；failed=失败；skipped=不支持/跳过）
CREATE TABLE IF NOT EXISTS semantic_scans (
  photo_id      INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
  model_id      TEXT    NOT NULL,
  model_version INTEGER NOT NULL,
  status        TEXT    NOT NULL,                 -- 'ok' | 'failed' | 'skipped'
  error         TEXT,                             -- 失败原因（便于排障与可追溯）
  retry_count   INTEGER NOT NULL DEFAULT 0,       -- 连续失败次数，超过上限后不再自动重试
  input_source  TEXT,                             -- 'thumb' | 'preview' | 'original'（可追溯）
  indexed_at    INTEGER NOT NULL,
  PRIMARY KEY (photo_id, model_id)
);
CREATE INDEX IF NOT EXISTS idx_semantic_scans_status
  ON semantic_scans(model_id, model_version, status);

-- 3. 人物称谓别名表（支持「老婆」「爸爸」「小宝」等口语称谓直接映射 people）
CREATE TABLE IF NOT EXISTS person_aliases (
  alias      TEXT    PRIMARY KEY,                 -- 规范化后的称谓（去首尾空白、小写）
  person_id  INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
  is_self    INTEGER NOT NULL DEFAULT 0,          -- 1 表示「我/本人」，用于「和我老婆的合照」
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_person_aliases_person ON person_aliases(person_id);

-- 4. 最近搜索历史（轻量本地记录，最多保留最近 50 条）
CREATE TABLE IF NOT EXISTS search_history (
  id         INTEGER PRIMARY KEY,
  raw_query  TEXT    NOT NULL UNIQUE,
  used_count INTEGER NOT NULL DEFAULT 1,
  last_used  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_search_history_last_used ON search_history(last_used DESC);

-- 5. FTS5 关键词全文检索表（使用内置 trigram 分词器支持中文子串检索）
-- 注：若某些极简环境未编入 FTS5，由 Rust 启动迁移守卫跳过此表并回退 LIKE 查询。
CREATE VIRTUAL TABLE IF NOT EXISTS photos_fts USING fts5(
  photo_id UNINDEXED,
  file_name,
  location_text,
  people_text,
  tags_text,
  camera_text,
  tokenize = 'trigram'
);
```

### 与既有表的联动关系

| 既有表 | 联动方式 | 说明 |
|---|---|---|
| `photos` | `photo_embeddings.photo_id` / `semantic_scans.photo_id` 外键 `ON DELETE CASCADE`；结构化查询直接读 `taken_at`、`camera_*`、`gps_*`、`decode_status` | **不改动 `photos` 现有字段**，零破坏存量读写 |
| `tags` & `photo_tags` | 结构化地点（`地点:*`）、年份/月份（`年份:YYYY`/`YYYY-MM`）、人物（`人物:*`）、用户手打标签（`custom`）与 `photos_fts.tags_text` 同步 | 复用既有标签体系；标签增删改后调用 `sync_photo_fts(pool, photo_ids)` 增量刷新 |
| `geocode_cache` | 地点解析词典直接读取 `country`/`state`/`city`/`district`/`label`；同时用于填充 `photos_fts.location_text` | 使「搜『广东』能命中『深圳市·福田区』」成为可能（`geocode_cache.state` 已存省级信息！） |
| `people` & `faces` | `person_aliases.person_id` 关联 `people.id`；「合照」条件查询 `faces` 表的 `COUNT(*) >= 2` 与人物交集 | 不修改人脸检测/聚类逻辑，完全兼容未来 `buffalo_l` 换模型 |
| `user_settings` | 存储搜索配置键：`search_active_model_id`、`search_semantic_enabled`、`search_min_similarity`、`search_auto_index_on_import` | 复用既有 `db::get_setting` / `set_setting` |

### 待索引照片判定 SQL（断点续跑核心）

```sql
SELECT p.id, p.file_path, p.file_name, p.thumb_path, p.preview_path, p.orientation
FROM photos p
WHERE p.decode_status = 'ok'
  AND NOT EXISTS (
    SELECT 1 FROM semantic_scans s
    WHERE s.photo_id = p.id
      AND s.model_id = ?1
      AND s.model_version = ?2
      AND (s.status IN ('ok', 'skipped') OR s.retry_count >= 3)
  )
ORDER BY p.taken_at DESC, p.id DESC;
```
> 注意排序为 `taken_at DESC`（优先索引最新照片，让用户打开软件不久就能先搜到近期记忆，而不是从 10 年前的老图开始等）。

---

## 七、后台索引管线设计

完全复用 `src-tauri/src/face_scan.rs` 已验证稳定的并发与故障隔离架构，并修复同类模型缓存隐患。

### 7.1 核心机制与复用映射

| 环节 | 复用参考（`face_scan.rs`） | 语义索引管线（`search_index.rs`）设计 |
|---|---|---|
| **互斥与取消** | `FaceScanCoordinator`（`face_scan.rs:80-137`） | `SemanticIndexCoordinator`：`running: AtomicBool` + `cancel: AtomicBool` + `progress: Mutex<SemanticIndexProgress>` + 共享向量缓存句柄 `Arc<RwLock<MemoryVectorIndex>>`；在 `main.rs` 通过 `app.manage(...)` 注册 |
| **模型下载与版本隔离** | `ensure_models`（`face_scan.rs:168-284`） | 落盘到 `%APPDATA%\com.timereel.app\models\search\<model_id>\`（按模型 ID 分目录彻底避免旧权重串用）；**启动校验已存在文件的精确字节数（及可选 BLAKE3）**，损坏自动重下；支持 `TIME_REEL_SEARCH_MODEL_DIR` 覆盖与手动放置指引 |
| **图像输入策略（关键加速点）** | `load_rgb` 优先 `preview_path`（长边 2048px，`scanner.rs:22`） | **仍坚持优先读 `thumb_path`（长边 640px JPEG、质量 90、已做 EXIF 方向校正，`scanner.rs:21,23`）** → 缺失回退 `preview_path`（2048px）→ 最后回退原图。**不改为读 `preview_path` 的理由**：① 视觉模型输入仅为 `224×224`，640px 缩略图（4:3 约 `640×480`）相对输入已有 2.1–2.8× 边长余量，下采样信息充足（不同于人脸检测需要 2048px 识别远景小脸）；② `preview_path`（2048px）像素数是 640px 的 **~10.24 倍**，解码与缩放开销高约一个量级且加重磁盘 I/O，而对 `224×224` 语义特征几乎零增益；③ 下采样滤镜建议采用 `FilterType::Triangle`（双线性），兼顾 `224×224` 特征保真与纯 Rust CPU 吞吐 |
| **多线程推理与隔离** | `JoinSet::spawn_blocking`（核数一半 `1..=4` 线程）+ `catch_unwind`（`face_scan.rs:153-165,488-502`） | 相同并发策略，默认 `(cpus / 2).clamp(1, 4)`，可用 `TIME_REEL_SEARCH_WORKERS` 覆盖；单张推理外包 `catch_unwind`，单图失败仅写 `semantic_scans(status='failed', retry_count=retry_count+1)`，绝不中断整批任务 |
| **增量热更新与断点续跑** | 逐张落库（`face_scan.rs:518`） | 每 16 张或每 500 ms 批量事务写入 `photo_embeddings` + `semantic_scans`（减少 SQLite WAL 写锁争用），并同步把新向量写入内存 `MemoryVectorIndex`，**边索引边可搜**；取消/退出后下次启动只跑未完成部分 |
| **事件通知** | `faces://progress` / `faces://complete`（`commands.rs:1354,1359`） | 新增 `search://index-progress` 与 `search://index-complete` 事件；新照片导入/重扫完成后，若用户开启了「自动语义索引」且模型已就绪，自动在后台增量补齐新导入照片 |

### 7.2 首次建库耗时估算（基于 640px 缩略图 + 4 核 CPU 并行）

| 照片库规模 | 预处理与解码（640px / 4 线程） | Chinese-CLIP `RN50`（INT8 / 4 线程，默认） | Chinese-CLIP `RN50`（FP32 / 4 线程） | Google SigLIP 2（FP32 / 4 线程，高精度备选） |
|---|---|---|---|---|
| **919 张（当前生产库）** | ~6–10 秒 | **~20–35 秒** | ~35–55 秒 | ~60–110 秒 |
| **10,000 张** | ~1–1.7 分钟 | **~3–5.5 分钟** | ~5.5–9.5 分钟 | ~11–20 分钟 |
| **100,000 张** | ~10–17 分钟 | **~30–55 分钟** | ~55–95 分钟 | ~110–195 分钟 |

> **估算依据**：
> 1. **解码与预处理基线（640px）**：`thumb_path` 真实尺寸为长边 640px JPEG（`scanner.rs:21-23`，4:3 约 `640×480` ≈ 30.7 万像素）。按 Windows NTFS + Rust `image 0.25` 单核完成「文件读取 + JPEG 解码 + 下采样至 `224×224` + RGB 归一化」约 **15–28 ms/张**（`Triangle` 滤镜偏下限、`CatmullRom`/`Lanczos3` 偏上限）、4 线程有效并行加速比 ~3× 计算，预处理等效约 **6–10 ms/张**。
> 2. **模型推理与总耗时**：各模型推理单核耗时沿用 4.1 节假设（`RN50` INT8 35–70 ms/张、FP32 80–140 ms/张；`SigLIP 2` FP32 180–320 ms/张），按 4 线程 ~3× 并行折算后与单图预处理串行叠加（`RN50` INT8 合计 ~18–33 ms/张、FP32 ~33–57 ms/张；`SigLIP 2` FP32 ~66–117 ms/张）。不含首次下载模型时间，精确基线以 Phase S2.0 Windows 构建机实测为准。
> 3. **体验保障**：后台索引按拍摄时间倒序执行，用户在启动 1 分钟后即可搜到最近数年的照片；支持随时暂停/恢复，且不阻塞导入、浏览、打标、人脸扫描。

### 7.3 失败降级矩阵（硬约束保障）

| 故障场景 | 系统行为 | 对照片管理与搜索的影响 |
|---|---|---|
| 未下载语义模型 / 离线无法下载 | 跳过语义通道，展示「下载语义模型以开启画面内容搜索」轻量引导 | 结构化搜索（时间/地点/人物/标签）与 FTS5 搜索 100% 可用；照片管理零影响 |
| 模型文件损坏 / BLAKE3 校验不通过 | 拒绝加载、删除 `.part` 或提示重新下载，写入日志 | 同上，不崩溃 |
| `tract-onnx` 加载失败或单图推理 panic | `catch_unwind` 捕获，记 `semantic_scans.status = 'failed'` 与 `error` | 其余照片继续索引；已索引照片正常可搜 |
| HEIC 原图无缩略图且系统缺解码器 | 标记 `status = 'skipped'`（待 HEIC 恢复后再补索引） | 不阻塞其他格式照片 |
| SQLite 环境无 FTS5 模块 | 启动自检降级为 `LIKE` 查询 | 搜索稍慢但功能完整，不报错 |

---

## 八、UI 与交互设计

### 8.1 顶栏搜索框（`src/components/TopBar.tsx`）

替换 `TopBar.tsx:41-47` 的 `disabled` 输入框：
- 占位符改为：`搜索记忆：如「2025年8月 深圳 猫」「和老婆的合照」…（Ctrl+K）`；
- 全局快捷键 `Ctrl+K`（macOS `⌘+K`）或 `/` 聚焦输入框，`Esc` 收起下拉或清空；
- **聚焦/输入时的轻量联想下拉**（零 AI 推理，< 5 ms）：
  - 最近搜索记录（来自 `search_history`）；
  - 本库高频人物 / 地点 / 标签快速点选插入；
  - 输入自然语言时，实时预览将被识别的槽位标签（如 `[时间: 2025-08]` `[地点: 深圳]`），回车提交跳转到新路由 `/search`（保留 `ShellLayout` 侧栏与顶栏）。

### 8.2 搜索结果页（`src/pages/SearchPage.tsx`）

沿用时光映卷暗色胶片美学（`ink-navy` / `gold` / `moon`），核心区域自上而下分为 4 块：

1. **可编辑查询解析栏（Structured Filter Chips Bar）**：
   - 将解析出的条件渲染为独立可交互芯片，用户**无需重写自然语言**即可微调：
     - `◷ 2025年8月 ×`（点击弹出月份/自定义起止日期选择器）
     - `◇ 深圳市 ×`（点击弹出库内地点多选列表）
     - `◌ 林小雨（老婆）×`（点击弹出人物选择器，支持勾选「仅看合照（≥2人）」）
     - `✦ 视觉内容：猫 ×`（点击可直接编辑语义词或关闭视觉检索）
     - `★ 仅收藏` / `+ 添加筛选`（补充标签、横竖向、相机）
   - 若命中未绑定亲属称谓（如「老婆」），展示醒目金色提示芯片：`◌ 指定「老婆」对应哪位人物？`，点击选择 `people` 后立即写入 `person_aliases` 并自动重跑搜索。

2. **结果工具栏**：
   - 左侧：命中计数（如「找到 38 张记忆 · 耗时 42 ms」）+ 语义索引进度微徽章（若索引未满 100%，显示「语义索引 64% · 继续索引中」）；
   - 右侧：
     - **视图切换分段按钮**：**网格模式**（默认） | **时间轴模式**（**无胶片模式**）；
     - **排序切换**：有语义词时默认「相关度优先」，支持切换「拍摄时间倒序 / 正序」；纯结构化时默认「拍摄时间倒序」。

3. **主结果区（复用现有组件）**：
   - **网格模式**：复用 `PhotoGrid`（`grouped={false}`），完整继承批量选择、右键菜单、批量打标、收藏、移动/复制/移入回收站能力；语义命中卡片右上角可选展示低饱和度相关度徽标（仅在开启「显示匹配详情」或悬停时显示，不破坏画面观感）；
   - **时间轴模式**：复用 `PhotoGrid`（`grouped={true}`）或复刻 `TimelinePage` 的「左侧年月快速目录 + 右侧按月分组网格」（复用 `src/utils/timeline.ts` 的 `groupPhotosByMonth` 与 `groupTimelineByYear`）；
   - **单选与全屏**：单选任意照片联动右侧 `InfoPanel`（新增「搜索命中依据」折叠卡，展示匹配的时间/地点/人物/标签/语义分值与模型版本，满足**可追溯**）；双击进入 `/player/:id`（通过 `location.state.photoIds` 传入当前搜索结果 ID 列表，使全屏播放器的左右键在搜索结果集内翻页）。

4. **空结果与降级提示**：
   - **逐条件诊断**：当组合条件返回 0 张时，后端附带每个单项条件的独立命中数（`facet_counts`），前端直接展示可读原因与一键放宽按钮：
     > 未找到同时满足全部条件的照片（`2025年8月` 有 42 张 · `地点: 东京` 有 0 张）  
     > `[移除「地点: 东京」重试]` `[改用视觉语义搜索「东京」]`
   - **语义通道未就绪提示**：若用户搜了「猫」但尚未下载语义模型，页面仍显示标签/文件名命中结果，并在顶部给出一张可关闭的引导卡：「开启本地画面内容搜索（需下载约 85–310 MB 开源中文视觉模型，全程本地运行，不上传任何照片）→ `[立即启用]`」。

---

## 九、前后端接口契约（Tauri Commands 草案）

新增注册于 `src-tauri/src/main.rs` 与 `src/services/api.ts`：

```rust
// 1. 解析自然语言（轻量同步/本地查词典，供实时预览与芯片初始化）
#[tauri::command]
async fn parse_search_query(
    query: String,
    state: State<'_, AppState>,
) -> Result<ParsedSearchQuery, String>;

// 2. 执行搜索（同时接受原始 query 或用户编辑后的结构化 filters）
#[tauri::command]
async fn search_photos(
    req: SearchRequest,
    state: State<'_, AppState>,
    index: State<'_, Arc<SemanticIndexCoordinator>>,
) -> Result<SearchResponse, String>;

// 3. 语义索引管理（镜像 face_scan 命令设计）
#[tauri::command]
async fn get_search_index_status(...) -> Result<SearchIndexStatus, String>;
#[tauri::command]
async fn start_search_index(...) -> Result<bool, String>;
#[tauri::command]
async fn cancel_search_index(...) -> Result<(), String>;

// 4. 人物称谓别名管理与搜索历史
#[tauri::command]
async fn list_person_aliases(...) -> Result<Vec<PersonAlias>, String>;
#[tauri::command]
async fn upsert_person_alias(alias: String, person_id: i64, is_self: bool, ...) -> Result<(), String>;
#[tauri::command]
async fn delete_person_alias(alias: String, ...) -> Result<(), String>;
#[tauri::command]
async fn list_search_history(limit: i64, ...) -> Result<Vec<String>, String>;
```

核心返回结构 `SearchResponse`：
- `parsed: ParsedSearchQuery`（结构化槽位 + `semantic_text` + `unresolved_aliases` + `spans`）
- `items: Vec<SearchHit>`（内含 `photo: PhotoSummary`、`score: f32`、`match_reasons: Vec<MatchReason>`）
- `total: usize`、`elapsed_ms: u64`
- `semantic_status: SemanticQueryStatus`（`used` / `partial_indexed { indexed, total }` / `model_missing` / `disabled` / `error(String)`）
- `relax_hints: Vec<RelaxHint>`（空结果时的单条件放宽建议）

---

## 十、分阶段实施计划

严格遵循**「先通结构化（零模型依赖）→ 再做模型冒烟门禁与语义搜图 → 再增强自然语言与可追溯 → 最后做 10 万级调优」**节奏，每阶段独立可交付、可验证。

### Phase S1：结构化搜索 + FTS5 + 规则解析器 + 搜索 UI（零 AI 模型依赖）

- **做什么**：
  1. 新增 `src-tauri/migrations/0006_search.sql`（含 `photo_embeddings`、`semantic_scans`、`person_aliases`、`search_history`、`photos_fts`，即提前把向量表接口就位）；
  2. 实现 `src-tauri/src/search/parser.rs`（`QueryParser` trait + `RuleQueryParser`，覆盖时间/地点/人物/属性/标签/残余词）；
  3. 实现 `src-tauri/src/search/engine.rs`（结构化 SQL 组合查询 + `photos_fts` trigram 兜底 + 同步触发 + 空结果逐条件诊断）；
  4. 启用 `src/components/TopBar.tsx` 搜索框，新增 `src/pages/SearchPage.tsx`（可编辑筛选芯片、网格模式 + 时间轴模式切换、空结果放宽、点击进 `PlayerPage`）。
- **可执行验收标准**：
  - 前端：`npm run build:web` 退出码 0；`npx vitest run` 全部通过（新增搜索筛选芯片编辑、时间轴分组与排序纯函数单测）；
  - Rust（Windows 构建机）：`cargo test search::` 全部通过，至少覆盖 15 组中文自然语言解析单测（「2025年8月在深圳」「去年冬天」「横向 佳能」「未命名地点降级」等）与内存 SQLite 组合查询单测；
  - 实机可观察现象：在 919 张真实库中输入「2026年 深圳」「香港」「佳能」可在 `< 20 ms` 内返回准确照片；可自由删改顶部筛选芯片并在「网格 / 时间轴」视图间无缝切换。
- **风险与缓解**：
  - 风险：Windows MinGW 环境下 `libsqlite3-sys` 是否有 FTS5？缓解：Phase S1 第一条单测直接断言 `PRAGMA compile_options` 包含 `ENABLE_FTS5`，并同步实现无 FTS5 时的 `LIKE` 自动降级路径。

### Phase S2：语义索引引擎与图文搜图上线（含 S2.0 冒烟门禁）

- **做什么**：
  - **S2.0 前置冒烟验证（1 天，决定模型导出形态）**：
    - 导出默认首选 **`OFA-Sys/Chinese-CLIP RN50`** 静态 shape ONNX（FP32 + INT8），在 Windows 构建机跑纯 Rust `tract-onnx 0.23` 冒烟单测，实测算子兼容性（含 `attn_pool` 与 INT8 量化算子）、与 PyTorch 余弦误差、CPU 单张耗时与内存峰值；
    - 若 `tract-onnx` 不支持 INT8 动态量化算子，拍板采用「`RN50` FP32 静态图（视觉/文本分文件按需加载，总 ~310 MB）」或「切换 `candle` 后端（并可同步评估 `SigLIP 2` 高精度备选）」。
  - **S2.1 正式落地**：
    - 实现 `SemanticEncoder` trait（含纯 Rust BERT WordPiece 分词器）与 `VectorIndex` trait（`SqliteMemoryVectorIndex`）；
    - 实现 `src-tauri/src/search/indexer.rs`（复刻 `face_scan.rs` 协调器、断点续跑、640px 缩略图优先解码、BLAKE3 模型下载校验、增量写入与内存热更新）；
    - 接入混合召回与重排（Hard Filter + 语义余弦 + FTS5 + `MatchReason`）；
    - 在「设置页」与搜索结果页加入语义索引状态卡片、下载/启动/取消按钮、实时进度条。
- **可执行验收标准**：
  - Windows 构建机：`cargo test search::encoder_smoke -- --nocapture` 通过，输出真实单张图像编码耗时、单次文本编码耗时及与参考向量误差 `< 1e-3`；
  - Windows 构建机：`cargo test search::index_resume` 验证「索引一半取消 → 重启续跑不重复计算 → 损坏图片记 failed 不影响其余图片」；
  - 真实库（919 张）E2E：索引完成后，搜索「猫」「火锅」「海边日落」「夜景」Top-10 人工抽检相关性高；搜索「2026年 在香港的夜景」同时命中时间+地点+视觉内容；删除模型文件后重启，结构化搜索与照片管理完全正常无报错。
- **风险与缓解**：
  - 风险：首次下载约 85–310 MB 模型国内网络慢或失败。缓解：内置 Hugging Face 主站 + `hf-mirror.com` 双镜像（同 `face_scan.rs:44-45`）+ 完整手动放置路径与环境变量 `TIME_REEL_SEARCH_MODEL_DIR`。

### Phase S3：自然语言体验增强与可追溯打磨（+ 可选本地 SLM 扩展口）

- **做什么**：
  1. 落地 `person_aliases` 亲属称谓管理 UI（搜索页一键绑定 + 人物页管理别名 + 指定「我/本人」），打通「和我老婆的合照」与多人物合影交集；
  2. 补齐地名简繁归一（解决 `DEVLOG.md:99` 港澳繁体标签与简体搜索互认，如搜「香港岛」命中 `香港·香港島`）与常见同义词词典（如「喵/猫咪 → 猫」「单反/相机」）；
  3. 在右侧 `InfoPanel` 增加「搜索命中溯源」面板（展示每条结构化条件命中点、视觉相似度得分、所用模型 ID 与版本号）；
  4. 新照片导入/自动分类完成后，可选触发增量语义索引与 FTS 同步；
  5. （若用户拍板启用）通过 `QueryParser` trait 接入可选本地 SLM 插件（Qwen2.5-0.5B / Qwen3-0.6B），作为「长句深度理解」可选开关，默认关闭、失败自动回退 `RuleQueryParser`。
- **可执行验收标准**：
  - 前端 + Rust 单测覆盖：「和我老婆的合照」（未绑定引导 → 绑定后精确返回双人合照）、「香港岛」命中繁体 `香港·香港島`、单选结果在 `InfoPanel` 正确显示 `match_reasons`；
  - `npm run build:web`、`npx vitest run`、`cargo test` 全绿。
- **风险与缓解**：
  - 风险：若盲目开启同义词扩展，可能误伤精确词。缓解：仅对高置信度常见称呼/地名简繁做规范化，核心视觉泛化交由 CLIP 向量空间处理。

### Phase S4：10 万张级性能压测与工程调优

- **做什么**：
  1. 将 `photo_embeddings` 存储与内存缓存升级支持 `f16`（体积和内存减半至 ~205 MB / 10 万张，按默认 `RN50` 1024 维计；若切 768 维 `SigLIP 2` 则 ~154 MB）；
  2. 内存暴力点积引入 Rayon / 线程池分块并行 + 内存对齐布局，优化缓存局部性；
  3. 闲置自动卸载策略：文本/视觉推理模型闲置 N 分钟（默认 5 分钟）后自动释放权重内存，保持日常浏览轻量化；
  4. 补充 10 万条合成向量基准测试（`cargo test --release search::bench_100k -- --ignored --nocapture`），实测冷启动加载与端到端检索 P95 延迟；若未来面向 20 万+ 超大库，落地 `SqliteVecIndex` 作为 `VectorIndex` 的第二个实现。
- **可执行验收标准**：
  - 10 万条 1024 维向量基准测试：内存占用 ≤ 260 MB（`f16`），全库点积检索 P95 ≤ 60 ms，结构化预过滤后检索 ≤ 5 ms；
  - 生产发布构建 `cargo build --release --features custom-protocol` 通过且安装包体积增量可控（模型按需下载，不打进安装包）。
- **风险与缓解**：
  - 风险：10 万张首次建库 CPU 发热。缓解：设置页提供「后台索引性能档位（省电 1 线程 / 均衡默认 / 全速）」，避免抢占用户日常操作。

---

## 十一、许可约束与汇总表

下表汇总本方案涉及的所有外部模型、可选扩展组件及与仓库现有模块的合规边界（全部附官方可核验链接）：

| 组件 / 模型 | 定位 | 许可证 | 能否自由使用 | 官方核验链接 | 备注 / 替代方案 |
|---|---|---|---|---|---|
| **OFA-Sys Chinese-CLIP (`RN50`)** | **默认首选**语义图像/中文文本模型 | 代码 **MIT** / HF 权重 **Apache 2.0** | **✅ 可以** | 代码: https://github.com/OFA-Sys/Chinese-CLIP/blob/master/MIT-LICENSE.txt<br>权重: https://huggingface.co/OFA-Sys/chinese-clip-rn50 | README frontmatter 明写 `apache-2.0`；公开发行需按 Apache 2.0 / MIT 保留版权与许可声明 |
| **Google SigLIP 2 (`siglip2-base-patch16-224`)** | **高精度备选** | **Apache 2.0** | **✅ 可以** | https://huggingface.co/google/siglip2-base-patch16-224 | 体积 ~1.5 GB（FP32），可作高配机或 `candle` 后端的对外高精度升级项 |
| **OFA-Sys Chinese-CLIP (`ViT-B-16`)**（仅自用 / 非默认） | 仅个人自用或待授权确认可选项 | 代码 **MIT**；**权重无公开许可声明** | **❌ 不可**（无明确许可） | 代码: https://github.com/OFA-Sys/Chinese-CLIP/blob/master/MIT-LICENSE.txt<br>权重: https://huggingface.co/OFA-Sys/chinese-clip-vit-base-patch16 | 2026-12-12 实测 HF API `cardData.license=null`、无 `LICENSE` 文件、README 无许可说明；按同一标准不纳入默认。替代：`Chinese-CLIP RN50` / `SigLIP 2` |
| **OpenCLIP Multilingual (`laion/CLIP-ViT-B-32-xlm-roberta-base-...`)** | 多语言备选 | **MIT** | **✅ 可以** | https://huggingface.co/laion/CLIP-ViT-B-32-xlm-roberta-base-laion5B-s13B-b90k | 文本侧偏重，作为多语言备选 |
| **Qwen2.5-0.5B-Instruct / Qwen3-0.6B** | 可选本地 SLM 查询解析（默认不引入） | **Apache 2.0** | **✅ 可以** | https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct<br>https://huggingface.co/Qwen/Qwen3-0.6B | 仅当用户决定支持复杂长句抽取时作为可选插件引入 |
| **`tract-onnx`（仓库现有 0.23.11）** | 纯 Rust ONNX 推理引擎 | **MIT / Apache 2.0** | **✅ 可以** | https://github.com/sonos/tract | 无需分发 `onnxruntime.dll` |
| **`candle`（备选纯 Rust 推理）** | 若 `tract-onnx` 无法跑通时的备选引擎 | **MIT / Apache 2.0** | **✅ 可以** | https://github.com/huggingface/candle | 纯 Rust，同样不引入 C++ DLL，且可支持 `SigLIP 2` |
| **`sqlite-vec`（备选向量扩展）** | 预留的 `VectorIndex` SQLite 扩展实现 | **MIT / Apache 2.0** | **✅ 可以** | https://github.com/asg017/sqlite-vec | 默认阶段无需引入，超大规模按需启用 |
| **Jina CLIP v2**（排除项） | 反面对比 | **CC-BY-NC-4.0** | **❌ 不可** | https://huggingface.co/jinaai/jina-clip-v2 | 替代：Chinese-CLIP RN50 / SigLIP 2 |
| **Apple MobileCLIP / MobileCLIP2**（排除项） | 反面对比 | **Apple ML Research Model License** | **❌ 不可** | https://github.com/apple/ml-mobileclip/blob/main/LICENSE_MODELS | 仅限研究且无中文；替代：Chinese-CLIP RN50 / SigLIP 2 |
| **仓库既有非商联动提示（不属本次新增）** | 地点（Nominatim 公共 API）与人物（InsightFace `buffalo_l`） | 公共 API 限非商 / 权重限非商研究 | **⚠️ 对外发版前须替换** | 见本仓库 `DEVLOG.md:69-88` | 搜索层只消费 `geocode_cache` 与 `people`/`faces` 抽象表，**未来替换离线 GeoNames 或其他人脸模型（如 AuraFace-v1 + YuNet）时，搜索功能零返工** |

---

## 十二、待确认事项（实施前需用户拍板）

> **2026-12-12 用户已拍板**：① 走路线 ①（零 LLM，规则+词典）；② 语义模型默认 `Chinese-CLIP RN50`（许可合规档位）；③ 若 S2.0 实测不及预期，按**退路 A**（纯 Rust `tract-onnx` 跑 FP32 静态图 / 降级更小配置，不引入 `onnxruntime`）。第 4 条（语义索引默认触发方式）暂未定，实施时按「手动开启一次，之后自动增量」先做，再由用户体验决定是否改成导入后弹窗引导。

1. **是否坚持零 LLM 路线（路线 ① 规则+词典 + CLIP 语义）起步，暂不引入本地小语言模型（Qwen2.5-0.5B / Qwen3-0.6B）？**（本方案强烈建议先走路线 ①，等真实使用中遇到大量规则搞不定的长句再决定是否加装 SLM 插件。）
2. **语义模型体积、精度与合规档位偏好**：
   - 确认采用 **`Chinese-CLIP RN50`** 作为默认许可合规档位（HF 权重明写 Apache 2.0，INT8 ~85 MB / FP32 ~310 MB，1024 维，`tract-onnx` 落地风险最低），还是希望优先投入评估高精度备选 **`Google SigLIP 2`**（Apache 2.0，768 维，FP32 ~1.5 GB / INT8 ~380–450 MB）？（注：`Chinese-CLIP ViT-B-16` 权重无公开许可声明，不纳入默认，仅限纯自用或取得版权方书面/仓库正式授权后再启用。）
3. **如果 Phase S2.0 实测 `tract-onnx 0.23` 跑 `Chinese-CLIP RN50` INT8 缺少量化算子或性能不及预期，优先选哪条退路**：
   - A. 继续纯 Rust `tract-onnx` 跑 `RN50` FP32 静态图（总 ~310 MB，视觉/文本分文件按需加载）；
   - B. 引入纯 Rust `candle` 跑量化/Safetensors 权重（不引 DLL，会增加编译时间与包体数 MB，但可同时解锁 `SigLIP 2` 高精度档位）；
   - C. 放宽约束引入 `ort`（ONNX Runtime，CPU/DirectML 性能最强，但 Windows 分发需附带 `onnxruntime.dll`）。
4. **首次导入新照片后，语义索引的默认策略**：默认「手动在设置/搜索页点击开启一次，之后自动增量」，还是「导入完成后静默提示用户一键下载并开启」？
