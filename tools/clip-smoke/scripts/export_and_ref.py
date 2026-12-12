#!/usr/bin/env python3
"""
Phase S2.0 导出与 PyTorch 参考基准脚本：
- 严格加载本地 OFA-Sys/chinese-clip-rn50 (apache-2.0) checkpoint
- 导出视觉塔 [1,3,224,224] 与文本塔 [1,52] 静态 ONNX（opset 11-14）
- 额外构造纯 ONNX 标准的 INT8 (QDQ / DynamicQuantizeLinear) 与 FP16 权重压缩版本用于 tract-onnx 兼容门禁
- 跑完 24 张真实缩略图与 3 条中文文本，产出参考向量与预处理输入张量
"""

import argparse
import copy
import json
import os
import shutil
import time
from collections import Counter
from pathlib import Path

import numpy as np
import onnx
from onnx import TensorProto, helper, numpy_helper
from PIL import Image
import torch
import torch.nn as nn

import cn_clip.clip as clip
from cn_clip.clip.utils import create_model, image_transform


class VisionWrapper(nn.Module):
    def __init__(self, clip_model):
        super().__init__()
        self.visual = clip_model.visual

    def forward(self, image):
        return self.visual(image)


class TextWrapper(nn.Module):
    def __init__(self, clip_model):
        super().__init__()
        self.clip_model = clip_model

    def forward(self, text):
        return self.clip_model.encode_text(text)


def summarize_onnx(path: Path) -> dict:
    model = onnx.load(str(path))
    ops = Counter(node.op_type for node in model.graph.node)
    return {
        "path": str(path),
        "size_bytes": path.stat().st_size,
        "opset": [op.version for op in model.opset_import],
        "num_nodes": len(model.graph.node),
        "op_types": dict(sorted(ops.items())),
    }


def make_int8_qdq_weight_only(src_path: Path, dst_path: Path, min_numel: int = 1024) -> dict:
    """
    纯 ONNX 标准权重量化（Weight-Only INT8 QDQ）：
    将 Conv/Gemm/MatMul 使用的大型 FLOAT 权重常量替换为 INT8 常量 + DequantizeLinear，
    不依赖 onnxruntime，用于测试 tract-onnx 对 INT8 QDQ 图的支持与体积压缩比。
    """
    model = onnx.load(str(src_path))
    init_map = {init.name: init for init in model.graph.initializer}

    # 找出被 Conv/Gemm/MatMul/Gather 引用的大权重 initializer
    target_inits = set()
    for node in model.graph.node:
        if node.op_type in ("Conv", "Gemm", "MatMul"):
            for inp in node.input[1:2]:
                if inp in init_map:
                    arr = numpy_helper.to_array(init_map[inp])
                    if arr.dtype == np.float32 and arr.size >= min_numel:
                        target_inits.add(inp)
        elif node.op_type == "Gather":
            for inp in node.input[0:1]:
                if inp in init_map:
                    arr = numpy_helper.to_array(init_map[inp])
                    if arr.dtype == np.float32 and arr.size >= min_numel:
                        target_inits.add(inp)

    new_initializers = []
    qdq_nodes = []
    quantized_count = 0
    for init in model.graph.initializer:
        if init.name not in target_inits:
            new_initializers.append(init)
            continue

        arr = numpy_helper.to_array(init)
        max_abs = float(np.max(np.abs(arr)))
        scale = np.float32(max_abs / 127.0 if max_abs > 0 else 1.0)
        q_arr = np.clip(np.round(arr / scale), -127, 127).astype(np.int8)

        q_name = init.name + "_int8"
        s_name = init.name + "_scale"
        zp_name = init.name + "_zp"

        new_initializers.append(numpy_helper.from_array(q_arr, name=q_name))
        new_initializers.append(
            numpy_helper.from_array(np.array(scale, dtype=np.float32), name=s_name)
        )
        new_initializers.append(
            numpy_helper.from_array(np.array(0, dtype=np.int8), name=zp_name)
        )
        qdq_nodes.append(
            helper.make_node(
                "DequantizeLinear",
                inputs=[q_name, s_name, zp_name],
                outputs=[init.name],
                name=f"dequant_{quantized_count}",
            )
        )
        quantized_count += 1

    del model.graph.initializer[:]
    model.graph.initializer.extend(new_initializers)
    existing_nodes = list(model.graph.node)
    del model.graph.node[:]
    model.graph.node.extend(qdq_nodes + existing_nodes)
    onnx.checker.check_model(model)
    onnx.save(model, str(dst_path))
    info = summarize_onnx(dst_path)
    info["quantized_tensors"] = quantized_count
    return info


def make_int8_dynamic_matmul(src_path: Path, dst_path: Path, min_numel: int = 1024) -> dict:
    """
    纯 ONNX 动态量化（DynamicQuantizeLinear + MatMulInteger）：
    将 MatMul(A, W_const) 替换为经典 INT8 动态量化子图，用于实测 tract-onnx 对动态量化算子的兼容性。
    """
    model = onnx.load(str(src_path))
    init_map = {init.name: init for init in model.graph.initializer}

    replaced = 0
    removed_inits = set()
    extra_inits = []
    new_nodes = []

    for idx, node in enumerate(model.graph.node):
        if (
            node.op_type == "MatMul"
            and len(node.input) == 2
            and node.input[1] in init_map
        ):
            w_name = node.input[1]
            arr = numpy_helper.to_array(init_map[w_name])
            if arr.dtype == np.float32 and arr.size >= min_numel:
                max_abs = float(np.max(np.abs(arr)))
                w_scale = np.float32(max_abs / 127.0 if max_abs > 0 else 1.0)
                w_q = np.clip(np.round(arr / w_scale), -127, 127).astype(np.int8)

                prefix = f"dynq_{idx}"
                wq_name = f"{prefix}_wq"
                ws_name = f"{prefix}_ws"
                wzp_name = f"{prefix}_wzp"
                aq_name = f"{prefix}_aq"
                as_name = f"{prefix}_as"
                azp_name = f"{prefix}_azp"
                mm_i32 = f"{prefix}_i32"
                mm_f32 = f"{prefix}_f32"
                mul_s = f"{prefix}_scale"

                extra_inits.append(numpy_helper.from_array(w_q, name=wq_name))
                extra_inits.append(
                    numpy_helper.from_array(np.array(w_scale, dtype=np.float32), name=ws_name)
                )
                extra_inits.append(
                    numpy_helper.from_array(np.array(0, dtype=np.int8), name=wzp_name)
                )
                removed_inits.add(w_name)

                new_nodes.extend(
                    [
                        helper.make_node(
                            "DynamicQuantizeLinear",
                            inputs=[node.input[0]],
                            outputs=[aq_name, as_name, azp_name],
                            name=f"{prefix}_dql",
                        ),
                        helper.make_node(
                            "MatMulInteger",
                            inputs=[aq_name, wq_name, azp_name, wzp_name],
                            outputs=[mm_i32],
                            name=f"{prefix}_mmi",
                        ),
                        helper.make_node(
                            "Cast",
                            inputs=[mm_i32],
                            outputs=[mm_f32],
                            to=TensorProto.FLOAT,
                            name=f"{prefix}_cast",
                        ),
                        helper.make_node(
                            "Mul",
                            inputs=[as_name, ws_name],
                            outputs=[mul_s],
                            name=f"{prefix}_muls",
                        ),
                        helper.make_node(
                            "Mul",
                            inputs=[mm_f32, mul_s],
                            outputs=[node.output[0]],
                            name=f"{prefix}_deq",
                        ),
                    ]
                )
                replaced += 1
                continue
        new_nodes.append(node)

    # 仅删除不再被其它节点引用的原权重
    still_used = set()
    for n in new_nodes:
        still_used.update(n.input)
    kept_inits = [
        init for init in model.graph.initializer
        if init.name not in removed_inits or init.name in still_used
    ]
    del model.graph.initializer[:]
    model.graph.initializer.extend(kept_inits + extra_inits)
    del model.graph.node[:]
    model.graph.node.extend(new_nodes)
    onnx.checker.check_model(model)
    onnx.save(model, str(dst_path))
    info = summarize_onnx(dst_path)
    info["replaced_matmuls"] = replaced
    return info


def make_int8_qdq_per_channel(src_path: Path, dst_path: Path, min_numel: int = 1024) -> dict:
    """
    Per-channel 对称 INT8 QDQ（ONNX opset 13+ DequantizeLinear 支持 axis）：
    - Conv 权重 [C_out, C_in, kH, kW] 按 axis=0（每个输出通道独立 scale）
    - Gemm/MatMul 权重按最后一个轴或输出轴（Conv=0, Gemm(transB=1)=0, MatMul=1）
    - Gather 词表 [V, D] 按 axis=0（每行 token 独立 scale），且在 Gather 之后再 DequantizeLinear（避免整张词表反量化）
    """
    model = onnx.load(str(src_path))
    init_map = {init.name: init for init in model.graph.initializer}

    # 收集每个需要量化的权重及其 axis
    quant_plan = {}  # init_name -> (axis, is_gather)
    for node in model.graph.node:
        if node.op_type == "Conv" and len(node.input) >= 2 and node.input[1] in init_map:
            arr = numpy_helper.to_array(init_map[node.input[1]])
            if arr.dtype == np.float32 and arr.size >= min_numel:
                quant_plan[node.input[1]] = (0, False)
        elif node.op_type == "Gemm" and len(node.input) >= 2 and node.input[1] in init_map:
            arr = numpy_helper.to_array(init_map[node.input[1]])
            if arr.dtype == np.float32 and arr.size >= min_numel:
                trans_b = 0
                for a in node.attribute:
                    if a.name == "transB":
                        trans_b = a.i
                quant_plan[node.input[1]] = (0 if trans_b else 1, False)
        elif node.op_type == "MatMul" and len(node.input) >= 2 and node.input[1] in init_map:
            arr = numpy_helper.to_array(init_map[node.input[1]])
            if arr.dtype == np.float32 and arr.size >= min_numel and arr.ndim == 2:
                quant_plan[node.input[1]] = (1, False)
        elif node.op_type == "Gather" and len(node.input) >= 1 and node.input[0] in init_map:
            arr = numpy_helper.to_array(init_map[node.input[0]])
            if arr.dtype == np.float32 and arr.size >= min_numel and arr.ndim == 2:
                quant_plan[node.input[0]] = (0, True)

    new_initializers = []
    pre_nodes = []
    gather_info = {}  # orig_name -> (q_name, s_name, zp_name)
    q_count = 0

    for init in model.graph.initializer:
        if init.name not in quant_plan:
            new_initializers.append(init)
            continue
        axis, is_gather = quant_plan[init.name]
        arr = numpy_helper.to_array(init)
        # 计算沿非 axis 维度的 max_abs
        reduce_axes = tuple(i for i in range(arr.ndim) if i != axis)
        max_abs = np.max(np.abs(arr), axis=reduce_axes)
        scale = np.where(max_abs > 0, max_abs / 127.0, 1.0).astype(np.float32)

        # broadcast 量化
        bshape = [1] * arr.ndim
        bshape[axis] = arr.shape[axis]
        q_arr = np.clip(np.round(arr / scale.reshape(bshape)), -127, 127).astype(np.int8)
        zp_arr = np.zeros(arr.shape[axis], dtype=np.int8)

        q_name = init.name + "_i8pc"
        s_name = init.name + "_spc"
        zp_name = init.name + "_zppc"

        new_initializers.append(numpy_helper.from_array(q_arr, name=q_name))
        new_initializers.append(numpy_helper.from_array(scale, name=s_name))
        if is_gather:
            # Gather 词表：查表得到 [1, L, D] int8，再按 token 查 scale [1, L, 1] 乘回 f32（零整表反量化开销）
            gather_info[init.name] = (q_name, s_name)
        else:
            new_initializers.append(numpy_helper.from_array(zp_arr, name=zp_name))
            pre_nodes.append(
                helper.make_node(
                    "DequantizeLinear",
                    inputs=[q_name, s_name, zp_name],
                    outputs=[init.name],
                    axis=axis,
                    name=f"dequant_pc_{q_count}",
                )
            )
        q_count += 1

    new_nodes = list(pre_nodes)
    unsq_axis_name = "gather_scale_unsq_axis"
    if gather_info:
        new_initializers.append(numpy_helper.from_array(np.array([-1], dtype=np.int64), name=unsq_axis_name))

    for idx, node in enumerate(model.graph.node):
        if node.op_type == "Gather" and node.input[0] in gather_info:
            q_name, s_name = gather_info[node.input[0]]
            out = node.output[0]
            g_q = f"{out}_gq_{idx}"
            g_f = f"{out}_gf_{idx}"
            g_s = f"{out}_gs_{idx}"
            g_su = f"{out}_gsu_{idx}"
            new_nodes.extend([
                helper.make_node("Gather", inputs=[q_name, node.input[1]], outputs=[g_q], axis=0, name=f"gather_q_{idx}"),
                helper.make_node("Cast", inputs=[g_q], outputs=[g_f], to=TensorProto.FLOAT, name=f"gather_cast_{idx}"),
                helper.make_node("Gather", inputs=[s_name, node.input[1]], outputs=[g_s], axis=0, name=f"gather_s_{idx}"),
                helper.make_node("Unsqueeze", inputs=[g_s, unsq_axis_name], outputs=[g_su], name=f"gather_unsq_{idx}"),
                helper.make_node("Mul", inputs=[g_f, g_su], outputs=[out], name=f"gather_mul_{idx}"),
            ])
        else:
            new_nodes.append(node)

    del model.graph.initializer[:]
    model.graph.initializer.extend(new_initializers)
    del model.graph.node[:]
    model.graph.node.extend(new_nodes)
    onnx.checker.check_model(model)
    onnx.save(model, str(dst_path))
    info = summarize_onnx(dst_path)
    info["quantized_tensors"] = q_count
    return info


def make_fp16_weight_storage(src_path: Path, dst_path: Path, min_numel: int = 1024) -> dict:
    """
    退路 A 体积优化探索：FP16 权重存储 + 运行时 Cast 回 FP32 计算。
    特别对 Gather 词表采用「先 Gather 再 Cast」避免每次推理转换整张 21128x768 词表。
    """
    model = onnx.load(str(src_path))
    init_map = {init.name: init for init in model.graph.initializer}
    gather_tables = set()
    for node in model.graph.node:
        if node.op_type == "Gather" and node.input[0] in init_map:
            arr = numpy_helper.to_array(init_map[node.input[0]])
            if arr.dtype == np.float32 and arr.size >= min_numel:
                gather_tables.add(node.input[0])

    new_inits = []
    cast_nodes = []
    converted = 0
    for init in model.graph.initializer:
        arr = numpy_helper.to_array(init)
        if arr.dtype == np.float32 and arr.size >= min_numel:
            f16_name = init.name + "_f16"
            new_inits.append(numpy_helper.from_array(arr.astype(np.float16), name=f16_name))
            if init.name not in gather_tables:
                cast_nodes.append(
                    helper.make_node(
                        "Cast",
                        inputs=[f16_name],
                        outputs=[init.name],
                        to=TensorProto.FLOAT,
                        name=f"cast_f16_{converted}",
                    )
                )
            converted += 1
        else:
            new_inits.append(init)

    new_nodes = list(cast_nodes)
    for idx, node in enumerate(model.graph.node):
        if node.op_type == "Gather" and node.input[0] in gather_tables:
            f16_name = node.input[0] + "_f16"
            g_out = f"{node.output[0]}_f16_{idx}"
            new_nodes.append(
                helper.make_node("Gather", inputs=[f16_name, node.input[1]], outputs=[g_out], axis=0, name=f"gather_f16_{idx}")
            )
            new_nodes.append(
                helper.make_node("Cast", inputs=[g_out], outputs=[node.output[0]], to=TensorProto.FLOAT, name=f"cast_gather_{idx}")
            )
        else:
            new_nodes.append(node)

    del model.graph.initializer[:]
    model.graph.initializer.extend(new_inits)
    del model.graph.node[:]
    model.graph.node.extend(new_nodes)
    onnx.checker.check_model(model)
    onnx.save(model, str(dst_path))
    info = summarize_onnx(dst_path)
    info["converted_tensors"] = converted
    return info


def export_static(model, dummy_input, out_path: Path, input_name: str, output_name: str, opset: int):
    # 使用传统 TorchScript ONNX 导出器以精确控制 opset 11-14 与静态 shape
    export_kwargs = dict(
        input_names=[input_name],
        output_names=[output_name],
        export_params=True,
        do_constant_folding=True,
        opset_version=opset,
    )
    # torch >= 2.5 默认可能走 dynamo，这里显式关闭以保证 opset 11-14 静态导出
    import inspect
    if "dynamo" in inspect.signature(torch.onnx.export).parameters:
        export_kwargs["dynamo"] = False

    with torch.no_grad():
        torch.onnx.export(model, (dummy_input,), str(out_path), **export_kwargs)

    # 验证单文件完整（无遗留 external data）
    onnx_model = onnx.load(str(out_path))
    onnx.checker.check_model(onnx_model)
    return summarize_onnx(out_path)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ckpt", required=True, type=Path)
    parser.add_argument("--thumbs", required=True, type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    parser.add_argument("--opsets", default="11,12,13,14")
    parser.add_argument("--texts", nargs="+", default=["猫", "火锅", "海边日落"])
    args = parser.parse_args()

    args.out_dir.mkdir(parents=True, exist_ok=True)
    ref_tensor_dir = args.out_dir / "ref_tensors"
    ref_tensor_dir.mkdir(parents=True, exist_ok=True)

    # 复制官方 vocab.txt 供 Rust 分词器使用
    vocab_src = Path(clip.__file__).parent / "vocab.txt"
    vocab_dst = args.out_dir / "vocab.txt"
    shutil.copy2(vocab_src, vocab_dst)
    print(f"[INFO] Copied vocab.txt -> {vocab_dst} ({vocab_dst.stat().st_size} bytes)")

    t0 = time.perf_counter()
    checkpoint = torch.load(str(args.ckpt), map_location="cpu")
    model = create_model("RN50@RBT3-chinese", checkpoint).float().eval()
    load_s = time.perf_counter() - t0
    print(f"[INFO] Loaded PyTorch RN50@RBT3-chinese in {load_s:.2f}s")

    vision_mod = VisionWrapper(model).eval()
    text_mod = TextWrapper(model).eval()

    preprocess = image_transform(224)
    dummy_img = preprocess(Image.new("RGB", (224, 224))).unsqueeze(0)
    dummy_txt = clip.tokenize([""], context_length=52)

    opsets = [int(x.strip()) for x in args.opsets.split(",") if x.strip()]
    export_report = {"opsets": {}, "variants": {}}

    for opset in opsets:
        v_path = args.out_dir / f"rn50_vision_fp32_opset{opset}.onnx"
        t_path = args.out_dir / f"rn50_text_fp32_opset{opset}.onnx"
        entry = {}
        try:
            t_s = time.perf_counter()
            v_info = export_static(vision_mod, dummy_img, v_path, "image", "image_features", opset)
            v_info["export_seconds"] = round(time.perf_counter() - t_s, 3)
            entry["vision"] = v_info
            print(f"[OK] vision opset {opset}: {v_info['size_bytes']} bytes, {v_info['num_nodes']} nodes")
        except Exception as e:
            entry["vision_error"] = repr(e)
            print(f"[FAIL] vision opset {opset}: {e}")

        try:
            t_s = time.perf_counter()
            t_info = export_static(text_mod, dummy_txt, t_path, "text", "text_features", opset)
            t_info["export_seconds"] = round(time.perf_counter() - t_s, 3)
            entry["text"] = t_info
            print(f"[OK] text opset {opset}: {t_info['size_bytes']} bytes, {t_info['num_nodes']} nodes")
        except Exception as e:
            entry["text_error"] = repr(e)
            print(f"[FAIL] text opset {opset}: {e}")

        export_report["opsets"][str(opset)] = entry

    # 基于 opset 14 构造 INT8 QDQ / INT8 Dynamic / FP16 Weight Storage 变体
    # （PyTorch 2.x 中 AttentionPool2d 的 scaled_dot_product_attention 需要 opset >= 14）
    base_v = args.out_dir / "rn50_vision_fp32_opset14.onnx"
    base_t = args.out_dir / "rn50_text_fp32_opset14.onnx"
    if base_v.exists() and base_t.exists():
        print("[INFO] Generating INT8 QDQ / INT8 Dynamic / FP16-storage ONNX variants from opset 14...")
        export_report["variants"]["vision_int8_qdq"] = make_int8_qdq_weight_only(
            base_v, args.out_dir / "rn50_vision_int8_qdq_opset14.onnx"
        )
        export_report["variants"]["text_int8_qdq"] = make_int8_qdq_weight_only(
            base_t, args.out_dir / "rn50_text_int8_qdq_opset14.onnx"
        )
        export_report["variants"]["vision_int8_dynamic"] = make_int8_dynamic_matmul(
            base_v, args.out_dir / "rn50_vision_int8_dyn_opset14.onnx"
        )
        export_report["variants"]["text_int8_dynamic"] = make_int8_dynamic_matmul(
            base_t, args.out_dir / "rn50_text_int8_dyn_opset14.onnx"
        )
        export_report["variants"]["vision_int8_qdq_pc"] = make_int8_qdq_per_channel(
            base_v, args.out_dir / "rn50_vision_int8_qdq_pc_opset14.onnx"
        )
        export_report["variants"]["text_int8_qdq_pc"] = make_int8_qdq_per_channel(
            base_t, args.out_dir / "rn50_text_int8_qdq_pc_opset14.onnx"
        )
        export_report["variants"]["vision_fp16_storage"] = make_fp16_weight_storage(
            base_v, args.out_dir / "rn50_vision_fp16storage_opset14.onnx"
        )
        export_report["variants"]["text_fp16_storage"] = make_fp16_weight_storage(
            base_t, args.out_dir / "rn50_text_fp16storage_opset14.onnx"
        )
        for k, v in export_report["variants"].items():
            print(f"[OK] variant {k}: {v['size_bytes']} bytes ({v['size_bytes']/1024/1024:.2f} MiB)")

    # PyTorch 参考推理：24 张真实缩略图 + 3 条中文文本
    img_paths = sorted(
        p for p in args.thumbs.iterdir()
        if p.is_file() and p.suffix.lower() in (".jpg", ".jpeg", ".png", ".webp")
    )
    print(f"[INFO] Running PyTorch reference on {len(img_paths)} images and {len(args.texts)} texts...")

    ref_images = []
    with torch.no_grad():
        for p in img_paths:
            pil_img = Image.open(p)
            orig_w, orig_h = pil_img.size
            t_pre0 = time.perf_counter()
            tensor = preprocess(pil_img).unsqueeze(0).contiguous()
            pre_ms = (time.perf_counter() - t_pre0) * 1000.0

            # 保存预处理后的 float32 输入张量（供 Rust 侧同输入比对）
            tensor_file = ref_tensor_dir / f"{p.name}.f32"
            tensor.numpy().astype("<f4").tofile(str(tensor_file))

            t_inf0 = time.perf_counter()
            feat = vision_mod(tensor)[0].numpy().astype(np.float32)
            inf_ms = (time.perf_counter() - t_inf0) * 1000.0

            norm = float(np.linalg.norm(feat))
            feat_norm = (feat / max(norm, 1e-12)).astype(np.float32)
            ref_images.append(
                {
                    "filename": p.name,
                    "width": orig_w,
                    "height": orig_h,
                    "tensor_file": str(tensor_file),
                    "preprocess_ms": round(pre_ms, 3),
                    "infer_ms": round(inf_ms, 3),
                    "dim": int(feat.shape[0]),
                    "raw_norm": round(norm, 6),
                    "embedding_norm": feat_norm.tolist(),
                }
            )

    ref_texts = []
    with torch.no_grad():
        for text in args.texts:
            tokens = clip.tokenize([text], context_length=52)
            t_inf0 = time.perf_counter()
            feat = text_mod(tokens)[0].numpy().astype(np.float32)
            inf_ms = (time.perf_counter() - t_inf0) * 1000.0
            norm = float(np.linalg.norm(feat))
            feat_norm = (feat / max(norm, 1e-12)).astype(np.float32)
            ref_texts.append(
                {
                    "text": text,
                    "token_ids": tokens[0].tolist(),
                    "infer_ms": round(inf_ms, 3),
                    "dim": int(feat.shape[0]),
                    "raw_norm": round(norm, 6),
                    "embedding_norm": feat_norm.tolist(),
                }
            )

    # 计算 PyTorch 图文相似度 Top-5
    img_mat = np.array([x["embedding_norm"] for x in ref_images], dtype=np.float32)
    topk = {}
    for rt in ref_texts:
        t_vec = np.array(rt["embedding_norm"], dtype=np.float32)
        sims = img_mat @ t_vec
        order = np.argsort(-sims)[:5]
        topk[rt["text"]] = [
            {"filename": ref_images[i]["filename"], "cosine": round(float(sims[i]), 6)}
            for i in order
        ]

    ref_out = {
        "ckpt_path": str(args.ckpt),
        "ckpt_size_bytes": args.ckpt.stat().st_size,
        "torch_version": torch.__version__,
        "onnx_version": onnx.__version__,
        "export_report": export_report,
        "images": ref_images,
        "texts": ref_texts,
        "pytorch_topk": topk,
    }
    ref_json_path = args.out_dir / "ref_outputs.json"
    with open(ref_json_path, "w", encoding="utf-8") as f:
        json.dump(ref_out, f, ensure_ascii=False, indent=2)
    print(f"[DONE] Saved reference outputs to {ref_json_path}")
    print("[INFO] PyTorch Top-3 per text:")
    for k, items in topk.items():
        print(f"  {k}: " + ", ".join(f"{it['filename']} ({it['cosine']:.4f})" for it in items[:3]))


if __name__ == "__main__":
    main()
