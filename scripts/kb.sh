#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Knowledge base wrapper. Usage: scripts/kb.sh ingest|query ...|stats|list|eval
set -euo pipefail
ROOT="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel 2>/dev/null || (cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd))"
exec python3 "$ROOT/tools/kb/kb.py" "$@"
