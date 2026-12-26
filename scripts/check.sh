#!/usr/bin/env bash
# Quality gate: fmt, clippy -D warnings, docs gate, Rust UTs + guest/QEMU differential,
# KB ingest/tests/eval.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
cd "$ROOT/src/rust"
echo "[check] cargo fmt --check"
cargo fmt --all -- --check
echo "[check] cargo clippy -D warnings"
cargo clippy --workspace --all-targets -- -D warnings
echo "[check] docs gate"
"$ROOT/scripts/check-docs.sh"
echo "[check] docs gate self-test"
"$ROOT/scripts/test-check-docs.sh"
echo "[check] perf tool tests"
python3 "$ROOT/tools/perf/test_perf.py"
echo "[check] jit spike prototype tests"
python3 "$ROOT/tools/jit_spike/test_jit_spike.py"
echo "[check] perf drift gate (optional)"
"$ROOT/scripts/check-perf.sh"
echo "[check] ffi external caller fixture (optional)"
"$ROOT/scripts/check-ffi.sh"
echo "[check] cargo test (Rust UTs + guest/QEMU differential)"
cargo test --workspace --release
echo "[check] kb ingest"
python3 "$ROOT/tools/kb/kb.py" ingest
echo "[check] kb unit tests"
python3 "$ROOT/tools/kb/test_kb.py"
python3 "$ROOT/tools/kb/test_codeindex.py"
echo "[check] kb eval"
python3 "$ROOT/tools/kb/kb.py" eval --min 1.0
