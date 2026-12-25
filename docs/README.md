---
kind: doc
audience: owner agent maintainer
updated: 2026-12-25
---
# Docs — map

Documentation rules and the information architecture live in
[DOCS.md](DOCS.md) (enforced by `scripts/check-docs.sh`). Top-level truth:
[PLAN.md](PLAN.md) (requirements + stage table) and [track/](track/ISSUES.md)
(issues, risks, decisions awaiting the owner). Delivery history lives in git; decisions in ADRs.

## Architecture (design and rationale)
Start with [architecture/README.md](architecture/README.md) — goals, crate map,
dependency direction, cross-cutting standards.
- [architecture/isa-ir.md](architecture/isa-ir.md) — typed ISA, decoder/encoder, CSR,
  bytes/typed/text, IR and LLVM/MLIR boundaries.
- [architecture/core-system-runtime.md](architecture/core-system-runtime.md) — hart,
  MMU/traps (incl. two-stage), TLB, fabric/devices, machine runtime, checkpoint, debug.
- [architecture/timing-perf.md](architecture/timing-perf.md) — 5-stage in-order + cache,
  timing IR, experiments, validation.
- [architecture/cli-config-testing.md](architecture/cli-config-testing.md) — CLI/config,
  scripts, testkit/guest protocol, KB/RAG code indexing.
- [architecture/board-machine.md](architecture/board-machine.md) — board/machine, boot,
  DTB, Linux/SMP gates.
- [architecture/extension-seams.md](architecture/extension-seams.md) — third-party guide:
  peripherals, device IR, host backends, co-sim adapters; evidence gates.
- [architecture/future-tracks.md](architecture/future-tracks.md) — standing directions and
  boundaries (LLVM/MLIR, H/security, cosim, verification, host accel, AI/NPU); §9 records
  the dependency-tier policy, dialect-first template and community-follow strategy.

## Working agreements
- [DOCS.md](DOCS.md) — documentation rules *and* the work protocol: task/review flow,
  hard boundaries, commits, owner interaction. Reader routing is in the top-level
  [README.md](../README.md).

## ADRs and subdocs
- [adr/](adr/README.md) — short, append-only; only decisions that constrain future work.
  Supersede with a new ADR; never rewrite an old one to describe the present. Repo commit
  hashes are forbidden outside ADRs and `evidence/` (gate-checked).

## Reading and references
- [architecture/](architecture/README.md) — design specs and the guided code walkthroughs
  (each file carries its own read/modify guide; reading order in architecture/README.md).
- [REFERENCES.md](REFERENCES.md) — external reading by area, upstream version pins (the
  single home for external SHAs), the community-follow assessment and borrowing register.
- [GLOSSARY.md](GLOSSARY.md) — plain-language terms; new doc terms land here.
- `tools/kb/` (outside docs/) — KB implementation, config and eval questions; use
  `scripts/kb.sh query "..."`.
