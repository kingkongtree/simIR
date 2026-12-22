# ADR 0007 — C6-PLATFORM: kernel-centred layers, device libraries and external seams

Status: accepted 2026-12-22; C6-ARCH, C6-DEVICE-CORE and C6-DEVICE-IR implemented. Implementation
remains split into independently reviewable milestones; CORE/IR preserve default guest-visible
behaviour (IR is opt-in only).

## Context

The C5-SMP baseline (`fdbfa4bc`) has eight Rust crates. `machine::Memory` owns sparse RAM
plus fixed `Aclint`, `Plic`, `Uart8250` and `GoldfishRtc` fields, finds a device by scanning
`DeviceSpec`, then dispatches through a string `match`. This is adequate for five built-in
device kinds but cannot express DTB-driven discovery, interchangeable backends, partial
passthrough or external models without modifying the machine loop.

C5-PLATFORM checkpoint has **not** been delivered at this baseline. Therefore its checkpoint
format and gate do not yet exist as executable inputs to C6. DEVICE-CORE must either rebase
onto the completed C5-PLATFORM checkpoint work or explicitly implement the agreed checkpoint
compatibility seam when that work lands; this ADR does not claim an already-passing C5
checkpoint regression.

The approved design separates four concerns that must not be mixed in diagrams or reviews:
abstraction layers, crate ownership, replacement seams and delivery phases. The simulator
kernel is the common middle layer and stays small. Semantics come from upstream contracts:
RISC-V, devicetree and Linux DT bindings, virtio/vhost-user and a typed TLM-2.0 payload
subset. simIR does not invent a guest-visible device contract or bind an external simulator
SDK.

## Decisions

### 1. Abstraction axis: L0–L4, with L1 minimal

- **L0 user-visible contract:** upstream ISA, DT, virtio and transaction semantics; typed
  schemas are projections of those contracts.
- **L1 simulation kernel:** deterministic dispatch, clocks, address routing and IRQ edge
  delivery only. No device behaviour, protocol codecs, host I/O, locks or blocking calls.
- **L2 functional models:** existing hart/ISA semantics plus native or exploratory IR device
  frontends and canonical backends. Construction lowers configuration into static handlers.
- **L3 timing overlay:** optional, read-only with respect to architectural results.
- **L4 external boundary:** explicitly selected host/cosim/passthrough adapters. These are
  not canonical evidence without separate equivalence proof.

The default is L0+L1+L2. L3/L4 do not add work when absent. Core/ISA must not depend on
platform, device, timing or cosim types; dialects must not contain addresses, PLIC, RISC-V
or simulator-specific types.

### 2. Kernel bottleneck rules

- Ordinary instruction fetch and RAM load/store retain the existing page fast path. Normal
  guest memory accesses never become syscalls or ioctls. Only MMIO enters a precomputed
  window/handler table; no string lookup, IR walk or allocation is allowed per access.
- Host/device crossing is edge-driven and batched: queue notify/doorbell, eventfd or a cosim
  quantum boundary, never an ioctl per guest load/store. vhost data uses shared RAM.
- IRQ delivery samples changing sources and uses static wiring. Multi-hart tests must show
  work bounded by changed edges rather than `harts × sources` broadcasts.
- The step loop is single-threaded and cooperative, with no lock wait or blocking syscall.
  Host file descriptors are checked for `O_NONBLOCK`; DMA uses a take/complete split. Code
  review alone is not a gate. Timing/counter microbenchmarks are evidence, not pass/fail
  performance gates.

### 3. Ownership and dependency direction

New library boundaries are `dialect`, `platform-ir`, `devir`, `devices`, `ir-timing`,
`cosim-proto`, `cosim` and `vhost`. `fabric` converges on windows, device/port/IRQ/clock
contracts, RAM stores, route tables and backend capabilities; concrete devices move to
`devices`. `machine` owns board/FDT discovery, wiring, boot and the small kernel runtime.
`simctl` only translates CLI input into typed plans. Optional host/cosim crates are leaves;
`machine` does not depend on their implementations.

Unsafe is confined to the Linux vhost leaf and external cosim transport leaf. Other crates
keep `#![forbid(unsafe_code)]`. Dependencies are acyclic and checked by workspace tests.

### 4. Fixed construction pipeline

The only pipeline is `parse -> verify/bind/lower -> execute`, not a general compiler/pass
framework. FDT becomes a verified platform description; compatible strings select registered
frontends; ports, IRQs, clocks, backends and routes are bound once. Device rules become an
ordered or dense handler table. Conflicting rules, unknown compatibles, malformed properties,
overlap, bad phandles and unsupported capabilities fail closed with typed errors.

Native frontends use the same contracts and registry. No JIT, per-access IR interpretation,
MLIR runtime or dynamic string dispatch is introduced.

### 5. DTB and frontend registry

One DTB is the platform truth for generated boards, boot and external-DTB runs. The existing
`qemu-virt`/`qemu-virt-1g` bytes and N=1/N=2 goldens stay unchanged. `qemu-virt-full` alone
adds the probed fw_cfg and eight virtio-mmio nodes. Frontend construction consumes typed
`reg`, interrupt, clock and parent-cell data; it does not hardcode a second address map.

IRQ wiring derives from DTB phandles and PLIC/CPU interrupt-parent properties. Existing tick
order, 10 MHz timebase, IRQ sampling and hart round-robin remain canonical.

### 6. Replacement seams and partial passthrough

A static `RouteTable` maps a window, subrange or port operation to `Local`, `Host` or
`External`. The default is local canonical; an unselected or uncovered route fails closed.
The CLI creates typed `BackendPlan`/`RoutePlan` values, never environment switches. A typical
split keeps virtio-mmio control local while routing queue data to a host backend. Every
remote item needs a canonical fallback or a declared unsupported subset, plus boundary trace
and equivalence evidence.

### 7. DeviceIr remains exploratory

The RTC/fw_cfg probe passed only a limited expressiveness test. Generic bitfield expressions,
conditions, blob reads and explicit state updates expressed RTC mutable-read/latch/alarm and
fw_cfg selector/cursor/bounds behaviour without device-specific opcodes. This does **not**
prove virtio queues, DMA, host I/O, production performance or a complete verifier.

DEVICE-IR therefore delivers the dialect/verifier/renderer, construction-time lowering,
test-exit frontend and IR/native equivalence as a teaching/exploration path. Native remains
the production frontend. Failure of later equivalence or verifier work shrinks IR rather than
blocking DEVICE-CORE/EXT.

Delivered: `dialect` (id/version/VerifyError/Stage + Verify/Render), `platform-ir`
(PlatformIr/DeviceIr/DeviceTxn/PassthroughContract with verify and render-only text; DeviceIr holds
offsets and abstract ports, never physical addresses/PLIC/ISA/SDK types) and `devir`
(`lower_device` -> numeric register/port indices, pre-sorted rules, compact action enums; no
schema/string/IR traversal or allocation per access). `DeviceEffect` lives in `platform-ir` and is
re-exported by `fabric`. `devices::test_exit_ir()` + `Memory::with_frontends`/`FrontendPlan` select
IR explicitly; the default path stays native. `machine/tests/device_ir_equiv.rs` pins IR/native
equivalence and fail-closed construction. The lowering/access microbenchmark is evidence only and
shows IR access slower than native, consistent with the teaching positioning.

### 8. Host acceleration is a mechanism probe, not a speed promise

The first host path is vhost-user-blk on x86_64 Linux. Its purpose is to validate partial
passthrough against a real protocol and existing `qemu-storage-daemon` ecosystem. The
interpreter CPU, not disk I/O, is the expected bottleneck; no performance claim is made.

ADR 0008 must choose between a feature-isolated, version-locked rust-vmm client dependency
and a small self-written protocol projection only after checking master-side support and
RamStore compatibility. `vhost-user-backend` is daemon-side and is not presumed suitable.
Unsupported hosts return `UnsupportedHost`; canonical blk remains available.

### 9. Cosim is probe-gated

`cosim-proto` is a deterministic, simulator-neutral transaction/IRQ/clock/reset/barrier
schema projected from a TLM-2.0 subset. Loopback proves only self-compatibility. C6-COSIM
must complete one real adapter probe (QEMU socket or Renode) before implementing the full
bridge and synchronization policies. If that probe fails, cosim leaves C6 and only this
architecture decision remains. Lockstep is the comparable mode; quantum/decoupled modes are
approximations and never canonical evidence.

### 10. Dependency policy and delivery gates

Core crates (`dialect`, `platform-ir`, `fabric`, `devir`, `devices`, `ir-timing`) and kernel
logic use std only. Optional dependencies are leaf-only, feature-isolated, version-locked,
MSRV/licence compatible and cannot leak types into core public APIs. MLIR, SystemC, gem5 and
QEMU libraries are never dependencies; they may be protocol references or behavioural
oracles.

Delivery is `ARCH -> DEVICE-CORE -> DEVICE-IR -> DEVICE-EXT -> HOSTACCEL -> COSIM`.
DEVICE-CORE first generalizes Memory and must pass byte-for-byte before/after device trace
comparison, including bad accesses, read side effects, reservation invalidation and fetch
rejection. Existing DTB, guest and Linux evidence must stay green. DEVICE-EXT adds fw_cfg,
virtio-mmio v2, canonical blk, `qemu-virt-full`, 37 guests and the typed CLI. Each milestone
is independently reviewable; push remains owner-approved.

## ARCH probe evidence

All logs and reproducers are under ignored `evidence/log/c6-platform/`; none is a canonical
release gate by itself.

| Probe | Result | Decision consequence |
|---|---|---|
| QEMU 11.1.3 DTB/source | fw_cfg `0x1010_0000/0x18`; eight virtio-mmio windows `0x1000_1000..0x1000_8000`, IRQ 1..8 | Fixes `qemu-virt-full` topology without changing existing DTBs |
| fw_cfg qtest | signature bytes `QEMU`; DMA signature qtest value `0x47464320554d4551`; selector is big-endian, `NB_CPUS` payload is little-endian; selector qtest read-back zero (later proven a qtest artifact, see DEVICE-EXT corrections) | Requires register-vs-payload endian tests and mutable cursor tests |
| Empty virtio-mmio | default is legacy v1; `virtio-mmio.force-legacy=false` selects v2; magic `0x74726976`, vendor qtest value `0x554d4551`, device id 0 | C6 implements the explicitly probed v2 subset, not assumed QEMU defaults |
| Canonical virtio-blk | `virtio-blk-device` occupies slot 7; v2, queue max 256, 1 MiB image reports 2048 sectors | Fixes differential command and queue/config evidence |
| vhost-user-blk | QEMU 11.1.3 client interoperated with qemu-storage-daemon 10.2.1; slot 7, queue max 128, 2048 sectors | Real socket route is feasible; not yet a simIR master or performance result |
| RTC/fw_cfg IR | `PASS_LIMITED`; generic state/actions cover both slices | Retain exploratory IR with native equivalence; no production-default promotion |
| Kernel baseline | Existing RAM/fetch/RTC access timings recorded in `kernel-baseline.json` | Repeat after DEVICE-CORE for regression inspection only |
| Lowering | Native, linear-rule and dense-handler toy paths recorded in `lowering.json` | Supports construction-time lowering design; toy numbers are not a speed claim |
| Cosim loopback | Lockstep/quantum traces match; bad version fails closed | Self-compatibility only; real adapter remains mandatory |

## DEVICE-EXT evidence and probe corrections

The platform differential guests (`tests/guest/platform/`) exposed two ARCH-probe gaps;
both are fixed in simIR and pinned by UTs/guests (I-063):

| Probe | Result | Decision consequence |
|---|---|---|
| fw_cfg selector CPU read | QEMU `-d int` shows cause 5 (load access fault) at `0x1010_0008`; `fw_cfg_ctl_mem_ops` has no `.read` (write-only, 2-byte BE writes only). The ARCH qtest zero read-back was a qtest artifact (`fw-cfg-selector-read-fault.txt`) | simIR reads of +0x08..0x10 return Unmapped; guests never load the selector |
| fw_cfg DMA control bits | `qemu_fw_cfg.h`: ERROR=0x01 READ=0x02 SKIP=0x04 SELECT=0x08 WRITE=0x10. The first simIR/guest revision used SELECT=0x10/WRITE=0x04/SKIP=0x08, so SELECT\|READ behaved as WRITE\|READ (READ wins, no SELECT, INVALID selector -> zero-fill). Step-by-step qtest repro isolates it (`fw_cfg_dma_repro.py`, `fw-cfg-dma-repro.txt`) | Control-bit pinning UT; guest DMA READ/WRITE checks pass on both engines |
| fw_cfg DMA semantics | `fw_cfg_dma_transfer`: 16-byte BE access struct; SELECT key = control>>16; READ zero-fills on INVALID/past-end without ERROR; WRITE to read-only items sets ERROR; control written back BE32; 8-byte or split 4+4 BE address writes trigger | simIR two-phase DMA pump mirrors this with bounded MAX_DMA_LEN fail-closed ERROR |
| virtio-blk differential | QEMU attaches `virtio-blk-device` at slot 7 (IRQ 8), simIR binds slot 0 (IRQ 1); guest scans 8 slots; IN/OUT/IN used len 513/1/513, status 0, ISR 1 + ACK, PLIC claim = slot+1 | Slot-scan guest contract; testkit per-run 8-sector image (byte=(sector*7+13)&0xff) |

DEVICE-EXT gate rerun (2026-12-22): all 6 ignored Linux gates pass. QEMU `init` and
`init-minimal-smp` hit their existing caches (digests a0e0263277f2c967 / 1ed7c2dd23d3d880).
`init-minimal` re-booted (2042 ms, digest d137c00138a856f7): the initramfs key covers
toolchain identity/mtime, so a toolchain mtime change produced a new cpio stem
(1f1007aa29b49c95 vs 8dcb580a773e05b3) even though the cpio bytes are identical (5416 B,
sha256 7aa0995d...); the new path enters the QEMU command key. `userspace` re-booted
(15583 ms, digest ea459a8ce8d7b832) because its previous cached entry predates the current
key/frozen-marker scheme. simIR UP/SMP re-ran cold (the cache key includes the linux_boot
test executable hash; linux_boot.rs itself is untouched): UP 158,463,660 steps / 33,578
traps / 380.6 s and SMP 440,314,451 steps / 149,817 traps / 923.3 s, both stopping at
`SIMIR_LINUX_INIT_OK` — step/trap counts are identical to the C5-BOOT/C5-SMP baselines, so
boot behaviour is unchanged; wall time differs with host load. Default N=1/N=2 DTB goldens
are byte-identical. Logs: `evidence/log/c6-platform/linux-gates-device-ext.txt` and
`check-device-ext.log` (gitignored).

## Alternatives considered

- Keep the fixed `Memory` fields and add new `match` arms: rejected because every device,
  backend and external seam would modify the kernel.
- Put all device/IR/backend code in `fabric`, or create a crate per tiny type: rejected for
  coupling and cross-crate boilerplate respectively.
- Interpret IR per access, adopt MLIR, or JIT devices: rejected for hot-path work, dependency
  weight and unsafe/portability complexity.
- Make IR the production default based on test-exit alone: rejected; the limited probe does
  not establish production expressiveness.
- Adopt the full rust-vmm stack, or rewrite every protocol without an oracle: rejected. The
  leaf dependency decision is deferred to ADR 0008 and QEMU interoperability evidence.
- Treat loopback as cosim success or prebuild all adapters: rejected; one real probe gates
  further cosim investment.

## Consequences

DEVICE-CORE can proceed without IR, host or cosim code, but must preserve all existing bus
semantics and account for the not-yet-delivered C5 checkpoint dependency honestly. New device
work uses QEMU as an oracle and typed fail-closed contracts. Host/cosim work cannot delay the
canonical platform and cannot replace interpreter evidence. The microbenchmarks and probes
must be rerun when their corresponding implementation lands; estimates are revisited after
DEVICE-CORE rather than treated as committed cost or performance figures.
