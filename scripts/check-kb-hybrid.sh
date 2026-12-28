#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# K3 hybrid KB quality gate: the lexical baseline keeps 100% on the main corpus, hybrid
# mode lifts the paraphrase benchmark accuracy and MRR, and citation accuracy stays clean.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
python3 tools/kb/kb.py ingest >/dev/null
BASE_JSON="$(python3 tools/kb/kb.py eval --queries tools/kb/eval/hybrid_questions.json --json)"
HYB_JSON="$(python3 tools/kb/kb.py eval --queries tools/kb/eval/hybrid_questions.json --hybrid --json)"
MAIN_LEX_JSON="$(python3 tools/kb/kb.py eval --min 1.0 --json)"
MAIN_HYB_JSON="$(python3 tools/kb/kb.py eval --min 1.0 --hybrid --json)"
python3 - "$BASE_JSON" "$HYB_JSON" "$MAIN_LEX_JSON" "$MAIN_HYB_JSON" <<'PY'
import json, sys
base, hyb, main_lex, main_hyb = (json.loads(x) for x in sys.argv[1:5])
problems = []
invalid = [r["invalid"] for r in hyb["results"] if r["invalid"]]
if invalid:
    problems.append(f"invalid hybrid citations: {invalid[:3]}")
if not hyb["accuracy"] > base["accuracy"]:
    problems.append(f"accuracy not improved: lexical={base['accuracy']} hybrid={hyb['accuracy']}")
if not hyb["mrr"] > base["mrr"]:
    problems.append(f"MRR not improved: lexical={base['mrr']} hybrid={hyb['mrr']}")
if hyb["accuracy"] < 1.0:
    problems.append(f"hybrid paraphrase accuracy {hyb['accuracy']} < 1.0")
if main_lex["accuracy"] < 1.0 or main_hyb["accuracy"] < 1.0:
    problems.append(f"main corpus accuracy regressed: lexical={main_lex['accuracy']} hybrid={main_hyb['accuracy']}")
if problems:
    for p in problems:
        print(f"[check-kb-hybrid] FAIL: {p}")
    sys.exit(1)
print(f"[check-kb-hybrid] OK paraphrase lexical={base['accuracy']:.0%}/{base['mrr']:.3f} "
      f"hybrid={hyb['accuracy']:.0%}/{hyb['mrr']:.3f}; main lexical={main_lex['accuracy']:.0%}/{main_lex['mrr']:.3f} "
      f"hybrid={main_hyb['accuracy']:.0%}/{main_hyb['mrr']:.3f}; invalid citations=0")
PY
