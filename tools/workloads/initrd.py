#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Build deterministic initramfs payloads for R2 Linux workloads (SMP/SIMT/SIMD/crypto-zk),
the COV-13 real-data workload, and the HOST-01 KVM rtos guest workload.

Compiles `tests/linux/workloads/<name>.c` + `runtime.c` with clang/LLD into a static
freestanding ELF and packs a reproducible newc cpio archive containing `/init` and the
standard empty directories (`dev`, `proc`, `sys`, `tmp`). `realdata` additionally packs the
pinned public-domain Project Gutenberg eBook #11 text as `/data/corpus.txt` after verifying
its byte count and SHA-256; the dataset lives outside the repository and is located through
`--dataset` or `SIM_REALDATA_DATASET`. The frozen ext4 rootfs asset is not touched, so
existing workload pins stay unchanged. Tool discovery uses SIM_CC/SIM_LLD (scripts/env.sh)
with clang-21/ld.lld fallbacks; missing tools fail closed.

The `kvm-rtos` name compiles the HOST-01 Linux KVM host init (tests/linux/workloads/
kvm_rtos_init.c) as /init and the VS guest OS runtime (tests/linux/workloads/
kvm_rtos_guest.S) as the flat guest payload /data/kvm-guest.bin at guest physical
0x80000000; nothing in the frozen ext4 rootfs is touched.

Usage: tools/workloads/initrd.py build --name simd|smp|simt|crypto-zk|cmo|realdata|pcie|kvm-rtos --out-dir DIR
       [--root DIR] [--dataset PATH]
Writes DIR/<name>.init (ELF) and DIR/<name>.cpio and prints their hashes.
"""
from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import subprocess
import sys
from pathlib import Path

BASE_MARCH = "rv64imafdc_zicsr_zifencei_zba_zbb_zbs"
V_MARCH = "rv64imafdcv_zicsr_zifencei_zba_zbb_zbs"
CRYPTO_MARCH = BASE_MARCH + "_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh"
CMO_MARCH = BASE_MARCH + "_zicbom_zicboz_zicbop"
EXTRA_MARCH = {
    "simd": V_MARCH,
    "simt": V_MARCH,
    "smp": BASE_MARCH,
    "crypto-zk": CRYPTO_MARCH,
    "cmo": CMO_MARCH,
    "realdata": BASE_MARCH,
    "pcie": BASE_MARCH,
}
# COV-13 pinned real-data asset: Project Gutenberg eBook #11 (public domain).
REALDATA_SHA256 = "a3a27f8edbf7fcd9b8ba8435494440e24952deaa3e2f2d65192d4cb7ca403754"
REALDATA_BYTES = 151191
REALDATA_PATH = "data/corpus.txt"
KVM_MARCH = "rv64imafdc_zicsr_zifencei_zba_zbb_zbs"
KVM_GUEST_DEST = "data/kvm-guest.bin"


def locate_env(env_name: str, names: tuple[str, ...]) -> str | None:
    value = os.environ.get(env_name)
    if value:
        return value
    for name in names:
        path = shutil.which(name)
        if path:
            return path
    return None


def newc_entry(name: str, ino: int, mode: int, data: bytes = b"", rdevmajor: int = 0, rdevminor: int = 0) -> bytes:
    namesize = len(name) + 1
    header = (
        "070701"
        + "".join(
            f"{value:08x}"
            for value in (
                ino,
                mode,
                0,  # uid
                0,  # gid
                2 if mode & 0o040000 else 1,  # nlink
                0,  # mtime
                len(data),
                0,  # devmajor
                0,  # devminor
                rdevmajor,
                rdevminor,
                namesize,
                0,  # check
            )
        )
    ).encode("ascii")
    out = header + name.encode("utf-8") + b"\0"
    out += b"\0" * ((4 - len(out) % 4) % 4)
    out += data
    out += b"\0" * ((4 - len(data) % 4) % 4)
    return out


def pack_initrd(init_elf: bytes, extra_files: list[tuple[str, bytes]] | None = None) -> bytes:
    entries = [
        (".", 1, 0o040755, b"", 0, 0),
        ("dev", 2, 0o040755, b"", 0, 0),
        ("proc", 3, 0o040755, b"", 0, 0),
        ("sys", 4, 0o040755, b"", 0, 0),
        ("tmp", 5, 0o040755, b"", 0, 0),
        ("init", 6, 0o100755, init_elf, 0, 0),
        ("dev/mem", 7, 0o020600, b"", 1, 1),
        ("dev/null", 8, 0o020666, b"", 1, 3),
    ]
    if extra_files:
        entries.append(("data", 9, 0o040755, b"", 0, 0))
        for ino, (path, data) in enumerate(extra_files, start=10):
            entries.append((path, ino, 0o100644, data, 0, 0))
    out = b"".join(newc_entry(*entry) for entry in entries)
    out += newc_entry("TRAILER!!!", 0, 0)
    return out


def compile_checked(cmd: list[str], what: str) -> None:
    proc = subprocess.run(cmd, text=True, capture_output=True)
    if proc.returncode != 0:
        raise RuntimeError(f"{what} failed: {proc.stderr.strip()[-400:]}")


def build_kvm_rtos(root: Path, out_dir: Path, cc: str, lld: str) -> tuple[Path, Path]:
    objcopy = locate_env("SIM_OBJCOPY", ("llvm-objcopy-21", "llvm-objcopy"))
    if not objcopy:
        raise RuntimeError("missing llvm-objcopy for kvm-rtos build")
    wdir = root / "tests" / "linux" / "workloads"
    obj_dir = out_dir / "obj-kvm-rtos"
    obj_dir.mkdir(parents=True, exist_ok=True)
    host_obj = obj_dir / "kvm_rtos_init.o"
    compile_checked(
        [
            cc,
            "--target=riscv64-unknown-linux-gnu",
            f"-march={KVM_MARCH}",
            "-mabi=lp64d",
            "-O2",
            "-nostdlib",
            "-ffreestanding",
            "-fno-pic",
            "-fno-stack-protector",
            "-fno-builtin",
            "-c",
            str(wdir / "kvm_rtos_init.c"),
            "-o",
            str(host_obj),
        ],
        "compile kvm_rtos_init.c",
    )
    init_path = out_dir / "kvm-rtos.init"
    init_tmp = out_dir / "kvm-rtos.init.tmp"
    compile_checked(
        [
            lld,
            "-m",
            "elf64lriscv",
            "-static",
            "--no-relax",
            "-e",
            "_start",
            "-o",
            str(init_tmp),
            str(host_obj),
        ],
        "link kvm-rtos init",
    )
    init_tmp.replace(init_path)
    guest_obj = obj_dir / "kvm_rtos_guest.o"
    compile_checked(
        [
            cc,
            "--target=riscv64-unknown-elf",
            "-march=rv64gc",
            "-mabi=lp64",
            "-mcmodel=medany",
            "-mno-relax",
            "-O2",
            "-nostdlib",
            "-ffreestanding",
            "-fno-pic",
            "-fno-stack-protector",
            "-c",
            str(wdir / "kvm_rtos_guest.S"),
            "-o",
            str(guest_obj),
        ],
        "compile kvm_rtos_guest.S",
    )
    guest_elf = obj_dir / "kvm_rtos_guest.elf"
    compile_checked(
        [
            lld,
            "-m",
            "elf64lriscv",
            "--no-relax",
            "-Ttext=0x80000000",
            "-e",
            "_start",
            "-o",
            str(guest_elf),
            str(guest_obj),
        ],
        "link kvm_rtos_guest",
    )
    guest_bin = obj_dir / "kvm-guest.bin"
    compile_checked(
        [objcopy, "-O", "binary", str(guest_elf), str(guest_bin)],
        "objcopy kvm_rtos_guest",
    )
    guest_bytes = guest_bin.read_bytes()
    if not guest_bytes or len(guest_bytes) >= 0x10000:
        raise RuntimeError(f"kvm-rtos guest payload size invalid: {len(guest_bytes)}")
    cpio_path = out_dir / "kvm-rtos.cpio"
    cpio_path.write_bytes(pack_initrd(init_path.read_bytes(), [(KVM_GUEST_DEST, guest_bytes)]))
    return cpio_path, init_path


def build_initrd(name: str, out_dir: Path, root: Path, dataset: Path | None = None) -> tuple[Path, Path]:
    if name not in EXTRA_MARCH and name != "kvm-rtos":
        raise ValueError(f"unknown initrd workload: {name}")
    cc = locate_env("SIM_CC", ("clang-21", "clang"))
    lld = locate_env("SIM_LLD", ("ld.lld-21", "ld.lld"))
    if not cc or not lld:
        raise RuntimeError("missing clang/ld.lld for initrd build")
    wdir = root / "tests" / "linux" / "workloads"
    out_dir.mkdir(parents=True, exist_ok=True)
    if name == "kvm-rtos":
        return build_kvm_rtos(root, out_dir, cc, lld)
    obj_dir = out_dir / f"obj-{name}"
    obj_dir.mkdir(parents=True, exist_ok=True)
    flags = [
        "--target=riscv64-unknown-linux-gnu",
        f"-march={EXTRA_MARCH[name]}",
        "-mabi=lp64d",
        "-O2",
        "-nostdlib",
        "-ffreestanding",
        "-fno-pic",
        "-fno-stack-protector",
        "-fno-builtin",
        "-I",
        str(wdir),
    ]
    runtime_o = obj_dir / "runtime.o"
    workload_o = obj_dir / f"{name}.o"
    for src, obj in ((wdir / "runtime.c", runtime_o), (wdir / f"{name}.c", workload_o)):
        proc = subprocess.run([cc, *flags, "-c", str(src), "-o", str(obj)], text=True, capture_output=True)
        if proc.returncode != 0:
            raise RuntimeError(f"compile failed for {src}: {proc.stderr.strip()[-400:]}")
    elf_path = out_dir / f"{name}.init"
    elf_tmp = out_dir / f"{name}.init.tmp"
    proc = subprocess.run(
        [lld, "-m", "elf64lriscv", "-static", "--no-relax", "-e", "_start", "-o", str(elf_tmp), str(runtime_o), str(workload_o)],
        text=True,
        capture_output=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"link failed for {name}: {proc.stderr.strip()[-400:]}")
    elf_bytes = elf_tmp.read_bytes()
    elf_tmp.replace(elf_path)
    extra_files: list[tuple[str, bytes]] | None = None
    if name == "realdata":
        if dataset is None:
            raise RuntimeError("realdata requires --dataset or SIM_REALDATA_DATASET")
        data = dataset.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        if len(data) != REALDATA_BYTES or digest != REALDATA_SHA256:
            raise RuntimeError(
                f"realdata dataset mismatch: bytes={len(data)} sha256={digest} "
                f"(want bytes={REALDATA_BYTES} sha256={REALDATA_SHA256})"
            )
        extra_files = [(REALDATA_PATH, data)]
    cpio_path = out_dir / f"{name}.cpio"
    cpio_path.write_bytes(pack_initrd(elf_bytes, extra_files))
    return cpio_path, elf_path


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="initrd.py", description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    build = sub.add_parser("build")
    build.add_argument("--name", choices=(*EXTRA_MARCH, "kvm-rtos"), required=True)
    build.add_argument("--out-dir", required=True)
    build.add_argument("--root", default=None)
    build.add_argument("--dataset", default=None)
    args = parser.parse_args(argv)
    root = Path(args.root).resolve() if args.root else Path(__file__).resolve().parents[2]
    dataset_arg = args.dataset or os.environ.get("SIM_REALDATA_DATASET")
    dataset = Path(dataset_arg) if dataset_arg else None
    try:
        cpio, elf = build_initrd(args.name, Path(args.out_dir), root, dataset)
    except (RuntimeError, ValueError, OSError) as error:
        print(f"[initrd] FAIL: {error}", file=sys.stderr)
        return 2
    print(
        f"[initrd] name={args.name} cpio={cpio} sha256={hashlib.sha256(cpio.read_bytes()).hexdigest()} "
        f"elf={elf} elf_sha256={hashlib.sha256(elf.read_bytes()).hexdigest()}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
