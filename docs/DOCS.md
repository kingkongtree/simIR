---
kind: doc
audience: owner agent maintainer
updated: 2026-12-25
---
# Docs — rules and information architecture

This file is the single authority for how documentation is structured and maintained.
`scripts/check-docs.sh` enforces the mechanical parts of these rules and runs inside
`scripts/check.sh`.

## Three information classes, one home each

| Class | Question it answers | Home |
|---|---|---|
| 1. Requirements & plan | what we build, the plan decomposition, per-stage state | `docs/PLAN.md` (+ `docs/track/FEATURES.md`, `docs/track/ISA.md` matrices) |
| 2. Unresolved & open | open issues, risks, pending owner decisions, track unlock conditions | `docs/track/ISSUES.md` (+ `docs/track/HOST-ACCEL.md`, `docs/architecture/future-tracks.md` §9.4 for unlock conditions and §9.1 for the dependency tiers) |
| 3. Design & implementation | how the code is structured and why | `docs/architecture/*` |

Entry points: `README.md` (one screen: what the project is + reader routing) and
`docs/README.md` (map only). Rules live here.

Reading material has one home each too: `docs/REFERENCES.md` (external reading by area,
upstream pins, community-follow assessment, borrowing register) and `docs/GLOSSARY.md`
(plain-language terms). There is no separate study tree: reading these docs, the source and
the KB *is* the learning activity.

## Current-state style (class-3 docs and code comments)

1. No phasing vocabulary: no cycle names (C1..C6, D0, "Tier 1 complete", "X1 -> X2 -> ...
   ladders), no "delivered/added/implemented in stage X", no dates, no
   "previous/earlier/formerly" narration. A feature is described by what it does now.
   Track labels (A-track / H-track / T-track) name standing workstreams, not phases, and
   may be named. The dependency tiers of ADR 0010 (`docs/architecture/future-tracks.md` §9.1:
   Tier 0 core zero-crate .. Tier 3 never linked) are a standing policy, not a phase, and may
   be named. Open tracks are described by their unlock condition, never by a rank number.
2. No status words (delivered / planned / deferred / gated) in design docs. Open work has
   exactly one home each: `docs/PLAN.md` stage table (sequence), `docs/track/ISSUES.md`
   (issues + pending decisions), `docs/track/` matrices (coverage), `docs/adr/` (decisions),
   `docs/architecture/future-tracks.md` §9.4 (track unlock conditions).
   Inside design text, a gap is a one-line `todo:` that points at its tracker.
3. Short lines over prose: nested bullets mirroring the feature/sub-feature hierarchy,
   one clause per line; a sentence only where hierarchy would distort the meaning.
4. Architecture docs double as the code-reading guide: each functional area states the
   control flow, the data flow and the API/ownership boundary (which crate/module owns
   what, what must not reach where), so reading source follows the document and the
   document *is* the control/data-flow + functional-split spec.

## Diff- and rephase-friendly (all docs)

1. One fact per line: a bullet holds one clause. Do not hard-wrap prose to a column — a
   rewrap rewrites the whole paragraph in the diff.
2. Prefer nested bullets over wide table cells; tables are for short enumerable facts, not
   sentences (a table row is one unreviewable line).
3. Keep a stable order inside a list (alphabetical, crate order, severity, ascending ID) so
   adding an item touches exactly one line.
4. Class-3 docs never name a stage, cycle or sequence position and never say
   "first/next/later": sequence lives only in the `docs/PLAN.md` stage table, so reordering
   the plan changes `docs/PLAN.md` and `docs/track/` and nothing else.
5. A gap in design text is a `todo:` line naming its tracker (`todo: docs/track/ISSUES.md
   I-064`), not "planned for stage X"; a finished capability is described by what it does.
6. Headings are citation anchors: renaming one means updating inbound links and
   `tools/kb/eval/questions.json` in the same change.
7. No dates in current-state text; front-matter `updated` is the only timestamp.

## Code walk and source links (class-3 docs)

1. A read order, module list or "where" claim links to the file it names:
   `[hart/lib.rs](../src/rust/hart/lib.rs)` — link text is the short path, the href is
   relative to the doc file (`docs/architecture/*.md` prefix it with `../../src/rust/`).
   The gate resolves every relative link and fails on a miss.
2. Every fenced code block that transcribes runtime or data flow is preceded by a
   `Source:` line linking the files and symbols it was read from, so a reader can tell
   transcription from invention.
3. Symbols are written `crate::path::symbol` (findable with
   `scripts/kb.sh query --kind code`); line numbers never appear in docs.
4. A cross-file pointer names the section number the target actually has
   (`core-system-runtime.md §4`); the gate checks that section exists. Renaming a heading
   therefore means updating inbound pointers in the same change.
5. Moving or renaming a file updates its inbound links in the same change — the link gate
   is what makes a stale doc a failed check rather than silent rot.
6. Headings stay plain text: they are KB anchors and § targets. Links go in the body, below
   the heading.
7. A repo file named in class-3 prose (a path with a `.rs`/`.c`/`.py`/`.sh`/`.md` suffix
   that exists in the tree) appears as a link, not bare or backticked text; doc-to-doc
   pointers too (`[isa-ir.md §6](architecture/isa-ir.md)` in a `docs/` root file). Exempt:
   fenced blocks, `todo:` tracker
   pointers, upstream files that are not in this repo. The gate enforces this in
   `docs/architecture/`.

## Current-state-only; git and ADR carry history

1. Every document states only the latest truth. No changelog sections, no
   "previous milestone / earlier additions" narration, no per-cycle status retrospectives.
2. Commit hashes of this repository are forbidden outside `docs/adr/` and `evidence/`
   (gate rule). Delivery detail lives in the git history and, where it is a decision, in an
   ADR. Pinning upstream project versions (e.g. a NEMU master SHA in `docs/REFERENCES.md`)
   is not a history reference and is allowed.
3. `docs/adr/` is append-only. Superseding a decision means a new ADR plus a status line in
   the old one; ADRs are never rewritten to describe the present.
4. There is no `STATUS.md`. Stage state is a single table column in `docs/PLAN.md`
   (`done` / `open` / `conditional` / `demand-gated`, optionally qualified by
   `(mechanism)` / `(probe)`).

## One fact, one place

5. Status never appears in class-3 documents or in
   `README.md`/`docs/README.md` prose; those files link to trackers instead of restating them.
6. Cross-references are links (`see docs/track/ISSUES.md I-0xx`, `see ADR 00xx`), never copies.
   A fact may be summarized in one sentence where linked, but the detail lives in one file.
7. How-to text describes the tooling as it is today (profile names, flags, commands),
   not what changed recently.

## Format and gates

8. Every corpus Markdown file under the checked set (see `scripts/check-docs.sh`) carries
   front matter: `kind` (from the KB enum: plan, tracker, architecture, learning,
   note, adr, feature, isa, doc), `audience`, `updated`.
   `kind: status` is not a valid class — there is no status document.
9. Size budgets (gate-enforced): `README.md` ≤ 110 lines, `docs/PLAN.md` ≤ 340,
   `docs/README.md` ≤ 90, `docs/DOCS.md` ≤ 190, `docs/REFERENCES.md` ≤ 260,
   `docs/GLOSSARY.md` ≤ 120, each architecture doc ≤ 520, each tracker ≤ 420.
   "Keep it within one screen" remains the intent; budgets are backstops, not targets.
10. The KB (`tools/kb`, `scripts/kb.sh`) is a derived retrieval layer over these sources —
    truth lives in sources, the index is disposable (`tools/kb/index.sqlite` is gitignored).
    Deleted history is not archived into the KB; `git log`/`git show` and ADRs are the
    history interfaces, and `kb.sh query --kind adr` finds decisions.

## Update workflow per push

11. A code push updates, mechanically and only: the `docs/PLAN.md` stage table row, open rows of
    `docs/track/ISSUES.md`, current matrices in `docs/track/FEATURES.md`/`ISA.md`/`COVERAGE.md`,
    current data in `docs/track/PERF.md`, affected design text in class-3 docs, any new ADR,
    and front-matter `updated` fields. Then run `scripts/check.sh` (KB eval questions are
    part of the gate: if a doc section a question cites moves or dies, fix the question in
    the same commit).
12. Doc-only changes to `docs/` or `docs/track/` re-run `scripts/check-docs.sh` and
    `scripts/kb.sh ingest && scripts/kb.sh eval --min 1.0` at minimum.

## Work protocol (every contributor, human or AI agent)

- Read first: `README.md` -> `docs/PLAN.md` -> `docs/track/ISSUES.md` ->
  `docs/architecture/` -> this file. Use `scripts/kb.sh query "..."` instead of grepping
  blindly; external background is in `docs/REFERENCES.md`.
- Task protocol:
  1. Lead states goal, non-goals, files/scope, acceptance (test or demo), owner question if any.
  2. Author implements; runs fmt/clippy/tests; reports 5 lines: changed, evidence, open risks.
  3. One independent expert reviews the diff (not a report).
  4. Lead merges after tests pass. No new process docs for a task.
  5. Blocked means: state exactly what is blocked and which decision unlocks it.
  - Detached-worktree builds must not poison the main target: keep a worktree-local
    `CARGO_TARGET_DIR` (source the main `scripts/env.sh` for toolchain paths) or run
    `cargo clean -p simctl --release` before the main checks; otherwise embedded worktree
    paths break repo-root tests.
- Review checklist:
  - module boundaries and types preserved; no stringly ISA/exec paths;
  - no magic numbers, env reads or host I/O in core algorithms;
  - guest tests cover the capability; Rust UTs cover module logic only;
  - error/trap paths fail closed; no behaviour change from observers/timing/tracing;
  - fmt/clippy clean; stale docs fixed in the same change;
  - is there a simpler design that teaches better?
- Hard boundaries:
  - no `SIMIR_*` runtime switches, test hooks in core, hardcoded PCs/addresses;
  - no report/audit/checksum/exit dirs, dashboard/PM files, tags/releases;
  - no performance, security or compliance claims without guest/oracle evidence in-tree;
  - no copying claims from git history into current docs;
  - typed errors per crate; no new `unwrap`/`expect` in library code;
  - history rewrite or touching the frozen oracle/testkit gates requires an explicit owner ask.
- Commits: one valuable commit = one capability or fix, with its tests, docs/trackers and
  KB eval; message says why; no micro or process-only commits; drafts stay in `.stage/`.
- Owner interaction:
  - each session starts with a plain summary of at most 10 lines: changed, runs, learned,
    next, with links;
  - one decision per question; make reasonable defaults and proceed;
  - long builds/validation run in background/overnight windows; never busy-poll;
  - new terms go to `docs/GLOSSARY.md`; no internal codenames in communication;
  - default pace is the owner's (currently 12 h/week): a topic is finished when it can be
    explained back and the tests/evidence exist, not on a calendar; personal notes stay in
    gitignored `.stage/`, and a durable one becomes `docs/notes/<topic>.md`.
- If two places disagree, code/tests and `docs/track/` win; fix the docs in the same change.
