#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the bare-metal fuzzy/stress timing suite (TIM-08)."""
from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import stat
import struct
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load_module(name: str, path: Path):
    sys.path.insert(0, str(path.parent))
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


fuzz = load_module("fuzz_stress", HERE / "fuzz_stress.py")


def write_executable(path: Path, text: str) -> Path:
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


def fake_simir(missing: str = "", nondeterministic: bool = False) -> str:
    state = 'raise SystemExit(2)' if nondeterministic else "raise SystemExit(2)"
    nondet = """
state = sys.argv[0] + ".count"
try:
    counter = int(open(state).read())
except OSError:
    counter = 0
open(state, "w").write(str(counter + 1))
cycles = 10 + counter
""" if nondeterministic else "cycles = 20 if '--memory-latency' in args else 10"
    return f"""#!/usr/bin/env python3
import sys, os
args = sys.argv[1:]
out_dir_env = args[args.index("--out") + 1] if "--out" in args else ""
if "--max-steps" in args and "--out" not in args:
    elf = args[args.index("elf") + 1] if "elf" in args else ""
{nondet}
lines = [
    "timing: cycles=%d instructions=%d traps=0 ipc=0.5000 cpi=2.0000" % (cycles, int(args[args.index("--max-steps") + 1])),
    "stalls: load_use=0 operand_wait=0 memory_busy=0 fetch_latency_extra=0 redirect_blocked=0",
]
if "--queue" in args:
    lines.append("queue: cycles=30 commands=4 uops=9 traps=0 ipc=0.2000 cpi=5.0000")
if "--store-buffer" in args:
    lines.append("hazards: store_buffer_full=0 store_forwarded=2 store_buffer_drained=3 structural_hazard=0")
if "--tlb" in args:
    lines.append("tlb: accesses=4 hits=1 misses=3 walks=4 walk_cycles=80")
if "--l1-prefetch" in args:
    lines.append("cache-model: mshr_wait_cycles=0 prefetches_l1i=0 prefetches_l1d=4 prefetches_l2=2 prefetches_l3=0")
if "--multihart" in args:
    lines.append("contention: harts=2 shared_ports=1 shared_accesses=3 contention_cycles=6")
if "{missing}":
    lines = [line for line in lines if "{missing}" not in line]
sys.stdout.write("\\n".join(lines) + "\\n")
sys.stderr.write("simir: guest did not exit within %s steps (pc=0x80000000 traps=0)\\n" % args[args.index("--max-steps") + 1])
{state}
"""


class FuzzStressTests(unittest.TestCase):
    def test_generated_elfs_are_deterministic_valid_and_distinct(self) -> None:
        for kind in fuzz.KINDS:
            first = fuzz.elf_bytes(kind, 0)
            self.assertEqual(first, fuzz.elf_bytes(kind, 0))
            self.assertEqual(first[0:4], b"\x7fELF")
            self.assertEqual(first[4], 2)
            self.assertEqual(struct.unpack_from("<Q", first, 24)[0], 0x80000000)
            self.assertGreater(len(first), 128)
        self.assertNotEqual(fuzz.elf_bytes("fuzz_mix", 0), fuzz.elf_bytes("fuzz_mix", 1))
        self.assertNotEqual(fuzz.elf_bytes("stress_cache", 0), fuzz.elf_bytes("stress_store", 0))

    def test_generator_cli_is_deterministic(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "fuzz.elf"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = fuzz.main(["gen", "--kind", "fuzz_mix", "--seed", "1", "--out", str(out)])
            self.assertEqual(rc, 0)
            self.assertEqual(out.read_bytes(), fuzz.elf_bytes("fuzz_mix", 1))

    def test_run_suite_passes_with_fake_simir(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            simir = write_executable(root / "simir", fake_simir())
            out_dir = root / "out"
            markdown = root / "summary.md"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = fuzz.main(
                    [
                        "run",
                        "--simir",
                        str(simir),
                        "--out-dir",
                        str(out_dir),
                        "--seeds",
                        "0",
                        "--kinds",
                        "fuzz_mix,stress_tlb",
                        "--configs",
                        "default,mem-latency-200,queue,hazards-forwarding,tlb-8x4k,cache-prefetch-nextline,contention-2harts",
                        "--max-steps",
                        "100",
                        "--markdown",
                        str(markdown),
                    ]
                )
            self.assertEqual(rc, 0)
            payload = json.loads((out_dir / "summary.json").read_text(encoding="utf-8"))
            self.assertTrue(payload["all_pass"])
            self.assertEqual(len(payload["rows"]), 2 * 7)
            self.assertTrue(all(row["deterministic"] for row in payload["rows"]))
            self.assertIn("Bare-metal fuzzy/stress timing rows", markdown.read_text(encoding="utf-8"))

    def test_suite_fails_closed_on_nondeterminism_and_missing_fields(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            nondet = write_executable(root / "simir-nd", fake_simir(nondeterministic=True))
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                rc = fuzz.main(
                    [
                        "run",
                        "--simir",
                        str(nondet),
                        "--out-dir",
                        str(root / "out-nd"),
                        "--seeds",
                        "0",
                        "--kinds",
                        "fuzz_mix",
                        "--configs",
                        "default",
                        "--max-steps",
                        "100",
                    ]
                )
            self.assertEqual(rc, 1)
            missing = write_executable(root / "simir-missing", fake_simir(missing="queue"))
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                rc = fuzz.main(
                    [
                        "run",
                        "--simir",
                        str(missing),
                        "--out-dir",
                        str(root / "out-missing"),
                        "--seeds",
                        "0",
                        "--kinds",
                        "fuzz_mix",
                        "--configs",
                        "default,queue",
                        "--max-steps",
                        "100",
                    ]
                )
            self.assertEqual(rc, 1)


if __name__ == "__main__":
    unittest.main()
