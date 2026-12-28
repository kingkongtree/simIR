#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# PLAT-03 Zephyr workload asset builder (upstream Zephyr v4.4.3 + Zephyr SDK 1.0.1).
#
# Usage: scripts/build-zephyr-workloads.sh <out-dir>
#   Builds the pinned upstream samples for the `qemu_riscv64` virt board and writes
#   canonical debug-stripped ELFs: <out-dir>/hello.elf (samples/hello_world),
#   <out-dir>/shell.elf (samples/subsys/shell/shell_module), and <out-dir>/smp-pi.elf
#   (samples/arch/smp/pi on qemu_riscv64/qemu_virt_riscv64/smp, 2 CPUs). Stripping
#   debug sections makes the ELF digest independent of the build directory.
#
# Assets (env-located, never committed; override with env):
#   SIM_ZEPHYR_BASE    Zephyr v4.4.3 checkout inside a west workspace
#                      (default .stage/vendor/zephyr-ws/zephyr)
#   SIM_ZEPHYR_SDK     extracted Zephyr SDK 1.0.1 with riscv64-zephyr-elf
#                      (default .stage/vendor/zephyr-sdk-1.0.1)
#   SIM_ZEPHYR_PYTHON  Python >=3.12 with west and scripts/requirements-base.txt
#                      (default .stage/zephyr-venv/bin/python3)
#   SIM_OBJCOPY        llvm-objcopy 21 (scripts/env.sh)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
OUT="${1:?usage: build-zephyr-workloads.sh <out-dir>}"
ZEPHYR="${SIM_ZEPHYR_BASE:-$ROOT/.stage/vendor/zephyr-ws/zephyr}"
SDK="${SIM_ZEPHYR_SDK:-$ROOT/.stage/vendor/zephyr-sdk-1.0.1}"
PY="${SIM_ZEPHYR_PYTHON:-$ROOT/.stage/zephyr-venv/bin/python3}"
OBJCOPY="${SIM_OBJCOPY:?SIM_OBJCOPY (llvm-objcopy 21) not found; set SIM_OBJCOPY}"
PINNED_REV="ccb1311ba005f33b66cba15da2a20c74a33feb07" # v4.4.3

[ -d "$ZEPHYR" ] || { echo "missing Zephyr checkout: $ZEPHYR (set SIM_ZEPHYR_BASE)" >&2; exit 1; }
rev="$(git -C "$ZEPHYR" rev-parse HEAD)"
[ "$rev" = "$PINNED_REV" ] || {
    echo "Zephyr checkout $ZEPHYR is $rev, expected v4.4.3 $PINNED_REV" >&2
    exit 1
}
[ -d "$SDK/gnu/riscv64-zephyr-elf" ] || {
    echo "missing Zephyr SDK riscv64 toolchain under $SDK/gnu (set SIM_ZEPHYR_SDK)" >&2
    exit 1
}
[ "$(cat "$SDK/sdk_version" 2>/dev/null || true)" = "1.0.1" ] || {
    echo "Zephyr SDK at $SDK is not version 1.0.1" >&2
    exit 1
}
[ -x "$PY" ] || { echo "missing Zephyr Python: $PY (set SIM_ZEPHYR_PYTHON)" >&2; exit 1; }
"$PY" -c "import west, yaml, elftools" >/dev/null 2>&1 || {
    echo "Zephyr Python $PY lacks west/PyYAML/pyelftools (install scripts/requirements-base.txt)" >&2
    exit 1
}
[ -x "$OBJCOPY" ] || { echo "missing SIM_OBJCOPY: $OBJCOPY" >&2; exit 1; }

mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
export ZEPHYR_TOOLCHAIN_VARIANT=zephyr
export ZEPHYR_SDK_INSTALL_DIR="$SDK"
export PATH="$(dirname "$PY"):$PATH"

build_one() {
    local name="$1" board="$2" sample="$3"
    local bdir="$OUT/build/$name"
    echo "[zephyr] building $name ($sample, board $board)"
    (
        cd "$ZEPHYR"
        "$PY" -m west build -p always -b "$board" -d "$bdir" "$sample"
    )
    "$OBJCOPY" --strip-debug "$bdir/zephyr/zephyr.elf" "$OUT/$name.elf"
    chmod 0755 "$OUT/$name.elf"
    "$PY" - "$OUT/$name.elf" <<'PY'
import hashlib, sys
path = sys.argv[1]
print(f"[zephyr] elf={path} sha256={hashlib.sha256(open(path, 'rb').read()).hexdigest()}")
PY
}

build_one hello qemu_riscv64 samples/hello_world
build_one shell qemu_riscv64 samples/subsys/shell/shell_module
build_one smp-pi qemu_riscv64/qemu_virt_riscv64/smp samples/arch/smp/pi
