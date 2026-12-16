#!/usr/bin/env python3
"""Tests for the local knowledge base. Run: python3 tools/kb/test_kb.py"""
import json, subprocess, sys, tempfile, unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
KB = HERE / "kb.py"


class KbTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "docs/architecture").mkdir(parents=True)
        (self.root / "track").mkdir(parents=True)
        (self.root / "learn/rag/eval").mkdir(parents=True)
        (self.root / "PLAN.md").write_text("# Plan\n\nBuild a typed simulator.\n", encoding="utf-8")
        (self.root / "docs/architecture/isa-ir.md").write_text(
            "# ISA and IR\n\n## Decoder\n\nWe write our own typed decoder. LLVM is an oracle only.\n\n"
            "## CSR model\n\nCSR privilege and read-only checks are typed.\n", encoding="utf-8")
        (self.root / "docs/architecture/timing.md").write_text(
            "# Timing\n\n## Pipeline\n\nFive stage in-order pipeline with cache and hazards.\n", encoding="utf-8")
        (self.root / "track/ISA.md").write_text(
            "---\ntitle: ISA tracker\nkind: tracker\ntracks: [isa]\nstatus: active\n---\n"
            "# ISA tracker\n\n## B extension\n\nB has no direct tests yet. PMP has no enforcement.\n", encoding="utf-8")
        (self.root / "learn/ROADMAP.md").write_text("# Roadmap\n\nRead then build then explain back.\n", encoding="utf-8")
        (self.root / "learn/rag/eval/questions.json").write_text(json.dumps({"questions": [
            {"id": "q1", "question": "own decoder LLVM oracle", "expect_paths": ["docs/architecture/isa-ir.md"], "top_k": 3},
            {"id": "q2", "question": "PMP enforcement B extension", "filters": {"track": "isa"}, "expect_paths": ["track/ISA.md"], "top_k": 3},
        ]}), encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def run_kb(self, *args):
        return subprocess.run([sys.executable, str(KB), "--root", str(self.root)] + list(args),
                              capture_output=True, text=True)

    def test_ingest_and_query(self):
        r = self.run_kb("ingest")
        self.assertEqual(r.returncode, 0, r.stderr)
        r = self.run_kb("query", "typed decoder LLVM oracle", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        hits = json.loads(r.stdout)
        self.assertTrue(any(h["path"] == "docs/architecture/isa-ir.md" for h in hits))
        self.assertTrue(all("#" in h["citation"] for h in hits))

    def test_filters(self):
        self.run_kb("ingest")
        r = self.run_kb("query", "PMP enforcement", "--track", "isa", "--json")
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertTrue(all("isa" in h["tracks"] for h in hits))
        r = self.run_kb("query", "PMP enforcement", "--kind", "architecture", "--json")
        self.assertEqual(r.returncode, 0)
        self.assertFalse(any(h["kind"] == "tracker" for h in json.loads(r.stdout)))

    def test_stats_and_list(self):
        self.run_kb("ingest")
        r = self.run_kb("stats")
        self.assertEqual(r.returncode, 0)
        self.assertIn("docs:", r.stdout)
        self.assertIn("tracker", r.stdout)
        r = self.run_kb("list")
        self.assertIn("track/ISA.md", r.stdout)

    def test_eval(self):
        self.run_kb("ingest")
        r = self.run_kb("eval", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertEqual(data["hits"], data["total"])
        self.assertGreaterEqual(data["accuracy"], 1.0)

    def test_front_matter(self):
        self.run_kb("ingest")
        r = self.run_kb("list")
        self.assertIn("track/ISA.md\ttracker\tISA tracker", r.stdout)


if __name__ == "__main__":
    unittest.main()
