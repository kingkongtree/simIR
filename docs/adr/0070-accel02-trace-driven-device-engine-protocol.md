# 0070 — ACCEL-02 trace-driven device engine protocol extension

Date: 2026-12-30. Status: accepted as the ACCEL-02 implementation contract. It selects
the offline protocol/domain extension `simir.device-engine/0.1` over the ADR 0064 device
contract and the ADR 0068 device-plan adapter, with no CPU ISA claim, no IREE runtime,
and no frozen profile, board, DTB, Rust ABI/state version, machine checkpoint, or oracle
change.

## Decision

1. **Protocol and domain extension.** `tools/trace/device_engine.py` implements a
   deterministic stdlib-only offline NPU/tensor engine consuming
   `simir.device-plan/0.1` from ADR 0064 bundles. It maps exactly the eight frozen ACCEL
   ABI v1 command tags (`dma.in`=1, `dma.out`=2, `vec.mac`=3, `fence`=4, `matrix.load`=5,
   `matrix.store`=6, `matrix.mma`=7, `matrix.transpose`=8). `ACCEL_ABI_VERSION=1` and
   `ACCEL_STATE_VERSION=2` stay unchanged because no new command is added:
   `matrix.elementwise`, `matrix.reduce`, and `barrier` remain rejected by capability
   negotiation and a future additive protocol/ABI bump is still required to admit them.
   The engine's protocol state and checkpoint are offline JSON artifacts, not a Rust
   device or machine checkpoint format.
2. **Device model and operand convention.** Fixed pilot geometry: 16×16 INT8 tiles
   (256 bytes, 16 `tile_reg`), 16×16 INT32 accumulators (1024 bytes, 16 `acc_reg`), 8-lane
   4-byte `vec.mac`, 8-entry command queue, 4096-byte `shared`/`itcm`/`dtcm` memories.
   Plan `resource_refs` carry operands:
   - `dma.in`/`dma.out`: `[mem[shared:off], mem[itcm|dtcm:off]]` (or reverse), fixed
     256-byte block, 4-byte aligned offsets and range-checked;
   - `matrix.load`: `[mem[dtcm:off], tile_reg[N]]`; `matrix.store`:
     `[tile_reg[N], mem[dtcm:off]]`, 256-byte row-major tile;
   - `matrix.transpose`: `[tile_reg[src], tile_reg[dst]]`, distinct indices;
   - `matrix.mma`: `[tile_reg[a], tile_reg[b], tile_reg[c]|acc_reg[c]]`: tile `c`
     accumulates `C += A*B` in INT8 with saturation (preloaded tile values, for example
     bias, participate), `acc_reg[c]` accumulates INT32 with wrapping; overlapping A/B/C
     is rejected;
   - `vec.mac`: `[mem[itcm:a], mem[itcm:b], mem[itcm:out]]`, 8 lanes,
     `out = a*b + out mod 2^32`;
   - `fence`: one valid memory ref; completes prior commands and increments the fence
     counter.
   Raw-bytes workload payloads are copied into `shared` sequentially in manifest order
   on reset, with digest validation from the bundle validator. No host clock, socket,
   IREE runtime/header/plugin, host inference, or dynamic dispatch is used.
3. **Command/event protocol and failures.** `device.command` with `accepted` validates
   and executes the command, enqueues its computed FNV-1a64 result digest, and fails
   closed before output on invalid operands/range or when the 8-entry queue is full
   (`E_OPERAND`, `E_RANGE`, `E_QUEUE_FULL`). `busy` commands are counted as explicit
   backpressure without enqueue (`backpressure`/`busy` counters). `error` commands/events
   fail with `E_COMMAND_ERROR`/`E_EVENT_ERROR`. `device.event` with `done` completes the
   FIFO pending command, requires matching command and queue id (`E_EVENT_MISMATCH`), and
   requires its `result_digest` to equal the computed digest (`E_DIGEST_MISMATCH`); an
   event without a pending command fails with `E_NO_PENDING`. All failures exit 2 and do
   not write result/feedback artifacts.
4. **Deterministic marker, state, and feedback.**
   - `marker` = sha256 of `shared[0..256]` (the golden output block);
   - `state_digest` = sha256 of the canonical fixed state bytes (memories, tiles, accs);
   - `feedback.json` (`simir.device-engine-feedback/0.1`) records workload id, plan/
     manifest/trace digests, ABI/state versions, declared capabilities, command/event/
     backpressure/fence counters, marker, and state digest, plus `report_digest` over
     canonical JSON without that field;
   - `result.json` (`simir.device-engine-result/0.1`) pins the engine/plan/device
     contracts, ABI 1/state 2, workload id, capabilities, marker, state digest, feedback
     digest, processed record count, and plan digest.
   Repeated runs are byte-identical; `bench` measures same-host wall rows without putting
   time into deterministic artifacts.
5. **Checkpoint identity and fail-closed restore.** `simir.device-engine-checkpoint/0.1`
   stores the identity (`protocol=simir.device-engine/0.1`, ABI 1, state version 2,
   sorted declared capabilities, geometry, workload id, plan/manifest/trace digests),
   state bytes (`shared`/`itcm`/`dtcm`/tiles/accs) as base64, counters, fences, pending
   queue entries, processed count, and `checkpoint_digest`. Restore validates in order:
   contract/protocol (`E_CHECKPOINT_CONTRACT`), ABI (`E_CHECKPOINT_ABI`), state version
   (`E_CHECKPOINT_STATE`), capabilities (`E_CHECKPOINT_CAPABILITY`), geometry
   (`E_CHECKPOINT_GEOMETRY`), bundle/workload/digests (`E_CHECKPOINT_BUNDLE`), and
   digest/state/pending structure (`E_CHECKPOINT_CORRUPT`), failing closed before any
   output. Split/resume at a mid-command boundary produces byte-identical final result
   and feedback artifacts.

## Golden workload and evidence

- Fixture bundle `tools/trace/fixtures/accel02-device` carries the COV-14
  `ame_gemm_epilogue_pilot` A/B/bias payload and a 22-event trace whose device plan
  performs three `dma.in` copies, three `matrix.load` loads (A, B, bias into tile 2),
  one `matrix.mma` `tile_reg[2] += tile_reg[0] * tile_reg[1]`, `matrix.store`, `dma.out`,
  and `fence`. The resulting `shared[0..256]` marker is the IREE/NEMU golden digest
  `sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511`.
- `tools/trace/workloads/accel02-device.json` pins the marker, full state digest,
  feedback digest, counters, and split point 13 (between `matrix.mma` command and its
  completion event, exercising pending-queue restore).
- Tests cover golden/determinism, split/resume byte identity, eight checkpoint identity
  rejection classes, busy backpressure, command/event errors, digest mismatch, invalid
  operand, queue full, and same-host bench; see the ACCEL-02 closure audit.

## Freeze boundary

No frozen CPU profile, board, DTB, device/CPU ABI version, machine checkpoint format,
IREE/QEMU/NEMU pin, or asset hash changes. The engine is opt-in tooling and makes no
device MMIO or CPU ISA claim; v0.2-only commands stay excluded until their own additive
protocol/ABI ADR.
