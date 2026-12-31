#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Tests for the local knowledge base. Run: python3 tools/kb/test_kb.py"""
import json, subprocess, sys, tempfile, unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
KB = HERE / "kb.py"


class KbTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "docs").mkdir(parents=True)
        (self.root / "docs/dev").mkdir(parents=True)
        (self.root / "tools/kb/eval").mkdir(parents=True)
        (self.root / "docs/dev/isa-ir.md").write_text(
            "# ISA and IR\n\n## Decoder\n\nWe write our own typed decoder. LLVM is an oracle only.\n\n"
            "## CSR model\n\nCSR privilege and read-only checks are typed.\n", encoding="utf-8")
        (self.root / "docs/dev/timing.md").write_text(
            "# Timing\n\n## Pipeline\n\nFive stage in-order pipeline with cache and hazards.\n", encoding="utf-8")
        (self.root / "docs/ISA.md").write_text(
            "# ISA contract\n\n## B extension and PMP\n\nB bit-manipulation has direct tests. PMP enforcement is typed.\n", encoding="utf-8")
        (self.root / "docs/VERIFICATION.md").write_text(
            "# Verification\n\n## Evidence\n\nGuest binaries and Rust unit tests provide evidence.\n", encoding="utf-8")
        (self.root / "docs/CLI.md").write_text(
            "# CLI\n\n## Scripts\n\nRun scripts/check.sh to execute the full gate.\n", encoding="utf-8")
        (self.root / "src/rust/demo").mkdir(parents=True)
        (self.root / "src/rust/demo/lib.rs").write_text(
            "//! Demo crate.\n\n/// Decode a demo word.\npub fn decode_demo(word: u32) -> u32 {\n    word & 0xff\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn decodes() {\n        assert_eq!(decode_demo(0sstc23), 0svadu3);\n    }\n}\n",
            encoding="utf-8")
        (self.root / "tests/linux/workloads").mkdir(parents=True)
        (self.root / "tests/linux/workloads/demo.c").write_text(
            "#include \"test.h\"\n\nint test_main(void) {\n    return 0;\n}\n", encoding="utf-8")
        (self.root / "tools/kb/eval/questions.json").write_text(json.dumps({"questions": [
            {"id": "q1", "question": "own decoder LLVM oracle", "expect_paths": ["docs/dev/isa-ir.md"], "top_k": 3, "tags": ["boundary"]},
            {"id": "q2", "question": "PMP enforcement B extension", "filters": {"kind": "isa"}, "expect_paths": ["docs/ISA.md"], "top_k": 3},
            {"id": "q3", "question": "decode demo word function", "filters": {"kind": "code", "lang": "rust", "crate": "demo"}, "expect_paths": ["src/rust/demo/lib.rs"], "top_k": 3},
            {"id": "q4", "question": "run scripts check full gate", "filters": {"path": "docs/CLI.md"}, "expect_paths": ["docs/CLI.md"], "top_k": 3},
            {"id": "q5", "question": "zzzquantum zzzblockchain zzztensor", "expect_empty": True, "top_k": 3},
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
        self.assertTrue(any(h["path"] == "docs/dev/isa-ir.md" for h in hits))
        self.assertTrue(all("#" in h["citation"] for h in hits))

    def test_filters(self):
        self.run_kb("ingest")
        r = self.run_kb("query", "PMP enforcement", "--kind", "isa", "--json")
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertTrue(all(h["kind"] == "isa" for h in hits))
        r = self.run_kb("query", "typed decoder", "--kind", "architecture", "--json")
        self.assertEqual(r.returncode, 0)
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertFalse(any(h["kind"] in ("tracker", "plan", "learning") for h in hits))

    def test_stats_and_list(self):
        self.run_kb("ingest")
        r = self.run_kb("stats")
        self.assertEqual(r.returncode, 0)
        self.assertIn("docs:", r.stdout)
        self.assertIn("isa", r.stdout)
        r = self.run_kb("list")
        self.assertIn("docs/ISA.md", r.stdout)

    def test_eval(self):
        self.run_kb("ingest")
        r = self.run_kb("eval", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertEqual(data["hits"], data["total"])
        self.assertGreaterEqual(data["accuracy"], 1.0)
        r = self.run_kb("eval", "--strict-citations", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        strict = json.loads(r.stdout)
        self.assertEqual(strict["invalid_citations"], 0)
        self.assertTrue(strict["strict_citations"])
        self.assertIn("tags", strict)

    def test_code_query_and_line_citation(self):
        r = self.run_kb("ingest")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("7 docs", r.stdout)
        r = self.run_kb("query", "decode demo word", "--kind", "code", "--lang", "rust", "--crate", "demo", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertTrue(all(h["kind"] == "code" and h["lang"] == "rust" and h["crate"] == "demo" for h in hits))
        self.assertTrue(any(h["path"] == "src/rust/demo/lib.rs" for h in hits))
        self.assertRegex(hits[0]["citation"], r"^src/rust/demo/lib.rs#L\d+-L\d+$")
        r = self.run_kb("query", "test_main workload", "--kind", "code", "--crate", "workload", "--json")
        hits = json.loads(r.stdout)
        self.assertTrue(any(h["path"] == "tests/linux/workloads/demo.c" for h in hits))
        self.assertRegex(hits[0]["citation"], r"#L\d+-L\d+$")
        r = self.run_kb("query", "run scripts check full gate", "--path", "docs/CLI.md", "--json")
        hits = json.loads(r.stdout)
        self.assertTrue(any(h["path"] == "docs/CLI.md" for h in hits))

    def test_no_hits_full_path_status_filters_and_unique_anchors(self):
        self.run_kb("ingest")
        r = self.run_kb("query", "zzzquantum zzzblockchain", "--json")
        self.assertEqual(r.returncode, 1)
        self.assertEqual(json.loads(r.stdout), [])
        r = self.run_kb("query", "PMP enforcement", "--path", "docs/ISA.md", "--full", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertTrue(all(h["path"].startswith("docs/") for h in hits))
        self.assertTrue(all("text" in h and h["text"] for h in hits))
        r = self.run_kb("query", "typed decoder", "--status", "active", "--tag", "architecture", "--json")
        self.assertTrue(json.loads(r.stdout))
        # A long section is split into parts with unique anchors (path#section-2, ...).
        para = ("alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu " * 8)
        long_doc = "# Long\n\n## Big section\n\n" + "\n\n".join([para + f" part{i}" for i in range(8)]) + "\n"
        (self.root / "docs/long.md").write_text(long_doc, encoding="utf-8")
        self.run_kb("ingest")
        r = self.run_kb("query", "alpha beta gamma delta epsilon zeta", "--path", "docs/long.md", "--json")
        hits = json.loads(r.stdout)
        cites = [h["citation"] for h in hits]
        self.assertTrue(any("-2" in c for c in cites), cites)
        self.assertEqual(len(cites), len(set(cites)))

    def test_fallback_expansion_and_tags(self):
        """Stem+synonym fallback only fires on zero-hit queries, and eval reports tags."""
        import importlib.util
        spec = importlib.util.spec_from_file_location("kbmod", KB)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        # Base query keeps exact tokens; the expanded fallback adds the plural stem.
        base = mod.fts_query("custom decoders")
        self.assertNotIn('"decoder"', base)
        expanded = mod.fts_query_expanded("custom decoders")
        self.assertIn('"decoder"', expanded)
        self.assertIn('"decoders"', expanded)
        # Synonym expansion surfaces on a known domain term.
        self.assertIn('"matmul"', mod.fts_query_expanded("gemm kernel"))
        self.assertIn('"kvm"', mod.fts_query_expanded("virtualization guest"))
        # Tag summary appears in eval output.
        self.run_kb("ingest")
        r = self.run_kb("eval")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("[kb] tag", r.stdout)

    def test_hybrid_query_and_metric(self):
        self.run_kb("ingest")
        r = self.run_kb("query", "typed decoder", "--hybrid", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertTrue(all("#" in h["citation"] for h in hits))
        r = self.run_kb("eval", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertIn("mrr", data)
        self.assertFalse(data["hybrid"])
        r = self.run_kb("eval", "--hybrid", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(json.loads(r.stdout)["hybrid"])
        # List-format query files are accepted by eval.
        qfile = self.root / "tools/kb/eval/hybrid_questions.json"
        qfile.write_text(json.dumps([{"id": "h1", "question": "own decoder oracle", "expect_paths": ["docs/dev/isa-ir.md"], "top_k": 3}]))
        r = self.run_kb("eval", "--queries", str(qfile), "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(json.loads(r.stdout)["accuracy"], 1.0)

    def test_path_inferred_kind(self):
        self.run_kb("ingest")
        r = self.run_kb("list")
        self.assertIn("docs/ISA.md\tisa\tISA contract", r.stdout)
        self.assertIn("docs/dev/isa-ir.md\tarchitecture", r.stdout)


if __name__ == "__main__":
    unittest.main()
