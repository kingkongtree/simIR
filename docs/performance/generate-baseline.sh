#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# One-click Linux workload baseline generation with mandatory coverage sync.
#
# Every perf run must also refresh workload coverage: this script captures the boot
# option matrix, refreshes docs/performance/baseline.md and boot-baselines.md marker
# blocks, collects sampled dump evidence, and updates docs/ISA.md §8 and
# docs/ISSUES.md coverage records in the same flow. Raw captures stay under gitignored
# evidence/log/perf/.
#
# Usage:
#   docs/performance/generate-baseline.sh [--reps N] [--jobs N] [--full]
#                                         [--no-build] [--no-setup]
#                                         [--out-dir DIR] [--raw-dir DIR]
# Defaults: --reps 3 --jobs 8, core configs reference+timing/semantic+timing/relaxed+state/native+state,
# captures in evidence/log/perf/ (default manifest workloads, excluding opt-in distro).
# --full runs every acceleration config.
#
# Environment (no host-specific paths are hardcoded):
#   SIM_CC, SIM_LLD, SIM_OBJCOPY, SIM_OBJDUMP, SIM_LLVM_MC, SIM_QEMU
#   SIM_LINUX_FW, SIM_LINUX_KERNEL, SIM_WORKLOAD_ROOTFS
#   Missing tool/assets values are discovered by scripts/env.sh / setup-toolchain.sh or
#   can be placed under the project-standard .stage/vendor layout.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPS=3
JOBS=8
FULL=0
NO_BUILD=0
NO_SETUP=0
OUT_DIR="$ROOT/evidence/log/perf"
RAW_DIR="$ROOT/evidence/log/perf/baseline-raw"
PERF_DIR="$ROOT/docs/performance"

while [ $# -gt 0 ]; do
    case "$1" in
        --reps) REPS="${2:?--reps needs a value}"; shift 2 ;;
        --jobs) JOBS="${2:?--jobs needs a value}"; shift 2 ;;
        --full) FULL=1; shift ;;
        --no-build) NO_BUILD=1; shift ;;
        --no-setup) NO_SETUP=1; shift ;;
        --out-dir) OUT_DIR="${2:?--out-dir needs a value}"; shift 2 ;;
        --raw-dir) RAW_DIR="${2:?--raw-dir needs a value}"; shift 2 ;;
        -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
        *)
            echo "[generate-baseline] unknown option: $1" >&2
            exit 2
            ;;
    esac
done

if [ -f "$ROOT/.stage/workload-env.sh" ]; then
    set -a
    # shellcheck disable=SC1091
    source "$ROOT/.stage/workload-env.sh"
    set +a
fi
source "$ROOT/scripts/env.sh"
if [ "$NO_SETUP" -eq 0 ]; then
    "$ROOT/scripts/setup-toolchain.sh" --check
fi
if [ -f "$ROOT/.stage/workload-env.sh" ]; then
    set -a
    # shellcheck disable=SC1091
    source "$ROOT/.stage/workload-env.sh"
    set +a
fi
: "${SIM_LINUX_FW:?SIM_LINUX_FW not set; run scripts/setup-toolchain.sh or export asset paths}"
: "${SIM_LINUX_KERNEL:?SIM_LINUX_KERNEL not set; run scripts/setup-toolchain.sh or export asset paths}"
: "${SIM_WORKLOAD_ROOTFS:?SIM_WORKLOAD_ROOTFS not set; run scripts/setup-toolchain.sh or export asset paths}"
if [ "$NO_BUILD" -eq 0 ]; then
    "$ROOT/scripts/build.sh" --release
fi
SIMIR="$ROOT/target/release/simir"
[ -x "$SIMIR" ] || { echo "[generate-baseline] missing binary: $SIMIR" >&2; exit 2; }
mkdir -p "$OUT_DIR" "$RAW_DIR"

# 1. Linux workload boot option matrix capture (raw JSON/Markdown in evidence/).
ARGS=(
    boot
    --simir "$SIMIR"
    --reps "$REPS"
    --jobs "$JOBS"
    --manifest "$ROOT/tests/linux/workloads.manifest"
    --rootfs "$SIM_WORKLOAD_ROOTFS"
    --bios "$SIM_LINUX_FW"
    --kernel "$SIM_LINUX_KERNEL"
    --raw-dir "$RAW_DIR"
    --out "$OUT_DIR/baseline.json"
    --markdown "$OUT_DIR/baseline.md"
)
if [ "$FULL" -eq 0 ]; then
    ARGS+=(--configs "reference+timing,semantic+timing,relaxed+state,native+state")
fi
python3 "$ROOT/tools/perf/option_matrix.py" "${ARGS[@]}"
python3 - "$OUT_DIR/baseline.json" <<'PY'
import datetime, json, sys
path = sys.argv[1]
data = json.load(open(path, encoding="utf-8"))
data["purpose"] = "same-host Linux workload baseline; compare candidate captures only on the same host/build"
data["captured_at"] = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
data["positioning"] = "wall time is not a cross-host absolute claim"
with open(path, "w", encoding="utf-8") as handle:
    json.dump(data, handle, indent=2, sort_keys=True)
    handle.write("\n")
PY

# Embed one generated Markdown report into a marker block of a maintained doc.
embed_block() {
    python3 - "$1" "$2" "$3" "$4" <<'PY'
import sys
doc_path, md_path, start, end = sys.argv[1:5]
md = open(md_path, encoding="utf-8").read().strip().splitlines()
if md and md[0].startswith("# "):
    md = md[1:]
    while md and not md[0].strip():
        md = md[1:]
block = "\n".join(md)
text = open(doc_path, encoding="utf-8").read()
i, j = text.find(start), text.find(end)
if i < 0 or j < 0 or j < i:
    raise SystemExit(f"[generate-baseline] marker block missing in {doc_path}")
open(doc_path, "w", encoding="utf-8").write(text[:i + len(start)] + "\n" + block + "\n" + text[j:])
PY
}
embed_block "$PERF_DIR/baseline.md" "$OUT_DIR/baseline.md" \
    "[//]: # (perf-baseline:start)" "[//]: # (perf-baseline:end)"

# 2. Standardized boot dimensions and supplementary boot gap tests.
python3 "$ROOT/tools/perf/boot_baselines.py" \
    --matrix "$OUT_DIR/baseline.json" \
    --out "$OUT_DIR/option-baselines.json" \
    --markdown "$OUT_DIR/boot-baselines.md"
embed_block "$PERF_DIR/boot-baselines.md" "$OUT_DIR/boot-baselines.md" \
    "[//]: # (boot-baselines:start)" "[//]: # (boot-baselines:end)"

python3 "$ROOT/tools/perf/boot_gap_tests.py" \
    --simir "$SIMIR" \
    --bios "$SIM_LINUX_FW" \
    --kernel "$SIM_LINUX_KERNEL" \
    --rootfs "$SIM_WORKLOAD_ROOTFS" \
    --manifest "$ROOT/tests/linux/workloads.manifest" \
    --out "$OUT_DIR/boot-gap-tests.json" \
    --markdown "$OUT_DIR/boot-gap-tests.md"
embed_block "$PERF_DIR/boot-baselines.md" "$OUT_DIR/boot-gap-tests.md" \
    "[//]: # (boot-gap-tests:start)" "[//]: # (boot-gap-tests:end)"

# 3. Mandatory coverage sync: sampled dump evidence + ISA §8 and ISSUES.md updates.
DUMP_DIR="$ROOT/evidence/log/perf/dump"
"$ROOT/scripts/collect-dump-evidence.sh" --out-dir "$DUMP_DIR"
python3 "$ROOT/tools/workloads/coverage.py" \
    --root "$ROOT" \
    --dump-dir "$DUMP_DIR" \
    --objdump "$SIM_OBJDUMP" \
    --out "$OUT_DIR/coverage.json" \
    --update-isa "$ROOT/docs/ISA.md" \
    --update-issues "$ROOT/docs/ISSUES.md"

echo "[generate-baseline] wrote $OUT_DIR/{baseline,option-baselines,boot-gap-tests,coverage}.json"
echo "[generate-baseline] refreshed $PERF_DIR/baseline.md, $PERF_DIR/boot-baselines.md, docs/ISA.md §8, docs/ISSUES.md"
