#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Negative self-tests for scripts/check-docs.sh: build a tiny valid release docs tree,
# assert it passes, then mutate one rule at a time (R1..R13) and require the matching failure.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRATCH="${TMPDIR:-$ROOT/.stage/tmp}"
mkdir -p "$SCRATCH"
TMP="$(mktemp -d "$SCRATCH/check-docs-selftest.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

make_fixture() {
  local d=$1
  rm -rf "$d"
  mkdir -p "$d/scripts" "$d/docs/dev" "$d/docs/performance" "$d/docs/audits" "$d/src"
  cp "$ROOT/scripts/check-docs.sh" "$d/scripts/check-docs.sh"
  printf 'pub fn x() {}\n' > "$d/src/x.rs"
  printf '# Readme\n\nSee [docs](docs/README.md).\n' > "$d/README.md"
  printf '# Readme zh\n\nSee [docs](docs/README.md).\n' > "$d/README.zh-CN.md"
  printf '# Docs\n\nSee [ISA](ISA.md).\n' > "$d/docs/README.md"
  printf '# Documentation standards\n\nWriting rules live here.\n' > "$d/docs/DOCS.md"
  printf '# Issues\n\nTracked issue list.\n\n## Issue index\n\n| ID | Title | Category | Status | Priority | P | R | E | Score |\n|---|---|---|---|---:|---:|---:|---:|---:|\n| [PROC-90](#proc-90) | Sample tracked item | TOOLING | Open | P2 | 3 | 2 | 2 | 3.55 |\n\n## Issue details\n\n### PROC-90\n\n**Sample tracked item**\n\n- Category: TOOLING | Status: Open | Priority: P2\n' > "$d/docs/ISSUES.md"
  printf '# Audit record\n\nChecker and confirmation record.\n' > "$d/docs/audits/record.md"
  printf '# Baselines\n\nSee [ISA](ISA.md).\n' > "$d/docs/BASELINES.md"
  printf '# ISA\n\n## 1. Scope\n' > "$d/docs/ISA.md"
  printf '# Glossary\n' > "$d/docs/GLOSSARY.md"
  printf '# Pins\n\nSource: [x](../../src/x.rs).\n```text\nflow\n```\nSee [x.rs](../../src/x.rs).\n' > "$d/docs/dev/cli-config-testing.md"
  printf '# Baseline\n\nSee [ISA](../ISA.md).\n' > "$d/docs/performance/baseline.md"
  printf '# TODO\n\nOpen and deferred issue tracking.\n\n| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |\n|---|---|---|---|---:|---:|---:|---:|---|---|\n| [PROC-90](docs/ISSUES.md#proc-90) | TOOLING | Sample tracked item | none | yes | 3 | 2 | 2 | 3.55 | Open | [PROC-90](docs/ISSUES.md#proc-90) |\n' > "$d/TODO.md"
  printf '# Dev\n\nSource: [x](../../src/x.rs).\n```text\nflow\n```\nSee [x.rs](../../src/x.rs).\n' > "$d/docs/dev/one.md"
  printf '# Upstream sync\n\nSource: [x](../../src/x.rs).\n\n## Source register\n\n| Source | Kind | Official stage or version | Pin or snapshot | Sync trigger |\n|---|---|---|---|---|\n| Sample | ISA specification | Ratified v1.0 | snapshot 20260120 | Official index update |\n' > "$d/docs/dev/upstream-sync.md"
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

# R3: document metadata header present.
D="$TMP/r3"; cp -a "$BASE" "$D"; printf -- '---\nkind: doc\nupdated: 2026-01-01\n---\n# Glossary\n' > "$D/docs/GLOSSARY.md"
run_case "$D" fail "document metadata header" R3

# R4: README over its 190-line budget.
D="$TMP/r4"; cp -a "$BASE" "$D"; for i in $(seq 1 192); do echo "line $i" >> "$D/README.md"; done
run_case "$D" fail "> budget 190" R4

# R5: phasing/status wording in a checked release doc.
D="$TMP/r5"; cp -a "$BASE" "$D"; echo "This is planned work." >> "$D/docs/dev/one.md"
run_case "$D" fail "phasing/status wording" R5

# R6: broken relative link and unresolved § reference.
D="$TMP/r6a"; cp -a "$BASE" "$D"; echo "See [nope](missing.md)." >> "$D/README.md"
run_case "$D" fail "broken link missing.md" "R6 link"
D="$TMP/r6b"; cp -a "$BASE" "$D"; echo 'See `ISA.md` §9.' >> "$D/docs/README.md"
run_case "$D" fail "has no section" "R6 section"

# R7: architecture fenced block without a Source: line.
D="$TMP/r7"; cp -a "$BASE" "$D"; printf '\n```text\nno source\n```\n' >> "$D/docs/dev/one.md"
run_case "$D" fail "code block without a Source: line" R7

# R8: architecture doc with no link into the code.
D="$TMP/r8"; cp -a "$BASE" "$D"; printf -- '# Arch\n\nSource: prose only.\n```text\nx\n```\n' > "$D/docs/dev/two.md"
run_case "$D" fail "no link into the code" R8

# R9: plain repo path mention in architecture prose instead of a relative link.
D="$TMP/r9"; cp -a "$BASE" "$D"; echo "Also see src/x.rs directly." >> "$D/docs/dev/one.md"
run_case "$D" fail "plain path mention" R9

# R10: legacy phase/stage code, flat feature ID, or issue ID in a release doc.
D="$TMP/r10a"; cp -a "$BASE" "$D"; echo "Legacy C5 stage." >> "$D/docs/ISA.md"
run_case "$D" fail "legacy phase/stage/feature/issue code" "R10 phase"
D="$TMP/r10b"; cp -a "$BASE" "$D"; echo "Flat F-ISA feature." >> "$D/docs/dev/one.md"
run_case "$D" fail "legacy phase/stage/feature/issue code" "R10 feature"
D="$TMP/r10c"; cp -a "$BASE" "$D"; echo "Tracking issue I-123." >> "$D/docs/dev/one.md"
run_case "$D" fail "legacy phase/stage/feature/issue code" "R10 issue"
D="$TMP/r10d"; cp -a "$BASE" "$D"; echo "Legacy x1 profile and qemu-virt board." >> "$D/docs/ISA.md"
run_case "$D" fail "legacy phase/stage/feature/issue code" "R10 legacy names"
D="$TMP/r10e"; cp -a "$BASE" "$D"; echo "Phase R2 begins." >> "$D/docs/ISA.md"
run_case "$D" fail "phase label" "R10 phase label"
D="$TMP/r10f"; cp -a "$BASE" "$D"; echo "Historical R2 record." >> "$D/docs/audits/record.md"
run_case "$D" pass "" "R10 audit history exemption"

# R11: raw HTML constructs and unbalanced markers in checked docs.
D="$TMP/r11a"; cp -a "$BASE" "$D"; printf 'Line one<br>\nline two.\n' >> "$D/README.md"
run_case "$D" fail "raw HTML construct" "R11 br"
D="$TMP/r11b"; cp -a "$BASE" "$D"; printf '\n<a id="sec"></a>\n' >> "$D/docs/ISA.md"
run_case "$D" fail "raw HTML construct" "R11 anchor"
D="$TMP/r11c"; cp -a "$BASE" "$D"; printf '\n<!-- hidden note -->\n' >> "$D/docs/dev/one.md"
run_case "$D" fail "raw HTML construct" "R11 comment"
D="$TMP/r11d"; cp -a "$BASE" "$D"; printf '\nSource: [x](../../src/x.rs).\n```text\n<br>\n```\nUse `<br>` in code only.\n' >> "$D/docs/dev/one.md"
run_case "$D" pass "" "R11 code exemption"
D="$TMP/r11e"; cp -a "$BASE" "$D"; printf '\n[//]: # (demo:start)\nText.\n[//]: # (demo:start)\n' >> "$D/docs/ISA.md"
run_case "$D" fail "marker demo:start has no matching :end" "R11 marker balance"

# R12: register sync between docs/ISSUES.md and TODO.md.
D="$TMP/r12a"; cp -a "$BASE" "$D"; sed -i 's/ | Open | \[PROC-90\]/ | Deferred | [PROC-90]/' "$D/TODO.md"
run_case "$D" fail "PROC-90 status Deferred != Open" "R12 status"
D="$TMP/r12b"; cp -a "$BASE" "$D"; printf '| [PROC-91](docs/ISSUES.md#proc-91) | TOOLING | Orphan | none | yes | 3 | 2 | 2 | 3.55 | Open | [PROC-91](docs/ISSUES.md#proc-91) |\n' >> "$D/TODO.md"
run_case "$D" fail "missing index row for TODO row PROC-91" "R12 orphan"
D="$TMP/r12c"; cp -a "$BASE" "$D"; sed -i '/^### PROC-90$/d' "$D/docs/ISSUES.md"
run_case "$D" fail "missing detail section for PROC-90" "R12 detail"
D="$TMP/r12d"; cp -a "$BASE" "$D"; sed -i 's/| Tracker |/| Track |/' "$D/TODO.md"
run_case "$D" fail "issue table header does not match the required columns" "R12 columns"

# R13: upstream source register presence and row completeness.
D="$TMP/r13a"; cp -a "$BASE" "$D"; sed -i 's/| Sync trigger |/| Trigger |/' "$D/docs/dev/upstream-sync.md"
run_case "$D" fail "register table header does not match the required columns" "R13 columns"
D="$TMP/r13b"; cp -a "$BASE" "$D"; sed -i 's/| snapshot 20260120 |/|  |/' "$D/docs/dev/upstream-sync.md"
run_case "$D" fail "register row has empty or missing cells" "R13 row"
D="$TMP/r13c"; cp -a "$BASE" "$D"; rm "$D/docs/dev/upstream-sync.md"
run_case "$D" fail "missing upstream source register" "R13 presence"

echo "[check-docs-selftest] OK (R1-R13)"
