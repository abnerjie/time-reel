# Time Reel 构建指南

> 改动记录、技术决策与风险提示见 `DEVLOG.md`。

## 1. 依赖环境

Windows 环境下需要：

- **Node.js**（用于构建前端资源 `dist/`）
- **Rust + MinGW-w64**（无 VS Build Tools 时使用 `x86_64-pc-windows-gnu` target，由 MinGW-w64 提供链接器与 `windres`/`dlltool`）

检查环境并配置 Rust GNU 工具链（PowerShell）：

```powershell
node -v
npm -v
gcc --version
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup default stable-x86_64-pc-windows-gnu
```

## 2. 生产构建命令

> **重要**：Tauri 2 由 `custom-protocol` feature 决定使用内嵌前端（`frontendDist`）还是连接 `devUrl`。**不带 `--features custom-protocol` 时，即便使用 `--release`，产物启动后仍会去连 `http://localhost:1420` 导致拒绝连接。**

先构建前端再构建 Rust 后端（或直接运行一键脚本；PowerShell 5.1 请将 `&&` 拆成两行执行）：

```bash
# 方式一：分步执行
npm ci
npm run build:web
cd src-tauri && cargo build --release --features custom-protocol

# 方式二：一键构建（先执行 build:web，再执行带 custom-protocol 的 release 构建）
npm run build:app
```

构建产物位置：`src-tauri/target/release/time-reel.exe`（若设置了 `CARGO_TARGET_DIR`，则在 `%CARGO_TARGET_DIR%\release\time-reel.exe`）。

开发调试（连接本地 Vite 开发服务器）：

```powershell
npm run dev:app
```

## 3. 为什么必须在纯 ASCII 路径下构建

MinGW-w64 的 `windres` / `dlltool` 无法正确处理包含中文的路径。在中文目录（如 `D:\个人记忆博物馆`）下直接构建会报错：

```text
windres: can't open icon file 'D:\个人记忆博物馆\src-tauri\icons\icon.ico': Invalid argument
```

### 绕过方法（PowerShell）

将源码同步到纯 ASCII 路径（如 `C:\build\time-reel`），并将 `CARGO_TARGET_DIR` 也指向纯 ASCII 路径后再构建：

```powershell
robocopy "D:\个人记忆博物馆" "C:\build\time-reel" /MIR /XD node_modules target .git
cd C:\build\time-reel
$env:CARGO_TARGET_DIR = "C:\build\time-reel-target"
npm ci
npm run build:web
cd src-tauri
cargo build --release --features custom-protocol
```

产物位于 `C:\build\time-reel-target\release\time-reel.exe`。
