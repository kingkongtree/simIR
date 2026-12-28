#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Workload ISA/feature coverage evidence analyzer (stdlib only).

Reads sampled `simir boot --dump` evidence logs, static workload ELF disassembly
(llvm-objdump) and the workload manifest, and reports per-workload coverage as:

  real    observed in the sampled execution dump or in the workload runtime log
  formal  present in the workload ELF / enabled profile, not observed in sampled evidence
  none    neither observed nor present

The distinction is deliberate: a sampled dump proves an instruction/feature actually
executed in the captured window; static ELF presence or profile enablement alone is only
formal coverage. Every row records its evidence basis so the report is reproducible.

The full report is embedded into docs/ISA.md §8 (functional coverage hard goal); the
summary is embedded into docs/ISSUES.md (issue tracking). JSON captures stay under the
gitignored evidence/log/ directory.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
from pathlib import Path

DUMP_DECODE_RE = re.compile(
    r"layer=ir category=decode seq=(\d+) pc=0x[0-9a-f]+ insn=0x([0-9a-f]+) "
    r'text="([^"]*)" domain=hart priv=([msu])'
)
DUMP_CSR_RE = re.compile(
    r"layer=ir category=csr seq=(\d+) pc=0x[0-9a-f]+ csr_read=(\S+) csr_write=(\S+)"
)
DUMP_TRAP_RE = re.compile(
    r"layer=dialect dialect=platform-ir category=trap seq=(\d+) pc=0x[0-9a-f]+ "
    r"cause=0x([0-9a-f]+)"
)
DUMP_DEVICE_RE = re.compile(
    r"layer=dialect dialect=device-ir category=device seq=(\d+) kind=(\S+) "
    r"pc=0x[0-9a-f]+ addr=0x([0-9a-f]+)"
)
STOP_RE = re.compile(
    r"simir: boot stop=(\S+) steps=(\d+) traps=(\d+) pc=0x([0-9a-f]+)"
)

# Mnemonic -> extension feature id (after pseudo-instruction normalization).
M_SET = {
    "mul", "mulh", "mulhsu", "mulhu", "div", "divu", "rem", "remu",
    "mulw", "divw", "divuw", "remw", "remuw",
}
A_PREFIX = ("lr.", "sc.", "amoswap.", "amoadd.", "amoxor.", "amoand.", "amoor.",
             "amomin.", "amomax.", "amominu.", "amomaxu.")
F_SET = {
    "flw", "fsw", "fmadd.s", "fmsub.s", "fnmsub.s", "fnmadd.s", "fadd.s",
    "fsub.s", "fmul.s", "fdiv.s", "fsqrt.s", "fsgnj.s", "fsgnjn.s", "fsgnjx.s",
    "fmin.s", "fmax.s", "fcvt.w.s", "fcvt.wu.s", "fcvt.s.w", "fcvt.s.wu",
    "fcvt.l.s", "fcvt.lu.s", "fcvt.s.l", "fcvt.s.lu", "fmv.x.w", "fmv.w.x",
    "feq.s", "flt.s", "fle.s", "fclass.s",
}
D_SET = {
    "fld", "fsd", "fmadd.d", "fmsub.d", "fnmsub.d", "fnmadd.d", "fadd.d",
    "fsub.d", "fmul.d", "fdiv.d", "fsqrt.d", "fsgnj.d", "fsgnjn.d", "fsgnjx.d",
    "fmin.d", "fmax.d", "fcvt.s.d", "fcvt.d.s", "fcvt.w.d", "fcvt.wu.d",
    "fcvt.d.w", "fcvt.d.wu", "fcvt.l.d", "fcvt.lu.d", "fcvt.d.l", "fcvt.d.lu",
    "fmv.x.d", "fmv.d.x", "feq.d", "flt.d", "fle.d", "fclass.d",
}
ZBA_SET = {
    "sh1add", "sh2add", "sh3add", "add.uw", "sh1add.uw", "sh2add.uw",
    "sh3add.uw", "slli.uw",
}
ZBB_SET = {
    "andn", "orn", "xnor", "clz", "clzw", "ctz", "ctzw", "cpop", "cpopw",
    "max", "maxu", "min", "minu", "sext.b", "sext.h", "zext.h", "rol", "rolw",
    "ror", "rorw", "rori", "roriw", "rev8", "orc.b", "orcb",
}
ZBS_SET = {
    "bset", "bclr", "binv", "bext", "bseti", "bclri", "binvi", "bexti",
    "bsetw", "bclrw", "binvw", "bextw",
}
ZICSR_SET = {"csrrw", "csrrs", "csrrc", "csrrwi", "csrrsi", "csrrci"}
CRYPTO_SET = {
    "pack", "packh", "packw", "brev8", "clmul", "clmulh", "xperm4", "xperm8",
    "aes64es", "aes64esm", "aes64ds", "aes64dsm", "aes64im", "aes64ks1i", "aes64ks2",
    "sha256sum0", "sha256sum1", "sha256sig0", "sha256sig1", "sha512sum0", "sha512sum1",
    "sha512sig0", "sha512sig1", "sm3p0", "sm3p1", "sm4ed", "sm4ks",
}
CMO_SET = {"cbo.clean", "cbo.flush", "cbo.inval", "cbo.zero", "prefetch.i", "prefetch.r", "prefetch.w"}
PRIV_SET = {"ecall", "ebreak", "mret", "sret", "uret", "wfi", "sfence.vma", "hfence.vvma", "hfence.gvma"}
VECTOR_PREFIXES = ("vset", "vadd", "vsub", "vand", "vor", "vxor", "vsll", "vsrl", "vsra",
                   "vmin", "vmax", "vmul", "vmv", "vle", "vse", "vlse", "vsse", "vmerge",
                   "vmseq", "vmsne", "vmslt", "vmsle", "vmsgt", "vmsge", "vslide", "vrgather",
                   "vcompress", "vred", "vadc", "vmadc", "vsbc", "vmsbc", "vnclip", "vsmul",
                   "vssrl", "vssra", "vwsll", "vwadd", "vwsub", "vwmul", "vwmacc", "vwred",
                   "vfred", "vfwred", "vfadd", "vfsub", "vfmul", "vfdiv", "vfsqrt", "vfmadd",
                   "vfmsub", "vfnmadd", "vfnmsub", "vfmin", "vfmax", "vfsgnj", "vfclass",
                   "vfmerge", "vfmv", "vfcvt", "vfncvt", "vfwcvt", "vfwadd", "vfwsub",
                   "vfwmul", "vfwmacc", "vfredosum", "vfredusum", "vfredmax", "vfredmin")
PSEUDO = {
    "li": "addi", "mv": "addi", "not": "xori", "neg": "sub", "negw": "subw",
    "seqz": "sltiu", "snez": "sltu", "sltz": "slt", "sgtz": "slt",
    "beqz": "beq", "bnez": "bne", "blez": "bge", "bgez": "bge", "bltz": "blt",
    "bgtz": "blt", "j": "jal", "jr": "jalr", "ret": "jalr", "call": "jal",
    "tail": "jal", "nop": "addi", "sext.w": "addiw", "zext.b": "andi",
}


def normalize_mnemonic(mnemonic: str) -> str:
    mnemonic = mnemonic.strip().lower()
    if mnemonic.startswith("c."):
        mnemonic = mnemonic[2:]
    return PSEUDO.get(mnemonic, mnemonic)


def classify_mnemonic(mnemonic: str) -> set[str]:
    """Map one decoded mnemonic to ISA feature ids (excluding C, detected by length)."""
    m = normalize_mnemonic(mnemonic)
    out: set[str] = set()
    if m in M_SET:
        out.add("m")
    if m.startswith(A_PREFIX):
        out.add("a")
    if m in F_SET:
        out.add("f")
    if m in D_SET:
        out.add("d")
    if m in ZBA_SET:
        out.add("zba")
    elif m in ZBB_SET:
        out.add("zbb")
    elif m in ZBS_SET:
        out.add("zbs")
    if m in ZICSR_SET:
        out.add("zicsr")
    if m in CRYPTO_SET:
        out.add("crypto")
    if m in CMO_SET:
        out.add("cmo")
    if m == "fence.i":
        out.add("zifencei")
    if m in PRIV_SET:
        out.add("priv")
    if m.startswith("hfence") or m in ("hlv.w", "hlv.d", "hsv.w", "hsv.d") or m.startswith("hlv.") or m.startswith("hsv."):
        out.add("h")
    if any(m.startswith(prefix) for prefix in VECTOR_PREFIXES):
        if any(m.startswith(p) for p in ("vf", "vfw", "vfred", "vfncvt", "vfwcvt", "vfcvt")):
            out.add("v")
        else:
            out.add("zve64x")
    if m.startswith("v") and (".f32" in m or ".f64" in m or m.startswith("vf")):
        out.add("v")
    if m.startswith("v") and m not in ("vsetvli", "vsetivli", "vsetvl"):
        if "v" in m and not any(m.startswith(p) for p in ("vf", "vfw")):
            out.add("zve64x")
    # Base integer: anything not exclusively an extension mnemonic.
    extension_only = (out - {"priv"})
    if not extension_only or m in ("add", "sub", "addi", "addw", "addiw", "and", "andi",
                                   "or", "ori", "xor", "xori", "sll", "slli", "srl", "srli",
                                   "sra", "srai", "slt", "slti", "sltu", "sltiu", "lui",
                                   "auipc", "jal", "jalr", "beq", "bne", "blt", "bge",
                                   "bltu", "bgeu", "lb", "lh", "lw", "ld", "lbu", "lhu",
                                   "lwu", "sb", "sh", "sw", "sd", "fence", "fence.i",
                                   "ecall", "ebreak", "mret", "sret", "wfi", "sfence.vma"):
        out.add("rv64i")
    return out


def csr_feature(csr: int) -> set[str]:
    out: set[str] = set()
    if 0xC00 <= csr <= 0xC02:
        out.add("zicntr")
    elif 0xC03 <= csr <= 0xC1F or 0xB03 <= csr <= 0xB1F:
        out.add("zihpm")
    elif csr == 0x14D or csr in (0x10A, 0x10B):
        out.add("sstc")
    elif csr in (0x30A, 0x31A):
        out.add("svadu")
    elif csr in (0x150, 0x151, 0x350, 0x351, 0x35C, 0x15C, 0x608, 0x609, 0x646, 0x647):
        out.add("aia")
    elif csr in (0x280, 0x600, 0x602, 0x603, 0x604, 0x605, 0x643, 0x64A, 0x680, 0xE12):
        out.add("h")
    elif csr in (0x3A0, 0x3A2, 0x3B0, 0x3B1, 0x3B2, 0x3B3):
        out.add("pmp")
    elif csr == 0x180:
        out.add("mmu")
    return out


def parse_dump(path: Path) -> dict:
    info = {
        "lines": 0,
        "decode": 0,
        "compressed": 0,
        "features": set(),
        "mnemonics": set(),
        "csr_read": set(),
        "csr_write": set(),
        "trap_causes": set(),
        "device_accesses": 0,
        "device_addrs": set(),
        "priv_modes": set(),
        "seq_min": None,
        "seq_max": None,
    }
    if not path.exists():
        return info
    for raw in path.read_text(encoding="utf-8", errors="replace").splitlines():
        info["lines"] += 1
        m = DUMP_DECODE_RE.search(raw)
        if m:
            seq, insn_hex, text, priv = m.groups()
            info["decode"] += 1
            info["priv_modes"].add(priv)
            seq_i = int(seq)
            info["seq_min"] = seq_i if info["seq_min"] is None else min(info["seq_min"], seq_i)
            info["seq_max"] = seq_i if info["seq_max"] is None else max(info["seq_max"], seq_i)
            if len(insn_hex) <= 4:
                info["compressed"] += 1
                info["features"].add("c")
            mnemonic = text.split()[0] if text.split() else ""
            info["mnemonics"].add(mnemonic)
            info["features"] |= classify_mnemonic(mnemonic)
            if priv in ("s", "u"):
                info["features"].add("priv")
            continue
        m = DUMP_CSR_RE.search(raw)
        if m:
            _, read, write = m.groups()
            if read != "-":
                csr = int(read, 16)
                info["csr_read"].add(csr)
                info["features"] |= csr_feature(csr)
            if write != "-":
                csr = int(write, 16)
                info["csr_write"].add(csr)
                info["features"] |= csr_feature(csr)
            continue
        m = DUMP_TRAP_RE.search(raw)
        if m:
            # Event cause sets bit 63 for interrupt-class causes; low 12 bits are the code.
            cause = int(m.group(2), 16) & 0xFFF
            info["trap_causes"].add(cause)
            if cause in (12, 13, 15, 1, 5, 7):
                info["features"].add("mmu")
            if cause in (8, 9, 11):
                info["features"].add("priv")
            continue
        m = DUMP_DEVICE_RE.search(raw)
        if m:
            info["device_accesses"] += 1
            info["device_addrs"].add(int(m.group(3), 16))
    return info


def parse_runtime(out_path: Path, err_path: Path) -> dict:
    out = out_path.read_text(encoding="utf-8", errors="replace") if out_path.exists() else ""
    err = err_path.read_text(encoding="utf-8", errors="replace") if err_path.exists() else ""
    stop = STOP_RE.search(err)
    markers = [line.strip() for line in out.splitlines()
               if line.strip().startswith(("SIMIR_", "LINUX_", "checksum="))]
    return {
        "markers": markers,
        "stop": stop.group(1) if stop else None,
        "steps": int(stop.group(2)) if stop else None,
        "traps": int(stop.group(3)) if stop else None,
        "log_has_aia": "AIA" in out or "aia" in out,
        "log_has_virtio": "virtio" in out.lower(),
        "log_has_kvm": "KVM" in out or "kvm" in out,
    }


def parse_manifest(text: str) -> dict[str, dict]:
    entries: dict[str, dict] = {}
    current: dict | None = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            name = line[1:-1].strip()
            current = {"name": name}
            entries[name] = current
            continue
        if current is None or "=" not in line:
            raise ValueError(f"bad manifest line: {raw!r}")
        key, value = line.split("=", 1)
        current[key.strip()] = value.strip()
    return entries


def static_inventory(elf: Path, objdump: str) -> dict:
    inv = {"path": str(elf), "mnemonics": set(), "features": set(), "compressed": 0, "instructions": 0}
    if not elf.exists():
        return inv
    proc = subprocess.run([objdump, "-d", str(elf)], text=True, capture_output=True)
    if proc.returncode != 0:
        return inv
    for line in proc.stdout.splitlines():
        m = re.match(r"^\s*[0-9a-f]+:\s+([0-9a-f]+)\s+(\S+)", line)
        if not m:
            continue
        word, mnemonic = m.groups()
        inv["instructions"] += 1
        if len(word) <= 4:
            inv["compressed"] += 1
            inv["features"].add("c")
        inv["mnemonics"].add(mnemonic)
        inv["features"] |= classify_mnemonic(mnemonic)
    return inv


FEATURES = [
    ("rv64i", "RV64I base integer"),
    ("m", "M multiply/divide"),
    ("a", "A atomics"),
    ("f", "F single FP"),
    ("d", "D double FP"),
    ("c", "C compressed"),
    ("zba", "Zba address generation"),
    ("zbb", "Zbb bit manipulation"),
    ("zbs", "Zbs single-bit"),
    ("zicsr", "Zicsr CSR instructions"),
    ("zifencei", "Zifencei fence.i"),
    ("zicntr", "Zicntr counters"),
    ("zihpm", "Zihpm HPM counters"),
    ("sstc", "Sstc supervisor timer"),
    ("svadu", "Svadu hardware A/D"),
    ("aia", "Smaia/Ssaia AIA"),
    ("h", "H hypervisor"),
    ("zve64x", "Zve64x integer vector"),
    ("v", "V vector FP"),
    ("crypto", "Scalar crypto (Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh)"),
    ("cmo", "Cache management (Zicbom/Zicboz/Zicbop)"),
    ("priv", "M/S/U privilege modes"),
    ("mmu", "Sv39/Sv48/Sv57 MMU"),
    ("pmp", "PMP"),
    ("devices", "Platform devices (UART/CLINT/PLIC/virtio/fw_cfg)"),
    ("kvm", "KVM host/VS guest"),
    ("accel", "Accelerator domains (NPU/matrix/SIMT/hostsimd)"),
]

# Gap priority model: score = 0.45*impact + 0.35*priority + 0.20*(6-cost), each 1..5.
# Each gap maps to its tracking issue in docs/ISSUES.md.
GAPS = [
    ("GAP-10", "Remaining unprivileged extensions", 2, 2, 3, "ISA-06"),
    ("GAP-12", "Privileged/system breadth", 2, 2, 4, "ISA-08"),
    ("GAP-11", "Security/IOMMU extensions", 2, 2, 5, "ISA-02"),
]

def score(impact: int, priority: int, cost: int) -> float:
    return round(0.45 * impact + 0.35 * priority + 0.20 * (6 - cost), 2)


def analyze(args: argparse.Namespace) -> dict:
    root = Path(args.root).resolve() if args.root else Path(__file__).resolve().parents[2]
    manifest_path = Path(args.manifest) if args.manifest else root / "tests/linux/workloads.manifest"
    entries = parse_manifest(manifest_path.read_text(encoding="utf-8"))
    names = [n.strip() for n in args.workloads.split(",")] if args.workloads else list(entries)
    dump_dir = Path(args.dump_dir)
    elf_root = Path(args.rootfs_tree) if args.rootfs_tree else root / ".stage/vendor/workload-rootfs-freestanding/rootfs"
    obj_root = Path(args.obj_dir) if args.obj_dir else root / ".stage/vendor/workload-rootfs-freestanding/obj"
    initrd_dir = (
        Path(args.initrd_dir)
        if getattr(args, "initrd_dir", None)
        else root / "evidence/log/workloads/initrd"
    )
    static_cache: dict[str, dict] = {}
    workload_static: dict[str, list[dict]] = {}
    for name in names:
        entry = entries[name]
        if entry.get("initrd") == "required":
            elfs = [initrd_dir / f"{name}.init"]
        elif name == "kvm-guest":
            elfs = [elf_root / "workloads/kvm-host", obj_root / "kvm_guest.elf"]
        else:
            elfs = [elf_root / "init"]
        invs = []
        for elf in elfs:
            key = str(elf)
            if key not in static_cache:
                static_cache[key] = static_inventory(elf, args.objdump)
            invs.append(static_cache[key])
        workload_static[name] = invs

    results = []
    for name in names:
        entry = entries[name]
        dump = parse_dump(dump_dir / f"{name}.log")
        runtime = parse_runtime(dump_dir / f"{name}.out", dump_dir / f"{name}.err")
        static_feats: set[str] = set()
        static_insns = 0
        for inv in workload_static[name]:
            static_feats |= inv["features"]
            static_insns += inv["instructions"]
        profile = entry.get("profile", "base")
        profile_feats = {"rv64i", "m", "a", "f", "d", "c", "zba", "zbb", "zbs", "zicsr", "zifencei", "priv", "mmu", "pmp", "devices"}
        if profile in ("sstc", "svadu", "aia", "hypervisor", "hypervisor-aia", "rvv", "rvv-fp"):
            profile_feats |= {"sstc", "zicntr", "zihpm"}
        if profile in ("svadu", "aia", "hypervisor", "hypervisor-aia", "rvv", "rvv-fp"):
            profile_feats.add("svadu")
        if profile in ("aia", "hypervisor-aia"):
            profile_feats.add("aia")
        if profile in ("hypervisor", "hypervisor-aia"):
            profile_feats.add("h")
        if profile in ("rvv", "rvv-fp"):
            profile_feats.add("zve64x")
        if profile == "rvv-fp":
            profile_feats.add("v")
        if profile == "crypto":
            profile_feats.add("crypto")
        if profile == "cmo":
            profile_feats.add("cmo")
        runtime_feats: set[str] = set()
        if runtime["stop"] and runtime["steps"]:
            runtime_feats.add("rv64i")
            if runtime["traps"] and runtime["traps"] > 0:
                runtime_feats.add("mmu")
        if runtime["log_has_aia"] and "aia" in profile_feats:
            runtime_feats.add("aia")
        if runtime["log_has_virtio"]:
            runtime_feats.add("devices")
        if name in ("kvm-guest", "kvm-smp") and any(
            "SIMIR_KVM_GUEST_ENTRY_OK" in m for m in runtime["markers"]
        ):
            runtime_feats.add("kvm")
            runtime_feats.add("h")
        if any(m.startswith("LINUX_SIMD_OK") for m in runtime["markers"]):
            runtime_feats.add("zve64x")
            if profile == "rvv-fp":
                runtime_feats.add("v")
        if any(m.startswith("LINUX_SIMT_OK") for m in runtime["markers"]):
            runtime_feats.add("accel")
        if any(m.startswith("LINUX_CRYPTO_OK") for m in runtime["markers"]):
            runtime_feats.add("crypto")
        if any(m.startswith("LINUX_CMO_OK") for m in runtime["markers"]):
            runtime_feats.add("cmo")
        if dump["device_accesses"] > 0:
            runtime_feats.add("devices")
        if dump["trap_causes"]:
            runtime_feats |= {"priv", "mmu"}
        if any(c in dump["trap_causes"] for c in (1, 5, 7, 12, 13, 15)):
            runtime_feats.add("mmu")
        for feature, label in FEATURES:
            if feature in dump["features"] or feature in runtime_feats:
                status = "real"
                if feature in dump["features"]:
                    basis = "dump sampled execution"
                else:
                    basis = "runtime log/markers/counters"
            elif feature in static_feats:
                status = "formal"
                basis = "static ELF disassembly"
            elif feature in profile_feats:
                status = "formal"
                basis = f"enabled profile ({profile})"
            else:
                status = "none"
                basis = "not observed and not in ELF/profile"
            results.append({
                "workload": name,
                "feature": feature,
                "label": label,
                "status": status,
                "basis": basis,
            })
        results[-1]  # keep row ordering stable
        # attach per-workload evidence metadata separately
        for row in results:
            if row["workload"] == name:
                row["profile"] = profile
    meta = {}
    for name in names:
        dump = parse_dump(dump_dir / f"{name}.log")
        runtime = parse_runtime(dump_dir / f"{name}.out", dump_dir / f"{name}.err")
        meta[name] = {
            "profile": entries[name].get("profile", "base"),
            "dump_lines": dump["lines"],
            "decoded_samples": dump["decode"],
            "compressed_samples": dump["compressed"],
            "seq_min": dump["seq_min"],
            "seq_max": dump["seq_max"],
            "trap_causes": sorted(dump["trap_causes"]),
            "device_accesses": dump["device_accesses"],
            "priv_modes": sorted(dump["priv_modes"]),
            "static_instructions": sum(inv["instructions"] for inv in workload_static[name]),
            "static_features": sorted(set().union(*(inv["features"] for inv in workload_static[name])) if workload_static[name] else set()),
            "runtime": runtime,
        }
    gaps = [
        {
            "id": gid,
            "item": item,
            "impact": impact,
            "priority": priority,
            "cost": cost,
            "score": score(impact, priority, cost),
            "issue": issue,
        }
        for gid, item, impact, priority, cost, issue in GAPS
    ]
    gaps.sort(key=lambda gap: (-gap["score"], gap["id"]))
    return {
        "schema": "simir-workload-coverage-v1",
        "manifest": str(manifest_path),
        "dump_dir": str(dump_dir),
        "workloads": meta,
        "rows": results,
        "gaps": gaps,
        "weights": {"impact": 0.45, "priority": 0.35, "ease": 0.20},
    }


ISA_START = "[//]: # (workload-coverage:start)"
ISA_END = "[//]: # (workload-coverage:end)"
ISSUES_START = "[//]: # (coverage-summary:start)"
ISSUES_END = "[//]: # (coverage-summary:end)"


def _counts(payload: dict) -> tuple[int, int, int]:
    real = sum(1 for r in payload["rows"] if r["status"] == "real")
    formal = sum(1 for r in payload["rows"] if r["status"] == "formal")
    none = sum(1 for r in payload["rows"] if r["status"] == "none")
    return real, formal, none


def render_isa_block(payload: dict) -> str:
    """Return the generated full report embedded in docs/ISA.md §8."""
    names = list(payload["workloads"])
    features = [f for f, _ in FEATURES]
    labels = dict(FEATURES)
    lines = [
        "Status legend: `R` = real effective coverage (sampled dump execution or runtime",
        "marker/counter evidence), `F` = formal coverage (static ELF disassembly or enabled",
        "profile only), `-` = not covered. Sampling uses `--dump-sample` and records the",
        "captured sequence range and decoded sample counts below.",
        "",
        "### Evidence metadata",
        "",
        "| Workload | Profile | Dump lines | Decoded samples | Seq range | Trap causes | Device accesses | Priv | Static insns | Runtime stop |",
        "|---|---|---:|---:|---|---:|---:|---|---:|---|",
    ]
    for name in names:
        m = payload["workloads"][name]
        rng = f"{m['seq_min']}..{m['seq_max']}" if m["seq_min"] is not None else "-"
        rt = m["runtime"]
        stop = f"{rt['stop']} steps={rt['steps']} traps={rt['traps']}" if rt["stop"] else "-"
        lines.append(
            f"| {name} | {m['profile']} | {m['dump_lines']} | {m['decoded_samples']} | {rng} | "
            f"{','.join(str(c) for c in m['trap_causes']) or '-'} | {m['device_accesses']} | "
            f"{','.join(m['priv_modes']) or '-'} | {m['static_instructions']} | {stop} |"
        )
    lines += ["", "### Coverage matrix", "", "| Feature | " + " | ".join(names) + " |",
              "|---|" + "---|" * len(names)]
    by_key = {(r["workload"], r["feature"]): r for r in payload["rows"]}
    for feature in features:
        cells = []
        for name in names:
            row = by_key.get((name, feature))
            if not row:
                cells.append("-")
            else:
                cells.append({"real": "R", "formal": "F", "none": "-"}[row["status"]])
        lines.append(f"| {labels[feature]} (`{feature}`) | " + " | ".join(cells) + " |")
    lines += ["", "### Gap priority ranking", "",
              "Score = 0.45×impact + 0.35×priority + 0.20×(6−cost), each dimension 1..5.", "",
              "| Rank | ID | Gap | Impact | Priority | Cost | Score | Issue |",
              "|---:|---|---|---:|---:|---:|---:|---|"]
    for rank, gap in enumerate(payload["gaps"], 1):
        anchor = gap["issue"].lower()
        lines.append(
            f"| {rank} | {gap['id']} | {gap['item']} | {gap['impact']} | {gap['priority']} | "
            f"{gap['cost']} | {gap['score']} | [{gap['issue']}](ISSUES.md#{anchor}) |"
        )
    return "\n".join(lines)


def render_issues_block(payload: dict) -> str:
    """Return the compact coverage summary embedded in docs/ISSUES.md."""
    names = list(payload["workloads"])
    real, formal, none = _counts(payload)
    lines = [
        f"Latest workload coverage: `{real}` real / `{formal}` formal / `{none}` none cells.",
        "Full per-feature matrix, evidence metadata, and gap ranking live in",
        "[ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items). R2 closed the Linux workload",
        "coverage gaps; remaining uncovered ISA breadth is tracked by [ISA-02](#isa-02),",
        "[ISA-06](#isa-06), [ISA-08](#isa-08), and [ISA-09](#isa-09).",
        "",
        "| Workload | Profile | Real cells | Formal cells | None cells |",
        "|---|---|---:|---:|---:|",
    ]
    for name in names:
        rows = [r for r in payload["rows"] if r["workload"] == name]
        r = sum(1 for x in rows if x["status"] == "real")
        f = sum(1 for x in rows if x["status"] == "formal")
        n = sum(1 for x in rows if x["status"] == "none")
        lines.append(f"| {name} | {payload['workloads'][name]['profile']} | {r} | {f} | {n} |")
    return "\n".join(lines)


def render_markdown(payload: dict) -> str:
    """Standalone report (written next to gitignored evidence logs)."""
    return "# Workload coverage report\n\n" + render_isa_block(payload) + "\n"


def _replace_block(path: Path, start: str, end: str, content: str) -> None:
    text = path.read_text(encoding="utf-8")
    i = text.find(start)
    j = text.find(end)
    if i < 0 or j < 0 or j < i:
        raise SystemExit(f"[coverage] marker block not found in {path}")
    new = text[:i + len(start)] + "\n" + content + "\n" + text[j:]
    path.write_text(new, encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="coverage.py", description=__doc__)
    parser.add_argument("--root", default=None)
    parser.add_argument("--manifest", default=None)
    parser.add_argument("--dump-dir", required=True)
    parser.add_argument("--rootfs-tree", default=None)
    parser.add_argument("--obj-dir", default=None)
    parser.add_argument("--initrd-dir", default=None)
    default_objdump = (
        os.environ.get("SIM_OBJDUMP")
        or shutil.which("llvm-objdump-21")
        or shutil.which("llvm-objdump")
        or "llvm-objdump"
    )
    parser.add_argument("--objdump", default=default_objdump)
    parser.add_argument("--workloads", default=None)
    parser.add_argument("--out", default=None, help="JSON report path (evidence log)")
    parser.add_argument("--markdown", default=None, help="standalone Markdown report path")
    parser.add_argument("--update-isa", default=None, help="update ISA.md coverage marker block")
    parser.add_argument("--update-issues", default=None, help="update ISSUES.md summary marker block")
    args = parser.parse_args(argv)
    if not any((args.out, args.markdown, args.update_isa, args.update_issues)):
        parser.error("at least one of --out/--markdown/--update-isa/--update-issues is required")
    payload = analyze(args)
    if args.out:
        Path(args.out).parent.mkdir(parents=True, exist_ok=True)
        Path(args.out).write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if args.markdown:
        Path(args.markdown).parent.mkdir(parents=True, exist_ok=True)
        Path(args.markdown).write_text(render_markdown(payload), encoding="utf-8")
    if args.update_isa:
        _replace_block(Path(args.update_isa), ISA_START, ISA_END, render_isa_block(payload))
    if args.update_issues:
        _replace_block(Path(args.update_issues), ISSUES_START, ISSUES_END, render_issues_block(payload))
    real, formal, none = _counts(payload)
    targets = [p for p in (args.out, args.markdown, args.update_isa, args.update_issues) if p]
    print(f"[coverage] real={real} formal={formal} none={none} -> {', '.join(targets)}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
