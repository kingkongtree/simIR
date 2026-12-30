# 0068 — ACCEL-02 offline device-plan adapter and capability-gated v0.2 boundary

Date: 2026-12-30. Status: accepted as the ACCEL-02 first implementation contract.
Documentation and stdlib offline tooling only: no Rust ABI/state version bump, no board,
profile, DTB, checkpoint, or oracle change. Consumes the device contract of
[ADR 0064](0064-accel01-decoupled-trace-api-and-device-contract.md), the command mapping
of [ADR 0065](0065-trace-backend-flow-interface-consolidation.md), and the neutral/lowering
boundaries of [ADR 0066](0066-neutral-matrix-ir-linalg-subset-and-backend-dialects.md);
extends the accelerator domain of ADR 0036/0037 without changing it.

## Context

ACCEL-02 must consume offline trace bundles and map `device.command`/`device.event`
records to the existing accelerator boundary without any IREE runtime, while keeping the
v0.1 device contract honest: the existing ACCEL ABI v1 has exactly eight commands
(`dma.in/out`, `vec.mac`, `fence`, `matrix.load/store/mma/transpose`) and
`ACCEL_STATE_VERSION = 2`. Earlier drafts listed `matrix.elementwise`, `matrix.reduce`, or
`barrier`, but those cannot be accepted without either inventing device ABI or an
additive version decision. The adapter also needs a deterministic plan artifact that a
future Rust device binding or golden harness can consume without re-parsing the bundle.

## Decision

1. **Offline device-plan adapter (`simir.device-plan/0.1`) in stdlib trace tooling.**
   `bundle.py device-plan BUNDLE` validates the bundle with the same fail-closed rules as
   `verify`/`feedback` (canonical bytes, digests, `seq`, capability negotiation), filters
   accepted events, and writes canonical JSON:
   - `contract`: `simir.device-plan/0.1`, `device_contract`: `simir.device/0.1`,
     `abi_version`: 1, `state_version`: 2;
   - `manifest_digest`, `trace_digest`, `capability_report` (accepted,
     skipped_optional, quarantined_records);
   - `device_records`: accepted `device.command`/`device.event` records in `seq` order
     with `{seq, kind, queue_id, command, abi_tag, resource_refs, status}` plus
     `result_digest` when present;
   - `plan_digest`: `sha256:` over canonical JSON with `plan_digest` omitted.
   Command names map 1:1 to ACCEL ABI v1 tags (`dma.in`=1, `dma.out`=2, `vec.mac`=3,
   `fence`=4, `matrix.load`=5, `matrix.store`=6, `matrix.mma`=7,
   `matrix.transpose`=8). Typed resource refs (`tile_reg[N]`, `acc_reg[N]`,
   `mem[shared|itcm|dtcm:offset]`), queue id range `0..7`, per-kind status sets, and
   `result_digest` on completed/error events are already enforced by the bundle
   validator; the plan re-validates capability negotiation and never reinterprets
   quarantined optional records.
2. **v0.1 stays frozen; v0.2 is capability-gated.** `ACCEL_ABI_VERSION = 1`,
   `ACCEL_STATE_VERSION = 2`, matrix ABI, `STATE_ABI = 2`, and the eight-command
   vocabulary remain unchanged. `matrix.elementwise`, `matrix.reduce`, and `barrier`
   require a future additive protocol ADR plus ABI/state version bump (and fail-closed
   capability negotiation) before any Rust device binding accepts them; the offline
   adapter rejects them today. Contract identity fields (`contract_version`, ABI,
   capability set, geometry) are carried as plan metadata for the later ACCEL-02
   checkpoint-identity extension, not added to the v2 state payload here.
3. **Determinism and no runtime.** The plan is a pure file/JSON artifact; no socket,
   host clock, IREE runtime/header/plugin, host inference, or dynamic dispatch. Repeated
   runs produce byte-identical output; unknown optional capability records are skipped
   and counted, required unsupported capabilities fail closed with exit 2. The adapter
   makes no CPU ISA or device MMIO claim.
4. **Next Rust integration seam.** When ACCEL-02 adds the opt-in Rust binding, it consumes
   this plan's command records/ABI tags and golden marker/state/checkpoint checks without
   changing the trace bundle schema; any new protocol field must be versioned additively
   with fail-closed rejection of mismatched contract/ABI/capability/geometry.

## Alternatives rejected

- **Add elementwise/reduce/barrier to ACCEL ABI v1 directly:** breaks the frozen v0.1
  contract and checkpoint encoding; requires an extension ADR and version bump.
- **Let trace tooling drive device MMIO registers directly:** duplicates device model
  semantics and exposes mailbox/MMIO internals outside the contract; rejected.
- **Parse bundles inside a Rust crate without a typed plan:** couples Rust binding to the
  canonical JSON schema and I/O policy; the neutral plan keeps a testable boundary.
- **Treat unknown optional device records as errors:** violates ADR 0064 quarantine rules;
  rejected in favor of counted skip.

## Follow-up mapping

- `ACCEL-02` owns the Rust opt-in binding, golden/backpressure/checkpoint-identity tests,
  and any additive protocol/ABI extension ADR.
- `TOOL-03` owns bundle validator/replay/feedback; `COV-14` consumes plans and feedback
  for trace-driven validation.

## Consequences

- ACCEL-02 has a deterministic, testable offline device-plan path and a precise freeze
  boundary; existing ABI/state/checkpoint/profile/pin surfaces remain untouched.
- Future v0.2 commands and checkpoint identity require explicit versioning rather than
  silent schema edits.
