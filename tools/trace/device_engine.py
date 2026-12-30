#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Deterministic offline trace-driven NPU/tensor device engine prototype (ACCEL-02).

Consumes ADR 0064 trace bundles and their `simir.device-plan/0.1` adapter artifact
(ADR 0068) without any IREE runtime or host clock in the state path. It maps the
eight ACCEL ABI v1 commands to a bounded deterministic device model (shared/ITCM/DTCM
4 KiB memories, 16 16x16 INT8 tile registers, 16 16x16 INT32 accumulator registers,
8-entry command queue) and supports fail-closed checkpoints with protocol/ABI/
state/capability/geometry/bundle identity checks. No CPU ISA or device MMIO claim.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
import re
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TRACE_DIR = ROOT / "tools" / "trace"
if str(TRACE_DIR) not in sys.path:
    sys.path.insert(0, str(TRACE_DIR))
import bundle as trace_bundle  # noqa: E402

CONTRACT = "simir.device-engine/0.1"
RESULT_CONTRACT = "simir.device-engine-result/0.1"
FEEDBACK_CONTRACT = "simir.device-engine-feedback/0.1"
CHECKPOINT_CONTRACT = "simir.device-engine-checkpoint/0.1"
BENCH_CONTRACT = "simir.device-engine-bench/0.1"
WORKLOAD_CONTRACT = "simir.device-engine-workload/0.1"

ABI_VERSION = 1
STATE_VERSION = 2
TILE = 16
TILE_BYTES = TILE * TILE
TCM_BYTES = 4096
QUEUE_DEPTH = 8
LANES = 8
LANE_BYTES = LANES * 4
TILE_REGS = 16
ACC_REGS = 16
ACC_BYTES = TILE * TILE * 4
STATE_BYTES = TCM_BYTES * 3 + TILE_REGS * TILE_BYTES + ACC_REGS * ACC_BYTES

MEM_RE = re.compile(r"^mem\[(shared|itcm|dtcm):([0-9]+)\]$")
TILE_RE = re.compile(r"^tile_reg\[([0-9]+)\]$")
ACC_RE = re.compile(r"^acc_reg\[([0-9]+)\]$")


class EngineError(Exception):
    def __init__(self, code: str, detail: str = "") -> None:
        super().__init__(f"{code}: {detail}" if detail else code)
        self.code = code
        self.detail = detail


def sha256(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def fnv(data: bytes) -> str:
    return trace_bundle.fnv1a64_digest(data)


def parse_ref(ref: str) -> tuple[str, str | int, int]:
    match = MEM_RE.match(ref)
    if match:
        return ("mem", match.group(1), int(match.group(2)))
    match = TILE_RE.match(ref)
    if match:
        index = int(match.group(1))
        if index >= TILE_REGS:
            raise EngineError("E_OPERAND", f"tile_reg index {index}")
        return ("tile", "", index)
    match = ACC_RE.match(ref)
    if match:
        index = int(match.group(1))
        if index >= ACC_REGS:
            raise EngineError("E_OPERAND", f"acc_reg index {index}")
        return ("acc", "", index)
    raise EngineError("E_OPERAND", f"bad resource ref {ref!r}")


def geometry() -> dict:
    return {"tile": TILE, "lanes": LANES, "queue": QUEUE_DEPTH, "tcm": TCM_BYTES}


def declared_capabilities(manifest: dict) -> list[str]:
    capabilities = manifest["capabilities"]
    return sorted(set(capabilities["required"]) | set(capabilities["optional"]))


def load_plan_bundle(directory: Path):
    manifest, manifest_digest, trace_digest, events = trace_bundle.load_bundle(directory)
    trace_bundle.replay(manifest, manifest_digest, trace_digest, events)
    plan = trace_bundle.build_device_plan(manifest, manifest_digest, trace_digest, events)
    return manifest, manifest_digest, trace_digest, plan


class DeviceEngine:
    def __init__(self, manifest: dict, directory: Path) -> None:
        self.manifest = manifest
        self.shared = bytearray(TCM_BYTES)
        self.itcm = bytearray(TCM_BYTES)
        self.dtcm = bytearray(TCM_BYTES)
        self.tiles = [bytearray(TILE_BYTES) for _ in range(TILE_REGS)]
        self.accs = [bytearray(ACC_BYTES) for _ in range(ACC_REGS)]
        self.pending: list[dict] = []
        self.fences = 0
        self.processed = 0
        self.accepted = 0
        self.completed = 0
        self.busy = 0
        self.events_done = 0
        # Deterministic protocol input loading: raw-bytes workload payloads are copied
        # into shared memory sequentially in manifest order.
        offset = 0
        for payload in manifest["workload"]["payloads"]:
            if payload["format"] != "raw-bytes":
                continue
            path = directory / payload["path"]
            data = path.read_bytes()
            if sha256(data) != payload["digest"]:
                raise EngineError("E_PAYLOAD", payload["path"])
            take = min(len(data), TCM_BYTES - offset)
            self.shared[offset:offset + take] = data[:take]
            offset += take
        self._payload_bytes = offset

    def _region(self, name: str) -> bytearray:
        if name == "shared":
            return self.shared
        if name == "itcm":
            return self.itcm
        if name == "dtcm":
            return self.dtcm
        raise EngineError("E_OPERAND", f"memory region {name}")

    @staticmethod
    def _check_span(offset: int, length: int, align: int = 4) -> None:
        if offset % align != 0 or offset < 0 or offset + length > TCM_BYTES:
            raise EngineError("E_RANGE", f"offset {offset} len {length}")

    def _mem(self, ref: str, expected: set[str]) -> tuple[str, int]:
        kind, region, offset = parse_ref(ref)
        if kind != "mem" or region not in expected:
            raise EngineError("E_OPERAND", f"memory ref {ref!r}")
        return str(region), int(offset)

    def _tile(self, ref: str) -> int:
        kind, _, index = parse_ref(ref)
        if kind != "tile":
            raise EngineError("E_OPERAND", f"tile ref {ref!r}")
        return int(index)

    def _acc(self, ref: str) -> int:
        kind, _, index = parse_ref(ref)
        if kind != "acc":
            raise EngineError("E_OPERAND", f"acc ref {ref!r}")
        return int(index)

    def execute(self, command: str, refs: list[str]) -> tuple[str, str]:
        """Execute one ACCEL ABI v1 command; returns (result_digest, affected_ref)."""
        if command in ("dma.in", "dma.out"):
            if len(refs) != 2:
                raise EngineError("E_OPERAND", f"{command} arity")
            if command == "dma.in":
                src_region, src = self._mem(refs[0], {"shared"})
                dst_region, dst = self._mem(refs[1], {"itcm", "dtcm"})
                self._check_span(src, TILE_BYTES)
                self._check_span(dst, TILE_BYTES)
                data = bytes(self._region(src_region)[src:src + TILE_BYTES])
                self._region(dst_region)[dst:dst + TILE_BYTES] = data
                return fnv(data), f"mem[{dst_region}:{dst}]"
            src_region, src = self._mem(refs[0], {"itcm", "dtcm"})
            dst_region, dst = self._mem(refs[1], {"shared"})
            self._check_span(src, TILE_BYTES)
            self._check_span(dst, TILE_BYTES)
            data = bytes(self._region(src_region)[src:src + TILE_BYTES])
            self._region(dst_region)[dst:dst + TILE_BYTES] = data
            return fnv(data), f"mem[{dst_region}:{dst}]"
        if command == "matrix.load":
            if len(refs) != 2:
                raise EngineError("E_OPERAND", "matrix.load arity")
            region, offset = self._mem(refs[0], {"dtcm"})
            tile = self._tile(refs[1])
            self._check_span(offset, TILE_BYTES)
            data = bytes(self._region(region)[offset:offset + TILE_BYTES])
            self.tiles[tile][:] = data
            return fnv(data), f"tile_reg[{tile}]"
        if command == "matrix.store":
            if len(refs) != 2:
                raise EngineError("E_OPERAND", "matrix.store arity")
            tile = self._tile(refs[0])
            region, offset = self._mem(refs[1], {"dtcm"})
            self._check_span(offset, TILE_BYTES)
            data = bytes(self.tiles[tile])
            self._region(region)[offset:offset + TILE_BYTES] = data
            return fnv(data), f"mem[{region}:{offset}]"
        if command == "matrix.transpose":
            if len(refs) != 2:
                raise EngineError("E_OPERAND", "matrix.transpose arity")
            src = self._tile(refs[0])
            dst = self._tile(refs[1])
            if src == dst:
                raise EngineError("E_OPERAND", "matrix.transpose overlap")
            source = bytes(self.tiles[src])
            out = bytearray(TILE_BYTES)
            for i in range(TILE):
                for j in range(TILE):
                    out[j * TILE + i] = source[i * TILE + j]
            self.tiles[dst][:] = out
            return fnv(bytes(out)), f"tile_reg[{dst}]"
        if command == "matrix.mma":
            if len(refs) != 3:
                raise EngineError("E_OPERAND", "matrix.mma arity")
            a_index = self._tile(refs[0])
            b_index = self._tile(refs[1])
            if refs[2].startswith("acc_reg["):
                c_index = self._acc(refs[2])
                if c_index == a_index or c_index == b_index:
                    raise EngineError("E_OPERAND", "matrix.mma overlap")
                a = bytes(self.tiles[a_index])
                b = bytes(self.tiles[b_index])
                acc = bytearray(self.accs[c_index])
                for i in range(TILE):
                    for j in range(TILE):
                        idx = i * TILE + j
                        total = int.from_bytes(acc[idx * 4:idx * 4 + 4], "little", signed=True)
                        for k in range(TILE):
                            total += (a[i * TILE + k] - 256 if a[i * TILE + k] >= 128 else a[i * TILE + k]) * (
                                b[k * TILE + j] - 256 if b[k * TILE + j] >= 128 else b[k * TILE + j]
                            )
                        total &= 0xFFFFFFFF
                        acc[idx * 4:idx * 4 + 4] = total.to_bytes(4, "little")
                self.accs[c_index][:] = acc
                return fnv(bytes(acc)), f"acc_reg[{c_index}]"
            c_index = self._tile(refs[2])
            if c_index in (a_index, b_index):
                raise EngineError("E_OPERAND", "matrix.mma overlap")
            a = bytes(self.tiles[a_index])
            b = bytes(self.tiles[b_index])
            c = bytearray(self.tiles[c_index])
            for i in range(TILE):
                for j in range(TILE):
                    idx = i * TILE + j
                    total = c[idx] - 256 if c[idx] >= 128 else c[idx]
                    for k in range(TILE):
                        av = a[i * TILE + k] - 256 if a[i * TILE + k] >= 128 else a[i * TILE + k]
                        bv = b[k * TILE + j] - 256 if b[k * TILE + j] >= 128 else b[k * TILE + j]
                        total += av * bv
                    c[idx] = max(-128, min(127, total)) & 0xFF
            self.tiles[c_index][:] = c
            return fnv(bytes(c)), f"tile_reg[{c_index}]"
        if command == "vec.mac":
            if len(refs) != 3:
                raise EngineError("E_OPERAND", "vec.mac arity")
            _a_region, a_off = self._mem(refs[0], {"itcm"})
            _b_region, b_off = self._mem(refs[1], {"itcm"})
            _o_region, o_off = self._mem(refs[2], {"itcm"})
            for off in (a_off, b_off, o_off):
                self._check_span(off, LANE_BYTES)
            a = bytes(self.itcm[a_off:a_off + LANE_BYTES])
            b = bytes(self.itcm[b_off:b_off + LANE_BYTES])
            o = bytearray(self.itcm[o_off:o_off + LANE_BYTES])
            for lane in range(LANES):
                av = int.from_bytes(a[lane * 4:lane * 4 + 4], "little")
                bv = int.from_bytes(b[lane * 4:lane * 4 + 4], "little")
                ov = int.from_bytes(o[lane * 4:lane * 4 + 4], "little")
                o[lane * 4:lane * 4 + 4] = ((av * bv + ov) & 0xFFFFFFFF).to_bytes(4, "little")
            self.itcm[o_off:o_off + LANE_BYTES] = o
            return fnv(bytes(o)), f"mem[itcm:{o_off}]"
        if command == "fence":
            if len(refs) != 1:
                raise EngineError("E_OPERAND", "fence arity")
            self._mem(refs[0], {"shared", "itcm", "dtcm"})
            self.fences += 1
            return fnv(f"fence:{self.fences}".encode()), "fence"
        raise EngineError("E_OPERAND", f"unknown command {command!r}")

    def process(self, records: list[dict]) -> None:
        for record in records:
            kind = record["kind"]
            command = record["command"]
            status = record["status"]
            if kind == "device.command":
                if status == "busy":
                    self.busy += 1
                    self.processed += 1
                    continue
                if status == "error":
                    raise EngineError("E_COMMAND_ERROR", f"seq {record['seq']}")
                if status != "accepted":
                    raise EngineError("E_STATUS", str(status))
                if len(self.pending) >= QUEUE_DEPTH:
                    raise EngineError("E_QUEUE_FULL", f"seq {record['seq']}")
                digest, affected = self.execute(command, record["resource_refs"])
                self.pending.append(
                    {
                        "seq": record["seq"],
                        "queue_id": record["queue_id"],
                        "command": command,
                        "abi_tag": record["abi_tag"],
                        "resource_refs": list(record["resource_refs"]),
                        "result_digest": digest,
                        "affected": affected,
                    }
                )
                self.accepted += 1
            elif kind == "device.event":
                if status == "error":
                    raise EngineError("E_EVENT_ERROR", f"seq {record['seq']}")
                if status != "done":
                    raise EngineError("E_STATUS", str(status))
                if not self.pending:
                    raise EngineError("E_NO_PENDING", f"seq {record['seq']}")
                entry = self.pending.pop(0)
                if entry["command"] != command or entry["queue_id"] != record["queue_id"]:
                    raise EngineError("E_EVENT_MISMATCH", f"seq {record['seq']}")
                if entry["result_digest"] != record.get("result_digest"):
                    raise EngineError(
                        "E_DIGEST_MISMATCH",
                        f"seq {record['seq']} want {entry['result_digest']} got {record.get('result_digest')}",
                    )
                self.completed += 1
                self.events_done += 1
            else:
                raise EngineError("E_OPERAND", f"record kind {kind}")
            self.processed += 1

    def state_bytes(self) -> bytes:
        out = bytearray()
        out.extend(self.shared)
        out.extend(self.itcm)
        out.extend(self.dtcm)
        for tile in self.tiles:
            out.extend(tile)
        for acc in self.accs:
            out.extend(acc)
        return bytes(out)

    def restore_state_bytes(self, data: bytes) -> None:
        if len(data) != STATE_BYTES:
            raise EngineError("E_CHECKPOINT_CORRUPT", f"state length {len(data)}")
        pos = 0
        self.shared[:] = data[pos:pos + TCM_BYTES]
        pos += TCM_BYTES
        self.itcm[:] = data[pos:pos + TCM_BYTES]
        pos += TCM_BYTES
        self.dtcm[:] = data[pos:pos + TCM_BYTES]
        pos += TCM_BYTES
        for tile in self.tiles:
            tile[:] = data[pos:pos + TILE_BYTES]
            pos += TILE_BYTES
        for acc in self.accs:
            acc[:] = data[pos:pos + ACC_BYTES]
            pos += ACC_BYTES

    def marker(self) -> str:
        return sha256(bytes(self.shared[:TILE_BYTES]))

    def state_digest(self) -> str:
        return sha256(self.state_bytes())

    def identity(self, manifest, manifest_digest, trace_digest, plan) -> dict:
        return {
            "protocol": CONTRACT,
            "abi_version": ABI_VERSION,
            "state_version": STATE_VERSION,
            "capabilities": declared_capabilities(manifest),
            "geometry": geometry(),
            "workload_id": manifest["workload"]["id"],
            "plan_digest": plan["plan_digest"],
            "manifest_digest": manifest_digest,
            "trace_digest": trace_digest,
        }

    def checkpoint(self, identity: dict) -> dict:
        body = {
            "schema": CHECKPOINT_CONTRACT,
            "contract": CHECKPOINT_CONTRACT,
            "identity": identity,
            "processed": self.processed,
            "fences": self.fences,
            "accepted": self.accepted,
            "completed": self.completed,
            "busy": self.busy,
            "events_done": self.events_done,
            "pending": self.pending,
            "state_b64": base64.b64encode(self.state_bytes()).decode("ascii"),
        }
        body["checkpoint_digest"] = sha256(trace_bundle.canonical_json(body, "checkpoint").encode("utf-8"))
        return body

    def restore(self, document: dict, identity: dict) -> None:
        if not isinstance(document, dict) or document.get("contract") != CHECKPOINT_CONTRACT:
            raise EngineError("E_CHECKPOINT_CONTRACT")
        given = document.get("identity")
        if not isinstance(given, dict):
            raise EngineError("E_CHECKPOINT_CONTRACT")
        expected = dict(identity)
        if given.get("protocol") != expected["protocol"]:
            raise EngineError("E_CHECKPOINT_CONTRACT")
        if given.get("abi_version") != expected["abi_version"]:
            raise EngineError("E_CHECKPOINT_ABI")
        if given.get("state_version") != expected["state_version"]:
            raise EngineError("E_CHECKPOINT_STATE")
        if given.get("capabilities") != expected["capabilities"]:
            raise EngineError("E_CHECKPOINT_CAPABILITY")
        if given.get("geometry") != expected["geometry"]:
            raise EngineError("E_CHECKPOINT_GEOMETRY")
        for key in ("workload_id", "plan_digest", "manifest_digest", "trace_digest"):
            if given.get(key) != expected[key]:
                raise EngineError("E_CHECKPOINT_BUNDLE", key)
        digest = document.get("checkpoint_digest")
        check = dict(document)
        check.pop("checkpoint_digest", None)
        if digest != sha256(trace_bundle.canonical_json(check, "checkpoint").encode("utf-8")):
            raise EngineError("E_CHECKPOINT_CORRUPT", "digest")
        try:
            raw = base64.b64decode(document["state_b64"], validate=True)
        except Exception as exc:
            raise EngineError("E_CHECKPOINT_CORRUPT", str(exc))
        self.restore_state_bytes(raw)
        processed = document.get("processed")
        if not isinstance(processed, int) or processed < 0:
            raise EngineError("E_CHECKPOINT_CORRUPT", "processed")
        self.processed = processed
        self.fences = int(document.get("fences", 0))
        self.accepted = int(document.get("accepted", 0))
        self.completed = int(document.get("completed", 0))
        self.busy = int(document.get("busy", 0))
        self.events_done = int(document.get("events_done", 0))
        pending = document.get("pending")
        if not isinstance(pending, list) or len(pending) > QUEUE_DEPTH:
            raise EngineError("E_CHECKPOINT_CORRUPT", "pending")
        for entry in pending:
            if (
                not isinstance(entry, dict)
                or not isinstance(entry.get("seq"), int)
                or not isinstance(entry.get("queue_id"), int)
                or entry.get("command") not in trace_bundle.DEVICE_COMMANDS
                or not isinstance(entry.get("resource_refs"), list)
                or not isinstance(entry.get("result_digest"), str)
            ):
                raise EngineError("E_CHECKPOINT_CORRUPT", "pending entry")
        self.pending = pending
        # Payload memory is part of the restored state; no reinitialization after restore.


def feedback_doc(engine: DeviceEngine, manifest, manifest_digest, trace_digest, plan) -> dict:
    doc = {
        "schema": FEEDBACK_CONTRACT,
        "workload_id": manifest["workload"]["id"],
        "plan_digest": plan["plan_digest"],
        "manifest_digest": manifest_digest,
        "trace_digest": trace_digest,
        "abi_version": ABI_VERSION,
        "state_version": STATE_VERSION,
        "capabilities": declared_capabilities(manifest),
        "commands": {"accepted": engine.accepted, "completed": engine.completed, "busy": engine.busy},
        "events_done": engine.events_done,
        "pending": len(engine.pending),
        "fences": engine.fences,
        "backpressure": engine.busy,
        "errors": 0,
        "marker": engine.marker(),
        "state_digest": engine.state_digest(),
    }
    doc["report_digest"] = sha256(trace_bundle.canonical_json(doc, "feedback").encode("utf-8"))
    return doc


def result_doc(engine: DeviceEngine, manifest, manifest_digest, trace_digest, plan, feedback: dict) -> dict:
    return {
        "schema": RESULT_CONTRACT,
        "contract": CONTRACT,
        "plan_contract": plan["contract"],
        "device_contract": plan["device_contract"],
        "abi_version": ABI_VERSION,
        "state_version": STATE_VERSION,
        "workload_id": manifest["workload"]["id"],
        "capabilities": declared_capabilities(manifest),
        "marker": engine.marker(),
        "state_digest": engine.state_digest(),
        "feedback_digest": feedback["report_digest"],
        "processed_records": engine.processed,
        "plan_digest": plan["plan_digest"],
    }


def run_engine(directory: Path, checkpoint_after: int | None = None, restore_path: Path | None = None, checkpoint_out: Path | None = None):
    manifest, manifest_digest, trace_digest, plan = load_plan_bundle(directory)
    records = plan["device_records"]
    engine = DeviceEngine(manifest, directory)
    identity = engine.identity(manifest, manifest_digest, trace_digest, plan)
    start = 0
    if restore_path is not None:
        document = json.loads(restore_path.read_text(encoding="utf-8"))
        engine.restore(document, identity)
        start = engine.processed
        if start > len(records):
            raise EngineError("E_CHECKPOINT_BUNDLE", "processed ahead of plan")
    if checkpoint_after is not None:
        if checkpoint_after < start or checkpoint_after > len(records):
            raise EngineError("E_CHECKPOINT", "checkpoint_after out of range")
        engine.process(records[start:checkpoint_after])
        if checkpoint_out is not None:
            document = engine.checkpoint(identity)
            checkpoint_out.parent.mkdir(parents=True, exist_ok=True)
            checkpoint_out.write_text(trace_bundle.canonical_json(document, "checkpoint") + "\n", encoding="utf-8")
        return None
    engine.process(records[start:])
    feedback = feedback_doc(engine, manifest, manifest_digest, trace_digest, plan)
    result = result_doc(engine, manifest, manifest_digest, trace_digest, plan, feedback)
    return result, feedback


def cmd_run(args: argparse.Namespace) -> int:
    directory = Path(args.bundle)
    try:
        checkpoint_after = args.checkpoint_after
        checkpoint_out = Path(args.checkpoint_out) if args.checkpoint_out else None
        restore_path = Path(args.restore_checkpoint) if args.restore_checkpoint else None
        if checkpoint_after is not None and checkpoint_out is None:
            raise EngineError("E_USAGE", "--checkpoint-after needs --checkpoint-out")
        if checkpoint_after is not None:
            run_engine(directory, checkpoint_after, restore_path, checkpoint_out)
            print(
                f"[device] checkpoint OK after={checkpoint_after} "
                f"path={checkpoint_out}"
            )
            return 0
        out = run_engine(directory, restore_path=restore_path)
        assert out is not None
        result, feedback = out
        if args.workload:
            spec = json.loads(Path(args.workload).read_text(encoding="utf-8"))
            if spec.get("schema") != WORKLOAD_CONTRACT:
                raise EngineError("E_WORKLOAD_SCHEMA")
            expected = spec.get("workloads", {}).get(result["workload_id"])
            if expected is None:
                raise EngineError("E_WORKLOAD_ID", result["workload_id"])
            if result["marker"] != expected["marker"]:
                raise EngineError("E_GOLDEN_MARKER", f"{result['marker']} != {expected['marker']}")
            if result["state_digest"] != expected["state_digest"]:
                raise EngineError("E_GOLDEN_STATE")
            if feedback["report_digest"] != expected["feedback_digest"]:
                raise EngineError("E_GOLDEN_FEEDBACK")
        if args.out:
            out_dir = Path(args.out)
            out_dir.mkdir(parents=True, exist_ok=True)
            (out_dir / "result.json").write_text(
                trace_bundle.canonical_json(result, "result") + "\n", encoding="utf-8"
            )
            (out_dir / "feedback.json").write_text(
                trace_bundle.canonical_json(feedback, "feedback") + "\n", encoding="utf-8"
            )
        print(
            f"[device] run OK workload={result['workload_id']} "
            f"marker={result['marker'][:23]} state={result['state_digest'][:23]} "
            f"feedback={result['feedback_digest'][:23]} records={result['processed_records']}"
        )
        return 0
    except EngineError as exc:
        sys.stderr.write(f"[device] FAIL code={exc.code} {exc.detail}\n")
        return 2
    except trace_bundle.BundleError as exc:
        sys.stderr.write(f"[device] FAIL code=E_BUNDLE {exc}\n")
        return 2


def cmd_bench(args: argparse.Namespace) -> int:
    directory = Path(args.bundle)
    try:
        manifest, manifest_digest, trace_digest, plan = load_plan_bundle(directory)
        records = plan["device_records"]
        markers = set()
        states = set()
        start = time.perf_counter_ns()
        for _ in range(args.iterations):
            engine = DeviceEngine(manifest, directory)
            engine.process(records)
            markers.add(engine.marker())
            states.add(engine.state_digest())
        elapsed = time.perf_counter_ns() - start
        if len(markers) != 1 or len(states) != 1:
            raise EngineError("E_NONDETERMINISTIC")
        row = {
            "schema": BENCH_CONTRACT,
            "workload_id": manifest["workload"]["id"],
            "iterations": args.iterations,
            "records_per_run": len(records),
            "marker": next(iter(markers)),
            "state_digest": next(iter(states)),
            "ns_per_run": elapsed // max(1, args.iterations),
        }
        text = json.dumps(row, sort_keys=True, separators=(",", ":"))
        if args.out:
            Path(args.out).write_text(text + "\n", encoding="utf-8")
        print(text)
        return 0
    except EngineError as exc:
        sys.stderr.write(f"[device] FAIL code={exc.code} {exc.detail}\n")
        return 2
    except trace_bundle.BundleError as exc:
        sys.stderr.write(f"[device] FAIL code=E_BUNDLE {exc}\n")
        return 2


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    run = sub.add_parser("run", help="run the deterministic device engine on a trace bundle")
    run.add_argument("bundle")
    run.add_argument("--out", default=None)
    run.add_argument("--workload", default=None)
    run.add_argument("--checkpoint-after", type=int, default=None)
    run.add_argument("--checkpoint-out", default=None)
    run.add_argument("--restore-checkpoint", default=None)
    run.set_defaults(func=cmd_run)
    bench = sub.add_parser("bench", help="same-host measured rows for the device engine")
    bench.add_argument("bundle")
    bench.add_argument("--iterations", type=int, default=200)
    bench.add_argument("--out", default=None)
    bench.set_defaults(func=cmd_bench)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
