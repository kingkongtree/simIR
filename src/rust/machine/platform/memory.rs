// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Sparse physical RAM plus fabric devices for the machine.
//!
//! RAM regions and device specs come from a validated BoardSpec; the hart/ISA layers never
//! hardcode QEMU-virt addresses. MMIO routes to fabric models (ACLINT, PLIC,
//! UART8250, Goldfish RTC, sifive_test/syscon), samples per-hart IRQ lines into
//! hart::IrqLines, advances the deterministic platform clock once per machine step, tracks
//! per-hart LR reservations for cross-hart invalidation, and keeps whole-range checks precise.
//!
//! Time policy: the machine advances the 10 MHz ACLINT/RTC clock by clock_ticks ticks
//! (default 1 = 100 ns) per step attempt. No host clock or environment is consulted. Boot
//! callers may choose a larger fixed ticks-per-step budget; the value is data on Memory.

use devices::{
    BuildCtx, DeviceKind, DeviceSpec, DeviceStateError, IommuHost, NativeDevice, PcieHost,
    build_native_with_backend, build_native_with_host,
};
use devir::{LoweredDevice, lower_device};
use fabric::{
    BackendPlan, Device, DmaRequest, FabricError, MAX_HARTS, RamError, RamRegion, RamStore,
    RouteSelector, RouteTable, RouteTarget, SharedBacking, VirtioBackend,
};
use hart::{Bus, BusError, IrqLines, State};
use ir::event::{EventSink, MemoryAttrs};
use platform_ir::DeviceIr;

use super::accel;
use crate::board::{BoardError, BoardSpec, MemRegion, PAGE_SIZE};
use crate::checkpoint::{CheckpointError, Reader};
use crate::host::HostPlan;

/// Explicit cold-construction choice for the exploratory test-exit frontend.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TestExitFrontend {
    #[default]
    Native,
    Ir(DeviceIr),
}

/// Frontend choices are construction data; no schema or selector survives into execution.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FrontendPlan {
    pub test_exit: TestExitFrontend,
}

// NativeDevice intentionally keeps the bounded PLIC inline. The IR alternative is equally
// statically dispatched and is selected only during cold construction.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum DeviceModel {
    Native(NativeDevice),
    Ir(LoweredDevice),
}

impl DeviceModel {
    fn hart_irqs(&self, hart: usize) -> (bool, bool, bool, bool) {
        match self {
            Self::Native(device) => device.hart_irqs(hart),
            Self::Ir(_) => (false, false, false, false),
        }
    }

    fn guest_lines(&self, hart: usize) -> u64 {
        match self {
            Self::Native(device) => device.guest_lines(hart),
            Self::Ir(_) => 0,
        }
    }

    fn test_exit(&self) -> Option<u32> {
        match self {
            Self::Native(device) => device.test_exit(),
            Self::Ir(device) => device
                .effect()
                .map(|fabric::DeviceEffect::TestExit(value)| value),
        }
    }

    fn clear_test_exit(&mut self) {
        match self {
            Self::Native(device) => device.clear_test_exit(),
            Self::Ir(device) => device.clear_effect(),
        }
    }

    fn uart_output(&self) -> Option<&[u8]> {
        match self {
            Self::Native(device) => device.uart_output(),
            Self::Ir(_) => None,
        }
    }

    #[inline]
    fn uart_output_len(&self) -> Option<usize> {
        match self {
            Self::Native(device) => device.uart_output_len(),
            Self::Ir(_) => None,
        }
    }

    fn take_uart_output(&mut self) -> Option<Vec<u8>> {
        match self {
            Self::Native(device) => device.take_uart_output(),
            Self::Ir(_) => None,
        }
    }

    fn push_uart_input(&mut self, bytes: &[u8]) -> bool {
        match self {
            Self::Native(device) => device.push_uart_input(bytes),
            Self::Ir(_) => false,
        }
    }

    #[inline]
    fn next_clock_deadline_ticks(&self) -> Option<u64> {
        match self {
            Self::Native(device) => device.next_clock_deadline_ticks(),
            Self::Ir(_) => None,
        }
    }

    #[inline]
    fn tick_irq_changed(&mut self, ticks: u64) -> bool {
        match self {
            Self::Native(device) => device.tick_irq_changed(ticks),
            Self::Ir(device) => {
                device.tick(ticks);
                false
            }
        }
    }

    fn mtime(&self) -> Option<u64> {
        match self {
            Self::Native(device) => device.mtime(),
            Self::Ir(_) => None,
        }
    }

    /// Side-effect-free debugger peek. Native inspection-safe devices forward to their own
    /// `peek`; IR-lowered frontends have no non-mutating view and fail closed.
    fn peek(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        match self {
            Self::Native(device) => device.peek(offset, width),
            Self::Ir(device) => Err(FabricError::BadAccess {
                addr: device.base().saturating_add(offset),
                width,
                write: false,
            }),
        }
    }
}

impl Device for DeviceModel {
    fn base(&self) -> u64 {
        match self {
            Self::Native(device) => device.base(),
            Self::Ir(device) => device.base(),
        }
    }

    fn size(&self) -> u64 {
        match self {
            Self::Native(device) => device.size(),
            Self::Ir(device) => device.size(),
        }
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        match self {
            Self::Native(device) => device.read(offset, width),
            Self::Ir(device) => device.read(offset, width),
        }
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        match self {
            Self::Native(device) => device.write(offset, width, value),
            Self::Ir(device) => device.write(offset, width, value),
        }
    }

    fn irq_level(&self) -> Option<bool> {
        match self {
            Self::Native(device) => device.irq_level(),
            Self::Ir(device) => device.irq_level(),
        }
    }

    fn set_input_level(&mut self, source: u32, level: bool) -> bool {
        match self {
            Self::Native(device) => device.set_input_level(source, level),
            Self::Ir(device) => device.set_input_level(source, level),
        }
    }

    fn tick(&mut self, ticks: u64) {
        match self {
            Self::Native(device) => device.tick(ticks),
            Self::Ir(device) => device.tick(ticks),
        }
    }

    fn take_effect(&mut self) -> Option<fabric::DeviceEffect> {
        match self {
            Self::Native(device) => device.take_effect(),
            Self::Ir(device) => device.take_effect(),
        }
    }

    fn take_dma(&mut self) -> Option<DmaRequest> {
        match self {
            Self::Native(device) => device.take_dma(),
            Self::Ir(_) => None,
        }
    }

    fn complete_dma(&mut self, request: DmaRequest, data: Vec<u8>) -> Result<(), FabricError> {
        match self {
            Self::Native(device) => device.complete_dma(request, data),
            Self::Ir(device) => device.complete_dma(request, data),
        }
    }
}

/// Precomputed window and static model; no compatible strings are consulted per access.
struct DeviceSlot {
    base: u64,
    end: u64,
    path: String,
    spec: DeviceSpec,
    device: DeviceModel,
}

/// One host data-plane backend paired with its virtio frontend slot (ADR 0008). Empty on
/// canonical boards, so the pump/poll passes cost nothing there.
struct HostSlot {
    device: usize,
    backend: Box<dyn VirtioBackend>,
}

#[derive(Debug, Clone, Copy)]
struct IrqRoute {
    device: usize,
    source: u32,
    level: bool,
}

/// Execution-kernel counters used by bounded-work tests. These are observations, not timing
/// thresholds or performance gates.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct KernelStats {
    pub clock_ticks: u64,
    pub device_ticks: u64,
    pub plic_input_writes: u64,
}

/// Page granularity of the translation-cache watch set (Sv39/48/57 all use 4 KiB PTE pages).
const TLB_PAGE_SHIFT: u64 = 12;
/// A single store wider than this many pages bumps the epoch unconditionally instead of
/// scanning every page it touches; conservative, and it bounds the per-store work.
const TLB_WATCH_SPAN: u64 = 64;

/// Sparse page-backed RAM plus the board's statically lowered devices.
/// Deterministic accelerator domain slot (ADR 0036); separate from ordinary device
/// slots so accelerator MMIO/TCM never changes the frozen DTB or device ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AccelSlot {
    base: u64,
    end: u64,
    device: ::accel::NpuDevice,
}

/// Deterministic GPU SIMT domain slot (ADR 0039); separate from ordinary device slots so
/// SIMT MMIO/shared memory never changes the frozen DTB or device ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SimtSlot {
    base: u64,
    end: u64,
    device: ::simt::SimtDevice,
}

pub struct Memory {
    ram: Vec<MemRegion>,
    store: RamStore,
    slots: Vec<DeviceSlot>,
    accel: Option<AccelSlot>,
    simt: Option<SimtSlot>,
    /// Optional PCIe root complex/endpoint (ADR 0053); empty on frozen boards.
    pcie: Option<PcieHost>,
    /// Optional platform RISC-V IOMMU (ADR 0054); empty on frozen boards.
    iommu: Option<IommuHost>,
    routes: RouteTable,
    /// Slot indices of DMA-capable frontends (fw_cfg, virtio-mmio); empty on basic boards,
    /// so the pump costs nothing there.
    dma_devices: Vec<usize>,
    /// Slot indices of the devices advanced by the platform clock (ACLINT, goldfish RTC),
    /// in slot order; avoids scanning every slot on each tick.
    clocked_devices: Vec<usize>,
    /// Slot index of the test-exit device, if any; avoids scanning every slot per step.
    test_exit_device: Option<usize>,
    /// Slot index of the goldfish RTC clocked device, if any.
    rtc: Option<usize>,
    /// Cached "recognized guest exit word currently latched" flag for the block loop.
    test_exit_ready: bool,
    /// Host-backed virtio frontends; empty unless a HostPlan was explicitly injected.
    hosts: Vec<HostSlot>,
    irq_routes: Vec<IrqRoute>,
    aclint: Option<usize>,
    plic: Option<usize>,
    uart: Option<usize>,
    imsic_m: Option<usize>,
    imsic_s: Option<usize>,
    aplic_m: Option<usize>,
    aplic_s: Option<usize>,
    /// Optional L2 derived RAM page cache; `None` on the L1 default path.
    ram_cache: Option<accel::RamPageCache>,
    /// Baked-in deterministic per-hart interrupt-line cache (always installed; the
    /// `IRQ_CACHE` leaf is a visibility knob, not a requirement for correctness).
    irq_cache: accel::IrqCache,
    /// True when no device window overlaps RAM, so RAM-first fetch/read/write ordering is
    /// exactly equivalent to device-first probing. Computed once at construction.
    ram_first: bool,
    /// True when a bounded DMA pump hit its transfer cap and left deferred work for the
    /// next tick. Boards without pending work skip the per-step DMA scan entirely.
    dma_deferred: bool,
    /// Bitmask of harts holding a live LR reservation; skips the overlap scan when empty.
    reservations_active: u64,
    /// Selected host acceleration tier (host configuration, not checkpointed).
    perf_tier: crate::PerfTier,
    /// Enabled acceleration leaves (host configuration, not checkpointed).
    leaves: crate::AccelLeaves,
    /// True only when the `DIRECT_MEMORY` leaf is enabled and the backing store is shared
    /// contiguous RAM, so sparse boards pay no shared-slice probe on every RAM access.
    direct_memory: bool,
    /// Cached ACLINT `mtime`, advanced by [`Memory::tick`] and refreshed on guest writes and
    /// checkpoint restore.
    time: u64,
    clock_ticks: u64,
    /// Raw ticks elapsed since the clocked devices were last advanced (lazy timer path).
    clocked_pending_ticks: u64,
    /// Raw ticks until the earliest possible clocked interrupt transition; `u64::MAX` none.
    clocked_deadline_ticks: u64,
    harts: usize,
    stats: KernelStats,
    /// Per-hart LR reservation `(physical address, width)`; writes to an overlapping range
    /// clear any matching slot.
    reservations: [Option<(u64, u32)>; MAX_HARTS],
    /// Sorted set of page numbers a hart's translation cache read a PTE from. A store to any
    /// of them bumps `tlb_epoch`, which is what keeps the cache architecturally invisible
    /// even when software rewrites a page table without executing a fence.
    tlb_watch: Vec<u64>,
    /// Low-bit Bloom filter of `tlb_watch` pages for a one-test store fast path.
    tlb_watch_bloom: u64,
    /// Translation-cache generation; a hart reuses a cached leaf only while it matches.
    tlb_epoch: u64,
    /// Sorted set of physical code pages a hart's instruction cache depends on; a store to
    /// any of them bumps `code_epoch` so cached decoded instructions stay SMC-exact.
    code_watch: Vec<u64>,
    /// Low-bit Bloom filter of `code_watch` pages.
    code_watch_bloom: u64,
    /// Code-write generation; monotonic, cleared nowhere.
    code_epoch: u64,
    /// Set when a guest write touches the console UART so the block loop yields to the
    /// outer marker-scanning loop at the exact step output can grow.
    uart_event: bool,
    /// Set while the translator itself writes a PTE (hardware A/D update) so that store does
    /// not invalidate the cache that produced it.
    tlb_suppress: bool,
}

/// Decoded checkpoint memory state that passed every cross-check; nothing in the live
/// `Memory` changes until [`Memory::apply_checkpoint_restore`].
pub(crate) struct PreparedMemory {
    store: RamStore,
    devices: Vec<NativeDevice>,
    accel: Option<::accel::NpuDevice>,
    simt: Option<::simt::SimtDevice>,
    pcie: Option<PcieHost>,
    iommu: Option<IommuHost>,
    clock_ticks: u64,
    stats: KernelStats,
    reservations: [Option<(u64, u32)>; MAX_HARTS],
}

impl std::fmt::Debug for Memory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Memory")
            .field("ram", &self.ram)
            .field(
                "devices",
                &self.slots.iter().map(|slot| slot.spec).collect::<Vec<_>>(),
            )
            .field("allocated_pages", &self.store.allocated_pages())
            .field("host_backends", &self.hosts.len())
            .field("accel", &self.accel.is_some())
            .field("simt", &self.simt.is_some())
            .field("test_exit", &self.test_exit())
            .field("clock_ticks", &self.clock_ticks)
            .field("harts", &self.harts)
            .finish()
    }
}

fn selector_device_index(board: &BoardSpec, selector: &RouteSelector) -> Option<usize> {
    match selector {
        RouteSelector::NodePath(path) => board
            .device_paths
            .iter()
            .position(|candidate| candidate == path)
            .filter(|&index| index < board.devices.len()),
        RouteSelector::Alias(alias)
            if alias == "uart8250" || alias == "serial0" && board.console_path.is_some() =>
        {
            board
                .devices
                .iter()
                .position(|device| device.device_kind() == DeviceKind::Uart8250)
        }
        _ => None,
    }
}

fn validate_backend_bindings(
    board: &BoardSpec,
    plan: &BackendPlan,
    hosts: &HostPlan,
) -> Result<(), BoardError> {
    for route in &plan.routes {
        match &route.target {
            RouteTarget::Local => {}
            RouteTarget::External { endpoint } if endpoint == "stub" => {}
            _ => return Err(fabric::RouteError::UnsupportedRoute.into()),
        }
    }
    for binding in &plan.bindings {
        let Some(device) = selector_device_index(board, &binding.selector)
            .and_then(|index| board.devices.get(index))
        else {
            return Err(
                fabric::RouteError::UnmatchedSelector(format!("{:?}", binding.selector)).into(),
            );
        };
        match device.device_kind() {
            DeviceKind::Uart8250 => match binding.spec {
                fabric::BackendSpec::Capture | fabric::BackendSpec::Null => {}
                fabric::BackendSpec::Blobs(_) => {
                    return Err(fabric::RouteError::UnsupportedBackend("blobs").into());
                }
                fabric::BackendSpec::CanonicalVirtioBlk { .. } => {
                    return Err(fabric::RouteError::UnsupportedBackend("canonical-blk").into());
                }
                fabric::BackendSpec::VhostUser { .. } => {
                    return Err(fabric::RouteError::UnsupportedBackend("vhost-user").into());
                }
            },
            DeviceKind::VirtioMmio => match binding.spec {
                fabric::BackendSpec::CanonicalVirtioBlk { .. } => {}
                fabric::BackendSpec::VhostUser { .. } => {
                    // A vhost-user binding is only a typed opt-in label; the live backend
                    // must be injected through the HostPlan with the same selector.
                    let matched = hosts
                        .bindings
                        .iter()
                        .filter(|host| host.selector == binding.selector)
                        .count();
                    if matched == 0 {
                        return Err(fabric::RouteError::UnsupportedBackend(
                            "vhost-user without host backend",
                        )
                        .into());
                    }
                    if matched > 1 {
                        return Err(fabric::RouteError::UnsupportedBackend(
                            "duplicate host backend",
                        )
                        .into());
                    }
                }
                _ => {
                    return Err(fabric::RouteError::UnsupportedBackend(
                        "virtio-mmio requires a canonical-blk image",
                    )
                    .into());
                }
            },
            _ => {
                return Err(fabric::RouteError::UnsupportedBackend(
                    "selected frontend is not a byte stream",
                )
                .into());
            }
        }
    }
    for host in &hosts.bindings {
        let matched = plan.bindings.iter().any(|binding| {
            binding.selector == host.selector
                && matches!(binding.spec, fabric::BackendSpec::VhostUser { .. })
        });
        if !matched {
            return Err(
                fabric::RouteError::UnmatchedSelector(format!("{:?}", host.selector)).into(),
            );
        }
    }
    Ok(())
}

impl Memory {
    /// Validate and lower the complete board once. Execution only sees sorted windows,
    /// native enum handlers and resolved IRQ indices. The default remains sparse RAM and a
    /// bounded capture console.
    pub fn new(board: &BoardSpec) -> Result<Self, BoardError> {
        Self::with_backends(board, &BackendPlan::default())
    }

    /// Bind optional backends and RAM representation during cold construction. No selector or
    /// backend lookup is retained on the execution path.
    pub fn with_backends(board: &BoardSpec, backends: &BackendPlan) -> Result<Self, BoardError> {
        Self::with_frontends(board, backends, &FrontendPlan::default())
    }

    /// Lower an explicitly selected frontend plan. The default plan is entirely native.
    pub fn with_frontends(
        board: &BoardSpec,
        backends: &BackendPlan,
        frontends: &FrontendPlan,
    ) -> Result<Self, BoardError> {
        Self::with_host_plan(board, backends, frontends, HostPlan::default(), None)
    }

    /// Lower a frontend plan with explicit host data-plane backends and an optional shared
    /// RAM backing (ADR 0008). `hosts` must pair one-to-one with the plan's `VhostUser`
    /// bindings; `backing` is only accepted when such a binding exists. Selectors resolve
    /// once here; execution keeps sorted slot indices only.
    pub fn with_host_plan(
        board: &BoardSpec,
        backends: &BackendPlan,
        frontends: &FrontendPlan,
        hosts: HostPlan,
        backing: Option<Box<dyn SharedBacking>>,
    ) -> Result<Self, BoardError> {
        board.validate()?;
        backends.validate()?;
        validate_backend_bindings(board, backends, &hosts)?;
        if backing.is_some() && !backends.requires_shared_ram() {
            return Err(fabric::RouteError::UnsupportedBackend(
                "shared backing requires a vhost-user binding",
            )
            .into());
        }
        let routes = RouteTable::new(backends.routes.clone())?;
        let harts = board.harts as usize;
        let ctx = BuildCtx {
            harts,
            timebase_hz: board.timebase_hz,
        };
        // Resolve host backends to board device indices before lowering; validated above.
        let mut host_backends: Vec<Option<Box<dyn VirtioBackend>>> =
            board.devices.iter().map(|_| None).collect();
        for binding in hosts.bindings {
            let index = selector_device_index(board, &binding.selector).ok_or_else(|| {
                fabric::RouteError::UnmatchedSelector(format!("{:?}", binding.selector))
            })?;
            host_backends[index] = Some(binding.backend);
        }
        let mut pending_hosts: Vec<(usize, Box<dyn VirtioBackend>)> = Vec::new();
        let mut slots: Vec<DeviceSlot> = board
            .devices
            .iter()
            .enumerate()
            .map(|(index, spec)| {
                let path = board.device_paths.get(index).map_or("", String::as_str);
                let aliases: &[&str] = if spec.device_kind() == DeviceKind::Uart8250 {
                    &["serial0", "uart8250"]
                } else {
                    &[]
                };
                let device = match (&frontends.test_exit, spec) {
                    (TestExitFrontend::Ir(ir), DeviceSpec::TestExit { base, size }) => {
                        DeviceModel::Ir(lower_device(ir, *base, *size)?)
                    }
                    _ => match host_backends[index].take() {
                        Some(backend) => {
                            // Cold snapshot only: the live backend stays in the host slot.
                            let info = backend.info();
                            pending_hosts.push((index, backend));
                            DeviceModel::Native(build_native_with_host(spec, info)?)
                        }
                        None => DeviceModel::Native(build_native_with_backend(
                            spec, ctx, path, aliases, backends,
                        )?),
                    },
                };
                let (base, end) = spec.range();
                Ok(DeviceSlot {
                    base,
                    end,
                    path: path.to_string(),
                    spec: *spec,
                    device,
                })
            })
            .collect::<Result<Vec<_>, BoardError>>()?;
        // Slots still sit at their board indices here; capture bases before sorting.
        let mut pending_hosts: Vec<(u64, Box<dyn VirtioBackend>)> = pending_hosts
            .into_iter()
            .map(|(index, backend)| (slots[index].base, backend))
            .collect();
        slots.sort_by_key(|slot| slot.base);
        let mut host_slots = Vec::new();
        for (device, slot) in slots.iter().enumerate() {
            if let Some(pos) = pending_hosts
                .iter()
                .position(|(base, _)| *base == slot.base)
            {
                let (_, backend) = pending_hosts.remove(pos);
                host_slots.push(HostSlot { device, backend });
            }
        }
        let index_of = |kind| {
            slots
                .iter()
                .position(|slot| slot.spec.device_kind() == kind)
        };
        let aclint = index_of(DeviceKind::Aclint);
        let plic = index_of(DeviceKind::Plic);
        let uart = index_of(DeviceKind::Uart8250);
        let test_exit_device = index_of(DeviceKind::TestExit);
        let clocked_devices = slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| {
                matches!(
                    slot.spec.device_kind(),
                    DeviceKind::Aclint | DeviceKind::GoldfishRtc
                )
            })
            .map(|(index, _)| index)
            .collect();
        let rtc = index_of(DeviceKind::GoldfishRtc);
        let imsic_m = slots
            .iter()
            .position(|slot| matches!(slot.spec, DeviceSpec::Imsic { mmode: true, .. }));
        let imsic_s = slots
            .iter()
            .position(|slot| matches!(slot.spec, DeviceSpec::Imsic { mmode: false, .. }));
        let aplic_m = slots
            .iter()
            .position(|slot| matches!(slot.spec, DeviceSpec::Aplic { mmode: true, .. }));
        let aplic_s = slots
            .iter()
            .position(|slot| matches!(slot.spec, DeviceSpec::Aplic { mmode: false, .. }));
        let irq_routes = board
            .irq_wires
            .iter()
            .filter_map(|wire| {
                slots
                    .iter()
                    .position(|slot| {
                        slot.spec.device_kind() == wire.device && slot.base == wire.base
                    })
                    .map(|device| IrqRoute {
                        device,
                        source: wire.source,
                        level: false,
                    })
            })
            .collect();
        let dma_devices = slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| {
                matches!(
                    slot.spec.device_kind(),
                    DeviceKind::FwCfg | DeviceKind::VirtioMmio
                )
            })
            .map(|(index, _)| index)
            .collect();
        let store = if backends.requires_shared_ram() {
            if board.ram.len() != 1 {
                return Err(BoardError::SharedRamTopology);
            }
            let region = board.ram[0];
            match backing {
                Some(backing) => RamStore::shared_with_backing(region.base, region.size, backing)?,
                None => RamStore::shared(region.base, region.size)?,
            }
        } else {
            RamStore::sparse(
                board
                    .ram
                    .iter()
                    .map(|region| RamRegion::new(region.base, region.size))
                    .collect(),
            )
        };
        let accel = match board.accel {
            Some(spec) => {
                let device = ::accel::NpuDevice::new(spec.base, spec.size, spec.tcm_bytes)
                    .map_err(|_| BoardError::InvalidDeviceGeometry {
                        index: board.devices.len(),
                        detail: "accelerator geometry rejected by device model",
                    })?;
                Some(AccelSlot {
                    base: spec.base,
                    end: spec.base + spec.size,
                    device,
                })
            }
            None => None,
        };
        let simt = match board.simt {
            Some(spec) => {
                let device = ::simt::SimtDevice::new(spec.base, spec.size, spec.shared_bytes)
                    .map_err(|_| BoardError::InvalidDeviceGeometry {
                        index: board.devices.len(),
                        detail: "SIMT geometry rejected by device model",
                    })?;
                Some(SimtSlot {
                    base: spec.base,
                    end: spec.base + spec.size,
                    device,
                })
            }
            None => None,
        };
        let pcie = board.pcie.map(|spec| {
            if board.iommu.is_some() {
                PcieHost::with_dma_endpoint(spec)
            } else {
                PcieHost::new(spec)
            }
        });
        let iommu = board.iommu.map(IommuHost::new);
        let mut mem = Self {
            ram: board.ram.clone(),
            store,
            slots,
            accel,
            simt,
            pcie,
            iommu,
            routes,
            dma_devices,
            clocked_devices,
            test_exit_device,
            rtc,
            test_exit_ready: false,
            hosts: host_slots,
            irq_routes,
            aclint,
            plic,
            uart,
            imsic_m,
            imsic_s,
            aplic_m,
            aplic_s,
            ram_cache: None,
            irq_cache: accel::IrqCache::new(),
            ram_first: true,
            dma_deferred: false,
            reservations_active: 0,
            perf_tier: crate::PerfTier::Default,
            leaves: crate::AccelLeaves::NONE,
            direct_memory: false,
            time: 0,
            clock_ticks: 1,
            clocked_pending_ticks: 0,
            clocked_deadline_ticks: u64::MAX,
            harts,
            stats: KernelStats::default(),
            reservations: [None; MAX_HARTS],
            tlb_watch: Vec::new(),
            tlb_watch_bloom: 0,
            tlb_epoch: 0,
            code_watch: Vec::new(),
            code_watch_bloom: 0,
            code_epoch: 0,
            uart_event: false,
            tlb_suppress: false,
        };
        mem.ram_first = !board
            .ram
            .iter()
            .any(|region| mem.devices_overlap(region.base, region.end().unwrap_or(u64::MAX)));
        mem.refresh_clocked_deadline();
        mem.sync_plic();
        Ok(mem)
    }

    /// Parse and lower an external DTB with default sparse RAM and captured console output.
    pub fn from_dtb(bytes: &[u8]) -> Result<Self, crate::fdt::FdtError> {
        Self::from_dtb_with_backends(bytes, &BackendPlan::default())
    }

    /// Parse an external DTB and bind explicit backends through the same cold lowering path.
    pub fn from_dtb_with_backends(
        bytes: &[u8],
        backends: &BackendPlan,
    ) -> Result<Self, crate::fdt::FdtError> {
        let board = crate::fdt::board_from_dtb(bytes)?;
        Ok(Self::with_backends(&board, backends)?)
    }

    /// Last test-exit value written by the guest, if any.
    pub fn test_exit(&self) -> Option<u32> {
        self.test_exit_device
            .and_then(|index| self.slots[index].device.test_exit())
    }

    /// Number of harts configured on the board (1..=8).
    pub fn harts(&self) -> usize {
        self.harts
    }

    pub fn clear_test_exit(&mut self) {
        if let Some(index) = self.test_exit_device {
            self.slots[index].device.clear_test_exit();
        }
        self.test_exit_ready = false;
    }

    /// Select the legacy acceleration tier; sugar over [`Memory::set_accel_leaves`].
    pub fn set_perf_tier(&mut self, tier: crate::PerfTier) {
        self.set_accel_leaves(tier.leaves());
        self.perf_tier = tier;
    }

    /// Enable an explicit leaf set (ADR 0040). `RAM_PAGE_CACHE`/`IRQ_CACHE` install the
    /// verified derived caches; `DIRECT_MEMORY` enables the shared-RAM direct path;
    /// `HOST_SIMD` enables runtime-probed host-SIMD device kernels.
    pub fn set_accel_leaves(&mut self, leaves: crate::AccelLeaves) {
        self.leaves = leaves;
        self.direct_memory =
            self.store.is_shared() && leaves.contains(crate::AccelLeaves::DIRECT_MEMORY);
        self.perf_tier = if leaves.contains(crate::AccelLeaves::WFI_IDLE)
            || leaves.contains(crate::AccelLeaves::PARALLEL_BATCH)
        {
            crate::PerfTier::Fast
        } else if leaves.is_empty() {
            crate::PerfTier::Default
        } else {
            crate::PerfTier::Semantic
        };
        self.ram_cache = if leaves.contains(crate::AccelLeaves::RAM_PAGE_CACHE) {
            Some(accel::RamPageCache::default())
        } else {
            None
        };
        self.irq_cache.invalidate();
        if let Some(slot) = &mut self.accel {
            slot.device
                .set_simd_enabled(leaves.contains(crate::AccelLeaves::HOST_SIMD));
        }
    }

    #[inline]
    pub fn accel_leaves(&self) -> crate::AccelLeaves {
        self.leaves
    }

    #[inline]
    pub fn perf_tier(&self) -> crate::PerfTier {
        self.perf_tier
    }

    fn invalidate_ram_cache(&mut self) {
        if let Some(cache) = &mut self.ram_cache {
            cache.invalidate();
        }
    }

    #[inline]
    fn invalidate_irq_cache(&self) {
        self.irq_cache.invalidate();
    }

    /// Board RAM regions (useful for tests/diagnostics).
    pub fn ram_regions(&self) -> &[MemRegion] {
        &self.ram
    }

    pub fn ram_is_shared(&self) -> bool {
        self.store.is_shared()
    }

    /// Deterministic clock advance per step attempt (10 MHz ticks; default 1 = 100 ns).
    pub fn clock_ticks(&self) -> u64 {
        self.clock_ticks
    }

    /// Set the deterministic clock ticks advanced per step; 0 freezes time (tests).
    pub fn set_clock_ticks(&mut self, ticks: u64) {
        self.clock_ticks = ticks;
    }

    /// Captured UART serial output bytes.
    pub fn uart_output(&self) -> &[u8] {
        self.uart
            .and_then(|index| self.slots[index].device.uart_output())
            .unwrap_or(&[])
    }

    /// Captured UART output length; cheap growth gate for per-step console scanning.
    #[inline]
    pub fn uart_output_len(&self) -> usize {
        self.uart
            .and_then(|index| self.slots[index].device.uart_output_len())
            .unwrap_or(0)
    }

    /// Take and clear captured UART output (CLI streaming/tests).
    pub fn take_uart_output(&mut self) -> Vec<u8> {
        self.uart
            .and_then(|index| self.slots[index].device.take_uart_output())
            .unwrap_or_default()
    }

    /// Push host-provided serial input into the console UART's RX FIFO (CLI --serial-in).
    /// Boards without a UART silently drop the bytes.
    pub fn push_uart_input(&mut self, bytes: &[u8]) {
        if let Some(index) = self.uart {
            self.slots[index].device.push_uart_input(bytes);
            self.sync_plic();
            self.invalidate_irq_cache();
        }
    }

    pub fn kernel_stats(&self) -> KernelStats {
        self.stats
    }

    /// Advance the platform clock (ACLINT mtime + RTC) and refresh PLIC gateways. Called by
    /// Machine once per step attempt before the hart executes; unit tests may call it
    /// directly to drive timers.
    pub fn tick(&mut self) {
        self.tick_dispatches_observed(1, None);
    }

    /// Tick once while forwarding accelerator-domain observation events to `sink`.
    pub fn tick_observed(&mut self, sink: Option<&mut dyn EventSink>) {
        self.tick_dispatches_observed(1, sink);
    }

    /// Raw ticks until the earliest clocked interrupt deadline can change, or `None` when
    /// no clocked event is pending.
    #[inline]
    pub fn raw_ticks_until_clock_event(&self) -> Option<u64> {
        if self.clocked_deadline_ticks == u64::MAX {
            None
        } else {
            Some(
                self.clocked_deadline_ticks
                    .saturating_sub(self.clocked_pending_ticks),
            )
        }
    }

    /// True when no host/accelerator source can wake an idle hart asynchronously, so a
    /// relaxed idle fast-forward may jump directly to the next clocked/timer deadline.
    #[inline]
    pub fn idle_batch_safe(&self) -> bool {
        self.hosts.is_empty() && self.accel.is_none() && self.simt.is_none() && !self.dma_deferred
    }

    /// Advance the platform clock by `dispatches` normal step ticks in one batched call.
    ///
    /// Equivalent to calling [`Memory::tick`] `dispatches` times for device clock math and
    /// IRQ-level changes, except that host completion polling, DMA pumping, PLIC sync and
    /// device IRQ-change detection happen once per batch. L1/L2 call it with 1; the L3
    /// idle fast-forward leaf uses larger batches under its relaxed timing contract.
    pub fn tick_dispatches(&mut self, dispatches: u64) {
        self.tick_dispatches_observed(dispatches, None);
    }

    #[inline]
    fn tick_dispatches_observed(&mut self, dispatches: u64, mut sink: Option<&mut dyn EventSink>) {
        if sink.is_none()
            && dispatches == 1
            && self.hosts.is_empty()
            && self.accel.is_none()
            && self.simt.is_none()
            && !self.dma_deferred
        {
            if self.clock_ticks != 0 && self.tick_one_common() {
                self.invalidate_irq_cache();
                self.sync_plic();
            }
            return;
        }
        // Any deferred clocked ticks must be materialized before generic host/accelerator/
        // multi-dispatch work samples device state.
        if self.clocked_pending_ticks != 0 && self.flush_clocked_ticks() {
            self.invalidate_irq_cache();
            self.sync_plic();
        }
        // Host completions are sampled once per step attempt, even when the platform clock
        // is frozen; boards without host bindings skip this entirely (no syscalls).
        if !self.hosts.is_empty() {
            let changed = self.poll_hosts();
            if changed {
                self.sync_plic();
                self.invalidate_irq_cache();
            }
        }
        if dispatches == 0 {
            return;
        }
        // Deterministic accelerator domain: one cooperative quantum per machine dispatch,
        // serviced by the same two-phase DMA pump before events are drained to the observer.
        if self.accel.is_some() || self.simt.is_some() {
            for _ in 0..dispatches {
                if let Some(slot) = &mut self.accel {
                    slot.device.step_quantum();
                }
                if let Some(slot) = &mut self.simt {
                    slot.device.step_quantum();
                }
                self.pump_dma();
                match sink.as_deref_mut() {
                    Some(sink) => {
                        if let Some(slot) = &mut self.accel {
                            slot.device.drain_events(Some(&mut *sink));
                        }
                        if let Some(slot) = &mut self.simt {
                            slot.device.drain_events(Some(&mut *sink));
                        }
                    }
                    None => {
                        if let Some(slot) = &mut self.accel {
                            slot.device.drain_events(None);
                        }
                        if let Some(slot) = &mut self.simt {
                            slot.device.drain_events(None);
                        }
                    }
                }
            }
        }
        if self.clock_ticks == 0 {
            return;
        }
        let ticks = self.clock_ticks.saturating_mul(dispatches);
        self.stats.clock_ticks = self.stats.clock_ticks.saturating_add(dispatches);
        let mut irq_changed = false;
        for i in 0..self.clocked_devices.len() {
            let index = self.clocked_devices[i];
            irq_changed |= self.slots[index].device.tick_irq_changed(ticks);
            self.stats.device_ticks = self.stats.device_ticks.saturating_add(dispatches);
        }
        self.refresh_clocked_deadline();
        if self.aclint.is_some() {
            self.time = self.time.wrapping_add(ticks);
        }
        // Device accesses pump DMA synchronously; only a cap-limited pump leaves deferred
        // work that the next tick must finish.
        if self.dma_deferred && self.pump_dma() {
            irq_changed = true;
        }
        if irq_changed {
            self.invalidate_irq_cache();
            self.sync_plic();
        }
    }

    fn refresh_clocked_deadline(&mut self) {
        let mut best = u64::MAX;
        if let Some(aclint) = self.aclint
            && let Some(delta) = self.slots[aclint].device.next_clock_deadline_ticks()
        {
            best = best.min(delta);
        }
        if let Some(rtc) = self.rtc
            && let Some(delta) = self.slots[rtc].device.next_clock_deadline_ticks()
        {
            best = best.min(delta);
        }
        self.clocked_deadline_ticks = best;
    }

    /// Advance every clocked device by the accumulated raw ticks and report whether any
    /// interrupt line changed. Also refreshes the next-transition deadline.
    fn flush_clocked_ticks(&mut self) -> bool {
        let ticks = std::mem::take(&mut self.clocked_pending_ticks);
        let mut irq_changed = false;
        if ticks != 0 {
            for i in 0..self.clocked_devices.len() {
                let index = self.clocked_devices[i];
                irq_changed |= self.slots[index].device.tick_irq_changed(ticks);
            }
        }
        self.refresh_clocked_deadline();
        irq_changed
    }

    #[inline]
    fn tick_one_common(&mut self) -> bool {
        let ticks = self.clock_ticks;
        self.stats.clock_ticks = self.stats.clock_ticks.saturating_add(1);
        self.stats.device_ticks = self
            .stats
            .device_ticks
            .saturating_add(self.clocked_devices.len() as u64);
        if self.aclint.is_some() {
            self.time = self.time.wrapping_add(ticks);
        }
        self.clocked_pending_ticks = self.clocked_pending_ticks.wrapping_add(ticks);
        if self.clocked_pending_ticks >= self.clocked_deadline_ticks {
            return self.flush_clocked_ticks();
        }
        false
    }

    /// Drain pending two-phase DMA requests. Bounded per call; boards without DMA-capable
    /// frontends return immediately. Completion errors are dropped: the device has already
    /// failed closed on a short transfer. Returns whether any request progressed and sets
    /// `dma_deferred` when the cap was hit with remaining potential work.
    fn pump_dma(&mut self) -> bool {
        const MAX_DMA_TRANSFERS: usize = 4096;
        if self.dma_devices.is_empty() && self.accel.is_none() && self.simt.is_none() {
            self.dma_deferred = false;
            return false;
        }
        self.dma_deferred = false;
        let mut any = false;
        for _ in 0..MAX_DMA_TRANSFERS {
            let mut progressed = false;
            for i in 0..self.dma_devices.len() {
                let index = self.dma_devices[i];
                if let Some(request) = self.slots[index].device.take_dma() {
                    let data = self.dma_transfer(&request);
                    let _ = self.slots[index].device.complete_dma(request, data);
                    progressed = true;
                }
            }
            if let Some(request) = self.accel.as_mut().and_then(|slot| slot.device.take_dma()) {
                let data = self.dma_transfer(&request);
                if let Some(slot) = &mut self.accel {
                    let _ = slot.device.complete_dma(request, data);
                }
                progressed = true;
            }
            if let Some(request) = self.simt.as_mut().and_then(|slot| slot.device.take_dma()) {
                let data = self.dma_transfer(&request);
                if let Some(slot) = &mut self.simt {
                    let _ = slot.device.complete_dma(request, data);
                }
                progressed = true;
            }
            if !progressed {
                return any;
            }
            any = true;
        }
        self.dma_deferred = true;
        any
    }

    /// Service one DMA request against board RAM. A returned vector shorter than the
    /// request's buffer signals a failed transfer (range outside RAM); zero-length
    /// requests are successful no-ops.
    fn dma_transfer(&mut self, request: &DmaRequest) -> Vec<u8> {
        let len = request.bytes.len();
        if len == 0 {
            return Vec::new();
        }
        if !self.ram_contains(request.addr, len as u64) {
            return Vec::new();
        }
        if request.write {
            if self.store.load(request.addr, &request.bytes).is_err() {
                return Vec::new();
            }
            self.note_code_write(request.addr, len as u64);
            self.invalidate_ram_cache();
            self.invalidate_reservations(request.addr, len.min(u32::MAX as usize) as u32);
            request.bytes.clone()
        } else {
            let mut data = vec![0u8; len];
            if self.store.read(request.addr, &mut data).is_err() {
                return Vec::new();
            }
            data
        }
    }

    /// Forward batched control-plane edges from host-backed virtio frontends to their
    /// backends. Called on device accesses only; empty host plans return immediately.
    /// A backend error stops that frontend fail-closed until the guest resets it.
    fn pump_hosts(&mut self) {
        if self.hosts.is_empty() {
            return;
        }
        for i in 0..self.hosts.len() {
            let device = self.hosts[i].device;
            let Some(mmio) = self.host_mmio(device) else {
                continue;
            };
            let events = mmio.take_host_events();
            if events == devices::HostEvents::default() {
                continue;
            }
            if apply_host_events(self.hosts[i].backend.as_mut(), events).is_err()
                && let Some(mmio) = self.host_mmio(device)
            {
                mmio.fail_host();
            }
        }
    }

    /// Sample host completions once per tick: a reported completion raises the frontend's
    /// vring interrupt; an error fails the frontend closed. The backend itself decides
    /// whether a syscall is needed (idle backends with no in-flight request do none).
    fn poll_hosts(&mut self) -> bool {
        let mut changed = false;
        for i in 0..self.hosts.len() {
            let device = self.hosts[i].device;
            let polled = self.hosts[i].backend.poll();
            match polled {
                Ok(true) => {
                    if let Some(mmio) = self.host_mmio(device) {
                        mmio.host_interrupt();
                    }
                    changed = true;
                }
                Ok(false) => {}
                Err(_) => {
                    if let Some(mmio) = self.host_mmio(device) {
                        mmio.fail_host();
                    }
                    changed = true;
                }
            }
        }
        changed
    }

    fn host_mmio(&mut self, device: usize) -> Option<&mut devices::VirtioMmio> {
        match &mut self.slots[device].device {
            DeviceModel::Native(NativeDevice::VirtioMmio(mmio)) => Some(mmio),
            _ => None,
        }
    }

    fn sync_plic(&mut self) {
        self.sync_wired_irqs();
        self.sync_iommu_irqs();
        self.sync_aia();
        self.sync_pcie_msi();
    }

    /// Forward pending IOMMU wired-interrupt pulses to the root APLIC as one-cycle
    /// high/low pairs on sources `irq_base + vector`; delegated sources reach the S child
    /// through the existing child-domain forwarding.
    fn sync_iommu_irqs(&mut self) {
        let Some(iommu) = &mut self.iommu else {
            return;
        };
        let pulses = iommu.take_irq_pulses();
        if pulses.is_empty() {
            return;
        }
        let base = iommu.spec().irq_base;
        let Some(aplic_m) = self.aplic_m else {
            return;
        };
        for vector in pulses {
            let source = base + u32::from(vector);
            self.slots[aplic_m].device.set_input_level(source, true);
            self.slots[aplic_m].device.set_input_level(source, false);
        }
    }

    /// Service a queued IOMMU-board endpoint DMA write. Returns the QEMU `iommu-testdev`
    /// result code: 0 on a translated write and physical readback match, otherwise one of
    /// the `DMA_ERR_*` values.
    fn service_pcie_dma(&mut self, request: &devices::PcieDmaRequest) -> u32 {
        let pattern = request.pattern();
        let len = u64::from(request.len);
        let mut offset = 0u64;
        while offset < len {
            let iova = request.gva.wrapping_add(offset);
            let Some(iommu) = &mut self.iommu else {
                return devices::pcie::DMA_ERR_TX_FAIL;
            };
            let translated = match iommu.translate(
                request.devid,
                iova,
                devices::iommu::IOMMU_WO,
                &mut self.store,
            ) {
                Ok(translated) => translated,
                Err(_) => return devices::pcie::DMA_ERR_TX_FAIL,
            };
            let offset_in_mapping = iova & translated.addr_mask;
            let boundary = translated.addr_mask - offset_in_mapping + 1;
            let chunk = (len - offset).min(boundary);
            let start = offset as usize;
            let end = start + chunk as usize;
            if !self.store.contains(translated.addr, chunk)
                || self
                    .store
                    .load(translated.addr, &pattern[start..end])
                    .is_err()
            {
                return devices::pcie::DMA_ERR_TX_FAIL;
            }
            self.invalidate_reservations(translated.addr, chunk.min(u64::from(u32::MAX)) as u32);
            self.note_code_write(translated.addr, chunk);
            offset += chunk;
        }
        self.invalidate_ram_cache();
        let mut readback = vec![0u8; request.len as usize];
        if self.store.read(request.gpa, &mut readback).is_err() {
            return devices::pcie::DMA_ERR_RD_FAIL;
        }
        if !request.matches_pattern(&readback) {
            return devices::pcie::DMA_ERR_MISMATCH;
        }
        0
    }

    /// Drain one pending endpoint DMA request; requests are produced only by a BAR0
    /// `DMA_TRIGGERING` read and complete before the CPU observes the next instruction.
    fn pump_pcie_dma(&mut self) {
        let Some(request) = self.pcie.as_mut().and_then(PcieHost::take_dma_request) else {
            return;
        };
        let result = self.service_pcie_dma(&request);
        if let Some(pcie) = &mut self.pcie {
            pcie.complete_dma(result);
        }
    }

    /// Drain endpoint MSI/MSI-X writes into the board's M/S IMSIC windows. Each queued
    /// request is a 4-byte write at the guest-programmed address; matching IMSIC windows
    /// accept the identity as an EIID, while addresses outside any IMSIC are discarded.
    fn sync_pcie_msi(&mut self) {
        if self.pcie.is_none() {
            return;
        }
        const MAX_PCIE_MSI_ROUNDS: usize = 64;
        for _ in 0..MAX_PCIE_MSI_ROUNDS {
            let requests = self
                .pcie
                .as_mut()
                .map(|pcie| pcie.take_msi_requests())
                .unwrap_or_default();
            if requests.is_empty() {
                break;
            }
            for request in requests {
                let target = [self.imsic_s, self.imsic_m]
                    .into_iter()
                    .flatten()
                    .find(|&index| {
                        let slot = &self.slots[index];
                        request.address >= slot.base
                            && request.address - slot.base < slot.end - slot.base
                    });
                if let Some(index) = target {
                    let offset = request.address - self.slots[index].base;
                    if let DeviceModel::Native(NativeDevice::Imsic(imsic)) =
                        &mut self.slots[index].device
                    {
                        let _ = imsic.msi_write(offset, request.data);
                    }
                }
            }
        }
    }

    /// Sample routed device levels and drive the board's external interrupt controller
    /// (PLIC or M-level APLIC). Unchanged routes are skipped, so the write counter only
    /// counts real input-level edges.
    fn sync_wired_irqs(&mut self) {
        let Some(controller) = self.plic.or(self.aplic_m) else {
            return;
        };
        for route in &mut self.irq_routes {
            let level = self.slots[route.device].device.irq_level().unwrap_or(false);
            if level == route.level {
                continue;
            }
            self.slots[controller]
                .device
                .set_input_level(route.source, level);
            route.level = level;
            self.stats.plic_input_writes = self.stats.plic_input_writes.saturating_add(1);
        }
    }

    /// Propagate APLIC child-domain requests and MSI deliveries until the queues settle.
    /// The loop is bounded: each round drains every pending queue, and a stationary board
    /// exits immediately.
    fn sync_aia(&mut self) {
        let Some(aplic_m) = self.aplic_m else {
            return;
        };
        const MAX_AIA_ROUNDS: usize = 64;
        for _ in 0..MAX_AIA_ROUNDS {
            let mut progressed = false;
            let child_requests = match &mut self.slots[aplic_m].device {
                DeviceModel::Native(NativeDevice::Aplic(aplic)) => aplic.take_child_requests(),
                _ => Vec::new(),
            };
            if !child_requests.is_empty() {
                progressed = true;
                for request in child_requests {
                    // Board validation and the APLIC state codec allow at most one child domain,
                    // so a validated delegated request always carries `child_idx == 0`.
                    if request.child_idx == 0
                        && let Some(aplic_s) = self.aplic_s
                    {
                        self.slots[aplic_s]
                            .device
                            .set_input_level(request.irq, request.level);
                    }
                }
            }
            let mut msi_requests = Vec::new();
            for index in [Some(aplic_m), self.aplic_s].into_iter().flatten() {
                let requests = match &mut self.slots[index].device {
                    DeviceModel::Native(NativeDevice::Aplic(aplic)) => aplic.take_msi_requests(),
                    _ => Vec::new(),
                };
                for request in requests {
                    let address = match &self.slots[aplic_m].device {
                        DeviceModel::Native(NativeDevice::Aplic(root)) => {
                            root.msi_address(request.s_level, request.hart_idx, request.guest_idx)
                        }
                        _ => 0,
                    };
                    msi_requests.push((request.s_level, address, request.eiid));
                }
            }
            for (s_level, address, eiid) in msi_requests {
                progressed = true;
                let target = if s_level { self.imsic_s } else { self.imsic_m };
                if let Some(target) = target {
                    let offset = address.wrapping_sub(self.slots[target].base);
                    if let DeviceModel::Native(NativeDevice::Imsic(imsic)) =
                        &mut self.slots[target].device
                    {
                        let _ = imsic.msi_write(offset, eiid);
                    }
                }
            }
            if !progressed {
                break;
            }
        }
    }

    #[inline]
    fn invalidate_reservations(&mut self, addr: u64, width: u32) {
        if self.reservations_active == 0 {
            return;
        }
        let end = addr.saturating_add(u64::from(width));
        let mut active = 0u64;
        for (hart, slot) in self.reservations.iter_mut().enumerate() {
            if let Some((pa, pw)) = *slot {
                let pa_end = pa.saturating_add(u64::from(pw));
                if addr < pa_end && pa < end {
                    *slot = None;
                } else {
                    active |= 1u64 << hart;
                }
            }
        }
        self.reservations_active = active;
    }

    /// A store landed on `[addr, addr + width)`. If it touches a page some hart's translation
    /// cache read a PTE from, bump the epoch so those cached leaves stop being trusted.
    /// Writes wider than a few pages are handled conservatively: one bump covers them all.
    #[inline]
    fn note_pte_write(&mut self, addr: u64, width: u64) {
        if self.tlb_suppress || self.tlb_watch.is_empty() || width == 0 {
            return;
        }
        let first = addr >> TLB_PAGE_SHIFT;
        let last = addr.saturating_add(width - 1) >> TLB_PAGE_SHIFT;
        let bump = last.saturating_sub(first) > TLB_WATCH_SPAN
            || (first..=last).any(|page| {
                self.tlb_watch_bloom & (1u64 << (page & 63)) != 0
                    && self.tlb_watch.binary_search(&page).is_ok()
            });
        if bump {
            self.tlb_epoch = self.tlb_epoch.wrapping_add(1);
        }
    }

    #[inline]
    fn note_code_write(&mut self, addr: u64, width: u64) {
        if self.code_watch.is_empty() || width == 0 {
            return;
        }
        let first = addr >> TLB_PAGE_SHIFT;
        let last = addr.saturating_add(width - 1) >> TLB_PAGE_SHIFT;
        let bump = last.saturating_sub(first) > TLB_WATCH_SPAN
            || (first..=last).any(|page| {
                self.code_watch_bloom & (1u64 << (page & 63)) != 0
                    && self.code_watch.binary_search(&page).is_ok()
            });
        if bump {
            self.code_epoch = self.code_epoch.wrapping_add(1);
        }
    }

    fn device_slot_at(&self, addr: u64) -> Option<usize> {
        let candidate = self.slots.partition_point(|slot| slot.base <= addr);
        candidate
            .checked_sub(1)
            .filter(|&index| addr < self.slots[index].end)
    }

    #[inline]
    fn is_dma_device(&self, index: usize) -> bool {
        self.dma_devices.binary_search(&index).is_ok()
    }

    fn devices_overlap(&self, addr: u64, end: u64) -> bool {
        if addr >= end {
            return false;
        }
        if let Some(accel) = &self.accel
            && addr < accel.end
            && accel.base < end
        {
            return true;
        }
        if let Some(simt) = &self.simt
            && addr < simt.end
            && simt.base < end
        {
            return true;
        }
        if let Some(pcie) = &self.pcie
            && pcie.overlaps(addr, end)
        {
            return true;
        }
        if let Some(iommu) = &self.iommu
            && iommu.overlaps(addr, end)
        {
            return true;
        }
        let index = self.slots.partition_point(|slot| slot.base <= addr);
        if index > 0 && addr < self.slots[index - 1].end {
            return true;
        }
        index < self.slots.len() && self.slots[index].base < end
    }

    fn ram_contains(&self, addr: u64, len: u64) -> bool {
        self.store.contains(addr, len)
    }

    fn page_mut(&mut self, addr: u64) -> Result<&mut [u8; PAGE_SIZE as usize], BusError> {
        // A page can straddle a RAM-region edge; allow it when the byte itself is in RAM
        // (the page is only a backing store, per-byte checks enforce the board range).
        self.store
            .page_mut(addr)
            .map_err(|error| ram_error(error, addr))
    }

    fn read_u8(&mut self, addr: u64) -> Result<u8, BusError> {
        if !self.ram_contains(addr, 1) {
            return Err(BusError::Unmapped(addr));
        }
        // Unallocated sparse RAM reads as zero, matching QEMU's zero-initialised RAM.
        Ok(self.read_ram_in_page(addr, 1) as u8)
    }

    fn read_u8_ro(&self, addr: u64) -> Result<u8, BusError> {
        if !self.ram_contains(addr, 1) {
            return Err(BusError::Unmapped(addr));
        }
        Ok(self
            .store
            .page(addr)
            .map_or(0, |page| page[(addr & (PAGE_SIZE - 1)) as usize]))
    }

    fn write_u8(&mut self, addr: u64, value: u8) -> Result<(), BusError> {
        let p = self.page_mut(addr)?;
        p[(addr & (PAGE_SIZE - 1)) as usize] = value;
        self.invalidate_ram_cache();
        Ok(())
    }

    /// One backing-store lookup for an in-page RAM read; unallocated pages read as zero.
    #[inline]
    fn read_ram_in_page(&mut self, addr: u64, width: u32) -> u64 {
        if self.direct_memory
            && let Some(value) = super::direct::read_le_shared(&self.store, addr, width)
        {
            return value;
        }
        match &mut self.ram_cache {
            Some(cache) => cache.read_le(&self.store, addr, width),
            None => self.store.read_le(addr, width),
        }
    }

    /// Host-visible direct-memory adapter (PERF-05 A1 + L2 extension). Reads/writes use the
    /// direct shared path only under the L2/L3 tier contract and fall back to the canonical
    /// bus otherwise.
    pub fn direct_memory(&mut self) -> super::direct::DirectMemory<'_> {
        super::direct::DirectMemory::new(self)
    }

    pub(crate) fn shared_ram_base(&self) -> Option<u64> {
        self.store.shared_base()
    }

    pub(crate) fn shared_ram_slice(&self) -> Option<&[u8]> {
        self.store.shared_slice()
    }

    pub(crate) fn direct_page_slice(&self, addr: u64) -> Option<&[u8]> {
        self.store.page(addr).map(|page| page.as_slice())
    }

    pub(crate) fn direct_read_bytes(
        &mut self,
        addr: u64,
        output: &mut [u8],
    ) -> Result<(), BusError> {
        if output.is_empty() {
            return Ok(());
        }
        if self.direct_memory
            && let Some(bytes) = super::direct::shared_slice_at(&self.store, addr, output.len())
        {
            output.copy_from_slice(bytes);
            return Ok(());
        }
        for (index, slot) in output.iter_mut().enumerate() {
            let byte_addr = addr
                .checked_add(index as u64)
                .ok_or(BusError::Unmapped(addr))?;
            *slot = Bus::read(self, byte_addr, 1)? as u8;
        }
        Ok(())
    }

    pub(crate) fn direct_write_bytes(&mut self, addr: u64, input: &[u8]) -> Result<(), BusError> {
        if input.is_empty() {
            return Ok(());
        }
        if self.direct_memory
            && let Some(bytes) =
                super::direct::shared_slice_at_mut(&mut self.store, addr, input.len())
        {
            bytes.copy_from_slice(input);
            let len = input.len() as u64;
            let mut offset = 0u64;
            while offset < len {
                let chunk = (len - offset).min(u64::from(u32::MAX)) as u32;
                self.invalidate_reservations(addr + offset, chunk);
                offset += u64::from(chunk);
            }
            self.note_pte_write(addr, len);
            self.note_code_write(addr, len);
            self.invalidate_ram_cache();
            return Ok(());
        }
        for (index, byte) in input.iter().enumerate() {
            let byte_addr = addr
                .checked_add(index as u64)
                .ok_or(BusError::Unmapped(addr))?;
            Bus::write(self, byte_addr, 1, u64::from(*byte))?;
        }
        Ok(())
    }

    fn read_ram_path(&mut self, addr: u64, width: u32) -> Result<u64, BusError> {
        if Self::in_one_page(addr, width) {
            return Ok(self.read_ram_in_page(addr, width));
        }
        let mut value = 0u64;
        for i in 0..u64::from(width) {
            let byte = self.read_u8(addr.wrapping_add(i))?;
            value |= u64::from(byte) << (8 * i);
        }
        Ok(value)
    }

    #[inline]
    fn write_ram_path(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
        if Self::in_one_page(addr, width) {
            if self.direct_memory
                && let Some(result) =
                    super::direct::write_le_shared(&mut self.store, addr, width, value)
            {
                result.map_err(|error| ram_error(error, addr))?;
            } else {
                match &mut self.ram_cache {
                    Some(cache) => cache.write_le(&mut self.store, addr, width, value),
                    None => self.store.write_le(addr, width, value),
                }
                .map_err(|error| ram_error(error, addr))?;
            }
            self.invalidate_reservations(addr, width);
            self.note_pte_write(addr, u64::from(width));
            self.note_code_write(addr, u64::from(width));
            return Ok(());
        }
        for i in 0..u64::from(width) {
            self.write_u8(addr.wrapping_add(i), (value >> (8 * i)) as u8)?;
        }
        self.invalidate_reservations(addr, width);
        self.note_pte_write(addr, u64::from(width));
        self.note_code_write(addr, u64::from(width));
        Ok(())
    }

    /// True when [addr, addr+width) stays inside one 4 KiB page.
    fn in_one_page(addr: u64, width: u32) -> bool {
        let off = addr & (PAGE_SIZE - 1);
        off + u64::from(width) <= PAGE_SIZE
    }

    fn check_write_range(&self, addr: u64, width: u32) -> Result<(), BusError> {
        let end = addr
            .checked_add(u64::from(width))
            .ok_or(BusError::BadAccess {
                addr,
                width,
                write: true,
            })?;
        if self.devices_overlap(addr, end) {
            return Err(BusError::BadAccess {
                addr,
                width,
                write: true,
            });
        }
        if !self.ram_contains(addr, u64::from(width)) {
            return Err(BusError::Unmapped(addr));
        }
        Ok(())
    }

    /// Copy raw bytes at a physical address (loader and tests); rejects device overlap and
    /// writes outside board RAM before modifying any byte.
    pub fn load_bytes(&mut self, addr: u64, data: &[u8]) -> Result<(), BusError> {
        if data.is_empty() {
            return Ok(());
        }
        let len = data.len() as u64;
        let end = addr.checked_add(len).ok_or(BusError::BadAccess {
            addr,
            width: data.len().min(u32::MAX as usize) as u32,
            write: true,
        })?;
        if self.devices_overlap(addr, end) {
            return Err(BusError::BadAccess {
                addr,
                width: data.len().min(u32::MAX as usize) as u32,
                write: true,
            });
        }
        if !self.ram_contains(addr, len) {
            return Err(BusError::Unmapped(addr));
        }
        self.store
            .load(addr, data)
            .map_err(|error| ram_error(error, addr))?;
        self.note_code_write(addr, len);
        self.invalidate_ram_cache();
        Ok(())
    }

    /// Zero the range [addr, addr+len) by allocating pages; device/RAM bounds are rejected
    /// before any page is allocated.
    pub fn zero_range(&mut self, addr: u64, len: u64) -> Result<(), BusError> {
        if len == 0 {
            return Ok(());
        }
        let end = addr.checked_add(len).ok_or(BusError::Unmapped(addr))?;
        if self.devices_overlap(addr, end) {
            return Err(BusError::BadAccess {
                addr,
                width: len.min(u32::MAX as u64) as u32,
                write: true,
            });
        }
        if !self.ram_contains(addr, len) {
            return Err(BusError::Unmapped(addr));
        }
        self.store
            .zero(addr, end - addr)
            .map_err(|error| ram_error(error, addr))?;
        self.note_code_write(addr, end - addr);
        self.invalidate_ram_cache();
        Ok(())
    }

    /// Read raw bytes from board RAM for the debugger; device windows and unmapped holes
    /// fail closed. Empty reads are no-ops.
    pub fn ram_read(&self, addr: u64, output: &mut [u8]) -> Result<(), BusError> {
        if output.is_empty() {
            return Ok(());
        }
        self.store
            .read(addr, output)
            .map_err(|error| ram_error(error, addr))
    }

    /// Side-effect-free debugger read spanning board RAM and the inspection-safe native MMIO
    /// windows (ACLINT, PLIC, UART, goldfish RTC via `peek`). Test-exit, fw_cfg, virtio-mmio
    /// and IR-lowered devices fail closed with `BadAccess`; unmapped holes fail with
    /// `Unmapped`. Never mutates RAM, devices, reservations or interrupt state. Empty reads
    /// are no-ops.
    pub fn debug_read(&self, addr: u64, output: &mut [u8]) -> Result<(), BusError> {
        if output.is_empty() {
            return Ok(());
        }
        let mut done = 0usize;
        while done < output.len() {
            let cur = addr
                .checked_add(done as u64)
                .ok_or(BusError::Unmapped(addr))?;
            let remaining = output.len() - done;
            if let Some(accel) = &self.accel
                && cur >= accel.base
                && cur < accel.end
            {
                return Err(BusError::BadAccess {
                    addr: cur,
                    width: 1,
                    write: false,
                });
            }
            if let Some(simt) = &self.simt
                && cur >= simt.base
                && cur < simt.end
            {
                return Err(BusError::BadAccess {
                    addr: cur,
                    width: 1,
                    write: false,
                });
            }
            if let Some(pcie) = &self.pcie
                && pcie.contains(cur)
            {
                return Err(BusError::BadAccess {
                    addr: cur,
                    width: 1,
                    write: false,
                });
            }
            if let Some(iommu) = &self.iommu
                && iommu.contains(cur)
            {
                return Err(BusError::BadAccess {
                    addr: cur,
                    width: 1,
                    write: false,
                });
            }
            if let Some(index) = self.device_slot_at(cur) {
                let slot = &self.slots[index];
                let offset = cur - slot.base;
                let slot_end = slot.end - slot.base;
                let slot_remaining = usize::try_from(slot.end - cur).unwrap_or(usize::MAX);
                let avail = remaining.min(slot_remaining);
                if let Some((value, width)) = Self::peek_device_chunk(slot, cur, offset, avail) {
                    for (i, byte) in output[done..done + width].iter_mut().enumerate() {
                        *byte = (value >> (8 * i)) as u8;
                    }
                    done += width;
                    continue;
                }
                // Byte-granular fallback into the containing aligned register window (e.g. a
                // 1-byte GDB read of a 4-byte-only PLIC/RTC register).
                let mut served = false;
                let mut last_error = None;
                for width in [2u32, 4, 8] {
                    let w = u64::from(width);
                    let aligned_off = offset & !(w - 1);
                    let back = offset - aligned_off;
                    if aligned_off + w > slot_end {
                        continue;
                    }
                    match slot.device.peek(aligned_off, width) {
                        Ok(value) => {
                            output[done] = ((value >> (8 * back)) & 0xff) as u8;
                            done += 1;
                            served = true;
                            break;
                        }
                        Err(error) => last_error = Some(error),
                    }
                }
                if !served {
                    return Err(match last_error {
                        Some(error) => fabric_error(error),
                        None => BusError::BadAccess {
                            addr: cur,
                            width: 1,
                            write: false,
                        },
                    });
                }
                continue;
            }
            let end = cur
                .checked_add(remaining as u64)
                .ok_or(BusError::Unmapped(cur))?;
            if self.ram_contains(cur, remaining as u64) && !self.devices_overlap(cur, end) {
                self.store
                    .read(cur, &mut output[done..])
                    .map_err(|error| ram_error(error, cur))?;
                return Ok(());
            }
            // Mixed RAM/hole/device span: fall back to byte reads.
            output[done] = self.read_u8_ro(cur)?;
            done += 1;
        }
        Ok(())
    }

    /// Pick the widest aligned device access that fits `avail` bytes; on `BadAccess` fall
    /// down to narrower widths. Returns `None` when no width is accepted.
    fn peek_device_chunk(
        slot: &DeviceSlot,
        cur: u64,
        offset: u64,
        avail: usize,
    ) -> Option<(u64, usize)> {
        let mut width = 8u32;
        loop {
            let w = u64::from(width);
            if width as usize <= avail && cur.is_multiple_of(w) && offset.is_multiple_of(w) {
                match slot.device.peek(offset, width) {
                    Ok(value) => return Some((value, width as usize)),
                    Err(FabricError::BadAccess { .. }) => {}
                    Err(_) => return None,
                }
            }
            if width == 1 {
                return None;
            }
            width /= 2;
        }
    }

    /// Write raw bytes to board RAM for the debugger. Board validation keeps RAM disjoint
    /// from device windows, so this never targets a device; overlapping LR reservations are
    /// invalidated exactly like a store.
    pub fn ram_write(&mut self, addr: u64, input: &[u8]) -> Result<(), BusError> {
        if input.is_empty() {
            return Ok(());
        }
        self.store
            .load(addr, input)
            .map_err(|error| ram_error(error, addr))?;
        self.invalidate_reservations(addr, input.len().min(u32::MAX as usize) as u32);
        self.note_pte_write(addr, input.len() as u64);
        Ok(())
    }

    /// Fail closed when any part of this memory cannot be represented by the sparse
    /// checkpoint contract (host-backed devices, shared RAM, IR-lowered frontends).
    pub(crate) fn check_checkpointable(&self) -> Result<(), CheckpointError> {
        if !self.hosts.is_empty() {
            return Err(CheckpointError::Unsupported(
                "host-backed devices are not checkpointable",
            ));
        }
        if self.store.is_shared() {
            return Err(CheckpointError::Unsupported(
                "shared RAM is not checkpointable",
            ));
        }
        if self
            .slots
            .iter()
            .any(|slot| matches!(slot.device, DeviceModel::Ir(_)))
        {
            return Err(CheckpointError::Unsupported(
                "IR frontend devices are not checkpointable",
            ));
        }
        Ok(())
    }

    /// Devices section: count plus length-prefixed canonical device state in board order.
    pub(crate) fn encode_devices_section(&self) -> Result<Vec<u8>, CheckpointError> {
        self.check_checkpointable()?;
        let device_count = self.slots.len()
            + usize::from(self.accel.is_some())
            + usize::from(self.simt.is_some())
            + usize::from(self.pcie.is_some())
            + usize::from(self.iommu.is_some());
        let count = u32::try_from(device_count)
            .map_err(|_| CheckpointError::Unsupported("device count exceeds u32"))?;
        let mut out = Vec::new();
        out.extend_from_slice(&count.to_le_bytes());
        for (index, slot) in self.slots.iter().enumerate() {
            let DeviceModel::Native(device) = &slot.device else {
                return Err(CheckpointError::Unsupported(
                    "IR frontend devices are not checkpointable",
                ));
            };
            let mut payload = Vec::new();
            let encoded = if self.clocked_pending_ticks != 0
                && (Some(index) == self.aclint || Some(index) == self.rtc)
            {
                match device {
                    NativeDevice::Aclint(acl) => {
                        let mut materialized = acl.clone();
                        materialized.tick(self.clocked_pending_ticks);
                        NativeDevice::Aclint(materialized).encode_state(&mut payload)
                    }
                    NativeDevice::GoldfishRtc(rtc) => {
                        let mut materialized = rtc.clone();
                        materialized.tick_ticks(self.clocked_pending_ticks);
                        NativeDevice::GoldfishRtc(materialized).encode_state(&mut payload)
                    }
                    _ => device.encode_state(&mut payload),
                }
            } else {
                device.encode_state(&mut payload)
            };
            encoded.map_err(|error| CheckpointError::DeviceState { index, error })?;
            let len = u32::try_from(payload.len())
                .map_err(|_| CheckpointError::Unsupported("device state exceeds u32"))?;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        if let Some(slot) = &self.accel {
            let index = self.slots.len();
            let mut payload = Vec::new();
            slot.device.encode_state(&mut payload).map_err(|error| {
                CheckpointError::DeviceState {
                    index,
                    error: accel_state_error(error),
                }
            })?;
            let len = u32::try_from(payload.len())
                .map_err(|_| CheckpointError::Unsupported("accelerator state exceeds u32"))?;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        if let Some(slot) = &self.simt {
            let index = self.slots.len() + usize::from(self.accel.is_some());
            let mut payload = Vec::new();
            slot.device.encode_state(&mut payload).map_err(|error| {
                CheckpointError::DeviceState {
                    index,
                    error: simt_state_error(error),
                }
            })?;
            let len = u32::try_from(payload.len())
                .map_err(|_| CheckpointError::Unsupported("SIMT state exceeds u32"))?;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        if let Some(pcie) = &self.pcie {
            let index = self.slots.len()
                + usize::from(self.accel.is_some())
                + usize::from(self.simt.is_some());
            let mut payload = Vec::new();
            pcie.encode_state(&mut payload)
                .map_err(|error| CheckpointError::DeviceState { index, error })?;
            let len = u32::try_from(payload.len())
                .map_err(|_| CheckpointError::Unsupported("PCIe state exceeds u32"))?;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        if let Some(iommu) = &self.iommu {
            let index = self.slots.len()
                + usize::from(self.accel.is_some())
                + usize::from(self.simt.is_some())
                + usize::from(self.pcie.is_some());
            let mut payload = Vec::new();
            iommu
                .encode_state(&mut payload)
                .map_err(|error| CheckpointError::DeviceState { index, error })?;
            let len = u32::try_from(payload.len())
                .map_err(|_| CheckpointError::Unsupported("IOMMU state exceeds u32"))?;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        Ok(out)
    }

    /// Memory section: clock policy, kernel counters and the per-hart bus reservation table.
    pub(crate) fn encode_memory_section(&self) -> Result<Vec<u8>, CheckpointError> {
        self.check_checkpointable()?;
        let harts = u32::try_from(self.harts)
            .map_err(|_| CheckpointError::Unsupported("hart count exceeds u32"))?;
        let mut out = Vec::new();
        out.extend_from_slice(&self.clock_ticks.to_le_bytes());
        out.extend_from_slice(&harts.to_le_bytes());
        out.extend_from_slice(&self.stats.clock_ticks.to_le_bytes());
        out.extend_from_slice(&self.stats.device_ticks.to_le_bytes());
        out.extend_from_slice(&self.stats.plic_input_writes.to_le_bytes());
        for reservation in self.reservations.iter().take(self.harts) {
            match reservation {
                None => out.push(0),
                Some((pa, width)) => {
                    out.push(1);
                    out.extend_from_slice(&pa.to_le_bytes());
                    out.extend_from_slice(&width.to_le_bytes());
                }
            }
        }
        Ok(out)
    }

    /// RAM section: count plus `(page base u64, 4096 bytes)` for allocated sparse pages.
    pub(crate) fn encode_ram_section(&self) -> Result<Vec<u8>, CheckpointError> {
        self.check_checkpointable()?;
        let Some(pages) = self.store.sparse_pages() else {
            return Err(CheckpointError::Unsupported(
                "shared RAM is not checkpointable",
            ));
        };
        let count = u32::try_from(pages.len())
            .map_err(|_| CheckpointError::Unsupported("RAM page count exceeds u32"))?;
        let mut out = Vec::with_capacity(4 + pages.len() * (8 + fabric::RAM_PAGE_USIZE));
        out.extend_from_slice(&count.to_le_bytes());
        for (base, page) in pages {
            out.extend_from_slice(&base.to_le_bytes());
            out.extend_from_slice(page);
        }
        Ok(out)
    }

    /// Decode and cross-check a checkpoint's devices, memory and RAM sections against this
    /// board and the decoded hart states. Returns `Ok` only when every check passes; the
    /// live memory is untouched until [`Memory::apply_checkpoint_restore`].
    pub(crate) fn prepare_checkpoint_restore(
        &self,
        devices: &[u8],
        memory: &[u8],
        ram: &[u8],
        hart_states: &[State],
    ) -> Result<PreparedMemory, CheckpointError> {
        self.check_checkpointable()?;
        if hart_states.len() != self.harts {
            return Err(CheckpointError::HartCountMismatch {
                expected: self.harts as u32,
                found: hart_states.len() as u32,
            });
        }

        let mut reader = Reader::new(memory);
        let clock_ticks = reader.u64("truncated memory section")?;
        let harts = reader.u32("truncated memory section")?;
        if harts != self.harts as u32 {
            return Err(CheckpointError::HartCountMismatch {
                expected: self.harts as u32,
                found: harts,
            });
        }
        let stats = KernelStats {
            clock_ticks: reader.u64("truncated memory section")?,
            device_ticks: reader.u64("truncated memory section")?,
            plic_input_writes: reader.u64("truncated memory section")?,
        };
        let mut reservations = [None; MAX_HARTS];
        for slot in reservations.iter_mut().take(self.harts) {
            match reader.u8("truncated memory section")? {
                0 => {}
                1 => {
                    let pa = reader.u64("truncated memory section")?;
                    let width = reader.u32("truncated memory section")?;
                    if !matches!(width, 4 | 8) {
                        return Err(CheckpointError::Corrupt(
                            "memory reservation width must be 4 or 8",
                        ));
                    }
                    *slot = Some((pa, width));
                }
                _ => {
                    return Err(CheckpointError::Corrupt("invalid memory reservation tag"));
                }
            }
        }
        reader.finish("memory section has trailing bytes")?;

        const PAGE_ENTRY: usize = 8 + fabric::RAM_PAGE_USIZE;
        let mut ram_reader = Reader::new(ram);
        let page_count = ram_reader.u32("truncated ram section")? as usize;
        let expected = page_count
            .checked_mul(PAGE_ENTRY)
            .ok_or(CheckpointError::Corrupt("ram section length overflow"))?;
        if ram_reader.remaining() != expected {
            return Err(CheckpointError::Corrupt(
                "ram section length does not match page count",
            ));
        }
        let mut pages: Vec<(u64, Box<[u8; fabric::RAM_PAGE_USIZE]>)> =
            Vec::with_capacity(page_count);
        for _ in 0..page_count {
            let base = ram_reader.u64("truncated ram section")?;
            let data = ram_reader.take(fabric::RAM_PAGE_USIZE, "truncated ram page")?;
            let mut page = Box::new([0u8; fabric::RAM_PAGE_USIZE]);
            page.copy_from_slice(data);
            pages.push((base, page));
        }
        ram_reader.finish("ram section has trailing bytes")?;
        let mut store = RamStore::sparse(
            self.ram
                .iter()
                .map(|region| RamRegion::new(region.base, region.size))
                .collect(),
        );
        store
            .replace_sparse_pages(pages)
            .map_err(CheckpointError::Ram)?;

        let mut device_reader = Reader::new(devices);
        let device_count = device_reader.u32("truncated devices section")? as usize;
        let expected_devices = self.slots.len()
            + usize::from(self.accel.is_some())
            + usize::from(self.simt.is_some())
            + usize::from(self.pcie.is_some())
            + usize::from(self.iommu.is_some());
        if device_count != expected_devices {
            return Err(CheckpointError::Corrupt(
                "device count does not match the board",
            ));
        }
        let mut restored_devices = Vec::with_capacity(device_count);
        for (index, slot) in self.slots.iter().enumerate() {
            let len = device_reader.u32("truncated devices section")? as usize;
            let payload = device_reader.take(len, "truncated device state payload")?;
            let DeviceModel::Native(device) = &slot.device else {
                return Err(CheckpointError::Unsupported(
                    "IR frontend devices are not checkpointable",
                ));
            };
            let mut restored = device.clone();
            restored
                .restore_state(payload)
                .map_err(|error| CheckpointError::DeviceState { index, error })?;
            restored_devices.push(restored);
        }
        let restored_accel = if let Some(slot) = &self.accel {
            let index = self.slots.len();
            let len = device_reader.u32("truncated devices section")? as usize;
            let payload = device_reader.take(len, "truncated accelerator state payload")?;
            let mut restored = slot.device.clone();
            restored
                .restore_state(payload)
                .map_err(|error| CheckpointError::DeviceState {
                    index,
                    error: accel_state_error(error),
                })?;
            Some(restored)
        } else {
            None
        };
        let restored_simt = if let Some(slot) = &self.simt {
            let index = self.slots.len() + usize::from(self.accel.is_some());
            let len = device_reader.u32("truncated devices section")? as usize;
            let payload = device_reader.take(len, "truncated SIMT state payload")?;
            let mut restored = slot.device.clone();
            restored
                .restore_state(payload)
                .map_err(|error| CheckpointError::DeviceState {
                    index,
                    error: simt_state_error(error),
                })?;
            Some(restored)
        } else {
            None
        };
        let restored_pcie = if let Some(pcie) = &self.pcie {
            let index = self.slots.len()
                + usize::from(self.accel.is_some())
                + usize::from(self.simt.is_some());
            let len = device_reader.u32("truncated devices section")? as usize;
            let payload = device_reader.take(len, "truncated PCIe state payload")?;
            let mut restored = pcie.clone();
            restored
                .restore_state(payload)
                .map_err(|error| CheckpointError::DeviceState { index, error })?;
            Some(restored)
        } else {
            None
        };
        let restored_iommu = if let Some(iommu) = &self.iommu {
            let index = self.slots.len()
                + usize::from(self.accel.is_some())
                + usize::from(self.simt.is_some())
                + usize::from(self.pcie.is_some());
            let len = device_reader.u32("truncated devices section")? as usize;
            let payload = device_reader.take(len, "truncated IOMMU state payload")?;
            let mut restored = iommu.clone();
            restored
                .restore_state(payload)
                .map_err(|error| CheckpointError::DeviceState { index, error })?;
            Some(restored)
        } else {
            None
        };
        device_reader.finish("devices section has trailing bytes")?;

        // PLIC gateway inputs are derived from routed devices; every restored source level
        // must agree with the device wired to it and be low when unwired.
        if let Some(plic_index) = self.plic {
            let Some(NativeDevice::Plic(plic)) = restored_devices.get(plic_index) else {
                return Err(CheckpointError::Corrupt("PLIC slot is not a PLIC device"));
            };
            let sources = plic.ndev() as usize + 1;
            let mut expected = vec![false; sources];
            let mut wired = vec![false; sources];
            for route in &self.irq_routes {
                let source = route.source as usize;
                if source == 0 || source >= sources {
                    return Err(CheckpointError::Corrupt(
                        "IRQ route source outside PLIC range",
                    ));
                }
                let level = restored_devices
                    .get(route.device)
                    .and_then(NativeDevice::irq_level)
                    .unwrap_or(false);
                if wired[source] && expected[source] != level {
                    return Err(CheckpointError::Corrupt(
                        "IRQ routes share a PLIC source with different levels",
                    ));
                }
                wired[source] = true;
                expected[source] = level;
            }
            for (source, &level) in expected.iter().enumerate().skip(1) {
                if plic.input_level(source as u32) != Some(level) {
                    return Err(CheckpointError::Corrupt(
                        "PLIC input level disagrees with routed device",
                    ));
                }
            }
        } else if let Some(aplic_index) = self.aplic_m {
            let Some(NativeDevice::Aplic(root)) = restored_devices.get(aplic_index) else {
                return Err(CheckpointError::Corrupt(
                    "APLIC M slot is not an APLIC device",
                ));
            };
            let sources = root.num_sources() as usize + 1;
            let mut expected = vec![false; sources];
            let mut wired = vec![false; sources];
            for route in &self.irq_routes {
                let source = route.source as usize;
                if source == 0 || source >= sources {
                    return Err(CheckpointError::Corrupt(
                        "IRQ route source outside APLIC range",
                    ));
                }
                let level = restored_devices
                    .get(route.device)
                    .and_then(NativeDevice::irq_level)
                    .unwrap_or(false);
                if wired[source] && expected[source] != level {
                    return Err(CheckpointError::Corrupt(
                        "IRQ routes share an APLIC source with different levels",
                    ));
                }
                wired[source] = true;
                expected[source] = level;
            }
            for (source, &level) in expected.iter().enumerate().skip(1) {
                let source = source as u32;
                if let Some(child) = root.delegated_child(source) {
                    if child != 0 {
                        return Err(CheckpointError::Corrupt(
                            "APLIC delegated source names an absent child",
                        ));
                    }
                    let Some(child_index) = self.aplic_s else {
                        return Err(CheckpointError::Corrupt(
                            "APLIC delegated source without an S-level child",
                        ));
                    };
                    let Some(NativeDevice::Aplic(child)) = restored_devices.get(child_index) else {
                        return Err(CheckpointError::Corrupt(
                            "APLIC S slot is not an APLIC device",
                        ));
                    };
                    if child.input_level(source) != Some(level) {
                        return Err(CheckpointError::Corrupt(
                            "APLIC child input level disagrees with routed device",
                        ));
                    }
                } else if root.input_level(source) != Some(level) {
                    return Err(CheckpointError::Corrupt(
                        "APLIC input level disagrees with routed device",
                    ));
                }
            }
        } else if !self.irq_routes.is_empty() {
            return Err(CheckpointError::Corrupt(
                "IRQ route without an interrupt controller",
            ));
        }

        // I-061: the bus reservation table and each hart's architectural reservation must
        // agree. A missing bus reservation with a CPU-side LR is legal (a remote write
        // cleared only the bus table).
        for (hart, state) in hart_states.iter().enumerate() {
            let hart = hart as u32;
            match (reservations[hart as usize], state.reservation()) {
                (Some((pa, width)), Some((_, cpu_pa, cpu_width, _))) => {
                    if pa != cpu_pa || width != cpu_width {
                        return Err(CheckpointError::ReservationMismatch { hart });
                    }
                }
                (Some(_), None) => {
                    return Err(CheckpointError::ReservationMismatch { hart });
                }
                (None, _) => {}
            }
        }

        Ok(PreparedMemory {
            store,
            devices: restored_devices,
            accel: restored_accel,
            simt: restored_simt,
            pcie: restored_pcie,
            iommu: restored_iommu,
            clock_ticks,
            stats,
            reservations,
        })
    }

    /// Swap in a fully validated checkpoint state. Cached IRQ route levels are refreshed
    /// directly (no PLIC input write is emitted) so restored counters match the save.
    pub(crate) fn apply_checkpoint_restore(&mut self, prepared: PreparedMemory) {
        self.store = prepared.store;
        self.invalidate_ram_cache();
        self.invalidate_irq_cache();
        self.code_epoch = self.code_epoch.wrapping_add(1);
        self.code_watch.clear();
        self.code_watch_bloom = 0;
        for (slot, device) in self.slots.iter_mut().zip(prepared.devices) {
            slot.device = DeviceModel::Native(device);
        }
        if let (Some(slot), Some(device)) = (&mut self.accel, prepared.accel) {
            slot.device = device;
            slot.device
                .set_simd_enabled(self.leaves.contains(crate::AccelLeaves::HOST_SIMD));
        }
        if let (Some(slot), Some(device)) = (&mut self.simt, prepared.simt) {
            slot.device = device;
        }
        if let (Some(slot), Some(device)) = (&mut self.pcie, prepared.pcie) {
            *slot = device;
        }
        if let (Some(slot), Some(device)) = (&mut self.iommu, prepared.iommu) {
            *slot = device;
        }
        if let Some(index) = self.aclint {
            self.time = self.slots[index].device.mtime().unwrap_or(0);
        }
        self.clock_ticks = prepared.clock_ticks;
        self.clocked_pending_ticks = 0;
        self.refresh_clocked_deadline();
        self.test_exit_ready = self.test_exit().is_some_and(crate::is_test_exit);
        self.stats = prepared.stats;
        self.dma_deferred =
            !self.dma_devices.is_empty() || self.accel.is_some() || self.simt.is_some();
        self.reservations = prepared.reservations;
        self.reservations_active =
            self.reservations
                .iter()
                .enumerate()
                .fold(0u64, |mask, (hart, slot)| {
                    if slot.is_some() {
                        mask | (1u64 << hart)
                    } else {
                        mask
                    }
                });
        for route in &mut self.irq_routes {
            let level = self.slots[route.device].device.irq_level().unwrap_or(false);
            route.level = level;
        }
    }
}

fn accel_state_error(error: ::accel::AccelError) -> DeviceStateError {
    use ::accel::AccelError;
    match error {
        AccelError::StateVersion => DeviceStateError::ShapeMismatch("accelerator state version"),
        AccelError::StateCorrupt => DeviceStateError::Invalid("accelerator state corrupt"),
        _ => DeviceStateError::Invalid("accelerator state rejected"),
    }
}

fn simt_state_error(error: ::simt::SimtError) -> DeviceStateError {
    use ::simt::SimtError;
    match error {
        SimtError::StateVersion => DeviceStateError::ShapeMismatch("SIMT state version"),
        SimtError::StateCorrupt => DeviceStateError::Invalid("SIMT state corrupt"),
        _ => DeviceStateError::Invalid("SIMT state rejected"),
    }
}

fn ram_error(error: RamError, fallback: u64) -> BusError {
    match error {
        RamError::Unmapped(addr) => BusError::Unmapped(addr),
        RamError::InvalidGeometry { .. }
        | RamError::AllocationFailed { .. }
        | RamError::SharedNotCheckpointable
        | RamError::MisalignedPage(_)
        | RamError::PageOutOfOrder(_) => BusError::Unmapped(fallback),
    }
}

fn fabric_error(e: FabricError) -> BusError {
    match e {
        FabricError::Unmapped { addr } => BusError::Unmapped(addr),
        FabricError::BadAccess { addr, width, write } => BusError::BadAccess { addr, width, write },
    }
}

/// Forward one batch of frontend control-plane edges to the host backend in guest order.
fn apply_host_events(
    backend: &mut dyn VirtioBackend,
    events: devices::HostEvents,
) -> Result<(), fabric::BackendError> {
    if events.reset {
        backend.reset();
    }
    if let Some(features) = events.features {
        backend.set_features(features)?;
    }
    if let Some(queue) = events.queue {
        backend.configure_queue(0, queue)?;
    }
    if events.kick {
        backend.kick(0)?;
    }
    Ok(())
}

impl Memory {
    fn compute_irq_lines(&self, h: usize) -> IrqLines {
        let (msip, mtip, _, _) = self
            .aclint
            .map(|index| self.slots[index].device.hart_irqs(h))
            .unwrap_or((false, false, false, false));
        let mut meip = false;
        let mut seip = false;
        for index in [
            self.plic,
            self.aplic_m,
            self.aplic_s,
            self.imsic_m,
            self.imsic_s,
        ]
        .into_iter()
        .flatten()
        {
            let (_, _, m, s) = self.slots[index].device.hart_irqs(h);
            meip |= m;
            seip |= s;
        }
        let mut hgeip = 0u64;
        if let Some(index) = self.imsic_m {
            hgeip |= self.slots[index].device.guest_lines(h);
        }
        if let Some(index) = self.imsic_s {
            hgeip |= self.slots[index].device.guest_lines(h);
        }
        IrqLines {
            msip,
            mtip,
            meip,
            seip,
            hgeip,
        }
    }
}

impl Bus for Memory {
    #[inline]
    fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
        if !pc.is_multiple_of(2) {
            return Err(BusError::BadAccess {
                addr: pc,
                width: 2,
                write: false,
            });
        }
        if self.ram_first && self.ram_contains(pc, 2) {
            if Self::in_one_page(pc, 2) {
                return Ok(self.read_ram_in_page(pc, 2) as u16);
            }
            let mut half = 0u16;
            for i in 0..2u64 {
                let b = self.read_u8(pc.wrapping_add(i))?;
                half |= u16::from(b) << (8 * i);
            }
            return Ok(half);
        }
        if self.ram_cache.is_some() {
            if self.ram_contains(pc, 2) {
                if Self::in_one_page(pc, 2) {
                    return Ok(self.read_ram_in_page(pc, 2) as u16);
                }
                let mut half = 0u16;
                for i in 0..2u64 {
                    let b = self.read_u8(pc.wrapping_add(i))?;
                    half |= u16::from(b) << (8 * i);
                }
                return Ok(half);
            }
            if self.devices_overlap(pc, pc.saturating_add(2)) {
                return Err(BusError::BadAccess {
                    addr: pc,
                    width: 2,
                    write: false,
                });
            }
            return Err(BusError::Unmapped(pc));
        }
        if self.devices_overlap(pc, pc.saturating_add(2)) {
            return Err(BusError::BadAccess {
                addr: pc,
                width: 2,
                write: false,
            });
        }
        // Fast path: a 2-byte parcel inside one page needs a single page lookup.
        if !self.ram_contains(pc, 2) {
            return Err(BusError::Unmapped(pc));
        }
        if Self::in_one_page(pc, 2) {
            return Ok(self.read_ram_in_page(pc, 2) as u16);
        }
        let mut half = 0u16;
        for i in 0..2u64 {
            let b = self.read_u8(pc.wrapping_add(i))?;
            half |= u16::from(b) << (8 * i);
        }
        Ok(half)
    }

    fn read(&mut self, addr: u64, width: u32) -> Result<u64, BusError> {
        if !matches!(width, 1 | 2 | 4 | 8) {
            return Err(BusError::BadAccess {
                addr,
                width,
                write: false,
            });
        }
        if (self.ram_first || self.ram_cache.is_some()) && self.ram_contains(addr, u64::from(width))
        {
            return self.read_ram_path(addr, width);
        }
        let accel_read = match self.accel.as_mut() {
            Some(slot) if addr >= slot.base && addr < slot.end => Some(
                slot.device
                    .read(addr - slot.base, width)
                    .map_err(fabric_error),
            ),
            _ => None,
        };
        if let Some(result) = accel_read {
            self.pump_hosts();
            self.pump_dma();
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        let simt_read = match self.simt.as_mut() {
            Some(slot) if addr >= slot.base && addr < slot.end => Some(
                slot.device
                    .read(addr - slot.base, width)
                    .map_err(fabric_error),
            ),
            _ => None,
        };
        if let Some(result) = simt_read {
            self.pump_hosts();
            self.pump_dma();
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        if let Some(pcie) = &mut self.pcie
            && pcie.contains(addr)
        {
            let result = pcie.read(addr, width).map_err(fabric_error);
            self.pump_hosts();
            self.pump_dma();
            self.pump_pcie_dma();
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        if let Some(iommu) = &mut self.iommu
            && iommu.contains(addr)
        {
            let result = iommu.read(addr, width).map_err(fabric_error);
            self.pump_pcie_dma();
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        if let Some(index) = self.device_slot_at(addr) {
            if Some(index) == self.aclint || Some(index) == self.rtc {
                let _ = self.flush_clocked_ticks();
            }
            let slot = &self.slots[index];
            let offset = addr - slot.base;
            let stubbed = matches!(
                self.routes.target(&slot.path, slot.base, offset, width, None),
                Some(RouteTarget::External { endpoint }) if endpoint == "stub"
            );
            let result = if stubbed {
                Ok(0)
            } else {
                self.slots[index]
                    .device
                    .read(offset, width)
                    .map_err(fabric_error)
            };
            self.pump_hosts();
            if self.is_dma_device(index) {
                self.pump_dma();
            }
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        let end = addr
            .checked_add(u64::from(width))
            .ok_or(BusError::Unmapped(addr))?;
        if self.devices_overlap(addr, end) {
            return Err(BusError::BadAccess {
                addr,
                width,
                write: false,
            });
        }
        if !self.ram_contains(addr, u64::from(width)) {
            return Err(BusError::Unmapped(addr));
        }
        self.read_ram_path(addr, width)
    }

    fn write(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
        if !matches!(width, 1 | 2 | 4 | 8) {
            return Err(BusError::BadAccess {
                addr,
                width,
                write: true,
            });
        }
        if (self.ram_first || self.ram_cache.is_some()) && self.ram_contains(addr, u64::from(width))
        {
            return self.write_ram_path(addr, width, value);
        }
        let accel_write = match self.accel.as_mut() {
            Some(slot) if addr >= slot.base && addr < slot.end => Some(
                slot.device
                    .write(addr - slot.base, width, value)
                    .map_err(fabric_error),
            ),
            _ => None,
        };
        if let Some(result) = accel_write {
            if result.is_ok() {
                self.invalidate_reservations(addr, width);
            }
            self.pump_hosts();
            self.pump_dma();
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        let simt_write = match self.simt.as_mut() {
            Some(slot) if addr >= slot.base && addr < slot.end => Some(
                slot.device
                    .write(addr - slot.base, width, value)
                    .map_err(fabric_error),
            ),
            _ => None,
        };
        if let Some(result) = simt_write {
            if result.is_ok() {
                self.invalidate_reservations(addr, width);
            }
            self.pump_hosts();
            self.pump_dma();
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        if let Some(pcie) = &mut self.pcie
            && pcie.contains(addr)
        {
            let result = pcie.write(addr, width, value).map_err(fabric_error);
            if result.is_ok() {
                self.invalidate_reservations(addr, width);
            }
            self.pump_hosts();
            self.pump_dma();
            self.pump_pcie_dma();
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        if let Some(iommu) = &mut self.iommu
            && iommu.contains(addr)
        {
            let result = iommu
                .write(addr, width, value, &mut self.store)
                .map_err(fabric_error);
            if result.is_ok() {
                self.invalidate_reservations(addr, width);
            }
            self.pump_pcie_dma();
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        if let Some(index) = self.device_slot_at(addr) {
            if Some(index) == self.aclint || Some(index) == self.rtc {
                let _ = self.flush_clocked_ticks();
            }
            let slot = &self.slots[index];
            let offset = addr - slot.base;
            let stubbed = matches!(
                self.routes.target(&slot.path, slot.base, offset, width, None),
                Some(RouteTarget::External { endpoint }) if endpoint == "stub"
            );
            let result = if stubbed {
                Ok(())
            } else {
                self.slots[index]
                    .device
                    .write(offset, width, value)
                    .map_err(fabric_error)
            };
            if result.is_ok() {
                self.invalidate_reservations(addr, width);
                if Some(index) == self.aclint {
                    self.time = self.slots[index].device.mtime().unwrap_or(self.time);
                }
                if Some(index) == self.aclint || Some(index) == self.rtc {
                    self.refresh_clocked_deadline();
                }
                if Some(index) == self.uart {
                    self.uart_event = true;
                }
                if Some(index) == self.test_exit_device {
                    self.test_exit_ready = self.slots[index]
                        .device
                        .test_exit()
                        .is_some_and(crate::is_test_exit);
                }
            }
            self.pump_hosts();
            if self.is_dma_device(index) {
                self.pump_dma();
            }
            self.sync_plic();
            self.invalidate_irq_cache();
            return result;
        }
        self.check_write_range(addr, width)?;
        self.write_ram_path(addr, width, value)
    }

    fn memory_attrs(&self, addr: u64) -> MemoryAttrs {
        let in_accel = self
            .accel
            .as_ref()
            .is_some_and(|slot| addr >= slot.base && addr < slot.end);
        let in_simt = self
            .simt
            .as_ref()
            .is_some_and(|slot| addr >= slot.base && addr < slot.end);
        let in_pcie = self.pcie.as_ref().is_some_and(|pcie| pcie.contains(addr));
        let in_iommu = self
            .iommu
            .as_ref()
            .is_some_and(|iommu| iommu.contains(addr));
        if in_accel || in_simt || in_pcie || in_iommu || self.device_slot_at(addr).is_some() {
            MemoryAttrs::device()
        } else {
            MemoryAttrs::ram()
        }
    }

    #[inline]
    fn time(&self) -> u64 {
        self.time
    }

    #[inline]
    fn irq_lines(&self, hart: u32) -> IrqLines {
        let h = hart as usize;
        if let Some(lines) = self.irq_cache.get(h) {
            return lines;
        }
        let lines = self.compute_irq_lines(h);
        self.irq_cache.set(h, lines);
        lines
    }

    fn imsic_rmw(
        &mut self,
        hart: u32,
        privilege: isa::Privilege,
        virt: bool,
        vgein: u32,
        isel: u16,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<u64, BusError> {
        let slot = match privilege {
            isa::Privilege::Machine => self.imsic_m,
            isa::Privilege::Supervisor => self.imsic_s,
            isa::Privilege::User => None,
        };
        let Some(index) = slot else {
            return Err(BusError::Unmapped(0));
        };
        match &mut self.slots[index].device {
            DeviceModel::Native(NativeDevice::Imsic(imsic)) => {
                let result = imsic
                    .rmw_with(
                        hart as usize,
                        privilege.bits(),
                        virt,
                        vgein,
                        isel,
                        new_val,
                        wr_mask,
                    )
                    .map_err(fabric_error);
                if result.is_ok() {
                    self.irq_cache.invalidate();
                }
                result
            }
            _ => Err(BusError::Unmapped(0)),
        }
    }

    fn set_reservation(&mut self, hart: u32, pa: u64, width: u32) {
        if let Some(slot) = self.reservations.get_mut(hart as usize) {
            *slot = Some((pa, width));
            self.reservations_active |= 1u64 << hart;
        }
    }

    fn clear_reservation(&mut self, hart: u32) {
        if let Some(slot) = self.reservations.get_mut(hart as usize) {
            *slot = None;
            self.reservations_active &= !(1u64 << hart);
        }
    }

    fn reservation_valid(&self, hart: u32) -> bool {
        self.reservations
            .get(hart as usize)
            .is_some_and(|r| r.is_some())
    }

    fn watch_pte_page(&mut self, page: u64) {
        if let Err(index) = self.tlb_watch.binary_search(&page) {
            self.tlb_watch.insert(index, page);
            self.tlb_watch_bloom |= 1u64 << (page & 63);
        }
    }

    fn watch_code_page(&mut self, page: u64) {
        if let Err(index) = self.code_watch.binary_search(&page) {
            self.code_watch.insert(index, page);
            self.code_watch_bloom |= 1u64 << (page & 63);
        }
    }

    #[inline]
    fn code_epoch(&self) -> u64 {
        self.code_epoch
    }

    #[inline]
    fn caches_instructions(&self) -> bool {
        true
    }

    #[inline]
    fn tick_step(&mut self) {
        if self.hosts.is_empty()
            && self.accel.is_none()
            && self.simt.is_none()
            && !self.dma_deferred
        {
            if self.clock_ticks != 0 && self.tick_one_common() {
                self.invalidate_irq_cache();
                self.sync_plic();
            }
            return;
        }
        self.tick_dispatches_observed(1, None);
    }

    #[inline]
    fn block_stop_pending(&self) -> bool {
        self.uart_event || self.test_exit_ready
    }

    #[inline]
    fn irq_generation(&self) -> Option<u64> {
        Some(self.irq_cache.epoch())
    }

    #[inline]
    fn clear_block_stop(&mut self) {
        self.uart_event = false;
    }

    #[inline]
    fn tlb_epoch(&self) -> u64 {
        self.tlb_epoch
    }

    fn write_pte(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
        // The hardware A/D write-back is derived from the cached PTE and only sets A/D, which
        // no cached translation fact depends on, so it must not invalidate the cache.
        self.tlb_suppress = true;
        let result = self.write(addr, width, value);
        self.tlb_suppress = false;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{
        BoardSpec, DeviceSpec, MemRegion, VIRT_ACLINT_BASE, VIRT_PLIC_BASE, VIRT_RAM_BASE,
        VIRT_RAM_SIZE, VIRT_RTC_BASE, VIRT_TEST_EXIT_BASE, VIRT_UART_BASE,
    };

    const TB: u64 = VIRT_TEST_EXIT_BASE;
    const RAM: u64 = VIRT_RAM_BASE;

    fn mem() -> Memory {
        Memory::new(&BoardSpec::virt()).unwrap()
    }

    fn custom_board() -> BoardSpec {
        BoardSpec {
            name: "custom",
            harts: 1,
            ram: vec![MemRegion::new(0x4000_0000, 0x1_0000)],
            devices: vec![DeviceSpec::TestExit {
                base: 0x0020_0000,
                size: 0x1000,
            }],
            device_paths: Vec::new(),
            console_path: None,
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: Vec::new(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        }
    }

    #[test]
    fn ram_roundtrip_widths_and_unaligned() {
        let mut m = mem();
        m.write(RAM, 8, 0x0123_4567_89ab_cdef).unwrap();
        assert_eq!(m.read(RAM, 8).unwrap(), 0x0123_4567_89ab_cdef);
        assert_eq!(m.read(RAM, 4).unwrap(), 0x89ab_cdef);
        assert_eq!(m.read(RAM + 4, 2).unwrap(), 0x4567);
        m.write(RAM + 1, 2, 0xbeef).unwrap();
        assert_eq!(m.read(RAM, 4).unwrap(), 0x89be_efef);
        assert_eq!(m.read(RAM + 0x1000, 4).unwrap(), 0);
        assert!(m.read(RAM + VIRT_RAM_SIZE, 4).is_err());
        assert!(m.read(0x9000_0000, 4).is_err());
    }

    #[test]
    fn test_exit_accepts_word_write_and_reads_zero() {
        let mut m = mem();
        assert_eq!(m.read(TB, 4).unwrap(), 0);
        assert_eq!(m.read(TB, 1).unwrap(), 0);
        assert_eq!(m.read(TB + 4, 4).unwrap(), 0);
        m.write(TB, 4, 0x5555).unwrap();
        assert_eq!(m.test_exit(), Some(0x5555));
        assert!(m.write(TB, 1, 1).is_err());
        assert!(m.write(TB + 4, 4, 0x5555).is_err());
        assert!(m.fetch_half(TB).is_err());
    }

    #[test]
    fn test_exit_ignores_unknown_status_and_cross_page_store_is_precise() {
        let mut m = mem();
        m.write(TB, 4, 0x1234).unwrap();
        assert_eq!(m.test_exit(), None);
        m.write(TB, 4, 0x7777).unwrap();
        assert_eq!(m.test_exit(), None);
        m.write(TB, 4, 0x5555).unwrap();
        assert_eq!(m.test_exit(), Some(0x5555));

        let adjacent = BoardSpec {
            name: "adjacent",
            harts: 1,
            ram: vec![MemRegion::new(0x000f_d000, 0x3000)],
            devices: vec![DeviceSpec::TestExit {
                base: 0x0010_0000,
                size: 0x1000,
            }],
            device_paths: Vec::new(),
            console_path: None,
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: Vec::new(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        };
        let mut m = Memory::new(&adjacent).unwrap();
        m.write(0x000f_fffe, 2, 0xa5a5).unwrap();
        assert!(m.write(0x000f_fffe, 4, 0xdead_beef).is_err());
        assert_eq!(m.read(0x000f_fffe, 2).unwrap(), 0xa5a5);
        assert_eq!(m.test_exit(), None);
        assert!(m.zero_range(0x000f_d000, 0x4000).is_err());
        assert_eq!(m.read(0x000f_d000, 2).unwrap(), 0);
    }

    #[test]
    fn memory_attrs_mark_all_devices_and_holes_are_not_devices() {
        let m = mem();
        assert_eq!(m.memory_attrs(RAM), MemoryAttrs::ram());
        assert_eq!(m.memory_attrs(TB), MemoryAttrs::device());
        assert_eq!(m.memory_attrs(TB + PAGE_SIZE - 1), MemoryAttrs::device());
        // RTC is the next device page; 0x102000 is the unmapped hole.
        assert_eq!(m.memory_attrs(TB + PAGE_SIZE), MemoryAttrs::device());
        assert_eq!(m.memory_attrs(0x0010_2000), MemoryAttrs::ram());
        for addr in [
            VIRT_RTC_BASE,
            VIRT_ACLINT_BASE,
            VIRT_PLIC_BASE,
            VIRT_UART_BASE,
        ] {
            assert_eq!(m.memory_attrs(addr), MemoryAttrs::device(), "{addr:#x}");
        }
    }

    #[test]
    fn fetch_half_requires_two_byte_alignment() {
        let mut m = mem();
        m.write(RAM, 4, 0x0000_0013).unwrap();
        assert_eq!(m.fetch_half(RAM).unwrap(), 0x0013);
        assert_eq!(m.fetch_half(RAM + 2).unwrap(), 0x0000);
        assert_eq!(m.fetch_half(RAM + 0x2000).unwrap(), 0);
        assert!(m.fetch_half(RAM + 1).is_err());
    }

    #[test]
    fn ram_bounds_are_enforced_and_whole_range_prechecks_are_precise() {
        let mut m = mem();
        for addr in [0x7fff_fffe, 0x0010_2000, RAM + VIRT_RAM_SIZE, 0] {
            assert!(m.read(addr, 4).is_err(), "read {addr:#x}");
            assert!(m.write(addr, 4, 0x1234).is_err(), "write {addr:#x}");
        }
        assert_eq!(m.read(RAM + VIRT_RAM_SIZE - 4, 4).unwrap(), 0);
        m.write(RAM + VIRT_RAM_SIZE - 2, 2, 0xbeef).unwrap();
        assert!(m.write(RAM + VIRT_RAM_SIZE - 2, 4, 0xdead_beef).is_err());
        assert_eq!(m.read(RAM + VIRT_RAM_SIZE - 2, 2).unwrap(), 0xbeef);
        assert!(
            m.load_bytes(RAM + VIRT_RAM_SIZE - 2, &[1, 2, 3, 4])
                .is_err()
        );
        assert!(m.zero_range(RAM + VIRT_RAM_SIZE - 2, 4).is_err());
        assert!(m.load_bytes(TB, &[1, 2, 3, 4]).is_err());
        assert!(m.fetch_half(RAM + VIRT_RAM_SIZE).is_err());
    }

    #[test]
    fn custom_board_injects_ram_and_test_exit_base() {
        let board = custom_board();
        let mut m = Memory::new(&board).unwrap();
        assert_eq!(m.test_exit(), None);
        assert!(m.write(RAM, 4, 1).is_err());
        m.write(0x4000_0000, 4, 0x1234_5678).unwrap();
        assert_eq!(m.read(0x4000_0000, 4).unwrap(), 0x1234_5678);
        assert!(m.write(0x4000_fffc, 8, 1).is_err());
        assert_eq!(m.memory_attrs(0x0020_0000), MemoryAttrs::device());
        assert_eq!(m.read(0x0020_0004, 4).unwrap(), 0);
        m.write(0x0020_0000, 4, 0x0001_3333).unwrap();
        assert_eq!(m.test_exit(), Some(0x0001_3333));
        assert!(m.write(0x0020_0004, 4, 0x0000_5555).is_err());
    }

    #[test]
    fn bare_board_has_no_test_exit() {
        let mut m = Memory::new(&BoardSpec::bare()).unwrap();
        assert!(m.write(TB, 4, 0x5555).is_err());
        assert!(m.read(TB, 4).is_err());
        m.write(RAM, 4, 0x1234).unwrap();
        assert_eq!(m.read(RAM, 4).unwrap(), 0x1234);
        assert_eq!(m.test_exit(), None);
    }

    #[test]
    fn load_bytes_and_zero_range_respect_board() {
        let mut m = mem();
        m.load_bytes(RAM + 0x1000, &[1, 2, 3, 4]).unwrap();
        assert_eq!(m.read(RAM + 0x1000, 4).unwrap(), 0x0403_0201);
        m.zero_range(RAM + 0x2000, 8).unwrap();
        assert_eq!(m.read(RAM + 0x2000, 8).unwrap(), 0);
        assert!(m.load_bytes(0x7fff_0000, &[1, 2]).is_err());
        assert!(m.zero_range(0x7fff_0000, 8).is_err());
    }

    #[test]
    fn aclint_timer_and_irq_lines_are_wired_to_the_hart_bus() {
        let mut m = mem();
        // Reset: mtime == mtimecmp == 0, so MTIP is asserted (matches QEMU mip=0x80).
        assert!(m.irq_lines(0).mtip);
        m.write(VIRT_ACLINT_BASE + 0x4000, 8, 100).unwrap();
        assert!(!m.irq_lines(0).mtip);
        m.tick();
        for _ in 0..99 {
            m.tick();
        }
        assert_eq!(m.read(VIRT_ACLINT_BASE + 0xbff8, 8).unwrap(), 100);
        assert!(m.irq_lines(0).mtip);
        m.write(VIRT_ACLINT_BASE, 4, 1).unwrap();
        assert!(m.irq_lines(0).msip);
        m.write(VIRT_ACLINT_BASE, 4, 0).unwrap();
        assert!(!m.irq_lines(0).msip);
    }

    #[test]
    fn uart_tx_output_and_plic_irq_routing() {
        let mut m = mem();
        m.write(VIRT_PLIC_BASE + 4 * 10, 4, 1).unwrap();
        m.write(VIRT_PLIC_BASE + 0x2080, 4, 1 << 10).unwrap();
        m.write(VIRT_UART_BASE + 1, 1, 0x02).unwrap(); // IER.THRI
        assert!(
            m.irq_lines(0).seip,
            "UART THRI should assert PLIC S context"
        );
        let claim = m.read(VIRT_PLIC_BASE + 0x201004, 4).unwrap();
        assert_eq!(claim, 10);
        assert!(!m.irq_lines(0).seip, "claim clears the pending bit");
        m.write(VIRT_PLIC_BASE + 0x201004, 4, 10).unwrap(); // complete = claim register
        assert!(m.irq_lines(0).seip, "level remains high after complete");
        m.write(VIRT_UART_BASE + 1, 1, 0).unwrap();
        assert!(!m.irq_lines(0).seip);
        m.write(VIRT_UART_BASE, 1, u64::from(b'X')).unwrap();
        assert_eq!(m.uart_output(), b"X");
    }

    #[test]
    fn backend_plan_binds_console_only_during_construction() {
        let board = BoardSpec::virt();
        let mut default = Memory::new(&board).unwrap();
        assert!(!default.ram_is_shared());
        default.write(VIRT_UART_BASE, 1, u64::from(b'A')).unwrap();
        assert_eq!(default.uart_output(), b"A");

        for selector in [
            RouteSelector::NodePath("/soc/serial@10000000".to_string()),
            RouteSelector::Alias("serial0".to_string()),
        ] {
            let plan = BackendPlan {
                bindings: vec![fabric::BackendBinding {
                    selector,
                    spec: fabric::BackendSpec::Null,
                }],
                routes: Vec::new(),
            };
            let mut memory = Memory::with_backends(&board, &plan).unwrap();
            memory.write(VIRT_UART_BASE, 1, u64::from(b'X')).unwrap();
            assert!(memory.uart_output().is_empty());
        }

        let unmatched = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: RouteSelector::NodePath("/soc/missing".to_string()),
                spec: fabric::BackendSpec::Null,
            }],
            routes: Vec::new(),
        };
        assert!(matches!(
            Memory::with_backends(&board, &unmatched),
            Err(BoardError::Backend(fabric::RouteError::UnmatchedSelector(
                _
            )))
        ));
        let local_route = BackendPlan {
            bindings: Vec::new(),
            routes: vec![fabric::RoutePlan {
                selector: RouteSelector::NodePath("/soc/serial@10000000".to_string()),
                target: fabric::RouteTarget::Local,
            }],
        };
        let mut local = Memory::with_backends(&board, &local_route).unwrap();
        local.write(VIRT_UART_BASE, 1, u64::from(b'L')).unwrap();
        assert_eq!(local.uart_output(), b"L");

        for target in [
            fabric::RouteTarget::Host(fabric::BackendSpec::Capture),
            fabric::RouteTarget::External {
                endpoint: "cosim".to_string(),
            },
        ] {
            let plan = BackendPlan {
                bindings: Vec::new(),
                routes: vec![fabric::RoutePlan {
                    selector: RouteSelector::NodePath("/soc/serial@10000000".to_string()),
                    target,
                }],
            };
            assert_eq!(
                Memory::with_backends(&board, &plan).unwrap_err(),
                BoardError::Backend(fabric::RouteError::UnsupportedRoute)
            );
        }

        // A stub external route bypasses the native model for the selected window only.
        let stub_route = BackendPlan {
            bindings: Vec::new(),
            routes: vec![fabric::RoutePlan {
                selector: RouteSelector::Window {
                    base: VIRT_UART_BASE,
                    size: 0x100,
                },
                target: fabric::RouteTarget::External {
                    endpoint: "stub".to_string(),
                },
            }],
        };
        let mut stub = Memory::with_backends(&board, &stub_route).unwrap();
        stub.write(VIRT_UART_BASE, 1, u64::from(b'S')).unwrap();
        assert_eq!(stub.read(VIRT_UART_BASE + 5, 1).unwrap(), 0);
        assert!(stub.uart_output().is_empty());
    }

    #[test]
    fn irq_storm_work_is_bounded_by_level_edges() {
        let mut m = Memory::new(&BoardSpec::virt().with_harts(MAX_HARTS as u32)).unwrap();
        let before = m.kernel_stats().plic_input_writes;
        for hart in 0..MAX_HARTS as u64 {
            m.write(VIRT_ACLINT_BASE + 4 * hart, 4, 1).unwrap();
        }
        for _ in 0..32 {
            m.write(VIRT_UART_BASE + 1, 1, 2).unwrap();
            m.tick();
        }
        let stats = m.kernel_stats();
        // Eight harts of IPI work and repeated identical UART/tick sampling produce one PLIC
        // input write: the UART's initial false -> true edge. No hart/source broadcast occurs.
        assert_eq!(stats.plic_input_writes - before, 1);
        assert_eq!(stats.device_ticks, 2 * 32);
        m.write(VIRT_UART_BASE + 1, 1, 0).unwrap();
        assert_eq!(m.kernel_stats().plic_input_writes - before, 2);
    }

    #[test]
    fn pcie_endpoint_msi_and_msix_deliver_to_m_imsic() {
        let mut m = Memory::new(&BoardSpec::virt_aia_pcie()).unwrap();
        // Enable M-level IMSIC delivery and EI 33/34.
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Machine, false, 0, 0x70, 1, u64::MAX),
            Ok(0)
        );
        assert_eq!(
            m.imsic_rmw(
                0,
                isa::Privilege::Machine,
                false,
                0,
                0xc0,
                (1u64 << 33) | (1u64 << 34),
                u64::MAX
            ),
            Ok(0)
        );
        let ecam = devices::pcie::PCIE_ECAM_BASE + (1 << 15);
        m.write(ecam + 0x10, 4, 0xffff_ffff).unwrap();
        assert_eq!(m.read(ecam + 0x10, 4).unwrap(), 0xffff_f000);
        m.write(ecam + 0x10, 4, 0x4000_0000).unwrap();
        m.write(ecam + 0x18, 4, 0xffff_ffff).unwrap();
        assert_eq!(m.read(ecam + 0x18, 4).unwrap(), 0xffff_f000);
        m.write(ecam + 0x18, 4, 0x4000_1000).unwrap();
        m.write(ecam + 0x04, 4, 0x2).unwrap();
        // MSI capability: address 0x2400_0000, data 33, enable, doorbell 0.
        m.write(ecam + 0x44, 4, 0x2400_0000).unwrap();
        m.write(ecam + 0x48, 4, 33).unwrap();
        let msi_ctrl = m.read(ecam + 0x40, 4).unwrap() | (1 << 16);
        m.write(ecam + 0x40, 4, msi_ctrl).unwrap();
        m.write(0x4000_1f00, 4, 0).unwrap();
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Machine, false, 0, 0x80, 0, 0),
            Ok(1u64 << 33)
        );
        assert!(m.irq_lines(0).meip);
        // Claiming mtopei clears the pending EI and drops meip.
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Machine, false, 0, 0x200, 0, u64::MAX),
            Ok((33u64 << 16) | 33)
        );
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Machine, false, 0, 0x80, 0, 0),
            Ok(0)
        );
        assert!(!m.irq_lines(0).meip);

        // MSI-X vector 1 -> EI 34; masking keeps the PBA pending bit and queues nothing.
        m.write(0x4000_1010, 8, 0x2400_0000).unwrap();
        m.write(0x4000_1018, 4, 34).unwrap();
        m.write(0x4000_101c, 4, 1).unwrap();
        m.write(ecam + 0x50, 4, 0x8003_0000).unwrap();
        m.write(0x4000_1f00, 4, 2).unwrap();
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Machine, false, 0, 0x80, 0, 0),
            Ok(0)
        );
        assert_eq!(m.read(0x4000_1800, 4).unwrap(), 0x2);
        m.write(0x4000_101c, 4, 0).unwrap();
        assert_eq!(m.read(0x4000_1800, 4).unwrap(), 0);
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Machine, false, 0, 0x80, 0, 0),
            Ok(1u64 << 34)
        );
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Machine, false, 0, 0x200, 0, u64::MAX),
            Ok((34u64 << 16) | 34)
        );
        // An MSI address outside every IMSIC window is discarded without error.
        m.write(ecam + 0x44, 4, 0x8000_0000).unwrap();
        m.write(0x4000_1f00, 4, 0).unwrap();
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Machine, false, 0, 0x80, 0, 0),
            Ok(0)
        );
        // The frozen virt-aia board has no PCIe window: the same access traps.
        let mut plain = Memory::new(&BoardSpec::virt_aia()).unwrap();
        assert!(plain.read(ecam, 4).is_err());
        assert!(m.debug_read(ecam, &mut [0u8; 4]).is_err());
    }

    #[test]
    fn multi_hart_irq_routing_and_aclint_plic_instances() {
        let mut m = Memory::new(&BoardSpec::virt().with_harts(2)).unwrap();
        assert_eq!(m.harts(), 2);
        assert!(m.irq_lines(0).mtip && m.irq_lines(1).mtip);
        m.write(VIRT_ACLINT_BASE + 0x4008, 8, u64::MAX).unwrap();
        assert!(m.irq_lines(0).mtip && !m.irq_lines(1).mtip);
        m.write(VIRT_ACLINT_BASE + 4, 4, 1).unwrap();
        assert!(!m.irq_lines(0).msip && m.irq_lines(1).msip);
        // Hart 1 S-mode is PLIC context 3: enable 0x2180, claim/complete 0x203004.
        m.write(VIRT_PLIC_BASE + 4 * 10, 4, 1).unwrap();
        m.write(VIRT_PLIC_BASE + 0x2180, 4, 1 << 10).unwrap();
        m.write(VIRT_UART_BASE + 1, 1, 0x02).unwrap();
        assert!(m.irq_lines(1).seip);
        assert!(!m.irq_lines(1).meip && !m.irq_lines(0).seip && !m.irq_lines(0).meip);
        assert_eq!(m.read(VIRT_PLIC_BASE + 0x203004, 4).unwrap(), 10);
        assert!(!m.irq_lines(1).seip);
        m.write(VIRT_PLIC_BASE + 0x203004, 4, 10).unwrap();
        assert!(m.irq_lines(1).seip, "still-high level re-pends on hart 1 S");
        // Out-of-range hart lines stay quiet.
        assert!(!m.irq_lines(2).msip && !m.irq_lines(2).mtip && !m.irq_lines(2).seip);
    }

    #[test]
    fn hypervisor_aia_guest_imsic_files_drive_hgeip_and_accept_virt_rmw() {
        let mut m = Memory::new(&BoardSpec::virt_hypervisor_aia()).unwrap();
        assert_eq!(m.irq_lines(0).hgeip, 0);
        // Guest file 1: eidelivery=1, eie0 bit 5, then an MSI write to page 0x1000.
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Supervisor, true, 1, 0x70, 1, u64::MAX),
            Ok(0)
        );
        assert_eq!(
            m.imsic_rmw(
                0,
                isa::Privilege::Supervisor,
                true,
                1,
                0xc0,
                1 << 5,
                u64::MAX
            ),
            Ok(0)
        );
        m.write(devices::virt::IMSIC_S_BASE + 0x1000, 4, 5).unwrap();
        let lines = m.irq_lines(0);
        assert_eq!(lines.hgeip, 1 << 1);
        assert!(!lines.seip, "guest file must not raise the host S line");
        // VGEIN 0 and guest files past the configured count are rejected.
        assert!(
            m.imsic_rmw(0, isa::Privilege::Supervisor, true, 0, 0x70, 1, u64::MAX)
                .is_err()
        );
        assert!(
            m.imsic_rmw(0, isa::Privilege::Supervisor, true, 2, 0x70, 1, u64::MAX)
                .is_err()
        );
        // Claiming through the guest topei clears the hgeip bit.
        assert_eq!(
            m.imsic_rmw(0, isa::Privilege::Supervisor, true, 1, 0x200, 1, 1),
            Ok((5 << 16) | 5)
        );
        assert_eq!(m.irq_lines(0).hgeip, 0);
        // A plain AIA board has no guest files.
        let mut plain = Memory::new(&BoardSpec::virt_aia()).unwrap();
        assert!(
            plain
                .imsic_rmw(0, isa::Privilege::Supervisor, true, 1, 0x70, 1, u64::MAX)
                .is_err()
        );
        assert_eq!(m.irq_lines(1).hgeip, 0);
    }

    #[test]
    fn hypervisor_aia_geilen7_drives_seven_guest_files_and_clears_each() {
        let mut m = Memory::new(&BoardSpec::virt_hypervisor_aia_geilen7()).unwrap();
        for guest in 1..=7u32 {
            assert_eq!(
                m.imsic_rmw(
                    0,
                    isa::Privilege::Supervisor,
                    true,
                    guest,
                    0x70,
                    1,
                    u64::MAX
                ),
                Ok(0)
            );
            assert_eq!(
                m.imsic_rmw(
                    0,
                    isa::Privilege::Supervisor,
                    true,
                    guest,
                    0xc0,
                    1u64 << guest,
                    u64::MAX
                ),
                Ok(0)
            );
            // Guest g lives on page g of the 0x8000 per-hart S window.
            m.write(
                devices::virt::IMSIC_S_BASE + 0x1000 * u64::from(guest),
                4,
                u64::from(guest),
            )
            .unwrap();
            let lines = m.irq_lines(0);
            assert_eq!(lines.hgeip, (1u64 << (guest + 1)) - 2, "guest {guest}");
            assert!(!lines.seip, "guest files keep the host S line low");
        }
        assert!(
            m.imsic_rmw(0, isa::Privilege::Supervisor, true, 8, 0x70, 1, u64::MAX)
                .is_err()
        );
        let mut remaining = 0xfeu64;
        for guest in 1..=7u32 {
            assert_eq!(
                m.imsic_rmw(0, isa::Privilege::Supervisor, true, guest, 0x200, 1, 1),
                Ok((u64::from(guest) << 16) | u64::from(guest)),
                "guest {guest} topei"
            );
            remaining &= !(1u64 << guest);
            assert_eq!(m.irq_lines(0).hgeip, remaining, "cleared guest {guest}");
        }
        assert_eq!(m.irq_lines(0).hgeip, 0);
        assert_eq!(m.irq_lines(1).hgeip, 0);
        // The guest count is part of the board geometry: a one-guest board rejects guest 2.
        let mut one = Memory::new(&BoardSpec::virt_hypervisor_aia()).unwrap();
        assert!(
            one.imsic_rmw(0, isa::Privilege::Supervisor, true, 2, 0x70, 1, u64::MAX)
                .is_err()
        );
    }

    #[test]
    fn cross_hart_reservations_invalidate_on_overlapping_writes() {
        let mut m = Memory::new(&BoardSpec::virt().with_harts(2)).unwrap();
        m.set_reservation(0, RAM + 0x1000, 4);
        m.set_reservation(1, RAM + 0x1000, 8);
        assert!(m.reservation_valid(0) && m.reservation_valid(1));
        // Non-overlapping store: only hart 0's 4-byte reservation remains.
        m.write(RAM + 0x1008, 2, 1).unwrap();
        assert!(m.reservation_valid(0) && m.reservation_valid(1));
        m.write(RAM + 0x1006, 2, 1).unwrap();
        assert!(m.reservation_valid(0) && !m.reservation_valid(1));
        m.set_reservation(1, RAM + 0x2000, 8);
        m.clear_reservation(1);
        assert!(!m.reservation_valid(1) && m.reservation_valid(0));
        // One-byte store overlapping hart 0's reservation clears it.
        m.write(RAM + 0x1002, 1, 7).unwrap();
        assert!(!m.reservation_valid(0));
        // Device writes also invalidate overlapping reservations; failed writes do not.
        m.set_reservation(0, VIRT_ACLINT_BASE, 4);
        assert!(m.write(VIRT_ACLINT_BASE, 8, 0).is_err());
        assert!(m.reservation_valid(0));
        m.write(VIRT_ACLINT_BASE, 4, 1).unwrap();
        assert!(!m.reservation_valid(0));
        // Invalid hart indices are inert.
        m.set_reservation(9, RAM, 4);
        assert!(!m.reservation_valid(9));
    }

    #[test]
    fn rtc_alarm_routes_through_plic_source_11() {
        let mut m = mem();
        m.write(VIRT_PLIC_BASE + 4 * 11, 4, 1).unwrap();
        m.write(VIRT_PLIC_BASE + 0x2080, 4, 1 << 11).unwrap();
        m.write(VIRT_RTC_BASE + 0x8, 4, 1000).unwrap();
        m.write(VIRT_RTC_BASE + 0xc, 4, 0).unwrap();
        m.write(VIRT_RTC_BASE + 0x10, 4, 1).unwrap();
        assert!(!m.irq_lines(0).seip);
        for _ in 0..10 {
            m.tick();
        }
        assert!(
            m.irq_lines(0).seip,
            "RTC alarm should assert PLIC S context"
        );
        let claim = m.read(VIRT_PLIC_BASE + 0x201004, 4).unwrap();
        assert_eq!(claim, 11);
    }

    const VIRTIO0: u64 = devices::virt::VIRTIO_MMIO_BASE;
    const FW_CFG: u64 = devices::virt::FW_CFG_BASE;
    const DESC: u64 = RAM + 0x10_0000;
    const HEADER: u64 = DESC + 0x100;
    const DATA: u64 = DESC + 0x200;
    const STATUS: u64 = DESC + 0x300;
    const AVAIL: u64 = DESC + 0x400;
    const USED: u64 = DESC + 0x500;

    fn blk_image(sectors: usize) -> Vec<u8> {
        (0..sectors * 512)
            .map(|index| ((index / 512) * 7 + 13) as u8)
            .collect()
    }

    fn descriptor(addr: u64, len: u32, flags: u16, next: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&addr.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&next.to_le_bytes());
        out
    }

    /// Lay out a classic 3-descriptor blk chain in board RAM and bring the transport at
    /// `base` to DRIVER_OK; `avail_idx` is the avail ring index this request occupies.
    fn blk_setup(
        m: &mut Memory,
        base: u64,
        req_type: u32,
        sector: u64,
        data_len: u32,
        writable: bool,
        avail_idx: u16,
    ) {
        m.load_bytes(DESC, &descriptor(HEADER, 16, 1, 1)).unwrap();
        m.load_bytes(
            DESC + 16,
            &descriptor(DATA, data_len, 1 | if writable { 2 } else { 0 }, 2),
        )
        .unwrap();
        m.load_bytes(DESC + 32, &descriptor(STATUS, 1, 2, 0))
            .unwrap();
        let mut header = Vec::new();
        header.extend_from_slice(&req_type.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        header.extend_from_slice(&sector.to_le_bytes());
        m.load_bytes(HEADER, &header).unwrap();
        m.load_bytes(AVAIL, &0u16.to_le_bytes()).unwrap();
        m.load_bytes(AVAIL + 2, &avail_idx.to_le_bytes()).unwrap();
        m.load_bytes(
            AVAIL + 4 + 2 * u64::from(avail_idx - 1),
            &0u16.to_le_bytes(),
        )
        .unwrap();
        m.write(base + 0x020, 4, 0).unwrap();
        m.write(base + 0x024, 4, 1).unwrap();
        m.write(base + 0x020, 4, 1).unwrap(); // VERSION_1
        m.write(base + 0x070, 4, 3).unwrap();
        m.write(base + 0x070, 4, 11).unwrap(); // + FEATURES_OK
        assert_eq!(m.read(base + 0x070, 4).unwrap() & 8, 8);
        m.write(base + 0x038, 4, 8).unwrap(); // queue size
        for (offset, addr) in [(0x080u64, DESC), (0x090, AVAIL), (0x0a0, USED)] {
            m.write(base + offset, 4, addr as u32 as u64).unwrap();
            m.write(base + offset + 4, 4, addr >> 32).unwrap();
        }
        m.write(base + 0x044, 4, 1).unwrap(); // ready
        m.write(base + 0x070, 4, 15).unwrap(); // + DRIVER_OK
    }

    #[test]
    fn full_board_canonical_blk_dma_pumps_through_the_bus() {
        let board = BoardSpec::virt_full();
        let plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: RouteSelector::NodePath("/soc/virtio_mmio@10001000".to_string()),
                spec: fabric::BackendSpec::CanonicalVirtioBlk {
                    image: blk_image(2),
                },
            }],
            routes: Vec::new(),
        };
        let mut m = Memory::with_backends(&board, &plan).unwrap();
        assert_eq!(m.read(VIRTIO0, 4).unwrap(), 0x7472_6976);
        assert_eq!(m.read(VIRTIO0 + 8, 4).unwrap(), 2); // DEVICE_ID = blk
        assert_eq!(m.read(VIRTIO0 + 0x100, 8).unwrap(), 2); // capacity in sectors
        // Sibling slots stay empty transports.
        assert_eq!(m.read(VIRTIO0 + 0x1000 + 8, 4).unwrap(), 0);

        m.write(VIRT_PLIC_BASE + 4, 4, 1).unwrap(); // source 1 priority
        m.write(VIRT_PLIC_BASE + 0x2080, 4, 1 << 1).unwrap();

        // IN sector 1: the notify write pumps the whole DMA chain inside the bus access.
        blk_setup(&mut m, VIRTIO0, 0, 1, 512, true, 1);
        m.write(VIRTIO0 + 0x050, 4, 0).unwrap();
        assert_eq!(m.read(DATA, 8).unwrap(), 0x1414_1414_1414_1414);
        assert_eq!(m.read(DATA + 504, 8).unwrap(), 0x1414_1414_1414_1414);
        assert_eq!(m.read(STATUS, 1).unwrap(), 0); // VIRTIO_BLK_S_OK
        assert_eq!(m.read(USED + 2, 2).unwrap(), 1); // used.idx
        assert_eq!(m.read(USED + 4, 4).unwrap(), 0); // used.ring[0].id
        assert_eq!(m.read(USED + 8, 4).unwrap(), 513); // data + status byte
        assert_eq!(m.read(VIRTIO0 + 0x060, 4).unwrap(), 1); // ISR vring bit
        assert!(m.irq_lines(0).seip);
        assert_eq!(m.read(VIRT_PLIC_BASE + 0x201004, 4).unwrap(), 1);
        m.write(VIRTIO0 + 0x064, 4, 1).unwrap(); // ISR ack
        m.write(VIRT_PLIC_BASE + 0x201004, 4, 1).unwrap(); // complete
        assert!(!m.irq_lines(0).seip);

        // OUT sector 1, then read it back through a fresh IN request.
        m.load_bytes(DATA, &[0xa5; 512]).unwrap();
        blk_setup(&mut m, VIRTIO0, 1, 1, 512, false, 2);
        m.write(VIRTIO0 + 0x050, 4, 0).unwrap();
        assert_eq!(m.read(STATUS, 1).unwrap(), 0);
        assert_eq!(m.read(USED + 2, 2).unwrap(), 2);
        assert_eq!(m.read(USED + 16, 4).unwrap(), 1); // status byte only
        m.write(VIRTIO0 + 0x064, 4, 1).unwrap();
        blk_setup(&mut m, VIRTIO0, 0, 1, 512, true, 3);
        m.write(VIRTIO0 + 0x050, 4, 0).unwrap();
        assert_eq!(m.read(DATA, 8).unwrap(), 0xa5a5_a5a5_a5a5_a5a5);
        assert_eq!(m.read(USED + 2, 2).unwrap(), 3);
    }

    #[test]
    fn virtio_irq_wires_resolve_instances_by_base() {
        let board = BoardSpec::virt_full();
        let last = VIRTIO0 + 7 * 0x1000;
        let plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: RouteSelector::NodePath("/soc/virtio_mmio@10008000".to_string()),
                spec: fabric::BackendSpec::CanonicalVirtioBlk {
                    image: blk_image(1),
                },
            }],
            routes: Vec::new(),
        };
        let mut m = Memory::with_backends(&board, &plan).unwrap();
        m.write(VIRT_PLIC_BASE + 4 * 8, 4, 1).unwrap();
        m.write(VIRT_PLIC_BASE + 0x2080, 4, 1 << 8).unwrap();
        blk_setup(&mut m, last, 0, 0, 512, true, 1);
        m.write(last + 0x050, 4, 0).unwrap();
        assert!(m.irq_lines(0).seip);
        // The wire resolves the last slot (source 8), not the first virtio instance.
        assert_eq!(m.read(VIRT_PLIC_BASE + 0x201004, 4).unwrap(), 8);
        assert_eq!(m.read(VIRTIO0 + 8, 4).unwrap(), 0);
        assert_eq!(m.read(VIRTIO0 + 0x060, 4).unwrap(), 0);

        for (spec, name) in [
            (
                fabric::BackendSpec::VhostUser {
                    socket: "/tmp/sock".into(),
                },
                "vhost-user without host backend",
            ),
            (
                fabric::BackendSpec::Capture,
                "virtio-mmio requires a canonical-blk image",
            ),
        ] {
            let plan = BackendPlan {
                bindings: vec![fabric::BackendBinding {
                    selector: RouteSelector::NodePath("/soc/virtio_mmio@10008000".to_string()),
                    spec,
                }],
                routes: Vec::new(),
            };
            assert_eq!(
                Memory::with_backends(&board, &plan).unwrap_err(),
                BoardError::Backend(fabric::RouteError::UnsupportedBackend(name))
            );
        }
    }

    #[test]
    fn fw_cfg_signature_selector_and_dma_read_on_full_board() {
        let mut m = Memory::new(&BoardSpec::virt_full()).unwrap();
        assert_eq!(m.read(FW_CFG + 0x10, 8).unwrap(), 0x4746_4320_554d_4551);
        m.write(FW_CFG + 8, 2, 0x00).unwrap(); // signature item
        for byte in b"QEMU" {
            assert_eq!(m.read(FW_CFG, 1).unwrap(), u64::from(*byte));
        }
        m.write(FW_CFG + 8, 2, 0x0500).unwrap(); // NB_CPUS, big-endian key store
        assert_eq!(m.read(FW_CFG, 2).unwrap(), 1);

        // DMA READ of the re-selected signature item into board RAM.
        let access = RAM + 0x20_0000;
        let dest = RAM + 0x20_1000;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u32.to_be_bytes()); // control = READ
        bytes.extend_from_slice(&4u32.to_be_bytes()); // length
        bytes.extend_from_slice(&dest.to_be_bytes());
        m.load_bytes(access, &bytes).unwrap();
        m.write(FW_CFG + 8, 2, 0x00).unwrap();
        m.write(FW_CFG + 0x10, 8, access.swap_bytes()).unwrap();
        assert_eq!(
            m.read(dest, 4).unwrap(),
            u64::from(u32::from_le_bytes(*b"QEMU"))
        );
        assert_eq!(m.read(access, 4).unwrap(), 0); // control written back as 0
    }

    #[test]
    fn uart_input_push_reaches_rx_fifo_and_plic() {
        let mut m = mem();
        m.write(VIRT_PLIC_BASE + 4 * 10, 4, 1).unwrap();
        m.write(VIRT_PLIC_BASE + 0x2080, 4, 1 << 10).unwrap();
        m.write(VIRT_UART_BASE + 1, 1, 0x01).unwrap(); // IER.ERBI
        assert!(!m.irq_lines(0).seip);
        m.push_uart_input(b"hi");
        assert!(m.irq_lines(0).seip);
        assert_eq!(m.read(VIRT_UART_BASE + 5, 1).unwrap() & 1, 1); // LSR.DR
        assert_eq!(m.read(VIRT_UART_BASE, 1).unwrap(), u64::from(b'h'));
        assert_eq!(m.read(VIRT_UART_BASE, 1).unwrap(), u64::from(b'i'));
        assert_eq!(m.read(VIRT_UART_BASE + 5, 1).unwrap() & 1, 0);
        assert!(!m.irq_lines(0).seip);
    }

    use crate::host::HostBinding;

    /// Inert backend for construction/validation tests on every host platform.
    struct StubBackend;

    impl fabric::VirtioBackend for StubBackend {
        fn info(&self) -> fabric::VirtioDeviceInfo {
            fabric::VirtioDeviceInfo {
                device_id: 2,
                features: 1 << 32,
                config: 1u64.to_le_bytes().to_vec(),
                queue_max: 128,
            }
        }
        fn features(&self) -> u64 {
            1 << 32
        }
        fn set_features(&mut self, _features: u64) -> Result<(), fabric::BackendError> {
            Ok(())
        }
        fn read_config(
            &self,
            _offset: u64,
            _output: &mut [u8],
        ) -> Result<(), fabric::BackendError> {
            Ok(())
        }
        fn write_config(
            &mut self,
            _offset: u64,
            _input: &[u8],
        ) -> Result<(), fabric::BackendError> {
            Ok(())
        }
        fn configure_queue(
            &mut self,
            _index: u16,
            _queue: fabric::VirtioQueue,
        ) -> Result<(), fabric::BackendError> {
            Ok(())
        }
        fn kick(&mut self, _index: u16) -> Result<(), fabric::BackendError> {
            Ok(())
        }
        fn poll(&mut self) -> Result<bool, fabric::BackendError> {
            Ok(false)
        }
        fn reset(&mut self) {}
    }

    #[derive(Debug)]
    struct StubBacking(Vec<u8>);

    impl SharedBacking for StubBacking {
        fn as_bytes(&self) -> &[u8] {
            &self.0
        }
        fn as_bytes_mut(&mut self) -> &mut [u8] {
            &mut self.0
        }
        fn clone_box(&self) -> Box<dyn SharedBacking> {
            Box::new(StubBacking(self.0.clone()))
        }
    }

    #[test]
    fn host_plan_validation_fails_closed() {
        let board = BoardSpec::virt_full();
        let selector = RouteSelector::NodePath("/soc/virtio_mmio@10001000".to_string());
        let vhost_plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: selector.clone(),
                spec: fabric::BackendSpec::VhostUser {
                    socket: "/run/simir.sock".into(),
                },
            }],
            routes: Vec::new(),
        };
        let host_binding = || HostBinding {
            selector: selector.clone(),
            backend: Box::new(StubBackend),
        };
        let frontends = FrontendPlan::default();
        // A vhost-user label without an injected backend fails closed.
        assert_eq!(
            Memory::with_host_plan(&board, &vhost_plan, &frontends, HostPlan::default(), None)
                .unwrap_err(),
            BoardError::Backend(fabric::RouteError::UnsupportedBackend(
                "vhost-user without host backend"
            ))
        );
        // Two backends for one binding are ambiguous.
        let dup = HostPlan {
            bindings: vec![host_binding(), host_binding()],
        };
        assert_eq!(
            Memory::with_host_plan(&board, &vhost_plan, &frontends, dup, None).unwrap_err(),
            BoardError::Backend(fabric::RouteError::UnsupportedBackend(
                "duplicate host backend"
            ))
        );
        // A host backend without a matching vhost-user binding is an orphan selector.
        let canonical_plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: selector.clone(),
                spec: fabric::BackendSpec::CanonicalVirtioBlk {
                    image: blk_image(1),
                },
            }],
            routes: Vec::new(),
        };
        let orphan = HostPlan {
            bindings: vec![host_binding()],
        };
        assert!(matches!(
            Memory::with_host_plan(&board, &canonical_plan, &frontends, orphan, None),
            Err(BoardError::Backend(fabric::RouteError::UnmatchedSelector(
                _
            )))
        ));
        // A shared backing is only accepted with a vhost-user binding.
        assert_eq!(
            Memory::with_host_plan(
                &board,
                &canonical_plan,
                &frontends,
                HostPlan::default(),
                Some(Box::new(StubBacking(vec![0; 4096]))),
            )
            .unwrap_err(),
            BoardError::Backend(fabric::RouteError::UnsupportedBackend(
                "shared backing requires a vhost-user binding"
            ))
        );
        // A matched pair constructs: shared RAM plus the cold backend snapshot.
        let mut ok = Memory::with_host_plan(
            &board,
            &vhost_plan,
            &frontends,
            HostPlan {
                bindings: vec![host_binding()],
            },
            None,
        )
        .unwrap();
        assert!(ok.ram_is_shared());
        assert_eq!(ok.read(VIRTIO0 + 8, 4).unwrap(), 2);
        assert_eq!(ok.read(VIRTIO0 + 0x034, 4).unwrap(), 128);
    }

    #[test]
    fn direct_page_slice_exposes_allocated_sparse_pages_only() {
        let mut m = Memory::new(&BoardSpec::virt()).unwrap();
        assert!(m.direct_page_slice(0x8000_0000).is_none());
        m.load_bytes(0x8000_0000, &[1, 2, 3, 4]).unwrap();
        let page = m.direct_page_slice(0x8000_0000).unwrap();
        assert_eq!(&page[..4], &[1, 2, 3, 4]);
        assert!(m.direct_page_slice(0x9000_0000).is_none());
    }

    #[test]
    fn direct_memory_shared_adapter_is_bit_exact_and_falls_back() {
        let board = BoardSpec::virt_full();
        let selector = RouteSelector::NodePath("/soc/virtio_mmio@10001000".to_string());
        let vhost_plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: selector.clone(),
                spec: fabric::BackendSpec::VhostUser {
                    socket: "/run/simir.sock".into(),
                },
            }],
            routes: Vec::new(),
        };
        let hosts = HostPlan {
            bindings: vec![HostBinding {
                selector,
                backend: Box::new(StubBackend),
            }],
        };
        let mut m =
            Memory::with_host_plan(&board, &vhost_plan, &FrontendPlan::default(), hosts, None)
                .unwrap();
        for tier in [
            crate::PerfTier::Default,
            crate::PerfTier::Semantic,
            crate::PerfTier::Fast,
        ] {
            m.set_perf_tier(tier);
            {
                let mut direct = m.direct_memory();
                assert!(direct.is_shared());
                assert_eq!(direct.base(), Some(RAM));
                for width in [1u32, 2, 4, 8] {
                    let addr = RAM + 0x180;
                    let value = if width == 8 {
                        0x0123_4567_89ab_cdef
                    } else {
                        (1u64 << (8 * width)) - 1
                    };
                    direct.write_le(addr, width, value).unwrap();
                    assert_eq!(direct.read_le(addr, width).unwrap(), value);
                    assert_eq!(
                        direct.shared_slice().unwrap()[(addr - RAM) as usize],
                        value as u8
                    );
                }
                direct
                    .write_le(RAM + 0xffc, 8, 0x1122_3344_5566_7788)
                    .unwrap();
                assert_eq!(
                    direct.read_le(RAM + 0xffc, 8).unwrap(),
                    0x1122_3344_5566_7788
                );
                // L2 bulk transfer and direct page view stay bit-exact on shared RAM and
                // fall back to canonical errors for invalid ranges.
                let payload: Vec<u8> = (0..=255u8).collect();
                direct.write_bytes(RAM + 0x400, &payload).unwrap();
                let mut readback = vec![0u8; payload.len()];
                direct.read_bytes(RAM + 0x400, &mut readback).unwrap();
                assert_eq!(readback, payload);
                let page = direct.page_slice(RAM + 0x400).unwrap();
                assert_eq!(&page[0x400..0x404], &payload[0..4]);
                assert!(
                    direct
                        .read_bytes(RAM + board.ram[0].size, &mut [0u8; 4])
                        .is_err()
                );
                assert!(
                    direct
                        .write_bytes(RAM + board.ram[0].size, &[0u8; 4])
                        .is_err()
                );
                // Device windows and out-of-range addresses keep canonical fallback/errors.
                assert_eq!(direct.read_le(VIRTIO0 + 8, 4).unwrap(), 2);
                assert!(direct.write_le(RAM + board.ram[0].size, 1, 0).is_err());
            }
            assert_eq!(m.read(RAM + 0x180, 8).unwrap(), 0x0123_4567_89ab_cdef);
        }
    }

    /// Build a vhost-user binding plus a loopback slave over a second memfd mapping of
    /// the board RAM; `with_backing` selects the memfd as the guest RAM backing too.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn host_plan(
        board: &BoardSpec,
        with_backing: bool,
    ) -> (BackendPlan, HostPlan, Option<Box<dyn SharedBacking>>) {
        let region = board.ram[0];
        let mem = vhost::Memfd::new(region.size).unwrap();
        let slave = vhost::Memfd::from_fd(mem.dup_fd().unwrap(), region.size).unwrap();
        let selector = RouteSelector::NodePath("/soc/virtio_mmio@10001000".to_string());
        let plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: selector.clone(),
                spec: fabric::BackendSpec::VhostUser {
                    socket: "/run/simir-loopback.sock".into(),
                },
            }],
            routes: Vec::new(),
        };
        let hosts = HostPlan {
            bindings: vec![HostBinding {
                selector,
                backend: Box::new(vhost::loopback::LoopbackBlk::new(slave, region.base, 2)),
            }],
        };
        let backing: Option<Box<dyn SharedBacking>> = if with_backing {
            Some(Box::new(mem))
        } else {
            None
        };
        (plan, hosts, backing)
    }

    /// Compare every guest-visible byte of the blk request outcome plus the IRQ state.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn assert_blk_parity(canonical: &mut Memory, host: &mut Memory) {
        for addr in (DATA..DATA + 512).step_by(8) {
            assert_eq!(
                canonical.read(addr, 8).unwrap(),
                host.read(addr, 8).unwrap(),
                "data at {addr:#x}"
            );
        }
        for (addr, width) in [
            (STATUS, 1),
            (USED + 2, 2),
            (USED + 4, 4),
            (USED + 8, 4),
            (USED + 12, 4),
            (USED + 16, 4),
            (USED + 20, 4),
            (USED + 24, 4),
            (VIRTIO0 + 0x060, 4),
            (VIRTIO0 + 0x070, 4),
        ] {
            assert_eq!(
                canonical.read(addr, width).unwrap(),
                host.read(addr, width).unwrap(),
                "register at {addr:#x}"
            );
        }
        assert_eq!(canonical.irq_lines(0).seip, host.irq_lines(0).seip);
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn host_loopback_blk_matches_canonical_blk_on_the_full_board() {
        let board = BoardSpec::virt_full();
        let canonical_plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: RouteSelector::NodePath("/soc/virtio_mmio@10001000".to_string()),
                spec: fabric::BackendSpec::CanonicalVirtioBlk {
                    image: blk_image(2),
                },
            }],
            routes: Vec::new(),
        };
        let mut canonical = Memory::with_backends(&board, &canonical_plan).unwrap();
        let (plan, hosts, backing) = host_plan(&board, true);
        let mut host =
            Memory::with_host_plan(&board, &plan, &FrontendPlan::default(), hosts, backing)
                .unwrap();
        assert!(host.ram_is_shared() && !canonical.ram_is_shared());
        // Cold register snapshot parity (queue_num_max is backend-provided: 256 vs 128).
        for (offset, width) in [
            (0x000u64, 4u32),
            (0x004, 4),
            (0x008, 4),
            (0x00c, 4),
            (0x010, 4),
            (0x100, 8),
        ] {
            assert_eq!(
                canonical.read(VIRTIO0 + offset, width).unwrap(),
                host.read(VIRTIO0 + offset, width).unwrap(),
                "cold register {offset:#x}"
            );
        }
        assert_eq!(canonical.read(VIRTIO0 + 0x034, 4).unwrap(), 256);
        assert_eq!(host.read(VIRTIO0 + 0x034, 4).unwrap(), 128);
        for m in [&mut canonical, &mut host] {
            m.write(VIRT_PLIC_BASE + 4, 4, 1).unwrap();
            m.write(VIRT_PLIC_BASE + 0x2080, 4, 1 << 1).unwrap();
        }

        // IN sector 1: canonical pumps inside the notify write; the host data plane writes
        // through its own memfd mapping and the completion IRQ lands on the next tick.
        blk_setup(&mut canonical, VIRTIO0, 0, 1, 512, true, 1);
        blk_setup(&mut host, VIRTIO0, 0, 1, 512, true, 1);
        canonical.write(VIRTIO0 + 0x050, 4, 0).unwrap();
        host.write(VIRTIO0 + 0x050, 4, 0).unwrap();
        host.tick();
        assert_blk_parity(&mut canonical, &mut host);
        assert_eq!(host.read(DATA, 8).unwrap(), 0x1414_1414_1414_1414);
        assert!(host.irq_lines(0).seip);
        assert_eq!(host.read(VIRT_PLIC_BASE + 0x201004, 4).unwrap(), 1);
        assert_eq!(canonical.read(VIRT_PLIC_BASE + 0x201004, 4).unwrap(), 1);
        for m in [&mut canonical, &mut host] {
            m.write(VIRTIO0 + 0x064, 4, 1).unwrap();
            m.write(VIRT_PLIC_BASE + 0x201004, 4, 1).unwrap();
            assert!(!m.irq_lines(0).seip);
        }

        // OUT sector 1, then read it back through a fresh IN request.
        for m in [&mut canonical, &mut host] {
            m.load_bytes(DATA, &[0xa5; 512]).unwrap();
            blk_setup(m, VIRTIO0, 1, 1, 512, false, 2);
            m.write(VIRTIO0 + 0x050, 4, 0).unwrap();
        }
        host.tick();
        assert_blk_parity(&mut canonical, &mut host);
        for m in [&mut canonical, &mut host] {
            m.write(VIRTIO0 + 0x064, 4, 1).unwrap();
            blk_setup(m, VIRTIO0, 0, 1, 512, true, 3);
            m.write(VIRTIO0 + 0x050, 4, 0).unwrap();
        }
        host.tick();
        assert_blk_parity(&mut canonical, &mut host);
        assert_eq!(host.read(DATA, 8).unwrap(), 0xa5a5_a5a5_a5a5_a5a5);

        // Guest reset stops both engines; media persists and a fresh bring-up replays
        // the same request byte-for-byte.
        for m in [&mut canonical, &mut host] {
            m.write(VIRTIO0 + 0x070, 4, 0).unwrap();
        }
        assert_blk_parity(&mut canonical, &mut host);
        for m in [&mut canonical, &mut host] {
            blk_setup(m, VIRTIO0, 0, 1, 512, true, 1);
            m.write(VIRTIO0 + 0x050, 4, 0).unwrap();
        }
        host.tick();
        assert_blk_parity(&mut canonical, &mut host);
        assert_eq!(host.read(DATA, 8).unwrap(), 0xa5a5_a5a5_a5a5_a5a5);
        assert_eq!(host.read(USED + 2, 2).unwrap(), 1);
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn sparse_heap_shared_and_memfd_backed_ram_are_byte_equivalent() {
        let board = BoardSpec::virt_full();
        let mut sparse = Memory::new(&board).unwrap();
        let (plan, hosts, _) = host_plan(&board, false);
        let mut heap_shared =
            Memory::with_host_plan(&board, &plan, &FrontendPlan::default(), hosts, None).unwrap();
        let (plan, hosts, backing) = host_plan(&board, true);
        let mut memfd =
            Memory::with_host_plan(&board, &plan, &FrontendPlan::default(), hosts, backing)
                .unwrap();
        assert!(!sparse.ram_is_shared() && heap_shared.ram_is_shared() && memfd.ram_is_shared());
        let pattern: Vec<u8> = (0..8192).map(|index| (index % 251) as u8).collect();
        for m in [&mut sparse, &mut heap_shared, &mut memfd] {
            m.load_bytes(RAM + 0x1000, &pattern).unwrap();
            m.write(RAM + 0x1ffe, 4, 0xdead_beef).unwrap(); // crosses a page boundary
            m.zero_range(RAM + 0x4000, 0x1000).unwrap();
            m.load_bytes(RAM + VIRT_RAM_SIZE - 2, &[9, 9]).unwrap();
        }
        for index in (0..8192u64).step_by(8) {
            let addr = RAM + 0x1000 + index;
            let expected = sparse.read(addr, 8).unwrap();
            assert_eq!(heap_shared.read(addr, 8).unwrap(), expected, "{addr:#x}");
            assert_eq!(memfd.read(addr, 8).unwrap(), expected, "{addr:#x}");
        }
        for (addr, width) in [
            (RAM + 0x1ffe, 4u32),
            (RAM + 0x4000, 8),
            (RAM + 0x4ff8, 8),
            (RAM + VIRT_RAM_SIZE - 2, 2),
            (RAM + 0x9000, 8),
        ] {
            let expected = sparse.read(addr, width).unwrap();
            assert_eq!(heap_shared.read(addr, width).unwrap(), expected);
            assert_eq!(memfd.read(addr, width).unwrap(), expected);
        }
        for m in [&mut sparse, &mut heap_shared, &mut memfd] {
            assert!(m.read(RAM + VIRT_RAM_SIZE, 1).is_err());
            assert!(m.write(RAM - 1, 1, 0).is_err());
        }
    }

    #[test]
    fn iommu_board_translates_dma_and_records_faults_through_the_bus() {
        let mut m = Memory::new(&BoardSpec::virt_aia_pcie_iommu()).unwrap();
        let io = devices::iommu::IOMMU_VIRT_BASE;
        let base = RAM + 0x10_0000;
        let ddt = base;
        let root = base + 0x1000;
        let l1 = base + 0x2000;
        let l0 = base + 0x3000;
        let target = base + 0x4000;
        let target2 = base + 0x5000;
        let fq = base + 0x6000;
        let cq = base + 0x7000;
        let pq = base + 0x8000;

        // Enable CQ/FQ/PQ with 16 entries each.
        for (qb, qt, csr, addr) in [
            (0x018usize, 0x024usize, 0x048usize, cq),
            (0x028, 0x034, 0x04c, fq),
            (0x038, 0x044, 0x050, pq),
        ] {
            m.write(io + qb as u64, 8, ((addr >> 12) << 10) | 3)
                .unwrap();
            m.write(io + qt as u64, 4, 0).unwrap();
            m.write(io + csr as u64, 4, 1).unwrap();
            assert_eq!(m.read(io + csr as u64, 4).unwrap(), 0x10001);
        }
        // Device context (1LVL slot 0x10 -> DDT + 0x200) and Sv39 tables.
        let mut dc = [0u8; 32];
        dc[0..8].copy_from_slice(&1u64.to_le_bytes());
        let fsc = (8u64 << 60) | (root >> 12);
        dc[24..32].copy_from_slice(&fsc.to_le_bytes());
        m.load_bytes(ddt + 0x200, &dc).unwrap();
        m.write(root, 8, ((l1 >> 12) << 10) | 1).unwrap();
        m.write(l1 + 0x400, 8, ((l0 >> 12) << 10) | 1).unwrap();
        m.write(l0, 8, ((target >> 12) << 10) | 0xd7).unwrap();
        m.write(io + 0x010, 8, ((ddt >> 12) << 10) | 2).unwrap();

        // Endpoint 00:02.0 BAR0 + command memory enable.
        let ecam = devices::pcie::PCIE_ECAM_BASE + 0x1_0000;
        m.write(ecam + 0x10, 4, 0xffff_ffff).unwrap();
        assert_eq!(m.read(ecam + 0x10, 4).unwrap(), 0xffff_f000);
        let bar = 0x4000_2000u64;
        m.write(ecam + 0x10, 4, bar).unwrap();
        m.write(ecam + 0x04, 4, 2).unwrap();
        let dma = |m: &mut Memory, gva: u64, gpa: u64, len: u32| {
            m.write(bar + 0x04, 4, gva & 0xffff_ffff).unwrap();
            m.write(bar + 0x08, 4, gva >> 32).unwrap();
            m.write(bar + 0x1c, 4, gpa & 0xffff_ffff).unwrap();
            m.write(bar + 0x20, 4, gpa >> 32).unwrap();
            m.write(bar + 0x0c, 4, u64::from(len)).unwrap();
            m.write(bar + 0x14, 4, 1).unwrap();
            assert_eq!(m.read(bar, 4).unwrap(), 0);
            m.read(bar + 0x10, 4).unwrap()
        };
        assert_eq!(dma(&mut m, 0x1000_0000, target, 8), 0);
        assert_eq!(m.read(target, 8).unwrap(), 0x1234_5678_1234_5678);
        assert_eq!(m.read(io + 0x034, 4).unwrap(), 0);

        // Unmapped IOVA faults WR_FAULT_S with a fault-queue record.
        assert_eq!(
            dma(&mut m, 0x3000_0000, 0, 4),
            u64::from(devices::pcie::DMA_ERR_TX_FAIL)
        );
        assert_eq!(m.read(io + 0x034, 4).unwrap(), 1);
        let hdr = (u64::from(devices::pcie::DMA_ENDPOINT_RID) << 40) | (3 << 34) | 15;
        assert_eq!(m.read(fq, 8).unwrap(), hdr);
        assert_eq!(m.read(fq + 16, 8).unwrap(), 0x3000_0000);
        assert_eq!(m.read(fq + 24, 8).unwrap(), 0x3000_0000);

        // Translation-request debug reuses the same walk.
        m.write(io + 0x258, 8, 0x1000_0000).unwrap();
        m.write(
            io + 0x260,
            8,
            (u64::from(devices::pcie::DMA_ENDPOINT_RID) << 40) | 1,
        )
        .unwrap();
        assert_eq!(m.read(io + 0x268, 8).unwrap(), (target >> 12) << 10);
        assert_eq!(
            m.read(io + 0x260, 8).unwrap(),
            u64::from(devices::pcie::DMA_ENDPOINT_RID) << 40
        );

        // DDTP BARE bypasses translation; endpoint MSI remains functional on dev 1.
        m.write(io + 0x010, 8, 1).unwrap();
        assert_eq!(dma(&mut m, target2, target2, 4), 0);
        assert_eq!(m.read(target2, 4).unwrap(), 0x1234_5678);

        // The IOMMU board's devices section carries the extra endpoint and IOMMU payload,
        // while the frozen PCIe-only board has neither.
        let frozen = Memory::new(&BoardSpec::virt_aia_pcie()).unwrap();
        let frozen_devices = frozen.encode_devices_section().unwrap();
        let iommu_devices = m.encode_devices_section().unwrap();
        assert_ne!(frozen_devices, iommu_devices);
        assert_eq!(iommu_devices[0], frozen_devices[0] + 1);
    }
}
