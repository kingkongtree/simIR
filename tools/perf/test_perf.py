#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Tests for tools/perf/perf.py and scripts/check-perf.sh. Run: python3 tools/perf/test_perf.py"""
import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PERF = HERE / "perf.py"
CHECK_SCRIPT = ROOT / "scripts" / "check-perf.sh"
REBASELINE_SCRIPT = ROOT / "scripts" / "rebaseline-perf.sh"

SPEC = importlib.util.spec_from_file_location("simir_perf", PERF)
perf = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(perf)


def perf_row(workload="spin", harts=1, steps=2_000_000, traps=0, wall_ms=1200.0, ns=600.0):
    return (
        f"PERF_ROW kind={workload} harts={harts} steps={steps} traps={traps} insts={steps - traps} "
        f"sim_ms={steps * 0.0001:.3f} wall_ms={wall_ms:.3f} ns_per_step={ns:.1f} "
        f"rtf={ns / 100:.3f} mips={(steps - traps) / wall_ms / 1000:.4f} "
        f"mips_per_hart={(steps - traps) / wall_ms / 1000 / harts:.4f} step_factor=1.000000"
    )


def timing_row(cycles=7736):
    return (
        f"TIMING_ROW guest=alu_chain config=forwarding cycles={cycles} instructions=6816 "
        "ipc=0.8811 traps=0 load_use=0 operand_wait=0 memory_busy=0 fetch_latency_extra=512 "
        "redirect_blocked=404 l1i_accesses=6816 l1i_hits=6812 l1i_misses=4 l1d_accesses=0 "
        "l1d_hits=0 l1d_misses=0 l1d_evictions=0 l1d_writebacks=0 l2_accesses=4 l2_hits=0 "
        "l2_misses=4 l3_accesses=4 l3_hits=0 l3_misses=4 total_latency=7200"
    )


def base_capture(rows=None, host=None, noise=None):
    rows = rows if rows is not None else [perf.normalize_row("PERF_ROW", perf._parse_fields(perf_row()), "kpi", perf_row())]
    return {
        "schema": 1,
        "captured_at": "2026-12-26T00:00:00Z",
        "suites": ["kpi"],
        "reps": 2,
        "build": {
            "version": "0.2.0",
            "profile": "rv64imafdc_zicsr_zifencei_zba_zbb_zbs",
            "artifact": "a" * 64,
            "source": "b" * 64,
        },
        "tier": "default",
        "profile": "base",
        "board": "virt",
        "host": host
        or {
            "cpu_model": "Test CPU",
            "logical_cpus": 8,
            "os": "TestOS",
            "kernel": "1.0",
            "load_average": [0.1, 0.2, 0.3],
            "freq_mhz": 2500.0,
            "toolchain": "rustc test | clang test",
        },
        "thresholds": {"noise_bound_pct": 5.0, "regression_pct": 10.0},
        "noise": noise or {"bound_pct": 5.0, "within_bound": True, "groups": []},
        "rows": rows,
        "markers": [],
        "skipped": [],
    }


class ParseAndNoiseTest(unittest.TestCase):
    def test_parse_log_rows_and_markers(self):
        log = "\n".join(
            [
                "running 1 test",
                perf_row(),
                perf_row("mem_loop", wall_ms=1400.0, ns=700.0),
                "PERF_SCALE workload=spin harts=1->2 insts_ratio=2.000 steps_ratio=2.000 "
                "wall_ratio=1.976 mips_ratio=1.012 rtf_ratio=1.012",
                "PERF_SCALE workload=linux_up harts=1 tlb_speedup=3.173",
                timing_row(),
                "PERF_BOOT kind=firmware harts=1 steps=6312803 traps=42 insts=6312761 "
                "sim_ms=631.280 wall_ms=2300.000 ns_per_step=364.4 rtf=3.644 mips=2.7447 "
                "mips_per_hart=2.7447 step_factor=1.000007",
                "PERF_BOOT_PROGRESS harts=1 phase=firmware steps=10000000 traps=0 wall_s=1.0",
                "PERF_MARKER harts=1 phase=firmware steps=6312803 traps=42 "
                "marker=Domain0 Next Address        : 0x0000000080200000",
                "test result: ok",
            ]
        )
        rows, markers = perf.parse_log(log, "kpi")
        kinds = [row["kind"] for row in rows]
        self.assertEqual(kinds, ["PERF_ROW", "PERF_ROW", "PERF_SCALE", "PERF_SCALE", "TIMING_ROW", "PERF_BOOT"])
        self.assertEqual(rows[0]["metrics"]["ns_per_dispatch"], 600.0)
        self.assertEqual(rows[0]["metrics"]["sim_ms"], 200.0)
        self.assertEqual(rows[0]["deterministic"]["steps"], "2000000")
        self.assertEqual(rows[2]["metrics"]["wall_ratio"], 1.976)
        self.assertEqual(rows[3]["deterministic"], {"tlb_speedup": "3.173"})
        self.assertEqual(rows[4]["metrics"]["cycles"], 7736)
        self.assertEqual(rows[4]["metrics"]["ipc"], 0.8811)
        self.assertEqual(rows[5]["workload"], "firmware")
        self.assertEqual(rows[5]["board"], "virt-1g")
        self.assertEqual(len(markers), 1)
        self.assertEqual(markers[0]["marker"], "Domain0 Next Address        : 0x0000000080200000")
        self.assertEqual((markers[0]["steps"], markers[0]["traps"]), (6312803, 42))

    def test_noise_within_and_breach(self):
        rows = []
        for wall_ms, ns in [(1200.0, 600.0), (1220.0, 610.0)]:
            line = perf_row(wall_ms=wall_ms, ns=ns)
            rows.append(perf.normalize_row("PERF_ROW", perf._parse_fields(line), "kpi", line))
        noise = perf.compute_noise(rows, 5.0)
        self.assertTrue(noise["within_bound"])
        group = noise["groups"][0]
        self.assertEqual(group["reps"], 2)
        self.assertLessEqual(group["max_delta_pct"], 5.0)
        self.assertIn("ns_per_step", group["metrics"])

        breach_rows = []
        for wall_ms, ns in [(1200.0, 600.0), (1400.0, 700.0)]:
            line = perf_row(wall_ms=wall_ms, ns=ns)
            breach_rows.append(perf.normalize_row("PERF_ROW", perf._parse_fields(line), "kpi", line))
        breach = perf.compute_noise(breach_rows, 5.0)
        self.assertFalse(breach["within_bound"])
        self.assertGreater(breach["groups"][0]["max_delta_pct"], 5.0)

    def test_deterministic_mismatch_rejected(self):
        rows = []
        for traps in (0, 1):
            line = perf_row(traps=traps)
            rows.append(perf.normalize_row("PERF_ROW", perf._parse_fields(line), "kpi", line))
        with self.assertRaises(ValueError):
            perf.compute_noise(rows, 5.0)

    def test_parse_build_identity(self):
        identity = perf.parse_build_identity(
            "simir 0.2.0 profile=rv64imafdc artifact=abc123 source=def456"
        )
        self.assertEqual(identity["version"], "0.2.0")
        self.assertEqual(identity["profile"], "rv64imafdc")
        self.assertEqual(identity["artifact"], "abc123")
        self.assertEqual(identity["source"], "def456")
        with self.assertRaises(ValueError):
            perf.parse_build_identity("unexpected")


class ReportTest(unittest.TestCase):
    def test_report_markdown_and_json_identity(self):
        rows = []
        for wall_ms, ns in [(1200.0, 600.0), (1220.0, 610.0)]:
            line = perf_row(wall_ms=wall_ms, ns=ns)
            rows.append(perf.normalize_row("PERF_ROW", perf._parse_fields(line), "kpi", line))
        timing_line = timing_row()
        rows.append(perf.normalize_row("TIMING_ROW", perf._parse_fields(timing_line), "timing", timing_line))
        scale_line = (
            "PERF_SCALE workload=spin harts=1->2 insts_ratio=2.000 steps_ratio=2.000 "
            "wall_ratio=1.976 mips_ratio=1.012 rtf_ratio=1.012"
        )
        rows.append(perf.normalize_row("PERF_SCALE", perf._parse_fields(scale_line), "scale", scale_line))
        capture = base_capture(rows=rows)
        markdown = perf.render_markdown(capture)
        summary = perf.build_summary(capture)
        self.assertIn("profile=rv64imafdc_zicsr_zifencei_zba_zbb_zbs", markdown)
        self.assertIn("artifact=" + "a" * 64, markdown)
        self.assertIn("board: `virt`", markdown)
        self.assertIn("| spin | 1 | 2000000 | 2000000 | 0 | 605.0 |", markdown)
        self.assertIn("| alu_chain | forwarding | 7736 | 6816 | 0.8811 |", markdown)
        self.assertEqual(summary["identity"]["build"], capture["build"])
        self.assertEqual(summary["identity"]["host"], capture["host"])
        self.assertEqual(summary["rows"], rows)
        self.assertEqual(summary["kpis"][0]["reps"], 2)
        self.assertEqual(summary["timing"][0]["fields"]["cycles"], "7736")

    def test_report_cli_writes_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            capture = base_capture()
            capture_path = root / "capture.json"
            capture_path.write_text(json.dumps(capture), encoding="utf-8")
            md = root / "summary.md"
            js = root / "summary.json"
            result = subprocess.run(
                [
                    sys.executable,
                    str(PERF),
                    "report",
                    "--capture",
                    str(capture_path),
                    "--markdown-out",
                    str(md),
                    "--json-out",
                    str(js),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("# Performance baseline summary", md.read_text(encoding="utf-8"))
            data = json.loads(js.read_text(encoding="utf-8"))
            self.assertEqual(data["rows"], capture["rows"])


class CompareTest(unittest.TestCase):
    def make_candidate(self, wall_ms=1220.0, ns=610.0, steps=2_000_000, traps=0, host=None):
        line = perf_row(steps=steps, traps=traps, wall_ms=wall_ms, ns=ns)
        row = perf.normalize_row("PERF_ROW", perf._parse_fields(line), "kpi", line)
        return base_capture(rows=[row], host=host)

    def test_compare_ok_within_threshold(self):
        baseline = base_capture()
        candidate = self.make_candidate(wall_ms=1230.0, ns=615.0)
        result = perf.compare_captures(baseline, candidate)
        self.assertTrue(result["ok"], result["errors"])
        self.assertEqual(result["host_gate"], "checked")
        self.assertEqual(result["deterministic"]["matched"], 1)

    def test_compare_regression_breach(self):
        baseline = base_capture()
        candidate = self.make_candidate(wall_ms=1500.0, ns=750.0)
        result = perf.compare_captures(baseline, candidate)
        self.assertFalse(result["ok"])
        self.assertTrue(any("host metric breach" in error for error in result["errors"]))

    def test_compare_deterministic_mismatch(self):
        baseline = base_capture()
        candidate = self.make_candidate(traps=1)
        result = perf.compare_captures(baseline, candidate)
        self.assertFalse(result["ok"])
        self.assertTrue(any("deterministic mismatch" in error for error in result["errors"]))

    def test_compare_host_mismatch_skips_host_gate(self):
        baseline = base_capture()
        host = dict(baseline["host"], cpu_model="Other CPU")
        candidate = self.make_candidate(wall_ms=1500.0, ns=750.0, host=host)
        result = perf.compare_captures(baseline, candidate)
        self.assertTrue(result["ok"], result["errors"])
        self.assertEqual(result["host_gate"], "skipped")
        self.assertFalse(result["host_match"])

    def test_compare_noise_breach(self):
        baseline = base_capture()
        candidate = self.make_candidate()
        candidate["noise"] = {"bound_pct": 5.0, "within_bound": False, "groups": []}
        result = perf.compare_captures(baseline, candidate)
        self.assertFalse(result["ok"])
        self.assertTrue(any("host noise" in error for error in result["errors"]))

    def test_compare_cli_and_check_script(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            baseline = root / "baseline.json"
            candidate = root / "candidate.json"
            regressed = root / "regressed.json"
            baseline.write_text(json.dumps(base_capture()), encoding="utf-8")
            candidate.write_text(json.dumps(self.make_candidate(wall_ms=1230.0, ns=615.0)), encoding="utf-8")
            regressed.write_text(json.dumps(self.make_candidate(wall_ms=1500.0, ns=750.0)), encoding="utf-8")

            skip = subprocess.run(["bash", str(CHECK_SCRIPT)], capture_output=True, text=True)
            self.assertEqual(skip.returncode, 0, skip.stderr)
            self.assertIn("SKIP", skip.stdout)

            missing = subprocess.run(
                ["bash", str(CHECK_SCRIPT), str(root / "missing.json"), "--baseline", str(baseline)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(missing.returncode, 0, missing.stderr)
            self.assertIn("SKIP", missing.stdout)

            ok = subprocess.run(
                ["bash", str(CHECK_SCRIPT), str(candidate), "--baseline", str(baseline)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
            self.assertIn("OK", ok.stdout)

            bad = subprocess.run(
                ["bash", str(CHECK_SCRIPT), str(regressed), "--baseline", str(baseline)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
            self.assertIn("host metric breach", bad.stdout)


class RebaselineTest(unittest.TestCase):
    def test_suites_omit_retired_linux66_boot(self):
        self.assertNotIn("boot", perf.ALL_SUITES)
        with self.assertRaises(ValueError):
            perf.parse_suites("boot")

    def test_rebaseline_wrapper_adopts_capture_atomically(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            baseline = root / "evidence" / "log" / "perf" / "baseline-capture.json"
            baseline.parent.mkdir(parents=True)
            old = base_capture()
            old["captured_at"] = "2026-12-25T00:00:00Z"
            baseline.write_text(json.dumps(old), encoding="utf-8")
            candidate = base_capture()
            candidate["captured_at"] = "2026-12-26T00:00:00Z"
            capture_path = root / "candidate.json"
            capture_path.write_text(json.dumps(candidate), encoding="utf-8")

            result = subprocess.run(
                [
                    "bash",
                    str(REBASELINE_SCRIPT),
                    "--from",
                    str(capture_path),
                    "--baseline",
                    str(baseline),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("rebaseline updated", result.stdout)
            self.assertEqual(json.loads(baseline.read_text(encoding="utf-8")), candidate)
            self.assertFalse(baseline.with_name(baseline.name + ".tmp").exists())

    def test_rebaseline_rejects_noisy_capture_and_keeps_existing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            baseline = root / "baseline.json"
            old = base_capture()
            old_text = json.dumps(old, sort_keys=True)
            baseline.write_text(old_text, encoding="utf-8")
            noisy = base_capture()
            noisy["noise"] = {"bound_pct": 5.0, "within_bound": False, "groups": []}
            candidate = root / "noisy.json"
            candidate.write_text(json.dumps(noisy), encoding="utf-8")

            result = subprocess.run(
                [
                    sys.executable,
                    str(PERF),
                    "rebaseline",
                    "--from",
                    str(candidate),
                    "--baseline",
                    str(baseline),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
            self.assertIn("refusing to rebaseline", result.stderr)
            self.assertEqual(baseline.read_text(encoding="utf-8"), old_text)
            self.assertFalse(baseline.with_name(baseline.name + ".tmp").exists())


if __name__ == "__main__":
    unittest.main()
