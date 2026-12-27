#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Optional GEM5 pipeline reference gate (TIM-02): runs the pinned harness on the tiny spin
# timing guest when scripts/env.sh locates a GEM5 binary (SIM_GEM5 or PATH). Absent GEM5 or
# an unbuilt simir binary SKIPs cleanly; a present GEM5 that fails is a real failure.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"

if [ -z "${SIM_GEM5:-}" ] || [ ! -x "$SIM_GEM5" ]; then
    echo "[check-gem5] SKIP: gem5 not found (set SIM_GEM5 or add gem5.opt to PATH)"
    exit 0
fi
SIMIR="${SIMIR:-$ROOT/target/release/simir}"
if [ ! -x "$SIMIR" ]; then
    echo "[check-gem5] SKIP: simir binary not built: $SIMIR"
    exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
ELF="$(python3 - "$ROOT" "$TMP" <<'PY'
import sys
from pathlib import Path
root, tmp = Path(sys.argv[1]), Path(sys.argv[2])
sys.path.insert(0, str(root / "tools" / "perf"))
import option_matrix
print(option_matrix.write_programs(tmp / "programs")["spin"])
PY
)"

OUT="$ROOT/evidence/log/gem5"
mkdir -p "$OUT"
python3 "$ROOT/tools/gem5/gem5_harness.py" \
    --simir "$SIMIR" \
    --elf "$ELF" \
    --max-steps "${GEM5_STEPS:-20000}" \
    --out-dir "$OUT" \
    --report "$OUT/report.json" \
    --markdown "$OUT/report.md" \
    --feedback "$OUT/feedback.json"
