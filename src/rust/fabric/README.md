# fabric — simulation-kernel contracts

`fabric` is a std-only crate (no host I/O, clocks, locks or dynamic plugin discovery) that
defines the contracts shared by the machine kernel, the concrete device models and the
external-transport leaf crates. Device models live in [devices](../devices/lib.rs); host and
external transports live in [vhost](../vhost/lib.rs) and [cosim-proto](../cosim-proto/lib.rs).

## Contracts

| Area | Types | Role |
|---|---|---|
| Device interface | `Device`, `FabricError`, `DmaRequest` | uniform MMIO window + edge interface (`read`/`write`/`irq_level`/`set_input_level`/`tick`/`take_effect`/`take_dma`/`complete_dma`) |
| Effects | `DeviceEffect` (from `platform-ir`) | shared effect result so native and lowered devices cannot drift |
| RAM | `RamStore`, `SparseRam`, `SharedRam`, `SharedBacking`, `RamRegion`, `RamError` | deterministic page-granular RAM; `Shared` is contiguous and page-aligned, `Sparse` allocates pages on demand |
| Byte backends | `BytePort`, `ByteBackend`, `VirtioBackend`, `VirtioDeviceInfo`, `VirtioQueue`, `CaptureHandle`, `BlobHandle`, `NullBackend`, `BlobBackend` | host-facing byte/queue ports behind a virtio frontend |
| Routing | `BackendPlan`, `BackendBinding`, `BackendSpec`, `RoutePlan`, `RouteSelector`, `RouteTarget`, `RouteTable`, `RouteError` | validated backend bindings and partial-passthrough route plans |

`FabricError` carries absolute address and access width/write so it maps one-to-one to
`hart::BusError`: `Unmapped { addr } → BusError::Unmapped(addr)` and
`BadAccess { addr, width, write } → BusError::BadAccess { addr, width, write }`.

## Boundaries

- `fabric` performs no host I/O and never holds paths or open files: CLI/config resolves host
  resources (for example a canonical virtio-blk image is validated and passed as bytes).
- `BackendSpec` is a closed enum: `Capture`, `Null`, `Blobs`, `CanonicalVirtioBlk`, `VhostUser`.
  Negotiation and validation fail closed (`RouteError`).
- `BackendPlan::validate` rejects duplicate or malformed selectors; `requires_shared_ram`
  reports whether the plan needs contiguous shared RAM.
- The machine crate owns address routing, board wiring, clock stepping, device registry
  discovery and combining IRQ lines with `mip`. See
  [board-machine.md](../../../docs/architecture/board-machine.md) and
  [core-system-runtime.md](../../../docs/architecture/core-system-runtime.md).

## Verification

```bash
cd src/rust && source ../../scripts/env.sh
cargo test -p fabric --release
cargo clippy -p fabric --all-targets -- -D warnings
cargo fmt -p fabric -- --check
```
