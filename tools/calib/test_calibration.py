#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the offline calibration and op-graph tooling (stdlib only)."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CALIB = ROOT / "tools" / "calib" / "calibration.py"
OPGRAPH = ROOT / "tools" / "calib" / "opgraph.py"


def run_tool(script: Path, *args: str, env: dict | None = None):
    merged = os.environ.copy()
    merged.pop("SIM_IREE_EXPORT", None)
    if env:
        merged.update(env)
    return subprocess.run(
        [sys.executable, str(script), *args],
        text=True,
        capture_output=True,
        env=merged,
    )


def sample_report(trace_hash: str, elf_hash: str, simir_cycles: int, gem5_cycles: int) -> dict:
    simir_stats = {
        "accesses": 100,
        "hits": 80,
        "misses": 20,
        "evictions": 5,
        "writebacks": 3,
    }
    return {
        "schema": "simir-gem5-reference-report-v1",
        "provenance": {
            "elf_sha256": elf_hash,
            "trace_sha256": trace_hash,
            "replay_sha256": "b" * 64,
            "gem5_pinned_config_sha256": "c" * 64,
            "gem5_version": "gem5 version 26.0.0.0",
            "simir_version": "simir 0.2.0",
            "max_steps": 50000,
            "max_insts": 50000,
            "host": {"machine": "x86_64", "logical_cpus": 8},
        },
        "simir": {
            "cycles": simir_cycles,
            "instructions": 50000,
            "traps": 0,
            "ipc": round(50000 / simir_cycles, 4),
            "cpi": round(simir_cycles / 50000, 4),
            "stalls": {"load_use": 1, "memory_busy": 2},
            "cache": {
                "l1i": simir_stats,
                "l1d": simir_stats,
                "l2": simir_stats,
                "l3": simir_stats,
                "total": {"accesses": 400, "latency_cycles": 1000, "average_latency": 2.5},
            },
        },
        "gem5": {
            "cycles": gem5_cycles,
            "instructions": 50000,
            "ipc": round(50000 / gem5_cycles, 6),
            "ticks": gem5_cycles * 1000,
            "l1i_accesses": 50001,
            "l1i_misses": 2,
            "l1d_accesses": 1000,
            "l1d_misses": 10,
            "l2_accesses": 12,
            "l2_misses": 3,
        },
        "comparison": {"instructions_match": True, "rows": {}},
    }


class CalibrationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.report_a = self.dir / "a.json"
        self.report_b = self.dir / "b.json"
        self.report_a.write_text(
            json.dumps(sample_report("a" * 64, "1" * 64, 100000, 50000)),
            encoding="utf-8",
        )
        self.report_b.write_text(
            json.dumps(sample_report("d" * 64, "2" * 64, 75000, 50100)),
            encoding="utf-8",
        )
        self.weights = self.dir / "weights.json"
        self.weights.write_text(
            json.dumps(
                {
                    "schema": "simir-calibration-weights-v1",
                    "scorer_version": "calib-scorer-v1",
                    "seed": 7,
                    "weights": {
                        "cycles": 1.0,
                        "ipc": 1.0,
                        "miss_l1i": 0.5,
                        "miss_l1d": 0.25,
                        "miss_l2": 0.25,
                    },
                },
                indent=2,
                sort_keys=True,
            )
            + "\n",
            encoding="utf-8",
        )

    def tearDown(self):
        self.tmp.cleanup()

    def build(self, out_name: str):
        out = self.dir / out_name
        prov = self.dir / (out_name + ".provenance.json")
        result = run_tool(
            CALIB,
            "build",
            "--report",
            str(self.report_b),
            "--report",
            str(self.report_a),
            "--out",
            str(out),
            "--provenance",
            str(prov),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return out, prov

    def test_build_is_deterministic_and_carries_provenance(self):
        dataset_a, prov_a = self.build("dataset-a.jsonl")
        dataset_b, prov_b = self.build("dataset-b.jsonl")
        self.assertEqual(dataset_a.read_bytes(), dataset_b.read_bytes())
        self.assertEqual(prov_a.read_bytes(), prov_b.read_bytes())

        rows = [json.loads(line) for line in dataset_a.read_text().splitlines() if line]
        self.assertEqual(len(rows), 2)
        self.assertEqual(
            [row["row_id"] for row in rows], sorted(row["row_id"] for row in rows)
        )
        for row in rows:
            self.assertEqual(row["schema"], "simir-calibration-row-v1")
            self.assertFalse(row["runtime_inference"])
            self.assertEqual(len(row["workload_key"]), 64)
            self.assertEqual(len(row["config_hash"]), 64)
            for level in ("l1i", "l1d", "l2"):
                simir_level = row["simir"]["cache"][level]
                gem5_level = row["gem5"]["cache"][level]
                self.assertIsNotNone(simir_level["miss_rate"])
                self.assertIsNotNone(gem5_level["miss_rate"])
                # Fields the reference report does not carry stay explicit nulls.
                self.assertIsNone(gem5_level["evictions"])
                self.assertIsNone(simir_level["average_latency"])
            self.assertIsNotNone(row["deltas"]["cycles_pct"])
            self.assertIn("l1d", row["deltas"]["cache_misses"])

        provenance = json.loads(prov_a.read_text())
        self.assertEqual(provenance["schema"], "simir-calibration-provenance-v1")
        self.assertEqual(provenance["rows"], 2)
        self.assertEqual(len(provenance["inputs"]), 2)
        self.assertFalse(provenance["runtime_inference"])

    def test_score_is_deterministic_and_replays_identically(self):
        dataset, _ = self.build("dataset.jsonl")
        score_a = self.dir / "score-a.json"
        score_b = self.dir / "score-b.json"
        first = run_tool(
            CALIB,
            "score",
            "--dataset",
            str(dataset),
            "--weights",
            str(self.weights),
            "--out",
            str(score_a),
        )
        second = run_tool(
            CALIB,
            "score",
            "--dataset",
            str(dataset),
            "--weights",
            str(self.weights),
            "--out",
            str(score_b),
        )
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(score_a.read_bytes(), score_b.read_bytes())
        score = json.loads(score_a.read_text())
        self.assertEqual(score["schema"], "simir-calibration-score-v1")
        self.assertEqual(score["scorer_version"], "calib-scorer-v1")
        self.assertEqual(score["seed"], 7)
        self.assertFalse(score["runtime_inference"])
        self.assertEqual(len(score["rows"]), 2)
        self.assertIn("/", score["score_exact"])

        replay = run_tool(
            CALIB,
            "replay",
            "--dataset",
            str(dataset),
            "--weights",
            str(self.weights),
            "--score",
            str(score_a),
        )
        self.assertEqual(replay.returncode, 0, replay.stderr)
        self.assertIn("replay OK", replay.stdout)

        # A changed weights file no longer replays to the recorded score.
        tampered = json.loads(self.weights.read_text())
        tampered["weights"]["cycles"] = 3.0
        tampered_path = self.dir / "weights-tampered.json"
        tampered_path.write_text(json.dumps(tampered), encoding="utf-8")
        bad_replay = run_tool(
            CALIB,
            "replay",
            "--dataset",
            str(dataset),
            "--weights",
            str(tampered_path),
            "--score",
            str(score_a),
        )
        self.assertEqual(bad_replay.returncode, 2)
        self.assertIn("FAIL", bad_replay.stderr)

    def test_invalid_weights_and_reports_fail_closed(self):
        dataset, _ = self.build("dataset.jsonl")
        bad_cases = [
            {"schema": "nope"},
            {
                "schema": "simir-calibration-weights-v1",
                "scorer_version": "calib-scorer-v1",
                "seed": 1,
                "weights": {"unknown_term": 1},
            },
            {
                "schema": "simir-calibration-weights-v1",
                "scorer_version": "calib-scorer-v1",
                "seed": 1,
                "weights": {"cycles": -1},
            },
            {
                "schema": "simir-calibration-weights-v1",
                "scorer_version": "calib-scorer-v1",
                "seed": -1,
                "weights": {"cycles": 1},
            },
            {
                "schema": "simir-calibration-weights-v1",
                "scorer_version": "other",
                "seed": 1,
                "weights": {"cycles": 1},
            },
        ]
        for index, case in enumerate(bad_cases):
            path = self.dir / f"bad-weights-{index}.json"
            path.write_text(json.dumps(case), encoding="utf-8")
            result = run_tool(
                CALIB,
                "score",
                "--dataset",
                str(dataset),
                "--weights",
                str(path),
                "--out",
                str(self.dir / f"bad-score-{index}.json"),
            )
            self.assertEqual(result.returncode, 2, f"case {index}: {result.stdout}")

        broken = sample_report("e" * 64, "3" * 64, 1, 1)
        del broken["provenance"]["trace_sha256"]
        broken_path = self.dir / "broken-report.json"
        broken_path.write_text(json.dumps(broken), encoding="utf-8")
        result = run_tool(
            CALIB,
            "build",
            "--report",
            str(broken_path),
            "--out",
            str(self.dir / "broken.jsonl"),
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("provenance.trace_sha256", result.stderr)

    def test_duplicate_rows_fail_closed(self):
        result = run_tool(
            CALIB,
            "build",
            "--report",
            str(self.report_a),
            "--report",
            str(self.report_a),
            "--out",
            str(self.dir / "duplicate.jsonl"),
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("duplicate", result.stderr)


def iree_export() -> dict:
    return {
        "schema": "iree-dispatch-export-v1",
        "workload": "dispatch_probe",
        "ops": [
            {"id": "l0", "class": "load", "count": 10},
            {"id": "a0", "class": "alu", "count": 20},
        ],
        "edges": [{"from": "l0", "to": "a0", "kind": "data", "distance": 2}],
        "features": [
            {"name": "dispatch_count", "unit": "count", "value": 5},
            {"name": "branch_density", "unit": "ppm", "value": 125000},
            {"name": "overhead_cycles", "unit": "cycles", "value": -3},
        ],
    }


class OpGraphAdapterTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.export = self.dir / "iree-export.json"
        self.export.write_text(json.dumps(iree_export()), encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def test_absent_export_skips_cleanly(self):
        result = run_tool(OPGRAPH, "export", "--out", str(self.dir / "graph.json"))
        self.assertEqual(result.returncode, 0)
        self.assertIn("SKIP", result.stdout)
        self.assertFalse((self.dir / "graph.json").exists())

        missing = run_tool(
            OPGRAPH,
            "export",
            "--iree-json",
            str(self.dir / "missing.json"),
            "--out",
            str(self.dir / "graph2.json"),
        )
        self.assertEqual(missing.returncode, 0)
        self.assertIn("SKIP", missing.stdout)

    def test_export_is_deterministic_and_verifies(self):
        out_a = self.dir / "graph-a.json"
        out_b = self.dir / "graph-b.json"
        first = run_tool(
            OPGRAPH, "export", "--iree-json", str(self.export), "--out", str(out_a)
        )
        second = run_tool(
            OPGRAPH,
            "export",
            "--out",
            str(out_b),
            env={"SIM_IREE_EXPORT": str(self.export)},
        )
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(out_a.read_bytes(), out_b.read_bytes())
        graph = json.loads(out_a.read_text())
        self.assertEqual(graph["schema"], "simir-timing-opgraph-export-v1")
        self.assertEqual(graph["dialect"], "timing-opgraph")
        self.assertEqual(graph["version"], "1.0")
        self.assertEqual(graph["name"], "iree:dispatch_probe")
        self.assertFalse(graph["runtime_inference"])
        self.assertEqual(len(graph["ops"]), 2)
        self.assertEqual(graph["source"]["kind"], "iree-export")
        verify = run_tool(OPGRAPH, "verify", str(out_a))
        self.assertEqual(verify.returncode, 0, verify.stderr)
        self.assertIn("verify OK", verify.stdout)

    def test_malformed_exports_fail_closed(self):
        mutations = [
            lambda doc: doc.update({"schema": "wrong"}),
            lambda doc: doc["ops"][0].update({"class": "magic"}),
            lambda doc: doc["ops"][0].update({"count": 0}),
            lambda doc: doc["edges"][0].update({"to": "missing"}),
            lambda doc: doc["edges"].append({"from": "l0", "to": "l0", "kind": "data", "distance": 1}),
            lambda doc: doc["features"][1].update({"value": 1_000_001}),
            lambda doc: doc["features"][2].update({"unit": "bytes"}),
            lambda doc: doc["features"].append({"name": "dispatch_count", "unit": "count", "value": 1}),
        ]
        for index, mutate in enumerate(mutations):
            doc = iree_export()
            mutate(doc)
            path = self.dir / f"bad-export-{index}.json"
            path.write_text(json.dumps(doc), encoding="utf-8")
            result = run_tool(
                OPGRAPH,
                "export",
                "--iree-json",
                str(path),
                "--out",
                str(self.dir / f"bad-graph-{index}.json"),
            )
            self.assertEqual(result.returncode, 2, f"mutation {index}: {result.stdout}")


class BundleProjectionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.bundle = ROOT / "tools" / "trace" / "fixtures" / "valid"

    def tearDown(self):
        self.tmp.cleanup()

    def test_projection_is_deterministic_and_verifies(self):
        out_a = self.dir / "bundle-a.json"
        out_b = self.dir / "bundle-b.json"
        first = run_tool(OPGRAPH, "from-bundle", "--bundle", str(self.bundle), "--out", str(out_a))
        second = run_tool(OPGRAPH, "from-bundle", "--bundle", str(self.bundle), "--out", str(out_b))
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(out_a.read_bytes(), out_b.read_bytes())
        graph = json.loads(out_a.read_text(encoding="utf-8"))
        self.assertEqual(graph["schema"], "simir-timing-opgraph-export-v1")
        self.assertEqual(graph["name"], "bundle:gemm_epilogue_small")
        self.assertFalse(graph["runtime_inference"])
        self.assertEqual(
            [(op["id"], op["class"], op["count"]) for op in graph["ops"]],
            [("d0.f0", "vector", 2), ("d0.f1", "vector", 1)],
        )
        self.assertEqual(
            graph["edges"],
            [{"from": "d0.f0", "to": "d0.f1", "kind": "data", "distance": 1}],
        )
        features = {item["name"]: item["value"] for item in graph["features"]}
        self.assertEqual(
            features,
            {
                "dispatch_count": 1,
                "fusion_count": 2,
                "fusion_op_count": 3,
                "routing_count": 1,
                "mapping_count": 2,
            },
        )
        self.assertEqual(graph["source"]["kind"], "trace-bundle-manifest")
        self.assertEqual(len(graph["source"]["sha256"]), 64)
        verify = run_tool(OPGRAPH, "verify", str(out_a))
        self.assertEqual(verify.returncode, 0, verify.stderr)

    def test_projection_fails_closed_on_invalid_bundle(self):
        broken = self.dir / "broken"
        shutil.copytree(self.bundle, broken)
        (broken / "trace.jsonl").unlink()
        out = self.dir / "broken-graph.json"
        result = run_tool(OPGRAPH, "from-bundle", "--bundle", str(broken), "--out", str(out))
        self.assertEqual(result.returncode, 2)
        self.assertFalse(out.exists())

        missing = run_tool(
            OPGRAPH, "from-bundle", "--bundle", str(self.dir / "missing"), "--out", str(out)
        )
        self.assertEqual(missing.returncode, 2)


if __name__ == "__main__":
    unittest.main()
