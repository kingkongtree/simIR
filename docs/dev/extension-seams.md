# Extension seams: peripherals, device IR, host backends, co-sim

This is the source-level extension guide for anyone adding a peripheral device model, an
IR-described frontend, a host backend (partial passthrough), or a co-sim adapter. Extension
happens by compiling against crate APIs — there is no dynamic plugin loading; the only
stable C boundary is the small versioned embedding leaf `ffi` (ADR 0030, machine
create/run/checkpoint only), with no broader API-stability promise.
Layer rules: ADR 0007; dependency tiers and the dialect-first template: ADR 0010 and §5
below; decisions: [docs/adr/](../adr/README.md). Build/test rules:
[README.md](../../README.md); crate map: [architecture.md §2](architecture.md#2-workspace-layers);
test discipline: [cli-config-testing.md](cli-config-testing.md).

## 0. What is open today
Every extension path is opt-in, leaf-only and fail-closed, so the default
canonical interpreter is untouched (ADR 0008/0009/0010).
Modules: [fabric/lib.rs](../../src/rust/fabric/lib.rs),
[platform-ir/lib.rs](../../src/rust/platform-ir/lib.rs),
[devir/lib.rs](../../src/rust/devir/lib.rs),
[vhost/lib.rs](../../src/rust/vhost/lib.rs),
[cosim-proto/lib.rs](../../src/rust/cosim-proto/lib.rs).

| Seam | What is proven | What it is NOT | Open work |
|---|---|---|---|
| Device IR (dialect/platform-ir/devir) | verified schemas, one-shot cold lowering, IR/native equivalence | a production frontend (IR access is slower than native), a compiler IR | describe new devices, opt-in |
| Host-accel (vhost leaf) | real vhost-user-blk protocol vs qemu-storage-daemon 10.2.1, byte equivalence | a speedup (interpreter CPU is the bottleneck, disk I/O is not) | same seam and evidence rules apply ([cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence)) |
| Co-sim (cosim-proto) | dialect self-compat + lossless stream transport against a live QEMU chardev | MMIO/IRQ forwarding, a bridge runtime | bridge runtime and adapters are not included |
| Embedding C ABI (`ffi`) | version 1 opaque machine/checkpoint surface, conformance tests + external C fixture | internal layouts, plugin ABI, full platform API | additive-only v1 evolution ([ADR 0030](../adr/0030-stable-c-abi-embedding-leaf.md)) |
| Direct-memory adapter | shared-RAM direct slice path behind L2/L3 tiers, canonical fallback | default-path change or sparse/device shortcut | [ADR 0028](../adr/0028-direct-memory-adapter-tier-contract.md) |
| Accelerator domain (`accel`) | opt-in `virt-accel` mailbox/queue, ITCM/DTCM ownership, two-phase DMA, matrix tile submodule (INT8/BF16/FP32 GEMM), shared events, checkpoint split/resume, golden/guest evidence | CPU ISA extension, RvvCoreMini/GPU, IREE runtime or RTL cosim | [ADR 0036](../adr/0036-deterministic-npu-accelerator-domain.md), [ADR 0037](../adr/0037-matrix-tile-accelerator-domain.md); later accelerator items in [TODO.md](../../TODO.md) |
| SIMT domain (`simt`) | opt-in `virt-simt` mailbox/queue, one 8-lane lockstep warp over fixed `vec_mac`/`dot_reduce` kernels, shared-memory TCM ownership, two-phase DMA, typed events, checkpoint split/resume, golden/guest evidence | CPU ISA extension, full GPU scheduler/divergence/caches, host GPU execution, RTL cosim | [ADR 0039](../adr/0039-gpu-simt-domain.md); optional co-sim/RTL adapter remains outside the slice |
| RVFI / co-sim bridge | loopback codec/session and stream probe only | MMIO/IRQ forwarding, bridge runtime, RTL lockstep | [COSIM-01](../ISSUES.md#cosim-01), [RTL-01](../ISSUES.md#rtl-01) |

No performance claim is made anywhere; the canonical interpreter stays the semantic
reference. Accelerators are separate execution domains: they never add a CPU hart ISA
extension and reuse `fabric` memory/TCM ownership, `ir` event domains, the machine
dispatch tick and the checkpoint device payload (`accel::NpuDevice` on `virt-accel`,
`simt::SimtDevice` on `virt-simt`; no runtime `SIMIR_*` switch).

## 1. Adding a new peripheral (native path — the production default)
Modules: [fabric/lib.rs](../../src/rust/fabric/lib.rs),
[fabric/device/route.rs](../../src/rust/fabric/device/route.rs),
[devices/model/registry.rs](../../src/rust/devices/model/registry.rs),
[devices/model/native.rs](../../src/rust/devices/model/native.rs),
[machine/load/fdt.rs](../../src/rust/machine/load/fdt.rs).
Device models are deterministic, host-I/O-free Rust in the `devices` crate; `fabric` owns
only contracts. The kernel (`machine::Memory`) lowers everything once at construction:
sorted numeric windows, static dispatch, cached IRQ edges — no string/IR/backend lookup on
the MMIO path, and ordinary guest RAM access never becomes a syscall.

Steps, in order:
1. **Implement [`fabric::Device`](../../src/rust/fabric/lib.rs)**: `base`/`size`/`read`/`write`
   with typed `FabricError::{Unmapped, BadAccess}`; optional `irq_level` (level-triggered
   PLIC input), `tick` (platform clock, 10 MHz timebase), `take_effect`/`take_dma` +
   `complete_dma` (two-phase DMA: the device releases its borrow before the kernel touches
   RAM; a short/empty `data` reply means a failed transfer — fail closed, never panic).
   Use `fabric::Window` for half-open `[base, base+size)` bounds checks.
2. **Register the frontend**
   ([devices/model/registry.rs](../../src/rust/devices/model/registry.rs)): add a `DeviceKind` /
   `DeviceSpec` variant ([native.rs](../../src/rust/devices/model/native.rs)), a
   `FrontendDef { kind, compatibles, singleton,
   discover }` entry, and construction in `build_native*`. Discovery is driven by the
   devicetree `compatible` string against a typed `NodeBinding { path, compatible, base,
   size, irq, ndev }` projection from the fail-closed machine FDT parser; `BuildCtx`
   supplies `harts` and `timebase_hz`. Unknown compatibles and malformed DTBs fail closed.
3. **Wire the board/DTB**: extend a `BoardSpec` preset or supply an external DTB
   (`simir run --dtb FILE`; `simir inspect dtb FILE` verifies and summarizes without
   executing). IRQ numbers come from the DTB interrupt topology, not from device code.
4. **Bind backends if the device needs bytes/blobs/queues**
   ([fabric/device/backend.rs](../../src/rust/fabric/device/backend.rs),
   [route.rs](../../src/rust/fabric/device/route.rs)):
   `BackendSpec::{Capture, Null, Blobs, CanonicalVirtioBlk{image}, VhostUser{socket}}`
   bound cold via `BackendPlan`/`BackendBinding` and `RouteSelector` (alias/node path/
   window/port); CLI `--backend SEL=SPEC`. `ByteBackend`/`BlobBackend`/`VirtioBackend`
   are the capability traits. `RouteTarget::External` (cosim) fails closed today
   (`UnsupportedRoute`) — do not route device traffic to an external endpoint yet.
5. **Prove it**: Rust UTs for the model; real-Linux behaviour goes through the unified
   workload gate ([workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs)) with
   manifest entries and pinned results. No support claim until the tests and gate agree.
   Worked examples: `devices::{fw_cfg, virtio_mmio, virtio_blk}` with
   [devices_ext.c](../../tests/linux/workloads),
   [virtio_blk.c](../../tests/linux/workloads) on `virt-full`; both parity
   bugs (fw_cfg selector/DMA bits) were caught by differential, not by UTs alone.
6. **Update the release references and KB in the same change** and run
   [scripts/check.sh](../../scripts/check.sh). Evidence
   logs go to gitignored `evidence/log/`.

## 2. Describing a device in the IR (exploratory, opt-in)
Modules: [platform-ir/model/device.rs](../../src/rust/platform-ir/model/device.rs),
[dialect/lib.rs](../../src/rust/dialect/lib.rs),
[devir/lib.rs](../../src/rust/devir/lib.rs),
[devices/model/ir.rs](../../src/rust/devices/model/ir.rs),
[machine/tests/device_ir_equiv.rs](../../src/rust/machine/tests/device_ir_equiv.rs).
The IR path is an exploratory, schema-driven frontend, not production speed:
- `platform-ir::DeviceIr` describes registers/rules/actions/abstract ports with **no
  physical address, PLIC, ISA or SDK types**; `dialect` supplies the id/version/`Verify`/
  `VerifyError`/`Render` conventions (text is render-only, never parsed back).
- `devir::lower_device(&ir, base, size)` lowers once at construction to numeric indices,
  pre-sorted rules and compact actions (`LoweredDevice`); invalid IR fails closed.
- Select it explicitly: [`Memory::with_frontends`](../../src/rust/machine/platform/memory.rs)
  with `TestExitFrontend`;
  every default constructor stays native. [`devices::test_exit_ir()`](../../src/rust/devices/model/ir.rs) is the reference
  schema; [`machine/tests/device_ir_equiv.rs`](../../src/rust/machine/tests/device_ir_equiv.rs)
  pins IR/native equivalence — any new IR
  frontend must ship the same equivalence evidence.
- Honest limit (measured, `evidence/log/`): IR MMIO
  access is slower than native. Do not present the IR path as a fast path; a timing/MLIR
  dialect export is a separate concern, not CPU semantics.

IR checklist, in order:
1. **Describe the schema** in `platform-ir::DeviceIr` (registers, rules, actions, abstract
   ports) with no physical address, PLIC, ISA or SDK types; give it a unique id, version,
   `Verify` and render-only text in `dialect`.
2. **Lower once** with `devir::lower_device(&ir, base, size)` at construction; invalid schemas
   must return a typed error (never panic or partially build).
3. **Choose explicitly**: wire it only through `Memory::with_frontends` (never a default
   constructor, env switch or hidden fallback).
4. **Pin equivalence**: add a native-vs-IR test next to
   [device_ir_equiv.rs](../../src/rust/machine/tests/device_ir_equiv.rs) covering reads,
   writes, side effects, faults and reset/restore; any new IR frontend ships the same evidence.
5. **Keep the honesty boundary**: no performance claim; if a new device also has a native
   model, both paths share the same guest differential.

### Host acceleration leaves (tiered)

Host-side fast paths are isolated leaves behind the explicit `--accuracy`/`--speed` contract,
never new guest semantics:
- **L1 deterministic leaves**: BootMachine UART length growth gate in
  [boot.rs](../../src/rust/machine/load/boot.rs) and single-allocation checkpoint
  serialization + unrolled SHA-256 in [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs)
  and [sha256.rs](../../src/rust/machine/state/sha256.rs) (ADR 0034).
- **L2 semantic leaves**: derived caches in [accel.rs](../../src/rust/machine/platform/accel.rs),
  the IR/dialect effects fusion cache in [fusion.rs](../../src/rust/ir/fusion.rs) (ADR 0031),
  direct shared-RAM scalar/bulk/page access in
  [direct.rs](../../src/rust/machine/platform/direct.rs) (ADR 0028, ADR 0032), and the
  runtime-probed bit-exact integer vector/matrix kernels in
  [hostsimd](../../src/rust/hostsimd/lib.rs) (ADR 0038, `unsafe` confined to
  [x86.rs](../../src/rust/hostsimd/x86.rs)). All keep canonical scalar fallback and
  preserve event/trace/checkpoint identity.
- **L3 fast leaves**: WFI/idle fast-forward in
  [fast.rs](../../src/rust/machine/runtime/fast.rs) (ADR 0027) and independent-machine host
  batch execution in [parallel.rs](../../src/rust/machine/runtime/parallel.rs) (ADR 0033).
  Single-machine SMP harts stay cooperative; timing/trace/checkpoint/debug surfaces reject
  `fast`. The O3b two-stage TLB/permission cache has no leaf (ADR 0013, formally closed by
  [ADR 0041](../adr/0041-o3b-two-stage-tlb-permission-cache-closed.md)).

## 3. Adding a host backend (partial passthrough)
Modules: [vhost/lib.rs](../../src/rust/vhost/lib.rs),
[vhost/host/linux.rs](../../src/rust/vhost/host/linux.rs),
[fabric/memory/ram.rs](../../src/rust/fabric/memory/ram.rs),
[machine/platform/host.rs](../../src/rust/machine/platform/host.rs),
[machine/runtime/machine.rs](../../src/rust/machine/runtime/machine.rs).
The vhost-user-blk leaf (ADR 0008) is the template:
- Host I/O lives only in a **leaf crate** (`vhost`) or the CLI boundary (`simctl`
  host_setup); fabric/devices/machine stay host-I/O-free. `unsafe` is confined to one
  audited module ([`vhost::linux`](../../src/rust/vhost/host/linux.rs)) with invariant UTs; other hosts get typed
  `UnsupportedHost`. Zero external crate dependencies is the current policy; adopting a
  dependency requires a probe + ADR (candidate A/B evaluation in ADR 0008).
- Shared guest RAM: implement [`fabric::SharedBacking`](../../src/rust/fabric/memory/ram.rs) (safe trait) and pass it via
  `RamStore::shared_with_backing`; enabled only when a `VhostUser` binding exists.
  Ordinary RAM/fetch stays a plain slice access — no per-access syscall.
- Kernel injection: `machine::HostPlan`/`HostBinding`,
  [`Memory::with_host_plan`](../../src/rust/machine/platform/memory.rs),
  [`Machine::with_hosts`](../../src/rust/machine/runtime/machine.rs) — fail-closed validation, batched MMIO edges, one
  in_flight-gated eventfd poll per tick. Empty plan = canonical tick untouched.
- Gates ([cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence), all four mandatory): measured profile of a real bottleneck,
  approved ADR design, canonical-vs-host equivalence evidence (guest results/traps/events
  identical), typed opt-in with canonical fallback. **No `SIMIR_*` switches, no perf claim
  before measured evidence.** The interpreter CPU — not disk I/O — is the known bottleneck,
  so a new host backend needs its own profile justification.

Host-backend checklist, in order:
1. **Measure first**: record a profile of a real bottleneck and state why the canonical
   interpreter cannot satisfy it; if the bottleneck is interpreted CPU, fix that instead of
   adding a passthrough.
2. **Write the ADR**: pin the protocol, the leaf crate/module boundary, the `unsafe`
   confinement and its invariant UTs, error mapping, and the canonical fallback path.
3. **Install the leaf**: host I/O and `unsafe` stay in one leaf crate/module or the `simctl`
   host boundary; core crates keep zero I/O and zero third-party dependencies.
4. **Wire the contract**: add capability trait/plan in `fabric` (closed enum, typed
   validation), shared memory via `fabric::SharedBacking` when the protocol maps guest RAM,
   and a fail-closed `HostPlan`/`HostBinding` validated at construction (unknown selector,
   missing backing or unsupported host is a typed error).
5. **Expose typed opt-in**: bind through CLI `--backend SEL=SPEC` (and `--serial-in` only
   for the byte-stream case); never add an env switch or a hidden default.
6. **Prove parity**: run the same guest/trap/event result through canonical and host paths
   plus the endpoint probe (real external daemon/socket when available; missing tool = skip,
   never pass); add invariant UTs for the leaf and update
   [cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence) with measured numbers or an explicit no-speedup
   statement.
7. **Close the loop**: update release references and KB in the same change and run
   [scripts/check.sh](../../scripts/check.sh).

## 4. The cosim-proto dialect and adapter integration
Modules: [lib.rs](../../src/rust/cosim-proto/lib.rs) ->
[model/tlm.rs](../../src/rust/cosim-proto/model/tlm.rs) ->
[model/amba.rs](../../src/rust/cosim-proto/model/amba.rs) ->
[model/msg.rs](../../src/rust/cosim-proto/model/msg.rs) ->
[wire/codec.rs](../../src/rust/cosim-proto/wire/codec.rs) ->
[wire/stream.rs](../../src/rust/cosim-proto/wire/stream.rs) ->
[runtime/loopback.rs](../../src/rust/cosim-proto/runtime/loopback.rs), then
[tests/loopback_session.rs](../../src/rust/cosim-proto/tests/loopback_session.rs) and the
ignored
[tests/qemu_chardev_probe.rs](../../src/rust/cosim-proto/tests/loopback_session.rs) with
the probe guest [tests/linux/workloads](../../tests/linux/workloads).
Design companion: [ADR 0009](../adr/0009-c6-cosim-probe-gated.md).

What the crate is: a simulator-neutral typed transaction dialect projected directly from
upstream protocols (TLM-2.0 generic payload + AMBA APB4/AXI4-Lite/AXI-Stream). Pure schema
+ deterministic binary codec + read-only render; `#![forbid(unsafe_code)]`, zero external
crates, sole dependency `dialect`. No host I/O, no threads, no simulator SDK types, no
private protocol. Probe-gated scope (ADR 0009): only this dialect, a loopback
self-compatibility session and ONE real-adapter probe exist; the bridge runtime (`cosim`
crate: transport/session/three sync strategies/address+DMA+IRQ forwarding) and per-simulator
adapters are unlocked by probe success plus concrete demand. `External` routes stay
fail-closed.

Dialect shape:
- **TLM-2.0 GP projection** ([model/tlm.rs](../../src/rust/cosim-proto/model/tlm.rs)):
  `MmCommand {Read, Write}`, `MmRequest` (address as
  GPA, data_length 1..=256, write payload, per-byte `byte_enables` where empty = all
  enabled), `Prot` (3 AxPROT bits), `correlation` u64 echoed in the response, `TlmStatus`
  {Ok, Incomplete, AddressError, DataError, CommandError, GenericError}. No bursts, no DMI.
  Verify is fail-closed (payload length == data_length on writes, reads carry none, byte
  enables 0/1, error responses carry no data).
- **AMBA projections** ([model/amba.rs](../../src/rust/cosim-proto/model/amba.rs),
  [wire/stream.rs](../../src/rust/cosim-proto/wire/stream.rs)): APB4 (`ApbRequest`, fixed 32-bit
  4-byte-aligned, `to_mm`/`from_mm` strb expansion, any non-Ok status -> PSLVERR) and
  AXI4-Lite (`AxiResp {Okay, Slverr}`; SLVERR <-> GenericError). AXI-Stream `PortalMsg`
  {stream_id, data 1..=64 B, keep, last}; null beats refused; `stream::beats`/`join` are
  the pure adapter translation used in both directions.
- **Envelope and sync** ([model/msg.rs](../../src/rust/cosim-proto/model/msg.rs)): closed
  `Message` set (Hello/HelloAck with
  `Capabilities`, MmReq/MmResp, Portal, Irq, Clock, Reset, Sync(Barrier|TimeSync|Delta),
  Bye). The sync kinds are the schema for the three future bridge strategies
  (Lockstep/Barrier, Quantum/LooselyTimed, Decoupled/Approx); strategies are not
  implemented. `negotiate` requires equal major versions and a non-empty feature
  intersection and returns the intersected capability set — fail-closed on mismatch.
- **Codec** ([wire/codec.rs](../../src/rust/cosim-proto/wire/codec.rs)): all integers little-endian, fixed field order, u32 length
  prefixes, tags 1..=12; deterministic encode, fail-closed decode (`ProtoError`, bounds
  before allocation, verify-on-decode, trailing bytes refused); `encode_frame`/
  `decode_frame` add a u32 payload-length prefix (<= 2048) for byte-stream transports and
  report consumed bytes for incremental reads.

What a third party can do today:
1. **Speak the dialect**: start every session with `negotiate`, use framed codec on byte
   streams; AMBA projections and `stream::beats`/`join` for adapter translation.
2. **Follow the adapter-probe pattern**
   ([cosim-proto/tests/qemu_chardev_probe.rs](../../src/rust/cosim-proto/tests/loopback_session.rs),
   ignored): host I/O is test-local/leaf-local (safe std `UnixStream`); spawn or connect
   the external endpoint, exchange a real bidirectional payload with a probe guest, project
   both directions through the dialect, verify byte-for-byte. Missing tools skip, never
   fail. [LoopbackSlave](../../src/rust/cosim-proto/runtime/loopback.rs) +
   [tests/loopback_session.rs](../../src/rust/cosim-proto/tests/loopback_session.rs) check
   self-compatibility — **loopback
   is NOT capability evidence**.
3. **Evidence bar for new adapter work**: a real external endpoint (not loopback),
   lossless bidirectional exchange, and — for MMIO/IRQ forwarding claims — a transaction
   endpoint (e.g. QEMU remote-port on a Xilinx machine, or Renode) plus per-adapter
   equivalence evidence. The pinned riscv-virt oracle has no remote-port; the chardev probe
   proves stream transport only. Do not claim more than your probe shows.
4. **Process**: the bridge and adapters require a concrete scenario (which simulator,
   which transactions, which sync strategy) recorded in an ADR before implementation.
   Pre-building for hypothetical demand is rejected (ADR 0009).

## 5. External dependency tiers and borrowing boundaries

These tiers (ADR 0010, ADR 0018) apply to every seam and are the only source of dependency
Tier labels.

| Tier | Rule | Examples |
|---|---|---|
| 0 | Core crates depend on zero third-party crates (std only; audited `libc` FFI in one leaf module; typed error elsewhere) | `vhost::linux` (memfd/eventfd/SCM_RIGHTS) |
| 1 | External binaries located by env ([scripts/env.sh](../../scripts/env.sh)); a missing tool skips its gate, never fails the default check; never a core dependency | QEMU oracle, clang/llvm-mc, qemu-storage-daemon, gdb client, Spike/Sail, Verilator |
| 2 | Optional leaf adapter crate only after a probe + ADR (candidate A/B evaluation, as ADR 0008/0009); never linked into canonical core; never required by default tests | cosim adapter crates, RVFI adapter (the GDB RSP leaf is a zero-dependency `simctl` module, ADR 0012) |
| 3 | Never vendored or linked; reachable only over wire/socket co-sim or text/IR export | Fast Models, LISA, LLVM/MLIR C++ libraries, LLVM ORC, SystemC, IREE runtime |

Borrowing rules:

- Borrow patterns, interfaces, and evidence bars — never copy code or specification text.
- No capability claim beyond what a real-endpoint probe shows; loopback/self-compatibility
  is never capability evidence; no performance claim without a measured profile.
- The frozen oracle (QEMU 11.1.3) and its gate semantics are never silently re-pinned;
  deltas are probed and recorded in an ADR. Mainline claims target the latest active LTS.
- External pins and checksums live in [cli-config-testing.md §6](cli-config-testing.md#6-pinned-upstream-assets-and-references).

## 6. Non-negotiable rules (apply to every contribution)
- Layer rules (ADR 0007): core crates zero-dependency; optional machinery in leaves;
  dependency direction isa <- ir <- hart; fabric <- devices <- machine; simctl top.
- Dependency tiers and the dialect-first template (ADR 0010): typed schema plus
  `Verify`/`Render` (text is render-only, never parsed back); deterministic codec,
  fail-closed decode; leaf/cold-bound adapter hiding host I/O; loopback self-compat (not
  capability evidence); one real-endpoint probe; equivalence gate against the canonical
  path; no second semantics path; no `SIMIR_*` runtime switches.
- Typed everything: errors/config/selectors are typed enums; no string matching in
  execution paths; no `unwrap`/`expect` in guest/CLI-reachable library code; invalid guest
  or DTB input never panics — fail closed with a typed error.
- No `SIMIR_*` runtime switches, no hardcoded host paths, no test hooks in core; env is
  for toolchain paths only ([scripts/env.sh](../../scripts/env.sh)).
- Evidence honesty: guest differential vs the frozen oracle is the support gate; logs in
  gitignored `evidence/log/`; no checked-in ELFs/goldens/reports; no performance or
  compliance claims without measured evidence; loopback/self-compat is never capability
  evidence.
- One change = code + tests + release references + KB eval questions;
  [scripts/check.sh](../../scripts/check.sh) PASS
  before review; one valuable commit per capability.
