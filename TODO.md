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
| 1 | R1 | Timing and pipeline simulation | Completed |
| 2 | R2 | ISA, extension, profile, runtime, board, and device expansion | Active |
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

Completed: TIM-01 (decoupled queue/ROB local model, `--queue` rows), TIM-02 (pinned
GEM5 pipeline reference harness with trace adapter, reference rows, provenance and clean
skip), TIM-03 (optional hazard, TLB/page-walk, and multi-hart contention models with
`store_load`/`tlb_scan` microbenchmarks), TIM-04 (offline calibration dataset/scorer/
provenance and timing op-graph dialect with IREE adapter skip), TIM-06 (cache-dimension
parity, typed cache-hierarchy dialect, and pinned 1:1 GEM5 classic-cache mapping) and
TIM-07 (offline DSE loop, typed candidates and timing profiles, pinned GEM5 O3 preset,
admission evidence and plugin skip) are closed and removed from [ISSUES.md](docs/ISSUES.md);
evidence is in [docs/performance/option-matrix.md](docs/performance/option-matrix.md),
[gem5-reference.md](docs/performance/gem5-reference.md),
[memory-timing.md](docs/performance/memory-timing.md),
[offline-calibration.md](docs/performance/offline-calibration.md),
[cache-timing.md](docs/performance/cache-timing.md),
[dse-loop.md](docs/performance/dse-loop.md),
[docs/dev/isa-ir.md §7](docs/dev/isa-ir.md#7-timing-model-timing), [ADR 0043](docs/adr/0043-offline-o3-dse-surrogate-feedback-plugin.md),
[ADR 0044](docs/adr/0044-cache-hierarchy-dialect-and-gem5-classic-dimension-mapping.md),
[ADR 0045](docs/adr/0045-admitted-timing-profiles-and-offline-dse-loop.md), and the
[R1 closure record](docs/audits/2026-12-27-r1-dse-closure.md). TIM-05 moved into the R2
delivery lane on its met trigger and closed there
([ADR 0046](docs/adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md),
[R2 closure record](docs/audits/2026-12-27-r2-closure.md)).

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---|---:|---:|---:|---:|---|---|

## R2 — ISA, extension, profile, runtime, board, and device expansion

Active phase: the ADR 0046 lane (TIM-05 vector timing reference, TIM-08 bare-metal
fuzzy/stress timing tests, real Linux SMP/SIMT/SIMD initrd gates, and the Linux workload
coverage backlog) is delivered and recorded in the
[R2 closure record](docs/audits/2026-12-27-r2-closure.md); `COV-09` closed by
[ADR 0047](docs/adr/0047-scalar-crypto-zk-profile-and-workload.md); the accepted
ISA-03/ISA-04/ISA-05 subsets closed by
[ADR 0048](docs/adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md). The 2026-12-28
[deferred re-evaluation](docs/audits/2026-12-28-issue-replan.md) promotes `PLAT-03` to
Open on its met R2-workload-headroom trigger; the remaining ISA, runtime, platform, and
coverage rows stay trigger-gated Deferred.

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---|---:|---:|---:|---:|---|---|
| [PLAT-03](docs/ISSUES.md#plat-03) | PLATFORM | Zephyr RTOS boot and SMP workload gate | none | yes | 3 | 2 | 2 | 3.55 | Open | [PLAT-03](docs/ISSUES.md#plat-03) |
| [HOST-02](docs/ISSUES.md#host-02) | RUNTIME | Linux 7.5 KVM RISC-V host delta adoption | HOST-01 → HOST-02 | no | 3 | 3 | 3 | 3.00 | Deferred | [HOST-02](docs/ISSUES.md#host-02) |
| [ISA-09](docs/ISSUES.md#isa-09) | ISA | RVA23.1/RVB23.1 optional extensions and Zibi follow-up | PROC-01 → ISA-09 | yes | 3 | 3 | 3 | 3.00 | Deferred | [ISA-09](docs/ISSUES.md#isa-09) |
| [COV-13](docs/ISSUES.md#cov-13) | COVERAGE | Real-data workload realism (synthetic-input boundary) | none (dataset trigger) | yes | 3 | 3 | 3 | 3.00 | Deferred | [COV-13](docs/ISSUES.md#cov-13) |
| [PLAT-07](docs/ISSUES.md#plat-07) | PLATFORM | Community and vendor platform direction watchlist | PROC-01 scan; PLAT-02, ISA-09 | yes | 2 | 3 | 2 | 2.80 | Deferred | [PLAT-07](docs/ISSUES.md#plat-07) |
| [ISA-06](docs/ISSUES.md#isa-06) | ISA | Remaining unprivileged ISA breadth groups | PROC-01 → ISA-06 | yes | 3 | 3 | 4 | 2.75 | Deferred | [ISA-06](docs/ISSUES.md#isa-06) |
| [ISA-08](docs/ISSUES.md#isa-08) | ISA | Remaining privileged and system ISA breadth groups | PROC-01 → ISA-08 | yes | 3 | 3 | 4 | 2.75 | Deferred | [ISA-08](docs/ISSUES.md#isa-08) |
| [HOST-01](docs/ISSUES.md#host-01) | RUNTIME | KVM host completeness beyond marker gate | none (hypervisor-aia covered) | yes | 3 | 3 | 4 | 2.75 | Deferred | [HOST-01](docs/ISSUES.md#host-01) |
| [ISA-01](docs/ISSUES.md#isa-01) | ISA | CMO extension support after consumer trigger | none (trigger) | yes | 3 | 3 | 4 | 2.75 | Deferred | [ISA-01](docs/ISSUES.md#isa-01) |
| [PLAT-01](docs/ISSUES.md#plat-01) | PLATFORM | Demand-driven devices and board presets | none (trigger) | yes | 2 | 3 | 3 | 2.55 | Deferred | [PLAT-01](docs/ISSUES.md#plat-01) |
| [HOST-03](docs/ISSUES.md#host-03) | RUNTIME | KVM guest second-vCPU preemption gap | HOST-02 → HOST-03 | no | 3 | 4 | 4 | 2.45 | Deferred | [HOST-03](docs/ISSUES.md#host-03) |
| [PLAT-04](docs/ISSUES.md#plat-04) | PLATFORM | OpenHarmony RISC-V platform entry | PLAT-01 → PLAT-04; COV-12 (standard system) | yes | 3 | 4 | 4 | 2.45 | Deferred | [PLAT-04](docs/ISSUES.md#plat-04) |
| [PLAT-02](docs/ISSUES.md#plat-02) | PLATFORM | RISC-V Server Platform v1.0 baseline profile | PLAT-01 → PLAT-02 | no | 2 | 3 | 4 | 2.30 | Deferred | [PLAT-02](docs/ISSUES.md#plat-02) |
| [COV-12](docs/ISSUES.md#cov-12) | COVERAGE | Full-kernel, driver, and distro-rootfs coverage | none (consumer trigger) | yes | 3 | 4 | 5 | 2.20 | Deferred | [COV-12](docs/ISSUES.md#cov-12) |
| [ISA-07](docs/ISSUES.md#isa-07) | ISA | Accelerator ISA domains (Zve/Zvt, NPU matrix/tensor) | none (accelerator trigger) | yes | 2 | 4 | 4 | 2.00 | Deferred | [ISA-07](docs/ISSUES.md#isa-07) |
| [PLAT-05](docs/ISSUES.md#plat-05) | PLATFORM | AOSP Android RVA23 target study | ISA-01, ISA-06, ISA-08, ISA-09 → PLAT-05; PLAT-01, COV-12 | yes | 3 | 5 | 5 | 1.90 | Deferred | [PLAT-05](docs/ISSUES.md#plat-05) |
| [PLAT-06](docs/ISSUES.md#plat-06) | PLATFORM | QNX 8 RISC-V evaluation watch | vendor BSP trigger | yes | 2 | 5 | 4 | 1.70 | Deferred | [PLAT-06](docs/ISSUES.md#plat-06) |
| [ISA-02](docs/ISSUES.md#isa-02) | ISA | Security, isolation, and IOMMU subset after ADR | ISA-08 → ISA-02 | no | 2 | 5 | 5 | 1.45 | Deferred | [ISA-02](docs/ISSUES.md#isa-02) |

## R3 — Co-simulation, RTL, and DV

Backlog phase (lowest priority, after R2). Entry row: `DV-01`; `DV-04` stays
trigger-gated Deferred after the 2026-12-28
[deferred re-evaluation](docs/audits/2026-12-28-issue-replan.md) source check of the
staged QEMU 11.2.0 reference.

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---|---:|---:|---:|---:|---|---|
| [DV-05](docs/ISSUES.md#dv-05) | DV | `kvm-smp` QEMU oracle SMP flag parity (`-smp 2`) | none | yes | 2 | 2 | 2 | 3.10 | Deferred | [DV-05](docs/ISSUES.md#dv-05) |
| [DV-04](docs/ISSUES.md#dv-04) | DV | Frozen QEMU oracle delta probe and re-pin decision | none (probe trigger) | yes | 3 | 3 | 3 | 3.00 | Deferred | [DV-04](docs/ISSUES.md#dv-04) |
| [DV-01](docs/ISSUES.md#dv-01) | DV | Upstream compliance suites, random DV, bounded formal/Sail hooks | none (CI assets) | yes | 3 | 3 | 4 | 2.75 | Open | [DV-01](docs/ISSUES.md#dv-01) |
| [DV-02](docs/ISSUES.md#dv-02) | DV | Sail/Spike differential and RVVTS vector compliance | DV-01 → DV-02 | yes | 3 | 3 | 4 | 2.75 | Deferred | [DV-02](docs/ISSUES.md#dv-02) |
| [COSIM-01](docs/ISSUES.md#cosim-01) | COSIM | External co-sim bridge runtime | TIM-01 (covered) → COSIM-01 | yes | 3 | 4 | 4 | 2.45 | Deferred | [COSIM-01](docs/ISSUES.md#cosim-01) |
| [RTL-01](docs/ISSUES.md#rtl-01) | COSIM | RVFI trace and Verilator lockstep | TIM-01 (covered) → RTL-01 | yes | 3 | 4 | 4 | 2.45 | Deferred | [RTL-01](docs/ISSUES.md#rtl-01) |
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

Phase ladder: `R0 > R1 > R2 > R3` (Continuous across all). R0 and R1 are complete: R1
closed TIM-01/TIM-02, then the ADR 0043 re-plan closed TIM-03/TIM-04, TIM-06, and TIM-07
with pinned evidence rows. R2 is active: the ADR 0046 lane closed TIM-05, TIM-08, and the
Linux workload coverage backlog (`COV-01`..`COV-08`, `COV-10`, `COV-11`) with real Linux
SMP/SIMT/SIMD initrd gates; `COV-09` (KVM guest SMP and Zk crypto A/B) closed by
[ADR 0047](docs/adr/0047-scalar-crypto-zk-profile-and-workload.md); the accepted
ISA-03/ISA-04/ISA-05 subsets closed by
[ADR 0048](docs/adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md). The 2026-12-28
[deferred re-evaluation](docs/audits/2026-12-28-issue-replan.md) promotes `PLAT-03` as
the next R2 row; residual ISA/runtime/platform/coverage rows (`ISA-06`..`ISA-09`, HOST,
PLAT, COV) stay on their named triggers. R3 is lowest: `DV-01` is the Open entry row and
`DV-04` stays on its oracle-delta trigger; `DV-01` → `DV-02`, and co-sim/RTL adapters wait
on endpoint/target triggers. `PROC-01`, `TOOL-02`, `PROC-02` run across all phases.

## Covered capabilities

Covered capabilities are evidenced in release documents and removed from tracking; see
the summary in [docs/ISSUES.md](docs/ISSUES.md#covered-capabilities) and the register at
[docs/ISSUES.md](docs/ISSUES.md).
