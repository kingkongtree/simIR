#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Pinned GEM5 RVV vector timing reference harness (TIM-05).

Runs deterministic RVV benchmark ELFs (`vector_bench.py`) through simIR timing with the
optional queue/ROB model and through the pinned GEM5 RVV O3 configuration
(`gem5_pinned_rvv.py`, VLEN=128), then compares instruction counts, cycles/IPC, and vector
issue-queue/ROB occupancy activity. GEM5 is located by `SIM_GEM5` or PATH; absent GEM5
prints a clean SKIP (exit 0). Rows are delta-only reference measurements, never a cycle
oracle, and carry no runtime inference.
"""
from __future__ import annotations

import argparse
import json
import platform
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gem5_harness  # noqa: E402
import vector_bench  # noqa: E402

TIMING_RE = gem5_harness.TIMING_RE
QUEUE_RE = re.compile(r"queue: cycles=(\d+) commands=(\d+) uops=(\d+) traps=(\d+) ipc=([0-9.]+)")
OCC_RE = re.compile(r"queue-occupancy: cq_peak=(\d+) uq_peak=(\d+) rs_peak=(\d+) rob_peak=(\d+)")

# Pinned gem5 v26.0.0.0 stdlib object stats for vector issue-queue / ROB activity.
VECTOR_STAT_KEYS = {
    "instructions": ("simInsts",),
    "cycles": ("board.processor.cores.core.numCycles",),
    "ipc": ("board.processor.cores.core.ipc",),
    "vector_instructions": ("board.processor.cores.core.commitStats0.numVecInsts",),
    "vec_inst_queue_reads": ("board.processor.cores.core.vecInstQueueReads",),
    "vec_inst_queue_writes": ("board.processor.cores.core.vecInstQueueWrites",),
    "vec_inst_queue_wakeups": ("board.processor.cores.core.vecInstQueueWakeupAccesses",),
    "vec_alu_accesses": ("board.processor.cores.core.vecAluAccesses",),
    "vec_reg_reads": ("board.processor.cores.core.executeStats0.numVecRegReads",),
    "vec_reg_writes": ("board.processor.cores.core.executeStats0.numVecRegWrites",),
    "rob_writes": ("board.processor.cores.core.rob.writes",),
    "rob_reads": ("board.processor.cores.core.rob.reads",),
    "iq_full_events": ("board.processor.cores.core.iew.iqFullEvents",),
}


def sha256_file(path: Path) -> str:
    return gem5_harness.sha256_file(path)


def parse_simir_row(stdout: str) -> dict:
    rows = gem5_harness.parse_simir_stdout(stdout)
    queue = QUEUE_RE.search(stdout)
    occ = OCC_RE.search(stdout)
    if queue:
        rows["queue"] = {
            "cycles": int(queue.group(1)),
            "commands": int(queue.group(2)),
            "uops": int(queue.group(3)),
            "traps": int(queue.group(4)),
            "ipc": float(queue.group(5)),
        }
    if occ:
        rows["occupancy"] = {
            "cq_peak": int(occ.group(1)),
            "uq_peak": int(occ.group(2)),
            "rs_peak": int(occ.group(3)),
            "rob_peak": int(occ.group(4)),
        }
    return rows


def parse_gem5_vector_stats(text: str) -> tuple[dict, dict]:
    values, _ = gem5_harness.parse_gem5_stats(text)
    resolved = {}
    for field, candidates in VECTOR_STAT_KEYS.items():
        key = next((candidate for candidate in candidates if candidate in values), None)
        resolved[field] = (key, values.get(key) if key else None)
    return values, resolved


def resolve(resolved: dict) -> dict:
    out = {}
    for field, (key, value) in resolved.items():
        if value is None:
            out[field] = None
            out[f"{field}_key"] = None
        else:
            out[field] = int(value) if float(value).is_integer() else value
            out[f"{field}_key"] = key
    return out


def build_report(args, out_dir: Path) -> tuple[dict, bool]:
    gem5 = gem5_harness.locate_gem5(args.gem5)
    if gem5 is None:
        return {}, False
    simir = Path(args.simir)
    if not simir.exists():
        raise RuntimeError(f"simir binary not found: {simir}")
    written = vector_bench.write_programs(out_dir / "elf")
    pinned_config = Path(__file__).resolve().parent / "gem5_pinned_rvv.py"
    gem5_version = gem5_harness.run([gem5, "--build-info"], timeout=30.0)
    if gem5_version.returncode != 0 or "gem5 version" not in gem5_version.stdout:
        gem5_version = gem5_harness.run([gem5, "--version"], timeout=30.0)
    gem5_version_line = next(
        (line.strip() for line in gem5_version.stdout.splitlines() if "gem5 version" in line),
        "unknown",
    )
    simir_version = gem5_harness.run([str(simir), "--version"], timeout=30.0).stdout.strip()
    kernels = args.kernels.split(",") if args.kernels else list(vector_bench.KERNELS)
    rows = []
    failures = []
    for name in kernels:
        if name not in vector_bench.KERNELS:
            raise RuntimeError(f"unknown vector kernel: {name}")
        profile = vector_bench.KERNELS[name]["profile"]
        paths = written[name]
        simir_started = time.monotonic()
        simir_proc = gem5_harness.run(
            [
                str(simir),
                "timing",
                str(paths["simir"]),
                "--profile",
                profile,
                "--board",
                "virt",
                "--queue",
                "--max-steps",
                str(args.max_steps),
            ],
            timeout=args.timeout,
        )
        simir_wall_s = round(time.monotonic() - simir_started, 4)
        if simir_proc.returncode not in (0, 2):
            failures.append(
                f"{name}: simir timing rc={simir_proc.returncode}: {simir_proc.stderr.strip()[-200:]}"
            )
            continue
        simir_row = parse_simir_row(simir_proc.stdout)
        gem5_out = out_dir / f"gem5-{name}"
        stats_path = gem5_out / "stats.txt"
        gem5_started = time.monotonic()
        gem5_proc = gem5_harness.run(
            [
                gem5,
                str(pinned_config),
                "--elf",
                str(paths["gem5"]),
                "--max-insts",
                str(args.max_steps),
                "--stats",
                str(stats_path),
                "--outdir",
                str(gem5_out),
            ],
            timeout=args.timeout,
        )
        gem5_wall_s = round(time.monotonic() - gem5_started, 4)
        if gem5_proc.returncode != 0 or not stats_path.exists():
            failures.append(
                f"{name}: gem5 rc={gem5_proc.returncode}: {gem5_proc.stderr.strip()[-300:]}"
            )
            continue
        _, resolved = parse_gem5_vector_stats(stats_path.read_text(encoding="utf-8"))
        gem5_row = resolve(resolved)
        if gem5_row.get("ipc") is None and gem5_row.get("instructions") and gem5_row.get("cycles"):
            gem5_row["ipc"] = round(gem5_row["instructions"] / gem5_row["cycles"], 4)
            gem5_row["ipc_key"] = "simInsts/numCycles"
        comparison = {
            "instructions_match": gem5_row.get("instructions") == simir_row["instructions"],
            "cycles": {
                "simir": simir_row["cycles"],
                "gem5": gem5_row.get("cycles"),
                "delta": None
                if gem5_row.get("cycles") is None
                else gem5_row["cycles"] - simir_row["cycles"],
            },
            "ipc": {
                "simir": simir_row["ipc"],
                "gem5": gem5_row.get("ipc"),
                "delta": None
                if gem5_row.get("ipc") is None
                else round(gem5_row["ipc"] - simir_row["ipc"], 4),
                "delta_pct": gem5_harness.pct_delta(simir_row["ipc"], gem5_row.get("ipc")),
            },
        }
        rows.append(
            {
                "kernel": name,
                "profile": profile,
                "simir": simir_row,
                "gem5": gem5_row,
                "comparison": comparison,
                "elf_sha256": sha256_file(paths["simir"]),
                "gem5_elf_sha256": sha256_file(paths["gem5"]),
                "simir_wall_s": simir_wall_s,
                "gem5_wall_s": gem5_wall_s,
                "gem5_stat_keys": {k: v[0] for k, v in resolved.items()},
            }
        )
    report = {
        "schema": "simir-gem5-vector-reference-report-v1",
        "provenance": {
            "cpu_preset": "RiscvO3CPU+RVV",
            "gem5_pinned_config_sha256": sha256_file(pinned_config),
            "gem5_binary": gem5,
            "gem5_version": gem5_version_line,
            "simir_binary": str(simir),
            "simir_version": simir_version,
            "max_steps": args.max_steps,
            "vector_bench_sha256": sha256_file(Path(vector_bench.__file__)),
            "host": gem5_harness.host_identity(),
        },
        "rows": rows,
        "runtime_inference": False,
        "notes": "GEM5 RVV O3 (VLEN=128) is a measured reference model, not a cycle oracle. "
        "The GEM5 replay ELF replaces mstatus.VS/FS setup CSR writes with NOPs of equal "
        "length because GEM5 RISC-V SE runs the process in user mode; steady-state vector "
        "loops are identical. simIR occupancy rows are queue-model peaks over the vector "
        "stream; GEM5 rows are vector issue-queue and ROB activity counters.",
    }
    if failures:
        report["failures"] = failures
    (out_dir / "report.json").write_text(
        json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return report, True


def render_markdown(report: dict) -> str:
    lines = [
        "# GEM5 RVV vector reference rows",
        "",
        f"simIR queue/ROB timing vs pinned GEM5 RVV O3 (`{report['provenance']['gem5_pinned_config_sha256'][:16]}`), max steps {report['provenance']['max_steps']}.",
        "",
        "| kernel | profile | simIR cycles | simIR queue cycles | GEM5 cycles | simIR IPC | GEM5 IPC | IPC delta | simIR ROB peak | GEM5 numVecInsts | GEM5 vecIQ reads/writes/wakeups | simIR wall (s) |",
        "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|",
    ]
    for row in report["rows"]:
        s = row["simir"]
        g = row["gem5"]
        q = s.get("queue", {})
        occ = s.get("occupancy", {})
        iq = "/".join(
            str(g.get(k, "-"))
            for k in ("vec_inst_queue_reads", "vec_inst_queue_writes", "vec_inst_queue_wakeups")
        )
        lines.append(
            f"| {row['kernel']} | {row['profile']} | {s['cycles']} | {q.get('cycles', '-')} | "
            f"{g.get('cycles', '-')} | {s['ipc']} | {g.get('ipc', '-')} | "
            f"{row['comparison']['ipc'].get('delta_pct', '-')}% | {occ.get('rob_peak', '-')} | "
            f"{g.get('vector_instructions', '-')} | {iq} | {row.get('simir_wall_s', '-')} |"
        )
    lines += ["", "Provenance:", ""]
    for key, value in report["provenance"].items():
        lines.append(f"- `{key}`: `{value}`")
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="vector_harness.py", description=__doc__)
    parser.add_argument("--simir", default="target/release/simir")
    parser.add_argument("--gem5", default=None)
    parser.add_argument("--out-dir", required=True)
    parser.add_argument("--max-steps", type=int, default=4000)
    parser.add_argument("--kernels", default=None, help="comma list; default all")
    parser.add_argument("--timeout", type=float, default=600.0)
    parser.add_argument("--report", default=None)
    parser.add_argument("--markdown", default=None)
    args = parser.parse_args(argv)
    if gem5_harness.locate_gem5(args.gem5) is None:
        print("[gem5-vector] SKIP: gem5 not found (set SIM_GEM5 or add gem5.opt to PATH)")
        return 0
    out_dir = Path(args.out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    try:
        report, _ = build_report(args, out_dir)
    except (RuntimeError, OSError) as error:
        print(f"[gem5-vector] FAIL: {error}", file=sys.stderr)
        return 2
    if args.report:
        Path(args.report).parent.mkdir(parents=True, exist_ok=True)
        Path(args.report).write_text(
            json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
    if args.markdown:
        Path(args.markdown).parent.mkdir(parents=True, exist_ok=True)
        Path(args.markdown).write_text(render_markdown(report), encoding="utf-8")
    if report.get("failures"):
        print(f"[gem5-vector] FAIL: {'; '.join(report['failures'])}", file=sys.stderr)
        return 1
    print(
        "[gem5-vector] OK: kernels="
        + ",".join(row["kernel"] for row in report["rows"])
        + f" max_steps={args.max_steps}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
