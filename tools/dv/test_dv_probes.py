#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Unit tests for the DV probe tools (stdlib only)."""

import io
import struct
import sys
import unittest
from contextlib import redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import formal_hooks  # noqa: E402
import random_diff  # noqa: E402
import rvvts_suite  # noqa: E402
import sail_spike_diff  # noqa: E402
import upstream_suite  # noqa: E402


class RandomDiffTest(unittest.TestCase):
    def test_program_is_deterministic_and_seed_sensitive(self):
        a = random_diff.build_program(7, 12)
        b = random_diff.build_program(7, 12)
        c = random_diff.build_program(8, 12)
        self.assertEqual(a, b)
        self.assertNotEqual(a, c)
        self.assertEqual(a[:4], b"\x7fELF")
        (e_machine,) = struct.unpack("<H", a[18:20])
        self.assertEqual(e_machine, 243)
        (entry,) = struct.unpack("<Q", a[24:32])
        self.assertEqual(entry, random_diff.BASE)

    def test_skip_without_qemu(self):
        out = io.StringIO()
        with redirect_stdout(out):
            rc = random_diff.main(["--simir", "/nonexistent", "--qemu", ""])
        self.assertEqual(rc, 0)
        self.assertIn("SKIP", out.getvalue())

    def test_encodings(self):
        self.assertEqual(random_diff.enc_i(0x555, 26, 0, 26), 0x555d_0d13)
        self.assertEqual(random_diff.lui(28, 0x10000), 0x1000_0e37)


class FormalHooksTest(unittest.TestCase):
    def test_model_checksum_and_expected_bytes(self):
        acc, cases = formal_hooks.model_checksum()
        self.assertEqual(cases, 11 * 12 * 12 + 12 * 7)
        again, _ = formal_hooks.model_checksum()
        self.assertEqual(acc, again)
        out = formal_hooks.expected_bytes(acc)
        self.assertEqual(len(out), 4)
        self.assertTrue(all(b <= 0x7F for b in out))

    def test_bounded_program_is_elf(self):
        elf = formal_hooks.build_bounded_program()
        self.assertEqual(elf[:4], b"\x7fELF")
        (machine,) = struct.unpack("<H", elf[18:20])
        self.assertEqual(machine, 243)

    def test_skip_without_simir_and_sail(self):
        out = io.StringIO()
        with redirect_stdout(out):
            rc = formal_hooks.main(["--simir", "/nonexistent", "--sail-cmd", ""])
        self.assertEqual(rc, 0)
        self.assertIn("SKIP", out.getvalue())


class UpstreamSuiteTest(unittest.TestCase):
    def test_patch_header_replaces_write_tohost(self):
        text = "prefix\n" + upstream_suite.OLD_WRITE_TOHOST + "\nsuffix\n"
        patched = upstream_suite.patch_header(text)
        self.assertIn("0x100000", patched)
        self.assertIn("0x5555", patched)
        self.assertEqual(upstream_suite.patch_header(patched), patched)

    def test_patch_header_rejects_unknown(self):
        with self.assertRaises(ValueError):
            upstream_suite.patch_header("no write_tohost block")

    def test_summarize_and_classify(self):
        results = [("rv64ui", "pass", ""), ("rv64ui", "fail", ""), ("rv64um", "skip", "")]
        lines, total = upstream_suite.summarize(results)
        self.assertEqual(total, {"pass": 1, "fail": 1, "skip": 1})
        self.assertTrue(any("suite=rv64ui total=2 pass=1 fail=1 skip=0" in l for l in lines))
        self.assertIn(upstream_suite.CLAIM, lines[-1])
        self.assertEqual(upstream_suite.classify(0, "simir: guest PASS (steps=1 traps=0)"), "pass")
        self.assertEqual(upstream_suite.classify(1, "simir: guest FAIL code=2"), "fail")
        self.assertEqual(upstream_suite.classify(2, "no exit"), "fail")

    def test_skip_without_source(self):
        out = io.StringIO()
        with redirect_stdout(out):
            rc = upstream_suite.main(["--src", "/nonexistent", "--simir", "/nonexistent"])
        self.assertEqual(rc, 0)
        self.assertIn("SKIP", out.getvalue())


class SailSpikeDiffTest(unittest.TestCase):
    def test_classification_helpers(self):
        class Proc:
            def __init__(self, rc, out="", err=""):
                self.returncode = rc
                self.stdout = out
                self.stderr = err

        self.assertEqual(sail_spike_diff.classify_sail(Proc(0, "SUCCESS\n")), "pass")
        self.assertEqual(sail_spike_diff.classify_sail(Proc(1, "FAILURE\n")), "fail")
        self.assertEqual(sail_spike_diff.classify_spike(Proc(0)), "pass")
        self.assertEqual(sail_spike_diff.classify_spike(Proc(156)), "fail")
        self.assertEqual(sail_spike_diff.classify_simir(Proc(0, err="guest PASS")), "pass")
        self.assertEqual(sail_spike_diff.deviation_class("pass", "pass", "fail", ""), "sail_vs_spike")
        self.assertEqual(sail_spike_diff.deviation_class("fail", "pass", "pass", ""), "simir_vs_reference")
        self.assertEqual(sail_spike_diff.deviation_class("pass", "pass", "pass", ""), "match")
        self.assertEqual(sail_spike_diff.deviation_class("pass", "pass", "pass", "timeout"), "resource")

    def test_skip_without_assets(self):
        out = io.StringIO()
        with redirect_stdout(out):
            rc = sail_spike_diff.main(["--src", "/nonexistent", "--simir", "/nonexistent"])
        self.assertEqual(rc, 0)
        self.assertIn("SKIP", out.getvalue())


class RvvtsSuiteTest(unittest.TestCase):
    def test_skip_without_dir(self):
        out = io.StringIO()
        with redirect_stdout(out):
            rc = rvvts_suite.main(["--dir", "", "--sail", "", "--spike", ""])
        self.assertEqual(rc, 0)
        self.assertIn("RVVTS_SUITE", out.getvalue())
        self.assertIn("SKIP", out.getvalue())
        self.assertEqual(rvvts_suite.RVVTS_PIN, "f76bff121dce91b6b23e1d37be77a5e44af914c3")


if __name__ == "__main__":
    unittest.main()
