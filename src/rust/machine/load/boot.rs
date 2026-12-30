// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Linux boot layout, OpenSBI fw_dynamic ABI and boot run loop.
//!
//! The boot layout follows QEMU virt's placement (hw/riscv/boot.c): firmware at RAM base,
//! kernel at RAM base + 2 MiB, initrd at kernel_base + min(ram/2, 512 MiB), DTB at
//! ram_end - 2 MiB (2 MiB aligned), plus one reserved page for fw_dynamic_info just below
//! the kernel. All ranges are validated to fit RAM and not overlap; assets stay external
//! and are passed in as borrowed bytes by the caller. No host paths, clocks or env switches
//! live here.

use std::fmt;

use fabric::BackendPlan;
use hart::Hart;
use ir::event::EventSink;
use isa::{Extension, Profile};

use crate::board::{BoardSpec, DeviceSpec, MemRegion, PAGE_SIZE, VIRT_RAM_BASE};
use crate::checkpoint::CheckpointError;
use crate::dtb::{
    AiaConfig, ClintConfig, DtbConfig, InitrdRange, PlicConfig, RtcConfig, SerialConfig,
    TestConfig, build_dtb,
};
use crate::machine::{Machine, MachineError, SmpMachine, StepOutcome};
use crate::memory::Memory;

/// QEMU virt boot placement for a 2 MiB-aligned kernel (Ram base + 2 MiB).
pub const KERNEL_OFFSET: u64 = 0x0020_0000;
/// QEMU virt DTB alignment/size ceiling (ram_end - 2 MiB).
pub const DTB_ALIGN: u64 = 0x0020_0000;
/// Maximum initrd offset from the kernel (QEMU: min(ram/2, 512 MiB)).
pub const INITRD_MAX_OFFSET: u64 = 512 * 1024 * 1024;

/// OpenSBI fw_dynamic ABI constants (include/sbi/fw_dynamic.h, boot_opensbi.h).
pub const FW_DYNAMIC_INFO_MAGIC: u64 = 0x4942_534f; // "OSBI"
pub const FW_DYNAMIC_INFO_VERSION: u64 = 2;
pub const FW_DYNAMIC_NEXT_MODE_S: u64 = 1;
/// fw_dynamic_info is six little-endian 64-bit words on RV64.
pub const FW_DYNAMIC_INFO_BYTES: usize = 48;

/// Default QEMU-virt Linux command line used by the L2 boot gate.
pub const LINUX_BOOTARGS: &str = "console=ttyS0 rdinit=/init";
/// Marker for the init handoff (L2 gate); callers pass this to the run loop.
pub const RUN_INIT_MARKER: &str = "Run /init as init process";
/// Kernel failure strings the L2 boot gates treat as fatal if seen in serial output.
pub const LINUX_FORBIDDEN: &[&str] = &[
    "Kernel panic",
    "Unable to mount root",
    "Oops",
    "Unable to handle kernel",
    "No working init found",
    "VFS: Cannot open root device",
    "Failed to execute /init",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootError {
    /// A board/region requirement failed (message names the range).
    Layout(String),
    /// The board is invalid for boot (delegated to BoardError display).
    Board(String),
    /// Assets do not fit or overlap the boot layout; message includes both ranges.
    Fit(String),
    /// A load/step failed after layout validation.
    Machine(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BootError::Layout(m)
            | BootError::Board(m)
            | BootError::Fit(m)
            | BootError::Machine(m) => {
                write!(f, "{m}")
            }
        }
    }
}

impl std::error::Error for BootError {}

/// One physical boot region; end is exclusive and checked for overflow at construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootRegion {
    pub name: &'static str,
    pub base: u64,
    pub size: u64,
}

impl BootRegion {
    pub const fn new(name: &'static str, base: u64, size: u64) -> Self {
        Self { name, base, size }
    }

    pub fn end(&self) -> Option<u64> {
        self.base.checked_add(self.size)
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        match (self.end(), other.end()) {
            (Some(a), Some(b)) => self.base < b && other.base < a,
            _ => true,
        }
    }
}

/// Validated boot layout for one board and the exact firmware/kernel/initrd/DTB sizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootLayout {
    pub ram: MemRegion,
    pub firmware: BootRegion,
    pub kernel: BootRegion,
    pub initrd: BootRegion,
    pub dtb: BootRegion,
    pub info: BootRegion,
}

impl BootLayout {
    /// QEMU virt placement for the given board and asset sizes. Mirrors QEMU's boot.c:
    /// firmware at RAM base, kernel at RAM base + 2 MiB, initrd at
    /// kernel + min(ram/2, 512 MiB), DTB at align_down(ram_end - dtb_size, 2 MiB).
    /// fw_dynamic_info gets the page immediately below the kernel. Fails closed unless
    /// every region is inside RAM, non-overlapping, and the firmware/kernel fit before
    /// their successors.
    pub fn virt(
        board: &BoardSpec,
        fw_size: u64,
        kernel_size: u64,
        initrd_size: u64,
        dtb_size: u64,
    ) -> Result<Self, BootError> {
        if board.ram.len() != 1 {
            return Err(BootError::Layout(
                "boot layout requires exactly one contiguous RAM region".into(),
            ));
        }
        let ram = board.ram[0];
        let ram_end = ram
            .end()
            .ok_or_else(|| BootError::Layout("RAM region overflows".into()))?;
        if ram.base != VIRT_RAM_BASE {
            return Err(BootError::Layout(format!(
                "boot layout expects RAM at 0x{VIRT_RAM_BASE:x}, got 0x{:x}",
                ram.base
            )));
        }
        if fw_size == 0 || kernel_size == 0 {
            return Err(BootError::Layout(
                "firmware and kernel images must be non-empty".into(),
            ));
        }
        if dtb_size == 0 || dtb_size > DTB_ALIGN {
            return Err(BootError::Layout(format!(
                "DTB size {dtb_size} must be in 1..={DTB_ALIGN}"
            )));
        }
        let fw_base = ram.base;
        let kernel_base = ram.base + KERNEL_OFFSET;
        let info_base = kernel_base
            .checked_sub(PAGE_SIZE)
            .ok_or_else(|| BootError::Layout("info page underflows kernel base".into()))?;
        let initrd_base = kernel_base
            .checked_add(ram.size.min(2 * INITRD_MAX_OFFSET) / 2)
            .or_else(|| kernel_base.checked_add(ram.size / 2))
            .ok_or_else(|| BootError::Layout("initrd address overflows".into()))?;
        let dtb_base = (ram_end - dtb_size) / DTB_ALIGN * DTB_ALIGN;
        let regions = [
            BootRegion::new("firmware", fw_base, fw_size),
            BootRegion::new("info", info_base, PAGE_SIZE),
            BootRegion::new("kernel", kernel_base, kernel_size),
            BootRegion::new("initrd", initrd_base, initrd_size),
            BootRegion::new("dtb", dtb_base, dtb_size),
        ];
        for r in &regions {
            let end = r
                .end()
                .ok_or_else(|| BootError::Fit(format!("{} overflows", r.name)))?;
            if end > ram_end {
                return Err(BootError::Fit(format!(
                    "{} [0x{:x}, 0x{end:x}) exceeds RAM end 0x{ram_end:x}",
                    r.name, r.base
                )));
            }
        }
        for i in 0..regions.len() {
            for j in (i + 1)..regions.len() {
                if regions[i].overlaps(&regions[j]) {
                    return Err(BootError::Fit(format!(
                        "{} [0x{:x}, 0x{:x}) overlaps {} [0x{:x}, 0x{:x})",
                        regions[i].name,
                        regions[i].base,
                        regions[i].end().unwrap_or(0),
                        regions[j].name,
                        regions[j].base,
                        regions[j].end().unwrap_or(0)
                    )));
                }
            }
        }
        if initrd_size == 0 {
            return Err(BootError::Layout(
                "initrd image must be non-empty for the UP gate".into(),
            ));
        }
        Ok(Self {
            ram,
            firmware: regions[0],
            info: regions[1],
            kernel: regions[2],
            initrd: regions[3],
            dtb: regions[4],
        })
    }

    /// All five boot regions, including the always-reserved info page, for tests/diagnostics.
    pub fn regions(&self) -> [BootRegion; 5] {
        [self.firmware, self.info, self.kernel, self.initrd, self.dtb]
    }
}

/// OpenSBI fw_dynamic_info v2 (little-endian, six u64 words) passed in a2 at firmware entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FwDynamicInfo {
    pub magic: u64,
    pub version: u64,
    pub next_addr: u64,
    pub next_mode: u64,
    pub options: u64,
    pub boot_hart: u64,
}

impl FwDynamicInfo {
    /// Boot Linux/next stage in S-mode at kernel_base on hart 0 (QEMU values).
    pub const fn boot_smode(kernel_base: u64) -> Self {
        Self {
            magic: FW_DYNAMIC_INFO_MAGIC,
            version: FW_DYNAMIC_INFO_VERSION,
            next_addr: kernel_base,
            next_mode: FW_DYNAMIC_NEXT_MODE_S,
            options: 0,
            boot_hart: 0,
        }
    }

    pub fn to_bytes(self) -> [u8; FW_DYNAMIC_INFO_BYTES] {
        let mut out = [0u8; FW_DYNAMIC_INFO_BYTES];
        for (i, word) in [
            self.magic,
            self.version,
            self.next_addr,
            self.next_mode,
            self.options,
            self.boot_hart,
        ]
        .into_iter()
        .enumerate()
        {
            out[i * 8..(i + 1) * 8].copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

/// Build the deterministic boot DTB for a validated layout and board. The tree is derived
/// from the board device specs (UART/RTC/PLIC/CLINT/test-exit), the layout's RAM/initrd range
/// and the caller's bootargs; QEMU-only devices (PCIe/virtio/fw_cfg/flash) are omitted.
pub fn dtb_for_layout(
    board: &BoardSpec,
    layout: &BootLayout,
    bootargs: &str,
) -> Result<Vec<u8>, BootError> {
    let dev = |kind: &str| -> Result<(u64, u64), BootError> {
        board
            .device_range(kind)
            .ok_or_else(|| BootError::Layout(format!("board lacks required {kind} device")))
    };
    let (uart_base, uart_size) = dev("uart8250")?;
    let (test_base, test_size) = dev("test-exit")?;
    let (rtc_base, rtc_size) = dev("goldfish-rtc")?;
    let (aclint_base, aclint_size) = dev("aclint")?;
    let has_aia = board
        .devices
        .iter()
        .any(|d| matches!(d, DeviceSpec::Imsic { .. } | DeviceSpec::Aplic { .. }));
    let mut cfg = DtbConfig {
        ram_base: layout.ram.base,
        ram_size: layout.ram.size,
        harts: board.harts,
        bootargs: bootargs.to_string(),
        initrd: Some(InitrdRange::new(
            layout.initrd.base,
            layout.initrd.base + layout.initrd.size,
        )),
        serial: SerialConfig {
            base: uart_base,
            size: uart_size,
            ..SerialConfig::default()
        },
        test: TestConfig {
            base: test_base,
            size: test_size,
        },
        rtc: RtcConfig {
            base: rtc_base,
            size: rtc_size,
            ..RtcConfig::default()
        },
        clint: ClintConfig {
            base: aclint_base,
            size: aclint_size,
            ..ClintConfig::default()
        },
        ..DtbConfig::virt_1g()
    };
    if has_aia {
        cfg.aia = Some(aia_config_from_board(board)?);
    } else {
        let (plic_base, plic_size) = dev("plic")?;
        cfg.plic = PlicConfig {
            base: plic_base,
            size: plic_size,
            ..PlicConfig::default()
        };
    }
    if let Some(pcie) = board.pcie {
        cfg.pci = Some(crate::dtb::PciConfig {
            ecam_base: pcie.ecam_base,
            ecam_size: pcie.ecam_size,
            mmio32_base: pcie.mmio32_base,
            mmio32_size: pcie.mmio32_size,
            mmio64_base: pcie.mmio64_base,
            mmio64_size: pcie.mmio64_size,
            pio_base: pcie.pio_base,
            pio_size: pcie.pio_size,
        });
    }
    if let Some(iommu) = board.iommu {
        cfg.iommu = Some(crate::dtb::IommuConfig {
            base: iommu.base,
            size: iommu.size,
            irq_base: iommu.irq_base,
        });
    }
    // Platform devices beyond the base virt set (virt-full): fw_cfg and virtio-mmio
    // transports are emitted from the board specs so a disk-backed Linux boot can probe
    // the same windows the memory model lowers. Base boards emit nothing here.
    for device in &board.devices {
        match *device {
            DeviceSpec::FwCfg { base, size } => {
                cfg.fw_cfg = Some(crate::dtb::FwCfgConfig { base, size });
            }
            DeviceSpec::VirtioMmio { base, size } => {
                let irq = board
                    .irq_wires
                    .iter()
                    .find(|wire| wire.device == device.device_kind() && wire.base == base)
                    .map_or(0, |wire| wire.source);
                cfg.virtio_mmio
                    .push(crate::dtb::VirtioMmioConfig { base, size, irq });
            }
            _ => {}
        }
    }
    // Profile-selected extensions beyond the base set are advertised in the CPU node; the
    // frozen base profile emits the default list byte-for-byte unchanged
    // (ADR 0015, ADR 0017, ADR 0019, ADR 0020).
    for ext in [
        (Extension::Sstc, "sstc"),
        (Extension::Zicntr, "zicntr"),
        (Extension::Zihpm, "zihpm"),
        (Extension::Svadu, "svadu"),
        (Extension::Smaia, "smaia"),
        (Extension::Ssaia, "ssaia"),
        (Extension::H, "h"),
        (Extension::Zbkb, "zbkb"),
        (Extension::Zbkc, "zbkc"),
        (Extension::Zbkx, "zbkx"),
        (Extension::Zknd, "zknd"),
        (Extension::Zkne, "zkne"),
        (Extension::Zknh, "zknh"),
        (Extension::Zksed, "zksed"),
        (Extension::Zksh, "zksh"),
        (Extension::Zbc, "zbc"),
        (Extension::Zicond, "zicond"),
        (Extension::Zihintpause, "zihintpause"),
        (Extension::Zihintntl, "zihintntl"),
        (Extension::Zimop, "zimop"),
        (Extension::Zacas, "zacas"),
        (Extension::Svpbmt, "svpbmt"),
        (Extension::Svinval, "svinval"),
        (Extension::Svade, "svade"),
        (Extension::Svvptc, "svvptc"),
        (Extension::Zicbom, "zicbom"),
        (Extension::Zicboz, "zicboz"),
        (Extension::Zicbop, "zicbop"),
        (Extension::Sdtrig, "sdtrig"),
        (Extension::Sdext, "sdext"),
    ] {
        if board.default_profile.contains(ext.0) {
            cfg.isa_extensions.push(ext.1.to_string());
        }
    }
    // CMO block-size properties (QEMU 11.1.3 default 64 bytes) appear only with the
    // corresponding cmo-profile extension; frozen boards keep byte-identical DTBs.
    if board.default_profile.contains(Extension::Zicbom) {
        cfg.cbom_block_size = Some(64);
    }
    if board.default_profile.contains(Extension::Zicboz) {
        cfg.cboz_block_size = Some(64);
    }
    if board.default_profile.contains(Extension::Zicbop) {
        cfg.cbop_block_size = Some(64);
    }
    if board.default_profile.contains(Extension::V) {
        // Full V: advertise the single-letter `v` right after the base letters and
        // the implied Zve* set in QEMU 11.1.3 DT order (`v=true`, ADR 0035).
        let pos = cfg
            .isa_extensions
            .iter()
            .position(|e| e == "c")
            .map_or(cfg.isa_extensions.len(), |i| i + 1);
        cfg.isa_extensions.insert(pos, "v".to_string());
        for ext in ["zve32f", "zve32x", "zve64f", "zve64d", "zve64x"] {
            cfg.isa_extensions.push(ext.to_string());
        }
    } else if board.default_profile.contains(Extension::Zve64x) {
        // Zve64x implies Zve32x; advertise both (matching the QEMU 11.1.3 DT for
        // `-cpu ...,zve64x=true`, probed at ADR 0025 slice S0).
        cfg.isa_extensions.push("zve32x".to_string());
        cfg.isa_extensions.push("zve64x".to_string());
    }
    Ok(build_dtb(&cfg))
}

/// Derive the AIA DTB geometry from an AIA board's IMSIC/APLIC specs; any missing or
/// inconsistent device fails closed.
fn aia_config_from_board(board: &BoardSpec) -> Result<AiaConfig, BootError> {
    let imsic = |mmode: bool| -> Result<(u64, u64, u32, u8), BootError> {
        board
            .devices
            .iter()
            .find_map(|d| match *d {
                DeviceSpec::Imsic {
                    base,
                    size,
                    num_ids,
                    mmode: m,
                    guests,
                } if m == mmode => Some((base, size, num_ids, guests)),
                _ => None,
            })
            .ok_or_else(|| {
                BootError::Layout(format!(
                    "board lacks required {} IMSIC device",
                    if mmode { "M-level" } else { "S-level" }
                ))
            })
    };
    let aplic = |mmode: bool| -> Result<(u64, u64, u32), BootError> {
        board
            .devices
            .iter()
            .find_map(|d| match *d {
                DeviceSpec::Aplic {
                    base,
                    size,
                    num_sources,
                    mmode: m,
                    ..
                } if m == mmode => Some((base, size, num_sources)),
                _ => None,
            })
            .ok_or_else(|| {
                BootError::Layout(format!(
                    "board lacks required {} APLIC device",
                    if mmode { "M-level" } else { "S-level" }
                ))
            })
    };
    let (imsic_m_base, imsic_m_size, imsic_m_ids, imsic_m_guests) = imsic(true)?;
    let (imsic_s_base, imsic_s_size, imsic_s_ids, imsic_s_guests) = imsic(false)?;
    let (aplic_m_base, aplic_m_size, aplic_m_sources) = aplic(true)?;
    let (aplic_s_base, aplic_s_size, aplic_s_sources) = aplic(false)?;
    let harts = u64::from(board.harts.max(1));
    let m_stride = imsic_m_size / harts;
    let s_guest_bits = devices::imsic::guest_bits(imsic_s_guests);
    if imsic_m_size % harts != 0
        || imsic_m_guests != 0
        || imsic_s_ids != imsic_m_ids
        || imsic_s_size != (m_stride << s_guest_bits) * harts
    {
        return Err(BootError::Layout(
            "board IMSIC geometry is inconsistent".into(),
        ));
    }
    if aplic_s_size != aplic_m_size || aplic_s_sources != aplic_m_sources {
        return Err(BootError::Layout(
            "board APLIC geometry is inconsistent".into(),
        ));
    }
    Ok(AiaConfig {
        imsic_m_base,
        imsic_s_base,
        imsic_hart_size: m_stride,
        imsic_s_guest_bits: s_guest_bits,
        imsic_num_ids: imsic_m_ids,
        aplic_m_base,
        aplic_s_base,
        aplic_size: aplic_m_size,
        aplic_num_sources: aplic_m_sources,
    })
}

/// Prepare a QEMU-virt boot: resolve the layout (including the DTB region), generate the
/// deterministic DTB with the initrd range and bootargs, then recompute the layout for the
/// exact DTB size. Fails if the DTB placement would move (only possible on odd layouts).
pub fn prepare_boot(
    board: &BoardSpec,
    firmware: &[u8],
    kernel: &[u8],
    initrd: &[u8],
    bootargs: &str,
) -> Result<(BootLayout, Vec<u8>), BootError> {
    prepare_boot_from_sizes(
        board,
        firmware.len() as u64,
        kernel.len() as u64,
        initrd.len() as u64,
        bootargs,
    )
}

/// Same as prepare_boot but from asset sizes only (for callers that only need layout/DTB,
/// such as the QEMU gate, which passes the same generated DTB to both engines).
pub fn prepare_boot_from_sizes(
    board: &BoardSpec,
    fw_size: u64,
    kernel_size: u64,
    initrd_size: u64,
    bootargs: &str,
) -> Result<(BootLayout, Vec<u8>), BootError> {
    let provisional = BootLayout::virt(board, fw_size, kernel_size, initrd_size, DTB_ALIGN)?;
    let dtb = dtb_for_layout(board, &provisional, bootargs)?;
    let layout = BootLayout::virt(board, fw_size, kernel_size, initrd_size, dtb.len() as u64)?;
    if layout.dtb.base != provisional.dtb.base {
        return Err(BootError::Layout(format!(
            "DTB placement moved from 0x{:x} to 0x{:x} after generation",
            provisional.dtb.base, layout.dtb.base
        )));
    }
    Ok((layout, dtb))
}

/// Borrowed boot assets; caller owns file data and DTB bytes.
#[derive(Debug, Clone, Copy)]
pub struct BootImage<'a> {
    pub firmware: &'a [u8],
    pub kernel: &'a [u8],
    pub initrd: &'a [u8],
    pub dtb: &'a [u8],
}

/// Bytes of a [`BootIdentity`] descriptor: four `len u64 LE + SHA-256` entries.
pub const BOOT_DESCRIPTOR_LEN: usize = 160;
const BOOT_DESCRIPTOR_DOMAIN: &[u8] = b"simir-boot-v1\0";

/// Canonical identity of the four boot assets (firmware, kernel, initrd, DTB).
///
/// The descriptor is four 40-byte entries (`len u64 LE + sha256`); the digest is SHA-256
/// over the domain tag `simir-boot-v1\0` and the descriptor. Boot checkpoints store the
/// descriptor in the `boot` section and the digest in the header image field, so restoring
/// against different boot assets fails closed (`BootMismatch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootIdentity {
    descriptor: [u8; BOOT_DESCRIPTOR_LEN],
    digest: [u8; 32],
}

impl BootIdentity {
    /// Derive the identity from the exact asset bytes handed to [`BootMachine::new`].
    pub fn from_image(image: &BootImage<'_>) -> Self {
        let mut descriptor = [0u8; BOOT_DESCRIPTOR_LEN];
        for (index, bytes) in [image.firmware, image.kernel, image.initrd, image.dtb]
            .into_iter()
            .enumerate()
        {
            let offset = index * 40;
            descriptor[offset..offset + 8].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            descriptor[offset + 8..offset + 40].copy_from_slice(&crate::sha256::sha256(bytes));
        }
        Self {
            descriptor,
            digest: boot_digest(&descriptor),
        }
    }

    pub fn descriptor(&self) -> &[u8; BOOT_DESCRIPTOR_LEN] {
        &self.descriptor
    }

    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
}

/// Digest bound into the checkpoint header for a boot identity descriptor.
pub(crate) fn boot_digest(descriptor: &[u8; BOOT_DESCRIPTOR_LEN]) -> [u8; 32] {
    let mut input = Vec::with_capacity(BOOT_DESCRIPTOR_DOMAIN.len() + BOOT_DESCRIPTOR_LEN);
    input.extend_from_slice(BOOT_DESCRIPTOR_DOMAIN);
    input.extend_from_slice(descriptor);
    crate::sha256::sha256(&input)
}

/// Why the boot loop stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootStop {
    /// The caller-supplied stop marker appeared in serial output.
    Marker(String),
    /// A caller-supplied forbidden marker appeared in serial output.
    Forbidden(String),
    /// The guest exited via the finisher (Linux shutdown/panic path).
    Exit(u32),
    /// The step budget was exhausted before any stop condition.
    MaxSteps,
    /// The run paused at the caller's cumulative checkpoint step (`--checkpoint-at`),
    /// which the boot CLI reports instead of a plain budget stop.
    Checkpoint,
}

/// Result of a boot run (or a run slice). `output` holds serial bytes captured during this
/// `run` call only (incremental across calls), decoded lossily.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootResult {
    pub output: String,
    pub steps: u64,
    pub traps: u64,
    pub pc: u64,
    pub stop: BootStop,
}

/// One booted machine: harts at firmware entry with a0/a1/a2 per the fw_dynamic ABI,
/// firmware/kernel/initrd/DTB/finfo loaded into RAM, plus boot-time state accessors.
///
/// A single-hart board uses the original `Machine` path; boards with more than one hart
/// drive an `SmpMachine` whose harts all enter the firmware with a0 = hartid, a1 = DTB base
/// and a2 = fw_dynamic_info base (boot hart 0, as advertised in fw_dynamic_info).
pub struct BootMachine {
    engine: BootEngine,
    layout: BootLayout,
    /// Bytes of the UART output buffer already scanned for markers.
    scan_pos: usize,
    /// Bytes of the UART output buffer already returned in a `BootResult`.
    emitted_pos: usize,
}

/// Boot execution engine selected by the board's hart count.
enum BootEngine {
    Up(Box<Machine>),
    Smp(Box<SmpMachine>),
}

fn boot_error(error: MachineError) -> BootError {
    match error {
        MachineError::Boot(error) => error,
        other => BootError::Machine(other.to_string()),
    }
}

impl BootMachine {
    /// Validate the layout and load all assets, then start every hart at firmware entry in
    /// M-mode with a0=hartid, a1=DTB base, a2=finfo base.
    pub fn new(
        board: &BoardSpec,
        layout: BootLayout,
        image: &BootImage<'_>,
    ) -> Result<Self, BootError> {
        Self::with_backends(board, layout, image, &BackendPlan::default())
    }

    /// `new` plus explicit cold backend bindings (canonical-blk disks on `virt-full`).
    pub fn with_backends(
        board: &BoardSpec,
        layout: BootLayout,
        image: &BootImage<'_>,
        backends: &BackendPlan,
    ) -> Result<Self, BootError> {
        if image.firmware.len() as u64 != layout.firmware.size
            || image.kernel.len() as u64 != layout.kernel.size
            || image.initrd.len() as u64 != layout.initrd.size
            || image.dtb.len() as u64 != layout.dtb.size
        {
            return Err(BootError::Fit(
                "asset lengths do not match the validated boot layout".into(),
            ));
        }
        let info = FwDynamicInfo::boot_smode(layout.kernel.base).to_bytes();
        let profile = board.default_profile;
        let engine = if board.harts == 1 {
            BootEngine::Up(Box::new(
                Machine::from_boot(board, profile, &layout, image, &info, backends)
                    .map_err(boot_error)?,
            ))
        } else {
            BootEngine::Smp(Box::new(
                SmpMachine::from_boot(board, profile, &layout, image, &info, backends)
                    .map_err(boot_error)?,
            ))
        };
        Ok(Self {
            engine,
            layout,
            scan_pos: 0,
            emitted_pos: 0,
        })
    }

    /// Underlying single-hart machine; `Some` only when the board has exactly one hart.
    pub fn machine(&self) -> Option<&Machine> {
        match &self.engine {
            BootEngine::Up(machine) => Some(machine),
            BootEngine::Smp(_) => None,
        }
    }

    /// Mutable single-hart machine; `Some` only when the board has exactly one hart.
    pub fn machine_mut(&mut self) -> Option<&mut Machine> {
        match &mut self.engine {
            BootEngine::Up(machine) => Some(machine),
            BootEngine::Smp(_) => None,
        }
    }

    /// Underlying multi-hart machine; `Some` only when the board has more than one hart.
    pub fn smp(&self) -> Option<&SmpMachine> {
        match &self.engine {
            BootEngine::Up(_) => None,
            BootEngine::Smp(smp) => Some(smp),
        }
    }

    /// Mutable multi-hart machine; `Some` only when the board has more than one hart.
    pub fn smp_mut(&mut self) -> Option<&mut SmpMachine> {
        match &mut self.engine {
            BootEngine::Up(_) => None,
            BootEngine::Smp(smp) => Some(smp),
        }
    }

    /// Number of harts in the booted machine.
    pub fn harts(&self) -> usize {
        match &self.engine {
            BootEngine::Up(_) => 1,
            BootEngine::Smp(smp) => smp.hart_count(),
        }
    }

    /// Board memory regardless of engine.
    pub fn memory(&self) -> &Memory {
        match &self.engine {
            BootEngine::Up(machine) => machine.memory(),
            BootEngine::Smp(smp) => smp.memory(),
        }
    }

    /// Mutable board memory regardless of engine.
    pub fn memory_mut(&mut self) -> &mut Memory {
        match &mut self.engine {
            BootEngine::Up(machine) => machine.memory_mut(),
            BootEngine::Smp(smp) => smp.memory_mut(),
        }
    }

    pub fn set_perf_tier(&mut self, tier: crate::PerfTier) {
        self.set_accel_leaves(tier.leaves());
    }

    /// Enable an explicit acceleration leaf set (ADR 0040).
    pub fn set_accel_leaves(&mut self, leaves: crate::AccelLeaves) {
        match &mut self.engine {
            BootEngine::Up(machine) => machine.set_accel_leaves(leaves),
            BootEngine::Smp(smp) => smp.set_accel_leaves(leaves),
        }
    }

    /// Currently enabled acceleration leaves (host configuration).
    pub fn accel_leaves(&self) -> crate::AccelLeaves {
        self.memory().accel_leaves()
    }

    pub fn layout(&self) -> &BootLayout {
        &self.layout
    }

    /// Captured serial/UART output so far (lossy UTF-8).
    pub fn output(&self) -> String {
        String::from_utf8_lossy(self.memory().uart_output()).into_owned()
    }

    /// Execute one step (also advances the deterministic platform clock).
    pub fn step(&mut self) -> StepOutcome {
        self.step_budget(1)
    }

    /// Observed single-hart step: identical execution path, emitting typed events into `sink`.
    fn step_observed(&mut self, sink: &mut dyn EventSink) -> StepOutcome {
        match &mut self.engine {
            BootEngine::Up(machine) => machine.step_observed(sink),
            BootEngine::Smp(smp) => smp.step(),
        }
    }

    fn step_budget(&mut self, remaining: u64) -> StepOutcome {
        match &mut self.engine {
            BootEngine::Up(machine) => machine.step_budget(remaining),
            BootEngine::Smp(smp) => smp.step_budget(remaining),
        }
    }

    /// Unobserved run-loop budget: use the single-hart block engine (which also yields to
    /// the relaxed WFI idle fast-forward). Console/test-exit stop the block so the caller's
    /// marker scan runs at the exact step output can grow.
    fn block_step_budget(&mut self, remaining: u64) -> StepOutcome {
        if let BootEngine::Up(machine) = &mut self.engine {
            return machine.run_block_budget(remaining);
        }
        self.step_budget(remaining)
    }

    /// Steps attempted so far (for SmpMachine: dispatches, one hart step each).
    pub fn steps(&self) -> u64 {
        match &self.engine {
            BootEngine::Up(machine) => machine.steps(),
            BootEngine::Smp(smp) => smp.steps(),
        }
    }

    /// Traps observed so far (summed over harts for SmpMachine).
    pub fn traps(&self) -> u64 {
        match &self.engine {
            BootEngine::Up(machine) => machine.traps(),
            BootEngine::Smp(smp) => smp.traps(),
        }
    }

    /// Boot hart (hart 0) program counter.
    pub fn pc(&self) -> u64 {
        match &self.engine {
            BootEngine::Up(machine) => machine.state().pc(),
            BootEngine::Smp(smp) => smp.state(0).map(|state| state.pc()).unwrap_or(0),
        }
    }

    /// Save the full booted machine state into a checkpoint container bound to this image's
    /// [`BootIdentity`] (`boot` section + header digest).
    pub fn save_checkpoint(&self) -> Result<Vec<u8>, CheckpointError> {
        match &self.engine {
            BootEngine::Up(machine) => machine.save_checkpoint(),
            BootEngine::Smp(smp) => smp.save_checkpoint(),
        }
    }

    /// Restore a boot checkpoint transactionally; a different boot asset identity fails
    /// closed with [`CheckpointError::BootMismatch`]. The serial scan/emit cursors reset to
    /// the restored UART buffer length so earlier output is neither rescanned nor re-emitted.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), CheckpointError> {
        match &mut self.engine {
            BootEngine::Up(machine) => machine.restore_checkpoint(bytes)?,
            BootEngine::Smp(smp) => smp.restore_checkpoint(bytes)?,
        }
        let len = self.memory().uart_output().len();
        self.scan_pos = len;
        self.emitted_pos = len;
        Ok(())
    }

    /// Run until a stop marker/forbidden marker appears, the finisher exits, or max_steps
    /// is reached. Marker policy is caller-supplied; the core never hardcodes Linux strings.
    ///
    /// Serial output is scanned incrementally only when new bytes arrive; the scan and
    /// emitted-output cursors persist across calls, so chunked runs neither rescan nor clone
    /// the whole buffer. The overlap keeps markers split across UART writes or across calls
    /// and never re-reports a marker already seen in earlier bytes.
    /// If both a stop and a forbidden marker are present, the earliest in the stream wins
    /// (forbidden wins a tie), so an earlier failure is never reported as success.
    /// `BootResult::output` contains only output produced since the previous call; draining
    /// the UART via `Memory::take_uart_output` resets the cursors.
    pub fn run(
        &mut self,
        max_steps: u64,
        stop_marker: Option<&str>,
        forbidden: &[&str],
    ) -> BootResult {
        let mut stop = BootStop::MaxSteps;
        let max_len = stop_marker
            .map(str::len)
            .into_iter()
            .chain(forbidden.iter().map(|m| m.len()))
            .max()
            .unwrap_or(0);
        let overlap = max_len.saturating_sub(1);
        while self.steps() < max_steps {
            let remaining = max_steps - self.steps();
            let before_len = self.memory().uart_output_len();
            let outcome = self.block_step_budget(remaining);
            let after_len = self.memory().uart_output_len();
            // Scan only when the console grew or the cursor was reset by an external
            // drain; steady-state steps avoid touching the UART output slice.
            if (after_len != before_len || after_len != self.scan_pos)
                && let Some(hit) = self.scan_new_output(stop_marker, forbidden, overlap)
            {
                stop = hit;
                break;
            }
            if let StepOutcome::Exited(code) = outcome {
                stop = BootStop::Exit(code);
                break;
            }
        }
        if stop == BootStop::MaxSteps
            && let Some(hit) = self.scan_new_output(stop_marker, forbidden, overlap)
        {
            stop = hit;
        }
        BootResult {
            output: self.take_new_output(),
            steps: self.steps(),
            traps: self.traps(),
            pc: self.pc(),
            stop,
        }
    }

    /// Observed twin of [`BootMachine::run`]: identical stop semantics and guest results,
    /// emitting typed events into `sink` for the single-hart engine. Used only when the
    /// caller requests `--dump`; the plain `run` path keeps the fast path.
    pub fn run_observed(
        &mut self,
        max_steps: u64,
        stop_marker: Option<&str>,
        forbidden: &[&str],
        sink: &mut dyn EventSink,
    ) -> BootResult {
        let mut stop = BootStop::MaxSteps;
        let max_len = stop_marker
            .map(str::len)
            .into_iter()
            .chain(forbidden.iter().map(|m| m.len()))
            .max()
            .unwrap_or(0);
        let overlap = max_len.saturating_sub(1);
        while self.steps() < max_steps {
            let before_len = self.memory().uart_output_len();
            let outcome = self.step_observed(sink);
            let after_len = self.memory().uart_output_len();
            if (after_len != before_len || after_len != self.scan_pos)
                && let Some(hit) = self.scan_new_output(stop_marker, forbidden, overlap)
            {
                stop = hit;
                break;
            }
            if let StepOutcome::Exited(code) = outcome {
                stop = BootStop::Exit(code);
                break;
            }
        }
        if stop == BootStop::MaxSteps
            && let Some(hit) = self.scan_new_output(stop_marker, forbidden, overlap)
        {
            stop = hit;
        }
        BootResult {
            output: self.take_new_output(),
            steps: self.steps(),
            traps: self.traps(),
            pc: self.pc(),
            stop,
        }
    }

    /// Scan only bytes that arrived since the last scan, rescanning `overlap` bytes of
    /// already-scanned output so markers split across UART writes/calls are still found.
    fn scan_new_output(
        &mut self,
        stop_marker: Option<&str>,
        forbidden: &[&str],
        overlap: usize,
    ) -> Option<BootStop> {
        let (hit, len) = {
            let bytes = self.memory().uart_output();
            let len = bytes.len();
            let pos = if len < self.scan_pos {
                0
            } else {
                self.scan_pos
            };
            let from = pos.saturating_sub(overlap);
            let scanned_len = pos - from;
            let hit = if len > pos {
                scan_markers(&bytes[from..], scanned_len, stop_marker, forbidden)
            } else {
                None
            };
            (hit, len)
        };
        self.scan_pos = len;
        hit
    }

    /// Take the UART bytes produced since the previous call (lossy UTF-8).
    fn take_new_output(&mut self) -> String {
        let bytes = self.memory().uart_output();
        let len = bytes.len();
        let start = if len < self.emitted_pos {
            0
        } else {
            self.emitted_pos
        };
        let output = String::from_utf8_lossy(&bytes[start..]).into_owned();
        self.emitted_pos = len;
        output
    }
}

/// Earliest stop/forbidden marker completed in newly arrived bytes (`bytes[scanned_len..]`);
/// a match entirely inside the rescan overlap is ignored; forbidden wins ties.
fn scan_markers(
    bytes: &[u8],
    scanned_len: usize,
    stop: Option<&str>,
    forbidden: &[&str],
) -> Option<BootStop> {
    let find = |needle: &str| -> Option<usize> {
        if needle.is_empty() || needle.len() > bytes.len() {
            return None;
        }
        let min_start = scanned_len.saturating_sub(needle.len() - 1);
        bytes
            .windows(needle.len())
            .enumerate()
            .skip(min_start)
            .find(|(_, w)| w == &needle.as_bytes())
            .map(|(i, _)| i)
    };
    let mut best: Option<(usize, BootStop)> = match stop {
        Some(m) => find(m).map(|i| (i, BootStop::Marker(m.to_string()))),
        None => None,
    };
    for bad in forbidden {
        if let Some(i) = find(bad) {
            best = match best {
                Some((bi, _)) if bi < i => best,
                _ => Some((i, BootStop::Forbidden((*bad).to_string()))),
            };
        }
    }
    best.map(|(_, stop)| stop)
}

/// Convenience for callers that only have a hart entry and a profile (unit tests).
pub fn boot_hart(entry: u64, profile: Profile) -> Hart {
    Hart::new(entry, profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BoardSpec, VIRT_1G_RAM_SIZE, VIRT_UART_BASE};
    use hart::Bus;

    #[test]
    fn virt_layout_matches_qemu_placements() {
        let b1g = BoardSpec::virt_1g();
        let layout = BootLayout::virt(&b1g, 277_880, 13_765_120, 9_705_400, 2_218).unwrap();
        assert_eq!(layout.firmware.base, 0x8000_0000);
        assert_eq!(layout.info.base, 0x801f_f000);
        assert_eq!(layout.kernel.base, 0x8020_0000);
        assert_eq!(layout.initrd.base, 0xa020_0000);
        assert_eq!(layout.dtb.base, 0xbfe0_0000);
        assert_eq!(layout.ram.size, VIRT_1G_RAM_SIZE);
        // All regions fit and do not overlap (constructor enforces this).
        let mut ranges: Vec<(u64, u64)> = layout
            .regions()
            .iter()
            .map(|r| (r.base, r.end().unwrap()))
            .collect();
        ranges.sort_unstable();
        for w in ranges.windows(2) {
            assert!(w[0].1 <= w[1].0, "overlap {:?} {:?}", w[0], w[1]);
        }

        // 128 MiB board: same assets fit with QEMU's min(ram/2, 512 MiB) initrd offset.
        let b128 = BoardSpec::virt();
        let layout = BootLayout::virt(&b128, 277_880, 13_765_120, 9_705_400, 2_218).unwrap();
        assert_eq!(layout.initrd.base, 0x8420_0000);
        assert_eq!(layout.dtb.base, 0x87e0_0000);
        assert!(layout.dtb.end().unwrap() <= b128.ram[0].end().unwrap());
    }

    #[test]
    fn boot_layout_fails_closed_on_bad_fits() {
        let b1g = BoardSpec::virt_1g();
        // Firmware overlapping the info page/kernel.
        assert!(BootLayout::virt(&b1g, 0x0020_0000, 0x1000, 0x1000, 0x1000).is_err());
        // Kernel overlapping initrd (kernel > 512 MiB is too large for this placement).
        assert!(BootLayout::virt(&b1g, 0x1000, 0x2100_0000, 0x1000, 0x1000).is_err());
        // DTB larger than the 2 MiB alignment window.
        assert!(BootLayout::virt(&b1g, 0x1000, 0x1000, 0x1000, DTB_ALIGN + 1).is_err());
        // Empty images are rejected.
        assert!(BootLayout::virt(&b1g, 0, 0x1000, 0x1000, 0x1000).is_err());
        assert!(BootLayout::virt(&b1g, 0x1000, 0, 0x1000, 0x1000).is_err());
        // Two RAM regions are not supported by this placement.
        let mut multi = BoardSpec::virt_1g();
        multi.ram.push(MemRegion::new(0xc000_0000, 0x1000));
        assert!(BootLayout::virt(&multi, 0x1000, 0x1000, 0x1000, 0x1000).is_err());
    }

    #[test]
    fn fw_dynamic_info_v2_is_little_endian_osbi() {
        let info = FwDynamicInfo::boot_smode(0x8020_0000);
        let bytes = info.to_bytes();
        assert_eq!(bytes.len(), 48);
        assert_eq!(&bytes[0..4], b"OSBI"); // magic 0x4942534f little-endian
        assert_eq!(u64::from_le_bytes(bytes[8..16].try_into().unwrap()), 2); // version
        assert_eq!(
            u64::from_le_bytes(bytes[16..24].try_into().unwrap()),
            0x8020_0000
        );
        assert_eq!(u64::from_le_bytes(bytes[24..32].try_into().unwrap()), 1); // S-mode
        assert_eq!(u64::from_le_bytes(bytes[32..40].try_into().unwrap()), 0); // options
        assert_eq!(u64::from_le_bytes(bytes[40..48].try_into().unwrap()), 0); // boot_hart
    }

    #[test]
    fn prepare_boot_generates_dtb_and_keeps_placement() {
        let board = BoardSpec::virt();
        let fw = vec![0u8; 0x4_0000];
        let kernel = vec![0u8; 0x10_0000];
        let initrd = vec![0u8; 0x1000];
        let (layout, dtb) = prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        assert_eq!(layout.firmware.base, 0x8000_0000);
        assert_eq!(layout.kernel.base, 0x8020_0000);
        assert_eq!(layout.initrd.base, 0x8420_0000);
        assert_eq!(layout.dtb.base, 0x87e0_0000);
        assert_eq!(layout.dtb.size, dtb.len() as u64);
        assert_eq!(&dtb[0..4], &0xd00d_feedu32.to_be_bytes());
        // initrd start/end appear as big-endian u64 cells in /chosen.
        let start = 0x8420_0000u64.to_be_bytes();
        assert!(dtb.windows(8).any(|w| w == start));
        // A board without the required fabric devices fails closed.
        assert!(dtb_for_layout(&BoardSpec::bare(), &layout, LINUX_BOOTARGS).is_err());
    }

    fn tiny_boot_machine() -> BootMachine {
        let board = BoardSpec::virt();
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let (layout, dtb) = prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let image = BootImage {
            firmware: &fw,
            kernel: &kernel,
            initrd: &initrd,
            dtb: &dtb,
        };
        BootMachine::new(&board, layout, &image).unwrap()
    }

    fn uart_write(machine: &mut BootMachine, bytes: &[u8]) {
        for &byte in bytes {
            machine
                .memory_mut()
                .write(VIRT_UART_BASE, 1, u64::from(byte))
                .unwrap();
        }
    }

    #[test]
    fn boot_run_cursors_persist_and_return_incremental_output() {
        let mut machine = tiny_boot_machine();
        uart_write(&mut machine, b"HELLO");
        let r = machine.run(0, Some("STOP"), &["BAD"]);
        assert_eq!(r.output, "HELLO");
        assert_eq!(r.stop, BootStop::MaxSteps);
        // A later call returns only the delta, not the whole buffer again.
        uart_write(&mut machine, b"ST");
        let r = machine.run(0, Some("STOP"), &["BAD"]);
        assert_eq!(r.output, "ST");
        assert_eq!(r.stop, BootStop::MaxSteps);
        // A marker split across calls is still found through the overlap cursor.
        uart_write(&mut machine, b"OP");
        let r = machine.run(0, Some("STOP"), &["BAD"]);
        assert_eq!(r.output, "OP");
        assert_eq!(r.stop, BootStop::Marker("STOP".into()));
        assert_eq!(machine.output(), "HELLOSTOP");
        // Once reported, the marker is not re-reported from the overlap.
        uart_write(&mut machine, b"x");
        let r = machine.run(0, Some("STOP"), &["BAD"]);
        assert_eq!(r.stop, BootStop::MaxSteps);
        // A shorter marker wholly inside the overlap is not re-reported either.
        uart_write(&mut machine, b"XXBAD");
        let r = machine.run(0, Some("STOP"), &["BAD"]);
        assert_eq!(r.stop, BootStop::Forbidden("BAD".into()));
        uart_write(&mut machine, b"z");
        let r = machine.run(0, Some("STOP"), &["BAD"]);
        assert_eq!(r.stop, BootStop::MaxSteps);
        // The earliest marker wins when both arrive in the same new slice.
        uart_write(&mut machine, b"BADSTOP");
        let r = machine.run(0, Some("STOP"), &["BAD"]);
        assert_eq!(r.stop, BootStop::Forbidden("BAD".into()));
        // Draining the UART resets both cursors.
        let drained = machine.memory_mut().take_uart_output();
        assert!(!drained.is_empty());
        uart_write(&mut machine, b"Q");
        let r = machine.run(0, None, &[]);
        assert_eq!(r.output, "Q");
    }

    #[test]
    fn dtb_for_layout_encodes_board_harts() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let up = BoardSpec::virt();
        let (_, up_dtb) = prepare_boot(&up, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let two = up.clone().with_harts(2);
        let (_, two_dtb) = prepare_boot(&two, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        assert!(two_dtb.windows(6).any(|w| w == b"cpu@1\0"));
        assert!(up_dtb.windows(6).all(|w| w != b"cpu@1\0"));
        assert!(two_dtb.len() > up_dtb.len());
    }

    #[test]
    fn dtb_advertises_sstc_and_svadu_extensions_only_for_their_profiles() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let frozen = BoardSpec::virt();
        let (_, frozen_dtb) = prepare_boot(&frozen, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        // Frozen profile emits the unchanged extension list and riscv,isa string.
        let frozen_isa = b"rv64imafdc_zicsr_zifencei_zba_zbb_zbs\0";
        assert!(
            frozen_dtb
                .windows(frozen_isa.len())
                .any(|w| w == frozen_isa)
        );
        for ext in [
            b"sstc\0".as_slice(),
            b"zicntr\0".as_slice(),
            b"zihpm\0".as_slice(),
            b"svadu\0".as_slice(),
        ] {
            assert!(
                frozen_dtb.windows(ext.len()).all(|w| w != ext),
                "frozen dtb must not advertise {ext:?}"
            );
        }
        // The sstc profile appends sstc/zicntr/zihpm to both riscv,isa-extensions and riscv,isa.
        let mut sstc_board = BoardSpec::virt();
        sstc_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
        let (_, sstc_dtb) =
            prepare_boot(&sstc_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let sstc_isa = b"rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm\0";
        assert!(sstc_dtb.windows(sstc_isa.len()).any(|w| w == sstc_isa));
        for ext in [
            b"sstc\0".as_slice(),
            b"zicntr\0".as_slice(),
            b"zihpm\0".as_slice(),
        ] {
            assert!(
                sstc_dtb.windows(ext.len()).any(|w| w == ext),
                "sstc dtb missing {ext:?}"
            );
        }
        assert!(sstc_dtb.windows(6).all(|w| w != b"svadu\0"));
        assert!(sstc_dtb.len() > frozen_dtb.len());
        // The svadu profile adds svadu after the sstc extension string (ADR 0017).
        let mut svadu_board = BoardSpec::virt();
        svadu_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let (_, svadu_dtb) =
            prepare_boot(&svadu_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let svadu_isa = b"rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu\0";
        assert!(svadu_dtb.windows(svadu_isa.len()).any(|w| w == svadu_isa));
        for ext in [
            b"sstc\0".as_slice(),
            b"zicntr\0".as_slice(),
            b"zihpm\0".as_slice(),
            b"svadu\0".as_slice(),
        ] {
            assert!(
                svadu_dtb.windows(ext.len()).any(|w| w == ext),
                "svadu dtb missing {ext:?}"
            );
        }
        assert!(svadu_dtb.len() > sstc_dtb.len());
    }

    #[test]
    fn dtb_advertises_scalar_crypto_only_for_crypto_profile() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let frozen = BoardSpec::virt();
        let (_, frozen_dtb) = prepare_boot(&frozen, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let crypto_exts = [
            b"zbkb\0".as_slice(),
            b"zbkc\0".as_slice(),
            b"zbkx\0".as_slice(),
            b"zknd\0".as_slice(),
            b"zkne\0".as_slice(),
            b"zknh\0".as_slice(),
            b"zksed\0".as_slice(),
            b"zksh\0".as_slice(),
        ];
        for ext in crypto_exts {
            assert!(
                frozen_dtb.windows(ext.len()).all(|w| w != ext),
                "frozen dtb must not advertise {ext:?}"
            );
        }
        let mut crypto_board = BoardSpec::virt();
        crypto_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh(
            );
        let (_, crypto_dtb) =
            prepare_boot(&crypto_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let crypto_isa =
            b"rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh\0";
        assert!(
            crypto_dtb
                .windows(crypto_isa.len())
                .any(|w| w == crypto_isa)
        );
        for ext in crypto_exts {
            assert!(
                crypto_dtb.windows(ext.len()).any(|w| w == ext),
                "crypto dtb missing {ext:?}"
            );
        }
        assert!(crypto_dtb.windows(6).all(|w| w != b"sstc\0"));
        assert!(crypto_dtb.len() > frozen_dtb.len());
    }

    #[test]
    fn dtb_advertises_unpriv_and_sv_extensions_only_for_their_profiles() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let frozen = BoardSpec::virt();
        let (_, frozen_dtb) = prepare_boot(&frozen, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let unpriv_exts = [
            b"zbc\0".as_slice(),
            b"zicond\0".as_slice(),
            b"zihintpause\0".as_slice(),
            b"zihintntl\0".as_slice(),
            b"zimop\0".as_slice(),
            b"zacas\0".as_slice(),
        ];
        let sv_exts = [
            b"svpbmt\0".as_slice(),
            b"svinval\0".as_slice(),
            b"svade\0".as_slice(),
            b"svvptc\0".as_slice(),
        ];
        for ext in unpriv_exts.iter().chain(sv_exts.iter()) {
            assert!(
                frozen_dtb.windows(ext.len()).all(|w| w != *ext),
                "frozen dtb must not advertise {ext:?}"
            );
        }
        let mut unpriv_board = BoardSpec::virt();
        unpriv_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas(
            );
        let (_, unpriv_dtb) =
            prepare_boot(&unpriv_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let unpriv_isa =
            b"rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas\0";
        assert!(
            unpriv_dtb
                .windows(unpriv_isa.len())
                .any(|w| w == unpriv_isa)
        );
        for ext in unpriv_exts {
            assert!(
                unpriv_dtb.windows(ext.len()).any(|w| w == ext),
                "unpriv dtb missing {ext:?}"
            );
        }
        for ext in sv_exts {
            assert!(
                unpriv_dtb.windows(ext.len()).all(|w| w != ext),
                "unpriv dtb must not advertise {ext:?}"
            );
        }
        let mut sv_board = BoardSpec::virt();
        sv_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc();
        let (_, sv_dtb) = prepare_boot(&sv_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let sv_isa = b"rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc\0";
        assert!(sv_dtb.windows(sv_isa.len()).any(|w| w == sv_isa));
        for ext in sv_exts {
            assert!(
                sv_dtb.windows(ext.len()).any(|w| w == ext),
                "sv dtb missing {ext:?}"
            );
        }
        for ext in unpriv_exts {
            assert!(
                sv_dtb.windows(ext.len()).all(|w| w != ext),
                "sv dtb must not advertise {ext:?}"
            );
        }
        assert!(unpriv_dtb.len() > frozen_dtb.len());
        assert!(sv_dtb.len() > frozen_dtb.len());
    }

    #[test]
    fn dtb_advertises_cmo_extensions_and_block_sizes_only_for_cmo_profile() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let frozen = BoardSpec::virt();
        let (_, frozen_dtb) = prepare_boot(&frozen, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let cmo_exts = [
            b"zicbom\0".as_slice(),
            b"zicboz\0".as_slice(),
            b"zicbop\0".as_slice(),
        ];
        let cmo_props = [
            b"riscv,cbom-block-size\0".as_slice(),
            b"riscv,cboz-block-size\0".as_slice(),
            b"riscv,cbop-block-size\0".as_slice(),
        ];
        for ext in cmo_exts.iter().chain(cmo_props.iter()) {
            assert!(
                frozen_dtb.windows(ext.len()).all(|w| w != *ext),
                "frozen dtb must not advertise {ext:?}"
            );
        }
        let mut cmo_board = BoardSpec::virt();
        cmo_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop();
        let (_, cmo_dtb) = prepare_boot(&cmo_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let cmo_isa = b"rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop\0";
        assert!(cmo_dtb.windows(cmo_isa.len()).any(|w| w == cmo_isa));
        for ext in cmo_exts.iter().chain(cmo_props.iter()) {
            assert!(
                cmo_dtb.windows(ext.len()).any(|w| w == *ext),
                "cmo dtb missing {ext:?}"
            );
        }
        // The three block-size properties are emitted as 64-byte cells by DtbConfig
        // (verified through `simir inspect dtb` in the closure evidence).
        assert!(cmo_dtb.len() > frozen_dtb.len());
    }

    #[test]
    fn dtb_advertises_sdtrig_and_sdext_only_for_debug_profile() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let frozen = BoardSpec::virt();
        let (_, frozen_dtb) = prepare_boot(&frozen, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        for ext in [b"sdtrig\0".as_slice(), b"sdext\0".as_slice()] {
            assert!(
                frozen_dtb.windows(ext.len()).all(|w| w != ext),
                "frozen dtb must not advertise {ext:?}"
            );
        }
        let mut debug_board = BoardSpec::virt();
        debug_board.default_profile = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sdtrig_sdext();
        let (_, debug_dtb) =
            prepare_boot(&debug_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        for ext in [b"sdtrig\0".as_slice(), b"sdext\0".as_slice()] {
            assert!(
                debug_dtb.windows(ext.len()).any(|w| w == ext),
                "debug dtb missing {ext:?}"
            );
        }
        assert!(debug_dtb.len() > frozen_dtb.len());
    }

    #[test]
    fn dtb_advertises_zve64x_only_for_rvv_profile() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let mut svadu_board = BoardSpec::virt();
        svadu_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let (_, svadu_dtb) =
            prepare_boot(&svadu_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        for ext in [b"zve32x\0".as_slice(), b"zve64x\0".as_slice()] {
            assert!(
                svadu_dtb.windows(ext.len()).all(|w| w != ext),
                "svadu dtb must not advertise {ext:?}"
            );
        }

        let mut rvv_board = BoardSpec::virt();
        rvv_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x();
        let (_, rvv_dtb) = prepare_boot(&rvv_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        // Zve64x implies Zve32x; QEMU 11.1.3 advertises both in that order (S0 probe).
        let both = b"zve32x\0zve64x\0";
        assert!(
            rvv_dtb.windows(both.len()).any(|w| w == both),
            "rvv dtb must advertise zve32x then zve64x"
        );
        let rvv_isa =
            b"rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve32x_zve64x\0";
        assert!(rvv_dtb.windows(rvv_isa.len()).any(|w| w == rvv_isa));
        assert!(rvv_dtb.windows(6).any(|w| w == b"svadu\0"));
        assert!(rvv_dtb.len() > svadu_dtb.len());
    }

    #[test]
    fn dtb_advertises_h_extension_only_for_h_profile() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let mut svadu_board = BoardSpec::virt();
        svadu_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let (_, svadu_dtb) =
            prepare_boot(&svadu_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        // The extension string list ends at "svadu" on svadu; H appends "h" right after it.
        assert!(svadu_dtb.windows(7).all(|w| w != b"svadu\0h"));
        assert!(svadu_dtb.windows(3).all(|w| w != b"\0h\0"));
        let mut h_board = BoardSpec::virt();
        h_board.default_profile =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        let (_, h_dtb) = prepare_boot(&h_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let h_isa = b"rv64imafdch_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu\0";
        assert!(h_dtb.windows(h_isa.len()).any(|w| w == h_isa));
        for ext in [
            b"sstc\0".as_slice(),
            b"zicntr\0".as_slice(),
            b"zihpm\0".as_slice(),
            b"svadu\0".as_slice(),
            b"h\0".as_slice(),
        ] {
            assert!(
                h_dtb.windows(ext.len()).any(|w| w == ext),
                "h dtb missing {ext:?}"
            );
        }
        assert!(h_dtb.windows(7).any(|w| w == b"svadu\0h"));
        assert!(h_dtb.windows(7).all(|w| w != b"smaia\0"));
        assert!(h_dtb.len() > svadu_dtb.len());
    }

    fn assert_same_devices(parsed: &BoardSpec, expected: &BoardSpec) {
        let mut got = parsed.devices.clone();
        got.sort_by_key(|d| format!("{d:?}"));
        let mut want = expected.devices.clone();
        want.sort_by_key(|d| format!("{d:?}"));
        assert_eq!(got, want);
        let mut got_paths = parsed.device_paths.clone();
        got_paths.sort();
        let mut want_paths = expected.device_paths.clone();
        want_paths.sort();
        assert_eq!(got_paths, want_paths);
    }

    #[test]
    fn dtb_for_layout_encodes_aia_board_and_round_trips() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let board = BoardSpec::virt_aia();
        let (layout, dtb) = prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        assert_eq!(layout.dtb.size, dtb.len() as u64);
        for marker in [
            b"riscv,imsics\0".as_slice(),
            b"riscv,aplic\0".as_slice(),
            b"riscv,delegation\0".as_slice(),
            b"smaia\0".as_slice(),
            b"ssaia\0".as_slice(),
        ] {
            assert!(
                dtb.windows(marker.len()).any(|w| w == marker),
                "AIA dtb missing {marker:?}"
            );
        }
        let parsed = BoardSpec::from_dtb(&dtb).expect("AIA dtb parses");
        parsed.validate().unwrap();
        assert_eq!(parsed.harts, board.harts);
        assert_same_devices(&parsed, &board);
        assert_eq!(parsed.default_profile, board.default_profile);
        assert_eq!(parsed.irq_wires, board.irq_wires);
        // Multi-hart AIA boards grow the IMSIC windows and expose each hart pair.
        let two = board.clone().with_harts(2);
        let (_, two_dtb) = prepare_boot(&two, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let parsed_two = BoardSpec::from_dtb(&two_dtb).expect("2-hart AIA dtb parses");
        assert_eq!(parsed_two.harts, 2);
        assert_same_devices(&parsed_two, &two);
        assert_eq!(parsed_two.irq_wires, two.irq_wires);
    }

    #[test]
    fn hypervisor_aia_dtb_encodes_guest_index_bits_and_round_trips() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let board = BoardSpec::virt_hypervisor_aia();
        let (_, dtb) = prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        assert!(dtb.windows(23).any(|w| w == b"riscv,guest-index-bits\0"));
        for marker in [b"smaia\0".as_slice(), b"ssaia\0h\0".as_slice()] {
            assert!(
                dtb.windows(marker.len()).any(|w| w == marker),
                "hypervisor-aia dtb missing {marker:?}"
            );
        }
        let parsed = BoardSpec::from_dtb(&dtb).expect("hypervisor-aia dtb parses");
        parsed.validate().unwrap();
        assert_same_devices(&parsed, &board);
        assert_eq!(parsed.default_profile, board.default_profile);
        assert_eq!(parsed.irq_wires, board.irq_wires);
        // Two harts grow the S IMSIC window to two pages per hart (0x4000).
        let two = board.clone().with_harts(2);
        let (_, two_dtb) = prepare_boot(&two, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let parsed_two = BoardSpec::from_dtb(&two_dtb).expect("2-hart hypervisor-aia dtb parses");
        assert_same_devices(&parsed_two, &two);
        assert_eq!(parsed_two.default_profile, two.default_profile);
        for device in parsed_two.devices {
            if let DeviceSpec::Imsic {
                mmode,
                size,
                guests,
                ..
            } = device
            {
                if mmode {
                    assert_eq!((size, guests), (0x2000, 0));
                } else {
                    assert_eq!((size, guests), (0x4000, 1));
                }
            }
        }
        // A legal three-guest geometry (guest-index-bits = 2) round-trips its exact count.
        let mut three_guests = board.clone();
        three_guests.devices[5] = DeviceSpec::Imsic {
            base: crate::board::VIRT_IMSIC_S_BASE,
            size: 0x4000,
            num_ids: crate::board::VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 3,
        };
        three_guests.validate().unwrap();
        let (_, three_dtb) =
            prepare_boot(&three_guests, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let parsed_three = BoardSpec::from_dtb(&three_dtb).expect("3-guest dtb parses");
        parsed_three.validate().unwrap();
        assert_same_devices(&parsed_three, &three_guests);
        assert_eq!(parsed_three.default_profile, three_guests.default_profile);
    }

    #[test]
    fn geilen7_dtb_encodes_guest_index_bits_three_and_round_trips() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        for board in [
            BoardSpec::virt_hypervisor_aia_geilen7(),
            BoardSpec::virt_hypervisor_aia_geilen7_1g(),
        ] {
            let (_, dtb) = prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
            assert!(dtb.windows(23).any(|w| w == b"riscv,guest-index-bits\0"));
            let parsed = BoardSpec::from_dtb(&dtb).expect("geilen7 dtb parses");
            parsed.validate().unwrap();
            assert_eq!(parsed.s_imsic_geilen(), 7);
            assert_same_devices(&parsed, &board);
            assert_eq!(parsed.default_profile, board.default_profile);
            assert_eq!(parsed.irq_wires, board.irq_wires);
        }
        let two = BoardSpec::virt_hypervisor_aia_geilen7().with_harts(2);
        let (_, two_dtb) = prepare_boot(&two, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let parsed_two = BoardSpec::from_dtb(&two_dtb).expect("2-hart geilen7 dtb parses");
        parsed_two.validate().unwrap();
        assert_same_devices(&parsed_two, &two);
        assert_eq!(parsed_two.harts, 2);
        for device in parsed_two.devices {
            if let DeviceSpec::Imsic {
                mmode,
                size,
                guests,
                ..
            } = device
            {
                if mmode {
                    assert_eq!((size, guests), (0x2000, 0));
                } else {
                    assert_eq!((size, guests), (0x10000, 7));
                }
            }
        }
        // The frozen one-guest DTB keeps its exact geometry.
        let frozen = BoardSpec::virt_hypervisor_aia();
        let (_, frozen_dtb) = prepare_boot(&frozen, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let parsed_frozen = BoardSpec::from_dtb(&frozen_dtb).expect("frozen dtb parses");
        assert_eq!(parsed_frozen.s_imsic_geilen(), 1);
    }

    #[test]
    fn boot_machine_selects_engine_by_hart_count() {
        let fw = vec![0u8; 0x1000];
        let kernel = vec![0u8; 0x1000];
        let initrd = vec![0u8; 0x1000];
        let board = BoardSpec::virt().with_harts(2);
        let (layout, dtb) = prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
        let (fw_base, dtb_base, info_base) =
            (layout.firmware.base, layout.dtb.base, layout.info.base);
        let image = BootImage {
            firmware: &fw,
            kernel: &kernel,
            initrd: &initrd,
            dtb: &dtb,
        };
        let machine = BootMachine::new(&board, layout, &image).unwrap();
        assert_eq!(machine.harts(), 2);
        assert!(machine.machine().is_none());
        let smp = machine.smp().expect("multi-hart board uses SmpMachine");
        assert_eq!(smp.hart_count(), 2);
        assert_eq!(smp.memory().harts(), 2);
        for hartid in 0..2u32 {
            let state = smp.state(hartid).unwrap();
            assert_eq!(state.pc(), fw_base);
            assert_eq!(state.hartid(), hartid);
            assert_eq!(state.read_x(isa::Reg::X(10)), u64::from(hartid));
            assert_eq!(state.read_x(isa::Reg::X(11)), dtb_base);
            assert_eq!(state.read_x(isa::Reg::X(12)), info_base);
        }
        // The single-hart board keeps the original Machine engine.
        let up = tiny_boot_machine();
        assert_eq!(up.harts(), 1);
        assert!(up.machine().is_some());
        assert!(up.smp().is_none());
        assert_eq!(up.machine().unwrap().hart().hartid(), 0);
    }
}
