#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Performance baseline capture, report, and drift comparison (stdlib only).

The tool reads the existing `PERF_ROW`, `PERF_SCALE`, `TIMING_ROW`, `PERF_BOOT`, and
`PERF_MARKER` test output, records build/profile/board/host identity, bounds host noise
across repetitions, renders Markdown and JSON summaries, and compares a candidate capture
with a frozen baseline. Every performance run must also refresh workload coverage and
update docs/ISA.md §8 and docs/ISSUES.md; `docs/performance/generate-baseline.sh` performs
the capture and coverage sync together.
"""
from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shlex
import statistics
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

SCHEMA_VERSION = 1
DEFAULT_NOISE_BOUND_PCT = 5.0
DEFAULT_REGRESSION_PCT = 10.0
DEFAULT_SUITES = ["derived", "kpi", "scale", "timing", "semantic"]
ALL_SUITES = ["derived", "kpi", "scale", "timing", "semantic", "fast", "direct", "direct_baseline"]

SUITE_SPECS = {
    "derived": {"test": "perf", "filter": "linux_gate_rows_are_derived_from_recorded_counters", "ignored": False, "tier": "default"},
    "kpi": {"test": "perf", "filter": "simulator_cost_kpis", "ignored": True, "tier": "default"},
    "scale": {"test": "perf", "filter": "smp_hart_count_scaling", "ignored": True, "tier": "default"},
    "timing": {"test": "timing", "filter": "timing_benchmarks_show_expected_model_effects", "ignored": False, "tier": "default"},
    "semantic": {"test": "perf", "filter": "semantic_tier_kpis", "ignored": True, "tier": "semantic"},
    "fast": {"test": "perf", "filter": "l3_fast_tier_kpis", "ignored": True, "tier": "fast"},
    "direct": {"test": "perf", "filter": "direct_memory_kpis", "ignored": True, "tier": "semantic"},
    "direct_baseline": {"test": "perf", "filter": "direct_memory_baseline_kpis", "ignored": True, "tier": "default"},
}

PERF_DETERMINISTIC_FIELDS = ("steps", "traps", "insts", "sim_ms", "step_factor")
PERF_HOST_FIELDS = ("wall_ms", "ns_per_step", "rtf", "mips", "mips_per_hart")
SCALE_DETERMINISTIC_FIELDS = ("insts_ratio", "steps_ratio", "tlb_speedup")
SCALE_HOST_FIELDS = ("wall_ratio", "mips_ratio", "rtf_ratio")
MARKER_RE = re.compile(r"^PERF_MARKER harts=(\d+) phase=(\S+) steps=(\d+) traps=(\d+) marker=(.*)$")


def _env_shell(root: Path, args: list[str], cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
    script = f"source {shlex.quote(str(root / 'scripts' / 'env.sh'))} && " + shlex.join(args)
    return subprocess.run(["bash", "-c", script], cwd=cwd or root, text=True, capture_output=True)


def _target_dir(root: Path) -> Path:
    env = os.environ.get("CARGO_TARGET_DIR")
    if env:
        path = Path(env)
        return path if path.is_absolute() else (root / path)
    return root / "target"


def parse_build_identity(version_line: str) -> dict[str, str]:
    match = re.match(
        r"^simir (\S+) profile=(\S+) artifact=([0-9a-f]+) source=([0-9a-f]+)$",
        version_line.strip(),
    )
    if not match:
        raise ValueError(f"unrecognized simir --version line: {version_line!r}")
    version, profile, artifact, source = match.groups()
    return {"version": version, "profile": profile, "artifact": artifact, "source": source}


def toolchain_info(root: Path) -> str:
    script = 'rustc --version; "${SIM_CC:-clang}" --version | head -1'
    result = _env_shell(root, ["bash", "-c", script])
    lines = [line.strip() for line in result.stdout.splitlines() if line.strip()]
    return " | ".join(lines) if lines else "unknown"


def host_info(root: Path) -> dict:
    cpu_model = None
    freq_mhz = None
    try:
        for line in Path("/proc/cpuinfo").read_text(encoding="utf-8").splitlines():
            if cpu_model is None and line.startswith("model name"):
                cpu_model = line.split(":", 1)[1].strip()
            if freq_mhz is None and line.startswith("cpu MHz"):
                try:
                    freq_mhz = float(line.split(":", 1)[1].strip())
                except ValueError:
                    pass
    except OSError:
        pass
    os_name = None
    try:
        for line in Path("/etc/os-release").read_text(encoding="utf-8").splitlines():
            if line.startswith("PRETTY_NAME="):
                os_name = line.split("=", 1)[1].strip().strip('"')
                break
    except OSError:
        pass
    load = [round(value, 2) for value in os.getloadavg()] if hasattr(os, "getloadavg") else []
    return {
        "cpu_model": cpu_model or platform.processor() or "unknown",
        "logical_cpus": os.cpu_count() or 0,
        "os": os_name or platform.platform(),
        "kernel": platform.release(),
        "load_average": load,
        "freq_mhz": round(freq_mhz, 1) if freq_mhz is not None else None,
        "toolchain": toolchain_info(root),
    }


def _parse_fields(line: str) -> dict[str, str]:
    fields: dict[str, str] = {}
    for token in line.split()[1:]:
        if "=" in token:
            key, value = token.split("=", 1)
            fields[key] = value
    return fields


def normalize_row(prefix: str, fields: dict[str, str], suite: str, raw: str, tier: str = "default") -> dict:
    if prefix in ("PERF_ROW", "PERF_BOOT"):
        metrics = {
            "steps": int(fields["steps"]),
            "traps": int(fields["traps"]),
            "insts": int(fields["insts"]),
            "sim_ms": float(fields["sim_ms"]),
            "wall_ms": float(fields["wall_ms"]),
            "ns_per_dispatch": float(fields["ns_per_step"]),
            "rtf": float(fields["rtf"]),
            "mips": float(fields["mips"]),
            "mips_per_hart": float(fields["mips_per_hart"]),
            "step_factor": float(fields["step_factor"]),
        }
        return {
            "kind": prefix,
            "suite": suite,
            "workload": fields["kind"],
            "harts": int(fields["harts"]),
            "board": "virt-1g" if prefix == "PERF_BOOT" else "virt",
            "profile": "base",
            "tier": tier,
            "fields": fields,
            "metrics": metrics,
            "deterministic": {key: fields[key] for key in PERF_DETERMINISTIC_FIELDS if key in fields},
            "host_metrics": {key: fields[key] for key in PERF_HOST_FIELDS if key in fields},
            "raw": raw,
        }
    if prefix == "PERF_SCALE":
        metrics = {
            key: float(fields[key])
            for key in ("insts_ratio", "steps_ratio", "wall_ratio", "mips_ratio", "rtf_ratio", "tlb_speedup")
            if key in fields
        }
        return {
            "kind": prefix,
            "suite": suite,
            "workload": fields["workload"],
            "harts": fields["harts"],
            "board": "virt",
            "profile": "base",
            "tier": tier,
            "fields": fields,
            "metrics": metrics,
            "deterministic": {key: fields[key] for key in SCALE_DETERMINISTIC_FIELDS if key in fields},
            "host_metrics": {key: fields[key] for key in SCALE_HOST_FIELDS if key in fields},
            "raw": raw,
        }
    guest = fields["guest"]
    config = fields["config"]
    metrics: dict[str, int | float] = {}
    for key, value in fields.items():
        if key in ("guest", "config"):
            continue
        metrics[key] = float(value) if key == "ipc" else int(value)
    return {
        "kind": prefix,
        "suite": suite,
        "workload": f"{guest}/{config}",
        "guest": guest,
        "config": config,
        "harts": 1,
        "board": "virt",
        "profile": "base",
        "tier": tier,
        "fields": fields,
        "metrics": metrics,
        "deterministic": dict(fields),
        "host_metrics": {},
        "raw": raw,
    }


def parse_log(text: str, suite: str, tier: str = "default") -> tuple[list[dict], list[dict]]:
    rows: list[dict] = []
    markers: list[dict] = []
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        prefix = line.split(None, 1)[0]
        if prefix == "PERF_MARKER":
            match = MARKER_RE.match(line)
            if match:
                harts, phase, steps, traps, marker = match.groups()
                markers.append(
                    {
                        "kind": "PERF_MARKER",
                        "suite": suite,
                        "harts": int(harts),
                        "phase": phase,
                        "steps": int(steps),
                        "traps": int(traps),
                        "marker": marker,
                        "raw": line,
                    }
                )
            continue
        if prefix not in ("PERF_ROW", "PERF_SCALE", "TIMING_ROW", "PERF_BOOT"):
            continue
        fields = _parse_fields(line)
        if not fields:
            continue
        rows.append(normalize_row(prefix, fields, suite, line, tier))
    return rows, markers


def row_key(row: dict) -> tuple[str, ...]:
    tier = row.get("tier", "default")
    if row["kind"] == "TIMING_ROW":
        return (row["kind"], row["guest"], row["config"], tier)
    if row["kind"] in ("PERF_ROW", "PERF_BOOT"):
        return (row["kind"], row["workload"], str(row["harts"]), str(row["fields"]["steps"]), tier)
    return (row["kind"], row["workload"], str(row["harts"]), tier)


def compute_noise(rows: list[dict], bound_pct: float) -> dict:
    groups: dict[tuple[str, ...], list[dict]] = {}
    for row in rows:
        groups.setdefault(row_key(row), []).append(row)
    report_groups = []
    within_bound = True
    for key in sorted(groups, key=str):
        items = groups[key]
        first_det = items[0]["deterministic"]
        for item in items[1:]:
            if item["deterministic"] != first_det:
                raise ValueError(
                    f"deterministic row mismatch for {key}: {first_det} vs {item['deterministic']}"
                )
        host_keys = sorted(items[0]["host_metrics"])
        if len(items) < 2 or not host_keys:
            report_groups.append(
                {
                    "key": list(key),
                    "reps": len(items),
                    "max_delta_pct": None,
                    "within_bound": True,
                    "metrics": {},
                }
            )
            continue
        metric_report = {}
        max_pct = 0.0
        for metric in host_keys:
            values = [float(item["host_metrics"][metric]) for item in items]
            median = statistics.median(values)
            delta = max(values) - min(values)
            pct = (delta / abs(median) * 100.0) if median != 0 else 0.0
            metric_report[metric] = {
                "min": min(values),
                "max": max(values),
                "median": median,
                "delta": delta,
                "delta_pct": round(pct, 3),
            }
            max_pct = max(max_pct, pct)
        ok = max_pct <= bound_pct
        within_bound = within_bound and ok
        report_groups.append(
            {
                "key": list(key),
                "reps": len(items),
                "max_delta_pct": round(max_pct, 3),
                "within_bound": ok,
                "metrics": metric_report,
            }
        )
    return {"bound_pct": bound_pct, "within_bound": within_bound, "groups": report_groups}


def parse_suites(value: str) -> list[str]:
    names = [part.strip() for part in value.split(",") if part.strip()]
    if not names:
        raise ValueError("at least one suite is required")
    if names == ["all"]:
        return list(ALL_SUITES)
    for name in names:
        if name not in ALL_SUITES:
            raise ValueError(f"unknown suite: {name} (choose from {', '.join(ALL_SUITES)})")
    return names


def _suite_command(suite: str) -> list[str]:
    spec = SUITE_SPECS[suite]
    command = ["cargo", "test", "-p", "simctl", "--test", spec["test"], "--release", "--"]
    if spec["ignored"]:
        command.append("--ignored")
    command.extend(["--nocapture", spec["filter"]])
    return command


def capture(args: argparse.Namespace) -> int:
    root = Path(args.root).resolve() if args.root else Path(__file__).resolve().parents[2]
    suites = parse_suites(args.suite)
    if not args.no_build:
        build = subprocess.run(
            ["bash", str(root / "scripts" / "build.sh"), "--release"],
            cwd=root,
            text=True,
            capture_output=True,
        )
        if build.returncode != 0:
            raise RuntimeError(f"build failed: {build.stdout}{build.stderr}")
    binary = _target_dir(root) / "release" / "simir"
    version = subprocess.run([str(binary), "--version"], text=True, capture_output=True)
    if version.returncode != 0:
        raise RuntimeError(f"simir --version failed: {version.stdout}{version.stderr}")
    build_identity = parse_build_identity(version.stdout)

    all_rows: list[dict] = []
    all_markers: list[dict] = []
    captured_suites: list[str] = []
    skipped: list[dict[str, str]] = []
    for suite in suites:
        tier = SUITE_SPECS[suite]["tier"]
        for _ in range(args.reps):
            result = _env_shell(root, _suite_command(suite), root / "src" / "rust")
            if result.returncode != 0:
                raise RuntimeError(f"suite {suite} failed: {result.stdout}{result.stderr}")
            rows, markers = parse_log(result.stdout + "\n" + result.stderr, suite, tier)
            if not rows:
                raise RuntimeError(f"suite {suite} produced no captured rows")
            all_rows.extend(rows)
            all_markers.extend(markers)
        captured_suites.append(suite)

    noise = compute_noise(all_rows, args.noise_bound_pct)
    payload = {
        "schema": SCHEMA_VERSION,
        "captured_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "suites": captured_suites,
        "reps": args.reps,
        "build": build_identity,
        "tier": "default",
        "profile": "base",
        "board": "virt",
        "host": host_info(root),
        "thresholds": {
            "noise_bound_pct": args.noise_bound_pct,
            "regression_pct": DEFAULT_REGRESSION_PCT,
        },
        "noise": noise,
        "rows": all_rows,
        "markers": all_markers,
        "skipped": skipped,
    }
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(
        f"[perf] captured {len(all_rows)} rows from {','.join(captured_suites)} "
        f"into {out} (host noise bound {args.noise_bound_pct}%: "
        f"{'within' if noise['within_bound'] else 'EXCEEDED'})"
    )
    for item in skipped:
        print(f"[perf] skipped suite {item['suite']}: {item['reason']}")
    return 0 if noise["within_bound"] else 1


def rebaseline(args: argparse.Namespace) -> int:
    root = Path(args.root).resolve() if args.root else Path(__file__).resolve().parents[2]
    baseline = (
        Path(args.baseline).resolve()
        if args.baseline
        else root / "evidence" / "log" / "perf" / "baseline-capture.json"
    )
    baseline.parent.mkdir(parents=True, exist_ok=True)
    tmp = baseline.with_name(baseline.name + ".tmp")
    try:
        if args.from_capture:
            source = Path(args.from_capture).resolve()
            data = _load_capture(str(source))
            source_desc = str(source)
            if data.get("noise", {}).get("within_bound") is not True:
                raise ValueError(
                    "refusing to rebaseline: capture host noise exceeds bound "
                    f"{data.get('noise', {}).get('bound_pct')}%"
                )
            tmp.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        else:
            capture_args = argparse.Namespace(
                out=str(tmp),
                suite=args.suite,
                reps=args.reps,
                noise_bound_pct=args.noise_bound_pct,
                no_build=args.no_build,
                root=str(root),
            )
            if capture(capture_args) != 0:
                raise ValueError("refusing to rebaseline: capture host noise exceeds bound")
            data = _load_capture(str(tmp))
            source_desc = "fresh capture"
        os.replace(tmp, baseline)
    except Exception:
        tmp.unlink(missing_ok=True)
        raise
    print(
        f"[perf] rebaseline updated {baseline} from {source_desc} "
        f"({len(data.get('rows', []))} rows, suites={','.join(data.get('suites', []))})"
    )
    return 0


def _load_capture(path: str) -> dict:
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError(f"{path}: capture must be a JSON object")
    if data.get("schema") != SCHEMA_VERSION:
        raise ValueError(f"{path}: unsupported capture schema {data.get('schema')!r}")
    for field in ("build", "host", "rows"):
        if field not in data:
            raise ValueError(f"{path}: missing required field {field!r}")
    return data


def _median_metric(rows: list[dict], section: str, metric: str) -> float:
    return statistics.median(float(row[section][metric]) for row in rows)


def _group_rows(rows: list[dict]) -> dict[tuple[str, ...], list[dict]]:
    groups: dict[tuple[str, str, str], list[dict]] = {}
    for row in rows:
        groups.setdefault(row_key(row), []).append(row)
    return groups


def _format_float(value: float, digits: int) -> str:
    return f"{value:.{digits}f}"


def render_markdown(capture_data: dict) -> str:
    build = capture_data["build"]
    host = capture_data["host"]
    noise = capture_data.get("noise", {})
    lines = [
        "# Performance baseline summary",
        "",
        f"- Build: `simir {build.get('version')}` profile={build.get('profile')} "
        f"artifact={build.get('artifact')} source={build.get('source')}",
        f"- Tier: `{capture_data.get('tier')}`; profile: `{capture_data.get('profile')}`; "
        f"board: `{capture_data.get('board')}`",
        f"- Captured: {capture_data.get('captured_at')}",
        f"- Host: {host.get('cpu_model')}, {host.get('logical_cpus')} logical CPUs, "
        f"{host.get('os')}, kernel {host.get('kernel')}, load {host.get('load_average')}, "
        f"{host.get('freq_mhz')} MHz",
        f"- Toolchain: {host.get('toolchain')}",
        f"- Host noise: bound {noise.get('bound_pct')}%, within bound "
        f"{'yes' if noise.get('within_bound') else 'no'}",
        f"- Suites: {', '.join(capture_data.get('suites', []))}",
    ]
    skipped = capture_data.get("skipped", [])
    if skipped:
        lines.append("- Skipped suites: " + ", ".join(f"{item['suite']} ({item['reason']})" for item in skipped))

    rows = capture_data.get("rows", [])
    groups = _group_rows(rows)

    kpi_groups = {key: items for key, items in groups.items() if key[0] in ("PERF_ROW", "PERF_BOOT")}
    if kpi_groups:
        lines.extend(
            [
                "",
                "## Simulator cost KPIs",
                "",
                "| workload | harts | steps | insts | traps | ns/dispatch | RTF | MIPS | MIPS/hart | step factor | reps | tier |",
                "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|",
            ]
        )
        for key in sorted(kpi_groups, key=str):
            items = kpi_groups[key]
            first = items[0]
            lines.append(
                f"| {key[1]} | {key[2]} | {first['fields']['steps']} | {first['fields']['insts']} | "
                f"{first['fields']['traps']} | {_format_float(_median_metric(items, 'host_metrics', 'ns_per_step'), 1)} | "
                f"{_format_float(_median_metric(items, 'host_metrics', 'rtf'), 3)} | "
                f"{_format_float(_median_metric(items, 'host_metrics', 'mips'), 4)} | "
                f"{_format_float(_median_metric(items, 'host_metrics', 'mips_per_hart'), 4)} | "
                f"{first['fields']['step_factor']} | {len(items)} | {key[-1]} |"
            )

    scale_groups = {key: items for key, items in groups.items() if key[0] == "PERF_SCALE"}
    if scale_groups:
        lines.extend(
            [
                "",
                "## Scaling rows",
                "",
                "| workload | harts | insts ratio | steps ratio | wall ratio | MIPS ratio | RTF ratio | TLB speedup | reps | tier |",
                "|---|---|---:|---:|---:|---:|---:|---:|---:|---|",
            ]
        )
        for key in sorted(scale_groups, key=str):
            items = scale_groups[key]
            first = items[0]

            def metric_or_dash(name: str, digits: int) -> str:
                if name not in first["metrics"]:
                    return "-"
                return _format_float(_median_metric(items, "metrics", name), digits)

            lines.append(
                f"| {key[1]} | {key[2]} | {metric_or_dash('insts_ratio', 3)} | "
                f"{metric_or_dash('steps_ratio', 3)} | {metric_or_dash('wall_ratio', 3)} | "
                f"{metric_or_dash('mips_ratio', 3)} | {metric_or_dash('rtf_ratio', 3)} | "
                f"{metric_or_dash('tlb_speedup', 3)} | {len(items)} | {key[-1]} |"
            )

    timing_groups = {key: items for key, items in groups.items() if key[0] == "TIMING_ROW"}
    if timing_groups:
        lines.extend(
            [
                "",
                "## Timing rows",
                "",
                "| guest | config | cycles | instructions | IPC | traps | load_use | operand_wait | "
                "memory_busy | fetch_latency_extra | redirect_blocked | total_latency | tier |",
                "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|",
            ]
        )
        for key in sorted(timing_groups, key=str):
            first = timing_groups[key][0]
            fields = first["fields"]
            lines.append(
                f"| {key[1]} | {key[2]} | {fields['cycles']} | {fields['instructions']} | "
                f"{fields['ipc']} | {fields['traps']} | {fields['load_use']} | "
                f"{fields['operand_wait']} | {fields['memory_busy']} | "
                f"{fields['fetch_latency_extra']} | {fields['redirect_blocked']} | "
                f"{fields['total_latency']} | {key[-1]} |"
            )

    boot_rows = [row for row in rows if row["kind"] == "PERF_BOOT"]
    markers = capture_data.get("markers", [])
    if boot_rows or markers:
        lines.extend(["", "## Boot rows and markers", ""])
        if boot_rows:
            lines.extend(
                [
                    "| harts | phase | steps | traps | insts | wall ms | ns/dispatch | RTF | MIPS | step factor |",
                    "|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|",
                ]
            )
            for row in sorted(boot_rows, key=lambda item: (item["harts"], item["workload"])):
                fields = row["fields"]
                lines.append(
                    f"| {row['harts']} | {row['workload']} | {fields['steps']} | {fields['traps']} | "
                    f"{fields['insts']} | {fields['wall_ms']} | {fields['ns_per_step']} | "
                    f"{fields['rtf']} | {fields['mips']} | {fields['step_factor']} |"
                )
        if markers:
            lines.extend(
                [
                    "",
                    "| harts | phase | steps | traps | marker |",
                    "|---:|---|---:|---:|---|",
                ]
            )
            for marker in sorted(markers, key=lambda item: (item["harts"], item["phase"])):
                lines.append(
                    f"| {marker['harts']} | {marker['phase']} | {marker['steps']} | "
                    f"{marker['traps']} | {marker['marker']} |"
                )

    lines.append("")
    return "\n".join(lines)


def build_summary(capture_data: dict) -> dict:
    rows = capture_data.get("rows", [])
    groups = _group_rows(rows)
    kpis = []
    scaling = []
    timing = []
    boot = []
    for key in sorted(groups, key=str):
        items = groups[key]
        kind = key[0]
        if kind in ("PERF_ROW", "PERF_BOOT"):
            summary = {
                "key": list(key),
                "reps": len(items),
                "fields": items[0]["fields"],
                "host_medians": {
                    metric: _median_metric(items, "host_metrics", metric)
                    for metric in sorted(items[0]["host_metrics"])
                },
                "raw_rows": [item["raw"] for item in items],
            }
            (boot if kind == "PERF_BOOT" else kpis).append(summary)
        elif kind == "PERF_SCALE":
            scaling.append(
                {
                    "key": list(key),
                    "reps": len(items),
                    "fields": items[0]["fields"],
                    "raw_rows": [item["raw"] for item in items],
                }
            )
        elif kind == "TIMING_ROW":
            timing.append(
                {
                    "key": list(key),
                    "reps": len(items),
                    "fields": items[0]["fields"],
                    "raw_rows": [item["raw"] for item in items],
                }
            )
    return {
        "schema": SCHEMA_VERSION,
        "identity": {
            "build": capture_data.get("build"),
            "tier": capture_data.get("tier"),
            "profile": capture_data.get("profile"),
            "board": capture_data.get("board"),
            "host": capture_data.get("host"),
            "captured_at": capture_data.get("captured_at"),
            "suites": capture_data.get("suites", []),
        },
        "thresholds": capture_data.get("thresholds", {}),
        "noise": capture_data.get("noise", {}),
        "kpis": kpis,
        "scaling": scaling,
        "timing": timing,
        "boot": boot,
        "markers": capture_data.get("markers", []),
        "skipped": capture_data.get("skipped", []),
        "rows": rows,
    }


def report(args: argparse.Namespace) -> int:
    capture_data = _load_capture(args.capture)
    markdown = render_markdown(capture_data)
    summary = build_summary(capture_data)
    if args.markdown_out:
        out = Path(args.markdown_out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(markdown, encoding="utf-8")
    if args.json_out:
        out = Path(args.json_out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if args.stdout or not (args.markdown_out or args.json_out):
        print(markdown)
    return 0


def _host_fingerprint(host: dict) -> tuple:
    return (host.get("cpu_model"), host.get("os"), host.get("logical_cpus"))


def _host_limit(kind: str, metric: str, regression_pct: float) -> tuple[str, float]:
    """Return (direction, factor) where direction is 'max' or 'min' for allowed value."""
    if kind in ("PERF_ROW", "PERF_BOOT"):
        if metric in ("ns_per_step", "rtf", "wall_ms"):
            return ("max", 1.0 + regression_pct / 100.0)
        if metric in ("mips", "mips_per_hart"):
            return ("min", 1.0 - regression_pct / 100.0)
    if kind == "PERF_SCALE":
        if metric in ("wall_ratio", "rtf_ratio"):
            return ("max", 1.0 + regression_pct / 100.0)
        if metric == "mips_ratio":
            return ("min", 1.0 - regression_pct / 100.0)
    raise ValueError(f"no host metric rule for {kind}/{metric}")


def compare_captures(baseline: dict, candidate: dict) -> dict:
    errors: list[str] = []
    candidate_noise = candidate.get("noise", {})
    if not candidate_noise.get("within_bound", True):
        errors.append(
            f"candidate host noise exceeds bound {candidate_noise.get('bound_pct')}%: "
            f"max_delta_pct={max((group.get('max_delta_pct') or 0.0 for group in candidate_noise.get('groups', [])), default=0.0)}"
        )

    base_groups = _group_rows(baseline.get("rows", []))
    cand_groups = _group_rows(candidate.get("rows", []))
    deterministic_checked = 0
    deterministic_matched = 0
    for key in sorted(base_groups, key=str):
        deterministic_checked += 1
        if key not in cand_groups:
            errors.append(f"missing candidate row {key}")
            continue
        base_det = base_groups[key][0]["deterministic"]
        mismatched = [row["deterministic"] for row in cand_groups[key] if row["deterministic"] != base_det]
        if mismatched:
            errors.append(f"deterministic mismatch {key}: baseline={base_det} candidate={mismatched[0]}")
        else:
            deterministic_matched += 1

    def marker_tuple(marker: dict) -> tuple:
        return (marker.get("harts"), marker.get("phase"), marker.get("marker"), marker.get("steps"), marker.get("traps"))

    base_markers = sorted(marker_tuple(marker) for marker in baseline.get("markers", []))
    cand_markers = sorted(marker_tuple(marker) for marker in candidate.get("markers", []))
    markers_matched = base_markers == cand_markers
    if not markers_matched:
        errors.append(f"boot marker mismatch: baseline={base_markers} candidate={cand_markers}")

    host_match = _host_fingerprint(baseline.get("host", {})) == _host_fingerprint(candidate.get("host", {}))
    regression_pct = float(
        baseline.get("thresholds", {}).get("regression_pct", DEFAULT_REGRESSION_PCT)
    )
    host_checks = []
    if host_match:
        for key in sorted(base_groups, key=str):
            if key not in cand_groups:
                continue
            base_items = base_groups[key]
            cand_items = cand_groups[key]
            base_host = base_items[0]["host_metrics"]
            if not base_host:
                continue
            for metric in sorted(base_host):
                direction, factor = _host_limit(key[0], metric, regression_pct)
                base_value = statistics.median(float(item["host_metrics"][metric]) for item in base_items)
                cand_value = statistics.median(float(item["host_metrics"][metric]) for item in cand_items)
                if direction == "max":
                    limit = base_value * factor
                    ok = cand_value <= limit
                    threshold_text = f"<= {limit:.4f}"
                else:
                    limit = base_value * factor
                    ok = cand_value >= limit
                    threshold_text = f">= {limit:.4f}"
                host_checks.append(
                    {
                        "key": list(key),
                        "metric": metric,
                        "baseline": base_value,
                        "candidate": cand_value,
                        "threshold": threshold_text,
                        "ok": ok,
                    }
                )
                if not ok:
                    errors.append(
                        f"host metric breach {key} {metric}: baseline={base_value:.4f} "
                        f"candidate={cand_value:.4f} threshold {threshold_text} "
                        f"(regression_pct={regression_pct})"
                    )

    return {
        "ok": not errors,
        "baseline_identity": {
            "build": baseline.get("build"),
            "profile": baseline.get("profile"),
            "board": baseline.get("board"),
            "tier": baseline.get("tier"),
            "host": baseline.get("host"),
        },
        "candidate_identity": {
            "build": candidate.get("build"),
            "profile": candidate.get("profile"),
            "board": candidate.get("board"),
            "tier": candidate.get("tier"),
            "host": candidate.get("host"),
        },
        "deterministic": {"checked": deterministic_checked, "matched": deterministic_matched},
        "markers": {"count": len(base_markers), "matched": markers_matched},
        "host_match": host_match,
        "host_gate": "checked" if host_match else "skipped",
        "regression_pct": regression_pct,
        "host_checks": host_checks,
        "errors": errors,
    }


def compare(args: argparse.Namespace) -> int:
    baseline = _load_capture(args.baseline)
    candidate = _load_capture(args.candidate)
    result = compare_captures(baseline, candidate)
    if args.json:
        print(json.dumps(result, indent=2, sort_keys=True))
    else:
        print(f"[check-perf] baseline: {args.baseline}")
        print(f"[check-perf] candidate: {args.candidate}")
        print(
            f"[check-perf] deterministic rows: {result['deterministic']['matched']}/"
            f"{result['deterministic']['checked']} match; markers: "
            f"{'match' if result['markers']['matched'] else 'mismatch'}"
        )
        if result["host_match"]:
            passed = sum(1 for check in result["host_checks"] if check["ok"])
            print(
                f"[check-perf] host metrics: {passed}/{len(result['host_checks'])} within "
                f"{result['regression_pct']}% threshold"
            )
        else:
            print("[check-perf] host identity differs; host metric gate SKIP")
        for error in result["errors"]:
            print(f"[check-perf] FAIL: {error}")
        print("[check-perf] OK" if result["ok"] else "[check-perf] FAIL")
    return 0 if result["ok"] else 1


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="perf.py", description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    cap = sub.add_parser("capture", help="capture perf, scaling, and timing rows")
    cap.add_argument("--out", required=True, help="output capture JSON path")
    cap.add_argument(
        "--suite",
        default=",".join(DEFAULT_SUITES),
        help=f"comma list from {', '.join(ALL_SUITES)} (default: {','.join(DEFAULT_SUITES)})",
    )
    cap.add_argument("--reps", type=int, default=2, help="test invocations per suite (default: 2)")
    cap.add_argument(
        "--noise-bound-pct",
        type=float,
        default=DEFAULT_NOISE_BOUND_PCT,
        help=f"host noise bound in percent (default: {DEFAULT_NOISE_BOUND_PCT})",
    )
    cap.add_argument("--no-build", action="store_true", help="use the existing release simir binary")
    cap.add_argument("--root", default=None, help="repository root (default: resolved from script path)")

    reb = sub.add_parser(
        "rebaseline",
        help="capture or adopt a noise-bounded capture and atomically replace the frozen baseline",
    )
    reb.add_argument(
        "--from",
        dest="from_capture",
        default=None,
        help="adopt an existing candidate capture instead of recapturing",
    )
    reb.add_argument(
        "--baseline",
        default=None,
        help="frozen baseline JSON path (default: evidence/log/perf/baseline-capture.json)",
    )
    reb.add_argument(
        "--suite",
        default=",".join(DEFAULT_SUITES),
        help=f"comma list from {', '.join(ALL_SUITES)} (default: {','.join(DEFAULT_SUITES)})",
    )
    reb.add_argument("--reps", type=int, default=2, help="test invocations per suite (default: 2)")
    reb.add_argument(
        "--noise-bound-pct",
        type=float,
        default=DEFAULT_NOISE_BOUND_PCT,
        help=f"host noise bound in percent (default: {DEFAULT_NOISE_BOUND_PCT})",
    )
    reb.add_argument("--no-build", action="store_true", help="use the existing release simir binary")
    reb.add_argument("--root", default=None, help="repository root (default: resolved from script path)")

    rep = sub.add_parser("report", help="render Markdown and JSON summaries from a capture")
    rep.add_argument("--capture", required=True, help="capture JSON path")
    rep.add_argument("--markdown-out", default=None, help="write Markdown summary here")
    rep.add_argument("--json-out", default=None, help="write JSON summary here")
    rep.add_argument("--stdout", action="store_true", help="print Markdown to stdout")

    cmp_parser = sub.add_parser("compare", help="compare candidate capture against frozen baseline")
    cmp_parser.add_argument("--baseline", required=True, help="frozen baseline capture JSON")
    cmp_parser.add_argument("--candidate", required=True, help="candidate capture JSON")
    cmp_parser.add_argument("--json", action="store_true", help="print JSON result")

    args = parser.parse_args(argv)
    try:
        if args.command == "capture":
            if args.reps < 1:
                raise ValueError("--reps must be >= 1")
            return capture(args)
        if args.command == "rebaseline":
            if args.reps < 1:
                raise ValueError("--reps must be >= 1")
            return rebaseline(args)
        if args.command == "report":
            return report(args)
        if args.command == "compare":
            return compare(args)
    except (ValueError, OSError, RuntimeError) as error:
        print(f"perf.py: {error}", file=sys.stderr)
        return 2
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
