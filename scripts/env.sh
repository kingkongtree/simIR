#!/usr/bin/env bash
# Toolchain locations only. No runtime options, no simulation flags.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_HOME="${CARGO_HOME:-$ROOT/toolchain/cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$ROOT/toolchain/rustup}"
export PATH="$CARGO_HOME/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
export SIM_CC="${SIM_CC:-/usr/lib/llvm-21/bin/clang}"
export SIM_LLD="${SIM_LLD:-$ROOT/toolchain/llvm/root/usr/lib/llvm-21/bin/ld.lld}"
export SIM_OBJCOPY="${SIM_OBJCOPY:-/usr/lib/llvm-21/bin/llvm-objcopy}"
export SIM_OBJDUMP="${SIM_OBJDUMP:-/usr/lib/llvm-21/bin/llvm-objdump}"
export SIM_LLVM_MC="${SIM_LLVM_MC:-/usr/lib/llvm-21/bin/llvm-mc}"
export SIM_QEMU="${SIM_QEMU:-$ROOT/../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64}"
# Upstream riscv-tests source package (upstream differential gate; a missing directory or tool SKIPs).
export SIM_RISCV_TESTS="${SIM_RISCV_TESTS:-$ROOT/../fvp/vendor-rem/riscv-tests}"
