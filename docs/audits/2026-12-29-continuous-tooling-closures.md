# Continuous tooling closures: TOOL-02, PROC-02, PROC-01 (2026-12-29)

Scope: closes the three owner-approved Continuous tooling rows `TOOL-02` (renderer-safe
Markdown), `PROC-02` (documentation drift and developer-experience gate), and `PROC-01`
(official list and dependency change tracking) on top of the final R2 release baseline
(v0.4.0). The closures are documentation, gate, and knowledge-base changes only: no Rust
runtime source, ISA/profile/board/DTB, checkpoint identity, workload pin, or frozen asset
digest changes. Each closure implements its issue phases and acceptance criterion; the
issue register and TODO rows are removed and the covered capabilities table records the
evidence.

## TOOL-02 — renderer-safe Markdown gate

- `scripts/check-docs.sh` R11 rejects raw HTML constructs outside code fences and inline
  code (`<!--`, `<br>`, `<a id=`, block/media/text tags) and requires balanced
  `[//]: # (...:start)` / `:end` marker pairs in maintained documents.
- `docs/DOCS.md` writing rule 6 and the format-gate list document the renderer-safe rules;
  the KB eval question `q-docs-renderer-safe` covers the rule.
- `scripts/test-check-docs.sh` adds R11 self-tests: `<br>` line break, `<a id>` anchor,
  HTML comment, code-span/fence exemption pass, and an unbalanced marker pair.
- Repository scan finds no raw HTML constructs in maintained docs.

## PROC-02 — documentation drift gate and developer onboarding

- D1 docs gate alignment: `scripts/check-docs.sh` R12 requires every ISSUES index row to
  have a TODO row with the same status and a detail section, forbids orphan TODO rows, and
  requires the TODO issue-table columns; self-test R12 covers status, orphan, detail, and
  column failures (closes reconciliation `RECT-07`).
- D2 interface drift checklist: `docs/dev/README.md` maps CLI, ISA/platform, Rust
  boundary, gate/script, and issue/baseline changes to the documents that change with them.
- D3 onboarding walkthrough: `docs/dev/README.md` adds a fresh-reader walkthrough from
  README through ISA and architecture to cli-config-testing, `scripts/check.sh`, and the
  issue register; every link resolves in the docs gate.
- KB corpus (`RECT-08`): representative eval questions added for the issue register/TODO
  (`q-register-open-r3`) and audit records (`q-audit-plat10-iommu`, `q-audit-zephyr-gate`);
  KB eval reaches 154/154.

## PROC-01 — upstream source register and sync loop

- P1 source register: `docs/dev/upstream-sync.md` registers every pinned specification,
  platform list, tool, asset, and dataset with its official stage or release line,
  version or pin snapshot, and sync trigger: RISC-V ISA manuals, Debug v1.0, Server
  Platform v1.0, RVA23.1/RVB23.1 and Zibi, QEMU 11.1.3, GEM5 v26.0.0.0, LLVM 21.1.8,
  Linux 7.3 LTS, OpenSBI v1.9, Zephyr v4.4.3 and SDK 1.0.1, Debian trixie 13.8, Project
  Gutenberg #11, and the platform/OS direction lists.
- P2 sync checklist: refresh the official list or upstream release note, compare against
  the register and the §6 pins, classify the delta, apply it, then ingest the KB and run
  `scripts/check.sh`.
- P3 disposition loop: every delta maps to no action, matrix update, ADR proposal, or
  evidence update, recorded in the operation log and closure audit.
- `scripts/check-docs.sh` R13 validates the register section, required columns, non-empty
  rows, and at least one row; self-test R13 covers columns, row completeness, and presence.
- `docs/ISA.md §7`, `docs/dev/cli-config-testing.md §6`, `docs/GLOSSARY.md`,
  `docs/dev/README.md`, and `docs/README.md` link the register instead of the covered
  issue; `PROC-01` dependency rows in `TODO.md` and `ISSUES.md` are marked covered.
- Sync sweep at closure: every registered source has an official stage or version and a
  pin; no source trigger fired a pin change, so all deltas classify as no action.

## MSRV verification

The workspace declared no `rust-version` before this pass. Verification against pinned
toolchains: Rust 1.85.0 fails on `unsigned_is_multiple_of`, Rust 1.87.0 fails on
edition-2024 let-chains, and Rust 1.88.0 passes `cargo check --workspace --all-targets
--locked` and `cargo test --workspace --release --locked` (782 passed, 21 ignored). `rust-version = "1.88"` is now declared in `[workspace.package]` and inherited
by all 17 member manifests; `vhost` allows `unknown_lints` so the newer lint name does not
warn on 1.88; [README.md](../../README.md) and [dev/README.md](../dev/README.md) record the
requirement.

## Validation

- `scripts/check-docs.sh` OK (60 files); `scripts/test-check-docs.sh` OK (R1-R13).
- `scripts/check.sh` PASS (782 cargo tests, 21 ignored, docs gate, tool tests, KB
  ingest/tests, KB eval 154/154).
