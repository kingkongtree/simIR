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
WORKLOADS="base,llama2-int8,isp-conv,crypto,kvm-guest,llm-ops,stack,kvm-smp,simd,smp,simt,crypto-zk,cmo,realdata"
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
IFS=',' read -r -a WL <<< "$WORKLOADS"
MANIFEST="$ROOT/tests/linux/workloads.manifest"
[ -f "$MANIFEST" ] || { echo "[collect-dump] missing manifest $MANIFEST" >&2; exit 2; }
[ "${#WL[@]}" -gt 0 ] || { echo "[collect-dump] --workloads is empty" >&2; exit 2; }
declare -A KNOWN=()
while IFS= read -r name; do
    KNOWN["$name"]=1
done < <(sed -n 's/^\[\([^]]*\)\]$/\1/p' "$MANIFEST")
declare -A SEEN=()
for w in "${WL[@]}"; do
    case "$w" in
        ''|*/*|*..*|*[!A-Za-z0-9._-]*)
            echo "[collect-dump] invalid workload name: '$w'" >&2
            exit 2
            ;;
    esac
    if [ -z "${KNOWN[$w]:-}" ]; then
        echo "[collect-dump] unknown workload (not in manifest): $w" >&2
        exit 2
    fi
    if [ -n "${SEEN[$w]:-}" ]; then
        echo "[collect-dump] duplicate workload name: '$w'" >&2
        exit 2
    fi
    SEEN["$w"]=1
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
: "${SIM_REALDATA_DATASET:?SIM_REALDATA_DATASET not set}"
SIMIR="$ROOT/target/release/simir"
[ -x "$SIMIR" ] || { echo "[collect-dump] missing $SIMIR; run scripts/build.sh --release" >&2; exit 2; }
mkdir -p "$OUT_DIR"
rm -f "$OUT_DIR/summary.txt"
INITRD_DIR="$ROOT/evidence/log/workloads/initrd"
mkdir -p "$INITRD_DIR"
for n in simd smp simt crypto-zk cmo realdata; do
    python3 "$ROOT/tools/workloads/initrd.py" build --name "$n" --out-dir "$INITRD_DIR" --root "$ROOT" >/dev/null
done
pids=()
running=0
for w in "${WL[@]}"; do
    (
        # Never reuse artifacts from an earlier run for this workload.
        rm -f "$OUT_DIR/$w.out" "$OUT_DIR/$w.err" "$OUT_DIR/$w.log" "$OUT_DIR/$w.early-csr.log"
        extra=()
        [ -n "$STOP_MARKER" ] && extra+=(--stop-marker "$STOP_MARKER")
        case "$w" in
            simd|smp|simt|crypto-zk|cmo|realdata) extra+=(--initrd "$INITRD_DIR/$w.cpio") ;;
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
                    rc_extra=0
                    "$SIMIR" boot linux \
                        --bios "$SIM_LINUX_FW" --kernel "$SIM_LINUX_KERNEL" \
                        --workload "$w" --manifest "$ROOT/tests/linux/workloads.manifest" \
                        --rootfs "$SIM_WORKLOAD_ROOTFS" --max-steps 2000000 \
                        --accuracy events --speed reference \
                        --dump "$OUT_DIR/$w.early-csr.log" --dump-layer ir \
                        --dump-category csr --dump-from 0 --dump-to 2000000 \
                        --dump-sample 1 > /dev/null 2>&1 || rc_extra=$?
                    # The early range intentionally stops at max-steps (documented rc=2);
                    # only unexpected failures propagate.
                    if [ "$rc_extra" -ne 0 ] && [ "$rc_extra" -ne 2 ]; then
                        if [ "$rc" -eq 0 ]; then
                            rc=$rc_extra
                        fi
                    elif [ ! -f "$OUT_DIR/$w.early-csr.log" ]; then
                        rc=1
                    else
                        cat "$OUT_DIR/$w.early-csr.log" >> "$OUT_DIR/$w.log"
                    fi
                fi
                ;;
        esac
        echo "$w rc=$rc" >> "$OUT_DIR/summary.txt"
    ) &
    pids+=("$!")
    running=$((running + 1))
    if [ "$running" -ge "$JOBS" ]; then
        wait "${pids[0]}" || true
        pids=("${pids[@]:1}")
        running=$((running - 1))
    fi
done
for pid in "${pids[@]}"; do
    wait "$pid" || true
done
echo "DONE" >> "$OUT_DIR/summary.txt"
expected="$(printf '%s\n' "${WL[@]}" | sort)"
actual="$(sed -n 's/^\([^ ]*\) rc=.*$/\1/p' "$OUT_DIR/summary.txt" | sort)"
if [ "$expected" != "$actual" ]; then
    echo "[collect-dump] summary workload set does not match the requested list" >&2
    cat "$OUT_DIR/summary.txt" >&2
    exit 1
fi
if grep ' rc=' "$OUT_DIR/summary.txt" | grep -qv ' rc=0$'; then
    cat "$OUT_DIR/summary.txt" >&2
    exit 1
fi
echo "[collect-dump] evidence in $OUT_DIR"
