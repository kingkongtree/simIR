#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
# Opt-in real-workload HCI backend test (real Linux boot + BERT/YOLO traces).
# Default: use cached canonical traces under .stage/real-trace; skip when absent.
# --capture: rerun full Linux+BERT/YOLO boots with sampled event capture (slow).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
CAPTURE=0
REQUIRE=0
for arg in "$@"; do
    case "$arg" in
        --capture) CAPTURE=1 ;;
        --require) REQUIRE=1 ;;
        *) echo "usage: $0 [--capture] [--require]" >&2; exit 2 ;;
    esac
done
TRACE_DIR=".stage/real-trace"
FW=".stage/ame/fw_dynamic-ame.bin"
IMG=".stage/ame/Image-ame"
SIMIR="target/release/simir"

capture() {
    local name="$1" cpio="$2" marker="$3"
    mkdir -p "$TRACE_DIR"
    "$SIMIR" boot linux --bios "$FW" --kernel "$IMG" --initrd "$cpio" \
        --profile rvv-fp-ame --append "console=ttyS0 rdinit=/init" \
        --max-steps 400000000 --speed semantic --accuracy timing \
        --stop-marker "$marker" \
        --dump "$TRACE_DIR/$name.dump" --dump-layer event --dump-category all --dump-sample 20000 \
        > "$TRACE_DIR/$name.log" 2> "$TRACE_DIR/$name.err"
    python3 tools/viz/real_trace_fixture.py "$TRACE_DIR/$name.dump" --out "$TRACE_DIR/$name.events.jsonl" >/dev/null
}

if [ "$CAPTURE" = "1" ]; then
    for f in "$FW" "$IMG" ".stage/ame-models/bert.cpio" ".stage/ame-models/yolo.cpio" "$SIMIR"; do
        if [ ! -f "$f" ]; then
            echo "[viz-real] SKIP capture: missing $f"
            exit 0
        fi
    done
    capture bert .stage/ame-models/bert.cpio SIMIR_BERT_OK
    capture yolo .stage/ame-models/yolo.cpio SIMIR_YOLO_OK
fi

for name in bert yolo; do
    if [ ! -f "$TRACE_DIR/$name.events.jsonl" ] && [ -f "$TRACE_DIR/$name.dump" ]; then
        python3 tools/viz/real_trace_fixture.py "$TRACE_DIR/$name.dump" --out "$TRACE_DIR/$name.events.jsonl" >/dev/null
    fi
done

if [ "$REQUIRE" = "1" ]; then
    python3 tools/viz/test_real_trace.py --require
else
    python3 tools/viz/test_real_trace.py
fi
