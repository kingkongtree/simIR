# 0008 — C6-HOSTACCEL: vhost-user leaf dependency strategy and shared-RAM seam

Status: implemented (C6-HOSTACCEL, 2026-12-22; accepted the same day after the dependency
probe; ADR 0007 governs the layer rules). Positioning per ADR 0007/plan R4: this is
**partial-passthrough mechanism verification with a real protocol, not a performance
claim** — the interpreter bottleneck is the CPU, disk I/O is not the bottleneck; canonical
interpreter evidence stays primary.

## Context

DEVICE-EXT delivered the typed `BackendSpec::VhostUser { socket }` and fail-closed cold
binding; `fabric::SharedRam` is a contiguous zero-filled GPA store whose doc comment already
reserves the allocation mechanism for host leaves. The ARCH probe proved QEMU 11.1.3 <->
qemu-storage-daemon 10.2.1 vhost-user-blk socket interoperability (slot 7, queue max 128,
2048 sectors; `evidence/log/c6-platform/vhost-user.json`, gitignored). Plan R5 forbids
pre-deciding "prefer rust-vmm": both candidates must be probed.

Dependency probe (2026-12-22, `vhost-dep-probe.txt`): `cargo add vhost --dry-run` against the
configured rsproxy-sparse index resolves **vhost v0.18.1** with a `vhost-user-frontend`
(master-side) feature; `vhost-user-backend` is daemon-side and not applicable. Neither vhost
nor vm-memory is vendored in `toolchain/cargo/registry`; adoption requires fetching and
pinning the transitive tree (vm-memory, libc, log, ...).

## Decision

**Candidate B: self-written vhost-user subset in a new `vhost` leaf crate, zero external
crate dependencies, libc symbols declared directly in `vhost::linux`.**

- Protocol subset is the probe-pinned D6 list: GET/SET_FEATURES, GET/SET_PROTOCOL_FEATURES,
  SET_MEM_TABLE (single region), SET_VRING_NUM/ADDR/BASE/KICK/CALL/ENABLE, GET/SET_CONFIG
  (read-only), GET_QUEUE_NUM, SET_OWNER, RESET; single split vring + kick/call eventfd;
  VERSION_1 + vendor features passthrough; negotiation failure fails closed. No multiqueue,
  indirect descriptors, event_idx, logging or migration. Message shapes are cross-checked
  against QEMU `hw/virtio/vhost-user.c` and rust-vmm vhost message definitions as
  **references, not dependencies**.
- `unsafe` is confined to `vhost::linux` (memfd_create/mmap/munmap/eventfd/sendmsg with
  SCM_RIGHTS/recvmsg/poll/close, direct `extern "C"` declarations) with invariant UTs; every
  other module is safe. Other hosts/architectures get typed `UnsupportedHost`; the real path
  is `cfg(all(target_os = "linux", target_arch = "x86_64"))`.
- **Shared-RAM seam (fabric stays zero-dependency and unsafe-free):** fabric adds a safe
  `SharedBacking` trait (`as_bytes`/`as_bytes_mut`/`clone_box`, `Debug`) and `SharedRam`
  stores `Box<dyn SharedBacking>` (heap `Vec` backing implements it inside fabric; manual
  Clone/PartialEq/Eq preserve the existing derives' semantics — clone is a byte snapshot,
  fd identity is not preserved and cloning is test-only). `vhost::linux` implements
  `SharedBacking` over a memfd mmap. Shared backing is enabled **only** when a VhostUser
  binding/route is present; contiguous GPA, zero-filled, one region, fd passed via
  SCM_RIGHTS in SET_MEM_TABLE (mmap_offset 0). Sparse/Shared/backed-Shared equivalence UTs
  pin identical byte semantics including bad accesses; ordinary RAM/fetch access stays a
  plain slice access — no syscall, no lock, no per-access ioctl (kernel rule §3).
- Kick = one non-blocking eventfd write on QueueNotify; completion = one non-blocking
  eventfd read per Memory tick refreshing InterruptStatus -> PLIC. Batch edges only.
- libvirt-first means consuming an operator-provided vhost-user-blk Unix socket (no XML
  parsing, no libvirt driver); e2e uses local qemu-storage-daemon with the same socket
  contract, ignored/background, skipped when the tool is missing.
- HOST-ACCEL gates apply: profile recorded, this ADR is the approved design, canonical vs
  host equivalence guest evidence, typed opt-in via `--backend` (no `SIMIR_*`), canonical
  fallback, interpreter canonical, no perf claim.

## Alternatives considered

- **Candidate A (rust-vmm vhost 0.18.1 vhost-user-frontend + vm-memory):** available and
  maintained, but rejected for this milestone: (1) the transitive tree is not vendored and
  offline reproducibility would require pinning/vendoring it plus feature isolation
  (vhost-kern/net/vdpa/vsock/backend off); (2) vm-memory's GuestMemoryMmap would either
  replace our RamStore semantics or need a bridge — a second RAM semantics path violates the
  equivalence rule, and the Sparse/Shared contract is already pinned by DEVICE-CORE UTs;
  (3) unsafe lives inside the dependency, enlarging the audit surface against the
  concentrated-unsafe rule; (4) the probe-pinned subset (~15 messages, single split vring)
  is small and stable since virtio 1.0, so the reinvention cost is bounded while the binding
  cost is not (§15 three-paths evaluation).
- Kernel vhost ioctls / vhost-vdpa: out of scope (plan non-goals); different mechanism.
- Stub-only mechanism verification (R4 downgrade): kept as the canonical fallback, but the real
  qsd socket probe already succeeded in ARCH, so the real protocol path is deliverable and
  is the stronger mechanism evidence; stub equivalence remains a gate, not a replacement.

## Consequences

`vhost` is a leaf depending on fabric (contracts) only; machine/simctl integrate it through
the existing typed backend seam, and adding it changes no default board/guest/DTB/Linux
behaviour. The fabric `SharedBacking` seam is a contract addition, not a semantics change;
all existing RamStore UTs must stay green. Revisit candidate A if the subset grows
(multiqueue/indirect/event_idx/migration/postcopy) or if protocol defects appear that
upstream maintenance would fix cheaper than self-maintenance; any revisit requires a
vendored pinned tree plus a master-side/RamStore compatibility probe first. Evidence
(socket traces, syscall/batch counters, equivalence runs) lives in gitignored
`evidence/log/c6-platform/` and `evidence/log/c6-hostaccel/`; none of it is a release or
performance gate.

## Implementation outcome (2026-12-22)

- Delivered as decided: `vhost` leaf (proto/transport/master/linux/loopback/unsupported),
  fabric `SharedBacking` + `RamStore::shared_with_backing`, devices `VirtioMmio` Host data
  plane with batched `HostEvents`, machine `HostPlan`/`with_host_plan`/`with_hosts` with
  fail-closed validation and per-tick call-eventfd polling, simctl `host_setup` real socket
  wiring behind `--backend ...=vhost-user-blk:<socket>` (typed exit 2 on unsupported hosts
  or any connection/geometry failure; no `SIMIR_*` switches).
- One wire-format correction was required and is now probe-pinned: the GET_CONFIG request
  must carry the full window (12-byte offset/size/flags prefix + `size` region bytes,
  hdr.size = 12 + size) because libvhost-user echoes hdr.size as the reply length; the
  prefix-only request produced a truncated reply against real qsd 10.2.1
  (`evidence/log/c6-hostaccel/config_window_probe.py` + `cfg-probe.json`). The scripted
  master UTs did not catch this because they model the reply, not the echo rule.
- Equivalence evidence: machine UTs pin loopback-host vs canonical-blk byte parity over the
  full IN/OUT/IN + reset sequence (registers/rings/data/ISR/PLIC claim) and sparse vs
  heap-shared vs memfd-backed RAM byte equivalence; the ignored simctl e2e
  (`vhost_user_qsd.rs`) runs the platform virtio_blk guest against a real
  qemu-storage-daemon 10.2.1 socket (guest PASS, steps=7474 traps=3, OUT sector verified in
  the image; `evidence/log/c6-hostaccel/vhost-qsd-e2e.log`). Default boards/guests/DTB/
  Linux behaviour are unchanged; no performance claim is made.