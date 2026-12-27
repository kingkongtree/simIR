#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Collect sampled IR/dialect/event dump evidence for the Linux workload set.
#
# Usage: scripts/collect-dump-evidence.sh [--out-dir DIR] [--sample N] [--jobs N]
#                                         [--max-steps N] [--stop-marker TEXT]
#                                         [--workloads A,B] [--layer LIST] [--category LIST]
# Defaults: evidence/log/perf/dump, sample every 25000 steps, max steps 400000000,
# ir+dialect layers, decode+csr+control+memory+device+trap categories. Each workload run
# archives the actual stdout/stderr logs and dump log; missing env assets fail closed.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="$ROOT/evidence/log/perf/dump"
SAMPLE=25000
MAX_STEPS=400000000
STOP_MARKER=""
JOBS=5
WORKLOADS="base,llama2-int8,isp-conv,crypto,kvm-guest,llm-ops,stack,kvm-smp,simd,smp,simt"
LAYERS="ir,dialect"
CATEGORIES="decode,csr,control,memory,device,trap"
while [ $# -gt 0 ]; do
    case "$1" in
        --out-dir) OUT_DIR="${2:?--out-dir needs a value}"; shift 2 ;;
        --sample) SAMPLE="${2:?--sample needs a value}"; shift 2 ;;
        --max-steps) MAX_STEPS="${2:?--max-steps needs a value}"; shift 2 ;;
        --stop-marker) STOP_MARKER="${2:?--stop-marker needs a value}"; shift 2 ;;
        --jobs) JOBS="${2:?--jobs needs a value}"; shift 2 ;;
        --workloads) WORKLOADS="${2:?--workloads needs a value}"; shift 2 ;;
        --layer) LAYERS="${2:?--layer needs a value}"; shift 2 ;;
        --category) CATEGORIES="${2:?--category needs a value}"; shift 2 ;;
        -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
        *) echo "[collect-dump] unknown option: $1" >&2; exit 2 ;;
    esac
done
if [ -f "$ROOT/.stage/workload-env.sh" ]; then
    set -a
    # shellcheck disable=SC1091
    source "$ROOT/.stage/workload-env.sh"
    set +a
fi
source "$ROOT/scripts/env.sh"
: "${SIM_LINUX_FW:?SIM_LINUX_FW not set}"
: "${SIM_LINUX_KERNEL:?SIM_LINUX_KERNEL not set}"
: "${SIM_WORKLOAD_ROOTFS:?SIM_WORKLOAD_ROOTFS not set}"
SIMIR="$ROOT/target/release/simir"
[ -x "$SIMIR" ] || { echo "[collect-dump] missing $SIMIR; run scripts/build.sh --release" >&2; exit 2; }
mkdir -p "$OUT_DIR"
rm -f "$OUT_DIR/summary.txt"
INITRD_DIR="$ROOT/evidence/log/workloads/initrd"
mkdir -p "$INITRD_DIR"
for n in simd smp simt; do
    python3 "$ROOT/tools/workloads/initrd.py" build --name "$n" --out-dir "$INITRD_DIR" --root "$ROOT" >/dev/null
done
IFS=',' read -r -a WL <<< "$WORKLOADS"
running=0
for w in "${WL[@]}"; do
    (
        extra=()
        [ -n "$STOP_MARKER" ] && extra+=(--stop-marker "$STOP_MARKER")
        case "$w" in
            simd|smp|simt) extra+=(--initrd "$INITRD_DIR/$w.cpio") ;;
            *) extra+=(--rootfs "$SIM_WORKLOAD_ROOTFS") ;;
        esac
        rc=0
        # Multi-hart boots reject --dump (single-hart evidence rule); capture their
        # serial runtime markers only (coverage falls back to runtime-log evidence).
        case "$w" in
            smp|kvm-smp)
                "$SIMIR" boot linux \
                    --bios "$SIM_LINUX_FW" --kernel "$SIM_LINUX_KERNEL" \
                    --workload "$w" --manifest "$ROOT/tests/linux/workloads.manifest" \
                    --max-steps "$MAX_STEPS" --accuracy timing --speed reference \
                    "${extra[@]}" \
                    > "$OUT_DIR/$w.out" 2> "$OUT_DIR/$w.err" || rc=$?
                ;;
            *)
                "$SIMIR" boot linux \
                    --bios "$SIM_LINUX_FW" --kernel "$SIM_LINUX_KERNEL" \
                    --workload "$w" --manifest "$ROOT/tests/linux/workloads.manifest" \
                    --max-steps "$MAX_STEPS" \
                    --accuracy events --speed reference \
                    --dump "$OUT_DIR/$w.log" --dump-layer "$LAYERS" \
                    --dump-category "$CATEGORIES" --dump-sample "$SAMPLE" \
                    "${extra[@]}" \
                    > "$OUT_DIR/$w.out" 2> "$OUT_DIR/$w.err" || rc=$?
                if [ "$w" = kvm-guest ]; then
                    # Supplementary early-boot CSR range dump (first 2M steps): captures
                    # menvcfg/svadu, stimecmp/sstc, AIA, H and Zicntr/Zihpm CSR accesses that
                    # sparse whole-boot sampling can miss; append to the same evidence log.
                    "$SIMIR" boot linux \
                        --bios "$SIM_LINUX_FW" --kernel "$SIM_LINUX_KERNEL" \
                        --workload "$w" --manifest "$ROOT/tests/linux/workloads.manifest" \
                        --rootfs "$SIM_WORKLOAD_ROOTFS" --max-steps 2000000 \
                        --accuracy events --speed reference \
                        --dump "$OUT_DIR/$w.early-csr.log" --dump-layer ir \
                        --dump-category csr --dump-from 0 --dump-to 2000000 \
                        --dump-sample 1 > /dev/null 2>&1 || true
                    cat "$OUT_DIR/$w.early-csr.log" >> "$OUT_DIR/$w.log"
                fi
                ;;
        esac
        echo "$w rc=$rc" >> "$OUT_DIR/summary.txt"
    ) &
    running=$((running + 1))
    if [ "$running" -ge "$JOBS" ]; then
        wait -n
        running=$((running - 1))
    fi
done
wait
echo "DONE" >> "$OUT_DIR/summary.txt"
if grep ' rc=' "$OUT_DIR/summary.txt" | grep -qv ' rc=0$'; then
    cat "$OUT_DIR/summary.txt" >&2
    exit 1
fi
echo "[collect-dump] evidence in $OUT_DIR"
