#!/usr/bin/env bash
# Quality gate: fmt, clippy -D warnings, tests (Rust UTs + guest/QEMU differential), KB ingest.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
cd "$ROOT/src/rust"
echo "[check] cargo fmt --check"
cargo fmt --all -- --check
echo "[check] cargo clippy -D warnings"
cargo clippy --workspace --all-targets -- -D warnings
echo "[check] cargo test (Rust UTs + guest/QEMU differential)"
cargo test --workspace --release
echo "[check] kb ingest"
python3 "$ROOT/tools/kb/kb.py" ingest
