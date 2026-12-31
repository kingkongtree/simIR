#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
"""Test-only converter: canonical event-layer dump lines from real simIR runs to
TraceRecord JSONL for HCI backend integration testing. Production code never parses
dump text; this fixture adapter exists only to replay real workload evidence into the
canonical test input format."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def parse_domain(tokens: list[str], idx: int) -> tuple[dict, int]:
    # tokens[idx] is "domain=hart" or "domain=accel"
    kind = tokens[idx].split("=", 1)[1] if "=" in tokens[idx] else "hart"
    domain: dict = {"kind": kind}
    i = idx + 1
    while i < len(tokens) and not tokens[i].startswith("layer=") and tokens[i] not in ("fetch", "load", "store"):
        tok = tokens[i]
        if tok.startswith("priv="):
            domain["privilege"] = tok.split("=", 1)[1]
        elif tok.startswith("hart="):
            domain["hart"] = int(tok.split("=", 1)[1], 0)
        elif tok.startswith("asid="):
            domain["asid"] = int(tok.split("=", 1)[1], 0)
        elif tok.startswith("vmid="):
            domain["vmid"] = int(tok.split("=", 1)[1], 0)
        elif tok.startswith("dma="):
            domain["dma_id"] = int(tok.split("=", 1)[1], 0)
        i += 1
    if kind == "hart" and "hart" not in domain:
        domain["hart"] = 0
    if kind == "accelerator" and "dma_id" not in domain:
        domain["dma_id"] = 0
    return domain, i


def convert_line(line: str, last_seq: int) -> dict | None:
    tokens = line.strip().split()
    if not tokens or tokens[0] != "layer=event":
        return None
    fields: dict[str, str] = {}
    bare: list[str] = []
    domain_idx = None
    for i, tok in enumerate(tokens[1:], start=1):
        if tok.startswith("domain="):
            domain_idx = i
            break
        if "=" in tok:
            key, val = tok.split("=", 1)
            fields[key] = val
        else:
            bare.append(tok)
    domain, _ = parse_domain(tokens, domain_idx) if domain_idx is not None else ({"kind": "hart", "hart": 0}, len(tokens))
    seq = int(fields.get("seq", last_seq))
    pc = int(fields.get("pc", "0x0"), 16)
    category = fields.get("category", "")
    if category == "commit":
        insn = fields.get("insn", "0x0")
        next_pc = int(fields.get("next", "0x0"), 16)
        return {"schema": "simir.trace.view/0.1", "seq": seq, "pc": pc, "kind": "commit", "domain": domain, "insn": insn, "next_pc": next_pc}
    if category in ("memory", "device"):
        access = bare[0] if bare else fields.get("access", fields.get("kind", "load"))
        if access not in ("fetch", "load", "store"):
            access = "load"
        attrs = "device" if category == "device" else "ram"
        rec = {
            "schema": "simir.trace.view/0.1",
            "seq": seq,
            "pc": pc,
            "kind": "access",
            "domain": domain,
            "access": access,
            "addr": int(fields.get("addr", "0x0"), 16),
            "width": int(fields.get("width", "0")),
            "attrs": attrs,
        }
        if "value" in fields:
            rec["value"] = int(fields["value"], 16)
        return rec
    if category == "trap":
        rec = {
            "schema": "simir.trace.view/0.1",
            "seq": seq,
            "pc": pc,
            "kind": "trap",
            "domain": domain,
            "cause": int(fields.get("cause", "0x0"), 16),
            "tval": int(fields.get("tval", "0x0"), 16),
            "epc": int(fields.get("epc", "0x0"), 16),
            "next_pc": int(fields.get("next", "0x0"), 16),
        }
        insn = fields.get("insn", "-")
        if insn != "-":
            rec["insn"] = insn
        return rec
    return None


def convert(path: Path, out: Path) -> dict:
    records = []
    skipped = 0
    last_seq = 0
    seqs = set()
    ats = set()
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if not line.strip():
            continue
        rec = convert_line(line, last_seq)
        if rec is None or rec["kind"] not in ("commit", "access", "trap"):
            skipped += 1
            continue
        last_seq = rec["seq"]
        seqs.add(rec["seq"])
        ats.add(rec["kind"])
        records.append(rec)
    records.sort(key=lambda r: (r["seq"], {"commit": 2, "access": 1, "trap": 0}[r["kind"]]))
    out.parent.mkdir(parents=True, exist_ok=True)
    with out.open("w", encoding="utf-8") as fh:
        for rec in records:
            fh.write(json.dumps(rec, sort_keys=True, separators=(",", ":")) + "\n")
    return {
        "input": str(path),
        "output": str(out),
        "records": len(records),
        "skipped": skipped,
        "seq_min": min(seqs) if seqs else 0,
        "seq_max": max(seqs) if seqs else 0,
        "kinds": sorted(ats),
        "bytes": out.stat().st_size,
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="convert real event-layer dump to canonical TraceRecord fixture")
    parser.add_argument("dump")
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)
    summary = convert(Path(args.dump), Path(args.out))
    print(json.dumps(summary, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
