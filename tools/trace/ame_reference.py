#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""COV-14 AME reference-backend check using a pinned external NEMU checkout.

Generates a freestanding RV64 seed program that drives the AME (Ztt-style) matrix
subset in a hand-encoded, recreated form (no NEMU code copied or linked): configure
mcfg[0]/mcfg[1]=INT8 and mcfg[4]=INT32, set tile m/n/k=16, zero the accumulator,
load A/B via mla/mlb, execute mmacc, store C via msc, release/acquire the matrix-store
token, then apply the IREE workload epilogue (bias add, relu, trunc to i8) and print
the 256-byte result as hex over the UART.

Env-gated: `SIM_NEMU_BIN`, `SIM_RISCV_CC`, `SIM_RISCV_LD`, `SIM_RISCV_OBJCOPY`, and
`SIM_COV14_GOLDEN` (or `--golden`) must be available; otherwise prints SKIP and exits 0.
A runtime failure or byte mismatch exits 2 before writing the record.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bundle as trace_bundle  # noqa: E402

HERE = Path(__file__).resolve().parent
WORKLOADS_DEFAULT = HERE / "workloads" / "workloads.json"
OPCODE_AME = 0x2B
HEX_RE = re.compile(r"(?<![0-9a-f])([0-9a-f]{512})(?![0-9a-f])")
INSTR_RE = re.compile(r"total guest instructions = ([0-9,]+)")
NEMU_CHECKOUT = "cfa950f26cd85780a4ee86ecb83d70ca0d45386e"


class AmeError(Exception):
    """Fail-closed AME reference error."""


def mopcfg(func: int, ctrl: int, imm10: int, rd: int, func3: int = 0) -> int:
    return (
        ((func & 0xF) << 28)
        | ((ctrl & 1) << 25)
        | ((imm10 & 0x3FF) << 15)
        | ((func3 & 0x7) << 12)
        | ((rd & 0x1F) << 7)
        | OPCODE_AME
    )


def minit() -> int:
    return mopcfg(0b0000, 0, 0, 0)


def msetcfg(rs1: int, idx: int) -> int:
    return mopcfg(0b0100, 1, rs1 & 0x1F, idx)


def msettilemi(value: int) -> int:
    return mopcfg(0b0010, 0, value & 0x3FF, 0)


def msettileni(value: int) -> int:
    return mopcfg(0b0011, 0, value & 0x3FF, 0)


def msettileki(value: int) -> int:
    return mopcfg(0b0001, 0, value & 0x3FF, 0)


def mzero(md: int) -> int:
    return ((md & 0x7) << 7) | (0b011 << 12) | OPCODE_AME


def mldst(func: int, ls: int, rs1: int, rs2: int, md: int) -> int:
    return (
        ((func & 0xF) << 28)
        | ((ls & 1) << 25)
        | ((rs2 & 0x1F) << 20)
        | ((rs1 & 0x1F) << 15)
        | (0b001 << 12)
        | ((md & 0x7) << 7)
        | OPCODE_AME
    )


def mma(func: int, ms1: int, ms2: int, md: int) -> int:
    return (
        ((func & 0xF) << 28)
        | ((ms2 & 0x7) << 20)
        | ((ms1 & 0x7) << 15)
        | (0b010 << 12)
        | ((md & 0x7) << 7)
        | OPCODE_AME
    )


def msync(func: int, sync: int, rs1: int = 0) -> int:
    return (
        ((func & 0xF) << 28)
        | ((sync & 0x1F) << 20)
        | ((rs1 & 0x1F) << 15)
        | (0b100 << 12)
        | OPCODE_AME
    )


def _word(value: int) -> str:
    return f"  .word 0x{value & 0xffffffff:08x}"


def pattern_flat(dtype: str, shape: list[int], pattern: str) -> list:
    total = 1
    for dim in shape:
        total *= dim
    if pattern == "mod3plus1":
        return [(i % 3) + 1 for i in range(total)]
    if pattern == "mod5plus1":
        return [(i % 5) + 1 for i in range(total)]
    if pattern == "seq_mod17":
        return [i % 17 for i in range(total)]
    raise AmeError(f"unsupported AME seed pattern {pattern!r}")


def build_seed(workload: dict) -> tuple[str, bytes]:
    functions = workload["functions"]
    if len(functions) != 1:
        raise AmeError("AME reference seed supports a single-function workload")
    fn = functions[0]
    inputs = fn["inputs"]
    if len(inputs) != 3:
        raise AmeError("AME reference seed expects lhs/rhs/bias inputs")
    lhs_spec, rhs_spec, bias_spec = inputs
    if (
        lhs_spec["dtype"] != "i8"
        or rhs_spec["dtype"] != "i8"
        or bias_spec["dtype"] != "i32"
        or lhs_spec["shape"] != [16, 16]
        or rhs_spec["shape"] != [16, 16]
        or bias_spec["shape"] != [16, 16]
    ):
        raise AmeError("AME reference seed requires 16x16 i8/i8/i32 GEMM inputs")
    a_flat = pattern_flat("i8", lhs_spec["shape"], lhs_spec["pattern"])
    rhs_flat = pattern_flat("i8", rhs_spec["shape"], rhs_spec["pattern"])
    bias_flat = pattern_flat("i32", bias_spec["shape"], bias_spec["pattern"])
    a_bytes = bytes(v & 0xFF for v in a_flat)
    # AME B rows are indexed by output column j with k elements: Bmem[n][k] = rhs[k][n]
    b_flat = [rhs_flat[k * 16 + n] for n in range(16) for k in range(16)]
    b_bytes = bytes(v & 0xFF for v in b_flat)
    bias_bytes = b"".join(
        int(v).to_bytes(4, "little", signed=True) for v in bias_flat
    )

    addr_id = [0]

    def lea(reg: str, sym: str) -> list[str]:
        label = f".Lla{addr_id[0]}"
        addr_id[0] += 1
        return [
            f"{label}: auipc {reg}, %pcrel_hi({sym})",
            f"  addi {reg}, {reg}, %pcrel_lo({label})",
        ]

    lines: list[str] = []
    lines.append(".option norelax")
    lines.append(".section .text")
    lines.append(".globl _start")
    lines.append("_start:")
    lines.append("  li s11, 0x310b0000")
    lines.append("  li t0, 3")
    lines.append("  sb t0, 12(s11)")
    lines.append(_word(minit()))
    lines.append("  li t0, 2")
    lines.append(_word(msetcfg(5, 0)))
    lines.append(_word(msetcfg(5, 1)))
    lines.append("  li t0, 4")
    lines.append(_word(msetcfg(5, 4)))
    lines.append(_word(msettilemi(16)))
    lines.append(_word(msettileni(16)))
    lines.append(_word(msettileki(16)))
    lines.append(_word(mzero(4)))
    lines.extend(lea("t0", "A_data"))
    lines.append("  li t1, 16")
    lines.append(_word(mldst(0b0000, 0, 5, 6, 0)))  # mla md=0
    lines.extend(lea("t0", "B_data"))
    lines.append(_word(mldst(0b0001, 0, 5, 6, 1)))  # mlb md=1
    lines.append(_word(mma(0b0000, 0, 1, 4)))  # mmacc md=4
    lines.extend(lea("t0", "C_data"))
    lines.append("  li t1, 64")
    lines.append(_word(mldst(0b0010, 1, 5, 6, 4)))  # msc md=4
    lines.append("  li t0, 1")
    lines.append(_word(msync(0b1001, 0, 0)))  # mrelease tok 0
    lines.append(_word(msync(0b1010, 0, 5)))  # macquire tok 0
    lines.append(_word(msync(0b1011, 0, 0)))  # mfence
    lines.extend(lea("s4", "C_data"))
    lines.extend(lea("s5", "bias_data"))
    lines.extend(lea("s6", "OUT_data"))
    lines.append("  li s0, 0")
    lines.append("  li s3, 1024")
    lines.append("epi_loop:")
    lines.append("  add t3, s4, s0")
    lines.append("  lw a0, 0(t3)")
    lines.append("  add t4, s5, s0")
    lines.append("  lw a1, 0(t4)")
    lines.append("  add a0, a0, a1")
    lines.append("  bge a0, zero, epi_nonneg")
    lines.append("  li a0, 0")
    lines.append("epi_nonneg:")
    lines.append("  andi a0, a0, 0xff")
    lines.append("  srli t5, s0, 2")
    lines.append("  add t5, s6, t5")
    lines.append("  sb a0, 0(t5)")
    lines.append("  addi s0, s0, 4")
    lines.append("  blt s0, s3, epi_loop")
    lines.append("  li t0, 10")
    lines.append("  sb t0, 0(s11)")
    lines.extend(lea("t0", "hex_table"))
    lines.append("  li s0, 0")
    lines.append("  li s3, 256")
    lines.append("print_loop:")
    lines.append("  add t1, s6, s0")
    lines.append("  lbu a0, 0(t1)")
    lines.append("  srli a1, a0, 4")
    lines.append("  add a1, t0, a1")
    lines.append("  lbu a1, 0(a1)")
    lines.append("  sb a1, 0(s11)")
    lines.append("  andi a2, a0, 15")
    lines.append("  add a2, t0, a2")
    lines.append("  lbu a2, 0(a2)")
    lines.append("  sb a2, 0(s11)")
    lines.append("  addi s0, s0, 1")
    lines.append("  blt s0, s3, print_loop")
    lines.append("  li t0, 10")
    lines.append("  sb t0, 0(s11)")
    lines.append("  li a0, 0")
    lines.append(_word(0x0000006B))
    lines.append(".section .data")
    lines.append(".balign 64")
    lines.append("A_data:")
    lines.extend(f"  .byte {b}" for b in a_bytes)
    lines.append(".balign 64")
    lines.append("B_data:")
    lines.extend(f"  .byte {b}" for b in b_bytes)
    lines.append(".balign 64")
    lines.append("bias_data:")
    lines.extend(
        f"  .word {int(v)}" for v in bias_flat
    )
    lines.append(".balign 64")
    lines.append("C_data:")
    lines.append("  .zero 1024")
    lines.append("OUT_data:")
    lines.append("  .zero 256")
    lines.append("hex_table:")
    lines.append('  .ascii "0123456789abcdef"')
    lines.append("")
    assembly = "\n".join(lines)

    expected = bytearray()
    for i in range(16):
        for j in range(16):
            acc = sum(a_flat[i * 16 + k] * rhs_flat[k * 16 + j] for k in range(16))
            value = max(acc + bias_flat[i * 16 + j], 0) & 0xFF
            expected.append(value)
    return assembly, bytes(expected)


def run(cmd: list[str]) -> subprocess.CompletedProcess:
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        if proc.stderr:
            sys.stderr.write(proc.stderr[-2000:])
        raise AmeError(f"command failed ({proc.returncode}): {' '.join(cmd)}")
    return proc


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="ame_reference.py", description=__doc__)
    parser.add_argument("--workloads", default=str(WORKLOADS_DEFAULT))
    parser.add_argument("--workload", default="ame_gemm_epilogue_pilot")
    parser.add_argument("--golden", default=os.environ.get("SIM_COV14_GOLDEN", ""))
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)

    nemu = os.environ.get("SIM_NEMU_BIN", "")
    cc = os.environ.get("SIM_RISCV_CC", "")
    ld = os.environ.get("SIM_RISCV_LD", "")
    objcopy = os.environ.get("SIM_RISCV_OBJCOPY", "")
    if not nemu or not cc or not ld or not objcopy or not args.golden:
        print("[ame] SKIP: SIM_NEMU_BIN/SIM_RISCV_CC/SIM_RISCV_LD/SIM_RISCV_OBJCOPY/SIM_COV14_GOLDEN not configured")
        return 0
    for label, path in (("nemu", nemu), ("cc", cc), ("ld", ld), ("objcopy", objcopy), ("golden", args.golden)):
        if not Path(path).exists():
            print(f"[ame] SKIP: {label} path missing: {path}")
            return 0

    try:
        spec = json.loads(Path(args.workloads).read_text(encoding="utf-8"))
        workload = next((w for w in spec["workloads"] if w["id"] == args.workload), None)
        if workload is None:
            raise AmeError(f"unknown workload id {args.workload!r}")
        assembly, expected = build_seed(workload)
        golden = Path(args.golden).read_bytes()
        if golden != expected:
            raise AmeError(
                "IREE golden does not match the seed's independent scalar expectation"
            )
        out = Path(args.out)
        out.mkdir(parents=True, exist_ok=True)
        seed_s = out / "ame_seed.S"
        seed_s.write_text(assembly, encoding="utf-8")
        seed_elf = out / "ame_seed.elf"
        seed_bin = out / "ame_seed.bin"
        run(
            [
                cc,
                "-target",
                "riscv64-unknown-elf",
                "-march=rv64gc",
                "-nostdlib",
                "-fno-pic",
                "-mno-relax",
                "-Wl,-Ttext=0x80000000",
                f"--ld-path={ld}",
                str(seed_s),
                "-o",
                str(seed_elf),
            ]
        )
        run([objcopy, "-O", "binary", str(seed_elf), str(seed_bin)])
        proc = run([nemu, "-b", "-I", "200000", str(seed_bin)])
        combined = (proc.stdout or "") + "\n" + (proc.stderr or "")
        if "HIT GOOD TRAP" not in combined:
            raise AmeError("NEMU did not reach nemu_trap GOOD TRAP")
        matches = HEX_RE.findall(combined)
        if len(matches) != 1:
            raise AmeError(f"expected one 512-hex output block, found {len(matches)}")
        result = bytes.fromhex(matches[0])
        instr_match = INSTR_RE.search(combined)
        guest_instructions = (
            int(instr_match.group(1).replace(",", "")) if instr_match else -1
        )
        result_sha = trace_bundle.sha256_digest(result)
        golden_sha = trace_bundle.sha256_digest(golden)
        seed_bytes = seed_bin.read_bytes()
        record = {
            "schema": "simir.cov14-backend-record/0.1",
            "workload": {
                "id": workload["id"],
                "tier": workload["tier"],
                "provenance": workload["provenance"],
                "target_profile": workload["target_profile"],
                "golden_policy": workload["golden_policy"],
            },
            "backend": {
                "name": "nemu-ame-reference",
                "revision": NEMU_CHECKOUT,
                "license": "Mulan-PSL-2.0",
                "usage": "reference-only external binary",
                "implementation": "recreated hand-encoded AME seed (no NEMU code copied)",
                "source_sha256": trace_bundle.sha256_digest(seed_s.read_bytes()),
                "binary_sha256": trace_bundle.sha256_digest(seed_bytes),
                "binary_bytes": len(seed_bytes),
            },
            "golden": {
                "oracle": "iree-host-llvmcpu",
                "name": Path(args.golden).name,
                "sha256": golden_sha,
                "bytes": len(golden),
            },
            "result": {
                "sha256": result_sha,
                "bytes": len(result),
                "match": result == golden,
                "guest_instructions": guest_instructions,
            },
            "seed_ops": [
                "minit",
                "msetcfg(0=INT8,1=INT8,4=INT32)",
                "msettilemi/msettileni/msettileki(16)",
                "mzero(md=4)",
                "mla(md=0)",
                "mlb(md=1)",
                "mmacc(md=4)",
                "msc(md=4)",
                "mrelease/macquire/mfence(tok=0)",
                "scalar-epilogue(bias-add,relu,trunc-i8)",
            ],
        }
        if result != golden:
            raise AmeError(
                f"AME reference output mismatch: {result_sha} != {golden_sha}"
            )
        record_text = trace_bundle.canonical_json(record, "record") + "\n"
        (out / "backend_record.json").write_text(record_text, encoding="utf-8")
        digest = trace_bundle.sha256_digest(record_text.encode("utf-8"))
        print(
            f"[ame] {workload['id']} OK backend=nemu-ame-reference "
            f"match=true golden={golden_sha[:23]} result={result_sha[:23]} "
            f"instr={guest_instructions} record_digest={digest[:23]}"
        )
        return 0
    except (AmeError, OSError, json.JSONDecodeError, KeyError) as error:
        print(f"[ame] FAIL: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
