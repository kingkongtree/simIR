#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Optional performance drift gate: compare a candidate capture against the frozen baseline
# capture in evidence/log/perf/. Absent candidate or baseline assets SKIP cleanly.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CANDIDATE=""
BASELINE="$ROOT/evidence/log/perf/baseline-capture.json"

while [ $# -gt 0 ]; do
  case "$1" in
    --baseline)
      [ $# -ge 2 ] || { echo "[check-perf] --baseline needs a file path" >&2; exit 2; }
      BASELINE="$2"
      shift 2
      ;;
    -h|--help)
      echo "usage: scripts/check-perf.sh [candidate.json] [--baseline FILE]"
      exit 0
      ;;
    -*)
      echo "[check-perf] unknown option: $1" >&2
      exit 2
      ;;
    *)
      if [ -n "$CANDIDATE" ]; then
        echo "[check-perf] unexpected argument: $1" >&2
        exit 2
      fi
      CANDIDATE="$1"
      shift
      ;;
  esac
done

if [ -z "$CANDIDATE" ]; then
  echo "[check-perf] SKIP: no candidate capture (pass a capture JSON path)"
  exit 0
fi
if [ ! -f "$CANDIDATE" ]; then
  echo "[check-perf] SKIP: candidate capture not found: $CANDIDATE"
  exit 0
fi
if [ ! -f "$BASELINE" ]; then
  echo "[check-perf] SKIP: frozen baseline not found: $BASELINE"
  exit 0
fi

exec python3 "$ROOT/tools/perf/perf.py" compare --baseline "$BASELINE" --candidate "$CANDIDATE"
