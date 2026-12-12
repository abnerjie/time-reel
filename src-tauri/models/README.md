# 离线语义模型目录（Chinese-CLIP RN50 · FP16 权重存储版）

本目录登记在 `src-tauri/tauri.conf.json` 的 `bundle.resources` 中（`"models/*"`），供离线发行包打包与便携目录随包分发使用。

> **注意**：`.onnx` / `.pt` 模型权重文件**禁止提交到 Git 仓库**（已在 `.gitignore` 中忽略）。发布打包或部署便携版（`发布-Windows/models/`）时，请将以下两个文件拷贝至此目录或 `<exe同目录>/models/`：

| 文件名 | 字节数 | 大小 | BLAKE3 |
|---|---:|---:|---|
| `rn50_vision_fp16storage_opset14.onnx` | `76,647,003` | 73.10 MiB | `765dca04aa70bc29384bc32027a568dad330831aafac12c2b450f900f17fba32` |
| `rn50_text_fp16storage_opset14.onnx` | `77,438,206` | 73.85 MiB | `5c76e38ffc98a3024f8ea6f81435dd5ccc8326e1b53a54017b6d6ebcdeb6e0ca` |

- 原始权重来源：`OFA-Sys/chinese-clip-rn50`（Apache-2.0，免费许可合规）
- 词表 `vocab.txt` 已内嵌至程序二进制（109 KB 纯文本），只需放置上述两个 ONNX 文件即可离线运行。
- 运行时解析顺序：
  1. 环境变量 `TIME_REEL_SEARCH_MODEL_DIR`（若设置）
  2. `<exe同目录>/models/`（便携文件夹默认路径）
  3. `%APPDATA%\com.timereel.app\models\search\cn-clip-rn50\`（用户手动放置/升级覆盖）
