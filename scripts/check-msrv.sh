#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Optional MSRV gate: re-verifies the declared `rust-version` by compiling the workspace
# and all targets with the matching installed toolchain. Skips cleanly when that toolchain
# is not installed; builds in a scratch target directory so it never disturbs the normal
# cargo target cache.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
MSRV="$(sed -nE 's/^rust-version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "$ROOT/src/rust/Cargo.toml" | head -1)"
if [ -z "$MSRV" ]; then
  echo "[check-msrv] FAIL: rust-version is not declared in src/rust/Cargo.toml"
  exit 1
fi
if ! command -v rustup >/dev/null 2>&1; then
  echo "[check-msrv] SKIP: rustup not available"
  exit 0
fi
TC="$(rustup toolchain list | awk -v m="$MSRV" '$1 ~ "^"m"([.-]|$)" {print $1; exit}')"
if [ -z "$TC" ]; then
  echo "[check-msrv] SKIP: toolchain $MSRV not installed"
  exit 0
fi
echo "[check-msrv] rustup run $TC cargo check --workspace --all-targets --locked"
cd "$ROOT/src/rust"
CARGO_TARGET_DIR="$ROOT/.stage/msrv-target" rustup run "$TC" cargo check --workspace --all-targets --locked
echo "[check-msrv] OK toolchain=$TC rust-version=$MSRV"
