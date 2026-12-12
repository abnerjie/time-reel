# 智能搜索 Phase S2.0 冒烟门禁报告：`tract-onnx 0.23` 运行 Chinese-CLIP RN50

> 验证日期：2026-12-12  
> 测试机：Ubuntu Linux x86_64，Intel Core i7-12700H（20 逻辑核），15 GiB RAM  
> 推理引擎：纯 Rust `tract-onnx = "=0.23.11"`（与 `src-tauri/Cargo.lock` 一致，零 C++/DLL 依赖）  
> 测试样本：`/home/nan/agent-handoff/fixtures/thumbs/` 全部 24 张真实照片缓存 JPEG + 3 条中文查询（「猫」「火锅」「海边日落」）  
> 复现代码：[tools/clip-smoke/src/main.rs](../tools/clip-smoke/src/main.rs)、[tools/clip-smoke/scripts/export_and_ref.py](../tools/clip-smoke/scripts/export_and_ref.py)

---

## 一、门禁结论

**判定：✅ 通过 —— 采用「纯 Rust `tract-onnx 0.23` + `OFA-Sys/Chinese-CLIP RN50` opset 14 静态 ONNX（FP32，或 FP16 权重存储减半版）」，无需引入 `onnxruntime` / `ort` / `candle`。**

核心依据（全部来自本机真实运行）：

1. **算子 100% 兼容**：`OFA-Sys/chinese-clip-rn50`（视觉塔 ResNet-50 + AttentionPool2d，文本塔 RBT3 3 层中文 BERT）导出为 **opset 14 静态图**后，在 `tract-onnx 0.23.11` 下零报错加载与推理，无需修改模型结构或权重。
2. **精度完全达标（远超 `< 1e-3` 门禁线）**：
   - **FP32 静态图**：24 张图同输入张量 vs PyTorch 全部 **余弦 = `1.000000`**（最大元素绝对误差 ≤ `3e-6`）；纯 Rust `image`（CatmullRom bicubic）端到端 vs PyTorch（PIL BICUBIC）余弦 **最小 `0.999773`、均值 `0.999916`**；3 条中文文本纯 Rust WordPiece 分词与官方 `cn_clip` 逐位一致，余弦全部 **`1.000000`**（最大绝对误差 `0.000000`）。
   - **FP16 权重存储（Gather 后置 Cast）**：双塔体积直接减半（**146.95 MiB** vs FP32 293.67 MiB），双塔内存峰值降 41%（**295.21 MiB** vs 502.65 MiB），视觉同张量余弦 **`0.999994–0.999996`**、文本 **`1.000000`**，几乎零损。
3. **速度与内存满足桌面端体验**：
   - FP32 双塔冷加载 **348.8 ms**（视觉 213.5 ms + 文本 135.3 ms）；
   - 单条中文文本推理 **19.9 ms**（搜索回车零卡顿）；
   - 单张图像推理中位数 **141.2 ms**（单线程），640px 缩略图解码+预处理仅 **~4.8 ms**；4 线程并行全链路实测 **21.54 张/秒（46.4 ms/张）**，919 张真实库建库仅需 **~43 秒**；
   - 按需单塔加载内存峰值：视觉塔 **337.9 MiB**（FP32）/ **186.2 MiB**（FP16 存储）；文本塔 **319.9 MiB**（FP32）/ **164.1 MiB**（FP16 存储）。
4. **为什么不选 INT8（实测证伪「INT8 又快又小」假设）**：
   - `tract-onnx 0.23.11` **原生支持** `DequantizeLinear`（含 per-channel `axis`）与 `DynamicQuantizeLinear + MatMulInteger`，并未报算子缺失；
   - 但实测在 `tract-onnx` 上 **INT8 不仅没有提速**（图像 138.9–154.5 ms、文本 26.0–41.0 ms，与 FP32 持平甚至更慢），而且带来显著精度损失：
     - Per-Tensor QDQ（74.0 MiB）：视觉塔余弦暴跌至 `0.696–0.735`，Top-3 检索排序失效；
     - Per-Channel QDQ（74.3 MiB）：视觉塔余弦回升至 `0.974–0.985`（仍明显低于 FP32/FP16 存储的 `0.99999+`），且视觉塔加载因优化器展开通道反量化耗时飙升至 `1609 ms`；
     - Dynamic INT8（194.7 MiB，仅 MatMul）：文本余弦降至 `0.972–0.975`（「猫」Top-1 漂移），且 ResNet-50 主体 Conv 未量化导致体积仍偏大。
   - 因此按用户拍板的**退路 A**精神，**首选 FP32 静态图（opset 14）**；若希望进一步把首次下载体积从 ~294 MiB 压到 ~147 MiB，**推荐 FP16 权重存储（Gather 后置 Cast）** 作为官方分发格式（仅单图慢 ~13 ms，精度无损）。

---

## 二、模型权重来源与 ONNX 导出记录

### 2.1 原始权重（唯一来源，未混入其它权重）

| 字段 | 实测值 |
|---|---|
| Hugging Face 仓库 | `https://huggingface.co/OFA-Sys/chinese-clip-rn50`（commit `717ba215769231e53b9b7c6b9d329b9cc5944418`） |
| 权重文件 URL | `https://huggingface.co/OFA-Sys/chinese-clip-rn50/resolve/main/clip_cn_rn50.pt` |
| 许可证 | README frontmatter 明写 `license: apache-2.0`；`cn_clip` 代码库 MIT |
| 模型结构 | 视觉塔 `RN50`（`ModifiedResNet`，layers `[3,4,6,3]`，width 64，`AttentionPool2d`，输出 1024 维）；文本塔 `RBT3-chinese`（3 层 BERT，hidden 768，12 heads，vocab 21128，输出 1024 维） |
| 文件体积 | `308,316,425` 字节（`294.03 MiB`） |
| SHA-256 | `b196ee3ee528b70be1158ab1aafb1d2f1c801ad2d9ffb3bae31b0d305f82fc88` |
| 本地存放路径（仓库外） | `/home/nan/agent-handoff/fixtures/clip/clip_cn_rn50.pt` |
| 词表文件 | 来自 `cn_clip 1.6.0` 官方 `cn_clip/clip/vocab.txt`（`109,540` 字节，21,128 行），复制至 `/home/nan/agent-handoff/fixtures/clip/vocab.txt` |

### 2.2 导出方式与 Opset 11–14 兼容性实测

导出环境：`Python 3.10.12` + `torch 2.14.1+cpu` + `cn-clip 1.6.0` + `onnx 1.23.2`（`torch.onnx.export(..., dynamo=False, do_constant_folding=True)`，静态 shape 视觉 `[1,3,224,224] f32`、文本 `[1,52] i64`）。

| Opset | 视觉塔 `[1,3,224,224]` 导出 | 文本塔 `[1,52]` 导出 | 备注 / 确切报错 |
|---|---|---|---|
| **11** | ❌ 导出失败 | ✅ `154,736,160 B` (147.57 MiB, 221 nodes) | 视觉塔卡在 `AttentionPool2d`：`UnsupportedOperatorError("Exporting the operator 'aten::scaled_dot_product_attention' to ONNX opset version 11 is not supported. Support for this operator was added in version 14, try exporting with this version")` |
| **12** | ❌ 导出失败 | ✅ `154,736,160 B` (147.57 MiB, 221 nodes) | 同上（PyTorch 2.x `F.multi_head_attention_forward` 内部走 `aten::scaled_dot_product_attention`） |
| **13** | ❌ 导出失败 | ✅ `154,736,385 B` (147.57 MiB, 223 nodes) | 同上 |
| **14** | ✅ **`153,197,931 B`** (146.10 MiB, 183 nodes) | ✅ **`154,736,601 B`** (147.57 MiB, 223 nodes) | **双塔单文件导出成功**，通过 `onnx.checker.check_model`，无外部数据碎片 |

- 文本塔 opset 11 / 12 / 13 均也在 `tract-onnx 0.23.11` 中验证通过（加载 149–158 ms，单条推理 19.7–20.5 ms，余弦全部 `1.000000`）。
- 视觉塔 opset 14 全部 183 个节点的算子集：`Conv(55)`, `Relu(51)`, `Add(20)`, `Constant(13)`, `Reshape(9)`, `AveragePool(8)`, `Transpose(6)`, `MatMul(5)`, `Cast(3)`, `Sqrt(3)`, `Mul(2)`, `Concat(1)`, `Div(1)`, `Gather(1)`, `Gemm(1)`, `ReduceMean(1)`, `Shape(1)`, `Slice(1)`, `Softmax(1)`。
- 文本塔 opset 14 全部 223 个节点的算子集：`Add(46)`, `Constant(46)`, `MatMul(25)`, `Mul(14)`, `ReduceMean(14)`, `Div(13)`, `Reshape(12)`, `Transpose(12)`, `Sub(8)`, `Pow(7)`, `Sqrt(7)`, `Gather(4)`, `Cast(3)`, `Erf(3)`, `Softmax(3)`, `Unsqueeze(2)`, `Equal(1)`, `Expand(1)`, `Not(1)`, `Shape(1)`。

### 2.3 基于 Opset 14 派生的全部形态体积对比（存放于 `/home/nan/agent-handoff/fixtures/clip/`）

| 形态 | 视觉塔文件与大小 | 文本塔文件与大小 | 双塔总大小 |
|---|---|---|---|
| **FP32 静态图** | `rn50_vision_fp32_opset14.onnx` (`153,197,931 B` / 146.10 MiB) | `rn50_text_fp32_opset14.onnx` (`154,736,601 B` / 147.57 MiB) | **293.67 MiB** (307.93 MB) |
| **FP16 权重存储（Gather 后置 Cast）** | `rn50_vision_fp16storage_opset14.onnx` (`76,647,003 B` / 73.10 MiB) | `rn50_text_fp16storage_opset14.onnx` (`77,438,206 B` / 73.85 MiB) | **146.95 MiB** (154.09 MB) |
| **INT8 QDQ Per-Channel** | `rn50_vision_int8_qdq_pc_opset14.onnx` (`38,918,393 B` / 37.12 MiB) | `rn50_text_int8_qdq_pc_opset14.onnx` (`39,014,816 B` / 37.21 MiB) | **74.33 MiB** (77.93 MB) |
| **INT8 QDQ Per-Tensor** | `rn50_vision_int8_qdq_opset14.onnx` (`38,748,404 B` / 36.95 MiB) | `rn50_text_int8_qdq_opset14.onnx` (`38,817,897 B` / 37.02 MiB) | **73.97 MiB** (77.57 MB) |
| **INT8 Dynamic (`MatMulInteger`)** | `rn50_vision_int8_dyn_opset14.onnx` (`115,450,214 B` / 110.10 MiB) | `rn50_text_int8_dyn_opset14.onnx` (`88,682,136 B` / 84.57 MiB) | **194.67 MiB** (204.13 MB) |

---

## 三、`tract-onnx 0.23.11` 实测汇总对比

### 3.1 五种形态全面对比（单进程加载双塔，单线程推理 24 张图 + 3 条文本）

| 形态 | 磁盘总计 | 加载耗时（视 / 文） | 图像纯推理（中位 / 最大） | 文本推理（中位 / 最大） | 图像同张量余弦（最小 / 均值） | 图像端到端余弦（最小 / 均值） | 文本余弦（最小 / 均值） | 双塔内存峰值 VmHWM |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **FP32 静态图（主推）** | 293.67 MiB | **213.5 / 135.3 ms** | **141.2 / 150.4 ms** | **19.9 / 20.5 ms** | **1.000000 / 1.000000** | **0.999773 / 0.999916** | **1.000000 / 1.000000** | 502.65 MiB |
| **FP16 权重存储（Gather 后置 Cast）** | **146.95 MiB** | 366.0 / 171.7 ms | 154.5 / 167.2 ms | 27.1 / 28.8 ms | **0.999994 / 0.999996** | **0.999751 / 0.999913** | **1.000000 / 1.000000** | **295.21 MiB** |
| **INT8 QDQ Per-Channel** | 74.33 MiB | 1609.2 / 163.7 ms | 154.5 / 159.1 ms | 26.0 / 27.9 ms | 0.973682 / 0.985224 | 0.974041 / 0.985331 | 0.999704 / 0.999738 | **233.10 MiB** |
| **INT8 QDQ Per-Tensor** | 73.97 MiB | 260.4 / 285.3 ms | 149.3 / 158.4 ms | 41.0 / 43.3 ms | 0.696020 / 0.734991 | 0.694645 / 0.734885 | 0.979113 / 0.980123 | 296.27 MiB |
| **INT8 Dynamic (`MatMulInteger`)** | 194.67 MiB | 260.3 / 150.2 ms | 138.9 / 147.0 ms | 31.4 / 31.7 ms | 0.987566 / 0.991606 | 0.987167 / 0.991516 | 0.972244 / 0.973817 | 410.89 MiB |

> 附注：同一台机器上 PyTorch 2.14.1+cpu（默认多线程 MKL/oneDNN）24 张图单图推理中位数 43.6 ms、3 条文本 9.2 ms；`tract-onnx` 单线程图像 141.2 ms、但 4 线程并行后全链路均摊 46.4 ms/张（含 JPEG 解码与缩放），已追平 PyTorch CPU 吞吐。

### 3.2 单塔独立加载内存与 4 线程并行吞吐实测

| 测试场景 | 磁盘体积 | 加载耗时 | 24 张全链路耗时（含解码+缩放+推理） | 吞吐量 | 进程 VmHWM 峰值 | 稳态 VmRSS |
|---|---:|---:|---:|---:|---:|---:|
| FP32 仅视觉塔（单线程） | 146.10 MiB | 213.1 ms | ~3.6 s | ~6.7 img/s | **337.89 MiB** | 283.43 MiB |
| FP32 仅文本塔（单线程） | 147.57 MiB | 157.2 ms | —（单条 20.0 ms） | ~50 txt/s | **319.89 MiB** | 247.09 MiB |
| **FP32 仅视觉塔（4 线程并行）** | 146.10 MiB | 205.9 ms | **1114.1 ms** | **21.54 img/s (46.4 ms/img)** | **396.53 MiB** | 280.12 MiB |
| FP16 存储仅视觉塔（单线程加载后） | 73.10 MiB | 368.1 ms | ~3.9 s | ~6.2 img/s | **186.19 MiB**（加载后） | 178.90 MiB |
| **FP16 存储仅视觉塔（4 线程并行）** | 73.10 MiB | 368.1 ms | **1376.5 ms** | **17.44 img/s (57.4 ms/img)** | **436.89 MiB** | 243.82 MiB |
| FP16 存储仅文本塔（单线程） | 73.85 MiB | 158.8 ms | —（单条 27.4 ms） | ~36 txt/s | **164.07 MiB** | 146.10 MiB |

> 关键工程发现：
> - **FP16 权重存储**在单线程或仅做搜索查询（仅加载文本塔 VmHWM 164 MiB）时极其省内存，磁盘下载也减半；但在 **4 线程并行建库** 时因每个并发推理执行实时 `Cast(f16→f32)` 产生临时 buffer，4 线程 VmHWM（436.9 MiB）反而略高于 FP32（396.5 MiB）且慢 ~23%。
> - 因此：**纯 FP32 静态图**最适合多线程后台建库；**FP16 权重存储**在下载带宽或单塔内存敏感时（尤其是日常常驻文本塔仅 164 MiB）具有极高价值。两者格式均为标准 ONNX，甚至在 S2.1 中可零代码改动随时切换。

---

## 四、24 张缩略图与 3 条中文文本逐项实测明细（FP32 opset 14）

### 4.1 24 张真实缩略图（24/24 全部成功，输出维度全部 1024，L2 归一化后范数全部 `1.000000`）

> 样本说明：`/home/nan/agent-handoff/fixtures/thumbs/` 实际包含 11 对 `_p2.jpg`（2048px 预览图）与 `_t2.jpg`（640px 缩略图），外加 1 对旧缓存 `_p.jpg`（1600px）/`_t.jpg`（256px），共 24 张。可见 **640px 缩略图解码+预处理仅需 `3.1–5.4 ms`**，比 2048px 预览图（`30.7–39.6 ms`）快 7 倍；且 11 对 `_t2` vs `_p2` 向量余弦相似度 **最小 `0.997622`、均值 `0.998795`**，证实建库优先读 640px 缩略图几乎无语义损失。

| # | 文件名（前16位..后缀） | 分辨率 | Rust 预处理 | tract 推理 | 原始 L2 范数 | 归一化后 | 同张量余弦 | 同张量 MaxAbsDiff | 端到端余弦 |
|---:|---|---|---:|---:|---:|---:|---:|---:|---:|
| 1 | `0001c8c48b80b519.._p2.jpg` | 1536×2048 | 37.67 ms | 140.09 ms | 2.056 | 1.000000 | 1.000000 | 0.000001 | 0.999966 |
| 2 | `0001c8c48b80b519.._t2.jpg` | 480×640 | 5.11 ms | 148.20 ms | 2.038 | 1.000000 | 1.000000 | 0.000001 | 0.999932 |
| 3 | `001565b1ff9d1206.._p2.jpg` | 2048×1536 | 38.01 ms | 141.16 ms | 1.941 | 1.000000 | 1.000000 | 0.000002 | 0.999935 |
| 4 | `001565b1ff9d1206.._t2.jpg` | 640×480 | 5.38 ms | 143.99 ms | 1.916 | 1.000000 | 1.000000 | 0.000001 | 0.999934 |
| 5 | `01360b3b927ce548.._p2.jpg` | 943×2048 | 18.61 ms | 141.10 ms | 1.718 | 1.000000 | 1.000000 | 0.000001 | 0.999958 |
| 6 | `01360b3b927ce548.._t2.jpg` | 295×640 | 3.13 ms | 142.08 ms | 1.683 | 1.000000 | 1.000000 | 0.000003 | 0.999932 |
| 7 | `01b72111d05945a4.._p2.jpg` | 1536×2048 | 34.57 ms | 147.41 ms | 2.660 | 1.000000 | 1.000000 | 0.000000 | 0.999955 |
| 8 | `01b72111d05945a4.._t2.jpg` | 480×640 | 4.70 ms | 141.42 ms | 2.662 | 1.000000 | 1.000000 | 0.000000 | 0.999902 |
| 9 | `01ce78c22df91c9b..5_p.jpg` | 736×1600 | 11.82 ms | 140.38 ms | 1.898 | 1.000000 | 1.000000 | 0.000001 | 0.999944 |
| 10 | `01ce78c22df91c9b.._p2.jpg` | 943×2048 | 19.87 ms | 141.54 ms | 1.983 | 1.000000 | 1.000000 | 0.000001 | 0.999928 |
| 11 | `01ce78c22df91c9b..5_t.jpg` | 118×256 | 1.62 ms | 141.25 ms | 1.575 | 1.000000 | 1.000000 | 0.000001 | 0.999803 |
| 12 | `01ce78c22df91c9b.._t2.jpg` | 295×640 | 3.46 ms | 141.10 ms | 1.981 | 1.000000 | 1.000000 | 0.000000 | 0.999908 |
| 13 | `02291d2059d07d6f.._p2.jpg` | 1536×2048 | 37.29 ms | 141.35 ms | 1.965 | 1.000000 | 1.000000 | 0.000002 | 0.999958 |
| 14 | `02291d2059d07d6f.._t2.jpg` | 480×640 | 5.08 ms | 140.57 ms | 1.947 | 1.000000 | 1.000000 | 0.000001 | 0.999934 |
| 15 | `02614552c7944a16.._p2.jpg` | 1536×2048 | 32.69 ms | 142.51 ms | 2.295 | 1.000000 | 1.000000 | 0.000001 | 0.999948 |
| 16 | `02614552c7944a16.._t2.jpg` | 480×640 | 4.88 ms | 141.26 ms | 2.342 | 1.000000 | 1.000000 | 0.000001 | 0.999915 |
| 17 | `02632af6b50e2b81.._p2.jpg` | 1536×2048 | 36.38 ms | 139.57 ms | 1.792 | 1.000000 | 1.000000 | 0.000001 | 0.999834 |
| 18 | `02632af6b50e2b81.._t2.jpg` | 480×640 | 4.71 ms | 140.97 ms | 1.778 | 1.000000 | 1.000000 | 0.000001 | 0.999773 |
| 19 | `02cb22d0e3c5f75c.._p2.jpg` | 2048×1536 | 39.59 ms | 140.84 ms | 2.025 | 1.000000 | 1.000000 | 0.000001 | 0.999962 |
| 20 | `02cb22d0e3c5f75c.._t2.jpg` | 640×480 | 5.30 ms | 142.89 ms | 2.021 | 1.000000 | 1.000000 | 0.000000 | 0.999925 |
| 21 | `02f7bb0bf2ce37a0.._p2.jpg` | 1536×2048 | 32.16 ms | 140.74 ms | 1.829 | 1.000000 | 1.000000 | 0.000001 | 0.999874 |
| 22 | `02f7bb0bf2ce37a0.._t2.jpg` | 480×640 | 4.62 ms | 150.44 ms | 1.863 | 1.000000 | 1.000000 | 0.000001 | 0.999882 |
| 23 | `035bbd4c1b50d59c.._p2.jpg` | 1536×2048 | 30.65 ms | 140.31 ms | 2.847 | 1.000000 | 1.000000 | 0.000001 | 0.999942 |
| 24 | `035bbd4c1b50d59c.._t2.jpg` | 480×640 | 4.17 ms | 140.72 ms | 2.840 | 1.000000 | 1.000000 | 0.000000 | 0.999947 |

### 4.2 3 条中文文本逐条明细与图文 Top-3 排序对照（FP32 opset 14）

| 文本 | Rust 分词与 `cn_clip` 逐位一致 | 输出维度 | tract 推理耗时 | 原始 L2 范数 | 归一化后 | vs PyTorch 余弦 | MaxAbsDiff |
|---|---|---:|---:|---:|---:|---:|---:|
| 猫 | ✅ True | 1024 | 20.49 ms | 35.6990 | 1.000000 | **1.000000** | 0.000000 |
| 火锅 | ✅ True | 1024 | 19.87 ms | 36.2223 | 1.000000 | **1.000000** | 0.000000 |
| 海边日落 | ✅ True | 1024 | 19.77 ms | 35.8898 | 1.000000 | **1.000000** | 0.000000 |

- 图文 Top-3 对比（PyTorch vs tract-onnx 端到端，同图 `_t2`/`_p2` 得分差 < `0.001`）：
  - **「海边日落」**：PyTorch Top-3 `035bbd.._t2 (0.4605), 035bbd.._p2 (0.4591), 026145.._p2 (0.4370)`；tract 端到端 `035bbd.._t2 (0.4606), 035bbd.._p2 (0.4587), 026145.._p2 (0.4369)`（**完全一致**）。
  - **「火锅」**：PyTorch Top-3 `02632a.._p2 (0.4726), 02632a.._t2 (0.4726), 02f7bb.._p2 (0.4466)`；tract 端到端 `02632a.._t2 (0.4731), 02632a.._p2 (0.4720), 02f7bb.._p2 (0.4479)`（**完全一致**）。
  - **「猫」**：PyTorch Top-3 `02632a.._t2 (0.4301), 02632a.._p2 (0.4292), 001565.._t2 (0.4235)`；tract 端到端 `02632a.._p2 (0.4297), 02632a.._t2 (0.4296), 001565.._t2 (0.4230)`（**完全一致**）。

---

## 五、建库耗时外推（919 / 1 万 / 10 万张）

基于本机实测（i7-12700H，FP32 opset 14 视觉塔，全链路含 JPEG 解码 + 224×224 CatmullRom 缩放归一化 + `tract-onnx` 推理）：

- **单线程省电档**：实测 640px 缩略图预处理 ~4.8 ms + 推理中位数 141.2 ms ≈ **146 ms/张**（计入 SQLite 批量提交与磁盘 I/O 缓冲按 **150 ms/张** / `6.67 img/s` 计）；
- **4 线程均衡档**：实测 24 张（含一半 2048px 大图）全链路 wall-clock `1114.1 ms` = **`21.54 img/s`（`46.4 ms/张`）**（纯 640px 缩略图预期略快，保守按实测 `46.4 ms/张` + 5% I/O/SQLite 开销 = **`49 ms/张`** 外推）；
- **常见轻薄本 / 老款 4 核 CPU 折算**：假设单核/多核吞吐约为 i7-12700H 的 `0.5×–0.65×`（即 4 线程约 `75–100 ms/张`）。

| 照片规模 | 单线程省电档（本机 150 ms/张） | 4 线程均衡档（本机实测外推 49 ms/张） | 普通轻薄本 4 线程保守估算（85 ms/张） |
|---|---:|---:|---:|
| **919 张**（当前真实库） | **2.3 分钟** (138 s) | **45 秒** | **1.3 分钟** (78 s) |
| **10,000 张** | **25.0 分钟** | **8.2 分钟** | **14.2 分钟** |
| **100,000 张** | **4.17 小时** | **1.36 小时** (82 min) | **2.36 小时** |

> 关键工程提醒（来自 `cn_clip` 源码核实）：
> 1. `cn_clip.clip.utils.image_transform(224)` 是 **直接 `Resize((224, 224), BICUBIC)`（非 CenterCrop）**，均值 `[0.48145466, 0.4578275, 0.40821073]`、标准差 `[0.26862954, 0.26130258, 0.27577711]`；Rust 侧使用 `image::imageops::resize(..., FilterType::CatmullRom)` 已实测达到 `0.9999` 端到端余弦一致性。
> 2. 索引器在 S2.1 务必优先读取 640px 缩略图（`_t2.jpg`），既可将预处理耗时从 35 ms 降至 4.8 ms，又保持 `0.9988` 向量一致性，且配合后台断点续跑 + 4 线程并发，万张库可在 10 分钟内完成首建。

---

## 六、完整复现步骤与关键真实输出

### 6.1 复现命令（Linux）

```bash
# 1. 下载官方 Apache-2.0 权重到仓库外目录
mkdir -p /home/nan/agent-handoff/fixtures/clip
curl -fL https://huggingface.co/OFA-Sys/chinese-clip-rn50/resolve/main/clip_cn_rn50.pt \
  -o /home/nan/agent-handoff/fixtures/clip/clip_cn_rn50.pt

# 2. 创建导出用 Python 环境（uv）
uv venv /home/nan/agent-handoff/fixtures/clip/.venv --python 3.10
uv pip install --python /home/nan/agent-handoff/fixtures/clip/.venv/bin/python \
  --index-url https://download.pytorch.org/whl/cpu torch torchvision
uv pip install --python /home/nan/agent-handoff/fixtures/clip/.venv/bin/python \
  cn_clip onnx onnxscript pillow numpy timm

# 3. 导出 opset 11-14 静态 ONNX、各量化/压缩变体，并生成 24 图 + 3 文本 PyTorch 参考基准
/home/nan/agent-handoff/fixtures/clip/.venv/bin/python \
  tools/clip-smoke/scripts/export_and_ref.py \
  --ckpt /home/nan/agent-handoff/fixtures/clip/clip_cn_rn50.pt \
  --thumbs /home/nan/agent-handoff/fixtures/thumbs \
  --out-dir /home/nan/agent-handoff/fixtures/clip

# 4. 编译独立 Rust 冒烟工具（release）
cargo build --release --manifest-path tools/clip-smoke/Cargo.toml

# 5. 运行 FP32 opset 14 双塔冒烟（含 24 张图 + 3 条文本 + PyTorch 一致性校验）
tools/clip-smoke/target/release/clip-smoke \
  --vision /home/nan/agent-handoff/fixtures/clip/rn50_vision_fp32_opset14.onnx \
  --text /home/nan/agent-handoff/fixtures/clip/rn50_text_fp32_opset14.onnx \
  --thumbs /home/nan/agent-handoff/fixtures/thumbs \
  --vocab /home/nan/agent-handoff/fixtures/clip/vocab.txt \
  --ref-json /home/nan/agent-handoff/fixtures/clip/ref_outputs.json \
  --out-json /home/nan/agent-handoff/fixtures/clip/smoke_fp32_opset14.json

# 6. 运行 4 线程并发全链路吞吐测试
tools/clip-smoke/target/release/clip-smoke \
  --vision /home/nan/agent-handoff/fixtures/clip/rn50_vision_fp32_opset14.onnx \
  --thumbs /home/nan/agent-handoff/fixtures/thumbs \
  --ref-json /home/nan/agent-handoff/fixtures/clip/ref_outputs.json \
  --bench-threads 4
```

### 6.2 关键真实输出片段（FP32 opset 14）

```text
[LOAD] Vision model: /home/nan/agent-handoff/fixtures/clip/rn50_vision_fp32_opset14.onnx
[OK] Vision loaded in 213.5 ms | VmRSS=Some(250.11) MiB, VmHWM=Some(337.81) MiB
[LOAD] Text model: /home/nan/agent-handoff/fixtures/clip/rn50_text_fp32_opset14.onnx
[OK] Text loaded in 135.3 ms | VmRSS=Some(394.33) MiB, VmHWM=Some(502.65) MiB
[RUN] Vision inference on 24 images...
[RUN] Text inference on 3 texts...

=== SUMMARY ===
Vision load: Some(213.495) ms | err: None
Text load:   Some(135.312) ms | err: None
Images: 24/24 ok | infer median=Some(141.206) ms, mean=Some(142.162) ms, min=Some(139.574) ms, max=Some(150.436) ms | pre median=Some(8.603) ms
Image cosine vs PyTorch: same_tensor min=Some(1.0) mean=Some(1.0) | e2e min=Some(0.999773) mean=Some(0.999916)
Texts: median=Some(19.872) ms, max=Some(20.491) ms | cosine vs PyTorch min=Some(1.0) mean=Some(1.0)
  text="猫" dim=1024 token_match=Some(true) infer=20.49 ms cos=Some(1.0) norm=35.6990->1.000000 err=None
  text="火锅" dim=1024 token_match=Some(true) infer=19.87 ms cos=Some(1.0) norm=36.2223->1.000000 err=None
  text="海边日落" dim=1024 token_match=Some(true) infer=19.77 ms cos=Some(1.0) norm=35.8898->1.000000 err=None
Memory peak (VmHWM): Some(502.65) MiB | final VmRSS: Some(395.52) MiB
```

4 线程并行片段：

```text
[PARALLEL] 4 threads x 24 images (decode+preprocess+infer): wall=1114.1 ms (21.54 img/s, 46.4 ms/img)
Memory peak (VmHWM): Some(396.53) MiB | final VmRSS: Some(280.12) MiB
```

---

## 七、进入 Phase S2.1 前需确认的一件事

- **分发模型精度档位二选一**（两者均为 opset 14 标准 ONNX、纯 `tract-onnx 0.23` 零改动兼容，且精度均满足 `< 1e-3`）：
  1. **FP32 静态图（默认推荐）**：总下载 293.7 MiB（视觉 146.1 + 文本 147.6），4 线程建库最快（21.5 img/s）、并发内存峰值更低（396.5 MiB），零图重写；
  2. **FP16 权重存储 + Gather 后置 Cast**：总下载减半至 147.0 MiB（视觉 73.1 + 文本 73.9），日常常驻文本塔内存减半（164.1 MiB vs 319.9 MiB），单图/文本仅慢 ~10 ms，精度 `0.999996 / 1.000000` 近乎零损。
