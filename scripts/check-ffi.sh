#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# PERF-05 A3 external C caller fixture: build the staticlib, compile the C fixture against
# the versioned header, link and run it. External compiler checks skip when clang is absent.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"

CC="${SIM_CC:-clang}"
if ! command -v "$CC" >/dev/null 2>&1; then
    echo "[ffi] clang unavailable; skipping external caller fixture"
    exit 0
fi

cd "$ROOT/src/rust"
cargo build -p ffi --release >/dev/null
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

python3 - "$TMP/guest.elf" <<'PY'
import struct, sys
code = [0x001002b7, 0x00005337, 0x55530313, 0x0062a023, 0x0000006f]
data = b''.join(struct.pack('<I', w) for w in code)
entry = 0x80000000
phoff = 64
phentsize = 56
code_off = phoff + phentsize
buf = bytearray(code_off + len(data))
buf[0:4] = b'\x7fELF'
buf[4] = 2; buf[5] = 1; buf[6] = 1
struct.pack_into('<H', buf, 16, 2)
struct.pack_into('<H', buf, 18, 243)
struct.pack_into('<I', buf, 20, 1)
struct.pack_into('<Q', buf, 24, entry)
struct.pack_into('<Q', buf, 32, phoff)
struct.pack_into('<H', buf, 52, 64)
struct.pack_into('<H', buf, 54, phentsize)
struct.pack_into('<H', buf, 56, 1)
struct.pack_into('<I', buf, phoff, 1)
struct.pack_into('<I', buf, phoff + 4, 5)
struct.pack_into('<Q', buf, phoff + 8, code_off)
struct.pack_into('<Q', buf, phoff + 16, entry)
struct.pack_into('<Q', buf, phoff + 24, entry)
struct.pack_into('<Q', buf, phoff + 32, len(data))
struct.pack_into('<Q', buf, phoff + 40, len(data))
struct.pack_into('<I', buf, phoff + 48, 0x1000)
buf[code_off:code_off + len(data)] = data
open(sys.argv[1], 'wb').write(buf)
PY

LIB="$CARGO_TARGET_DIR/release/libffi.a"
"$CC" -std=c11 -Wall -Wextra -Werror -I "$ROOT/src/rust/ffi/include" \
    "$ROOT/src/rust/ffi/tests/fixture.c" "$LIB" -lpthread -ldl -lm -o "$TMP/fixture"
"$TMP/fixture" "$TMP/guest.elf"
