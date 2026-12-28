#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# COV-12 pinned Debian trixie riscv64 package fetch for the distro rootfs.
#
# Usage: scripts/fetch-distro-rootfs.sh [debs-dir]
#   Default debs-dir: .stage/vendor/distro-rootfs/debs
#   Every package is pinned to an exact filename and SHA-256; cached files are
#   re-verified and mismatches fail closed. SIM_DEBIAN_MIRROR overrides the Debian
#   mirror base URL (default https://deb.debian.org/debian).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:-$ROOT/.stage/vendor/distro-rootfs/debs}"
MIRROR="${SIM_DEBIAN_MIRROR:-https://deb.debian.org/debian}"
case "$MIRROR" in
    http://*|https://*) ;;
    *) echo "[distro] invalid SIM_DEBIAN_MIRROR: $MIRROR" >&2; exit 1 ;;
esac
mkdir -p "$OUT"

# name|path under the Debian mirror|sha256
PACKAGES=(
    "base-files|pool/main/b/base-files/base-files_13.8+deb13u8_riscv64.deb|0469b8533bbdbeb71009939962b08009b4a941b23cbf7890fb9c503bbcc34eb7"
    "libc6|pool/main/g/glibc/libc6_2.41-12+deb13u5_riscv64.deb|107a6b5d327f81122549b1c5bfa9cfdea2532c4fddd9e0211a915bdfdf22d7f5"
    "libc6-dev|pool/main/g/glibc/libc6-dev_2.41-12+deb13u5_riscv64.deb|2dc323eca5898a6792e6e41779f50d317f0e919da1856c5d9b306142b53fe3e7"
    "linux-libc-dev|pool/main/l/linux/linux-libc-dev_6.12.117-1_all.deb|8b4848725a2705e5b1612f2135c44300716690ba762368ab87df127e9a5ed416"
    "libgcc-s1|pool/main/g/gcc-14/libgcc-s1_14.2.0-19_riscv64.deb|16d3f9f534028615413d23f649e5d246baef48fe7db739ad564ef8b9a6e5587c"
    "libgcc-14-dev|pool/main/g/gcc-14/libgcc-14-dev_14.2.0-19_riscv64.deb|d7811e6b1984251d786b2ca938ae7f21fdf9d0d8364f0bd85b1d87bf17e82db5"
    "dash|pool/main/d/dash/dash_0.5.12-12_riscv64.deb|13e788e65606b38378a4bdb35542c6da71f340925bcb595681f18fe380c7ff93"
    "busybox-static|pool/main/b/busybox/busybox-static_1.37.0-6+b9_riscv64.deb|4add476d2b185c5b487c285b38d790f0881a7e4a8e2ddde835f917e770eb8633"
    "zlib1g|pool/main/z/zlib/zlib1g_1.3.dfsg+really1.3.1-1+deb13u1_riscv64.deb|9ef7002c66324b32b66d894dbe2fd045db8fab38da32be5007c4a01ed0a7b495"
    "libzstd1|pool/main/libz/libzstd/libzstd1_1.5.7+dfsg-1_riscv64.deb|5967f5f97bfb6e7a8036d4e615c0ecd6861a9bb686bd60ee0c81422581faf0ad"
    "liblzma5|pool/main/x/xz-utils/liblzma5_5.8.1-1+deb13u2_riscv64.deb|26d2554c6cc1b37946cadcea9cda254e0884100599475f47b1cef6217c3171cd"
)

for entry in "${PACKAGES[@]}"; do
    IFS='|' read -r name rel sha <<< "$entry"
    file="$OUT/${rel##*/}"
    if [ ! -f "$file" ]; then
        tmp="$file.tmp.$$"
        trap 'rm -f "$tmp"' EXIT
        curl -fsSL --retry 2 --max-time 120 -o "$tmp" "$MIRROR/$rel" || {
            echo "[distro] download failed: $name ($MIRROR/$rel)" >&2
            exit 1
        }
        got="$(sha256sum "$tmp" | awk '{print $1}')"
        if [ "$got" != "$sha" ]; then
            echo "[distro] digest mismatch for $name: $got (want $sha)" >&2
            exit 1
        fi
        mv "$tmp" "$file"
        trap - EXIT
    fi
    printf '%s  %s\n' "$sha" "$file" | sha256sum -c --quiet || {
        echo "[distro] cached package digest mismatch: $file" >&2
        exit 1
    }
done
echo "[distro] verified ${#PACKAGES[@]} pinned Debian packages in $OUT"
