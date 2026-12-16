# Docs — map and rules

Top-level truth lives in PLAN.md, STATUS.md and track/. This directory holds design docs and
four audience interfaces. Legacy process/evidence docs (agent/human/beta/features/reviews/
release and the old learn tree) are archived in git history at 796a6b4c and are not active.

## Four interfaces (one per audience)
| Audience | Entry | What it answers |
|---|---|---|
| Owner (human) | [interfaces/owner-human.md](interfaces/owner-human.md) | what you decide, what you learn, what to read, how progress is shown |
| Owner (AI agents) | [interfaces/owner-agent.md](interfaces/owner-agent.md) | how agents work, task/review rules, boundaries, how to report |
| Maintainer / contributor | [interfaces/maintainer.md](interfaces/maintainer.md) | build/test, architecture map, style, how to add ISA/tests/docs |
| Beta / 3rd-party user | [interfaces/beta-user.md](interfaces/beta-user.md) | current status (reset, not ready), future scope, reporting path |

## Architecture (top-level design, P0)
Start with [architecture/README.md](architecture/README.md). Design notes:
- [architecture/isa-ir.md](architecture/isa-ir.md) — typed ISA, decoder/encoder, CSR model, IR
- [architecture/core-system-runtime.md](architecture/core-system-runtime.md) — core, MMU/traps,
  system, runtime, checkpoint, errors
- [architecture/timing-perf.md](architecture/timing-perf.md) — pipeline/timing/cache design and
  experiment protocol
- [architecture/cli-config-testing.md](architecture/cli-config-testing.md) — CLI taxonomy,
  config/env injection, scripts, guest-binary test system

## Subdocs
- Feature details: docs/features/<feature>/ (created with the feature; updated when done)
- ISA details: docs/isa/<extension>/ (created with the extension; status lives in track/ISA.md)
- Learning notes/papers: learn/ (see learn/README.md and learn/ROADMAP.md)
- ADRs: docs/adr/ (short, only for decisions that constrain future work)

## Update rules
1. One fact, one place: status lives in track/; design rationale in architecture/; learning
   material in learn/; never copy status tables into several docs.
2. A doc is done only when its code/tests are done; update both in the same change.
3. No reports, checksums, exit/acceptance/audit files, or per-task dashboards.
4. Link files, don't restate them. Keep top-level docs within one screen where possible.
5. Old claims must be deleted or marked historical; no dual truth.
