#!/usr/bin/env python3
"""Supplementary Linux boot gap tests with explicit quantifiable pass criteria.

Tests the gaps identified by the workload coverage review:
  smp_short_boot          SMP boot path starts and dispatches both harts
  profile_short_boot      sstc/svadu/aia/hypervisor/hypervisor-aia/rvv/rvv-fp profiles boot
  checkpoint_split_resume boot checkpoint split at 1M steps resumes to exact state
  dump_sampling           sampled boot dump produces IR decode evidence
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import tempfile
import time
from pathlib import Path

STOP_RE = re.compile(r"simir: boot stop=(\S+) steps=(\d+) traps=(\d+) pc=0x([0-9a-f]+)")


def run(cmd: list[str], timeout: float = 600) -> dict:
    started = time.monotonic()
    proc = subprocess.run(cmd, text=True, capture_output=True, timeout=timeout)
    wall = time.monotonic() - started
    stop = STOP_RE.search(proc.stderr)
    return {
        "rc": proc.returncode,
        "wall_s": round(wall, 3),
        "stop": stop.group(1) if stop else None,
        "steps": int(stop.group(2)) if stop else None,
        "traps": int(stop.group(3)) if stop else None,
        "pc": stop.group(4) if stop else None,
        "panic": "panicked" in proc.stderr,
        "stderr_tail": proc.stderr.strip().splitlines()[-1] if proc.stderr.strip() else "",
        "cmd": cmd,
    }


def boot_base(args: argparse.Namespace, extra: list[str], max_steps: int = 2_000_000) -> list[str]:
    return [
        args.simir, "boot", "linux",
        "--bios", args.bios, "--kernel", args.kernel,
        "--workload", "base", "--manifest", args.manifest, "--rootfs", args.rootfs,
        "--max-steps", str(max_steps), "--stop-marker", "NEVER",
        *extra,
    ]


def main() -> int:
    parser = argparse.ArgumentParser(prog="boot_gap_tests.py", description=__doc__)
    parser.add_argument("--simir", required=True)
    parser.add_argument("--bios", required=True)
    parser.add_argument("--kernel", required=True)
    parser.add_argument("--rootfs", required=True)
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--markdown", default=None)
    args = parser.parse_args()
    rows: list[dict] = []

    # 1. SMP short boot: two harts, fixed 2M-step budget, no panic and exact step budget.
    smp = run(boot_base(args, ["--harts", "2"]))
    rows.append({
        "test": "smp_short_boot",
        "pass": smp["rc"] == 2 and smp["steps"] == 2_000_000 and not smp["panic"],
        "criteria": "rc=2, stop=MaxSteps, steps=2000000, no panic",
        "result": smp,
    })

    # 2. Profile matrix short boot: every release profile reaches the step budget.
    profiles = ["base", "sstc", "svadu", "aia", "hypervisor", "hypervisor-aia", "rvv", "rvv-fp"]
    for profile in profiles:
        res = run(boot_base(args, ["--profile", profile], max_steps=1_000_000))
        rows.append({
            "test": f"profile_short_boot:{profile}",
            "pass": res["rc"] == 2 and res["steps"] == 1_000_000 and not res["panic"],
            "criteria": "rc=2, stop=MaxSteps, steps=1000000, no panic",
            "result": res,
        })

    # 3. Checkpoint split/resume at 1M steps must match uninterrupted 2M-step state.
    with tempfile.TemporaryDirectory(prefix="simir-gap-") as tmp:
        ckpt = str(Path(tmp) / "boot.ckpt")
        full = run(boot_base(args, []))
        split = run(boot_base(args, [
            "--checkpoint-at", "1000000", "--checkpoint-out", ckpt,
        ]))
        resume = run(boot_base(args, ["--checkpoint-in", ckpt]))
        same = (
            full["steps"] == resume["steps"] == 2_000_000
            and full["traps"] == resume["traps"]
            and full["pc"] == resume["pc"]
            and split["rc"] == 0
        )
        rows.append({
            "test": "checkpoint_split_resume",
            "pass": same,
            "criteria": "split rc=0; resumed steps/traps/pc equal uninterrupted 2M-step run",
            "result": {"full": full, "split": split, "resume": resume},
        })

        # 4. Sampled dump evidence on a short boot.
        dump_path = Path(tmp) / "short-boot.log"
        dumped = run(boot_base(args, [
            "--accuracy", "events", "--speed", "reference",
            "--dump", str(dump_path), "--dump-layer", "ir,dialect",
            "--dump-category", "decode,memory", "--dump-sample", "10000",
        ]))
        lines = dump_path.read_text(encoding="utf-8", errors="replace").splitlines() if dump_path.exists() else []
        decode_lines = sum(1 for line in lines if "category=decode" in line)
        rows.append({
            "test": "dump_sampling",
            "pass": dumped["rc"] == 2 and dumped["steps"] == 2_000_000 and decode_lines > 0,
            "criteria": "rc=2, steps=2000000, dump decode lines > 0",
            "result": {"run": dumped, "dump_lines": len(lines), "decode_lines": decode_lines},
        })

    payload = {"schema": "simir-boot-gap-tests-v1", "rows": rows, "all_pass": all(r["pass"] for r in rows)}
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if args.markdown:
        lines = [
            "---",
            "kind: doc",
            "audience: user maintainer",
            "updated: 2026-12-27",
            "---",
            "# Linux boot gap tests",
            "",
            f"All pass: `{payload['all_pass']}`; rows: {len(rows)}.",
            "",
            "| Test | Pass | Criteria | rc | steps | traps | pc | wall (s) |",
            "|---|---|---|---:|---:|---:|---|---:|",
        ]
        for row in rows:
            res = row["result"]
            if "run" in res:
                res = res["run"]
            elif "resume" in res:
                res = res["resume"]
            lines.append(
                f"| {row['test']} | {row['pass']} | {row['criteria']} | {res.get('rc')} | "
                f"{res.get('steps')} | {res.get('traps')} | {res.get('pc')} | {res.get('wall_s')} |"
            )
        Path(args.markdown).write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"[boot-gap] all_pass={payload['all_pass']} rows={len(rows)} -> {args.out}")
    return 0 if payload["all_pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
