#!/usr/bin/env python3
"""Derive the four standardized real-Linux boot baselines from an option-matrix capture.

Dimensions:
  most_accurate   base workload, reference+timing (full timing + trace)
  sweet_spot      base workload, semantic+timing (bit-exact leaves, timing preserved)
  most_aggressive base workload, relaxed+state (fastest available, state-only)
  most_complex    kvm-guest workload, reference+timing (hypervisor-aia + KVM host/VS)

Each dimension is written as an independent standardized record with its pass criteria so
later R3 regression runs can compare against it without reinterpreting raw rows.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

DIMENSIONS = [
    ("most_accurate", "base", "reference+timing", "full timing model + full trace"),
    ("sweet_spot", "base", "semantic+timing", "bit-exact semantic leaves with timing preserved"),
    ("most_aggressive", "base", "relaxed+state", "fastest available speed, state-only accuracy"),
    ("most_complex", "kvm-guest", "reference+timing", "hypervisor-aia + KVM host/VS guest"),
]


def main() -> int:
    parser = argparse.ArgumentParser(prog="boot_baselines.py", description=__doc__)
    parser.add_argument("--matrix", required=True, help="option-boot.json path")
    parser.add_argument("--out", required=True, help="output JSON path")
    parser.add_argument("--markdown", default=None)
    args = parser.parse_args()
    payload = json.loads(Path(args.matrix).read_text(encoding="utf-8"))
    if payload.get("mode") != "boot" or not payload.get("consistent"):
        raise SystemExit("matrix is not a consistent boot capture")
    aggs = {
        (row["workload"], row["config"]): row for row in payload["aggregate"]
    }
    baselines = []
    for name, workload, config, description in DIMENSIONS:
        row = aggs.get((workload, config))
        if row is None:
            raise SystemExit(f"missing aggregate for {name}: {workload}/{config}")
        if row.get("checksum") is None:
            match = next(
                (r for r in payload.get("rows", [])
                 if r.get("workload") == workload and r.get("config") == config and r.get("checksum")),
                None,
            )
            if match:
                row = {**row, "checksum": match["checksum"]}
        baselines.append({
            "dimension": name,
            "workload": workload,
            "config": config,
            "description": description,
            "reps": row["reps"],
            "wall_mean_s": row["wall_mean_s"],
            "wall_stdev_s": row["wall_stdev_s"],
            "wall_min_s": row["wall_min_s"],
            "wall_max_s": row["wall_max_s"],
            "steps": row["steps"],
            "traps": row["traps"],
            "checksum": row.get("checksum"),
            "pass_criteria": {
                "stop_marker": "manifest stop_marker reached",
                "guest_markers": "all workload markers present",
                "steps_traps_checksum": "exact match to the recorded values",
                "wall_mean_s": "R3 regression gate: <= 1.10x this same-host mean (10% budget)",
                "reps": ">= 3 repetitions",
            },
        })
    out = {
        "schema": "simir-linux-boot-baselines-v1",
        "source_matrix": args.matrix,
        "build": payload.get("build"),
        "host": payload.get("host"),
        "assets": payload.get("assets"),
        "dimensions": baselines,
    }
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(out, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if args.markdown:
        lines = [
            "---",
            "kind: doc",
            "audience: user maintainer",
            "updated: 2026-12-27",
            "---",
            "# Standardized Linux boot baselines",
            "",
            f"Source: `{args.matrix}`; build `{(payload.get('build') or {}).get('version_line', '')}`;",
            f"host `{(payload.get('host') or {}).get('node', '')}`; reps >= 3.",
            "",
            "| Dimension | Workload | Config | Reps | Wall mean (s) | Stdev (s) | Steps | Traps | Checksum |",
            "|---|---|---|---:|---:|---:|---:|---:|---|",
        ]
        for b in baselines:
            checksum = f"0x{b['checksum']}" if b.get("checksum") else "-"
            lines.append(
                f"| {b['dimension']} | {b['workload']} | {b['config']} | {b['reps']} | "
                f"{b['wall_mean_s']:.3f} | {b['wall_stdev_s']:.3f} | {b['steps']} | {b['traps']} | {checksum} |"
            )
        lines += [
            "",
            "Pass criteria per dimension: stop marker and all workload markers present;",
            "steps/traps/checksum exactly equal to the recorded values; at least 3 reps;",
            "same-host R3 regression budget <= 1.10x the recorded wall mean.",
        ]
        Path(args.markdown).write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"[boot-baselines] wrote {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
