---
kind: doc
audience: user maintainer
updated: 2026-12-26
---
# Documentation map

Documentation rules live in [DOCS.md](DOCS.md). Each fact has one home.

## Release references

- [ISA.md](ISA.md) — ISA architecture and extension contracts, extension dependencies,
  runtime profile compositions, official specification stages, and the ratified-manual
  completeness matrix.
- [CLI.md](CLI.md) — `simctl` commands, options, profiles, boards, config, doctor, output
  files, exit codes, scripts, and tool environment variables.
- [FEATURES.md](FEATURES.md) — hierarchical implementation features and subfeatures with
  source-code homes and links to ISA contracts.
- [VERIFICATION.md](VERIFICATION.md) — evidence rules, test inventory, profile/oracle
  matrix, coverage matrix, Linux gates, known limitations, and release exclusions.
- [performance/README.md](performance/README.md) — performance baseline home: cost KPIs,
  boot gates, host profiles, timing rows, acceleration tiers (L1 default, L2
  semantic-equivalent, L3 speed-over-determinism), and baseline-capture schema.
- [performance/baseline.md](performance/baseline.md) — baseline capture schema, capture
  automation, frozen baseline, drift gate, and review workflow.
- [performance/profile.md](performance/profile.md) — cycle-sampled host profile baseline and
  optimization decisions.
- [REFERENCES.md](REFERENCES.md) — external reading, upstream version pins, and borrowing
  references.
- [GLOSSARY.md](GLOSSARY.md) — plain-language terms.

## Developer and architecture guides

- [dev/README.md](dev/README.md) — third-party developer guide index and reading paths.
- [dev/architecture.md](dev/architecture.md) — workspace layers, control flow, data flow,
  and diagrams.
- [dev/data-structures.md](dev/data-structures.md) — key data structures, ownership, and
  invariants.
- [dev/interfaces.md](dev/interfaces.md) — crate contracts, core traits, extension
  recipes, and interaction sequences.
- [dev/ir-dialects.md](dev/ir-dialects.md) — instruction IR, observation events, dialect
  framework, and dialect catalog.
- [architecture/README.md](architecture/README.md) — architecture goals, crate map,
  dependency direction, and guided code walkthroughs.
- [architecture/isa-ir.md](architecture/isa-ir.md) — typed ISA, decoder/encoder, CSR,
  bytes/typed/text, IR and LLVM/MLIR boundaries.
- [architecture/core-system-runtime.md](architecture/core-system-runtime.md) — hart,
  MMU/traps, TLB, fabric/devices, machine runtime, checkpoint, and debug.
- [architecture/timing-perf.md](architecture/timing-perf.md) — timing model and experiments.
- [architecture/cli-config-testing.md](architecture/cli-config-testing.md) — frontend,
  configuration, scripts, test harness, and KB architecture.
- [architecture/board-machine.md](architecture/board-machine.md) — board, machine, boot,
  DTB, and Linux/SMP gates.
- [architecture/extension-seams.md](architecture/extension-seams.md) — extension boundaries
  for peripherals, device IR, host backends, and co-sim adapters.
- [architecture/future-tracks.md](architecture/future-tracks.md) — standing direction
  boundaries and dependency-tier policy.
- [adr/README.md](adr/README.md) — append-only architecture decision records.
- [notes/a-coral-spike.md](notes/a-coral-spike.md),
  [notes/x-rvv-profile-plan.md](notes/x-rvv-profile-plan.md), and
  [notes/timing-rob-plan.md](notes/timing-rob-plan.md) — design appendices referenced by
  the ADRs.

## Planning

- [TODO.md](../TODO.md) — single planning and tracking document for capabilities outside
  this release, with priority, risk/benefit, impact, and phased plans.

## Tools

- [tools/kb/README.md](../tools/kb/README.md) — knowledge-base indexing and retrieval.
- [tools/perf/perf.py](../tools/perf/perf.py) — performance capture, report, and drift comparison.
- [tests/guest/README.md](../tests/guest/README.md) — guest test protocol and layout.
