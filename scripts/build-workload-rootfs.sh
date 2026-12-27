#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# WORK-01 base rootfs builder: clang 21 + lld, freestanding static workloads (no libc/sysroot).
#
# Usage: scripts/build-workload-rootfs.sh <out-dir>
#   Produces <out-dir>/rootfs/ (tree) and <out-dir>/rootfs.ext4 (32 MiB, fixed UUID).
# Assets (env overrides; discovered through scripts/env.sh when unset):
#   SIM_CC       clang (LLVM 21)
#   SIM_LLD      ld.lld (LLVM 21)
#   SIM_OBJCOPY  llvm-objcopy (LLVM 21)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
OUT="${1:?usage: build-workload-rootfs.sh <out-dir>}"
CC="${SIM_CC:?SIM_CC (clang 21) not found; set SIM_CC}"
LLD="${SIM_LLD:?SIM_LLD (ld.lld 21) not found; set SIM_LLD}"
OBJCOPY="${SIM_OBJCOPY:?SIM_OBJCOPY (llvm-objcopy 21) not found; set SIM_OBJCOPY}"
for p in "$CC" "$LLD" "$OBJCOPY"; do
    [ -x "$p" ] || { echo "missing tool: $p" >&2; exit 1; }
done

mkdir -p "$OUT"
R="$OUT/rootfs"
OBJ="$OUT/obj"
rm -rf -- "$R" "$OBJ"
mkdir -p "$R/proc" "$R/dev" "$R/workloads" "$OBJ"

# Linux userspace workloads: static freestanding ELF, raw syscalls, no dynamic loader.
LINUX=(
    --target=riscv64-unknown-linux-gnu
    -march=rv64imafdc_zba_zbb_zbs
    -mabi=lp64d
    -O2 -nostdlib -ffreestanding -fno-pic -fno-stack-protector -fno-builtin
)
W="$ROOT/tests/linux/workloads"
for f in runtime init llama2_int8 isp_conv crypto llm_ops stack; do
    "$CC" "${LINUX[@]}" -c "$W/$f.c" -o "$OBJ/$f.o"
done
"$LLD" -m elf64lriscv -static -e _start -o "$R/init" \
    "$OBJ/runtime.o" "$OBJ/init.o" "$OBJ/llama2_int8.o" "$OBJ/isp_conv.o" "$OBJ/crypto.o" \
    "$OBJ/llm_ops.o" "$OBJ/stack.o"

# KVM host (static freestanding) and guest payload (flat binary at 0x80000000).
FREESTANDING=(
    --target=riscv64-unknown-elf -march=rv64gc -mabi=lp64 -mcmodel=medany -mno-relax
    -O2 -nostdlib -ffreestanding -fno-pic -fno-stack-protector
)
"$CC" "${FREESTANDING[@]}" -c "$W/kvm_init.c" -o "$OBJ/kvm_init.o"
"$LLD" -m elf64lriscv --no-relax -Ttext=0x10000 -e _start -o "$R/workloads/kvm-host" "$OBJ/kvm_init.o"
"$CC" "${FREESTANDING[@]}" -c "$W/kvm_guest.S" -o "$OBJ/kvm_guest.o"
"$LLD" -m elf64lriscv --no-relax -Ttext=0x80000000 -e _start -o "$OBJ/kvm_guest.elf" "$OBJ/kvm_guest.o"
"$OBJCOPY" -O binary "$OBJ/kvm_guest.elf" "$R/guest.bin"

# Deterministic tree metadata, then ext4 image with a fixed UUID and hash seed.
find "$R" -exec touch -h -d @0 {} +
IMG="$OUT/rootfs.ext4"
rm -f -- "$IMG"
truncate -s 32M "$IMG"
mkfs.ext4 -q -F -b 1024 \
    -U 00000000-0000-0000-0000-000000000001 \
    -E hash_seed=00000000-0000-0000-0000-000000000002 \
    -d "$R" "$IMG"
echo "rootfs: $IMG ($(stat -c %s "$IMG") bytes)"
