#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the offline DSE surrogate, search loop, admission, and plugin."""
from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DSE = ROOT / "tools" / "dse" / "dse.py"
sys.path.insert(0, str(ROOT / "tools" / "dse"))
import dse  # noqa: E402

SIMIR_STUB = """#!/usr/bin/env python3
import sys
args = sys.argv[1:]
if "--version" in args:
    print("simir 0.2.0 stub")
    raise SystemExit(0)
cycles = 700000
if "--store-buffer" in args:
    cycles -= 200000
if "--store-forwarding" in args:
    cycles -= 10000
if "--l1-prefetch" in args and "none" not in args[args.index("--l1-prefetch") + 1]:
    cycles -= 80000
print(f"timing: cycles={cycles} instructions=200000 traps=0 ipc=0.2857 cpi=3.5000")
print("stalls: load_use=0 operand_wait=0 memory_busy=1000 fetch_latency_extra=10 redirect_blocked=0")
print("cache l1i: accesses=200000 hits=199990 misses=10 evictions=0 writebacks=0")
print("cache l1d: accesses=204800 hits=203000 misses=1800 evictions=1000 writebacks=500")
print("cache l2: accesses=1810 hits=1800 misses=10 evictions=0 writebacks=0")
print("cache l3: accesses=10 hits=9 misses=1 evictions=0 writebacks=0")
print("cache total: accesses=406810 latency_cycles=900000 average_latency=2.21")
if "--queue" in args:
    print("queue: cycles=900000 commands=200000 uops=200000 traps=0 ipc=0.2222 cpi=4.5000")
print("cache-model: mshr_wait_cycles=0 prefetches_l1i=0 prefetches_l1d=10 prefetches_l2=2 prefetches_l3=0")
print("hazards: store_buffer_full=0 store_forwarded=0 store_buffer_drained=0 structural_hazard=0")
"""


def run_tool(script: Path, *args: str, env: dict | None = None):
    merged = os.environ.copy()
    merged.pop("SIM_AI_PLUGIN", None)
    if env:
        merged.update(env)
    return subprocess.run(
        [sys.executable, str(script), *args], text=True, capture_output=True, env=merged
    )


def write_executable(path: Path, text: str) -> Path:
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


def weights_doc() -> dict:
    return {
        "schema": "simir-dse-weights-v1",
        "scorer_version": "dse-surrogate-v1",
        "seed": 11,
        "weights": {
            "prefetch": 0.5,
            "latency": 1.0,
            "mshr": 0.25,
            "queue": 0.1,
            "hazards": 0.2,
        },
    }


class DseTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        # Minimal dataset row fixture matching calibration row schema.
        row = {
            "schema": "simir-calibration-row-v1",
            "row_id": "a" * 64 + ":" + "b" * 16,
            "workload_key": "a" * 64,
            "config_hash": "b" * 64,
            "simir": {
                "cycles": 700000,
                "instructions": 200000,
                "ipc": 0.2857,
                "stalls": {"memory_busy": 1000},
                "cache": {
                    "l1i": {"miss_rate": 0.00005},
                    "l1d": {"miss_rate": 0.0088},
                    "l2": {"miss_rate": 0.0055},
                },
            },
            "gem5": {"cycles": 100000, "instructions": 200000, "ipc": 2.0},
            "deltas": {},
            "runtime_inference": False,
        }
        self.dataset = self.dir / "dataset.jsonl"
        self.dataset.write_text(dse.canonical_json(row) + "\n", encoding="utf-8")
        self.weights = self.dir / "weights.json"
        self.weights.write_text(json.dumps(weights_doc()), encoding="utf-8")
        self.features = self.dir / "features.json"
        result = run_tool(
            DSE,
            "features",
            "--dataset",
            str(self.dataset),
            "--out",
            str(self.features),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.elf = self.dir / "guest.elf"
        self.elf.write_bytes(b"\x7fELFstub")

    def tearDown(self):
        self.tmp.cleanup()

    def write_candidates(self, names):
        candidate = dse.default_candidate(names[0])
        candidates = [candidate] + [
            dse.default_candidate(name) for name in names[1:]
        ]
        if len(candidates) > 1:
            candidates[1]["hazards"] = {
                "store_buffer_entries": 8,
                "store_forwarding": False,
                "memory_ports": 0,
            }
        doc = {"schema": "simir-dse-candidates-v1", "candidates": candidates}
        path = self.dir / "candidates.json"
        path.write_text(json.dumps(doc), encoding="utf-8")
        return path

    def test_surrogate_and_replay_are_deterministic_and_admission_fails_closed(self):
        candidates = self.write_candidates(["default", "hazard-sb8"])
        score_a = self.dir / "score-a.json"
        score_b = self.dir / "score-b.json"
        for out in (score_a, score_b):
            result = run_tool(
                DSE,
                "score",
                "--features",
                str(self.features),
                "--candidates",
                str(candidates),
                "--weights",
                str(self.weights),
                "--out",
                str(out),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(score_a.read_bytes(), score_b.read_bytes())
        score = json.loads(score_a.read_text())
        self.assertFalse(score["runtime_inference"])
        self.assertEqual(score["scorer_version"], "dse-surrogate-v1")
        self.assertEqual(score["entries"][0]["candidate"], "hazard-sb8")

        replay = run_tool(
            DSE,
            "replay",
            "--features",
            str(self.features),
            "--candidates",
            str(candidates),
            "--weights",
            str(self.weights),
            "--score",
            str(score_a),
        )
        self.assertEqual(replay.returncode, 0, replay.stderr)
        self.assertIn("replay OK", replay.stdout)

        tampered = weights_doc()
        tampered["weights"]["prefetch"] = 1.5
        bad_weights = self.dir / "bad-weights.json"
        bad_weights.write_text(json.dumps(tampered), encoding="utf-8")
        bad = run_tool(
            DSE,
            "replay",
            "--features",
            str(self.features),
            "--candidates",
            str(candidates),
            "--weights",
            str(bad_weights),
            "--score",
            str(score_a),
        )
        self.assertEqual(bad.returncode, 2)

        # Rejected cache dimension fails candidate validation/admission closed.
        rejected = dse.default_candidate("rejected")
        rejected["cache"]["levels"][2]["write_buffers"] = 8
        rejected_doc = {"schema": "simir-dse-candidates-v1", "candidates": [rejected]}
        rejected_path = self.dir / "rejected-candidates.json"
        rejected_path.write_text(json.dumps(rejected_doc), encoding="utf-8")
        result = run_tool(
            DSE,
            "score",
            "--features",
            str(self.features),
            "--candidates",
            str(rejected_path),
            "--weights",
            str(self.weights),
            "--out",
            str(self.dir / "nope.json"),
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("write_buffers", result.stderr)

        # Write-no-allocate is modeled for the private data L1 only: L1D validates, other
        # levels fail closed in candidate validation.
        l1d_no_alloc = dse.default_candidate("l1d-no-alloc")
        l1d_no_alloc["cache"]["levels"][1]["write_allocate"] = False
        dse.validate_candidate(l1d_no_alloc)
        for index in (0, 2):
            bad_no_alloc = dse.default_candidate(f"bad-no-alloc-{index}")
            bad_no_alloc["cache"]["levels"][index]["write_allocate"] = False
            with self.assertRaises(dse.DseError) as caught:
                dse.validate_candidate(bad_no_alloc)
            self.assertIn("write_allocate=false", str(caught.exception))

    def test_staged_parallel_search_is_reproducible_and_admit_requires_measurement(self):
        simir = write_executable(self.dir / "simir", SIMIR_STUB)
        archive_a = self.dir / "out-a"
        archive_b = self.dir / "out-b"
        for out in (archive_a, archive_b):
            result = run_tool(
                DSE,
                "search",
                "--features",
                str(self.features),
                "--weights",
                str(self.weights),
                "--elf",
                str(self.elf),
                "--simir",
                str(simir),
                "--max-steps",
                "200000",
                "--top-k",
                "4",
                "--rounds",
                "2",
                "--jobs",
                "4",
                "--out",
                str(out),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
        a = json.loads((archive_a / "archive.json").read_text())
        b = json.loads((archive_b / "archive.json").read_text())
        self.assertEqual(dse.canonical_json(a), dse.canonical_json(b))
        self.assertFalse(a["runtime_inference"])
        self.assertEqual(a["scorer_version"], "dse-surrogate-v1")
        self.assertTrue(a["measured_rows"])
        self.assertIn(a["base_row_id"], a["mapping"].values())
        for row in a["measured_rows"]:
            self.assertTrue(row["exact_replay"])
            self.assertEqual(a["mapping"][row["candidate_hash"]], row["row_id"])
        self.assertTrue(a["pareto"])
        self.assertTrue(all(entry["config_cost"] >= 0 for entry in a["pareto"]))

        candidate = dse.default_candidate("default")
        candidate_path = self.dir / "admit-candidate.json"
        candidate_path.write_text(json.dumps(candidate), encoding="utf-8")
        admit = run_tool(
            DSE,
            "admit",
            "--candidate",
            str(candidate_path),
            "--archive",
            str(archive_a / "archive.json"),
            "--out",
            str(self.dir / "admission.json"),
        )
        self.assertEqual(admit.returncode, 0, admit.stderr)
        record = json.loads((self.dir / "admission.json").read_text())
        self.assertEqual(record["schema"], "simir-dse-admission-v1")
        self.assertTrue(record["exact_replay"])
        self.assertFalse(record["runtime_inference"])

        # An unmeasured candidate cannot be admitted from surrogate output alone.
        unmeasured = dse.default_candidate("never-measured")
        unmeasured_path = self.dir / "unmeasured.json"
        unmeasured_path.write_text(json.dumps(unmeasured), encoding="utf-8")
        denied = run_tool(
            DSE,
            "admit",
            "--candidate",
            str(unmeasured_path),
            "--archive",
            str(archive_a / "archive.json"),
            "--out",
            str(self.dir / "denied.json"),
        )
        self.assertEqual(denied.returncode, 2)

    def test_plugin_contract_skips_when_absent_and_validates_output(self):
        absent = run_tool(
            DSE,
            "plugin",
            "--features",
            str(self.features),
            "--weights",
            str(self.weights),
            "--out",
            str(self.dir / "plugin-skip.json"),
        )
        self.assertEqual(absent.returncode, 0)
        self.assertIn("SKIP", absent.stdout)
        self.assertFalse((self.dir / "plugin-skip.json").exists())

        plugin = write_executable(
            self.dir / "fake-plugin",
            """#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
out = args[args.index("--out") + 1]
proposal = {
  "schema": "simir-dse-plugin-proposal-v1",
  "candidates": [{
    "schema": "simir-timing-candidate-v1",
    "name": "plugin-nextline",
    "pipeline": {"forwarding": True, "branch_resolution": "ex"},
    "queue": None,
    "cache": None,
    "hazards": None,
    "tlb": None,
    "contention": None
  }],
  "runtime_inference": False
}
open(out, "w").write(json.dumps(proposal, sort_keys=True))
""",
        )
        ok = run_tool(
            DSE,
            "plugin",
            "--plugin",
            str(plugin),
            "--features",
            str(self.features),
            "--weights",
            str(self.weights),
            "--out",
            str(self.dir / "plugin-result.json"),
        )
        self.assertEqual(ok.returncode, 0, ok.stderr)
        result = json.loads((self.dir / "plugin-result.json").read_text())
        self.assertEqual(result["schema"], "simir-dse-plugin-result-v1")
        self.assertEqual(result["candidates"][0]["name"], "plugin-nextline")
        self.assertFalse(result["runtime_inference"])
        self.assertEqual(len(result["plugin_sha256"]), 64)

        bad_plugin = write_executable(
            self.dir / "bad-plugin",
            """#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
out = args[args.index("--out") + 1]
open(out, "w").write(json.dumps({"schema": "wrong", "runtime_inference": True}))
""",
        )
        bad = run_tool(
            DSE,
            "plugin",
            "--plugin",
            str(bad_plugin),
            "--features",
            str(self.features),
            "--weights",
            str(self.weights),
            "--out",
            str(self.dir / "bad-result.json"),
        )
        self.assertEqual(bad.returncode, 2)


if __name__ == "__main__":
    unittest.main()
