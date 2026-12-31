#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# Knowledge/recipe surface gate: sidecar metadata validation, external pinned references,
# executable recipe validation, and four-category KB eval with strict citations.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
python3 tools/kb/kb.py ingest >/dev/null
python3 tools/kb/kb.py meta --validate
python3 tools/kb/kb.py refs --validate
python3 tools/kb/kb.py recipes validate
JSON="$(python3 tools/kb/kb.py eval --queries tools/kb/eval/knowledge_questions.json --strict-citations --json)"
python3 - "$JSON" <<'PY'
import json, sys
data = json.loads(sys.argv[1])
problems = []
if data["accuracy"] < 1.0:
    problems.append(f"accuracy {data['accuracy']} < 1.0")
if data["invalid_citations"]:
    problems.append(f"invalid citations: {data['invalid_citations']}")
tags = data.get("tags", {})
for tag in ("factual", "recipe", "citation", "refusal", "version_mismatch"):
    stat = tags.get(tag)
    if not stat:
        problems.append(f"missing category tag {tag}")
    elif stat["hits"] != stat["total"]:
        problems.append(f"category {tag} failed: {stat['hits']}/{stat['total']}")
if problems:
    for p in problems:
        print(f"[check-kb-knowledge] FAIL: {p}")
    sys.exit(1)
print("[check-kb-knowledge] OK categories=" + ", ".join(
    f"{tag}:{tags[tag]['hits']}/{tags[tag]['total']}" for tag in sorted(tags)
) + "; invalid citations=0")
PY
