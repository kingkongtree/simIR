#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Bounded formal/Sail hooks (DV-01 D3).

Runs a bounded exhaustive grid check of a small RV64 ALU subset on simIR and compares the
guest serial checksum against an independent Python model, then optionally runs the same
ELF through an external Sail model command (SIM_SAIL_COMMAND, with `{elf}` placeholder).
Every summary states the bound and the claim scope; no formal-proof claim is made.
"""

import argparse
import os
import shlex
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import random_diff as rd  # noqa: E402

MASK = 0xffff_ffff_ffff_ffff
GRID = [0, 1, 2, 7, 31, 32, 33, 63, -1, -2, 0x7fff_ffff, -0x8000_0000]
SHIFTS = [0, 1, 31, 32, 39, 43, 63]
CLAIM = (
    "bounded exhaustive operand/shamt grid over the listed ALU ops only; equal guest and "
    "model checksums under the declared bounds, not a formal proof of the ISA"
)

BINARY_OPS = [
    ("add", 0x00, 0, lambda a, b: (a + b) & MASK),
    ("sub", 0x20, 0, lambda a, b: (a - b) & MASK),
    ("xor", 0x00, 4, lambda a, b: a ^ b),
    ("or", 0x00, 6, lambda a, b: a | b),
    ("and", 0x00, 7, lambda a, b: a & b),
    ("sll", 0x00, 1, lambda a, b: (a << (b & 63)) & MASK),
    ("srl", 0x00, 5, lambda a, b: a >> (b & 63)),
    ("sra", 0x20, 5, lambda a, b: (signed(a) >> (b & 63)) & MASK),
    ("slt", 0x00, 2, lambda a, b: int(signed(a) < signed(b))),
    ("sltu", 0x00, 3, lambda a, b: int(a < b)),
    ("mul", 0x01, 0, lambda a, b: (a * b) & MASK),
]


def signed(value):
    return value - (1 << 64) if value & (1 << 63) else value


def seed_value(value):
    return value & MASK


def model_checksum():
    acc = 0
    cases = 0
    for _, _, _, fn in BINARY_OPS:
        for a in GRID:
            for b in GRID:
                acc = ((acc ^ fn(seed_value(a), seed_value(b))) * 31) & MASK
                cases += 1
    for a in GRID:
        for sh in SHIFTS:
            res = ((seed_value(a) & 0xffff_ffff) << sh) & MASK
            acc = ((acc ^ res) * 31) & MASK
            cases += 1
    return acc, cases


def expected_bytes(acc):
    out = bytearray()
    for _ in range(4):
        out.append(acc & 0x7f)
        acc >>= 7
    return bytes(out)


def build_bounded_program():
    code = [rd.enc_i(31, 0, 0, 2)]  # x2 = 31 (accumulator multiplier)
    code += rd.emit_const(1, 0)  # x1 = accumulator
    for _, f7, f3, _ in BINARY_OPS:
        for a in GRID:
            loaded_a = False
            for b in GRID:
                if not loaded_a:
                    code += rd.emit_const(13, a)
                    loaded_a = True
                code += rd.emit_const(14, b)
                code.append(rd.enc_r(f7, 14, 13, f3, 15, 0x33))
                code.append(rd.enc_r(0, 15, 1, 4, 1, 0x33))  # xor x1, x1, x15
                code.append(rd.enc_r(0x01, 2, 1, 0, 1, 0x33))  # mul x1, x1, x2
    for a in GRID:
        code += rd.emit_const(13, a)
        for sh in SHIFTS:
            code.append(rd.enc_i(((0x02 << 6) | sh), 13, 1, 15, 0x1b))
            code.append(rd.enc_r(0, 15, 1, 4, 1, 0x33))
            code.append(rd.enc_r(0x01, 2, 1, 0, 1, 0x33))
    code += [rd.lui(28, (rd.UART >> 12)), rd.lui(27, (rd.TEST_EXIT >> 12))]
    code.append(rd.enc_i(0, 1, 0, 25))  # x25 = x1 accumulator
    for _ in range(4):
        code.append(rd.enc_i(0x7f, 25, 7, 26))
        code.append(rd.enc_s(0, 26, 28, 0, 0x23))
        code.append(rd.enc_i(7, 25, 5, 25))  # srli x25, x25, 7
    code += [rd.lui(26, 5), rd.enc_i(0x555, 26, 0, 26), rd.enc_s(0, 26, 27, 2, 0x23), 0x0000_006f]
    return rd.build_elf(code)


def run_bounded(simir, elf_path, expected):
    proc = subprocess.run(
        [str(simir), "run", str(elf_path), "--board", "virt", "--max-steps", "1000000"],
        capture_output=True, timeout=120,
    )
    ok = proc.returncode == 0 and b"guest PASS" in proc.stderr and proc.stdout == expected
    return ok, proc.returncode, proc.stdout


def run_sail(command_template, elf_path, expected):
    if not command_template:
        return "skip", "SIM_SAIL_COMMAND not configured"
    command = [part.replace("{elf}", str(elf_path)) for part in shlex.split(command_template)]
    try:
        proc = subprocess.run(command, capture_output=True, timeout=120)
    except (OSError, subprocess.TimeoutExpired) as exc:
        return "fail", str(exc)[:120]
    if proc.returncode == 0 and proc.stdout == expected:
        return "pass", "external command serial bytes match the bounded model checksum"
    return "fail", f"rc={proc.returncode} out={proc.stdout[:16].hex()} expected={expected.hex()}"


def main(argv=None):
    parser = argparse.ArgumentParser(description="bounded formal/Sail hooks (DV-01)")
    parser.add_argument("--simir", default=os.environ.get("SIMIR_BIN", "target/release/simir"))
    parser.add_argument("--sail-cmd", default=os.environ.get("SIM_SAIL_COMMAND", ""))
    args = parser.parse_args(argv)

    simir = Path(args.simir)
    if not simir.is_file():
        print(f"FORMAL_HOOKS SKIP: simIR binary not built ({simir})")
        return 0
    acc, cases = model_checksum()
    expected = expected_bytes(acc)
    elf = build_bounded_program()
    with tempfile.TemporaryDirectory() as tmp:
        elf_path = Path(tmp) / "bounded-grid.elf"
        elf_path.write_bytes(elf)
        ok, rc, out = run_bounded(simir, elf_path, expected)
        print(
            f"FORMAL_BOUNDED cases={cases} ops={len(BINARY_OPS) + 1} checksum=0x{acc:016x} "
            f"status={'pass' if ok else 'fail'} out={out.hex()} expected={expected.hex()} claim=\"{CLAIM}\""
        )
        sail_status, sail_detail = run_sail(args.sail_cmd, elf_path, expected)
        print(f"FORMAL_SAIL status={sail_status} detail=\"{sail_detail}\"")
    return 0 if ok and sail_status != "fail" else 1


if __name__ == "__main__":
    sys.exit(main())
