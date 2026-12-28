#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Upstream riscv-tests suite adapter (DV-01 D1).

Compiles upstream riscv-tests ISA sources with clang/LLD against a patched environment
header whose pass/fail writer targets the QEMU sifive_test test-exit device, runs each
ELF on simIR, and prints an env-gated summary with an explicit claim scope. Missing
upstream sources, compiler, or simIR binary skip cleanly.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

DEFAULT_SUITES = ["rv64ui", "rv64um", "rv64ua", "rv64uf", "rv64ud", "rv64uc", "rv64uzba", "rv64uzbb", "rv64uzbs"]
MARCH = "rv64imafdc_zicsr_zifencei_zba_zbb_zbs"
CLAIM = (
    "upstream riscv-tests ISA source subset compiled through the patched env pass/fail "
    "writer and run on simIR; per-suite results cover only the listed suites and tests, "
    "not full-ISA compliance and not a formal proof"
)

LINK_LD = """OUTPUT_ARCH(riscv)
ENTRY(_start)
SECTIONS {
  . = 0x80000000;
  .text.init : { *(.text.init) }
  . = ALIGN(0x1000);
  .tohost : { *(.tohost) }
  . = ALIGN(0x1000);
  .text : { *(.text) }
  . = ALIGN(0x1000);
  .data : { *(.data) }
  .bss : { *(.bss) }
  _end = .;
}
"""

OLD_WRITE_TOHOST = """  write_tohost:                                                         \\
        sw TESTNUM, tohost, t5;                                         \\
        sw zero, tohost + 4, t5;                                        \\
        j write_tohost;                                                 \\"""

NEW_WRITE_TOHOST = """  write_tohost:                                                         \\
        li t5, 0x100000;                                                \\
        li t6, 1;                                                       \\
        beq TESTNUM, t6, 2f;                                            \\
        srli t6, TESTNUM, 1;                                            \\
        slli t6, t6, 16;                                                \\
        li t5, 0x3333;                                                  \\
        or t6, t6, t5;                                                  \\
        li t5, 0x100000;                                                \\
        j 3f;                                                           \\
  2:    li t6, 0x5555;                                                  \\
  3:    sw t6, 0(t5);                                                   \\
        j 3b;                                                           \\"""


def patch_header(text):
    """Map riscv-tests pass/fail writes to the sifive_test test-exit words."""
    if NEW_WRITE_TOHOST in text:
        return text
    if OLD_WRITE_TOHOST not in text:
        raise ValueError("riscv_test.h write_tohost block not found")
    return text.replace(OLD_WRITE_TOHOST, NEW_WRITE_TOHOST, 1)


def prepare_build(src):
    """Build the patched include/linker tree in a temporary directory."""
    src = Path(src)
    build = Path(tempfile.mkdtemp(prefix="simir-upstream-suite-"))
    shutil.copytree(src / "env", build / "env")
    shutil.copytree(src / "isa/macros", build / "isa/macros")
    header = build / "env/p/riscv_test.h"
    header.write_text(patch_header(header.read_text(encoding="utf-8")), encoding="utf-8")
    (build / "link.ld").write_text(LINK_LD, encoding="utf-8")
    return build


def list_tests(src, suites):
    """Return [(suite, Path)] for existing .S sources in the selected suites."""
    tests = []
    for suite in suites:
        directory = Path(src) / "isa" / suite
        if not directory.is_dir():
            continue
        for path in sorted(directory.glob("*.S")):
            tests.append((suite, path))
    return tests


def compile_test(src, build, test_path, out, cc, lld):
    command = [
        cc, "--target=riscv64", f"-march={MARCH}", "-mabi=lp64", "-mcmodel=medany",
        "-nostdlib", "-static",
        "-I", str(build / "env/p"), "-I", str(build / "isa/macros/scalar"),
        "-T", str(build / "link.ld"), "-fuse-ld=lld", f"--ld-path={lld}",
        "-Wl,--no-relax", "-o", str(out), str(test_path),
    ]
    proc = subprocess.run(command, capture_output=True, text=True)
    return proc.returncode, proc.stderr


def classify(returncode, stderr):
    """Map a simIR run outcome to pass/fail/skip."""
    if returncode == 0 and "guest PASS" in stderr:
        return "pass"
    if returncode == 1 or "guest FAIL" in stderr or "guest fail" in stderr:
        return "fail"
    if "guest PASS" in stderr:
        return "pass"
    return "fail"


def summarize(results):
    """Aggregate [(suite, status, reason)] rows into per-suite and total summaries."""
    per_suite = {}
    for suite, status, _ in results:
        counts = per_suite.setdefault(suite, {"pass": 0, "fail": 0, "skip": 0})
        counts[status] += 1
    lines = []
    for suite in sorted(per_suite):
        c = per_suite[suite]
        lines.append(
            f"UPSTREAM_SUITE suite={suite} total={c['pass'] + c['fail'] + c['skip']} "
            f"pass={c['pass']} fail={c['fail']} skip={c['skip']}"
        )
    total = {
        key: sum(c[key] for c in per_suite.values()) for key in ("pass", "fail", "skip")
    }
    lines.append(
        f"UPSTREAM_SUITE_SUMMARY total={total['pass'] + total['fail'] + total['skip']} "
        f"pass={total['pass']} fail={total['fail']} skip={total['skip']} claim=\"{CLAIM}\""
    )
    return lines, total


def main(argv=None):
    parser = argparse.ArgumentParser(description="upstream riscv-tests suite adapter (DV-01)")
    parser.add_argument("--src", default=os.environ.get("SIM_RISCV_TESTS_SRC", ""))
    parser.add_argument("--simir", default=os.environ.get("SIMIR_BIN", "target/release/simir"))
    parser.add_argument("--cc", default=os.environ.get("SIM_CC", "clang"))
    parser.add_argument("--lld", default=os.environ.get("SIM_LLD", "ld.lld"))
    parser.add_argument("--suites", default=",".join(DEFAULT_SUITES))
    parser.add_argument("--limit", type=int, default=0)
    parser.add_argument("--max-steps", type=int, default=200000)
    parser.add_argument("--json", default="")
    args = parser.parse_args(argv)

    src = Path(args.src)
    simir = Path(args.simir)
    if not src.is_dir() or not (src / "env/p/riscv_test.h").is_file():
        print(f"UPSTREAM_SUITE SKIP: upstream riscv-tests source not found (SIM_RISCV_TESTS_SRC={args.src or 'unset'})")
        return 0
    if not simir.is_file():
        print(f"UPSTREAM_SUITE SKIP: simIR binary not built ({simir})")
        return 0
    if shutil.which(args.cc) is None or not (Path(args.lld).is_file() or shutil.which(args.lld)):
        print("UPSTREAM_SUITE SKIP: clang/ld.lld not available")
        return 0

    suites = [s.strip() for s in args.suites.split(",") if s.strip()]
    tests = list_tests(src, suites)
    if args.limit:
        limited, counts = [], {}
        for suite, path in tests:
            counts[suite] = counts.get(suite, 0) + 1
            if counts[suite] <= args.limit:
                limited.append((suite, path))
        tests = limited

    build = prepare_build(src)
    results = []
    try:
        for suite, path in tests:
            elf = build / f"{suite}-{path.stem}.elf"
            rc, err = compile_test(src, build, path, elf, args.cc, args.lld)
            if rc != 0:
                results.append((suite, "skip", f"compile {path.name}: {err.strip()[:120]}"))
                continue
            run = subprocess.run(
                [str(simir), "run", str(elf), "--board", "virt", "--max-steps", str(args.max_steps)],
                capture_output=True, text=True, timeout=60,
            )
            status = classify(run.returncode, run.stderr)
            results.append((suite, status, f"{path.name} rc={run.returncode} {run.stderr.strip()[:120]}"))
    finally:
        shutil.rmtree(build, ignore_errors=True)

    lines, total = summarize(results)
    for line in lines:
        print(line)
    failures = [r for r in results if r[1] == "fail"]
    for suite, status, reason in failures:
        print(f"UPSTREAM_SUITE FAIL suite={suite} {reason}")
    if args.json:
        Path(args.json).write_text(json.dumps({
            "claim": CLAIM,
            "total": total,
            "results": [{"suite": s, "status": st, "reason": r} for s, st, r in results],
        }, indent=2) + "\n", encoding="utf-8")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
