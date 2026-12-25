# tools/kb — local knowledge base (RAG baseline)

Stdlib-only Python (3.11+). No network, no embedding dependency, no daemon.
- Index: SQLite FTS5 (BM25 + heading/title weights), metadata filters, snippets, citations.
- Corpus: Markdown under `docs/` (PLAN.md, architecture/, track/, REFERENCES.md, GLOSSARY.md,
  adr/), plus `README.md`, `src/rust/README.md`, `tests/guest/README.md` and this file
  **plus code** under src/rust/, tests/guest/, scripts/ (Rust, C, asm, headers, linker, shell).
- Code chunks are line-addressed: citations are path#Lstart-Lend; docs use path#section.
- Truth lives in sources; the index is derived and gitignored (tools/kb/index.sqlite).
- Coding is learning material: source, guest tests and docs/architecture/ walkthroughs are
  searchable together; code eval questions live in tools/kb/eval/questions.json.

## Commands
~~~
scripts/kb.sh ingest
scripts/kb.sh query "typed decoder" --track isa --kind architecture --limit 5
scripts/kb.sh query "decode_system csr funct3" --kind code --lang rust --crate isa
scripts/kb.sh query "test exit code QEMU" --crate machine
scripts/kb.sh query "how to add a guest test" --kind architecture
scripts/kb.sh query "load-use forwarding pipeline" --kind code --crate timing
scripts/kb.sh query "effects CFG event schema" --kind code --crate ir
scripts/kb.sh query "PMP" --json --full
scripts/kb.sh stats
scripts/kb.sh list
scripts/kb.sh eval --min 1.0
python3 tools/kb/test_kb.py
python3 tools/kb/test_codeindex.py
~~~
Direct: python3 tools/kb/kb.py --root . --db /tmp/kb.sqlite ...
Exit codes: 0 ok, 1 no hits (query) / eval below --min, 2 usage/error.

## Design
- Ingest: walk Markdown corpus -> parse optional front matter -> chunk by headings (fences
  respected; long bodies split on blank lines with unique anchors: section, section-2, ...).
  Walk code roots -> chunk Rust by top-level
  items and impl/trait methods (doc comments attached; long bodies split on blank lines) and
  C/asm/scripts by blank-line blocks -> docs/chunks tables + FTS5 (body, heading, title) with
  unindexed metadata (kind, tracks, audience, tags, anchor, lang, crate, chunk id) -> atomic
  replace. Code docs carry lang/crate/start_line/end_line.
- Query: sanitized OR-of-quoted-terms MATCH; BM25 body=1, heading=4, title=6; filters
  kind/audience/track/status/tag/path/lang/crate; snippet(); stable output. Code citations
  keep line anchors; --full prints the chunk body.
- Eval: tools/kb/eval/questions.json; pass if an expected path is in top-k, or if
  expect_empty is set and the query returns nothing (negative/no-hit check). Every hit's
  citation is validated (code: path#Lstart-Lend within file; docs: non-empty anchor); invalid
  hits are reported and ignored. Duplicate citations are collapsed. --min 1.0 is the gate in
  check.sh; small/curated, not a leaderboard. Run after content changes.
- codeindex.py is stdlib-only and unit-tested (test_codeindex.py): discovers code, derives
  lang/crate, chunks Rust items/methods with doc comments and exact line ranges, chunks guest
  C/asm/scripts, and keeps anchors stable for citations.

## Schema (docs/chunks)
- docs: path (unique), title, kind, audience, tracks, tags, status, updated, lang, crate,
  sha256, mtime.
- chunks: doc_path, title, kind, audience, tracks, tags, heading, anchor, body, lang, crate,
  start_line, end_line.
- chunks_fts: body, heading, title indexed; metadata + anchor + lang + crate + chunk_id
  unindexed.
Kinds: architecture, code, tracker, plan, learning, note, adr, feature, isa,
doc. Code crates: isa, ir, hart, timing, machine, testkit, simctl, guest, scripts.
Front matter is optional (inferred from path/title when absent); to state it explicitly:
~~~
---
kind: architecture
audience: [owner, agent, maintainer]
tracks: [isa]
tags: [decoder, rvc, csr]
updated: 2026-12-25
---
~~~

## Limitations / deliberate scope
- Lexical retrieval only: synonyms/paraphrase need query terms or front-matter tags; the
  corpus is small enough for BM25 to work well. Underscore is tokenized; query both
  decode_system and "decode system" if needed. Long sections split into parts share a
  heading (anchors -2, -3) and can crowd top-k; use --path/--crate/--kind to narrow.
- Code is chunked text, not a semantic index: no call graph/type resolution/rustdoc HTML;
  exact line citations let readers open the source. Not a compiler/IDE replacement.
- No incremental ingest (full rebuild; fast at current size); no LLM calls in the tool.
- Upgrade path: local embeddings + hybrid rerank behind a flag, keeping citations and the
  dependency-free fallback; incremental hashing; rustdoc HTML/symbol index if needed; agent
  integration (query before doc/code edits). Do not add a network service or heavy dependency
  without an owner decision.
