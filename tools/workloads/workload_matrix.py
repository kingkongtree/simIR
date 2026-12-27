#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Linux workload x two-axis acceleration matrix runner (stdlib only).

Runs `simir boot ... --workload NAME` for every workload x (accuracy, speed) combo,
parses serial markers/checksum and the stderr boot-stop line, verifies consistency
(identical markers and workload checksum across combos; reference vs semantic identical
steps/traps), and writes JSON + Markdown rows with wall-time speedups.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import json
import re
import subprocess
import sys
import time
from pathlib import Path

STOP_RE = re.compile(
    r"simir: boot stop=Marker\(\"([^\"]+)\"\) steps=(\d+) traps=(\d+) pc=0x([0-9a-f]+)"
)
CHECKSUM_RE = re.compile(r"checksum=0x([0-9a-f]+)")
DEFAULT_COMBOS = "reference:timing,semantic:timing,relaxed:state"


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


def parse_markers(output: str, expected: list[str]) -> list[str]:
    lines = [line.strip() for line in output.splitlines()]
    found = []
    for marker in expected:
        hits = [line for line in lines if line.startswith(marker)]
        if not hits:
            return []
        found.append(hits[-1])
    return found


def run_one(args: argparse.Namespace, entry: dict, speed: str, accuracy: str) -> dict:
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
        "--rootfs",
        args.rootfs,
        "--max-steps",
        str(args.max_steps),
        "--speed",
        speed,
        "--accuracy",
        accuracy,
    ]
    started = time.monotonic()
    proc = subprocess.run(cmd, text=True, capture_output=True)
    wall = time.monotonic() - started
    if args.raw_dir:
        raw = Path(args.raw_dir)
        raw.mkdir(parents=True, exist_ok=True)
        stem = f"{entry['name']}-{speed}-{accuracy}"
        (raw / f"{stem}.out").write_text(proc.stdout, encoding="utf-8")
        (raw / f"{stem}.err").write_text(proc.stderr, encoding="utf-8")
    stop = STOP_RE.search(proc.stderr)
    checksum_match = CHECKSUM_RE.search(proc.stdout)
    expected = [m.strip() for m in entry["markers"].split(",") if m.strip()]
    markers = parse_markers(proc.stdout, expected)
    return {
        "workload": entry["name"],
        "speed": speed,
        "accuracy": accuracy,
        "rc": proc.returncode,
        "stop_marker": stop.group(1) if stop else None,
        "expected_stop_marker": entry["stop_marker"],
        "steps": int(stop.group(2)) if stop else None,
        "traps": int(stop.group(3)) if stop else None,
        "pc": stop.group(4) if stop else None,
        "checksum": checksum_match.group(1) if checksum_match else None,
        "markers_ok": len(markers) == len(expected),
        "wall_s": round(wall, 3),
        "stderr_tail": proc.stderr.strip().splitlines()[-1] if proc.stderr.strip() else "",
    }


def verify(rows: list[dict]) -> list[str]:
    errors: list[str] = []
    by_workload: dict[str, list[dict]] = {}
    for row in rows:
        by_workload.setdefault(row["workload"], []).append(row)
    for workload, items in sorted(by_workload.items()):
        for row in items:
            if row["rc"] != 0:
                errors.append(f"{workload} {row['speed']}: rc={row['rc']} ({row['stderr_tail']})")
            if row["stop_marker"] != row["expected_stop_marker"]:
                errors.append(
                    f"{workload} {row['speed']}: stop={row['stop_marker']} "
                    f"expected={row['expected_stop_marker']}"
                )
            if not row["markers_ok"]:
                errors.append(f"{workload} {row['speed']}: missing markers")
        checksums = {row["checksum"] for row in items if row["checksum"] is not None}
        if len(checksums) > 1:
            errors.append(f"{workload}: checksum mismatch across combos: {sorted(checksums)}")
        base = next((row for row in items if row["speed"] == "reference"), None)
        for row in items:
            if row["speed"] == "semantic" and base is not None:
                for field in ("steps", "traps", "checksum"):
                    if row[field] != base[field]:
                        errors.append(
                            f"{workload}: semantic {field}={row[field]} != reference {base[field]}"
                        )
    return errors


def render_markdown(rows: list[dict]) -> str:
    by_key = {(row["workload"], row["speed"]): row for row in rows}
    lines = [
        "| workload | accuracy | speed | steps | traps | checksum | wall_s | speedup vs reference |",
        "|---|---|---|---:|---:|---|---:|---:|",
    ]
    workloads = sorted({row["workload"] for row in rows})
    order = {"reference": 0, "semantic": 1, "relaxed": 2}
    for workload in workloads:
        items = sorted(
            [row for row in rows if row["workload"] == workload],
            key=lambda row: order.get(row["speed"], 9),
        )
        base = by_key.get((workload, "reference"))
        for row in items:
            speedup = (
                f"{base['wall_s'] / row['wall_s']:.2f}x"
                if base and row["wall_s"] > 0
                else "-"
            )
            checksum = f"0x{row['checksum']}" if row["checksum"] else "-"
            lines.append(
                f"| {workload} | {row['accuracy']} | {row['speed']} | {row['steps']} | "
                f"{row['traps']} | {checksum} | {row['wall_s']:.1f} | {speedup} |"
            )
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="workload_matrix.py", description=__doc__)
    parser.add_argument("--root", default=None)
    parser.add_argument("--simir", default=None)
    parser.add_argument("--manifest", default=None)
    parser.add_argument("--rootfs", required=True)
    parser.add_argument("--bios", required=True)
    parser.add_argument("--kernel", required=True)
    parser.add_argument("--workloads", default=None, help="comma list (default: manifest order)")
    parser.add_argument("--combos", default=DEFAULT_COMBOS, help=f"speed:accuracy,... (default {DEFAULT_COMBOS})")
    parser.add_argument("--max-steps", type=int, default=400_000_000)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--out", required=True, help="output JSON path")
    parser.add_argument("--markdown", default=None, help="optional Markdown table path")
    parser.add_argument("--raw-dir", default=None, help="optional directory for raw stdout/stderr logs")
    args = parser.parse_args(argv)
    root = Path(args.root).resolve() if args.root else Path(__file__).resolve().parents[2]
    if args.simir is None:
        args.simir = str(root / "target" / "release" / "simir")
    if args.manifest is None:
        args.manifest = str(root / "tests" / "linux" / "workloads.manifest")
    entries = parse_manifest(Path(args.manifest).read_text(encoding="utf-8"))
    names = (
        [name.strip() for name in args.workloads.split(",") if name.strip()]
        if args.workloads
        else list(entries)
    )
    for name in names:
        if name not in entries:
            raise ValueError(f"unknown workload '{name}'")
    combos = []
    for item in args.combos.split(","):
        speed, _, accuracy = item.strip().partition(":")
        if not speed or accuracy not in ("timing", "events", "state"):
            raise ValueError(f"bad combo '{item}'")
        combos.append((speed, accuracy))
    tasks = [(entries[name], speed, accuracy) for name in names for speed, accuracy in combos]
    rows: list[dict] = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
        futures = [pool.submit(run_one, args, entry, speed, accuracy) for entry, speed, accuracy in tasks]
        for future in concurrent.futures.as_completed(futures):
            row = future.result()
            rows.append(row)
            print(
                f"[matrix] {row['workload']:<12} {row['speed']:<9} {row['accuracy']:<6} "
                f"rc={row['rc']} steps={row['steps']} wall={row['wall_s']}s",
                file=sys.stderr,
            )
    rows.sort(key=lambda row: (row["workload"], row["speed"], row["accuracy"]))
    errors = verify(rows)
    payload = {
        "schema": "simir-workload-matrix-v1",
        "toolchain": {
            "simir": args.simir,
            "manifest": args.manifest,
            "rootfs": args.rootfs,
            "kernel": args.kernel,
            "bios": args.bios,
        },
        "rows": rows,
        "consistent": not errors,
        "errors": errors,
    }
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if args.markdown:
        Path(args.markdown).write_text(render_markdown(rows), encoding="utf-8")
    for error in errors:
        print(f"[matrix] FAIL: {error}", file=sys.stderr)
    print(f"[matrix] {'OK' if not errors else 'FAIL'}: {len(rows)} rows -> {args.out}", file=sys.stderr)
    return 0 if not errors else 1


if __name__ == "__main__":
    raise SystemExit(main())
