# Time Reel · 时光映卷（个人记忆博物馆）

> 本地优先（local-first）的 Windows 桌面照片相册与个人记忆管理工具 —— 只读扫描你的照片目录，用时间轴、地图、人物与中文语义搜索，把散落在磁盘里的记忆重新串起来。

**Tech:** Tauri 2 · Rust · React 18 · TypeScript · Tailwind CSS · SQLite (sqlx) · tract-onnx（纯 Rust 推理）

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**English summary** — Time Reel is a local-first desktop photo library for Windows (Tauri 2 + Rust + React + SQLite). It indexes your photo folder in place (originals are never modified), and gives you timeline / places / people / tags views, structured search, Chinese natural-language **semantic image search** (Chinese-CLIP RN50, ONNX, pure-Rust inference), face clustering, library health-check & relocation, HEIC decoding, and rule-based export to folders. Everything stays on your machine. Code is MIT-licensed; see [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) for third-party components and model licenses.

---

## ✨ 功能一览

| 模块 | 能做什么 |
|---|---|
| **照片库** | 引用式导入，只读扫描，**原文件不动**；BLAKE3 内容哈希去重；便携模式下数据写在 exe 同级 `data\` |
| **浏览** | 时间轴（年 / 月）、地点页、人物页、标签、收藏、全屏播放（←/→ 切换，Space 自动放映） |
| **智能搜索（S1 结构化）** | 时间 / 地点 / 人物 / 标签 / 相机 / 收藏 + SQLite FTS5 全文检索，支持「2026 年 香港 夜景」「和我老婆的合照」这类口语查询 |
| **语义搜图（S2）** | 中文自然语言搜画面内容（「日落」「海边」「火锅」「猫」），Chinese-CLIP RN50 导出 ONNX 随包运行，纯 Rust 推理，CPU 即可；结果带余弦相似度与置信度分级 |
| **人物** | 人脸扫描与聚类、人物网格、重命名、人物合并（同一人被拆成多组时可合并）、亲属称谓别名绑定 |
| **照片库健康检查** | 文件被移动后按 **BLAKE3 哈希** 重定位（只改库记录，不动磁盘）；离线标记与清理；缩略图陈旧检测与重建 |
| **格式兜底** | HEIC 解码兜底链（启动时自动恢复「文件在但解不出」的 HEIC） |
| **整理导出** | 按时间 / 地点 / 人物 / 标签四个维度导出到文件夹（复制或移动，模板目录结构，先预览后执行） |
| **其他** | 反向地理编码（OSM Nominatim，可离线缓存）、自动标签、批量打标签、便携模式 |

架构与设计文档见 [`docs/`](docs/)，按阶段的开发记录见 [`DEVLOG.md`](DEVLOG.md)，构建说明见 [`BUILD.md`](BUILD.md)。

> 截图：TODO（欢迎 PR 补 `docs/screenshots/`）

---

## 🚀 快速开始

### 下载现成版本

Windows 便携版（需要 **WebView2 Runtime**，Win11 自带）：

1. 把整个文件夹放到非系统目录（例如 `D:\TimeReel`）
2. 双击 `time-reel.exe` 即可。首次启动按引导选择照片目录

> 便携模式：只要 exe 同级存在 `portable.flag` 或 `data\` 目录，数据库、缩略图与人脸缓存都会写到同级 `data\` 里，卸载即删、不污染 %APPDATA%。可分发说明见 [`发布-Windows/使用说明.txt`](发布-Windows/使用说明.txt)。

### 从源码构建

环境要求：Node.js 18+、Rust 1.78+（Windows 下还需 WebView2，以及 MSVC 或 MinGW-w64 工具链）。

```bash
npm ci
npm run build:web
cd src-tauri && cargo build --release --features custom-protocol
```

产物在 `src-tauri/target/release/time-reel.exe`。详细说明（包括 GNU 工具链、以及为什么必须在纯 ASCII 路径下构建）见 [`BUILD.md`](BUILD.md)。

### 语义搜索模型（.onnx 不入库）

`.onnx` / `.pt` 权重不提交到 Git（`.gitignore` 已忽略）。要开启「画面内容搜索」，请把以下两个文件放到 `<exe同目录>/models/`（或 `src-tauri/models/` 用于打包，或 `%APPDATA%\com.timereel.app\models\search\cn-clip-rn50\`）：

| 文件 | 大小 | BLAKE3 |
|---|---:|---|
| `rn50_vision_fp16storage_opset14.onnx` | 73.10 MiB | `765dca04aa70bc29384bc32027a568dad330831aafac12c2b450f900f17fba32` |
| `rn50_text_fp16storage_opset14.onnx` | 73.85 MiB | `5c76e38ffc98a3024f8ea6f81435dd5ccc8326e1b53a54017b6d6ebcdeb6e0ca` |

两个文件由 `OFA-Sys/chinese-clip-rn50`（Apache-2.0）导出而来，导出脚本与步骤见 [`tools/clip-smoke/scripts/export_and_ref.py`](tools/clip-smoke/scripts/export_and_ref.py)、[`docs/search-s2-smoke.md`](docs/search-s2-smoke.md) 与 [`src-tauri/models/README.md`](src-tauri/models/README.md)。

### 人脸模型（首次使用时按需下载）

人脸扫描首次运行时会从 HuggingFace（或 hf-mirror 镜像）下载 InsightFace `buffalo_l` 的两个 ONNX（检测 `det_10g.onnx` + 识别 `w600k_r50.onnx`）。**该模型仅限非商业研究用途**，详见下方许可说明。

---

## 🔐 隐私与联网行为

- **本地优先**：照片、数据库（`time-reel.db`）、缩略图、人脸 embedding 全部保存在本机，不上传、不联网同步。
- **联网仅两处，且都可控**：
  1. 人脸模型首次下载（HuggingFace / hf-mirror）；
  2. 反向地理编码（把 GPS 坐标转成地名）——默认用 OpenStreetMap Nominatim 公共服务，结果缓存在本地 SQLite（`geocode_cache`），同一坐标不会重复请求。可自行替换为自建服务。
- **无遥测**、无账号、无广告。

---

## 📁 目录结构

```
├── src/                  # 前端：React 页面 / 组件 / 状态（Zustand）/ 工具函数
├── src-tauri/            # 桌面后端：Rust（Tauri 2）
│   ├── src/              # 扫描、缩略图、HEIC、人脸、地理编码、搜索、整理导出…
│   │   └── search/       # 结构化搜索（FTS5）+ 语义搜索（CN-CLIP ONNX）
│   ├── migrations/       # SQLite 迁移
│   ├── models/           # 模型放置目录（.onnx 不入库，仅 README）
│   ├── ops-verify/       # 操作层验收 crate（真实库 fixture 驱动的集成测试）
│   └── search-verify/    # 搜索层验证 crate
├── tools/                # clip-smoke（模型导出/标定）、heic-diag（HEIC 诊断）
├── docs/                 # 技术方案：搜索设计、语义标定、人脸模型许可审计…
├── scripts/              # package_release.sh（Windows 便携包打包）、gen_icon 等
├── BUILD.md              # 构建指南
├── DEVLOG.md             # 开发日志（按阶段的决策与验证记录）
└── 发布-Windows/         # 面向使用者的使用说明
```

### 跑测试

```bash
npm test                       # 前端单测（Vitest）
cd src-tauri && cargo test     # Rust 后端单测
```

部分集成测试依赖**不入库的真实库 fixture**（`tr-919.db`、语义模型、标定缩略图等）。设置环境变量 `TIME_REEL_FIXTURES_DIR` 指向你的 fixture 目录即可启用；未设置时这些测试会自动跳过。

---

## 📄 许可与第三方组件

- **本项目代码**：[MIT License](LICENSE) © 2026 nanzhixie
- **第三方组件与模型**：完整列表与许可证见 [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt)。要点：
  - 语义搜索模型 `OFA-Sys Chinese-CLIP RN50`：权重 **Apache-2.0**、代码 MIT（随包分发需保留署名）
  - 推理引擎 `tract-onnx`：MIT / Apache-2.0
  - 人脸模型 `InsightFace buffalo_l`：**仅限非商业研究用途**（运行时按需下载，不随本仓库分发）。如需商业使用，请自行替换为可自由使用的人脸模型或获取授权
  - 反向地理编码：`OpenStreetMap Nominatim` 公共服务（ODbL，须遵守其使用政策，仅限轻量个人使用）
  - Tauri 2、React、Tailwind CSS、sqlx、image、blake3 等：均为 MIT / Apache-2.0 等宽松许可

> 本项目仅供个人学习与个人照片管理使用。请遵守你所在地区的法律法规与第三方服务条款。

---

## 🤝 参与贡献

欢迎 Issue / PR：Bug 报告请附复现步骤、系统版本与日志片段；功能建议请描述使用场景。改动请尽量附带测试，并遵循现有代码风格（前端 `npm test`，后端 `cargo test`）。
