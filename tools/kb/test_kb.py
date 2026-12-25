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
        (self.root / "docs/track").mkdir(parents=True)
        (self.root / "tools/kb/eval").mkdir(parents=True)
        (self.root / "docs/PLAN.md").write_text("# Plan\n\nBuild a typed simulator.\n", encoding="utf-8")
        (self.root / "docs/architecture/isa-ir.md").write_text(
            "# ISA and IR\n\n## Decoder\n\nWe write our own typed decoder. LLVM is an oracle only.\n\n"
            "## CSR model\n\nCSR privilege and read-only checks are typed.\n", encoding="utf-8")
        (self.root / "docs/architecture/timing.md").write_text(
            "# Timing\n\n## Pipeline\n\nFive stage in-order pipeline with cache and hazards.\n", encoding="utf-8")
        (self.root / "docs/track/ISA.md").write_text(
            "---\ntitle: ISA tracker\nkind: tracker\ntracks: [isa]\nstatus: active\n---\n"
            "# ISA tracker\n\n## B extension\n\nB has no direct tests yet. PMP has no enforcement.\n", encoding="utf-8")
        (self.root / "docs/REFERENCES.md").write_text("# Roadmap\n\nRead then build then explain back.\n", encoding="utf-8")
        (self.root / "docs/notes").mkdir(parents=True)
        (self.root / "docs/notes/reading.md").write_text(
            "# Reading notes\n\nRead the decoder first; query code in the KB with citations.\n", encoding="utf-8")
        (self.root / "src/rust/demo").mkdir(parents=True)
        (self.root / "src/rust/demo/lib.rs").write_text(
            "//! Demo crate.\n\n/// Decode a demo word.\npub fn decode_demo(word: u32) -> u32 {\n    word & 0xff\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn decodes() {\n        assert_eq!(decode_demo(0x123), 0x23);\n    }\n}\n",
            encoding="utf-8")
        (self.root / "tests/guest").mkdir(parents=True)
        (self.root / "tests/guest/demo.c").write_text(
            "#include \"test.h\"\n\nint test_main(void) {\n    return 0;\n}\n", encoding="utf-8")
        (self.root / "tools/kb/eval/questions.json").write_text(json.dumps({"questions": [
            {"id": "q1", "question": "own decoder LLVM oracle", "expect_paths": ["docs/architecture/isa-ir.md"], "top_k": 3},
            {"id": "q2", "question": "PMP enforcement B extension", "filters": {"track": "isa"}, "expect_paths": ["docs/track/ISA.md"], "top_k": 3},
            {"id": "q3", "question": "decode demo word function", "filters": {"kind": "code", "lang": "rust", "crate": "demo"}, "expect_paths": ["src/rust/demo/lib.rs"], "top_k": 3},
            {"id": "q4", "question": "reading order decoder walkthrough notes", "filters": {"kind": "note"}, "expect_paths": ["docs/notes/reading.md"], "top_k": 3},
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
        self.assertTrue(any(h["path"] == "docs/architecture/isa-ir.md" for h in hits))
        self.assertTrue(all("#" in h["citation"] for h in hits))

    def test_filters(self):
        self.run_kb("ingest")
        r = self.run_kb("query", "PMP enforcement", "--track", "isa", "--json")
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertTrue(all("isa" in h["tracks"] for h in hits))
        r = self.run_kb("query", "typed decoder", "--kind", "architecture", "--json")
        self.assertEqual(r.returncode, 0)
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertFalse(any(h["kind"] == "tracker" for h in hits))

    def test_stats_and_list(self):
        self.run_kb("ingest")
        r = self.run_kb("stats")
        self.assertEqual(r.returncode, 0)
        self.assertIn("docs:", r.stdout)
        self.assertIn("tracker", r.stdout)
        r = self.run_kb("list")
        self.assertIn("docs/track/ISA.md", r.stdout)

    def test_eval(self):
        self.run_kb("ingest")
        r = self.run_kb("eval", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertEqual(data["hits"], data["total"])
        self.assertGreaterEqual(data["accuracy"], 1.0)

    def test_code_query_and_line_citation(self):
        r = self.run_kb("ingest")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("8 docs", r.stdout)
        r = self.run_kb("query", "decode demo word", "--kind", "code", "--lang", "rust", "--crate", "demo", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertTrue(all(h["kind"] == "code" and h["lang"] == "rust" and h["crate"] == "demo" for h in hits))
        self.assertTrue(any(h["path"] == "src/rust/demo/lib.rs" for h in hits))
        self.assertRegex(hits[0]["citation"], r"^src/rust/demo/lib.rs#L\d+-L\d+$")
        r = self.run_kb("query", "test_main guest", "--kind", "code", "--crate", "guest", "--json")
        hits = json.loads(r.stdout)
        self.assertTrue(any(h["path"] == "tests/guest/demo.c" for h in hits))
        self.assertRegex(hits[0]["citation"], r"#L\d+-L\d+$")
        r = self.run_kb("query", "reading order walkthrough notes", "--kind", "note", "--json")
        hits = json.loads(r.stdout)
        self.assertTrue(any(h["path"] == "docs/notes/reading.md" for h in hits))

    def test_no_hits_full_path_status_filters_and_unique_anchors(self):
        self.run_kb("ingest")
        r = self.run_kb("query", "zzzquantum zzzblockchain", "--json")
        self.assertEqual(r.returncode, 1)
        self.assertEqual(json.loads(r.stdout), [])
        r = self.run_kb("query", "PMP enforcement", "--path", "docs/track", "--full", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        hits = json.loads(r.stdout)
        self.assertTrue(hits)
        self.assertTrue(all(h["path"].startswith("docs/track/") for h in hits))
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

    def test_front_matter(self):
        self.run_kb("ingest")
        r = self.run_kb("list")
        self.assertIn("docs/track/ISA.md\ttracker\tISA tracker", r.stdout)


if __name__ == "__main__":
    unittest.main()
