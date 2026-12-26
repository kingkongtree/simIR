#!/usr/bin/env bash
# Negative self-tests for scripts/check-docs.sh: build a tiny valid release docs tree,
# assert it passes, then mutate one rule at a time (R1..R10) and require the matching failure.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRATCH="${TMPDIR:-$ROOT/.stage/tmp}"
mkdir -p "$SCRATCH"
TMP="$(mktemp -d "$SCRATCH/check-docs-selftest.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

make_fixture() {
  local d=$1
  rm -rf "$d"
  mkdir -p "$d/scripts" "$d/docs/architecture" "$d/src"
  cp "$ROOT/scripts/check-docs.sh" "$d/scripts/check-docs.sh"
  printf 'pub fn x() {}\n' > "$d/src/x.rs"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Readme\n\nSee [docs](docs/README.md).\n' > "$d/README.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Docs\n\nSee [ISA](ISA.md).\n' > "$d/docs/README.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Docs rules\n' > "$d/docs/DOCS.md"
  printf -- '---\nkind: isa\nupdated: 2026-01-01\n---\n# ISA\n\n## 1. Scope\n' > "$d/docs/ISA.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# CLI\n' > "$d/docs/CLI.md"
  printf -- '---\nkind: feature\nupdated: 2026-01-01\n---\n# Features\n' > "$d/docs/FEATURES.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Verification\n' > "$d/docs/VERIFICATION.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Refs\n' > "$d/docs/REFERENCES.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Glossary\n' > "$d/docs/GLOSSARY.md"
  printf -- '---\nkind: architecture\nupdated: 2026-01-01\n---\n# Arch\n\nSource: [`x`](../../src/x.rs).\n```rust\npub fn x() {}\n```\nSee [x.rs](../../src/x.rs).\n' > "$d/docs/architecture/one.md"
  mkdir -p "$d/docs/performance" "$d/docs/dev"
  printf -- '---\nkind: note\nupdated: 2026-01-01\n---\n# TODO\n\nPlanned work and risk/benefit tracking.\n' > "$d/TODO.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Performance\n\nSee [CLI](../CLI.md).\n' > "$d/docs/performance/README.md"
  printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Baseline\n\nSee [README](README.md).\n' > "$d/docs/performance/baseline.md"
  printf -- '---\nkind: architecture\nupdated: 2026-01-01\n---\n# Dev\n\nSource: [x](../../src/x.rs).\n```text\nflow\n```\nSee [x.rs](../../src/x.rs).\n' > "$d/docs/dev/one.md"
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

# R5: phasing/status wording in a checked release doc.
D="$TMP/r5"; cp -a "$BASE" "$D"; echo "This is planned work." >> "$D/docs/architecture/one.md"
run_case "$D" fail "phasing/status wording" R5

# R6: broken relative link and unresolved § reference.
D="$TMP/r6a"; cp -a "$BASE" "$D"; echo "See [nope](missing.md)." >> "$D/README.md"
run_case "$D" fail "broken link missing.md" "R6 link"
D="$TMP/r6b"; cp -a "$BASE" "$D"; echo 'See `ISA.md` §9.' >> "$D/docs/README.md"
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

# R10: legacy phase/stage code, flat feature ID, or issue ID in a release doc.
D="$TMP/r10a"; cp -a "$BASE" "$D"; echo "Legacy C5 stage." >> "$D/docs/ISA.md"
run_case "$D" fail "legacy phase/stage/feature/issue code" "R10 phase"
D="$TMP/r10b"; cp -a "$BASE" "$D"; echo "Flat F-ISA feature." >> "$D/docs/FEATURES.md"
run_case "$D" fail "legacy phase/stage/feature/issue code" "R10 feature"
D="$TMP/r10c"; cp -a "$BASE" "$D"; echo "Tracking issue I-123." >> "$D/docs/VERIFICATION.md"
run_case "$D" fail "legacy phase/stage/feature/issue code" "R10 issue"
D="$TMP/r10d"; cp -a "$BASE" "$D"; echo "Legacy x1 profile and qemu-virt board." >> "$D/docs/CLI.md"
run_case "$D" fail "legacy phase/stage/feature/issue code" "R10 legacy names"

echo "[check-docs-selftest] OK (R1-R10)"
