# Time Reel 开发日志

倒序记录。每条写清：**做了什么 / 为什么这么定 / 怎么验证的 / 遗留与风险**。
构建方式见 `BUILD.md`。

---

## 2026-12-13 · 导入等待动效改为可插拔（默认「胶片跑带」）

### 做了什么

- 新增 `src/components/importProgress/`：`types.ts`（统一的 `ImportVisualProps`）、`registry.tsx`（注册表 + 默认 id + 未知 id 回落）、`ImportProgress.tsx`（唯一入口）、三个实现 `FilmStripProgress` / `CaterpillarProgress` / `PlainBarProgress`
- 新增 `src/styles/import-progress.css`：纯 CSS 关键帧（齿孔滚动、显影、片门闪烁、毛毛虫蠕动/眨眼/触角），含 `prefers-reduced-motion` 兜底
- `Onboarding.tsx` 与 `SettingsPage.tsx` 的进度条改为 `<ImportProgress percent progress />`，页面不再包含任何具体动画代码
- 总数未知时（`percent === null`）胶片条不假装百分比：隐藏显影区，改成一道来回扫的片门光
- `harness.html` + `src/dev-harness.tsx`：`npm run dev` 后开 `/harness.html` 并列预览注册表里所有样式（`?unknown=1` 看未知态），不进构建产物

### 为什么这么定

- 用户明确要「后面能换」：样式收敛到一个接口 + 一张注册表，换样式只改 `DEFAULT_IMPORT_VISUAL_ID` 一行，加样式只加一个文件 + 一行注册
- 选胶片跑带做默认：金色长度 = 真实百分比（诚实进度），动画只承担「还在动」的质感；与「映卷 / Let Your Memories Roll」同源，不是外挂卡通
- 保留老细条 `plain-bar` 作为兜底，出问题能一行切回
- 不引入 Lottie/Rive（250KB～1MB 运行时）：纯 CSS 已够，零维护

### 怎么验证的

- `npx tsc --noEmit` 0 错；`npx vitest run` 16 文件 162 条全过（新增 `registry.test.ts` 4 条：默认 id 存在 / id 唯一 / 每条有 label+hint+组件 / 未知 id 回落）
- `npm run build` 通过（84 modules，CSS 49.28 kB）
- headless Chrome 渲染真实组件截图核对：显影区、齿孔、片门光、毛毛虫分节与触角、未知态扫光均正常

### 遗留

- 速率/剩余时间/停滞检测（「约剩 3 分 44 秒」、8 秒没进展换文案）还没做，`ImportVisualProps` 已留 `rate/etaSeconds/stalled` 字段占位
- 条上贴真实缩略图（每索引一张贴一格）需要 `scan://progress` 带上缩略图路径，属阶段二
- 尚未在 Windows 真机上看过实际观感（只在 headless Chrome 核对过渲染）

---

## 2026-12-12 · 按分类整理导出（复制/移动，模板目录结构）

### 做了什么

- 新增 `src-tauri/src/organize.rs`（2.1k 行）：安全传输原语（无静默覆盖复制、原子覆盖、跨盘先复制校验再删源、staged move 保留备份句柄、DB 更新失败回滚磁盘）、目标目录校验（可写探测、禁止导出到照片库内部防递归扫描）、模板渲染（`<分类>/<标签>/`、`<年>/<月>/`、自定义）与 Windows 保留名/非法字符净化、冲突三策略、预览统计、后台执行 + 取消
- `ops.rs` 原有平铺复制/移动改为复用同一套原语，不再有两套写盘逻辑
- 命令：`preview_organize_export` / `start_organize_export` / `cancel_organize_export` / `open_directory_in_explorer` + `organize://progress|complete`
- 前端 `OrganizeExportModal` 三步（配置 → 预览确认 → 进度/汇总），移动模式二次确认；入口接到智能分类（标签多选/分组全选）、地点、人物、搜索结果、首页网格五处

### 为什么这么定

- 「移动」用复制成功后再删源而不是 rename：跨盘 rename 会失败，且失败时用户会同时失去源和目标
- 禁止导出到库内：否则下次扫描把刚导出的副本又收进库，形成重复与递归
- 先预览后执行：用户能看到「多少张 / 多少冲突 / 多少跳过 / 多大」，避免几百张写一半才发现目录错了

### 怎么验证的

- `src-tauri/ops-verify`（独立 crate，不依赖 tauri）：6 passed——真实文件复制、冲突跳过/覆盖/重命名三策略、库内目录拦截与同级目录放行、跨盘移动 + DB 同步、DB 失败回滚、150 张预览上界、只读目录拒绝
- `search-verify` 14 passed；前端 build 0 + vitest 12 文件 111 条；Windows `cargo test` 59 passed / 0 failed，release 构建通过

### 遗留

- 模板目前只支持 `<分类>/<标签>/<年>/<月>` 这几类占位符，没做拖拽式目录设计器
- 导出任务与语义索引任务各自有协调器，同时跑会争 CPU（未做统一调度）

---

## 2026-12-12 · 智能搜索 S2.1/S2.2：语义索引与文字搜图上线（RN50 FP16 随包，纯 Rust 推理）

### 做了什么

- `src-tauri/src/search/`：`encoder.rs`（`tract-onnx 0.23` 双塔推理 + 纯 Rust WordPiece，复用冒烟实现，`tools/clip-smoke` 里那份重复代码已抽走）、`model_store.rs`（模型解析：`TIME_REEL_SEARCH_MODEL_DIR` → `<exe同目录>/models/` → `$RESOURCE/models/` → `%APPDATA%\...\models\search\cn-clip-rn50\`，逐文件校验字节数 + BLAKE3）、`indexer.rs`（`SemanticIndexCoordinator`：并发 `(cpus/2).clamp(1,4)`、`catch_unwind` 单图隔离、优先 640px `thumb_path`、HEIC 解不出记 `skipped`、断点续跑、批量事务落库 + 内存热更新）、`vector_index.rs`（内存 f16 缓存 + 余弦 Top-K）
- 向量写入 S1 建好的 `photo_embeddings`，按 `(model_id='cn-clip-rn50', model_version)` 严格隔离
- 检索：结构化预过滤收窄候选集 → 候选集内算余弦 → 融合打分 + `MatchReason::Semantic`；阈值策略改为 **Top-K 150 + 相对容差 Δ=0.035 + 绝对底线 0.25**，结构化条件已收窄到 ≤40 张时不截断，全部低于底线或 `best<0.465` 时降级为「最接近的 20 张 + 低置信度」
- UI：设置页/搜索页语义索引状态卡（未启用/索引中 done-total/暂停/取消/重建）、卡片角标改为 **高匹配 / 中匹配 / 弱相关 / 最接近 #n**（不再显示会误导的「画面 43%」），InfoPanel 保留原始余弦供排障
- 分发：FP16 权重存储版双塔（视觉 73.10 MiB + 文本 73.85 MiB）随便携包放 `发布-Windows/models/`，词表 109 KB 内嵌二进制

### 为什么这么定

- **单一阈值实测两头失灵**（`docs/search-s2-calibration.md`）：300 张跨相册真实缩略图上，15 条查询 p50 分布 0.3996–0.4792，「猫」p50 0.4130 → `>=0.44` 返回 0 张；「人像」p50 0.4792 → 放行 274 张（占 91%）。这是 CLIP 锥效应 + 查询基线漂移，不能用一个绝对数
- 相对 margin 自适应：花 3 张、日落 17、海边日落 19、海边 31、城市 35、人像 77、夜景 86，全部命中真实题材
- INT8 实测不提速（tract 支持量化算子但 138–154 ms 与 FP32 持平）且精度崩（per-tensor 视觉余弦 0.70），故用 FP16 存储 + FP32 计算

### 怎么验证的

- Linux 独立 crate `search-verify`：**15 passed**（含 300 张真实模型标定回归，16.5 s；编码器 FP16 vs FP32 视觉余弦 0.999995、文本 1.000000；取消→续跑不重算、单图 panic 隔离、`model_version` 隔离、模型缺失/损坏降级）
- 前端：`build:web` 退出码 0，`vitest` **11 文件 105 条**通过
- Windows 真实 crate：`cargo test` **59 passed / 0 failed**，release 构建通过
- 300 张集真实检索抽查：日落/海边/夜景/城市/人像/美食/花 Top-3 全是真实对应题材；库中确实没有猫/狗/键盘照片，故这三类正确触发低置信度降级（不谎称高匹配）

### 遗留与风险

- 库中缺失的主体偶尔越过 0.465 门槛被标「中匹配」（如「宇宙飞船」best 0.4735 命中星空穹顶、「恐龙化石」best 0.4820 命中铜虎符）——CLIP 固有局限，后续可加 z-score 门槛（花那张 z=+5.11 说明可区分）
- 语义索引默认需用户手点一次（919 张约 45 秒–2 分钟），未做「导入后自动索引」
- 阈值常量是按用户这批库标的，换库（大量美食/宠物照）后应重标

---

## 2026-12-12 · 智能搜索 S2.0 冒烟门禁：`tract-onnx 0.23` 跑通 Chinese-CLIP RN50

### 做了什么

- 在仓库外 `/home/nan/agent-handoff/fixtures/clip/` 拉取官方 Apache-2.0 权重 `OFA-Sys/chinese-clip-rn50`（`clip_cn_rn50.pt`，294.03 MiB，sha256 `b196ee3e...`），编写可复现导出脚本 `tools/clip-smoke/scripts/export_and_ref.py`，实测导出 opset 11–14 静态双塔 ONNX（视觉 `[1,3,224,224]`、文本 `[1,52]`）及 FP16 权重存储、INT8 QDQ（per-tensor / per-channel）、INT8 Dynamic 变体
- 新建独立 Rust 冒烟 crate `tools/clip-smoke/`（锁定 `tract-onnx = "=0.23.11"`，零 tauri / 零 C++ DLL 依赖），内置纯 Rust 中文 BERT WordPiece 分词器与 `image` CatmullRom 预处理，对 24 张真实照片缓存图与 3 条中文查询（「猫」「火锅」「海边日落」）完成实测并与 PyTorch 参考向量逐项对账
- 产出完整门禁报告：[docs/search-s2-smoke.md](docs/search-s2-smoke.md)

### 为什么这么定

- **门禁判定通过**：纯 Rust `tract-onnx 0.23.11` 完整支持 opset 14 的 `OFA-Sys/Chinese-CLIP RN50` 双塔静态图，**无需引入 `onnxruntime` / `ort` / `candle`**
- 视觉塔在 PyTorch 2.14 下 opset 11–13 因 `AttentionPool2d` 调用 `aten::scaled_dot_product_attention` 无法导出，**opset 14 零修改一次导出成功**（183 节点）；文本塔 opset 11–14 均可用
- 实测证伪「INT8 在 tract 上又快又小」假设：`tract-onnx 0.23.11` 虽兼容 `DequantizeLinear` / `DynamicQuantizeLinear+MatMulInteger`，但 INT8 推理速度与 FP32 持平甚至更慢（图像 139–155 ms、文本 26–41 ms），且视觉精度掉到 0.735（per-tensor）~ 0.985（per-channel）；而 **FP32 静态图**（293.7 MiB）与 **FP16 权重存储 + Gather 后置 Cast**（147.0 MiB）均达到近乎零损精度

### 怎么验证的

- `tools/clip-smoke/target/release/clip-smoke` 实测（Ubuntu i7-12700H）：
  - **FP32 opset 14**：加载 213.5 ms（视）+ 135.3 ms（文）；24/24 张图全绿，单图推理中位 141.2 ms（最大 150.4 ms），4 线程并行全链路 **21.54 张/秒（46.4 ms/张）**；3 条文本中位 **19.9 ms**；同输入张量 vs PyTorch 图像/文本余弦全部 **`1.000000`**（max_abs_diff ≤ `3e-6`），纯 Rust 端到端图像余弦最小 `0.999773`、均值 `0.999916`；双塔 VmHWM 502.7 MiB（单视觉塔 337.9 MiB / 4 线程 396.5 MiB）
  - **FP16 权重存储（Gather 后置 Cast）**：双塔总仅 147.0 MiB，双塔 VmHWM 295.2 MiB（单文本塔 164.1 MiB），同张量图像余弦 `0.999994–0.999996`、文本 `1.000000`，单图 154.5 ms / 文本 27.1 ms
  - 640px 缩略图（`_t2.jpg`）预处理仅 3.1–5.4 ms（vs 2048px 预览图 30–40 ms），与 2048px 向量余弦均值 `0.998795`
  - 建库耗时外推（4 线程 FP32）：919 张 ~45 秒、1 万张 ~8.2 分钟、10 万张 ~1.36 小时

### 遗留与风险

- 本轮仅做 S2.0 门禁验证，未动 `src-tauri/Cargo.toml` 与正式搜索业务代码
- 进入 S2.1 前需确认分发档位：采用标准 **FP32 静态图**（294 MiB，4 线程建库最快且并发内存更低）还是 **FP16 权重存储**（147 MiB，首次下载与单文本塔常驻内存减半）；此外导出后的 ONNX 文件需确定国内可访问的托管分发地址与 BLAKE3 校验清单

---

## 2026-12-12 · 智能搜索 S1：结构化搜索上线（零模型依赖）

### 做了什么

- 迁移 `0006_search.sql`：`photo_embeddings`（Phase S2 才写向量）、`semantic_scans`、`person_aliases`、`search_history`，全部 `IF NOT EXISTS` 幂等、外键 `ON DELETE CASCADE`
- `src-tauri/src/search/`：`QueryParser` trait + `RuleQueryParser`（时间含相对时间/季节、地点用 `geocode_cache`+`地点:*` 动态词典、人物用 `people`+`person_aliases`、相机/方向/收藏/标签、残余词）、`SearchEngine`（SQL 组合 + FTS5 trigram + 空结果逐条件诊断）、`fts.rs`（启动时按 `PRAGMA compile_options` 决定建不建 `photos_fts`，无 FTS5 自动降级 LIKE）
- 前端：顶栏搜索框启用（`Ctrl+K` / `/` 聚焦、实时槽位预览、联想下拉），新增 `/search` 页（可删改的筛选芯片、未绑定称谓一键绑定、网格↔时间轴切换、点进全屏）
- 增量同步：打标签/删标签/改名、回收站删除、自动分类合并后都刷新 FTS；搜索历史只保留最近 50 条

### 为什么这么定

- 查询理解走规则+本库词典（用户拍板路线①）：地名/人物/标签的真实全集就在库里，比通用小模型准、零幻觉、<1ms；长句交给后续 CLIP 语义通道
- 地名匹配走 `geocode_cache.state/city/district` 展开，所以搜「广东」能命中「深圳市·南山区」的照片；繁简归一让搜「澳门」命中 `地点:澳門`

### 怎么验证的

- Linux 独立验证 crate `src-tauri/search-verify`（直接编译真实 `models.rs` + `search/`，不依赖 tauri）：`cargo test` 8 passed（20 组中文解析、`0001..0006` 迁移、0006 重复执行、FTS5/LIKE 降级、SQL 组合、空结果诊断、真实库冒烟）
- Windows 构建机真实 crate：`cargo test` 52 passed / 0 failed（原 45 + 新增 7）
- 前端：`npm run build:web` 退出码 0；`vitest` 10 文件 96 条通过（新增 `utils/search.test.ts` 24 条）
- 真实库 919 张对账（fixture `tr-919.db`，与直接 SQL 完全一致）：2026年=916、深圳=44、香港=283、澳门=40（繁体标签）、广东=265（省→市展开）、佳能=1

### 遗留与风险

- **解析器有两份实现**：Rust `search/parser.rs` 是权威，前端 `utils/search.ts` 复制了一份用于「输入即预览」的本地解析。两边各有用例但会漂移，后续要么加差分测试（同一批查询比对两端结构化输出），要么改成防抖调后端 `parse_search_query`
- 语义通道（「猫」「火锅」「海边日落」）尚未接入，Phase S2.0 冒烟门禁进行中
- `rename_tag` 时整表重建 FTS；万张以上要改成按 tag 关联局部刷新

---

## 2026-12-12 · 智能搜索技术方案设计（不改业务代码）

### 做了什么

- 核对仓库搜索现状（`src/components/TopBar.tsx:41-47` 搜索框为 `disabled`，`0001_init.sql` ~ `0005_faces.sql` 无 FTS/语义向量表，`auto_tag.rs` 仅 7 条 EXIF/地点规则，无视觉内容理解；`Cargo.lock` 实测 `sqlx 0.8.6` / `libsqlite3-sys 0.30.1` / `tract-onnx 0.23.11`）
- 产出完整可施工技术方案：[docs/search-design.md](docs/search-design.md)，覆盖：
  1. **查询理解**：对比「规则/本库动态词典解析」与「本地 SLM（Qwen2.5-0.5B / Qwen3-0.6B）」，推荐默认走前者（<1 ms、零额外权重、槽位剥离后残余词送语义通道，预留 `QueryParser` trait）
  2. **语义模型选型与许可合规**：核验 9 个图文跨模态模型官方许可链接，默认首选 **`OFA-Sys/Chinese-CLIP RN50`**（代码 MIT / HF 权重 README frontmatter 明写 Apache 2.0，1024 维，原生中文对齐，BERT WordPiece 易纯 Rust 实现且 `tract-onnx` 风险最低），高精度备选 **`Google SigLIP 2 (siglip2-base-patch16-224)`**（Apache 2.0，768 维）；实测确认 **`Chinese-CLIP ViT-B-16`** 仅代码 MIT、HF 权重无公开许可声明（`cardData.license=null`、无 LICENSE 文件），对齐同一条许可底线降为仅自用/待授权可选项，与许可受限的 `jina-clip-v2`（CC-BY-NC-4.0）、`MobileCLIP`（Apple Research License）一并排除出默认清单
  3. **存储与检索**：采用 SQLite BLOB 持久化 + Rust 进程内紧凑向量缓存（按默认 RN50 1024 维计，10 万张 `f16` 约 205 MB、端到端搜索预计 35–75 ms）+ SQLite FTS5 `trigram` 关键词兜底，并预留 `VectorIndex` trait（可接 `sqlite-vec`）
  4. **迁移与管线草案**：设计 `0006_search.sql`（`photo_embeddings`、`semantic_scans`、`person_aliases`、`search_history`、`photos_fts`），复用 `face_scan.rs` 的多线程/取消/断点续跑/BLAKE3 校验模式；仍优先解码既有长边 640px `thumb_path`（`scanner.rs:21`，不改读 2048px `preview_path`）并按 640px 基线估算建库耗时
  5. **UI 与分阶段实施**：启用顶栏搜索、结果页提供可编辑筛选芯片与**网格 / 时间轴**双视图（不引入胶片视图），拆分 Phase S1（零模型结构化）→ S2（含 `tract-onnx` 冒烟门禁 + 语义搜图）→ S3（亲属别名/简繁归一/可追溯）→ S4（10 万级性能调优）

### 为什么这么定

- 个人相册 90%+ 结构化槽位（时间/地点/人物/标签）闭合于本机 SQLite 实体词典，规则解析+语义残余词召回可在不额外常驻 500 MB LLM 的前提下覆盖「时间+地点+人物+画面内容」组合查询
- 许可合规优先：从一开始就避开许可受限的权重，避免重蹈人脸 `buffalo_l` 的后期替换成本；所有 AI 子模块经 trait 解耦，确保失败不影响照片管理

### 怎么验证的

- 逐文件核验仓库 schema（`0001_init.sql` ~ `0005_faces.sql`）、源码行号与 `Cargo.lock` 精确版本
- 通过联网检索逐一核实所有候选模型与扩展的官方许可链接与参数规模
- 执行 `git status --short` 确认仅新增 `docs/search-design.md` 与更新 `DEVLOG.md`，未触碰任何 `src/`、`src-tauri/`、`package.json`、`Cargo.toml`

### 遗留与风险

- 需在 Phase S2 正式开发前，于 Windows 构建机执行 1 天 `tract-onnx 0.23` 冒烟门禁（验证 `Chinese-CLIP RN50` 静态 ONNX 的算子、INT8 兼容性与单张耗时）
- 若干产品形态拍板项（是否引入本地 SLM、模型档位偏好、`tract-onnx` 退路选择、默认索引触发策略）已汇总于 `docs/search-design.md` 第十二节与任务交接结果文件

---

## 2026-12-12 · 移除胶片浏览器 & 人脸模型许可核验

### 做了什么

1. **删除胶片浏览器及其引用链**
   - 删除 `src/features/filmstrip/` 目录（`Filmstrip.tsx`、`physics.ts`、`physics.test.ts`）
   - `src/pages/HomePage.tsx`：移除底部胶片轨道与仅服务于胶片的 `centerPhoto`/`focusId`/`locate` 状态，右侧 `InfoPanel` 改为仅响应网格单选照片
   - `src/pages/PlayerPage.tsx`：移除底部胶片条与 `focusId`，完整保留全屏大图、`ArrowLeft`/`ArrowRight` 键盘切换、`Esc` 返回及 `Space`/按钮自动放映
   - `src/components/PhotoGrid.tsx`：移除 `onLocate` 属性与右键菜单「在底部胶片中定位」项；同步更新 `src/components/InfoPanel.tsx` 空态文案与 `src/components/BatchActionBar.tsx` 注释
   - `src/services/api.ts` & `src/stores/library.ts`：移除 `listFilmstrip()`，改为基于既有 `listPhotos(offset, limit)` 分页封装的 `listAllPhotos()`（每页 5000，中小库仍为单次 IPC）
   - Rust 侧清理无调用的 `list_filmstrip`（`src-tauri/src/db.rs`、`src-tauri/src/commands.rs`、`src-tauri/src/main.rs`），`db.rs` 两条单测改调 `list_photos(&pool, 0, 100)`
   - `src/stores/library.test.ts`：补充 `refresh()` 调用 `listAllPhotos()` 的单元测试
2. **人脸模型许可核验与改造方案**
   - 核验当前 `buffalo_l` 两个模型（`det_10g.onnx` / `w600k_r50.onnx`）的实际许可与上游训练数据条款
   - 核心结论：**两模型权重均限非商业研究**（InsightFace 仅源码 MIT，预训练权重与 WIDER FACE / WebFace600K 数据均限非商业研究）
   - 记录四条可选路线（换许可清晰的权重 YuNet/BlazeFace + `fal/AuraFace-v1`、分阶段单环节替换、MIT 源码+合规数据自训、向 InsightFace 申请授权）及本仓库 6 处精确落地接口点与缓存/迁移避坑点；本轮按需求不换模型、不改 `face*.rs`

### 为什么这么定

- 胶片轨道视觉与交互未达预期，用户明确要求移除但保留播放页大图/键盘/自动放映；使用 `listPhotos` 分页封装 `listAllPhotos()` 既彻底清掉 `filmstrip` 命名耦合，又避免新增 Rust 命令或硬编码上限截断大库。
- 人脸模型权重须在公开发行前定型识别向量空间，先形成可核对的核对清单，避免误用许可受限的权重或踩中 `AuraFace-v1` 仓库内混装 SCRFD、DigiFace-1M 非商、`ensure_models` 未校验磁盘旧文件哈希等暗坑。

### 怎么验证的

- 全仓库源码检索（排除 `.bak-*`）：`src/` 与 `src-tauri/src/` 已无任何 `Filmstrip` / `physics` / `list_filmstrip` 引用
- `npm run build:web`（`tsc --noEmit && vite build`）：退出码 0
- `npx vitest run`：9 个测试文件、72 条用例全部通过（原 10 文件 78 条移除 `physics.test.ts` 7 条 + 新增 `library.test.ts` 1 条）

### 遗留与风险

- Linux 开发机缺 `webkit2gtk`，本次未执行 `cargo check` / `cargo test`；下次在 Windows 构建机上需跑一次 `cargo test` 复核 `db.rs` / `commands.rs` / `main.rs` 清理项
- 公开发布前需完成候选权重在 `tract-onnx` 上的算子与聚类质量冒烟验证

---

## 2026-12-08 · 地点标签：GPS 坐标 → 真实地名

### 背景

用户反馈：点「自动分类」后，标签里出现「地点:有坐标」，但看不到具体地点。
排查确认这不是 bug，是原设计——GPS 规则只判断经纬度是否存在，标签名是硬编码字面量（`src-tauri/src/auto_tag.rs` 原 `rule_gps`），整个模块开头还写着「纯本地、不联网」，从来没做过反向地理编码（把 31.23,121.47 变成"广东省深圳市南山区"）。

### 做了什么

- 新增 `src-tauri/src/geocode.rs`：`ReverseGeocoder` trait 抽象数据源；`GeocodeConfig` 从 `user_settings` / 环境变量 `TIME_REEL_GEOCODE_*` 读端点、语言、User-Agent、超时、限速间隔（**URL 不硬编码**）
- 新增迁移 `0004_geocode_cache.sql`：`geocode_cache` 表永久缓存，含 `provider` / `raw_json` / `label`（`label=NULL` 表示已确认无地名）
- 坐标按 `0.01°`（≈1.1 km）聚类去重，同桶只查一次
- 限速 1.1 s/请求 + 应用识别 UA，符合 Nominatim 使用政策；连续失败 3 次或 HTTP 429 即熔断，剩余坐标降级
- 失败/超时/查不到 → 降级「地点:有坐标」，不阻塞分类；下次再点自动重试补齐
- 旧的「地点:有坐标」在 force 与非 force 两种路径下都会被替换回收，不共存
- 港澳层级修正：OSM 对港/澳把城市放 `city`、区名放 `state`（`city=香港, state=九龍`），输出改为 `香港·九龍`；已缓存的旧 label 在打开库时按结构化字段自动重格式化并迁移标签，**不需清库**

### 数据源决策

选 **在线 Nominatim + 本地永久缓存**：
- 用户库 419 张 / 128 带 GPS / 去重 22 个地点，首次联网约 25 秒，之后完全离线
- 零成本、零注册、零 key
- 服务端返回的原始 JSON 一并落库，未来换格式化规则或换数据源可重算

实测结果：128 张全部生成地名标签（香港·香港島 35、香港·九龍 30、澳門 23、澳門·路氹填海區 17、香港·新界 10、深圳市·南山区 7、拉萨市·堆龙德庆区 4、河北省·廊坊市 1、珠海市·香洲区 1），无一残留「地点:有坐标」。

### ⚠️ 服务条款提醒（重要，改动前必读）

**Nominatim 公共 API 只能用于自用 / 内测，不能作为对外服务的依赖。** 依据（`operations.osmfoundation.org/policies/nominatim/` 原文）：

1. 政策明确提醒：依赖它给付费用户提供服务之前要留意该条款
2. 数据是 ODbL，要求 share-alike；把结果缓存成结构化地名库随软件分发，可能触发传染
3. 强制要求「能在其要求时随时切换服务，且不能靠软件更新实现」——所以端点必须保持可配置，不要硬编码回代码里
4. 限速 1 请求/秒按**每个应用合计**算，对外服务后必然超；且禁止 reselling 地理编码结果
5. 可随时修改政策、可封禁

可选的数据源方案（三选一，均不需返工，`build_geocoder()` 加实现即可）：

| 方案 | 许可/成本 | 精度 | 代价 |
|---|---|---|---|
| 内置离线 **GeoNames cities5000** | CC BY 4.0，仅需署名「© GeoNames」 | 城市级（深圳，不含区） | 需拼 `admin1CodesASCII` + `admin2Codes` 得省市名；中文正名要在 `alternateNamesV2.zip`（205 MB）里筛 `isolanguage=zh` + `isPreferredName`；裁剪后约 1–2 MB |
| **用户自带 key**（高德 / Mapbox） | 配额与条款责任在用户 | 区/街道/POI，国内最准 | 文档必须写明「由用户自行承担其服务条款」——高德个人开发者 key 同样**不允许对外使用** |
| **自建 Nominatim 实例** | 政策只约束公共服务器；自建仅受 ODbL 约束（署名即可） | 区/街道 | 需运维机器 + 中国 extract（1–2 GB） |

已实测 GeoNames 裸数据的坑（别重复踩）：`cities5000` 的 `alternatenames` 字段里中文别名顺序不代表主次，`Shenzhen` 首个中文别名是「宝安」；`admin1CodesASCII.txt` 中国 31 条全是英文（`Zhejiang`/`Tibet`）；中国 2896 条里地级市仅 249 条、县 512 条（实际 2800+），`admin2` 在中国≈地级市、在美国是 county。直接最近邻会输出「Guangdong Bao'an」「Los Angeles County 洛杉矶」这类结果，必须做层级加权 + 阈值 + 中文映射。

### 验证

- `cargo test`：34 passed / 0 failed（Windows `C:\build\time-reel`，`CARGO_TARGET_DIR=C:\cargo-target-tr`）
- 真实网络 E2E：`22.5431,114.0579` → Nominatim → 缓存 `22.54,114.06` → 标签「地点:深圳市·福田区」→ 二次 force 离线 0 请求
- 真实库回归：重启后 9 条港澳缓存与 30 张照片标签自动由「九龍·香港」变为「香港·九龍」，0 网络请求
- 生产构建：`cargo build --release --features custom-protocol` → 15,294,582 字节，部署 `D:\发布-Windows` 后 SHA256 源/目标一致

### 遗留

- [ ] 第二期：内置 GeoNames 离线底座，在线降为可选增值
- [ ] 简繁混排：港澳返回繁体（香港島/路氹填海區），界面是简体，暂未统一
- [ ] `0.01°` 聚类 ≈1.1 km，跨区边界可能混桶；如需更细可提到 4 位小数，代价是请求数上升
- [ ] 失败不写缓存（有意为之），若某坐标持续失败会每次重试；后续可加「失败次数上限」字段
