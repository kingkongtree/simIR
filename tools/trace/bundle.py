#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Offline trace bundle validator and deterministic feedback adapter.

Implements the neutral contract of ADR 0064 as refined by ADR 0065:

  manifest.json   simir.trace.manifest/0.1
  trace.jsonl     simir.trace.events/0.1  (one canonical compact JSON object per line)
  payloads/...    optional referenced payloads
  feedback.json   output, simir.feedback/0.1

Stdlib only: no IREE runtime/header/plugin, no host clock, no host inference, no new
dependency. Artifact digests use `sha256:<64 hex>`; in-memory buffer result digests use
`fnv1a64:<16 hex>`. Validation is fail closed: unknown required capability, bad digest,
missing/duplicate/non-contiguous `seq`, non-canonical bytes, or a reference to an unknown
manifest id exits with status 2 before any output is written. Unknown optional capability
records are skipped and counted in `quarantine`.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

CONTRACT_MANIFEST = "simir.trace.manifest"
CONTRACT_EVENTS = "simir.trace.events"
CONTRACT_FEEDBACK = "simir.feedback"
CURRENT_VERSION = (0, 1)
SUPPORTED_MINORS = frozenset({1})

MANIFEST_CONTRACT = "simir.trace.manifest/0.1"
EVENTS_CONTRACT = "simir.trace.events/0.1"
FEEDBACK_CONTRACT = "simir.feedback/0.1"
DEVICE_CONTRACT = "simir.device/0.1"

SHA256_RE = re.compile(r"^sha256:[0-9a-f]{64}$")
FNV1A64_RE = re.compile(r"^fnv1a64:[0-9a-f]{16}$")
CANDIDATE_RE = re.compile(r"^[a-z0-9][a-z0-9._-]*$")

EVENT_KINDS = (
    "dispatch.begin",
    "dispatch.end",
    "fusion.group",
    "mma.issue",
    "mma.complete",
    "device.command",
    "device.event",
    "fence",
    "barrier",
    "feedback.hint",
)

# v0.1 device command vocabulary mapped to existing ACCEL ABI v1 tags (ADR 0065).
DEVICE_COMMANDS = (
    "dma.in",
    "dma.out",
    "vec.mac",
    "fence",
    "matrix.load",
    "matrix.store",
    "matrix.mma",
    "matrix.transpose",
)
DEVICE_COMMAND_TAGS = {
    "dma.in": 1,
    "dma.out": 2,
    "vec.mac": 3,
    "fence": 4,
    "matrix.load": 5,
    "matrix.store": 6,
    "matrix.mma": 7,
    "matrix.transpose": 8,
}
DEVICE_PLAN_CONTRACT = "simir.device-plan/0.1"
DEVICE_STATUSES = ("accepted", "busy", "done", "error")
DEVICE_COMMAND_STATUSES = ("accepted", "busy", "error")
DEVICE_EVENT_STATUSES = ("done", "error")
QUEUE_DEPTH = 8
TILE_REGS = 16
ACC_REGS = 16
TILE_REF_RE = re.compile(r"^tile_reg\[([0-9]+)\]$")
ACC_REF_RE = re.compile(r"^acc_reg\[([0-9]+)\]$")
MEM_REF_RE = re.compile(r"^mem\[(shared|itcm|dtcm):([0-9]+)\]$")

# Consumer capabilities supported by this offline adapter (ADR 0064 namespace).
SUPPORTED_CAPABILITIES = frozenset(
    {
        "manifest.lowerings",
        "trace.fusion",
        "trace.mma.ame.ztt.v06",
        "trace.mma.c950-mme.v06",
        "trace.mma.virt-accel.matrix",
        "feedback.fusion",
        "feedback.backend-ranking",
        "device.queue",
        "device.dma",
        "device.matrix.ame-subset",
        "device.checkpoint.identity",
    }
)

MANIFEST_REQUIRED = (
    "contract",
    "producer",
    "capabilities",
    "workload",
    "lowerings",
    "trace_digest",
)
PRODUCER_REQUIRED = ("name", "revision", "toolchain", "license")
CAPABILITIES_REQUIRED = ("required", "optional")
WORKLOAD_REQUIRED = (
    "id",
    "kind",
    "provenance",
    "input_digest",
    "target_profile",
    "payloads",
)
PAYLOAD_REQUIRED = ("path", "format", "bytes", "digest")
LOWERING_REQUIRED = (
    "dispatch_id",
    "op_set",
    "source_dialect",
    "fusion",
    "routing",
    "mapping",
    "lowering_pipeline",
)


class BundleError(Exception):
    """Fail-closed bundle schema or replay error."""


def canonical_json(value, path: str = "document") -> str:
    """Canonical UTF-8 JSON text: sorted keys, compact separators, no floats."""
    _check_no_float(value, path)
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True)


def _check_no_float(value, path: str) -> None:
    if isinstance(value, float):
        raise BundleError(f"{path}: floating point values are not allowed")
    if isinstance(value, dict):
        for key, item in value.items():
            if not isinstance(key, str):
                raise BundleError(f"{path}: object key must be a string")
            _check_no_float(item, f"{path}.{key}")
    elif isinstance(value, list):
        for index, item in enumerate(value):
            _check_no_float(item, f"{path}[{index}]")


def sha256_digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def fnv1a64_digest(data: bytes) -> str:
    value = 0xCBF2_9CE4_8422_2325
    for byte in data:
        value ^= byte
        value = (value * 0x0000_0100_0000_01B3) & 0xFFFF_FFFF_FFFF_FFFF
    return f"fnv1a64:{value:016x}"


def _require_object(value, path: str, fields: tuple[str, ...]) -> dict:
    if not isinstance(value, dict):
        raise BundleError(f"{path}: expected an object")
    for field in fields:
        if field not in value:
            raise BundleError(f"{path}: missing required field '{field}'")
    return value


def _require_str(value, path: str) -> str:
    if not isinstance(value, str) or not value:
        raise BundleError(f"{path}: expected a non-empty string")
    return value


def _require_int(value, path: str, minimum: int = 0, maximum: int | None = None) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < minimum:
        raise BundleError(f"{path}: expected an integer >= {minimum}")
    if maximum is not None and value > maximum:
        raise BundleError(f"{path}: expected an integer <= {maximum}")
    return value


def _require_str_list(value, path: str, allow_empty: bool = True) -> list[str]:
    if not isinstance(value, list):
        raise BundleError(f"{path}: expected a list")
    if not allow_empty and not value:
        raise BundleError(f"{path}: expected a non-empty list")
    result: list[str] = []
    for index, item in enumerate(value):
        result.append(_require_str(item, f"{path}[{index}]"))
    return result


def _parse_contract(value, expected_name: str, path: str) -> tuple[int, int]:
    text = _require_str(value, path)
    name, sep, version = text.rpartition("/")
    if not sep or name != expected_name:
        raise BundleError(f"{path}: expected contract {expected_name}/<major>.<minor>, got {text!r}")
    parts = version.split(".")
    if len(parts) != 2 or not all(part.isdigit() for part in parts):
        raise BundleError(f"{path}: invalid contract version {version!r}")
    major, minor = int(parts[0]), int(parts[1])
    if major != CURRENT_VERSION[0]:
        raise BundleError(
            f"{path}: unsupported major contract version {major} (expected {CURRENT_VERSION[0]})"
        )
    if minor not in SUPPORTED_MINORS:
        raise BundleError(f"{path}: unsupported minor contract version {minor}")
    return major, minor


def _require_sha(value, path: str) -> str:
    text = _require_str(value, path)
    if not SHA256_RE.match(text):
        raise BundleError(f"{path}: expected sha256:<64 lowercase hex>")
    return text


def _require_fnv(value, path: str) -> str:
    text = _require_str(value, path)
    if not FNV1A64_RE.match(text):
        raise BundleError(f"{path}: expected fnv1a64:<16 lowercase hex>")
    return text


def validate_manifest(manifest: dict) -> None:
    _require_object(manifest, "manifest", MANIFEST_REQUIRED)
    _parse_contract(manifest["contract"], CONTRACT_MANIFEST, "manifest.contract")

    producer = _require_object(manifest["producer"], "manifest.producer", PRODUCER_REQUIRED)
    for field in PRODUCER_REQUIRED:
        _require_str(producer[field], f"manifest.producer.{field}")
    if producer["revision"] == "local":
        raise BundleError("manifest.producer.revision: revision must be a pinned commit, not 'local'")

    caps = _require_object(
        manifest["capabilities"], "manifest.capabilities", CAPABILITIES_REQUIRED
    )
    required = _require_str_list(caps["required"], "manifest.capabilities.required")
    optional = _require_str_list(caps["optional"], "manifest.capabilities.optional")
    if len(set(required)) != len(required):
        raise BundleError("manifest.capabilities.required: duplicate capability")
    if len(set(optional)) != len(optional):
        raise BundleError("manifest.capabilities.optional: duplicate capability")
    overlap = sorted(set(required) & set(optional))
    if overlap:
        raise BundleError(f"manifest.capabilities: capability in both lists: {overlap}")

    workload = _require_object(manifest["workload"], "manifest.workload", WORKLOAD_REQUIRED)
    for field in ("id", "kind", "provenance", "target_profile"):
        _require_str(workload[field], f"manifest.workload.{field}")
    _require_sha(workload["input_digest"], "manifest.workload.input_digest")
    payloads = workload["payloads"]
    if not isinstance(payloads, list):
        raise BundleError("manifest.workload.payloads: expected a list")
    seen_paths: set[str] = set()
    for index, payload in enumerate(payloads):
        path = f"manifest.workload.payloads[{index}]"
        _require_object(payload, path, PAYLOAD_REQUIRED)
        rel = _require_str(payload["path"], f"{path}.path")
        if Path(rel).is_absolute() or ".." in Path(rel).parts:
            raise BundleError(f"{path}.path: must be a relative path inside the bundle")
        if rel in seen_paths:
            raise BundleError(f"{path}.path: duplicate payload path")
        seen_paths.add(rel)
        _require_str(payload["format"], f"{path}.format")
        _require_int(payload["bytes"], f"{path}.bytes")
        _require_sha(payload["digest"], f"{path}.digest")

    lowerings = manifest["lowerings"]
    if not isinstance(lowerings, list):
        raise BundleError("manifest.lowerings: expected a list")
    for index, lowering in enumerate(lowerings):
        base = f"manifest.lowerings[{index}]"
        _require_object(lowering, base, LOWERING_REQUIRED)
        dispatch_id = _require_int(lowering["dispatch_id"], f"{base}.dispatch_id")
        if dispatch_id != index:
            raise BundleError(f"{base}.dispatch_id: must equal contiguous index {index}")
        _require_str(lowering["op_set"], f"{base}.op_set")
        if lowering["source_dialect"] != "linalg":
            raise BundleError(f"{base}.source_dialect: expected 'linalg'")
        _require_str(lowering["lowering_pipeline"], f"{base}.lowering_pipeline")

        fusion = lowering["fusion"]
        if not isinstance(fusion, list):
            raise BundleError(f"{base}.fusion: expected a list")
        for fusion_index, group in enumerate(fusion):
            path = f"{base}.fusion[{fusion_index}]"
            _require_object(
                group,
                path,
                ("fusion_id", "group", "ops", "inputs", "outputs"),
            )
            fusion_id = _require_int(group["fusion_id"], f"{path}.fusion_id")
            if fusion_id != fusion_index:
                raise BundleError(f"{path}.fusion_id: must equal contiguous index {fusion_index}")
            _require_str(group["group"], f"{path}.group")
            _require_str_list(group["ops"], f"{path}.ops", allow_empty=False)
            _require_str_list(group["inputs"], f"{path}.inputs")
            _require_str_list(group["outputs"], f"{path}.outputs")

        routing = lowering["routing"]
        if not isinstance(routing, list):
            raise BundleError(f"{base}.routing: expected a list")
        for route_index, route in enumerate(routing):
            path = f"{base}.routing[{route_index}]"
            _require_object(route, path, ("dispatch_id", "route"))
            value = _require_int(route["dispatch_id"], f"{path}.dispatch_id")
            if value != dispatch_id:
                raise BundleError(f"{path}.dispatch_id: must match lowering dispatch id")
            _require_str(route["route"], f"{path}.route")

        mapping = lowering["mapping"]
        if not isinstance(mapping, list):
            raise BundleError(f"{base}.mapping: expected a list")
        for map_index, entry in enumerate(mapping):
            path = f"{base}.mapping[{map_index}]"
            _require_object(
                entry,
                path,
                ("dispatch_id", "target", "tile", "vector", "backend_candidate"),
            )
            _validate_mapping_object(entry, path)
            value = _require_int(entry["dispatch_id"], f"{path}.dispatch_id")
            if value != dispatch_id:
                raise BundleError(f"{path}.dispatch_id: must match lowering dispatch id")

    _require_sha(manifest["trace_digest"], "manifest.trace_digest")


def _validate_mapping_object(entry, path: str) -> None:
    _require_object(entry, path, ("target", "tile", "vector", "backend_candidate"))
    _require_str(entry["target"], f"{path}.target")
    _require_str(entry["tile"], f"{path}.tile")
    _require_str(entry["vector"], f"{path}.vector")
    _require_candidate(entry["backend_candidate"], f"{path}.backend_candidate")


def _require_candidate(value, path: str) -> str:
    text = _require_str(value, path)
    if not CANDIDATE_RE.match(text):
        raise BundleError(f"{path}: invalid backend candidate name {text!r}")
    return text


def validate_event(event: dict, index: int, manifest: dict) -> None:
    path = f"trace[{index}]"
    _require_object(event, path, ("seq", "kind", "capability", "domain", "attrs"))
    seq = _require_int(event["seq"], f"{path}.seq")
    if seq != index:
        raise BundleError(f"{path}.seq: expected contiguous seq {index}, got {seq}")
    kind = _require_str(event["kind"], f"{path}.kind")
    if kind not in EVENT_KINDS:
        raise BundleError(f"{path}.kind: unknown event kind {kind!r}")
    _require_str(event["capability"], f"{path}.capability")
    _require_str(event["domain"], f"{path}.domain")
    attrs = event["attrs"]
    if not isinstance(attrs, dict):
        raise BundleError(f"{path}.attrs: expected an object")
    _validate_attrs(kind, attrs, manifest, f"{path}.attrs")


def _validate_attrs(kind: str, attrs: dict, manifest: dict, path: str) -> None:
    lowerings = manifest["lowerings"]
    if kind in ("dispatch.begin", "dispatch.end"):
        _require_object(attrs, path, ("dispatch_id", "op_set", "route", "mapping"))
        dispatch_id = _require_int(attrs["dispatch_id"], f"{path}.dispatch_id")
        if dispatch_id >= len(lowerings):
            raise BundleError(f"{path}.dispatch_id: unknown dispatch id {dispatch_id}")
        _require_str(attrs["op_set"], f"{path}.op_set")
        _require_str(attrs["route"], f"{path}.route")
        if not isinstance(attrs["mapping"], dict):
            raise BundleError(f"{path}.mapping: expected an object")
        _validate_mapping_object(attrs["mapping"], f"{path}.mapping")
    elif kind == "fusion.group":
        _require_object(
            attrs,
            path,
            (
                "dispatch_id",
                "fusion_id",
                "group",
                "source_ops",
                "target_ops",
                "decision",
                "reason_codes",
            ),
        )
        dispatch_id = _require_int(attrs["dispatch_id"], f"{path}.dispatch_id")
        if dispatch_id >= len(lowerings):
            raise BundleError(f"{path}.dispatch_id: unknown dispatch id {dispatch_id}")
        fusion_id = _require_int(attrs["fusion_id"], f"{path}.fusion_id")
        if fusion_id >= len(lowerings[dispatch_id]["fusion"]):
            raise BundleError(f"{path}.fusion_id: unknown fusion id {fusion_id}")
        _require_str(attrs["group"], f"{path}.group")
        _require_str_list(attrs["source_ops"], f"{path}.source_ops", allow_empty=False)
        _require_str_list(attrs["target_ops"], f"{path}.target_ops", allow_empty=False)
        if attrs["decision"] not in ("candidate", "accepted", "rejected"):
            raise BundleError(f"{path}.decision: expected candidate|accepted|rejected")
        _require_str_list(attrs["reason_codes"], f"{path}.reason_codes")
    elif kind in ("mma.issue", "mma.complete"):
        required = ("backend", "dtype", "shape", "acc_shape", "rounding", "capability_bits")
        _require_object(attrs, path, required)
        _require_candidate(attrs["backend"], f"{path}.backend")
        _require_str(attrs["dtype"], f"{path}.dtype")
        shape = _require_object(attrs["shape"], f"{path}.shape", ("m", "n", "k"))
        for dim in ("m", "n", "k"):
            _require_int(shape[dim], f"{path}.shape.{dim}", minimum=1)
        _require_str(attrs["acc_shape"], f"{path}.acc_shape")
        _require_str(attrs["rounding"], f"{path}.rounding")
        _require_int(attrs["capability_bits"], f"{path}.capability_bits")
        if "result_digest" in attrs:
            _require_fnv(attrs["result_digest"], f"{path}.result_digest")
        elif kind == "mma.complete":
            raise BundleError(f"{path}: missing required field 'result_digest'")
    elif kind in ("device.command", "device.event"):
        _require_object(attrs, path, ("queue_id", "command", "resource_refs", "status"))
        _require_int(attrs["queue_id"], f"{path}.queue_id", maximum=QUEUE_DEPTH - 1)
        if attrs["command"] not in DEVICE_COMMANDS:
            raise BundleError(f"{path}.command: unsupported v0.1 device command {attrs['command']!r}")
        refs = _require_str_list(attrs["resource_refs"], f"{path}.resource_refs", allow_empty=False)
        for index, ref in enumerate(refs):
            _validate_resource_ref(ref, f"{path}.resource_refs[{index}]")
        statuses = (
            DEVICE_COMMAND_STATUSES if kind == "device.command" else DEVICE_EVENT_STATUSES
        )
        if attrs["status"] not in statuses:
            raise BundleError(f"{path}.status: expected one of {statuses}")
        if "result_digest" in attrs:
            _require_fnv(attrs["result_digest"], f"{path}.result_digest")
        elif kind == "device.event":
            raise BundleError(f"{path}: missing required field 'result_digest'")
    elif kind in ("fence", "barrier"):
        _require_object(attrs, path, ("target_seq", "scope"))
        _require_int(attrs["target_seq"], f"{path}.target_seq")
        _require_str(attrs["scope"], f"{path}.scope")
    elif kind == "feedback.hint":
        _require_object(attrs, path, ("dispatch_id", "candidate", "fields"))
        dispatch_id = _require_int(attrs["dispatch_id"], f"{path}.dispatch_id")
        if dispatch_id >= len(lowerings):
            raise BundleError(f"{path}.dispatch_id: unknown dispatch id {dispatch_id}")
        _require_candidate(attrs["candidate"], f"{path}.candidate")
        if not isinstance(attrs["fields"], dict):
            raise BundleError(f"{path}.fields: expected an object")


def _validate_resource_ref(value, path: str) -> str:
    text = _require_str(value, path)
    match = TILE_REF_RE.match(text)
    if match:
        if int(match.group(1)) < TILE_REGS:
            return text
        raise BundleError(f"{path}: tile register index outside 0..{TILE_REGS}")
    match = ACC_REF_RE.match(text)
    if match:
        if int(match.group(1)) < ACC_REGS:
            return text
        raise BundleError(f"{path}: accumulator register index outside 0..{ACC_REGS}")
    match = MEM_REF_RE.match(text)
    if match:
        if int(match.group(2)) <= 0xFFFF_FFFF:
            return text
        raise BundleError(f"{path}: memory offset exceeds u32 range")
    raise BundleError(
        f"{path}: expected tile_reg[N], acc_reg[N], or mem[shared|itcm|dtcm:offset]"
    )


def _load_canonical_json_file(path: Path, label: str):
    try:
        raw = path.read_bytes()
    except OSError as error:
        raise BundleError(f"{label}: cannot read {path}: {error}") from error
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise BundleError(f"{label}: not valid UTF-8: {error}") from error
    try:
        document = json.loads(text)
    except json.JSONDecodeError as error:
        raise BundleError(f"{label}: invalid JSON: {error}") from error
    if not isinstance(document, dict):
        raise BundleError(f"{label}: expected a JSON object")
    expected = (canonical_json(document, label) + "\n").encode("utf-8")
    if raw != expected:
        raise BundleError(f"{label}: not canonical (sorted keys, compact separators, trailing LF)")
    return document, raw


def load_bundle(directory: Path):
    """Validate a bundle directory and return manifest, digests, events, and raw bytes."""
    if not directory.is_dir():
        raise BundleError(f"bundle: {directory} is not a directory")
    manifest, manifest_raw = _load_canonical_json_file(directory / "manifest.json", "manifest")
    validate_manifest(manifest)

    trace_path = directory / "trace.jsonl"
    try:
        trace_raw = trace_path.read_bytes()
    except OSError as error:
        raise BundleError(f"trace: cannot read {trace_path}: {error}") from error
    trace_digest = sha256_digest(trace_raw)
    if trace_digest != manifest["trace_digest"]:
        raise BundleError(
            f"trace_digest: manifest {manifest['trace_digest']} != actual {trace_digest}"
        )
    if not trace_raw.endswith(b"\n"):
        raise BundleError("trace: missing trailing LF")
    try:
        trace_text = trace_raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise BundleError(f"trace: not valid UTF-8: {error}") from error
    lines = trace_text.split("\n")[:-1]
    events: list[dict] = []
    for index, line in enumerate(lines):
        if not line:
            raise BundleError(f"trace[{index}]: empty line")
        try:
            event = json.loads(line)
        except json.JSONDecodeError as error:
            raise BundleError(f"trace[{index}]: invalid JSON: {error}") from error
        if not isinstance(event, dict):
            raise BundleError(f"trace[{index}]: expected a JSON object")
        if line != canonical_json(event, f"trace[{index}]"):
            raise BundleError(f"trace[{index}]: line is not canonical JSON")
        validate_event(event, index, manifest)
        events.append(event)

    for payload in manifest["workload"]["payloads"]:
        rel = payload["path"]
        payload_path = directory / rel
        try:
            data = payload_path.read_bytes()
        except OSError as error:
            raise BundleError(f"payload '{rel}': cannot read: {error}") from error
        if len(data) != payload["bytes"]:
            raise BundleError(
                f"payload '{rel}': byte length {len(data)} != declared {payload['bytes']}"
            )
        digest = sha256_digest(data)
        if digest != payload["digest"]:
            raise BundleError(f"payload '{rel}': digest {digest} != declared {payload['digest']}")

    return manifest, sha256_digest(manifest_raw), trace_digest, events


def _declared_capabilities(manifest: dict) -> tuple[set[str], set[str]]:
    caps = manifest["capabilities"]
    return set(caps["required"]), set(caps["optional"])


def _negotiate_events(
    manifest: dict, events: list[dict]
) -> tuple[list[dict], list[int]]:
    required, optional = _declared_capabilities(manifest)
    unsupported_required = sorted(
        cap for cap in required if cap not in SUPPORTED_CAPABILITIES
    )
    if unsupported_required:
        raise BundleError(f"required capability unsupported: {unsupported_required}")
    accepted: list[dict] = []
    quarantined: list[int] = []
    for event in events:
        seq = event["seq"]
        capability = event["capability"]
        if capability not in required and capability not in optional:
            raise BundleError(f"trace[{seq}].capability: undeclared capability {capability!r}")
        if event["kind"] in ("mma.issue", "mma.complete"):
            backend = event["attrs"]["backend"]
            backend_capability = f"trace.mma.{backend}"
            if backend_capability not in required and backend_capability not in optional:
                raise BundleError(
                    f"trace[{seq}]: backend {backend!r} lacks declared capability {backend_capability!r}"
                )
            if capability != backend_capability:
                raise BundleError(
                    f"trace[{seq}].capability: expected {backend_capability!r} for backend {backend!r}"
                )
        if capability in optional and capability not in SUPPORTED_CAPABILITIES:
            quarantined.append(seq)
            continue
        if capability not in SUPPORTED_CAPABILITIES:
            raise BundleError(f"trace[{seq}]: required capability unsupported: {capability!r}")
        accepted.append(event)
    return accepted, quarantined


def replay(manifest: dict, manifest_digest: str, trace_digest: str, events: list[dict]) -> dict:
    """Validate capability negotiation, replay events, and build the deterministic report."""
    accepted, quarantined = _negotiate_events(manifest, events)

    lowerings = manifest["lowerings"]
    buckets: dict[int, list[dict]] = {index: [] for index in range(len(lowerings))}
    current: int | None = None
    for event in accepted:
        attrs = event["attrs"]
        kind = event["kind"]
        if kind == "dispatch.begin":
            current = attrs["dispatch_id"]
            buckets[current].append(event)
        elif kind == "dispatch.end":
            dispatch_id = attrs["dispatch_id"]
            buckets[dispatch_id].append(event)
            if current == dispatch_id:
                current = None
        else:
            explicit = attrs.get("dispatch_id")
            dispatch_id = explicit if isinstance(explicit, int) and not isinstance(explicit, bool) else current
            if dispatch_id is not None and dispatch_id in buckets:
                buckets[dispatch_id].append(event)

    dispatches = []
    for dispatch_id, lowering in enumerate(lowerings):
        bucket = buckets[dispatch_id]
        action_counts: dict[str, int] = {}
        for event in bucket:
            kind = event["kind"]
            action_counts[kind] = action_counts.get(kind, 0) + 1
        event_bytes = "".join(canonical_json(event) + "\n" for event in bucket).encode("utf-8")
        fusion_events: dict[int, list[dict]] = {}
        for event in bucket:
            if event["kind"] == "fusion.group":
                fusion_events.setdefault(event["attrs"]["fusion_id"], []).append(event)
        simulator_ops = sum(
            1
            for event in bucket
            if event["kind"] in ("mma.issue", "device.command")
        )
        fusion_attribution = []
        for group in lowering["fusion"]:
            fusion_id = group["fusion_id"]
            records = fusion_events.get(fusion_id, [])
            decisions = {record["attrs"]["decision"] for record in records}
            if "accepted" in decisions:
                status = "accepted"
            elif "rejected" in decisions:
                status = "rejected"
            elif "candidate" in decisions:
                status = "candidate"
            else:
                status = "unobserved"
            reasons = sorted(
                {
                    reason
                    for record in records
                    for reason in record["attrs"]["reason_codes"]
                }
            )
            fusion_attribution.append(
                {
                    "fusion_id": fusion_id,
                    "group": group["group"],
                    "status": status,
                    "simulator_ops": simulator_ops,
                    "reason_codes": reasons,
                }
            )
        trace_backends: list[str] = []
        for event in bucket:
            if event["kind"] in ("mma.issue", "mma.complete"):
                backend = event["attrs"]["backend"]
                if backend not in trace_backends:
                    trace_backends.append(backend)
        candidates: list[str] = []
        for entry in lowering["mapping"]:
            name = entry["backend_candidate"]
            if name not in candidates:
                candidates.append(name)
        for name in trace_backends:
            if name not in candidates:
                candidates.append(name)
        used = set(trace_backends)
        supported_names = [
            name for name in candidates
            if f"trace.mma.{name}" in SUPPORTED_CAPABILITIES
        ]
        selected: str | None = None
        for name in candidates:
            if name in used and name in supported_names:
                selected = name
                break
        if selected is None and supported_names:
            selected = supported_names[0]
        ordered = []
        if selected is not None:
            ordered.append(selected)
        ordered.extend(name for name in supported_names if name != selected)
        ordered.extend(name for name in candidates if name not in supported_names)
        backend_candidates = []
        for rank, name in enumerate(ordered, start=1):
            supported = f"trace.mma.{name}" in SUPPORTED_CAPABILITIES
            if name == selected:
                reasons = ["selected", "supported"]
            elif supported:
                reasons = ["candidate", "supported"]
            else:
                reasons = ["unsupported"]
            backend_candidates.append(
                {
                    "name": name,
                    "supported": supported,
                    "selected": name == selected,
                    "rank": rank,
                    "reason_codes": reasons,
                }
            )
        dispatches.append(
            {
                "dispatch_id": dispatch_id,
                "op_set": lowering["op_set"],
                "action_counts": action_counts,
                "event_digest": sha256_digest(event_bytes),
                "fusion_attribution": fusion_attribution,
                "backend_candidates": backend_candidates,
            }
        )

    report = {
        "contract": FEEDBACK_CONTRACT,
        "manifest_digest": manifest_digest,
        "trace_digest": trace_digest,
        "simulator": {
            "profile": "offline",
            "speed": "reference",
            "accuracy": "state",
            "artifact": "simir-trace-bundle-tool/0.1",
            "contract_capabilities": sorted(SUPPORTED_CAPABILITIES),
        },
        "dispatches": dispatches,
        "capability_report": {
            "accepted": len(accepted),
            "skipped_optional": len(quarantined),
            "rejected_required": 0,
            "quarantined_records": quarantined,
        },
    }
    report["report_digest"] = sha256_digest(canonical_json(report, "feedback").encode("utf-8"))
    return report


def build_device_plan(
    manifest: dict, manifest_digest: str, trace_digest: str, events: list[dict]
) -> dict:
    """Build the deterministic simir.device-plan/0.1 offline adapter artifact (ADR 0068)."""
    accepted, quarantined = _negotiate_events(manifest, events)
    records = []
    for event in accepted:
        if event["kind"] not in ("device.command", "device.event"):
            continue
        attrs = event["attrs"]
        record = {
            "seq": event["seq"],
            "kind": event["kind"],
            "queue_id": attrs["queue_id"],
            "command": attrs["command"],
            "abi_tag": DEVICE_COMMAND_TAGS[attrs["command"]],
            "resource_refs": attrs["resource_refs"],
            "status": attrs["status"],
        }
        if "result_digest" in attrs:
            record["result_digest"] = attrs["result_digest"]
        records.append(record)
    plan = {
        "contract": DEVICE_PLAN_CONTRACT,
        "device_contract": DEVICE_CONTRACT,
        "abi_version": 1,
        "state_version": 2,
        "manifest_digest": manifest_digest,
        "trace_digest": trace_digest,
        "capability_report": {
            "accepted": len(accepted),
            "skipped_optional": len(quarantined),
            "quarantined_records": quarantined,
        },
        "device_records": records,
    }
    plan["plan_digest"] = sha256_digest(canonical_json(plan, "device-plan").encode("utf-8"))
    return plan


def cmd_device_plan(args: argparse.Namespace) -> int:
    directory = Path(args.bundle)
    manifest, manifest_digest, trace_digest, events = load_bundle(directory)
    plan = build_device_plan(manifest, manifest_digest, trace_digest, events)
    if args.out:
        out = Path(args.out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(canonical_json(plan, "device-plan") + "\n", encoding="utf-8")
    print(
        f"[trace] device-plan OK contract={plan['contract']} "
        f"records={len(plan['device_records'])} plan_digest={plan['plan_digest'][:23]}"
    )
    return 0


def cmd_verify(args: argparse.Namespace) -> int:
    directory = Path(args.bundle)
    manifest, manifest_digest, trace_digest, events = load_bundle(directory)
    print(
        f"[trace] verify OK contract={manifest['contract']} dispatches={len(manifest['lowerings'])} "
        f"events={len(events)} manifest_digest={manifest_digest[:23]} trace_digest={trace_digest[:23]}"
    )
    return 0


def cmd_feedback(args: argparse.Namespace) -> int:
    directory = Path(args.bundle)
    manifest, manifest_digest, trace_digest, events = load_bundle(directory)
    report = replay(manifest, manifest_digest, trace_digest, events)
    text = canonical_json(report, "feedback") + "\n"
    if args.out:
        out = Path(args.out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text, encoding="utf-8")
    caps = report["capability_report"]
    print(
        f"[trace] feedback OK contract={report['contract']} accepted={caps['accepted']} "
        f"skipped_optional={caps['skipped_optional']} report_digest={report['report_digest'][:23]}"
    )
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="bundle.py", description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    verify = sub.add_parser("verify", help="validate a bundle directory fail-closed")
    verify.add_argument("bundle")
    verify.set_defaults(func=cmd_verify)
    feedback = sub.add_parser("feedback", help="replay a bundle and emit simir.feedback/0.1")
    feedback.add_argument("bundle")
    feedback.add_argument("--out", default=None, help="write canonical feedback JSON")
    feedback.set_defaults(func=cmd_feedback)
    plan = sub.add_parser(
        "device-plan", help="emit the deterministic offline device-plan adapter artifact"
    )
    plan.add_argument("bundle")
    plan.add_argument("--out", default=None, help="write canonical device-plan JSON")
    plan.set_defaults(func=cmd_device_plan)
    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except BundleError as error:
        print(f"[trace] FAIL: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
