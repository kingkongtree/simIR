#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""GEM5 trace export adapter (TIM-02 G1).

Consumes a simIR event-trace export (`simir timing <elf> --events-out FILE`) and writes a
self-contained GEM5 SE replay input:

  replay.elf           ELF64 little-endian RISC-V binary whose segments carry every
                       committed instruction at its trace PC plus the memory image
                       reconstructed from the trace's load/store access values.
  trace_summary.json   deterministic summary with sha256 provenance.

The adapter is a pure text consumer over the render-only event trace; it never executes
guest code. Non-Hart (accelerator-domain) lines are ignored exactly like the CPU timing
model does. Traces with trap steps cannot be replayed in syscall-emulation mode and fail
closed (exit code 2). Output is deterministic for a fixed input trace.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import struct
import sys
from pathlib import Path

PAGE = 0x1000

ACC_RE = re.compile(
    r"^seq=(\d+)(?: domain=accel:\d+)? (fetch|load|store) "
    r"pc=0x([0-9a-f]+) addr=0x([0-9a-f]+) width=(\d+)(?: value=0x([0-9a-f]+))?$"
)
COMMIT_RE = re.compile(
    r"^seq=(\d+)(?: domain=accel:\d+)? commit pc=0x([0-9a-f]+) next=0x([0-9a-f]+) insn=0x([0-9a-f]+)$"
)
TRAP_RE = re.compile(r"^seq=(\d+)(?: domain=accel:\d+)? trap ")


class AdapterError(Exception):
    """Fail-closed parse or replay-shape error."""


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def parse_trace(text: str) -> dict:
    """Parse the event trace into committed instruction bytes and a memory image."""
    code: dict[int, bytes] = {}
    memory: dict[int, int] = {}
    known: set[int] = set()
    commits = 0
    access_fetches = 0
    loads = 0
    stores = 0
    last_seq = -1
    first_pc: int | None = None
    last_next: int | None = None
    pending_len: dict[int, int] = {}
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith(";"):
            continue
        if line.startswith("; simIR event trace"):
            continue
        trap = TRAP_RE.match(line)
        if trap:
            raise AdapterError(
                f"seq={trap.group(1)}: trap steps are not replayable in GEM5 SE mode"
            )
        commit = COMMIT_RE.match(line)
        access = ACC_RE.match(line)
        if commit is None and access is None:
            raise AdapterError(f"unrecognized trace line: {raw!r}")
        if "domain=accel:" in line:
            continue
        if access is not None:
            seq = int(access.group(1))
            if seq < last_seq:
                raise AdapterError("event sequence numbers must be non-decreasing")
            last_seq = seq
            kind = access.group(2)
            addr = int(access.group(4), 16)
            width = int(access.group(5))
            value = int(access.group(6), 16) if access.group(6) else None
            if width == 0:
                raise AdapterError("access width must be > 0")
            if kind == "fetch":
                pending_len[seq] = width
                access_fetches += 1
            elif kind == "load":
                loads += 1
                if value is not None:
                    for offset in range(width):
                        byte = addr + offset
                        if byte not in known:
                            memory[byte] = (value >> (8 * offset)) & 0xFF
                            known.add(byte)
                else:
                    for offset in range(width):
                        known.add(addr + offset)
            else:
                stores += 1
                if value is not None:
                    for offset in range(width):
                        byte = addr + offset
                        memory[byte] = (value >> (8 * offset)) & 0xFF
                        known.add(byte)
            continue
        seq = int(commit.group(1))
        if seq < last_seq:
            raise AdapterError("event sequence numbers must be non-decreasing")
        last_seq = seq
        pc = int(commit.group(2), 16)
        next_pc = int(commit.group(3), 16)
        insn = int(commit.group(4), 16)
        length = pending_len.get(seq, 4)
        if length not in (2, 4):
            raise AdapterError(f"seq={seq}: unsupported instruction width {length}")
        raw_word = insn & 0xFFFF if length == 2 else insn & 0xFFFF_FFFF
        code[pc] = raw_word.to_bytes(length, "little")
        commits += 1
        if first_pc is None:
            first_pc = pc
        last_next = next_pc
    if commits == 0:
        raise AdapterError("trace has no committed instructions")
    if first_pc is None:
        raise AdapterError("trace has no entry pc")
    return {
        "code": code,
        "memory": memory,
        "commits": commits,
        "fetches": access_fetches,
        "loads": loads,
        "stores": stores,
        "first_pc": first_pc,
        "last_next": last_next if last_next is not None else first_pc,
    }


def build_pages(code: dict[int, bytes], memory: dict[int, int]) -> dict[int, bytearray]:
    pages: dict[int, bytearray] = {}
    for pc, data in code.items():
        page = pc & ~(PAGE - 1)
        buf = pages.setdefault(page, bytearray(PAGE))
        base = pc - page
        buf[base : base + len(data)] = data
    for byte, value in memory.items():
        page = byte & ~(PAGE - 1)
        buf = pages.setdefault(page, bytearray(PAGE))
        buf[byte - page] = value
    return pages


def build_elf(pages: dict[int, bytearray], entry: int) -> bytes:
    """Build a minimal ELF64 RISC-V executable with one RWX PT_LOAD per page."""
    sorted_pages = sorted(pages)
    phoff = 64
    phnum = len(sorted_pages)
    payload_offset = PAGE
    payload_parts: list[bytes] = []
    phdrs: list[bytes] = []
    offset = payload_offset
    for page in sorted_pages:
        data = bytes(pages[page])
        phdrs.append(
            struct.pack(
                "<IIQQQQQQ",
                1,  # PT_LOAD
                7,  # PF_R|PF_W|PF_X
                offset,
                page,
                page,
                len(data),
                len(data),
                PAGE,
            )
        )
        payload_parts.append(data)
        offset += len(data)
    header = bytearray(payload_offset)
    header[0:4] = b"\x7fELF"
    header[4] = 2  # ELFCLASS64
    header[5] = 1  # little endian
    header[6] = 1  # EV_CURRENT
    struct.pack_into("<HHIQQQIHHHHHH", header, 16, 2, 243, 1, entry, phoff, 0, 0, 64, 56, phnum, 64, 0, 0)
    for index, phdr in enumerate(phdrs):
        start = phoff + index * 56
        header[start : start + 56] = phdr
    return bytes(header) + b"".join(payload_parts)


def adapt(trace_path: Path) -> dict:
    text = trace_path.read_text(encoding="utf-8")
    parsed = parse_trace(text)
    pages = build_pages(parsed["code"], parsed["memory"])
    elf = build_elf(pages, parsed["first_pc"])
    summary = {
        "schema": "simir-gem5-trace-adapter-v1",
        "trace_sha256": sha256_bytes(trace_path.read_bytes()),
        "replay_sha256": "",
        "instructions": parsed["commits"],
        "fetches": parsed["fetches"],
        "loads": parsed["loads"],
        "stores": parsed["stores"],
        "entry_pc": f"0x{parsed['first_pc']:x}",
        "last_next_pc": f"0x{parsed['last_next']:x}",
        "pages": [f"0x{page:x}" for page in sorted(pages)],
    }
    summary["replay"] = elf
    return summary


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="trace_adapter.py", description=__doc__)
    parser.add_argument("trace", help="simIR event trace text file")
    parser.add_argument("--out-dir", required=True, help="directory for replay.elf and trace_summary.json")
    args = parser.parse_args(argv)
    out_dir = Path(args.out_dir)
    try:
        result = adapt(Path(args.trace))
    except (AdapterError, OSError) as error:
        print(f"[gem5-adapter] FAIL: {error}", file=sys.stderr)
        return 2
    elf = result.pop("replay")
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "replay.elf").write_bytes(elf)
    result["replay_sha256"] = sha256_bytes(elf)
    (out_dir / "trace_summary.json").write_text(
        json.dumps(result, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(
        f"[gem5-adapter] instructions={result['instructions']} entry={result['entry_pc']} "
        f"pages={len(result['pages'])} replay_sha256={result['replay_sha256'][:16]}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
