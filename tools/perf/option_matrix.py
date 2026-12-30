#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Controlled acceleration/timing option matrix (stdlib only).

Modes:
  run     tiny bare-metal ELF x acceleration option configs x reps
  timing  tiny bare-metal ELF x timing option configs x reps
  boot    Linux workload manifest x acceleration option configs x reps

Every group is repeated at least three times by default and averaged; deterministic
counters (steps/traps/checksum/timing instructions) are verified identical where the
option contract requires it. JSON and Markdown results are written for docs and review.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
import os
import platform
import re
import statistics
import struct
import subprocess
import sys
import time
from pathlib import Path

DEFAULT_REPS = 3
DEFAULT_MAX_STEPS = 2_000_000
DEFAULT_TIMING_STEPS = 200_000

STOP_RE = re.compile(
    r"simir: boot stop=Marker\(\"([^\"]+)\"\) steps=(\d+) traps=(\d+) pc=0x([0-9a-f]+)"
)
CHECKSUM_RE = re.compile(r"checksum=0x([0-9a-f]+)")
TIMING_RE = re.compile(
    r"timing: cycles=(\d+) instructions=(\d+) traps=(\d+) ipc=([0-9.]+) cpi=([0-9.]+)"
)
STALL_RE = re.compile(
    r"stalls: load_use=(\d+) operand_wait=(\d+) memory_busy=(\d+) "
    r"fetch_latency_extra=(\d+) redirect_blocked=(\d+)"
)
QUEUE_RE = re.compile(
    r"queue: cycles=(\d+) commands=(\d+) uops=(\d+) traps=(\d+) ipc=([0-9.]+) cpi=([0-9.]+)"
)
QUEUE_OCC_RE = re.compile(
    r"queue-occupancy: cq_peak=(\d+) uq_peak=(\d+) rs_peak=(\d+) rob_peak=(\d+)"
)
QUEUE_STALL_RE = re.compile(
    r"queue-stalls: fetch_latency_extra=(\d+) memory_busy=(\d+) command_queue_full=(\d+) "
    r"rob_full=(\d+) uop_queue_full=(\d+) reservation_full=(\d+) issue_busy=(\d+) "
    r"scoreboard_wait=(\d+) throughput_wait=(\d+) redirect_blocked=(\d+)"
)
TLB_RE = re.compile(
    r"tlb: accesses=(\d+) hits=(\d+) misses=(\d+) walks=(\d+) walk_cycles=(\d+)"
)
CONTENTION_RE = re.compile(
    r"contention: harts=(\d+) shared_ports=(\d+) shared_accesses=(\d+) contention_cycles=(\d+)"
)
HAZARD_RE = re.compile(
    r"hazards: store_buffer_full=(\d+) store_forwarded=(\d+) "
    r"store_buffer_drained=(\d+) structural_hazard=(\d+)"
)
CACHE_MODEL_RE = re.compile(
    r"cache-model: mshr_wait_cycles=(\d+) prefetches_l1i=(\d+) prefetches_l1d=(\d+) "
    r"prefetches_l2=(\d+) prefetches_l3=(\d+)"
)
QUEUE_CACHE_MODEL_RE = re.compile(
    r"queue-cache-model: mshr_wait_cycles=(\d+) prefetches_l1i=(\d+) prefetches_l1d=(\d+) "
    r"prefetches_l2=(\d+) prefetches_l3=(\d+)"
)

# Acceleration configs: every accuracy/speed preset plus per-leaf ablations.
ACCEL_CONFIGS = [
    ("reference+timing", ["--accuracy", "timing", "--speed", "reference"]),
    ("reference+events", ["--accuracy", "events", "--speed", "reference"]),
    ("reference+state", ["--accuracy", "state", "--speed", "reference"]),
    ("semantic+timing", ["--accuracy", "timing", "--speed", "semantic"]),
    ("semantic+events", ["--accuracy", "events", "--speed", "semantic"]),
    ("semantic+state", ["--accuracy", "state", "--speed", "semantic"]),
    ("relaxed+state", ["--accuracy", "state", "--speed", "relaxed"]),
    ("native+state", ["--accuracy", "state", "--speed", "native"]),
    (
        "semantic-timing-no-ram-page-cache",
        ["--accuracy", "timing", "--speed", "semantic", "--no-accel", "ram-page-cache"],
    ),
    (
        "semantic-timing-no-irq-cache",
        ["--accuracy", "timing", "--speed", "semantic", "--no-accel", "irq-cache"],
    ),
    (
        "semantic-timing-no-effects-fusion",
        ["--accuracy", "timing", "--speed", "semantic", "--no-accel", "effects-fusion"],
    ),
    (
        "semantic-timing-no-direct-memory",
        ["--accuracy", "timing", "--speed", "semantic", "--no-accel", "direct-memory"],
    ),
    (
        "semantic-timing-no-hostsimd",
        ["--accuracy", "timing", "--speed", "semantic", "--no-accel", "hostsimd"],
    ),
    (
        "relaxed-state-no-wfi-idle",
        ["--accuracy", "state", "--speed", "relaxed", "--no-accel", "wfi-idle-fast-forward"],
    ),
    (
        "relaxed-state-no-parallel-batch",
        ["--accuracy", "state", "--speed", "relaxed", "--no-accel", "parallel-batch"],
    ),
]

TIMING_CONFIGS = [
    ("default", []),
    ("no-forwarding", ["--no-forwarding"]),
    ("branch-resolve-id", ["--branch-resolve", "id"]),
    ("line-bytes-32", ["--line-bytes", "32"]),
    ("line-bytes-128", ["--line-bytes", "128"]),
    ("l1i-8k", ["--l1i-kib", "8"]),
    ("l1d-8k", ["--l1d-kib", "8"]),
    ("l2-off", ["--l2-kib", "0"]),
    ("l2-64k", ["--l2-kib", "64"]),
    ("l3-off", ["--l3-kib", "0"]),
    ("l1-latency-2", ["--l1-latency", "2"]),
    ("l2-latency-16", ["--l2-latency", "16"]),
    ("l3-latency-40", ["--l3-latency", "40"]),
    ("memory-latency-200", ["--memory-latency", "200"]),
    (
        "combo-no-fwd-branch-id-l1d8-l2lat16-mem200",
        [
            "--no-forwarding",
            "--branch-resolve",
            "id",
            "--l1d-kib",
            "8",
            "--l2-latency",
            "16",
            "--memory-latency",
            "200",
        ],
    ),
    # Decoupled command/uop queue + ROB local model (ADR 0026). These rows exercise the
    # optional sub-model and must keep the 5-stage `timing:` columns identical to `default`.
    ("queue-default", ["--queue"]),
    ("queue-rob4", ["--queue", "--rob-depth", "4"]),
    ("queue-rs2", ["--queue", "--rs-depth", "2"]),
    ("queue-issue1", ["--queue", "--issue-width", "1"]),
    ("queue-no-scoreboard", ["--queue", "--no-scoreboard"]),
    ("queue-memory-hook-50", ["--queue", "--memory-hook", "50"]),
]

# Memory-system, hazard, TLB, and multi-hart contention rows (kept separate from the default
# matrix so the pinned default capture stays reproducible; selected with --configs).
TIMING_MEMORY_CONFIGS = [
    ("hazard-store-buffer", ["--store-buffer", "8"]),
    ("hazard-store-forward", ["--store-buffer", "8", "--store-forwarding"]),
    ("hazard-single-port", ["--memory-ports", "1"]),
    ("tlb-8x4k-walk20", ["--tlb", "--tlb-entries", "8", "--tlb-walk-latency", "20"]),
    ("multihart-2", ["--multihart", "2"]),
    (
        "cache-prefetch-next",
        [
            "--l1-prefetch",
            "next-line",
            "--l2-prefetch",
            "next-line",
            "--prefetch-degree",
            "2",
            "--prefetch-on-miss",
        ],
    ),
    (
        "cache-prefetch-stride",
        [
            "--l1-prefetch",
            "stride",
            "--l2-prefetch",
            "stride",
            "--prefetch-degree",
            "4",
            "--prefetch-on-miss",
        ],
    ),
    ("cache-replacement-fifo", ["--replacement", "fifo"]),
    ("cache-no-write-allocate", ["--no-write-allocate"]),
    ("cache-writeback-clean", ["--writeback-clean"]),
    ("cache-sequential", ["--l1-sequential", "--l2-sequential"]),
    (
        "cache-response-latency",
        ["--l1-response-latency", "4", "--l2-response-latency", "4"],
    ),
    (
        "queue-mshr-1",
        ["--queue", "--l1-mshrs", "1", "--mshr-targets", "1"],
    ),
    ("cache-memory-channels-2", ["--multihart", "2", "--memory-channels", "2"]),
]


def enc_i(imm: int, rs1: int, funct3: int, rd: int, opcode: int) -> int:
    return ((imm & 0xFFF) << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode


def enc_s(imm: int, rs2: int, rs1: int, funct3: int, opcode: int) -> int:
    return (
        (((imm >> 5) & 0x7F) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | ((imm & 0x1F) << 7)
        | opcode
    )


def enc_b(imm: int, rs2: int, rs1: int, funct3: int, opcode: int) -> int:
    u = imm & 0x1FFF
    return (
        (((u >> 12) & 1) << 31)
        | (((u >> 5) & 0x3F) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (((u >> 1) & 0xF) << 8)
        | (((u >> 11) & 1) << 7)
        | opcode
    )


def enc_r(funct7: int, rs2: int, rs1: int, funct3: int, rd: int, opcode: int) -> int:
    return (
        ((funct7 & 0x7F) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (rd << 7)
        | opcode
    )


def tiny_elf(code: list[int], entry: int = 0x8000_0000) -> bytes:
    """Minimal 64-bit little-endian RISC-V ELF with one PT_LOAD segment."""
    payload = b"".join(struct.pack("<I", word) for word in code)
    phoff = 64
    phentsize = 56
    code_off = phoff + phentsize
    out = bytearray(code_off + len(payload))
    out[0:4] = b"\x7fELF"
    out[4] = 2  # ELFCLASS64
    out[5] = 1  # little endian
    out[6] = 1  # EV_CURRENT
    struct.pack_into("<HHI", out, 16, 2, 243, 1)  # ET_EXEC, EM_RISCV, version
    struct.pack_into("<Q", out, 24, entry)
    struct.pack_into("<Q", out, 32, phoff)
    struct.pack_into("<HHH", out, 52, 64, phentsize, 1)
    struct.pack_into("<II", out, phoff, 1, 5)  # PT_LOAD, PF_R|PF_X
    struct.pack_into("<QQQQQQ", out, phoff + 8, code_off, entry, entry, len(payload), len(payload), 0x1000)
    out[code_off:] = payload
    return bytes(out)


def programs() -> dict[str, list[int]]:
    # spin: addi t0, t0, 1; jal x0, -4
    spin = [0x0012_8293, 0xFFDF_F06F]
    # mem_loop: load/store mix on one RAM word
    mem = [
        0x0010_0513,  # addi a0, x0, 1
        0x01F5_1513,  # slli a0, a0, 31
        0x1005_0513,  # addi a0, a0, 0x100
        0x0012_8293,  # addi t0, t0, 1
        0x0055_2023,  # sw t0, 0(a0)
        0x0005_2283,  # lw t0, 0(a0)
        0xFF5F_F06F,  # jal x0, -12
    ]
    # wfi_idle: wfi; jal x0, -4
    wfi_idle = [0x1050_0073, 0xFFDF_F06F]
    # working_set: scan 1024 x 64-byte lines at 0x80000100, load/add/store each
    working = [
        enc_i(1, 0, 0, 5, 0x13),  # addi t0, x0, 1
        0x01F2_9293,  # slli t0, t0, 31
        enc_i(0x100, 5, 0, 5, 0x13),  # addi t0, t0, 0x100
        enc_i(0, 0, 0, 6, 0x13),  # addi t1, x0, 0
        enc_i(1024, 0, 0, 7, 0x13),  # addi t2, x0, 1024
        enc_i(0, 0, 0, 28, 0x13),  # addi t3, x0, 0
        # loop:
        enc_i(0, 5, 2, 29, 0x03),  # lw t4, 0(t0)
        enc_i(1, 29, 0, 29, 0x13),  # addi t4, t4, 1
        enc_s(0, 29, 5, 2, 0x23),  # sw t4, 0(t0)
        enc_i(64, 5, 0, 5, 0x13),  # addi t0, t0, 64
        enc_i(1, 6, 0, 6, 0x13),  # addi t1, t1, 1
        enc_b(-20, 7, 6, 4, 0x63),  # blt t1, t2, loop
        0x0000_006F,  # jal x0, 0
    ]
    # store_load: repeatedly stream 1024 x 64-byte lines with a store followed by a load to
    # the same address (store-buffer drain, forwarding, and backpressure probe).
    store_load = [
        enc_i(1, 0, 0, 5, 0x13),  # addi t0, x0, 1
        0x01F2_9293,  # slli t0, t0, 31
        enc_i(0x100, 5, 0, 5, 0x13),  # addi t0, t0, 0x100
        enc_i(0, 0, 0, 9, 0x13),  # addi s1, x0, 0 (store value)
        enc_i(1024, 0, 0, 7, 0x13),  # addi t2, x0, 1024
        enc_i(1, 0, 0, 30, 0x13),  # addi t5, x0, 1
        enc_i(16, 30, 1, 30, 0x13),  # slli t5, t5, 16 (1024 lines * 64 bytes)
        # outer:
        enc_i(0, 0, 0, 6, 0x13),  # addi t1, x0, 0
        # inner:
        enc_s(0, 9, 5, 2, 0x23),  # sw s1, 0(t0)
        enc_i(0, 5, 2, 29, 0x03),  # lw t4, 0(t0)
        enc_i(64, 5, 0, 5, 0x13),  # addi t0, t0, 64
        enc_i(1, 6, 0, 6, 0x13),  # addi t1, t1, 1
        enc_b(-16, 7, 6, 4, 0x63),  # blt t1, t2, inner
        enc_r(0x20, 30, 5, 0, 5, 0x33),  # sub t0, t0, t5
        enc_b(-28, 0, 0, 0, 0x63),  # beq x0, x0, outer
    ]
    # tlb_scan: repeatedly cycle over 64 pages (4 KiB stride) with one load per page so a
    # small TLB misses on every load while the touched lines stay resident in the default L1D.
    tlb_scan = [
        enc_i(1, 0, 0, 5, 0x13),  # addi t0, x0, 1
        0x01F2_9293,  # slli t0, t0, 31
        enc_i(0x100, 5, 0, 5, 0x13),  # addi t0, t0, 0x100
        enc_i(1, 0, 0, 28, 0x13),  # addi t3, x0, 1
        enc_i(12, 28, 1, 28, 0x13),  # slli t3, t3, 12 (4096-byte page stride)
        enc_i(1, 0, 0, 30, 0x13),  # addi t5, x0, 1
        enc_i(18, 30, 1, 30, 0x13),  # slli t5, t5, 18 (64 pages * 4096)
        enc_i(64, 0, 0, 7, 0x13),  # addi t2, x0, 64
        # outer:
        enc_i(0, 0, 0, 6, 0x13),  # addi t1, x0, 0
        # inner:
        enc_i(0, 5, 2, 29, 0x03),  # lw t4, 0(t0)
        enc_r(0, 28, 5, 0, 5, 0x33),  # add t0, t0, t3
        enc_i(1, 6, 0, 6, 0x13),  # addi t1, t1, 1
        enc_b(-12, 7, 6, 4, 0x63),  # blt t1, t2, inner
        enc_r(0x20, 30, 5, 0, 5, 0x33),  # sub t0, t0, t5
        enc_b(-24, 0, 0, 0, 0x63),  # beq x0, x0, outer
    ]
    # load_stream: 32 unrolled loads to distinct cold lines (no branches) so several
    # misses are in flight at once (MSHR capacity/MLP probe), then a self loop.
    load_stream = [
        enc_i(1, 0, 0, 5, 0x13),  # addi t0, x0, 1
        0x01F2_9293,  # slli t0, t0, 31
        enc_i(0x100, 5, 0, 5, 0x13),  # addi t0, t0, 0x100
    ]
    for _ in range(32):
        load_stream.append(enc_i(0, 5, 2, 29, 0x03))  # lw t4, 0(t0)
        load_stream.append(enc_i(64, 5, 0, 5, 0x13))  # addi t0, t0, 64
    load_stream.append(0x0000_006F)  # jal x0, 0
    return {
        "spin": spin,
        "mem_loop": mem,
        "working_set": working,
        "wfi_idle": wfi_idle,
        "store_load": store_load,
        "tlb_scan": tlb_scan,
        "load_stream": load_stream,
    }


def write_programs(dir_path: Path) -> dict[str, Path]:
    dir_path.mkdir(parents=True, exist_ok=True)
    paths: dict[str, Path] = {}
    for name, code in programs().items():
        path = dir_path / f"{name}.elf"
        path.write_bytes(tiny_elf(code))
        paths[name] = path
    return paths


def parse_manifest(text: str) -> dict[str, dict]:
    entries: dict[str, dict] = {}
    current: dict | None = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            name = line[1:-1].strip()
            current = {"name": name}
            entries[name] = current
            continue
        if current is None or "=" not in line:
            raise ValueError(f"bad manifest line: {raw!r}")
        key, value = line.split("=", 1)
        current[key.strip()] = value.strip()
    return entries


def parse_markers(output: str, expected: list[str]) -> bool:
    lines = [line.strip() for line in output.splitlines()]
    return all(any(line.startswith(marker) for line in lines) for marker in expected)


def sha256_file(path: str | Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def build_identity(simir: str) -> dict:
    proc = subprocess.run([simir, "--version"], text=True, capture_output=True)
    return {
        "version_line": proc.stdout.strip(),
        "rc": proc.returncode,
    }


def host_identity() -> dict:
    load = [round(v, 2) for v in os.getloadavg()] if hasattr(os, "getloadavg") else []
    return {
        "node": platform.node(),
        "machine": platform.machine(),
        "system": platform.system(),
        "release": platform.release(),
        "logical_cpus": os.cpu_count() or 0,
        "load_average": load,
    }


def run_cmd(cmd: list[str], timeout: float | None = None) -> tuple[subprocess.CompletedProcess[str], float]:
    started = time.monotonic()
    proc = subprocess.run(cmd, text=True, capture_output=True, timeout=timeout)
    return proc, time.monotonic() - started


def run_boot_one(args: argparse.Namespace, entry: dict, config: str, flags: list[str], rep: int) -> dict:
    cmd = [
        args.simir,
        "boot",
        "linux",
        "--bios",
        args.bios,
        "--kernel",
        args.kernel,
        "--workload",
        entry["name"],
        "--manifest",
        args.manifest,
        "--max-steps",
        str(args.max_steps),
        *flags,
    ]
    if entry.get("initrd") == "required":
        cmd += ["--initrd", args.initrd_paths[entry["name"]]]
    else:
        cmd += ["--rootfs", args.rootfs]
    proc, wall = run_cmd(cmd)
    stop = STOP_RE.search(proc.stderr)
    checksum_match = CHECKSUM_RE.search(proc.stdout)
    expected = [m.strip() for m in entry["markers"].split(",") if m.strip()]
    row = {
        "workload": entry["name"],
        "config": config,
        "rep": rep,
        "rc": proc.returncode,
        "stop_marker": stop.group(1) if stop else None,
        "expected_stop_marker": entry["stop_marker"],
        "steps": int(stop.group(2)) if stop else None,
        "traps": int(stop.group(3)) if stop else None,
        "pc": stop.group(4) if stop else None,
        "checksum": checksum_match.group(1) if checksum_match else None,
        "markers_ok": parse_markers(proc.stdout, expected),
        "wall_s": round(wall, 3),
        "stderr_tail": proc.stderr.strip().splitlines()[-1] if proc.stderr.strip() else "",
    }
    if args.raw_dir:
        raw = Path(args.raw_dir)
        raw.mkdir(parents=True, exist_ok=True)
        stem = f"{entry['name']}-{config}-r{rep}"
        (raw / f"{stem}.out").write_text(proc.stdout, encoding="utf-8")
        (raw / f"{stem}.err").write_text(proc.stderr, encoding="utf-8")
    return row


def run_tiny_one(
    args: argparse.Namespace, mode: str, program: str, elf: Path, config: str, flags: list[str], rep: int
) -> dict:
    if mode == "run":
        cmd = [
            args.simir,
            "run",
            str(elf),
            "--max-steps",
            str(args.max_steps),
            *flags,
        ]
    else:
        cmd = [
            args.simir,
            "timing",
            str(elf),
            "--max-steps",
            str(args.timing_steps),
            *flags,
        ]
    proc, wall = run_cmd(cmd)
    row: dict = {
        "program": program,
        "config": config,
        "rep": rep,
        "rc": proc.returncode,
        "wall_s": round(wall, 4),
    }
    if mode == "run":
        m = re.search(r"guest (PASS|FAIL).*?steps=(\d+) traps=(\d+)", proc.stderr)
        if m:
            row.update(status=m.group(1), steps=int(m.group(2)), traps=int(m.group(3)))
        else:
            m2 = re.search(r"guest did not exit within \d+ steps \(pc=0x[0-9a-f]+ traps=(\d+)\)", proc.stderr)
            row.update(status="MAX_STEPS", steps=args.max_steps, traps=int(m2.group(1)) if m2 else None)
    else:
        t = TIMING_RE.search(proc.stdout)
        s = STALL_RE.search(proc.stdout)
        if t:
            row.update(
                cycles=int(t.group(1)),
                instructions=int(t.group(2)),
                traps=int(t.group(3)),
                ipc=float(t.group(4)),
                cpi=float(t.group(5)),
            )
        if s:
            row.update(
                load_use=int(s.group(1)),
                operand_wait=int(s.group(2)),
                memory_busy=int(s.group(3)),
                fetch_latency_extra=int(s.group(4)),
                redirect_blocked=int(s.group(5)),
            )
        q = QUEUE_RE.search(proc.stdout)
        qo = QUEUE_OCC_RE.search(proc.stdout)
        qs = QUEUE_STALL_RE.search(proc.stdout)
        if q:
            row.update(
                queue_cycles=int(q.group(1)),
                queue_commands=int(q.group(2)),
                queue_uops=int(q.group(3)),
                queue_traps=int(q.group(4)),
                queue_ipc=float(q.group(5)),
                queue_cpi=float(q.group(6)),
            )
        if qo:
            row.update(
                cq_peak=int(qo.group(1)),
                uq_peak=int(qo.group(2)),
                rs_peak=int(qo.group(3)),
                rob_peak=int(qo.group(4)),
            )
        if qs:
            row.update(
                scoreboard_wait=int(qs.group(8)),
                throughput_wait=int(qs.group(9)),
                queue_rob_full=int(qs.group(4)),
                queue_reservation_full=int(qs.group(6)),
            )
        tlb = TLB_RE.search(proc.stdout)
        if tlb:
            row.update(
                tlb_accesses=int(tlb.group(1)),
                tlb_hits=int(tlb.group(2)),
                tlb_misses=int(tlb.group(3)),
                tlb_walks=int(tlb.group(4)),
                tlb_walk_cycles=int(tlb.group(5)),
            )
        contention = CONTENTION_RE.search(proc.stdout)
        if contention:
            row.update(
                contention_harts=int(contention.group(1)),
                contention_shared_ports=int(contention.group(2)),
                contention_shared_accesses=int(contention.group(3)),
                contention_cycles=int(contention.group(4)),
            )
        hazards = HAZARD_RE.search(proc.stdout)
        if hazards:
            row.update(
                hazard_store_buffer_full=int(hazards.group(1)),
                hazard_store_forwarded=int(hazards.group(2)),
                hazard_store_buffer_drained=int(hazards.group(3)),
                hazard_structural=int(hazards.group(4)),
            )
        cache_model = CACHE_MODEL_RE.search(proc.stdout)
        if cache_model:
            row.update(
                cache_mshr_wait=int(cache_model.group(1)),
                cache_prefetches_l1i=int(cache_model.group(2)),
                cache_prefetches_l1d=int(cache_model.group(3)),
                cache_prefetches_l2=int(cache_model.group(4)),
                cache_prefetches_l3=int(cache_model.group(5)),
            )
        queue_cache_model = QUEUE_CACHE_MODEL_RE.search(proc.stdout)
        if queue_cache_model:
            row.update(
                queue_cache_mshr_wait=int(queue_cache_model.group(1)),
                queue_cache_prefetches_l1d=int(queue_cache_model.group(3)),
            )
    return row


def aggregate(rows: list[dict], keys: tuple[str, ...], metric: str) -> list[dict]:
    groups: dict[tuple, list[dict]] = {}
    for row in rows:
        groups.setdefault(tuple(row[k] for k in keys), []).append(row)
    out = []
    for key, items in sorted(groups.items()):
        walls = [item["wall_s"] for item in items if "wall_s" in item]
        entry = {k: v for k, v in zip(keys, key)}
        entry["reps"] = len(items)
        if walls:
            entry["wall_mean_s"] = round(statistics.mean(walls), 4)
            entry["wall_min_s"] = round(min(walls), 4)
            entry["wall_max_s"] = round(max(walls), 4)
            entry["wall_stdev_s"] = round(statistics.stdev(walls), 4) if len(walls) > 1 else 0.0
        for field in (
            "steps",
            "traps",
            "cycles",
            "instructions",
            "ipc",
            "cpi",
            "checksum",
            "queue_cycles",
            "queue_commands",
            "queue_uops",
            "queue_ipc",
            "queue_cpi",
            "cq_peak",
            "uq_peak",
            "rs_peak",
            "rob_peak",
        ):
            vals = [item[field] for item in items if item.get(field) is not None]
            if vals:
                entry[field] = round(statistics.mean(vals), 4) if field in ("ipc", "cpi", "queue_ipc", "queue_cpi") else vals[0]
                entry[f"{field}_distinct"] = sorted(set(vals))
        out.append(entry)
    return out


def verify(rows: list[dict], mode: str) -> list[str]:
    errors: list[str] = []
    if mode == "boot":
        by_workload: dict[str, list[dict]] = {}
        for row in rows:
            by_workload.setdefault(row["workload"], []).append(row)
        for workload, items in sorted(by_workload.items()):
            ref = next((r for r in items if r["config"] == "reference+timing"), None)
            for row in items:
                if row["rc"] != 0:
                    errors.append(f"{workload}/{row['config']}/r{row['rep']}: rc={row['rc']} {row['stderr_tail']}")
                if row["stop_marker"] != row["expected_stop_marker"]:
                    errors.append(f"{workload}/{row['config']}/r{row['rep']}: stop={row['stop_marker']}")
                if not row["markers_ok"]:
                    errors.append(f"{workload}/{row['config']}/r{row['rep']}: markers missing")
                if ref:
                    for field in ("steps", "traps", "checksum"):
                        if row[field] != ref[field]:
                            errors.append(
                                f"{workload}/{row['config']}/r{row['rep']}: {field}={row[field]} != reference {ref[field]}"
                            )
    else:
        by_key: dict[tuple[str, str], list[dict]] = {}
        for row in rows:
            by_key.setdefault((row["program"], row["config"]), []).append(row)
        for (program, config), items in sorted(by_key.items()):
            for row in items:
                if row["rc"] not in (0, 2):
                    errors.append(f"{program}/{config}/r{row['rep']}: rc={row['rc']}")
            if mode == "timing":
                base = next(
                    (r for r in rows if r["program"] == program and r["config"] == "default"),
                    None,
                )
                for row in items:
                    if base and row.get("instructions") != base.get("instructions"):
                        errors.append(f"{program}/{config}: instructions changed")
                    if base and row.get("traps") != base.get("traps"):
                        errors.append(f"{program}/{config}: traps changed")
                cycles = {r.get("cycles") for r in items}
                if len(cycles) > 1:
                    errors.append(f"{program}/{config}: non-deterministic cycles {sorted(cycles)}")
                if base is not None and config.startswith("queue-"):
                    # Queue-model knobs add the decoupled sub-model only; the 5-stage
                    # `timing:` columns must stay byte-identical to the default row.
                    for row in items:
                        if row.get("cycles") != base.get("cycles"):
                            errors.append(
                                f"{program}/{config}/r{row['rep']}: 5-stage cycles {row.get('cycles')} != default {base.get('cycles')}"
                            )
                queue_cycles = {r.get("queue_cycles") for r in items if r.get("queue_cycles") is not None}
                if len(queue_cycles) > 1:
                    errors.append(f"{program}/{config}: non-deterministic queue cycles {sorted(queue_cycles)}")
                if config.startswith("queue-"):
                    for row in items:
                        if row.get("queue_cycles") is None:
                            errors.append(f"{program}/{config}/r{row['rep']}: missing queue report")
                        elif base and row.get("queue_commands") != base.get("instructions"):
                            errors.append(f"{program}/{config}: queue commands != instructions")
                elif any(r.get("queue_cycles") is not None for r in items):
                    errors.append(f"{program}/{config}: queue report without --queue")
                memory_configs = {name for name, _ in TIMING_MEMORY_CONFIGS}
                if config in memory_configs:
                    for row in items:
                        if config.startswith("hazard-") and row.get("hazard_store_buffer_drained") is None:
                            errors.append(f"{program}/{config}/r{row['rep']}: missing hazards report")
                        if config.startswith("tlb-") and row.get("tlb_misses") is None:
                            errors.append(f"{program}/{config}/r{row['rep']}: missing tlb report")
                        if config.startswith("multihart-") and row.get("contention_harts") is None:
                            errors.append(f"{program}/{config}/r{row['rep']}: missing contention report")
                        if config.startswith(("cache-", "queue-mshr")) and row.get("cache_mshr_wait") is None:
                            errors.append(f"{program}/{config}/r{row['rep']}: missing cache-model report")
                        if config == "queue-mshr-1" and row.get("queue_cache_mshr_wait") is None:
                            errors.append(f"{program}/{config}/r{row['rep']}: missing queue cache-model report")
                elif any(
                    r.get(field) is not None
                    for r in items
                    for field in (
                        "tlb_misses",
                        "contention_harts",
                        "hazard_store_buffer_drained",
                        "cache_mshr_wait",
                    )
                ):
                    errors.append(f"{program}/{config}: memory-system report without flag")
            else:
                # Relaxed WFI fast-forward may skip idle loop steps by contract.
                if not config.startswith("relaxed") and program != "wfi_idle":
                    ref = next(
                        (r for r in rows if r["program"] == program and r["config"] == "reference+timing"),
                        None,
                    )
                    for row in items:
                        if ref and (row.get("steps"), row.get("traps")) != (ref.get("steps"), ref.get("traps")):
                            errors.append(f"{program}/{config}: steps/traps changed")
    return errors


def render_markdown(rows: list[dict], mode: str, errors: list[str]) -> str:
    keys = (
        ("workload", "config")
        if mode == "boot"
        else ("program", "config")
    )
    aggs = aggregate(rows, keys, "wall_mean_s")
    lines = [
        f"# Option matrix ({mode})",
        "",
        f"Groups: {len(aggs)}, raw runs: {len(rows)}, consistent: {not errors}",
        "",
    ]
    if mode == "boot":
        lines += [
            "Purpose: same-host Linux workload baseline; compare candidate captures only on",
            "the same host/build (wall time is not a cross-host absolute claim).",
            "",
        ]
    if errors:
        lines += ["## Errors", ""] + [f"- {error}" for error in errors] + [""]
    header = "| " + " | ".join(keys) + " | reps | wall mean (s) | stdev (s) |"
    sep = "|" + "---|" * (len(keys) + 3)
    if mode == "timing":
        header += " cycles | instructions | traps | ipc | cpi | queue cycles | queue commands | queue uops | queue ipc | cq peak | uq peak | rs peak | rob peak |"
        sep += "---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
    elif mode == "run":
        header += " steps | traps |"
        sep += "---|---:|"
    else:
        header += " steps | traps | checksum |"
        sep += "|---:|---:|---|"
    lines += [header, sep]
    for row in aggs:
        cells = [str(row[k]) for k in keys]
        cells += [str(row["reps"]), f"{row['wall_mean_s']:.4f}", f"{row['wall_stdev_s']:.4f}"]
        if mode == "timing":
            cells += [str(row.get("cycles", "")), str(row.get("instructions", "")), str(row.get("traps", "")), str(row.get("ipc", "")), str(row.get("cpi", ""))]
            cells += [
                str(row.get("queue_cycles", "")),
                str(row.get("queue_commands", "")),
                str(row.get("queue_uops", "")),
                str(row.get("queue_ipc", "")),
                str(row.get("cq_peak", "")),
                str(row.get("uq_peak", "")),
                str(row.get("rs_peak", "")),
                str(row.get("rob_peak", "")),
            ]
        elif mode == "run":
            cells += [str(row.get("steps", "")), str(row.get("traps", ""))]
        else:
            checksum = row.get("checksum")
            cells += [str(row.get("steps", "")), str(row.get("traps", "")), f"0x{checksum}" if checksum else "-"]
        lines.append("| " + " | ".join(cells) + " |")
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="option_matrix.py", description=__doc__)
    parser.add_argument("mode", choices=["run", "timing", "boot"])
    parser.add_argument("--simir", default=None)
    parser.add_argument("--root", default=None)
    parser.add_argument("--reps", type=int, default=DEFAULT_REPS)
    parser.add_argument("--jobs", type=int, default=8)
    parser.add_argument("--max-steps", type=int, default=None)
    parser.add_argument("--timing-steps", type=int, default=DEFAULT_TIMING_STEPS)
    parser.add_argument("--programs", default="spin,mem_loop,working_set,wfi_idle")
    parser.add_argument("--workloads", default=None)
    parser.add_argument("--configs", default=None, help="comma list of config names")
    parser.add_argument("--manifest", default=None)
    parser.add_argument("--rootfs", default=None)
    parser.add_argument("--initrd-dir", default=None)
    parser.add_argument("--bios", default=None)
    parser.add_argument("--kernel", default=None)
    parser.add_argument("--raw-dir", default=None)
    parser.add_argument("--out", required=True, help="output JSON path")
    parser.add_argument("--markdown", default=None)
    args = parser.parse_args(argv)
    root = Path(args.root).resolve() if args.root else Path(__file__).resolve().parents[2]
    if args.simir is None:
        args.simir = str(root / "target" / "release" / "simir")
    if args.reps < 1:
        raise SystemExit("--reps must be >= 1")
    if args.max_steps is None:
        args.max_steps = 400_000_000 if args.mode == "boot" else DEFAULT_MAX_STEPS
    rows: list[dict] = []
    if args.mode == "boot":
        if not (args.bios and args.kernel):
            raise SystemExit("boot mode requires --bios --kernel")
        if args.manifest is None:
            args.manifest = str(root / "tests" / "linux" / "workloads.manifest")
        entries = parse_manifest(Path(args.manifest).read_text(encoding="utf-8"))
        names = (
            [n.strip() for n in args.workloads.split(",") if n.strip()]
            if args.workloads
            else [n for n in entries if n != "distro"]
        )
        needs_rootfs = any(entries[name].get("initrd") != "required" for name in names)
        if needs_rootfs and not args.rootfs:
            raise SystemExit("boot mode requires --rootfs for rootfs workloads")
        initrd_dir = Path(args.initrd_dir) if args.initrd_dir else root / "evidence/log/workloads/initrd"
        args.initrd_paths = {}
        for name in names:
            if entries[name].get("initrd") == "required":
                initrd_dir.mkdir(parents=True, exist_ok=True)
                # kvm-rtos-smp intentionally shares the kvm-rtos guest initrd (manifest).
                build_name = "kvm-rtos" if name == "kvm-rtos-smp" else name
                proc = subprocess.run(
                    [sys.executable, str(root / "tools/workloads/initrd.py"), "build", "--name", build_name, "--out-dir", str(initrd_dir), "--root", str(root)],
                    text=True,
                    capture_output=True,
                )
                if proc.returncode != 0:
                    raise SystemExit(f"initrd build failed for {name}: {proc.stderr.strip()}")
                args.initrd_paths[name] = str(initrd_dir / f"{build_name}.cpio")
        selected = set(args.configs.split(",")) if args.configs else None
        configs = [(n, f) for n, f in ACCEL_CONFIGS if selected is None or n in selected]
        tasks = [
            (entries[name], cfg, flags, rep)
            for name in names
            for cfg, flags in configs
            for rep in range(args.reps)
        ]
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
            futures = [pool.submit(run_boot_one, args, *task) for task in tasks]
            for future in concurrent.futures.as_completed(futures):
                row = future.result()
                rows.append(row)
                print(
                    f"[option-matrix] {row['workload']:<12} {row['config']:<48} r{row['rep']} "
                    f"rc={row['rc']} steps={row['steps']} wall={row['wall_s']}s",
                    file=sys.stderr,
                )
    else:
        paths = write_programs(Path(args.raw_dir or Path(args.out).parent) / "programs")
        names = [n.strip() for n in args.programs.split(",") if n.strip()]
        selected = set(args.configs.split(",")) if args.configs else None
        source = ACCEL_CONFIGS if args.mode == "run" else TIMING_CONFIGS
        configs = [(n, f) for n, f in source if selected is None or n in selected]
        if args.mode == "timing" and selected is not None:
            configs += [(n, f) for n, f in TIMING_MEMORY_CONFIGS if n in selected]
        tasks = [
            (name, paths[name], cfg, flags, rep)
            for name in names
            for cfg, flags in configs
            for rep in range(args.reps)
        ]
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
            futures = [
                pool.submit(run_tiny_one, args, args.mode, program, elf, cfg, flags, rep)
                for program, elf, cfg, flags, rep in tasks
            ]
            for future in concurrent.futures.as_completed(futures):
                row = future.result()
                rows.append(row)
                print(
                    f"[option-matrix] {row['program']:<12} {row['config']:<48} r{row['rep']} "
                    f"rc={row['rc']} wall={row['wall_s']}s",
                    file=sys.stderr,
                )
    rows.sort(key=lambda row: tuple(str(row.get(k, "")) for k in (("workload", "config", "rep") if args.mode == "boot" else ("program", "config", "rep"))))
    errors = verify(rows, args.mode)
    payload = {
        "schema": "simir-option-matrix-v1",
        "mode": args.mode,
        "reps": args.reps,
        "simir": args.simir,
        "build": build_identity(args.simir),
        "host": host_identity(),
        "rows": rows,
        "aggregate": aggregate(
            rows,
            ("workload", "config") if args.mode == "boot" else ("program", "config"),
            "wall_mean_s",
        ),
        "consistent": not errors,
        "errors": errors,
    }
    if args.mode == "boot":
        assets = {"bios": args.bios, "kernel": args.kernel}
        if args.rootfs:
            assets["rootfs"] = args.rootfs
        payload["assets"] = {
            name: {"path": str(path), "sha256": sha256_file(path)}
            for name, path in assets.items()
        }
        payload["manifest"] = args.manifest
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if args.markdown:
        Path(args.markdown).write_text(render_markdown(rows, args.mode, errors), encoding="utf-8")
    for error in errors:
        print(f"[option-matrix] FAIL: {error}", file=sys.stderr)
    print(f"[option-matrix] {'OK' if not errors else 'FAIL'}: {len(rows)} runs -> {args.out}", file=sys.stderr)
    return 0 if not errors else 1


if __name__ == "__main__":
    raise SystemExit(main())
