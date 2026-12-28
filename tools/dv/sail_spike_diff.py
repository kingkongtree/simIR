#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Sail/Spike differential for upstream riscv-tests (DV-02 D1).

Compiles each upstream ISA test twice: a simIR ELF through the patched pass/fail writer
(sifive_test at 0x100000) and an unpatched HTIF ELF for Sail (default reference) and Spike
(fallback reference). Compares pass/fail outcomes and classifies every deviation by side
(simir vs sail vs spike) or resource failure. Missing sources, binaries, or compiler skip
cleanly; no full-ISA compliance or formal-proof claim is made.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import upstream_suite as us  # noqa: E402

SPIKE_ISA = "rv64imafdc_zicsr_zifencei_zba_zbb_zbs"
DEFAULT_SUITES = list(us.DEFAULT_SUITES)
CLAIM = (
    "pinned Sail and Spike reference differential over the upstream riscv-tests ISA source "
    "subset using the unpatched HTIF pass/fail writers versus simIR's patched sifive_test "
    "writer; per-suite outcome agreement with classified deviations, not full-ISA "
    "compliance and not a formal proof"
)


def prepare_unpatched_build(src):
    """Copy env/macros and linker script without the simIR write_tohost patch."""
    src = Path(src)
    build = Path(tempfile.mkdtemp(prefix="simir-sail-spike-"))
    shutil.copytree(src / "env", build / "env")
    shutil.copytree(src / "isa/macros", build / "isa/macros")
    (build / "link.ld").write_text(us.LINK_LD, encoding="utf-8")
    return build


def run_cmd(command, timeout=60):
    try:
        return subprocess.run(command, capture_output=True, text=True, timeout=timeout), None
    except (OSError, subprocess.TimeoutExpired) as exc:
        return None, str(exc)[:120]


def classify_simir(proc):
    return "pass" if proc is not None and proc.returncode == 0 and "guest PASS" in proc.stderr else "fail"


def classify_sail(proc):
    if proc is None:
        return "fail"
    ok = proc.returncode == 0 and "SUCCESS" in proc.stdout and "FAIL" not in proc.stdout
    return "pass" if ok else "fail"


def classify_spike(proc):
    return "pass" if proc is not None and proc.returncode == 0 else "fail"


def deviation_class(simir, sail, spike, error):
    if error:
        return "resource"
    if simir == sail == spike:
        return "match"
    if sail != spike:
        return "sail_vs_spike"
    if simir != sail:
        return "simir_vs_reference"
    return "other"


def main(argv=None):
    parser = argparse.ArgumentParser(description="Sail/Spike differential over riscv-tests (DV-02)")
    parser.add_argument("--src", default=os.environ.get("SIM_RISCV_TESTS_SRC", ""))
    parser.add_argument("--simir", default=os.environ.get("SIMIR_BIN", "target/release/simir"))
    parser.add_argument("--sail", default=os.environ.get("SIM_SAIL_BIN", ""))
    parser.add_argument("--spike", default=os.environ.get("SIM_SPIKE_BIN", ""))
    parser.add_argument("--cc", default=os.environ.get("SIM_CC", "clang"))
    parser.add_argument("--lld", default=os.environ.get("SIM_LLD", "ld.lld"))
    parser.add_argument("--suites", default=",".join(DEFAULT_SUITES))
    parser.add_argument("--limit", type=int, default=0)
    parser.add_argument("--max-steps", type=int, default=200000)
    parser.add_argument("--timeout", type=int, default=60)
    parser.add_argument("--json", default="")
    args = parser.parse_args(argv)

    src = Path(args.src)
    simir = Path(args.simir)
    if not src.is_dir() or not (src / "env/p/riscv_test.h").is_file():
        print(f"SAIL_SPIKE_DIFF SKIP: upstream riscv-tests source not found (SIM_RISCV_TESTS_SRC={args.src or 'unset'})")
        return 0
    if not simir.is_file():
        print(f"SAIL_SPIKE_DIFF SKIP: simIR binary not built ({simir})")
        return 0
    if not args.sail or not Path(args.sail).is_file():
        print(f"SAIL_SPIKE_DIFF SKIP: Sail reference not configured (SIM_SAIL_BIN={args.sail or 'unset'})")
        return 0
    if not args.spike or not Path(args.spike).is_file():
        print(f"SAIL_SPIKE_DIFF SKIP: Spike fallback not configured (SIM_SPIKE_BIN={args.spike or 'unset'})")
        return 0
    if shutil.which(args.cc) is None or not (Path(args.lld).is_file() or shutil.which(args.lld)):
        print("SAIL_SPIKE_DIFF SKIP: clang/ld.lld not available")
        return 0

    suites = [s.strip() for s in args.suites.split(",") if s.strip()]
    tests = us.list_tests(src, suites)
    if args.limit:
        limited, counts = [], {}
        for suite, path in tests:
            counts[suite] = counts.get(suite, 0) + 1
            if counts[suite] <= args.limit:
                limited.append((suite, path))
        tests = limited

    build_simir = us.prepare_build(src)
    build_ref = prepare_unpatched_build(src)
    rows = []
    try:
        for suite, path in tests:
            name = path.stem
            elf_simir = build_simir / f"{suite}-{name}-simir.elf"
            elf_ref = build_ref / f"{suite}-{name}-htif.elf"
            rc, err = us.compile_test(src, build_simir, path, elf_simir, args.cc, args.lld)
            if rc != 0:
                rows.append({"suite": suite, "test": name, "simir": "skip", "sail": "skip",
                             "spike": "skip", "class": "compile_simir", "detail": err.strip()[:120]})
                continue
            rc, err = us.compile_test(src, build_ref, path, elf_ref, args.cc, args.lld)
            if rc != 0:
                rows.append({"suite": suite, "test": name, "simir": "skip", "sail": "skip",
                             "spike": "skip", "class": "compile_ref", "detail": err.strip()[:120]})
                continue
            proc_simir, err1 = run_cmd(
                [str(simir), "run", str(elf_simir), "--board", "virt", "--max-steps", str(args.max_steps)],
                args.timeout,
            )
            proc_sail, err2 = run_cmd([args.sail, str(elf_ref)], args.timeout)
            proc_spike, err3 = run_cmd([args.spike, f"--isa={SPIKE_ISA}", str(elf_ref)], args.timeout)
            error = err1 or err2 or err3 or ""
            simir_status = classify_simir(proc_simir)
            sail_status = classify_sail(proc_sail)
            spike_status = classify_spike(proc_spike)
            cls = deviation_class(simir_status, sail_status, spike_status, error)
            detail = error or ""
            if not detail and cls != "match":
                detail = (f"simir_rc={proc_simir.returncode if proc_simir else '-'} "
                          f"sail_rc={proc_sail.returncode if proc_sail else '-'} "
                          f"spike_rc={proc_spike.returncode if proc_spike else '-'}")
            rows.append({"suite": suite, "test": name, "simir": simir_status, "sail": sail_status,
                         "spike": spike_status, "class": cls, "detail": detail})
            print(f"SAIL_SPIKE_DIFF suite={suite} test={name} simir={simir_status} "
                  f"sail={sail_status} spike={spike_status} class={cls}")
    finally:
        shutil.rmtree(build_simir, ignore_errors=True)
        shutil.rmtree(build_ref, ignore_errors=True)

    per_suite = {}
    for row in rows:
        counts = per_suite.setdefault(row["suite"], {"total": 0, "match": 0, "deviation": 0, "skip": 0})
        counts["total"] += 1
        if row["simir"] == "skip":
            counts["skip"] += 1
        elif row["class"] == "match":
            counts["match"] += 1
        else:
            counts["deviation"] += 1
    for suite in sorted(per_suite):
        c = per_suite[suite]
        print(f"SAIL_SPIKE_SUITE suite={suite} total={c['total']} match={c['match']} "
              f"deviation={c['deviation']} skip={c['skip']}")
    deviations = [r for r in rows if r["class"] not in ("match", "compile_simir", "compile_ref") and r["simir"] != "skip"]
    total = {"total": len(rows), "match": sum(c["match"] for c in per_suite.values()),
             "deviation": len(deviations), "skip": sum(c["skip"] for c in per_suite.values())}
    print(f"SAIL_SPIKE_SUMMARY total={total['total']} match={total['match']} "
          f"deviation={total['deviation']} skip={total['skip']} claim=\"{CLAIM}\"")
    for row in deviations:
        print(f"SAIL_SPIKE_DEVIATION suite={row['suite']} test={row['test']} "
              f"class={row['class']} detail={row['detail']}")
    if args.json:
        Path(args.json).write_text(json.dumps({"claim": CLAIM, "summary": total,
                                               "suites": per_suite, "results": rows}, indent=2) + "\n",
                                    encoding="utf-8")
    return 1 if any(r["class"] == "resource" for r in rows) else 0


if __name__ == "__main__":
    sys.exit(main())
