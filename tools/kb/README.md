# tools/kb — local knowledge base (RAG baseline)

Stdlib-only Python (3.11+). No network, no embedding dependency, no daemon.
- Index: SQLite FTS5 (BM25 + heading/title weights), metadata filters, snippets, citations.
- Corpus: PLAN.md, STATUS.md, README.md, track/, docs/, learn/ (Markdown).
- Truth lives in docs; the index is derived and gitignored (learn/rag/index.sqlite).
- Front matter optional; inferred from path/title when absent (see learn/rag/README.md).
- Query returns path#anchor citations; --json for agents; --full for whole chunks.

## Commands
~~~
scripts/kb.sh ingest
scripts/kb.sh query "typed decoder" --track isa --kind architecture --limit 5
scripts/kb.sh query "PMP" --json --full
scripts/kb.sh stats
scripts/kb.sh list
scripts/kb.sh eval --min 0.8
python3 tools/kb/test_kb.py
~~~
Direct: python3 tools/kb/kb.py --root . --db /tmp/kb.sqlite ...

## Design
- Ingest: walk corpus -> parse optional front matter -> chunk by headings (fences respected;
  long bodies split on blank lines) -> docs/chunks tables + FTS5 (body, heading, title) with
  unindexed metadata (kind, tracks, audience, tags, anchor, chunk id) -> atomic replace.
- Query: sanitized OR-of-quoted-terms MATCH; BM25 weights body=1, heading=4, title=6;
  filters kind/audience/track/status/tag/path; snippet(); stable output.
- Eval: learn/rag/eval/questions.json; pass if an expected path is in top-k; small and
  curated, not a leaderboard.

## Limitations / deliberate scope
- Lexical retrieval only: synonyms/paraphrase need query terms or front-matter tags; the
  corpus is small enough for BM25 to work well.
- No incremental ingest (full rebuild; fast at current size); no code/rustdoc ingestion yet
  (could add cargo doc pages later); no LLM calls in the tool.
- Upgrade path: local embeddings + hybrid rerank behind a flag, keeping citations and the
  dependency-free fallback; incremental hashing; agent integration (query before doc edits).
  Do not add a network service or heavy dependency without an owner decision.

## Schema (docs/chunks)
- docs: path (unique), title, kind, audience, tracks, tags, status, updated, sha256, mtime.
- chunks: doc_path, title, kind, audience, tracks, tags, heading, anchor, body.
- chunks_fts: body, heading, title indexed; metadata + anchor + chunk_id unindexed.
