#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
"""Deterministic small complete BERT encoder exported to fixed-shape ONNX + AME guest program."""
from __future__ import annotations

import argparse
import hashlib
import json
import struct
from pathlib import Path

import numpy as np
import torch
import torch.nn as nn

V = 128
D = 128
T = 32
L = 4
H = 4
HD = D // H
FF = 256
SEED = 20261230
MAGIC = b"BERT128P"


class Layer(nn.Module):
    def __init__(self):
        super().__init__()
        self.ln1 = nn.LayerNorm(D)
        self.qkv = nn.Linear(D, 3 * D)
        self.out_proj = nn.Linear(D, D)
        self.ln2 = nn.LayerNorm(D)
        self.fc1 = nn.Linear(D, FF)
        self.fc2 = nn.Linear(FF, D)


class BertSmall(nn.Module):
    def __init__(self):
        super().__init__()
        self.token_emb = nn.Embedding(V, D)
        self.pos_emb = nn.Embedding(T, D)
        self.type_emb = nn.Embedding(2, D)
        self.emb_ln = nn.LayerNorm(D)
        self.layers = nn.ModuleList([Layer() for _ in range(L)])
        self.pooler = nn.Linear(D, D)

    def forward(self, input_ids):
        t = input_ids.shape[1]
        x = self.token_emb(input_ids)
        pos = self.pos_emb(torch.arange(t, dtype=torch.int64, device=input_ids.device))
        typ = self.type_emb(torch.zeros_like(input_ids))
        x = self.emb_ln(x + pos.unsqueeze(0) + typ)
        for layer in self.layers:
            h = layer.ln1(x)
            qkv = layer.qkv(h)
            q, k, v = torch.chunk(qkv, 3, dim=-1)
            q = q.reshape(1, t, H, HD).transpose(1, 2)
            k = k.reshape(1, t, H, HD).transpose(1, 2)
            v = v.reshape(1, t, H, HD).transpose(1, 2)
            scores = torch.matmul(q, k.transpose(-1, -2)) / (HD ** 0.5)
            probs = torch.softmax(scores, dim=-1)
            ctx = torch.matmul(probs, v).transpose(1, 2).reshape(1, t, D)
            x = x + layer.out_proj(ctx)
            h2 = layer.ln2(x)
            hff = layer.fc1(h2)
            hff = 0.5 * hff * (1.0 + torch.tanh(0.7978845608028654 * (hff + 0.044715 * hff * hff * hff)))
            ff = layer.fc2(hff)
            x = x + ff
        return torch.tanh(self.pooler(x[:, 0, :]))


def init_model() -> BertSmall:
    torch.manual_seed(SEED)
    model = BertSmall()
    with torch.no_grad():
        for m in model.modules():
            if isinstance(m, nn.Linear):
                nn.init.normal_(m.weight, mean=0.0, std=0.05)
                nn.init.zeros_(m.bias)
            elif isinstance(m, nn.Embedding):
                nn.init.normal_(m.weight, mean=0.0, std=0.05)
            elif isinstance(m, nn.LayerNorm):
                nn.init.ones_(m.weight)
                nn.init.zeros_(m.bias)
    model.eval()
    return model


def input_ids() -> torch.Tensor:
    return torch.tensor([(i * 7 + 3) % V for i in range(T)], dtype=torch.int64).reshape(1, T)


def pack_linear(weight: np.ndarray, out_dim: int, in_dim: int) -> np.ndarray:
    """Pack W[out,in] into AME 16x16 tiles B[k,n] = W[n,k], order (n_tile, k_tile)."""
    assert weight.shape == (out_dim, in_dim)
    assert out_dim % 16 == 0 and in_dim % 16 == 0
    tiles = []
    for nt in range(out_dim // 16):
        for kt in range(in_dim // 16):
            tile = np.zeros((16, 16), dtype="<f4")
            for ki in range(16):
                for ni in range(16):
                    tile[ki, ni] = weight[nt * 16 + ni, kt * 16 + ki]
            tiles.append(tile.reshape(-1))
    return np.concatenate(tiles).astype("<f4")


def emit_prog(model: BertSmall, ids: np.ndarray, out_path: Path) -> dict:
    sd = {k: v.detach().cpu().numpy().astype("<f4") for k, v in model.state_dict().items()}
    floats: list[np.ndarray] = []
    names: list[str] = []

    def add(name: str, arr: np.ndarray):
        arr = np.asarray(arr, dtype="<f4").reshape(-1)
        floats.append(arr)
        names.append(name)
        return name, arr

    add("token_emb", sd["token_emb.weight"])
    add("pos_emb", sd["pos_emb.weight"])
    add("type_row0", sd["type_emb.weight"][0])
    add("emb_ln_w", sd["emb_ln.weight"])
    add("emb_ln_b", sd["emb_ln.bias"])
    for layer in range(L):
        p = f"layers.{layer}."
        add(f"l{layer}.ln1_w", sd[p + "ln1.weight"])
        add(f"l{layer}.ln1_b", sd[p + "ln1.bias"])
        add(f"l{layer}.qkv_b", sd[p + "qkv.bias"])
        add(f"l{layer}.out_b", sd[p + "out_proj.bias"])
        add(f"l{layer}.ln2_w", sd[p + "ln2.weight"])
        add(f"l{layer}.ln2_b", sd[p + "ln2.bias"])
        add(f"l{layer}.fc1_b", sd[p + "fc1.bias"])
        add(f"l{layer}.fc2_b", sd[p + "fc2.bias"])
        add(f"l{layer}.qkv_w", pack_linear(sd[p + "qkv.weight"], 3 * D, D))
        add(f"l{layer}.out_w", pack_linear(sd[p + "out_proj.weight"], D, D))
        add(f"l{layer}.fc1_w", pack_linear(sd[p + "fc1.weight"], FF, D))
        add(f"l{layer}.fc2_w", pack_linear(sd[p + "fc2.weight"], D, FF))
    add("pooler_w", pack_linear(sd["pooler.weight"], D, D))
    add("pooler_b", sd["pooler.bias"])

    # Fixed weight order documented in tests/linux/workloads/bert_guest.c.
    hdr = bytearray()
    hdr += MAGIC
    hdr += struct.pack(
        "<10I",
        1,
        V,
        D,
        T,
        L,
        H,
        HD,
        FF,
        T * 0,
        0,
    )
    hdr += b"".join(struct.pack("<I", int(x)) for x in ids.reshape(-1).tolist())
    hdr += struct.pack("<I", sum(len(x) for x in floats))
    blob = b"".join(x.tobytes() for x in floats)
    out_path.write_bytes(bytes(hdr) + blob)
    offsets = {}
    off = 0
    for name, arr in zip(names, floats):
        offsets[name] = [off, int(arr.size)]
        off += int(arr.size)
    return {
        "path": str(out_path),
        "sha256": hashlib.sha256(out_path.read_bytes()).hexdigest(),
        "bytes": out_path.stat().st_size,
        "header_bytes": len(hdr),
        "floats": off,
        "sections": offsets,
    }


def _fnv(data: bytes) -> int:
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    args = ap.parse_args()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    model = init_model()
    ids = input_ids()
    with torch.no_grad():
        golden = model(ids).numpy().astype("<f4")
    (out / "bert-golden-torch.bin").write_bytes(golden.tobytes())
    onnx_path = out / "bert.onnx"
    torch.onnx.export(
        model,
        (ids,),
        str(onnx_path),
        opset_version=17,
        input_names=["input_ids"],
        output_names=["pooler"],
        dynamo=False,
        do_constant_folding=True,
    )
    ids_literal = "1x32xi64=[" + ",".join(str(int(x)) for x in ids.reshape(-1).tolist()) + "]"
    (out / "bert-input.txt").write_text(ids_literal + "\n")
    prog_info = emit_prog(model, ids.numpy(), out / "bert.prog")
    meta = {
        "vocab": V,
        "hidden": D,
        "seq": T,
        "layers": L,
        "heads": H,
        "head_dim": HD,
        "ffn": FF,
        "seed": SEED,
        "input_ids": [int(x) for x in ids.reshape(-1).tolist()],
        "onnx_sha256": hashlib.sha256(onnx_path.read_bytes()).hexdigest(),
        "torch_output_sha256": hashlib.sha256(golden.tobytes()).hexdigest(),
        "torch_output_fnv1a64": hex(_fnv(golden.tobytes())),
        "prog": prog_info,
    }
    (out / "meta.json").write_text(json.dumps(meta, indent=2) + "\n")
    print(json.dumps({k: v for k, v in meta.items() if k != "prog"}, indent=2))
    print("prog", prog_info["sha256"], prog_info["bytes"], prog_info["floats"])


if __name__ == "__main__":
    main()
