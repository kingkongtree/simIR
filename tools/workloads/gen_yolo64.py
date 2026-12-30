#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
"""Emit a compact float32 program for the guest YOLO interpreter from a fixed-shape ONNX model."""
from __future__ import annotations

import argparse
import collections
import hashlib
import json
import struct
from pathlib import Path

import numpy as np
import onnx
from onnx import helper, numpy_helper, shape_inference

MAGIC = b"YOLO64P2"
VERSION = 2

OP_CONV = 1
OP_SIGMOID = 2
OP_BINARY = 3
OP_SPLIT2 = 4
OP_CONCAT = 5
OP_MAXPOOL = 6
OP_RESIZE = 7
OP_TRANSPOSE = 8
OP_SOFTMAX = 9
OP_SLICE = 10

FOLDABLE = {
    "Shape", "Gather", "Unsqueeze", "Squeeze", "Cast", "Reshape", "Slice",
    "Add", "Sub", "Mul", "Div", "Concat", "Transpose", "Softmax", "Identity",
}


def attrs_of(node):
    out = {}
    for a in node.attribute:
        out[a.name] = helper.get_attribute_value(a)
    return out


def broadcast_shape(a, b):
    return tuple(np.broadcast_shapes(tuple(a), tuple(b)))


def resolve_reshape(target, in_shape):
    target = [int(v) for v in np.asarray(target).reshape(-1)]
    out = []
    neg = -1
    for i, v in enumerate(target):
        if v == 0:
            out.append(in_shape[i])
        elif v == -1:
            neg = i
            out.append(1)
        else:
            out.append(v)
    if neg >= 0:
        prod = 1
        for v in out:
            prod *= v
        total = 1
        for d in in_shape:
            total *= d
        out[neg] = total // prod
    return tuple(out)


def fold_node(node, const, shapes):
    op = node.op_type
    attrs = attrs_of(node)
    ins = [const[n] for n in node.input if n]
    if op == "Shape":
        src = node.input[0]
        if src not in shapes:
            return None
        return [np.array(shapes[src], dtype=np.int64)]
    if op == "Gather":
        data = const[node.input[0]]
        idx = const[node.input[1]]
        axis = int(attrs.get("axis", 0))
        return [np.take(data, idx, axis=axis)]
    if op == "Unsqueeze":
        data = const[node.input[0]]
        axes = np.asarray(const[node.input[1]]).reshape(-1).tolist() if len(node.input) > 1 else list(attrs.get("axes", []))
        axes = [a if a >= 0 else a + data.ndim + len(axes) for a in axes]
        res = data
        for a in sorted(axes):
            res = np.expand_dims(res, a)
        return [res]
    if op == "Squeeze":
        data = const[node.input[0]]
        axes = np.asarray(const[node.input[1]]).reshape(-1).tolist() if len(node.input) > 1 else attrs.get("axes")
        if axes is None:
            return [np.squeeze(data)]
        return [np.squeeze(data, axis=tuple(int(a % data.ndim) for a in axes))]
    if op == "Cast":
        to = int(attrs["to"])
        dtype = {1: np.float32, 6: np.int32, 7: np.int64, 9: np.bool_, 11: np.float64}[to]
        return [const[node.input[0]].astype(dtype)]
    if op == "Identity":
        return [const[node.input[0]]]
    if op == "Reshape":
        data = const[node.input[0]]
        shape = const[node.input[1]] if len(node.input) > 1 else attrs.get("shape")
        return [np.reshape(data, resolve_reshape(shape, data.shape))]
    if op == "Transpose":
        perm = attrs.get("perm")
        return [np.transpose(const[node.input[0]], axes=perm)]
    if op == "Slice":
        data = const[node.input[0]]
        starts = np.asarray(const[node.input[1]]).reshape(-1).astype(int)
        ends = np.asarray(const[node.input[2]]).reshape(-1).astype(int)
        axes = np.asarray(const[node.input[3]]).reshape(-1).astype(int) if len(node.input) > 3 and node.input[3] else np.arange(len(starts))
        steps = np.asarray(const[node.input[4]]).reshape(-1).astype(int) if len(node.input) > 4 and node.input[4] else np.ones(len(starts), dtype=int)
        sl = [slice(None)] * data.ndim
        for s, e, ax, st in zip(starts, ends, axes, steps):
            sl[int(ax)] = slice(int(s), int(e), int(st))
        return [data[tuple(sl)]]
    if op in ("Add", "Sub", "Mul", "Div"):
        a, b = ins[0], ins[1]
        if op == "Add":
            return [a + b]
        if op == "Sub":
            return [a - b]
        if op == "Mul":
            return [a * b]
        return [a / b]
    if op == "Concat":
        axis = int(attrs.get("axis", 0))
        return [np.concatenate(ins, axis=axis)]
    raise RuntimeError(f"unhandled fold op {op}")


class Builder:
    def __init__(self, input_shape, input_array, out_dir: Path):
        self.input_shape = tuple(input_shape)
        self.input_array = input_array
        self.out_dir = out_dir
        self.tensors = []          # list of dict(numel, arena_off, blob_off, flags)
        self.name_to_id = {}
        self.ops = []
        self.blob_bytes = bytearray()
        self.arena_floats = 0

    def new_tensor(self, numel, *, blob_bytes=None, alias=None):
        if blob_bytes is not None:
            off = len(self.blob_bytes) // 4
            self.blob_bytes.extend(blob_bytes)
            self.tensors.append({"numel": numel, "arena": 0, "blob": off, "flags": 1})
            return len(self.tensors) - 1
        if alias is not None:
            src = self.tensors[alias]
            self.tensors.append({"numel": numel, "arena": src["arena"], "blob": src["blob"], "flags": src["flags"]})
            return len(self.tensors) - 1
        off = self.arena_floats
        self.arena_floats += numel
        self.tensors.append({"numel": numel, "arena": off, "blob": 0, "flags": 0})
        return len(self.tensors) - 1

    def ensure_blob(self, arr):
        arr = np.asarray(arr, dtype="<f4")
        return self.new_tensor(int(arr.size), blob_bytes=arr.tobytes())

    def emit(self, kind, args):
        if len(args) > 12:
            raise RuntimeError("too many op args")
        args = list(args) + [0] * (12 - len(args))
        self.ops.append([kind] + args)


def convert(model_path: Path, input_shape, input_array, out_dir: Path):
    model = onnx.load(str(model_path))
    graph = model.graph
    inferred = shape_inference.infer_shapes(model)
    inf_shapes = {}
    for vi in list(inferred.graph.value_info) + list(inferred.graph.input) + list(inferred.graph.output):
        dims = [d.dim_value for d in vi.type.tensor_type.shape.dim]
        if dims and all(d > 0 for d in dims):
            inf_shapes[vi.name] = tuple(dims)

    const = {}
    shapes = {}
    for t in graph.initializer:
        arr = numpy_helper.to_array(t)
        const[t.name] = arr
        shapes[t.name] = tuple(arr.shape)

    input_name = graph.input[0].name
    shapes[input_name] = tuple(input_shape)

    def shape_of(name):
        if name in shapes:
            return shapes[name]
        if name in const:
            return tuple(const[name].shape)
        if name in inf_shapes:
            return inf_shapes[name]
        raise RuntimeError(f"unknown shape for {name}")

    runtime_nodes = []
    for node in graph.node:
        op = node.op_type
        if op == "Constant":
            arr = None
            for a in node.attribute:
                if a.name == "value":
                    arr = numpy_helper.to_array(a.t)
                elif a.name == "value_float":
                    arr = np.array([a.f], dtype=np.float32)
                elif a.name == "value_floats":
                    arr = np.array(list(a.floats), dtype=np.float32)
            if arr is None:
                raise RuntimeError("Constant without value")
            const[node.output[0]] = arr
            shapes[node.output[0]] = tuple(arr.shape)
            continue
        # fold shape/control/constant ops. Shape depends only on the static shape.
        if op == "Shape":
            src_shape = shapes.get(node.input[0]) or inf_shapes.get(node.input[0])
            if src_shape is not None:
                for name in node.output:
                    arr = np.array(src_shape, dtype=np.int64)
                    const[name] = arr
                    shapes[name] = tuple(arr.shape)
                continue
        fold_ok = op in FOLDABLE and all((not n) or (n in const) for n in node.input)
        if fold_ok:
            try:
                results = fold_node(node, const, shapes)
            except Exception as exc:
                raise RuntimeError(f"fold {op} failed: {exc}")
            for name, arr in zip(node.output, results):
                const[name] = arr
                shapes[name] = tuple(arr.shape)
            continue
        runtime_nodes.append(node)

    builder = Builder(input_shape, input_array, out_dir)
    builder.name_to_id[input_name] = builder.ensure_blob(input_array)

    def tensor_id(name):
        if name in builder.name_to_id:
            return builder.name_to_id[name]
        if name in const:
            arr = np.asarray(const[name])
            if arr.dtype.kind != "f":
                raise RuntimeError(f"runtime needs non-float const {name} {arr.dtype}")
            tid = builder.ensure_blob(arr.astype(np.float32))
            builder.name_to_id[name] = tid
            return tid
        raise RuntimeError(f"tensor {name} has no producer id")

    op_hist = collections.Counter()
    for node in runtime_nodes:
        op = node.op_type
        attrs = attrs_of(node)
        op_hist[op] += 1
        ins = [n for n in node.input if n]
        if op == "Conv":
            x, w = node.input[0], node.input[1]
            bias = node.input[2] if len(node.input) > 2 and node.input[2] else None
            in_shape = shape_of(x)
            wshape = tuple(const[w].shape)
            if len(in_shape) != 4 or len(wshape) != 4:
                raise RuntimeError(f"conv rank")
            oc, c, kh, kw = wshape
            strides = [int(v) for v in attrs.get("strides", [1, 1])]
            pads = [int(v) for v in attrs.get("pads", [0, 0, 0, 0])]
            kshape = [int(v) for v in attrs.get("kernel_shape", [kh, kw])]
            if kshape != [kh, kw] or kh != kw or pads[0] != pads[1] or pads[2] != pads[3] or pads[0] != pads[2] or strides[0] != strides[1]:
                raise RuntimeError(f"unsupported conv attrs {attrs}")
            h, wd = in_shape[2], in_shape[3]
            stride = strides[0]
            pad = pads[0]
            oh = (h + 2 * pad - kh) // stride + 1
            ow = (wd + 2 * pad - kw) // stride + 1
            out_shape = (in_shape[0], oc, oh, ow)
            ensure_out = out_shape
            if x not in builder.name_to_id:
                raise RuntimeError("conv input missing")
            in_id = tensor_id(x)
            # Pre-pack conv weights into AME FP32 16x16 B tiles (nt, kt) with zero
            # padding to 16-multiple K/OC; tile[ki,ni] = W[nt*16+ni, kt*16+ki].
            w_arr = np.asarray(const[w], dtype=np.float32).reshape(oc, c * kh * kw)
            ktot = c * kh * kw
            kpad = ((ktot + 15) // 16) * 16
            ocpad = ((oc + 15) // 16) * 16
            wtiles = []
            for nt in range(ocpad // 16):
                for kt in range(kpad // 16):
                    tile = np.zeros((16, 16), dtype=np.float32)
                    for ki in range(16):
                        kk = kt * 16 + ki
                        if kk >= ktot:
                            continue
                        for ni in range(16):
                            oc_i = nt * 16 + ni
                            if oc_i < oc:
                                tile[ki, ni] = w_arr[oc_i, kk]
                    wtiles.append(tile.reshape(-1))
            w_id = builder.ensure_blob(np.concatenate(wtiles).astype("<f4"))
            b_id = builder.ensure_blob(np.zeros(oc, dtype=np.float32)) if bias is None else tensor_id(bias)
            out_id = builder.new_tensor(int(np.prod(out_shape)))
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = out_shape
            builder.emit(OP_CONV, [in_id, w_id, b_id, out_id, c, h, wd, oc, kh, stride, pad, 0])
        elif op == "Sigmoid":
            x = node.input[0]
            sh = shape_of(x)
            n = int(np.prod(sh))
            in_id = tensor_id(x)
            out_id = builder.new_tensor(n)
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = sh
            builder.emit(OP_SIGMOID, [in_id, out_id, n])
        elif op in ("Mul", "Add", "Sub", "Div"):
            a, b = node.input[0], node.input[1]
            sa, sb = shape_of(a), shape_of(b)
            out_shape = broadcast_shape(sa, sb)
            n = int(np.prod(out_shape))
            in1, in2 = tensor_id(a), tensor_id(b)
            na = int(np.prod(sa))
            nb = int(np.prod(sb))
            ok = (na == n and n % nb == 0) or (nb == n and n % na == 0)
            if not ok:
                raise RuntimeError(f"binary broadcast unsupported {op} {sa} {sb} -> {out_shape}")
            out_id = builder.new_tensor(n)
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = out_shape
            sub = {"Mul": 0, "Add": 1, "Sub": 2, "Div": 3}[op]
            builder.emit(OP_BINARY, [in1, in2, out_id, n, sub])
        elif op == "Split":
            x = node.input[0]
            sh = shape_of(x)
            axis = int(attrs.get("axis", 0))
            if axis < 0:
                axis += len(sh)
            if len(node.output) != 2 or axis != 1 or sh[0] != 1:
                raise RuntimeError(f"unsupported split {sh} axis={axis} outs={len(node.output)}")
            split_sizes = None
            if len(node.input) > 1 and node.input[1]:
                split_sizes = [int(v) for v in np.asarray(const[node.input[1]]).reshape(-1)]
            if split_sizes is None:
                split_sizes = [sh[axis] // 2, sh[axis] // 2]
            in_id = tensor_id(x)
            off = 0
            out_shapes = []
            out_ids = []
            for name, size in zip(node.output, split_sizes):
                out_sh = (sh[0], size) + tuple(sh[2:])
                out_ids.append(builder.new_tensor(int(np.prod(out_sh))))
                builder.name_to_id[name] = out_ids[-1]
                shapes[name] = out_sh
                out_shapes.append(out_sh)
            if split_sizes[0] != split_sizes[1] or out_shapes[0] != out_shapes[1]:
                raise RuntimeError("split2 requires equal sizes")
            block = int(np.prod(out_shapes[0]))
            builder.emit(OP_SPLIT2, [in_id, out_ids[0], out_ids[1], block])
        elif op == "Concat":
            axis = int(attrs.get("axis", 0))
            in_shapes = [shape_of(n) for n in node.input]
            rank = len(in_shapes[0])
            if axis < 0:
                axis += rank
            out_shape = list(in_shapes[0])
            out_shape[axis] = sum(s[axis] for s in in_shapes)
            out_shape = tuple(out_shape)
            in_ids = [tensor_id(n) for n in node.input]
            if len(in_ids) > 4:
                raise RuntimeError("concat >4 inputs")
            outer = 1
            for d in out_shape[:axis]:
                outer *= d
            sizes = [s[axis] for s in in_shapes]
            out_id = builder.new_tensor(int(np.prod(out_shape)))
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = out_shape
            args = [out_id, len(in_ids), *in_ids] + [0] * (4 - len(in_ids))
            args += [outer, *sizes] + [0] * (4 - len(sizes))
            builder.emit(OP_CONCAT, args)
        elif op == "MaxPool":
            x = node.input[0]
            sh = shape_of(x)
            mins = [int(v) for v in attrs.get("kernel_shape", [3, 3])]
            strides = [int(v) for v in attrs.get("strides", [1, 1])]
            pads = [int(v) for v in attrs.get("pads", [0, 0, 0, 0])]
            if mins[0] != mins[1] or strides[0] != strides[1] or len(set(pads)) != 1:
                raise RuntimeError(f"unsupported maxpool {attrs}")
            k, stride, pad = mins[0], strides[0], pads[0]
            h, w = sh[2], sh[3]
            oh = (h + 2 * pad - k) // stride + 1
            ow = (w + 2 * pad - k) // stride + 1
            out_shape = (sh[0], sh[1], oh, ow)
            in_id = tensor_id(x)
            out_id = builder.new_tensor(int(np.prod(out_shape)))
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = out_shape
            builder.emit(OP_MAXPOOL, [in_id, out_id, sh[1], h, w, k, stride, pad])
        elif op == "Resize":
            x = node.input[0]
            sh = shape_of(x)
            out_shape = inf_shapes.get(node.output[0])
            if out_shape is None or len(out_shape) != 4:
                raise RuntimeError(f"resize output shape unknown for {node.output[0]} {out_shape}")
            c, hin, win = sh[1], sh[2], sh[3]
            hout, wout = out_shape[2], out_shape[3]
            in_id = tensor_id(x)
            out_id = builder.new_tensor(int(np.prod(out_shape)))
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = out_shape
            builder.emit(OP_RESIZE, [in_id, out_id, c, hin, win, hout, wout])
        elif op == "Reshape":
            x = node.input[0]
            in_sh = shape_of(x)
            target = const[node.input[1]]
            out_shape = resolve_reshape(target, in_sh)
            if int(np.prod(out_shape)) != int(np.prod(in_sh)):
                raise RuntimeError("reshape numel mismatch")
            in_id = tensor_id(x)
            out_id = builder.new_tensor(int(np.prod(out_shape)), alias=in_id)
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = out_shape
        elif op == "Transpose":
            x = node.input[0]
            in_sh = shape_of(x)
            perm = [int(v) for v in attrs["perm"]]
            if len(in_sh) != 4 or len(perm) != 4:
                raise RuntimeError("transpose rank")
            out_shape = tuple(in_sh[p] for p in perm)
            in_id = tensor_id(x)
            out_id = builder.new_tensor(int(np.prod(out_shape)))
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = out_shape
            builder.emit(OP_TRANSPOSE, [in_id, out_id, *perm, *in_sh])
        elif op == "Softmax":
            x = node.input[0]
            in_sh = shape_of(x)
            axis = int(attrs.get("axis", -1))
            if axis < 0:
                axis += len(in_sh)
            outer = 1
            for d in in_sh[:axis]:
                outer *= d
            length = in_sh[axis]
            inner = 1
            for d in in_sh[axis + 1:]:
                inner *= d
            in_id = tensor_id(x)
            out_id = builder.new_tensor(int(np.prod(in_sh)))
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = in_sh
            builder.emit(OP_SOFTMAX, [in_id, out_id, length, inner, outer])
        elif op == "Slice":
            x = node.input[0]
            in_sh = shape_of(x)
            starts = [int(v) for v in np.asarray(const[node.input[1]]).reshape(-1)]
            ends = [int(v) for v in np.asarray(const[node.input[2]]).reshape(-1)]
            axes = [int(v) for v in np.asarray(const[node.input[3]]).reshape(-1)] if len(node.input) > 3 and node.input[3] else list(range(len(starts)))
            steps = [int(v) for v in np.asarray(const[node.input[4]]).reshape(-1)] if len(node.input) > 4 and node.input[4] else [1] * len(starts)
            norm = []
            out_shape = list(in_sh)
            for s, e, ax, st in zip(starts, ends, axes, steps):
                if ax < 0:
                    ax += len(in_sh)
                dim = in_sh[ax]
                if s < 0:
                    s += dim
                if e < 0:
                    e += dim
                s = max(0, min(s, dim))
                e = max(0, min(e, dim))
                if st != 1:
                    raise RuntimeError("slice step != 1")
                out_shape[ax] = max(0, (e - s + st - 1) // st)
                norm.append((ax, s, e))
            out_shape = tuple(out_shape)
            if len(in_sh) != 3 or in_sh[0] != 1 or len(norm) != 1 or norm[0][0] != 1:
                raise RuntimeError(f"unsupported slice {in_sh} {norm}")
            _, s, e = norm[0]
            inner = in_sh[2]
            src_off = s * inner
            count = (e - s) * inner
            in_id = tensor_id(x)
            out_id = builder.new_tensor(int(np.prod(out_shape)))
            builder.name_to_id[node.output[0]] = out_id
            shapes[node.output[0]] = out_shape
            builder.emit(OP_SLICE, [in_id, out_id, src_off, 0, count])
        else:
            raise RuntimeError(f"unhandled runtime op {op}")

    # materialize outputs
    output_name = graph.output[0].name
    if output_name not in builder.name_to_id:
        raise RuntimeError(f"output {output_name} not produced")
    out_id = builder.name_to_id[output_name]
    # ensure all shape lookups are populated
    out_numel = builder.tensors[out_id]["numel"]

    # serialize
    header = struct.pack(
        "<8s8I", MAGIC, VERSION, len(builder.tensors), len(builder.ops),
        len(builder.blob_bytes) // 4, builder.arena_floats, out_id,
        builder.name_to_id[input_name], out_numel,
    )
    tensor_table = b"".join(
        struct.pack("<IIII", t["numel"], t["arena"], t["blob"], t["flags"])
        for t in builder.tensors
    )
    op_table = b"".join(struct.pack("<13I", *op) for op in builder.ops)
    program = header + tensor_table + op_table + bytes(builder.blob_bytes)
    out_dir.mkdir(parents=True, exist_ok=True)
    prog_path = out_dir / "yolo64.prog"
    prog_path.write_bytes(program)
    meta = {
        "schema": "simir.yolo-guest-program/0.1",
        "magic": MAGIC.decode(),
        "tensors": len(builder.tensors),
        "ops": len(builder.ops),
        "op_histogram": dict(sorted(op_hist.items())),
        "blob_floats": len(builder.blob_bytes) // 4,
        "blob_bytes": len(builder.blob_bytes),
        "arena_floats": builder.arena_floats,
        "input_name": input_name,
        "input_shape": list(input_shape),
        "input_sha256": hashlib.sha256(builder.input_array.astype("<f4").tobytes()).hexdigest(),
        "output_name": output_name,
        "output_shape": list(shapes[output_name]),
        "output_numel": out_numel,
        "program_bytes": len(program),
        "program_sha256": hashlib.sha256(program).hexdigest(),
        "blob_sha256": hashlib.sha256(bytes(builder.blob_bytes)).hexdigest(),
    }
    (out_dir / "program.json").write_text(json.dumps(meta, indent=2, sort_keys=True) + "\n")
    print(json.dumps(meta, indent=2, sort_keys=True))
    return meta


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--onnx", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--height", type=int, default=64)
    ap.add_argument("--width", type=int, default=64)
    args = ap.parse_args()
    h, w = args.height, args.width
    n = 1 * 3 * h * w
    vals = np.array([((i * 7) % 251) / 256.0 for i in range(n)], dtype=np.float32).reshape(1, 3, h, w)
    convert(Path(args.onnx), (1, 3, h, w), vals, Path(args.out))


if __name__ == "__main__":
    main()
