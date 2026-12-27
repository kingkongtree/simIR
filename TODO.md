# Global issue-scheduled TODO

The TODO is expressed only as issues with one acceptance criterion each. All issues live
in [docs/ISSUES.md](docs/ISSUES.md) as one register. Future capabilities outside this
release are tracked here with priority, risk and benefit, impact, effort, dependency
order, and phased plans; this file is the single execution plan that adds phase,
dependency order, parallel flags, risk/effort scoring, and goal ownership to that
register.

## Phase model and priority

Phases are execution lanes with strict priority `R0 > R1 > R2 > R3`; `Continuous` runs
across all phases. Phase labels use the fresh R0 sequence introduced with the baseline;
no prior labels are carried in this file.

| Priority | Phase | Theme | State |
|---:|---|---|---|
| 0 | R0 | Baseline and pre-R1 closure | Completed |
| 1 | R1 | Timing and pipeline simulation | Active (replanned after ADR 0043) |
| 2 | R2 | ISA, extension, profile, runtime, board, and device expansion | Planned |
| 3 | R3 | Co-simulation, RTL, and DV | Backlog |
| — | Continuous | Process, tracking, and tooling | Runs across all phases |

## Fields and scoring

- **Phase**: `R0`, `R1`, `R2`, `R3`, or `Continuous` (definitions in the table above).
- **Goal (所属目标)**: the measurable outcome the issue closes.
- **Dependency**: predecessor issue IDs in required order; `Parallel: yes/no` states
  whether the issue can run alongside its predecessor's other successors.
- **P / R / E**: priority 1..5 (P0=5, P1=4, P2=3, P3=2), risk 1..5, effort 1..5.
- **Score**: `0.45 × P + 0.30 × (6 − R) + 0.25 × (6 − E)`, rounded to 2 decimals.
  Rows are sorted by Score descending within each phase.
- **Tracker**: canonical issue detail and acceptance criteria; this table mirrors status.

## R0 — Baseline and pre-R1 closure

Completed: baseline commit landed; PERF-09/PERF-10 delivered and PERF-06/PERF-08 formally
closed by ADR 0041/0042; no open rows remain.

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---|---:|---:|---:|---:|---|---|

## R1 — Timing and pipeline simulation

Completed: TIM-01 (decoupled queue/ROB local model, `timing/model/queue.rs`, `--queue`
rows) and TIM-02 (pinned GEM5 pipeline reference harness with trace adapter, reference
rows, provenance and clean skip) are closed and removed from [ISSUES.md](docs/ISSUES.md);
evidence is in [docs/performance/option-matrix.md](docs/performance/option-matrix.md),
[docs/performance/gem5-reference.md](docs/performance/gem5-reference.md), and
[docs/dev/isa-ir.md §7](docs/dev/isa-ir.md#7-timing-model-timing).
Re-planned on 2026-12-27 after [ADR 0043](docs/adr/0043-offline-o3-dse-surrogate-feedback-plugin.md):
TIM-03 and TIM-04 are promoted to Open because their TIM-01/TIM-02 prerequisites are met;
TIM-06 (cache-dimension parity and typed cache-hierarchy dialect) and TIM-07 (offline
O3/DSE surrogate feedback and external AI plugin) are added; TIM-05 stays Deferred until
a vector microbenchmark matrix is defined. Order: TIM-03/TIM-04 (in parallel) → TIM-06 →
TIM-07; TIM-04 T4-1/T4-2 and TIM-03 X2 memory microbenchmarks feed TIM-06/TIM-07 evidence.

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---|---:|---:|---:|---:|---|---|
| [TIM-06](docs/ISSUES.md#tim-06) | TIMING | Cache-dimension parity and typed cache-hierarchy dialect | TIM-02 → TIM-06; TIM-03 X2 + TIM-04 T4-3 before evidence | partial | 4 | 3 | 4 | 3.20 | Open | [TIM-06](docs/ISSUES.md#tim-06) |
| [TIM-03](docs/ISSUES.md#tim-03) | TIMING | Memory-system, multi-hart, hazard timing | TIM-01 → TIM-02 → TIM-03 | yes | 3 | 4 | 4 | 2.45 | Open | [TIM-03](docs/ISSUES.md#tim-03) |
| [TIM-04](docs/ISSUES.md#tim-04) | TIMING | Offline calibration and op-graph dialect | TIM-01 → TIM-02 → TIM-04 | yes | 3 | 4 | 4 | 2.45 | Open | [TIM-04](docs/ISSUES.md#tim-04) |
| [TIM-05](docs/ISSUES.md#tim-05) | TIMING | GEM5 RVV vector timing reference rows | TIM-02 → TIM-05 | yes | 3 | 4 | 4 | 2.45 | Deferred | [TIM-05](docs/ISSUES.md#tim-05) |
| [TIM-07](docs/ISSUES.md#tim-07) | TIMING | Offline O3/DSE surrogate feedback and external AI plugin | TIM-02 → TIM-04 → TIM-06 → TIM-07; TIM-05 parallel after TIM-02 | no | 3 | 4 | 4 | 2.45 | Open | [TIM-07](docs/ISSUES.md#tim-07) |

## R2 — ISA, extension, profile, runtime, board, and device expansion

Planned phase (after R1).

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---|---:|---:|---:|---:|---|---|
| [COV-02](docs/ISSUES.md#cov-02) | COVERAGE | Real workload coverage for `sstc`/`svadu`/`aia`/`hypervisor`/`rvv` | COV-01 for the `rvv` cell; other cells independent | partial | 4 | 2 | 2 | 4.00 | Open | [COV-02](docs/ISSUES.md#cov-02) |
| [COV-03](docs/ISSUES.md#cov-03) | COVERAGE | Sample kernel-path F/D/A/B execution | none | yes | 4 | 2 | 2 | 4.00 | Open | [COV-03](docs/ISSUES.md#cov-03) |
| [COV-05](docs/ISSUES.md#cov-05) | COVERAGE | `Zicntr`/`Zihpm` real coverage outside kvm-guest | none | yes | 4 | 2 | 2 | 4.00 | Open | [COV-05](docs/ISSUES.md#cov-05) |
| [COV-01](docs/ISSUES.md#cov-01) | COVERAGE | Linux RVV workload with real `Zve64x`/`V` execution | none | yes | 5 | 3 | 3 | 3.90 | Open | [COV-01](docs/ISSUES.md#cov-01) |
| [COV-07](docs/ISSUES.md#cov-07) | COVERAGE | `parallel-batch` CLI/API equivalence coverage | none | yes | 3 | 2 | 2 | 3.55 | Open | [COV-07](docs/ISSUES.md#cov-07) |
| [COV-08](docs/ISSUES.md#cov-08) | COVERAGE | PMP/MMU negative-path fault coverage | none | yes | 3 | 2 | 2 | 3.55 | Open | [COV-08](docs/ISSUES.md#cov-08) |
| [PLAT-03](docs/ISSUES.md#plat-03) | PLATFORM | Zephyr RTOS boot and SMP workload gate | PLAT-01 (device presets) | yes | 3 | 2 | 2 | 3.55 | Deferred | [PLAT-03](docs/ISSUES.md#plat-03) |
| [COV-04](docs/ISSUES.md#cov-04) | COVERAGE | SMP Linux boot workload gate | none | yes | 4 | 3 | 3 | 3.45 | Open | [COV-04](docs/ISSUES.md#cov-04) |
| [COV-09](docs/ISSUES.md#cov-09) | COVERAGE | KVM-guest SMP gate and Zk crypto A/B | none (shared 7.3 asset) | yes | 4 | 3 | 3 | 3.45 | Open | [COV-09](docs/ISSUES.md#cov-09) |
| [COV-10](docs/ISSUES.md#cov-10) | COVERAGE | LLM core-operator workload gate (GEMM/conv/transformer) | none (rootfs rebuild) | yes | 4 | 3 | 3 | 3.45 | Open | [COV-10](docs/ISSUES.md#cov-10) |
| [COV-11](docs/ISSUES.md#cov-11) | COVERAGE | Full-tech-stack workload gate (kernel/drivers/middleware) | none (rootfs rebuild) | yes | 4 | 3 | 3 | 3.45 | Open | [COV-11](docs/ISSUES.md#cov-11) |
| [HOST-02](docs/ISSUES.md#host-02) | RUNTIME | Linux 7.5 KVM RISC-V host delta adoption | HOST-01 → HOST-02 | no | 3 | 3 | 3 | 3.00 | Deferred | [HOST-02](docs/ISSUES.md#host-02) |
| [ISA-05](docs/ISSUES.md#isa-05) | ISA | RVA23.1/RVB23.1 profile refresh and Zibi intake | PROC-01 → ISA-03 → ISA-05 | yes | 3 | 3 | 3 | 3.00 | Open | [ISA-05](docs/ISSUES.md#isa-05) |
| [ISA-03](docs/ISSUES.md#isa-03) | ISA | Unprivileged ISA breadth groups | PROC-01 → ISA-03 | yes | 3 | 3 | 4 | 2.75 | Open | [ISA-03](docs/ISSUES.md#isa-03) |
| [ISA-04](docs/ISSUES.md#isa-04) | ISA | Privileged and system ISA breadth groups | PROC-01 → ISA-04 | yes | 3 | 3 | 4 | 2.75 | Open | [ISA-04](docs/ISSUES.md#isa-04) |
| [HOST-01](docs/ISSUES.md#host-01) | RUNTIME | KVM host completeness beyond marker gate | none (hypervisor-aia covered) | yes | 3 | 3 | 4 | 2.75 | Deferred | [HOST-01](docs/ISSUES.md#host-01) |
| [COV-13](docs/ISSUES.md#cov-13) | COVERAGE | Real-data workload realism (synthetic-input boundary) | none (dataset trigger) | yes | 3 | 3 | 4 | 2.75 | Deferred | [COV-13](docs/ISSUES.md#cov-13) |
| [COV-06](docs/ISSUES.md#cov-06) | COVERAGE | Accelerator/SIMT Linux workload coverage | COV-02 | yes | 3 | 3 | 4 | 2.75 | Open | [COV-06](docs/ISSUES.md#cov-06) |
| [PLAT-07](docs/ISSUES.md#plat-07) | PLATFORM | Community and vendor platform direction watchlist | PROC-01 scan; PLAT-02, ISA-05 | yes | 2 | 3 | 2 | 2.80 | Deferred | [PLAT-07](docs/ISSUES.md#plat-07) |
| [PLAT-01](docs/ISSUES.md#plat-01) | PLATFORM | Demand-driven devices and board presets | none (trigger) | yes | 2 | 3 | 3 | 2.55 | Deferred | [PLAT-01](docs/ISSUES.md#plat-01) |
| [HOST-03](docs/ISSUES.md#host-03) | RUNTIME | KVM guest second-vCPU preemption gap | HOST-02 → HOST-03 | no | 3 | 4 | 4 | 2.45 | Deferred | [HOST-03](docs/ISSUES.md#host-03) |
| [PLAT-04](docs/ISSUES.md#plat-04) | PLATFORM | OpenHarmony RISC-V platform entry | PLAT-01 → PLAT-04; COV-12 (standard system) | yes | 3 | 4 | 4 | 2.45 | Deferred | [PLAT-04](docs/ISSUES.md#plat-04) |
| [PLAT-02](docs/ISSUES.md#plat-02) | PLATFORM | RISC-V Server Platform v1.0 baseline profile | PLAT-01 → PLAT-02 | no | 2 | 3 | 4 | 2.30 | Deferred | [PLAT-02](docs/ISSUES.md#plat-02) |
| [ISA-01](docs/ISSUES.md#isa-01) | ISA | CMO extension support after consumer trigger | none (trigger) | yes | 2 | 3 | 4 | 2.30 | Deferred | [ISA-01](docs/ISSUES.md#isa-01) |
| [COV-12](docs/ISSUES.md#cov-12) | COVERAGE | Full-kernel, driver, and distro-rootfs coverage | none (consumer trigger) | yes | 3 | 4 | 5 | 2.20 | Deferred | [COV-12](docs/ISSUES.md#cov-12) |
| [PLAT-05](docs/ISSUES.md#plat-05) | PLATFORM | AOSP Android RVA23 target study | ISA-05 → PLAT-05; PLAT-01, COV-12 | yes | 3 | 5 | 5 | 1.90 | Deferred | [PLAT-05](docs/ISSUES.md#plat-05) |
| [PLAT-06](docs/ISSUES.md#plat-06) | PLATFORM | QNX 8 RISC-V evaluation watch | vendor BSP trigger | yes | 2 | 5 | 4 | 1.70 | Deferred | [PLAT-06](docs/ISSUES.md#plat-06) |
| [ISA-02](docs/ISSUES.md#isa-02) | ISA | Security, isolation, and IOMMU subset after ADR | ISA-04 → ISA-02 | no | 2 | 5 | 5 | 1.45 | Deferred | [ISA-02](docs/ISSUES.md#isa-02) |

## R3 — Co-simulation, RTL, and DV

Backlog phase (lowest priority, after R2).

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---|---:|---:|---:|---:|---|---|
| [DV-05](docs/ISSUES.md#dv-05) | DV | `kvm-smp` QEMU oracle SMP flag parity (`-smp 2`) | none | yes | 2 | 2 | 2 | 3.10 | Deferred | [DV-05](docs/ISSUES.md#dv-05) |
| [DV-04](docs/ISSUES.md#dv-04) | DV | Frozen QEMU oracle delta probe and re-pin decision | none (probe trigger) | yes | 3 | 3 | 3 | 3.00 | Deferred | [DV-04](docs/ISSUES.md#dv-04) |
| [DV-01](docs/ISSUES.md#dv-01) | DV | Upstream compliance suites, random DV, bounded formal/Sail hooks | none (CI assets) | yes | 3 | 3 | 4 | 2.75 | Open | [DV-01](docs/ISSUES.md#dv-01) |
| [DV-02](docs/ISSUES.md#dv-02) | DV | Sail/Spike differential and RVVTS vector compliance | DV-01 → DV-02 | yes | 3 | 3 | 4 | 2.75 | Deferred | [DV-02](docs/ISSUES.md#dv-02) |
| [COSIM-01](docs/ISSUES.md#cosim-01) | COSIM | External co-sim bridge runtime | TIM-01 → COSIM-01 | yes | 3 | 4 | 4 | 2.45 | Deferred | [COSIM-01](docs/ISSUES.md#cosim-01) |
| [RTL-01](docs/ISSUES.md#rtl-01) | COSIM | RVFI trace and Verilator lockstep | TIM-01 → RTL-01 | yes | 3 | 4 | 4 | 2.45 | Deferred | [RTL-01](docs/ISSUES.md#rtl-01) |
| [DV-03](docs/ISSUES.md#dv-03) | DV | E-Trace 2.0 trace output conformance | RTL-01 → DV-03 | yes | 2 | 3 | 4 | 2.30 | Deferred | [DV-03](docs/ISSUES.md#dv-03) |
| [COSIM-02](docs/ISSUES.md#cosim-02) | COSIM | TLM, Fast Models, LISA adapters | COSIM-01 → COSIM-02 | no | 2 | 4 | 4 | 2.00 | Deferred | [COSIM-02](docs/ISSUES.md#cosim-02) |

## Continuous — Process, tracking, and tooling

Cross-cutting; runs across all phases.

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---|---:|---:|---:|---:|---|---|
| [PROC-01](docs/ISSUES.md#proc-01) | TOOLING | Repeatable official-list and dependency sync | none | yes | 4 | 2 | 3 | 3.75 | Open | [PROC-01](docs/ISSUES.md#proc-01) |
| [TOOL-02](docs/ISSUES.md#tool-02) | TOOLING | Renderer-safe Markdown maintenance | none | yes | 3 | 2 | 2 | 3.55 | Open | [TOOL-02](docs/ISSUES.md#tool-02) |
| [PROC-02](docs/ISSUES.md#proc-02) | TOOLING | Documentation drift and developer-experience gate | none | yes | 3 | 2 | 3 | 3.30 | Open | [PROC-02](docs/ISSUES.md#proc-02) |
| [TOOL-01](docs/ISSUES.md#tool-01) | TOOLING | Hybrid knowledge-base retrieval (trigger-gated) | none | yes | 2 | 3 | 3 | 2.55 | Deferred | [TOOL-01](docs/ISSUES.md#tool-01) |

## Execution order

Phase ladder: `R0 > R1 > R2 > R3` (Continuous across all). R0 is complete; R1 is active
again after the ADR 0043 re-plan: `TIM-01` → `TIM-02` (serial) are closed with evidence
rows, `TIM-03` and `TIM-04` are promoted to Open on their met triggers, `TIM-06`
(cache-dimension parity and typed cache-hierarchy dialect) and `TIM-07` (offline O3/DSE
surrogate feedback and external AI plugin) are added, and `TIM-05` stays on its vector
microbenchmark trigger. R1 order: `TIM-03`/`TIM-04` in parallel → `TIM-06` → `TIM-07`.
R2 follows with the coverage backlog (`COV-01`, `COV-02`, `COV-03`, `COV-05`, `COV-07`,
`COV-08`, `COV-04`, `COV-09`, `COV-10`, `COV-11`), ISA breadth (`ISA-03`, `ISA-04`,
`ISA-05`), and runtime/platform (`HOST-01`, `HOST-02`, and the exploratory workload
targets `PLAT-03` through `PLAT-07` on their triggers). R3 is lowest: `DV-01` → `DV-02`,
then co-sim/RTL adapters. `PROC-01`, `TOOL-02`, `PROC-02` run across all phases.

## Covered capabilities

Covered capabilities are evidenced in release documents and removed from tracking; see
the summary in [docs/ISSUES.md](docs/ISSUES.md#covered-capabilities) and the register at
[docs/ISSUES.md](docs/ISSUES.md).
