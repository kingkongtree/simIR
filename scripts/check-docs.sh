#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Documentation gate (release documentation rules): R1 no STATUS.md; R2 no repo commit
# hashes outside docs/adr/, evidence/ and pinned-asset docs; R3 no metadata header; R4 budgets;
# R5 current-state style (STYLE_RE); R6 links and `file.md §N` pointers resolve;
# R7 dev fenced blocks carry a `Source:` line; R8 dev docs link into the code; R9 repo-file
# paths in dev prose are relative links; R10 legacy stage/phase codes and phase labels in
# maintained docs (docs/audits history is exempt);
# R11 renderer-safe Markdown (no raw HTML constructs outside code; balanced marker pairs);
# R12 register sync (TODO issue tables mirror the ISSUES index and detail sections);
# R13 upstream source register (required columns; every row carries stage/version, pin, trigger).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
fail=0
err() { echo "[check-docs] FAIL: $*"; fail=1; }

# Checked set: the maintained truth surfaces. docs/adr/ is excluded (append-only history);
# docs/dev/cli-config-testing.md is hash-exempt (it pins upstream project versions); TODO.md and
# docs/ISSUES.md are exempt from the current-state style rule (they own the issue status
# vocabulary).
CHECKED=(README.md README.zh-CN.md TODO.md docs/DOCS.md docs/README.md docs/ISSUES.md docs/BASELINES.md docs/ISA.md docs/GLOSSARY.md)
HASH_EXEMPT=(docs/dev/cli-config-testing.md docs/BASELINES.md)
while IFS= read -r f; do CHECKED+=("$f"); done < <(ls docs/dev/*.md 2>/dev/null)
while IFS= read -r f; do CHECKED+=("$f"); done < <(ls docs/performance/*.md 2>/dev/null)
while IFS= read -r f; do CHECKED+=("$f"); done < <(ls docs/audits/*.md 2>/dev/null)

# R1: no status document
[ -e STATUS.md ] && err "STATUS.md exists: release docs state current behavior and limitations only"

for f in "${CHECKED[@]}"; do
  [ -f "$f" ] || { err "missing $f"; continue; }
  # R2: no repo commit-hash tokens (backticked 7-40 hex), except upstream-pin files
  exempt=no
  for e in "${HASH_EXEMPT[@]}"; do [ "$f" = "$e" ] && exempt=yes; done
  if [ "$exempt" = no ] && grep -qnE '`[0-9a-f]{7,40}`' "$f"; then
    err "$f: commit-hash reference(s): $(grep -noE '`[0-9a-f]{7,40}`' "$f" | tr '\n' ' ')"
  fi
  # R3: no document metadata header; maintained docs start with a '#' heading
  if [ "$(head -1 "$f")" = "---" ]; then
    err "$f: document metadata header (documents start with a '# ' heading, no front matter)"
  fi
  head -1 "$f" | grep -q '^# ' || err "$f: first line is not a '#' heading"
done

# R4: size budgets
budget() { local f=$1 n=$2; local l; l=$(wc -l < "$f"); [ "$l" -le "$n" ] || err "$f: $l lines > budget $n"; }
budget README.md 190
budget README.zh-CN.md 190
budget TODO.md 900
budget docs/README.md 100
budget docs/DOCS.md 180
budget docs/ISSUES.md 700
budget docs/BASELINES.md 120
budget docs/GLOSSARY.md 130
budget docs/ISA.md 440
for f in docs/dev/*.md; do budget "$f" 560; done
for f in docs/performance/*.md; do budget "$f" 240; done
for f in docs/audits/*.md; do budget "$f" 300; done

# R5: release current-state style (no phasing/status/tracking vocabulary). TODO.md and
# docs/ISSUES.md are exempt because they own the issue status vocabulary.
STYLE_RE='\bdelivered\b|\bdeferred\b|\bplanned\b|previous milestone|earlier additions|formerly|landed with|probe phase|stage table|tracker|pending owner|open issue'
CLASS3=()
for f in "${CHECKED[@]}"; do
  case "$f" in TODO.md|docs/ISSUES.md|docs/BASELINES.md|docs/audits/*) ;; *) CLASS3+=("$f");; esac
done
for f in "${CLASS3[@]}"; do
  [ -f "$f" ] || continue
  hits=$(grep -nE "$STYLE_RE" "$f" || true)
  [ -z "$hits" ] || err "$f: phasing/status wording (current-state style):\n$(echo "$hits" | sed 's/^/    /')"
done

# R10: legacy phase/stage codes, flat feature IDs, and issue IDs outside ADRs/history;
# phase labels (R0-R5, Continuous) are banned from maintained docs while the append-only
# docs/audits history keeps its original chronology.
LEGACY_RE='\bC[1-6]\b|C[1-6]-[A-Z0-9]+|\bD0\b|X-TIME|X-SVADU|X-AIA|H-STAGE2|H-VIRT-IRQ|H-KVM-BOOT|A-CORAL|A-GPU|T-(VLITE|UART-PARITY|RVFI-TRACE|TIMING-TEXT|TRACE-GOLDEN|MC-XCHECK|CONFIG-DOCTOR|VERIFY-TOOLING|ISA-EDGE-FIDELITY|COSIM-BRIDGE|DEVICES-EXT|FFI|RTL-LOCKSTEP)|\bF-[A-Z0-9-]+\b|\bI-[0-9]+\b|V-lite|\bc5\b|\bx1\b|\bx2\b|\bh-virt\b|qemu-virt|qemu_virt|\bvlite\b'
PHASE_RE='\bR[0-5]\b|\bContinuous\b'
for f in "${CHECKED[@]}"; do
  [ -f "$f" ] || continue
  hits=$(grep -nE "$LEGACY_RE" "$f" || true)
  [ -z "$hits" ] || err "$f: legacy phase/stage/feature/issue code (naming rules):\n$(echo "$hits" | sed 's/^/    /')"
  case "$f" in
    docs/audits/*) ;;
    *) hits=$(grep -nE "$PHASE_RE" "$f" || true)
       [ -z "$hits" ] || err "$f: phase label in maintained doc (issue-driven tracking):\n$(echo "$hits" | sed 's/^/    /')" ;;
  esac
done

# R6/R7/R8/R9: code-walk links resolve to real files; every fenced block in an architecture doc
# states the source it was read from; `file.md §N` pointers name an existing section; every
# repo-file path mentioned in architecture prose is a relative link (code-walk rule).
mkdir -p .stage/tmp
python3 - <<'PY' > .stage/tmp/doclinks.out 2>&1 || true
import os, re, glob
root = os.popen('pwd').read().strip()
realfiles = []
for top in ("src", "tests", "scripts", "tools", "docs"):
    for dp, dn, fn in os.walk(top):
        realfiles += [os.path.join(dp, x) for x in fn]
realfiles = set(p.replace(os.sep, "/") for p in realfiles)
CODE_TOKEN = re.compile(r'(?<![\w./-])((?:[\w.-]+/)+[\w.-]+|\b[a-zA-Z][\w.-]*\.(?:rs|c|py|sh|md))(?=\b)(?!\()')
LINKED = re.compile(r'\[[^\]]*\]\([^)]*\)')
TODOPT = re.compile(r'todo:\s*[\w./-]+(?:\s+[\w-]+)?')
files = ["README.md", "TODO.md"] + sorted(glob.glob("docs/*.md")) + sorted(glob.glob("docs/performance/*.md")) + sorted(glob.glob("docs/dev/*.md")) + sorted(glob.glob("docs/audits/*.md"))
LINK = re.compile(r'\[[^\]]*\]\(([^)\s]+)\)')
SEC = re.compile(r'^##+\s*(\d+)[.\s]', re.M)
bad, code_refs = [], 0
for f in files:
    if not os.path.isfile(f):
        continue
    d = os.path.dirname(f)
    txt = open(f, encoding="utf-8").read()
    for m in LINK.finditer(txt):
        t = m.group(1)
        if t.startswith(("http://", "https://", "mailto:", "#")):
            continue
        p = t.split("#")[0]
        if p and not os.path.exists(os.path.normpath(os.path.join(d, p))):
            bad.append(f"{f}: broken link {t}")
    for m in re.finditer(r'`?([A-Za-z0-9._/-]+\.md)`?\s*§(\d+)', txt):
        name, num = m.group(1), m.group(2)
        base = os.path.basename(name)
        cand = [os.path.normpath(os.path.join(root, name)),
                os.path.normpath(os.path.join(d, name)),
                os.path.normpath(os.path.join(root, "docs", name)),
                os.path.normpath(os.path.join(root, "docs/dev", name)),
                os.path.normpath(os.path.join(root, "docs/performance", name))]
        cand += sorted(glob.glob(os.path.join(root, "docs", "**", base), recursive=True))
        tgt = next((c for c in cand if os.path.isfile(c)), None)
        if tgt is None:
            bad.append(f"{f}: § ref to missing file {name}")
            continue
        if num not in SEC.findall(open(tgt, encoding="utf-8").read()):
            bad.append(f"{f}: {name} has no section §{num}")
    if f.startswith("docs/dev/"):
        lines = txt.splitlines()
        blocks = [i for i, l in enumerate(lines) if l.startswith("```")]
        for i in blocks[::2]:
            j, ctx = i - 1, []
            while j >= 0 and lines[j].strip() and not lines[j].startswith("#") and len(ctx) < 12:
                ctx.append(lines[j]); j -= 1
            if "Source:" not in " ".join(ctx):
                bad.append(f"{f}:{i+1}: code block without a Source: line")
        if not re.search(r'\]\(\.\./\.\./(src|tests|scripts|tools)/', txt):
            bad.append(f"{f}: no link into the code")
            code_refs += 1
    if f.startswith("docs/dev/"):
        body = re.sub(r'```.*?```', '', txt, flags=re.S)
        body = LINKED.sub('', body)
        body = TODOPT.sub('', body)
        for m in CODE_TOKEN.finditer(body):
            tok = m.group(1)
            if not any(p.endswith("/" + tok) or p == tok for p in realfiles):
                continue  # not a repo file (external reference, template, or directory)
            bad.append(f"{f}: plain path mention `{tok}` — link it relative to the doc")
RAW_HTML = re.compile(r'<!--|<br\s*/?>|<a\s+id\s*=|<details\b|<summary\b|<img\b|<div\b|<span\b|<sub\b|<sup\b|<kbd\b|<hr\b|<center\b|<table\b', re.I)
MARKER = re.compile(r'^\[//\]: # \(([\w-]+):(start|end)\)\s*$', re.M)
for f in files:
    if not os.path.isfile(f):
        continue
    txt = open(f, encoding="utf-8").read()
    prose = re.sub(r'```.*?```', '', txt, flags=re.S)
    prose = re.sub(r'`[^`\n]*`', '', prose)
    for m in RAW_HTML.finditer(prose):
        bad.append(f"{f}: raw HTML construct {m.group(0)!r} (use Markdown or a [//]: # (...) marker)")
    open_markers = []
    for name, kind in MARKER.findall(txt):
        if kind == "start":
            open_markers.append(name)
        elif not open_markers or open_markers.pop() != name:
            bad.append(f"{f}: marker {name}:end has no matching :start")
    for name in open_markers:
        bad.append(f"{f}: marker {name}:start has no matching :end")
print("\n".join(bad))
print(f"SCANDONE files={len(files)} bad={len(bad)}")
PY
while IFS= read -r line; do
  case "$line" in
    SCANDONE*) ;; *) [ -n "$line" ] && err "$line";;
  esac
done < .stage/tmp/doclinks.out

# R12: issue register and execution plan stay in sync. Every ISSUES index row needs a TODO row
# with the same status and a detail section; every TODO row needs an issue index row; every
# TODO table carrying issue rows uses the required columns.
python3 - <<'PY' > .stage/tmp/regcheck.out 2>&1 || true
import re
todo = open("TODO.md", encoding="utf-8").read()
issues = open("docs/ISSUES.md", encoding="utf-8").read()
bad = []
req = "| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |"
idx = {}
for line in issues.splitlines():
    if re.match(r'^\| \[[A-Z]+-\d+\]\(#', line):
        f = line.split("|")
        iid = re.search(r'\[([A-Z]+-\d+)\]', f[1]).group(1)
        idx[iid] = f[4].strip()
rows = {}
for line in todo.splitlines():
    if re.match(r'^\| \[[A-Z]+-\d+\]\(docs/ISSUES\.md#', line):
        f = line.split("|")
        iid = re.search(r'\[([A-Z]+-\d+)\]', f[1]).group(1)
        rows[iid] = f[-3].strip()
tables, cur = [], []
for line in todo.splitlines():
    if line.startswith("|"):
        cur.append(line)
    elif cur:
        tables.append(cur); cur = []
if cur:
    tables.append(cur)
for tbl in tables:
    if any(re.match(r'^\| \[[A-Z]+-\d+\]\(docs/ISSUES\.md#', row) for row in tbl):
        if tbl[0].strip() != req.strip():
            bad.append("TODO.md: issue table header does not match the required columns")
for iid, st in sorted(idx.items()):
    if iid not in rows:
        bad.append(f"TODO.md: missing row for {iid} ({st})")
    elif rows[iid] != st:
        bad.append(f"TODO.md: {iid} status {rows[iid]} != {st}")
    if not re.search(r'^### ' + re.escape(iid) + r'\s*$', issues, re.M):
        bad.append(f"docs/ISSUES.md: missing detail section for {iid}")
for iid in sorted(rows):
    if iid not in idx:
        bad.append(f"docs/ISSUES.md: missing index row for TODO row {iid}")
print("\n".join(bad))
print(f"REGCHECK issues={len(idx)} todo={len(rows)} bad={len(bad)}")
PY
while IFS= read -r line; do
  case "$line" in
    REGCHECK*) ;; *) [ -n "$line" ] && err "$line";;
  esac
done < .stage/tmp/regcheck.out

# R13: the upstream source register exists, uses the required columns, and every row carries
# an official stage or version, a pin or snapshot, and a sync trigger.
python3 - <<'PY' > .stage/tmp/upcheck.out 2>&1 || true
import os
bad, rows = [], []
p = "docs/dev/upstream-sync.md"
if not os.path.isfile(p):
    bad.append(f"{p}: missing upstream source register")
else:
    lines = open(p, encoding="utf-8").read().splitlines()
    start = next((i for i, l in enumerate(lines) if l.strip() == "## Source register"), None)
    if start is None:
        bad.append(f"{p}: missing '## Source register' section")
    else:
        tbl, started = [], False
        for l in lines[start + 1:]:
            if l.startswith("|"):
                tbl.append(l); started = True
            elif started:
                break
        req = "| Source | Kind | Official stage or version | Pin or snapshot | Sync trigger |"
        if not tbl or tbl[0].strip() != req:
            bad.append(f"{p}: register table header does not match the required columns")
        else:
            rows = [r for r in tbl[2:] if r.strip()]
            if not rows:
                bad.append(f"{p}: register table has no rows")
            for r in rows:
                cells = [c.strip() for c in r.strip("|").split("|")]
                if len(cells) != 5 or any(not c for c in cells):
                    bad.append(f"{p}: register row has empty or missing cells: {r[:60]}")
print("\n".join(bad))
print(f"UPCHECK rows={len(rows)} bad={len(bad)}")
PY
while IFS= read -r line; do
  case "$line" in
    UPCHECK*) ;; *) [ -n "$line" ] && err "$line";;
  esac
done < .stage/tmp/upcheck.out

if [ "$fail" -eq 0 ]; then echo "[check-docs] OK (${#CHECKED[@]} files)"; fi
exit "$fail"