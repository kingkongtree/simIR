#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Deterministic bare-metal fuzzy/stress timing tests (TIM-08, ADR 0046).

Generates self-contained bare-metal RV64 ELFs (no external assembler) and runs them
through `simir timing` over the timing option space (pipeline defaults, memory latency,
queue/ROB, posted store buffer/forwarding, TLB walks, prefetch, contention). Checks:

  determinism   repeated runs of the same seed/config produce identical output lines
  bounded stop  bounded runs end at max steps with traps=0 and instructions=max_steps
  presence      every enabled option reports its typed report line
  monotonicity  raising memory latency never reduces cycles; TLB stress walks > 0
  invariants    summary rows carry cycles/ipc/wall time and model deltas

The suite is an exploration/test surface for the local timing models; it makes no
guest-correctness or hardware-cycle claim and stays offline (no runtime inference).
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import option_matrix as om  # noqa: E402

ENC = om.enc_i
TIMING_RE = re.compile(r"timing: cycles=(\d+) instructions=(\d+) traps=(\d+) ipc=([0-9.]+) cpi=([0-9.]+)")
STALL_RE = re.compile(r"stalls: (.*)")
QUEUE_RE = re.compile(r"queue: cycles=(\d+) commands=(\d+) uops=(\d+) traps=(\d+) ipc=([0-9.]+)")
TLB_RE = re.compile(r"tlb: accesses=(\d+) hits=(\d+) misses=(\d+) walks=(\d+) walk_cycles=(\d+)")
HAZARDS_RE = re.compile(
    r"hazards: store_buffer_full=(\d+) store_forwarded=(\d+) "
    r"store_buffer_drained=(\d+) structural_hazard=(\d+)"
)
CONTENTION_RE = re.compile(r"contention: harts=(\d+) shared_ports=(\d+) shared_accesses=(\d+) contention_cycles=(\d+)")
CACHE_MODEL_RE = re.compile(
    r"cache-model: mshr_wait_cycles=(\d+) prefetches_l1i=(\d+) prefetches_l1d=(\d+) "
    r"prefetches_l2=(\d+) prefetches_l3=(\d+)"
)

KINDS = ("fuzz_mix", "stress_cache", "stress_tlb", "stress_store", "stress_branch")

CONFIGS = {
    "default": [],
    "mem-latency-200": ["--memory-latency", "200"],
    "queue": ["--queue"],
    "hazards-store-buffer": ["--store-buffer", "8"],
    "hazards-forwarding": ["--store-buffer", "8", "--store-forwarding"],
    "tlb-8x4k": ["--tlb", "--tlb-entries", "8", "--tlb-page-bytes", "4096", "--tlb-walk-latency", "20"],
    "cache-prefetch-nextline": [
        "--l1-prefetch",
        "next-line",
        "--l2-prefetch",
        "next-line",
        "--prefetch-degree",
        "2",
        "--prefetch-on-miss",
    ],
    "cache-sequential": ["--l1-sequential", "--l2-sequential"],
    "contention-2harts": ["--multihart", "2", "--shared-ports", "1"],
}


class Rng:
    """Small deterministic xorshift64* PRNG independent of Python's random module."""

    def __init__(self, seed: int) -> None:
        self.state = (seed & 0xFFFF_FFFF_FFFF_FFFF) or 0x9E37_79B9_7F4A_7C15

    def next(self) -> int:
        x = self.state
        x ^= (x >> 12) & 0xFFFF_FFFF_FFFF_FFFF
        x ^= (x << 25) & 0xFFFF_FFFF_FFFF_FFFF
        x ^= (x >> 27) & 0xFFFF_FFFF_FFFF_FFFF
        self.state = x
        return (x * 0x2545_F491_4F6C_DD1D) & 0xFFFF_FFFF_FFFF_FFFF

    def below(self, bound: int) -> int:
        return self.next() % bound


def r_type(funct7: int, funct3: int, rd: int, rs1: int, rs2: int, opcode: int = 0x33) -> int:
    return om.enc_r(funct7, rs2, rs1, funct3, rd, opcode)



def slli(rd: int, rs1: int, shamt: int) -> int:
    return ENC(shamt, rs1, 1, rd, 0x13)


def srli(rd: int, rs1: int, shamt: int) -> int:
    return ENC(shamt, rs1, 5, rd, 0x13)


def srai(rd: int, rs1: int, shamt: int) -> int:
    return ENC((0x20 << 5) | shamt, rs1, 5, rd, 0x13)


def addi(rd: int, rs1: int, imm: int) -> int:
    return ENC(imm, rs1, 0, rd, 0x13)


def lw(rd: int, rs1: int, off: int) -> int:
    return ENC(off, rs1, 2, rd, 0x03)


def ld(rd: int, rs1: int, off: int) -> int:
    return ENC(off, rs1, 3, rd, 0x03)


def sw(rs2: int, rs1: int, off: int) -> int:
    return om.enc_s(off, rs2, rs1, 2, 0x23)


def sd(rs2: int, rs1: int, off: int) -> int:
    return om.enc_s(off, rs2, rs1, 3, 0x23)


def beq(rs1: int, rs2: int, imm: int) -> int:
    return om.enc_b(imm, rs2, rs1, 0, 0x63)


def bne(rs1: int, rs2: int, imm: int) -> int:
    return om.enc_b(imm, rs2, rs1, 1, 0x63)


def setup_words(seed: int, iterations: int) -> list[int]:
    # s0 = 0x80001000 (RAM data region clear of the code page); t0 seed; t1=3 constant
    # divisor; t2/t3 state; a1 counter.
    return [
        addi(8, 0, 1),
        slli(8, 8, 31),
        addi(9, 0, 1),
        slli(9, 9, 12),
        r_type(0x00, 0, 8, 8, 9),  # s0 = 0x80001000, clear of code
        addi(5, 0, (seed & 0xFF) + 1),
        addi(6, 0, 3),
        addi(7, 0, 0x123),
        addi(28, 0, 0x55),
        addi(29, 0, 0),
        addi(30, 0, 17),
        addi(31, 0, 0x100),
        addi(11, 0, iterations),
    ]


def fuzz_body(rng: Rng, count: int) -> list[int]:
    words: list[int] = []
    for _ in range(count):
        pick = rng.below(100)
        if pick < 30:
            choice = rng.below(8)
            if choice == 0:
                words.append(addi(5, 5, rng.below(2048) - 1024))
            elif choice == 1:
                words.append(r_type(0x00, 0, 7, 7, 5))  # add t2,t2,t0
            elif choice == 2:
                words.append(r_type(0x20, 0, 7, 7, 5))  # sub t2,t2,t0
            elif choice == 3:
                words.append(r_type(0x00, 4, 7, 7, 5))  # xor
            elif choice == 4:
                words.append(r_type(0x00, 6, 7, 7, 5))  # or
            elif choice == 5:
                words.append(r_type(0x00, 7, 7, 7, 5))  # and
            elif choice == 6:
                words.append(slli(5, 5, 1 + rng.below(7)))
            else:
                words.append(srli(5, 5, 1 + rng.below(7)))
        elif pick < 45:
            choice = rng.below(4)
            if choice == 0:
                words.append(r_type(0x01, 0, 7, 7, 6))  # mul t2,t2,t1
            elif choice == 1:
                words.append(r_type(0x01, 0, 5, 5, 6, 0x3B))  # mulw t0,t0,t1
            elif choice == 2:
                words.append(r_type(0x01, 5, 7, 7, 6))  # divu t2,t2,t1
            else:
                words.append(srai(7, 7, 1 + rng.below(5)))
        elif pick < 80:
            alignment = 8 if (pick & 1) else 4
            offset = rng.below(0x800 // alignment) * alignment
            kind = rng.below(4)
            if kind == 0:
                words.append(lw(5, 8, offset))
            elif kind == 1:
                words.append(sw(5, 8, offset))
            elif kind == 2:
                words.append(ld(7, 8, offset))
            else:
                words.append(sd(7, 8, offset))
        else:
            # Forward branch skipping one filler instruction (taken or not-taken).
            always = rng.below(2) == 0
            if always:
                words.append(beq(5, 5, 8))
            else:
                words.append(bne(5, 5, 8))
            words.append(addi(7, 7, 1))
    return words


def stress_body(kind: str, rng: Rng) -> list[int]:
    """Stress kernels. Addresses use a pointer register with small 12-bit immediates."""
    # Registers: s0=x8 base/pointer, t0=x5, t1=x6, t2=x7, t3=x28, t4=x29, t5=x30,
    # a0=x10, a1=x11 outer counter, a2=x12 stride, a3=x13 reset span.
    if kind == "stress_cache":
        # Scan 1024 x 64 B lines (64 KiB: exceeds L1, fits L2), pointer incremented in a
        # register; inner loop counter t5, outer loop counter a1.
        words = [
            addi(6, 0, 1),
            slli(6, 6, 16),  # t1 = 1024 * 64 = 64 KiB reset span
            addi(28, 0, 64),  # t3 = 64 B line stride
            addi(7, 0, 1024),  # t2 = inner count
            addi(30, 0, 0),  # t5 = inner index
        ]
        outer = len(words)
        words.append(addi(30, 0, 0))
        inner = len(words)
        words += [lw(5, 8, 0), addi(5, 5, 1), sw(5, 8, 0), r_type(0x00, 0, 8, 8, 28)]
        words.append(addi(30, 30, 1))
        branch = len(words)
        words.append(0)
        words[branch] = om.enc_b((inner - branch) * 4, 7, 30, 4, 0x63)  # blt t5,t2,inner
        words.append(r_type(0x20, 0, 8, 8, 6))  # sub s0,s0,t1
        return words
    if kind == "stress_tlb":
        # Step through 8 x 4 KiB pages per body; reset the pointer and repeat in outer loop.
        words = [
            addi(12, 0, 1),
            slli(12, 12, 12),  # a2 = 4096
            addi(13, 0, 1),
            slli(13, 13, 15),  # a3 = 32768 = 8 * 4096
        ]
        for index in range(8):
            words += [lw(5, 8, 0), addi(5, 5, 1), r_type(0x00, 0, 8, 8, 12)]
        words.append(r_type(0x20, 0, 8, 8, 13))
        return words
    if kind == "stress_store":
        # Store-buffer/forwarding stress: pointer scan with store+load pairs and bursts.
        words = [
            addi(6, 0, 1),
            slli(6, 6, 12),  # t1 = 4096 = 64 lines * 64 B
            addi(28, 0, 64),  # t3 = 64 B stride
            addi(7, 0, 64),  # t2 = inner count
        ]
        outer = len(words)
        words.append(addi(30, 0, 0))
        inner = len(words)
        words += [
            sd(7, 8, 0),
            lw(5, 8, 0),
            sw(5, 8, 0),
            lw(10, 8, 0),
            sd(9, 8, 0),
            r_type(0x00, 0, 8, 8, 28),
        ]
        words.append(addi(30, 30, 1))
        branch = len(words)
        words.append(0)
        words[branch] = om.enc_b((inner - branch) * 4, 7, 30, 4, 0x63)
        words.append(r_type(0x20, 0, 8, 8, 6))
        return words
    if kind == "stress_branch":
        words = [lw(5, 8, 0)]
        for index in range(20):
            if index % 2 == 0:
                words += [beq(5, 5, 8), addi(5, 5, 1)]
            else:
                words += [bne(5, 5, 8), addi(7, 7, 1)]
        words.append(lw(5, 8, 0))
        return words
    raise ValueError(f"unknown stress kind: {kind}")


def kernel_words(kind: str, seed: int, max_steps_hint: int = 0) -> list[int]:
    rng = Rng(seed * 0x9E37 + KINDS.index(kind) * 101)
    if kind == "fuzz_mix":
        words = setup_words(seed, 128) + fuzz_body(rng, 96)
    elif kind in ("stress_cache", "stress_store", "stress_branch"):
        iterations = 64 if kind == "stress_cache" else 16
        if kind == "stress_branch":
            iterations = 24
        words = setup_words(seed, iterations) + stress_body(kind, rng)
    elif kind == "stress_tlb":
        words = setup_words(seed, 64)
        loop_start = len(words)
        words += stress_body(kind, rng)
        words.append(addi(11, 11, -1))
        branch = len(words)
        words.append(0)
        words[branch] = om.enc_b((loop_start - branch) * 4, 0, 11, 1, 0x63)
        words.append(0x0000_006F)
        return words
    else:
        raise ValueError(f"unknown kind: {kind}")
    words += [addi(11, 11, -1)]
    branch = len(words)
    words.append(0)
    loop_start = 11  # setup_words length
    words[branch] = om.enc_b((loop_start - branch) * 4, 0, 11, 1, 0x63)
    words.append(0x0000_006F)  # jal x0, 0
    return words


def elf_bytes(kind: str, seed: int) -> bytes:
    return om.tiny_elf(kernel_words(kind, seed))


def parse_run(stdout: str, stderr: str) -> dict:
    timing = TIMING_RE.search(stdout)
    if timing is None:
        raise ValueError("missing timing line")
    row = {
        "cycles": int(timing.group(1)),
        "instructions": int(timing.group(2)),
        "traps": int(timing.group(3)),
        "ipc": float(timing.group(4)),
        "cpi": float(timing.group(5)),
    }
    stalls = STALL_RE.search(stdout)
    if stalls:
        row["stalls"] = dict(
            (part.split("=")[0], int(part.split("=")[1]))
            for part in stalls.group(1).split()
            if "=" in part
        )
    queue = QUEUE_RE.search(stdout)
    if queue:
        row["queue_cycles"] = int(queue.group(1))
        row["queue_commands"] = int(queue.group(2))
        row["queue_uops"] = int(queue.group(3))
    tlb = TLB_RE.search(stdout)
    if tlb:
        row["tlb"] = {
            "accesses": int(tlb.group(1)),
            "hits": int(tlb.group(2)),
            "misses": int(tlb.group(3)),
            "walks": int(tlb.group(4)),
            "walk_cycles": int(tlb.group(5)),
        }
    hazards = HAZARDS_RE.search(stdout)
    if hazards:
        row["hazards"] = {
            "store_buffer_full": int(hazards.group(1)),
            "store_forwarded": int(hazards.group(2)),
            "store_buffer_drained": int(hazards.group(3)),
            "structural_hazard": int(hazards.group(4)),
        }
    contention = CONTENTION_RE.search(stdout)
    if contention:
        row["contention"] = {
            "harts": int(contention.group(1)),
            "shared_ports": int(contention.group(2)),
            "shared_accesses": int(contention.group(3)),
            "contention_cycles": int(contention.group(4)),
        }
    cache_model = CACHE_MODEL_RE.search(stdout)
    if cache_model:
        row["cache_model"] = {
            "mshr_wait_cycles": int(cache_model.group(1)),
            "prefetches_l1i": int(cache_model.group(2)),
            "prefetches_l1d": int(cache_model.group(3)),
            "prefetches_l2": int(cache_model.group(4)),
            "prefetches_l3": int(cache_model.group(5)),
        }
    row["stop_bounded"] = "guest did not exit within" in stderr
    return row


def invoke(simir: str, elf: Path, max_steps: int, flags: list[str], timeout: float) -> tuple[int, str, str, float]:
    command = [simir, "timing", str(elf), "--max-steps", str(max_steps), *flags]
    started = time.monotonic()
    proc = subprocess.run(command, text=True, capture_output=True, timeout=timeout)
    return proc.returncode, proc.stdout, proc.stderr, time.monotonic() - started


def run_suite(args: argparse.Namespace) -> dict:
    simir = Path(args.simir)
    if not simir.exists():
        raise ValueError(f"missing simir binary: {simir}")
    out_dir = Path(args.out_dir)
    elf_dir = out_dir / "elf"
    elf_dir.mkdir(parents=True, exist_ok=True)
    seeds = [int(part) for part in args.seeds.split(",") if part.strip()]
    kinds = [part.strip() for part in args.kinds.split(",") if part.strip()]
    configs = [part.strip() for part in args.configs.split(",") if part.strip()]
    for kind in kinds:
        if kind not in KINDS:
            raise ValueError(f"unknown kind: {kind}")
    for config in configs:
        if config not in CONFIGS:
            raise ValueError(f"unknown config: {config}")
    rows = []
    failures: list[str] = []
    for kind in kinds:
        for seed in seeds:
            elf = elf_dir / f"{kind}-s{seed}.elf"
            elf.write_bytes(elf_bytes(kind, seed))
            baseline_cycles = None
            baseline_row = None
            for config in configs:
                flags = CONFIGS[config]
                rc1, stdout1, stderr1, wall1 = invoke(simir, elf, args.max_steps, flags, args.timeout)
                rc2, stdout2, stderr2, _ = invoke(simir, elf, args.max_steps, flags, args.timeout)
                label = f"{kind}/seed={seed}/{config}"
                if rc1 not in (0, 2) or rc2 not in (0, 2):
                    failures.append(f"{label}: rc={rc1}/{rc2}")
                    continue
                if stdout1 != stdout2 or stderr1 != stderr2:
                    failures.append(f"{label}: nondeterministic output")
                    continue
                try:
                    row = parse_run(stdout1, stderr1)
                except ValueError as error:
                    failures.append(f"{label}: {error}")
                    continue
                if row["instructions"] != args.max_steps or row["traps"] != 0:
                    failures.append(
                        f"{label}: instructions={row['instructions']} traps={row['traps']}"
                    )
                if not row["stop_bounded"]:
                    failures.append(f"{label}: expected bounded MaxSteps stop")
                if config == "default":
                    baseline_cycles = row["cycles"]
                    baseline_row = row
                required = {
                    "mem-latency-200": None,
                    "queue": "queue_cycles",
                    "hazards-store-buffer": "hazards",
                    "hazards-forwarding": "hazards",
                    "tlb-8x4k": "tlb",
                    "cache-prefetch-nextline": "cache_model",
                    "cache-sequential": None,
                    "contention-2harts": "contention",
                }.get(config)
                if required and required not in row:
                    failures.append(f"{label}: missing report field {required}")
                if config == "mem-latency-200" and baseline_cycles is not None:
                    if row["cycles"] < baseline_cycles:
                        failures.append(
                            f"{label}: cycles {row['cycles']} < baseline {baseline_cycles}"
                        )
                if config == "tlb-8x4k" and kind == "stress_tlb" and "tlb" in row:
                    if row["tlb"]["walks"] == 0:
                        failures.append(f"{label}: tlb walks == 0 on stress_tlb")
                rows.append(
                    {
                        "kind": kind,
                        "seed": seed,
                        "config": config,
                        "wall_s": round(wall1, 4),
                        "deterministic": True,
                        "rc": rc1,
                        **row,
                    }
                )
    payload = {
        "schema": "simir-fuzz-stress-v1",
        "seeds": seeds,
        "kinds": kinds,
        "configs": configs,
        "max_steps": args.max_steps,
        "rows": rows,
        "failures": failures,
        "all_pass": not failures,
    }
    (out_dir / "summary.json").write_text(
        json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    if args.markdown:
        lines = [
            "# Bare-metal fuzzy/stress timing rows",
            "",
            f"Seeds: {args.seeds}; max steps: {args.max_steps}; all pass: `{payload['all_pass']}`.",
            "",
            "| kind | seed | config | cycles | ipc | queue cycles | tlb walks | store-ffwd | wall (s) |",
            "|---|---:|---|---:|---:|---:|---:|---:|---:|",
        ]
        for row in rows:
            tlb_walks = row.get("tlb", {}).get("walks", "-")
            forwarded = row.get("hazards", {}).get("store_forwarded", "-")
            lines.append(
                f"| {row['kind']} | {row['seed']} | {row['config']} | {row['cycles']} | "
                f"{row['ipc']} | {row.get('queue_cycles', '-')} | {tlb_walks} | {forwarded} | "
                f"{row['wall_s']} |"
            )
        if failures:
            lines += ["", "Failures:", ""] + [f"- {failure}" for failure in failures]
        Path(args.markdown).parent.mkdir(parents=True, exist_ok=True)
        Path(args.markdown).write_text("\n".join(lines) + "\n", encoding="utf-8")
    return payload


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="fuzz_stress.py", description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    gen = sub.add_parser("gen")
    gen.add_argument("--kind", choices=KINDS, required=True)
    gen.add_argument("--seed", type=int, required=True)
    gen.add_argument("--out", required=True)
    run = sub.add_parser("run")
    run.add_argument("--simir", default="target/release/simir")
    run.add_argument("--out-dir", required=True)
    run.add_argument("--seeds", default="0,1,2")
    run.add_argument("--kinds", default=",".join(KINDS))
    run.add_argument("--configs", default=",".join(CONFIGS))
    run.add_argument("--max-steps", type=int, default=2000)
    run.add_argument("--timeout", type=float, default=120.0)
    run.add_argument("--markdown", default=None)
    args = parser.parse_args(argv)
    if args.command == "gen":
        Path(args.out).write_bytes(elf_bytes(args.kind, args.seed))
        print(f"[fuzz-stress] wrote {args.out} ({args.kind} seed={args.seed})")
        return 0
    try:
        payload = run_suite(args)
    except (ValueError, OSError, subprocess.TimeoutExpired) as error:
        print(f"[fuzz-stress] FAIL: {error}", file=sys.stderr)
        return 2
    print(
        f"[fuzz-stress] all_pass={payload['all_pass']} rows={len(payload['rows'])} "
        f"failures={len(payload['failures'])}"
    )
    if payload["failures"]:
        for failure in payload["failures"][:10]:
            print(f"[fuzz-stress] {failure}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
