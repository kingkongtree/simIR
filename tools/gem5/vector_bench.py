#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Deterministic RVV bare-metal benchmark ELFs for TIM-05.

Generates tiny RV64 ELF guests with inline RVV machine code (no external assembler):
  vec_alu  vector ALU/FMA loop (vadd.vv/vmul.vv/vmacc.vv) under profile rvv
  vec_mem  vector unit-stride load/store stream (vle32.v/vse32.v) under profile rvv
  vec_fp   vector FP loop (vfadd.vv/vfmul.vv/vfmacc.vv) under profile rvv-fp

Each kernel has two ELF variants of identical length:
  simIR variant enables mstatus.VS (and FS for FP) in Machine mode; the GEM5 SE replay
  variant replaces those setup CSR writes with NOPs because its RISC-V SE process runs
  in user mode where mstatus is inaccessible. Steady-state loop instructions are
  identical, so fixed max-step runs compare equal instruction counts.

All encodings are fixed constants checked by hermetic tests; generation is deterministic
and needs no toolchain. Absent optional tooling (GEM5/clang) is handled by callers.
"""
from __future__ import annotations

import argparse
import struct
from pathlib import Path

ENTRY = 0x8000_0000
NOP = 0x0000_0013
SETUP_MSTATUS_VS = 0x2000_0293  # addi t0, x0, 0x200
SETUP_CSRS_MSTATUS = 0x3002_A073  # csrs mstatus, t0
SETUP_LUI_T0_2 = 0x0000_22B7  # lui t0, 2 (0x2000)
SETUP_ADDI_T0_0X200 = 0x2002_8293  # addi t0, t0, 0x200
VSETVLI_E32_M1 = 0x0D05_72D7
VSETVLI_E64_M1 = 0x0D85_72D7
VLE32_V1_T1 = 0x0203_6087
VLE32_V2_T2 = 0x0203_E107
VSE32_V3_T3 = 0x020E_61A7
VADD_VV_V3_V1_V2 = 0x0211_01D7
VMUL_VV_V4_V1_V2 = 0x9611_2257
VMACC_VV_V5_V1_V2 = 0xB620_A2D7
VFADD_VV_V3_V1_V2 = 0x0211_11D7
VFMUL_VV_V4_V1_V2 = 0x9211_1257
VFMACC_VV_V5_V1_V2 = 0xB220_92D7


def enc_i(imm: int, rs1: int, funct3: int, rd: int, opcode: int) -> int:
    return ((imm & 0xFFF) << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode


def enc_b(imm: int, rs2: int, rs1: int, funct3: int, opcode: int) -> int:
    u = imm & 0x1FFF
    return (
        (((u >> 12) & 1) << 31)
        | (((u >> 5) & 0x3F) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (((u >> 1) & 0xF) << 8)
        | (((u >> 11) & 1) << 7)
        | opcode
    )


def addi(rd: int, rs1: int, imm: int) -> int:
    return enc_i(imm, rs1, 0, rd, 0x13)


def slli(rd: int, rs1: int, shamt: int) -> int:
    return enc_i(shamt, rs1, 1, rd, 0x13)


def bne(rs1: int, rs2: int, imm: int) -> int:
    return enc_b(imm, rs2, rs1, 1, 0x63)


def setup_words(gem5_variant: bool, fp: bool) -> list[int]:
    """Length-matched setup: CSR writes for simIR, NOPs for the GEM5 user-mode SE ELF."""
    if fp:
        count = 3
    else:
        count = 2
    if gem5_variant:
        return [NOP] * count
    if fp:
        # mstatus.FS=01 (0x2000) | VS=01 (0x200) -> 0x2200, then csrs.
        return [SETUP_LUI_T0_2, SETUP_ADDI_T0_0X200, SETUP_CSRS_MSTATUS]
    return [SETUP_MSTATUS_VS, SETUP_CSRS_MSTATUS]


def base_setup_words() -> list[int]:
    # t1=0x80000100 (input A), t2=0x80000200 (input B), t3=0x80000400 (output).
    return [
        addi(6, 0, 1),
        slli(6, 6, 31),
        addi(6, 6, 0x100),
        addi(7, 0, 1),
        slli(7, 7, 31),
        addi(7, 7, 0x200),
        addi(28, 0, 1),
        slli(28, 28, 31),
        addi(28, 28, 0x400),
        addi(10, 0, 16),  # a0 = AVL 16
    ]


def kernel_words(name: str, gem5_variant: bool) -> list[int]:
    fp = name == "vec_fp"
    setup = setup_words(gem5_variant, fp)
    body: list[int] = []
    if name == "vec_alu":
        body = [
            VSETVLI_E32_M1,
            VMUL_VV_V4_V1_V2,
            VADD_VV_V3_V1_V2,
            VMACC_VV_V5_V1_V2,
            VADD_VV_V3_V1_V2,
        ]
    elif name == "vec_mem":
        body = [
            VSETVLI_E32_M1,
            VLE32_V1_T1,
            VLE32_V2_T2,
            VADD_VV_V3_V1_V2,
            VSE32_V3_T3,
            VLE32_V1_T1,
            VMUL_VV_V4_V1_V2,
            VSE32_V3_T3,
        ]
    elif name == "vec_fp":
        body = [
            VSETVLI_E32_M1,
            VLE32_V1_T1,
            VLE32_V2_T2,
            VFADD_VV_V3_V1_V2,
            VFMUL_VV_V4_V1_V2,
            VFMACC_VV_V5_V1_V2,
            VFADD_VV_V3_V1_V2,
            VSE32_V3_T3,
        ]
    else:
        raise ValueError(f"unknown vector kernel: {name}")
    counter = 11  # a1 loop counter
    words = setup + base_setup_words() + [addi(counter, 0, 256)]
    loop_index = len(words)
    words.extend(body)
    words.append(addi(counter, counter, -1))
    branch_index = len(words)
    words.append(0)  # patched below
    byte_offset = (loop_index - branch_index) * 4
    words[branch_index] = bne(counter, 0, byte_offset)
    words.append(0x0000_006F)  # jal x0, 0 (self loop)
    return words


KERNELS = {
    "vec_alu": {"profile": "rvv", "fp": False},
    "vec_mem": {"profile": "rvv", "fp": False},
    "vec_fp": {"profile": "rvv-fp", "fp": True},
}


def tiny_elf(code: list[int], entry: int = ENTRY) -> bytes:
    """Minimal 64-bit little-endian RISC-V ELF with one RX PT_LOAD segment."""
    payload = b"".join(struct.pack("<I", word) for word in code)
    phoff = 64
    phentsize = 56
    code_off = phoff + phentsize
    out = bytearray(code_off + len(payload))
    out[0:4] = b"\x7fELF"
    out[4] = 2
    out[5] = 1
    out[6] = 1
    struct.pack_into("<HHI", out, 16, 2, 243, 1)
    struct.pack_into("<Q", out, 24, entry)
    struct.pack_into("<Q", out, 32, phoff)
    struct.pack_into("<HHH", out, 52, 64, phentsize, 1)
    struct.pack_into("<II", out, phoff, 1, 5)
    struct.pack_into("<QQQQQQ", out, phoff + 8, code_off, entry, entry, len(payload), len(payload), 0x1000)
    out[code_off:] = payload
    return bytes(out)


def elf_bytes(name: str, gem5_variant: bool = False) -> bytes:
    return tiny_elf(kernel_words(name, gem5_variant))


def write_programs(dir_path: Path) -> dict[str, dict[str, Path]]:
    dir_path.mkdir(parents=True, exist_ok=True)
    out: dict[str, dict[str, Path]] = {}
    for name in KERNELS:
        simir_path = dir_path / f"{name}.elf"
        gem5_path = dir_path / f"{name}.gem5.elf"
        simir_path.write_bytes(elf_bytes(name, gem5_variant=False))
        gem5_path.write_bytes(elf_bytes(name, gem5_variant=True))
        out[name] = {"simir": simir_path, "gem5": gem5_path}
    return out


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="vector_bench.py", description=__doc__)
    parser.add_argument("--out-dir", required=True)
    args = parser.parse_args(argv)
    written = write_programs(Path(args.out_dir))
    for name, paths in written.items():
        print(f"[vector-bench] {name} profile={KERNELS[name]['profile']} simir={paths['simir']} gem5={paths['gem5']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
