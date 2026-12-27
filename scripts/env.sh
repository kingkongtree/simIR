#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Toolchain discovery only. No runtime options, no simulation flags, no host-specific paths.
# Every tool can be overridden with its SIM_* variable; otherwise standard PATH names are
# used (LLVM 21 tools also accept the -21 suffix), with a project-local LLVM/LLD fallback.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_HOME="${CARGO_HOME:-$ROOT/toolchain/cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$ROOT/toolchain/rustup}"
export PATH="$CARGO_HOME/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

find_tool() {
    local override="$1"; shift
    if [ -n "${!override:-}" ]; then
        printf '%s\n' "${!override}"
        return 0
    fi
    local name
    for name in "$@"; do
        if command -v "$name" >/dev/null 2>&1; then
            command -v "$name"
            return 0
        fi
    done
    return 1
}

export SIM_CC="${SIM_CC:-$(find_tool SIM_CC clang-21 clang || true)}"
if [ -z "${SIM_LLD:-}" ]; then
    SIM_LLD="$(find_tool SIM_LLD ld.lld-21 ld.lld || true)"
    if [ -z "$SIM_LLD" ]; then
        for candidate in "$ROOT"/toolchain/llvm/root/usr/lib/llvm-*/bin/ld.lld; do
            if [ -x "$candidate" ]; then
                SIM_LLD="$candidate"
                break
            fi
        done
    fi
    export SIM_LLD
fi
export SIM_OBJCOPY="${SIM_OBJCOPY:-$(find_tool SIM_OBJCOPY llvm-objcopy-21 llvm-objcopy || true)}"
export SIM_OBJDUMP="${SIM_OBJDUMP:-$(find_tool SIM_OBJDUMP llvm-objdump-21 llvm-objdump || true)}"
export SIM_LLVM_MC="${SIM_LLVM_MC:-$(find_tool SIM_LLVM_MC llvm-mc-21 llvm-mc || true)}"
export SIM_LLVM_BIN="${SIM_LLVM_BIN:-$(dirname "${SIM_OBJDUMP:-$SIM_CC}")}"
export SIM_QEMU="${SIM_QEMU:-$(find_tool SIM_QEMU qemu-system-riscv64 || true)}"
export SIM_GEM5="${SIM_GEM5:-$(find_tool SIM_GEM5 gem5.opt gem5 || true)}"
