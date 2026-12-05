#!/usr/bin/env bash
# source 后使用课程环境（Rust / MLIR / SystemC）
ROOT="${ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
export RUSTUP_HOME="$ROOT/temps/rustup"
export CARGO_HOME="$ROOT/temps/cargo"
export SYSTEMC_HOME="$ROOT/temps/systemc-install"
export MLIR_PREFIX="$ROOT/temps/mlir/usr"
export MLIR_DIR="$MLIR_PREFIX/lib/llvm-21/lib/cmake/mlir"
export PATH="$ROOT/temps/cargo/bin:$MLIR_PREFIX/bin:$MLIR_PREFIX/lib/llvm-21/bin:$PATH"
export LD_LIBRARY_PATH="$SYSTEMC_HOME/lib:$MLIR_PREFIX/lib/llvm-21/lib:$MLIR_PREFIX/lib/x86_64-linux-gnu:${LD_LIBRARY_PATH:-}"
export CMAKE_PREFIX_PATH="$SYSTEMC_HOME:$MLIR_PREFIX:${CMAKE_PREFIX_PATH:-}"