#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
# Opt-in real-Linux AME+RVV model gate: compiles committed YOLOv8n/BERT guests,
# packs initrds with the generated programs, boots the patched Linux/OpenSBI assets,
# and checks outputs/counters against stock-IREE goldens. Skips when assets are absent.

set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"

ASSETS="$ROOT/.stage/ame-models"
FW="$ROOT/.stage/ame/fw_dynamic-ame.bin"
IMG="$ROOT/.stage/ame/Image-ame"
SIMIR="${SIMIR_BIN:-$ROOT/target/release/simir}"

for f in "$FW" "$IMG" "$ASSETS/bert.prog" "$ASSETS/yolo64.prog" \
    "$ASSETS/bert-iree-golden.bin" "$ASSETS/yolo64-iree-golden.bin" "$SIMIR"; do
    if [ ! -f "$f" ]; then
        echo "[ame-models] SKIP: missing $f (build external Linux/IREE assets first)"
        exit 0
    fi
done

BUILD="$ASSETS/script-build"
mkdir -p "$BUILD"
CC="$SIM_CC"
LD="$SIM_LLD"
ARCH_FLAGS=(
    --target=riscv64-unknown-linux-gnu
    -march=rv64imafdcv_zicsr_zifencei_zba_zbb_zbs
    -mabi=lp64d -O2 -nostdlib -ffreestanding -fno-pic -fno-stack-protector -fno-builtin
)

compile_guest() {
    local src="$1" obj="$2" elf="$3" extra="$4"
    "$CC" "${ARCH_FLAGS[@]}" $extra -c "$src" -o "$obj"
    "$LD" -m elf64lriscv -static --no-relax -e main -o "$elf" "$obj"
}

pack_initrd() {
    local elf="$1" prog="$2" dest="$3" name="$4"
    python3 - "$ROOT" "$elf" "$prog" "$dest" "$name" <<'PY'
import sys
from pathlib import Path
root, elf, prog, dest, name = sys.argv[1:6]
sys.path.insert(0, str(Path(root) / "tools/workloads"))
from initrd import pack_initrd
data = [(name, Path(prog).read_bytes())]
Path(dest).write_bytes(pack_initrd(Path(elf).read_bytes(), data))
PY
}

compile_guest "$ROOT/tests/linux/workloads/ame_yolo64.c" "$BUILD/yolo.o" "$BUILD/yolo.init" "-Wno-main"
compile_guest "$ROOT/tests/linux/workloads/ame_bert128.c" "$BUILD/bert.o" "$BUILD/bert.init" ""
pack_initrd "$BUILD/yolo.init" "$ASSETS/yolo64.prog" "$BUILD/yolo.cpio" "data/yolo64.prog"
pack_initrd "$BUILD/bert.init" "$ASSETS/bert.prog" "$BUILD/bert.cpio" "data/bert.prog"

run_model() {
    local name="$1" cpio="$2" marker="$3"
    local log="$BUILD/$name.log" err="$BUILD/$name.err"
    "$SIMIR" boot linux --bios "$FW" --kernel "$IMG" --initrd "$cpio" \
        --profile rvv-fp-ame --append "console=ttyS0 rdinit=/init" \
        --max-steps 400000000 --speed semantic --accuracy timing \
        --stop-marker "$marker" >"$log" 2>"$err"
    python3 - "$name" "$log" "$err" "$ASSETS" <<'PY'
import pathlib, re, sys
import numpy as np
name, logp, errp, assets = sys.argv[1:5]
log = pathlib.Path(logp).read_text()
err = pathlib.Path(errp).read_text()
if name == "bert":
    m = re.search(r"BERT_OUT_BEGIN\n([0-9a-f]+)\nBERT_OUT_END", log)
    if not m:
        raise SystemExit("BERT output missing")
    hx = m.group(1)
    got = np.array([int(hx[i:i+8], 16) for i in range(0, len(hx), 8)], dtype=np.uint32).view("<f4")
    gold = np.frombuffer((pathlib.Path(assets) / "bert-iree-golden.bin").read_bytes(), dtype="<f4")
    tol = 1e-4
    key_mm, need_mm = "SIMIR_BERT_AME_MMULACC=", 4416
else:
    m = re.search(r"SIMIR_YOLO_OUT_BEGIN\n(.*?)SIMIR_YOLO_OUT_END", log, re.S)
    if not m:
        raise SystemExit("YOLO output missing")
    hx = "".join(m.group(1).split())
    got = np.frombuffer(bytes.fromhex(hx), dtype="<f4")
    gold = np.frombuffer((pathlib.Path(assets) / "yolo64-iree-golden.bin").read_bytes(), dtype="<f4")
    tol = 5e-4
    key_mm, need_mm = "SIMIR_YOLO_AME_MMULACC=", 16553
if len(got) != len(gold):
    raise SystemExit(f"{name}: output length {len(got)} != golden {len(gold)}")
max_abs = float(np.max(np.abs(got - gold)))
if not np.isfinite(max_abs) or max_abs > tol:
    raise SystemExit(f"{name}: max_abs {max_abs} exceeds tolerance {tol}")
mm = re.search(re.escape(key_mm) + r"([0-9a-f]{16})", log)
if not mm or int(mm.group(1), 16) != need_mm:
    raise SystemExit(f"{name}: AME mmulacc counter mismatch (want {need_mm})")
rvv_key = "SIMIR_BERT_RVV_OPS=" if name == "bert" else "SIMIR_YOLO_RVV_CHUNKS="
rv = re.search(re.escape(rvv_key) + r"([0-9a-f]{16})", log)
if not rv or int(rv.group(1), 16) == 0:
    raise SystemExit(f"{name}: missing RVV counter {rvv_key}")
print(f"[ame-models] {name}: PASS max_abs={max_abs:.3e} tol={tol:.1e}")
PY
    if grep -Eq "DBG_|panic" "$err" "$log"; then
        echo "[ame-models] $name: unexpected debug/panic output" >&2
        exit 1
    fi
}

run_model bert "$BUILD/bert.cpio" SIMIR_BERT_OK
run_model yolo "$BUILD/yolo.cpio" SIMIR_YOLO_OK
echo "[ame-models] PASS"
