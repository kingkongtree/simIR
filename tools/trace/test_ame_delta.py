#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic checks for the pinned ISA-13 AME pilot delta mapping."""
from __future__ import annotations

import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TRACE = ROOT / "tools" / "trace"
DATA = TRACE / "workloads" / "ame-delta.json"
AUDIT = ROOT / "docs" / "audits" / "2026-12-30-isa13-ame-ztt-pilot-closure.md"
ADR = ROOT / "docs" / "adr" / "0069-isa13-ame-ztt-pilot-profile.md"
WORKLOADS = TRACE / "workloads" / "workloads.json"
EXPORT = TRACE / "fixtures" / "stock-iree-export.json"


class AmeDeltaTests(unittest.TestCase):
    def setUp(self) -> None:
        self.data = json.loads(DATA.read_text(encoding="utf-8"))
        self.audit = AUDIT.read_text(encoding="utf-8")
        self.adr = ADR.read_text(encoding="utf-8")

    def test_schema_and_pins_are_recorded_in_closure_and_adr(self) -> None:
        self.assertEqual(self.data["schema"], "simir.ame-pilot-delta/0.1")
        pins = self.data["pins"]
        self.assertEqual(
            pins,
            {
                "ame_ztt_v06": "8d27acdcee7a189aad4e2907412e0c40a9d4b9e2",
                "xuantie_v060": "56d280aaa3641e4b935564f48942467018e498af",
                "nemu_executed": "cfa950f26cd85780a4ee86ecb83d70ca0d45386e",
                "nemu_research": "812c04b88ee5aaaac6bc97e9b86c188bc8b2bd8a",
                "qemu_ame06": "6412f1f1cac57f99460cdf689c52c16c62825e0e",
                "llvm_ame0p6": "6de2070f17efcd683d041aa883c7cb1228d44821",
            },
        )
        for pin in pins.values():
            self.assertIn(pin, self.audit)
        self.assertIn("ADR 0069", self.audit)
        self.assertIn("Extension::Ame", self.adr)
        self.assertIn("0x0600_0000", self.adr)

    def test_pilot_instruction_set_is_complete_and_documented(self) -> None:
        expected = {
            "ame.acquire", "ame.release", "agettyp", "asettyp", "mgettyp", "msettyp",
            "mzero.2d.acc", "mzero.2d.m", "mmov.m.a", "mmov.a.m", "mmov.m.m",
            "mmulacc.2d", "mmulacc.ew", "mls.rm", "mls.cm", "mls.1r",
            "mss.rm", "mss.cm", "mss.1r",
        }
        self.assertEqual(set(self.data["pilot_instructions"]), expected)
        self.assertEqual(len(self.data["pilot_instructions"]), 19)
        for name in expected:
            self.assertIn(name, self.audit)

    def test_delta_rows_and_host_kernel_mapping_are_recorded(self) -> None:
        aspects = {row["aspect"] for row in self.data["rows"]}
        self.assertEqual(
            aspects,
            {
                "encodings",
                "config-type",
                "alignment-rvwmo",
                "rounding-flags",
                "amu-busy-sharing",
                "capability-bits",
                "c950-boundary",
                "excluded-domains",
            },
        )
        for row in self.data["rows"]:
            self.assertTrue(row["class"])
            self.assertTrue(row["deviation"])
            self.assertIn(row["aspect"], self.audit)
        kernel_delta = self.data["host_kernel_delta"]
        self.assertEqual(set(kernel_delta), {"int8", "bf16", "fp32"})
        self.assertIn("75..121", kernel_delta["int8"])
        self.assertIn("bias/ReLU/truncate", kernel_delta["int8"])

    def test_workloads_and_export_use_the_mapped_candidates(self) -> None:
        workloads = json.loads(WORKLOADS.read_text(encoding="utf-8"))
        for workload in workloads["workloads"]:
            self.assertEqual(workload["target_profile"], "ame.ztt.v06")
        export = json.loads(EXPORT.read_text(encoding="utf-8"))
        candidates = {
            entry["backend_candidate"]
            for lowering in export["lowerings"]
            for entry in lowering["mapping"]
        }
        self.assertEqual({"ame.ztt.v06", "virt-accel.matrix"}, candidates)

    def test_kernel_and_guest_evidence_files_exist(self) -> None:
        for rel in (
            "src/rust/matrix-kernel/lib.rs",
            "src/rust/matrix-kernel/examples/bench.rs",
            "src/rust/machine/tests/ame_pilot.rs",
            "src/rust/hart/arch/ame.rs",
            "src/rust/hart/execution/ame.rs",
        ):
            self.assertTrue((ROOT / rel).is_file(), rel)
        kernel = (ROOT / "src/rust/matrix-kernel/lib.rs").read_text(encoding="utf-8")
        self.assertIn("ame_pilot_golden_matches_scalar_and_hostsimd_paths", kernel)
        self.assertIn("active_backend", kernel)


if __name__ == "__main__":
    unittest.main()
