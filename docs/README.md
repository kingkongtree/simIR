---
kind: doc
audience: user maintainer
updated: 2026-12-27
---
# Documentation map

Each fact has one home. Release documents describe current behaviour, contracts,
implementation, and evidence; every uncovered work item is tracked in
[ISSUES.md](ISSUES.md).

## Release references

- [ISA.md](ISA.md) — ISA architecture and extension contracts, extension dependencies,
  runtime profile compositions, official specification stages, and the covered/uncovered
  completeness matrix.
- [CLI.md](CLI.md) — `simir` commands, options, profiles, boards, config, doctor, output
  files, exit codes, scripts, and tool environment variables.
- [FEATURES.md](FEATURES.md) — hierarchical implementation features and subfeatures with
  source-code homes and links to ISA contracts.
- [VERIFICATION.md](VERIFICATION.md) — evidence rules, test inventory, profile/oracle
  matrix, coverage matrix, Linux gates, known limitations, and release exclusions.
- [ISSUES.md](ISSUES.md) — global issue index: covered, open, and parked
  items across ISA, features, workloads, and coverage.
- [performance/r2-baseline.md](performance/r2-baseline.md) — same-host R2 Linux workload
  baseline and simulator cost profile.
- [performance/option-matrix.md](performance/option-matrix.md) — controlled 3-repetition
  acceleration and timing option matrices, anomalies, and affinity verification.
- [performance/selection-guide.md](performance/selection-guide.md) — scenario-based
  acceleration option selection guide.
- [performance/boot-baselines.md](performance/boot-baselines.md) — four standardized
  real-Linux boot dimensions and supplementary boot gap tests.
- [performance/coverage.md](performance/coverage.md) — workload ISA/feature coverage
  evidence report (real vs formal) and weighted gap ranking.
- [REFERENCES.md](REFERENCES.md) — external reading, upstream version pins, and borrowing
  register.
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

## Planning

- [TODO.md](../TODO.md) — issue index mirroring [ISSUES.md](ISSUES.md); the global TODO
  list is expressed exclusively as issues.

## Tools

- [tools/kb/README.md](../tools/kb/README.md) — knowledge-base indexing and retrieval.
- [tools/perf/perf.py](../tools/perf/perf.py) — performance capture, report, and drift comparison.
- [tests/README.md](../tests/README.md) — guest test protocol and layout.
