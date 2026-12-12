# Time Reel 开发日志

倒序记录。每条写清：**做了什么 / 为什么这么定 / 怎么验证的 / 遗留与风险**。
构建方式见 `BUILD.md`。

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
