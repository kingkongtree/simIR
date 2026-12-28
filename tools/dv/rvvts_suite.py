#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""RVVTS vector compliance adapter (DV-02 D2).

Runs pre-generated riscv-vector-tests ELFs against Sail (default reference) and Spike
(fallback), and against simIR when a sifive_test-converted ELF directory is supplied.
The generator itself requires riscv64-unknown-elf-gcc (RVV 1.0), Go 1.19+, patched
pspike, and (for user mode) riscv-pk; these are env-level inputs and never bundled.
A missing or empty output directory skips cleanly with the pinned source commit.
"""

import argparse
import os
import subprocess
import sys
from pathlib import Path

RVVTS_SOURCE = "https://github.com/chipsalliance/riscv-vector-tests"
RVVTS_PIN = "f76bff121dce91b6b23e1d37be77a5e44af914c3"
SPIKE_ISA = "rv64gcv_zfh_zvfh_zvl128b_zve64d_zfh_zfhmin_zvfh"
CLAIM = (
    "pre-generated RVVTS stage2 ELFs run on simIR (converted sifive_test writer when "
    "provided) against pinned Sail default reference and Spike fallback; per-test outcome "
    "agreement with every deviation classified and attributed, not full vector compliance"
)


def collect_elfs(directory):
    """Return sorted ELF paths from an RVVTS output tree or a flat ELF directory."""
    root = Path(directory)
    files = []
    stage2 = sorted(root.glob("out/*/bin/stage2/*"))
    candidates = stage2 if stage2 else sorted(
        p for p in root.rglob("*") if p.is_file() and (p.suffix == ".elf" or p.parent.name == "stage2")
    )
    for path in candidates:
        try:
            if path.is_file() and path.read_bytes()[:4] == b"\x7fELF":
                files.append(path)
        except OSError:
            continue
    return files


def run_cmd(command, timeout=60):
    try:
        return subprocess.run(command, capture_output=True, text=True, timeout=timeout), None
    except (OSError, subprocess.TimeoutExpired) as exc:
        return None, str(exc)[:120]


def classify_sail(proc):
    if proc is None:
        return "fail"
    return "pass" if proc.returncode == 0 and "SUCCESS" in proc.stdout and "FAIL" not in proc.stdout else "fail"


def classify_spike(proc):
    return "pass" if proc is not None and proc.returncode == 0 else "fail"


def classify_simir(proc):
    return "pass" if proc is not None and proc.returncode == 0 and "guest PASS" in proc.stderr else "fail"


def deviation_class(simir, sail, spike):
    if sail != spike:
        return "sail_vs_spike"
    if simir and simir != sail:
        return "simir_vs_reference"
    return "match"


def main(argv=None):
    parser = argparse.ArgumentParser(description="RVVTS compliance adapter (DV-02)")
    parser.add_argument("--dir", default=os.environ.get("SIM_RVVTS_DIR", ""))
    parser.add_argument("--simir-dir", default=os.environ.get("SIM_RVVTS_SIMIR_DIR", ""))
    parser.add_argument("--sail", default=os.environ.get("SIM_SAIL_BIN", ""))
    parser.add_argument("--spike", default=os.environ.get("SIM_SPIKE_BIN", ""))
    parser.add_argument("--simir", default=os.environ.get("SIMIR_BIN", "target/release/simir"))
    parser.add_argument("--spike-isa", default=os.environ.get("SIM_RVVTS_SPIKE_ISA", SPIKE_ISA))
    parser.add_argument("--sail-config", default=os.environ.get("SIM_SAIL_CONFIG", ""))
    parser.add_argument("--simir-profile", default=os.environ.get("SIM_RVVTS_SIMIR_PROFILE", "rvv"))
    parser.add_argument("--limit", type=int, default=0)
    parser.add_argument("--timeout", type=int, default=60)
    parser.add_argument("--max-steps", type=int, default=2000000)
    parser.add_argument("--json", default="")
    args = parser.parse_args(argv)

    base = f"RVVTS_SUITE source={RVVTS_SOURCE} pin={RVVTS_PIN}"
    if not args.dir or not Path(args.dir).is_dir():
        print(f"{base} SKIP: SIM_RVVTS_DIR not set or missing (generator needs riscv64-unknown-elf-gcc, Go 1.19+, pspike)")
        return 0
    elfs = collect_elfs(args.dir)
    if not elfs:
        print(f"{base} SKIP: no stage2 ELF found under SIM_RVVTS_DIR={args.dir}")
        return 0
    if not args.sail or not Path(args.sail).is_file():
        print(f"{base} SKIP: Sail reference not configured (SIM_SAIL_BIN)")
        return 0
    if not args.spike or not Path(args.spike).is_file():
        print(f"{base} SKIP: Spike fallback not configured (SIM_SPIKE_BIN)")
        return 0
    if args.limit:
        elfs = elfs[: args.limit]

    simir_dir = Path(args.simir_dir) if args.simir_dir else None
    rows = []
    resource_errors = 0
    for elf in elfs:
        sail_cmd = [args.sail]
        if args.sail_config:
            sail_cmd += ["--config", args.sail_config]
        sail_cmd.append(str(elf))
        sail_proc, err1 = run_cmd(sail_cmd, args.timeout)
        spike_proc, err2 = run_cmd([args.spike, f"--isa={args.spike_isa}", str(elf)], args.timeout)
        sail_status = classify_sail(sail_proc)
        spike_status = classify_spike(spike_proc)
        simir_status = "skip"
        err3 = ""
        if simir_dir and Path(args.simir).is_file():
            converted = simir_dir / elf.name
            if converted.is_file():
                proc, err3 = run_cmd(
                    [args.simir, "run", str(converted), "--board", "virt", "--profile", args.simir_profile,
                     "--max-steps", str(args.max_steps)],
                    args.timeout,
                )
                simir_status = classify_simir(proc)
        if err1 or err2 or err3:
            resource_errors += 1
        cls = deviation_class(simir_status, sail_status, spike_status)
        rows.append({"test": elf.name, "simir": simir_status, "sail": sail_status,
                     "spike": spike_status, "class": cls, "detail": err1 or err2 or err3})
        print(f"RVVTS_DIFF test={elf.name} simir={simir_status} sail={sail_status} "
              f"spike={spike_status} class={cls}")

    match = sum(1 for r in rows if r["class"] == "match")
    deviations = [r for r in rows if r["class"] != "match"]
    print(f"RVVTS_SUMMARY total={len(rows)} match={match} deviation={len(deviations)} "
          f"claim=\"{CLAIM}\"")
    for r in deviations:
        print(f"RVVTS_DEVIATION test={r['test']} class={r['class']} detail={r['detail']}")
    if args.json:
        import json
        Path(args.json).write_text(json.dumps({"pin": RVVTS_PIN, "claim": CLAIM, "results": rows},
                                              indent=2) + "\n", encoding="utf-8")
    return 1 if resource_errors else 0


if __name__ == "__main__":
    sys.exit(main())
