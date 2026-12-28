#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# One-click toolchain and workload-asset check/deploy for the same-host Linux x86_64 setup.
#
# Usage: scripts/setup-toolchain.sh [--check] [--rebuild-rootfs] [--print-env]
#   --check             verify tools/assets only (no writes)
#   --rebuild-rootfs    rebuild the freestanding workload rootfs image
#   --print-env         print the workload asset exports and exit
#
# External dependencies (override with env; no host-specific paths are hardcoded):
#   LLVM 21              SIM_CC / SIM_LLD / SIM_OBJCOPY / SIM_OBJDUMP / SIM_LLVM_MC
#   Rust/cargo           SIM_CARGO / toolchain/cargo + toolchain/rustup
#   QEMU 11.2.0          SIM_QEMU or qemu-system-riscv64 in PATH
#   OpenSBI v1.9         SIM_LINUX_FW (default .stage/vendor/opensbi-build-v19/...)
#   Linux 7.3 Image      SIM_LINUX_KERNEL (default .stage/vendor/linux-7.3-clang-build/...)
#   Workload rootfs      SIM_WORKLOAD_ROOTFS (default .stage/vendor/workload-rootfs-freestanding/...)
#   Real-data dataset    SIM_REALDATA_DATASET (default .stage/vendor/realdata/pg11.txt;
#                        fetch with scripts/fetch-realdata-dataset.sh)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [ -f "$ROOT/.stage/workload-env.sh" ]; then
    # Reuse the previously generated asset/QEMU environment when variables are unset.
    set -a
    # shellcheck disable=SC1091
    source "$ROOT/.stage/workload-env.sh"
    set +a
fi
source "$ROOT/scripts/env.sh"
CHECK_ONLY=0
REBUILD_ROOTFS=0
PRINT_ENV=0
for arg in "$@"; do
    case "$arg" in
        --check) CHECK_ONLY=1 ;;
        --rebuild-rootfs) REBUILD_ROOTFS=1 ;;
        --print-env) PRINT_ENV=1 ;;
        --help)
            echo "usage: scripts/setup-toolchain.sh [--check] [--rebuild-rootfs] [--print-env]"
            exit 0
            ;;
        *)
            echo "[setup-toolchain] unknown option: $arg" >&2
            exit 2
            ;;
    esac
done

source "$ROOT/scripts/env.sh"
fail=0
ok() { echo "[ok] $*"; }
bad() { echo "[FAIL] $*" >&2; fail=1; }

require_tool() {
    local path="$1" name="$2" want="$3"
    if [ ! -x "$path" ]; then
        bad "$name missing or not executable: $path"
        return 0
    fi
    local full version
    full="$("$path" --version 2>&1 || true)"
    version="$(printf '%s\n' "$full" | head -1)"
    if [ -n "$want" ] && ! printf '%s' "$full" | grep -q "$want"; then
        bad "$name version does not contain '$want': $version"
    else
        ok "$name: $path ($version)"
    fi
}

require_tool "$SIM_CC" "clang" "21."
require_tool "$SIM_LLD" "ld.lld" "21."
require_tool "$SIM_OBJCOPY" "llvm-objcopy" "21."
require_tool "$SIM_OBJDUMP" "llvm-objdump" "21."
require_tool "$SIM_LLVM_MC" "llvm-mc" "21."
require_tool "$CARGO_HOME/bin/cargo" "cargo" ""
require_tool "$CARGO_HOME/bin/rustc" "rustc" ""
for tool in make mkfs.ext4 python3; do
    path="$(command -v "$tool" || true)"
    [ -n "$path" ] && ok "$tool: $path" || bad "$tool missing"
done

QEMU="${SIM_QEMU:-}"
if [ -x "$QEMU" ]; then
    qemu_version="$("$QEMU" --version | head -1)"
    if printf '%s' "$qemu_version" | grep -q "11\.2\.0"; then
        ok "qemu: $QEMU ($qemu_version)"
    else
        bad "qemu version does not contain 11.2.0: $qemu_version"
    fi
else
    bad "qemu 11.2.0 missing: set SIM_QEMU or put qemu-system-riscv64 in PATH"
fi

FW="${SIM_LINUX_FW:-$ROOT/.stage/vendor/opensbi-build-v19/platform/generic/firmware/fw_dynamic.bin}"
KERNEL="${SIM_LINUX_KERNEL:-$ROOT/.stage/vendor/linux-7.3-clang-build/arch/riscv/boot/Image}"
ROOTFS="${SIM_WORKLOAD_ROOTFS:-$ROOT/.stage/vendor/workload-rootfs-freestanding/rootfs.ext4}"
[ -f "$FW" ] && ok "OpenSBI fw_dynamic: $FW" || bad "OpenSBI firmware missing: $FW (set SIM_LINUX_FW)"
[ -f "$KERNEL" ] && ok "Linux Image: $KERNEL" || bad "Linux kernel Image missing: $KERNEL (set SIM_LINUX_KERNEL)"

DATASET="${SIM_REALDATA_DATASET:-$ROOT/.stage/vendor/realdata/pg11.txt}"
DATASET_SHA="a3a27f8edbf7fcd9b8ba8435494440e24952deaa3e2f2d65192d4cb7ca403754"
if [ -f "$DATASET" ]; then
    dataset_sha="$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$DATASET")"
    if [ "$dataset_sha" = "$DATASET_SHA" ]; then
        ok "real-data dataset: $DATASET (sha256 $DATASET_SHA)"
    else
        bad "real-data dataset sha256 mismatch: $DATASET ($dataset_sha)"
    fi
else
    bad "real-data dataset missing: $DATASET (set SIM_REALDATA_DATASET or run scripts/fetch-realdata-dataset.sh)"
fi

if [ "$PRINT_ENV" -eq 1 ]; then
    cat <<EOF
export SIM_LINUX_FW="$FW"
export SIM_LINUX_KERNEL="$KERNEL"
export SIM_WORKLOAD_ROOTFS="$ROOTFS"
export SIM_REALDATA_DATASET="$DATASET"
export SIM_QEMU="$QEMU"
EOF
    exit "$fail"
fi

if [ "$CHECK_ONLY" -eq 0 ] && { [ "$REBUILD_ROOTFS" -eq 1 ] || [ ! -f "$ROOTFS" ]; }; then
    echo "[setup-toolchain] building freestanding workload rootfs"
    "$ROOT/scripts/build-workload-rootfs.sh" "$(dirname "$ROOTFS")"
fi
[ -f "$ROOTFS" ] && ok "workload rootfs: $ROOTFS" || bad "workload rootfs missing: $ROOTFS (run with --rebuild-rootfs)"

if [ "$fail" -ne 0 ]; then
    echo "[setup-toolchain] FAILED" >&2
    exit 1
fi

if [ "$CHECK_ONLY" -eq 0 ]; then
    ENV_FILE="$ROOT/.stage/workload-env.sh"
    mkdir -p "$ROOT/.stage"
    cat > "$ENV_FILE" <<EOF
# Generated by scripts/setup-toolchain.sh: workload gate assets.
export SIM_LINUX_FW="$FW"
export SIM_LINUX_KERNEL="$KERNEL"
export SIM_WORKLOAD_ROOTFS="$ROOTFS"
export SIM_REALDATA_DATASET="$DATASET"
export SIM_QEMU="$QEMU"
EOF
    echo "[setup-toolchain] wrote $ENV_FILE"
fi

cat <<EOF
[setup-toolchain] OK
  source scripts/env.sh
  source .stage/workload-env.sh
  scripts/build.sh --release
  cargo test --manifest-path src/rust/Cargo.toml -p simctl --test workloads_linux --release -- --ignored --nocapture
EOF
