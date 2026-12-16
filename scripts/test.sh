#!/usr/bin/env bash
# Fast local tests: Rust unit tests now; guest tests added in P1.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
cd "$ROOT/src/rust"
cargo test -p sim-core --lib -p sim-ctl --release "$@"
