#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Stock-IREE offline lowering exporter baseline for ADR 0064/0065 trace bundles.

Reads an `iree-lowering-export-v1` JSON snapshot recorded from the pinned stock IREE
revision (ADR 0063) and writes a deterministic `simir.trace.manifest/0.1` /
`simir.trace.events/0.1` bundle directory. Stdlib only: no IREE runtime, header,
FlatBuffer, or dynamic plugin is imported, linked, or executed.

Input schema (`iree-lowering-export-v1`):
  {"schema": "iree-lowering-export-v1",
   "producer": {"name": "stock-iree", "revision": "<ADR 0063 pin>", "toolchain": "...",
                "license": "..."},
   "workload": {"id", "kind", "provenance", "input_digest", "target_profile",
                "payloads": [...]},
   "lowerings": [{"dispatch_id", "op_set", "source_dialect": "linalg",
                  "lowering_pipeline",
                  "fusion": [{"fusion_id", "group", "ops", "inputs", "outputs",
                              "decision", "target_ops", "reason_codes"}],
                  "routing": [{"dispatch_id", "route"}],
                  "mapping": [{"dispatch_id", "target", "tile", "vector",
                               "backend_candidate"}],
                  "mma": [{"backend", "dtype", "shape", "acc_shape", "rounding",
                           "capability_bits", "result_digest"}]}]}

The exporter is env-gated like `tools/calib/opgraph.py`: with no `--iree-json` and no
`SIM_IREE_EXPORT`, or a missing export file, it prints a SKIP line and exits 0. A
malformed existing export fails closed with exit 2 before any output is written.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bundle as trace_bundle  # noqa: E402

EXPORT_SCHEMA = "iree-lowering-export-v1"
IREE_BASELINE_REVISION = "ff95df24ef86dc2c656da62a85ed2ec26400e33d"
REVISION_RE = re.compile(r"^[0-9a-f]{40}$")
PRODUCER_FIELDS = ("name", "revision", "toolchain", "license")
WORKLOAD_FIELDS = ("id", "kind", "provenance", "input_digest", "target_profile")
FUSION_FIELDS = (
    "group",
    "ops",
    "inputs",
    "outputs",
    "decision",
    "target_ops",
    "reason_codes",
)
MMA_FIELDS = (
    "backend",
    "dtype",
    "shape",
    "acc_shape",
    "rounding",
    "capability_bits",
    "result_digest",
)
MAPPING_FIELDS = ("target", "tile", "vector", "backend_candidate")
DECISIONS = ("candidate", "accepted", "rejected")


class ExportError(Exception):
    """Fail-closed stock-IREE export error."""


def _object(value, path: str, fields: tuple[str, ...]) -> dict:
    if not isinstance(value, dict):
        raise ExportError(f"{path}: expected an object")
    for field in fields:
        if field not in value:
            raise ExportError(f"{path}: missing required field '{field}'")
    return value


def _text(value, path: str) -> str:
    if not isinstance(value, str) or not value:
        raise ExportError(f"{path}: expected a non-empty string")
    return value


def _text_list(value, path: str, allow_empty: bool = True) -> list[str]:
    if not isinstance(value, list):
        raise ExportError(f"{path}: expected a list")
    if not allow_empty and not value:
        raise ExportError(f"{path}: expected a non-empty list")
    return [_text(item, f"{path}[{index}]") for index, item in enumerate(value)]


def _items(value, path: str) -> list:
    if not isinstance(value, list) or not value:
        raise ExportError(f"{path}: expected a non-empty list")
    return value


def _integer(value, path: str, minimum: int = 0) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < minimum:
        raise ExportError(f"{path}: expected an integer >= {minimum}")
    return value


def _match_dispatch(value, expected: int, path: str) -> None:
    if isinstance(value, bool) or not isinstance(value, int) or value != expected:
        raise ExportError(f"{path}: expected dispatch_id {expected}")


def _shape(value, path: str) -> dict:
    _object(value, path, ("m", "n", "k"))
    return {
        "m": _integer(value["m"], f"{path}.m", minimum=1),
        "n": _integer(value["n"], f"{path}.n", minimum=1),
        "k": _integer(value["k"], f"{path}.k", minimum=1),
    }


def _mapping_entry(raw, dispatch_id: int, path: str) -> dict:
    _object(raw, path, MAPPING_FIELDS)
    if "dispatch_id" in raw:
        _match_dispatch(raw["dispatch_id"], dispatch_id, f"{path}.dispatch_id")
    return {
        "dispatch_id": dispatch_id,
        "target": _text(raw["target"], f"{path}.target"),
        "tile": _text(raw["tile"], f"{path}.tile"),
        "vector": _text(raw["vector"], f"{path}.vector"),
        "backend_candidate": _text(raw["backend_candidate"], f"{path}.backend_candidate"),
    }


def _event(kind: str, capability: str, attrs: dict, domain: str = "hart:0") -> dict:
    return {"kind": kind, "capability": capability, "domain": domain, "attrs": attrs}


def build_bundle(export: dict) -> dict:
    """Validate a stock-IREE export snapshot and build canonical bundle bytes."""
    _object(export, "export", ("schema", "producer", "workload", "lowerings"))
    if export["schema"] != EXPORT_SCHEMA:
        raise ExportError(f"export.schema: expected {EXPORT_SCHEMA!r}")
    producer_in = _object(export["producer"], "export.producer", PRODUCER_FIELDS)
    producer = {
        field: _text(producer_in[field], f"export.producer.{field}")
        for field in PRODUCER_FIELDS
    }
    if producer["name"] != "stock-iree":
        raise ExportError("export.producer.name: expected 'stock-iree'")
    if not REVISION_RE.match(producer["revision"]):
        raise ExportError(
            "export.producer.revision: expected a pinned 40-hex commit, got "
            f"{producer['revision']!r} (ADR 0063 baseline pin is {IREE_BASELINE_REVISION})"
        )

    workload_in = _object(export["workload"], "export.workload", WORKLOAD_FIELDS)
    workload = {
        field: _text(workload_in[field], f"export.workload.{field}")
        for field in WORKLOAD_FIELDS
    }
    payloads = workload_in.get("payloads", [])
    if not isinstance(payloads, list):
        raise ExportError("export.workload.payloads: expected a list")
    workload["payloads"] = payloads

    raw_lowerings = _items(export["lowerings"], "export.lowerings")
    manifest_lowerings: list[dict] = []
    pending_events: list[dict] = []
    candidates: set[str] = set()
    for index, raw in enumerate(raw_lowerings):
        base = f"export.lowerings[{index}]"
        _object(
            raw,
            base,
            (
                "dispatch_id",
                "op_set",
                "source_dialect",
                "lowering_pipeline",
                "fusion",
                "routing",
                "mapping",
            ),
        )
        _match_dispatch(raw["dispatch_id"], index, f"{base}.dispatch_id")
        op_set = _text(raw["op_set"], f"{base}.op_set")
        if raw["source_dialect"] != "linalg":
            raise ExportError(f"{base}.source_dialect: expected 'linalg'")
        pipeline = _text(raw["lowering_pipeline"], f"{base}.lowering_pipeline")

        raw_fusion = raw["fusion"]
        if not isinstance(raw_fusion, list):
            raise ExportError(f"{base}.fusion: expected a list")
        fusion_manifest: list[dict] = []
        fusion_events: list[dict] = []
        for fusion_index, group_raw in enumerate(raw_fusion):
            gpath = f"{base}.fusion[{fusion_index}]"
            _object(group_raw, gpath, FUSION_FIELDS)
            if "fusion_id" in group_raw:
                if (
                    isinstance(group_raw["fusion_id"], bool)
                    or not isinstance(group_raw["fusion_id"], int)
                    or group_raw["fusion_id"] != fusion_index
                ):
                    raise ExportError(
                        f"{gpath}.fusion_id: expected fusion_id {fusion_index}"
                    )
            group = _text(group_raw["group"], f"{gpath}.group")
            ops = _text_list(group_raw["ops"], f"{gpath}.ops", allow_empty=False)
            inputs = _text_list(group_raw["inputs"], f"{gpath}.inputs")
            outputs = _text_list(group_raw["outputs"], f"{gpath}.outputs")
            decision = group_raw["decision"]
            if decision not in DECISIONS:
                raise ExportError(
                    f"{gpath}.decision: expected candidate|accepted|rejected"
                )
            target_ops = _text_list(
                group_raw["target_ops"], f"{gpath}.target_ops", allow_empty=False
            )
            reasons = _text_list(group_raw["reason_codes"], f"{gpath}.reason_codes")
            fusion_manifest.append(
                {
                    "fusion_id": fusion_index,
                    "group": group,
                    "ops": ops,
                    "inputs": inputs,
                    "outputs": outputs,
                }
            )
            fusion_events.append(
                _event(
                    "fusion.group",
                    "trace.fusion",
                    {
                        "dispatch_id": index,
                        "fusion_id": fusion_index,
                        "group": group,
                        "source_ops": ops,
                        "target_ops": target_ops,
                        "decision": decision,
                        "reason_codes": reasons,
                    },
                )
            )

        routing_in = _items(raw["routing"], f"{base}.routing")
        routing: list[dict] = []
        for route_index, route_raw in enumerate(routing_in):
            rpath = f"{base}.routing[{route_index}]"
            _object(route_raw, rpath, ("route",))
            if "dispatch_id" in route_raw:
                _match_dispatch(
                    route_raw["dispatch_id"], index, f"{rpath}.dispatch_id"
                )
            routing.append(
                {
                    "dispatch_id": index,
                    "route": _text(route_raw["route"], f"{rpath}.route"),
                }
            )

        mapping_in = _items(raw["mapping"], f"{base}.mapping")
        mapping = [
            _mapping_entry(entry, index, f"{base}.mapping[{map_index}]")
            for map_index, entry in enumerate(mapping_in)
        ]
        for entry in mapping:
            candidates.add(entry["backend_candidate"])
        route_name = routing[0]["route"]
        dispatch_mapping_entry = next(
            (entry for entry in mapping if entry["target"] == route_name), mapping[0]
        )
        dispatch_mapping = {
            field: dispatch_mapping_entry[field]
            for field in ("target", "tile", "vector", "backend_candidate")
        }
        dispatch_attrs = {
            "dispatch_id": index,
            "op_set": op_set,
            "route": route_name,
            "mapping": dispatch_mapping,
        }

        mma_list = raw.get("mma", [])
        if not isinstance(mma_list, list):
            raise ExportError(f"{base}.mma: expected a list")
        mma_events: list[dict] = []
        for mma_index, mma in enumerate(mma_list):
            mpath = f"{base}.mma[{mma_index}]"
            _object(mma, mpath, MMA_FIELDS)
            backend = _text(mma["backend"], f"{mpath}.backend")
            base_attrs = {
                "backend": backend,
                "dtype": _text(mma["dtype"], f"{mpath}.dtype"),
                "shape": _shape(mma["shape"], f"{mpath}.shape"),
                "acc_shape": _text(mma["acc_shape"], f"{mpath}.acc_shape"),
                "rounding": _text(mma["rounding"], f"{mpath}.rounding"),
                "capability_bits": _integer(
                    mma["capability_bits"], f"{mpath}.capability_bits"
                ),
            }
            capability = f"trace.mma.{backend}"
            mma_events.append(_event("mma.issue", capability, dict(base_attrs)))
            complete_attrs = dict(base_attrs)
            complete_attrs["result_digest"] = _text(
                mma["result_digest"], f"{mpath}.result_digest"
            )
            mma_events.append(_event("mma.complete", capability, complete_attrs))

        pending_events.append(
            _event("dispatch.begin", "manifest.lowerings", dict(dispatch_attrs))
        )
        pending_events.extend(fusion_events)
        pending_events.extend(mma_events)
        pending_events.append(
            _event("dispatch.end", "manifest.lowerings", dict(dispatch_attrs))
        )
        manifest_lowerings.append(
            {
                "dispatch_id": index,
                "op_set": op_set,
                "source_dialect": "linalg",
                "fusion": fusion_manifest,
                "routing": routing,
                "mapping": mapping,
                "lowering_pipeline": pipeline,
            }
        )

    required = {"manifest.lowerings", "feedback.fusion"}
    optional: set[str] = set()
    for event in pending_events:
        capability = event["capability"]
        if capability.startswith("trace.mma."):
            required.add(capability)
        elif capability not in required:
            optional.add(capability)
    for candidate in sorted(candidates):
        capability = f"trace.mma.{candidate}"
        if capability not in required:
            optional.add(capability)

    events: list[dict] = []
    for seq, event in enumerate(pending_events):
        events.append(
            {
                "seq": seq,
                "kind": event["kind"],
                "capability": event["capability"],
                "domain": event["domain"],
                "attrs": event["attrs"],
            }
        )
    trace_text = "".join(
        trace_bundle.canonical_json(event, f"trace[{index}]") + "\n"
        for index, event in enumerate(events)
    )
    trace_bytes = trace_text.encode("utf-8")
    trace_digest = trace_bundle.sha256_digest(trace_bytes)

    manifest = {
        "contract": trace_bundle.MANIFEST_CONTRACT,
        "producer": producer,
        "capabilities": {
            "required": sorted(required),
            "optional": sorted(optional),
        },
        "workload": workload,
        "lowerings": manifest_lowerings,
        "trace_digest": trace_digest,
    }
    trace_bundle.validate_manifest(manifest)
    for index, event in enumerate(events):
        trace_bundle.validate_event(event, index, manifest)
    manifest_text = trace_bundle.canonical_json(manifest, "manifest") + "\n"
    manifest_bytes = manifest_text.encode("utf-8")
    manifest_digest = trace_bundle.sha256_digest(manifest_bytes)
    report = trace_bundle.replay(manifest, manifest_digest, trace_digest, events)

    return {
        "manifest": manifest,
        "events": events,
        "manifest_bytes": manifest_bytes,
        "trace_bytes": trace_bytes,
        "manifest_digest": manifest_digest,
        "trace_digest": trace_digest,
        "report_digest": report["report_digest"],
    }


def cmd_export(args: argparse.Namespace) -> int:
    source = args.iree_json or os.environ.get("SIM_IREE_EXPORT")
    if not source:
        print("[trace] export SKIP: no stock-IREE lowering export")
        return 0
    path = Path(source)
    if not path.is_file():
        print(f"[trace] export SKIP: export file not found: {path}")
        return 0
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        print(f"[trace] export FAIL: cannot read export: {error}", file=sys.stderr)
        return 2
    try:
        result = build_bundle(raw)
    except (ExportError, trace_bundle.BundleError) as error:
        print(f"[trace] export FAIL: {error}", file=sys.stderr)
        return 2
    if args.out:
        out = Path(args.out)
        try:
            out.mkdir(parents=True, exist_ok=True)
            (out / "manifest.json").write_bytes(result["manifest_bytes"])
            (out / "trace.jsonl").write_bytes(result["trace_bytes"])
        except OSError as error:
            print(f"[trace] export FAIL: cannot write bundle: {error}", file=sys.stderr)
            return 2
    print(
        f"[trace] export OK producer=stock-iree "
        f"revision={result['manifest']['producer']['revision'][:8]} "
        f"dispatches={len(result['manifest']['lowerings'])} "
        f"events={len(result['events'])} "
        f"manifest_digest={result['manifest_digest'][:23]} "
        f"trace_digest={result['trace_digest'][:23]}"
    )
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="iree_baseline.py", description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    export = sub.add_parser(
        "export", help="emit an ADR 0064 bundle from a stock-IREE lowering export"
    )
    export.add_argument("--iree-json", default=None, help="stock-IREE export JSON path")
    export.add_argument(
        "--out", default=None, help="bundle directory for manifest.json and trace.jsonl"
    )
    export.set_defaults(func=cmd_export)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
