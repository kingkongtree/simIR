# tools/kb — local knowledge base (RAG baseline)

Stdlib-only Python (3.11+). No network, no embedding dependency, no daemon.
- Index: SQLite FTS5 (BM25 + heading/title weights), metadata filters, snippets, citations.
- Corpus: release references, developer guides, standards, and planning under `docs/`
  and root `TODO.md` (DOCS.md, ISA.md, ISSUES.md, BASELINES.md, performance/, dev/, GLOSSARY.md, adr/),
  plus `README.md`, `docs/README.md`,
  `src/rust/README.md`, `tests/README.md`, and this file, **plus code** under `src/rust/`,
  `tests/linux/`, and `scripts/` (including `docs/performance/generate-baseline.sh`).
- Code chunks are line-addressed: citations are path#Lstart-Lend; docs use path#section.
- Truth lives in sources; the index is derived and gitignored (tools/kb/index.sqlite).
- Source, guest tests and docs/dev/ walkthroughs are searchable together; code eval
  questions live in tools/kb/eval/questions.json.

## Commands
~~~
scripts/kb.sh ingest
scripts/kb.sh query "typed decoder" --kind architecture --limit 5
scripts/kb.sh query "decode_system csr funct3" --kind code --lang rust --crate isa
scripts/kb.sh query "test exit code QEMU" --crate machine
scripts/kb.sh query "how to add a guest test" --kind architecture
scripts/kb.sh query "load-use forwarding pipeline" --kind code --crate timing
scripts/kb.sh query "effects CFG event schema" --kind code --crate ir
scripts/kb.sh query "PMP" --json --full
scripts/kb.sh query "How is the emulator oracle compared?" --hybrid --limit 5
scripts/kb.sh stats
scripts/kb.sh list
scripts/kb.sh eval --min 1.0
scripts/kb.sh eval --hybrid --min 1.0
python3 tools/kb/kb.py eval --queries tools/kb/eval/hybrid_questions.json --hybrid --json
bash scripts/check-kb-hybrid.sh
bash scripts/check-kb-knowledge.sh
python3 tools/kb/kb.py eval --queries tools/kb/eval/knowledge_questions.json --strict-citations --min 1.0
python3 tools/kb/kb.py meta --path docs/dev/interfaces.md --json
python3 tools/kb/kb.py meta --validate
python3 tools/kb/kb.py refs --json
python3 tools/kb/kb.py refs --validate
python3 tools/kb/kb.py refs --id qemu --json
python3 tools/kb/kb.py recipes list --json
python3 tools/kb/kb.py recipes show add-guest-test --json
python3 tools/kb/kb.py recipes validate --json
python3 tools/kb/test_kb.py
python3 tools/kb/test_codeindex.py
python3 tools/kb/test_knowledge.py
~~~
Direct: python3 tools/kb/kb.py --root . --db /tmp/kb.sqlite ...
Exit codes: 0 ok, 1 no hits (query) / eval below --min, 2 usage/error.

## Design
- Ingest: walk Markdown corpus -> parse optional front-matter if a legacy file has it -> chunk by headings (fences
  respected; long bodies split on blank lines with unique anchors: section, section-2, ...).
  Walk code roots -> chunk Rust by top-level
  items and impl/trait methods (doc comments attached; long bodies split on blank lines) and
  C/asm/scripts by blank-line blocks -> docs/chunks tables + FTS5 (body, heading, title) with
  unindexed metadata (kind, tracks, audience, tags, anchor, lang, crate, chunk id) -> atomic
  replace. Code docs carry lang/crate/start_line/end_line.
- Query: sanitized OR-of-quoted-terms MATCH; BM25 body=1, heading=4, title=6; filters
  kind/audience/track/status/tag/path/lang/crate; snippet(); stable output. Code citations
  keep line anchors; --full prints the chunk body.
- Hybrid mode (--hybrid, optional): fuses the lexical BM25 list with the plural-stem and
  curated-synonym expanded query list by reciprocal rank (weights 1.0 and 0.70), keeping
  the same citations, filters, snippet, and JSON fields; the default lexical path is
  unchanged. No embedding model or external dependency is used.
- Hybrid benchmark (K1/K3): tools/kb/eval/hybrid_questions.json holds 19 paraphrase queries
  whose wording uses synonym/stem variants across docs, code, oracle, and tooling; eval
  reports accuracy and MRR, and scripts/check-kb-hybrid.sh requires hybrid accuracy and MRR
  to improve over the lexical baseline with zero invalid citations while the main corpus
  stays 100% in both modes.
- Knowledge/recipe eval (K1-K4): tools/kb/eval/knowledge_questions.json holds tag categories factual, recipe/flow, citation correctness, refusal, and version_mismatch; --strict-citations makes any invalid citation fail an item and returns invalid_citations; scripts/check-kb-knowledge.sh requires 100% in every category with zero invalid citations.
- Sidecar document metadata (no front matter added to maintained Markdown): `meta` derives path/title/audience/prerequisites/tags/anchors/validation commands/version/source/license/sha256 from maintained docs and stores them in `doc_meta`; `meta --path` returns one document, `meta --validate` checks index freshness and no-front-matter.
- External pinned references: `tools/kb/external_refs.json` registers RISC-V, MLIR/LLVM, IREE, QEMU, GEM5, Linux, OpenSBI, Zephyr metadata with mandatory version pins, source register path, URL, and license; `refs validate` rejects missing fields, unpinned versions, and unknown sources.
- Recipe registry: `tools/kb/recipes/*.json` are structured `simir.recipe/0.1` contracts with audience, minimum version, prerequisites, doc refs/anchors, steps with backend tool IDs, commands, evidence, failure branches, and validation commands; `recipes validate` checks tool IDs against trace-view schema names, anchors against derived doc metadata, command paths, anchors, uniqueness, and `version_mismatch` against the workspace version.
- Eval: tools/kb/eval/questions.json (or any --queries file, object or list form); pass if
  an expected path is in top-k, or if expect_empty is set and the query returns nothing
  (negative/no-hit check); JSON includes accuracy and MRR. Every hit's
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
- doc_meta: derived sidecar rows for maintained Markdown (audience/prerequisites/tags/
  validation_commands/anchors JSON lists, source/license/version/sha256).
- external_refs: pinned external reference metadata rows loaded from external_refs.json.
- recipes: recipe summary rows plus full JSON data loaded from recipes/*.json.
Kinds: architecture, code, adr, feature, isa, doc. Code crates: isa, ir, hart, timing, machine, simctl, workload, scripts.
Repositories documents carry no metadata header; `kind` and `audience` are inferred from the
path (`docs/dev/` and `docs/performance/` are `architecture`; `docs/adr/` is `adr`;
`docs/ISA.md` is `isa` via title/path heuristics; code is `code`).

## Limitations / deliberate scope
- Default retrieval is lexical: paraphrases need query terms, front-matter tags, or the
  optional --hybrid expansion (covered synonym/stem list, not open-vocabulary semantics);
  the corpus is small enough for BM25 to work well. Underscore is tokenized; query both
  decode_system and "decode system" if needed. Long sections split into parts share a
  heading (anchors -2, -3) and can crowd top-k; use --path/--crate/--kind to narrow.
- Code is chunked text, not a semantic index: no call graph/type resolution/rustdoc HTML;
  exact line citations let readers open the source. Not a compiler/IDE replacement.
- No incremental ingest (full rebuild; fast at current size); no LLM calls in the tool.
- Not included: embedding models, incremental hashing, rustdoc HTML or symbol indexes,
  and network services. The lexical index, the optional deterministic hybrid mode, and
  stable citations are the release contract.
