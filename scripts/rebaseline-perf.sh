#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# One-click performance re-baseline: capture the default suites (or adopt --from FILE),
# enforce the host noise bound, and atomically replace evidence/log/perf/baseline-capture.json.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

case "${1:-}" in
  -h|--help)
    echo "usage: scripts/rebaseline-perf.sh [--from CAPTURE.json] [--reps N] [--no-build]"
    echo "       scripts/rebaseline-perf.sh [--suite LIST] [--noise-bound-pct PCT] [--baseline FILE]"
    exit 0
    ;;
esac

exec python3 "$ROOT/tools/perf/perf.py" rebaseline "$@"
