#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Quality gate: fmt, clippy -D warnings, docs gate, Rust UTs, KB ingest/tests/eval.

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
echo "[check] gem5 reference harness tests"
python3 "$ROOT/tools/gem5/test_gem5_harness.py"
echo "[check] offline calibration tool tests"
python3 "$ROOT/tools/calib/test_calibration.py"
echo "[check] offline DSE tool tests"
python3 "$ROOT/tools/dse/test_dse.py"
echo "[check] offline trace bundle tool tests"
python3 "$ROOT/tools/trace/test_bundle.py"
echo "[check] stock-IREE baseline exporter tests"
python3 "$ROOT/tools/trace/test_iree_baseline.py"
echo "[check] COV-14 stock-IREE workload pipeline tests"
python3 "$ROOT/tools/trace/test_cov14.py"
echo "[check] COV-14 NEMU AME reference tests"
python3 "$ROOT/tools/trace/test_ame_reference.py"
echo "[check] bare-metal fuzz/stress timing tests"
python3 "$ROOT/tools/perf/test_fuzz_stress.py"
echo "[check] QEMU oracle delta probe tests"
python3 "$ROOT/tools/dv/test_qemu_delta_probe.py"
echo "[check] DV probe tests"
python3 "$ROOT/tools/dv/test_dv_probes.py"
echo "[check] perf drift gate (optional)"
"$ROOT/scripts/check-perf.sh"
echo "[check] ffi external caller fixture (optional)"
"$ROOT/scripts/check-ffi.sh"
echo "[check] gem5 reference gate (optional)"
"$ROOT/scripts/check-gem5.sh"
echo "[check] QEMU oracle delta probe gate (optional)"
"$ROOT/scripts/check-qemu-delta.sh"
echo "[check] DV probes gate (optional)"
"$ROOT/scripts/check-dv.sh"
echo "[check] MSRV check (optional)"
"$ROOT/scripts/check-msrv.sh"
echo "[check] cargo test (Rust UTs + hermetic integration tests)"
cargo test --workspace --release
echo "[check] kb ingest"
python3 "$ROOT/tools/kb/kb.py" ingest
echo "[check] kb unit tests"
python3 "$ROOT/tools/kb/test_kb.py"
python3 "$ROOT/tools/kb/test_codeindex.py"
echo "[check] kb eval"
python3 "$ROOT/tools/kb/kb.py" eval --min 1.0
echo "[check] kb hybrid retrieval gate"
"$ROOT/scripts/check-kb-hybrid.sh"
