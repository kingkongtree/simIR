#!/usr/bin/env bash
# Negative self-tests for scripts/check-docs.sh: build a tiny valid docs tree, assert it
# passes, then mutate one rule at a time (R1..R9) and require the matching failure.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRATCH="${TMPDIR:-$ROOT/.stage/tmp}"
mkdir -p "$SCRATCH"
TMP="$(mktemp -d "$SCRATCH/check-docs-selftest.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

make_fixture() {
  local d=$1
  rm -rf "$d"
  mkdir -p "$d/scripts" "$d/docs/architecture" "$d/docs/track" "$d/src"
  cp "$ROOT/scripts/check-docs.sh" "$d/scripts/check-docs.sh"
  printf 'pub fn x() {}\n' > "$d/src/x.rs"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Readme\n\nSee [docs](docs/README.md).\n' > "$d/README.md"
  printf -- '---\nkind: plan\nupdated: 2026-01-01\n---\n# Plan\n' > "$d/docs/PLAN.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Docs\n\nSee [plan](PLAN.md).\n' > "$d/docs/README.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Docs rules\n' > "$d/docs/DOCS.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Refs\n' > "$d/docs/REFERENCES.md"
  printf -- '---\nkind: learning\nupdated: 2026-01-01\n---\n# Glossary\n' > "$d/docs/GLOSSARY.md"
  printf -- '---\nkind: tracker\nupdated: 2026-01-01\n---\n# Track\n\nSee [plan](../PLAN.md).\n' > "$d/docs/track/t.md"
  printf -- '---\nkind: architecture\nupdated: 2026-01-01\n---\n# Arch\n\nSource: [`x`](../../src/x.rs).\n```rust\npub fn x() {}\n```\nSee [x.rs](../../src/x.rs).\n' > "$d/docs/architecture/one.md"
}

run_case() {
  local d=$1 want=$2 pat=$3 name=$4
  local out rc=0
  out=$("$d/scripts/check-docs.sh" 2>&1) || rc=$?
  if [ "$want" = pass ]; then
    [ "$rc" -eq 0 ] || { echo "[check-docs-selftest] $name: expected pass, got rc=$rc: $out"; exit 1; }
    grep -q 'OK' <<<"$out" || { echo "[check-docs-selftest] $name: missing OK: $out"; exit 1; }
  else
    [ "$rc" -ne 0 ] || { echo "[check-docs-selftest] $name: expected failure, got pass"; exit 1; }
    grep -q -- "$pat" <<<"$out" || { echo "[check-docs-selftest] $name: missing '$pat': $out"; exit 1; }
  fi
  echo "[check-docs-selftest] $name ok"
}

BASE="$TMP/base"
make_fixture "$BASE"
run_case "$BASE" pass "" "valid fixture"
run_case "$BASE" pass "" "fixture is reproducible"

# R1: STATUS.md exists.
D="$TMP/r1"; cp -a "$BASE" "$D"; echo status > "$D/STATUS.md"
run_case "$D" fail "STATUS.md exists" R1

# R2: commit-hash token in a checked file.
D="$TMP/r2"; cp -a "$BASE" "$D"; printf 'See `abcdef1`.\n' >> "$D/README.md"
run_case "$D" fail "commit-hash" R2

# R3: missing front matter kind.
D="$TMP/r3"; cp -a "$BASE" "$D"; printf '# No front matter\n' > "$D/docs/GLOSSARY.md"
run_case "$D" fail "missing front matter" R3

# R4: README over its 110-line budget.
D="$TMP/r4"; cp -a "$BASE" "$D"; for i in $(seq 1 112); do echo "line $i" >> "$D/README.md"; done
run_case "$D" fail "> budget 110" R4

# R5: phasing/status wording in a class-3 doc.
D="$TMP/r5"; cp -a "$BASE" "$D"; echo "This is planned work." >> "$D/docs/architecture/one.md"
run_case "$D" fail "phasing/status wording" R5

# R6: broken relative link and unresolved § reference.
D="$TMP/r6a"; cp -a "$BASE" "$D"; echo "See [nope](missing.md)." >> "$D/README.md"
run_case "$D" fail "broken link missing.md" "R6 link"
D="$TMP/r6b"; cp -a "$BASE" "$D"; echo 'See `PLAN.md` §9.' >> "$D/docs/README.md"
run_case "$D" fail "has no section" "R6 section"

# R7: architecture fenced block without a Source: line.
D="$TMP/r7"; cp -a "$BASE" "$D"; printf '\n```text\nno source\n```\n' >> "$D/docs/architecture/one.md"
run_case "$D" fail "code block without a Source: line" R7

# R8: architecture doc with no link into the code.
D="$TMP/r8"; cp -a "$BASE" "$D"; printf -- '---\nkind: architecture\nupdated: 2026-01-01\n---\n# Arch\n\nSource: prose only.\n```text\nx\n```\n' > "$D/docs/architecture/two.md"
run_case "$D" fail "no link into the code" R8

# R9: plain repo path mention in architecture prose instead of a relative link.
D="$TMP/r9"; cp -a "$BASE" "$D"; echo "Also see src/x.rs directly." >> "$D/docs/architecture/one.md"
run_case "$D" fail "plain path mention" R9

echo "[check-docs-selftest] OK (R1-R9)"
