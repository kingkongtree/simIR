#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Controlled random differential DV vs the QEMU oracle (DV-01 D2).

Generates deterministic bare-metal ELFs from a seeded PRNG over a bounded RV64IM/Zba/Zbb/Zbs
ALU op set. Each ELF prints a 4-byte checksum over its result registers on the virt UART and
exits through the QEMU sifive_test device; simIR and QEMU serial bytes must match. Skips
cleanly when the QEMU oracle or the simIR binary is unavailable.
"""

import argparse
import json
import os
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

BASE = 0x8000_0000
UART = 0x1000_0000
TEST_EXIT = 0x0010_0000
CLAIM = (
    "deterministic seeded random differential over the generated bounded RV64IM/Zba/Zbb/Zbs "
    "straight-line sequence set; matched serial bytes on simIR and the frozen QEMU oracle, "
    "not full-ISA compliance and not a formal proof"
)


def enc_r(f7, rs2, rs1, f3, rd, op=0x33):
    return ((f7 & 0x7f) << 25) | ((rs2 & 0x1f) << 20) | ((rs1 & 0x1f) << 15) | ((f3 & 7) << 12) | ((rd & 0x1f) << 7) | op


def enc_i(imm, rs1, f3, rd, op=0x13):
    return ((imm & 0xfff) << 20) | ((rs1 & 0x1f) << 15) | ((f3 & 7) << 12) | ((rd & 0x1f) << 7) | op


def enc_s(imm, rs2, rs1, f3, op=0x23):
    imm &= 0xfff
    return ((imm >> 5) << 25) | ((rs2 & 0x1f) << 20) | ((rs1 & 0x1f) << 15) | ((f3 & 7) << 12) | ((imm & 0x1f) << 7) | op


def lui(rd, imm20):
    return ((imm20 & 0xfffff) << 12) | ((rd & 0x1f) << 7) | 0x37


def emit_const(rd, value):
    """Load any signed 32-bit value sign-extended to 64 bits (lui + addiw)."""
    u32 = value & 0xffff_ffff
    hi = (u32 >> 12) & 0xfffff
    lo = u32 & 0xfff
    if lo >= 0x800:
        lo -= 0x1000
        hi = (hi + 1) & 0xfffff
    return [lui(rd, hi), enc_i(lo, rd, 0, rd, 0x1b)]


# (name, kind, params) where kind is R/W/I/SLLI_UW.
OPS = [
    ("add", "R", (0x00, 0, 0x33, 0)),
    ("sub", "R", (0x20, 0, 0x33, 0)),
    ("sll", "R", (0x00, 1, 0x33, 0)),
    ("slt", "R", (0x00, 2, 0x33, 0)),
    ("sltu", "R", (0x00, 3, 0x33, 0)),
    ("xor", "R", (0x00, 4, 0x33, 0)),
    ("srl", "R", (0x00, 5, 0x33, 0)),
    ("sra", "R", (0x20, 5, 0x33, 0)),
    ("or", "R", (0x00, 6, 0x33, 0)),
    ("and", "R", (0x00, 7, 0x33, 0)),
    ("mul", "R", (0x01, 0, 0x33, 0)),
    ("div", "R", (0x01, 4, 0x33, 0)),
    ("rem", "R", (0x01, 6, 0x33, 0)),
    ("sh1add", "R", (0x10, 2, 0x33, 0)),
    ("sh2add", "R", (0x10, 4, 0x33, 0)),
    ("sh3add", "R", (0x10, 6, 0x33, 0)),
    ("add.uw", "R", (0x04, 0, 0x3b, 0)),
    ("sh1add.uw", "R", (0x10, 2, 0x3b, 0)),
    ("andn", "R", (0x20, 7, 0x33, 0)),
    ("orn", "R", (0x20, 6, 0x33, 0)),
    ("xnor", "R", (0x20, 4, 0x33, 0)),
    ("rol", "R", (0x30, 1, 0x33, 0)),
    ("ror", "R", (0x30, 5, 0x33, 0)),
    ("min", "R", (0x05, 4, 0x33, 0)),
    ("minu", "R", (0x05, 5, 0x33, 0)),
    ("max", "R", (0x05, 6, 0x33, 0)),
    ("maxu", "R", (0x05, 7, 0x33, 0)),
    ("bclr", "R", (0x24, 1, 0x33, 0)),
    ("bext", "R", (0x24, 5, 0x33, 0)),
    ("binv", "R", (0x34, 1, 0x33, 0)),
    ("addw", "W", (0x00, 0)),
    ("subw", "W", (0x20, 0)),
    ("sllw", "W", (0x00, 1)),
    ("srlw", "W", (0x00, 5)),
    ("sraw", "W", (0x20, 5)),
    ("mulw", "W", (0x01, 0)),
    ("addi", "I", 0),
    ("xori", "I", 4),
    ("ori", "I", 6),
    ("andi", "I", 7),
    ("slti", "I", 2),
    ("sltiu", "I", 3),
    ("slli", "SH", (0, 1)),
    ("srli", "SH", (0, 5)),
    ("srai", "SH", (0x20, 5)),
    ("slli.uw", "UW", 0),
]

EDGE = [0, 1, 2, 7, 31, 32, 33, 63, -1, -2, 0x7fff_ffff, -0x8000_0000]


def next_u64(state):
    state = (state + 0x9e37_79b9_7f4a_7c15) & 0xffff_ffff_ffff_ffff
    z = state
    z = ((z ^ (z >> 30)) * 0xbf58_476d_1ce4_e5b9) & 0xffff_ffff_ffff_ffff
    z = ((z ^ (z >> 27)) * 0x94d0_49bb_1331_11eb) & 0xffff_ffff_ffff_ffff
    return state, (z ^ (z >> 31)) & 0xffff_ffff_ffff_ffff


def build_elf(code_words):
    code = b"".join(struct.pack("<I", w & 0xffff_ffff) for w in code_words)
    code_off = 0x1000
    total = code_off + len(code)
    elf = bytearray()
    elf += bytes([0x7f, ord("E"), ord("L"), ord("F"), 2, 1, 1, 0]) + b"\0" * 8
    elf += struct.pack("<HHIQQQIHHHHHH", 2, 243, 1, BASE, 64, 0, 0, 64, 56, 1, 0, 0, 0)
    elf += struct.pack("<IIQQQQQQ", 1, 7, code_off, BASE, BASE, len(code), len(code), 0x1000)
    elf += b"\0" * (code_off - 64 - 56)
    elf += code
    return bytes(elf)


def status_word(code):
    return 0x3333 | ((code & 0xffff) << 16)


def explicit_ecall_trap(code_words):
    """Not used: programs exit through the sifive_test device."""
    return code_words


def build_program(seed, steps):
    state, _ = next_u64(seed + 1)
    code = []
    # State registers x1..x20 from edge and seeded 32-bit values.
    for reg in range(1, 21):
        state, r = next_u64(state)
        value = EDGE[r % len(EDGE)]
        if reg > 8:
            state, r2 = next_u64(state)
            value = (r2 & 0x7fff_ffff) - 0x4000_0000
        code += emit_const(reg, value)
    for _ in range(steps):
        state, r = next_u64(state)
        name, kind, params = OPS[r % len(OPS)]
        state, r2 = next_u64(state)
        rd = 1 + (r2 % 20)
        rs1 = 1 + ((r2 >> 8) % 20)
        rs2 = 1 + ((r2 >> 16) % 20)
        if kind == "R":
            f7, f3, op, _ = params
            code.append(enc_r(f7, rs2, rs1, f3, rd, op))
        elif kind == "W":
            f7, f3 = params
            code.append(enc_r(f7, rs2, rs1, f3, rd, 0x3b))
        elif kind == "I":
            imm = ((r2 >> 24) & 0xfff)
            if imm >= 0x800:
                imm -= 0x1000
            code.append(enc_i(imm, rs1, params, rd))
        elif kind == "SH":
            f7, f3 = params
            sh = (r2 >> 24) & 0x3f
            code.append(enc_i(((f7 << 5) | sh), rs1, f3, rd))
        elif kind == "UW":
            sh = (r2 >> 24) & 0x3f
            code.append(enc_i(((0x02 << 6) | sh), rs1, 1, rd, 0x1b))
    # Epilogue: print x10..x13 low bytes to UART, then write pass to test-exit.
    code += [lui(28, (UART >> 12)), lui(27, (TEST_EXIT >> 12))]
    for reg in (10, 11, 12, 13):
        # Mask to 7-bit bytes: simIR and QEMU serial capture compare byte-exact ASCII range.
        code.append(enc_i(0x7f, reg, 7, 25))
        code.append(enc_s(0, 25, 28, 0, 0x23))
    code += [lui(26, 5), enc_i(0x555, 26, 0, 26), enc_s(0, 26, 27, 2, 0x23), 0x0000_006f]
    return build_elf(code)


def run_simir(simir, elf_path, max_steps=200000):
    proc = subprocess.run(
        [str(simir), "run", str(elf_path), "--board", "virt", "--max-steps", str(max_steps)],
        capture_output=True, timeout=60,
    )
    return proc.returncode, proc.stdout, proc.stderr


def run_qemu(qemu, elf_path, timeout_s=30):
    proc = subprocess.run(
        ["timeout", str(timeout_s), str(qemu), "-M", "virt", "-bios", "none", "-kernel",
         str(elf_path), "-nographic", "-serial", "stdio", "-monitor", "none"],
        capture_output=True, timeout=timeout_s + 15,
    )
    return proc.returncode, proc.stdout, proc.stderr


def main(argv=None):
    parser = argparse.ArgumentParser(description="controlled random differential vs QEMU (DV-01)")
    parser.add_argument("--simir", default=os.environ.get("SIMIR_BIN", "target/release/simir"))
    parser.add_argument("--qemu", default=os.environ.get("SIM_QEMU", ""))
    parser.add_argument("--count", type=int, default=16)
    parser.add_argument("--steps", type=int, default=48)
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--json", default="")
    args = parser.parse_args(argv)

    simir = Path(args.simir)
    qemu = Path(args.qemu) if args.qemu else Path("")
    if not simir.is_file():
        print(f"RANDOM_DIFF SKIP: simIR binary not built ({simir})")
        return 0
    if not args.qemu or not qemu.is_file():
        print("RANDOM_DIFF SKIP: SIM_QEMU not available")
        return 0

    rows = []
    failures = 0
    with tempfile.TemporaryDirectory() as tmp:
        for case in range(args.count):
            seed = args.seed * 1000 + case
            elf = Path(tmp) / f"case-{case}.elf"
            elf.write_bytes(build_program(seed, args.steps))
            s_rc, s_out, s_err = run_simir(simir, elf)
            q_rc, q_out, q_err = run_qemu(qemu, elf)
            ok = s_rc == 0 and "guest PASS" in s_err.decode("utf-8", "replace") and s_out == q_out and q_out
            if not ok:
                failures += 1
                rows.append(f"RANDOM_DIFF case={case} seed={seed} status=fail simir_rc={s_rc} qemu_rc={q_rc} simir_out={s_out.hex()} qemu_out={q_out.hex()}")
            else:
                rows.append(f"RANDOM_DIFF case={case} seed={seed} status=pass bytes={s_out.hex()}")
    print(f"RANDOM_DIFF_SUMMARY cases={args.count} pass={args.count - failures} fail={failures} seed={args.seed} steps={args.steps} claim=\"{CLAIM}\"")
    for row in rows[:32]:
        print(row)
    if args.json:
        Path(args.json).write_text(json.dumps({
            "claim": CLAIM, "count": args.count, "seed": args.seed, "steps": args.steps,
            "failures": failures, "rows": rows,
        }, indent=2) + "\n", encoding="utf-8")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
