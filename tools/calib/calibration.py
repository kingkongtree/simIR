#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Offline calibration dataset, deterministic scorer, and static provenance (stdlib only).

The tool exchanges JSON files with the repository; it is never linked into simir and
never runs in the guest or timing path. Subcommands:

  build   consume pinned GEM5 harness reports and write deterministic JSONL dataset rows
          plus a static provenance record keyed by trace/config hashes
  score   score a dataset against pinned weights with exact rational arithmetic and write a
          score record carrying dataset/weights hashes, scorer version, and seed
  replay  recompute a score record from its dataset and weights and fail closed unless the
          replayed score document is bit-identical

Raw datasets, weights, and score captures stay under gitignored evidence or external state;
the committed record carries only the schema, commands, and pinned hashes/scores.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import sys
from fractions import Fraction
from pathlib import Path

DATASET_ROW_SCHEMA = "simir-calibration-row-v1"
DATASET_PROVENANCE_SCHEMA = "simir-calibration-provenance-v1"
WEIGHTS_SCHEMA = "simir-calibration-weights-v1"
SCORE_SCHEMA = "simir-calibration-score-v1"
SCORER_VERSION = "calib-scorer-v1"
SUPPORTED_TERMS = ("cycles", "ipc", "miss_l1i", "miss_l1d", "miss_l2")
CACHE_LEVELS = ("l1i", "l1d", "l2")


class CalibrationError(Exception):
    """Fail-closed schema, input, or replay error."""


def canonical_json(value) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"))


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_text(text: str) -> str:
    return sha256_bytes(text.encode("utf-8"))


def load_json(path: Path) -> dict:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except OSError as error:
        raise CalibrationError(f"cannot read {path}: {error}") from error
    except json.JSONDecodeError as error:
        raise CalibrationError(f"invalid JSON in {path}: {error}") from error
    if not isinstance(value, dict):
        raise CalibrationError(f"{path}: expected a JSON object")
    return value


def _ratio(numerator, denominator):
    if numerator is None or denominator in (None, 0):
        return None
    return numerator / denominator


def _simir_cache_level(stats: dict | None) -> dict:
    if not isinstance(stats, dict):
        return {
            "accesses": None,
            "hits": None,
            "misses": None,
            "evictions": None,
            "writebacks": None,
            "average_latency": None,
            "hit_rate": None,
            "miss_rate": None,
        }
    accesses = stats.get("accesses")
    misses = stats.get("misses")
    hits = stats.get("hits")
    return {
        "accesses": accesses,
        "hits": hits,
        "misses": misses,
        "evictions": stats.get("evictions"),
        "writebacks": stats.get("writebacks"),
        "average_latency": None,
        "hit_rate": _ratio(hits, accesses),
        "miss_rate": _ratio(misses, accesses),
    }


def _gem5_cache_level(accesses, misses) -> dict:
    return {
        "accesses": accesses,
        "hits": None if accesses is None or misses is None else accesses - misses,
        "misses": misses,
        "evictions": None,
        "writebacks": None,
        "average_latency": None,
        "hit_rate": None if accesses in (None, 0) else 1.0 - misses / accesses,
        "miss_rate": _ratio(misses, accesses),
    }


def _optional_number(value, label: str):
    if value is None:
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise CalibrationError(f"{label} must be a number or null")
    return value


def row_from_report(report: dict, source_sha: str) -> dict:
    """Convert one pinned GEM5 harness report into a deterministic dataset row."""
    provenance = report.get("provenance")
    simir = report.get("simir")
    gem5 = report.get("gem5")
    comparison = report.get("comparison")
    if not all(isinstance(part, dict) for part in (provenance, simir, gem5, comparison)):
        raise CalibrationError("GEM5 report is missing provenance/simir/gem5/comparison")
    required_provenance = (
        "elf_sha256",
        "trace_sha256",
        "replay_sha256",
        "gem5_pinned_config_sha256",
        "gem5_version",
        "simir_version",
    )
    for key in required_provenance:
        if not isinstance(provenance.get(key), str) or not provenance[key]:
            raise CalibrationError(f"GEM5 report provenance.{key} is missing or empty")
    if "cycles" not in simir or "cycles" not in gem5:
        raise CalibrationError("GEM5 report rows are missing cycles")
    workload_key = provenance["trace_sha256"]
    config_record = {
        "gem5_pinned_config_sha256": provenance["gem5_pinned_config_sha256"],
        "gem5_version": provenance["gem5_version"],
        "max_insts": provenance.get("max_insts"),
        "max_steps": provenance.get("max_steps"),
        "simir_version": provenance["simir_version"],
    }
    if "cpu_preset" in provenance:
        config_record["cpu_preset"] = provenance["cpu_preset"]
    config_hash = sha256_text(canonical_json(config_record))
    row_id = f"{workload_key}:{config_hash[:16]}"

    simir_cache = simir.get("cache") or {}
    total = simir_cache.get("total") if isinstance(simir_cache.get("total"), dict) else {}
    simir_row = {
        "cycles": simir.get("cycles"),
        "instructions": simir.get("instructions"),
        "traps": simir.get("traps"),
        "ipc": simir.get("ipc"),
        "cpi": simir.get("cpi"),
        "stalls": simir.get("stalls") if isinstance(simir.get("stalls"), dict) else {},
        "cache": {
            level: _simir_cache_level(simir_cache.get(level))
            for level in CACHE_LEVELS
        },
        "cache_total": {
            "accesses": total.get("accesses"),
            "latency_cycles": total.get("latency_cycles"),
            "average_latency": total.get("average_latency"),
        },
    }
    gem5_row = {
        "cycles": gem5.get("cycles"),
        "instructions": gem5.get("instructions"),
        "ipc": gem5.get("ipc"),
        "ticks": gem5.get("ticks"),
        "cache": {
            level: _gem5_cache_level(
                _optional_number(gem5.get(f"{level}_accesses"), f"gem5.{level}_accesses"),
                _optional_number(gem5.get(f"{level}_misses"), f"gem5.{level}_misses"),
            )
            for level in CACHE_LEVELS
        },
    }
    simir_cycles = simir_row["cycles"]
    gem5_cycles = gem5_row["cycles"]
    simir_ipc = simir_row["ipc"]
    gem5_ipc = gem5_row["ipc"]
    if gem5_ipc is None and gem5_row["instructions"] and gem5_cycles:
        gem5_ipc = gem5_row["instructions"] / gem5_cycles
    deltas = {
        "cycles": None
        if simir_cycles is None or gem5_cycles is None
        else gem5_cycles - simir_cycles,
        "cycles_pct": None
        if simir_cycles in (None, 0) or gem5_cycles is None
        else round((gem5_cycles - simir_cycles) / simir_cycles * 100.0, 6),
        "instructions": None
        if simir_row["instructions"] is None or gem5_row["instructions"] is None
        else gem5_row["instructions"] - simir_row["instructions"],
        "ipc": None if simir_ipc is None or gem5_ipc is None else round(gem5_ipc - simir_ipc, 9),
        "ipc_pct": None
        if simir_ipc in (None, 0) or gem5_ipc is None
        else round((gem5_ipc - simir_ipc) / simir_ipc * 100.0, 6),
        "cache_misses": {
            level: None
            if simir_row["cache"][level]["misses"] is None
            or gem5_row["cache"][level]["misses"] is None
            else gem5_row["cache"][level]["misses"] - simir_row["cache"][level]["misses"]
            for level in CACHE_LEVELS
        },
    }
    tools = {
        "simir_version": provenance["simir_version"],
        "gem5_version": provenance["gem5_version"],
        "gem5_pinned_config_sha256": provenance["gem5_pinned_config_sha256"],
        "report_sha256": source_sha,
    }
    if "cpu_preset" in provenance:
        tools["cpu_preset"] = provenance["cpu_preset"]
    return {
        "schema": DATASET_ROW_SCHEMA,
        "row_id": row_id,
        "workload_key": workload_key,
        "config_hash": config_hash,
        "traces": {
            "elf_sha256": provenance["elf_sha256"],
            "trace_sha256": provenance["trace_sha256"],
            "replay_sha256": provenance["replay_sha256"],
        },
        "tools": tools,
        "capture": {
            "max_steps": provenance.get("max_steps"),
            "max_insts": provenance.get("max_insts"),
            "host": provenance.get("host") or {},
        },
        "simir": simir_row,
        "gem5": gem5_row,
        "deltas": deltas,
        "comparison_instructions_match": comparison.get("instructions_match"),
        "runtime_inference": False,
    }


def build_dataset(reports: list[Path]) -> tuple[str, dict]:
    rows = []
    inputs = []
    for path in reports:
        raw = path.read_bytes()
        report = load_json(path)
        rows.append(row_from_report(report, sha256_bytes(raw)))
        inputs.append({"role": "gem5-report", "sha256": sha256_bytes(raw)})
    rows.sort(key=lambda row: (row["row_id"], row["config_hash"]))
    seen = set()
    for row in rows:
        if row["row_id"] in seen:
            raise CalibrationError(f"duplicate dataset row id: {row['row_id']}")
        seen.add(row["row_id"])
    text = "".join(canonical_json(row) + "\n" for row in rows)
    provenance = {
        "schema": DATASET_PROVENANCE_SCHEMA,
        "dataset_sha256": sha256_text(text),
        "rows": len(rows),
        "row_ids": [row["row_id"] for row in rows],
        "inputs": sorted(inputs, key=lambda item: item["sha256"]),
        "runtime_inference": False,
        "note": "Static offline provenance; no runtime inference or in-guest use (ADR 0026/0043).",
    }
    return text, provenance


def load_dataset(path: Path) -> list[dict]:
    rows = []
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as error:
        raise CalibrationError(f"cannot read {path}: {error}") from error
    for number, line in enumerate(text.splitlines(), start=1):
        if not line.strip():
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError as error:
            raise CalibrationError(f"{path}:{number}: invalid JSON: {error}") from error
        if not isinstance(row, dict) or row.get("schema") != DATASET_ROW_SCHEMA:
            raise CalibrationError(f"{path}:{number}: unexpected dataset row schema")
        rows.append(row)
    if not rows:
        raise CalibrationError(f"{path}: dataset has no rows")
    return rows


def validate_weights(raw: bytes) -> tuple[dict, str]:
    try:
        weights = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise CalibrationError(f"invalid weights JSON: {error}") from error
    if not isinstance(weights, dict) or weights.get("schema") != WEIGHTS_SCHEMA:
        raise CalibrationError("weights schema must be simir-calibration-weights-v1")
    if weights.get("scorer_version") != SCORER_VERSION:
        raise CalibrationError(f"weights scorer_version must be {SCORER_VERSION}")
    seed = weights.get("seed")
    if isinstance(seed, bool) or not isinstance(seed, int) or seed < 0:
        raise CalibrationError("weights seed must be a non-negative integer")
    table = weights.get("weights")
    if not isinstance(table, dict) or not table:
        raise CalibrationError("weights.weights must be a non-empty object")
    unknown = set(table) - set(SUPPORTED_TERMS)
    if unknown:
        raise CalibrationError(f"unsupported weight term(s): {sorted(unknown)}")
    parsed = {}
    for name, value in sorted(table.items()):
        if isinstance(value, bool) or not isinstance(value, (int, float)) or value < 0:
            raise CalibrationError(f"weight {name} must be a non-negative number")
        parsed[name] = Fraction(str(value))
    if all(value == 0 for value in parsed.values()):
        raise CalibrationError("at least one weight must be positive")
    return {"weights": parsed, "seed": seed}, sha256_bytes(raw)


def _term_values(row: dict) -> dict:
    simir = row.get("simir") or {}
    gem5 = row.get("gem5") or {}
    terms = {}
    simir_cycles, gem5_cycles = simir.get("cycles"), gem5.get("cycles")
    if simir_cycles and gem5_cycles is not None:
        terms["cycles"] = abs(Fraction(str(gem5_cycles - simir_cycles)) / Fraction(str(simir_cycles)))
    simir_ipc, gem5_ipc = simir.get("ipc"), gem5.get("ipc")
    if simir_ipc:
        if gem5_ipc is None and gem5.get("instructions") and gem5_cycles:
            gem5_ipc = gem5["instructions"] / gem5_cycles
        if gem5_ipc is not None:
            terms["ipc"] = abs(Fraction(str(gem5_ipc)) - Fraction(str(simir_ipc))) / Fraction(
                str(simir_ipc)
            )
    for level in CACHE_LEVELS:
        simir_rate = ((simir.get("cache") or {}).get(level) or {}).get("miss_rate")
        gem5_rate = ((gem5.get("cache") or {}).get(level) or {}).get("miss_rate")
        if simir_rate is not None and gem5_rate is not None:
            terms[f"miss_{level}"] = abs(Fraction(str(simir_rate)) - Fraction(str(gem5_rate)))
    return terms


def fraction_text(value: Fraction) -> str:
    return f"{value.numerator}/{value.denominator}"


def fixed(value: Fraction) -> float:
    return round(float(value), 6)


def score_dataset(rows: list[dict], weights: dict, weights_sha: str, dataset_sha: str, seed: int) -> dict:
    table = weights["weights"]
    row_records = []
    row_scores = []
    for row in rows:
        terms = _term_values(row)
        available = {name: value for name, value in terms.items() if name in table and table[name] != 0}
        if not available:
            raise CalibrationError(f"row {row.get('row_id')}: no weighted terms are scoreable")
        total_weight = sum(table[name] for name in available)
        weighted = sum(table[name] * value for name, value in available.items())
        row_score = weighted / total_weight
        row_records.append(
            {
                "row_id": row.get("row_id"),
                "terms": {name: fraction_text(value) for name, value in sorted(available.items())},
                "row_score": fraction_text(row_score),
                "row_score_float": fixed(row_score),
            }
        )
        row_scores.append(row_score)
    overall = sum(row_scores) / len(row_scores)
    return {
        "schema": SCORE_SCHEMA,
        "scorer_version": SCORER_VERSION,
        "seed": seed,
        "dataset_sha256": dataset_sha,
        "weights_sha256": weights_sha,
        "score": fixed(overall),
        "score_exact": fraction_text(overall),
        "rows": row_records,
        "runtime_inference": False,
        "note": "Ranking/calibration score only; never an evidence row, gate, or timing claim.",
    }


def _score_inputs(dataset_path: Path, weights_path: Path):
    rows = load_dataset(dataset_path)
    raw_dataset = dataset_path.read_bytes()
    weights, weights_sha = validate_weights(weights_path.read_bytes())
    score = score_dataset(
        rows,
        weights,
        weights_sha,
        sha256_bytes(raw_dataset),
        weights["seed"],
    )
    return score


def write_json(path: Path, value: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def cmd_build(args: argparse.Namespace) -> int:
    text, provenance = build_dataset([Path(path) for path in args.report])
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(text, encoding="utf-8")
    if args.provenance:
        write_json(Path(args.provenance), provenance)
    print(
        f"[calib] build OK rows={provenance['rows']} dataset_sha256={provenance['dataset_sha256'][:16]}"
    )
    return 0


def cmd_score(args: argparse.Namespace) -> int:
    score = _score_inputs(Path(args.dataset), Path(args.weights))
    write_json(Path(args.out), score)
    print(
        f"[calib] score OK score={score['score']} rows={len(score['rows'])} "
        f"weights_sha256={score['weights_sha256'][:16]}"
    )
    return 0


def cmd_replay(args: argparse.Namespace) -> int:
    recorded = load_json(Path(args.score))
    if recorded.get("schema") != SCORE_SCHEMA:
        raise CalibrationError("score record schema mismatch")
    replayed = _score_inputs(Path(args.dataset), Path(args.weights))
    if canonical_json(replayed) != canonical_json(recorded):
        raise CalibrationError("replayed score document differs from the recorded score")
    print(f"[calib] replay OK identical score={replayed['score']} seed={replayed['seed']}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="calibration.py", description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    build = sub.add_parser("build", help="build a deterministic dataset from GEM5 reports")
    build.add_argument("--report", action="append", required=True, help="gem5 harness report.json")
    build.add_argument("--out", required=True, help="output JSONL dataset")
    build.add_argument("--provenance", default=None, help="static provenance JSON path")
    build.set_defaults(func=cmd_build)
    score = sub.add_parser("score", help="score a dataset with pinned weights")
    score.add_argument("--dataset", required=True)
    score.add_argument("--weights", required=True)
    score.add_argument("--out", required=True)
    score.set_defaults(func=cmd_score)
    replay = sub.add_parser("replay", help="replay a recorded score and require identity")
    replay.add_argument("--dataset", required=True)
    replay.add_argument("--weights", required=True)
    replay.add_argument("--score", required=True)
    replay.set_defaults(func=cmd_replay)
    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except CalibrationError as error:
        print(f"[calib] FAIL: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
