# Documentation map

Each fact has one home; writing rules and size budgets live in
[DOCS.md](DOCS.md). Documents describe current behaviour, contracts, implementation, and
evidence for end users and third-party developers. All outstanding work items are tracked
in one register, [ISSUES.md](ISSUES.md), with domain-meaningful identifiers.

## Release references

- [ISA.md](ISA.md) — ISA architecture and extension contracts, runtime profiles,
  specification stages, completeness matrix, workload coverage report, and limitations.
- [ISSUES.md](ISSUES.md) — single issue register across coverage, ISA, timing, co-sim/RTL/DV,
  runtime, platform, performance, and tooling, plus the coverage summary.
- [BASELINES.md](BASELINES.md) — baseline commits, timestamps, lifecycle states, and
  synchronization checklist.
- [audits/2026-12-27-r2-readiness.md](audits/2026-12-27-r2-readiness.md) — release readiness verification report.
- [audits/2026-12-27-version-adjustment-report.md](audits/2026-12-27-version-adjustment-report.md)
  — version baseline adjustment confirmation report.
- [audits/2026-12-27-r3-r5-reconciliation.md](audits/2026-12-27-r3-r5-reconciliation.md) — reconciliation record; GAP verification and operation log sit alongside it.
- [audits/2026-12-27-platform-workload-ambition-assessment.md](audits/2026-12-27-platform-workload-ambition-assessment.md)
  — exploratory platform workload ambition assessment for AOSP Android, OpenHarmony, QNX 8,
  Zephyr RTOS, and community/vendor directions.
- [audits/2026-12-28-plat03-zephyr-gate.md](audits/2026-12-28-plat03-zephyr-gate.md) — Zephyr RTOS gate closure (PLAT-03), pinned assets, marker gate, and PLIC parity note.
- [audits/2026-12-28-r2-trigger-recheck.md](audits/2026-12-28-r2-trigger-recheck.md) — post-Zephyr backlog re-evaluation and PLAT-01 promotion.
- [audits/2026-12-28-plat01-virt-256m.md](audits/2026-12-28-plat01-virt-256m.md) — PLAT-01 preset closure: `virt-256m` 256 MiB preset and Zephyr gate switch.
- [audits/2026-12-28-cov13-realdata-closure.md](audits/2026-12-28-cov13-realdata-closure.md) — COV-13 real-data workload closure: pinned Project Gutenberg #11 corpus and `realdata` initrd gate.
- [audits/2026-12-28-decision-todo-triage.md](audits/2026-12-28-decision-todo-triage.md) — decision-only dependency-free TODO triage. KVM host completeness closure: [audits/2026-12-28-host01-kvm-completeness.md](audits/2026-12-28-host01-kvm-completeness.md); CMO Zicbom/Zicboz/Zicbop closure: [audits/2026-12-28-isa01-cmo-closure.md](audits/2026-12-28-isa01-cmo-closure.md); Server Platform v1.0 assessment and exclusion: [audits/2026-12-28-plat02-server-platform-assessment.md](audits/2026-12-28-plat02-server-platform-assessment.md); AIA GEILEN>=5 board variant closure: [audits/2026-12-28-plat08-geilen7-board.md](audits/2026-12-28-plat08-geilen7-board.md); RVA23S64 composition audit and recorded exclusion: [audits/2026-12-28-isa11-rva23s64-composition-audit.md](audits/2026-12-28-isa11-rva23s64-composition-audit.md); Sdtrig/Sdext closure: [audits/2026-12-28-isa10-sdtrig-sdext-closure.md](audits/2026-12-28-isa10-sdtrig-sdext-closure.md); PCIe minimal subsystem closure: [audits/2026-12-28-plat09-pcie-subsystem.md](audits/2026-12-28-plat09-pcie-subsystem.md); RISC-V IOMMU subset closure: [audits/2026-12-28-plat10-riscv-iommu.md](audits/2026-12-28-plat10-riscv-iommu.md); COV-12 full-config kernel and distro-rootfs closure: [audits/2026-12-28-cov12-distro-rootfs-closure.md](audits/2026-12-28-cov12-distro-rootfs-closure.md); ISA-07 accelerator ISA boundary exclusion: [audits/2026-12-28-isa07-accelerator-isa-exclusion.md](audits/2026-12-28-isa07-accelerator-isa-exclusion.md); issue-driven tracking transition: [audits/2026-12-29-issue-driven-tracking.md](audits/2026-12-29-issue-driven-tracking.md); DV-02 Sail/Spike differential progress: [audits/2026-12-29-dv02-sail-spike-differential-progress.md](audits/2026-12-29-dv02-sail-spike-differential-progress.md); DV-06 QEMU 11.2.0 oracle re-pin and parity re-baseline: [audits/2026-12-29-dv06-qemu-11-2-0-oracle-rebaseline.md](audits/2026-12-29-dv06-qemu-11-2-0-oracle-rebaseline.md); DV-02 Sail/Spike and RVVTS closure: [audits/2026-12-29-dv02-sail-spike-rvvts-closure.md](audits/2026-12-29-dv02-sail-spike-rvvts-closure.md); COV-14 stock-IREE workload pipeline and AME reference backend closure: [audits/2026-12-30-cov14-stock-iree-workload-pipeline.md](audits/2026-12-30-cov14-stock-iree-workload-pipeline.md); ISA-13 AME (Ztt) v0.6 pilot profile, delta table, and oracle closure: [audits/2026-12-30-isa13-ame-ztt-pilot-closure.md](audits/2026-12-30-isa13-ame-ztt-pilot-closure.md); PERF-16 host matrix kernel leaf, delta mapping, and measured rows closure: [audits/2026-12-30-perf16-host-matrix-kernel-and-measured-rows.md](audits/2026-12-30-perf16-host-matrix-kernel-and-measured-rows.md); ACCEL-02 trace-driven device engine prototype, checkpoint identity, and feedback closure: [audits/2026-12-30-accel02-device-engine-closure.md](audits/2026-12-30-accel02-device-engine-closure.md); TOOL-05 separate-project iree-ame bootstrap and ADR 0064 exporter closure: [audits/2026-12-30-tool05-iree-ame-fork-exporter-closure.md](audits/2026-12-30-tool05-iree-ame-fork-exporter-closure.md). v0.6 real YOLOv8n/BERT Linux AME+RVV workloads and host FP32 tile kernels: [audits/2026-12-31-v06-real-model-workloads.md](audits/2026-12-31-v06-real-model-workloads.md); SpacemiT AI stack reference signals: [audits/2026-12-31-spacemit-ai-stack-reference-signals.md](audits/2026-12-31-spacemit-ai-stack-reference-signals.md); UI/MCP release readiness: [audits/2026-12-31-ui-mcp-release-readiness.md](audits/2026-12-31-ui-mcp-release-readiness.md); v0.7.1 AV backend HCI review/release: [audits/2026-12-31-v071-av-backend-hci-review-release.md](audits/2026-12-31-v071-av-backend-hci-review-release.md).
- [audits/2026-12-27-r1-timing-closure.md](audits/2026-12-27-r1-timing-closure.md) — closure
  record for TIM-01 (decoupled queue/ROB local timing) and TIM-02 (pinned GEM5
  reference harness), evidence rows, and gate results.
- [audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) — closure
  record for memory-system/hazard/TLB/contention timing, offline calibration and
  op-graph dialect, cache-dimension parity and dialect, and the offline DSE/O3/profile loop.
- [audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) — closure record: RVV vector timing reference, fuzzy/stress suite, Linux initrd gates, and workload coverage backlog.
- [audits/2026-12-28-cov09-scalar-crypto-closure.md](audits/2026-12-28-cov09-scalar-crypto-closure.md)
  — scalar cryptography, `crypto` profile, and `crypto-zk` gate closure of COV-09.
- [audits/2026-12-28-isa03-04-05-closure.md](audits/2026-12-28-isa03-04-05-closure.md) — `unpriv`/`sv` breadth profiles, u64 extension bits, and RVA23.1/RVB23.1 + Zibi intake closure.
- [audits/2026-12-28-issue-replan.md](audits/2026-12-28-issue-replan.md) — backlog re-evaluation, PLAT-03/DV-04 trigger status, and TODO replanning.
- [performance/README.md](performance/README.md) — performance verification guide and
  mandatory coverage-sync workflow.
- [performance/baseline.md](performance/baseline.md) — latest same-host Linux workload
  baseline and simulator cost profile.
- [performance/option-matrix.md](performance/option-matrix.md) — controlled 3-repetition
  acceleration and timing option matrices, anomalies, and affinity verification.
- [performance/gem5-reference.md](performance/gem5-reference.md) — pinned GEM5 SE pipeline
  reference rows, IPC/stall/cache deltas, provenance, and the clean-skip rule.
- [performance/memory-timing.md](performance/memory-timing.md) — optional hazard,
  TLB/page-walk, and multi-hart contention timing rows.
- [performance/cache-timing.md](performance/cache-timing.md) — cache-dimension parity rows
  (prefetch, replacement, write policy, latencies, MSHR, memory organization).
- [performance/offline-calibration.md](performance/offline-calibration.md) — offline
  calibration dataset/scorer/provenance schemas, pinned score rows, and the op-graph adapter.
- [performance/dse-loop.md](performance/dse-loop.md) — offline DSE search/surrogate/admission
  rows, pinned GEM5 O3 reference rows, timing profiles, and plugin SKIP.
- [performance/vector-timing.md](performance/vector-timing.md) — RVV vector timing
  reference harness, pinned GEM5 RVV O3 rows, occupancy vectors, and host walk times.
- [performance/fuzz-stress.md](performance/fuzz-stress.md) — deterministic bare-metal
  fuzzy/stress timing tests, option-space invariants, and host walk rows.
- [performance/selection-guide.md](performance/selection-guide.md) — scenario-based
  acceleration option selection guide.
- [performance/boot-baselines.md](performance/boot-baselines.md) — four standardized
  Linux boot dimensions and supplementary boot gap tests.
- [GLOSSARY.md](GLOSSARY.md) — plain-language terms.

## Developer guides

The generated command surface is `simir --help` and `simir --accel-list`; docs do not copy
the option table. CLI/config rules, test harness, evidence, and pinned assets live in
[dev/cli-config-testing.md](dev/cli-config-testing.md); the upstream source register and sync checklist live in [dev/upstream-sync.md](dev/upstream-sync.md).

- [dev/README.md](dev/README.md) — third-party developer guide index.
- [dev/architecture.md](dev/architecture.md) — goals, workspace layers, control flow, data
  flow, invariants, standing decisions, where to change what, and the feature map (§12).
- [dev/data-structures.md](dev/data-structures.md) — key data structures, ownership, and
  invariants.
- [dev/interfaces.md](dev/interfaces.md) — crate contracts, core traits, extension
  recipes, and interaction sequences.
- [dev/ir-dialects.md](dev/ir-dialects.md) — instruction IR, observation events, dialect
  framework, and dialect catalog.
- [dev/isa-ir.md](dev/isa-ir.md) — typed ISA, decoder/encoder, CSR, bytes/typed/text, IR
  and timing model boundaries.
- [dev/core-system-runtime.md](dev/core-system-runtime.md) — hart, MMU/traps, TLB,
  fabric/devices, machine runtime, checkpoint, and debug.
- [dev/cli-config-testing.md](dev/cli-config-testing.md) — frontend, configuration,
  scripts, test harness, evidence rules, pinned upstream assets, and KB architecture.
- [dev/board-machine.md](dev/board-machine.md) — board, machine, boot, DTB, and Linux/SMP/
  RTOS gates.
- [dev/extension-seams.md](dev/extension-seams.md) — extension boundaries for
  peripherals, device IR, host backends, co-sim adapters, dependency tiers, and borrowing
  rules.
- [adr/README.md](adr/README.md) — append-only architecture decision records.

## Planning and tools

- [TODO.md](../TODO.md) — issue-level execution plan over [ISSUES.md](ISSUES.md) with
  dependency order, parallel flags, P/R/E score, and goal.
- [tools/kb/README.md](../tools/kb/README.md) — knowledge-base indexing and retrieval.
- [tools/perf/perf.py](../tools/perf/perf.py) — performance capture, report, and drift
  comparison.
- [tests/README.md](../tests/README.md) — guest test protocol and layout.
