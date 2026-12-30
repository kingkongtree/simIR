#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Optional offline IREE export adapter for the timing/op-graph dialect (stdlib only).

IREE stays a Tier 3 read-only reference (ADR 0026/0043): an exported dispatch/benchmark
metadata JSON is read as a file and projected into typed `timing-opgraph` feature columns.
Nothing is linked, vendored, executed, or treated as cycle truth. When no export path
(argument or `SIM_IREE_EXPORT`) is available the adapter prints a SKIP line and exits 0.

Export input schema (`iree-dispatch-export-v1`):
  {"schema": "iree-dispatch-export-v1", "workload": "<name>",
   "ops": [{"id": "...", "class": "load|store|alu|...", "count": N}],
   "edges": [{"from": "...", "to": "...", "kind": "data|control|resource", "distance": N}],
   "features": [{"name": "...", "unit": "count|cycles|bytes|ppm", "value": N}]}

Output graph schema (`simir-timing-opgraph-export-v1`): dialect `timing-opgraph`, version
`1.0`, name, typed ops/edges/features, source sha256, and `runtime_inference: false`.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "trace"))
import bundle as trace_bundle  # noqa: E402

OPCLASSES = (
    "alu",
    "mul_div",
    "load",
    "store",
    "atomic",
    "control",
    "float",
    "vector",
    "system",
)
EDGE_KINDS = ("data", "control", "resource")
UNITS = ("count", "cycles", "bytes", "ppm")
DIALECT = "timing-opgraph"
DIALECT_VERSION = "1.0"
EXPORT_SCHEMA = "iree-dispatch-export-v1"
GRAPH_SCHEMA = "simir-timing-opgraph-export-v1"
MAX_ITEMS = 4096


class AdapterError(Exception):
    """Fail-closed schema error for an offline op-graph document."""


def canonical_json(value) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"))


def sha256_file(path: Path) -> str:
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except OSError as error:
        raise AdapterError(f"cannot read {path}: {error}") from error


def _check_graph_payload(name, ops, edges, features, label: str) -> None:
    if not isinstance(name, str) or not name:
        raise AdapterError(f"{label}: name is missing or empty")
    for collection, what in ((ops, "ops"), (edges, "edges"), (features, "features")):
        if not isinstance(collection, list):
            raise AdapterError(f"{label}: {what} must be a list")
        if len(collection) > MAX_ITEMS:
            raise AdapterError(f"{label}: too many {what}")
    ids = set()
    for index, op in enumerate(ops):
        path = f"ops[{index}]"
        if not isinstance(op, dict):
            raise AdapterError(f"{path}: expected an object")
        op_id = op.get("id")
        if not isinstance(op_id, str) or not op_id or op_id in ids:
            raise AdapterError(f"{path}: empty or duplicate op id")
        ids.add(op_id)
        if op.get("class") not in OPCLASSES:
            raise AdapterError(f"{path}: unsupported op class {op.get('class')!r}")
        count = op.get("count")
        if isinstance(count, bool) or not isinstance(count, int) or count < 1:
            raise AdapterError(f"{path}: count must be an integer >= 1")
    seen_edges = set()
    for index, edge in enumerate(edges):
        path = f"edges[{index}]"
        if not isinstance(edge, dict):
            raise AdapterError(f"{path}: expected an object")
        if edge.get("from") not in ids or edge.get("to") not in ids:
            raise AdapterError(f"{path}: endpoint references an unknown op id")
        if edge.get("from") == edge.get("to"):
            raise AdapterError(f"{path}: self edges are not allowed")
        if edge.get("kind") not in EDGE_KINDS:
            raise AdapterError(f"{path}: unsupported edge kind {edge.get('kind')!r}")
        distance = edge.get("distance")
        if isinstance(distance, bool) or not isinstance(distance, int) or distance < 1:
            raise AdapterError(f"{path}: distance must be an integer >= 1")
        key = (edge["from"], edge["to"], edge["kind"])
        if key in seen_edges:
            raise AdapterError(f"{path}: duplicate edge")
        seen_edges.add(key)
    feature_names = set()
    for index, feature in enumerate(features):
        path = f"features[{index}]"
        if not isinstance(feature, dict):
            raise AdapterError(f"{path}: expected an object")
        feature_name = feature.get("name")
        if (
            not isinstance(feature_name, str)
            or not feature_name
            or feature_name in feature_names
        ):
            raise AdapterError(f"{path}: empty or duplicate feature name")
        feature_names.add(feature_name)
        unit = feature.get("unit")
        if unit not in UNITS:
            raise AdapterError(f"{path}: unsupported unit {unit!r}")
        value = feature.get("value")
        if isinstance(value, bool) or not isinstance(value, int):
            raise AdapterError(f"{path}: value must be an integer")
        if unit == "ppm" and not (0 <= value <= 1_000_000):
            raise AdapterError(f"{path}: ppm feature must be in 0..=1000000")
        if value < 0 and unit != "cycles":
            raise AdapterError(f"{path}: only cycle deltas may be negative")


def export_graph(export: dict, source_sha: str, name_override: str | None) -> dict:
    if export.get("schema") != EXPORT_SCHEMA:
        raise AdapterError(f"export schema must be {EXPORT_SCHEMA}")
    workload = export.get("workload")
    if not isinstance(workload, str) or not workload:
        raise AdapterError("export workload is missing or empty")
    ops = export.get("ops", [])
    edges = export.get("edges", [])
    features = export.get("features", [])
    name = name_override or f"iree:{workload}"
    _check_graph_payload(name, ops, edges, features, "iree-export")
    return {
        "schema": GRAPH_SCHEMA,
        "dialect": DIALECT,
        "version": DIALECT_VERSION,
        "name": name,
        "ops": [
            {"id": op["id"], "class": op["class"], "count": op["count"]}
            for op in ops
        ],
        "edges": [
            {
                "from": edge["from"],
                "to": edge["to"],
                "kind": edge["kind"],
                "distance": edge["distance"],
            }
            for edge in edges
        ],
        "features": [
            {"name": feature["name"], "unit": feature["unit"], "value": feature["value"]}
            for feature in features
        ],
        "source": {"kind": "iree-export", "sha256": source_sha},
        "runtime_inference": False,
        "note": "Tier 3 read-only feature input; never linked, a gate, or cycle truth.",
    }


def project_bundle(bundle_dir: Path, name_override: str | None) -> dict:
    try:
        manifest, manifest_digest, _trace_digest, _events = trace_bundle.load_bundle(bundle_dir)
    except trace_bundle.BundleError as error:
        raise AdapterError(f"bundle: {error}") from error
    if not manifest_digest.startswith("sha256:"):
        raise AdapterError("bundle manifest digest must be sha256-tagged")
    source_sha = manifest_digest.split(":", 1)[1]
    lowerings = manifest["lowerings"]
    ops: list[dict] = []
    edges: list[dict] = []
    seen_edges: set[tuple[str, str]] = set()
    fusion_count = 0
    fusion_op_count = 0
    routing_count = 0
    mapping_count = 0
    for lowering in lowerings:
        dispatch_id = lowering["dispatch_id"]
        routing_count += len(lowering["routing"])
        mapping_count += len(lowering["mapping"])
        groups = lowering["fusion"]
        if not groups:
            ops.append({"id": f"d{dispatch_id}", "class": "vector", "count": 1})
            continue
        outputs_owner: dict[str, str] = {}
        node_ids: dict[int, str] = {}
        for group in groups:
            node_id = f"d{dispatch_id}.f{group['fusion_id']}"
            count = len(group["ops"])
            if count < 1:
                raise AdapterError(f"bundle fusion group {node_id} has no source ops")
            ops.append({"id": node_id, "class": "vector", "count": count})
            node_ids[group["fusion_id"]] = node_id
            fusion_count += 1
            fusion_op_count += count
            for output in group["outputs"]:
                outputs_owner.setdefault(output, node_id)
        for group in groups:
            node_id = node_ids[group["fusion_id"]]
            for name in group["inputs"]:
                source = outputs_owner.get(name)
                if source is None or source == node_id:
                    continue
                key = (source, node_id)
                if key in seen_edges:
                    continue
                seen_edges.add(key)
                edges.append(
                    {
                        "from": source,
                        "to": node_id,
                        "kind": "data",
                        "distance": 1,
                    }
                )
    features = [
        {"name": "dispatch_count", "unit": "count", "value": len(lowerings)},
        {"name": "fusion_count", "unit": "count", "value": fusion_count},
        {"name": "fusion_op_count", "unit": "count", "value": fusion_op_count},
        {"name": "routing_count", "unit": "count", "value": routing_count},
        {"name": "mapping_count", "unit": "count", "value": mapping_count},
    ]
    graph = {
        "schema": GRAPH_SCHEMA,
        "dialect": DIALECT,
        "version": DIALECT_VERSION,
        "name": name_override or f"bundle:{manifest['workload']['id']}",
        "ops": ops,
        "edges": edges,
        "features": features,
        "source": {"kind": "trace-bundle-manifest", "sha256": source_sha},
        "runtime_inference": False,
        "note": "Tier 3 read-only feature input projected from a validated trace bundle; never linked, a gate, or cycle truth.",
    }
    verify_graph(graph)
    return graph


def verify_graph(graph: dict, label: str = "graph") -> None:
    if graph.get("schema") != GRAPH_SCHEMA:
        raise AdapterError(f"{label}: schema must be {GRAPH_SCHEMA}")
    if graph.get("dialect") != DIALECT or graph.get("version") != DIALECT_VERSION:
        raise AdapterError(f"{label}: dialect must be {DIALECT} version {DIALECT_VERSION}")
    if graph.get("runtime_inference") is not False:
        raise AdapterError(f"{label}: runtime_inference must be false")
    _check_graph_payload(
        graph.get("name"),
        graph.get("ops", []),
        graph.get("edges", []),
        graph.get("features", []),
        label,
    )


def locate_export(explicit: str | None) -> Path | None:
    candidate = explicit or os.environ.get("SIM_IREE_EXPORT")
    if not candidate:
        return None
    path = Path(candidate)
    if not path.is_file():
        return None
    return path


def cmd_export(args: argparse.Namespace) -> int:
    path = locate_export(args.iree_json)
    if path is None:
        print("[opgraph] SKIP: no IREE export file (pass --iree-json or set SIM_IREE_EXPORT)")
        return 0
    try:
        export = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(export, dict):
            raise AdapterError("export must be a JSON object")
        graph = export_graph(export, sha256_file(path), args.name)
        if args.out:
            out = Path(args.out)
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_text(json.dumps(graph, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    except (AdapterError, OSError, json.JSONDecodeError) as error:
        print(f"[opgraph] FAIL: {error}", file=sys.stderr)
        return 2
    print(
        f"[opgraph] OK graph={graph['name']} ops={len(graph['ops'])} "
        f"features={len(graph['features'])} source_sha256={graph['source']['sha256'][:16]}"
    )
    return 0


def cmd_from_bundle(args: argparse.Namespace) -> int:
    try:
        graph = project_bundle(Path(args.bundle), args.name)
        if args.out:
            out = Path(args.out)
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_text(json.dumps(graph, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    except (AdapterError, OSError, json.JSONDecodeError) as error:
        print(f"[opgraph] FAIL: {error}", file=sys.stderr)
        return 2
    print(
        f"[opgraph] OK graph={graph['name']} ops={len(graph['ops'])} "
        f"features={len(graph['features'])} source_sha256={graph['source']['sha256'][:16]}"
    )
    return 0


def cmd_verify(args: argparse.Namespace) -> int:
    try:
        document = json.loads(Path(args.graph).read_text(encoding="utf-8"))
        if not isinstance(document, dict):
            raise AdapterError("graph document must be a JSON object")
        verify_graph(document, args.graph)
    except (AdapterError, OSError, json.JSONDecodeError) as error:
        print(f"[opgraph] FAIL: {error}", file=sys.stderr)
        return 2
    print(f"[opgraph] verify OK: {args.graph}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="opgraph.py", description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    export = sub.add_parser("export", help="project an IREE export file into an op graph")
    export.add_argument("--iree-json", default=None, help="export path (else SIM_IREE_EXPORT)")
    export.add_argument("--name", default=None, help="override graph name")
    export.add_argument("--out", default=None, help="output op-graph JSON path")
    export.set_defaults(func=cmd_export)
    project = sub.add_parser(
        "from-bundle", help="project a validated trace bundle manifest into an op graph"
    )
    project.add_argument("--bundle", required=True, help="bundle directory")
    project.add_argument("--name", default=None, help="override graph name")
    project.add_argument("--out", default=None, help="output op-graph JSON path")
    project.set_defaults(func=cmd_from_bundle)
    verify = sub.add_parser("verify", help="verify an exported op-graph document")
    verify.add_argument("graph")
    verify.set_defaults(func=cmd_verify)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
