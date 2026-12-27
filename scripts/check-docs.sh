#!/usr/bin/env bash
# Documentation gate (release documentation rules): R1 no STATUS.md; R2 no repo commit
# hashes outside docs/adr/ and evidence/; R3 front matter kind/updated; R4 size budgets;
# R5 current-state style (STYLE_RE); R6 links and `file.md §N` pointers resolve;
# R7 architecture fenced blocks carry a `Source:` line; R8 architecture docs link into the
# code; R9 repo-file paths in architecture prose are relative links; R10 legacy stage/phase
# codes in maintained docs.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
fail=0
err() { echo "[check-docs] FAIL: $*"; fail=1; }

# Checked set: the maintained truth surfaces. docs/adr/ is excluded (append-only history);
# docs/REFERENCES.md is hash-exempt (it pins upstream project versions); TODO.md and
# docs/ISSUES.md are exempt from the current-state style rule (they own the issue status
# vocabulary).
CHECKED=(README.md TODO.md docs/README.md docs/ISSUES.md docs/ISA.md docs/CLI.md docs/FEATURES.md docs/VERIFICATION.md docs/REFERENCES.md docs/GLOSSARY.md)
HASH_EXEMPT=(docs/REFERENCES.md)
while IFS= read -r f; do CHECKED+=("$f"); done < <(ls docs/architecture/*.md 2>/dev/null)
while IFS= read -r f; do CHECKED+=("$f"); done < <(ls docs/performance/*.md 2>/dev/null)
while IFS= read -r f; do CHECKED+=("$f"); done < <(ls docs/dev/*.md 2>/dev/null)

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
  # R3: front matter with kind (from KB enum, no 'status') and updated
  head -1 "$f" | grep -q '^---$' || err "$f: missing front matter (rule 8)"
  fm=$(awk '/^---$/{n++; next} n==1{print} n>=2{exit}' "$f")
  kind=$(echo "$fm" | sed -n 's/^kind:[[:space:]]*//p' | head -1)
  updated=$(echo "$fm" | sed -n 's/^updated:[[:space:]]*//p' | head -1)
  case "$kind" in
    doc|isa|feature|architecture|adr|note) ;;
    *) err "$f: front matter kind '$kind' missing or not allowed (doc|isa|feature|architecture|adr|note)";;
  esac
  [ -n "$updated" ] || err "$f: front matter missing 'updated:'"
done

# R4: size budgets
budget() { local f=$1 n=$2; local l; l=$(wc -l < "$f"); [ "$l" -le "$n" ] || err "$f: $l lines > budget $n"; }
budget README.md 110
budget TODO.md 900
budget docs/README.md 100
budget docs/ISSUES.md 500
budget docs/REFERENCES.md 260
budget docs/GLOSSARY.md 130
budget docs/ISA.md 330
budget docs/CLI.md 280
budget docs/FEATURES.md 420
budget docs/VERIFICATION.md 360
for f in docs/architecture/*.md; do budget "$f" 520; done
for f in docs/dev/*.md; do budget "$f" 460; done
for f in docs/performance/*.md; do budget "$f" 200; done

# R5: release current-state style (no phasing/status/tracking vocabulary). TODO.md and
# docs/ISSUES.md are exempt because they own the issue status vocabulary.
STYLE_RE='\bdelivered\b|\bdeferred\b|\bplanned\b|previous milestone|earlier additions|formerly|landed with|probe phase|stage table|tracker|pending owner|open issue'
CLASS3=()
for f in "${CHECKED[@]}"; do
  case "$f" in TODO.md|docs/ISSUES.md) ;; *) CLASS3+=("$f");; esac
done
for f in "${CLASS3[@]}"; do
  [ -f "$f" ] || continue
  hits=$(grep -nE "$STYLE_RE" "$f" || true)
  [ -z "$hits" ] || err "$f: phasing/status wording (current-state style):\n$(echo "$hits" | sed 's/^/    /')"
done

# R10: legacy phase/stage codes, flat feature IDs, and issue IDs outside ADRs/history.
LEGACY_RE='\bC[1-6]\b|C[1-6]-[A-Z0-9]+|\bD0\b|X-TIME|X-SVADU|X-AIA|H-STAGE2|H-VIRT-IRQ|H-KVM-BOOT|A-CORAL|A-GPU|T-(VLITE|UART-PARITY|RVFI-TRACE|TIMING-TEXT|TRACE-GOLDEN|MC-XCHECK|CONFIG-DOCTOR|VERIFY-TOOLING|ISA-EDGE-FIDELITY|COSIM-BRIDGE|DEVICES-EXT|FFI|RTL-LOCKSTEP)|\bF-[A-Z0-9-]+\b|\bI-[0-9]+\b|V-lite|\bc5\b|\bx1\b|\bx2\b|\bh-virt\b|qemu-virt|qemu_virt|\bvlite\b'
for f in "${CHECKED[@]}"; do
  [ -f "$f" ] || continue
  hits=$(grep -nE "$LEGACY_RE" "$f" || true)
  [ -z "$hits" ] || err "$f: legacy phase/stage/feature/issue code (naming rules):\n$(echo "$hits" | sed 's/^/    /')"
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
files = ["README.md", "TODO.md"] + sorted(glob.glob("docs/*.md")) + sorted(glob.glob("docs/architecture/*.md")) + sorted(glob.glob("docs/performance/*.md")) + sorted(glob.glob("docs/dev/*.md"))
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
                os.path.normpath(os.path.join(root, "docs/architecture", name))]
        cand += sorted(glob.glob(os.path.join(root, "docs", "**", base), recursive=True))
        tgt = next((c for c in cand if os.path.isfile(c)), None)
        if tgt is None:
            bad.append(f"{f}: § ref to missing file {name}")
            continue
        if num not in SEC.findall(open(tgt, encoding="utf-8").read()):
            bad.append(f"{f}: {name} has no section §{num}")
    if f.startswith(("docs/architecture/", "docs/dev/")):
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
    if f.startswith(("docs/architecture/", "docs/dev/")):
        body = re.sub(r'```.*?```', '', txt, flags=re.S)
        body = LINKED.sub('', body)
        body = TODOPT.sub('', body)
        for m in CODE_TOKEN.finditer(body):
            tok = m.group(1)
            if not any(p.endswith("/" + tok) or p == tok for p in realfiles):
                continue  # not a repo file (external reference, template, or directory)
            bad.append(f"{f}: plain path mention `{tok}` — link it relative to the doc")
print("\n".join(bad))
print(f"SCANDONE files={len(files)} bad={len(bad)}")
PY
while IFS= read -r line; do
  case "$line" in
    SCANDONE*) ;; *) [ -n "$line" ] && err "$line";;
  esac
done < .stage/tmp/doclinks.out

if [ "$fail" -eq 0 ]; then echo "[check-docs] OK (${#CHECKED[@]} files)"; fi
exit "$fail"