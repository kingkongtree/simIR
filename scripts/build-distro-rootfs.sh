#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# COV-12 distro rootfs builder: Debian trixie riscv64 runtime rootfs with glibc 2.41,
# dash, busybox-static, zlib/zstd/lzma shared libraries, and a dynamically linked
# glibc probe compiled with clang/LLD against the pinned glibc/gcc dev sysroot.
#
# Usage: scripts/build-distro-rootfs.sh <out-dir> [--skip-fetch]
#   Default out-dir: .stage/vendor/distro-rootfs
#   Output: <out-dir>/sysroot/ (dev headers/libs), <out-dir>/rootfs/ (runtime tree),
#           <out-dir>/rootfs.ext4 (64 MiB deterministic ext4, fixed UUID/hash seed).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
OUT="${1:?usage: build-distro-rootfs.sh <out-dir> [--skip-fetch]}"
SKIP_FETCH="${2:-}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
DEBS="$OUT/debs"
if [ "$SKIP_FETCH" != "--skip-fetch" ]; then
    bash "$ROOT/scripts/fetch-distro-rootfs.sh" "$DEBS"
fi
[ -d "$DEBS" ] || { echo "missing $DEBS (run scripts/fetch-distro-rootfs.sh)" >&2; exit 1; }

CC="${SIM_CC:?SIM_CC (clang 21) not found; set SIM_CC}"
LLD="${SIM_LLD:?SIM_LLD (ld.lld 21) not found; set SIM_LLD}"
[ -x "$CC" ] && [ -x "$LLD" ] || { echo "missing clang/lld ($CC, $LLD)" >&2; exit 1; }
LLD_DIR="$OUT/.lld-bin"
mkdir -p "$LLD_DIR"
ln -sf "$LLD" "$LLD_DIR/ld.lld"
export PATH="$LLD_DIR:$PATH"

deb_of() {
    local pattern="$1"
    local found=()
    while IFS= read -r path; do found+=("$path"); done < <(find "$DEBS" -maxdepth 1 -name "$pattern" -type f | sort)
    [ "${#found[@]}" -eq 1 ] || { echo "expected one package for $pattern, got ${#found[@]}" >&2; exit 1; }
    printf '%s\n' "${found[0]}"
}

rm -rf "$OUT/sysroot" "$OUT/rootfs"
mkdir -p "$OUT/sysroot" "$OUT/rootfs"

# Compile-time glibc/gcc sysroot: glibc headers/start files, kernel headers and libgcc dev.
for pkg in \
    "base-files_13.8+deb13u8_riscv64.deb" \
    "libc6_2.41-12+deb13u5_riscv64.deb" \
    "libc6-dev_2.41-12+deb13u5_riscv64.deb" \
    "linux-libc-dev_6.12.117-1_all.deb" \
    "libgcc-s1_14.2.0-19_riscv64.deb" \
    "libgcc-14-dev_14.2.0-19_riscv64.deb"; do
    dpkg-deb -x "$(deb_of "$pkg")" "$OUT/sysroot"
done

# Runtime distro subset: glibc, libgcc_s, base-files, dash, busybox-static and middleware libs.
for pkg in \
    "base-files_13.8+deb13u8_riscv64.deb" \
    "libc6_2.41-12+deb13u5_riscv64.deb" \
    "libgcc-s1_14.2.0-19_riscv64.deb" \
    "dash_0.5.12-12_riscv64.deb" \
    "busybox-static_1.37.0-6+b9_riscv64.deb" \
    "zlib1g_1.3.dfsg+really1.3.1-1+deb13u1_riscv64.deb" \
    "libzstd1_1.5.7+dfsg-1_riscv64.deb" \
    "liblzma5_5.8.1-1+deb13u2_riscv64.deb"; do
    dpkg-deb -x "$(deb_of "$pkg")" "$OUT/rootfs"
done

# Dynamic glibc probe compiled with clang/LLD against the pinned Debian dev sysroot.
"$CC" --target=riscv64-unknown-linux-gnu \
    --sysroot="$OUT/sysroot" --gcc-toolchain="$OUT/sysroot/usr" \
    -march=rv64gc -mabi=lp64d -O2 -fno-ident -Wl,--build-id=none -fuse-ld=lld \
    -o "$OUT/rootfs/usr/bin/distro_probe" \
    "$ROOT/tests/linux/workloads/distro_probe.c"

# Busybox applet links (sh stays dash from the dash package).
for app in cat ls awk sed grep sort sha256sum uname printf echo sleep poweroff reboot \
           mount mknod mkdir dmesg head wc tr cut find tar gzip; do
    ln -sf busybox "$OUT/rootfs/usr/bin/$app"
done

cat > "$OUT/rootfs/init" <<'EOF'
#!/bin/sh
set -eu
PATH=/bin:/sbin:/usr/bin:/usr/sbin
echo "SIMIR_DISTRO_BEGIN debian $(cat /etc/debian_version) arch=$(uname -m)"
echo "SIMIR_DISTRO_SHELL $(printf 'simir distro shell fixture\n' | sha256sum | cut -d' ' -f1)"
/usr/bin/distro_probe
echo "SIMIR_DISTRO_OK"
poweroff -f || true
EOF
chmod 0755 "$OUT/rootfs/init"

# Deterministic tree metadata, then ext4 image with fixed UUID and hash seed.
find "$OUT/rootfs" -exec touch -h -d @0 {} +
IMG="$OUT/rootfs.ext4"
rm -f -- "$IMG"
truncate -s 64M "$IMG"
SOURCE_DATE_EPOCH=0 E2FSPROGS_FAKE_TIME=1 mkfs.ext4 -q -F -b 1024 \
    -U 00000000-0000-0000-0000-000000000003 \
    -E hash_seed=00000000-0000-0000-0000-000000000004 \
    -d "$OUT/rootfs" "$IMG"
echo "rootfs: $IMG ($(stat -c %s "$IMG") bytes)"
sha256sum "$OUT/rootfs/usr/bin/distro_probe" "$IMG"
