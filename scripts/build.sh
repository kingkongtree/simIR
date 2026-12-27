#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Build simir (debug by default, --release for optimized). Toolchain env only.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
MODE="debug"
if [ "${1:-}" = "--release" ]; then MODE="release"; shift; fi
cd "$ROOT/src/rust"
if [ "$MODE" = "release" ]; then cargo build --release -p simctl "$@"; else cargo build -p simctl "$@"; fi
echo "binary: $CARGO_TARGET_DIR/$MODE/simir"
