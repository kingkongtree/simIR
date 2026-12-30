#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Opt-in cross-project smoke test: validate an iree-ame emitted bundle with TOOL-03.

The separate `iree-ame` project is never vendored or required by simIR core. This test
SKIPs cleanly unless `SIM_IREE_AME_ROOT` points at a sibling checkout.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TRACE = ROOT / "tools" / "trace"
BUNDLE = TRACE / "bundle.py"
GOLDEN = "sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511"


class IreeAmeBundleTests(unittest.TestCase):
    def test_bundle_boundary_is_external(self) -> None:
        self.assertFalse((ROOT / ".gitmodules").exists())
        self.assertFalse((TRACE / "iree-ame").exists())
        self.assertFalse((ROOT / "src" / "rust" / "iree-ame").exists())

    def test_emitted_bundle_passes_tool03_when_available(self) -> None:
        ame_root = os.environ.get("SIM_IREE_AME_ROOT")
        if not ame_root or not Path(ame_root, "tools", "emit_bundle.py").is_file():
            self.skipTest("SIM_IREE_AME_ROOT not set; separate-project validation skipped")
        ame_root = Path(ame_root).resolve()
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp) / "bundle"
            emit = subprocess.run(
                [
                    sys.executable,
                    str(ame_root / "tools" / "emit_bundle.py"),
                    str(ame_root / "examples" / "ame_gemm_epilogue_pilot" / "export.json"),
                    "--out",
                    str(out),
                    "--simir",
                    str(ROOT),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(emit.returncode, 0, emit.stderr + emit.stdout)
            self.assertIn("[iree-ame] export OK workload=ame_gemm_epilogue_pilot", emit.stdout)
            self.assertIn("[trace] verify OK", emit.stdout)
            self.assertIn("[trace] feedback OK", emit.stdout)
            self.assertIn("[trace] device-plan OK", emit.stdout)

            verify = subprocess.run(
                [sys.executable, str(BUNDLE), "verify", str(out)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(verify.returncode, 0, verify.stderr)
            self.assertIn("verify OK", verify.stdout)
            manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(manifest["producer"]["name"], "iree-ame")
            self.assertEqual(manifest["workload"]["id"], "ame_gemm_epilogue_pilot")
            self.assertEqual(manifest["workload"]["payloads"][0]["digest"], GOLDEN)
            feedback = json.loads((out / "feedback.json").read_text(encoding="utf-8"))
            self.assertEqual(feedback["contract"], "simir.feedback/0.1")
            candidates = feedback["dispatches"][0]["backend_candidates"]
            self.assertEqual(candidates[0]["name"], "ame.ztt.v06")
            self.assertTrue(candidates[0]["selected"])
            plan = json.loads((out / "device-plan.json").read_text(encoding="utf-8"))
            self.assertEqual(plan["contract"], "simir.device-plan/0.1")
            self.assertEqual(plan["abi_version"], 1)


if __name__ == "__main__":
    unittest.main()
