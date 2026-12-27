#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the GEM5 trace adapter and pinned reference harness (TIM-02).

Uses a deterministic fake `simir` and a deterministic fake `gem5` stub so the adapter,
pinned config invocation, stats parsing, comparison report, provenance record, and the
clean-SKIP path are all exercised without a GEM5 installation.
"""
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
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


adapter = load_module("trace_adapter", HERE / "trace_adapter.py")
harness = load_module("gem5_harness", HERE / "gem5_harness.py")
vector_bench = load_module("vector_bench", HERE / "vector_bench.py")
vector_harness = load_module("vector_harness", HERE / "vector_harness.py")

TRACE = """; simIR event trace v1 (render only; never parsed)
seq=0 fetch pc=0x80000000 addr=0x80000000 width=4
seq=0 load pc=0x80000000 addr=0x80000100 width=8 value=0x1122334455667788
seq=0 commit pc=0x80000000 next=0x80000004 insn=0x00000013
seq=1 fetch pc=0x80000004 addr=0x80000004 width=4
seq=1 store pc=0x80000004 addr=0x80000108 width=8 value=0x1
seq=1 commit pc=0x80000004 next=0x80000008 insn=0x00000013
seq=2 fetch pc=0x80000008 addr=0x80000008 width=4
seq=2 commit pc=0x80000008 next=0x8000000c insn=0x00000013
seq=3 fetch pc=0x8000000c addr=0x8000000c width=4
seq=3 commit pc=0x8000000c next=0x80000010 insn=0x00000013
seq=3 domain=accel:0 commit pc=0x90000000 next=0x90000004 insn=0x0000000f
"""

SIMIR_STDOUT = """cache l1i: accesses=4 hits=3 misses=1 evictions=0 writebacks=0
cache l1d: accesses=2 hits=1 misses=1 evictions=0 writebacks=0
cache l2: disabled
cache l3: disabled
cache total: accesses=6 latency_cycles=9 average_latency=1.50
timing: cycles=10 instructions=4 traps=0 ipc=0.4000 cpi=2.5000
stalls: load_use=0 operand_wait=0 memory_busy=1 fetch_latency_extra=1 redirect_blocked=0
"""

GEM5_STATS = """---------- Begin Simulation Statistics ----------
simInsts                                   4                       # Number of instructions simulated
simTicks                                   25000                   # Number of ticks simulated
board.processor.cores.core.numCycles                           25                       # Number of simulated cycles
board.processor.cores.core.ipc                              0.160000                # IPC
board.cache_hierarchy.l1i-cache-0.overallAccesses::total          8                # total accesses
board.cache_hierarchy.l1i-cache-0.overallMisses::total            1                # total misses
board.cache_hierarchy.l1d-cache-0.overallAccesses::total          2                # total accesses
board.cache_hierarchy.l1d-cache-0.overallMisses::total            1                # total misses
board.cache_hierarchy.l2-cache-0.overallAccesses::total           2                # total accesses
board.cache_hierarchy.l2-cache-0.overallMisses::total             0                # total misses
---------- End Simulation Statistics ----------
"""


def write_executable(path: Path, text: str) -> Path:
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


def fake_simir() -> str:
    return f"""#!/usr/bin/env python3
import sys
args = sys.argv[1:]
if "--version" in args:
    print("simir 0.2.0 fake")
    raise SystemExit(0)
out = args[args.index("--events-out") + 1]
with open(out, "w", encoding="utf-8") as handle:
    handle.write({TRACE!r})
sys.stdout.write({SIMIR_STDOUT!r})
"""


def fake_gem5() -> str:
    return f"""#!/usr/bin/env python3
import sys
args = sys.argv[1:]
if "--version" in args or "--build-info" in args:
    print("gem5 version 26.0.0.0 fake")
    raise SystemExit(0)
max_insts = args[args.index("--max-insts") + 1]
stats = args[args.index("--stats") + 1]
outdir = args[args.index("--outdir") + 1]
import os
os.makedirs(outdir, exist_ok=True)
with open(stats, "w", encoding="utf-8") as handle:
    handle.write({GEM5_STATS!r})
print("[gem5-fake] ran", max_insts)
"""


class TraceAdapterTests(unittest.TestCase):
    def test_adapter_builds_deterministic_replay_elf(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            trace = Path(tmp) / "events.trace"
            trace.write_text(TRACE, encoding="utf-8")
            first = adapter.adapt(trace)
            second = adapter.adapt(trace)
            self.assertEqual(first, second)
            self.assertEqual(first["instructions"], 4, "accelerator-domain commits are ignored")
            self.assertEqual(first["entry_pc"], "0x80000000")
            elf = first["replay"]
            self.assertEqual(elf[0:4], b"\x7fELF")
            self.assertEqual(elf[4], 2)
            self.assertEqual(struct.unpack_from("<Q", elf, 24)[0], 0x80000000)
            phoff = struct.unpack_from("<Q", elf, 32)[0]
            phnum = struct.unpack_from("<H", elf, 56)[0]
            self.assertEqual(phnum, 1)
            _, _, p_offset, p_vaddr = struct.unpack_from("<IIQQ", elf, phoff)
            self.assertEqual(p_vaddr, 0x80000000)
            page = elf[p_offset : p_offset + 0x1000]
            for index in range(4):
                self.assertEqual(page[index * 4 : index * 4 + 4], (0x00000013).to_bytes(4, "little"))
            self.assertEqual(
                page[0x100:0x108],
                (0x1122334455667788).to_bytes(8, "little"),
                "load values seed unreached memory bytes",
            )
            self.assertEqual(page[0x108:0x110], (1).to_bytes(8, "little"))

    def test_adapter_rejects_traps_and_malformed_lines(self) -> None:
        with self.assertRaises(adapter.AdapterError):
            adapter.parse_trace(
                "; simIR event trace v1 (render only; never parsed)\n"
                "seq=0 fetch pc=0x80000000 addr=0x80000000 width=4\n"
                "seq=0 trap pc=0x80000000 cause=2 tval=0x0 epc=0x80000000 next=0x80000100\n"
            )
        with self.assertRaises(adapter.AdapterError):
            adapter.parse_trace("not a trace line\n")
        with self.assertRaises(adapter.AdapterError):
            adapter.parse_trace("; simIR event trace v1 (render only; never parsed)\n")
        with self.assertRaises(adapter.AdapterError):
            adapter.parse_trace(
                "seq=1 fetch pc=0x80000000 addr=0x80000000 width=4\n"
                "seq=1 commit pc=0x80000000 next=0x80000004 insn=0x00000013\n"
                "seq=0 commit pc=0x80000004 next=0x80000008 insn=0x00000013\n"
            )
        with tempfile.TemporaryDirectory() as tmp:
            bad = Path(tmp) / "bad.trace"
            bad.write_text("; x\nseq=0 trap pc=0 next=0 cause=2 tval=0 epc=0\n", encoding="utf-8")
            rc = adapter.main([str(bad), "--out-dir", str(Path(tmp) / "out")])
            self.assertEqual(rc, 2)
            self.assertFalse((Path(tmp) / "out" / "replay.elf").exists())


class HarnessTests(unittest.TestCase):
    def test_absent_gem5_skips_cleanly(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            stdout = io.StringIO()
            with contextlib.redirect_stdout(stdout):
                rc = harness.main(
                    [
                        "--gem5",
                        str(Path(tmp) / "missing-gem5"),
                        "--simir",
                        str(Path(tmp) / "missing-simir"),
                        "--elf",
                        str(Path(tmp) / "missing.elf"),
                        "--max-steps",
                        "4",
                        "--out-dir",
                        str(Path(tmp) / "out"),
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertIn("SKIP", stdout.getvalue())
            self.assertFalse((Path(tmp) / "out").exists())

    def test_harness_compares_against_fake_gem5_with_provenance(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            simir = write_executable(root / "simir", fake_simir())
            gem5 = write_executable(root / "gem5", fake_gem5())
            elf = root / "guest.elf"
            elf.write_bytes(b"\x7fELFguest")
            out_dir = root / "out"
            report_path = root / "report.json"
            markdown_path = root / "report.md"
            feedback_path = root / "feedback.json"
            args = [
                "--gem5",
                str(gem5),
                "--simir",
                str(simir),
                "--elf",
                str(elf),
                "--max-steps",
                "4",
                "--out-dir",
                str(out_dir),
                "--report",
                str(report_path),
                "--markdown",
                str(markdown_path),
                "--feedback",
                str(feedback_path),
            ]
            with contextlib.redirect_stdout(io.StringIO()):
                rc = harness.main(args)
            self.assertEqual(rc, 0)
            report = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertTrue(report["comparison"]["instructions_match"])
            self.assertEqual(report["simir"]["cycles"], 10)
            self.assertEqual(report["gem5"]["cycles"], 25)
            self.assertEqual(report["gem5"]["instructions"], 4)
            self.assertEqual(report["gem5"]["ipc"], 0.16)
            ipc_row = report["comparison"]["rows"]["ipc"]
            self.assertEqual(ipc_row["simir"], 0.4)
            self.assertEqual(ipc_row["delta_pct"], -60.0)
            self.assertEqual(report["comparison"]["rows"]["l1i_misses"]["delta"], 0)
            self.assertEqual(report["comparison"]["rows"]["l1d_misses"]["delta"], 0)
            provenance = report["provenance"]
            self.assertEqual(provenance["gem5_version"], "gem5 version 26.0.0.0 fake")
            self.assertEqual(provenance["simir_version"], "simir 0.2.0 fake")
            self.assertEqual(provenance["max_insts"], 4)
            self.assertEqual(
                provenance["gem5_pinned_config_sha256"],
                harness.sha256_file(HERE / "gem5_pinned.py"),
            )
            self.assertEqual(
                provenance["trace_sha256"],
                harness.sha256_file(out_dir / "events.trace"),
            )
            self.assertEqual(
                provenance["replay_sha256"],
                harness.sha256_file(out_dir / "replay.elf"),
            )
            self.assertEqual(
                provenance["elf_sha256"],
                harness.sha256_file(elf),
            )
            self.assertTrue(report_path.exists())
            self.assertIn("GEM5 pipeline reference comparison", markdown_path.read_text(encoding="utf-8"))
            self.assertEqual(provenance["cpu_preset"], "RiscvTimingSimpleCPU")
            feedback = json.loads(feedback_path.read_text(encoding="utf-8"))
            self.assertFalse(feedback["runtime_inference"])
            self.assertEqual(feedback["provenance"]["trace_sha256"], provenance["trace_sha256"])

            # Deterministic replay of the whole harness produces the same report rows.
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(harness.main(args), 0)
            second = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(report["comparison"], second["comparison"])
            self.assertEqual(report["simir"], second["simir"])
            self.assertEqual(report["gem5"], second["gem5"])

    def test_o3_cpu_preset_is_a_separate_provenance_identity(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            simir = write_executable(root / "simir", fake_simir())
            gem5 = write_executable(root / "gem5", fake_gem5())
            elf = root / "guest.elf"
            elf.write_bytes(b"\x7fELFguest")
            out_dir = root / "out-o3"
            report_path = root / "report-o3.json"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = harness.main(
                    [
                        "--gem5",
                        str(gem5),
                        "--simir",
                        str(simir),
                        "--elf",
                        str(elf),
                        "--max-steps",
                        "4",
                        "--cpu",
                        "o3",
                        "--out-dir",
                        str(out_dir),
                        "--report",
                        str(report_path),
                    ]
                )
            self.assertEqual(rc, 0)
            report = json.loads(report_path.read_text(encoding="utf-8"))
            provenance = report["provenance"]
            self.assertEqual(provenance["cpu_preset"], "RiscvO3CPU")
            self.assertEqual(
                provenance["gem5_pinned_config_sha256"],
                harness.sha256_file(HERE / "gem5_pinned_o3.py"),
            )
            self.assertNotEqual(
                provenance["gem5_pinned_config_sha256"],
                harness.sha256_file(HERE / "gem5_pinned.py"),
            )


VECTOR_SIMIR_STDOUT = """timing: cycles=10 instructions=4 traps=0 ipc=0.4000 cpi=2.5000
stalls: load_use=0 operand_wait=0 memory_busy=0 fetch_latency_extra=0 redirect_blocked=0
queue: cycles=20 commands=4 uops=10 traps=0 ipc=0.2000 cpi=5.0000
queue-stalls: fetch_latency_extra=0 memory_busy=0 command_queue_full=0 rob_full=0 uop_queue_full=0 reservation_full=2 issue_busy=0 scoreboard_wait=0 throughput_wait=3 redirect_blocked=0
queue-occupancy: cq_peak=2 uq_peak=3 rs_peak=4 rob_peak=5
queue-cache: accesses=0 latency_cycles=0 average_latency=0.00
"""

VECTOR_GEM5_STATS = """---------- Begin Simulation Statistics ----------
simInsts                                   4                       # Number of instructions simulated
board.processor.cores.core.numCycles                           25                       # Number of simulated cycles
board.processor.cores.core.ipc                              0.160000                # IPC
board.processor.cores.core.commitStats0.numVecInsts             3                # vector insts
board.processor.cores.core.vecInstQueueReads                    6                # vector IQ reads
board.processor.cores.core.vecInstQueueWrites                   5                # vector IQ writes
board.processor.cores.core.vecInstQueueWakeupAccesses           4                # vector IQ wakeups
board.processor.cores.core.vecAluAccesses                      5                # vector alu
board.processor.cores.core.executeStats0.numVecRegReads        4                # vector reg reads
board.processor.cores.core.executeStats0.numVecRegWrites       3                # vector reg writes
board.processor.cores.core.rob.writes                          9                # rob writes
board.processor.cores.core.rob.reads                           2                # rob reads
board.processor.cores.core.iew.iqFullEvents                    0                # iq full
---------- End Simulation Statistics ----------
"""


def fake_vector_simir() -> str:
    return f"""#!/usr/bin/env python3
import sys
args = sys.argv[1:]
if "--version" in args:
    print("simir 0.2.0 fake")
    raise SystemExit(0)
sys.stdout.write({VECTOR_SIMIR_STDOUT!r})
raise SystemExit(2)
"""


def fake_vector_gem5() -> str:
    return f"""#!/usr/bin/env python3
import sys, os
args = sys.argv[1:]
if "--version" in args or "--build-info" in args:
    print("gem5 version 26.0.0.0 fake")
    raise SystemExit(0)
stats = args[args.index("--stats") + 1]
outdir = args[args.index("--outdir") + 1]
os.makedirs(outdir, exist_ok=True)
with open(stats, "w", encoding="utf-8") as handle:
    handle.write({VECTOR_GEM5_STATS!r})
"""


class VectorHarnessTests(unittest.TestCase):
    def test_vector_bench_elfs_are_deterministic_and_length_matched(self) -> None:
        for name in ("vec_alu", "vec_mem", "vec_fp"):
            simir = vector_bench.elf_bytes(name, gem5_variant=False)
            gem5 = vector_bench.elf_bytes(name, gem5_variant=True)
            self.assertEqual(simir, vector_bench.elf_bytes(name, gem5_variant=False))
            self.assertEqual(gem5, vector_bench.elf_bytes(name, gem5_variant=True))
            self.assertEqual(simir[0:4], b"\x7fELF")
            self.assertEqual(simir[4], 2)
            self.assertEqual(struct.unpack_from("<Q", simir, 24)[0], 0x80000000)
            self.assertEqual(len(simir), len(gem5), "setup variants must have equal length")
            words_simir = vector_bench.kernel_words(name, False)
            words_gem5 = vector_bench.kernel_words(name, True)
            self.assertEqual(len(words_simir), len(words_gem5))
            self.assertNotEqual(words_simir[:3], words_gem5[:3])
            self.assertIn(0x00000013, words_gem5[:3], "GEM5 SE variant replaces CSR writes with NOPs")
        self.assertEqual(vector_bench.KERNELS["vec_fp"]["profile"], "rvv-fp")

    def test_vector_harness_absent_gem5_skips_cleanly(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            stdout = io.StringIO()
            with contextlib.redirect_stdout(stdout):
                rc = vector_harness.main(
                    [
                        "--gem5",
                        str(Path(tmp) / "missing-gem5"),
                        "--simir",
                        str(Path(tmp) / "missing-simir"),
                        "--out-dir",
                        str(Path(tmp) / "out"),
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertIn("SKIP", stdout.getvalue())

    def test_vector_harness_reports_vector_occupancy_with_fake_tools(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            simir = write_executable(root / "simir", fake_vector_simir())
            gem5 = write_executable(root / "gem5", fake_vector_gem5())
            out_dir = root / "out"
            report_path = root / "report.json"
            markdown_path = root / "report.md"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = vector_harness.main(
                    [
                        "--gem5",
                        str(gem5),
                        "--simir",
                        str(simir),
                        "--out-dir",
                        str(out_dir),
                        "--max-steps",
                        "4",
                        "--kernels",
                        "vec_alu,vec_fp",
                        "--report",
                        str(report_path),
                        "--markdown",
                        str(markdown_path),
                    ]
                )
            self.assertEqual(rc, 0)
            report = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(report["schema"], "simir-gem5-vector-reference-report-v1")
            self.assertEqual(len(report["rows"]), 2)
            self.assertEqual([row["kernel"] for row in report["rows"]], ["vec_alu", "vec_fp"])
            self.assertEqual([row["profile"] for row in report["rows"]], ["rvv", "rvv-fp"])
            row = report["rows"][0]
            self.assertTrue(row["comparison"]["instructions_match"])
            self.assertEqual(row["simir"]["occupancy"]["rob_peak"], 5)
            self.assertEqual(row["simir"]["queue"]["cycles"], 20)
            self.assertEqual(row["gem5"]["vector_instructions"], 3)
            self.assertEqual(row["gem5"]["vec_inst_queue_reads"], 6)
            self.assertEqual(row["gem5"]["rob_writes"], 9)
            provenance = report["provenance"]
            self.assertEqual(provenance["cpu_preset"], "RiscvO3CPU+RVV")
            self.assertEqual(
                provenance["gem5_pinned_config_sha256"],
                harness.sha256_file(HERE / "gem5_pinned_rvv.py"),
            )
            self.assertNotEqual(
                provenance["gem5_pinned_config_sha256"],
                harness.sha256_file(HERE / "gem5_pinned_o3.py"),
            )
            self.assertFalse(report["runtime_inference"])
            self.assertIn("GEM5 RVV vector reference rows", markdown_path.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
