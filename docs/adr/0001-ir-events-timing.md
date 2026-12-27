# ADR 0001 — Typed IR/events and the C2 timing model

Date: 2026-12-19; status: accepted (C2). Related: [docs/dev/isa-ir.md](../dev/isa-ir.md),
[docs/performance/baseline.md](../performance/baseline.md).

## Context
C2 must release IR/timing risk without duplicating ISA semantics, letting timing affect
guest-visible behaviour, or forcing one IR onto CPU, timing and future accelerator domains.
The event schema also has to leave room for MMU/H/security and accelerator domains without
implementing them yet.

## Decision
- **ir crate (pure data/analysis; depends on isa):** typed instruction-level, non-SSA IR.
  `IrInst = { pc, isa::Instruction, Effects }`; effects classify register reads/writes (x0
  excluded), CSR operand read/write, memory read/write and control kind. CFG lifting accepts
  a contiguous decoded region and emits typed edges (taken, not-taken, fallthrough, indirect,
  return, trap); jalr/mret/trap targets are dynamic and unknown statically. LLVM-IR-style text
  is deterministic presentation only and is never parsed.
- **Typed event schema in ir::event:** one `seq` per hart step attempt; optional Fetch and
  data AccessEvents (successful accesses, memory attrs, DomainTag), then exactly one Commit or
  Trap event. `EventSink`/`EventTrace` carry events; `MemoryAttrs` (cacheable/shareable/
  device/secure), `DomainTag` (privilege + optional ASID/VMID/DMA IDs), `DomainKind` and the
  `ExecutionDomain` trait pre-embed future domains. Hart depends on ir only for this pure
  event schema and effect classification; timing does not depend on hart.
- **Observation is optional and read-only:** `Hart::step_observed`, `Machine::run_observed`;
  plain `step`/`run` keep the same outcomes and state. `Bus::memory_attrs` lets the platform
  classify addresses (test-exit is device).
- **timing crate:** trace-driven, single-issue, in-order 5-stage IF/ID/EX/MEM/WB; forwarding
  on/off; one-cycle load-use stall with forwarding; branch/jump resolution in ID (1 bubble)
  or EX (2 bubbles); traps resolve in EX and do not retire. Cache hierarchy: LRU split L1I/L1D
  + optional unified L2/L3 with configurable geometry/latencies, latency as the sum of probed
  levels plus memory on a full miss, write-back/write-allocate L1D (writebacks counted, not
  stalling), device/non-cacheable bypass. Report: cycles, instructions, IPC/CPI, stall
  counters, cache stats, per-commit cycle/pc.
- **Validation:** Rust UTs for invariants and hand-derived cycle effects; four guest
  microbenchmarks (ALU chain, load-use, branches, cache working set) with QEMU exit parity and
  timing assertions on real traces; data in docs/performance/baseline.md. No hardware/QEMU cycle claims.

## Alternatives considered
- SSA/LLVM IR/MLIR as execution or functional IR — rejected (semantics duplication, precise
  traps/CSR/privilege/checkpoint mismatch; LLVM/MLIR remain oracle/export/optional tools).
- Events owned separately by hart and timing — rejected (duplicate schema); keeping the
  pure schema in ir costs a hart→ir dependency but keeps timing independent of hart.
- Event-integrated timing, multi-issue/structural hazards, branch prediction, OOO or TLB in
  C2 — deferred; trace-driven v1 is enough to release risk and collect first data (owner: no
  OOO rush).

## Consequences
- Event changes touch ir and all consumers; timing consumes EventTrace (live mode later must
  match trace mode).
- C2 timing is an analytical single-issue model with documented limits (no speculation,
  store-load forwarding, structural/width hazards, multi-issue, coherence/SMP, TLB, live
  event mode, hardware/RTL validation; traps/device/CSR timing simplified).
- Future MMU/H/PMP/accel work extends the pre-embedded types/traits and adds behavior in
  later cycles; C2 makes no security/performance/Linux claims.
