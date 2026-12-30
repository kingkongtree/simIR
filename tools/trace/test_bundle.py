#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the offline trace bundle tool (fixtures + fail-closed cases)."""
from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TOOL = ROOT / "tools" / "trace" / "bundle.py"
FIXTURES = ROOT / "tools" / "trace" / "fixtures"
sys.path.insert(0, str(ROOT / "tools" / "trace"))

import bundle  # noqa: E402


def run_tool(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(TOOL), *args],
        capture_output=True,
        text=True,
        check=False,
    )


class BundleTests(unittest.TestCase):
    def copy_bundle(self, name: str) -> Path:
        target = Path(self.temp.name) / name
        if target.exists():
            shutil.rmtree(target)
        shutil.copytree(FIXTURES / name, target)
        return target

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()

    def tearDown(self) -> None:
        self.temp.cleanup()

    def rewrite_manifest(self, directory: Path, mutate) -> None:
        manifest_path = directory / "manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        mutate(manifest)
        manifest_path.write_text(bundle.canonical_json(manifest) + "\n", encoding="utf-8")

    def rewrite_trace(self, directory: Path, lines: list[dict], update_digest: bool = True) -> None:
        trace_bytes = (
            "".join(bundle.canonical_json(line) + "\n" for line in lines)
        ).encode("utf-8")
        (directory / "trace.jsonl").write_bytes(trace_bytes)
        if update_digest:
            digest = bundle.sha256_digest(trace_bytes)
            self.rewrite_manifest(
                directory, lambda manifest: manifest.__setitem__("trace_digest", digest)
            )

    def test_digest_algebra_and_canonical_json(self) -> None:
        golden = [10, 22, 36, 52, 70, 90, 112, 136]
        data = b"".join(value.to_bytes(4, "little") for value in golden)
        self.assertEqual(bundle.fnv1a64_digest(data), "fnv1a64:6ccdd99519dfc92d")
        self.assertTrue(bundle.sha256_digest(b"abc").startswith("sha256:"))
        self.assertEqual(bundle.canonical_json({"b": 1, "a": [2]}), '{"a":[2],"b":1}')
        with self.assertRaises(bundle.BundleError):
            bundle.canonical_json({"value": 1.5})

    def test_valid_bundle_verifies_and_feedback_is_deterministic(self) -> None:
        directory = FIXTURES / "valid"
        verify = run_tool("verify", str(directory))
        self.assertEqual(verify.returncode, 0, verify.stderr)
        self.assertIn("verify OK", verify.stdout)
        out_a = Path(self.temp.name) / "fb-a.json"
        out_b = Path(self.temp.name) / "fb-b.json"
        first = run_tool("feedback", str(directory), "--out", str(out_a))
        second = run_tool("feedback", str(directory), "--out", str(out_b))
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(out_a.read_bytes(), out_b.read_bytes())
        report = json.loads(out_a.read_text(encoding="utf-8"))
        self.assertEqual(report["contract"], "simir.feedback/0.1")
        self.assertTrue(report["manifest_digest"].startswith("sha256:"))
        self.assertTrue(report["trace_digest"].startswith("sha256:"))
        self.assertTrue(report["report_digest"].startswith("sha256:"))
        self.assertEqual(report["simulator"]["accuracy"], "state")
        self.assertEqual(
            report["capability_report"],
            {
                "accepted": 8,
                "skipped_optional": 0,
                "rejected_required": 0,
                "quarantined_records": [],
            },
        )
        dispatch = report["dispatches"][0]
        self.assertEqual(dispatch["action_counts"]["mma.complete"], 1)
        self.assertEqual(dispatch["fusion_attribution"][0]["status"], "accepted")
        self.assertEqual(dispatch["fusion_attribution"][1]["status"], "rejected")
        selected = [item for item in dispatch["backend_candidates"] if item["selected"]]
        self.assertEqual(selected[0]["name"], "ame.ztt.v06")
        self.assertTrue(dispatch["backend_candidates"][1]["supported"])
        self.assertNotIn("cycles", dispatch["action_counts"])
        self.assertNotIn("timing", report)

    def test_unknown_optional_is_quarantined_not_reinterpreted(self) -> None:
        directory = FIXTURES / "unknown-optional"
        verify = run_tool("verify", str(directory))
        self.assertEqual(verify.returncode, 0, verify.stderr)
        result = run_tool("feedback", str(directory))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("skipped_optional=1", result.stdout)
        out = Path(self.temp.name) / "fb.json"
        run_tool("feedback", str(directory), "--out", str(out))
        report = json.loads(out.read_text(encoding="utf-8"))
        self.assertEqual(report["capability_report"]["quarantined_records"], [8])
        self.assertEqual(report["capability_report"]["accepted"], 8)

    def test_missing_required_field_fails_closed(self) -> None:
        directory = self.copy_bundle("valid")
        self.rewrite_manifest(directory, lambda manifest: manifest.pop("producer"))
        result = run_tool("verify", str(directory))
        self.assertEqual(result.returncode, 2)
        self.assertIn("missing required field", result.stderr)

    def test_digest_mismatch_fails_closed(self) -> None:
        directory = self.copy_bundle("valid")
        wrong = "sha256:" + "0" * 64
        self.rewrite_manifest(directory, lambda manifest: manifest.__setitem__("trace_digest", wrong))
        result = run_tool("verify", str(directory))
        self.assertEqual(result.returncode, 2)
        self.assertIn("trace_digest", result.stderr)

    def test_seq_gap_fails_closed(self) -> None:
        directory = self.copy_bundle("valid")
        lines = [
            json.loads(line)
            for line in (directory / "trace.jsonl").read_text(encoding="utf-8").splitlines()
        ]
        del lines[1]
        self.rewrite_trace(directory, lines)
        result = run_tool("verify", str(directory))
        self.assertEqual(result.returncode, 2)
        self.assertIn("seq", result.stderr)

    def test_major_mismatch_fails_closed(self) -> None:
        directory = self.copy_bundle("valid")
        self.rewrite_manifest(
            directory,
            lambda manifest: manifest.__setitem__("contract", "simir.trace.manifest/1.0"),
        )
        result = run_tool("verify", str(directory))
        self.assertEqual(result.returncode, 2)
        self.assertIn("major contract version", result.stderr)

    def test_unknown_required_capability_fails_closed_on_replay(self) -> None:
        directory = self.copy_bundle("valid")
        self.rewrite_manifest(
            directory,
            lambda manifest: manifest["capabilities"]["required"].append(
                "trace.experimental.required"
            ),
        )
        verify = run_tool("verify", str(directory))
        self.assertEqual(verify.returncode, 0, verify.stderr)
        out = Path(self.temp.name) / "fb.json"
        result = run_tool("feedback", str(directory), "--out", str(out))
        self.assertEqual(result.returncode, 2)
        self.assertIn("required capability unsupported", result.stderr)
        self.assertFalse(out.exists())

    def test_undeclared_event_capability_fails_closed(self) -> None:
        directory = self.copy_bundle("valid")
        lines = [
            json.loads(line)
            for line in (directory / "trace.jsonl").read_text(encoding="utf-8").splitlines()
        ]
        lines.append(
            {
                "seq": 8,
                "kind": "fence",
                "capability": "trace.undeclared",
                "domain": "hart:0",
                "attrs": {"target_seq": 0, "scope": "global"},
            }
        )
        self.rewrite_trace(directory, lines)
        result = run_tool("feedback", str(directory))
        self.assertEqual(result.returncode, 2)
        self.assertIn("undeclared capability", result.stderr)

    def test_noncanonical_manifest_fails_closed(self) -> None:
        directory = self.copy_bundle("valid")
        manifest_path = directory / "manifest.json"
        document = json.loads(manifest_path.read_text(encoding="utf-8"))
        manifest_path.write_text(
            json.dumps(document, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        result = run_tool("verify", str(directory))
        self.assertEqual(result.returncode, 2)
        self.assertIn("not canonical", result.stderr)

    def test_device_command_vocabulary_is_abi_v1(self) -> None:
        self.assertEqual(
            bundle.DEVICE_COMMANDS,
            (
                "dma.in",
                "dma.out",
                "vec.mac",
                "fence",
                "matrix.load",
                "matrix.store",
                "matrix.mma",
                "matrix.transpose",
            ),
        )
        directory = self.copy_bundle("valid")
        lines = [
            json.loads(line)
            for line in (directory / "trace.jsonl").read_text(encoding="utf-8").splitlines()
        ]
        lines[5]["attrs"]["command"] = "matrix.elementwise"
        self.rewrite_trace(directory, lines)
        result = run_tool("verify", str(directory))
        self.assertEqual(result.returncode, 2)
        self.assertIn("unsupported v0.1 device command", result.stderr)

    def test_device_resource_refs_and_statuses_fail_closed(self) -> None:
        mutations = [
            (
                "bad-ref",
                lambda lines: lines[5]["attrs"].update({"resource_refs": ["tile_buf[0]"]}),
            ),
            (
                "bad-tile",
                lambda lines: lines[5]["attrs"].update({"resource_refs": ["tile_reg[16]"]}),
            ),
            (
                "bad-status",
                lambda lines: lines[6]["attrs"].update({"status": "accepted"}),
            ),
            (
                "missing-digest",
                lambda lines: lines[6]["attrs"].pop("result_digest"),
            ),
        ]
        for label, mutate in mutations:
            directory = self.copy_bundle("valid")
            lines = [
                json.loads(line)
                for line in (directory / "trace.jsonl").read_text(encoding="utf-8").splitlines()
            ]
            mutate(lines)
            self.rewrite_trace(directory, lines)
            result = run_tool("verify", str(directory))
            self.assertEqual(result.returncode, 2, f"{label}: {result.stdout}")

        directory = self.copy_bundle("valid")
        lines = [
            json.loads(line)
            for line in (directory / "trace.jsonl").read_text(encoding="utf-8").splitlines()
        ]
        lines[5]["attrs"].update(
            {
                "command": "vec.mac",
                "resource_refs": ["mem[dtcm:0]", "mem[shared:64]"],
            }
        )
        self.rewrite_trace(directory, lines)
        result = run_tool("verify", str(directory))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_device_plan_maps_abi_v1_and_is_deterministic(self) -> None:
        out_a = Path(self.temp.name) / "plan-a.json"
        out_b = Path(self.temp.name) / "plan-b.json"
        first = run_tool("device-plan", str(FIXTURES / "valid"), "--out", str(out_a))
        second = run_tool("device-plan", str(FIXTURES / "valid"), "--out", str(out_b))
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(out_a.read_bytes(), out_b.read_bytes())
        plan = json.loads(out_a.read_text(encoding="utf-8"))
        self.assertEqual(plan["contract"], "simir.device-plan/0.1")
        self.assertEqual(plan["device_contract"], "simir.device/0.1")
        self.assertEqual(plan["abi_version"], 1)
        self.assertEqual(plan["state_version"], 2)
        self.assertTrue(plan["plan_digest"].startswith("sha256:"))
        self.assertEqual(
            plan["capability_report"],
            {
                "accepted": 8,
                "skipped_optional": 0,
                "quarantined_records": [],
            },
        )
        self.assertEqual(len(plan["device_records"]), 2)
        command, event = plan["device_records"]
        self.assertEqual(
            command,
            {
                "seq": 5,
                "kind": "device.command",
                "queue_id": 0,
                "command": "matrix.mma",
                "abi_tag": 7,
                "resource_refs": ["tile_reg[0]", "tile_reg[1]"],
                "status": "accepted",
            },
        )
        self.assertEqual(event["seq"], 6)
        self.assertEqual(event["abi_tag"], 7)
        self.assertEqual(event["status"], "done")
        self.assertEqual(event["result_digest"], "fnv1a64:6ccdd99519dfc92d")

        optional_out = Path(self.temp.name) / "plan-optional.json"
        result = run_tool(
            "device-plan", str(FIXTURES / "unknown-optional"), "--out", str(optional_out)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        optional_plan = json.loads(optional_out.read_text(encoding="utf-8"))
        self.assertEqual(optional_plan["capability_report"]["skipped_optional"], 1)
        self.assertEqual(optional_plan["capability_report"]["quarantined_records"], [8])
        self.assertEqual(len(optional_plan["device_records"]), 2)


if __name__ == "__main__":
    unittest.main()
