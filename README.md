# Time Reel · 时光映卷（个人记忆博物馆）

一个跑在 Windows 本地的桌面照片管理工具。

核心原则就两条：**不动原图**，**不传云端**。把散落在磁盘里的照片目录挂进来，它只做只读扫描和建索引，让你按时间轴、地点、人物、标签和中文自然语言画面内容把旧照片重新找出来，也可以按分类重新整理导出到新目录。

技术栈是 Tauri 2 + Rust 后端、React 18 / TypeScript / Vite / Tailwind 前端、SQLite（`sqlx`）。语义搜图和人脸识别全部用纯 Rust 的 `tract-onnx`（0.23.11）在 CPU 上跑，不塞 Python 运行时，也不带 `onnxruntime.dll`。

> 本说明对应 Windows 桌面版（`main` 分支），公开仓库：<https://github.com/abnerjie/time-reel>。开发过程里的技术取舍和踩坑记录都写在 [`DEVLOG.md`](DEVLOG.md) 里。

---

## 现在能做什么（以及还不能做什么）

- **只读扫描与去重**：支持 `jpg / jpeg / png / webp / tif / tiff / heic / heif`，按 BLAKE3 内容哈希去重，后台生成 640px 缩略图和 2048px 预览图。原文件放哪还是放哪。
  - Windows 下 HEIC/HEIF 走系统自带的 WIC 解码，需要系统装过微软商店的 HEIF Image Extension / HEVC Video Extension；没装的话会自动跳过降级，不会崩。
  - 视频文件（`mov / mp4 / m4v / avi`）目前扫描时只计数，不入库。
- **多维浏览与放映**：首页网格、时间轴（年/月）、地点、人物、智能分类、收藏，以及全屏播放（`←` / `→` 切换，`Space` 自动放映，`Esc` 返回）。
- **结构化搜索 + 中文搜画面**：按 `Ctrl+K` 或 `/` 聚焦搜索框。
  - **结构化条件**零模型依赖，支持时间（`2026年8月`、`去年冬天`、`上个月`）、地点（支持省→市展开，也做了简繁归一，搜「澳门」能命中繁体标签）、人物（支持给「老婆」这类称谓绑定到具体某个人）、标签、相机、横竖方向、收藏和文件名关键词（走 SQLite FTS5，环境没编 FTS5 时自动降级 LIKE）。搜不到结果时会逐条告诉你是哪个条件把结果筛空了。
  - **画面内容搜索**基于 Chinese-CLIP RN50，可以用中文直接搜「日落」「海边」「夜景」「美食」「花」，也能和时间、地点、人物混着搜（比如「2026年 香港 夜景」）。如果库里本来就没有你要找的题材、整批余弦分偏低，结果页会明确标成「低置信度近似候选」，不硬凑高匹配。
- **人脸分组与合并**：本地检测人脸并聚类，支持给人物改名、按人看图。同一个人因为侧脸或逆光被拆成好几组时，可以单卡右键「合并到…」或勾选多组合并（不可撤销，弹窗有二次确认，合并前会记一条审计记录）。
- **按分类整理导出**：智能分类、地点、人物、时间轴四个维度都能多选，按 `<分类>/<标签>/`、`<年>/<月>/` 或自定义模板导出到新目录。先看预览统计（张数、冲突、跳过、体积）再动手；冲突支持跳过 / 覆盖 / 重命名。默认是复制，选「移动」会要求二次确认，跨盘先复制校验再删源、数据库更新失败会回滚磁盘；目标目录不允许选在照片库内部，防止下次扫描递归吃进副本。
- **照片库健康检查与缩略图维护**：在资源管理器里挪过照片位置后，去设置页跑一次健康检查，程序会按 BLAKE3 内容哈希找回新路径，只改数据库不动文件，标签和人物关系都在；确实找不回的会标成「离线」而不是直接删记录。缩略图陈旧或缺失时也可以在设置页一键检测并重建。

---

## Windows 上怎么跑起来

### 1. 解压和运行

如果你拿到的是构建好的目录或便携压缩包，**先把整个文件夹解压/复制到本地磁盘**（比如 `D:\TimeReel\`），再双击 `time-reel.exe`。

有几点别踩：
- 不要直接在压缩包里双击运行；
- 不要从局域网共享盘、网盘映射盘直接运行；
- 不要放到 `C:\Program Files\` 这类只读目录（便携模式写不进同级目录）；
- 同目录的 `WebView2Loader.dll` 不要删。

如果启动后白屏或提示缺运行时，装一遍微软的 **WebView2 Evergreen Runtime**（Win10/11 多数系统已自带）：
<https://developer.microsoft.com/microsoft-edge/webview2/>

### 2. 便携模式与数据位置

程序按下面顺序决定数据存在哪：

1. 如果设置了环境变量 `TIMEREEL_DATA_DIR`，用它指定的目录；
2. 否则看 `time-reel.exe` 同级有没有空文件 `portable.flag` 或已存在的 `data/` 目录——有就走**便携模式**，所有数据都写到同级 `data/` 下；
3. 否则写到系统配置目录 `%APPDATA%\com.timereel.app\`。

便携模式下，数据库（`time-reel.db`）、缩略图（`thumbs/`）、人脸头像（`faces/`）、人脸模型缓存和运行日志（`logs/startup.log`）全在 `data/` 里，换电脑直接拷走整个目录即可。想清空索引重来，删掉 `data/` 就行，**照片原图不会受影响**。如果放进了只读目录导致创建 `data/` 失败，软件会自动回退到 `%APPDATA%\com.timereel.app\` 并在设置页提示。

### 3. 第一次打开的建议顺序

1. 按引导选一个照片文件夹导入，等初次扫描完成；
2. 去「设置」或「智能分类」跑一次「自动分类」（生成时间、地点、相机等基础标签）；
3. 想用中文搜画面：去「设置」里的「语义索引」点「开始索引」（拿 640px 缩略图在本地算向量，919 张实测大概 45 秒到 2 分钟，4 线程后台跑，随时可以暂停和续跑）；
4. 想按人看图：去「人物」页点「扫描人脸」（首次会自动下载人脸模型，见下文）。

---

## 模型文件怎么来

### 语义搜索模型（约 147 MiB，不在 Git 仓库里）

两个 `.onnx` 权重文件加起来 147 MiB，没必要塞进 Git（`.gitignore` 已忽略 `*.onnx` 和 `*.pt`）。如果你是自己从源码编出来的，不放模型也能正常打开软件、导入照片和做结构化搜索，只是画面搜图会提示缺模型。

需要放的两个文件是 `OFA-Sys/chinese-clip-rn50`（Apache-2.0）导出的 opset 14 FP16 权重存储版（词表 `vocab.txt` 只有 109 KB，已经编进二进制里了，不用单独放）：

| 文件名 | 精确字节数 | 大小 | BLAKE3 |
|---|---:|---:|---|
| `rn50_vision_fp16storage_opset14.onnx` | `76,647,003` | 73.10 MiB | `765dca04aa70bc29384bc32027a568dad330831aafac12c2b450f900f17fba32` |
| `rn50_text_fp16storage_opset14.onnx` | `77,438,206` | 73.85 MiB | `5c76e38ffc98a3024f8ea6f81435dd5ccc8326e1b53a54017b6d6ebcdeb6e0ca` |

**放哪里**——运行时按以下顺序查找并校验：

1. 环境变量 `TIME_REEL_SEARCH_MODEL_DIR`
2. `<exe同目录>/models/`（便携版默认；做 Tauri 打包时对应放到 `src-tauri/models/`）
3. Tauri `$RESOURCE/models/`
4. `%APPDATA%\com.timereel.app\models\search\cn-clip-rn50\`

**自己怎么导出**——仓库里自带了导出脚本 `tools/clip-smoke/scripts/export_and_ref.py`：

```bash
# 1. 下载官方 Apache-2.0 权重（约 294 MiB）
curl -fL https://huggingface.co/OFA-Sys/chinese-clip-rn50/resolve/main/clip_cn_rn50.pt \
  -o clip_cn_rn50.pt

# 2. 准备 Python 3.10+ 环境（CPU 版 PyTorch 即可）
pip install --index-url https://download.pytorch.org/whl/cpu torch torchvision
pip install cn_clip onnx onnxscript pillow numpy timm

# 3. 导出 opset 14 及 FP16 权重存储版（--thumbs 指向任意包含几张 jpg/png 的目录即可）
python tools/clip-smoke/scripts/export_and_ref.py \
  --ckpt clip_cn_rn50.pt \
  --thumbs ./sample-images \
  --out-dir ./exported-models \
  --opsets 14
```

导完后从 `./exported-models/` 里取 `rn50_vision_fp16storage_opset14.onnx` 和 `rn50_text_fp16storage_opset14.onnx` 放进上述模型目录就行。

> **一个容易踩的细节**：程序启动校验模型时会严格核对文件字节数和 BLAKE3（定义在 [`src-tauri/src/search/model_store.rs`](src-tauri/src/search/model_store.rs) 的 `MODEL_FILES`）。上面表里的校验和是在 `Python 3.10` + `torch 2.14.1+cpu` + `cn-clip 1.6.0` + `onnx 1.23.2` 下导出的结果；如果你本机的 PyTorch 或 ONNX 版本不一样，重新导出的文件字节数或哈希可能会略有差别，届时把 `MODEL_FILES` 里的 `size` 和 `blake3` 改成你本地导出文件的值再重新编译即可。完整的导出过程与实测精度见 [`docs/search-s2-smoke.md`](docs/search-s2-smoke.md) 和 [`src-tauri/models/README.md`](src-tauri/models/README.md)。

### 人脸识别模型（首次使用时按需下载）

人脸模型既不入库也不随包分发。首次在「人物」页点「扫描人脸」时，程序会从 Hugging Face 拉取 InsightFace `buffalo_l` 的两个 ONNX（`det_10g.onnx` 约 16 MiB + `w600k_r50.onnx` 约 166 MiB，共约 182 MiB），连不上会自动切到 `hf-mirror.com`。如果网络还是拉不动，界面会把报错和手动放置目录直接打出来，放好再点一次就行；也支持用 `TIME_REEL_FACE_MODEL_DIR` 指定目录。

---

## 从源码构建（Windows）

### 环境准备

- **Node.js** + **npm**（构建前端 `dist/`）
- **Rust 1.78+**
- 链接器二选一：装了 VS Build Tools 走默认 MSVC；没有 VS 的话，装 **MinGW-w64** 并切到 GNU 工具链：

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup default stable-x86_64-pc-windows-gnu
```

### 动手前先看这两个坑

1. **MinGW 工具链下，路径里绝对不能有中文**。`windres` / `dlltool` 遇到中文路径读图标会直接报 `windres: can't open icon file ... Invalid argument`。把代码同步到纯 ASCII 目录（比如 `C:\build\time-reel`），并且把 `CARGO_TARGET_DIR` 也指到纯 ASCII 路径再编。
2. **Release 构建必须带 `--features custom-protocol`**。Tauri 2 靠这个 feature 决定用内嵌的 `dist/` 还是去连 `http://localhost:1420`。不带它的话，哪怕加了 `--release`，编出来的 exe 双击打开还是会报拒绝连接 `localhost:1420`。

### 构建命令

在 bash 下：

```bash
npm ci
npm run build:web
cd src-tauri && cargo build --release --features custom-protocol
```

或者直接跑封装好的脚本：`npm run build:app`。如果是在 **PowerShell 5.1** 里（不支持 `&&`），把命令拆成逐行跑：

```powershell
# 如果源码在带中文的目录，先同步到纯 ASCII 路径
robocopy "D:\个人记忆博物馆" "C:\build\time-reel" /MIR /XD node_modules target .git
cd C:\build\time-reel
$env:CARGO_TARGET_DIR = "C:\build\time-reel-target"

npm ci
npm run build:web
cd src-tauri
cargo build --release --features custom-protocol
```

产物在 `src-tauri/target/release/time-reel.exe`（设了 `CARGO_TARGET_DIR` 就在 `%CARGO_TARGET_DIR%\release\time-reel.exe`）。

日常联调（连 Vite 热更新）：

```powershell
npm run dev:app
```

更完整的构建说明在 [`BUILD.md`](BUILD.md)。如果要打一个不含个人数据的 Windows 便携 zip 包发给别人，仓库里带了 [`scripts/package_release.sh`](scripts/package_release.sh)，会自动写入空 `portable.flag` 并做干净度自检，防止把本地 `data/` 误打进去。

---

## 跑测试

```bash
# 前端单测（Vitest）
npm test

# Rust 后端单测（Windows 环境）
cd src-tauri && cargo test
```

如果你在 Linux 上改 Rust 核心逻辑、又懒得配整套 GTK / WebKit2GTK 开发库，仓库里专门拆了两个零 Tauri 依赖的独立验证 crate，直接能跑搜索层和整理导出层的完整回归：

```bash
cargo test --manifest-path src-tauri/search-verify/Cargo.toml
cargo test --manifest-path src-tauri/ops-verify/Cargo.toml
```

有几条集成测试依赖不入库的私有库 fixture（真实数据库 `tr-919.db`、标定缩略图、ONNX 模型等）。把环境变量 `TIME_REEL_FIXTURES_DIR` 指向你自己的 fixture 目录就会启用；没设置时这些用例会自动跳过，不影响正常跑测试。

---

## 隐私与联网行为

- 照片原图、SQLite 数据库（`time-reel.db`）、缩略图、人脸向量、语义向量全部留在你本机，没有账号系统，没有遥测，也不会往外传图片。
- 程序会联网的地方只有两处，且都可控：
  1. **反向地理编码**：自动分类把照片 EXIF 里的 GPS 坐标换成真实地名。默认走 OpenStreetMap Nominatim 公共服务（坐标按 `0.01°` 约 1.1 km 合并去重、1.1 秒限速、查完永久写进本地 `geocode_cache` 表，之后离线不再重复请求）。可以通过设置或 `TIME_REEL_GEOCODE_*` 环境变量换成自建服务。
  2. **人脸模型首次下载**：点「扫描人脸」时从 Hugging Face / `hf-mirror.com` 拉取两个 ONNX，下完以后纯本地跑。
- 语义搜索模型纯离线推理，不联网。

---

## 许可与对外提醒

- **本项目源码**：[MIT License](LICENSE)（© 2026 nanzhixie）。
- **第三方组件与模型**：完整清单见 [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt)。跟对外直接相关的几条提前说清楚：
  - 语义搜索模型 `OFA-Sys/chinese-clip-rn50` 权重为 **Apache-2.0**（代码 MIT），推理引擎 `tract-onnx` 为 MIT / Apache-2.0，随包分发保留署名即可，许可合规。
  - 人脸模型 `InsightFace buffalo_l`（`det_10g.onnx` + `w600k_r50.onnx`）**仅限非商业研究用途**。个人自用没问题；如果打算对外，必须换成可自由使用权重或买授权，调研和替换接口点已经整理在 。
  - 反向地理编码默认用的 OpenStreetMap Nominatim 公共 API 只允许个人轻量使用，数据受 ODbL 约束，对外需要自建实例或换数据源（[`DEVLOG.md`](DEVLOG.md) 里也记了 GeoNames 等方案实测踩过的坑）。

---

## 仓库结构与参与贡献

主要目录一眼就能摸清：

- `src/` — React 前端页面、组件、Zustand 状态与工具函数
- `src-tauri/src/` — Rust 后端（扫描、缩略图、WIC HEIC 解码、人脸、地理编码、结构化与语义搜索、按分类整理导出、库健康检查）
- `src-tauri/migrations/` — SQLite 迁移脚本
- `src-tauri/models/` — 语义模型放置说明（`.onnx` 不入库）
- `src-tauri/search-verify/`、`src-tauri/ops-verify/` — 零 Tauri 依赖的独立回归验证 crate
- `tools/clip-smoke/` — Chinese-CLIP 模型导出与 `tract-onnx` 基准验证工具
- `docs/` — 搜索设计、语义阈值标定、人脸模型对外许可审计等技术文档

欢迎提 Issue 或 PR。报 Bug 时麻烦带上 Windows 版本、复现步骤，以及数据目录下 `logs/startup.log` 里的报错片段；提 PR 前跑一遍 `npm test` 和 `cargo test`，说明改了什么、怎么验证的就行。如果想知道某个模块当初为什么做成这样，翻一下 [`DEVLOG.md`](DEVLOG.md) 通常比直接看代码省时间。

---

*English summary: Time Reel is a local-first desktop photo library for Windows built with Tauri 2, Rust, React, and SQLite. It indexes your photo folders in place without touching the originals, offering timeline, places, people (local face clustering), tags, structured search, Chinese semantic image search via pure-Rust `tract-onnx` (Chinese-CLIP RN50), library health-check/relocation, and template-based folder export. Source code is MIT-licensed; see `THIRD_PARTY_NOTICES.txt` for third-party model and service terms (note that the on-demand InsightFace `buffalo_l` face models are non-commercial research only).*
