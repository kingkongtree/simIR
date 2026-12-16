#!/usr/bin/env bash
# Quality gate target (P1+). Legacy src/rust currently fails fmt/clippy; new code must be clean.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
cd "$ROOT/src/rust"
echo "[check] cargo fmt --check"
cargo fmt --all -- --check
echo "[check] cargo clippy -D warnings"
cargo clippy -p sim-core -p sim-ctl --release -- -D warnings
echo "[check] cargo test"
cargo test -p sim-core --lib -p sim-ctl --release
echo "[check] kb ingest"
python3 "$ROOT/tools/kb/kb.py" ingest
