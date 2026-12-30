#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the ACCEL-02 trace-driven device engine prototype."""
from __future__ import annotations

import copy
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TRACE = ROOT / "tools" / "trace"
ENGINE = TRACE / "device_engine.py"
FIXTURE = TRACE / "fixtures" / "accel02-device"
WORKLOAD = TRACE / "workloads" / "accel02-device.json"
GOLDEN = "sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511"

sys.path.insert(0, str(TRACE))
import bundle as tb  # noqa: E402


def run_engine(*args: str, env: dict | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(ENGINE), *args],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


def load_events(directory: Path = FIXTURE) -> list[dict]:
    return [json.loads(line) for line in (directory / "trace.jsonl").read_text().splitlines()]


def write_variant(dst: Path, events: list[dict]) -> None:
    if dst.exists():
        shutil.rmtree(dst)
    shutil.copytree(FIXTURE, dst)
    for seq, event in enumerate(events):
        event["seq"] = seq
    trace_text = "".join(tb.canonical_json(event, f"trace[{i}]") + "\n" for i, event in enumerate(events))
    trace_raw = trace_text.encode("utf-8")
    manifest = json.loads((FIXTURE / "manifest.json").read_text(encoding="utf-8"))
    manifest["trace_digest"] = tb.sha256_digest(trace_raw)
    (dst / "manifest.json").write_text(tb.canonical_json(manifest, "manifest") + "\n", encoding="utf-8")
    (dst / "trace.jsonl").write_text(trace_text, encoding="utf-8")


class DeviceEngineTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.dir = Path(self.temp.name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_bundle_consumption_golden_and_determinism_without_iree(self) -> None:
        spec = json.loads(WORKLOAD.read_text(encoding="utf-8"))
        expected = spec["workloads"]["ame_gemm_epilogue_pilot_device"]
        out_a = self.dir / "a"
        out_b = self.dir / "b"
        first = run_engine(
            "run", str(FIXTURE), "--workload", str(WORKLOAD), "--out", str(out_a), env={}
        )
        second = run_engine(
            "run", str(FIXTURE), "--workload", str(WORKLOAD), "--out", str(out_b), env={}
        )
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn("run OK", first.stdout)
        self.assertIn("marker=sha256:6eda6f6a51348a22", first.stdout)
        for name in ("result.json", "feedback.json"):
            self.assertEqual((out_a / name).read_bytes(), (out_b / name).read_bytes())
        result = json.loads((out_a / "result.json").read_text(encoding="utf-8"))
        feedback = json.loads((out_a / "feedback.json").read_text(encoding="utf-8"))
        self.assertEqual(result["schema"], "simir.device-engine-result/0.1")
        self.assertEqual(result["contract"], "simir.device-engine/0.1")
        self.assertEqual(result["plan_contract"], "simir.device-plan/0.1")
        self.assertEqual(result["device_contract"], "simir.device/0.1")
        self.assertEqual(result["abi_version"], 1)
        self.assertEqual(result["state_version"], 2)
        self.assertEqual(result["workload_id"], "ame_gemm_epilogue_pilot_device")
        self.assertEqual(result["plan_digest"], spec["plan_digest"])
        self.assertEqual(result["marker"], expected["marker"])
        self.assertEqual(result["marker"], GOLDEN)
        self.assertEqual(result["state_digest"], expected["state_digest"])
        self.assertEqual(result["feedback_digest"], expected["feedback_digest"])
        self.assertEqual(result["processed_records"], 20)
        self.assertEqual(feedback["schema"], "simir.device-engine-feedback/0.1")
        self.assertEqual(feedback["commands"], {"accepted": 10, "completed": 10, "busy": 0})
        self.assertEqual(feedback["events_done"], 10)
        self.assertEqual(feedback["fences"], 1)
        self.assertEqual(feedback["backpressure"], 0)
        self.assertEqual(feedback["errors"], 0)
        self.assertEqual(feedback["report_digest"], expected["feedback_digest"])
        source = ENGINE.read_text(encoding="utf-8")
        self.assertNotIn("subprocess", source)
        self.assertNotIn("iree-compile", source)
        self.assertNotIn("iree-run-module", source)

    def test_checkpoint_split_resume_is_byte_identical(self) -> None:
        spec = json.loads(WORKLOAD.read_text(encoding="utf-8"))
        split = spec["split_after"]
        full = self.dir / "full"
        self.assertEqual(
            run_engine("run", str(FIXTURE), "--workload", str(WORKLOAD), "--out", str(full)).returncode,
            0,
        )
        ckpt = self.dir / "split.ckpt.json"
        partial = run_engine(
            "run", str(FIXTURE), "--checkpoint-after", str(split), "--checkpoint-out", str(ckpt)
        )
        self.assertEqual(partial.returncode, 0, partial.stderr)
        self.assertIn("checkpoint OK", partial.stdout)
        document = json.loads(ckpt.read_text(encoding="utf-8"))
        self.assertEqual(document["contract"], "simir.device-engine-checkpoint/0.1")
        identity = document["identity"]
        self.assertEqual(identity["protocol"], "simir.device-engine/0.1")
        self.assertEqual(identity["abi_version"], 1)
        self.assertEqual(identity["state_version"], 2)
        self.assertEqual(identity["geometry"], {"tile": 16, "lanes": 8, "queue": 8, "tcm": 4096})
        self.assertIn("device.checkpoint.identity", identity["capabilities"])
        self.assertEqual(document["processed"], split)
        self.assertEqual(len(document["pending"]), 1)
        self.assertEqual(document["pending"][0]["command"], "matrix.mma")
        restored = self.dir / "restored"
        resumed = run_engine(
            "run",
            str(FIXTURE),
            "--restore-checkpoint",
            str(ckpt),
            "--workload",
            str(WORKLOAD),
            "--out",
            str(restored),
        )
        self.assertEqual(resumed.returncode, 0, resumed.stderr)
        for name in ("result.json", "feedback.json"):
            self.assertEqual((restored / name).read_bytes(), (full / name).read_bytes())

    def test_checkpoint_identity_mismatches_fail_closed(self) -> None:
        ckpt = self.dir / "base.ckpt.json"
        self.assertEqual(
            run_engine(
                "run",
                str(FIXTURE),
                "--checkpoint-after",
                "13",
                "--checkpoint-out",
                str(ckpt),
            ).returncode,
            0,
        )
        base = json.loads(ckpt.read_text(encoding="utf-8"))
        cases = []

        doc = copy.deepcopy(base); doc["contract"] = "bad"; cases.append(("contract", "E_CHECKPOINT_CONTRACT", doc))
        doc = copy.deepcopy(base); doc["identity"]["protocol"] = "bad"; cases.append(("protocol", "E_CHECKPOINT_CONTRACT", doc))
        doc = copy.deepcopy(base); doc["identity"]["abi_version"] = 2; cases.append(("abi", "E_CHECKPOINT_ABI", doc))
        doc = copy.deepcopy(base); doc["identity"]["state_version"] = 3; cases.append(("state", "E_CHECKPOINT_STATE", doc))
        doc = copy.deepcopy(base); doc["identity"]["capabilities"] = ["device.dma"]; cases.append(("caps", "E_CHECKPOINT_CAPABILITY", doc))
        doc = copy.deepcopy(base); doc["identity"]["geometry"]["tile"] = 8; cases.append(("geom", "E_CHECKPOINT_GEOMETRY", doc))
        doc = copy.deepcopy(base); doc["identity"]["plan_digest"] = "sha256:" + "1" * 64; cases.append(("bundle", "E_CHECKPOINT_BUNDLE", doc))
        doc = copy.deepcopy(base); doc["state_b64"] = doc["state_b64"][:-8]; cases.append(("corrupt", "E_CHECKPOINT_CORRUPT", doc))
        for name, code, document in cases:
            path = self.dir / f"{name}.ckpt.json"
            path.write_text(json.dumps(document, sort_keys=True, separators=(",", ":")), encoding="utf-8")
            out = self.dir / f"out-{name}"
            result = run_engine("run", str(FIXTURE), "--restore-checkpoint", str(path), "--out", str(out))
            self.assertEqual(result.returncode, 2, name)
            self.assertIn(code, result.stderr, name)
            self.assertFalse((out / "result.json").exists(), name)

        # Cross-bundle rejection: restore the fixture checkpoint against another plan.
        events = load_events()
        events[2]["resource_refs"] = ["mem[shared:0]", "mem[dtcm:0]"]  # distinct B copy
        alt = self.dir / "alt"
        write_variant(alt, events)
        result = run_engine("run", str(alt), "--restore-checkpoint", str(ckpt), "--out", str(self.dir / "out-alt"))
        self.assertEqual(result.returncode, 2)
        self.assertIn("E_CHECKPOINT_BUNDLE", result.stderr)

    def test_backpressure_and_failure_codes_fail_closed(self) -> None:
        # Busy command record: counted backpressure, no enqueue; its event is removed.
        events = load_events()
        fence_index = next(
            i
            for i, event in enumerate(events)
            if event["kind"] == "device.command" and event["attrs"]["command"] == "fence"
        )
        events[fence_index]["attrs"]["status"] = "busy"
        del events[fence_index + 1]
        busy = self.dir / "busy"
        write_variant(busy, events)
        out = self.dir / "busy-out"
        result = run_engine("run", str(busy), "--out", str(out))
        self.assertEqual(result.returncode, 0, result.stderr)
        feedback = json.loads((out / "feedback.json").read_text(encoding="utf-8"))
        self.assertEqual(feedback["backpressure"], 1)
        self.assertEqual(feedback["commands"]["busy"], 1)
        self.assertEqual(feedback["commands"]["accepted"], 9)
        self.assertEqual(feedback["commands"]["completed"], 9)

        def expect_failure(name: str, mutate, code: str) -> None:
            ev = load_events()
            mutate(ev)
            bundle = self.dir / name
            write_variant(bundle, ev)
            out_dir = self.dir / f"out-{name}"
            result = run_engine("run", str(bundle), "--out", str(out_dir))
            self.assertEqual(result.returncode, 2, name)
            self.assertIn(code, result.stderr, name)
            self.assertFalse((out_dir / "result.json").exists(), name)

        expect_failure(
            "command-error",
            lambda ev: ev[1]["attrs"].update(status="error"),
            "E_COMMAND_ERROR",
        )
        expect_failure(
            "event-error",
            lambda ev: ev[2]["attrs"].update(status="error"),
            "E_EVENT_ERROR",
        )
        expect_failure(
            "digest-mismatch",
            lambda ev: ev[2]["attrs"].update(result_digest="fnv1a64:0000000000000000"),
            "E_DIGEST_MISMATCH",
        )
        expect_failure(
            "bad-operand",
            lambda ev: ev[1]["attrs"].update(resource_refs=["mem[shared:0]", "tile_reg[0]"]),
            "E_OPERAND",
        )
        self.assertEqual(len(load_events()), 22)

        # Maintain a minimal trace with nine accepted commands and no completion events.
        def queue_full(ev: list[dict]) -> None:
            begin = ev[0]
            command = copy.deepcopy(ev[1])
            command["attrs"]["resource_refs"] = ["mem[dtcm:0]", "tile_reg[0]"]
            command["attrs"]["command"] = "matrix.load"
            command["capability"] = "device.matrix.ame-subset"
            ev[:] = [begin] + [copy.deepcopy(command) for _ in range(9)]

        expect_failure("queue-full", queue_full, "E_QUEUE_FULL")

    def test_bench_rows_are_deterministic(self) -> None:
        result = run_engine("bench", str(FIXTURE), "--iterations", "2")
        self.assertEqual(result.returncode, 0, result.stderr)
        row = json.loads(result.stdout.strip())
        self.assertEqual(row["schema"], "simir.device-engine-bench/0.1")
        self.assertEqual(row["marker"], GOLDEN)
        self.assertEqual(row["iterations"], 2)
        self.assertEqual(row["records_per_run"], 20)
        self.assertGreater(row["ns_per_run"], 0)


if __name__ == "__main__":
    unittest.main()
