#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""COV-14 real stock-IREE pipeline runner (offline evidence generator).

Compiles the pinned `tools/trace/workloads/workloads.json` MLIR workloads with a real
stock `iree-compile`, runs each function on the host with `iree-run-module` to capture
the golden output bytes, recompiles for the pinned RISC-V RVV target while dumping the
executable sources/configurations, derives an `iree-lowering-export-v1` snapshot from
those dumps, and emits an ADR 0064 bundle plus `feedback.json` through
`tools/trace/iree_baseline.py` and `tools/trace/bundle.py`.

Env-gated like the other trace tools: `SIM_IREE_COMPILE`/`SIM_IREE_RUN_MODULE` (or
`iree-compile`/`iree-run-module` on PATH) must exist, otherwise it prints a SKIP line and
exits 0. Missing tools or any compile/run/validation failure exits 2 before writing.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bundle as trace_bundle  # noqa: E402
import iree_baseline  # noqa: E402

HERE = Path(__file__).resolve().parent
WORKLOADS_DEFAULT = HERE / "workloads" / "workloads.json"

REVISION_RE = re.compile(r"@ ([0-9a-f]{40})\b")
VERSION_RE = re.compile(r"IREE compiler version (\S+)")
PIPELINE_RE = re.compile(r"pipeline = #iree_cpu\.pipeline<([A-Za-z0-9_]+)>")
NVS_RE = re.compile(r"native_vector_size = (\d+)")
EXEC_RE = re.compile(r"hal\.executable public @([A-Za-z0-9_]+)")
EXPORT_RE = re.compile(r"hal\.executable\.export public @([A-Za-z0-9_.]+)")
TILE_RE = re.compile(r"\d+x\d+(?:x\d+)*")
MATMUL_RE = re.compile(
    r"_matmul_(\d+)x(\d+)x(\d+)_([if]\d+)(?:x([if]\d+))?(?:x([if]\d+))?$"
)

DTYPES = {
    "i8": "int8",
    "i16": "int16",
    "i32": "int32",
    "i64": "int64",
    "f16": "float16",
    "bf16": "bfloat16",
    "f32": "float32",
    "f64": "float64",
}
DTYPE_BYTES = {"i8": 1, "i16": 2, "i32": 4, "i64": 8, "f16": 2, "f32": 4, "f64": 8}

ARITH_LABELS = (
    ("addi", "add"),
    ("addf", "add"),
    ("subi", "sub"),
    ("subf", "sub"),
    ("muli", "mul"),
    ("mulf", "mul"),
    ("maxsi", "max"),
    ("maximumf", "max"),
    ("minsi", "min"),
    ("minimumf", "min"),
    ("trunci", "truncate"),
    ("extsi", "extend"),
    ("extui", "extend"),
)
OP_TARGETS = {
    "matmul": ["mma"],
    "conv_2d": ["conv2d"],
    "transpose": ["transpose"],
    "layout_pack": ["layout_pack"],
    "layout_unpack": ["layout_unpack"],
    "add": ["bias_add"],
    "sub": ["sub"],
    "mul": ["scale"],
    "max": ["relu_max"],
    "min": ["min"],
    "truncate": ["truncate"],
    "extend": ["extend"],
    "elementwise": ["elementwise"],
}


class Cov14Error(Exception):
    """Fail-closed cov14 pipeline error."""


def _run(cmd: list[str], cwd: Path | None = None) -> str:
    proc = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    if proc.returncode != 0:
        tail = proc.stderr[-2000:] if proc.stderr else ""
        raise Cov14Error(
            f"command failed ({proc.returncode}): {' '.join(cmd)}\n{tail}"
        )
    return proc.stdout


def _numel(shape: list[int]) -> int:
    total = 1
    for dim in shape:
        total *= dim
    return total


def _coords(flat: int, shape: list[int]) -> list[int]:
    coords = []
    rem = flat
    for dim in reversed(shape):
        coords.append(rem % dim)
        rem //= dim
    return list(reversed(coords))


def _nest(flat: list, shape: list[int]):
    if len(shape) == 1:
        return flat
    step = len(flat) // shape[0]
    return [_nest(flat[i * step : (i + 1) * step], shape[1:]) for i in range(shape[0])]


def tensor_literal(spec: dict) -> str:
    dtype = spec["dtype"]
    shape = spec["shape"]
    pattern = spec["pattern"]
    total = _numel(shape)
    if pattern == "mod3plus1":
        flat = [(i % 3) + 1 for i in range(total)]
    elif pattern == "mod5plus1":
        flat = [(i % 5) + 1 for i in range(total)]
    elif pattern == "seq_mod17":
        flat = [i % 17 for i in range(total)]
    elif pattern == "f32_quarter":
        flat = [float((i % 7) - 3) * 0.25 for i in range(total)]
    elif pattern == "f32_causal_mask":
        values = []
        for i in range(total):
            coords = _coords(i, shape)
            row, col = coords[-2], coords[-1]
            values.append(0.0 if col <= row else -1000.0)
        flat = values
    else:
        raise Cov14Error(f"unknown pattern {pattern!r}")
    if dtype.startswith("f"):
        numbers = [float(v) for v in flat]
    else:
        numbers = [int(v) for v in flat]
    dims = "x".join(str(d) for d in shape)
    literal = json.dumps(_nest(numbers, shape), separators=(",", ":"))
    return f"{dims}x{dtype}={literal}"


def canonical_sha(document: dict) -> str:
    text = trace_bundle.canonical_json(document, "document") + "\n"
    return trace_bundle.sha256_digest(text.encode("utf-8"))


def _function_of(export_name: str) -> str:
    if export_name.startswith("_encoding_"):
        return "encoding"
    return export_name.split("_dispatch_")[0]


def _arith_labels(text: str) -> list[str]:
    labels: list[str] = []
    for opcode, label in ARITH_LABELS:
        if re.search(r"arith\." + opcode + r"\b", text) and label not in labels:
            labels.append(label)
    return labels


def _detect_ops(export_name: str, src_text: str, cfg_text: str) -> list[str]:
    ops: list[str] = []
    if "linalg.matmul" in src_text or "linalg.mmt4d" in cfg_text:
        ops.append("matmul")
    if "_conv_" in export_name or "linalg.conv" in src_text:
        ops.append("conv_2d")
    if "linalg.transpose" in src_text:
        ops.append("transpose")
    if "iree_encoding.set_encoding" in src_text or "linalg.pack" in cfg_text:
        ops.append("layout_pack")
    if "iree_encoding.unset_encoding" in src_text or "linalg.unpack" in cfg_text:
        ops.append("layout_unpack")
    if "linalg.generic" in src_text or "linalg.generic" in cfg_text:
        for label in _arith_labels(src_text):
            if label not in ops:
                ops.append(label)
    if not ops:
        ops.append("elementwise")
    return ops


def _op_set(ops: list[str]) -> str:
    if "matmul" in ops:
        return "linalg.matmul"
    if "conv_2d" in ops:
        return "linalg.conv_2d_nhwc_hwcf"
    if "layout_pack" in ops:
        return "linalg.pack"
    if "layout_unpack" in ops:
        return "linalg.unpack"
    if "transpose" in ops:
        return "linalg.transpose"
    return "linalg.generic"


def _fusion(ops: list[str], inputs: list[str]) -> dict:
    if all(op.startswith("layout_") for op in ops):
        decision = "rejected"
        reasons = ["separate-layout-dispatch"]
    elif len(ops) > 1:
        decision = "accepted"
        reasons = ["fused-dispatch"]
    else:
        decision = "candidate"
        reasons = ["single-compute-op"]
    target_ops: list[str] = []
    for op in ops:
        for target in OP_TARGETS.get(op, [op]):
            if target not in target_ops:
                target_ops.append(target)
    return {
        "fusion_id": 0,
        "group": "_".join(ops),
        "ops": ops,
        "inputs": inputs,
        "outputs": ["result"],
        "decision": decision,
        "target_ops": target_ops,
        "reason_codes": reasons,
    }


def _parse_dispatches(srcdir: Path, cfgdir: Path) -> list[dict]:
    src_by_exec: dict[str, tuple[str, str]] = {}
    for path in sorted(srcdir.glob("*.mlir")):
        text = path.read_text(encoding="utf-8")
        exec_match = EXEC_RE.search(text)
        export_match = EXPORT_RE.search(text)
        if not exec_match or not export_match:
            continue
        src_by_exec[exec_match.group(1)] = (export_match.group(1), text)
    if not src_by_exec:
        raise Cov14Error(f"no executable source dumps in {srcdir}")

    cfg_by_exec: dict[str, dict] = {}
    for path in sorted(cfgdir.glob("*.mlir")):
        text = path.read_text(encoding="utf-8")
        exec_match = EXEC_RE.search(text)
        export_match = EXPORT_RE.search(text)
        if not exec_match or not export_match:
            continue
        pipeline_match = PIPELINE_RE.search(text)
        nvs_match = NVS_RE.search(text)
        cfg_by_exec[exec_match.group(1)] = {
            "export": export_match.group(1),
            "text": text,
            "pipeline": pipeline_match.group(1) if pipeline_match else "unknown",
            "native_vector_size": int(nvs_match.group(1)) if nvs_match else 0,
        }

    dispatches = []
    for exec_name in sorted(src_by_exec):
        export_name, src_text = src_by_exec[exec_name]
        cfg = cfg_by_exec.get(exec_name, {})
        cfg_text = cfg.get("text", "")
        pipeline = cfg.get("pipeline", "unknown")
        tile_match = TILE_RE.search(export_name)
        dispatches.append(
            {
                "executable": exec_name,
                "export": export_name,
                "function": _function_of(export_name),
                "ops": _detect_ops(export_name, src_text, cfg_text),
                "pipeline": pipeline,
                "native_vector_size": cfg.get("native_vector_size", 0),
                "tile": tile_match.group(0) if tile_match else "default",
                "src_present": True,
                "cfg_present": bool(cfg),
            }
        )
    return dispatches


def _mma_entries(
    export_name: str,
    function: str,
    vector: str,
    function_digests: dict[str, str],
) -> list[dict]:
    match = MATMUL_RE.search(export_name)
    if not match or function not in function_digests:
        return []
    m, n, k = int(match.group(1)), int(match.group(2)), int(match.group(3))
    d0 = match.group(4)
    d1 = match.group(5) or d0
    d2 = match.group(6) or d0
    dtype = DTYPES.get(d0, d0)
    acc_shape = DTYPES.get(d2, d2)
    if d0 != d1:
        return []
    rounding = "rne" if dtype.startswith("float") or dtype == "bfloat16" else "exact"
    return [
        {
            "backend": "ame.ztt.v06",
            "dtype": dtype,
            "shape": {"m": m, "n": n, "k": k},
            "acc_shape": acc_shape,
            "rounding": rounding,
            "capability_bits": 3,
            "result_digest": function_digests[function],
            "_vector": vector,
        }
    ]


def run_workload(workload: dict, target: dict, out: Path, compiler: str, runner: str, meta: dict) -> dict:
    wid = workload["id"]
    src = HERE / "workloads" / workload["source"]
    if not src.is_file():
        raise Cov14Error(f"workload source not found: {src}")
    root = out / wid
    if root.exists():
        shutil.rmtree(root)
    host_dir = root / "host"
    src_dir = root / "dump-src"
    cfg_dir = root / "dump-cfg"
    bundle_dir = root / "bundle"
    payload_dir = bundle_dir / "payloads"
    for directory in (host_dir, src_dir, cfg_dir, payload_dir):
        directory.mkdir(parents=True, exist_ok=True)

    pipeline_flags = list(target["pipeline_flags"])
    host_vmfb = host_dir / f"{wid}-host.vmfb"
    host_cmd = [
        compiler,
        str(src),
        "--iree-hal-target-device=local",
        "--iree-hal-local-target-device-backends=llvm-cpu",
        "--iree-llvmcpu-target-cpu=host",
        "--output-format=vm-bytecode",
        "-o",
        str(host_vmfb),
        *pipeline_flags,
    ]
    _run(host_cmd)

    golden = b""
    functions_record = []
    function_digests: dict[str, str] = {}
    function_inputs: dict[str, list] = {}
    for fn in workload["functions"]:
        name = fn["name"]
        output = fn["output"]
        expected_bytes = _numel(output["shape"]) * DTYPE_BYTES[output["dtype"]]
        cmd = [runner, f"--module={host_vmfb}", f"--function={name}"]
        for spec in fn["inputs"]:
            cmd.append("--input=" + tensor_literal(spec))
        out_file = host_dir / f"{name}.out.bin"
        cmd.append(f"--output=@{out_file}")
        _run(cmd)
        if not out_file.is_file():
            raise Cov14Error(f"{wid}/{name}: runner produced no output file")
        data = out_file.read_bytes()
        if len(data) != expected_bytes:
            raise Cov14Error(
                f"{wid}/{name}: output bytes {len(data)} != expected {expected_bytes}"
            )
        golden += data
        fn_sha = trace_bundle.sha256_digest(data)
        fn_fnv = trace_bundle.fnv1a64_digest(data)
        function_digests[name] = fn_fnv
        function_inputs[name] = fn["inputs"]
        functions_record.append(
            {
                "name": name,
                "inputs": [dict(spec) for spec in fn["inputs"]],
                "output": dict(output),
                "output_bytes": len(data),
                "output_sha256": fn_sha,
                "output_fnv1a64": fn_fnv,
            }
        )

    golden_path = payload_dir / "golden.bin"
    golden_path.write_bytes(golden)
    golden_digest = trace_bundle.sha256_digest(golden)

    input_digest = canonical_sha(
        {
            "schema": "simir.cov14-inputs/0.1",
            "workload": wid,
            "target": target,
            "functions": [
                {
                    "name": fn["name"],
                    "inputs": fn["inputs"],
                    "output": fn["output"],
                }
                for fn in workload["functions"]
            ],
        }
    )

    riscv_vmfb = host_dir / f"{wid}-rv64.vmfb"
    riscv_cmd = [
        compiler,
        str(src),
        "--iree-hal-target-device=local",
        "--iree-hal-local-target-device-backends=llvm-cpu",
        f"--iree-llvmcpu-target-triple={target['triple']}",
        f"--iree-llvmcpu-target-cpu-features={target['cpu_features']}",
        "--output-format=vm-bytecode",
        "-o",
        str(riscv_vmfb),
        f"--iree-hal-dump-executable-sources-to={src_dir}",
        f"--iree-hal-dump-executable-configurations-to={cfg_dir}",
        *pipeline_flags,
    ]
    _run(riscv_cmd)

    dispatches = _parse_dispatches(src_dir, cfg_dir)
    vector = "v128" if "+zvl128b" in target["cpu_features"] else "scalar"

    lowerings = []
    dispatch_records = []
    for dispatch_id, dispatch in enumerate(dispatches):
        function = dispatch["function"]
        if function in function_inputs:
            inputs = [f"input{i}" for i in range(len(function_inputs[function]))]
        elif function == "encoding":
            inputs = ["src"]
        else:
            inputs = ["input0"]
        fusion = _fusion(dispatch["ops"], inputs)
        mma = [
            {k: v for k, v in entry.items() if k != "_vector"}
            for entry in _mma_entries(dispatch["export"], function, vector, function_digests)
        ]
        lowering = {
            "dispatch_id": dispatch_id,
            "op_set": _op_set(dispatch["ops"]),
            "source_dialect": "linalg",
            "lowering_pipeline": f"iree-riscv64-rvv/{dispatch['pipeline']}",
            "fusion": [fusion],
            "routing": [{"dispatch_id": dispatch_id, "route": "cpu"}],
            "mapping": [
                {
                    "dispatch_id": dispatch_id,
                    "target": "cpu",
                    "tile": dispatch["tile"],
                    "vector": vector,
                    "backend_candidate": "ame.ztt.v06",
                },
                {
                    "dispatch_id": dispatch_id,
                    "target": "accel",
                    "tile": dispatch["tile"],
                    "vector": "none",
                    "backend_candidate": "virt-accel.matrix",
                },
            ],
            "mma": mma,
        }
        lowerings.append(lowering)
        dispatch_records.append(
            {
                "dispatch_id": dispatch_id,
                "executable": dispatch["executable"],
                "export": dispatch["export"],
                "function": function,
                "op_set": lowering["op_set"],
                "pipeline": dispatch["pipeline"],
                "native_vector_size": dispatch["native_vector_size"],
                "tile": dispatch["tile"],
                "vector": vector,
                "ops": dispatch["ops"],
                "fusion_decision": fusion["decision"],
                "source_dump": dispatch["src_present"],
                "config_dump": dispatch["cfg_present"],
            }
        )

    export_document = {
        "schema": iree_baseline.EXPORT_SCHEMA,
        "producer": {
            "name": "stock-iree",
            "revision": meta["revision"],
            "toolchain": f"iree-{meta['version']}",
            "license": "Apache-2.0",
        },
        "workload": {
            "id": wid,
            "kind": workload["kind"],
            "provenance": workload["provenance"],
            "input_digest": input_digest,
            "target_profile": workload["target_profile"],
            "payloads": [
                {
                    "path": "payloads/golden.bin",
                    "format": "raw-bytes",
                    "bytes": len(golden),
                    "digest": golden_digest,
                }
            ],
        },
        "lowerings": lowerings,
    }
    export_text = trace_bundle.canonical_json(export_document, "export") + "\n"
    export_bytes = export_text.encode("utf-8")
    export_path = root / "export.json"
    export_path.write_bytes(export_bytes)
    export_digest = trace_bundle.sha256_digest(export_bytes)

    try:
        builder = iree_baseline.build_bundle(export_document)
    except (iree_baseline.ExportError, trace_bundle.BundleError) as error:
        raise Cov14Error(f"{wid}: bundle build failed: {error}") from error
    (bundle_dir / "manifest.json").write_bytes(builder["manifest_bytes"])
    (bundle_dir / "trace.jsonl").write_bytes(builder["trace_bytes"])
    try:
        manifest, manifest_digest, trace_digest, events = trace_bundle.load_bundle(bundle_dir)
    except trace_bundle.BundleError as error:
        raise Cov14Error(f"{wid}: bundle validation failed: {error}") from error
    report = trace_bundle.replay(manifest, manifest_digest, trace_digest, events)
    feedback_path = root / "feedback.json"
    feedback_text = trace_bundle.canonical_json(report, "feedback") + "\n"
    feedback_path.write_text(feedback_text, encoding="utf-8")
    feedback_digest = trace_bundle.sha256_digest(feedback_text.encode("utf-8"))

    record = {
        "schema": "simir.cov14-record/0.1",
        "workload": {
            "id": wid,
            "kind": workload["kind"],
            "tier": workload["tier"],
            "provenance": workload["provenance"],
            "source": workload["source"],
            "target_profile": workload["target_profile"],
            "golden_policy": workload["golden_policy"],
        },
        "iree": {
            "compiler": "iree-compile",
            "runner": "iree-run-module",
            "version": meta["version"],
            "revision": meta["revision"],
        },
        "target": target,
        "golden": {
            "payload": "payloads/golden.bin",
            "bytes": len(golden),
            "digest": golden_digest,
            "oracle": "iree-host-llvmcpu",
        },
        "functions": functions_record,
        "dispatches": dispatch_records,
        "artifacts": {
            "export": {"path": "export.json", "digest": export_digest},
            "bundle": {
                "dir": "bundle",
                "manifest_digest": manifest_digest,
                "trace_digest": trace_digest,
            },
            "feedback": {
                "path": "feedback.json",
                "report_digest": report["report_digest"],
                "digest": feedback_digest,
            },
        },
    }
    record_text = trace_bundle.canonical_json(record, "record") + "\n"
    record_bytes = record_text.encode("utf-8")
    (root / "record.json").write_bytes(record_bytes)
    record_digest = trace_bundle.sha256_digest(record_bytes)

    rankings = []
    for item in report["dispatches"]:
        selected = next(
            (entry["name"] for entry in item["backend_candidates"] if entry["selected"]),
            None,
        )
        rankings.append(
            {
                "dispatch_id": item["dispatch_id"],
                "op_set": item["op_set"],
                "selected_backend": selected,
                "candidates": [
                    {
                        "name": entry["name"],
                        "supported": entry["supported"],
                        "selected": entry["selected"],
                        "rank": entry["rank"],
                    }
                    for entry in item["backend_candidates"]
                ],
                "fusion_status": [
                    {"group": entry["group"], "status": entry["status"]}
                    for entry in item["fusion_attribution"]
                ],
            }
        )

    print(
        f"[cov14] {wid} OK tier={workload['tier']} golden={golden_digest[:23]} "
        f"dispatches={len(lowerings)} manifest={manifest_digest[:23]} "
        f"feedback={report['report_digest'][:23]}"
    )
    return {
        "summary": {
            "id": wid,
            "kind": workload["kind"],
            "tier": workload["tier"],
            "golden_digest": golden_digest,
            "golden_bytes": len(golden),
            "manifest_digest": manifest_digest,
            "trace_digest": trace_digest,
            "report_digest": report["report_digest"],
            "feedback_digest": feedback_digest,
            "record_digest": record_digest,
            "dispatches": len(lowerings),
            "functions": [
                {
                    "name": fn["name"],
                    "output_sha256": fn["output_sha256"],
                    "output_fnv1a64": fn["output_fnv1a64"],
                }
                for fn in functions_record
            ],
            "ranking": rankings,
        },
        "record": record,
    }


def resolve_tool(env_name: str, default_name: str) -> str:
    value = os.environ.get(env_name)
    if value:
        return value
    found = shutil.which(default_name)
    return found or ""


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="cov14.py", description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    run = sub.add_parser("run", help="compile/run all pinned workloads")
    run.add_argument("--workloads", default=str(WORKLOADS_DEFAULT))
    run.add_argument("--out", required=True)
    run.add_argument("--workload", default=None, help="run only one workload id")
    args = parser.parse_args(argv)

    compiler = resolve_tool("SIM_IREE_COMPILE", "iree-compile")
    runner = resolve_tool("SIM_IREE_RUN_MODULE", "iree-run-module")
    if not compiler or not Path(compiler).exists() or not runner or not Path(runner).exists():
        print("[cov14] SKIP: iree-compile / iree-run-module not available")
        return 0

    try:
        version_out = _run([compiler, "--version"])
        version_match = VERSION_RE.search(version_out)
        revision_match = REVISION_RE.search(version_out)
        if not version_match or not revision_match:
            raise Cov14Error(f"cannot parse iree-compile version output: {version_out!r}")
        meta = {
            "version": version_match.group(1),
            "revision": revision_match.group(1),
            "version_output": version_out.strip(),
        }
        spec_path = Path(args.workloads)
        spec = json.loads(spec_path.read_text(encoding="utf-8"))
        if spec.get("schema") != "simir.cov14-workloads/0.1":
            raise Cov14Error(f"unexpected workloads schema {spec.get('schema')!r}")
        target = spec["target"]
        workloads = spec["workloads"]
        if args.workload:
            workloads = [w for w in workloads if w["id"] == args.workload]
            if not workloads:
                raise Cov14Error(f"unknown workload id {args.workload!r}")
        out = Path(args.out)
        out.mkdir(parents=True, exist_ok=True)
        summaries = []
        for workload in workloads:
            result = run_workload(workload, target, out, compiler, runner, meta)
            summaries.append(result["summary"])
        suite = {
            "schema": "simir.cov14-suite/0.1",
            "iree": {
                "version": meta["version"],
                "revision": meta["revision"],
                "version_output": meta["version_output"],
            },
            "target": target,
            "workloads": summaries,
        }
        suite_text = trace_bundle.canonical_json(suite, "suite") + "\n"
        (out / "suite.json").write_text(suite_text, encoding="utf-8")
        suite_digest = trace_bundle.sha256_digest(suite_text.encode("utf-8"))
        print(
            f"[cov14] suite OK workloads={len(summaries)} "
            f"suite_digest={suite_digest[:23]}"
        )
        return 0
    except (Cov14Error, OSError, json.JSONDecodeError, KeyError) as error:
        print(f"[cov14] FAIL: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
