#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Tests for code chunking used by the knowledge base. Run: python3 tools/kb/test_codeindex.py"""
import tempfile
import unittest
from pathlib import Path

from codeindex import (
    chunk_code,
    code_crate,
    code_lang,
    iter_code,
    other_chunks,
    rust_chunks,
)

RUST = """//! Demo module for chunking.

use std::fmt;

/// A small thing.
#[derive(Debug)]
pub struct Thing {
    value: u32,
}

impl Thing {
    /// Create a thing.
    pub fn new(value: u32) -> Self {
        Self { value }
    }

    fn helper(&self, other: u32) -> u32 {
        self.value + other
    }
}

/// Top-level function.
pub fn decode_thing(word: u32) -> u32 {
    word & 0xff
}
"""

C = """#include "test.h"

// helper
static u64 add(u64 a, u64 b) {
    return a + b;
}

int test_main(void) {
    CHECK(add(1, 2) == 3);
    return 0;
}
"""


class CodeIndexTest(unittest.TestCase):
    def test_rust_chunks_items_methods_docs_and_ranges(self):
        chunks = chunk_code("src/rust/demo/lib.rs", RUST)
        headings = [c["heading"] for c in chunks]
        self.assertTrue(any(h.startswith("pub struct Thing") for h in headings), headings)
        self.assertTrue(any("impl Thing :: new" in h for h in headings), headings)
        self.assertTrue(any("impl Thing :: helper" in h for h in headings), headings)
        self.assertTrue(any(h.startswith("pub fn decode_thing") for h in headings), headings)
        lines = RUST.splitlines()
        for c in chunks:
            self.assertRegex(c["anchor"], r"^L\d+-L\d+$")
            self.assertGreaterEqual(c["start_line"], 1)
            self.assertLessEqual(c["end_line"], len(lines))
            self.assertGreaterEqual(c["end_line"], c["start_line"])
            self.assertEqual(len(c["text"].splitlines()), c["end_line"] - c["start_line"] + 1)
        thing = next(c for c in chunks if c["heading"].startswith("pub struct Thing"))
        self.assertIn("/// A small thing.", thing["text"])
        new = next(c for c in chunks if "impl Thing :: new" in c["heading"])
        self.assertIn("/// Create a thing.", new["text"])
        fn = next(c for c in chunks if c["heading"].startswith("pub fn decode_thing"))
        self.assertIn("/// Top-level function.", fn["text"])

    def test_other_chunks_c_and_asm(self):
        chunks = chunk_code("tests/linux/workloads/demo.c", C)
        self.assertTrue(chunks)
        for c in chunks:
            self.assertRegex(c["anchor"], r"^L\d+-L\d+$")
            self.assertTrue(c["text"].strip())
        self.assertTrue(any("test_main" in c["text"] or "add(" in c["text"] for c in chunks))
        asm = ".section .text\n.globl test_main\ntest_main:\n  ecall\n  ret\n"
        a = chunk_code("tests/linux/workloads/demo.S", asm)
        self.assertTrue(a)
        self.assertTrue(any("test_main" in c["text"] for c in a))

    def test_code_metadata_and_discovery(self):
        self.assertEqual(code_lang("src/rust/isa/syntax/decode.rs"), "rust")
        self.assertEqual(code_lang("tests/linux/workloads/runtime.S"), "asm")
        self.assertEqual(code_lang("tests/linux/workloads/link.ld"), "linker")
        self.assertEqual(code_lang("scripts/check.sh"), "bash")
        self.assertEqual(code_crate("src/rust/isa/syntax/decode.rs"), "isa")
        self.assertEqual(code_crate("tests/linux/workloads/alu.c"), "workload")
        self.assertEqual(code_crate("scripts/check.sh"), "scripts")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src/rust/demo").mkdir(parents=True)
            (root / "tests/linux/workloads").mkdir(parents=True)
            (root / "scripts").mkdir(parents=True)
            (root / "src/rust/demo/lib.rs").write_text(RUST, encoding="utf-8")
            (root / "tests/linux/workloads/runtime.S").write_text(".globl _start\n_start:\n", encoding="utf-8")
            (root / "scripts/check.sh").write_text("#!/bin/sh\necho ok\n", encoding="utf-8")
            (root / "src/rust/demo/target").mkdir()
            (root / "src/rust/demo/target/junk.rs").write_text("fn junk() {}", encoding="utf-8")
            found = iter_code(root)
            self.assertIn("src/rust/demo/lib.rs", found)
            self.assertIn("tests/linux/workloads/runtime.S", found)
            self.assertIn("scripts/check.sh", found)
            self.assertFalse(any("target" in f for f in found))

    def test_rust_chunking_survives_strings_and_long_items(self):
        src = 'pub fn f() -> String { format!("{}{}", "a", "b") }\n\nfn g() {}\n'
        chunks = rust_chunks(src)
        self.assertTrue(chunks)
        self.assertTrue(all(isinstance(c[0], str) and len(c) == 4 for c in chunks))


if __name__ == "__main__":
    unittest.main()
