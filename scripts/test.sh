#!/usr/bin/env bash
# Tests: Rust module UTs + guest-binary differential tests vs QEMU.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
cd "$ROOT/src/rust"
cargo test --workspace --release "$@"
