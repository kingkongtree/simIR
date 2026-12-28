// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Board descriptors: typed platform memory map and device injection for the machine.
//!
//! A board is data, not code in the hart: RAM regions, device specs, hart count and the
//! default ISA profile. The machine/memory layers consume a validated `BoardSpec`; the hart,
//! IR and timing crates never see it. Presets are data in this file; adding a board must not
//! require changes to ISA/execution code.
//!
//! Device specs and IRQ wires are data. `devices::frontends` owns compatible matching and
//! native construction; this module validates topology without embedding device behaviour.

use std::fmt;

use devices::DeviceKind;
use isa::{Extension, Profile};

pub use devices::DeviceSpec;

/// Maximum number of harts a board may configure.
pub const MAX_HARTS: u32 = fabric::MAX_HARTS as u32;

/// Page size used by the sparse RAM backing store and the default test-exit page.
pub const PAGE_SIZE: u64 = 4096;

/// Base of QEMU's RISC-V `virt` RAM.
pub const VIRT_RAM_BASE: u64 = 0x8000_0000;
/// QEMU `virt` default RAM (matches QEMU's MachineClass default of 128 MiB).
pub const VIRT_RAM_SIZE: u64 = 128 * 1024 * 1024;
/// QEMU `virt` RAM with `-m 1024` (used for real Linux boot tests).
pub const VIRT_1G_RAM_SIZE: u64 = 1024 * 1024 * 1024;
/// QEMU `virt` RAM with `-m 256` (matches the Zephyr `qemu_riscv64` SRAM window).
pub const VIRT_256M_RAM_SIZE: u64 = 256 * 1024 * 1024;
/// QEMU `virt` sifive_test finisher page (4-byte write: low 16 status, high 16 code).
pub const VIRT_TEST_EXIT_BASE: u64 = 0x0010_0000;
/// The sifive_test device occupies a 4 KiB page in QEMU's `virt` map.
pub const VIRT_TEST_EXIT_SIZE: u64 = PAGE_SIZE;
/// QEMU virt Goldfish RTC (PLIC source 11).
pub const VIRT_RTC_BASE: u64 = 0x0010_1000;
pub const VIRT_RTC_SIZE: u64 = PAGE_SIZE;
/// QEMU virt ACLINT/CLINT MSWI + MTIMER at 10 MHz (PLIC-independent).
pub const VIRT_ACLINT_BASE: u64 = 0x0200_0000;
pub const VIRT_ACLINT_SIZE: u64 = 0x1_0000;
/// QEMU virt PLIC: sources 1..=95, two contexts (M/S) per hart.
pub const VIRT_PLIC_BASE: u64 = 0x0c00_0000;
pub const VIRT_PLIC_SIZE: u64 = 0x60_0000;
pub const VIRT_PLIC_NDEV: u32 = 95;
/// QEMU virt AIA: per-hart IMSIC M/S interrupt files at 0x2400_0000 / 0x2800_0000.
pub const VIRT_IMSIC_M_BASE: u64 = 0x2400_0000;
pub const VIRT_IMSIC_S_BASE: u64 = 0x2800_0000;
pub const VIRT_IMSIC_HART_SIZE: u64 = 0x1000;
pub const VIRT_IMSIC_NUM_IDS: u32 = 0xff;
/// Supervisor guest interrupt files per hart on the `hypervisor-aia` oracle (`aia-guests=1`).
pub const VIRT_IMSIC_GUESTS: u8 = 1;
/// Supervisor guest interrupt files per hart on the `aia-guests=7` (GEILEN=7) variant.
pub const VIRT_IMSIC_GUESTS_GEILEN7: u8 = 7;
/// QEMU virt AIA: M/S APLIC domains (96 sources, 3 priority bits, MSI delivery).
pub const VIRT_APLIC_M_BASE: u64 = 0x0c00_0000;
pub const VIRT_APLIC_S_BASE: u64 = 0x0d00_0000;
pub const VIRT_APLIC_SIZE: u64 = 0x8000;
pub const VIRT_APLIC_NUM_SOURCES: u32 = 96;
pub const VIRT_APLIC_PRIO_BITS: u32 = 3;
/// QEMU virt NS16550A UART (PLIC source 10).
pub const VIRT_UART_BASE: u64 = 0x1000_0000;
pub const VIRT_UART_SIZE: u64 = 0x100;
/// `virt-accel` NPU mailbox window (free gap after the RTC) and per-region TCM size.
pub const VIRT_ACCEL_BASE: u64 = 0x0010_2000;
pub const VIRT_ACCEL_SIZE: u64 = 0x1000;
pub const VIRT_ACCEL_TCM_BYTES: u64 = 0x1000;
/// `virt-simt` GPU SIMT mailbox window (free gap after the accelerator) and shared-memory size.
pub const VIRT_SIMT_BASE: u64 = 0x0010_3000;
pub const VIRT_SIMT_SIZE: u64 = 0x1000;
pub const VIRT_SIMT_SHARED_BYTES: u64 = 0x1000;

/// Optional typed accelerator board descriptor (ADR 0036). The accelerator is not a DTB
/// device and has no CPU-visible TCM window; it is bound into the board identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelBoardSpec {
    pub base: u64,
    pub size: u64,
    pub tcm_bytes: u64,
}

/// Optional typed SIMT board descriptor (ADR 0039). The SIMT domain is not a DTB device and
/// its shared memory is device-local; it is bound into the board identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimtBoardSpec {
    pub base: u64,
    pub size: u64,
    pub shared_bytes: u64,
}

/// Contiguous RAM region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemRegion {
    pub base: u64,
    pub size: u64,
}

impl MemRegion {
    pub const fn new(base: u64, size: u64) -> Self {
        Self { base, size }
    }

    /// Exclusive end address, or None on overflow.
    pub fn end(&self) -> Option<u64> {
        self.base.checked_add(self.size)
    }

    /// True when [addr, addr+len) is fully inside this region. Zero-length ranges at the end
    /// are inside; a zero-length range outside is not.
    pub fn contains(&self, addr: u64, len: u64) -> bool {
        let Some(end) = addr.checked_add(len) else {
            return false;
        };
        let Some(self_end) = self.end() else {
            return false;
        };
        addr >= self.base && end <= self_end
    }

    /// True when the half-open ranges [base,end) intersect.
    pub fn overlaps(&self, other: &Self) -> bool {
        let (Some(a_end), Some(b_end)) = (self.end(), other.end()) else {
            return true;
        };
        self.base < b_end && other.base < a_end
    }
}

/// One level-triggered device output connected to a PLIC source. `base` identifies the
/// device instance (multi-instance frontends such as virtio-mmio share one `DeviceKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrqWire {
    pub device: DeviceKind,
    pub base: u64,
    pub source: u32,
}

/// QEMU-virt's two external device wires; direct ACLINT/PLIC hart lines are not PLIC sources.
pub fn virt_irq_wires() -> Vec<IrqWire> {
    vec![
        IrqWire {
            device: DeviceKind::Uart8250,
            base: devices::virt::UART_BASE,
            source: devices::virt::UART_IRQ,
        },
        IrqWire {
            device: DeviceKind::GoldfishRtc,
            base: devices::virt::RTC_BASE,
            source: devices::virt::RTC_IRQ,
        },
    ]
}

/// True when [addr, addr+len) is fully covered by the union of RAM regions. Adjacent
/// regions are treated as contiguous; gaps are not bridged.
pub fn regions_contain(regions: &[MemRegion], addr: u64, len: u64) -> bool {
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    if len == 0 {
        return regions
            .iter()
            .any(|r| r.base <= addr && addr <= r.end().unwrap_or(u64::MAX));
    }
    let mut cur = addr;
    while cur < end {
        let Some(region) = regions
            .iter()
            .find(|r| r.base <= cur && cur < r.end().unwrap_or(0))
        else {
            return false;
        };
        cur = region.end().unwrap_or(u64::MAX);
    }
    true
}

/// Board validation failures; treated as configuration/load errors, never guest traps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardError {
    EmptyRam,
    ZeroSizeRam { index: usize },
    RamOverflow { index: usize },
    RamOverlap { first: usize, second: usize },
    EntryOutsideRam(u64),
    DeviceZeroSize { index: usize },
    DeviceNotAligned { index: usize },
    DeviceOverflow { index: usize },
    DeviceOverlapRam { device: usize, ram: usize },
    DeviceOverlapDevice { first: usize, second: usize },
    MultipleTestExit,
    DuplicateDevice { kind: &'static str },
    InvalidHarts(u32),
    InvalidTimebase,
    UnknownIrqDevice(DeviceKind),
    InvalidIrqSource(u32),
    DuplicateIrqWire(DeviceKind),
    MissingIrqController,
    AiaRequiresProfile,
    AiaRequiresImsic,
    PcieRequiresAia,
    IommuRequiresPcie,
    PlicForbiddenWithAia,
    MixedIrqControllers,
    InvalidDeviceGeometry { index: usize, detail: &'static str },
    Backend(fabric::RouteError),
    Ram(fabric::RamError),
    DevicePathCount { paths: usize, devices: usize },
    InvalidConsole(String),
    SharedRamTopology,
    DeviceIr(devir::LowerError),
}

impl fmt::Display for BoardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BoardError::EmptyRam => write!(f, "board has no RAM regions"),
            BoardError::ZeroSizeRam { index } => write!(f, "RAM region {index} has zero size"),
            BoardError::RamOverflow { index } => write!(f, "RAM region {index} overflows u64"),
            BoardError::RamOverlap { first, second } => {
                write!(f, "RAM regions {first} and {second} overlap")
            }
            BoardError::EntryOutsideRam(entry) => {
                write!(f, "ELF entry 0x{entry:x} is outside board RAM")
            }
            BoardError::DeviceZeroSize { index } => write!(f, "device {index} has zero size"),
            BoardError::DeviceNotAligned { index } => {
                write!(
                    f,
                    "device {index} must be 4-byte aligned and a multiple of 4 bytes"
                )
            }
            BoardError::DeviceOverflow { index } => write!(f, "device {index} overflows u64"),
            BoardError::DeviceOverlapRam { device, ram } => {
                write!(f, "device {device} overlaps RAM region {ram}")
            }
            BoardError::DeviceOverlapDevice { first, second } => {
                write!(f, "devices {first} and {second} overlap")
            }
            BoardError::MultipleTestExit => {
                write!(f, "board has more than one TestExit device")
            }
            BoardError::DuplicateDevice { kind } => {
                write!(f, "board has more than one {kind} device")
            }
            BoardError::InvalidHarts(harts) => {
                write!(f, "board harts {harts} outside 1..={MAX_HARTS}")
            }
            BoardError::InvalidTimebase => write!(f, "board timebase must be non-zero"),
            BoardError::UnknownIrqDevice(kind) => {
                write!(f, "IRQ wire references absent {} device", kind.name())
            }
            BoardError::InvalidIrqSource(source) => {
                write!(f, "IRQ source {source} outside 1..={}", VIRT_PLIC_NDEV)
            }
            BoardError::DuplicateIrqWire(kind) => {
                write!(f, "duplicate IRQ wire for {} device", kind.name())
            }
            BoardError::MissingIrqController => write!(f, "IRQ wires require a PLIC or APLIC"),
            BoardError::AiaRequiresProfile => {
                write!(
                    f,
                    "AIA devices require the Smaia and Ssaia profile extensions"
                )
            }
            BoardError::AiaRequiresImsic => {
                write!(f, "Smaia/Ssaia profile requires an IMSIC device")
            }
            BoardError::PcieRequiresAia => {
                write!(f, "PCIe root complex requires the AIA IMSIC/APLIC topology")
            }
            BoardError::IommuRequiresPcie => {
                write!(f, "RISC-V IOMMU requires a PCIe root complex")
            }
            BoardError::PlicForbiddenWithAia => {
                write!(f, "PLIC is incompatible with the Smaia/Ssaia profile")
            }
            BoardError::MixedIrqControllers => {
                write!(f, "board mixes PLIC and AIA interrupt controllers")
            }
            BoardError::InvalidDeviceGeometry { index, detail } => {
                write!(f, "device {index} geometry invalid: {detail}")
            }
            BoardError::Backend(error) => error.fmt(f),
            BoardError::Ram(error) => error.fmt(f),
            BoardError::DevicePathCount { paths, devices } => {
                write!(f, "board has {paths} device paths for {devices} devices")
            }
            BoardError::InvalidConsole(path) => {
                write!(f, "console path {path:?} does not name a configured UART")
            }
            BoardError::SharedRamTopology => {
                write!(f, "shared RAM requires one contiguous, page-aligned region")
            }
            BoardError::DeviceIr(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for BoardError {}

impl From<fabric::RouteError> for BoardError {
    fn from(value: fabric::RouteError) -> Self {
        Self::Backend(value)
    }
}

impl From<fabric::RamError> for BoardError {
    fn from(value: fabric::RamError) -> Self {
        Self::Ram(value)
    }
}

impl From<devir::LowerError> for BoardError {
    fn from(value: devir::LowerError) -> Self {
        Self::DeviceIr(value)
    }
}

/// Typed board descriptor. Fields are data; `validate` enforces the invariants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardSpec {
    pub name: &'static str,
    /// Number of harts (1..=[`MAX_HARTS`]); presets default to one hart.
    pub harts: u32,
    pub ram: Vec<MemRegion>,
    pub devices: Vec<DeviceSpec>,
    /// Devicetree node paths parallel to `devices`; empty for path-free programmatic boards.
    pub device_paths: Vec<String>,
    /// `/chosen/stdout-path`, falling back to `/aliases/serial0` and then the sole UART.
    pub console_path: Option<String>,
    /// Deterministic ACLINT/RTC timebase from `/cpus/timebase-frequency`.
    pub timebase_hz: u64,
    /// Static external-device to PLIC wiring derived from devicetree interrupt properties.
    pub irq_wires: Vec<IrqWire>,
    /// Optional deterministic accelerator domain (ADR 0036); `None` keeps the board
    /// byte-identical to the frozen QEMU-compatible presets.
    pub accel: Option<AccelBoardSpec>,
    /// Optional deterministic GPU SIMT domain (ADR 0039); `None` keeps the board
    /// byte-identical to the frozen QEMU-compatible presets.
    pub simt: Option<SimtBoardSpec>,
    /// Optional PCIe root complex (ADR 0053); `None` keeps the frozen presets unchanged.
    pub pcie: Option<devices::PcieSpec>,
    /// Optional platform RISC-V IOMMU (ADR 0054); requires `pcie` and keeps all other
    /// presets byte-identical when `None`.
    pub iommu: Option<devices::IommuSpec>,
    pub default_profile: Profile,
}

/// Device list matching QEMU virt: sifive_test + RTC + ACLINT + PLIC + UART. Order is
/// stable (test-exit first) so test_exit() and diagnostics are deterministic.
pub fn virt_devices() -> Vec<DeviceSpec> {
    vec![
        DeviceSpec::TestExit {
            base: VIRT_TEST_EXIT_BASE,
            size: VIRT_TEST_EXIT_SIZE,
        },
        DeviceSpec::GoldfishRtc {
            base: VIRT_RTC_BASE,
            size: VIRT_RTC_SIZE,
        },
        DeviceSpec::Aclint {
            base: VIRT_ACLINT_BASE,
            size: VIRT_ACLINT_SIZE,
        },
        DeviceSpec::Plic {
            base: VIRT_PLIC_BASE,
            size: VIRT_PLIC_SIZE,
            ndev: VIRT_PLIC_NDEV,
        },
        DeviceSpec::Uart8250 {
            base: VIRT_UART_BASE,
            size: VIRT_UART_SIZE,
        },
    ]
}

pub fn virt_device_paths() -> Vec<String> {
    [
        "/soc/test@100000",
        "/soc/rtc@101000",
        "/soc/clint@2000000",
        "/soc/interrupt-controller@c000000",
        "/soc/serial@10000000",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// AIA oracle profile: svadu plus Smaia/Ssaia.
pub const fn aia_profile() -> Profile {
    Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia()
}

/// Device list matching QEMU virt with `-machine virt,aia=aplic-imsic`: sifive_test + RTC +
/// ACLINT + UART + M/S IMSIC + M/S APLIC (no PLIC), in frontend registry order.
pub fn virt_aia_devices(harts: u32) -> Vec<DeviceSpec> {
    use devices::virt::{
        FW_CFG_BASE, FW_CFG_SIZE, VIRTIO_MMIO_BASE, VIRTIO_MMIO_COUNT, VIRTIO_MMIO_SIZE,
        VIRTIO_MMIO_STRIDE,
    };
    let harts = harts.clamp(1, MAX_HARTS);
    let imsic_size = VIRT_IMSIC_HART_SIZE * u64::from(harts);
    let mut devices = vec![
        DeviceSpec::TestExit {
            base: VIRT_TEST_EXIT_BASE,
            size: VIRT_TEST_EXIT_SIZE,
        },
        DeviceSpec::GoldfishRtc {
            base: VIRT_RTC_BASE,
            size: VIRT_RTC_SIZE,
        },
        DeviceSpec::Aclint {
            base: VIRT_ACLINT_BASE,
            size: VIRT_ACLINT_SIZE,
        },
        DeviceSpec::Uart8250 {
            base: VIRT_UART_BASE,
            size: VIRT_UART_SIZE,
        },
        DeviceSpec::Imsic {
            base: VIRT_IMSIC_M_BASE,
            size: imsic_size,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: true,
            guests: 0,
        },
        DeviceSpec::Imsic {
            base: VIRT_IMSIC_S_BASE,
            size: imsic_size,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 0,
        },
        DeviceSpec::Aplic {
            base: VIRT_APLIC_M_BASE,
            size: VIRT_APLIC_SIZE,
            num_sources: VIRT_APLIC_NUM_SOURCES,
            iprio_bits: VIRT_APLIC_PRIO_BITS,
            msimode: true,
            mmode: true,
            children: true,
        },
        DeviceSpec::Aplic {
            base: VIRT_APLIC_S_BASE,
            size: VIRT_APLIC_SIZE,
            num_sources: VIRT_APLIC_NUM_SOURCES,
            iprio_bits: VIRT_APLIC_PRIO_BITS,
            msimode: true,
            mmode: false,
            children: false,
        },
    ];
    // QEMU's AIA virt machine still exposes fw_cfg and the eight virtio-mmio transports;
    // root-disk workloads (`root=/dev/vda`) need those transports on AIA boards too.
    devices.push(DeviceSpec::FwCfg {
        base: FW_CFG_BASE,
        size: FW_CFG_SIZE,
    });
    for slot in 0..VIRTIO_MMIO_COUNT {
        devices.push(DeviceSpec::VirtioMmio {
            base: VIRTIO_MMIO_BASE + slot * VIRTIO_MMIO_STRIDE,
            size: VIRTIO_MMIO_SIZE,
        });
    }
    devices
}

pub fn virt_aia_device_paths() -> Vec<String> {
    use devices::virt::{FW_CFG_BASE, VIRTIO_MMIO_BASE, VIRTIO_MMIO_COUNT, VIRTIO_MMIO_STRIDE};
    let mut paths: Vec<String> = [
        "/soc/test@100000",
        "/soc/rtc@101000",
        "/soc/clint@2000000",
        "/soc/serial@10000000",
        "/soc/interrupt-controller@24000000",
        "/soc/interrupt-controller@28000000",
        "/soc/interrupt-controller@c000000",
        "/soc/interrupt-controller@d000000",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    paths.push(format!("/fw-cfg@{FW_CFG_BASE:x}"));
    for slot in 0..VIRTIO_MMIO_COUNT {
        paths.push(format!(
            "/soc/virtio_mmio@{:x}",
            VIRTIO_MMIO_BASE + slot * VIRTIO_MMIO_STRIDE
        ));
    }
    paths
}

/// IRQ wires for AIA boards: basic UART/RTC plus the eight virtio-mmio transports,
/// sorted by source so a DTB round trip preserves the exact wire order.
pub fn virt_aia_irq_wires() -> Vec<IrqWire> {
    use devices::virt::{
        VIRTIO_MMIO_BASE, VIRTIO_MMIO_COUNT, VIRTIO_MMIO_IRQ_BASE, VIRTIO_MMIO_STRIDE,
    };
    let mut wires = virt_irq_wires();
    for slot in 0..VIRTIO_MMIO_COUNT {
        wires.push(IrqWire {
            device: DeviceKind::VirtioMmio,
            base: VIRTIO_MMIO_BASE + slot * VIRTIO_MMIO_STRIDE,
            source: VIRTIO_MMIO_IRQ_BASE + slot as u32,
        });
    }
    wires.sort_by_key(|wire| wire.source);
    wires
}

/// `hypervisor-aia` oracle profile: AIA plus the hypervisor extension H (ADR 0021).
pub const fn hypervisor_aia_profile() -> Profile {
    Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h()
}

/// Device list matching QEMU virt with `-machine virt,aia=aplic-imsic,aia-guests=1`:
/// the AIA devices with one supervisor guest interrupt file per hart (S IMSIC window
/// `harts * 0x2000`, M IMSIC window `harts * 0x1000`).
pub fn virt_hypervisor_aia_devices(harts: u32) -> Vec<DeviceSpec> {
    virt_hypervisor_aia_devices_with_guests(harts, VIRT_IMSIC_GUESTS)
}

/// AIA devices with `guests` supervisor guest interrupt files per hart; the S IMSIC
/// window is `harts * stride_bytes(guests)` and the M window stays `harts * 0x1000`.
fn virt_hypervisor_aia_devices_with_guests(harts: u32, guests: u8) -> Vec<DeviceSpec> {
    let harts = harts.clamp(1, MAX_HARTS);
    let mut devices = virt_aia_devices(harts);
    for device in &mut devices {
        if let DeviceSpec::Imsic {
            mmode: false,
            size,
            guests: device_guests,
            ..
        } = device
        {
            *device_guests = guests;
            *size = u64::from(harts) * devices::imsic::stride_bytes(guests);
        }
    }
    devices
}

impl BoardSpec {
    /// QEMU RISC-V `virt` with default 128 MiB RAM and the sifive_test finisher at
    /// 0x0010_0000. Used by the bare-metal guest harness and as the CLI default.
    pub fn virt() -> Self {
        Self {
            name: "virt",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_RAM_SIZE)],
            devices: virt_devices(),
            device_paths: virt_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        }
    }

    /// QEMU RISC-V `virt` with `-m 1024` (1 GiB RAM), for real Linux boot tests.
    pub fn virt_1g() -> Self {
        Self {
            name: "virt-1g",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_1G_RAM_SIZE)],
            devices: virt_devices(),
            device_paths: virt_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        }
    }

    /// QEMU RISC-V `virt` with `-m 256` (256 MiB RAM), matching the Zephyr
    /// `qemu_riscv64` image layout with the same device map as [`BoardSpec::virt`].
    pub fn virt_256m() -> Self {
        Self {
            name: "virt-256m",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_256M_RAM_SIZE)],
            devices: virt_devices(),
            device_paths: virt_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        }
    }

    /// QEMU `virt` plus the deterministic ACC-01 NPU domain at [`VIRT_ACCEL_BASE`].
    /// This is a simIR extension board: QEMU has no oracle model for the accelerator.
    pub fn virt_accel() -> Self {
        let mut board = Self::virt();
        board.name = "virt-accel";
        board.accel = Some(AccelBoardSpec {
            base: VIRT_ACCEL_BASE,
            size: VIRT_ACCEL_SIZE,
            tcm_bytes: VIRT_ACCEL_TCM_BYTES,
        });
        board
    }

    /// QEMU `virt` plus the deterministic ACC-04 GPU SIMT domain at [`VIRT_SIMT_BASE`].
    /// This is a simIR extension board: QEMU has no oracle model for the SIMT domain.
    pub fn virt_simt() -> Self {
        let mut board = Self::virt();
        board.name = "virt-simt";
        board.simt = Some(SimtBoardSpec {
            base: VIRT_SIMT_BASE,
            size: VIRT_SIMT_SIZE,
            shared_bytes: VIRT_SIMT_SHARED_BYTES,
        });
        board
    }

    /// `virt-simt` with 1 GiB RAM (`-m 1024`), for real Linux SIMT/SIMD boot gates.
    pub fn virt_simt_1g() -> Self {
        let mut board = Self::virt_simt();
        board.name = "virt-simt-1g";
        board.ram = vec![MemRegion::new(VIRT_RAM_BASE, VIRT_1G_RAM_SIZE)];
        board
    }

    /// QEMU `virt` with the full platform devices: fw_cfg plus eight virtio-mmio slots
    /// (PLIC sources 1..=8). Slots start empty; the CLI binds canonical blk images cold.
    pub fn virt_full() -> Self {
        use devices::virt::{
            FW_CFG_BASE, FW_CFG_SIZE, VIRTIO_MMIO_BASE, VIRTIO_MMIO_COUNT, VIRTIO_MMIO_IRQ_BASE,
            VIRTIO_MMIO_SIZE, VIRTIO_MMIO_STRIDE,
        };
        let mut devices = virt_devices();
        let mut device_paths = virt_device_paths();
        let mut irq_wires = virt_irq_wires();
        devices.push(DeviceSpec::FwCfg {
            base: FW_CFG_BASE,
            size: FW_CFG_SIZE,
        });
        device_paths.push(format!("/fw-cfg@{FW_CFG_BASE:x}"));
        for slot in 0..VIRTIO_MMIO_COUNT {
            let base = VIRTIO_MMIO_BASE + slot * VIRTIO_MMIO_STRIDE;
            devices.push(DeviceSpec::VirtioMmio {
                base,
                size: VIRTIO_MMIO_SIZE,
            });
            device_paths.push(format!("/soc/virtio_mmio@{base:x}"));
            irq_wires.push(IrqWire {
                device: DeviceKind::VirtioMmio,
                base,
                source: VIRTIO_MMIO_IRQ_BASE + slot as u32,
            });
        }
        Self {
            name: "virt-full",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_RAM_SIZE)],
            devices,
            device_paths,
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires,
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        }
    }

    /// RAM-only board (128 MiB at 0x8000_0000, no devices). A guest cannot terminate via
    /// test-exit here; tests that need exit install/choose a board with a finisher.
    pub fn bare() -> Self {
        Self {
            name: "bare",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_RAM_SIZE)],
            devices: Vec::new(),
            device_paths: Vec::new(),
            console_path: None,
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: Vec::new(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        }
    }

    /// QEMU RISC-V `virt` with `-machine virt,aia=aplic-imsic` and 128 MiB RAM.
    pub fn virt_aia() -> Self {
        Self {
            name: "virt-aia",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_RAM_SIZE)],
            devices: virt_aia_devices(1),
            device_paths: virt_aia_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_aia_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: aia_profile(),
        }
    }

    /// QEMU RISC-V `virt` AIA with `-m 1024` (1 GiB RAM), for Linux AIA boot tests.
    pub fn virt_aia_1g() -> Self {
        Self {
            name: "virt-aia-1g",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_1G_RAM_SIZE)],
            devices: virt_aia_devices(1),
            device_paths: virt_aia_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_aia_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: aia_profile(),
        }
    }

    /// QEMU RISC-V `virt` AIA with `aia-guests=1` and 128 MiB RAM.
    pub fn virt_hypervisor_aia() -> Self {
        Self {
            name: "virt-hypervisor-aia",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_RAM_SIZE)],
            devices: virt_hypervisor_aia_devices(1),
            device_paths: virt_aia_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_aia_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: hypervisor_aia_profile(),
        }
    }

    /// QEMU RISC-V `virt` AIA with `aia-guests=1` and `-m 1024` (1 GiB RAM), for Linux
    /// `hypervisor-aia` boot tests.
    pub fn virt_hypervisor_aia_1g() -> Self {
        Self {
            name: "virt-hypervisor-aia-1g",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_1G_RAM_SIZE)],
            devices: virt_hypervisor_aia_devices(1),
            device_paths: virt_aia_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_aia_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: hypervisor_aia_profile(),
        }
    }

    /// QEMU RISC-V `virt` AIA with `aia-guests=7` (GEILEN=7, `riscv,guest-index-bits = 3`
    /// and seven S-level guest interrupt files per hart) and 128 MiB RAM.
    pub fn virt_hypervisor_aia_geilen7() -> Self {
        Self {
            name: "virt-hypervisor-aia-geilen7",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_RAM_SIZE)],
            devices: virt_hypervisor_aia_devices_with_guests(1, VIRT_IMSIC_GUESTS_GEILEN7),
            device_paths: virt_aia_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_aia_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: hypervisor_aia_profile(),
        }
    }

    /// QEMU RISC-V `virt` AIA with `aia-guests=7` (GEILEN=7) and `-m 1024` (1 GiB RAM),
    /// for Linux gates on the GEILEN>=5 variant.
    pub fn virt_hypervisor_aia_geilen7_1g() -> Self {
        Self {
            name: "virt-hypervisor-aia-geilen7-1g",
            harts: 1,
            ram: vec![MemRegion::new(VIRT_RAM_BASE, VIRT_1G_RAM_SIZE)],
            devices: virt_hypervisor_aia_devices_with_guests(1, VIRT_IMSIC_GUESTS_GEILEN7),
            device_paths: virt_aia_device_paths(),
            console_path: Some("/soc/serial@10000000".to_string()),
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: virt_aia_irq_wires(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: hypervisor_aia_profile(),
        }
    }

    /// QEMU RISC-V `virt` AIA with the GPEX PCIe host bridge geometry and minimal
    /// pci-testdev/MSI-X endpoint (ADR 0053), 128 MiB RAM.
    pub fn virt_aia_pcie() -> Self {
        let mut board = Self::virt_aia();
        board.name = "virt-aia-pcie";
        board.pcie = Some(devices::PcieSpec::virt_default());
        board
    }

    /// `virt-aia-pcie` with `-m 1024` (1 GiB RAM), for Linux PCIe enumeration gates.
    pub fn virt_aia_pcie_1g() -> Self {
        let mut board = Self::virt_aia_1g();
        board.name = "virt-aia-pcie-1g";
        board.pcie = Some(devices::PcieSpec::virt_default());
        board
    }

    /// `virt-aia-pcie` plus the QEMU-compatible minimal RISC-V IOMMU platform device and
    /// its `00:02.0` DMA endpoint (ADR 0054), 128 MiB RAM.
    pub fn virt_aia_pcie_iommu() -> Self {
        let mut board = Self::virt_aia_pcie();
        board.name = "virt-aia-pcie-iommu";
        board.iommu = Some(devices::IommuSpec::virt_default());
        board
    }

    /// Builder helper: request `harts` harts; `validate` rejects values outside 1..=8.
    /// IMSIC windows are resized to `harts * (0x1000 << guest-index-bits)` so geometry
    /// stays consistent.
    pub fn with_harts(mut self, harts: u32) -> Self {
        if (1..=MAX_HARTS).contains(&harts) {
            for device in &mut self.devices {
                if let DeviceSpec::Imsic { size, guests, .. } = device {
                    *size = devices::imsic::stride_bytes(*guests) * u64::from(harts);
                }
            }
        }
        self.harts = harts;
        self
    }

    /// Static registry of named presets.
    pub fn names() -> &'static [&'static str] {
        &[
            "virt",
            "virt-256m",
            "virt-1g",
            "virt-full",
            "virt-aia",
            "virt-aia-1g",
            "virt-aia-pcie",
            "virt-aia-pcie-1g",
            "virt-aia-pcie-iommu",
            "virt-hypervisor-aia",
            "virt-hypervisor-aia-1g",
            "virt-hypervisor-aia-geilen7",
            "virt-hypervisor-aia-geilen7-1g",
            "virt-accel",
            "virt-simt",
            "virt-simt-1g",
            "bare",
        ]
    }

    /// Resolve a named preset; unknown names return None (CLI converts to a usage error).
    pub fn by_name(name: &str) -> Option<Self> {
        match name {
            "virt" => Some(Self::virt()),
            "virt-256m" => Some(Self::virt_256m()),
            "virt-1g" => Some(Self::virt_1g()),
            "virt-full" => Some(Self::virt_full()),
            "virt-aia" => Some(Self::virt_aia()),
            "virt-aia-1g" => Some(Self::virt_aia_1g()),
            "virt-aia-pcie" => Some(Self::virt_aia_pcie()),
            "virt-aia-pcie-1g" => Some(Self::virt_aia_pcie_1g()),
            "virt-aia-pcie-iommu" => Some(Self::virt_aia_pcie_iommu()),
            "virt-hypervisor-aia" => Some(Self::virt_hypervisor_aia()),
            "virt-hypervisor-aia-1g" => Some(Self::virt_hypervisor_aia_1g()),
            "virt-hypervisor-aia-geilen7" => Some(Self::virt_hypervisor_aia_geilen7()),
            "virt-hypervisor-aia-geilen7-1g" => Some(Self::virt_hypervisor_aia_geilen7_1g()),
            "virt-accel" => Some(Self::virt_accel()),
            "virt-simt" => Some(Self::virt_simt()),
            "virt-simt-1g" => Some(Self::virt_simt_1g()),
            "bare" => Some(Self::bare()),
            _ => None,
        }
    }

    /// Discover a board from an external flattened devicetree.
    pub fn from_dtb(bytes: &[u8]) -> Result<Self, crate::fdt::FdtError> {
        crate::fdt::board_from_dtb(bytes)
    }

    /// Validate harts, RAM/devices and overlaps. Entry-in-RAM is checked by `Machine::new`.
    pub fn validate(&self) -> Result<(), BoardError> {
        if !(1..=MAX_HARTS).contains(&self.harts) {
            return Err(BoardError::InvalidHarts(self.harts));
        }
        if !self.device_paths.is_empty() && self.device_paths.len() != self.devices.len() {
            return Err(BoardError::DevicePathCount {
                paths: self.device_paths.len(),
                devices: self.devices.len(),
            });
        }
        if let Some(path) = &self.console_path {
            let valid = self
                .device_paths
                .iter()
                .position(|candidate| candidate == path)
                .and_then(|index| self.devices.get(index))
                .is_some_and(|device| device.device_kind() == DeviceKind::Uart8250);
            if !valid {
                return Err(BoardError::InvalidConsole(path.clone()));
            }
        }
        if self.timebase_hz == 0 {
            return Err(BoardError::InvalidTimebase);
        }
        if self.ram.is_empty() {
            return Err(BoardError::EmptyRam);
        }
        for (i, r) in self.ram.iter().enumerate() {
            if r.size == 0 {
                return Err(BoardError::ZeroSizeRam { index: i });
            }
            if r.end().is_none() {
                return Err(BoardError::RamOverflow { index: i });
            }
            for (j, other) in self.ram.iter().enumerate().take(i) {
                if r.overlaps(other) {
                    return Err(BoardError::RamOverlap {
                        first: j,
                        second: i,
                    });
                }
            }
        }
        let mut test_exits = 0usize;
        let mut seen_kinds: Vec<DeviceKind> = Vec::new();
        let mut seen_aia: Vec<(DeviceKind, bool)> = Vec::new();
        for (i, d) in self.devices.iter().enumerate() {
            let (base, size) = d.base_size();
            let end = base
                .checked_add(size)
                .ok_or(BoardError::DeviceOverflow { index: i })?;
            if size == 0 {
                return Err(BoardError::DeviceZeroSize { index: i });
            }
            if base % 4 != 0 || size % 4 != 0 {
                return Err(BoardError::DeviceNotAligned { index: i });
            }
            match d {
                DeviceSpec::Imsic {
                    num_ids,
                    size,
                    mmode,
                    guests,
                    ..
                } => {
                    if *guests > devices::imsic::MAX_GUESTS || (*mmode && *guests != 0) {
                        return Err(BoardError::InvalidDeviceGeometry {
                            index: i,
                            detail: "IMSIC guests must be 0..=7 and M-level IMSICs have none",
                        });
                    }
                    // The DTB carries only `riscv,guest-index-bits`, which recovers the
                    // count as 2^bits - 1: reject guest counts that would silently
                    // reinterpret on a round trip (2, 4, 5, 6).
                    if *guests != (1u8 << devices::imsic::guest_bits(*guests)) - 1 {
                        return Err(BoardError::InvalidDeviceGeometry {
                            index: i,
                            detail: "IMSIC guests must be 2^k - 1 (0, 1, 3 or 7) to round-trip riscv,guest-index-bits",
                        });
                    }
                    if *size != u64::from(self.harts) * devices::imsic::stride_bytes(*guests) {
                        return Err(BoardError::InvalidDeviceGeometry {
                            index: i,
                            detail: "IMSIC size must be harts * (0x1000 << guest-index-bits)",
                        });
                    }
                    if !(0x7f..=0x7ff).contains(num_ids) || (num_ids & 0x7f) != 0x7f {
                        return Err(BoardError::InvalidDeviceGeometry {
                            index: i,
                            detail: "IMSIC num_ids must be 0x7f..=0x7ff with low 7 bits set",
                        });
                    }
                }
                DeviceSpec::Aplic {
                    size,
                    num_sources,
                    iprio_bits,
                    msimode,
                    ..
                } => {
                    if !(1..=1023).contains(num_sources) {
                        return Err(BoardError::InvalidDeviceGeometry {
                            index: i,
                            detail: "APLIC num_sources must be 1..=1023",
                        });
                    }
                    if !(1..=8).contains(iprio_bits) {
                        return Err(BoardError::InvalidDeviceGeometry {
                            index: i,
                            detail: "APLIC iprio_bits must be 1..=8",
                        });
                    }
                    let idc_end = 0x4000
                        + if *msimode {
                            0
                        } else {
                            u64::from(self.harts) * 32
                        };
                    if *size < idc_end {
                        return Err(BoardError::InvalidDeviceGeometry {
                            index: i,
                            detail: "APLIC window must cover all IDCs",
                        });
                    }
                }
                _ => {}
            }
            for (j, r) in self.ram.iter().enumerate() {
                if r.base < end && base < r.end().unwrap_or(u64::MAX) {
                    return Err(BoardError::DeviceOverlapRam { device: i, ram: j });
                }
            }
            for (j, other) in self.devices.iter().enumerate().take(i) {
                let (ob, oe) = other.range();
                if base < oe && ob < end {
                    return Err(BoardError::DeviceOverlapDevice {
                        first: j,
                        second: i,
                    });
                }
            }
            if matches!(d, DeviceSpec::TestExit { .. }) {
                test_exits += 1;
                if test_exits > 1 {
                    return Err(BoardError::MultipleTestExit);
                }
            } else {
                let kind = d.device_kind();
                // IMSIC/APLIC are multi-instance frontends, but at most one per privilege
                // level (M/S) may exist; everything else uses the registry singleton flag.
                if let DeviceSpec::Imsic { mmode, .. } | DeviceSpec::Aplic { mmode, .. } = d {
                    let key = (kind, *mmode);
                    if seen_aia.contains(&key) {
                        return Err(BoardError::DuplicateDevice { kind: kind.name() });
                    }
                    seen_aia.push(key);
                    seen_kinds.push(kind);
                } else {
                    // Singleton rules come from the frontend registry, not a hardcoded list:
                    // multi-instance transports (virtio-mmio) may repeat.
                    let singleton = devices::frontends()
                        .iter()
                        .find(|frontend| frontend.kind == kind)
                        .is_none_or(|frontend| frontend.singleton);
                    if singleton && seen_kinds.contains(&kind) {
                        return Err(BoardError::DuplicateDevice { kind: kind.name() });
                    }
                    seen_kinds.push(kind);
                }
            }
        }
        let has_aia = self
            .devices
            .iter()
            .any(|d| matches!(d, DeviceSpec::Imsic { .. } | DeviceSpec::Aplic { .. }));
        let plic_ndev = self.devices.iter().find_map(|device| match *device {
            DeviceSpec::Plic { ndev, .. } => Some(ndev),
            _ => None,
        });
        if has_aia && plic_ndev.is_some() {
            return Err(BoardError::MixedIrqControllers);
        }
        let has_smaia = self.default_profile.contains(Extension::Smaia);
        let has_ssaia = self.default_profile.contains(Extension::Ssaia);
        if has_aia && !(has_smaia && has_ssaia) {
            return Err(BoardError::AiaRequiresProfile);
        }
        if plic_ndev.is_some() && (has_smaia || has_ssaia) {
            return Err(BoardError::PlicForbiddenWithAia);
        }
        let aplic_sources = self.devices.iter().find_map(|device| match *device {
            DeviceSpec::Aplic {
                num_sources,
                mmode: true,
                ..
            } => Some(num_sources),
            _ => None,
        });
        let irq_controller = plic_ndev.or(aplic_sources);
        if !self.irq_wires.is_empty() && irq_controller.is_none() {
            return Err(BoardError::MissingIrqController);
        }
        let mut wired = Vec::new();
        for wire in &self.irq_wires {
            if !self
                .devices
                .iter()
                .any(|device| device.device_kind() == wire.device && device.base() == wire.base)
            {
                return Err(BoardError::UnknownIrqDevice(wire.device));
            }
            if wire.source == 0 || irq_controller.is_none_or(|limit| wire.source > limit) {
                return Err(BoardError::InvalidIrqSource(wire.source));
            }
            let instance = (wire.device, wire.base);
            if wired.contains(&instance) {
                return Err(BoardError::DuplicateIrqWire(wire.device));
            }
            wired.push(instance);
        }
        // APLIC topology matches the DTB validation: an S-level child domain needs an M-level
        // root, and an M-level root advertising children needs the S-level child domain.
        let mut aplic_m: Option<(usize, bool)> = None;
        let mut aplic_s: Option<usize> = None;
        for (i, d) in self.devices.iter().enumerate() {
            match d {
                DeviceSpec::Aplic {
                    mmode: true,
                    children,
                    ..
                } => aplic_m = Some((i, *children)),
                DeviceSpec::Aplic { mmode: false, .. } => aplic_s = Some(i),
                _ => {}
            }
        }
        if let Some((index, children)) = aplic_m {
            if children && aplic_s.is_none() {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "APLIC children require an S-level child APLIC",
                });
            }
        } else if let Some(index) = aplic_s {
            return Err(BoardError::InvalidDeviceGeometry {
                index,
                detail: "S-level APLIC requires an M-level root APLIC",
            });
        }
        // The Smaia/Ssaia instruction path needs an IMSIC to serve mireg/mtopei/stopei;
        // reject boards that would turn every IMSIC selector access into an illegal trap.
        if (has_smaia || has_ssaia)
            && !self
                .devices
                .iter()
                .any(|d| matches!(d, DeviceSpec::Imsic { .. }))
        {
            return Err(BoardError::AiaRequiresImsic);
        }
        if let Some(accel) = self.accel {
            let index = self.devices.len();
            if accel.size < ::accel::MIN_WINDOW_SIZE
                || !accel.size.is_multiple_of(4)
                || !accel.base.is_multiple_of(4)
                || accel.base.checked_add(accel.size).is_none()
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "accelerator window must be 4-byte aligned, >= 0x68 bytes and not overflow",
                });
            }
            if accel.tcm_bytes == 0
                || !accel.tcm_bytes.is_multiple_of(4)
                || accel.tcm_bytes > ::accel::TCM_MAX_BYTES
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "accelerator TCM size must be non-zero, 4-byte aligned and <= 1 MiB",
                });
            }
            let end = accel.base + accel.size;
            for (j, r) in self.ram.iter().enumerate() {
                if r.base < end && accel.base < r.end().unwrap_or(u64::MAX) {
                    return Err(BoardError::DeviceOverlapRam {
                        device: index,
                        ram: j,
                    });
                }
            }
            for (j, other) in self.devices.iter().enumerate() {
                let (ob, oe) = other.range();
                if accel.base < oe && ob < end {
                    return Err(BoardError::DeviceOverlapDevice {
                        first: j,
                        second: index,
                    });
                }
            }
        }
        if let Some(simt) = self.simt {
            let index = self.devices.len();
            if simt.size < ::simt::MIN_WINDOW_SIZE
                || !simt.size.is_multiple_of(4)
                || !simt.base.is_multiple_of(4)
                || simt.base.checked_add(simt.size).is_none()
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "SIMT window must be 4-byte aligned, >= 0x50 bytes and not overflow",
                });
            }
            if simt.shared_bytes == 0
                || !simt.shared_bytes.is_multiple_of(4)
                || simt.shared_bytes > ::simt::SHARED_MAX_BYTES
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "SIMT shared memory must be non-zero, 4-byte aligned and <= 1 MiB",
                });
            }
            let end = simt.base + simt.size;
            if let Some(accel) = self.accel
                && accel.base < end
                && simt.base < accel.base + accel.size
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "SIMT window overlaps accelerator window",
                });
            }
            for (j, r) in self.ram.iter().enumerate() {
                if r.base < end && simt.base < r.end().unwrap_or(u64::MAX) {
                    return Err(BoardError::DeviceOverlapRam {
                        device: index,
                        ram: j,
                    });
                }
            }
            for (j, other) in self.devices.iter().enumerate() {
                let (ob, oe) = other.range();
                if simt.base < oe && ob < end {
                    return Err(BoardError::DeviceOverlapDevice {
                        first: j,
                        second: index,
                    });
                }
            }
        }
        if let Some(pcie) = self.pcie {
            let index = self.devices.len();
            if !has_aia {
                return Err(BoardError::PcieRequiresAia);
            }
            let windows = [
                ("ecam", pcie.ecam_base, pcie.ecam_size, 0x10_0000u64),
                ("mmio32", pcie.mmio32_base, pcie.mmio32_size, 0x1000),
                ("mmio64", pcie.mmio64_base, pcie.mmio64_size, 0x1000),
                ("pio", pcie.pio_base, pcie.pio_size, 0x1000),
            ];
            for (name, base, size, align) in windows {
                if size == 0
                    || !size.is_multiple_of(align)
                    || !base.is_multiple_of(align)
                    || base.checked_add(size).is_none()
                {
                    return Err(BoardError::InvalidDeviceGeometry {
                        index,
                        detail: "PCIe window must be aligned, non-zero and not overflow",
                    });
                }
                let end = base + size;
                if let Some(a) = self.accel
                    && a.base < end
                    && base < a.base + a.size
                {
                    return Err(BoardError::InvalidDeviceGeometry {
                        index,
                        detail: "PCIe window overlaps accelerator window",
                    });
                }
                if let Some(s) = self.simt
                    && s.base < end
                    && base < s.base + s.size
                {
                    return Err(BoardError::InvalidDeviceGeometry {
                        index,
                        detail: "PCIe window overlaps SIMT window",
                    });
                }
                for r in &self.ram {
                    if r.base < end && base < r.end().unwrap_or(u64::MAX) {
                        return Err(BoardError::DeviceOverlapRam {
                            device: index,
                            ram: 0,
                        });
                    }
                }
                for other in &self.devices {
                    let (ob, oe) = other.range();
                    if base < oe && ob < end {
                        return Err(BoardError::DeviceOverlapDevice {
                            first: 0,
                            second: index,
                        });
                    }
                }
                let _ = name;
            }
            for i in 0..windows.len() {
                for j in 0..i {
                    let (_, ab, asz, _) = windows[i];
                    let (_, bb, bsz, _) = windows[j];
                    if ab < bb + bsz && bb < ab + asz {
                        return Err(BoardError::InvalidDeviceGeometry {
                            index,
                            detail: "PCIe windows overlap each other",
                        });
                    }
                }
            }
        }
        if let Some(iommu) = self.iommu {
            let index = self.devices.len();
            let Some(pcie) = self.pcie else {
                return Err(BoardError::IommuRequiresPcie);
            };
            if iommu.size == 0
                || !iommu.size.is_multiple_of(0x1000)
                || !iommu.base.is_multiple_of(0x1000)
                || iommu.base.checked_add(iommu.size).is_none()
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "IOMMU window must be 4 KiB aligned, non-zero and not overflow",
                });
            }
            let end = iommu.base + iommu.size;
            if let Some(a) = self.accel
                && a.base < end
                && iommu.base < a.base + a.size
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "IOMMU window overlaps accelerator window",
                });
            }
            if let Some(s) = self.simt
                && s.base < end
                && iommu.base < s.base + s.size
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "IOMMU window overlaps SIMT window",
                });
            }
            for r in &self.ram {
                if r.base < end && iommu.base < r.end().unwrap_or(u64::MAX) {
                    return Err(BoardError::DeviceOverlapRam {
                        device: index,
                        ram: 0,
                    });
                }
            }
            for other in &self.devices {
                let (ob, oe) = other.range();
                if iommu.base < oe && ob < end {
                    return Err(BoardError::DeviceOverlapDevice {
                        first: 0,
                        second: index,
                    });
                }
            }
            for (_, base, size, _) in [
                (0, pcie.ecam_base, pcie.ecam_size, 0u64),
                (0, pcie.mmio32_base, pcie.mmio32_size, 0),
                (0, pcie.mmio64_base, pcie.mmio64_size, 0),
                (0, pcie.pio_base, pcie.pio_size, 0),
            ] {
                if iommu.base < base + size && base < end {
                    return Err(BoardError::InvalidDeviceGeometry {
                        index,
                        detail: "IOMMU window overlaps a PCIe window",
                    });
                }
            }
            let sources = aplic_sources.unwrap_or(0);
            if iommu.irq_base == 0
                || iommu
                    .irq_base
                    .checked_add(3)
                    .is_none_or(|last| last > sources)
            {
                return Err(BoardError::InvalidDeviceGeometry {
                    index,
                    detail: "IOMMU interrupt sources exceed the APLIC source count",
                });
            }
        }
        Ok(())
    }

    /// True when [addr, addr+len) is fully covered by the union of RAM regions.
    pub fn ram_contains(&self, addr: u64, len: u64) -> bool {
        regions_contain(&self.ram, addr, len)
    }

    /// The single test-exit device range, if configured.
    pub fn test_exit(&self) -> Option<(u64, u64)> {
        self.devices.iter().find_map(|d| match *d {
            DeviceSpec::TestExit { base, size } => Some((base, base.saturating_add(size))),
            _ => None,
        })
    }

    /// First configured device of a given kind's (base, size), if any.
    pub fn device_range(&self, kind: &str) -> Option<(u64, u64)> {
        self.devices
            .iter()
            .find(|d| d.kind() == kind)
            .map(|d| d.base_size())
    }

    /// Supervisor guest interrupt files per hart (QEMU `aia-guests`; GEILEN = this value).
    pub fn s_imsic_geilen(&self) -> u8 {
        self.devices
            .iter()
            .find_map(|d| match *d {
                DeviceSpec::Imsic {
                    mmode: false,
                    guests,
                    ..
                } => Some(guests),
                _ => None,
            })
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom() -> BoardSpec {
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
            default_profile: Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        }
    }

    #[test]
    fn presets_validate_and_have_expected_maps() {
        for board in [
            BoardSpec::virt(),
            BoardSpec::virt_256m(),
            BoardSpec::virt_1g(),
            BoardSpec::virt_full(),
            BoardSpec::virt_aia(),
            BoardSpec::virt_aia_1g(),
            BoardSpec::virt_aia_pcie(),
            BoardSpec::virt_aia_pcie_1g(),
            BoardSpec::virt_aia_pcie_iommu(),
            BoardSpec::virt_hypervisor_aia(),
            BoardSpec::virt_hypervisor_aia_1g(),
            BoardSpec::virt_hypervisor_aia_geilen7(),
            BoardSpec::virt_hypervisor_aia_geilen7_1g(),
            BoardSpec::virt_accel(),
            BoardSpec::virt_simt(),
            BoardSpec::virt_simt_1g(),
            BoardSpec::bare(),
        ] {
            board.validate().unwrap();
            assert!(board.ram_contains(VIRT_RAM_BASE, 4));
        }
        let q = BoardSpec::virt();
        assert_eq!(
            q.test_exit(),
            Some((VIRT_TEST_EXIT_BASE, VIRT_TEST_EXIT_BASE + PAGE_SIZE))
        );
        assert!(!q.ram_contains(VIRT_RAM_BASE + VIRT_RAM_SIZE, 1));
        assert!(q.ram_contains(VIRT_RAM_BASE + VIRT_RAM_SIZE - 1, 1));
        let g = BoardSpec::virt_1g();
        assert!(g.ram_contains(VIRT_RAM_BASE + VIRT_RAM_SIZE, 4));
        let m = BoardSpec::virt_256m();
        assert_eq!(m.ram.len(), 1);
        assert_eq!(m.ram[0], MemRegion::new(VIRT_RAM_BASE, VIRT_256M_RAM_SIZE));
        assert_eq!(m.devices, q.devices);
        assert_eq!(m.device_paths, q.device_paths);
        assert_eq!(m.default_profile, q.default_profile);
        assert!(!m.ram_contains(VIRT_RAM_BASE + VIRT_256M_RAM_SIZE, 1));
        assert!(m.ram_contains(VIRT_RAM_BASE + VIRT_256M_RAM_SIZE - 1, 1));
        assert_eq!(BoardSpec::bare().test_exit(), None);
        assert_eq!(BoardSpec::by_name("virt-1g").unwrap(), g);
        assert_eq!(BoardSpec::by_name("virt-256m").unwrap(), m);
        assert!(BoardSpec::by_name("nope").is_none());
        assert_eq!(BoardSpec::names().len(), 17);
        assert_eq!(
            BoardSpec::by_name("virt-aia-pcie").unwrap(),
            BoardSpec::virt_aia_pcie()
        );
        assert_eq!(
            BoardSpec::by_name("virt-aia-pcie-1g").unwrap(),
            BoardSpec::virt_aia_pcie_1g()
        );
        assert_eq!(
            BoardSpec::by_name("virt-aia-pcie-iommu").unwrap(),
            BoardSpec::virt_aia_pcie_iommu()
        );
        assert_eq!(
            BoardSpec::by_name("virt-accel").unwrap(),
            BoardSpec::virt_accel()
        );
        assert_eq!(
            BoardSpec::by_name("virt-simt").unwrap(),
            BoardSpec::virt_simt()
        );
        assert_eq!(
            BoardSpec::by_name("virt-simt-1g").unwrap(),
            BoardSpec::virt_simt_1g()
        );
        let full = BoardSpec::virt_full();
        assert_eq!(full.devices.len(), 14);
        assert_eq!(full.device_paths.len(), 14);
        assert_eq!(full.irq_wires.len(), 10);
        assert_eq!(full.device_range("fw-cfg"), Some((0x1010_0000, 0x18)));
        assert_eq!(
            full.device_range("virtio-mmio"),
            Some((0x1000_1000, 0x1000))
        );
        assert_eq!(BoardSpec::by_name("virt-full").unwrap(), full);
        assert_eq!(
            BoardSpec::by_name("virt-aia").unwrap(),
            BoardSpec::virt_aia()
        );
        assert_eq!(
            BoardSpec::by_name("virt-aia-1g").unwrap(),
            BoardSpec::virt_aia_1g()
        );
        assert_eq!(
            BoardSpec::by_name("virt-hypervisor-aia").unwrap(),
            BoardSpec::virt_hypervisor_aia()
        );
        assert_eq!(
            BoardSpec::by_name("virt-hypervisor-aia-1g").unwrap(),
            BoardSpec::virt_hypervisor_aia_1g()
        );
        assert_eq!(
            BoardSpec::by_name("virt-hypervisor-aia-geilen7").unwrap(),
            BoardSpec::virt_hypervisor_aia_geilen7()
        );
        assert_eq!(
            BoardSpec::by_name("virt-hypervisor-aia-geilen7-1g").unwrap(),
            BoardSpec::virt_hypervisor_aia_geilen7_1g()
        );
    }

    #[test]
    fn pcie_presets_validate_and_preserve_frozen_boards() {
        let pcie = BoardSpec::virt_aia_pcie();
        assert_eq!(pcie.pcie, Some(devices::PcieSpec::virt_default()));
        assert_eq!(pcie.default_profile, aia_profile());
        assert_eq!(pcie.devices, BoardSpec::virt_aia().devices);
        assert_eq!(pcie.device_paths, BoardSpec::virt_aia().device_paths);
        assert_eq!(pcie.ram, BoardSpec::virt_aia().ram);
        let pcie_1g = BoardSpec::virt_aia_pcie_1g();
        assert_eq!(pcie_1g.pcie, Some(devices::PcieSpec::virt_default()));
        assert_eq!(pcie_1g.ram[0].size, VIRT_1G_RAM_SIZE);
        assert_eq!(BoardSpec::virt_aia().pcie, None);
        assert_eq!(BoardSpec::virt().pcie, None);

        // PCIe requires the AIA topology: a PLIC virt board cannot host MSI routing.
        let mut non_aia = BoardSpec::virt();
        non_aia.pcie = Some(devices::PcieSpec::virt_default());
        assert_eq!(non_aia.validate(), Err(BoardError::PcieRequiresAia));

        // Geometry failures fail closed: zero/unaligned windows, RAM/device overlap, and
        // mutually overlapping windows.
        let mut bad = BoardSpec::virt_aia_pcie();
        if let Some(spec) = &mut bad.pcie {
            spec.ecam_size = 0x800;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::InvalidDeviceGeometry { .. })
        ));
        let mut bad = BoardSpec::virt_aia_pcie();
        if let Some(spec) = &mut bad.pcie {
            spec.mmio32_base = VIRT_RAM_BASE;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::DeviceOverlapRam { .. })
        ));
        let mut bad = BoardSpec::virt_aia_pcie();
        if let Some(spec) = &mut bad.pcie {
            spec.pio_base = devices::pcie::PCIE_MMIO32_BASE;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::InvalidDeviceGeometry { .. })
        ));
        let mut bad = BoardSpec::virt_aia_pcie();
        if let Some(spec) = &mut bad.pcie {
            spec.mmio32_base = 0x1000_0000;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::DeviceOverlapDevice { .. })
        ));
    }

    #[test]
    fn iommu_preset_validates_and_rejects_bad_topology() {
        let board = BoardSpec::virt_aia_pcie_iommu();
        assert_eq!(board.name, "virt-aia-pcie-iommu");
        assert_eq!(board.iommu, Some(devices::IommuSpec::virt_default()));
        assert_eq!(board.pcie, Some(devices::PcieSpec::virt_default()));
        assert_eq!(board.default_profile, aia_profile());
        assert_eq!(board.devices, BoardSpec::virt_aia().devices);
        assert_eq!(board.device_paths, BoardSpec::virt_aia().device_paths);
        assert_eq!(board.ram, BoardSpec::virt_aia().ram);
        assert_eq!(BoardSpec::virt_aia_pcie().iommu, None);
        assert_eq!(BoardSpec::virt_aia().iommu, None);

        let mut bad = BoardSpec::virt_aia();
        bad.iommu = Some(devices::IommuSpec::virt_default());
        assert_eq!(bad.validate(), Err(BoardError::IommuRequiresPcie));

        let mut bad = BoardSpec::virt_aia_pcie_iommu();
        if let Some(spec) = &mut bad.iommu {
            spec.size = 0x800;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::InvalidDeviceGeometry { .. })
        ));
        let mut bad = BoardSpec::virt_aia_pcie_iommu();
        if let Some(spec) = &mut bad.iommu {
            spec.base = VIRT_RAM_BASE;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::DeviceOverlapRam { .. })
        ));
        let mut bad = BoardSpec::virt_aia_pcie_iommu();
        if let Some(spec) = &mut bad.iommu {
            spec.base = VIRT_UART_BASE;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::DeviceOverlapDevice { .. })
        ));
        let mut bad = BoardSpec::virt_aia_pcie_iommu();
        if let Some(spec) = &mut bad.iommu {
            spec.base = devices::pcie::PCIE_ECAM_BASE;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::InvalidDeviceGeometry { .. })
        ));
        let mut bad = BoardSpec::virt_aia_pcie_iommu();
        if let Some(spec) = &mut bad.iommu {
            spec.irq_base = VIRT_APLIC_NUM_SOURCES;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::InvalidDeviceGeometry { .. })
        ));
        let mut bad = BoardSpec::virt_aia_pcie_iommu();
        if let Some(spec) = &mut bad.iommu {
            spec.irq_base = 0;
        }
        assert!(matches!(
            bad.validate(),
            Err(BoardError::InvalidDeviceGeometry { .. })
        ));
    }

    #[test]
    fn aia_presets_validate_and_enforce_topology() {
        let aia = BoardSpec::virt_aia();
        assert_eq!(aia.devices.len(), 17);
        assert_eq!(aia.device_paths.len(), 17);
        assert_eq!(aia.irq_wires.len(), 10);
        assert_eq!(aia.default_profile, aia_profile());
        assert!(aia.default_profile.contains(Extension::Smaia));
        assert!(aia.default_profile.contains(Extension::Ssaia));
        assert!(
            !aia.devices
                .iter()
                .any(|d| matches!(d, DeviceSpec::Plic { .. }))
        );
        assert_eq!(
            aia.device_range("imsic"),
            Some((VIRT_IMSIC_M_BASE, VIRT_IMSIC_HART_SIZE))
        );
        let two = aia.clone().with_harts(2);
        two.validate().unwrap();
        let imsic_sizes: Vec<u64> = two
            .devices
            .iter()
            .filter_map(|d| match *d {
                DeviceSpec::Imsic { size, .. } => Some(size),
                _ => None,
            })
            .collect();
        assert_eq!(imsic_sizes, vec![0x2000, 0x2000]);

        // AIA devices require Smaia+Ssaia; PLIC is forbidden with them; mixing fails.
        let mut bad_profile = aia.clone();
        bad_profile.default_profile = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert_eq!(bad_profile.validate(), Err(BoardError::AiaRequiresProfile));
        let mut plic_aia_profile = BoardSpec::virt();
        plic_aia_profile.default_profile = aia_profile();
        assert_eq!(
            plic_aia_profile.validate(),
            Err(BoardError::PlicForbiddenWithAia)
        );
        let mut mixed = aia.clone();
        mixed
            .devices
            .retain(|d| !matches!(d, DeviceSpec::Aplic { mmode: true, .. }));
        mixed.devices.push(DeviceSpec::Plic {
            base: VIRT_APLIC_M_BASE,
            size: VIRT_APLIC_SIZE,
            ndev: VIRT_PLIC_NDEV,
        });
        assert_eq!(mixed.validate(), Err(BoardError::MixedIrqControllers));

        // Duplicate privilege levels and inconsistent AIA geometry fail closed.
        let mut dup = aia.clone();
        dup.devices.push(DeviceSpec::Imsic {
            base: 0x3000_0000,
            size: VIRT_IMSIC_HART_SIZE,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: true,
            guests: 0,
        });
        dup.device_paths
            .push("/soc/interrupt-controller@30000000".to_string());
        assert_eq!(
            dup.validate(),
            Err(BoardError::DuplicateDevice { kind: "imsic" })
        );
        let mut bad_size = aia.clone();
        bad_size.devices[4] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_M_BASE,
            size: 0x2000,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: true,
            guests: 0,
        };
        assert!(matches!(
            bad_size.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 4, .. })
        ));
        let mut bad_ids = aia.clone();
        bad_ids.devices[4] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_M_BASE,
            size: VIRT_IMSIC_HART_SIZE,
            num_ids: 0x80,
            mmode: true,
            guests: 0,
        };
        assert!(matches!(
            bad_ids.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 4, .. })
        ));
        let mut bad_sources = aia.clone();
        bad_sources.devices[6] = DeviceSpec::Aplic {
            base: VIRT_APLIC_M_BASE,
            size: VIRT_APLIC_SIZE,
            num_sources: 0,
            iprio_bits: VIRT_APLIC_PRIO_BITS,
            msimode: true,
            mmode: true,
            children: true,
        };
        assert!(matches!(
            bad_sources.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 6, .. })
        ));
        let mut small_window = aia.clone();
        small_window.devices[6] = DeviceSpec::Aplic {
            base: VIRT_APLIC_M_BASE,
            size: 0x1000,
            num_sources: VIRT_APLIC_NUM_SOURCES,
            iprio_bits: VIRT_APLIC_PRIO_BITS,
            msimode: true,
            mmode: true,
            children: true,
        };
        assert!(matches!(
            small_window.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 6, .. })
        ));
        let mut no_child = aia.clone();
        no_child
            .devices
            .retain(|d| !matches!(d, DeviceSpec::Aplic { mmode: false, .. }));
        no_child.device_paths.pop();
        assert!(matches!(
            no_child.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 6, .. })
        ));
        let mut orphan_child = aia.clone();
        orphan_child
            .devices
            .retain(|d| !matches!(d, DeviceSpec::Aplic { mmode: true, .. }));
        orphan_child.device_paths.pop();
        orphan_child.irq_wires.clear();
        assert!(matches!(
            orphan_child.validate(),
            Err(BoardError::InvalidDeviceGeometry { .. })
        ));
        let mut no_imsic = aia.clone();
        no_imsic
            .devices
            .retain(|d| !matches!(d, DeviceSpec::Imsic { .. }));
        no_imsic.device_paths.pop();
        no_imsic.device_paths.pop();
        assert_eq!(no_imsic.validate(), Err(BoardError::AiaRequiresImsic));

        // Without an M-level APLIC there is no source domain for the UART/RTC wires.
        let mut no_root = aia.clone();
        no_root
            .devices
            .retain(|d| !matches!(d, DeviceSpec::Aplic { mmode: true, .. }));
        no_root.device_paths.pop();
        assert_eq!(no_root.validate(), Err(BoardError::MissingIrqController));
        let mut bad_wire = aia.clone();
        bad_wire.irq_wires[0].source = VIRT_APLIC_NUM_SOURCES + 1;
        assert_eq!(
            bad_wire.validate(),
            Err(BoardError::InvalidIrqSource(VIRT_APLIC_NUM_SOURCES + 1))
        );
    }

    #[test]
    fn hypervisor_aia_preset_adds_one_guest_file_per_hart() {
        let hv = BoardSpec::virt_hypervisor_aia();
        hv.validate().unwrap();
        assert_eq!(hv.default_profile, hypervisor_aia_profile());
        assert!(hv.default_profile.contains(Extension::H));
        assert!(hv.default_profile.contains(Extension::Smaia));
        assert!(hv.default_profile.contains(Extension::Ssaia));
        assert!(
            !hv.devices
                .iter()
                .any(|d| matches!(d, DeviceSpec::Plic { .. }))
        );
        let imsics = |board: &BoardSpec| -> Vec<(bool, u8, u64)> {
            board
                .devices
                .iter()
                .filter_map(|d| match *d {
                    DeviceSpec::Imsic {
                        mmode,
                        guests,
                        size,
                        ..
                    } => Some((mmode, guests, size)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(imsics(&hv), vec![(true, 0, 0x1000), (false, 1, 0x2000)]);
        let two = hv.clone().with_harts(2);
        two.validate().unwrap();
        assert_eq!(imsics(&two), vec![(true, 0, 0x2000), (false, 1, 0x4000)]);
        // M-level guest files and inconsistent S geometry fail closed.
        let mut m_guest = hv.clone();
        m_guest.devices[4] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_M_BASE,
            size: VIRT_IMSIC_HART_SIZE,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: true,
            guests: 1,
        };
        assert!(matches!(
            m_guest.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 4, .. })
        ));
        let mut bad_stride = hv.clone();
        bad_stride.devices[5] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_S_BASE,
            size: VIRT_IMSIC_HART_SIZE,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 1,
        };
        assert!(matches!(
            bad_stride.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 5, .. })
        ));
        let mut too_many = hv.clone();
        too_many.devices[5] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_S_BASE,
            size: 0x2000,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 8,
        };
        assert!(matches!(
            too_many.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 5, .. })
        ));
        // Guest counts that do not round-trip riscv,guest-index-bits fail closed even
        // when the window stride matches; 2^k - 1 counts are accepted.
        for (gaps, size) in [(2u8, 0x4000u64), (5u8, 0x8000u64)] {
            let mut lossy = hv.clone();
            lossy.devices[5] = DeviceSpec::Imsic {
                base: VIRT_IMSIC_S_BASE,
                size,
                num_ids: VIRT_IMSIC_NUM_IDS,
                mmode: false,
                guests: gaps,
            };
            assert!(matches!(
                lossy.validate(),
                Err(BoardError::InvalidDeviceGeometry { index: 5, .. })
            ));
        }
        let mut three_guests = hv.clone();
        three_guests.devices[5] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_S_BASE,
            size: 0x4000,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 3,
        };
        three_guests.validate().unwrap();
        let mut seven_guests = hv.clone();
        seven_guests.devices[5] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_S_BASE,
            size: 0x8000,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 7,
        };
        seven_guests.validate().unwrap();
    }

    #[test]
    fn hypervisor_aia_geilen7_preset_exposes_seven_guest_files() {
        let hv = BoardSpec::virt_hypervisor_aia_geilen7();
        let hv_1g = BoardSpec::virt_hypervisor_aia_geilen7_1g();
        hv.validate().unwrap();
        hv_1g.validate().unwrap();
        assert_eq!(hv.default_profile, hypervisor_aia_profile());
        assert_eq!(hv_1g.default_profile, hypervisor_aia_profile());
        assert_eq!(hv.s_imsic_geilen(), 7);
        assert_eq!(hv_1g.s_imsic_geilen(), 7);
        let imsics = |board: &BoardSpec| -> Vec<(bool, u8, u64)> {
            board
                .devices
                .iter()
                .filter_map(|d| match *d {
                    DeviceSpec::Imsic {
                        mmode,
                        guests,
                        size,
                        ..
                    } => Some((mmode, guests, size)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(imsics(&hv), vec![(true, 0, 0x1000), (false, 7, 0x8000)]);
        assert_eq!(imsics(&hv_1g), imsics(&hv));
        let two = hv.clone().with_harts(2);
        two.validate().unwrap();
        assert_eq!(imsics(&two), vec![(true, 0, 0x2000), (false, 7, 0x10000)]);
        // The frozen one-guest presets stay unchanged.
        let frozen = BoardSpec::virt_hypervisor_aia();
        assert_eq!(frozen.s_imsic_geilen(), 1);
        assert_eq!(imsics(&frozen), vec![(true, 0, 0x1000), (false, 1, 0x2000)]);
        // A mismatched window and an out-of-range guest count fail closed.
        let mut bad_stride = hv.clone();
        bad_stride.devices[5] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_S_BASE,
            size: 0x4000,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 7,
        };
        assert!(matches!(
            bad_stride.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 5, .. })
        ));
        let mut too_many = hv.clone();
        too_many.devices[5] = DeviceSpec::Imsic {
            base: VIRT_IMSIC_S_BASE,
            size: 0x10000,
            num_ids: VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 8,
        };
        assert!(matches!(
            too_many.validate(),
            Err(BoardError::InvalidDeviceGeometry { index: 5, .. })
        ));
    }

    #[test]
    fn adjacent_ram_regions_are_contiguous_for_accesses() {
        let b = BoardSpec {
            name: "adjacent-ram",
            harts: 1,
            ram: vec![
                MemRegion::new(0x8000_0000, 0x1000),
                MemRegion::new(0x8000_1000, 0x1000),
            ],
            devices: Vec::new(),
            device_paths: Vec::new(),
            console_path: None,
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: Vec::new(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        };
        b.validate().unwrap();
        assert!(b.ram_contains(0x8000_0ffc, 8));
        assert!(!b.ram_contains(0x8000_2000, 1));
        // A gap cannot be bridged.
        let gapped = BoardSpec {
            name: "gapped",
            harts: 1,
            ram: vec![
                MemRegion::new(0x8000_0000, 0x1000),
                MemRegion::new(0x8000_2000, 0x1000),
            ],
            devices: Vec::new(),
            device_paths: Vec::new(),
            console_path: None,
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: Vec::new(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: b.default_profile,
        };
        gapped.validate().unwrap();
        assert!(!gapped.ram_contains(0x8000_0ffc, 8));
    }

    #[test]
    fn custom_board_is_data() {
        let b = custom();
        b.validate().unwrap();
        assert_eq!(b.test_exit(), Some((0x0020_0000, 0x0020_1000)));
        assert!(b.ram_contains(0x4000_0000, 0x1_0000));
        assert!(!b.ram_contains(0x8000_0000, 4));
    }

    #[test]
    fn harts_default_to_one_and_validate_range() {
        for board in [BoardSpec::virt(), BoardSpec::virt_1g(), BoardSpec::bare()] {
            assert_eq!(board.harts, 1);
        }
        let two = BoardSpec::virt().with_harts(2);
        assert_eq!(two.harts, 2);
        two.validate().unwrap();
        let max = BoardSpec::virt().with_harts(MAX_HARTS);
        max.validate().unwrap();
        for bad in [0, MAX_HARTS + 1, u32::MAX] {
            let board = BoardSpec::virt().with_harts(bad);
            assert_eq!(board.validate(), Err(BoardError::InvalidHarts(bad)));
        }
        assert_eq!(
            BoardError::InvalidHarts(0).to_string(),
            "board harts 0 outside 1..=8"
        );
    }

    #[test]
    fn validation_fails_closed() {
        let mut b = BoardSpec::virt();
        b.ram.clear();
        assert_eq!(b.validate(), Err(BoardError::EmptyRam));
        let mut b = BoardSpec::virt();
        b.ram[0].size = 0;
        assert_eq!(b.validate(), Err(BoardError::ZeroSizeRam { index: 0 }));
        let mut b = BoardSpec::virt();
        b.ram.push(MemRegion::new(VIRT_RAM_BASE, 0x1000));
        assert!(matches!(b.validate(), Err(BoardError::RamOverlap { .. })));
        let mut b = BoardSpec::virt();
        b.ram[0].base = u64::MAX - 0x100;
        b.ram[0].size = 0x1000;
        assert_eq!(b.validate(), Err(BoardError::RamOverflow { index: 0 }));
        let mut b = BoardSpec::virt();
        b.devices[0] = DeviceSpec::TestExit {
            base: 0x8000_0000,
            size: 0x1000,
        };
        assert!(matches!(
            b.validate(),
            Err(BoardError::DeviceOverlapRam { .. })
        ));
        let mut b = BoardSpec::virt();
        b.devices.push(DeviceSpec::TestExit {
            base: 0x0020_0000,
            size: 0x1000,
        });
        b.device_paths.push("/soc/test@200000".to_string());
        assert_eq!(b.validate(), Err(BoardError::MultipleTestExit));
        let mut b = BoardSpec::virt();
        b.devices[0] = DeviceSpec::TestExit {
            base: 0x0010_0002,
            size: 0x1000,
        };
        assert_eq!(b.validate(), Err(BoardError::DeviceNotAligned { index: 0 }));
        // Base+size overflow is reported as overflow, not misalignment.
        let mut b = BoardSpec::virt();
        b.devices[0] = DeviceSpec::TestExit {
            base: u64::MAX - 3,
            size: 8,
        };
        assert_eq!(b.validate(), Err(BoardError::DeviceOverflow { index: 0 }));
        let mut b = BoardSpec::virt();
        b.devices[0] = DeviceSpec::TestExit {
            base: 0x0010_0000,
            size: 0,
        };
        assert_eq!(b.validate(), Err(BoardError::DeviceZeroSize { index: 0 }));
        let mut b = BoardSpec::virt();
        b.console_path = Some("/soc/rtc@101000".to_string());
        assert_eq!(
            b.validate(),
            Err(BoardError::InvalidConsole("/soc/rtc@101000".to_string()))
        );
    }
}
