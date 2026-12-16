#!/usr/bin/env bash
# Toolchain locations only. No runtime options, no simulation flags.
# Source this (or let scripts/build.sh / scripts/test.sh source it) before cargo/clang.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_HOME="${CARGO_HOME:-$ROOT/temps/cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$ROOT/temps/rustup}"
export PATH="$CARGO_HOME/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
export SIM_CC="${SIM_CC:-/usr/lib/llvm-21/bin/clang}"
export SIM_LLD="${SIM_LLD:-/usr/lib/llvm-21/bin/ld.lld}"
export SIM_OBJCOPY="${SIM_OBJCOPY:-/usr/lib/llvm-21/bin/llvm-objcopy}"
export SIM_OBJDUMP="${SIM_OBJDUMP:-/usr/lib/llvm-21/bin/llvm-objdump}"
export SIM_QEMU="${SIM_QEMU:-$ROOT/../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64}"
