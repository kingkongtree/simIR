# 0036 — Deterministic NPU accelerator domain (`virt-accel`, ACC-01)

Date: 2026-12-26. Status: accepted and implemented 2026-12-26 (ACC-01: scenario and
contract, typed `accel` leaf crate, fabric TCM/DMA integration, deterministic scheduler
and observation, versioned checkpoint state, board/CLI surface, guests/golden model and
optional probe). Follows the accelerator demand gate and the Coral NPU reading note
`docs/notes/a-coral-spike.md`; ADR 0035 is reserved by the pending VEC-02 branch, so this
decision takes the next unused number on the ACC-01 branch. No third-party crate, no
`unsafe`, no host threads/wall clock, no runtime `SIMIR_*` switch, no vendored IREE/Spike/
MPACT/RTL, and the frozen CPU profiles, `ORACLE_CPU`, boards and guest gates are unchanged.

## Context
- The accelerator demand gate (`TODO.md` ACC-01, `docs/architecture/future-tracks.md`)
  asks for a deterministic NPU execution domain that can later host Coral-NPU-like
  command-queue, DMA, TCM and vector work without contaminating CPU semantics.
- The domain needs a concrete vertical slice with a typed contract, explicit shared-RAM
  vs device-local TCM ownership, fault rules, observation events on the shared trace,
  checkpoint support and a board/CLI surface.
- Owner guidance prefers an RvvCoreMini-style vector backend first, with a CoreMini
  fallback minimal vertical slice. ACC-01 takes the explicitly allowed CoreMini fallback
  vertical slice so the contract, DMA/TCM, events and checkpoint plumbing are evidenced
  first; a later ACC slice can swap in the full RvvCoreMini RVV Zve32x/Zve32f backend
  behind the same executable/dispatch and command-queue contract.

## Decision
1. **Typed contract crate (`accel`).** A new safe leaf crate depends only on `fabric`,
   `ir` and `isa` and owns:
   - `CommandQueue` (bounded depth 8) with typed `Command` variants `DmaIn`, `DmaOut`,
     `VecMac`, `Fence`; stable issue ids and validation before enqueue.
   - `Executable`/`Dispatch` descriptors (`EXEC_MAC8`: id 1, 8-lane integer MAC) lowered
     to a validated `Command::VecMac`.
   - `Timeline` counters (`issued`, `completed`, `fences`) with deterministic fence
     targets over previously issued commands; `Fence { target }` must not point ahead.
   - `AluOp` wrapping 32-bit `Add`, `Mul`, `Mac` (`a*b + a`), two device-local TCM
     regions (`TcmId::Itcm`/`Dtcm`) and the concrete `NpuDevice` model.
2. **Concrete scenario (`npu_mac8`).** Inputs `a = [1..8]`, `b = [9..16]` in shared board
   RAM produce `a*b + a = [10, 22, 36, 52, 70, 90, 112, 136]`; FNV-1a 64 over the
   little-endian result is `0x6ccdd99519dfc92d`. The canonical five-command workload is
   `DmaIn a -> ITCM[0]`, `DmaIn b -> ITCM[32]`, `VecMac ITCM[0] x ITCM[32] -> DTCM[0]`
   (`Mac`, 8 lanes), `DmaOut DTCM[0] -> shared`, `Fence { target: 4 }`. The same golden
   model is implemented independently in `accel::golden_workload` and the guest/optional
   probe.
3. **Fabric TCM and DMA ownership/fault rules.** `fabric::Tcm` is a device-local region
   backed by the fabric sparse `RamStore`, never an ordinary system-RAM window and never
   CPU-addressable. All TCM accesses and DMA transfers are 4-byte aligned and range
   checked; ownership is explicit single-writer (`Accelerator` by default, `Dma` while a
   transfer is in flight, `grant_dma`/`release_dma` with ownership errors). The
   accelerator issues existing two-phase `Device::take_dma`/`complete_dma` requests against
   shared board RAM; an empty/short or mismatched completion faults `DmaFault` fail-closed,
   clears pending work, releases DMA ownership and latches `ERROR` until reset or
   `STATUS.ERROR` W1C. Shared-RAM DMA uses the same write invalidation/cache paths as CPU
   stores, so canonical CPU memory results are unchanged.
4. **Deterministic scheduler quantum.** The machine scheduler advances the accelerator by
   exactly one cooperative quantum per machine dispatch before the hart step (same place as
   the deterministic platform clock). A quantum advances at most one queued command and
   increments the device cycle counter; DMA requests are serviced by the same tick's
   two-phase pump. No host thread, wall clock or random source is consulted. Accelerator
   events are drained to the observer before the hart step, so event order is a pure
   function of the dispatch schedule.
5. **Mailbox/MMIO surface.** The `virt-accel` window exposes 32-bit registers: `CTRL`
   (reset), `STATUS` (BUSY/DONE/ERROR with W1C DONE/ERROR and error code in bits 8..15),
   `ISSUED`/`COMPLETED`/`FENCES`/`CYCLES`, staging `Q_KIND`/`Q_ARG0..4`, `Q_DEPTH`,
   `Q_PUSH`, `ERR_CODE`, `TCM_SIZE`, `MAX_LANES`, `ABI_VERSION`. Only 4-byte aligned
   32-bit accesses are accepted; other widths/offsets fail closed with `BadAccess`.
   Command validation or queue overflow latches a stable `AccelError` code and clears the
   queue; `CTRL.RESET` restores queue, timeline, staging, error and both TCMs.
6. **Typed board/CLI surface.** `BoardSpec::virt_accel()` (`--board virt-accel`, config
   `board = virt-accel`) is the frozen `virt` board plus `AccelBoardSpec { base:
   0x0010_2000, size: 0x1000, tcm_bytes: 0x1000 }` (a free gap after the RTC). The
   accelerator has no DTB node and does not change the ISA profile; board validation
   rejects overlapping/bad geometry. Existing boards keep their exact device lists,
   DTB bytes and checkpoint board-identity bytes; only boards with an accelerator append
   its typed geometry to the board identity.
7. **Observation and consumer reuse.** Accelerator events reuse the typed `ir` envelope
   (`AccessEvent` for shared-RAM DMA loads/stores, `CommitEvent` for each completed
   command with a synthetic descriptor word and `Op::Fence`) under
   `DomainTag::accelerator(0)` (`DomainKind::Accelerator`). Sequence numbers are
   accelerator-local and deterministic. The trace renderer keeps Hart event formatting
   unchanged and prefixes accelerator lines with `domain=accel:<id>`; RVFI rendering and
   the in-order CPU timing model skip non-Hart domains, so CPU traces and timing reports
   are unchanged by sharing the stream.
8. **Checkpoint state layout.** The accelerator contributes one length-prefixed,
   versioned (`ACCEL_STATE_VERSION = 1`) payload inside the existing devices section when
   the board has an accelerator (device count includes it only then). The payload carries
   staging registers, latched error/done, cycle and event-sequence counters, timeline,
   queue capacity/entries, and both TCM snapshots with ownership; checkpoint at a
   non-quiescent DMA boundary fails closed. Container section count and `STATE_ABI = 2`
   stay unchanged, so boards without an accelerator keep byte-identical checkpoints.
   Restore validates version/shape/timeline/queue/TCM geometry and fails closed on
   corrupt payloads, cross-board restore (virt <-> virt-accel) and cross-profile restore.
9. **Reference, guest and gate.** Evidence is: `accel` unit tests (golden checksum,
   bounded queue/fence validation, descriptor validation, DMA/TCM ownership and events,
   deterministic trace/state replay, fail-closed faults/reset, malformed state, optional
   probe); `fabric` TCM tests; `machine` integration tests (board geometry, MMIO workload
   through the two-phase pump, shared-trace replay and Hart-subset invariance, checkpoint
   split/resume byte-identical to uninterrupted run and cross-board/profile rejection);
   `tests/guest-accel/npu_mac.c` run by `simctl/tests/accel_guest.rs` on `virt-accel`
   (and rejected on plain `virt`). QEMU has no model for this simIR-specific accelerator,
   so the golden model and guest self-check are the oracle. The optional Tier-1 probe is
   env-located (`SIM_ACCEL_PROBE` pointing at an executable taking `npu_mac8`, for example
   `tools/accel_probe.py`); it skips cleanly when absent and must print
   `npu_mac8 0x6ccdd99519dfc92d` when present. Pinned probe output lives in gitignored
   `evidence/log/a-acc-01/`.
10. **IREE HAL/Flow mapping and Coral NPU patterns (offline check).** HAL executable ->
    `Executable` (`EXEC_MAC8`), HAL dispatch -> `Dispatch`, command buffer -> bounded
    `CommandQueue`, queue/semaphore/fence -> `Timeline` + `Fence`, device-local memory ->
    ITCM/DTCM `Tcm` regions, host-visible memory -> shared board RAM via two-phase DMA,
    HAL status/errors -> `STATUS`/`ERR_CODE` stable codes. Coral NPU patterns retained:
    mailbox/doorbell staging registers, bounded command queue, local ITCM/DTCM, explicit
    DMA engine and fail-closed fault status. No IREE runtime, compiler, Spike/MPACT or
    RTL is vendored; the mapping is documentation and typed-contract only.

## Alternatives rejected
- **Full RvvCoreMini RVV backend in ACC-01:** much larger ISA surface before the
  DMA/TCM/queue/checkpoint contract is evidenced; the CoreMini fallback vertical slice
  was explicitly allowed and keeps the contract backend-neutral.
- **CPU-addressable TCM windows:** would blur device-local vs system RAM, complicate
  checkpoint/ownership rules and risk changing canonical memory behavior.
- **Host threads or wall-clock timing for the NPU:** violates deterministic replay and
  the no-host-time contract.
- **A new checkpoint container section or ABI bump:** unnecessary; a versioned
  length-prefixed payload in the existing devices section preserves frozen checkpoints.
- **Using a new CPU ISA extension for the NPU:** the accelerator is a separate domain; it
  must not alter the CPU profile/DTB/oracle surface.

## Consequences
- ACC-01 closes with an opt-in deterministic accelerator board, contract crate, fabric
  TCM ownership, shared trace observation, checkpoint split/resume and golden/guest/probe
  evidence.
- `virt`, all frozen profiles/oracles and existing CPU traces/checkpoints stay unchanged.
- Full RvvCoreMini vector ISA execution, interrupts/MSI, multi-command pipelining,
  matrix engines, cache coherency and IREE integration remain outside this slice.
