#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Env-located pinned GEM5 pipeline reference harness (TIM-02 G2-G4).

Pipeline:
  G1  export a simIR event trace from `simir timing --events-out` and adapt it with
      `trace_adapter.py` into a self-contained SE replay ELF + summary;
  G2  run the pinned GEM5 configuration (`gem5_pinned.py`, gem5 v26.0.0.0 RISC-V SE,
      RiscvTimingSimpleCPU, pinned caches) bounded by the trace instruction count;
  G3  compare simIR timing-model IPC/stall/cache rows against the GEM5 stats rows;
  G4  write a calibration feedback record with pinned provenance.

GEM5 is located by `SIM_GEM5` (scripts/env.sh) or `gem5.opt`/`gem5` on PATH. When no GEM5
binary is available the harness prints a SKIP line and exits 0 without blocking the
default gate. Output is deterministic for a fixed trace, GEM5 build, and pinned config.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trace_adapter  # noqa: E402

TIMING_RE = re.compile(
    r"timing: cycles=(\d+) instructions=(\d+) traps=(\d+) ipc=([0-9.]+) cpi=([0-9.]+)"
)
STALL_RE = re.compile(
    r"stalls: load_use=(\d+) operand_wait=(\d+) memory_busy=(\d+) "
    r"fetch_latency_extra=(\d+) redirect_blocked=(\d+)"
)
CACHE_RE = re.compile(
    r"cache (l1i|l1d|l2|l3): accesses=(\d+) hits=(\d+) misses=(\d+) evictions=(\d+) writebacks=(\d+)"
)
CACHE_TOTAL_RE = re.compile(
    r"cache total: accesses=(\d+) latency_cycles=(\d+) average_latency=([0-9.]+)"
)

# Pinned stats.txt keys for the pinned gem5 configuration (gem5 v26.0.0.0 stdlib object
# names: `board.processor.cores.core.*` and `board.cache_hierarchy.*-cache-0.*`). The harness
# records the exact keys it read in the comparison report so a GEM5 version change is
# visible, never silent.
STAT_KEYS = {
    "instructions": ("simInsts",),
    "ticks": ("simTicks",),
    "cycles": ("board.processor.cores.core.numCycles",),
    "ipc": ("board.processor.cores.core.ipc",),
    "l1i_accesses": ("board.cache_hierarchy.l1i-cache-0.overallAccesses::total",),
    "l1i_misses": ("board.cache_hierarchy.l1i-cache-0.overallMisses::total",),
    "l1d_accesses": ("board.cache_hierarchy.l1d-cache-0.overallAccesses::total",),
    "l1d_misses": ("board.cache_hierarchy.l1d-cache-0.overallMisses::total",),
    "l2_accesses": ("board.cache_hierarchy.l2-cache-0.overallAccesses::total",),
    "l2_misses": ("board.cache_hierarchy.l2-cache-0.overallMisses::total",),
}


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def locate_gem5(explicit: str | None) -> str | None:
    if explicit:
        path = shutil.which(explicit) or (explicit if os.access(explicit, os.X_OK) else None)
        return path
    env_value = os.environ.get("SIM_GEM5")
    if env_value:
        path = shutil.which(env_value) or (env_value if os.access(env_value, os.X_OK) else None)
        if path:
            return path
    for name in ("gem5.opt", "gem5"):
        path = shutil.which(name)
        if path:
            return path
    return None


def run(cmd: list[str], timeout: float | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, text=True, capture_output=True, timeout=timeout)


def parse_simir_stdout(stdout: str) -> dict:
    timing = TIMING_RE.search(stdout)
    if timing is None:
        raise RuntimeError("simir timing output has no timing line")
    row: dict = {
        "cycles": int(timing.group(1)),
        "instructions": int(timing.group(2)),
        "traps": int(timing.group(3)),
        "ipc": float(timing.group(4)),
        "cpi": float(timing.group(5)),
    }
    stalls = STALL_RE.search(stdout)
    if stalls:
        row["stalls"] = {
            "load_use": int(stalls.group(1)),
            "operand_wait": int(stalls.group(2)),
            "memory_busy": int(stalls.group(3)),
            "fetch_latency_extra": int(stalls.group(4)),
            "redirect_blocked": int(stalls.group(5)),
        }
    cache = {}
    for match in CACHE_RE.finditer(stdout):
        cache[match.group(1)] = {
            "accesses": int(match.group(2)),
            "hits": int(match.group(3)),
            "misses": int(match.group(4)),
            "evictions": int(match.group(5)),
            "writebacks": int(match.group(6)),
        }
    total = CACHE_TOTAL_RE.search(stdout)
    if total:
        cache["total"] = {
            "accesses": int(total.group(1)),
            "latency_cycles": int(total.group(2)),
            "average_latency": float(total.group(3)),
        }
    row["cache"] = cache
    return row


def parse_gem5_stats(text: str) -> tuple[dict, dict]:
    """Parse a gem5 stats.txt into a flat number map and resolve the pinned keys."""
    values: dict[str, float] = {}
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("-") or line.startswith("="):
            continue
        parts = line.split()
        if len(parts) < 2:
            continue
        try:
            values[parts[0]] = float(parts[1])
        except ValueError:
            continue
    resolved = {}
    for field, candidates in STAT_KEYS.items():
        key = next((candidate for candidate in candidates if candidate in values), None)
        resolved[field] = (key, values.get(key) if key else None)
    return values, resolved


def resolve_stats(resolved: dict) -> dict:
    out = {}
    for field, (key, value) in resolved.items():
        if value is None:
            out[field] = None
            out[f"{field}_key"] = None
        else:
            out[field] = int(value) if float(value).is_integer() else value
            out[f"{field}_key"] = key
    return out


def pct_delta(reference: float | None, candidate: float | None) -> float | None:
    if reference in (None, 0) or candidate is None:
        return None
    return round((candidate - reference) / reference * 100.0, 3)


def compare(simir: dict, gem5: dict) -> dict:
    gem5_insts = gem5.get("instructions")
    gem5_cycles = gem5.get("cycles")
    gem5_ipc = gem5.get("ipc")
    if gem5_ipc is None and gem5_insts is not None and gem5_cycles:
        gem5_ipc = round(gem5_insts / gem5_cycles, 4)
    simir_cache = simir.get("cache", {})
    rows = {
        "instructions": {
            "simir": simir["instructions"],
            "gem5": gem5_insts,
            "delta": None if gem5_insts is None else gem5_insts - simir["instructions"],
        },
        "cycles": {
            "simir": simir["cycles"],
            "gem5": gem5_cycles,
            "delta": None if gem5_cycles is None else gem5_cycles - simir["cycles"],
        },
        "ipc": {
            "simir": simir["ipc"],
            "gem5": gem5_ipc,
            "delta": None if gem5_ipc is None else round(gem5_ipc - simir["ipc"], 4),
            "delta_pct": pct_delta(simir["ipc"], gem5_ipc),
        },
    }
    for level in ("l1i", "l1d", "l2"):
        simir_level = simir_cache.get(level, {})
        for stat in ("accesses", "misses"):
            gem5_value = gem5.get(f"{level}_{stat}")
            simir_value = simir_level.get(stat)
            rows[f"{level}_{stat}"] = {
                "simir": simir_value,
                "gem5": gem5_value,
                "delta": None
                if gem5_value is None or simir_value is None
                else gem5_value - simir_value,
            }
    return {
        "instructions_match": gem5_insts == simir["instructions"],
        "rows": rows,
    }


def host_identity() -> dict:
    return {
        "node": platform.node(),
        "machine": platform.machine(),
        "system": platform.system(),
        "release": platform.release(),
        "logical_cpus": os.cpu_count() or 0,
    }


def render_markdown(report: dict) -> str:
    lines = [
        "# GEM5 pipeline reference comparison",
        "",
        f"simIR timing model vs pinned GEM5 reference (`{report['provenance']['gem5_pinned_config_sha256'][:16]}`).",
        "",
        "| row | simIR | GEM5 | delta |",
        "|---|---:|---:|---:|",
    ]
    for key, row in report["comparison"]["rows"].items():
        def fmt(value):
            return "-" if value is None else str(value)

        delta = row.get("delta")
        delta_text = "-" if delta is None else str(delta)
        if row.get("delta_pct") is not None:
            delta_text = f"{delta} ({row['delta_pct']}%)"
        lines.append(
            f"| {key} | {fmt(row.get('simir'))} | {fmt(row.get('gem5'))} | {delta_text} |"
        )
    lines += ["", "Provenance:", ""]
    for key, value in report["provenance"].items():
        lines.append(f"- `{key}`: `{value}`")
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="gem5_harness.py", description=__doc__)
    parser.add_argument("--simir", default="target/release/simir")
    parser.add_argument("--elf", required=True, help="tiny bare-metal RV64 ELF to trace")
    parser.add_argument("--max-steps", type=int, required=True)
    parser.add_argument("--out-dir", required=True)
    parser.add_argument("--gem5", default=None, help="gem5 binary override (else SIM_GEM5/PATH)")
    parser.add_argument("--report", default=None, help="comparison report JSON path")
    parser.add_argument("--markdown", default=None, help="comparison report Markdown path")
    parser.add_argument("--feedback", default=None, help="calibration feedback JSON path")
    parser.add_argument("--timeout", type=float, default=600.0)
    parser.add_argument(
        "--cpu",
        choices=("timing-simple", "o3"),
        default="timing-simple",
        help="pinned CPU preset: RiscvTimingSimpleCPU (default) or RiscvO3CPU",
    )
    args = parser.parse_args(argv)

    gem5 = locate_gem5(args.gem5)
    if gem5 is None:
        print("[gem5] SKIP: gem5 not found (set SIM_GEM5 or add gem5.opt to PATH)")
        return 0

    out_dir = Path(args.out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    trace_path = out_dir / "events.trace"
    simir = Path(args.simir)
    if not simir.exists():
        print(f"[gem5] FAIL: simir binary not found: {simir}", file=sys.stderr)
        return 2

    simir_proc = run(
        [
            str(simir),
            "timing",
            args.elf,
            "--max-steps",
            str(args.max_steps),
            "--events-out",
            str(trace_path),
        ],
        timeout=args.timeout,
    )
    # Exit code 2 is the bounded-stop result for looping guests (no exit within the step
    # budget); the timing report on stdout is still complete and is what the harness reads.
    if simir_proc.returncode not in (0, 2):
        print(
            f"[gem5] FAIL: simir timing rc={simir_proc.returncode}: {simir_proc.stderr.strip()}",
            file=sys.stderr,
        )
        return 1
    simir_row = parse_simir_stdout(simir_proc.stdout)

    try:
        adapted = trace_adapter.adapt(trace_path)
    except (trace_adapter.AdapterError, OSError) as error:
        print(f"[gem5] FAIL: trace adapter: {error}", file=sys.stderr)
        return 1
    replay_elf = adapted.pop("replay")
    (out_dir / "replay.elf").write_bytes(replay_elf)
    adapted["replay_sha256"] = sha256_file(out_dir / "replay.elf")
    (out_dir / "trace_summary.json").write_text(
        json.dumps(adapted, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )

    if args.cpu == "o3":
        pinned_config = Path(__file__).resolve().parent / "gem5_pinned_o3.py"
        cpu_preset = "RiscvO3CPU"
    else:
        pinned_config = Path(__file__).resolve().parent / "gem5_pinned.py"
        cpu_preset = "RiscvTimingSimpleCPU"
    gem5_out = out_dir / "gem5"
    stats_path = gem5_out / "stats.txt"
    gem5_proc = run(
        [
            gem5,
            str(pinned_config),
            "--elf",
            str(out_dir / "replay.elf"),
            "--max-insts",
            str(adapted["instructions"]),
            "--stats",
            str(stats_path),
            "--outdir",
            str(gem5_out),
        ],
        timeout=args.timeout,
    )
    if gem5_proc.returncode != 0 or not stats_path.exists():
        print(
            f"[gem5] FAIL: gem5 rc={gem5_proc.returncode}: {gem5_proc.stderr.strip()[-400:]}",
            file=sys.stderr,
        )
        return 1
    _, resolved = parse_gem5_stats(stats_path.read_text(encoding="utf-8"))
    gem5_row = resolve_stats(resolved)
    # A 1 GHz clock is 1000 ps per cycle (gem5 ticks are picoseconds).
    if gem5_row.get("cycles") is None and gem5_row.get("ticks") is not None:
        gem5_row["cycles"] = int(gem5_row["ticks"] // 1000)
        gem5_row["cycles_key"] = "simTicks/1000"
    if (
        gem5_row.get("ipc") is None
        and gem5_row.get("instructions") is not None
        and gem5_row.get("cycles")
    ):
        gem5_row["ipc"] = round(gem5_row["instructions"] / gem5_row["cycles"], 4)
        gem5_row["ipc_key"] = "simInsts/numCycles"

    version_proc = run([gem5, "--build-info"], timeout=30.0)
    if version_proc.returncode != 0 or "gem5 version" not in version_proc.stdout:
        version_proc = run([gem5, "--version"], timeout=30.0)
    gem5_version = next(
        (
            line.strip()
            for line in version_proc.stdout.splitlines()
            if "gem5 version" in line
        ),
        next(
            (line.strip() for line in version_proc.stdout.splitlines() if line.strip()),
            "unknown",
        ),
    )
    simir_version_proc = run([str(simir), "--version"], timeout=30.0)
    provenance = {
        "trace_sha256": adapted["trace_sha256"],
        "replay_sha256": adapted["replay_sha256"],
        "elf_sha256": sha256_file(Path(args.elf)),
        "cpu_preset": cpu_preset,
        "gem5_pinned_config_sha256": sha256_file(pinned_config),
        "gem5_binary": gem5,
        "gem5_version": gem5_version,
        "simir_binary": str(simir),
        "simir_version": simir_version_proc.stdout.strip(),
        "max_steps": args.max_steps,
        "max_insts": adapted["instructions"],
        "host": host_identity(),
    }
    comparison = compare(simir_row, gem5_row)
    report = {
        "schema": "simir-gem5-reference-report-v1",
        "provenance": provenance,
        "simir": simir_row,
        "gem5": gem5_row,
        "comparison": comparison,
        "gem5_stat_keys": {k: v[0] for k, v in resolved.items()},
        "notes": "GEM5 is an external reference model, not a cycle oracle; rows carry "
        "deltas only and make no hardware claim. The pinned classic cache hierarchy keeps "
        "gem5 default prefetcher and replacement policies; simIR default timing rows have "
        "no prefetcher, while admitted cache-dimension profiles can select one. The CPU "
        "preset is a separate provenance identity (RiscvTimingSimpleCPU or RiscvO3CPU).",
    }
    if args.report:
        Path(args.report).parent.mkdir(parents=True, exist_ok=True)
        Path(args.report).write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if args.markdown:
        Path(args.markdown).parent.mkdir(parents=True, exist_ok=True)
        Path(args.markdown).write_text(render_markdown(report), encoding="utf-8")
    if args.feedback:
        feedback = {
            "schema": "simir-gem5-calibration-feedback-v1",
            "provenance": provenance,
            "deltas": comparison["rows"],
            "runtime_inference": False,
            "note": "Static offline calibration input only (ADR 0026); no runtime inference.",
        }
        Path(args.feedback).parent.mkdir(parents=True, exist_ok=True)
        Path(args.feedback).write_text(
            json.dumps(feedback, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
    print(
        f"[gem5] OK: instructions={simir_row['instructions']} match={comparison['instructions_match']} "
        f"simir_ipc={simir_row['ipc']} gem5_ipc={gem5_row.get('ipc')} "
        f"delta_pct={comparison['rows']['ipc']['delta_pct']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
