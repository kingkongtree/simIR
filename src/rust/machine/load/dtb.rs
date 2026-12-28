// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic, dependency-free FDT/DTB builder for the QEMU-virt-compatible board.
//!
//! The Linux boot path runs real OpenSBI v1.9 + Linux. Both consume a flattened device tree
//! (FDT/DTB). QEMU's virt machine normally synthesizes one at startup, including random
//! seeds and host-dependent details; simIR instead generates a fixed tree from typed data so
//! a boot image is reproducible byte for byte and contains only the devices simIR models.
//!
//! The default tree is the QEMU-virt subset: root, memory, CPUs with their interrupt
//! controller and cpu-map, chosen, aliases, and a soc bus holding the NS16550 UART, the
//! sifive_test/syscon finisher, the Goldfish RTC, the PLIC and the CLINT, plus the root
//! syscon poweroff/reboot nodes. Optional nodes (fw_cfg, virtio-mmio slots, M/S APLIC and
//! IMSIC for AIA boards) are enabled through `DtbConfig`; QEMU's PCIe, flash, PMU and
//! platform-bus nodes are deliberately not generated.
//!
//! # Encoding
//!
//! Pure Rust, standard library only. The blob follows the Devicetree Specification v0.4:
//! a 40-byte big-endian header (magic 0xd00dfeed, version 17, last compatible version 16,
//! boot CPU 0), an empty memory-reservation block (a single zero terminator), a 4-byte
//! aligned structure block (BEGIN_NODE/PROP/END_NODE/END), and a strings block. Property
//! names are interned in first-encounter order, node and property order are fixed, and there
//! is no randomness, clock, environment or host-path input, so [build_dtb] is a pure
//! function of its [DtbConfig].
//!
//! Phandles are fixed and deterministic: CPU 1, CPU interrupt controller 2, PLIC 3,
//! sifive_test/syscon 4. The PLIC and CLINT interrupts-extended properties, the cpu-map cpu
//! link, the UART/RTC interrupt-parent links and the poweroff/reboot regmap links all use
//! these values.
//!
//! # QEMU interaction
//!
//! When QEMU is given -dtb FILE it loads that tree instead of creating one, but still
//! patches /chosen/bootargs from -append and /chosen/linux,initrd-start and -end from
//! -initrd (and relocates the packed blob to 2 MiB below RAM end, e.g. 0xbfe0_0000 for
//! 1 GiB). simIR is not QEMU and does not patch the blob at boot, so a simIR boot loader
//! must set [DtbConfig::bootargs] and [DtbConfig::initrd] itself and pass the generated
//! bytes to the firmware in a1.
//!
//! # Example
//!
//!     use machine::dtb::{build_dtb, DtbConfig, InitrdRange};
//!
//!     let initrd_len: u64 = 0x1000;
//!     let cfg = DtbConfig::default()
//!         .with_initrd(InitrdRange::new(0xa020_0000, 0xa020_0000 + initrd_len));
//!     let dtb: Vec<u8> = build_dtb(&cfg);
//!     assert_eq!(&dtb[..4], &[0xd0, 0x0d, 0xfe, 0xed]);
#![forbid(unsafe_code)]

/// Root compatible string for QEMU's RISC-V virt machine.
pub const ROOT_COMPATIBLE: &str = "riscv-virtio";
/// Default root model string (matches QEMU's -machine virt).
pub const VIRT_MODEL: &str = "riscv-virtio,qemu";
/// Default /cpus timebase-frequency in Hz (QEMU's 10 MHz ACLINT/CLINT clock).
pub const VIRT_TIMEBASE_HZ: u32 = 10_000_000;
/// Default /chosen/bootargs for the Linux console.
pub const DEFAULT_BOOTARGS: &str = "console=ttyS0 rdinit=/init";
/// Default riscv,isa-base value.
pub const DEFAULT_ISA_BASE: &str = "rv64i";
/// Default riscv,isa-extensions list; also drives the derived riscv,isa string.
///
/// This is the frozen base profile (rv64imafdc_zicsr_zifencei_zba_zbb_zbs), so the tree
/// advertises exactly what the hart implements. QEMU's reference tree lists many profiling
/// and cache-block extensions that are not part of the simIR profile; those are omitted.
pub const DEFAULT_ISA_EXTENSIONS: &[&str] = &[
    "i", "m", "a", "f", "d", "c", "zicsr", "zifencei", "zba", "zbb", "zbs",
];
/// Default mmu-type for the CPU node.
pub const DEFAULT_MMU_TYPE: &str = "riscv,sv57";

/// FDT header magic (0xd00dfeed).
const FDT_MAGIC: u32 = 0xd00d_feed;
/// FDT format version emitted by this builder.
const FDT_VERSION: u32 = 17;
/// Oldest compatible format version; version 17 adds explicit block sizes.
const FDT_LAST_COMP_VERSION: u32 = 16;
/// Size of a version-17 FDT header in bytes.
const FDT_HEADER_SIZE: usize = 40;
/// Size of the empty memory-reservation block: one (address, size) terminator entry.
const FDT_RSVMAP_SIZE: usize = 16;
/// boot_cpuid_phys; the single hart is hart 0.
const FDT_BOOT_CPUID: u32 = 0;

const FDT_BEGIN_NODE: u32 = 1;
const FDT_END_NODE: u32 = 2;
const FDT_PROP: u32 = 3;
const FDT_END: u32 = 9;

/// Phandle for /cpus/cpu@{hart}: odd numbers starting at 1 (hart 0 -> 1, hart 1 -> 3, ...).
const fn cpu_phandle(hart: u32) -> u32 {
    1 + 2 * hart
}

/// Phandle for /cpus/cpu@{hart}/interrupt-controller (riscv,cpu-intc): even numbers starting at 2.
const fn intc_phandle(hart: u32) -> u32 {
    2 + 2 * hart
}

/// Phandle for /soc/interrupt-controller@c000000 (PLIC), allocated after every CPU/INTC pair.
const fn plic_phandle(harts: u32) -> u32 {
    1 + 2 * harts
}

/// Phandle for /soc/test@100000 (sifive_test/syscon, also the regmap target), after the PLIC.
const fn test_phandle(harts: u32) -> u32 {
    2 + 2 * harts
}

/// Phandle for the M-level IMSIC node on an AIA board.
const fn imsic_m_phandle(harts: u32) -> u32 {
    1 + 2 * harts
}

/// Phandle for the S-level IMSIC node on an AIA board.
const fn imsic_s_phandle(harts: u32) -> u32 {
    2 + 2 * harts
}

/// Phandle for the M-level APLIC node on an AIA board.
const fn aplic_m_phandle(harts: u32) -> u32 {
    3 + 2 * harts
}

/// Phandle for the S-level APLIC node on an AIA board.
const fn aplic_s_phandle(harts: u32) -> u32 {
    4 + 2 * harts
}

/// Phandle for /soc/test@100000 on an AIA board, after the IMSIC/APLIC nodes.
const fn test_phandle_aia(harts: u32) -> u32 {
    5 + 2 * harts
}

/// Phandle for /soc/iommu@base on an IOMMU board, after the AIA test phandle.
const fn iommu_phandle(harts: u32) -> u32 {
    6 + 2 * harts
}

/// Phandle of /soc/test@100000 (and the poweroff/reboot regmap) for this config.
fn test_phandle_for(cfg: &DtbConfig) -> u32 {
    if cfg.aia.is_some() {
        test_phandle_aia(cpu_count(cfg))
    } else {
        test_phandle(cpu_count(cfg))
    }
}

/// Effective hart count encoded into the tree; clamped to 1..=MAX_HARTS so the phandle
/// sequence stays dense and deterministic for direct build_dtb callers.
fn cpu_count(cfg: &DtbConfig) -> u32 {
    cfg.harts.clamp(1, crate::board::MAX_HARTS)
}

/// An initrd range advertised through /chosen/linux,initrd-start and -end.
///
/// end is exclusive (QEMU writes start + size). The properties are encoded as 64-bit
/// big-endian values (two cells), matching QEMU's qemu_fdt_setprop_u64 and Linux's
/// of_read_number(prop, len / 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitrdRange {
    /// Inclusive start address of the initrd in RAM.
    pub start: u64,
    /// Exclusive end address (start + initrd_size).
    pub end: u64,
}

impl InitrdRange {
    /// Construct an initrd range [start, end).
    pub const fn new(start: u64, end: u64) -> Self {
        Self { start, end }
    }
}

/// NS16550A UART wired to the PLIC (/soc/serial@base), also /chosen/stdout-path and
/// /aliases/serial0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialConfig {
    /// MMIO base; the node name is serial@base in hex.
    pub base: u64,
    /// MMIO size.
    pub size: u64,
    /// PLIC interrupt source number (QEMU VIRT_UART0 = 10).
    pub irq: u32,
    /// clock-frequency in Hz (QEMU's 3.6864 MHz reference clock).
    pub clock_hz: u32,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            base: 0x1000_0000,
            size: 0x100,
            irq: 10,
            clock_hz: 3_686_400,
        }
    }
}

/// sifive_test finisher / syscon (/soc/test@base), the regmap behind poweroff/reboot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestConfig {
    /// MMIO base; the node name is test@base in hex.
    pub base: u64,
    /// MMIO size.
    pub size: u64,
}

impl Default for TestConfig {
    fn default() -> Self {
        Self {
            base: 0x0010_0000,
            size: 0x1000,
        }
    }
}

/// Goldfish RTC wired to the PLIC (/soc/rtc@base).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtcConfig {
    /// MMIO base; the node name is rtc@base in hex.
    pub base: u64,
    /// MMIO size.
    pub size: u64,
    /// PLIC interrupt source number (QEMU VIRT_RTC = 11).
    pub irq: u32,
}

impl Default for RtcConfig {
    fn default() -> Self {
        Self {
            base: 0x0010_1000,
            size: 0x1000,
            irq: 11,
        }
    }
}

/// SiFive PLIC (/soc/interrupt-controller@base).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlicConfig {
    /// MMIO base; the node name is interrupt-controller@base in hex.
    pub base: u64,
    /// MMIO size (QEMU virt: 0x600000).
    pub size: u64,
    /// riscv,ndev (QEMU virt: 95).
    pub ndev: u32,
    /// PLIC context 0 interrupt number routed to the hart (M-mode external, QEMU 11).
    pub m_external_irq: u32,
    /// PLIC context 1 interrupt number routed to the hart (S-mode external, QEMU 9).
    pub s_external_irq: u32,
}

impl Default for PlicConfig {
    fn default() -> Self {
        Self {
            base: 0x0c00_0000,
            size: 0x0060_0000,
            ndev: 95,
            m_external_irq: 11,
            s_external_irq: 9,
        }
    }
}

/// QEMU `virt` AIA interrupt-controller geometry: M/S IMSIC interrupt files and M/S APLIC
/// domains (MSI delivery). Present only when [DtbConfig::aia] is set, so the default tree
/// remains byte-identical to the PLIC layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiaConfig {
    /// Base of the M-level IMSIC (QEMU virt: 0x2400_0000).
    pub imsic_m_base: u64,
    /// Base of the S-level IMSIC (QEMU virt: 0x2800_0000).
    pub imsic_s_base: u64,
    /// Per-hart IMSIC window size (QEMU virt: 0x1000).
    pub imsic_hart_size: u64,
    /// `riscv,guest-index-bits` on the S-level IMSIC (0 when absent). The S window is
    /// `harts * (imsic_hart_size << imsic_s_guest_bits)`. QEMU virt `aia-guests=1`: 1.
    pub imsic_s_guest_bits: u32,
    /// `riscv,num-ids` (QEMU virt: 0xff).
    pub imsic_num_ids: u32,
    /// Base of the M-level APLIC (QEMU virt: 0x0c00_0000).
    pub aplic_m_base: u64,
    /// Base of the S-level APLIC (QEMU virt: 0x0d00_0000).
    pub aplic_s_base: u64,
    /// APLIC window size (QEMU virt: 0x8000).
    pub aplic_size: u64,
    /// `riscv,num-sources` (QEMU virt: 0x60).
    pub aplic_num_sources: u32,
}

impl Default for AiaConfig {
    fn default() -> Self {
        Self {
            imsic_m_base: 0x2400_0000,
            imsic_s_base: 0x2800_0000,
            imsic_hart_size: 0x1000,
            imsic_s_guest_bits: 0,
            imsic_num_ids: 0xff,
            aplic_m_base: 0x0c00_0000,
            aplic_s_base: 0x0d00_0000,
            aplic_size: 0x8000,
            aplic_num_sources: 0x60,
        }
    }
}

/// SiFive CLINT (/soc/clint@base): M-mode software and timer interrupts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClintConfig {
    /// MMIO base; the node name is clint@base in hex.
    pub base: u64,
    /// MMIO size (QEMU virt: 0x10000).
    pub size: u64,
    /// M-mode software interrupt number (QEMU 3).
    pub m_software_irq: u32,
    /// M-mode timer interrupt number (QEMU 7).
    pub m_timer_irq: u32,
}

impl Default for ClintConfig {
    fn default() -> Self {
        Self {
            base: 0x0200_0000,
            size: 0x0001_0000,
            m_software_irq: 3,
            m_timer_irq: 7,
        }
    }
}

/// Values written through the sifive_test regmap for the root poweroff/reboot nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SysconConfig {
    /// poweroff value (QEMU FINISHER_PASS = 0x5555).
    pub poweroff_value: u32,
    /// reboot value (QEMU FINISHER_RESET = 0x7777).
    pub reboot_value: u32,
    /// Byte offset within the test/syscon page (QEMU 0).
    pub offset: u32,
}

impl Default for SysconConfig {
    fn default() -> Self {
        Self {
            poweroff_value: 0x5555,
            reboot_value: 0x7777,
            offset: 0,
        }
    }
}

/// QEMU fw_cfg MMIO frontend (root /fw-cfg@base, outside /soc).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FwCfgConfig {
    /// MMIO base; the node name is fw-cfg@base in hex.
    pub base: u64,
    /// MMIO size (QEMU virt: 0x18).
    pub size: u64,
}

impl Default for FwCfgConfig {
    fn default() -> Self {
        Self {
            base: 0x1010_0000,
            size: 0x18,
        }
    }
}

/// One virtio-mmio transport slot (/soc/virtio_mmio@base) on its own PLIC source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtioMmioConfig {
    /// MMIO base; the node name is virtio_mmio@base in hex.
    pub base: u64,
    /// DTS window size (QEMU virt: 0x1000; only the first 0x200 bytes decode).
    pub size: u64,
    /// PLIC interrupt source number (QEMU virt slots use 1..=8).
    pub irq: u32,
}

/// PCIe host bridge windows (/soc/pci@ecam_base), matching the QEMU GPEX DTB node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciConfig {
    pub ecam_base: u64,
    pub ecam_size: u64,
    pub mmio32_base: u64,
    pub mmio32_size: u64,
    pub mmio64_base: u64,
    pub mmio64_size: u64,
    pub pio_base: u64,
    pub pio_size: u64,
}

/// Platform RISC-V IOMMU node (/soc/iommu@base) matching QEMU `iommu-sys=on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IommuConfig {
    pub base: u64,
    pub size: u64,
    /// First APLIC_S wired interrupt source (four contiguous sources: base..=base+3).
    pub irq_base: u32,
}

/// Typed description of the generated device tree.
///
/// Default (and [DtbConfig::virt_1g]) matches the QEMU virt board with -m 1024, one hart
/// and the frozen base CPU profile. Every field is data: addresses, IRQs, ISA lists, model,
/// boot arguments, hart count and the optional initrd range can be overridden without
/// touching the encoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtbConfig {
    /// Root model string.
    pub model: String,
    /// Base of the single /memory@base region.
    pub ram_base: u64,
    /// Size of the single /memory@base region.
    pub ram_size: u64,
    /// /cpus timebase-frequency in Hz.
    pub timebase_hz: u32,
    /// Number of identical RV64 harts under /cpus (1..=MAX_HARTS; default 1).
    pub harts: u32,
    /// riscv,isa-base for the CPU and the prefix of the derived riscv,isa string.
    pub isa_base: String,
    /// riscv,isa-extensions string list for the CPU; also drives riscv,isa.
    pub isa_extensions: Vec<String>,
    /// mmu-type for the CPU (e.g. riscv,sv57).
    pub mmu_type: String,
    /// Optional Zicbom/Zicboz/Zicbop block sizes (bytes), omitted for frozen profiles.
    pub cbom_block_size: Option<u32>,
    pub cboz_block_size: Option<u32>,
    pub cbop_block_size: Option<u32>,
    /// /chosen/bootargs.
    pub bootargs: String,
    /// Optional /chosen/linux,initrd-start and -end range. QEMU overwrites these when
    /// -initrd is passed; simIR's boot loader must set them via this field.
    pub initrd: Option<InitrdRange>,
    /// NS16550A UART configuration.
    pub serial: SerialConfig,
    /// sifive_test/syscon configuration.
    pub test: TestConfig,
    /// Goldfish RTC configuration.
    pub rtc: RtcConfig,
    /// PLIC configuration.
    pub plic: PlicConfig,
    /// CLINT configuration.
    pub clint: ClintConfig,
    /// Poweroff/reboot syscon values.
    pub syscon: SysconConfig,
    /// Optional root fw_cfg node; absent from the default tree (golden-stable).
    pub fw_cfg: Option<FwCfgConfig>,
    /// virtio-mmio transport slots under /soc; empty in the default tree.
    pub virtio_mmio: Vec<VirtioMmioConfig>,
    /// Optional AIA interrupt-controller layout; `None` keeps the PLIC tree.
    pub aia: Option<AiaConfig>,
    /// Optional `/soc/pci@` ECAM host bridge node; absent from frozen trees.
    pub pci: Option<PciConfig>,
    /// Optional `/soc/iommu@` platform IOMMU node (ADR 0054); absent from frozen trees.
    pub iommu: Option<IommuConfig>,
}

impl Default for DtbConfig {
    fn default() -> Self {
        Self {
            model: VIRT_MODEL.to_string(),
            ram_base: 0x8000_0000,
            ram_size: 0x4000_0000,
            timebase_hz: VIRT_TIMEBASE_HZ,
            harts: 1,
            isa_base: DEFAULT_ISA_BASE.to_string(),
            isa_extensions: DEFAULT_ISA_EXTENSIONS
                .iter()
                .map(|ext| (*ext).to_string())
                .collect(),
            mmu_type: DEFAULT_MMU_TYPE.to_string(),
            cbom_block_size: None,
            cboz_block_size: None,
            cbop_block_size: None,
            bootargs: DEFAULT_BOOTARGS.to_string(),
            initrd: None,
            serial: SerialConfig::default(),
            test: TestConfig::default(),
            rtc: RtcConfig::default(),
            plic: PlicConfig::default(),
            clint: ClintConfig::default(),
            syscon: SysconConfig::default(),
            fw_cfg: None,
            virtio_mmio: Vec::new(),
            aia: None,
            pci: None,
            iommu: None,
        }
    }
}

impl DtbConfig {
    /// QEMU virt with 1 GiB RAM and the frozen base profile; identical to Default.
    pub fn virt_1g() -> Self {
        Self::default()
    }

    /// Replace /chosen/bootargs.
    pub fn with_bootargs(mut self, bootargs: impl Into<String>) -> Self {
        self.bootargs = bootargs.into();
        self
    }

    /// Set the number of harts encoded under /cpus.
    pub fn with_harts(mut self, harts: u32) -> Self {
        self.harts = harts;
        self
    }

    /// Advertise an initrd through /chosen/linux,initrd-start and -end.
    pub fn with_initrd(mut self, initrd: InitrdRange) -> Self {
        self.initrd = Some(initrd);
        self
    }

    /// Add the root fw_cfg node.
    pub fn with_fw_cfg(mut self, fw_cfg: FwCfgConfig) -> Self {
        self.fw_cfg = Some(fw_cfg);
        self
    }

    /// Add one virtio-mmio transport slot under /soc.
    pub fn with_virtio_mmio(mut self, slot: VirtioMmioConfig) -> Self {
        self.virtio_mmio.push(slot);
        self
    }

    /// Add the `/soc/pci@` ECAM host bridge node.
    pub fn with_pci(mut self, pci: PciConfig) -> Self {
        self.pci = Some(pci);
        self
    }

    /// Add the `/soc/iommu@` platform IOMMU node and the PCIe `iommu-map` link.
    pub fn with_iommu(mut self, iommu: IommuConfig) -> Self {
        self.iommu = Some(iommu);
        self
    }

    /// QEMU `virt` with the full platform device set (fw_cfg + eight virtio-mmio slots
    /// on PLIC sources 1..=8) and 128 MiB RAM, mirroring `BoardSpec::virt_full`.
    pub fn virt_full() -> Self {
        let mut cfg = Self {
            ram_size: 0x0800_0000,
            fw_cfg: Some(FwCfgConfig::default()),
            ..Self::default()
        };
        for slot in 0..8u64 {
            cfg.virtio_mmio.push(VirtioMmioConfig {
                base: 0x1000_1000 + slot * 0x1000,
                size: 0x1000,
                irq: 1 + slot as u32,
            });
        }
        cfg
    }

    /// QEMU `virt` with `-machine virt,aia=aplic-imsic` (128 MiB, M/S IMSIC + M/S APLIC).
    pub fn virt_aia() -> Self {
        let mut cfg = Self {
            ram_size: 0x0800_0000,
            aia: Some(AiaConfig::default()),
            ..Self::default()
        };
        for ext in ["sstc", "zicntr", "zihpm", "svadu", "smaia", "ssaia"] {
            cfg.isa_extensions.push(ext.to_string());
        }
        cfg
    }

    /// QEMU `virt` with `-machine virt,aia=aplic-imsic,aia-guests=1` and H (128 MiB).
    pub fn virt_hypervisor_aia() -> Self {
        let mut cfg = Self {
            ram_size: 0x0800_0000,
            aia: Some(AiaConfig {
                imsic_s_guest_bits: 1,
                ..AiaConfig::default()
            }),
            ..Self::default()
        };
        for ext in ["sstc", "zicntr", "zihpm", "svadu", "smaia", "ssaia", "h"] {
            cfg.isa_extensions.push(ext.to_string());
        }
        cfg
    }

    /// Derive the riscv,isa string from [isa_base](Self::isa_base) and
    /// [isa_extensions](Self::isa_extensions).
    ///
    /// Single-letter extensions not already present in the base are appended in list order
    /// (so the default list yields rv64imafdc), then multi-letter extensions are appended
    /// with underscore separators. Extension order follows the configured list, which keeps
    /// the output canonical for the default list and deterministic for any custom list.
    pub fn isa_string(&self) -> String {
        let mut isa = self.isa_base.clone();
        let mut singles = base_single_letter_part(&self.isa_base).to_string();
        for ext in &self.isa_extensions {
            if ext.len() == 1 {
                let ch = ext.as_bytes()[0] as char;
                if !singles.contains(ch) {
                    isa.push(ch);
                    singles.push(ch);
                }
            }
        }
        for ext in &self.isa_extensions {
            if ext.len() > 1 {
                isa.push('_');
                isa.push_str(ext);
            }
        }
        isa
    }

    /// Build the flattened device tree blob. Equivalent to [build_dtb].
    pub fn build(&self) -> Vec<u8> {
        build_dtb(self)
    }
}

/// Return the single-letter suffix of a base ISA string (rv64i -> i, rv64imafdc -> imafdc,
/// rv128i -> i). Used to avoid emitting duplicate single-letter extensions.
fn base_single_letter_part(isa_base: &str) -> &str {
    let rest = isa_base.strip_prefix("rv").unwrap_or(isa_base);
    let split = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    &rest[split..]
}

/// Node path shared by /chosen/stdout-path and /aliases/serial0.
fn serial_node_path(cfg: &DtbConfig) -> String {
    format!("/soc/serial@{:x}", cfg.serial.base)
}

/// Build a deterministic FDT/DTB blob for config.
///
/// The result is a pure function of config: no timestamps, randomness, host paths or
/// environment are consulted. Layout: 40-byte header, 16-byte empty memory reservation block
/// (8-byte aligned), 4-byte aligned structure block, strings block immediately after the
/// structure block, totalsize equal to the exact blob length.
pub fn build_dtb(config: &DtbConfig) -> Vec<u8> {
    let mut writer = FdtWriter::new();
    encode_tree(&mut writer, config);
    let structs = writer.structs;
    let strings = writer.strings;
    debug_assert!(
        structs.len().is_multiple_of(4),
        "structure block must be word aligned"
    );

    let off_mem_rsvmap = FDT_HEADER_SIZE;
    let off_dt_struct = off_mem_rsvmap + FDT_RSVMAP_SIZE;
    let off_dt_strings = off_dt_struct + structs.len();
    let totalsize = off_dt_strings + strings.len();
    debug_assert!(
        off_dt_struct.is_multiple_of(4),
        "struct block must be word aligned"
    );
    debug_assert!(
        off_dt_strings.is_multiple_of(4),
        "strings block must be word aligned"
    );

    let totalsize = u32::try_from(totalsize).expect("FDT totalsize exceeds u32");
    let off_dt_struct = u32::try_from(off_dt_struct).expect("FDT struct offset exceeds u32");
    let off_dt_strings = u32::try_from(off_dt_strings).expect("FDT strings offset exceeds u32");
    let off_mem_rsvmap = u32::try_from(off_mem_rsvmap).expect("FDT rsvmap offset exceeds u32");
    let size_dt_strings = u32::try_from(strings.len()).expect("FDT strings block exceeds u32");
    let size_dt_struct = u32::try_from(structs.len()).expect("FDT struct block exceeds u32");

    let mut out = Vec::with_capacity(totalsize as usize);
    out.extend_from_slice(&FDT_MAGIC.to_be_bytes());
    out.extend_from_slice(&totalsize.to_be_bytes());
    out.extend_from_slice(&off_dt_struct.to_be_bytes());
    out.extend_from_slice(&off_dt_strings.to_be_bytes());
    out.extend_from_slice(&off_mem_rsvmap.to_be_bytes());
    out.extend_from_slice(&FDT_VERSION.to_be_bytes());
    out.extend_from_slice(&FDT_LAST_COMP_VERSION.to_be_bytes());
    out.extend_from_slice(&FDT_BOOT_CPUID.to_be_bytes());
    out.extend_from_slice(&size_dt_strings.to_be_bytes());
    out.extend_from_slice(&size_dt_struct.to_be_bytes());
    debug_assert_eq!(out.len(), FDT_HEADER_SIZE);
    // Empty memory reservation block: a single zero address/size terminator.
    out.extend_from_slice(&[0u8; FDT_RSVMAP_SIZE]);
    out.extend_from_slice(&structs);
    out.extend_from_slice(&strings);
    debug_assert_eq!(out.len(), totalsize as usize);
    out
}

/// Emit the complete tree in a fixed, documented order.
fn encode_tree(w: &mut FdtWriter, cfg: &DtbConfig) {
    let serial_path = serial_node_path(cfg);

    w.begin_node("");
    w.prop_u32("#address-cells", 2);
    w.prop_u32("#size-cells", 2);
    w.prop_str("compatible", ROOT_COMPATIBLE);
    w.prop_str("model", &cfg.model);

    encode_poweroff(w, cfg);
    encode_reboot(w, cfg);
    encode_memory(w, cfg);
    encode_cpus(w, cfg);
    encode_aliases(w, &serial_path);
    encode_chosen(w, cfg, &serial_path);
    encode_fw_cfg(w, cfg);
    encode_soc(w, cfg);

    w.end_node();
    w.token(FDT_END);
}

/// Root /poweroff node: write value to offset of the test/syscon regmap.
fn encode_poweroff(w: &mut FdtWriter, cfg: &DtbConfig) {
    w.begin_node("poweroff");
    w.prop_u32("value", cfg.syscon.poweroff_value);
    w.prop_u32("offset", cfg.syscon.offset);
    w.prop_u32("regmap", test_phandle_for(cfg));
    w.prop_str("compatible", "syscon-poweroff");
    w.end_node();
}

/// Root /reboot node: write value to offset of the test/syscon regmap.
fn encode_reboot(w: &mut FdtWriter, cfg: &DtbConfig) {
    w.begin_node("reboot");
    w.prop_u32("value", cfg.syscon.reboot_value);
    w.prop_u32("offset", cfg.syscon.offset);
    w.prop_u32("regmap", test_phandle_for(cfg));
    w.prop_str("compatible", "syscon-reboot");
    w.end_node();
}

/// /memory@ram_base with a 2-address-cell/2-size-cell reg.
fn encode_memory(w: &mut FdtWriter, cfg: &DtbConfig) {
    w.begin_node(&format!("memory@{:x}", cfg.ram_base));
    w.prop_str("device_type", "memory");
    w.prop_reg("reg", cfg.ram_base, cfg.ram_size);
    w.end_node();
}

/// /cpus with cpu@0..N-1, each CPU's interrupt controller, and /cpus/cpu-map.
fn encode_cpus(w: &mut FdtWriter, cfg: &DtbConfig) {
    let harts = cpu_count(cfg);
    w.begin_node("cpus");
    w.prop_u32("#address-cells", 1);
    w.prop_u32("#size-cells", 0);
    w.prop_u32("timebase-frequency", cfg.timebase_hz);

    let extensions: Vec<&str> = cfg.isa_extensions.iter().map(String::as_str).collect();
    let isa = cfg.isa_string();
    for hart in 0..harts {
        w.begin_node(&format!("cpu@{hart}"));
        w.prop_u32("phandle", cpu_phandle(hart));
        w.prop_str("device_type", "cpu");
        w.prop_u32("reg", hart);
        w.prop_str("status", "okay");
        w.prop_str("compatible", "riscv");
        w.prop_string_list("riscv,isa-extensions", &extensions);
        w.prop_str("riscv,isa-base", &cfg.isa_base);
        w.prop_str("riscv,isa", &isa);
        w.prop_str("mmu-type", &cfg.mmu_type);
        if let Some(size) = cfg.cbom_block_size {
            w.prop_u32("riscv,cbom-block-size", size);
        }
        if let Some(size) = cfg.cboz_block_size {
            w.prop_u32("riscv,cboz-block-size", size);
        }
        if let Some(size) = cfg.cbop_block_size {
            w.prop_u32("riscv,cbop-block-size", size);
        }
        w.begin_node("interrupt-controller");
        w.prop_u32("#interrupt-cells", 1);
        w.prop_empty("interrupt-controller");
        w.prop_str("compatible", "riscv,cpu-intc");
        w.prop_u32("phandle", intc_phandle(hart));
        w.end_node();
        w.end_node();
    }

    w.begin_node("cpu-map");
    w.begin_node("cluster0");
    for hart in 0..harts {
        w.begin_node(&format!("core{hart}"));
        w.prop_u32("cpu", cpu_phandle(hart));
        w.end_node();
    }
    w.end_node();
    w.end_node();

    w.end_node();
}

/// /aliases with serial0 pointing at the UART node.
fn encode_aliases(w: &mut FdtWriter, serial_path: &str) {
    w.begin_node("aliases");
    w.prop_str("serial0", serial_path);
    w.end_node();
}

/// /chosen: bootargs, stdout-path and the optional initrd range.
fn encode_chosen(w: &mut FdtWriter, cfg: &DtbConfig, serial_path: &str) {
    w.begin_node("chosen");
    w.prop_str("bootargs", &cfg.bootargs);
    w.prop_str("stdout-path", serial_path);
    if let Some(initrd) = cfg.initrd {
        w.prop_u64("linux,initrd-start", initrd.start);
        w.prop_u64("linux,initrd-end", initrd.end);
    }
    w.end_node();
}

/// Root /fw-cfg@base node (QEMU places it outside /soc); absent unless configured.
fn encode_fw_cfg(w: &mut FdtWriter, cfg: &DtbConfig) {
    let Some(fw) = &cfg.fw_cfg else {
        return;
    };
    w.begin_node(&format!("fw-cfg@{:x}", fw.base));
    w.prop_empty("dma-coherent");
    w.prop_reg("reg", fw.base, fw.size);
    w.prop_str("compatible", "qemu,fw-cfg-mmio");
    w.end_node();
}

/// /soc and its devices in fixed order: UART, test/syscon, RTC, virtio-mmio (descending
/// address order, QEMU parity), PLIC, CLINT.
fn encode_soc(w: &mut FdtWriter, cfg: &DtbConfig) {
    let harts = cpu_count(cfg);
    if let Some(aia) = cfg.aia {
        encode_soc_aia(w, cfg, harts, aia);
        return;
    }
    let plic = plic_phandle(harts);
    w.begin_node("soc");
    w.prop_u32("#address-cells", 2);
    w.prop_u32("#size-cells", 2);
    w.prop_str("compatible", "simple-bus");
    w.prop_empty("ranges");

    // NS16550A UART on PLIC source serial.irq.
    w.begin_node(&format!("serial@{:x}", cfg.serial.base));
    w.prop_u32("interrupts", cfg.serial.irq);
    w.prop_u32("interrupt-parent", plic);
    w.prop_u32("clock-frequency", cfg.serial.clock_hz);
    w.prop_reg("reg", cfg.serial.base, cfg.serial.size);
    w.prop_str("compatible", "ns16550a");
    w.end_node();

    // sifive_test finisher, also a syscon and the regmap for poweroff/reboot.
    w.begin_node(&format!("test@{:x}", cfg.test.base));
    w.prop_u32("phandle", test_phandle(harts));
    w.prop_reg("reg", cfg.test.base, cfg.test.size);
    w.prop_string_list("compatible", &["sifive,test1", "sifive,test0", "syscon"]);
    w.end_node();

    // Goldfish RTC on PLIC source rtc.irq.
    w.begin_node(&format!("rtc@{:x}", cfg.rtc.base));
    w.prop_u32("interrupts", cfg.rtc.irq);
    w.prop_u32("interrupt-parent", plic);
    w.prop_reg("reg", cfg.rtc.base, cfg.rtc.size);
    w.prop_str("compatible", "google,goldfish-rtc");
    w.end_node();

    // virtio-mmio transports in descending address order (QEMU's /soc layout), each on
    // its own PLIC source. Empty slots still advertise the transport node.
    let mut virtio: Vec<&VirtioMmioConfig> = cfg.virtio_mmio.iter().collect();
    virtio.sort_by_key(|slot| std::cmp::Reverse(slot.base));
    for slot in virtio {
        w.begin_node(&format!("virtio_mmio@{:x}", slot.base));
        w.prop_u32("interrupts", slot.irq);
        w.prop_u32("interrupt-parent", plic);
        w.prop_reg("reg", slot.base, slot.size);
        w.prop_str("compatible", "virtio,mmio");
        w.end_node();
    }

    // PLIC: per hart, context 2*h (M-mode external) and context 2*h+1 (S-mode external) target
    // that hart's interrupt controller. QEMU's virt reports #address-cells = 0 here.
    w.begin_node(&format!("interrupt-controller@{:x}", cfg.plic.base));
    w.prop_u32("phandle", plic);
    w.prop_u32("riscv,ndev", cfg.plic.ndev);
    w.prop_reg("reg", cfg.plic.base, cfg.plic.size);
    let mut plic_cells = Vec::with_capacity(harts as usize * 4);
    for hart in 0..harts {
        plic_cells.extend_from_slice(&[
            intc_phandle(hart),
            cfg.plic.m_external_irq,
            intc_phandle(hart),
            cfg.plic.s_external_irq,
        ]);
    }
    w.prop_cells("interrupts-extended", &plic_cells);
    w.prop_empty("interrupt-controller");
    w.prop_string_list("compatible", &["sifive,plic-1.0.0", "riscv,plic0"]);
    w.prop_u32("#address-cells", 0);
    w.prop_u32("#interrupt-cells", 1);
    w.end_node();

    // CLINT: per hart, M-mode software (3) and timer (7) interrupts target that hart's
    // interrupt controller.
    w.begin_node(&format!("clint@{:x}", cfg.clint.base));
    let mut clint_cells = Vec::with_capacity(harts as usize * 4);
    for hart in 0..harts {
        clint_cells.extend_from_slice(&[
            intc_phandle(hart),
            cfg.clint.m_software_irq,
            intc_phandle(hart),
            cfg.clint.m_timer_irq,
        ]);
    }
    w.prop_cells("interrupts-extended", &clint_cells);
    w.prop_reg("reg", cfg.clint.base, cfg.clint.size);
    w.prop_string_list("compatible", &["sifive,clint0", "riscv,clint0"]);
    w.end_node();

    encode_pci(w, cfg, PciInterrupts::Plic(plic));
    w.end_node();
}

/// Emit the `/soc/pci@` ECAM host bridge node (QEMU GPEX shape: reg, ranges, bus-range,
/// interrupt-map swizzle, optional AIA `msi-parent`). Absent unless `cfg.pci` is set.
fn encode_pci(w: &mut FdtWriter, cfg: &DtbConfig, interrupts: PciInterrupts) {
    let Some(pci) = cfg.pci else {
        return;
    };
    w.begin_node(&format!("pci@{:x}", pci.ecam_base));
    w.prop_u32("#address-cells", 3);
    w.prop_u32("#interrupt-cells", 1);
    w.prop_u32("#size-cells", 2);
    w.prop_str("compatible", "pci-host-ecam-generic");
    w.prop_str("device_type", "pci");
    w.prop_u32("linux,pci-domain", 0);
    let last_bus = if pci.ecam_size >= 0x10_0000 {
        (pci.ecam_size / 0x10_0000 - 1).min(0xff) as u32
    } else {
        0
    };
    w.prop_cells("bus-range", &[0, last_bus]);
    w.prop_empty("dma-coherent");
    if let PciInterrupts::Aia { imsic_s, .. } = interrupts {
        w.prop_u32("msi-parent", imsic_s);
    }
    if let (Some(_), PciInterrupts::Aia { .. }) = (cfg.iommu, interrupts) {
        w.prop_cells(
            "iommu-map",
            &[0, iommu_phandle(cpu_count(cfg)), 0, 0x1_0000],
        );
    }
    w.prop_reg("reg", pci.ecam_base, pci.ecam_size);
    let mut ranges = Vec::with_capacity(21);
    for (kind, child_base, parent_base, size) in [
        (0x0100_0000u32, 0u64, pci.pio_base, pci.pio_size),
        (
            0x0200_0000u32,
            pci.mmio32_base,
            pci.mmio32_base,
            pci.mmio32_size,
        ),
        (
            0x0300_0000u32,
            pci.mmio64_base,
            pci.mmio64_base,
            pci.mmio64_size,
        ),
    ] {
        push_u64_cells(&mut ranges, child_base);
        push_u64_cells(&mut ranges, parent_base);
        push_u64_cells(&mut ranges, size);
        // The PCI address is a 3-cell phys.hi/phys.mid/phys.lo triple where the range kind
        // occupies phys.hi; rebuild the first cell ahead of the two address cells.
        let pos = ranges.len() - 6;
        ranges.insert(pos, kind);
    }
    w.prop_cells("ranges", &ranges);
    w.prop_cells("interrupt-map-mask", &[0x1800, 0, 0, 7]);
    let mut map = Vec::with_capacity(16 * 7);
    for dev in 0..4u32 {
        for pin in 0..4u32 {
            let irq_nr = 0x20 + ((pin + dev) % 4);
            map.push(dev << 11);
            map.push(0);
            map.push(0);
            map.push(pin + 1);
            match interrupts {
                PciInterrupts::Plic(phandle) => {
                    map.push(phandle);
                    map.push(irq_nr);
                }
                PciInterrupts::Aia { parent, .. } => {
                    map.push(parent);
                    map.push(irq_nr);
                    map.push(4);
                }
            }
        }
    }
    w.prop_cells("interrupt-map", &map);
    w.end_node();
}

fn push_u64_cells(out: &mut Vec<u32>, value: u64) {
    out.push((value >> 32) as u32);
    out.push(value as u32);
}

/// Interrupt routing target for the PCIe host node.
#[derive(Clone, Copy)]
enum PciInterrupts {
    Plic(u32),
    Aia { parent: u32, imsic_s: u32 },
}

/// Per-hart IMSIC `interrupts-extended` pairs `[cpu-intc phandle, line]` in hart order.
fn imsic_cells(harts: u32, line: u32) -> Vec<u32> {
    let mut cells = Vec::with_capacity(harts as usize * 2);
    for hart in 0..harts {
        cells.extend_from_slice(&[intc_phandle(hart), line]);
    }
    cells
}

/// AIA /soc layout: same fixed node order as the PLIC tree, with M/S IMSIC and M/S APLIC
/// domains (MSI delivery, M domain delegating sources to its S child) replacing the PLIC.
/// Device interrupts use two-cell specifiers on APLIC_S (`<source 4>` level-high).
fn encode_soc_aia(w: &mut FdtWriter, cfg: &DtbConfig, harts: u32, aia: AiaConfig) {
    let imsic_m = imsic_m_phandle(harts);
    let imsic_s = imsic_s_phandle(harts);
    let aplic_m = aplic_m_phandle(harts);
    let aplic_s = aplic_s_phandle(harts);
    let imsic_m_window = aia.imsic_hart_size * u64::from(harts);
    let imsic_s_window = (aia.imsic_hart_size << aia.imsic_s_guest_bits) * u64::from(harts);
    w.begin_node("soc");
    w.prop_u32("#address-cells", 2);
    w.prop_u32("#size-cells", 2);
    w.prop_str("compatible", "simple-bus");
    w.prop_empty("ranges");

    // NS16550A UART on APLIC_S source serial.irq.
    w.begin_node(&format!("serial@{:x}", cfg.serial.base));
    w.prop_cells("interrupts", &[cfg.serial.irq, 4]);
    w.prop_u32("interrupt-parent", aplic_s);
    w.prop_u32("clock-frequency", cfg.serial.clock_hz);
    w.prop_reg("reg", cfg.serial.base, cfg.serial.size);
    w.prop_str("compatible", "ns16550a");
    w.end_node();

    // sifive_test finisher, also a syscon and the regmap for poweroff/reboot.
    w.begin_node(&format!("test@{:x}", cfg.test.base));
    w.prop_u32("phandle", test_phandle_aia(harts));
    w.prop_reg("reg", cfg.test.base, cfg.test.size);
    w.prop_string_list("compatible", &["sifive,test1", "sifive,test0", "syscon"]);
    w.end_node();

    // Goldfish RTC on APLIC_S source rtc.irq.
    w.begin_node(&format!("rtc@{:x}", cfg.rtc.base));
    w.prop_cells("interrupts", &[cfg.rtc.irq, 4]);
    w.prop_u32("interrupt-parent", aplic_s);
    w.prop_reg("reg", cfg.rtc.base, cfg.rtc.size);
    w.prop_str("compatible", "google,goldfish-rtc");
    w.end_node();

    // virtio-mmio transports in descending address order on APLIC_S sources.
    let mut virtio: Vec<&VirtioMmioConfig> = cfg.virtio_mmio.iter().collect();
    virtio.sort_by_key(|slot| std::cmp::Reverse(slot.base));
    for slot in virtio {
        w.begin_node(&format!("virtio_mmio@{:x}", slot.base));
        w.prop_cells("interrupts", &[slot.irq, 4]);
        w.prop_u32("interrupt-parent", aplic_s);
        w.prop_reg("reg", slot.base, slot.size);
        w.prop_str("compatible", "virtio,mmio");
        w.end_node();
    }

    // Platform RISC-V IOMMU (QEMU `iommu-sys=on`): four edge-low interrupts on the
    // S-level APLIC and MSI parent S IMSIC; the PCIe iommu-map links RIDs to this phandle.
    if let Some(iommu) = cfg.iommu {
        w.begin_node(&format!("iommu@{:x}", iommu.base));
        w.prop_u32("msi-parent", imsic_s);
        let mut irqs = Vec::with_capacity(8);
        for offset in 0..4u32 {
            irqs.push(iommu.irq_base + offset);
            irqs.push(1);
        }
        w.prop_cells("interrupts", &irqs);
        w.prop_u32("interrupt-parent", aplic_s);
        w.prop_reg("reg", iommu.base, iommu.size);
        w.prop_u32("phandle", iommu_phandle(harts));
        w.prop_u32("#iommu-cells", 1);
        w.prop_str("compatible", "riscv,iommu");
        w.end_node();
    }

    // S-level APLIC: MSI delivery into the S-level IMSIC.
    w.begin_node(&format!("interrupt-controller@{:x}", aia.aplic_s_base));
    w.prop_u32("phandle", aplic_s);
    w.prop_u32("riscv,num-sources", aia.aplic_num_sources);
    w.prop_reg("reg", aia.aplic_s_base, aia.aplic_size);
    w.prop_u32("msi-parent", imsic_s);
    w.prop_empty("interrupt-controller");
    w.prop_u32("#interrupt-cells", 2);
    w.prop_u32("#address-cells", 0);
    w.prop_string_list("compatible", &["qemu,aplic", "riscv,aplic"]);
    w.end_node();

    // M-level APLIC: MSI delivery into the M-level IMSIC and delegation to the S child.
    w.begin_node(&format!("interrupt-controller@{:x}", aia.aplic_m_base));
    w.prop_u32("phandle", aplic_m);
    w.prop_cells("riscv,delegation", &[aplic_s, 1, aia.aplic_num_sources]);
    w.prop_u32("riscv,children", aplic_s);
    w.prop_u32("riscv,num-sources", aia.aplic_num_sources);
    w.prop_reg("reg", aia.aplic_m_base, aia.aplic_size);
    w.prop_u32("msi-parent", imsic_m);
    w.prop_empty("interrupt-controller");
    w.prop_u32("#interrupt-cells", 2);
    w.prop_u32("#address-cells", 0);
    w.prop_string_list("compatible", &["qemu,aplic", "riscv,aplic"]);
    w.end_node();

    // S-level IMSIC: per-hart interrupt file pages (host + guest files), S-mode
    // external line (9).
    w.begin_node(&format!("interrupt-controller@{:x}", aia.imsic_s_base));
    w.prop_u32("phandle", imsic_s);
    if aia.imsic_s_guest_bits != 0 {
        w.prop_u32("riscv,guest-index-bits", aia.imsic_s_guest_bits);
    }
    w.prop_u32("riscv,num-ids", aia.imsic_num_ids);
    w.prop_reg("reg", aia.imsic_s_base, imsic_s_window);
    w.prop_cells("interrupts-extended", &imsic_cells(harts, 9));
    w.prop_empty("msi-controller");
    w.prop_empty("interrupt-controller");
    w.prop_u32("#interrupt-cells", 0);
    w.prop_string_list("compatible", &["qemu,imsics", "riscv,imsics"]);
    w.end_node();

    // M-level IMSIC: per-hart interrupt file pages, M-mode external line (11).
    w.begin_node(&format!("interrupt-controller@{:x}", aia.imsic_m_base));
    w.prop_u32("phandle", imsic_m);
    w.prop_u32("riscv,num-ids", aia.imsic_num_ids);
    w.prop_reg("reg", aia.imsic_m_base, imsic_m_window);
    w.prop_cells("interrupts-extended", &imsic_cells(harts, 11));
    w.prop_empty("msi-controller");
    w.prop_empty("interrupt-controller");
    w.prop_u32("#interrupt-cells", 0);
    w.prop_string_list("compatible", &["qemu,imsics", "riscv,imsics"]);
    w.end_node();

    // CLINT: per hart, M-mode software (3) and timer (7) interrupts.
    w.begin_node(&format!("clint@{:x}", cfg.clint.base));
    let mut clint_cells = Vec::with_capacity(harts as usize * 4);
    for hart in 0..harts {
        clint_cells.extend_from_slice(&[
            intc_phandle(hart),
            cfg.clint.m_software_irq,
            intc_phandle(hart),
            cfg.clint.m_timer_irq,
        ]);
    }
    w.prop_cells("interrupts-extended", &clint_cells);
    w.prop_reg("reg", cfg.clint.base, cfg.clint.size);
    w.prop_string_list("compatible", &["sifive,clint0", "riscv,clint0"]);
    w.end_node();

    encode_pci(
        w,
        cfg,
        PciInterrupts::Aia {
            parent: aplic_s,
            imsic_s,
        },
    );
    w.end_node();
}

/// Big-endian FDT writer for the structure and strings blocks.
struct FdtWriter {
    /// Structure block tokens (BEGIN_NODE, PROP, END_NODE, END) plus 4-byte padding.
    structs: Vec<u8>,
    /// Property-name strings, each NUL-terminated, in first-encounter order.
    strings: Vec<u8>,
    /// Interned property names and their offsets into strings.
    names: Vec<(&'static str, u32)>,
}

impl FdtWriter {
    fn new() -> Self {
        Self {
            structs: Vec::new(),
            strings: Vec::new(),
            names: Vec::new(),
        }
    }

    /// Append a 32-bit big-endian word to the structure block.
    fn token(&mut self, value: u32) {
        self.structs.extend_from_slice(&value.to_be_bytes());
    }

    /// Pad the structure block to a 4-byte boundary with zero bytes.
    fn align4(&mut self) {
        while !self.structs.len().is_multiple_of(4) {
            self.structs.push(0);
        }
    }

    /// Intern a property name, returning its offset into the strings block.
    fn string_offset(&mut self, name: &'static str) -> u32 {
        if let Some((_, offset)) = self.names.iter().find(|(known, _)| *known == name) {
            return *offset;
        }
        let offset = u32::try_from(self.strings.len()).expect("FDT strings block exceeds u32");
        self.strings.extend_from_slice(name.as_bytes());
        self.strings.push(0);
        self.names.push((name, offset));
        offset
    }

    /// Emit FDT_BEGIN_NODE followed by the NUL-terminated, 4-byte padded node name.
    fn begin_node(&mut self, name: &str) {
        self.token(FDT_BEGIN_NODE);
        self.structs.extend_from_slice(name.as_bytes());
        self.structs.push(0);
        self.align4();
    }

    /// Emit FDT_END_NODE.
    fn end_node(&mut self) {
        self.token(FDT_END_NODE);
    }

    /// Emit FDT_PROP with a raw value, padded to a 4-byte boundary.
    fn prop(&mut self, name: &'static str, value: &[u8]) {
        let name_offset = self.string_offset(name);
        let len = u32::try_from(value.len()).expect("FDT property value exceeds u32");
        self.token(FDT_PROP);
        self.token(len);
        self.token(name_offset);
        self.structs.extend_from_slice(value);
        self.align4();
    }

    /// Emit an empty (boolean) property.
    fn prop_empty(&mut self, name: &'static str) {
        self.prop(name, &[]);
    }

    /// Emit a single-cell property.
    fn prop_u32(&mut self, name: &'static str, value: u32) {
        self.prop(name, &value.to_be_bytes());
    }

    /// Emit a 64-bit property as two big-endian cells.
    fn prop_u64(&mut self, name: &'static str, value: u64) {
        self.prop(name, &value.to_be_bytes());
    }

    /// Emit a cell array (each cell big-endian u32).
    fn prop_cells(&mut self, name: &'static str, cells: &[u32]) {
        let mut value = Vec::with_capacity(cells.len() * 4);
        for cell in cells {
            value.extend_from_slice(&cell.to_be_bytes());
        }
        self.prop(name, &value);
    }

    /// Emit a NUL-terminated string property.
    fn prop_str(&mut self, name: &'static str, value: &str) {
        let mut bytes = Vec::with_capacity(value.len() + 1);
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
        self.prop(name, &bytes);
    }

    /// Emit a string-list property: each entry NUL-terminated, including the last.
    fn prop_string_list<S: AsRef<str>>(&mut self, name: &'static str, values: &[S]) {
        let mut bytes = Vec::new();
        for value in values {
            bytes.extend_from_slice(value.as_ref().as_bytes());
            bytes.push(0);
        }
        self.prop(name, &bytes);
    }

    /// Emit a reg property in the parent's 2-address-cell, 2-size-cell format.
    fn prop_reg(&mut self, name: &'static str, base: u64, size: u64) {
        self.prop_cells(
            name,
            &[
                (base >> 32) as u32,
                base as u32,
                (size >> 32) as u32,
                size as u32,
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------------------------------
    // Minimal test-side FDT reader: parses and validates the blob so tests assert on the
    // tree, not on builder internals. It checks alignment, padding, string offsets, token
    // structure, duplicate properties and the memory reservation terminator.
    // ---------------------------------------------------------------------------------------

    #[derive(Debug, Clone, Copy)]
    struct Header {
        magic: u32,
        totalsize: u32,
        off_dt_struct: u32,
        off_dt_strings: u32,
        off_mem_rsvmap: u32,
        version: u32,
        last_comp_version: u32,
        boot_cpuid_phys: u32,
        size_dt_strings: u32,
        size_dt_struct: u32,
    }

    fn be32_at(bytes: &[u8], offset: usize) -> u32 {
        u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("4 bytes"))
    }

    fn be64_at(bytes: &[u8], offset: usize) -> u64 {
        u64::from_be_bytes(bytes[offset..offset + 8].try_into().expect("8 bytes"))
    }

    impl Header {
        fn parse(bytes: &[u8]) -> Self {
            assert!(
                bytes.len() >= FDT_HEADER_SIZE,
                "FDT shorter than its header"
            );
            Self {
                magic: be32_at(bytes, 0),
                totalsize: be32_at(bytes, 4),
                off_dt_struct: be32_at(bytes, 8),
                off_dt_strings: be32_at(bytes, 12),
                off_mem_rsvmap: be32_at(bytes, 16),
                version: be32_at(bytes, 20),
                last_comp_version: be32_at(bytes, 24),
                boot_cpuid_phys: be32_at(bytes, 28),
                size_dt_strings: be32_at(bytes, 32),
                size_dt_struct: be32_at(bytes, 36),
            }
        }
    }

    #[derive(Debug)]
    struct Node {
        name: String,
        props: Vec<(String, Vec<u8>)>,
        children: Vec<Node>,
    }

    #[derive(Debug)]
    struct Fdt {
        bytes: Vec<u8>,
        header: Header,
        rsvmap: Vec<(u64, u64)>,
        root: Node,
    }

    struct Cursor<'a> {
        structs: &'a [u8],
        strings: &'a [u8],
        pos: usize,
    }

    impl<'a> Cursor<'a> {
        fn u32(&mut self) -> u32 {
            assert!(
                self.pos + 4 <= self.structs.len(),
                "truncated FDT token at struct offset {}",
                self.pos
            );
            let value = be32_at(self.structs, self.pos);
            self.pos += 4;
            value
        }

        fn align4(&mut self) {
            while !self.pos.is_multiple_of(4) {
                assert_eq!(
                    self.structs[self.pos], 0,
                    "non-zero padding at struct offset {}",
                    self.pos
                );
                self.pos += 1;
            }
        }

        fn cstr(&mut self) -> &'a str {
            let start = self.pos;
            let Some(rel) = self.structs[start..].iter().position(|&b| b == 0) else {
                panic!("unterminated string at struct offset {start}");
            };
            let end = start + rel;
            self.pos = end + 1;
            let text = std::str::from_utf8(&self.structs[start..end]).expect("UTF-8 string");
            self.align4();
            text
        }

        fn node(&mut self) -> Node {
            assert_eq!(self.u32(), FDT_BEGIN_NODE, "expected FDT_BEGIN_NODE");
            let name = self.cstr().to_owned();
            let mut node = Node {
                name,
                props: Vec::new(),
                children: Vec::new(),
            };
            loop {
                let tag_pos = self.pos;
                match self.u32() {
                    FDT_PROP => {
                        let len = self.u32() as usize;
                        let nameoff = self.u32() as usize;
                        assert!(
                            nameoff < self.strings.len(),
                            "property name offset {nameoff} out of bounds"
                        );
                        let rel = self.strings[nameoff..]
                            .iter()
                            .position(|&b| b == 0)
                            .expect("property name NUL terminator");
                        let pname = std::str::from_utf8(&self.strings[nameoff..nameoff + rel])
                            .expect("UTF-8 property name")
                            .to_owned();
                        assert!(
                            self.pos + len <= self.structs.len(),
                            "property {pname:?} value truncated"
                        );
                        let value = self.structs[self.pos..self.pos + len].to_vec();
                        self.pos += len;
                        self.align4();
                        assert!(
                            !node.props.iter().any(|(existing, _)| existing == &pname),
                            "duplicate property {pname:?} in node {:?}",
                            node.name
                        );
                        node.props.push((pname, value));
                    }
                    FDT_BEGIN_NODE => {
                        self.pos = tag_pos;
                        let child = self.node();
                        node.children.push(child);
                    }
                    FDT_END_NODE => break,
                    other => panic!("unexpected FDT tag {other:#x} at struct offset {tag_pos}"),
                }
            }
            node
        }
    }

    impl Fdt {
        fn parse(bytes: Vec<u8>) -> Self {
            let header = Header::parse(&bytes);
            assert_eq!(header.magic, FDT_MAGIC, "FDT magic");
            assert_eq!(header.version, FDT_VERSION, "FDT version");
            assert_eq!(
                header.last_comp_version, FDT_LAST_COMP_VERSION,
                "FDT last_comp_version"
            );
            assert_eq!(
                header.totalsize as usize,
                bytes.len(),
                "totalsize must match buffer length"
            );
            assert_eq!(
                header.off_mem_rsvmap as usize, FDT_HEADER_SIZE,
                "memory reservation block follows the header"
            );
            assert_eq!(
                header.off_mem_rsvmap % 8,
                0,
                "rsvmap must be 8-byte aligned"
            );
            assert_eq!(
                header.off_dt_struct % 4,
                0,
                "struct block must be 4-byte aligned"
            );
            assert_eq!(
                header.off_dt_strings % 4,
                0,
                "strings block must be 4-byte aligned"
            );

            let struct_start = header.off_dt_struct as usize;
            let struct_end = struct_start
                .checked_add(header.size_dt_struct as usize)
                .expect("struct block end overflow");
            let strings_start = header.off_dt_strings as usize;
            let strings_end = strings_start
                .checked_add(header.size_dt_strings as usize)
                .expect("strings block end overflow");
            assert_eq!(
                strings_start, struct_end,
                "strings block must immediately follow struct block"
            );
            assert_eq!(
                strings_end,
                bytes.len(),
                "strings block must end at totalsize"
            );
            assert!(
                struct_start >= FDT_HEADER_SIZE + FDT_RSVMAP_SIZE,
                "struct block overlaps header/rsvmap"
            );
            assert!(
                struct_end <= bytes.len() && strings_end <= bytes.len(),
                "block bounds exceed blob"
            );

            let mut rsvmap = Vec::new();
            let mut pos = header.off_mem_rsvmap as usize;
            loop {
                assert!(
                    pos + 16 <= struct_start,
                    "unterminated memory reservation block"
                );
                let addr = be64_at(&bytes, pos);
                let size = be64_at(&bytes, pos + 8);
                pos += 16;
                if addr == 0 && size == 0 {
                    break;
                }
                rsvmap.push((addr, size));
            }

            let mut cursor = Cursor {
                structs: &bytes[struct_start..struct_end],
                strings: &bytes[strings_start..strings_end],
                pos: 0,
            };
            let root = cursor.node();
            assert_eq!(cursor.u32(), FDT_END, "FDT_END after root node");
            assert_eq!(
                cursor.pos,
                cursor.structs.len(),
                "no bytes may follow FDT_END in the struct block"
            );
            Self {
                bytes,
                header,
                rsvmap,
                root,
            }
        }
    }

    impl Node {
        fn child(&self, name: &str) -> &Self {
            self.opt_child(name)
                .unwrap_or_else(|| panic!("missing child {name:?} under {:?}", self.name))
        }

        fn opt_child(&self, name: &str) -> Option<&Self> {
            self.children.iter().find(|child| child.name == name)
        }

        fn child_names(&self) -> Vec<&str> {
            self.children
                .iter()
                .map(|child| child.name.as_str())
                .collect()
        }

        fn opt_prop(&self, name: &str) -> Option<&[u8]> {
            self.props
                .iter()
                .find(|(prop, _)| prop == name)
                .map(|(_, value)| value.as_slice())
        }

        fn prop_bytes(&self, name: &str) -> &[u8] {
            self.opt_prop(name)
                .unwrap_or_else(|| panic!("missing property {name:?} on {:?}", self.name))
        }

        fn has_prop(&self, name: &str) -> bool {
            self.opt_prop(name).is_some()
        }

        fn str_prop(&self, name: &str) -> &str {
            let value = self.prop_bytes(name);
            assert_eq!(
                value.last(),
                Some(&0),
                "string property {name:?} on {:?} must be NUL-terminated",
                self.name
            );
            std::str::from_utf8(&value[..value.len() - 1])
                .unwrap_or_else(|_| panic!("property {name:?} on {:?} is not UTF-8", self.name))
        }

        fn strings_prop(&self, name: &str) -> Vec<&str> {
            let value = self.prop_bytes(name);
            assert_eq!(
                value.last(),
                Some(&0),
                "string-list property {name:?} on {:?} must be NUL-terminated",
                self.name
            );
            let mut entries = Vec::new();
            let mut start = 0;
            for (i, &byte) in value.iter().enumerate() {
                if byte == 0 {
                    entries.push(
                        std::str::from_utf8(&value[start..i]).expect("UTF-8 string-list entry"),
                    );
                    start = i + 1;
                }
            }
            assert_eq!(
                start,
                value.len(),
                "string-list property {name:?} on {:?} has trailing bytes",
                self.name
            );
            entries
        }

        fn u32_prop(&self, name: &str) -> u32 {
            let value = self.prop_bytes(name);
            assert_eq!(
                value.len(),
                4,
                "property {name:?} on {:?} must be one cell",
                self.name
            );
            be32_at(value, 0)
        }

        fn u64_prop(&self, name: &str) -> u64 {
            let value = self.prop_bytes(name);
            assert_eq!(
                value.len(),
                8,
                "property {name:?} on {:?} must be two cells",
                self.name
            );
            be64_at(value, 0)
        }

        fn cells_prop(&self, name: &str) -> Vec<u32> {
            let value = self.prop_bytes(name);
            assert!(
                value.len().is_multiple_of(4),
                "property {name:?} on {:?} is not a cell array",
                self.name
            );
            value
                .as_chunks::<4>()
                .0
                .iter()
                .map(|cell| be32_at(cell, 0))
                .collect()
        }

        fn empty_prop(&self, name: &str) {
            assert!(
                self.has_prop(name),
                "missing boolean property {name:?} on {:?}",
                self.name
            );
            assert!(
                self.prop_bytes(name).is_empty(),
                "property {name:?} on {:?} must be empty",
                self.name
            );
        }
    }

    fn default_fdt() -> Fdt {
        Fdt::parse(build_dtb(&DtbConfig::default()))
    }

    fn assert_reg(node: &Node, base: u64, size: u64) {
        assert_eq!(
            node.cells_prop("reg"),
            vec![
                (base >> 32) as u32,
                base as u32,
                (size >> 32) as u32,
                size as u32
            ],
            "reg of node {:?}",
            node.name
        );
    }

    /// Walk the tree collecting (phandle, path) pairs in pre-order.
    fn collect_phandles(node: &Node, parent: &str, out: &mut Vec<(u32, String)>) {
        let path = if node.name.is_empty() {
            String::new()
        } else if parent.is_empty() {
            format!("/{}", node.name)
        } else {
            format!("{parent}/{}", node.name)
        };
        if let Some(value) = node.opt_prop("phandle") {
            assert_eq!(value.len(), 4, "phandle on {path:?} must be one cell");
            out.push((be32_at(value, 0), path.clone()));
        }
        for child in &node.children {
            collect_phandles(child, &path, out);
        }
    }

    fn fnv1a(bytes: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        hash
    }

    // ---------------------------------------------------------------------------------------
    // Header / layout / determinism
    // ---------------------------------------------------------------------------------------

    #[test]
    fn header_layout_and_rsvmap_are_well_formed() {
        let fdt = default_fdt();
        let header = fdt.header;
        let bytes = &fdt.bytes;

        assert_eq!(header.magic, 0xd00d_feed);
        assert_eq!(header.version, 17);
        assert_eq!(header.last_comp_version, 16);
        assert_eq!(header.boot_cpuid_phys, 0);
        assert_eq!(header.totalsize as usize, bytes.len());
        assert_eq!(header.off_mem_rsvmap as usize, 40);
        assert_eq!(header.off_dt_struct as usize, 56);
        assert_eq!(
            header.off_dt_strings as usize,
            header.off_dt_struct as usize + header.size_dt_struct as usize
        );
        assert_eq!(
            header.off_dt_strings as usize + header.size_dt_strings as usize,
            bytes.len()
        );
        assert_eq!(header.off_dt_strings % 4, 0);
        assert_eq!(header.size_dt_struct % 4, 0);
        assert!(header.size_dt_struct > 0);
        assert!(header.size_dt_strings > 0);
        // FDT_END closes the structure block and is included in size_dt_struct.
        let end_offset = header.off_dt_struct as usize + header.size_dt_struct as usize - 4;
        assert_eq!(be32_at(bytes, end_offset), FDT_END);
        // Empty memory reservation block: one all-zero terminator entry.
        let rsv = &bytes[header.off_mem_rsvmap as usize..header.off_mem_rsvmap as usize + 16];
        assert!(rsv.iter().all(|&byte| byte == 0));
        assert!(fdt.rsvmap.is_empty());
        // Root node name is the empty string.
        assert_eq!(fdt.root.name, "");
    }

    #[test]
    fn build_is_deterministic_and_matches_golden_digest() {
        let cfg = DtbConfig::default();
        let first = build_dtb(&cfg);
        for _ in 0..8 {
            assert_eq!(
                build_dtb(&cfg),
                first,
                "repeated builds must be byte-identical"
            );
        }
        assert_eq!(build_dtb(&DtbConfig::virt_1g()), first);
        assert_eq!(cfg.build(), first);
        assert_eq!(DtbConfig::virt_1g(), DtbConfig::default());
        // Any intentional change to the default tree or encoding must update this digest.
        assert_eq!(
            fnv1a(&first),
            0x07ff_1118_81db_b980,
            "default DTB FNV-1a digest changed; update only for intentional layout changes"
        );
    }

    // ---------------------------------------------------------------------------------------
    // Default virt 1 GiB tree contract
    // ---------------------------------------------------------------------------------------

    #[test]
    fn default_tree_matches_virt_contract() {
        let fdt = default_fdt();
        let root = &fdt.root;

        // Root attributes and exact child set/order (QEMU-only nodes are omitted).
        assert_eq!(root.u32_prop("#address-cells"), 2);
        assert_eq!(root.u32_prop("#size-cells"), 2);
        assert_eq!(root.str_prop("compatible"), "riscv-virtio");
        assert_eq!(root.str_prop("model"), "riscv-virtio,qemu");
        assert_eq!(
            root.child_names(),
            vec![
                "poweroff",
                "reboot",
                "memory@80000000",
                "cpus",
                "aliases",
                "chosen",
                "soc"
            ]
        );

        // Memory.
        let memory = root.child("memory@80000000");
        assert_eq!(memory.str_prop("device_type"), "memory");
        assert_reg(memory, 0x8000_0000, 0x4000_0000);
        assert_eq!(memory.child_names(), Vec::<&str>::new());

        // Chosen and aliases.
        let chosen = root.child("chosen");
        assert_eq!(chosen.str_prop("bootargs"), "console=ttyS0 rdinit=/init");
        assert_eq!(chosen.str_prop("stdout-path"), "/soc/serial@10000000");
        assert!(!chosen.has_prop("linux,initrd-start"));
        assert!(!chosen.has_prop("linux,initrd-end"));
        assert!(!chosen.has_prop("rng-seed"));
        assert_eq!(
            root.child("aliases").str_prop("serial0"),
            "/soc/serial@10000000"
        );

        // CPUs: one RV64 hart at 10 MHz, frozen base ISA profile, Sv57, cpu-map.
        let cpus = root.child("cpus");
        assert_eq!(cpus.u32_prop("#address-cells"), 1);
        assert_eq!(cpus.u32_prop("#size-cells"), 0);
        assert_eq!(cpus.u32_prop("timebase-frequency"), 10_000_000);
        assert_eq!(cpus.child_names(), vec!["cpu@0", "cpu-map"]);

        let cpu = cpus.child("cpu@0");
        assert_eq!(cpu.u32_prop("phandle"), 1);
        assert_eq!(cpu.str_prop("device_type"), "cpu");
        assert_eq!(cpu.cells_prop("reg"), vec![0]);
        assert_eq!(cpu.str_prop("status"), "okay");
        assert_eq!(cpu.str_prop("compatible"), "riscv");
        assert_eq!(
            cpu.strings_prop("riscv,isa-extensions"),
            vec![
                "i", "m", "a", "f", "d", "c", "zicsr", "zifencei", "zba", "zbb", "zbs"
            ]
        );
        assert_eq!(cpu.str_prop("riscv,isa-base"), "rv64i");
        assert_eq!(
            cpu.str_prop("riscv,isa"),
            "rv64imafdc_zicsr_zifencei_zba_zbb_zbs"
        );
        assert_eq!(cpu.str_prop("mmu-type"), "riscv,sv57");
        assert_eq!(cpu.child_names(), vec!["interrupt-controller"]);

        let cpu_intc = cpu.child("interrupt-controller");
        assert_eq!(cpu_intc.str_prop("compatible"), "riscv,cpu-intc");
        assert_eq!(cpu_intc.u32_prop("#interrupt-cells"), 1);
        assert!(cpu_intc.has_prop("interrupt-controller"));
        cpu_intc.empty_prop("interrupt-controller");
        assert_eq!(cpu_intc.u32_prop("phandle"), 2);
        assert_eq!(cpu_intc.child_names(), Vec::<&str>::new());

        let core0 = cpus.child("cpu-map").child("cluster0").child("core0");
        assert_eq!(core0.u32_prop("cpu"), cpu.u32_prop("phandle"));
        assert_eq!(core0.child_names(), Vec::<&str>::new());

        // SoC bus and exact child set/order.
        let soc = root.child("soc");
        assert_eq!(soc.u32_prop("#address-cells"), 2);
        assert_eq!(soc.u32_prop("#size-cells"), 2);
        assert_eq!(soc.str_prop("compatible"), "simple-bus");
        soc.empty_prop("ranges");
        assert_eq!(
            soc.child_names(),
            vec![
                "serial@10000000",
                "test@100000",
                "rtc@101000",
                "interrupt-controller@c000000",
                "clint@2000000"
            ]
        );

        // PLIC.
        let plic = soc.child("interrupt-controller@c000000");
        assert_eq!(plic.u32_prop("phandle"), 3);
        assert_eq!(plic.u32_prop("riscv,ndev"), 95);
        assert_reg(plic, 0x0c00_0000, 0x0060_0000);
        assert_eq!(plic.cells_prop("interrupts-extended"), vec![2, 11, 2, 9]);
        plic.empty_prop("interrupt-controller");
        assert_eq!(
            plic.strings_prop("compatible"),
            vec!["sifive,plic-1.0.0", "riscv,plic0"]
        );
        assert_eq!(plic.u32_prop("#address-cells"), 0);
        assert_eq!(plic.u32_prop("#interrupt-cells"), 1);
        assert_eq!(plic.child_names(), Vec::<&str>::new());

        // UART: ns16550a at 0x1000_0000, PLIC IRQ 10, 3.6864 MHz.
        let serial = soc.child("serial@10000000");
        assert_eq!(serial.str_prop("compatible"), "ns16550a");
        assert_reg(serial, 0x1000_0000, 0x100);
        assert_eq!(serial.u32_prop("interrupts"), 10);
        assert_eq!(
            serial.u32_prop("interrupt-parent"),
            plic.u32_prop("phandle")
        );
        assert_eq!(serial.u32_prop("clock-frequency"), 3_686_400);
        assert_eq!(serial.child_names(), Vec::<&str>::new());

        // sifive_test / syscon finisher.
        let test = soc.child("test@100000");
        assert_eq!(test.u32_prop("phandle"), 4);
        assert_reg(test, 0x0010_0000, 0x1000);
        assert_eq!(
            test.strings_prop("compatible"),
            vec!["sifive,test1", "sifive,test0", "syscon"]
        );
        assert_eq!(test.child_names(), Vec::<&str>::new());

        // Goldfish RTC on PLIC IRQ 11.
        let rtc = soc.child("rtc@101000");
        assert_eq!(rtc.str_prop("compatible"), "google,goldfish-rtc");
        assert_reg(rtc, 0x0010_1000, 0x1000);
        assert_eq!(rtc.u32_prop("interrupts"), 11);
        assert_eq!(rtc.u32_prop("interrupt-parent"), plic.u32_prop("phandle"));
        assert_eq!(rtc.child_names(), Vec::<&str>::new());

        // CLINT: M software (3) and M timer (7) interrupts.
        let clint = soc.child("clint@2000000");
        assert_reg(clint, 0x0200_0000, 0x0001_0000);
        assert_eq!(clint.cells_prop("interrupts-extended"), vec![2, 3, 2, 7]);
        assert_eq!(
            clint.strings_prop("compatible"),
            vec!["sifive,clint0", "riscv,clint0"]
        );
        assert_eq!(clint.child_names(), Vec::<&str>::new());

        // Root syscon poweroff/reboot actions pointing at the test device.
        let test_phandle = test.u32_prop("phandle");
        let poweroff = root.child("poweroff");
        assert_eq!(poweroff.str_prop("compatible"), "syscon-poweroff");
        assert_eq!(poweroff.u32_prop("value"), 0x5555);
        assert_eq!(poweroff.u32_prop("offset"), 0);
        assert_eq!(poweroff.u32_prop("regmap"), test_phandle);
        let reboot = root.child("reboot");
        assert_eq!(reboot.str_prop("compatible"), "syscon-reboot");
        assert_eq!(reboot.u32_prop("value"), 0x7777);
        assert_eq!(reboot.u32_prop("offset"), 0);
        assert_eq!(reboot.u32_prop("regmap"), test_phandle);
    }

    #[test]
    fn phandles_are_unique_and_references_resolve() {
        let fdt = default_fdt();
        let mut phandles = Vec::new();
        collect_phandles(&fdt.root, "", &mut phandles);
        assert_eq!(
            phandles,
            vec![
                (1, "/cpus/cpu@0".to_string()),
                (2, "/cpus/cpu@0/interrupt-controller".to_string()),
                (4, "/soc/test@100000".to_string()),
                (3, "/soc/interrupt-controller@c000000".to_string()),
            ]
        );

        // Every reference cell pair used by PLIC/CLINT targets the CPU interrupt controller.
        let soc = fdt.root.child("soc");
        let plic = soc.child("interrupt-controller@c000000");
        let clint = soc.child("clint@2000000");
        for node in [plic, clint] {
            let cells = node.cells_prop("interrupts-extended");
            let (pairs, remainder) = cells.as_chunks::<2>();
            assert!(
                remainder.is_empty(),
                "interrupts-extended must be phandle/irq pairs"
            );
            for pair in pairs {
                assert_eq!(pair[0], 2, "interrupts-extended must target cpu-intc");
            }
        }
        let core0 = fdt
            .root
            .child("cpus")
            .child("cpu-map")
            .child("cluster0")
            .child("core0");
        assert_eq!(core0.u32_prop("cpu"), 1);
        for node in [soc.child("serial@10000000"), soc.child("rtc@101000")] {
            assert_eq!(node.u32_prop("interrupt-parent"), 3);
        }
        for node in [fdt.root.child("poweroff"), fdt.root.child("reboot")] {
            assert_eq!(node.u32_prop("regmap"), 4);
        }
    }

    // ---------------------------------------------------------------------------------------
    // Optional initrd and typed configuration
    // ---------------------------------------------------------------------------------------

    #[test]
    fn initrd_properties_are_optional_and_big_endian() {
        assert_eq!(DtbConfig::default().initrd, None);

        let cfg = DtbConfig::default().with_initrd(InitrdRange::new(0xa020_0000, 0xa0b4_17b8));
        let fdt = Fdt::parse(build_dtb(&cfg));
        let chosen = fdt.root.child("chosen");
        assert_eq!(chosen.u64_prop("linux,initrd-start"), 0xa020_0000);
        assert_eq!(chosen.u64_prop("linux,initrd-end"), 0xa0b4_17b8);
        assert_eq!(chosen.prop_bytes("linux,initrd-start").len(), 8);
        assert_eq!(chosen.prop_bytes("linux,initrd-end").len(), 8);
        assert_eq!(
            chosen.prop_bytes("linux,initrd-start"),
            [0x00, 0x00, 0x00, 0x00, 0xa0, 0x20, 0x00, 0x00]
        );

        // Addresses above 4 GiB exercise the high cell of the 64-bit encoding.
        let high = DtbConfig::default().with_initrd(InitrdRange::new(0x1_2345_6789, 0x1_2345_6790));
        let high_fdt = Fdt::parse(build_dtb(&high));
        let chosen = high_fdt.root.child("chosen");
        assert_eq!(
            chosen.prop_bytes("linux,initrd-start"),
            [0x00, 0x00, 0x00, 0x01, 0x23, 0x45, 0x67, 0x89]
        );
        assert_eq!(chosen.u64_prop("linux,initrd-end"), 0x1_2345_6790);
    }

    #[test]
    fn platform_nodes_are_encoded_only_when_configured() {
        let default = Fdt::parse(build_dtb(&DtbConfig::default()));
        assert!(default.root.opt_child("fw-cfg@10100000").is_none());
        assert!(
            default
                .root
                .child("soc")
                .child_names()
                .iter()
                .all(|name| !name.starts_with("virtio_mmio"))
        );
        let fdt = Fdt::parse(build_dtb(&DtbConfig::virt_full()));
        let fw = fdt.root.child("fw-cfg@10100000");
        assert_eq!(fw.str_prop("compatible"), "qemu,fw-cfg-mmio");
        assert_reg(fw, 0x1010_0000, 0x18);
        assert!(
            fw.props
                .iter()
                .any(|(name, value)| name == "dma-coherent" && value.is_empty())
        );
        let soc = fdt.root.child("soc");
        let names = soc.child_names();
        let virtio: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| name.starts_with("virtio_mmio"))
            .collect();
        assert_eq!(
            virtio,
            vec![
                "virtio_mmio@10008000",
                "virtio_mmio@10007000",
                "virtio_mmio@10006000",
                "virtio_mmio@10005000",
                "virtio_mmio@10004000",
                "virtio_mmio@10003000",
                "virtio_mmio@10002000",
                "virtio_mmio@10001000",
            ]
        );
        // The transports sit between the RTC and the PLIC, like QEMU's /soc layout.
        let rtc = names.iter().position(|name| *name == "rtc@101000").unwrap();
        let plic = names
            .iter()
            .position(|name| name.starts_with("interrupt-controller"))
            .unwrap();
        assert!(rtc < names.iter().position(|name| *name == virtio[0]).unwrap());
        assert!(names.iter().position(|name| *name == virtio[7]).unwrap() < plic);
        let first = soc.child(virtio[0]);
        assert_eq!(first.u32_prop("interrupts"), 8);
        assert_eq!(first.str_prop("compatible"), "virtio,mmio");
        assert_reg(first, 0x1000_8000, 0x1000);
        let last = soc.child(virtio[7]);
        assert_eq!(last.u32_prop("interrupts"), 1);
        assert_reg(last, 0x1000_1000, 0x1000);
    }

    #[test]
    fn custom_config_is_encoded_as_data() {
        let cfg = DtbConfig {
            model: "simir,test-board".to_string(),
            ram_base: 0x4000_0000,
            ram_size: 0x0800_0000,
            timebase_hz: 1_000_000,
            harts: 1,
            isa_base: "rv64i".to_string(),
            isa_extensions: ["i", "m", "a", "zicsr", "zba"]
                .iter()
                .map(|ext| (*ext).to_string())
                .collect(),
            mmu_type: "riscv,sv48".to_string(),
            cbom_block_size: None,
            cboz_block_size: None,
            cbop_block_size: None,
            bootargs: "console=ttyS0 debug".to_string(),
            initrd: Some(InitrdRange::new(0x5000_0000, 0x5000_1000)),
            serial: SerialConfig {
                base: 0x1000_1000,
                size: 0x100,
                irq: 5,
                clock_hz: 1_843_200,
            },
            test: TestConfig {
                base: 0x0020_0000,
                size: 0x1000,
            },
            rtc: RtcConfig {
                base: 0x1000_2000,
                size: 0x1000,
                irq: 6,
            },
            plic: PlicConfig {
                base: 0x0c10_0000,
                size: 0x0060_0000,
                ndev: 31,
                m_external_irq: 12,
                s_external_irq: 8,
            },
            clint: ClintConfig {
                base: 0x0210_0000,
                size: 0x0001_0000,
                m_software_irq: 4,
                m_timer_irq: 6,
            },
            syscon: SysconConfig {
                poweroff_value: 0x3333,
                reboot_value: 0x7777,
                offset: 4,
            },
            fw_cfg: None,
            virtio_mmio: Vec::new(),
            aia: None,
            pci: None,
            iommu: None,
        };
        let fdt = Fdt::parse(build_dtb(&cfg));
        let root = &fdt.root;

        assert_eq!(root.str_prop("compatible"), "riscv-virtio");
        assert_eq!(root.str_prop("model"), "simir,test-board");
        assert_eq!(
            root.child_names(),
            vec![
                "poweroff",
                "reboot",
                "memory@40000000",
                "cpus",
                "aliases",
                "chosen",
                "soc"
            ]
        );

        let memory = root.child("memory@40000000");
        assert_eq!(memory.str_prop("device_type"), "memory");
        assert_reg(memory, 0x4000_0000, 0x0800_0000);

        let cpus = root.child("cpus");
        assert_eq!(cpus.u32_prop("timebase-frequency"), 1_000_000);
        let cpu = cpus.child("cpu@0");
        assert_eq!(
            cpu.strings_prop("riscv,isa-extensions"),
            vec!["i", "m", "a", "zicsr", "zba"]
        );
        assert_eq!(cpu.str_prop("riscv,isa-base"), "rv64i");
        assert_eq!(cpu.str_prop("riscv,isa"), "rv64ima_zicsr_zba");
        assert_eq!(cpu.str_prop("mmu-type"), "riscv,sv48");

        let serial_path = "/soc/serial@10001000";
        let chosen = root.child("chosen");
        assert_eq!(chosen.str_prop("bootargs"), "console=ttyS0 debug");
        assert_eq!(chosen.str_prop("stdout-path"), serial_path);
        assert_eq!(chosen.u64_prop("linux,initrd-start"), 0x5000_0000);
        assert_eq!(chosen.u64_prop("linux,initrd-end"), 0x5000_1000);
        assert_eq!(root.child("aliases").str_prop("serial0"), serial_path);

        let soc = root.child("soc");
        assert_eq!(
            soc.child_names(),
            vec![
                "serial@10001000",
                "test@200000",
                "rtc@10002000",
                "interrupt-controller@c100000",
                "clint@2100000"
            ]
        );

        let serial = soc.child("serial@10001000");
        assert_eq!(serial.str_prop("compatible"), "ns16550a");
        assert_reg(serial, 0x1000_1000, 0x100);
        assert_eq!(serial.u32_prop("interrupts"), 5);
        assert_eq!(serial.u32_prop("interrupt-parent"), 3);
        assert_eq!(serial.u32_prop("clock-frequency"), 1_843_200);

        let test = soc.child("test@200000");
        assert_reg(test, 0x0020_0000, 0x1000);
        assert_eq!(test.u32_prop("phandle"), 4);

        let rtc = soc.child("rtc@10002000");
        assert_eq!(rtc.str_prop("compatible"), "google,goldfish-rtc");
        assert_reg(rtc, 0x1000_2000, 0x1000);
        assert_eq!(rtc.u32_prop("interrupts"), 6);
        assert_eq!(rtc.u32_prop("interrupt-parent"), 3);

        let plic = soc.child("interrupt-controller@c100000");
        assert_reg(plic, 0x0c10_0000, 0x0060_0000);
        assert_eq!(plic.u32_prop("riscv,ndev"), 31);
        assert_eq!(plic.cells_prop("interrupts-extended"), vec![2, 12, 2, 8]);

        let clint = soc.child("clint@2100000");
        assert_reg(clint, 0x0210_0000, 0x0001_0000);
        assert_eq!(clint.cells_prop("interrupts-extended"), vec![2, 4, 2, 6]);

        let poweroff = root.child("poweroff");
        assert_eq!(poweroff.u32_prop("value"), 0x3333);
        assert_eq!(poweroff.u32_prop("offset"), 4);
        assert_eq!(poweroff.u32_prop("regmap"), 4);
        assert_eq!(poweroff.str_prop("compatible"), "syscon-poweroff");
        let reboot = root.child("reboot");
        assert_eq!(reboot.u32_prop("value"), 0x7777);
        assert_eq!(reboot.u32_prop("offset"), 4);
        assert_eq!(reboot.u32_prop("regmap"), 4);
        assert_eq!(reboot.str_prop("compatible"), "syscon-reboot");
    }

    #[test]
    fn multi_hart_tree_allocates_phandles_and_maps_every_cpu() {
        let cfg = DtbConfig::default().with_harts(2);
        let bytes = build_dtb(&cfg);
        assert_eq!(
            build_dtb(&cfg),
            bytes,
            "repeated builds must be byte-identical"
        );
        let fdt = Fdt::parse(bytes);
        let root = &fdt.root;

        // CPU and interrupt-controller phandles are consecutive pairs; PLIC and test follow.
        let cpus = root.child("cpus");
        assert_eq!(cpus.child_names(), vec!["cpu@0", "cpu@1", "cpu-map"]);
        for hart in 0..2u32 {
            let cpu = cpus.child(&format!("cpu@{hart}"));
            assert_eq!(cpu.u32_prop("phandle"), 1 + 2 * hart);
            assert_eq!(cpu.cells_prop("reg"), vec![hart]);
            let intc = cpu.child("interrupt-controller");
            assert_eq!(intc.str_prop("compatible"), "riscv,cpu-intc");
            assert_eq!(intc.u32_prop("phandle"), 2 + 2 * hart);
            let core = cpus
                .child("cpu-map")
                .child("cluster0")
                .child(&format!("core{hart}"));
            assert_eq!(core.u32_prop("cpu"), 1 + 2 * hart);
        }

        let soc = root.child("soc");
        let plic = soc.child("interrupt-controller@c000000");
        assert_eq!(plic.u32_prop("phandle"), 5);
        assert_eq!(
            plic.cells_prop("interrupts-extended"),
            vec![2, 11, 2, 9, 4, 11, 4, 9]
        );
        let clint = soc.child("clint@2000000");
        assert_eq!(
            clint.cells_prop("interrupts-extended"),
            vec![2, 3, 2, 7, 4, 3, 4, 7]
        );
        let test = soc.child("test@100000");
        assert_eq!(test.u32_prop("phandle"), 6);
        for node in [soc.child("serial@10000000"), soc.child("rtc@101000")] {
            assert_eq!(node.u32_prop("interrupt-parent"), 5);
        }
        for node in [root.child("poweroff"), root.child("reboot")] {
            assert_eq!(node.u32_prop("regmap"), 6);
        }

        // Every phandle in the tree is unique and every reference resolves.
        let mut phandles = Vec::new();
        collect_phandles(&fdt.root, "", &mut phandles);
        let mut ids: Vec<u32> = phandles.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), phandles.len(), "phandles must be unique");
        assert!(phandles.iter().all(|(id, _)| *id >= 1 && *id <= 6));

        // The UP digest remains pinned by the default-config test.
        assert_eq!(cfg.harts, 2);
        assert_eq!(DtbConfig::default().harts, 1);
    }

    #[test]
    fn isa_string_is_derived_from_base_and_extension_list() {
        fn with_isa(base: &str, extensions: &[&str]) -> DtbConfig {
            DtbConfig {
                isa_base: base.to_string(),
                isa_extensions: extensions.iter().map(|ext| (*ext).to_string()).collect(),
                ..DtbConfig::default()
            }
        }

        assert_eq!(
            DtbConfig::default().isa_string(),
            "rv64imafdc_zicsr_zifencei_zba_zbb_zbs"
        );
        // Omitting "i" from the list still yields rv64imafdc: the base already has it.
        assert_eq!(
            with_isa(
                "rv64i",
                &[
                    "m", "a", "f", "d", "c", "zicsr", "zifencei", "zba", "zbb", "zbs"
                ]
            )
            .isa_string(),
            "rv64imafdc_zicsr_zifencei_zba_zbb_zbs"
        );
        // Single letters already in the base are never duplicated.
        assert_eq!(
            with_isa(
                "rv64imafdc",
                &["i", "m", "a", "f", "d", "c", "zicsr", "zba"]
            )
            .isa_string(),
            "rv64imafdc_zicsr_zba"
        );
        assert_eq!(with_isa("rv64i", &["i"]).isa_string(), "rv64i");
        // Single letters follow list order; multi-letter extensions follow in list order.
        assert_eq!(
            with_isa("rv64i", &["i", "m", "a", "zbb", "zicsr"]).isa_string(),
            "rv64ima_zbb_zicsr"
        );
        assert_eq!(
            with_isa("rv32i", &["i", "m", "a", "c"]).isa_string(),
            "rv32imac"
        );
        assert_eq!(
            with_isa("rv128i", &["i", "m", "a"]).isa_string(),
            "rv128ima"
        );
        assert_eq!(with_isa("rv64i", &[]).isa_string(), "rv64i");
        assert_eq!(
            DtbConfig::default().with_bootargs("debug").bootargs,
            "debug"
        );
    }

    #[test]
    fn pcie_node_matches_qemu_gpex_shape_only_when_configured() {
        let frozen = Fdt::parse(build_dtb(&DtbConfig::virt_aia()));
        assert!(frozen.root.child("soc").opt_child("pci@30000000").is_none());

        let pci = PciConfig {
            ecam_base: 0x3000_0000,
            ecam_size: 0x1000_0000,
            mmio32_base: 0x4000_0000,
            mmio32_size: 0x4000_0000,
            mmio64_base: 0x4_0000_0000,
            mmio64_size: 0x4_0000_0000,
            pio_base: 0x0300_0000,
            pio_size: 0x1_0000,
        };
        let fdt = Fdt::parse(build_dtb(&DtbConfig::virt_aia().with_pci(pci)));
        let soc = fdt.root.child("soc");
        let node = soc.child("pci@30000000");
        assert_eq!(node.str_prop("compatible"), "pci-host-ecam-generic");
        assert_eq!(node.str_prop("device_type"), "pci");
        assert_eq!(node.u32_prop("#address-cells"), 3);
        assert_eq!(node.u32_prop("#interrupt-cells"), 1);
        assert_eq!(node.u32_prop("#size-cells"), 2);
        assert_eq!(node.u32_prop("linux,pci-domain"), 0);
        assert_eq!(node.u32_prop("msi-parent"), imsic_s_phandle(1));
        assert_reg(node, 0x3000_0000, 0x1000_0000);
        assert_eq!(node.cells_prop("bus-range"), vec![0, 0xff]);
        assert_eq!(
            node.cells_prop("ranges"),
            vec![
                0x0100_0000,
                0,
                0,
                0,
                0x0300_0000,
                0,
                0x1_0000,
                0x0200_0000,
                0,
                0x4000_0000,
                0,
                0x4000_0000,
                0,
                0x4000_0000,
                0x0300_0000,
                4,
                0,
                4,
                0,
                4,
                0,
            ]
        );
        assert_eq!(node.cells_prop("interrupt-map-mask"), vec![0x1800, 0, 0, 7]);
        let map = node.cells_prop("interrupt-map");
        assert_eq!(map.len(), 16 * 7);
        // First slot (dev 0 swizzle base) maps pin 1..4 to APLIC_S sources 0x20..0x23.
        for pin in 0..4usize {
            let entry = &map[pin * 7..(pin + 1) * 7];
            assert_eq!(entry[0..4], [0, 0, 0, pin as u32 + 1]);
            assert_eq!(entry[4], aplic_s_phandle(1));
            assert_eq!(entry[5], 0x20 + pin as u32);
            assert_eq!(entry[6], 4);
        }
        // Dev 1 (our endpoint) swizzles pin 1 to 0x21 like QEMU.
        let dev1 = &map[4 * 7..5 * 7];
        assert_eq!(dev1[0..5], [0x800, 0, 0, 1, aplic_s_phandle(1)]);
        assert_eq!(dev1[5], 0x21);
        // PLIC boards route to the PLIC phandle with one-cell specifiers.
        let plic = Fdt::parse(build_dtb(&DtbConfig::virt_full().with_pci(pci)));
        let plic_node = plic.root.child("soc").child("pci@30000000");
        assert!(!plic_node.has_prop("msi-parent"));
        let plic_map = plic_node.cells_prop("interrupt-map");
        assert_eq!(plic_map.len(), 16 * 6);
        assert_eq!(plic_map[4], plic_phandle(1));
        assert_eq!(plic_map[5], 0x20);
    }

    #[test]
    fn iommu_node_matches_qemu_shape_only_when_configured() {
        let pci = PciConfig {
            ecam_base: 0x3000_0000,
            ecam_size: 0x1000_0000,
            mmio32_base: 0x4000_0000,
            mmio32_size: 0x4000_0000,
            mmio64_base: 0x4_0000_0000,
            mmio64_size: 0x4_0000_0000,
            pio_base: 0x0300_0000,
            pio_size: 0x1_0000,
        };
        let iommu = IommuConfig {
            base: 0x0301_0000,
            size: 0x1000,
            irq_base: 36,
        };
        let fdt = Fdt::parse(build_dtb(
            &DtbConfig::virt_aia().with_pci(pci).with_iommu(iommu),
        ));
        let soc = fdt.root.child("soc");
        let node = soc.child("iommu@3010000");
        assert_eq!(node.str_prop("compatible"), "riscv,iommu");
        assert_eq!(node.u32_prop("#iommu-cells"), 1);
        assert_eq!(node.u32_prop("phandle"), iommu_phandle(1));
        assert_eq!(node.u32_prop("msi-parent"), imsic_s_phandle(1));
        assert_eq!(node.u32_prop("interrupt-parent"), aplic_s_phandle(1));
        assert_reg(node, 0x0301_0000, 0x1000);
        assert_eq!(
            node.cells_prop("interrupts"),
            vec![0x24, 1, 0x25, 1, 0x26, 1, 0x27, 1]
        );
        let pci_node = soc.child("pci@30000000");
        assert_eq!(
            pci_node.cells_prop("iommu-map"),
            vec![0, iommu_phandle(1), 0, 0x1_0000]
        );
        // Frozen AIA trees and PCIe-only boards carry neither node nor map.
        let pcie_only = Fdt::parse(build_dtb(&DtbConfig::virt_aia().with_pci(pci)));
        assert!(
            pcie_only
                .root
                .child("soc")
                .opt_child("iommu@3010000")
                .is_none()
        );
        assert!(
            !pcie_only
                .root
                .child("soc")
                .child("pci@30000000")
                .has_prop("iommu-map")
        );
        let frozen = Fdt::parse(build_dtb(&DtbConfig::virt_aia()));
        assert!(
            frozen
                .root
                .child("soc")
                .opt_child("iommu@3010000")
                .is_none()
        );
    }

    // ---------------------------------------------------------------------------------------
    // Validation helper (ignored): writes a DTB for external dtc/QEMU inspection.
    // ---------------------------------------------------------------------------------------

    /// Write the generated DTB to disk for external dtc/QEMU validation.
    ///
    /// Run in the background with:
    /// SIM_DTB_OUT=... cargo test -p machine dtb --release -- --ignored --nocapture.
    /// Optional SIM_DTB_BOOTARGS overrides /chosen/bootargs; optional SIM_DTB_INITRD
    /// (start:end, hex) adds the initrd range. Default output is
    /// target/virt-dtb/virt.dtb.
    #[test]
    #[ignore = "writes a DTB under target/virt-dtb for external dtc/QEMU validation"]
    fn emit_dtb_for_external_validation() {
        let mut cfg = DtbConfig::default();
        if let Ok(bootargs) = std::env::var("SIM_DTB_BOOTARGS") {
            cfg.bootargs = bootargs;
        }
        if let Ok(spec) = std::env::var("SIM_DTB_INITRD") {
            let (start, end) = spec
                .split_once(':')
                .expect("SIM_DTB_INITRD must be start:end in hex");
            cfg.initrd = Some(InitrdRange::new(
                u64::from_str_radix(start, 16).expect("SIM_DTB_INITRD start hex"),
                u64::from_str_radix(end, 16).expect("SIM_DTB_INITRD end hex"),
            ));
        }
        let out = std::env::var_os("SIM_DTB_OUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../target/virt-dtb/virt.dtb")
            });
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).expect("create DTB output directory");
        }
        let bytes = build_dtb(&cfg);
        std::fs::write(&out, &bytes).expect("write DTB");
        println!("wrote {} bytes to {}", bytes.len(), out.display());
    }
}
