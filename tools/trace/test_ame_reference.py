#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the COV-14 NEMU AME reference-backend check."""
from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TRACE = ROOT / "tools" / "trace"
AME = TRACE / "ame_reference.py"
WORKLOADS = TRACE / "workloads" / "workloads.json"

sys.path.insert(0, str(TRACE))
import ame_reference  # noqa: E402


def run_tool(*args: str, env: dict | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(AME), *args],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


def write_tool(path: Path, body: str) -> Path:
    path.write_text(f"#!{sys.executable}\n{body}", encoding="utf-8")
    path.chmod(0o755)
    return path


def expected_golden() -> bytes:
    spec = json.loads(WORKLOADS.read_text(encoding="utf-8"))
    workload = next(w for w in spec["workloads"] if w["id"] == "ame_gemm_epilogue_pilot")
    lhs, rhs, bias = workload["functions"][0]["inputs"]
    a = [(i % 3) + 1 for i in range(256)]
    b = [(i % 5) + 1 for i in range(256)]
    bias_flat = [i % 17 for i in range(256)]
    assert lhs["pattern"] == "mod3plus1"
    assert rhs["pattern"] == "mod5plus1"
    assert bias["pattern"] == "seq_mod17"
    out = bytearray()
    for i in range(16):
        for j in range(16):
            acc = sum(a[i * 16 + k] * b[k * 16 + j] for k in range(16))
            out.append(max(acc + bias_flat[i * 16 + j], 0) & 0xFF)
    return bytes(out)


class AmeReferenceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.dir = Path(self.temp.name)
        self.golden = expected_golden()

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_instruction_encodings_use_ame_opcode_and_fields(self) -> None:
        self.assertEqual(ame_reference.OPCODE_AME, 0x2B)
        self.assertEqual(ame_reference.minit(), 0x0000002B)
        self.assertEqual(ame_reference.msetcfg(5, 1), (4 << 28) | (1 << 25) | (5 << 15) | (1 << 7) | 0x2B)
        self.assertEqual(ame_reference.msettilemi(16), (2 << 28) | (16 << 15) | 0x2B)
        self.assertEqual(ame_reference.msettileni(16), (3 << 28) | (16 << 15) | 0x2B)
        self.assertEqual(ame_reference.msettileki(16), (1 << 28) | (16 << 15) | 0x2B)
        self.assertEqual(ame_reference.mzero(4), (4 << 7) | (3 << 12) | 0x2B)
        self.assertEqual(
            ame_reference.mldst(0b0010, 1, 5, 6, 4),
            (2 << 28) | (1 << 25) | (6 << 20) | (5 << 15) | (1 << 12) | (4 << 7) | 0x2B,
        )
        self.assertEqual(
            ame_reference.mma(0, 0, 1, 4),
            (1 << 20) | (2 << 12) | (4 << 7) | 0x2B,
        )
        self.assertEqual(
            ame_reference.msync(0b1010, 0, 5),
            (0b1010 << 28) | (5 << 15) | (4 << 12) | 0x2B,
        )
        for word in (
            ame_reference.minit(),
            ame_reference.msetcfg(5, 0),
            ame_reference.mldst(0, 0, 5, 6, 0),
            ame_reference.mma(0, 0, 1, 4),
            ame_reference.msync(0b1001, 0, 0),
        ):
            self.assertEqual(word & 0x7F, 0x2B)

    def test_build_seed_is_deterministic_and_matches_independent_scalar(self) -> None:
        spec = json.loads(WORKLOADS.read_text(encoding="utf-8"))
        workload = next(w for w in spec["workloads"] if w["id"] == "ame_gemm_epilogue_pilot")
        first = ame_reference.build_seed(workload)
        second = ame_reference.build_seed(workload)
        self.assertEqual(first, second)
        assembly, expected = first
        self.assertEqual(len(expected), 256)
        self.assertEqual(expected, self.golden)
        self.assertIn(".option norelax", assembly)
        self.assertIn("_start:", assembly)
        self.assertIn("  .word 0x0000002b", assembly)
        self.assertIn("  .word 0x0000006b", assembly)
        self.assertIn("A_data:", assembly)
        self.assertIn("B_data:", assembly)
        self.assertIn("OUT_data:", assembly)
        self.assertEqual(assembly.count("  .byte "), 16 * 16 * 2)

    def test_build_seed_rejects_non_pilot_inputs(self) -> None:
        spec = json.loads(WORKLOADS.read_text(encoding="utf-8"))
        workload = next(w for w in spec["workloads"] if w["id"] == "ame_gemm_epilogue_pilot")
        workload["functions"][0]["inputs"][0]["shape"] = [16, 8]
        with self.assertRaises(ame_reference.AmeError):
            ame_reference.build_seed(workload)
        with self.assertRaises(ame_reference.AmeError):
            ame_reference.pattern_flat("i8", [1], "missing")

    def test_missing_configuration_skips_cleanly(self) -> None:
        out = self.dir / "skip"
        result = run_tool("--out", str(out), env={})
        self.assertEqual(result.returncode, 0)
        self.assertIn("SKIP", result.stdout)
        self.assertFalse(out.exists())

    def test_golden_mismatch_fails_closed_before_writing(self) -> None:
        files = {}
        for name in ("nemu", "cc", "ld", "objcopy"):
            files[name] = self.dir / name
            files[name].write_text("stub\n", encoding="utf-8")
        bad_golden = self.dir / "bad_golden.bin"
        bad_golden.write_bytes(b"\x00" * 256)
        out = self.dir / "mismatch"
        result = run_tool(
            "--out",
            str(out),
            "--golden",
            str(bad_golden),
            env={
                "SIM_NEMU_BIN": str(files["nemu"]),
                "SIM_RISCV_CC": str(files["cc"]),
                "SIM_RISCV_LD": str(files["ld"]),
                "SIM_RISCV_OBJCOPY": str(files["objcopy"]),
            },
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("FAIL", result.stderr)
        self.assertFalse((out / "backend_record.json").exists())

    def test_fake_backend_pipeline_records_match_and_is_deterministic(self) -> None:
        cc = write_tool(
            self.dir / "fake-cc",
            "import sys\n"
            "args = sys.argv[1:]\n"
            "out = args[args.index('-o') + 1]\n"
            "open(out, 'wb').write(b'fake-elf')\n",
        )
        objcopy = write_tool(
            self.dir / "fake-objcopy",
            "import sys\n"
            "open(sys.argv[-1], 'wb').write(b'fake-seed-binary')\n",
        )
        ld = self.dir / "fake-ld"
        ld.write_text("stub\n", encoding="utf-8")
        hex_result = self.golden.hex()
        nemu = write_tool(
            self.dir / "fake-nemu",
            "import sys\n"
            "sys.stdout.write('HIT GOOD TRAP\\n')\n"
            "sys.stdout.write('total guest instructions = 6,196\\n')\n"
            f"sys.stdout.write('{hex_result}' + '\\n')\n",
        )
        golden_path = self.dir / "golden.bin"
        golden_path.write_bytes(self.golden)
        env = {
            "SIM_NEMU_BIN": str(nemu),
            "SIM_RISCV_CC": str(cc),
            "SIM_RISCV_LD": str(ld),
            "SIM_RISCV_OBJCOPY": str(objcopy),
            "SIM_COV14_GOLDEN": str(golden_path),
        }
        out_a = self.dir / "backend-a"
        out_b = self.dir / "backend-b"
        first = run_tool("--out", str(out_a), env=env)
        second = run_tool("--out", str(out_b), env=env)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn("match=true", first.stdout)
        self.assertEqual(
            (out_a / "backend_record.json").read_bytes(),
            (out_b / "backend_record.json").read_bytes(),
        )
        record = json.loads((out_a / "backend_record.json").read_text(encoding="utf-8"))
        self.assertEqual(record["schema"], "simir.cov14-backend-record/0.1")
        self.assertEqual(record["workload"]["id"], "ame_gemm_epilogue_pilot")
        self.assertEqual(record["backend"]["name"], "nemu-ame-reference")
        self.assertEqual(record["backend"]["license"], "Mulan-PSL-2.0")
        self.assertEqual(record["backend"]["revision"], ame_reference.NEMU_CHECKOUT)
        self.assertTrue(record["result"]["match"])
        self.assertEqual(record["result"]["sha256"], record["golden"]["sha256"])
        self.assertEqual(record["result"]["guest_instructions"], 6196)
        self.assertEqual(record["result"]["bytes"], 256)
        self.assertIn("mmacc(md=4)", record["seed_ops"])


if __name__ == "__main__":
    unittest.main()
