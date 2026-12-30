#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the stock-IREE baseline exporter (ADR 0063/0064/0065)."""
from __future__ import annotations

import copy
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXPORTER = ROOT / "tools" / "trace" / "iree_baseline.py"
BUNDLE_TOOL = ROOT / "tools" / "trace" / "bundle.py"
OPGRAPH = ROOT / "tools" / "calib" / "opgraph.py"
FIXTURE = ROOT / "tools" / "trace" / "fixtures" / "stock-iree-export.json"


def run_tool(tool: Path, *args: str, env: dict | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(tool), *args],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


def load_fixture() -> dict:
    return json.loads(FIXTURE.read_text(encoding="utf-8"))


class StockIreeBaselineTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.dir = Path(self.temp.name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_absent_export_skips_cleanly(self) -> None:
        result = run_tool(EXPORTER, "export", "--out", str(self.dir / "skip-a"), env={})
        self.assertEqual(result.returncode, 0)
        self.assertIn("SKIP", result.stdout)
        self.assertFalse((self.dir / "skip-a").exists())

        missing = run_tool(
            EXPORTER,
            "export",
            "--iree-json",
            str(self.dir / "missing.json"),
            "--out",
            str(self.dir / "skip-b"),
        )
        self.assertEqual(missing.returncode, 0)
        self.assertIn("SKIP", missing.stdout)
        self.assertFalse((self.dir / "skip-b").exists())

    def test_baseline_export_replays_deterministically(self) -> None:
        first = run_tool(
            EXPORTER,
            "export",
            "--iree-json",
            str(FIXTURE),
            "--out",
            str(self.dir / "bundle-a"),
        )
        second = run_tool(
            EXPORTER,
            "export",
            "--out",
            str(self.dir / "bundle-b"),
            env={"SIM_IREE_EXPORT": str(FIXTURE)},
        )
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn("export OK", first.stdout)
        bundle_a = self.dir / "bundle-a"
        bundle_b = self.dir / "bundle-b"
        self.assertEqual(
            (bundle_a / "manifest.json").read_bytes(),
            (bundle_b / "manifest.json").read_bytes(),
        )
        self.assertEqual(
            (bundle_a / "trace.jsonl").read_bytes(),
            (bundle_b / "trace.jsonl").read_bytes(),
        )
        manifest = json.loads((bundle_a / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["contract"], "simir.trace.manifest/0.1")
        self.assertEqual(
            manifest["producer"]["revision"],
            "ff95df24ef86dc2c656da62a85ed2ec26400e33d",
        )
        self.assertEqual(
            manifest["capabilities"],
            {
                "required": [
                    "feedback.fusion",
                    "manifest.lowerings",
                    "trace.mma.ame.ztt.v06",
                ],
                "optional": ["trace.fusion", "trace.mma.virt-accel.matrix"],
            },
        )
        events = [
            json.loads(line)
            for line in (bundle_a / "trace.jsonl").read_text(encoding="utf-8").splitlines()
        ]
        self.assertEqual(
            [event["kind"] for event in events],
            [
                "dispatch.begin",
                "fusion.group",
                "fusion.group",
                "mma.issue",
                "mma.complete",
                "dispatch.end",
            ],
        )
        self.assertEqual([event["seq"] for event in events], list(range(len(events))))

        verify = run_tool(BUNDLE_TOOL, "verify", str(bundle_a))
        self.assertEqual(verify.returncode, 0, verify.stderr)
        self.assertIn("verify OK", verify.stdout)

        out_a = self.dir / "fb-a.json"
        out_b = self.dir / "fb-b.json"
        feedback_a = run_tool(BUNDLE_TOOL, "feedback", str(bundle_a), "--out", str(out_a))
        feedback_b = run_tool(BUNDLE_TOOL, "feedback", str(bundle_a), "--out", str(out_b))
        self.assertEqual(feedback_a.returncode, 0, feedback_a.stderr)
        self.assertEqual(feedback_b.returncode, 0, feedback_b.stderr)
        self.assertEqual(out_a.read_bytes(), out_b.read_bytes())
        report = json.loads(out_a.read_text(encoding="utf-8"))
        self.assertEqual(report["contract"], "simir.feedback/0.1")
        self.assertEqual(report["capability_report"]["accepted"], len(events))
        self.assertEqual(report["capability_report"]["skipped_optional"], 0)
        self.assertTrue(report["manifest_digest"].startswith("sha256:"))
        self.assertTrue(report["trace_digest"].startswith("sha256:"))
        self.assertTrue(report["report_digest"].startswith("sha256:"))
        dispatch = report["dispatches"][0]
        self.assertEqual(dispatch["op_set"], "linalg.generic")
        self.assertTrue(dispatch["event_digest"].startswith("sha256:"))
        self.assertEqual(dispatch["action_counts"]["mma.complete"], 1)
        self.assertEqual(dispatch["fusion_attribution"][0]["status"], "accepted")
        self.assertEqual(dispatch["fusion_attribution"][1]["status"], "rejected")
        selected = [item for item in dispatch["backend_candidates"] if item["selected"]]
        self.assertEqual(selected[0]["name"], "ame.ztt.v06")
        self.assertTrue(
            any(
                item["name"] == "virt-accel.matrix" and item["supported"]
                for item in dispatch["backend_candidates"]
            )
        )

        projected = run_tool(
            OPGRAPH,
            "from-bundle",
            "--bundle",
            str(bundle_a),
            "--out",
            str(self.dir / "graph.json"),
        )
        self.assertEqual(projected.returncode, 0, projected.stderr)
        self.assertIn("OK graph=bundle:gemm_epilogue_small", projected.stdout)

    def test_malformed_exports_fail_closed_without_output(self) -> None:
        mutations = [
            ("schema", lambda doc: doc.update({"schema": "wrong"})),
            ("producer-name", lambda doc: doc["producer"].update({"name": "iree-ame"})),
            (
                "revision",
                lambda doc: doc["producer"].update({"revision": "local"}),
            ),
            ("missing-workload", lambda doc: doc["workload"].pop("id")),
            ("empty-lowerings", lambda doc: doc.update({"lowerings": []})),
            ("dispatch-id", lambda doc: doc["lowerings"][0].update({"dispatch_id": 1})),
            (
                "source-dialect",
                lambda doc: doc["lowerings"][0].update({"source_dialect": "stablehlo"}),
            ),
            ("fusion-id", lambda doc: doc["lowerings"][0]["fusion"][1].update({"fusion_id": 5})),
            (
                "fusion-decision",
                lambda doc: doc["lowerings"][0]["fusion"][0].update({"decision": "maybe"}),
            ),
            ("empty-ops", lambda doc: doc["lowerings"][0]["fusion"][0].update({"ops": []})),
            ("empty-routing", lambda doc: doc["lowerings"][0].update({"routing": []})),
            (
                "route-dispatch",
                lambda doc: doc["lowerings"][0]["routing"][0].update({"dispatch_id": 2}),
            ),
            (
                "bad-candidate",
                lambda doc: doc["lowerings"][0]["mapping"][0].update(
                    {"backend_candidate": "Bad Name"}
                ),
            ),
            (
                "missing-mma-digest",
                lambda doc: doc["lowerings"][0]["mma"][0].pop("result_digest"),
            ),
            (
                "float-bits",
                lambda doc: doc["lowerings"][0]["mma"][0].update({"capability_bits": 1.5}),
            ),
            (
                "unsupported-mma-backend",
                lambda doc: doc["lowerings"][0]["mma"][0].update({"backend": "rvv"}),
            ),
        ]
        for label, mutate in mutations:
            document = copy.deepcopy(load_fixture())
            mutate(document)
            path = self.dir / f"{label}.json"
            path.write_text(json.dumps(document), encoding="utf-8")
            out = self.dir / f"out-{label}"
            result = run_tool(
                EXPORTER, "export", "--iree-json", str(path), "--out", str(out)
            )
            self.assertEqual(result.returncode, 2, f"{label}: {result.stdout} {result.stderr}")
            self.assertIn("export FAIL", result.stderr)
            self.assertFalse(out.exists(), label)


if __name__ == "__main__":
    unittest.main()
