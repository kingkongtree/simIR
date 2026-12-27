---
kind: note
audience: maintainer
updated: 2026-12-27
---
# Future capability TODO

This is the single planning and tracking document for capabilities that are not implemented
in the current release. Release references describe current behaviour only. This file owns
future priorities, risk/benefit assessment, impact scope, phased plans, and cross-release
tracking. Detailed design appendices in [docs/notes/](docs/notes/) remain reference material
only; every planning field lives here.
## Planning model

### Status values

| Status | Meaning |
|---|---|
| Proposed | Idea or external trigger recorded, no boundary agreed |
| Scoped | Scope, non-goals, owner references, and acceptance gates agreed |
| Ready | Entry conditions, module boundary, and first phase defined |
| In progress | A phase is active and linked to its implementation change |
| Blocked | Entry or acceptance depends on an unmet external or cross-item condition |
| Done | Delivered, evidenced in release docs, and removed from active tracking |

### Priority levels

| Priority | Meaning |
|---|---|
| P0 | Next release blocker for the stated lane; starts after its prerequisites |
| P1 | High value and low ambiguity; scheduled within its release lane |
| P2 | Valuable but depends on P0/P1 evidence or a concrete scenario |
| P3 | Backlog or research; activates only on a trigger or pinned external input |

### Release lanes

Lanes are planning slots, not API identifiers. A lane can be promoted, split, or reordered
at a release cut without changing capability IDs.

| Lane | Theme | Ordering rule |
|---|---|---|
| R1 | Performance optimization speed/accuracy model, workload harness, and baseline | First: improves every later lane and validates acceleration safety; measured data lives in [docs/performance/](docs/performance/README.md) |
| R2 | CPU vector, matrix, SIMD, and NPU domains | Uses IREE, Coral NPU, and NEMU as gates and reference patterns; builds on the R1 acceleration contract |
| R3 | Timing and pipeline simulation | Uses GEM5 as the pipeline reference and gate; consumes R2 execution and event vocabulary |
| R4 | Co-simulation, RTL, and DV | Uses the R2/R3 event and trace surfaces; each adapter justifies its own claim |
| R5 | ISA, extension, profile, board, and device expansion | Filled on demand by R1 to R4 needs and by community or dependency changes |
| Continuous | Official list sync, dependency tracking, and documentation maintenance | Runs across releases and feeds R1 to R5 plans |

### Common planning rules

- Every capability keeps one module boundary per phase. A phase must have a measurable
  exit, an explicit non-goal, and no silent semantic change to existing profiles or boards.
- Every optimization or acceleration phase records before/after baseline rows in
  [docs/performance/baseline.md](docs/performance/baseline.md) or its linked baseline
  documents before becoming a default.
- Frozen identifiers stay frozen. Existing profiles, checkpoint ABI, oracle strings,
  evidence files, and public CLI behaviour remain valid unless a new ADR explicitly
  supersedes them.
- External references are patterns or gates, never vendored code. Dependency tiers follow
  [docs/architecture/future-tracks.md §9](docs/architecture/future-tracks.md#9-dependency-tiers-and-dialect-first-extension-policy).
- Each delivered capability updates [ISA.md](docs/ISA.md), [CLI.md](docs/CLI.md),
  [FEATURES.md](docs/FEATURES.md), [VERIFICATION.md](docs/VERIFICATION.md), and relevant
  developer documentation in the same change, then marks its TODO entry Done.
- ISA entries map to the official completeness matrix in [ISA.md §7](docs/ISA.md#7-isa-completeness-and-specification-stages).
  Only official-stage `Ratified` specifications may enter a contract or profile; stage
  changes and new catalogue entries are reconciled by `PROC-01`.

### Acceleration model: speed × accuracy (cross-cutting dimension)

No numeric ladder or `-O` aliases. Place a run on two orthogonal axes: the accuracy you
require and the speed you want. Guest-visible architectural state is exact everywhere — any
level that changes it is a defect, not an optimization.

- Accuracy (fidelity floor — which observation surfaces stay valid), strongest first:
  `timing` (timing-model/cycle fidelity plus full trace), `events` (deterministic event
  order, trace and checkpoint identity), `state` (architectural state plus final output).
- Speed (host acceleration), fastest last: `reference` (canonical interpreter), `semantic`
  (bit-exact caches, IR fusion, direct memory, host-SIMD integer), `relaxed` (idle/tick
  fast-forward plus cross-machine batch), `native` (DBT and intra-machine hart threading).

| Accuracy \ Speed | reference | semantic | relaxed | native |
|---|---|---|---|---|
| `timing` | yes | yes, faster | no | no |
| `events` | yes | yes | checkpoint only | no |
| `state` | yes | yes | yes | yes |

The relaxed `events`/checkpoint cell is gated by the cadence-independence audit (PERF-08
N2); until then relaxed keeps `state` only. `semantic` is accuracy-neutral (free speedup).
The CLI takes accuracy and speed intent as words (not numbers), auto-selects the fastest
speed preserving the required accuracy, and rejects an impossible pair with the reason;
`--accel`/`--no-accel`/`--accel-list` tune leaves individually, and a leaf whose minimum
speed exceeds the choice raises speed (lowering accuracy) with a notice. Cycle-approx
u-arch is `timing` accuracy at reference/semantic speed via `simir timing`.
Legacy contract names in existing ADRs and docs map once: L1=`reference`, L2=`semantic`,
L3=`relaxed`; `native` is new. Existing entries keep their names until the rename lands.

Real Linux workloads share one pinned base (OpenSBI v1.9 + upstream Linux 7.3 LTS Image +
base rootfs); per-workload deltas ship as initramfs overlay, virtio-blk disk image
(`virt-full` + canonical-blk), or kernel `.ko`, never a second kernel tree. Toolchain is
LLVM-preferred (upstream clang 21 + lld; kernel LLVM=1); base Linux is upstream latest LTS
only (7.3); vendor forks/BSPs excluded. Harness and asset discipline: WORK-01.

### Cross-release roadmap

| Lane | Capability | Priority | Status | Depends on |
|---|---|---|---|---|
| R2 | [VEC-01 CPU vector profile rvv](#vec-01--cpu-vector-profile-rvv-zve64x-integer-first) | P1 | Done | R1 evidence; ADR 0025 |
| R2 | [VEC-02 CPU vector floating point and full V](#vec-02--cpu-vector-floating-point-and-full-v) | P3 | Done | VEC-01 |
| R2 | [ACC-01 NPU accelerator execution domain](#acc-01--npu-accelerator-execution-domain) | P2 | Done | VEC-01, R1 contract |
| R2 | [ACC-02 Matrix tile accelerator domain](#acc-02--matrix-tile-accelerator-domain) | P3 | Done | ACC-01 |
| R1 | [PERF-06 O3b two-stage TLB/permission cache (plan only)](#perf-06--o3b-two-stage-tlbpermission-cache-plan-only) | P3 | Proposed | PERF-02, PERF-03, ADR 0013 |
| R1 | [PERF-08 Speed and accuracy acceleration model, leaf control, and native leaves](#perf-08--speed-and-accuracy-acceleration-model-leaf-control-and-native-leaves) | P1 | Done (N1–N2); N3–N4 gated | PERF-04, PERF-07, ADR 0027/0029 |
| R1 | [WORK-01 Unified Linux workload harness and asset discipline](#work-01--unified-linux-workload-harness-and-asset-discipline) | P0 | W0–W2 Done; W3 Scoped | PERF-08, PLAT-01 virtio-blk |
| R2 | [ACC-03 Host-SIMD vector and matrix kernels](#acc-03--host-simd-vector-and-matrix-kernels) | P2 | Done | PERF-03, VEC-01 |
| R2 | [ACC-04 GPU SIMT domain](#acc-04--gpu-simt-domain) | P3 | Done | ACC-01, ACC-02 |
| R3 | [TIM-01 ROB and decoupled queue local timing](#tim-01--rob-and-decoupled-queue-local-timing) | P1 | Scoped | pre-R3 gate; ADR 0026; R2 event vocabulary |
| R3 | [TIM-02 GEM5 pipeline reference harness](#tim-02--gem5-pipeline-reference-harness) | P1 | Scoped | TIM-01 trace/config schema |
| R3 | [TIM-03 Memory-system, multi-hart, and hazard timing](#tim-03--memory-system-multi-hart-and-hazard-timing) | P2 | Proposed | TIM-01, TIM-02 |
| R3 | [TIM-04 Offline calibration and op-graph timing dialect](#tim-04--offline-calibration-and-op-graph-timing-dialect) | P2 | Proposed | TIM-01, TIM-02 |
| R4 | [COSIM-01 External co-sim bridge runtime](#cosim-01--external-co-sim-bridge-runtime) | P2 | Scoped | R2/R3 trace surfaces |
| R4 | [COSIM-02 TLM, Fast Models, and LISA adapters](#cosim-02--tlm-fast-models-and-lisa-adapters) | P3 | Proposed | COSIM-01, licensed target |
| R4 | [RTL-01 RVFI trace and Verilator lockstep](#rtl-01--rvfi-trace-and-verilator-lockstep) | P2 | Scoped | pinned RTL target |
| R4 | [DV-01 Compliance, random DV, and formal hooks](#dv-01--compliance-random-dv-and-formal-hooks) | P2 | Scoped | RTL-01 optional, CI assets |
| R5 | [ISA-01 CMO extensions](#isa-01--cmo-extensions) | P2 | Blocked | concrete consumer |
| R5 | [ISA-02 Security, isolation, and IOMMU extensions](#isa-02--security-isolation-and-iommu-extensions) | P3 | Proposed | dedicated ADRs and scenarios |
| R5 | [ISA-03 Additional unprivileged ISA breadth](#isa-03--additional-unprivileged-isa-breadth) | P2 | Scoped | PROC-01 |
| R5 | [ISA-04 Additional privileged and system ISA breadth](#isa-04--additional-privileged-and-system-isa-breadth) | P2 | Scoped | PROC-01 |
| R5 | [HOST-01 KVM host completeness](#host-01--kvm-host-completeness) | P2 | Proposed | hypervisor-aia gates |
| R5 | [PLAT-01 Additional platform devices and board presets](#plat-01--additional-platform-devices-and-board-presets) | P3 | Proposed | concrete consumer or board |
| Continuous | [PROC-01 Official list and dependency change tracking](#proc-01--official-list-and-dependency-change-tracking) | P1 | Ready | pinned reference register |
| Continuous | [PROC-02 Documentation drift and developer-experience gate](#proc-02--documentation-drift-and-developer-experience-gate) | P2 | Scoped | docs/dev and gate scripts |
| Continuous | [TOOL-01 Hybrid knowledge-base retrieval](#tool-01--hybrid-knowledge-base-retrieval) | P3 | Proposed | KB corpus size or user need |

### pre-R3 integration gate

The R2 core (VEC-01, ACC-01..04) is delivered on the single mainline. R3 timing lanes
(TIM-01, TIM-02) consume the R1 acceleration contract, the R2 event vocabulary, and
real-workload measurement bases, so they do not open until this gate closes. Three
bundles — tracked as PERF-08 (A) and WORK-01 (B, C) — are the R1→R3 release-cut condition:

| Bundle | Content | Exit |
|---|---|---|
| A — two-axis model | accuracy/speed intent words, auto-select fastest, `--accel`/`--no-accel`/`--accel-list`, surface rejection by binding class, cadence audit (PERF-08 N1–N2) | Done: CLI/surface tests pass; reference and semantic contracts byte-unchanged (ADR 0040) |
| B — toolchain verify | clang 21 + lld discovery, freestanding static rootfs, LLVM=1 Linux 7.3 Image, QEMU rva23 ↔ clang 21 alignment (WORK-01 W0) | Done: probes logged and pinned in REFERENCES; freestanding workloads boot on the base |
| C — workload matrix | unified base + `simir boot --workload` manifest entry, virtio-blk `root=/dev/vda` gate, llama2.c int8 / ISP conv / software crypto / KVM-guest gates (WORK-01 W1–W2) | Done: deterministic steps/traps and checksums per workload; 3-rep R2 speed×accuracy baseline in [docs/performance/r2-baseline.md](docs/performance/r2-baseline.md) |

The pre-R3 gate is closed: A, B, and C are complete and the R2 baseline matrix is recorded.
Native leaves (PERF-08 N3–N4: DBT and intra-machine hart threading) stay spike-gated by
ADR 0029 §4 and do not block this gate.
## R2 workload coverage priority ranking (2026-12-27)

Measured from the sampled dump + runtime/static evidence in
[docs/performance/coverage.md](docs/performance/coverage.md) and
[docs/ISA.md §8](docs/ISA.md#8-workload-coverage-and-completion-priority). Score =
`0.45 × impact + 0.35 × priority + 0.20 × (6 − cost)`, each dimension 1..5.

| Rank | ID | Gap | Impact | Priority | Cost | Score | Owner |
|---:|---|---|---:|---:|---:|---:|---|
| 1 | GAP-01 | Linux RVV workload (`Zve64x`/`V` real execution) | 5 | 5 | 3 | 4.60 | ISA-03 / R2 vector lane |
| 2 | GAP-02 | Profile matrix coverage (`sstc`/`svadu`/`aia`/`hypervisor`/`rvv`) | 4 | 5 | 2 | 4.35 | WORK-01 / ISA-04 |
| 3 | GAP-04 | Kernel F/D/A/B real-execution sampling | 4 | 4 | 2 | 4.00 | WORK-01 |
| 4 | GAP-03 | SMP Linux boot workload gate | 4 | 4 | 3 | 3.80 | WORK-01 / PLAT-01 |
| 5 | GAP-05 | Zicntr/Zihpm workload coverage | 3 | 4 | 2 | 3.55 | ISA-03 / ISA-04 |
| 6 | GAP-07 | Accelerator/SIMT Linux workload coverage | 4 | 3 | 4 | 3.25 | ACC-01..04 |
| 7 | GAP-06 | `parallel-batch` CLI/API coverage | 3 | 3 | 2 | 3.20 | PERF-08 |
| 8 | GAP-08 | PMP/MMU negative-path coverage | 3 | 3 | 2 | 3.20 | ISA-04 / DV-01 |
| 9 | GAP-09 | CMO extensions (`Zicbom`/`Zicboz`/`Zicbop`) | 3 | 2 | 4 | 2.45 | ISA-01 |
| 10 | GAP-10 | Remaining B subextensions | 2 | 2 | 3 | 2.20 | ISA-03 |
| 11 | GAP-12 | Privileged/system breadth | 2 | 2 | 4 | 2.00 | ISA-04 |
| 12 | GAP-11 | Security/IOMMU extensions | 2 | 2 | 5 | 1.80 | ISA-02 |

Executed supplementary coverage tests (SMP short boot, all profile short boots, checkpoint
split/resume, sampled dump boot) are in
[docs/performance/boot-gap-tests.md](docs/performance/boot-gap-tests.md); the remaining
gaps above stay open until a real Linux workload or targeted gate closes them.
## R1 — Performance optimization and baseline

Measured release baselines live in [docs/performance/kpis.md](docs/performance/kpis.md),
[boot.md](docs/performance/boot.md), [profile.md](docs/performance/profile.md), and
[timing.md](docs/performance/timing.md). Tier contracts are in
[performance/README.md](docs/performance/README.md). Baseline capture records go to
[performance/baseline.md](docs/performance/baseline.md).

Baseline reset (2026-12-26): `simctl/tests/perf.rs` drops the retired Linux 6.6 phased-boot
cases and `perf.py` drops the `boot` suite; `scripts/rebaseline-perf.sh` provides one-click
capture/adopt plus noise-gated atomic replacement of the frozen capture. Linux 7.3 LTS is
the active Linux baseline asset; R2/R3/R5 workload coverage is tracked in
[performance/README.md](docs/performance/README.md#workload-coverage-roadmap-r2r3r5).
The speed×accuracy model, per-leaf control, and the unified Linux workload harness are the
cross-cutting dimension above; delivery is PERF-08 (two-axis options plus native leaves)
and WORK-01 (harness and assets), rephased ahead of R2/R5 breadth.

### PERF-08 — Speed and accuracy acceleration model, leaf control, and native leaves

- Priority: P1
- Lane: R1
- Status: Done (N1–N2; N3–N4 spike-gated)
- Risk: relaxing accuracy beyond the declared floor; native DBT or intra-machine threading
  creates a second semantics path (ADR 0029 kill gate); two-axis options plus leaf control
  can sprawl the CLI surface.
- Benefit: a user-friendly speed×accuracy model (no numbers or aliases) where users state
  the accuracy they need and take the fastest preserving speed; surfaces degrade by binding
  class (state versus cadence) instead of tier splits; native hosts DBT and intra-machine
  hart threading behind spike gates, measured on real workloads (WORK-01), not
  microbenchmarks.
- Impact: `simctl` CLI/help/option resolution, `machine` speed wiring and surface rejection,
  isolated native leaves (ADR 0029 §4 re-adoption and a new ADR 0040); reference and
  semantic contracts unchanged.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| N1 | CLI speed/accuracy/leaf surface | accuracy and speed intent words, impossible-pair rejection, auto-select fastest, `--accel`/`--no-accel`/`--accel-list`, leaf-driven speed raise with notice, help text | accuracy/speed/leaf tests; `--print-config` shows speed/accuracy/leaves/surfaces |
| N2 | Surface-by-binding audit | checkpoint cadence-independence audit; narrow relaxed rejection to cadence-bound surfaces | audit evidence; relaxed keeps ckpt/gdb, rejects timing/trace; tests updated |
| N3 | Native DBT spike | isolated leaf per ADR 0029 §4 (full guest plus random differential, event/trap order) | kill-or-adopt ADR; measured on WORK-01 workloads |
| N4 | Native intra-machine MT experiment | per-hart sharding plus event reconciliation, output equivalence | kill-or-adopt ADR; real-workload makespan plus equivalence |

### WORK-01 — Unified Linux workload harness and asset discipline

- Priority: P0
- Lane: R1
- Status: W0–W2 Done; W3 KVM guest UP Done, SMP/Zk Scoped
- Risk: asset/toolchain drift breaks digest-cached gates; initramfs bloat; vendor fork
  contamination; touching `simctl/tests/workloads_linux.rs` invalidates existing gate caches.
- Benefit: one pinned upstream base (OpenSBI v1.9 + Linux 7.3 LTS + freestanding ext4
  rootfs) serves all real workloads (For_AI llama2.c int8, ISP conv, software crypto, KVM
  Linux guest); LLVM-preferred toolchain; boot checkpoint residency for demo iteration.
  Measurement base for PERF-08 native spikes and the R2/R3 baseline.
- Impact: `tools/` harness, independent test files, `simir boot --workload` manifest entry,
  virtio-blk Linux gate, asset digests; REFERENCES pins for clang/lld/kernel.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| W0 | Probes | virtio-blk `root=/dev/vda` Linux gate; freestanding static rootfs; LLVM=1 `.ko` insmod; QEMU rva23 ↔ clang 21 alignment; ckpt tick audit | each probe logged; gates digest-cached |
| W1 | Base + manifest | LLVM=1 7.3 Image, freestanding ext4 base rootfs, workload manifest + unified boot entry | QEMU differential on shared manifest; legacy gates retired |
| W2 | Workload gates | llama2.c int8, ISP conv, software crypto, KVM guest gates + boot ckpt + sampled dump evidence | deterministic steps/traps + checksums; 3-rep speed/accuracy rows recorded |
| W3 | KVM guest + crypto A/B | Linux-as-KVM-guest (UP→SMP) on same 7.3 tree; Zk A/B after RVA23 | marker/differential gates; asset pins recorded |
## R2 — CPU vector, matrix, SIMD, and NPU domains

Reference inputs: [notes/x-rvv-profile-plan.md](docs/notes/x-rvv-profile-plan.md),
[notes/a-coral-spike.md](docs/notes/a-coral-spike.md), ADR 0025, ADR 0026, and the
external references in [docs/REFERENCES.md](docs/REFERENCES.md). Gates and references:
QEMU 11.1.3 for CPU ISA differential, IREE HAL/Flow/Stream for accelerator contracts,
Coral NPU for the first NPU and matrix target, and NEMU for matrix/config and host-SIMD
patterns. These are references and gates only, never vendored code.

Baseline plan: R2 workloads stay opt-in and append-only - `rvv` vector kernels, `virt-accel`
NPU dispatch/DMA rows, and future ACC-03 host-SIMD kernels are optional suites until their
ADR evidence and differential gates justify promotion; they must not perturb the frozen
reference-accuracy baseline or profiles.

### VEC-01 — CPU vector profile rvv (Zve64x integer first)

- Priority: P1
- Lane: R2
- Status: Done
- Official status: Ratified (V 1.0, official ISA manual snapshot 20260120).
- Risk: vector edge semantics (`vstart`, tail/mask policies, `vill`, fault-only-first) are
  subtle; large opcode tables can sprawl; checkpoint growth can disturb frozen profile
  payloads if gating is wrong.
- Benefit: the appended `rvv` profile executes RVV 1.0 integer vector instructions with
  fixed VLEN=128 while all existing profiles, oracle strings, and checkpoint payloads stay
  frozen. Acceptance is measured by guest differential against the frozen QEMU oracle and
  per-op unit coverage.
- Impact: `isa` (profile bit, decode/encode/format, CSRs), `hart` (vector state and
  execution), `machine` (checkpoint section), `testkit` and `simctl` tests, guest suite
  `tests/README.md/`; no host SIMD in core.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| S0 | External probe only, no repo code change | Frozen-QEMU probe log for `Zve64x`, `vlenb`, `mstatus.VS`, tail/mask policy, `vill`, alignment, `vstart`, fault-only-first, rounding CSRs | Probe answers every question in the design appendix and derives the local oracle string without editing the frozen string |
| S1 | Profile plumbing and checkpoint section | Appended `Zve64x` bit, `rvv` profile, CLI profile selection, profile-bound checkpoint section | Existing profile bitmasks and golden payload lengths unchanged; cross-profile restore fails closed; roundtrip passes |
| S2 | ISA decode/encode/format and CSRs | Vector CSRs and instruction table with typed operands and fail-closed reserved decoding | MC cross-check and exhaustive/negative encoding tests; profile gating tests |
| S3 | Execution semantics in `hart` | Integer vector arithmetic, mask, permute, reduction, fixed-point, load/store and precise trap behaviour | Per-op unit tests and edge-case matrix pass; vector events are normal typed events |
| S4 | Guests and differential gate | `tests/README.md/` and `rvv_guest.rs` differential with checkpoint split/resume | QEMU differential green; full check green; docs and KB updated |

- Result: `rvv` profile bits `0x47fff` (Zve64x bit 18) with CLI/DTB/checkpoint binding;
  vector CSRs and Zve64x decode/encode/format with `+zve64x` MC corpus; hart vector state,
  integer execution, precise `vstart` traps and typed events; `tests/README.md/` (2 guests)
  plus `simctl/tests/rvv_guest.rs` QEMU 11.1.3 differential, profile gating and checkpoint
  split/resume at step 100 (byte-identical); ISA/CLI/FEATURES/VERIFICATION docs and KB
  question updated.

### VEC-02 — CPU vector floating point and full V

- Priority: P1
- Lane: R2
- Status: Done
- Official status: Ratified (V 1.0, official ISA manual snapshot 20260120).
- Risk: host floating-point differences break architectural determinism; enlarging the
  first vector profile would weaken the frozen integer contract.
- Benefit: a separate appended profile for vector floating point with a documented softfloat
  contract and its own evidence, without changing VEC-01. Priority raised: feeds the
  RVA23U64 target (ISA-03) and For_AI fp32 workloads (WORK-01).
- Impact: `isa` vector FP ops, `hart` FP flags/rounding, `testkit` oracle additions,
  separate profile ADR; no host-float shortcuts in core semantics.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| F1 | Determinism contract | ADR defining rounding, NaN, exception flag, and softfloat boundaries | Contract accepted with reference vectors and gate definition |
| F2 | ISA decode and pure scalar reference | Typed vector FP decode and per-op reference model | Exhaustive edge vectors for NaN, flags, rounding, and masked/tail execution |
| F3 | Profile, checkpoint, and differential | Appended profile, checkpoint section, guest differential | Frozen profiles unchanged; QEMU differential green on new guests |

- Result: `rvv-fp` profile bits `0xc7fff` (appended `Extension::V` bit 19 on top of `rvv`)
  with CLI/DTB/misa/checkpoint binding; full V vector FP decode/encode/format and pure
  scalar integer-only `isa::vector_fp` reference with edge unit tests (rounding modes,
  NaN/sNaN/flags, FMA, ROD, conversions, `frec7`/`frsqrt7`, compares, reductions, masks);
  hart vector FP execution with FS/VS gating, dynamic `frm < 5` validation, flag accrual
  and precise traps; `tests/README.md/` (4 guests: digest, illegal matrix, `rvv`
  gate, checkpoint) plus `simctl/tests/rvv_fp_guest.rs` QEMU 11.1.3
  `ORACLE_RVV_FP_CPU` differential, profile/config gating, checkpoint split/resume at
  step 100 byte-identical and bidirectional cross-profile rejection; frozen profiles,
  `ORACLE_CPU`/`ORACLE_RVV_CPU` strings and existing gates unchanged; ISA/CLI/FEATURES/
  VERIFICATION/architecture docs, ADR 0035 and KB question updated.

### ACC-01 — NPU accelerator execution domain

- Priority: P2
- Lane: R2
- Status: Done (ADR 0036)
- Risk: a second execution domain can leak into CPU semantics, create non-deterministic
  scheduling, or grow into an unpinned compiler project. External implementations are
  licensed or evolving.
- Benefit: a deterministic accelerator domain that reuses fabric memory, typed events, and
  checkpoint discipline for a small NPU workload. Success is measurable by workload
  conformance, deterministic replay, and event/timing reuse without changing CPU results.
- Impact: new optional `accel` leaf crate, `fabric` device-local TCM/DMA integration,
  `machine` scheduler and checkpoint hook, `ir` event domain tags, CLI/board surface only
  after ADR; no core dependency on IREE or Spike.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| A1 | Scenario and ADR | Small NPU workload with inputs, expected checksums, target Coral NPU subset, determinism tick rule, state layout | ADR and scenario acceptance criteria pinned before code |
| A2 | Typed accelerator contract crate | Command queue, dispatch/executable descriptor, timeline/fence counters, local memory and DMA interfaces | Unit tests for verify/validate and deterministic ordering; no host threads or wall clock |
| A3 | Memory and DMA integration | Fabric device-local TCM regions and a `Device` DMA engine with explicit ownership and fault rules | Shared-memory and DMA tests pass; canonical CPU memory results unchanged |
| A4 | Execution and observation | Deterministic cooperative dispatch steps, typed events on the shared trace, timing consumer reuse | Workload checksum passes; replay produces identical event traces; CPU traces unchanged |
| A5 | Checkpoint and CLI/board surface | Versioned accelerator state section and typed board/CLI option | Restore roundtrip and fail-closed cross-profile tests; no runtime environment switches |
| A6 | Reference and gate | Optional Tier-1 Spike/MPACT-style probe; IREE HAL/Flow mapping checked offline; Coral NPU patterns documented | Probe skips cleanly when absent; pinned probe log matches workload semantics; no vendored IREE or RTL |

- Result (2026-12-26, ADR 0036): implemented the CoreMini fallback minimal vertical slice
  (`npu_mac8`: mailbox MMIO + bounded 8-entry command queue + 4 KiB ITCM/DTCM + two-phase
  DMA + 8-lane integer MAC/add/mul + timeline/fence) in the safe `accel` leaf crate,
  `fabric::Tcm` ownership rules, deterministic one-quantum machine dispatch and event
  drain, `DomainTag::accelerator(0)` events skipped by CPU timing/RVFI, opt-in
  `virt-accel` board/CLI/config surface, versioned accelerator state payload inside the
  checkpoint devices section with split/resume equivalence and cross-board/profile
  rejection, guest `tests/README.md` + `simctl/tests/accel_guest.rs`,
  independent `docs/VERIFICATION.md` optional Tier-1 probe, and IREE HAL/Flow/Coral NPU
  mapping in ADR 0036. No third-party crates, no `unsafe`, no runtime `SIMIR_*` switch,
  no vendored IREE/RTL; full `RvvCoreMini` RVV execution, interrupts/MSI, matrix/GPU and
  IOMMU remain A-track follow-ups (ACC-02/ACC-04).

### ACC-02 — Matrix tile accelerator domain

- Priority: P3
- Lane: R2
- Status: Done (ADR 0037)
- Official status: Coral NPU experimental `Zvt`; not a ratified RISC-V ISA contract.
- Risk: the matrix extension is experimental and evolving; mixing it into the CPU RVV
  profile would create unstable ISA surface.
- Benefit: a separately gated tile/accumulator execution domain modeled on Coral NPU
  `VmeCoreMini` and NEMU AME/rvt patterns, with its own ISA-like contract and gold model.
- Impact: optional accelerator matrix submodule, local tile memory and load/store
  streaming, event/timing vocabulary; never a CPU hart extension.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| M1 | Reference pin and contract | Pinned upstream matrix spec/reference snapshot, tile/config/accumulator type model, non-goals | Contract review with reference version recorded in [REFERENCES.md](docs/REFERENCES.md) |
| M2 | Reference model | Pure software tile load/store, GEMM accumulate, transpose, and configuration registers | Golden-vector tests for INT8/FP32/BF16 and boundary shapes |
| M3 | Integration | Event and timing annotations through ACC-01 domain, local memory streaming | Deterministic replay and event consistency; CPU regression suite unchanged |

- Result (2026-12-26, ADR 0037): implemented the additive matrix tile submodule in the
  `accel` crate: `accel::matrix` pure reference model with 16 `mt0..mt15` tiles
  (`1..=32` rows/cols), `ElemType::{I8,Bf16,Fp32}`, integer soft-float RNE (no host FP),
  INT8 saturating accumulation, BF16/FP32 accumulate, `C += A * B` with transpose flags,
  transpose and 2D DTCM load/store streaming with padding preservation; additive
  `virt-accel` matrix registers `0x48..0x64` and command kinds 5–8 through the ACC-01
  queue/scheduler; device-attributed DTCM `AccessEvent`s and commit tags; checkpoint
  `ACCEL_STATE_VERSION=2` with fail-closed v1/corrupt/cross-board/profile handling;
  golden-vector tests for INT8/FP32/BF16 and boundary shapes, deterministic replay and
  split/resume tests, MMIO/fault tests and machine register-surface assertions. CPU ISA,
  profiles, boards, ACC-01 guest/probe and CPU traces remain unchanged.

### ACC-03 — Host-SIMD vector and matrix kernels

- Priority: P2
- Lane: R2
- Status: Done
- Risk: host SIMD bugs, non-bit-exact floating point, or `unsafe` intrinsics spread into
  core crates; performance claims outrun evidence.
- Benefit: optional bit-exact integer kernels for selected RVV/matrix operations with
  runtime dispatch and scalar fallback. Target: measured host speedup on pinned workloads
  with identical guest and event results.
- Impact: isolated acceleration leaf modules only, selected through PERF-03 tier contract
  and runtime capability check; canonical scalar path untouched.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| H1 | Kernel leaf and capability dispatch | Runtime feature probe with scalar fallback and no core dependency | Missing host feature falls back cleanly; default tests pass on hosts without SIMD |
| H2 | Integer vector/matrix kernels | Bit-exact kernels for a bounded op list | Differential against scalar reference over generators and all relevant guests |
| H3 | Performance and safety gates | Before/after baseline rows and equivalence evidence | Meets PERF-03 evidence rules; no semantic or trace divergence |

- Result: `hostsimd` leaf crate (zero project deps, `#![deny(unsafe_code)]`, unsafe only in
  `x86.rs`) provides runtime `Backend::{Scalar,Sse2,Avx2}` probe and bit-exact `vec_u32`
  (Add/Mul/Madd) and INT8 GEMM row kernels with scalar fallback; L2 `semantic` enables the
  detected backend in `accel` (`VecMac`, INT8 `MatMul`) and `hart` (unmasked SEW=32 LMUL=1
  `vadd/vmul/vmacc`), L1/default stays scalar. Differential generators, 32x32/transpose
  INT8 GEMM, device event/state, machine Default-vs-Semantic checkpoint and RVV QEMU guest
  L2 checks pass; paired `host_simd_kpis` rows record ~18.9x INT8 32x32 GEMM and ~14% RVV
  loop host speedup with identical outputs (8-lane `VecMac` neutral). Decision:
  [ADR 0038](docs/adr/0038-host-simd-vector-matrix-kernels.md).

### ACC-04 — GPU SIMT domain

- Priority: P3
- Lane: R2
- Status: Done
- Risk: huge scope, memory-model and scheduling complexity, and no concrete consumer in
  the current release.
- Benefit: future SIMT execution domain behind the same accelerator contracts, added only
  after ACC-01 and ACC-02 establish the domain boundary.
- Impact: new optional crates and memory model; no CPU ISA or default runtime change.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| G1 | Scenario and contract | Minimal SIMT workload, warp/lane model, memory model, determinism rule | ADR with measurable workload and oracle definition |
| G2 | Reference execution | Deterministic lane/warp interpreter or model against a fixed kernel set | Golden results and replay checks |
| G3 | Integration | Shared memory, event/timing integration, optional co-sim/RTL adapter | No regression in CPU/accelerator default suites; independent evidence package |

- Result: safe `simt` leaf crate (`#![forbid(unsafe_code)]`) implements one 8-lane lockstep
  warp (`Load`/`Store`/`StoreLane0`/wrapping `Add`/`Mul`/`Madd`/`ShflDown`/`Barrier`), the
  fixed `vec_mac`/`dot_reduce` kernel set, bounded mailbox queue (depth 8), device-local
  shared `fabric::Tcm` with explicit DMA ownership and two-phase DMA over shared board RAM,
  and the deterministic `simt_warp8` workload (9 words, FNV-1a `0xf64dc49795f803a6`) with
  replay and split/resume checks. Opt-in `virt-simt` board/CLI/config adds a non-DTB 4 KiB
  mailbox at `0x0010_3000`; one machine quantum per dispatch runs the device before the
  hart step with DMA pumped in the same tick; events use `DomainTag::accelerator(1)`
  (RAM DMA access, device shared-memory access, per-command commits) and CPU traces/timing
  skip non-Hart domains. `SIMT_STATE_VERSION=1` payload in the existing devices section
  fails closed on corrupt, cross-board (`virt`/`virt-accel` <-> `virt-simt`) and
  cross-profile restore; board identity appends SIMT geometry only for boards with `simt`.
  Evidence: `simt` UTs, `machine/tests/simt.rs` (geometry, MMIO, trace/replay, L1/L2
  equivalence, checkpoint split/resume) and the unified Linux workload gate. The old
  Linux 6.12 SIMT/SIMD guest gate was retired with the legacy guest suite; real Linux
  SIMT/SIMD workload coverage is tracked as GAP-07 in
  [docs/ISA.md §8](docs/ISA.md#8-workload-coverage-and-completion-priority) and
  [docs/performance/coverage.md](docs/performance/coverage.md). Baseline perf rows are in
  `docs/performance/kpis.md` and `baseline.md`. Optional co-sim/RTL adapter remains
  outside this slice; no CPU ISA/profile, accelerator or default-suite change. Decision:
  [ADR 0039](docs/adr/0039-gpu-simt-domain.md).
## R3 — Timing and pipeline simulation

Baseline timing data lives in [docs/performance/timing.md](docs/performance/timing.md) and
the model contract in [docs/architecture/timing-perf.md](docs/architecture/timing-perf.md).
GEM5 is the pipeline reference and gate for this lane. Design appendix:
[notes/timing-rob-plan.md](docs/notes/timing-rob-plan.md). Baseline plan: TIM-01/02 add
deterministic `TIMING_ROW` coverage to the `timing` suite (no host wall-time gate); GEM5
TIM-02 stays an optional external harness that skips cleanly when absent.

### TIM-01 — ROB and decoupled queue local timing

- Priority: P1
- Lane: R3
- Status: Scoped
- Risk: the timing model grows a second semantics path or non-deterministic math; model
  parameters become unverified guesses.
- Benefit: deterministic vector/matrix/ROB queue timing with integer arithmetic and typed
  stall breakdowns while all existing timing rows remain stable unless explicitly
  re-measured.
- Impact: `timing` schema/config/pipeline/cache/report, optional timing config flags,
  microbenchmarks and timing guests; `hart` and `machine` functional path unchanged.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| T1 | `timing/schema/config.rs` | Typed validated local-model parameters with defaults matching the current five-stage model | Replay determinism unit test and fail-closed invalid-config test |
| T2 | `timing/model/` queue sub-model | Vector command/uop/RS/ROB occupancy and issue/retire latency in integer cycles | Existing timing rows unchanged under default config; synthetic trace tests pass |
| T3 | Optional core ROB/scoreboard model | Parameterized occupancy and issue width only after profiling evidence | Deterministic replay; default model byte-identical to baseline |
| T4 | Evidence rows | New microbenchmarks/timing guests, calibrated rows in [timing.md](docs/performance/timing.md) | Each parameter has a reproducible command, config, and pinned row |

### TIM-02 — GEM5 pipeline reference harness

- Priority: P1
- Lane: R3
- Status: Scoped
- Risk: comparing unlike models produces misleading correlation claims; GEM5 versions and
  build configurations drift.
- Benefit: an env-located, pinned GEM5 harness that consumes a trace and benchmark matrix
  and reports measurable IPC/stall/cache deltas against the simIR timing model. Missing
  GEM5 skips cleanly and never becomes a default dependency.
- Impact: testkit or `tools/` adapter, external GEM5 pin in [REFERENCES.md](docs/REFERENCES.md),
  timing report comparison schema; no core dependency and no change to functional events.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| G1 | Trace export adapter | Portable typed trace export consumable by a GEM5-side bridge | Round-trip schema validation and stable digest on fixed traces |
| G2 | Pinned reference harness | Fixed GEM5 version/build config and benchmark suite definition | Reproducible reference rows with pinned provenance |
| G3 | Comparison report | Delta table for cycles, IPC, stall categories, and cache metrics with declared tolerances | Harness fails only on configured tolerance breach; absent GEM5 SKIPs cleanly |
| G4 | Calibration feedback | Documented model parameter changes driven by measured deltas | Every change carries before/after rows and does not alter functional results |

### TIM-03 — Memory-system, multi-hart, and hazard timing

- Priority: P2
- Lane: R3
- Status: Proposed
- Risk: adding multi-hart and memory-system detail multiplies state complexity and can
  make results unstable if ordering is not specified.
- Benefit: honest timing for multi-hart contention, TLB-miss, store-load forwarding,
  branch prediction, structural hazards, and simplified trap/CSR/device timing. Each
  feature is optional and measured against GEM5 or pinned microbenchmarks.
- Impact: `timing` sub-models and report fields, optional configuration presets, timing
  guests; no functional state or event-envelope change without a separate ADR.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| X1 | Single-hart hazard extensions | Store-load forwarding, structural port limits, predictor model as configurable modules | Row-stability check for existing presets; new directed rows match expected trends |
| X2 | Translation and memory system | TLB-miss and page-walk timing hooks plus coherence cost options | Directed microbenchmarks with pinned deltas against the baseline model |
| X3 | Multi-hart timing | Deterministic shared-pipeline/cache contention model for selected presets | GEM5 comparison report on multi-hart workloads; default single-hart rows unchanged |

### TIM-04 — Offline calibration and op-graph timing dialect

- Priority: P2
- Lane: R3
- Status: Proposed
- Risk: runtime inference or untraceable fitted weights enter the model; op-graph
  dialect duplicates functional IR.
- Benefit: offline calibration with pinned provenance and a separate timing/op-graph
  dialect for accelerator schedules, keeping functional IR canonical. Measured benefit:
  every accepted calibration has a reproducible score and passes determinism checklists.
- Impact: offline `tools/` calibration scripts, static typed `TimingConfig` presets,
  optional timing/op-graph dialect crate or module, optional IREE trace adapter; never
  linked runtime inference.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| T4-1 | Offline dataset and scoring script | Versioned trace dataset, deterministic scoring command, provenance block | A candidate can be replayed to the same score from recorded inputs |
| T4-2 | Static parameter provenance | Calibration fields linked to ADR/row evidence and baseline records | Accepted parameters are static typed values with no runtime inference dependency |
| T4-3 | Timing/op-graph dialect | Separate typed schedule/resource/latency schema with `Verify` and `Render` contracts | Verify/render tests and loopback/roundtrip checks; no CPU execution semantics |
| T4-4 | External feedback adapter | Optional IREE-style HAL profile trace import for offline comparison | Missing data skips cleanly; adapter never enters core dependency graph |
## R4 — Co-simulation, RTL, and DV

Existing boundaries: [docs/architecture/extension-seams.md](docs/architecture/extension-seams.md),
[cosim-proto](src/rust/cosim-proto/lib.rs), and
[docs/architecture/future-tracks.md](docs/architecture/future-tracks.md). Adapters follow
the dialect-first template and prove their own claim.

### COSIM-01 — External co-sim bridge runtime

- Priority: P2
- Lane: R4
- Status: Scoped
- Risk: transport deadlocks, timing mismatch, address or interrupt translation errors, and
  accidentally claiming transaction support from a stream-only probe.
- Benefit: a real bridge that forwards selected MMIO/IRQ transactions to an external
  endpoint while keeping the canonical native device path default. Measured by loopback
  plus one pinned real-endpoint probe and per-device equivalence tests.
- Impact: new optional adapter crate or module, transport leaf isolating host I/O,
  `fabric` route target activation, machine/trace evidence; no core semantic change.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| B1 | External adapter boundary | Typed endpoint contract, address mapping, timeout/error policy, and deterministic shutdown | Loopback session tests and fail-closed malformed-message tests |
| B2 | MMIO and IRQ forwarding | Forward selected board windows and interrupt lines to an external endpoint | Per-device equivalence tests against native device with identical guest results |
| B3 | Real-endpoint probe | Env-gated probe against one pinned external endpoint (for example QEMU chardev or a Fast Models target) | Probe log proves transaction or stream claim exactly; absent endpoint SKIPs |
| B4 | Evidence and docs | Update extension-seams, FEATURES, VERIFICATION, and baseline if timing claims are made | Full check green; capability claim matches probe evidence |

### COSIM-02 — TLM, Fast Models, and LISA adapters

- Priority: P3
- Lane: R4
- Status: Proposed
- Risk: licensed external tools, version drift, and a large integration surface; adopting
  a modeling language as core IR would violate the dependency policy.
- Benefit: optional TLM/AMBA PV and Fast Models adapters over COSIM-01 and optional
  LISA/ADL metadata export, each activated only with a licensed pinned target.
- Impact: optional Tier-2/3 adapter crates, metadata export tooling, external pins in
  [REFERENCES.md](docs/REFERENCES.md); never vendored and never default-tested.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| T1 | TLM/AMBA mapping | Contract mapping between cosim-proto transactions and TLM-style payloads | Codec/projection tests and loopback report |
| T2 | Fast Models endpoint | Pinned licensed target probe through COSIM-01 | Reproducible endpoint log on the pinned target; missing target SKIPs |
| T3 | LISA/ADL export | ISA/platform metadata export in ADL style only | Exported metadata validates against a schema; never treated as core IR |

### RTL-01 — RVFI trace and Verilator lockstep

- Priority: P2
- Lane: R4
- Status: Scoped
- Risk: RTL trace timing and reset state differ; an unpinned RTL target gives
  incomparable results; lockstep can be mistaken for formal proof.
- Benefit: RVFI-compatible retire trace and an env-gated Verilator lockstep harness against
  a pinned RTL target (Rocket, CVA6, BOOM, or Coral NPU candidate). Measured exit:
  first-difference reporting over PC/instruction/register/memory/CSR/trap on pinned
  workloads, with no default CI dependency.
- Impact: simctl trace/export and optional adapter module, testkit/RTL harness, pinned
  target and tool versions in [REFERENCES.md](docs/REFERENCES.md); no core change.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| R1 | RVFI trace schema/export | Stable trace fields and golden comparison against simIR trace | Deterministic digest and first-difference on seeded mismatches |
| R2 | RTL target pin and harness | Pinned RTL source/build and Verilator launch integration | Env-gated smoke workload retires with matching architectural state |
| R3 | Lockstep evidence | Pinned workload matrix and mismatch triage report | Documented pass matrix or classified external differences; missing toolchain SKIPs cleanly |

### DV-01 — Compliance, random DV, and formal hooks

- Priority: P2
- Lane: R4
- Status: Scoped
- Risk: external suites are heavy and unstable; formal claims can exceed what properties
  actually prove.
- Benefit: broader compliance coverage beyond the current self-authored random
  differential: upstream suites, controlled random generation, and optional formal/Sail
  hooks with explicit scope of claims.
- Impact: testkit runners, optional external assets, coverage reporting in verification
  docs; no core semantics change.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| D1 | Upstream suite adapter | Optional ACT4/RISCOF or equivalent suite runner with pinned versions | Env-gated pass/fail summary and skip when assets are absent |
| D2 | Random differential growth | Expanded generator seeds, constraints, and coverage buckets over ISA/profile matrix | Seeded run reports coverage buckets and reproduces failures |
| D3 | Formal/Sail hooks | Bounded property tests or external formal/Sail comparison recipe | Documented claim scope and reproducible result; no unqualified formal-proof claim |
| D4 | Coverage integration | Map new evidence to [VERIFICATION.md](docs/VERIFICATION.md) coverage matrix | Each capability row has an evidence link and known limitations |
## R5 — ISA, extension, profile, board, and device expansion

These items activate on a concrete consumer or an official/community change captured by
PROC-01. New ISA capabilities append profiles and evidence; frozen profiles and oracle
strings do not change. Baseline plan: new profile/board/KVM host rows are append-only
optional suites with cached Linux 7.3 gates; legacy Linux 6.6 perf boot cases stay retired.

### ISA-01 — CMO extensions

- Priority: P2
- Lane: R5
- Status: Blocked
- Official status: Ratified (Unprivileged manual 20260120, Chapter 20, CMO 1.0.0); gap
  owner in [ISA.md §7](docs/ISA.md#7-isa-completeness-and-specification-stages).
- Risk: cache management semantics interact with timing and host memory; no current
  consumer, so behavior can be guessed wrongly.
- Benefit: Zicbom/Zicboz/Zicbop support only when a concrete consumer defines observable
  effects and evidence. Measured by guest differential and defined cache-block semantics.
- Impact: `isa` decode/profile, `hart` execution hooks, optional timing/memory metadata,
  guest tests; separate profile ADR.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| CMO-A | Consumer trigger and ADR | Consumer workload, observable cache-block effects, and non-goals | ADR accepted; profile composition and test oracle defined |
| CMO-B | ISA and execution | Typed instructions, profile gating, and architectural effect contract | Unit tests and guest differential against pinned oracle |
| CMO-C | Timing/evidence | Optional timing metadata and guest/timing rows if observable | Evidence recorded in verification docs; existing profiles unchanged |

### ISA-02 — Security, isolation, and IOMMU extensions

- Priority: P3
- Lane: R5
- Status: Proposed
- Official status: mixed per spec; `PROC-01` records official stage and version, and only
  Ratified candidates enter scope. Gap owner in [ISA.md §7](docs/ISA.md#7-isa-completeness-and-specification-stages).
- Risk: very large architectural surface; premature implementation creates unsafe security
  claims and unverified isolation assumptions.
- Benefit: structured path for Smmtt, CoVE/AP-TEE, and IOMMU/IOPMP security work after
  concrete scenarios and ADRs. No security claim before evidence.
- Impact: new ISA modules and profile ADRs, hart/machine/fabric isolation contracts,
  potential accelerator DMA integration; reading and design work only until scoped.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| S1 | Threat model and reading study | Pinned spec references, threat model, scope split from ARM/CoVE references | Decision record identifying first implementable subset |
| S2 | Minimal profile contract | Typed ISA/state contract for one chosen security/isolation capability | ADR with profile bit, trap/delegation rules, checkpoint layout, and oracle plan |
| S3 | Incremental evidence | Guest/negative tests and isolation differential | Existing system behavior unchanged; new isolation properties covered by guest tests |

### ISA-03 — Additional unprivileged ISA breadth

- Priority: P2
- Lane: R5
- Status: Scoped
- Official status: Ratified entries in official ISA manual snapshot 20260120; completeness
  matrix and gap ownership in [ISA.md §7](docs/ISA.md#7-isa-completeness-and-specification-stages).
- Scope: RV32/RV32E/RV64E; hints (Zihintntl/Zihintpause), Zimop/Zicond; atomic extensions
  (Zawrs/Zacas/Zabha/Zalasr) and Ztso; Q/Zfh/BF16/Zfa, Zvfh/FP16 and Zfinx family; Zc*; remaining B
  subextensions beyond Zba/Zbb/Zbs; scalar/vector crypto; Zilsd/Zclsd. V and CMO stay with
  `VEC-01`/`VEC-02` and `ISA-01`. The named target is the RVA23U64 mandatory grouping (with
  VEC-02 full V and ISA-01 CMO); scalar/vector crypto (Zk/Zvbb/Zvkt) lands here as the Zk
  acceleration A/B.
- Risk: adding extensions without demand or evidence inflates decode and test surface;
  grouped extensions interact through encodings, rounding, and atomicity; non-Ratified
  entries can change and must not be claimed.
- Benefit: each accepted ratified group closes named rows in the ISA completeness matrix,
  stays append-only, and is independently evidenced; measured by matrix rows, decode/unit
  coverage, and guest differential, with frozen profile bitmasks and payloads unchanged.
- Impact: `isa` extension/opcode tables, `hart` execution/state, profile compositions,
  guest/testkit suites, ISA/VERIFICATION/FEATURES docs; one ADR slice and profile per group
  only when needed.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| U1 | Ratified intake and grouping | PROC-01 delta record, exact manual/spec pin in REFERENCES, prerequisite grouping, non-goals, and chosen first group | Intake decision linked to TODO gap owner and an ADR slice; stage recorded as Ratified |
| U2 | ISA decode/CSR slice | Typed opcode/CSR support and profile gating for one group | Encoding, negative, and profile-matrix tests pass; matrix row reflects scope |
| U3 | Execution and guest evidence | Semantics, checkpoint fields only if new state exists, guest differential or property evidence | Capability row updated in ISA/FEATURES/VERIFICATION with measured evidence |
| U4 | Profile promotion | Appended profile composition only if the group is user-selectable | Existing profile bitmasks and golden payloads unchanged; full check and KB eval green |

### ISA-04 — Additional privileged and system ISA breadth

- Priority: P2
- Lane: R5
- Status: Scoped
- Official status: Ratified manual chapters and separate specs per official catalogue;
  only Ratified candidates enter scope. Gap owner in [ISA.md §7](docs/ISA.md#7-isa-completeness-and-specification-stages).
- Scope: Smstateen/Ssstateen, Smcsrind/Sscsrind, Smepmp, Smcntrpmf, Smrnmi, Smcdeleg,
  Smdbltrp/Ssdbltrp, Smctr, Sscofpmf, pointer masking (Zpm), CFI controls, Svpbmt, Svnapot,
  Svinval, Svvptc, Svade, and debug triggers beyond the GDB RSP frontend.
- Risk: privileged additions interact with traps, delegation, CSR banks, checkpoint ABI,
  devices, and two-stage translation; an unclear group boundary can create inconsistent
  profile semantics or overstate debug/security support.
- Benefit: closes privileged/system rows of the ISA completeness matrix in prerequisite
  order, starting from OS, KVM, or security scenarios; each group is independently
  evidenced and append-only. Measured by updated matrix rows, CSR legality tests, guest
  differential/property evidence, and unchanged existing profiles.
- Impact: `isa` CSR metadata and profile bits, `hart` trap/delegation/CSR state, `machine`
  checkpoint sections only for new state, devices/fabric for debug or translation hooks,
  guest suites, and architecture/dev docs; separate ADR per group.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| P1 | Prerequisite graph and first-group ADR | Ranked gap prerequisite graph from ISA.md §7, consumer-backed first group, stage/version pin, and non-goals | Accepted ADR names first group, profile impact, evidence bar, and unchanged-profile guarantee |
| P2 | CSR, trap, and state contract | Typed CSR/delegation rules, profile gating, and checkpoint layout only when new state is required | CSR legality/WARL tests and cross-profile checkpoint fail-closed tests pass |
| P3 | Execution and guest evidence | Full chosen-group semantics plus negative and isolation tests | Guest differential against pinned oracle or property evidence; existing guest gates unchanged |
| P4 | Matrix and release sync | Update ISA §7, VERIFICATION, FEATURES, REFERENCES, and this entry | Full check and KB eval green; capability moved to Done only with evidence links |

### HOST-01 — KVM host completeness

- Priority: P2
- Lane: R5
- Status: Proposed
- Risk: KVM host behavior spans SBI, interrupts, guest OS, checkpointing, and SMP; partial
  support can mislead users.
- Benefit: move beyond the marker-level KVM host gate to complete SBI/interrupt handling,
  guest OS execution, checkpoint support, and multi-hart validation. Measured by expanded
  Linux KVM host gates and checkpoint/resume equivalence. Priority raised: Linux-as-KVM-guest
  (UP then SMP) on the shared 7.3 tree (WORK-01 W3).
- Impact: `machine` boot assets and KVM gate tests, H/AIA virtualization paths, checkpoint
  profile binding, Linux asset scripts and performance rows; no default gate dependency on
  external Linux assets.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| K1 | Gate gap matrix | Enumerate missing SBI, interrupt, guest OS, SMP, and checkpoint behaviours with evidence ownership | Each gap has a test design and expected marker or guest outcome |
| K2 | Interrupts and guest OS boot | Add required virtualization interrupt paths and boot a minimal guest OS path | New marker gate passes; existing hypervisor gates unchanged |
| K3 | Checkpoint and SMP | KVM-host checkpoint/resume and multi-hart validation | Split/resume equivalence and deterministic replay pass on pinned assets |
| K4 | Evidence consolidation | Update verification matrix and performance boot rows | Full check green; external asset gate documented as optional |

### PLAT-01 — Additional platform devices and board presets

- Priority: P3
- Lane: R5
- Status: Proposed
- Risk: speculative device and board work expands maintenance cost without a user; board
  presets can drift from the QEMU golden map.
- Benefit: demand-driven additions such as new virtio devices, platform services, PCIe or
  IOMMU windows, and board presets, each with device-contract tests and QEMU golden-gate
  equivalence where applicable.
- Impact: `fabric` contracts if needed, `devices` models and registry, `machine` board
  presets/DTB/FDT parsing, `simctl` board option, guest tests and golden evidence.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| P1 | Consumer and board contract | Device/board requirement, memory map, IRQ wiring, reset and DTB contract, golden oracle scope | Board or device contract reviewed and added to architecture docs |
| P2 | Native device and registry | Device state machine implementing `Device` with effect/DMA hooks and fail-closed codec | Unit tests and MMIO/edge tests; no board addresses in core hart |
| P3 | Machine/CLI integration | Board preset, FDT validation, IRQ lowering, optional backend binding | Board appears in CLI and boot tests; default boards unchanged |
| P4 | Oracle evidence | Guest or Linux test and QEMU golden comparison where a QEMU model exists | Evidence row in verification docs; otherwise limitation recorded |
## Continuous — Process, tracking, and tooling

### PROC-01 — Official list and dependency change tracking

- Priority: P1
- Lane: Continuous
- Status: Ready
- Risk: silent upstream drift invalidates references, oracle strings, or platform
  assumptions; chasing every draft creates churn.
- Benefit: a repeatable sync that records every pinned dependency and triages official
  drafts, ratified ISA, non-ISA platform/binding lists, and tool versions into TODO
  entries or ADRs. Measured by a delta report per sync with disposition for every change.
- Impact: [REFERENCES.md](docs/REFERENCES.md), [ISA.md §7](docs/ISA.md#7-isa-completeness-and-specification-stages),
  this TODO, ADRs, testkit oracle pins, verification evidence; no runtime dependency on
  network or external tools.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| P1 | Source register | Pinned official stage source (`https://riscv.org/specifications/ratified/`), ratified ISA manual snapshot (`https://docs.riscv.org/reference/isa/index.html`), official draft/non-ISA lists, and Linux/QEMU/LLVM/IREE/Coral NPU/NEMU/GEM5 references | Every source has an official stage/version/revision field, check date, and owner section in REFERENCES |
| P2 | Sync checklist | Structured delta review: stage transitions (Draft/Stable/Frozen/Ratified), new ratified manual/extension entries, non-ISA list changes, tool fixes, and impact classification | Each delta maps to no-action, ISA §7/TODO update, ADR proposal, or evidence update |
| P3 | Disposition loop | Promote or reject ISA §7 gap owners and TODO candidates, refresh pins, and record stage changes for every ISA row | REFERENCES pins, ISA §7 matrix cells, and TODO gap owners agree; unchanged claims retain their evidence |

### PROC-02 — Documentation drift and developer-experience gate

- Priority: P2
- Lane: Continuous
- Status: Scoped
- Risk: diagrams and interface tables lag behind code, or docs gate becomes too strict to
  maintain.
- Benefit: third-party developer docs stay accurate and navigable as interfaces evolve.
  Measured by link/source checks, code-path resolution, and periodic fresh-reader
  walkthroughs of the documented onboarding path.
- Impact: [docs/dev/](docs/dev/README.md), [docs/DOCS.md](docs/DOCS.md), formatting and KB
  scripts, documentation CI; no runtime change.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| D1 | Docs gate alignment | Extend checks to developer docs for front matter, links, fenced `Source:` lines, and budget | Gate passes on current docs and fails on each injected violation |
| D2 | Interface drift checklist | Require updates to data-structure/interface/dialect docs when public workspace types or flows change | Review checklist item and KB eval coverage for developer docs |
| D3 | Onboarding walkthrough | Fresh-reader exercise from README to first code change using only docs | Every step resolves; gaps become docs or TODO updates |

### TOOL-01 — Hybrid knowledge-base retrieval

- Priority: P3
- Lane: Continuous
- Status: Proposed
- Risk: adding embeddings introduces nondeterministic ranking or a heavy dependency into
  the lexical, reproducible KB tool.
- Benefit: optional semantic retrieval for natural-language developer questions while
  retaining the deterministic lexical path and 100% expected-path eval gate.
- Impact: `tools/kb/` and eval harness only; optional model/runtime outside core; no
  change to simulation crates or dependencies.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| K1 | Evaluation extension | Hybrid eval set with expected paths and citation checks | Deterministic lexical baseline stays green; hybrid mode reports per-question evidence |
| K2 | Optional index backend | Opt-in embedding index stored outside the core KB database | Missing backend falls back to lexical mode; no core dependency added |
| K3 | Retrieval quality gate | Compare lexical versus hybrid on pinned questions | Hybrid enabled only if it improves declared metrics without breaking citation accuracy |

### PERF-06 — O3b two-stage TLB/permission cache (plan only)

- Priority: P3
- Lane: R1
- Status: Proposed (plan only; O3b remains rejected until the gates below pass)
- Risk: a combined VS-stage + G-stage cache can serve stale permissions across
  `HFENCE.VVMA`/`HFENCE.GVMA`, VMID/ASID reuse, `Svadu` A/D updates, PTE writes, or
  two-stage fault reporting; a host-side cache also risks changing timing/trace and
  checkpoint behaviour if it leaks into canonical state.
- Benefit: the VS microbenchmark shows two-stage translation adds ~18% cycles/step on a
  hit and ~25% on a walk; a combined leaf/permission cache targets 10-20% on VS-heavy
  workloads only. Success is measured by paired VS-heavy rows and an unchanged canonical
  path, not by a whole-boot claim.
- Impact: `hart/memory/tlb.rs`, `hart/memory/mmu.rs`, `hart/arch/csr.rs` fence/AD hooks,
  `machine` perf tier wiring, focused tests and docs; no checkpoint section (cache is
  derived host state); no default/L1 path change.
- Entry gates (must all hold before implementation):
  1. A VS-heavy gate exists with a pinned guest (or the existing hypervisor guest plus a
     dedicated VS-heavy payload) and paired release rows showing TLB+MMU share and delta.
  2. O3a paired rows are stable; the VS-heavy slice is not dominated by platform/PMP work.
  3. The design is L2 `semantic` only (explicit opt-in, canonical fallback); L1/L3 claims
     are out of scope.
- Phased plan:

| Phase | Module boundary | Deliverable | Measurable exit |
|---|---|---|---|
| P1 | Gate and matrix | VS-heavy profile row, canonical-vs-candidate benchmark harness, and full fence/VMID/ADUE test matrix | Pinned baseline and candidate commands; every matrix cell has a failing test before code |
| P2 | Cache contract | Typed combined leaf/permission cache keyed by regime, ASID/VMID, VA page, access kind and translation context; fail-closed tags and invalidation hooks | Design review records preserved invariants; unit tests cover tag aliasing and fallback |
| P3 | MMU integration | L2-only lookup/insert path in `mmu` with canonical fallback; wire `HFENCE.VVMA`/`HFENCE.GVMA`, `SFENCE.VMA`, PTE writes, `ADUE` A/D write-back and VMID/ASID switches | Full matrix passes; two-stage fault classes, `guest_phys_fault_addr`, indirect faults and A/D bits match canonical bit for bit |
| P4 | Evidence and decision | Paired VS-heavy and regression rows, event/trace/timing/checkpoint equivalence, full `scripts/check.sh`; update ADR/TODO | L1 regression within noise; L2 trace/event/checkpoint bytes identical; accept only with a measured VS-heavy win, otherwise close as rejected |

- Rejected conditions: no VS-heavy gate or below-threshold win; any permission/A-D/fault
  divergence; any L1/default cost or checkpoint/ABI change; any unsafe/global-lock design;
  or an invalidation matrix that cannot be fully tested. If any condition holds, record the
  kill decision and keep O3b rejected; do not add a partial cache to the default path.
## Completed items (archive)

Move finished capabilities here with a one-line link to the release doc that owns the
delivered contract. Remove them from the roadmap table above.

| Capability | Delivered in | Release evidence |
|---|---|---|
| Initial release baseline | Current release | [docs/README.md](docs/README.md), [docs/VERIFICATION.md](docs/VERIFICATION.md) |
| PERF-01 Baseline capture automation and drift gate | Current release | [docs/performance/baseline.md](docs/performance/baseline.md) |
| PERF-02 L1 default deterministic acceleration | Current release | [docs/performance/kpis.md](docs/performance/kpis.md), [docs/performance/baseline.md](docs/performance/baseline.md) |
| PERF-03 L2 semantic-equivalent optional acceleration | Current release | [docs/performance/kpis.md](docs/performance/kpis.md), [docs/performance/baseline.md](docs/performance/baseline.md) |
| PERF-04 L3 speed-over-determinism tier | Current release | [docs/performance/kpis.md](docs/performance/kpis.md), [docs/performance/baseline.md](docs/performance/baseline.md), [ADR 0027](docs/adr/0027-l3-fast-tier-relaxed-determinism.md) |
| PERF-05 Direct-memory, JIT, and C ABI surfaces | Current release | [ADR 0028](docs/adr/0028-direct-memory-adapter-tier-contract.md), [ADR 0029](docs/adr/0029-jit-leaf-evaluation-killed.md), [ADR 0030](docs/adr/0030-stable-c-abi-embedding-leaf.md), [docs/performance/kpis.md](docs/performance/kpis.md) |
| PERF-07 L1/L2/L3 host leaf extensions (O9 fusion, Boot scan, direct bulk/page, checkpoint fast paths, parallel batch) | Current release | [ADR 0031](docs/adr/0031-l2-ir-dialect-fusion-cache.md), [ADR 0032](docs/adr/0032-l2-direct-memory-bulk-page-extension.md), [ADR 0033](docs/adr/0033-l3-host-multithreading-batch-leaf.md), [ADR 0034](docs/adr/0034-l1-console-scan-and-checkpoint-fast-paths.md), [docs/performance/kpis.md](docs/performance/kpis.md) |
