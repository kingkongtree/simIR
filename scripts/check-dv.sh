#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Optional DV gate (DV-01/DV-02): bounded formal hook, upstream riscv-tests suite adapter,
# seeded random differential vs the QEMU oracle, Sail/Spike differential, and the RVVTS
# adapter. Each piece skips cleanly without assets.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
if [ -f "$ROOT/.stage/workload-env.sh" ]; then
  # shellcheck disable=SC1091
  source "$ROOT/.stage/workload-env.sh"
fi
SIMIR="${SIMIR_BIN:-$ROOT/target/release/simir}"
rc=0
python3 "$ROOT/tools/dv/formal_hooks.py" --simir "$SIMIR" || rc=1
if [ -n "${SIM_RISCV_TESTS_SRC:-}" ] && [ -d "${SIM_RISCV_TESTS_SRC:-}" ]; then
  python3 "$ROOT/tools/dv/upstream_suite.py" --src "$SIM_RISCV_TESTS_SRC" --simir "$SIMIR" || rc=1
else
  echo "[check-dv] SKIP: SIM_RISCV_TESTS_SRC not set"
fi
if [ -n "${SIM_SAIL_BIN:-}" ] && [ -x "${SIM_SAIL_BIN:-}" ] && [ -n "${SIM_SPIKE_BIN:-}" ] && [ -x "${SIM_SPIKE_BIN:-}" ] && [ -n "${SIM_RISCV_TESTS_SRC:-}" ]; then
  python3 "$ROOT/tools/dv/sail_spike_diff.py" --src "$SIM_RISCV_TESTS_SRC" --simir "$SIMIR" \
    --sail "$SIM_SAIL_BIN" --spike "$SIM_SPIKE_BIN" \
    --json "${SIM_DV_SAIL_SPIKE_JSON:-$ROOT/.stage/dv-sail-spike.json}" || rc=1
else
  echo "[check-dv] SKIP: SIM_SAIL_BIN/SIM_SPIKE_BIN/SIM_RISCV_TESTS_SRC not configured"
fi
if [ -n "${SIM_RVVTS_DIR:-}" ]; then
  python3 "$ROOT/tools/dv/rvvts_suite.py" --dir "$SIM_RVVTS_DIR" --simir-dir "${SIM_RVVTS_SIMIR_DIR:-}" \
    --sail "${SIM_SAIL_BIN:-}" --spike "${SIM_SPIKE_BIN:-}" --simir "$SIMIR" || rc=1
else
  echo "[check-dv] SKIP: SIM_RVVTS_DIR not configured"
fi
if [ -n "${SIM_QEMU:-}" ] && [ -x "${SIM_QEMU:-}" ] && [ -x "$SIMIR" ]; then
  python3 "$ROOT/tools/dv/random_diff.py" --simir "$SIMIR" --qemu "$SIM_QEMU" \
    --count "${SIM_DV_RANDOM_COUNT:-16}" --steps 48 || rc=1
else
  echo "[check-dv] SKIP: SIM_QEMU or simIR binary not available"
fi
exit "$rc"
