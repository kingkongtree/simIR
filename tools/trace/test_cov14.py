#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Hermetic tests for the COV-14 stock-IREE workload pipeline runner."""
from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TRACE = ROOT / "tools" / "trace"
COV14 = TRACE / "cov14.py"
WORKLOADS = TRACE / "workloads" / "workloads.json"

sys.path.insert(0, str(TRACE))
import bundle as trace_bundle  # noqa: E402
import cov14  # noqa: E402


def run_tool(*args: str, env: dict | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(COV14), *args],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


def write_tool(path: Path, body: str) -> Path:
    path.write_text(f"#!{sys.executable}\n{body}", encoding="utf-8")
    path.chmod(0o755)
    return path


FAKE_COMPILER = r'''
import os, sys
args = sys.argv[1:]
if "--version" in args:
    print("IREE (https://iree.dev):")
    print("  IREE compiler version 3.14.0rc20261115 @ " + "a" * 40)
    print("  LLVM version 24.0.0git")
    sys.exit(0)
src_dir = cfg_dir = out = None
i = 0
while i < len(args):
    arg = args[i]
    if arg.startswith("--iree-hal-dump-executable-sources-to="):
        src_dir = arg.split("=", 1)[1]
    elif arg.startswith("--iree-hal-dump-executable-configurations-to="):
        cfg_dir = arg.split("=", 1)[1]
    elif arg == "-o":
        out = args[i + 1]
        i += 1
    i += 1
if out:
    with open(out, "wb") as fh:
        fh.write(b"fake-vmfb-" + os.path.basename(out).encode())
if src_dir:
    os.makedirs(src_dir, exist_ok=True)
    with open(os.path.join(src_dir, "exec_0.mlir"), "w", encoding="utf-8") as fh:
        fh.write(
            "hal.executable public @gemm_epilogue_dispatch_0\n"
            "hal.executable.export public @gemm_epilogue_dispatch_0_matmul_16x16x16_i8xi8xi32\n"
            "func.func @gemm_epilogue_dispatch_0() {\n"
            "  %0 = linalg.matmul ins() outs()\n"
            "  %1 = linalg.generic {indexing_maps=[]} outs() { arith.addi }\n"
            "  return\n}\n"
        )
if cfg_dir:
    os.makedirs(cfg_dir, exist_ok=True)
    with open(os.path.join(cfg_dir, "exec_0.mlir"), "w", encoding="utf-8") as fh:
        fh.write(
            "pipeline = #iree_cpu.pipeline<riscv64>\n"
            "hal.executable public @gemm_epilogue_dispatch_0\n"
            "hal.executable.export public @gemm_epilogue_dispatch_0_matmul_16x16x16_i8xi8xi32\n"
            "native_vector_size = 128\n"
            "linalg.mmt4d\n"
        )
'''

FAKE_RUNNER = r'''
import sys
args = sys.argv[1:]
function = None
out = None
for arg in args:
    if arg.startswith("--function="):
        function = arg.split("=", 1)[1]
    elif arg.startswith("--output=@"):
        out = arg.split("=", 1)[1][1:]
if function != "gemm_epilogue":
    sys.stderr.write(f"unexpected function {function!r}\n")
    sys.exit(3)
if out:
    with open(out, "wb") as fh:
        fh.write(bytes((i * 7 + 3) & 0xFF for i in range(256)))
'''

FAILING_COMPILER = "import sys\nsys.stderr.write('simulated compile failure\\n')\nsys.exit(7)\n"


class Cov14Tests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.dir = Path(self.temp.name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_workload_manifest_pins_dev_debug_demo_rows(self) -> None:
        spec = json.loads(WORKLOADS.read_text(encoding="utf-8"))
        self.assertEqual(spec["schema"], "simir.cov14-workloads/0.1")
        self.assertEqual(spec["target"]["triple"], "riscv64-unknown-linux-gnu")
        self.assertIn("+zvl128b", spec["target"]["cpu_features"])
        self.assertIn("--iree-opt-data-tiling", spec["target"]["pipeline_flags"])
        tiers = {workload["tier"] for workload in spec["workloads"]}
        self.assertEqual(tiers, {"dev", "debug", "demo"})
        ids = [workload["id"] for workload in spec["workloads"]]
        self.assertEqual(
            ids,
            [
                "gemm_epilogue_small",
                "conv_layout_pack_small",
                "transformer_mlp_attention_slice",
                "rl_policy_value_mlp_small",
                "ame_gemm_epilogue_pilot",
            ],
        )
        for workload in spec["workloads"]:
            self.assertTrue((TRACE / "workloads" / workload["source"]).is_file())
            self.assertEqual(workload["target_profile"], "ame.ztt.v06")
            for fn in workload["functions"]:
                self.assertTrue(fn["inputs"])
                self.assertTrue(fn["output"]["shape"])

    def test_tensor_literal_patterns_are_deterministic(self) -> None:
        self.assertEqual(
            cov14.tensor_literal({"dtype": "i8", "shape": [2, 2], "pattern": "mod3plus1"}),
            "2x2xi8=[[1,2],[3,1]]",
        )
        self.assertEqual(
            cov14.tensor_literal({"dtype": "i8", "shape": [2, 2], "pattern": "mod5plus1"}),
            "2x2xi8=[[1,2],[3,4]]",
        )
        self.assertEqual(
            cov14.tensor_literal({"dtype": "i32", "shape": [4], "pattern": "seq_mod17"}),
            "4xi32=[0,1,2,3]",
        )
        self.assertEqual(
            cov14.tensor_literal({"dtype": "f32", "shape": [2, 2], "pattern": "f32_causal_mask"}),
            "2x2xf32=[[0.0,-1000.0],[0.0,0.0]]",
        )
        self.assertEqual(
            cov14.tensor_literal({"dtype": "f32", "shape": [2], "pattern": "f32_quarter"}),
            "2xf32=[-0.75,-0.5]",
        )
        with self.assertRaises(cov14.Cov14Error):
            cov14.tensor_literal({"dtype": "i8", "shape": [2], "pattern": "unknown"})

    def test_dispatch_parsing_fusion_and_mma_mapping(self) -> None:
        src = self.dir / "dump-src"
        cfg = self.dir / "dump-cfg"
        src.mkdir()
        cfg.mkdir()
        (src / "exec_0.mlir").write_text(
            "hal.executable public @gemm_epilogue_dispatch_0\n"
            "hal.executable.export public @gemm_epilogue_dispatch_0_matmul_16x16x16_i8xi8xi32\n"
            "linalg.matmul\nlinalg.generic { arith.addi arith.maxsi }\n",
            encoding="utf-8",
        )
        (cfg / "exec_0.mlir").write_text(
            "pipeline = #iree_cpu.pipeline<riscv64>\n"
            "hal.executable public @gemm_epilogue_dispatch_0\n"
            "hal.executable.export public @gemm_epilogue_dispatch_0_matmul_16x16x16_i8xi8xi32\n"
            "native_vector_size = 128\n"
            "linalg.mmt4d\n",
            encoding="utf-8",
        )
        dispatches = cov14._parse_dispatches(src, cfg)
        self.assertEqual(len(dispatches), 1)
        dispatch = dispatches[0]
        self.assertEqual(dispatch["function"], "gemm_epilogue")
        self.assertEqual(dispatch["pipeline"], "riscv64")
        self.assertEqual(dispatch["native_vector_size"], 128)
        self.assertEqual(dispatch["tile"], "16x16x16")
        self.assertEqual(dispatch["ops"], ["matmul", "add", "max"])
        self.assertEqual(cov14._op_set(dispatch["ops"]), "linalg.matmul")
        fusion = cov14._fusion(dispatch["ops"], ["input0", "input1", "input2"])
        self.assertEqual(fusion["decision"], "accepted")
        self.assertEqual(fusion["reason_codes"], ["fused-dispatch"])
        self.assertEqual(fusion["target_ops"], ["mma", "bias_add", "relu_max"])
        self.assertEqual(
            cov14._fusion(["layout_pack"], ["src"])["decision"], "rejected"
        )
        entries = cov14._mma_entries(
            dispatch["export"],
            "gemm_epilogue",
            "v128",
            {"gemm_epilogue": "fnv1a64:0000000000000001"},
        )
        self.assertEqual(len(entries), 1)
        entry = entries[0]
        self.assertEqual(entry["backend"], "ame.ztt.v06")
        self.assertEqual(entry["dtype"], "int8")
        self.assertEqual(entry["acc_shape"], "int32")
        self.assertEqual(entry["shape"], {"m": 16, "n": 16, "k": 16})
        self.assertEqual(entry["rounding"], "exact")
        self.assertEqual(entry["result_digest"], "fnv1a64:0000000000000001")
        self.assertEqual(entry["_vector"], "v128")

        empty = self.dir / "empty-src"
        empty.mkdir()
        with self.assertRaises(cov14.Cov14Error):
            cov14._parse_dispatches(empty, cfg)

    def test_absent_tools_skip_cleanly(self) -> None:
        out = self.dir / "skip"
        result = run_tool(
            "run",
            "--workload",
            "gemm_epilogue_small",
            "--out",
            str(out),
            env={"SIM_IREE_COMPILE": str(self.dir / "missing-cc")},
        )
        self.assertEqual(result.returncode, 0)
        self.assertIn("SKIP", result.stdout)
        self.assertFalse(out.exists())

    def test_fake_shim_pipeline_is_deterministic_and_fail_closed(self) -> None:
        compiler = write_tool(self.dir / "fake-iree-compile", FAKE_COMPILER)
        runner = write_tool(self.dir / "fake-iree-run-module", FAKE_RUNNER)
        env = {
            "SIM_IREE_COMPILE": str(compiler),
            "SIM_IREE_RUN_MODULE": str(runner),
        }
        out_a = self.dir / "run-a"
        out_b = self.dir / "run-b"
        first = run_tool(
            "run", "--workload", "gemm_epilogue_small", "--out", str(out_a), env=env
        )
        second = run_tool(
            "run", "--workload", "gemm_epilogue_small", "--out", str(out_b), env=env
        )
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn("suite OK", first.stdout)
        for relpath in (
            "suite.json",
            "gemm_epilogue_small/record.json",
            "gemm_epilogue_small/feedback.json",
            "gemm_epilogue_small/export.json",
            "gemm_epilogue_small/bundle/manifest.json",
            "gemm_epilogue_small/bundle/trace.jsonl",
            "gemm_epilogue_small/bundle/payloads/golden.bin",
        ):
            self.assertEqual(
                (out_a / relpath).read_bytes(),
                (out_b / relpath).read_bytes(),
                relpath,
            )

        suite = json.loads((out_a / "suite.json").read_text(encoding="utf-8"))
        self.assertEqual(suite["schema"], "simir.cov14-suite/0.1")
        self.assertEqual(len(suite["workloads"]), 1)
        summary = suite["workloads"][0]
        self.assertEqual(summary["id"], "gemm_epilogue_small")
        self.assertEqual(summary["tier"], "dev")
        self.assertEqual(summary["golden_bytes"], 256)
        golden = bytes((i * 7 + 3) & 0xFF for i in range(256))
        self.assertEqual(
            summary["golden_digest"],
            "sha256:" + hashlib.sha256(golden).hexdigest(),
        )
        self.assertEqual(summary["functions"][0]["output_sha256"], summary["golden_digest"])
        self.assertEqual(summary["ranking"][0]["selected_backend"], "ame.ztt.v06")
        self.assertEqual(
            {c["name"] for c in summary["ranking"][0]["candidates"]},
            {"ame.ztt.v06", "virt-accel.matrix"},
        )

        record = json.loads(
            (out_a / "gemm_epilogue_small" / "record.json").read_text(encoding="utf-8")
        )
        self.assertEqual(record["schema"], "simir.cov14-record/0.1")
        self.assertEqual(record["workload"]["provenance"], "stock-iree-rvv-data-tiling")
        self.assertEqual(record["golden"]["oracle"], "iree-host-llvmcpu")
        self.assertEqual(record["dispatches"][0]["ops"], ["matmul", "add"])
        self.assertEqual(record["dispatches"][0]["fusion_decision"], "accepted")
        manifest, manifest_digest, trace_digest, events = trace_bundle.load_bundle(
            out_a / "gemm_epilogue_small" / "bundle"
        )
        self.assertEqual(record["artifacts"]["bundle"]["manifest_digest"], manifest_digest)
        self.assertEqual(record["artifacts"]["bundle"]["trace_digest"], trace_digest)
        self.assertEqual(manifest["workload"]["id"], "gemm_epilogue_small")
        self.assertGreaterEqual(len(events), 4)

        failing = write_tool(self.dir / "failing-cc", FAILING_COMPILER)
        out_fail = self.dir / "run-fail"
        failure = run_tool(
            "run",
            "--workload",
            "gemm_epilogue_small",
            "--out",
            str(out_fail),
            env={"SIM_IREE_COMPILE": str(failing), "SIM_IREE_RUN_MODULE": str(runner)},
        )
        self.assertEqual(failure.returncode, 2)
        self.assertIn("FAIL", failure.stderr)
        self.assertFalse((out_fail / "suite.json").exists())


if __name__ == "__main__":
    unittest.main()
