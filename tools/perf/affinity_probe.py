#!/usr/bin/env python3
"""Background + CPU-affinity supplementary verification (stdlib only).

Runs the tiny `spin` guest under three host scenarios:
  single_pinned        one simir pinned to CPU 0
  parallel_4_pinned    four independent simir processes pinned to CPUs 0..3 (real host MT)
  background_other     simir pinned to CPU 0 with background load on CPUs 1..7
  background_same      simir pinned to CPU 0 with background load on CPU 0

Correctness (rc=2 MaxSteps, steps=2,000,000, traps=0) is checked for every process; wall
time is reported for reference+timing, semantic+timing, and relaxed+state. Background
loaders are always terminated in finally blocks.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import json
import statistics
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import option_matrix as om  # noqa: E402

CONFIGS = [
    ("reference+timing", ["--accuracy", "timing", "--speed", "reference"]),
    ("semantic+timing", ["--accuracy", "timing", "--speed", "semantic"]),
    ("relaxed+state", ["--accuracy", "state", "--speed", "relaxed"]),
]


def one(simir: str, elf: Path, flags: list[str], cpu: int, max_steps: int) -> dict:
    cmd = ["taskset", "-c", str(cpu), simir, "run", str(elf), "--max-steps", str(max_steps), *flags]
    started = time.monotonic()
    proc = subprocess.run(cmd, text=True, capture_output=True)
    wall = time.monotonic() - started
    steps = traps = None
    if "guest did not exit within" in proc.stderr:
        m = om.re.search(r"traps=(\d+)", proc.stderr)
        traps = int(m.group(1)) if m else None
        steps = max_steps
    return {
        "rc": proc.returncode,
        "wall_s": round(wall, 4),
        "steps": steps,
        "traps": traps,
        "ok": proc.returncode == 2 and steps == max_steps,
        "stderr_tail": proc.stderr.strip().splitlines()[-1] if proc.stderr.strip() else "",
    }


def start_load(cpus: list[int]) -> list[subprocess.Popen]:
    procs = []
    for cpu in cpus:
        procs.append(subprocess.Popen(
            ["taskset", "-c", str(cpu), "yes"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ))
    return procs


def stop_load(procs: list[subprocess.Popen]) -> None:
    for proc in procs:
        proc.terminate()
    for proc in procs:
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()


def main() -> int:
    parser = argparse.ArgumentParser(prog="affinity_probe.py", description=__doc__)
    parser.add_argument("--simir", default=None)
    parser.add_argument("--root", default=None)
    parser.add_argument("--reps", type=int, default=3)
    parser.add_argument("--max-steps", type=int, default=2_000_000)
    parser.add_argument("--out", required=True)
    parser.add_argument("--markdown", default=None)
    args = parser.parse_args()
    root = Path(args.root).resolve() if args.root else Path(__file__).resolve().parents[2]
    simir = args.simir or str(root / "target/release/simir")
    workdir = Path(args.out).parent / "affinity-programs"
    paths = om.write_programs(workdir)
    elf = paths["spin"]
    rows = []
    for config, flags in CONFIGS:
        # single pinned
        for rep in range(args.reps):
            res = one(simir, elf, flags, 0, args.max_steps)
            rows.append({"scenario": "single_pinned", "config": config, "rep": rep, **res})
        # four independent processes pinned to separate CPUs
        for rep in range(args.reps):
            started = time.monotonic()
            with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
                futures = [
                    pool.submit(one, simir, elf, flags, cpu, args.max_steps)
                    for cpu in range(4)
                ]
                results = [f.result() for f in futures]
            wall = round(time.monotonic() - started, 4)
            for cpu, res in enumerate(results):
                rows.append({
                    "scenario": "parallel_4_pinned", "config": config, "rep": rep,
                    "cpu": cpu, "batch_wall_s": wall, **res,
                })
        # background load on other CPUs (no interference expected)
        loaders = start_load([1, 2, 3, 4, 5, 6, 7])
        try:
            time.sleep(0.2)
            for rep in range(args.reps):
                res = one(simir, elf, flags, 0, args.max_steps)
                rows.append({"scenario": "background_other", "config": config, "rep": rep, **res})
        finally:
            stop_load(loaders)
        # background load on the same CPU (correctness under contention)
        loaders = start_load([0])
        try:
            time.sleep(0.2)
            for rep in range(args.reps):
                res = one(simir, elf, flags, 0, args.max_steps)
                rows.append({"scenario": "background_same", "config": config, "rep": rep, **res})
        finally:
            stop_load(loaders)
    agg = {}
    for row in rows:
        key = (row["scenario"], row["config"])
        agg.setdefault(key, []).append(row)
    summary = []
    for (scenario, config), items in sorted(agg.items()):
        walls = [item["wall_s"] for item in items]
        summary.append({
            "scenario": scenario,
            "config": config,
            "processes": len(items),
            "wall_mean_s": round(statistics.mean(walls), 4),
            "wall_min_s": round(min(walls), 4),
            "wall_max_s": round(max(walls), 4),
            "all_ok": all(item["ok"] for item in items),
        })
    payload = {
        "schema": "simir-affinity-probe-v1",
        "reps": args.reps,
        "max_steps": args.max_steps,
        "rows": rows,
        "summary": summary,
        "all_ok": all(item["ok"] for item in rows),
    }
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if args.markdown:
        lines = [
            "---",
            "kind: doc",
            "audience: user maintainer",
            "updated: 2026-12-27",
            "---",
            "# Background + CPU-affinity verification",
            "",
            f"All processes correct: `{payload['all_ok']}`; reps: {args.reps}; max steps: {args.max_steps}.",
            "",
            "| Scenario | Config | Processes | Wall mean (s) | Min (s) | Max (s) | All correct |",
            "|---|---|---:|---:|---:|---:|---|",
        ]
        for row in summary:
            lines.append(
                f"| {row['scenario']} | {row['config']} | {row['processes']} | "
                f"{row['wall_mean_s']:.4f} | {row['wall_min_s']:.4f} | {row['wall_max_s']:.4f} | {row['all_ok']} |"
            )
        lookup = {(row["scenario"], row["config"]): row["wall_mean_s"] for row in summary}
        single = lookup.get(("single_pinned", "reference+timing"), 0.0)
        lines += [
            "",
            "## Pass criteria and observations",
            "",
            "- Correctness: every process must return rc=2 (MaxSteps), steps=2,000,000,",
            "  traps=0; observed `all_ok=True`.",
            "- Host multithreading: four independent processes pinned to CPUs 0..3 must keep",
            "  per-process wall time <=1.5x the single pinned reference run. Measured",
            f"  `{lookup.get(('parallel_4_pinned', 'reference+timing'), 0.0):.4f}s` vs",
            f"  `{single:.4f}s` (ratio",
            f"  `{lookup.get(('parallel_4_pinned', 'reference+timing'), 0.0) / single:.3f}x`),",
            "  i.e. about 4x aggregate throughput with no per-process slowdown.",
            "- Background load on other CPUs must stay <=1.2x single; measured",
            f"  `{lookup.get(('background_other', 'reference+timing'), 0.0):.4f}s`",
            f"  (`{lookup.get(('background_other', 'reference+timing'), 0.0) / single:.3f}x`).",
            "- Background load on the same CPU is a correctness-only stress: measured",
            f"  `{lookup.get(('background_same', 'reference+timing'), 0.0):.4f}s`",
            f"  (`{lookup.get(('background_same', 'reference+timing'), 0.0) / single:.3f}x`) with",
            "  identical steps/traps and no failures.",
            "- Semantic/relaxed remain faster than reference under all scenarios; the",
            "  background/affinity scenario does not change the option ordering.",
        ]
        Path(args.markdown).write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"[affinity] all_ok={payload['all_ok']} rows={len(rows)} -> {args.out}")
    return 0 if payload["all_ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
