#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Offline DSE surrogate/feedback loop and external plugin contract (stdlib only).

File/CLI tool only: never linked into simir, never runs in the guest or timing path, and
never performs runtime inference. Subcommands:

  features  typed feature rows from a calibration dataset and optional op-graph document
  score     deterministic surrogate ranking over typed candidates (exact rational math)
  replay    recompute a surrogate score record and require bit-identical identity
  search    staged grid + active-neighbor search with surrogate pre-filter and parallel
            exact simIR replay evaluation; writes reproducible archive, Pareto, and
            candidate-to-measured-row mapping
  admit     admit only candidates backed by exact replay rows (never surrogate output)
  plugin    optional env-located external plugin (`SIM_AI_PLUGIN`) with clean SKIP

Surrogate predictions are ranking aids only; they are never evidence rows, gates, or
releases (ADR 0026/0043). Raw datasets, weights, and archives stay under gitignored
evidence or external state.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from fractions import Fraction
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "calib"))
import calibration  # noqa: E402
import opgraph  # noqa: E402

CANDIDATE_SCHEMA = "simir-timing-candidate-v1"
CANDIDATES_SCHEMA = "simir-dse-candidates-v1"
FEATURES_SCHEMA = "simir-dse-features-v1"
WEIGHTS_SCHEMA = "simir-dse-weights-v1"
SCORE_SCHEMA = "simir-dse-surrogate-score-v1"
SCORER_VERSION = "dse-surrogate-v1"
ARCHIVE_SCHEMA = "simir-dse-archive-v1"
ADMISSION_SCHEMA = "simir-dse-admission-v1"
PLUGIN_REQUEST_SCHEMA = "simir-dse-plugin-request-v1"
PLUGIN_PROPOSAL_SCHEMA = "simir-dse-plugin-proposal-v1"
PLUGIN_RESULT_SCHEMA = "simir-dse-plugin-result-v1"
SUPPORTED_WEIGHT_TERMS = ("prefetch", "latency", "mshr", "queue", "hazards")
ROLES = ("instruction", "data", "unified")
SCOPES = ("private", "shared")
REPLACEMENTS = ("lru", "fifo")
PREFETCH_KINDS = ("none", "next-line", "stride")


class DseError(Exception):
    """Fail-closed schema, admission, or plugin error."""


def canonical_json(value) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"))


def sha256_value(value) -> str:
    return hashlib.sha256(canonical_json(value).encode("utf-8")).hexdigest()


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load_json(path: Path) -> dict:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise DseError(f"cannot load {path}: {error}") from error
    if not isinstance(value, dict):
        raise DseError(f"{path}: expected a JSON object")
    return value


def write_json(path: Path, value) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def _is_int(value) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _check_range(value, low, high, label):
    if not _is_int(value) or not (low <= value <= high):
        raise DseError(f"{label}: expected integer in {low}..={high}")


def default_level(name: str, role: str, scope: str, sets: int, ways: int, line: int, latency: int):
    return {
        "name": name,
        "role": role,
        "scope": scope,
        "sets": sets,
        "ways": ways,
        "line_bytes": line,
        "tag_latency": latency,
        "data_latency": latency,
        "response_latency": 0,
        "sequential_access": False,
        "mshrs": 0,
        "tgts_per_mshr": 0,
        "demand_mshr_reserve": 0,
        "prefetch": {
            "kind": "none",
            "degree": 0,
            "distance": 0,
            "page_bytes": 4096,
            "on_miss": False,
            "on_read": True,
            "on_write": True,
            "on_data": True,
            "on_inst": True,
        },
        "replacement": "lru",
        "write_policy": "writeback",
        "write_allocate": True,
        "writeback_clean": False,
        "write_buffers": 0,
        "clusivity": "mostly_inclusive",
        "is_read_only": False,
        "write_allocator": False,
        "compressor": False,
        "partitioning": False,
        "max_miss_count": 0,
        "warmup_percentage": 0,
        "move_contractions": True,
        "replace_expansions": True,
    }


def default_cache(name: str = "default") -> dict:
    return {
        "dialect": "timing-cache-hierarchy",
        "version": "1.0",
        "name": name,
        "levels": [
            default_level("l1i", "instruction", "private", 64, 8, 64, 1),
            default_level("l1d", "data", "private", 64, 8, 64, 1),
            default_level("l2", "unified", "shared", 512, 8, 64, 8),
            default_level("l3", "unified", "shared", 2048, 16, 64, 20),
        ],
        "memory": {"latency_cycles": 100, "channels": 1, "bus_bytes_per_cycle": 8},
    }


def default_candidate(name: str = "default") -> dict:
    return {
        "schema": CANDIDATE_SCHEMA,
        "name": name,
        "pipeline": {"forwarding": True, "branch_resolution": "ex"},
        "queue": None,
        "cache": default_cache(name),
        "hazards": None,
        "tlb": None,
        "contention": None,
    }


def validate_candidate(candidate) -> None:
    if not isinstance(candidate, dict) or candidate.get("schema") != CANDIDATE_SCHEMA:
        raise DseError(f"candidate schema must be {CANDIDATE_SCHEMA}")
    if not isinstance(candidate.get("name"), str) or not candidate["name"]:
        raise DseError("name: candidate name is empty")
    pipeline = candidate.get("pipeline")
    if not isinstance(pipeline, dict):
        raise DseError("pipeline: expected an object")
    if not isinstance(pipeline.get("forwarding"), bool):
        raise DseError("pipeline.forwarding: expected a bool")
    if pipeline.get("branch_resolution") not in ("ex", "id"):
        raise DseError("pipeline.branch_resolution: expected ex or id")
    queue = candidate.get("queue")
    if queue is not None:
        if not isinstance(queue, dict):
            raise DseError("queue: expected null or an object")
        for key, low, high in (
            ("command_queue", 1, 1024),
            ("uop_queue", 1, 1024),
            ("reservation_stations", 1, 1024),
            ("rob_depth", 1, 1024),
            ("issue_width", 1, 16),
            ("memory_latency_hook", 0, 1_000_000),
        ):
            _check_range(queue.get(key), low, high, f"queue.{key}")
        if not isinstance(queue.get("scoreboard"), bool):
            raise DseError("queue.scoreboard: expected a bool")
    hazards = candidate.get("hazards")
    if hazards is not None:
        if not isinstance(hazards, dict):
            raise DseError("hazards: expected null or an object")
        _check_range(hazards.get("store_buffer_entries"), 0, 64, "hazards.store_buffer_entries")
        _check_range(hazards.get("memory_ports"), 0, 8, "hazards.memory_ports")
        if not isinstance(hazards.get("store_forwarding"), bool):
            raise DseError("hazards.store_forwarding: expected a bool")
        if hazards["store_forwarding"] and hazards["store_buffer_entries"] == 0:
            raise DseError("hazards.store_forwarding requires store_buffer_entries > 0")
    tlb = candidate.get("tlb")
    if tlb is not None:
        if not isinstance(tlb, dict):
            raise DseError("tlb: expected null or an object")
        _check_range(tlb.get("entries"), 1, 1024, "tlb.entries")
        page = tlb.get("page_bytes")
        if not _is_int(page) or page < 4096 or page > (1 << 30) or page & (page - 1):
            raise DseError("tlb.page_bytes: must be a power of two in 4096..=1073741824")
        _check_range(tlb.get("walk_latency_cycles"), 1, 100_000, "tlb.walk_latency_cycles")
    contention = candidate.get("contention")
    if contention is not None:
        if not isinstance(contention, dict):
            raise DseError("contention: expected null or an object")
        _check_range(contention.get("harts"), 1, 8, "contention.harts")
        _check_range(contention.get("shared_ports"), 1, 16, "contention.shared_ports")
    cache = candidate.get("cache")
    if cache is not None:
        validate_cache(cache)


def validate_cache(cache) -> None:
    if not isinstance(cache, dict):
        raise DseError("cache: expected null or an object")
    if cache.get("dialect") != "timing-cache-hierarchy" or cache.get("version") != "1.0":
        raise DseError("cache: dialect must be timing-cache-hierarchy version 1.0")
    if not isinstance(cache.get("name"), str) or not cache["name"]:
        raise DseError("cache.name: empty")
    levels = cache.get("levels")
    if not isinstance(levels, list) or not (1 <= len(levels) <= 8):
        raise DseError("cache.levels: must contain 1..=8 levels")
    memory = cache.get("memory")
    if not isinstance(memory, dict):
        raise DseError("cache.memory: expected an object")
    _check_range(memory.get("latency_cycles"), 1, 1_000_000, "memory.latency_cycles")
    _check_range(memory.get("channels"), 1, 16, "memory.channels")
    bus = memory.get("bus_bytes_per_cycle")
    if not _is_int(bus) or bus < 1 or bus > 64 or bus & (bus - 1):
        raise DseError("memory.bus_bytes_per_cycle: must be a power of two in 1..=64")
    names = set()
    for index, level in enumerate(levels):
        path = f"cache.levels[{index}]"
        if not isinstance(level, dict):
            raise DseError(f"{path}: expected an object")
        name = level.get("name")
        if not isinstance(name, str) or not name or name in names:
            raise DseError(f"{path}: empty or duplicate level name")
        names.add(name)
        if level.get("role") not in ROLES or level.get("scope") not in SCOPES:
            raise DseError(f"{path}: invalid role/scope")
        _check_range(level.get("sets"), 1, 100_000, f"{path}.sets")
        _check_range(level.get("ways"), 1, 100_000, f"{path}.ways")
        line = level.get("line_bytes")
        if not _is_int(line) or line < 4 or line > 65_536 or line & (line - 1):
            raise DseError(f"{path}.line_bytes: power of two in 4..=65536")
        _check_range(level.get("tag_latency"), 1, 100_000, f"{path}.tag_latency")
        _check_range(level.get("data_latency"), 1, 100_000, f"{path}.data_latency")
        _check_range(level.get("response_latency"), 0, 100_000, f"{path}.response_latency")
        if not isinstance(level.get("sequential_access"), bool):
            raise DseError(f"{path}.sequential_access: expected a bool")
        _check_range(level.get("mshrs"), 0, 1024, f"{path}.mshrs")
        _check_range(level.get("tgts_per_mshr"), 0, 64, f"{path}.tgts_per_mshr")
        if level["mshrs"] == 0 and level["tgts_per_mshr"] != 0:
            raise DseError(f"{path}: tgts_per_mshr must be 0 when mshrs is 0")
        if level["mshrs"] > 0 and level["tgts_per_mshr"] == 0:
            raise DseError(f"{path}: tgts_per_mshr must be >= 1 when mshrs > 0")
        rejected = (
            ("demand_mshr_reserve", level.get("demand_mshr_reserve") != 0),
            ("write_buffers", level.get("write_buffers") != 0),
            ("warmup_percentage", level.get("warmup_percentage") != 0),
            ("max_miss_count", level.get("max_miss_count") != 0),
            ("write_allocator", bool(level.get("write_allocator"))),
            ("compressor", bool(level.get("compressor"))),
            ("partitioning_manager", bool(level.get("partitioning"))),
            (
                "compression_expansions",
                level.get("move_contractions") is not True
                or level.get("replace_expansions") is not True,
            ),
        )
        for dimension, violated in rejected:
            if violated:
                raise DseError(f"{path}: {dimension} is rejected at admission")
        if level.get("is_read_only") and level.get("role") != "instruction":
            raise DseError(f"{path}: is_read_only rejected on data/unified levels")
        if level.get("replacement") not in REPLACEMENTS:
            raise DseError(f"{path}.replacement: policy is rejected at admission")
        if level.get("write_policy") != "writeback":
            raise DseError(f"{path}.write_policy: write-through is rejected at admission")
        if level.get("clusivity") != "mostly_inclusive":
            raise DseError(f"{path}.clusivity: mostly_exclusive is rejected at admission")
        if not isinstance(level.get("write_allocate"), bool) or not isinstance(
            level.get("writeback_clean"), bool
        ):
            raise DseError(f"{path}: write_allocate/writeback_clean must be bools")
        if (
            not level["write_allocate"]
            and (level.get("role"), level.get("scope")) != ("data", "private")
        ):
            raise DseError(
                f"{path}: write_allocate=false is modeled for the private data L1 only"
            )
        prefetch = level.get("prefetch")
        if not isinstance(prefetch, dict):
            raise DseError(f"{path}.prefetch: expected an object")
        kind = prefetch.get("kind")
        if kind not in PREFETCH_KINDS:
            raise DseError(f"{path}.prefetch.kind: {kind!r} is rejected at admission")
        if kind == "none":
            if prefetch.get("degree") != 0 or prefetch.get("distance") != 0:
                raise DseError(f"{path}.prefetch: degree/distance must be 0 when kind is none")
        else:
            _check_range(prefetch.get("degree"), 1, 64, f"{path}.prefetch.degree")
            _check_range(prefetch.get("distance"), 0, 64, f"{path}.prefetch.distance")
        page = prefetch.get("page_bytes")
        if not _is_int(page) or page < 4096 or page > (1 << 30) or page & (page - 1):
            raise DseError(f"{path}.prefetch.page_bytes: invalid")
        for flag in ("on_miss", "on_read", "on_write", "on_data", "on_inst"):
            if not isinstance(prefetch.get(flag), bool):
                raise DseError(f"{path}.prefetch.{flag}: expected a bool")
    # Admission topology: one private instruction L1, one private data L1, <=2 shared unified.
    roles = {}
    unified = []
    for level in levels:
        key = (level["role"], level["scope"])
        if key == ("instruction", "private") or key == ("data", "private"):
            if key in roles:
                raise DseError(f"topology: duplicate {key[0]} L1")
            roles[key] = level
        elif key == ("unified", "shared"):
            unified.append(level)
        else:
            raise DseError(f"topology: unsupported {key[0]}/{key[1]} level")
    if len(roles) != 2:
        raise DseError("topology: requires private instruction and data L1")
    if len(unified) > 2:
        raise DseError("topology: at most L2 and L3 unified shared levels")


def _level_map(candidate: dict) -> dict:
    cache = candidate.get("cache") or default_cache("default")
    by_name = {level["name"]: level for level in cache["levels"]}
    return cache, by_name


def candidate_features(candidate: dict) -> dict:
    """Cheap typed features used by the surrogate (exact rational strings)."""
    cache, _ = _level_map(candidate)
    prefetch = Fraction(0)
    latency = Fraction(0)
    capacity = 0
    for level in cache["levels"]:
        hit = (
            Fraction(level["tag_latency"] + level["data_latency"])
            if level["sequential_access"]
            else Fraction(max(level["tag_latency"], level["data_latency"]))
        )
        latency += hit + Fraction(level["response_latency"], 4)
        kind = level["prefetch"]["kind"]
        if kind == "next-line":
            prefetch += Fraction(level["prefetch"]["degree"], 1)
        elif kind == "stride":
            prefetch += Fraction(level["prefetch"]["degree"], 2)
        if level["mshrs"] > 0:
            capacity += min(64, level["mshrs"] * level["tgts_per_mshr"])
        else:
            capacity += 64
    memory = cache["memory"]
    latency += Fraction(memory["latency_cycles"], 8)
    queue = candidate.get("queue")
    queue_score = Fraction(0)
    if queue:
        queue_score = Fraction(queue["issue_width"] - 1) + Fraction(queue["rob_depth"], 64)
    hazards = candidate.get("hazards") or {}
    hazard_score = Fraction(int(hazards.get("store_buffer_entries", 0)), 8) + Fraction(
        1 if hazards.get("store_forwarding") else 0
    )
    return {
        "prefetch": str(prefetch),
        "latency": str(latency),
        "mshr_capacity": capacity,
        "queue": str(queue_score),
        "hazards": str(hazard_score),
        "memory_channels": memory["channels"],
        "pipeline_forwarding": candidate["pipeline"]["forwarding"],
    }


def _fraction(text) -> Fraction:
    return Fraction(str(text))


def _candidate_to_flags(candidate: dict) -> list[str]:
    """Map a validated, CLI-replayable candidate to `simir timing` flags."""
    flags: list[str] = []
    pipeline = candidate["pipeline"]
    if not pipeline["forwarding"]:
        flags += ["--no-forwarding"]
    if pipeline["branch_resolution"] != "ex":
        flags += ["--branch-resolve", pipeline["branch_resolution"]]
    queue = candidate.get("queue")
    if queue:
        flags += [
            "--queue",
            "--cq-depth",
            str(queue["command_queue"]),
            "--uq-depth",
            str(queue["uop_queue"]),
            "--rs-depth",
            str(queue["reservation_stations"]),
            "--rob-depth",
            str(queue["rob_depth"]),
            "--issue-width",
            str(queue["issue_width"]),
        ]
        if not queue["scoreboard"]:
            flags += ["--no-scoreboard"]
        if queue["memory_latency_hook"] != 0:
            flags += ["--memory-hook", str(queue["memory_latency_hook"])]
    hazards = candidate.get("hazards")
    if hazards:
        if hazards["store_buffer_entries"] > 0:
            flags += ["--store-buffer", str(hazards["store_buffer_entries"])]
        if hazards["store_forwarding"]:
            flags += ["--store-forwarding"]
        if hazards["memory_ports"] > 0:
            flags += ["--memory-ports", str(hazards["memory_ports"])]
    tlb = candidate.get("tlb")
    if tlb:
        flags += [
            "--tlb",
            "--tlb-entries",
            str(tlb["entries"]),
            "--tlb-page-bytes",
            str(tlb["page_bytes"]),
            "--tlb-walk-latency",
            str(tlb["walk_latency_cycles"]),
        ]
    contention = candidate.get("contention")
    if contention:
        flags += ["--multihart", str(contention["harts"])]
        if contention["shared_ports"] != 1:
            flags += ["--shared-ports", str(contention["shared_ports"])]
    cache = candidate.get("cache")
    if cache:
        levels = cache["levels"]
        l1i = next(lv for lv in levels if lv["role"] == "instruction")
        l1d = next(lv for lv in levels if lv["role"] == "data")
        unified = [lv for lv in levels if lv["role"] == "unified"]
        for field in ("line_bytes", "ways"):
            if l1i[field] != l1d[field]:
                raise DseError(f"cache replay: L1I/L1D {field} must match CLI surface")
        if {lv["line_bytes"] for lv in levels} != {l1i["line_bytes"]}:
            raise DseError("cache replay: mixed line_bytes across levels")
        flags += ["--line-bytes", str(l1i["line_bytes"])]
        l1i_kib = l1i["sets"] * l1i["ways"] * l1i["line_bytes"] // 1024
        l1d_kib = l1d["sets"] * l1d["ways"] * l1d["line_bytes"] // 1024
        if l1i_kib < 1 or l1d_kib < 1:
            raise DseError("cache replay: L1 size below 1 KiB")
        flags += ["--l1i-kib", str(l1i_kib), "--l1d-kib", str(l1d_kib), "--l1-ways", str(l1i["ways"])]
        for field in ("tag_latency", "data_latency", "response_latency", "sequential_access"):
            if l1i[field] != l1d[field]:
                raise DseError(f"cache replay: L1I/L1D {field} must match CLI surface")
        for field in ("mshrs", "tgts_per_mshr", "replacement", "writeback_clean"):
            if l1i[field] != l1d[field]:
                raise DseError(f"cache replay: L1I/L1D {field} must match CLI surface")
        l2 = unified[0] if unified else None
        l3 = unified[1] if len(unified) > 1 else None
        for index, level in (("2", l2), ("3", l3)):
            if level is None:
                flags += [f"--l{index}-kib", "0"]
                continue
            kib = level["sets"] * level["ways"] * level["line_bytes"] // 1024
            if kib < 1:
                raise DseError(f"cache replay: L{index} size below 1 KiB")
            flags += [f"--l{index}-kib", str(kib), f"--l{index}-ways", str(level["ways"])]
        for name, level in (("l1", l1i), ("l2", l2), ("l3", l3)):
            if level is None:
                continue
            flags += [
                f"--{name}-tag-latency",
                str(level["tag_latency"]),
                f"--{name}-data-latency",
                str(level["data_latency"]),
            ]
            if level["response_latency"] != 0:
                flags += [f"--{name}-response-latency", str(level["response_latency"])]
            if level["sequential_access"]:
                flags += [f"--{name}-sequential"]
        for field in ("replacement", "writeback_clean"):
            values = {lv[field] for lv in levels}
            if len(values) != 1:
                raise DseError(f"cache replay: mixed {field} across levels")
        # Write-no-allocate is modeled on the L1 data cache only; the CLI flag never marks
        # read-only or unified levels, and candidates with it elsewhere fail admission.
        for name, level in (("l1i", l1i), ("l2", l2), ("l3", l3)):
            if level is not None and not level["write_allocate"]:
                raise DseError(
                    f"cache replay: write_allocate=false is modeled for L1D only (got {name})"
                )
        first = levels[0]
        if first["replacement"] != "lru":
            flags += ["--replacement", first["replacement"]]
        if not l1d["write_allocate"]:
            flags += ["--no-write-allocate"]
        if first["writeback_clean"]:
            flags += ["--writeback-clean"]
        # Prefetch controls are global on the CLI; require consistent enabled-level settings.
        enabled_key = None
        enabled_pf = None
        for name, level in (("l1", l1i), ("l2", l2), ("l3", l3)):
            if level is None:
                continue
            pf = level["prefetch"]
            if pf["kind"] == "none":
                continue
            key = (
                pf["degree"],
                pf["distance"],
                pf["page_bytes"],
                pf["on_miss"],
                pf["on_read"],
                pf["on_write"],
                pf["on_data"],
                pf["on_inst"],
            )
            if enabled_key is not None and enabled_key != key:
                raise DseError("cache replay: mixed prefetch settings across levels")
            enabled_key = key
            enabled_pf = pf
            flags += [f"--{name}-prefetch", pf["kind"]]
        if enabled_pf is not None:
            if not (enabled_pf["on_read"] and enabled_pf["on_write"] and enabled_pf["on_data"]):
                raise DseError("cache replay: prefetch on_read/on_write/on_data overrides unsupported")
            flags += [
                "--prefetch-degree",
                str(enabled_pf["degree"]),
                "--prefetch-distance",
                str(enabled_pf["distance"]),
                "--prefetch-page-bytes",
                str(enabled_pf["page_bytes"]),
            ]
            if enabled_pf["on_miss"]:
                flags += ["--prefetch-on-miss"]
            if not enabled_pf["on_inst"]:
                flags += ["--no-prefetch-on-inst"]
        for name, level in (("l1", l1i), ("l2", l2), ("l3", l3)):
            if level is None:
                continue
            if level["mshrs"] > 0:
                flags += [
                    f"--{name}-mshrs",
                    str(level["mshrs"]),
                    f"--{name}-mshr-targets",
                    str(level["tgts_per_mshr"]),
                ]
        memory = cache["memory"]
        flags += ["--memory-latency", str(memory["latency_cycles"])]
        if memory["channels"] != 1:
            flags += ["--memory-channels", str(memory["channels"])]
        if memory["bus_bytes_per_cycle"] != 8:
            flags += ["--memory-bus-bytes", str(memory["bus_bytes_per_cycle"])]
    return flags


def validate_weights(raw: bytes) -> tuple[dict, str]:
    try:
        weights = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise DseError(f"invalid DSE weights JSON: {error}") from error
    if not isinstance(weights, dict) or weights.get("schema") != WEIGHTS_SCHEMA:
        raise DseError(f"weights schema must be {WEIGHTS_SCHEMA}")
    if weights.get("scorer_version") != SCORER_VERSION:
        raise DseError(f"weights scorer_version must be {SCORER_VERSION}")
    seed = weights.get("seed")
    if not _is_int(seed) or seed < 0:
        raise DseError("weights seed must be a non-negative integer")
    table = weights.get("weights")
    if not isinstance(table, dict):
        raise DseError("weights.weights must be an object")
    unknown = set(table) - set(SUPPORTED_WEIGHT_TERMS)
    if unknown:
        raise DseError(f"unsupported weight term(s): {sorted(unknown)}")
    parsed = {}
    for name, value in sorted(table.items()):
        if isinstance(value, bool) or not isinstance(value, (int, float)) or value < 0:
            raise DseError(f"weight {name} must be a non-negative number")
        parsed[name] = Fraction(str(value))
    return {"weights": parsed, "seed": seed}, hashlib.sha256(raw).hexdigest()


def surrogate_score(candidates: list[dict], features_doc: dict, weights: dict, weights_sha: str, features_sha: str):
    table = weights["weights"]
    base = features_doc["baseline"]
    base_feats = base["candidate_features"]
    base_ipc = _fraction(base["ipc"])
    base_stalls = _fraction(base["memory_busy"])
    base_miss = _fraction(base["l1d_miss_rate"])
    entries = []
    for candidate in candidates:
        feats = candidate_features(candidate)
        improvement = Fraction(0)
        improvement += table.get("prefetch", Fraction(0)) * (
            _fraction(feats["prefetch"]) - _fraction(base_feats["prefetch"])
        )
        improvement += table.get("latency", Fraction(0)) * (
            _fraction(base_feats["latency"]) - _fraction(feats["latency"])
        )
        improvement += table.get("mshr", Fraction(0)) * Fraction(
            feats["mshr_capacity"] - base_feats["mshr_capacity"], 64
        )
        improvement += table.get("queue", Fraction(0)) * (
            _fraction(feats["queue"]) - _fraction(base_feats["queue"])
        )
        improvement += table.get("hazards", Fraction(0)) * (
            _fraction(feats["hazards"]) - _fraction(base_feats["hazards"])
        )
        factor = Fraction(1) + improvement
        if factor <= 0:
            factor = Fraction(1, 1000)
        pred_ipc = base_ipc * factor
        pred_stalls = base_stalls * (Fraction(1) - improvement / 2)
        if pred_stalls < 0:
            pred_stalls = Fraction(0)
        miss_factor = Fraction(1) - table.get("prefetch", Fraction(0)) * (
            _fraction(feats["prefetch"]) - _fraction(base_feats["prefetch"])
        ) / 8
        if miss_factor < 0:
            miss_factor = Fraction(0)
        pred_miss = base_miss * miss_factor
        entries.append(
            {
                "candidate": candidate["name"],
                "candidate_hash": sha256_value(candidate),
                "features": feats,
                "rank_score_exact": calibration.fraction_text(improvement),
                "rank_score": calibration.fixed(improvement),
                "predicted": {
                    "ipc": calibration.fixed(pred_ipc),
                    "stall_cycles": calibration.fixed(pred_stalls),
                    "l1d_miss_rate": calibration.fixed(pred_miss),
                },
            }
        )
    entries.sort(key=lambda entry: (-Fraction(entry["rank_score_exact"]), entry["candidate_hash"]))
    return {
        "schema": SCORE_SCHEMA,
        "scorer_version": SCORER_VERSION,
        "seed": weights["seed"],
        "features_sha256": features_sha,
        "weights_sha256": weights_sha,
        "entries": entries,
        "runtime_inference": False,
        "note": "Surrogate ranking only; never an evidence row, gate, or release (ADR 0026/0043).",
    }


def build_features(dataset_path: Path | None, opgraph_path: Path | None, row_id: str | None):
    if dataset_path is None:
        raise DseError("--dataset is required")
    rows = calibration.load_dataset(dataset_path)
    dataset_sha = sha256_file(dataset_path)
    baseline = None
    records = []
    for row in rows:
        simir = row["simir"]
        cache = simir.get("cache", {})
        l1i = cache.get("l1i", {})
        l1d = cache.get("l1d", {})
        l2 = cache.get("l2", {})
        candidate = default_candidate("baseline-row")
        record = {
            "row_id": row["row_id"],
            "ipc": str(simir.get("ipc")),
            "memory_busy": str(simir.get("stalls", {}).get("memory_busy", 0)),
            "l1i_miss_rate": str(l1i.get("miss_rate", 0.0)),
            "l1d_miss_rate": str(l1d.get("miss_rate", 0.0)),
            "l2_miss_rate": str(l2.get("miss_rate", 0.0)),
            "candidate_features": candidate_features(candidate),
        }
        records.append(record)
        if row_id is None or row["row_id"] == row_id:
            baseline = baseline or record
    if baseline is None:
        baseline = records[0]
    opgraph_doc = None
    if opgraph_path is not None and opgraph_path.is_file():
        opgraph_doc = load_json(opgraph_path)
        opgraph.verify_graph(opgraph_doc, str(opgraph_path))
    else:
        print("[dse] opgraph SKIP: no op-graph document supplied")
    return {
        "schema": FEATURES_SCHEMA,
        "dataset_sha256": dataset_sha,
        "baseline": baseline,
        "rows": records,
        "opgraph": opgraph_doc,
        "runtime_inference": False,
    }


def cmd_features(args) -> int:
    doc = build_features(
        Path(args.dataset) if args.dataset else None,
        Path(args.opgraph) if args.opgraph else None,
        args.row_id,
    )
    write_json(Path(args.out), doc)
    print(
        f"[dse] features OK rows={len(doc['rows'])} baseline={doc['baseline']['row_id'][:16]} "
        f"opgraph={'yes' if doc['opgraph'] else 'skip'}"
    )
    return 0


def _parse_timing_stdout(stdout: str) -> dict:
    import re

    timing = re.search(
        r"timing: cycles=(\d+) instructions=(\d+) traps=(\d+) ipc=([0-9.]+) cpi=([0-9.]+)", stdout
    )
    if timing is None:
        raise DseError("simir timing output has no timing line")
    row = {
        "cycles": int(timing.group(1)),
        "instructions": int(timing.group(2)),
        "traps": int(timing.group(3)),
        "ipc": float(timing.group(4)),
        "cpi": float(timing.group(5)),
    }
    stalls = re.search(
        r"stalls: load_use=(\d+) operand_wait=(\d+) memory_busy=(\d+) "
        r"fetch_latency_extra=(\d+) redirect_blocked=(\d+)",
        stdout,
    )
    if stalls:
        row["stalls"] = {
            "load_use": int(stalls.group(1)),
            "operand_wait": int(stalls.group(2)),
            "memory_busy": int(stalls.group(3)),
            "fetch_latency_extra": int(stalls.group(4)),
            "redirect_blocked": int(stalls.group(5)),
        }
    cache = {}
    for match in re.finditer(
        r"cache (l1i|l1d|l2|l3): accesses=(\d+) hits=(\d+) misses=(\d+) evictions=(\d+) writebacks=(\d+)",
        stdout,
    ):
        cache[match.group(1)] = {
            "accesses": int(match.group(2)),
            "hits": int(match.group(3)),
            "misses": int(match.group(4)),
            "evictions": int(match.group(5)),
            "writebacks": int(match.group(6)),
        }
    row["cache"] = cache
    queue = re.search(r"queue: cycles=(\d+)", stdout)
    if queue:
        row["queue_cycles"] = int(queue.group(1))
    for label, pattern in (
        ("cache_model", r"cache-model: mshr_wait_cycles=(\d+) prefetches_l1i=(\d+) prefetches_l1d=(\d+) prefetches_l2=(\d+) prefetches_l3=(\d+)"),
        ("hazards", r"hazards: store_buffer_full=(\d+) store_forwarded=(\d+) store_buffer_drained=(\d+) structural_hazard=(\d+)"),
    ):
        match = re.search(pattern, stdout)
        if match:
            row[label] = [int(value) for value in match.groups()]
    return row


def evaluate_candidate(simir: Path, elf: Path, max_steps: int, candidate: dict, repeat: int = 1) -> dict:
    flags = _candidate_to_flags(candidate)
    rows = []
    for _ in range(repeat):
        proc = subprocess.run(
            [
                str(simir),
                "timing",
                str(elf),
                "--max-steps",
                str(max_steps),
                *flags,
            ],
            text=True,
            capture_output=True,
        )
        if proc.returncode not in (0, 2):
            raise DseError(f"simir timing failed rc={proc.returncode}: {proc.stderr.strip()[:200]}")
        rows.append(_parse_timing_stdout(proc.stdout))
    for row in rows[1:]:
        if {k: v for k, v in row.items()} != rows[0]:
            raise DseError(f"candidate {candidate['name']}: non-deterministic replay rows")
    metrics = rows[0]
    elf_sha = sha256_file(elf)
    version = subprocess.run([str(simir), "--version"], text=True, capture_output=True).stdout.strip()
    row_id = hashlib.sha256(
        canonical_json(
            {
                "elf_sha256": elf_sha,
                "max_steps": max_steps,
                "candidate_hash": sha256_value(candidate),
                "simir_version": version,
            }
        ).encode("utf-8")
    ).hexdigest()
    return {
        "row_id": row_id,
        "candidate": candidate["name"],
        "candidate_hash": sha256_value(candidate),
        "elf_sha256": elf_sha,
        "max_steps": max_steps,
        "simir_version": version,
        "flags": flags,
        "exact_replay": True,
        "metrics": metrics,
        "runtime_inference": False,
    }


def _grid_candidates() -> list[dict]:
    candidates = [default_candidate("default")]

    def add_cache(name, mutate):
        candidate = default_candidate(name)
        mutate(candidate["cache"])
        candidates.append(candidate)

    def set_prefetch(cache, kind, degree, on_miss=True, on_inst=True, levels=("l1i", "l1d", "l2")):
        for level in cache["levels"]:
            if level["name"] in levels:
                level["prefetch"].update(
                    {"kind": kind, "degree": degree, "distance": 0, "on_miss": on_miss, "on_inst": on_inst}
                )

    add_cache("prefetch-nextline", lambda cache: set_prefetch(cache, "next-line", 2))
    add_cache("prefetch-stride-4", lambda cache: set_prefetch(cache, "stride", 4))
    add_cache("prefetch-nextline-deg4", lambda cache: set_prefetch(cache, "next-line", 4))

    def add_mshr(name, l1, t1, l2, t2):
        candidate = default_candidate(name)
        for level in candidate["cache"]["levels"]:
            if level["name"] in ("l1i", "l1d"):
                level["mshrs"], level["tgts_per_mshr"] = l1, t1
            elif level["name"] == "l2":
                level["mshrs"], level["tgts_per_mshr"] = l2, t2
        candidates.append(candidate)

    add_mshr("mshr-l1x1", 1, 1, 0, 0)
    add_mshr("mshr-l1x4-l2x8", 4, 2, 8, 2)

    def add_hazard(name, entries, forwarding):
        candidate = default_candidate(name)
        candidate["hazards"] = {
            "store_buffer_entries": entries,
            "store_forwarding": forwarding,
            "memory_ports": 0,
        }
        candidates.append(candidate)

    add_hazard("hazard-sb8", 8, False)
    add_hazard("hazard-sb8-fwd", 8, True)

    tlb = default_candidate("tlb-8x20")
    tlb["tlb"] = {"entries": 8, "page_bytes": 4096, "walk_latency_cycles": 20}
    candidates.append(tlb)

    queue = default_candidate("queue-issue4")
    queue["queue"] = {
        "command_queue": 16,
        "uop_queue": 16,
        "reservation_stations": 16,
        "rob_depth": 64,
        "issue_width": 4,
        "scoreboard": True,
        "memory_latency_hook": 0,
    }
    candidates.append(queue)

    for candidate in candidates:
        validate_candidate(candidate)
    return candidates


def _neighbor_candidates(measured_rows: list[dict], known: set[str]) -> list[dict]:
    neighbors = []
    for row in sorted(measured_rows, key=lambda item: (item["metrics"]["cycles"], item["candidate"]))[:2]:
        candidate = row.get("_candidate")
        if candidate is None:
            continue
        base = json.loads(json.dumps(candidate))
        name = base["name"]
        for degree in (4, 8):
            mutated = json.loads(json.dumps(base))
            mutated["name"] = f"{name}-deg{degree}"
            changed = False
            for level in (mutated.get("cache") or {}).get("levels", []):
                if level["prefetch"]["kind"] != "none" and level["prefetch"]["degree"] < degree:
                    level["prefetch"]["degree"] = degree
                    changed = True
            if changed and mutated["name"] not in known:
                validate_candidate(mutated)
                neighbors.append(mutated)
    return neighbors


def cmd_score(args) -> int:
    features_doc = load_json(Path(args.features))
    if features_doc.get("schema") != FEATURES_SCHEMA:
        raise DseError("features schema mismatch")
    weights, weights_sha = validate_weights(Path(args.weights).read_bytes())
    candidates_doc = load_json(Path(args.candidates))
    if candidates_doc.get("schema") != CANDIDATES_SCHEMA:
        raise DseError(f"candidates schema must be {CANDIDATES_SCHEMA}")
    candidates = candidates_doc.get("candidates")
    if not isinstance(candidates, list) or not candidates:
        raise DseError("candidates list is empty")
    names = set()
    for candidate in candidates:
        validate_candidate(candidate)
        if candidate["name"] in names:
            raise DseError(f"duplicate candidate name {candidate['name']}")
        names.add(candidate["name"])
    score = surrogate_score(
        candidates,
        features_doc,
        weights,
        weights_sha,
        sha256_value(features_doc),
    )
    score["candidates_sha256"] = sha256_value(candidates_doc)
    write_json(Path(args.out), score)
    print(
        f"[dse] score OK entries={len(score['entries'])} best={score['entries'][0]['candidate']} "
        f"rank_score={score['entries'][0]['rank_score']}"
    )
    return 0


def cmd_replay(args) -> int:
    recorded = load_json(Path(args.score))
    features_doc = load_json(Path(args.features))
    weights, weights_sha = validate_weights(Path(args.weights).read_bytes())
    candidates_doc = load_json(Path(args.candidates))
    candidates = candidates_doc["candidates"]
    for candidate in candidates:
        validate_candidate(candidate)
    replayed = surrogate_score(
        candidates, features_doc, weights, weights_sha, sha256_value(features_doc)
    )
    replayed["candidates_sha256"] = sha256_value(candidates_doc)
    if canonical_json(replayed) != canonical_json(recorded):
        raise DseError("replayed surrogate score differs from the recorded score")
    print(
        f"[dse] replay OK identical best={replayed['entries'][0]['candidate']} "
        f"rank_score={replayed['entries'][0]['rank_score']}"
    )
    return 0


def cmd_search(args) -> int:
    features_doc = load_json(Path(args.features))
    weights, weights_sha = validate_weights(Path(args.weights).read_bytes())
    simir = Path(args.simir).resolve()
    if not simir.exists():
        raise DseError(f"simir binary not found: {simir}")
    elf = Path(args.elf).resolve()
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    pool = _grid_candidates()
    known = {candidate["name"] for candidate in pool}
    evaluated: dict[str, dict] = {}
    rounds = []
    candidates_by_hash = {sha256_value(candidate): candidate for candidate in pool}
    for round_index in range(args.rounds):
        if round_index == 0:
            batch = pool
        else:
            neighbors = _neighbor_candidates(list(evaluated.values()), known)
            for candidate in neighbors:
                known.add(candidate["name"])
                candidates_by_hash[sha256_value(candidate)] = candidate
            batch = neighbors
        if not batch:
            break
        score = surrogate_score(batch, features_doc, weights, weights_sha, sha256_value(features_doc))
        ranked = score["entries"]
        selected_hashes = [entry["candidate_hash"] for entry in ranked[: args.top_k]]
        if round_index == 0:
            base_hash = sha256_value(pool[0])
            if base_hash not in selected_hashes:
                selected_hashes.append(base_hash)
        selected = [
            candidates_by_hash[candidate_hash]
            for candidate_hash in selected_hashes
            if candidate_hash not in evaluated
        ]
        with ThreadPoolExecutor(max_workers=max(1, args.jobs)) as executor:
            results = list(
                executor.map(
                    lambda candidate: evaluate_candidate(
                        simir, elf, args.max_steps, candidate, args.repeats
                    ),
                    selected,
                )
            )
        for candidate, row in zip(selected, results):
            row["_candidate"] = candidate
            evaluated[row["candidate_hash"]] = row
        rounds.append(
            {
                "round": round_index,
                "surrogate": [
                    {"candidate": entry["candidate"], "rank_score": entry["rank_score"]}
                    for entry in ranked
                ],
                "evaluated": [row["row_id"] for row in results],
            }
        )
        if not args.rounds > round_index + 1:
            break
    measured_rows = []
    mapping = {}
    for row in sorted(evaluated.values(), key=lambda item: (item["candidate"], item["row_id"])):
        clean = {key: value for key, value in row.items() if key != "_candidate"}
        measured_rows.append(clean)
        mapping[clean["candidate_hash"]] = clean["row_id"]
    base_row = next(
        (row for row in measured_rows if row["candidate_hash"] == sha256_value(pool[0])), None
    )
    cost = {}
    for candidate_hash, candidate in candidates_by_hash.items():
        cache_cost = 0
        for level in (candidate.get("cache") or {}).get("levels", []):
            cache_cost += min(64, level["mshrs"] * level["tgts_per_mshr"]) if level["mshrs"] else 0
            cache_cost += level["prefetch"]["degree"] * 4
        queue_cost = 0
        if candidate.get("queue"):
            queue_cost = candidate["queue"]["rob_depth"] * candidate["queue"]["issue_width"]
        cost[candidate_hash] = cache_cost + queue_cost
    pareto = []
    for row in measured_rows:
        dominated = False
        for other in measured_rows:
            if other is row:
                continue
            if (
                other["metrics"]["cycles"] <= row["metrics"]["cycles"]
                and cost[other["candidate_hash"]] <= cost[row["candidate_hash"]]
                and (
                    other["metrics"]["cycles"] < row["metrics"]["cycles"]
                    or cost[other["candidate_hash"]] < cost[row["candidate_hash"]]
                )
            ):
                dominated = True
                break
        if not dominated:
            pareto.append(
                {
                    "candidate": row["candidate"],
                    "candidate_hash": row["candidate_hash"],
                    "cycles": row["metrics"]["cycles"],
                    "config_cost": cost[row["candidate_hash"]],
                }
            )
    archive = {
        "schema": ARCHIVE_SCHEMA,
        "scorer_version": SCORER_VERSION,
        "weights_sha256": weights_sha,
        "features_sha256": sha256_value(features_doc),
        "rounds": rounds,
        "measured_rows": measured_rows,
        "mapping": mapping,
        "pareto": pareto,
        "base_row_id": base_row["row_id"] if base_row else None,
        "runtime_inference": False,
        "provenance": {
            "dataset_sha256": features_doc.get("dataset_sha256"),
            "simir_version": measured_rows[0]["simir_version"] if measured_rows else None,
            "elf_sha256": measured_rows[0]["elf_sha256"] if measured_rows else None,
            "max_steps": args.max_steps,
        },
        "note": "Only measured exact-replay rows are candidates for admission; surrogate entries are ranking aids.",
    }
    write_json(out_dir / "archive.json", archive)
    write_json(out_dir / "pareto.json", {"schema": "simir-dse-pareto-v1", "pareto": pareto})
    print(
        f"[dse] search OK rounds={len(rounds)} evaluated={len(measured_rows)} "
        f"pareto={len(pareto)} base_row={archive['base_row_id'][:16] if archive['base_row_id'] else '-'}"
    )
    return 0


def cmd_grid(args) -> int:
    doc = {"schema": CANDIDATES_SCHEMA, "candidates": _grid_candidates()}
    write_json(Path(args.out), doc)
    print(f"[dse] grid OK candidates={len(doc['candidates'])}")
    return 0


def cmd_admit(args) -> int:
    if args.candidate:
        candidate = load_json(Path(args.candidate))
    else:
        doc = load_json(Path(args.candidates_file))
        if doc.get("schema") != CANDIDATES_SCHEMA:
            raise DseError(f"candidates schema must be {CANDIDATES_SCHEMA}")
        matches = [item for item in doc.get("candidates", []) if item.get("name") == args.name]
        if len(matches) != 1:
            raise DseError(f"candidate {args.name!r} not found exactly once")
        candidate = matches[0]
    validate_candidate(candidate)
    _candidate_to_flags(candidate)
    candidate_hash = sha256_value(candidate)
    archive = load_json(Path(args.archive))
    if archive.get("schema") != ARCHIVE_SCHEMA:
        raise DseError("archive schema mismatch")
    measured = archive.get("mapping", {}).get(candidate_hash)
    row = next(
        (item for item in archive.get("measured_rows", []) if item.get("row_id") == measured),
        None,
    )
    if row is None or row.get("exact_replay") is not True:
        raise DseError(f"candidate {candidate['name']} has no exact-replay measured row")
    record = {
        "schema": ADMISSION_SCHEMA,
        "candidate": candidate["name"],
        "candidate_hash": candidate_hash,
        "row_id": row["row_id"],
        "measured_cycles": row["metrics"]["cycles"],
        "measured_ipc": row["metrics"]["ipc"],
        "elf_sha256": row["elf_sha256"],
        "max_steps": row["max_steps"],
        "simir_version": row["simir_version"],
        "flags": row["flags"],
        "archive_sha256": sha256_file(Path(args.archive)),
        "exact_replay": True,
        "runtime_inference": False,
        "note": "Admitted from deterministic exact replay only; surrogate predictions never admit a candidate.",
    }
    write_json(Path(args.out), record)
    print(
        f"[dse] admit OK candidate={candidate['name']} row={row['row_id'][:16]} "
        f"cycles={row['metrics']['cycles']}"
    )
    return 0


def cmd_plugin(args) -> int:
    plugin = args.plugin or os.environ.get("SIM_AI_PLUGIN")
    resolved = None
    if plugin:
        candidate_path = plugin if os.path.sep in plugin else shutil.which(plugin)
        if candidate_path and os.access(candidate_path, os.X_OK):
            resolved = str(Path(candidate_path).resolve())
    if resolved is None:
        print("[dse] plugin SKIP: no executable SIM_AI_PLUGIN (or --plugin) provided")
        return 0
    request = {
        "schema": PLUGIN_REQUEST_SCHEMA,
        "features": load_json(Path(args.features)),
        "weights": load_json(Path(args.weights)),
        "seed": args.seed,
        "runtime_inference": False,
    }
    with tempfile.TemporaryDirectory() as tmp:
        request_path = Path(tmp) / "request.json"
        proposal_path = Path(tmp) / "proposal.json"
        write_json(request_path, request)
        proc = subprocess.run(
            [resolved, "propose", "--in", str(request_path), "--out", str(proposal_path)],
            text=True,
            capture_output=True,
        )
        if proc.returncode != 0 or not proposal_path.is_file():
            raise DseError(f"plugin failed rc={proc.returncode}: {proc.stderr.strip()[:200]}")
        proposal = load_json(proposal_path)
        if (
            proposal.get("schema") != PLUGIN_PROPOSAL_SCHEMA
            or proposal.get("runtime_inference") is not False
        ):
            raise DseError("plugin proposal schema or runtime_inference flag is invalid")
        candidates = proposal.get("candidates")
        if not isinstance(candidates, list):
            raise DseError("plugin proposal candidates must be a list")
        for candidate in candidates:
            validate_candidate(candidate)
    result = {
        "schema": PLUGIN_RESULT_SCHEMA,
        "plugin_sha256": sha256_file(Path(resolved)),
        "request_sha256": sha256_value(request),
        "candidates": candidates,
        "runtime_inference": False,
        "note": "External plugin proposal only; candidates still require exact replay and admission.",
    }
    write_json(Path(args.out), result)
    print(f"[dse] plugin OK candidates={len(candidates)} plugin={Path(resolved).name}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="dse.py", description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    features = sub.add_parser("features")
    features.add_argument("--dataset", required=True)
    features.add_argument("--opgraph", default=None)
    features.add_argument("--row-id", default=None)
    features.add_argument("--out", required=True)
    features.set_defaults(func=cmd_features)
    score = sub.add_parser("score")
    score.add_argument("--features", required=True)
    score.add_argument("--candidates", required=True)
    score.add_argument("--weights", required=True)
    score.add_argument("--out", required=True)
    score.set_defaults(func=cmd_score)
    replay = sub.add_parser("replay")
    replay.add_argument("--features", required=True)
    replay.add_argument("--candidates", required=True)
    replay.add_argument("--weights", required=True)
    replay.add_argument("--score", required=True)
    replay.set_defaults(func=cmd_replay)
    search = sub.add_parser("search")
    search.add_argument("--features", required=True)
    search.add_argument("--weights", required=True)
    search.add_argument("--elf", required=True)
    search.add_argument("--simir", default="target/release/simir")
    search.add_argument("--max-steps", type=int, default=200000)
    search.add_argument("--top-k", type=int, default=4)
    search.add_argument("--rounds", type=int, default=2)
    search.add_argument("--repeats", type=int, default=1)
    search.add_argument("--jobs", type=int, default=8)
    search.add_argument("--out", required=True)
    search.set_defaults(func=cmd_search)
    grid = sub.add_parser("grid")
    grid.add_argument("--out", required=True)
    grid.set_defaults(func=cmd_grid)
    admit = sub.add_parser("admit")
    admit.add_argument("--candidate", default=None)
    admit.add_argument("--candidates-file", default=None)
    admit.add_argument("--name", default=None)
    admit.add_argument("--archive", required=True)
    admit.add_argument("--out", required=True)
    admit.set_defaults(func=cmd_admit)
    plugin = sub.add_parser("plugin")
    plugin.add_argument("--plugin", default=None)
    plugin.add_argument("--features", required=True)
    plugin.add_argument("--weights", required=True)
    plugin.add_argument("--seed", type=int, default=0)
    plugin.add_argument("--out", required=True)
    plugin.set_defaults(func=cmd_plugin)
    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except (DseError, calibration.CalibrationError, opgraph.AdapterError) as error:
        print(f"[dse] FAIL: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
