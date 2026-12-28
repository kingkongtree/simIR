#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Optional DV gate (DV-04): QEMU 11.2.0 reference delta probes against the frozen
# 11.1.3 oracle. Skips cleanly when the pinned/reference source trees are not configured;
# the IMSIC DTB probe additionally needs SIM_QEMU and SIM_LINUX_FW.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
if [ -f "$ROOT/.stage/workload-env.sh" ]; then
  # shellcheck disable=SC1091
  source "$ROOT/.stage/workload-env.sh"
fi
if [ -z "${SIM_QEMU_DELTA_PIN_SRC:-}" ] || [ -z "${SIM_QEMU_DELTA_REF_SRC:-}" ]; then
  echo "[check-qemu-delta] SKIP: SIM_QEMU_DELTA_PIN_SRC/SIM_QEMU_DELTA_REF_SRC not set"
  exit 0
fi
python3 "$ROOT/tools/dv/qemu_delta_probe.py" \
  --pin-src "$SIM_QEMU_DELTA_PIN_SRC" \
  --ref-src "$SIM_QEMU_DELTA_REF_SRC" \
  --qemu "${SIM_QEMU:-}" \
  --bios "${SIM_LINUX_FW:-}"
