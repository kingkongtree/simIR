#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Unit tests for tools/dv/qemu_delta_probe.py (stdlib only)."""

import importlib.util
import io
import os
import struct
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("qemu_delta_probe", HERE / "qemu_delta_probe.py")
probe = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(probe)


def build_fdt(nodes):
    """Build a minimal FDT blob with the given (name, props) nodes."""
    strings = bytearray()
    offsets = {}

    def string_off(name):
        if name not in offsets:
            offsets[name] = len(strings)
            strings.extend(name.encode() + b"\0")
        return offsets[name]

    body = bytearray()

    def begin(name):
        body.extend(struct.pack(">I", 1))
        body.extend(name.encode() + b"\0")
        while len(body) % 4:
            body.append(0)

    def end():
        body.extend(struct.pack(">I", 2))

    def prop(name, value):
        body.extend(struct.pack(">III", 3, len(value), string_off(name)))
        body.extend(value)
        while len(body) % 4:
            body.append(0)

    for name, props in nodes:
        begin(name)
        for key, value in props:
            prop(key, value)
        end()
    body.extend(struct.pack(">I", 9))

    header_size = 40
    off_struct = header_size
    off_strings = off_struct + len(body)
    totalsize = off_strings + len(strings)
    header = struct.pack(
        ">10I", 0xD00DFEED, totalsize, off_struct, off_strings, 40,
        17, 16, 0, len(strings), len(body),
    )
    return header + bytes(body) + bytes(strings)


class ParseFdtTest(unittest.TestCase):
    def test_imsic_nodes_extracts_guest_bits_and_size(self):
        reg = struct.pack(">4I", 0, 0x28000000, 0, 0x8000)
        blob = build_fdt([
            ("interrupt-controller@28000000", [
                ("compatible", b"qemu,imsics\0riscv,imsics\0"),
                ("reg", reg),
                ("riscv,guest-index-bits", struct.pack(">I", 3)),
            ]),
        ])
        nodes = probe.imsic_nodes(blob)
        self.assertEqual(len(nodes), 1)
        self.assertEqual(nodes[0]["guest_bits"], 3)
        self.assertEqual(nodes[0]["size"], 0x8000)

    def test_bad_magic_rejected(self):
        with self.assertRaises(ValueError):
            probe.parse_fdt(b"\x00" * 64)


class SourceProbeTest(unittest.TestCase):
    def make_tree(self, root):
        def write(rel, text):
            path = Path(root) / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")

        common = (
            "static int get_physical_address(void)\n{\n    return 0;\n}\n\n"
            "bool riscv_cpu_tlb_fill(void)\n{\n    return true;\n}\n\n"
            "/* PTE_PBMT PTE_N */\n"
        )
        write("target/riscv/tcg/cpu_helper.c", common)
        write("target/riscv/tcg/insn_trans/trans_svinval.c.inc", "// svinval\n")
        write("target/riscv/tcg/pmu.c", "/* overflow */\n")
        write("target/riscv/tcg/csr.c", "/* scountovf */\n")
        write("hw/riscv/virt.c", "IMSIC_HART_SIZE(imsic_bits);\n")
        return write

    def make_pin(self, root):
        write = self.make_tree(root)
        write("hw/riscv/aia.c", "IMSIC_HART_SIZE(guest_bits);\n")
        return write

    def test_identical_trees_report_no_delta_except_imsic_refactor(self):
        with tempfile.TemporaryDirectory() as tmp:
            pin = os.path.join(tmp, "pin")
            ref = os.path.join(tmp, "ref")
            self.make_pin(pin)
            write = self.make_tree(ref)
            write("hw/riscv/aia.c", "IMSIC_HART_SIZE(guest_bits);\n")
            rows = {r["delta"]: r for r in probe.source_probe(pin, ref)}
            self.assertEqual(rows["imsic_stride"]["source"], "none")
            for delta in ("gstage_ad", "svnapot_pbmt", "svinval_vi", "lcofi"):
                self.assertEqual(rows[delta]["source"], "none", delta)
                self.assertEqual(rows[delta]["disposition"], "pinned_11_2_0")

    def test_refactor_and_pbmt_change_are_detected(self):
        with tempfile.TemporaryDirectory() as tmp:
            pin = os.path.join(tmp, "pin")
            ref = os.path.join(tmp, "ref")
            self.make_pin(pin)
            write = self.make_tree(ref)
            write("hw/riscv/aia.c", "s_imsic_stride; g_assert(s_imsic_stride >= 0x1000); IMSIC_HART_SIZE(guest_bits);\n")
            write("target/riscv/tcg/cpu_helper.c",
                  "static int get_physical_address(void)\n{\n    return 1;\n}\n")
            rows = {r["delta"]: r for r in probe.source_probe(pin, ref)}
            self.assertEqual(rows["imsic_stride"]["source"], "api_stride_refactor_overlap_assertions")
            self.assertEqual(rows["gstage_ad"]["source"], "changed")
            self.assertEqual(rows["gstage_ad"]["disposition"], "re_pin_review")

    def test_extract_function(self):
        text = "static int foo(int x)\n{\n    if (x) { return 1; }\n    return 0;\n}\n"
        body = probe.extract_function(text, "foo")
        self.assertIn("return 0;", body)
        self.assertIsNone(probe.extract_function(text, "missing"))


class MainSkipTest(unittest.TestCase):
    def test_skips_cleanly_without_inputs(self):
        out = io.StringIO()
        with redirect_stdout(out):
            rc = probe.main(["--pin-src", "", "--ref-src", "", "--qemu", "", "--bios", ""])
        self.assertEqual(rc, 0)
        self.assertIn("source=skip", out.getvalue())
        self.assertIn("QEMU_ORACLE_PROBE probe=imsic_dtb guests=1 status=skip", out.getvalue())

    def test_changed_tree_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            pin = os.path.join(tmp, "pin")
            ref = os.path.join(tmp, "ref")
            SourceProbeTest().make_pin(pin)
            write = SourceProbeTest().make_tree(ref)
            write("hw/riscv/aia.c", "IMSIC_HART_SIZE(guest_bits);\n")
            write("target/riscv/tcg/insn_trans/trans_svinval.c.inc", "// changed\n")
            out = io.StringIO()
            with redirect_stdout(out):
                rc = probe.main(["--pin-src", pin, "--ref-src", ref, "--qemu", "", "--bios", ""])
        self.assertEqual(rc, 1)
        self.assertIn("delta=svinval_vi source=changed", out.getvalue())


if __name__ == "__main__":
    unittest.main()
