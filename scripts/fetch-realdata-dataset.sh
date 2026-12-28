#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Fetch the pinned COV-13 real-data dataset (Project Gutenberg eBook #11, "Alice's
# Adventures in Wonderland", public domain in the United States) into an env-located path.
#
# Usage: scripts/fetch-realdata-dataset.sh [out-file]
#   Default output: .stage/vendor/realdata/pg11.txt
#   The download is verified by byte count and SHA-256 before the file is moved in place.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:-$ROOT/.stage/vendor/realdata/pg11.txt}"
URL="https://www.gutenberg.org/files/11/11-0.txt"
SHA="a3a27f8edbf7fcd9b8ba8435494440e24952deaa3e2f2d65192d4cb7ca403754"
SIZE=151191
mkdir -p "$(dirname "$OUT")"
tmp="$OUT.tmp.$$"
trap 'rm -f "$tmp"' EXIT
curl -fsSL --retry 2 --max-time 60 -A "simir-realdata/1.0" -o "$tmp" "$URL" || {
    echo "[realdata] download failed: $URL" >&2
    exit 1
}
got_sha="$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$tmp")"
got_size="$(wc -c < "$tmp" | tr -d ' ')"
if [ "$got_sha" != "$SHA" ] || [ "$got_size" != "$SIZE" ]; then
    echo "[realdata] digest mismatch: bytes=$got_size sha256=$got_sha (want bytes=$SIZE sha256=$SHA)" >&2
    exit 1
fi
mv "$tmp" "$OUT"
trap - EXIT
echo "[realdata] file=$OUT bytes=$SIZE sha256=$SHA"
