#!/usr/bin/env bash
# WORK-01 base rootfs builder: clang 21 + lld + rv64gc glibc sysroot -> ext4 rootfs image.
#
# Usage: scripts/build-workload-rootfs.sh <out-dir>
#   Produces <out-dir>/rootfs/ (tree) and <out-dir>/rootfs.ext4 (32 MiB, fixed UUID).
# Assets (env overrides):
#   SIM_CC                     clang (default /usr/lib/llvm-21/bin/clang)
#   SIM_LLD                    ld.lld (default toolchain/llvm/root/.../ld.lld)
#   SIM_OBJCOPY                llvm-objcopy (default /usr/lib/llvm-21/bin/llvm-objcopy)
#   SIM_WORKLOAD_SYSROOT       rv64gc glibc sysroot (xuantie v3.0.1, glibc 2.33, no V)
#   SIM_WORKLOAD_GCCLIB        matching libgcc.a directory
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:?usage: build-workload-rootfs.sh <out-dir>}"
CC="${SIM_CC:-/usr/lib/llvm-21/bin/clang}"
LLD="${SIM_LLD:-$ROOT/toolchain/llvm/root/usr/lib/llvm-21/bin/ld.lld}"
OBJCOPY="${SIM_OBJCOPY:-/usr/lib/llvm-21/bin/llvm-objcopy}"
SYSROOT="${SIM_WORKLOAD_SYSROOT:-$ROOT/../fvp/vendor-rem/xuantie-toolchain-v3.0.1-install/sysroot}"
GCCLIB="${SIM_WORKLOAD_GCCLIB:-$ROOT/../fvp/vendor-rem/xuantie-toolchain-v3.0.1-install/lib/gcc/riscv64-unknown-linux-gnu/14.1.1}"
for p in "$CC" "$LLD" "$OBJCOPY"; do
    [ -x "$p" ] || { echo "missing tool: $p" >&2; exit 1; }
done
for p in "$SYSROOT/lib/libc.so.6" "$SYSROOT/lib/ld-linux-riscv64-lp64d.so.1" \
         "$SYSROOT/usr/lib/crt1.o" "$GCCLIB/libgcc.a"; do
    [ -e "$p" ] || { echo "missing sysroot asset: $p" >&2; exit 1; }
done

mkdir -p "$OUT"
R="$OUT/rootfs"
OBJ="$OUT/obj"
rm -rf -- "$R" "$OBJ"
mkdir -p "$R/lib" "$R/proc" "$R/dev" "$R/workloads" "$OBJ" "$OUT/extra/gnu"
# The rv64gc sysroot omits the generated gnu/stubs-lp64d.h; an empty stub is valid
# (stub functions are legacy and never referenced by the workloads).
printf '/* empty rv64gc lp64d stubs overlay */\n' > "$OUT/extra/gnu/stubs-lp64d.h"

CFLAGS=(
    --target=riscv64-unknown-linux-gnu
    -march=rv64imafdc_zba_zbb_zbs
    -mabi=lp64d
    --sysroot="$SYSROOT"
    -isystem "$SYSROOT/usr/include"
    -isystem "$OUT/extra"
    -O2 -fPIC
)
for f in init llama2_int8 isp_conv crypto; do
    "$CC" "${CFLAGS[@]}" -c "$ROOT/tests/linux/workloads/$f.c" -o "$OBJ/$f.o"
done
"$LLD" -m elf64lriscv --dynamic-linker /lib/ld-linux-riscv64-lp64d.so.1 -o "$R/init" \
    "$SYSROOT/usr/lib/crt1.o" "$SYSROOT/usr/lib/crti.o" "$GCCLIB/crtbeginS.o" \
    "$OBJ/init.o" "$OBJ/llama2_int8.o" "$OBJ/isp_conv.o" "$OBJ/crypto.o" \
    "$SYSROOT/lib/libc.so.6" "$SYSROOT/usr/lib/libc_nonshared.a" \
    "$SYSROOT/lib/ld-linux-riscv64-lp64d.so.1" \
    -L "$GCCLIB" -lgcc "$GCCLIB/crtendS.o" "$SYSROOT/usr/lib/crtn.o"
cp "$SYSROOT/lib/ld-linux-riscv64-lp64d.so.1" "$SYSROOT/lib/libc.so.6" "$R/lib/"

# KVM host (static freestanding) and guest payload (flat binary at 0x80000000).
FREESTANDING=(
    --target=riscv64-unknown-elf -march=rv64gc -mabi=lp64 -mcmodel=medany -mno-relax
    -O2 -nostdlib -ffreestanding -fno-pic -fno-stack-protector
)
"$CC" "${FREESTANDING[@]}" -c "$ROOT/tests/linux/kvm_init.c" -o "$OBJ/kvm_init.o"
"$LLD" -m elf64lriscv --no-relax -Ttext=0x10000 -e _start -o "$R/workloads/kvm-host" "$OBJ/kvm_init.o"
"$CC" "${FREESTANDING[@]}" -c "$ROOT/tests/linux/kvm_guest.S" -o "$OBJ/kvm_guest.o"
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
