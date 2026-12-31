#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Tests for sidecar metadata, external pinned references and recipes. Stdlib only."""
import json
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import knowledge  # noqa: E402


class KnowledgeContractTest(unittest.TestCase):
    def test_semver_and_version_mismatch_contract(self):
        self.assertIsNotNone(knowledge.parse_semver("0.6.0"))
        self.assertIsNone(knowledge.parse_semver("0.6"))
        self.assertIsNone(knowledge.version_pin_error("0.6.0", "0.6.0"))
        err = knowledge.version_pin_error("0.7.0", "0.6.0")
        self.assertIsNotNone(err)
        self.assertEqual(err[0], "version_mismatch")
        self.assertIn("0.7.0", err[1])
        self.assertEqual(knowledge.version_pin_error("bad", "0.6.0")[0], "version_mismatch")

    def test_sidecar_metadata_is_derived_without_front_matter(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src/rust").mkdir(parents=True)
            (root / "src/rust/Cargo.toml").write_text('version = "0.6.0"\n', encoding="utf-8")
            (root / "docs/dev").mkdir(parents=True)
            doc = root / "docs/dev/demo.md"
            doc.write_text(
                "# Demo guide\n\n## Setup\n\n```bash\n$ bash scripts/check-docs.sh\n```\n\n## Flow\n\nBody.\n",
                encoding="utf-8",
            )
            meta = knowledge.doc_metadata(root, "docs/dev/demo.md")
            self.assertEqual(meta["path"], "docs/dev/demo.md")
            self.assertEqual(meta["title"], "Demo guide")
            self.assertEqual(meta["audience"], ["customizer", "developer"])
            self.assertEqual(meta["source"], "project_doc")
            self.assertEqual(meta["license"], "Apache-2.0")
            self.assertEqual(meta["version"], "0.6.0")
            self.assertEqual(meta["anchors"], ["demo-guide", "setup", "flow"])
            self.assertIn("bash scripts/check-docs.sh", meta["validation_commands"])
            self.assertEqual(len(meta["sha256"]), 64)
            self.assertFalse(doc.read_text(encoding="utf-8").startswith("---"))

    def test_external_refs_registry_is_pinned_and_licensed(self):
        result = knowledge.validate_external_refs(ROOT)
        self.assertTrue(result["ok"], result["problems"])
        self.assertGreaterEqual(result["refs"], 9)
        ids = {r["id"] for r in knowledge.load_external_refs(ROOT)}
        for required in ("riscv-isa-manual", "mlir-llvm", "iree", "qemu", "gem5", "linux-kernel", "opensbi", "zephyr"):
            self.assertIn(required, ids)
        for ref in knowledge.load_external_refs(ROOT):
            self.assertFalse(knowledge.UNPINNED_RE.match(ref["version"]))
            self.assertTrue(ref["license"].strip())

    def test_external_refs_reject_unpinned_or_missing_license(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "tools/kb").mkdir(parents=True)
            (root / "tools/kb/external_refs.json").write_text(
                json.dumps([{"id": "bad", "title": "Bad", "domain": "isa", "version": "latest",
                             "url": "https://example.invalid", "license": "", "source": "",
                             "notes": "n"}]), encoding="utf-8")
            result = knowledge.validate_external_refs(root)
            self.assertFalse(result["ok"])
            codes = {p["code"] for p in result["problems"]}
            self.assertIn("unpinned_version", codes)
            self.assertIn("missing_field", codes)

    def test_recipes_registry_is_valid_and_contract_shaped(self):
        result = knowledge.validate_recipes(ROOT)
        self.assertTrue(result["ok"], result["problems"])
        self.assertGreaterEqual(result["recipes"], 4)
        recipes = knowledge.load_recipes(ROOT)
        ids = {r["id"] for r in recipes}
        for required in ("add-guest-test", "add-board-device", "debug-tune-profile", "mcp-session-flow"):
            self.assertIn(required, ids)
        audiences = {r["audience"] for r in recipes}
        self.assertEqual(audiences, set(knowledge.AUDIENCE_LEVELS))
        for recipe in recipes:
            summary = knowledge.recipe_summary(recipe)
            self.assertEqual(summary["schema"], "simir.knowledge/0.1")
            self.assertEqual(set(summary), {"schema", "id", "title", "audience", "prerequisites", "validation", "path"})
            self.assertTrue(summary["validation"])
            self.assertTrue(summary["path"].startswith("tools/kb/recipes/"))

    def test_recipe_validator_rejects_unknown_tool_anchor_and_version(self):
        root = ROOT
        meta_by_path = {"docs/dev/interfaces.md": knowledge.doc_metadata(root, "docs/dev/interfaces.md")}
        tools = knowledge.allowed_tool_names(root)
        recipe = {
            "schema": knowledge.RECIPE_SCHEMA,
            "id": "bad-recipe",
            "title": "Bad",
            "audience": "developer",
            "min_version": "99.0.0",
            "prerequisites": ["x"],
            "doc_refs": [{"locator": "docs/dev/interfaces.md", "anchor": "not-an-anchor"}],
            "steps": [{
                "id": "s1",
                "intent": "x",
                "tools": ["simir.unknown_tool"],
                "commands": ["simir doctor"],
                "evidence": ["e"],
                "failure": "f",
            }],
            "validation": ["bash scripts/check-docs.sh"],
        }
        errors = knowledge.validate_recipe(root, recipe, meta_by_path, tools, "0.6.0")
        codes = {e["code"] for e in errors}
        self.assertIn("unknown_tool", codes)
        self.assertIn("missing_anchor", codes)
        self.assertIn("version_mismatch", codes)

    def test_tools_allowlist_matches_trace_view_catalog(self):
        names = knowledge.allowed_tool_names(ROOT)
        self.assertGreaterEqual(len(names), 25)
        for tool in ("simir.capabilities", "simir.session_control", "simir.knowledge_search",
                     "simir.explain_error", "simir.events_query", "simir.render_view"):
            self.assertIn(tool, names)


if __name__ == "__main__":
    unittest.main()
