//! RISC-V APLIC (Advanced Platform Level Interrupt Controller) for the QEMU `virt` AIA
//! topology: an M-level domain at `0x0c00_0000` with a child S-level domain at `0x0d00_0000`,
//! both in MSI delivery mode (`aia=aplic-imsic`), 96 sources and 3 priority bits.
//!
//! Register layout and behavior follow QEMU `hw/intc/riscv_aplic.c`:
//!
//! * `domaincfg` (read-only `0x8000_0000`, MSI-mode `DM` bit 2, writable `IE` bit 8).
//! * `sourcecfg[1..=num_sources]` with delivery-mode (`D`) + child index delegation or
//!   source mode (`SM`: inactive/detach/edge/level).
//! * `setip`/`clrip`/`setie`/`clrie` bitfields and `setipnum`/`setienum`/`clrienum`/
//!   `setipnum_le`/`setipnum_be` one-shot registers; `setip` reads pending, `clrip` reads
//!   the rectified input level and `setie` reads enabled.
//! * `target[1..=num_sources]`: in MSI mode the raw target word (EIID + guest + hart index),
//!   in wired mode priority (low bits, 0 forced to 1) plus hart index.
//! * M-level `mmsicfgaddr[L]`/`smsiccfgaddr[L]` are writable until `mmsicfgaddrH.L` locks
//!   them; the S-domain MSI configuration exists only when the M domain has a child.
//! * MSI mode: `genmsi` and enabled+pending sources queue a message to the IMSIC page
//!   encoded by the (M-level) MSI configuration registers; delegated sources forward their
//!   input to the child domain. Wired mode: per-hart IDCs (`idelivery`/`iforce`/
//!   `ithreshold`/`topi`/`claimi`) drive the external interrupt line.
//!
//! Because a device cannot reach the device fabric directly, MSI deliveries and delegated
//! source requests are queued ([`Aplic::take_msi_requests`], [`Aplic::take_child_requests`])
//! and drained by the machine after each MMIO access, tick or input-level change.
//! [`Aplic::msi_address`] reproduces QEMU `riscv_aplic_msi_send`'s address computation,
//! including the S-domain offset quirk (address from `smsiccfgaddr[L]`, but `lhxw`/`hhxs`/
//! `hhxw` still taken from `mmsiccfgaddrH`).

use fabric::{Device, FabricError, MAX_HARTS, Window};

use crate::codec::{DeviceStateError, StateDecoder, put_bool, put_u8, put_u32};
use crate::qemu_virt;

/// Number of interrupt sources exposed by QEMU `virt` (`riscv,num-sources`).
pub const NUM_SOURCES: u32 = qemu_virt::APLIC_NUM_SOURCES;
/// Interrupt slots (`num_sources + 1`, slot 0 reserved).
pub const NUM_IRQS: usize = NUM_SOURCES as usize + 1;
/// Maximum number of sources accepted by QEMU (`APLIC_MAX_SOURCE - 1`).
pub const MAX_SOURCES: u32 = 1023;
/// Minimum implemented priority bits.
pub const MIN_IPRIO_BITS: u32 = 1;
/// Maximum implemented priority bits.
pub const MAX_IPRIO_BITS: u32 = 8;
/// Maximum child domains modeled (the QEMU `virt` M -> S tree has one child).
pub const MAX_CHILDREN: usize = 1;

/// `domaincfg` register offset.
pub const DOMAINCFG: u64 = 0x0000;
/// `domaincfg` read-only bit (depth 1, MSI delivery supported marker is `DM`).
pub const DOMAINCFG_RDONLY: u32 = 0x8000_0000;
/// `domaincfg.IE`.
pub const DOMAINCFG_IE: u32 = 1 << 8;
/// `domaincfg.DM` (direct delivery mode: MSI).
pub const DOMAINCFG_DM: u32 = 1 << 2;
/// `sourcecfg` base offset; source `i` is at `SOURCECFG_BASE + 4 * i`.
pub const SOURCECFG_BASE: u64 = 0x0004;
/// `sourcecfg.D` (delegate source to child domain).
pub const SOURCECFG_D: u32 = 1 << 10;
/// `sourcecfg` child index mask.
pub const SOURCECFG_CHILDIDX_MASK: u32 = 0x3ff;
/// `sourcecfg` source mode mask.
pub const SOURCECFG_SM_MASK: u32 = 0x7;
/// Source mode: inactive.
pub const SM_INACTIVE: u32 = 0x0;
/// Source mode: detach.
pub const SM_DETACH: u32 = 0x1;
/// Source mode: rising edge.
pub const SM_EDGE_RISE: u32 = 0x4;
/// Source mode: falling edge.
pub const SM_EDGE_FALL: u32 = 0x5;
/// Source mode: level high.
pub const SM_LEVEL_HIGH: u32 = 0x6;
/// Source mode: level low.
pub const SM_LEVEL_LOW: u32 = 0x7;

/// M-level MSI configuration address register (low 32 bits).
pub const MMSICFGADDR: u64 = 0x1bc0;
/// M-level MSI configuration address register (high 32 bits).
pub const MMSICFGADDRH: u64 = 0x1bc4;
/// S-level MSI configuration address register (low 32 bits).
pub const SMSICFGADDR: u64 = 0x1bc8;
/// S-level MSI configuration address register (high 32 bits).
pub const SMSICFGADDRH: u64 = 0x1bcc;
/// `xMSICFGADDRH.L` lock bit.
pub const MSICFGADDRH_L: u32 = 1 << 31;
/// `mmsicfgaddrH` writable mask.
pub const MMSICFGADDRH_VALID_MASK: u32 = 0x9f77_ffff;
/// `smsicfgaddrH` writable mask.
pub const SMSICFGADDRH_VALID_MASK: u32 = 0x0070_0fff;

/// `setip` bitfield base.
pub const SETIP_BASE: u64 = 0x1c00;
/// `setipnum` one-shot register.
pub const SETIPNUM: u64 = 0x1cdc;
/// `clrip` bitfield base.
pub const CLRIP_BASE: u64 = 0x1d00;
/// `clripnum` one-shot register.
pub const CLRIPNUM: u64 = 0x1ddc;
/// `setie` bitfield base.
pub const SETIE_BASE: u64 = 0x1e00;
/// `setienum` one-shot register.
pub const SETIENUM: u64 = 0x1edc;
/// `clrie` bitfield base.
pub const CLRIE_BASE: u64 = 0x1f00;
/// `clrienum` one-shot register.
pub const CLRIENUM: u64 = 0x1fdc;
/// `setipnum_le` (native-endian identity write).
pub const SETIPNUM_LE: u64 = 0x2000;
/// `setipnum_be` (big-endian identity write).
pub const SETIPNUM_BE: u64 = 0x2004;

/// Per-source `state` pending bit.
pub const ISTATE_PENDING: u32 = 1 << 0;
/// Per-source `state` enabled bit.
pub const ISTATE_ENABLED: u32 = 1 << 1;
/// Per-source pending + enabled.
pub const ISTATE_ENPEND: u32 = ISTATE_ENABLED | ISTATE_PENDING;
/// Per-source raw input level bit.
pub const ISTATE_INPUT: u32 = 1 << 8;

/// `genmsi` register.
pub const GENMSI: u64 = 0x3000;
/// `target` base offset; source `i` is at `TARGET_BASE + 4 * i`.
pub const TARGET_BASE: u64 = 0x3004;
/// `target` hart-index shift.
pub const TARGET_HART_IDX_SHIFT: u32 = 18;
/// `target` hart-index mask.
pub const TARGET_HART_IDX_MASK: u32 = 0x3fff;
/// `target` guest-index shift.
pub const TARGET_GUEST_IDX_SHIFT: u32 = 12;
/// `target` guest-index mask.
pub const TARGET_GUEST_IDX_MASK: u32 = 0x3f;
/// `target` priority mask in wired mode.
pub const TARGET_IPRIO_MASK: u32 = 0xff;
/// `target`/`genmsi` EIID mask.
pub const TARGET_EIID_MASK: u32 = 0x7ff;

/// Interrupt delivery context base (wired mode only).
pub const IDC_BASE: u64 = 0x4000;
/// IDC stride.
pub const IDC_SIZE: u64 = 32;
/// `idelivery` offset within an IDC.
pub const IDC_IDELIVERY: u64 = 0x00;
/// `iforce` offset within an IDC.
pub const IDC_IFORCE: u64 = 0x04;
/// `ithreshold` offset within an IDC.
pub const IDC_ITHRESHOLD: u64 = 0x08;
/// `topi` offset within an IDC.
pub const IDC_TOPI: u64 = 0x18;
/// `claimi` offset within an IDC.
pub const IDC_CLAIMI: u64 = 0x1c;
/// `topi`/`claimi` interrupt identity shift.
pub const IDC_TOPI_ID_SHIFT: u32 = 16;
/// `topi`/`claimi` interrupt identity mask.
pub const IDC_TOPI_ID_MASK: u32 = 0x3ff;

/// A message-signaled interrupt queued by an MSI-mode APLIC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AplicMsiRequest {
    /// True when the sending domain is S-level (uses `smsiccfgaddr[L]`).
    pub s_level: bool,
    /// Target hart index from `target`/`genmsi`.
    pub hart_idx: u32,
    /// Target guest index (ignored by M-level domains).
    pub guest_idx: u32,
    /// Interrupt identity delivered to the IMSIC page.
    pub eiid: u32,
}

/// A source request delegated to a child APLIC domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AplicChildRequest {
    /// Child index from `sourcecfg.CHILDIDX`.
    pub child_idx: u32,
    /// Source identity (1..=num_sources).
    pub irq: u32,
    /// Input level.
    pub level: bool,
}

fn source_active_in(sourcecfg: &[u32], num_irqs: usize, irq: usize) -> bool {
    if irq == 0 || irq >= num_irqs {
        return false;
    }
    let sc = sourcecfg[irq];
    sc & SOURCECFG_D == 0 && sc & SOURCECFG_SM_MASK != SM_INACTIVE
}

/// RISC-V APLIC domain (wired or MSI delivery mode).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Aplic {
    window: Window,
    harts: usize,
    num_irqs: usize,
    iprio_bits: u32,
    msimode: bool,
    mmode: bool,
    num_children: usize,
    domaincfg: u32,
    sourcecfg: Vec<u32>,
    state: Vec<u32>,
    target: Vec<u32>,
    idelivery: Vec<u32>,
    iforce: Vec<u32>,
    ithreshold: Vec<u32>,
    mmsiccfgaddr: u32,
    mmsiccfgaddr_h: u32,
    smsiccfgaddr: u32,
    smsiccfgaddr_h: u32,
    genmsi: u32,
    line: Vec<bool>,
    child_requests: Vec<AplicChildRequest>,
    msi_requests: Vec<AplicMsiRequest>,
}

impl Aplic {
    /// Build a one-hart wired APLIC with the QEMU `virt` geometry (96 sources, 3 priority
    /// bits, no child) at `[base, base+size)`.
    pub fn new(base: u64, size: u64, mmode: bool) -> Self {
        Self::with_geometry(
            base,
            size,
            1,
            NUM_SOURCES,
            qemu_virt::APLIC_PRIO_BITS,
            false,
            mmode,
            0,
        )
    }

    /// QEMU `virt` M-level APLIC in MSI delivery mode with a single S-level child.
    pub fn qemu_virt_m() -> Self {
        Self::with_geometry(
            qemu_virt::APLIC_M_BASE,
            qemu_virt::APLIC_SIZE,
            0,
            NUM_SOURCES,
            qemu_virt::APLIC_PRIO_BITS,
            true,
            true,
            1,
        )
    }

    /// QEMU `virt` S-level APLIC in MSI delivery mode (no child, no IDC).
    pub fn qemu_virt_s() -> Self {
        Self::with_geometry(
            qemu_virt::APLIC_S_BASE,
            qemu_virt::APLIC_SIZE,
            0,
            NUM_SOURCES,
            qemu_virt::APLIC_PRIO_BITS,
            true,
            false,
            0,
        )
    }

    /// Build an APLIC with the geometry advertised by its devicetree node.
    ///
    /// `harts` is the number of IDCs (wired mode) and must be 0 in MSI mode, matching QEMU
    /// `virt` (`riscv_aplic_create(..., num_harts = 0, ..., msimode = true)`). `num_sources`
    /// is `riscv,num-sources`, `num_children` is 0 or 1 (`riscv,children`).
    #[allow(clippy::too_many_arguments)]
    pub fn with_geometry(
        base: u64,
        size: u64,
        harts: usize,
        num_sources: u32,
        iprio_bits: u32,
        msimode: bool,
        mmode: bool,
        num_children: usize,
    ) -> Self {
        assert!(
            (MIN_IPRIO_BITS..=MAX_IPRIO_BITS).contains(&iprio_bits),
            "APLIC iprio bits must be 1..=8"
        );
        assert!(
            (1..=MAX_SOURCES).contains(&num_sources),
            "APLIC num_sources must be 1..=1023"
        );
        assert!(
            num_children <= MAX_CHILDREN,
            "APLIC supports at most one child domain"
        );
        if msimode {
            assert_eq!(harts, 0, "MSI-mode APLIC has no IDCs");
        } else {
            assert!(
                (1..=MAX_HARTS).contains(&harts),
                "wired APLIC harts must be 1..=MAX_HARTS"
            );
        }
        let idc_end = IDC_BASE + harts as u64 * IDC_SIZE;
        assert!(size >= idc_end, "APLIC window must cover all IDCs");
        let num_irqs = num_sources as usize + 1;
        Self {
            window: Window::new(base, size),
            harts,
            num_irqs,
            iprio_bits,
            msimode,
            mmode,
            num_children,
            domaincfg: 0,
            sourcecfg: vec![0; num_irqs],
            state: vec![0; num_irqs],
            target: if msimode {
                vec![0; num_irqs]
            } else {
                vec![1; num_irqs]
            },
            idelivery: vec![0; harts],
            iforce: vec![0; harts],
            ithreshold: vec![0; harts],
            mmsiccfgaddr: 0,
            mmsiccfgaddr_h: 0,
            smsiccfgaddr: 0,
            smsiccfgaddr_h: 0,
            genmsi: 0,
            line: vec![false; harts],
            child_requests: Vec::new(),
            msi_requests: Vec::new(),
        }
    }

    /// Absolute base address of the device window.
    pub const fn base(&self) -> u64 {
        self.window.base()
    }

    /// Size in bytes of the device window.
    pub const fn size(&self) -> u64 {
        self.window.size()
    }

    /// Number of IDCs (0 in MSI delivery mode).
    pub const fn harts(&self) -> usize {
        self.harts
    }

    /// Advertised `riscv,num-sources`.
    pub const fn num_sources(&self) -> u32 {
        self.num_irqs as u32 - 1
    }

    /// Number of interrupt slots (`num_sources + 1`).
    pub const fn num_irqs(&self) -> usize {
        self.num_irqs
    }

    /// Priority bits advertised (`log2(iprio_mask + 1)`).
    pub const fn iprio_bits(&self) -> u32 {
        self.iprio_bits
    }

    /// Priority mask derived from `iprio_bits`.
    pub const fn iprio_mask(&self) -> u32 {
        (1 << self.iprio_bits) - 1
    }

    /// True in MSI delivery mode (`domaincfg.DM = 1`).
    pub const fn msimode(&self) -> bool {
        self.msimode
    }

    /// True for an M-level domain (`meip` target, S-level MSI config reserved).
    pub const fn mmode(&self) -> bool {
        self.mmode
    }

    /// Number of child domains (0 or 1).
    pub const fn num_children(&self) -> usize {
        self.num_children
    }

    /// Number of 32-bit words in each `setip`/`clrip`/`setie`/`clrie` bitfield.
    pub const fn bitfield_words(&self) -> usize {
        self.num_irqs.div_ceil(32)
    }

    /// Current wired external interrupt line for `idc`; false for MSI mode or invalid IDCs.
    pub fn line(&self, idc: usize) -> bool {
        self.line.get(idc).copied().unwrap_or(false)
    }

    /// True for an M-level domain (`meip`), false for S-level (`seip`) or MSI mode.
    pub const fn drives_meip(&self) -> bool {
        !self.msimode && self.mmode
    }

    /// True for an S-level wired domain (`seip`).
    pub const fn drives_seip(&self) -> bool {
        !self.msimode && !self.mmode
    }

    /// Raw recorded input level for `source` (1..=num_sources); `None` for invalid sources.
    /// Delegated sources are forwarded to the child domain and keep no local input bit.
    pub fn input_level(&self, source: u32) -> Option<bool> {
        if source == 0 || source as usize >= self.num_irqs {
            return None;
        }
        Some(self.state[source as usize] & ISTATE_INPUT != 0)
    }

    /// Child index for a delegated source (`sourcecfg.D`), or `None` when handled locally.
    pub fn delegated_child(&self, source: u32) -> Option<u32> {
        if source == 0 || source as usize >= self.num_irqs {
            return None;
        }
        let sourcecfg = self.sourcecfg[source as usize];
        (sourcecfg & SOURCECFG_D != 0).then_some(sourcecfg & SOURCECFG_CHILDIDX_MASK)
    }

    fn bad(&self, offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: self.window.base().saturating_add(offset),
            width,
            write,
        }
    }

    fn source_active(&self, irq: usize) -> bool {
        source_active_in(&self.sourcecfg, self.num_irqs, irq)
    }

    fn rectified_val(&self, irq: usize) -> bool {
        if !self.source_active(irq) {
            return false;
        }
        let sm = self.sourcecfg[irq] & SOURCECFG_SM_MASK;
        let raw_input = self.state[irq] & ISTATE_INPUT != 0;
        let inverted = sm == SM_LEVEL_LOW || sm == SM_EDGE_FALL;
        raw_input ^ inverted
    }

    fn set_pending_raw(&mut self, irq: usize, pending: bool) {
        if pending {
            self.state[irq] |= ISTATE_PENDING;
        } else {
            self.state[irq] &= !ISTATE_PENDING;
        }
    }

    fn set_enabled_raw(&mut self, irq: usize, enabled: bool) {
        if enabled {
            self.state[irq] |= ISTATE_ENABLED;
        } else {
            self.state[irq] &= !ISTATE_ENABLED;
        }
    }

    /// Software pending update (QEMU `riscv_aplic_set_pending`). In MSI mode, level sources
    /// only accept a `setip` when the raw input already matches the active polarity and
    /// always accept a `clrip`; in wired mode software cannot change level-source pending.
    fn set_pending(&mut self, irq: u32, pending: bool) {
        let idx = irq as usize;
        if !self.source_active(idx) {
            return;
        }
        let sm = self.sourcecfg[idx] & SOURCECFG_SM_MASK;
        if sm == SM_LEVEL_HIGH || sm == SM_LEVEL_LOW {
            if !self.msimode {
                return;
            }
            if !pending {
                self.set_pending_raw(idx, false);
                return;
            }
            if self.state[idx] & ISTATE_INPUT != 0 && sm == SM_LEVEL_LOW {
                return;
            }
            if self.state[idx] & ISTATE_INPUT == 0 && sm == SM_LEVEL_HIGH {
                return;
            }
        }
        self.set_pending_raw(idx, pending);
    }

    fn set_enabled(&mut self, irq: u32, enabled: bool) {
        let idx = irq as usize;
        if !self.source_active(idx) {
            return;
        }
        self.set_enabled_raw(idx, enabled);
    }

    fn read_input_word(&self, word: usize) -> u32 {
        let mut value = 0u32;
        for bit in 0..32usize {
            let irq = word * 32 + bit;
            if self.rectified_val(irq) {
                value |= 1 << bit;
            }
        }
        value
    }

    fn read_pending_word(&self, word: usize) -> u32 {
        let mut value = 0u32;
        for bit in 0..32usize {
            let irq = word * 32 + bit;
            if irq == 0 || self.num_irqs <= irq {
                continue;
            }
            if self.state[irq] & ISTATE_PENDING != 0 {
                value |= 1 << bit;
            }
        }
        value
    }

    fn read_enabled_word(&self, word: usize) -> u32 {
        let mut value = 0u32;
        for bit in 0..32usize {
            let irq = word * 32 + bit;
            if irq == 0 || self.num_irqs <= irq {
                continue;
            }
            if self.state[irq] & ISTATE_ENABLED != 0 {
                value |= 1 << bit;
            }
        }
        value
    }

    fn set_pending_word(&mut self, word: usize, value: u32, pending: bool) {
        for bit in 0..32usize {
            let irq = word * 32 + bit;
            if irq == 0 || self.num_irqs <= irq {
                continue;
            }
            if value & (1 << bit) != 0 {
                self.set_pending(irq as u32, pending);
            }
        }
    }

    fn set_enabled_word(&mut self, word: usize, value: u32, enabled: bool) {
        for bit in 0..32usize {
            let irq = word * 32 + bit;
            if irq == 0 || self.num_irqs <= irq {
                continue;
            }
            if value & (1 << bit) != 0 {
                self.set_enabled(irq as u32, enabled);
            }
        }
    }

    fn msi_irq_update(&mut self, irq: usize) {
        if !self.msimode || irq >= self.num_irqs || self.domaincfg & DOMAINCFG_IE == 0 {
            return;
        }
        if self.state[irq] & ISTATE_ENPEND != ISTATE_ENPEND {
            return;
        }
        self.set_pending_raw(irq, false);
        let hart_idx = (self.target[irq] >> TARGET_HART_IDX_SHIFT) & TARGET_HART_IDX_MASK;
        let guest_idx = if self.mmode {
            0
        } else {
            (self.target[irq] >> TARGET_GUEST_IDX_SHIFT) & TARGET_GUEST_IDX_MASK
        };
        let eiid = self.target[irq] & TARGET_EIID_MASK;
        self.msi_requests.push(AplicMsiRequest {
            s_level: !self.mmode,
            hart_idx,
            guest_idx,
            eiid,
        });
    }

    fn idc_topi(&self, idc: usize) -> u32 {
        if self.harts <= idc {
            return 0;
        }
        let ithres = self.ithreshold[idc];
        let mut best_irq = u32::MAX;
        let mut best_iprio = u32::MAX;
        let iprio_mask = self.iprio_mask();
        for irq in 1..self.num_irqs {
            if self.state[irq] & ISTATE_ENPEND != ISTATE_ENPEND {
                continue;
            }
            let ihartidx = (self.target[irq] >> TARGET_HART_IDX_SHIFT) & TARGET_HART_IDX_MASK;
            if ihartidx as usize != idc {
                continue;
            }
            let iprio = self.target[irq] & iprio_mask;
            if ithres != 0 && iprio >= ithres {
                continue;
            }
            if iprio < best_iprio {
                best_irq = irq as u32;
                best_iprio = iprio;
            }
        }
        if (best_irq as usize) < self.num_irqs && best_iprio <= iprio_mask {
            (best_irq << IDC_TOPI_ID_SHIFT) | best_iprio
        } else {
            0
        }
    }

    fn idc_update(&mut self, idc: usize) {
        if self.msimode || self.harts <= idc {
            return;
        }
        let topi = self.idc_topi(idc);
        self.line[idc] = (self.domaincfg & DOMAINCFG_IE != 0)
            && self.idelivery[idc] != 0
            && (self.iforce[idc] != 0 || topi != 0);
    }

    fn idc_claimi(&mut self, idc: usize) -> u32 {
        let topi = self.idc_topi(idc);
        if topi == 0 {
            self.iforce[idc] = 0;
            self.idc_update(idc);
            return 0;
        }
        let irq = ((topi >> IDC_TOPI_ID_SHIFT) & IDC_TOPI_ID_MASK) as usize;
        // `idc_topi` only selects indices in `1..num_irqs`.
        let sm = self.sourcecfg[irq] & SOURCECFG_SM_MASK;
        let state = self.state[irq];
        self.set_pending_raw(irq, false);
        if (sm == SM_LEVEL_HIGH && state & ISTATE_INPUT != 0)
            || (sm == SM_LEVEL_LOW && state & ISTATE_INPUT == 0)
        {
            self.set_pending_raw(irq, true);
        }
        self.idc_update(idc);
        topi
    }

    /// Drive a source input level (QEMU `riscv_aplic_request`). Returns false for source 0 or
    /// IDs above `num_sources`; delegated sources are queued for the child domain.
    pub fn request(&mut self, irq: u32, level: bool) -> bool {
        if irq == 0 || irq as usize >= self.num_irqs {
            return false;
        }
        let idx = irq as usize;
        let sc = self.sourcecfg[idx];
        if sc & SOURCECFG_D != 0 {
            let childidx = sc & SOURCECFG_CHILDIDX_MASK;
            if (childidx as usize) < self.num_children {
                self.child_requests.push(AplicChildRequest {
                    child_idx: childidx,
                    irq,
                    level,
                });
            }
            return true;
        }
        let prior = self.state[idx];
        let mut update = false;
        match sc & SOURCECFG_SM_MASK {
            SM_EDGE_RISE => {
                if level && prior & ISTATE_INPUT == 0 && prior & ISTATE_PENDING == 0 {
                    self.set_pending_raw(idx, true);
                    update = true;
                }
            }
            SM_EDGE_FALL => {
                if !level && prior & ISTATE_INPUT != 0 && prior & ISTATE_PENDING == 0 {
                    self.set_pending_raw(idx, true);
                    update = true;
                }
            }
            SM_LEVEL_HIGH => {
                if level != (prior & ISTATE_PENDING != 0) {
                    self.set_pending_raw(idx, level);
                    update = true;
                }
            }
            SM_LEVEL_LOW if !level != (prior & ISTATE_PENDING != 0) => {
                self.set_pending_raw(idx, !level);
                update = true;
            }
            _ => {}
        }
        if level {
            self.state[idx] |= ISTATE_INPUT;
        } else {
            self.state[idx] &= !ISTATE_INPUT;
        }
        if update {
            if self.msimode {
                self.msi_irq_update(idx);
            } else {
                let idc =
                    ((self.target[idx] >> TARGET_HART_IDX_SHIFT) & TARGET_HART_IDX_MASK) as usize;
                self.idc_update(idc);
            }
        }
        true
    }

    /// QEMU `riscv_aplic_msi_send` address computation in PPN form, shifted to a byte
    /// address. Must be called on the M-level APLIC; `s_level` uses the S-domain MSI
    /// configuration registers while keeping `lhxw`/`hhxs`/`hhxw` from `mmsiccfgaddrH`.
    pub fn msi_address(&self, s_level: bool, hart_idx: u32, guest_idx: u32) -> u64 {
        let mut cfg_addr = self.mmsiccfgaddr;
        let mut cfg_addr_h = self.mmsiccfgaddr_h;
        let mut lhxs = (cfg_addr_h >> 20) & 0x7;
        let lhxw = (cfg_addr_h >> 12) & 0xf;
        let hhxs = (cfg_addr_h >> 24) & 0x1f;
        let hhxw = (cfg_addr_h >> 16) & 0x7;
        if s_level {
            cfg_addr = self.smsiccfgaddr;
            cfg_addr_h = self.smsiccfgaddr_h;
            lhxs = (cfg_addr_h >> 20) & 0x7;
        }
        let group_idx = hart_idx >> lhxw;
        let mut addr = u64::from(cfg_addr);
        addr |= u64::from(cfg_addr_h & 0xfff) << 32;
        addr |= (u64::from(group_idx) & ((1u64 << hhxw) - 1)) << (hhxs + 12);
        addr |= (u64::from(hart_idx) & ((1u64 << lhxw) - 1)) << lhxs;
        addr |= u64::from(guest_idx) & ((1u64 << lhxs) - 1);
        addr <<= 12;
        addr
    }

    /// Drain queued MSI deliveries.
    pub fn take_msi_requests(&mut self) -> Vec<AplicMsiRequest> {
        std::mem::take(&mut self.msi_requests)
    }

    /// Drain queued child-domain source requests.
    pub fn take_child_requests(&mut self) -> Vec<AplicChildRequest> {
        std::mem::take(&mut self.child_requests)
    }

    /// QEMU `riscv_aplic_reset_enter`: clear `domaincfg`, `sourcecfg`, `target`, enabled
    /// bits and MSI configuration; wired domains also clear IDCs and lower lines. Pending
    /// and raw input bits survive, and `genmsi` is left untouched, exactly as in QEMU.
    pub fn reset(&mut self) {
        self.domaincfg = 0;
        self.sourcecfg.fill(0);
        self.target.fill(0);
        if !self.msimode {
            self.target.fill(1);
        }
        for state in &mut self.state {
            *state &= !ISTATE_ENABLED;
        }
        self.mmsiccfgaddr = 0;
        self.mmsiccfgaddr_h = 0;
        self.smsiccfgaddr = 0;
        self.smsiccfgaddr_h = 0;
        if !self.msimode {
            self.idelivery.fill(0);
            self.iforce.fill(0);
            self.ithreshold.fill(0);
            self.line.fill(false);
        }
        self.child_requests.clear();
        self.msi_requests.clear();
    }

    fn idc_index(&self, offset: u64) -> Option<(usize, u64)> {
        if self.msimode || offset < IDC_BASE {
            return None;
        }
        let rel = offset - IDC_BASE;
        let idc = (rel / IDC_SIZE) as usize;
        if idc >= self.harts {
            return None;
        }
        Some((idc, rel % IDC_SIZE))
    }

    /// Pure register view shared by [`Aplic::peek`] and [`Aplic::read`]; `claimi` reports the
    /// identity that would be claimed without mutating state.
    fn peek_reg(&self, offset: u64) -> Result<u64, FabricError> {
        let num_sources_span = (self.num_irqs - 1) as u64 * 4;
        if offset == DOMAINCFG {
            let dm = if self.msimode { DOMAINCFG_DM } else { 0 };
            return Ok(u64::from(DOMAINCFG_RDONLY | self.domaincfg | dm));
        }
        if (SOURCECFG_BASE..SOURCECFG_BASE + num_sources_span).contains(&offset) {
            let irq = ((offset - SOURCECFG_BASE) >> 2) as usize + 1;
            return Ok(u64::from(self.sourcecfg[irq]));
        }
        match offset {
            MMSICFGADDR | MMSICFGADDRH | SMSICFGADDR | SMSICFGADDRH => {
                let has_msicfg = self.mmode && self.msimode;
                let has_smsicfg = has_msicfg && self.num_children > 0;
                let val = match offset {
                    MMSICFGADDR if has_msicfg => self.mmsiccfgaddr,
                    MMSICFGADDRH if has_msicfg => self.mmsiccfgaddr_h,
                    SMSICFGADDR if has_smsicfg => self.smsiccfgaddr,
                    SMSICFGADDRH if has_smsicfg => self.smsiccfgaddr_h,
                    _ => 0,
                };
                return Ok(u64::from(val));
            }
            _ => {}
        }
        let words_span = self.bitfield_words() as u64 * 4;
        if (SETIP_BASE..SETIP_BASE + words_span).contains(&offset) {
            let word = ((offset - SETIP_BASE) >> 2) as usize;
            return Ok(u64::from(self.read_pending_word(word)));
        }
        if offset == SETIPNUM {
            return Ok(0);
        }
        if (CLRIP_BASE..CLRIP_BASE + words_span).contains(&offset) {
            let word = ((offset - CLRIP_BASE) >> 2) as usize;
            return Ok(u64::from(self.read_input_word(word)));
        }
        if offset == CLRIPNUM {
            return Ok(0);
        }
        if (SETIE_BASE..SETIE_BASE + words_span).contains(&offset) {
            let word = ((offset - SETIE_BASE) >> 2) as usize;
            return Ok(u64::from(self.read_enabled_word(word)));
        }
        if offset == SETIENUM {
            return Ok(0);
        }
        if (CLRIE_BASE..CLRIE_BASE + words_span).contains(&offset) || offset == CLRIENUM {
            return Ok(0);
        }
        if offset == SETIPNUM_LE || offset == SETIPNUM_BE {
            return Ok(0);
        }
        if offset == GENMSI {
            return Ok(if self.msimode {
                u64::from(self.genmsi)
            } else {
                0
            });
        }
        if (TARGET_BASE..TARGET_BASE + num_sources_span).contains(&offset) {
            let irq = ((offset - TARGET_BASE) >> 2) as usize + 1;
            return Ok(if self.source_active(irq) {
                u64::from(self.target[irq])
            } else {
                0
            });
        }
        if let Some((idc, sub)) = self.idc_index(offset) {
            return match sub {
                IDC_IDELIVERY => Ok(u64::from(self.idelivery[idc])),
                IDC_IFORCE => Ok(u64::from(self.iforce[idc])),
                IDC_ITHRESHOLD => Ok(u64::from(self.ithreshold[idc])),
                IDC_TOPI | IDC_CLAIMI => Ok(u64::from(self.idc_topi(idc))),
                _ => Err(self.bad(offset, 4, false)),
            };
        }
        Err(self.bad(offset, 4, false))
    }

    /// Side-effect-free peek with the same register map and errors as [`Aplic::read`],
    /// except that `claimi` never claims or clears `iforce`.
    pub fn peek(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.bad(offset, width, false));
        }
        self.peek_reg(offset)
    }

    /// Read a 4-byte APLIC register at `offset` relative to the base.
    ///
    /// Reading an IDC `claimi` register claims the highest-priority pending source for that
    /// IDC and returns `(irq << 16) | priority`.
    pub fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.bad(offset, width, false));
        }
        if let Some((idc, IDC_CLAIMI)) = self.idc_index(offset) {
            return Ok(u64::from(self.idc_claimi(idc)));
        }
        self.peek_reg(offset)
    }

    /// Write a 4-byte APLIC register at `offset` relative to the base.
    pub fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.bad(offset, width, true));
        }
        let value = value as u32;
        let num_sources_span = (self.num_irqs - 1) as u64 * 4;
        let words_span = self.bitfield_words() as u64 * 4;
        let mut touched_idc: Option<usize> = None;

        if offset == DOMAINCFG {
            self.domaincfg = value & DOMAINCFG_IE;
        } else if (SOURCECFG_BASE..SOURCECFG_BASE + num_sources_span).contains(&offset) {
            let irq = ((offset - SOURCECFG_BASE) >> 2) as usize + 1;
            let mut new = value;
            if self.num_children == 0 && new & SOURCECFG_D != 0 {
                new = 0;
            }
            if new & SOURCECFG_D != 0 {
                new &= SOURCECFG_D | SOURCECFG_CHILDIDX_MASK;
            } else {
                new &= SOURCECFG_D | SOURCECFG_SM_MASK;
            }
            self.sourcecfg[irq] = new;
            if new & SOURCECFG_D != 0 || new == 0 {
                self.set_pending_raw(irq, false);
                self.set_enabled_raw(irq, false);
            } else if self.rectified_val(irq) {
                self.set_pending_raw(irq, true);
            }
        } else if offset == MMSICFGADDR || offset == MMSICFGADDRH {
            // QEMU declares the M-level MSI configuration registers only on M domains
            // in MSI mode; other writes fall to its invalid-register path (ignored, no
            // trailing update).
            if !(self.mmode && self.msimode) {
                return Ok(());
            }
            if self.mmsiccfgaddr_h & MSICFGADDRH_L == 0 {
                if offset == MMSICFGADDR {
                    self.mmsiccfgaddr = value;
                } else {
                    self.mmsiccfgaddr_h = value & MMSICFGADDRH_VALID_MASK;
                }
            }
        } else if offset == SMSICFGADDR || offset == SMSICFGADDRH {
            if !(self.mmode && self.msimode && self.num_children > 0) {
                return Ok(());
            }
            if self.mmsiccfgaddr_h & MSICFGADDRH_L == 0 {
                if offset == SMSICFGADDR {
                    self.smsiccfgaddr = value;
                } else {
                    self.smsiccfgaddr_h = value & SMSICFGADDRH_VALID_MASK;
                }
            }
        } else if (SETIP_BASE..SETIP_BASE + words_span).contains(&offset) {
            let word = ((offset - SETIP_BASE) >> 2) as usize;
            self.set_pending_word(word, value, true);
        } else if offset == SETIPNUM {
            self.set_pending(value, true);
        } else if (CLRIP_BASE..CLRIP_BASE + words_span).contains(&offset) {
            let word = ((offset - CLRIP_BASE) >> 2) as usize;
            self.set_pending_word(word, value, false);
        } else if offset == CLRIPNUM {
            self.set_pending(value, false);
        } else if (SETIE_BASE..SETIE_BASE + words_span).contains(&offset) {
            let word = ((offset - SETIE_BASE) >> 2) as usize;
            self.set_enabled_word(word, value, true);
        } else if offset == SETIENUM {
            self.set_enabled(value, true);
        } else if (CLRIE_BASE..CLRIE_BASE + words_span).contains(&offset) {
            let word = ((offset - CLRIE_BASE) >> 2) as usize;
            self.set_enabled_word(word, value, false);
        } else if offset == CLRIENUM {
            self.set_enabled(value, false);
        } else if offset == SETIPNUM_LE {
            self.set_pending(value, true);
        } else if offset == SETIPNUM_BE {
            self.set_pending(value.swap_bytes(), true);
        } else if offset == GENMSI {
            if self.msimode {
                self.genmsi = value & !(TARGET_GUEST_IDX_MASK << TARGET_GUEST_IDX_SHIFT);
                self.msi_requests.push(AplicMsiRequest {
                    s_level: !self.mmode,
                    hart_idx: value >> TARGET_HART_IDX_SHIFT,
                    guest_idx: 0,
                    eiid: value & TARGET_EIID_MASK,
                });
            }
        } else if (TARGET_BASE..TARGET_BASE + num_sources_span).contains(&offset) {
            let irq = ((offset - TARGET_BASE) >> 2) as usize + 1;
            // QEMU returns before the trailing update loop for inactive sources.
            if !self.source_active(irq) {
                return Ok(());
            }
            if self.msimode {
                self.target[irq] = value;
            } else {
                let iprio_mask = self.iprio_mask();
                let prio = if value & iprio_mask != 0 {
                    value & iprio_mask
                } else {
                    1
                };
                self.target[irq] = (value & !TARGET_IPRIO_MASK) | prio;
            }
        } else if let Some((idc, sub)) = self.idc_index(offset) {
            match sub {
                IDC_IDELIVERY => {
                    self.idelivery[idc] = value & 0x1;
                    touched_idc = Some(idc);
                }
                IDC_IFORCE => {
                    self.iforce[idc] = value & 0x1;
                    touched_idc = Some(idc);
                }
                IDC_ITHRESHOLD => {
                    self.ithreshold[idc] = value & self.iprio_mask();
                    touched_idc = Some(idc);
                }
                _ => return Err(self.bad(offset, width, true)),
            }
        } else {
            return Err(self.bad(offset, width, true));
        }

        if self.msimode {
            for irq in 1..self.num_irqs {
                self.msi_irq_update(irq);
            }
        } else if let Some(idc) = touched_idc {
            self.idc_update(idc);
        } else {
            for idc in 0..self.harts {
                self.idc_update(idc);
            }
        }
        Ok(())
    }

    /// Canonical product state: geometry shape and all architectural registers. Derived
    /// IDC lines are not serialized; queued MSI/child events must be drained before a
    /// checkpoint and fail closed otherwise.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        if !self.child_requests.is_empty() || !self.msi_requests.is_empty() {
            return Err(DeviceStateError::Unsupported("aplic pending event queue"));
        }
        put_u8(out, self.harts as u8);
        put_u32(out, self.num_sources());
        put_u32(out, self.iprio_bits);
        put_bool(out, self.msimode);
        put_bool(out, self.mmode);
        put_u8(out, self.num_children as u8);
        put_u32(out, self.domaincfg);
        for value in &self.sourcecfg {
            put_u32(out, *value);
        }
        for value in &self.state {
            put_u32(out, *value);
        }
        for value in &self.target {
            put_u32(out, *value);
        }
        for value in &self.idelivery {
            put_u32(out, *value);
        }
        for value in &self.iforce {
            put_u32(out, *value);
        }
        for value in &self.ithreshold {
            put_u32(out, *value);
        }
        put_u32(out, self.mmsiccfgaddr);
        put_u32(out, self.mmsiccfgaddr_h);
        put_u32(out, self.smsiccfgaddr);
        put_u32(out, self.smsiccfgaddr_h);
        put_u32(out, self.genmsi);
        Ok(())
    }

    /// Restore state encoded by [`Aplic::encode_state`], fail-closed on shape or range
    /// errors. Wired IDC lines are recomputed after validation.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let harts = usize::from(decoder.u8()?);
        let num_sources = decoder.u32()?;
        let iprio_bits = decoder.u32()?;
        let msimode = decoder.bool("aplic.msimode")?;
        let mmode = decoder.bool("aplic.mmode")?;
        let num_children = usize::from(decoder.u8()?);
        if harts != self.harts
            || num_sources != self.num_sources()
            || iprio_bits != self.iprio_bits
            || msimode != self.msimode
            || mmode != self.mmode
            || num_children != self.num_children
        {
            return Err(DeviceStateError::ShapeMismatch("aplic geometry"));
        }
        let domaincfg = decoder.u32()?;
        let mut sourcecfg = vec![0u32; self.num_irqs];
        for value in &mut sourcecfg {
            *value = decoder.u32()?;
        }
        let mut state = vec![0u32; self.num_irqs];
        for value in &mut state {
            *value = decoder.u32()?;
        }
        let mut target = vec![0u32; self.num_irqs];
        for value in &mut target {
            *value = decoder.u32()?;
        }
        let mut idelivery = vec![0u32; self.harts];
        for value in &mut idelivery {
            *value = decoder.u32()?;
        }
        let mut iforce = vec![0u32; self.harts];
        for value in &mut iforce {
            *value = decoder.u32()?;
        }
        let mut ithreshold = vec![0u32; self.harts];
        for value in &mut ithreshold {
            *value = decoder.u32()?;
        }
        let mmsiccfgaddr = decoder.u32()?;
        let mmsiccfgaddr_h = decoder.u32()?;
        let smsiccfgaddr = decoder.u32()?;
        let smsiccfgaddr_h = decoder.u32()?;
        let genmsi = decoder.u32()?;
        decoder.finish()?;

        if domaincfg & !DOMAINCFG_IE != 0 {
            return Err(DeviceStateError::Invalid("aplic domaincfg"));
        }
        for irq in 0..self.num_irqs {
            let sc = sourcecfg[irq];
            if sc & SOURCECFG_D != 0 {
                if self.num_children == 0
                    || sc & !(SOURCECFG_D | SOURCECFG_CHILDIDX_MASK) != 0
                    || (sc & SOURCECFG_CHILDIDX_MASK) as usize >= self.num_children
                {
                    return Err(DeviceStateError::Invalid("aplic sourcecfg"));
                }
            } else if sc & !SOURCECFG_SM_MASK != 0 {
                return Err(DeviceStateError::Invalid("aplic sourcecfg"));
            }
            let st = state[irq];
            if st & !(ISTATE_PENDING | ISTATE_ENABLED | ISTATE_INPUT) != 0 {
                return Err(DeviceStateError::Invalid("aplic state"));
            }
            if irq == 0 && st != 0 {
                return Err(DeviceStateError::Invalid("aplic state"));
            }
            let active = source_active_in(&sourcecfg, self.num_irqs, irq);
            if !active && st & ISTATE_ENPEND != 0 {
                return Err(DeviceStateError::Invalid("aplic state"));
            }
        }
        for (irq, &t) in target.iter().enumerate().take(self.num_irqs) {
            if !self.msimode && irq > 0 {
                let prio = t & TARGET_IPRIO_MASK;
                if prio == 0 || prio & !self.iprio_mask() != 0 {
                    return Err(DeviceStateError::Invalid("aplic target"));
                }
            }
        }
        let expected_target0 = if self.msimode { 0 } else { 1 };
        if target[0] != expected_target0 {
            return Err(DeviceStateError::Invalid("aplic target"));
        }
        for idc in 0..self.harts {
            if idelivery[idc] & !0x1 != 0 || iforce[idc] & !0x1 != 0 {
                return Err(DeviceStateError::Invalid("aplic idc"));
            }
            if ithreshold[idc] & !self.iprio_mask() != 0 {
                return Err(DeviceStateError::Invalid("aplic ithreshold"));
            }
        }
        if mmsiccfgaddr_h & !MMSICFGADDRH_VALID_MASK != 0
            || smsiccfgaddr_h & !SMSICFGADDRH_VALID_MASK != 0
        {
            return Err(DeviceStateError::Invalid("aplic msicfg"));
        }
        let has_msicfg = self.mmode && self.msimode;
        if !has_msicfg
            && (mmsiccfgaddr != 0
                || mmsiccfgaddr_h != 0
                || smsiccfgaddr != 0
                || smsiccfgaddr_h != 0)
        {
            return Err(DeviceStateError::Invalid("aplic msicfg"));
        }
        if (self.num_children == 0 || !has_msicfg) && (smsiccfgaddr != 0 || smsiccfgaddr_h != 0) {
            return Err(DeviceStateError::Invalid("aplic msicfg"));
        }
        if !self.msimode && genmsi != 0 {
            return Err(DeviceStateError::Invalid("aplic genmsi"));
        }

        self.domaincfg = domaincfg;
        self.sourcecfg = sourcecfg;
        self.state = state;
        self.target = target;
        self.idelivery = idelivery;
        self.iforce = iforce;
        self.ithreshold = ithreshold;
        self.mmsiccfgaddr = mmsiccfgaddr;
        self.mmsiccfgaddr_h = mmsiccfgaddr_h;
        self.smsiccfgaddr = smsiccfgaddr;
        self.smsiccfgaddr_h = smsiccfgaddr_h;
        self.genmsi = genmsi;
        self.child_requests.clear();
        self.msi_requests.clear();
        self.line.fill(false);
        if !self.msimode {
            for idc in 0..self.harts {
                self.idc_update(idc);
            }
        }
        Ok(())
    }
}

impl Device for Aplic {
    fn base(&self) -> u64 {
        self.window.base()
    }

    fn size(&self) -> u64 {
        self.window.size()
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        Aplic::read(self, offset, width)
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        Aplic::write(self, offset, width, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qemu_virt;

    const WIRED_BASE: u64 = 0x0c00_0000;

    fn wired(harts: usize) -> Aplic {
        Aplic::with_geometry(
            WIRED_BASE,
            qemu_virt::APLIC_SIZE,
            harts,
            NUM_SOURCES,
            qemu_virt::APLIC_PRIO_BITS,
            false,
            true,
            0,
        )
    }

    fn msi_m() -> Aplic {
        Aplic::with_geometry(
            qemu_virt::APLIC_M_BASE,
            qemu_virt::APLIC_SIZE,
            0,
            NUM_SOURCES,
            qemu_virt::APLIC_PRIO_BITS,
            true,
            true,
            1,
        )
    }

    fn msi_s() -> Aplic {
        Aplic::with_geometry(
            qemu_virt::APLIC_S_BASE,
            qemu_virt::APLIC_SIZE,
            0,
            NUM_SOURCES,
            qemu_virt::APLIC_PRIO_BITS,
            true,
            false,
            0,
        )
    }

    // `sourcecfg` base 0x0004 maps source 1, so source `irq` is at offset `4 * irq`.
    fn sourcecfg(irq: u32) -> u64 {
        u64::from(irq) * 4
    }

    // `target` base 0x3004 maps source 1, so source `irq` is at offset `0x3000 + 4 * irq`.
    fn target(irq: u32) -> u64 {
        0x3000 + u64::from(irq) * 4
    }

    fn idc(idc: usize, sub: u64) -> u64 {
        IDC_BASE + idc as u64 * IDC_SIZE + sub
    }

    fn write_reg(d: &mut Aplic, offset: u64, value: u32) {
        d.write(offset, 4, u64::from(value)).unwrap();
    }

    #[test]
    fn geometry_and_reset_match_qemu_virt() {
        let mut d = msi_m();
        assert_eq!(d.base(), qemu_virt::APLIC_M_BASE);
        assert_eq!(d.size(), qemu_virt::APLIC_SIZE);
        assert_eq!(d.num_sources(), 96);
        assert_eq!(d.num_irqs(), 97);
        assert_eq!(d.bitfield_words(), 4);
        assert_eq!(d.iprio_bits(), 3);
        assert_eq!(d.iprio_mask(), 0x7);
        assert_eq!(d.harts(), 0);
        assert!(d.msimode() && d.mmode() && d.num_children() == 1);
        assert_eq!(d.read(DOMAINCFG, 4), Ok(0x8000_0004));
        let mut s = msi_s();
        assert!(s.msimode() && !s.mmode() && s.num_children() == 0);
        assert_eq!(s.read(DOMAINCFG, 4), Ok(0x8000_0004));
        assert_eq!(s.read(SMSICFGADDR, 4), Ok(0));
        let mut w = wired(2);
        assert_eq!(w.harts(), 2);
        assert_eq!(w.read(DOMAINCFG, 4), Ok(0x8000_0000));
        assert_eq!(w.read(target(1), 4), Ok(0));
        // Sourcecfg reset 0, target register reads 0 for inactive source.
        assert_eq!(w.read(target(10), 4), Ok(0));
        // Bad width/alignment/unknown offsets fail closed.
        assert!(w.read(2, 4).is_err());
        assert!(w.read(0, 8).is_err());
        assert!(w.write(0, 2, 1).is_err());
        assert!(w.read(0x1000, 4).is_err());
    }

    #[test]
    fn sourcecfg_masks_and_delegation() {
        let mut d = msi_m();
        // Level-high source 10 with extra reserved bits masked off.
        write_reg(&mut d, sourcecfg(10), SM_LEVEL_HIGH | 0x30);
        assert_eq!(d.read(sourcecfg(10), 4), Ok(u64::from(SM_LEVEL_HIGH)));
        // No children: D is forced to zero (S domain).
        let mut s = msi_s();
        write_reg(&mut s, sourcecfg(10), SOURCECFG_D | 0x1 | 0x100);
        assert_eq!(s.read(sourcecfg(10), 4), Ok(0));
        // M domain with a child: D + child index is kept.
        write_reg(&mut d, sourcecfg(11), SOURCECFG_D | 1 | 0x8000);
        assert_eq!(d.read(sourcecfg(11), 4), Ok(u64::from(SOURCECFG_D | 1)));
        // Delegated source turns inactive; target reads zero.
        write_reg(&mut d, sourcecfg(11), SM_LEVEL_HIGH);
        write_reg(&mut d, target(11), 0x400);
        d.request(11, true);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(1 << 11));
        write_reg(&mut d, sourcecfg(11), SOURCECFG_D | 1);
        assert_eq!(d.read(target(11), 4), Ok(0));
        assert_eq!(d.read(SETIP_BASE, 4), Ok(0));
        // Switching back to level mode reapplies the surviving raw input.
        write_reg(&mut d, sourcecfg(11), SM_LEVEL_HIGH);
        assert_eq!(d.read(target(11), 4), Ok(0x400));
        assert_eq!(d.read(SETIP_BASE, 4), Ok(1 << 11));
        // Deactivating clears pending/enabled raw bits.
        write_reg(&mut d, sourcecfg(11), SM_INACTIVE);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(0));
        assert_eq!(d.read(SETIE_BASE, 4), Ok(0));
    }

    #[test]
    fn bitfield_aliases_and_one_shot_registers() {
        let mut d = wired(1);
        write_reg(&mut d, sourcecfg(3), SM_EDGE_RISE);
        write_reg(&mut d, sourcecfg(35), SM_EDGE_RISE);
        d.request(3, true);
        d.request(35, true);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(1 << 3));
        assert_eq!(d.read(SETIP_BASE + 4, 4), Ok(1 << 3));
        // clrip shows rectified raw input (both are high).
        assert_eq!(d.read(CLRIP_BASE, 4), Ok(1 << 3));
        assert_eq!(d.read(CLRIP_BASE + 4, 4), Ok(1 << 3));
        // setienum enables just source 35; setie reflects enabled bits.
        write_reg(&mut d, SETIENUM, 35);
        assert_eq!(d.read(SETIE_BASE, 4), Ok(0));
        assert_eq!(d.read(SETIE_BASE + 4, 4), Ok(1 << 3));
        // clrienum disables it again.
        write_reg(&mut d, CLRIENUM, 35);
        assert_eq!(d.read(SETIE_BASE + 4, 4), Ok(0));
        // setipnum_be byte-swaps its identity: 0x0300_0000 -> source 3.
        write_reg(&mut d, CLRIPNUM, 3);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(0));
        write_reg(&mut d, SETIPNUM_BE, 0x0300_0000);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(1 << 3));
        // setipnum_le is native order.
        write_reg(&mut d, CLRIPNUM, 3);
        write_reg(&mut d, SETIPNUM_LE, 3);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(1 << 3));
        // clrie reads zero; setipnum/clripnum reads zero.
        assert_eq!(d.read(CLRIE_BASE, 4), Ok(0));
        assert_eq!(d.read(SETIPNUM, 4), Ok(0));
        assert_eq!(d.read(CLRIPNUM, 4), Ok(0));
        assert_eq!(d.read(SETIENUM, 4), Ok(0));
        assert_eq!(d.read(CLRIENUM, 4), Ok(0));
        assert_eq!(d.read(SETIPNUM_LE, 4), Ok(0));
        assert_eq!(d.read(SETIPNUM_BE, 4), Ok(0));
        // Only active sources (3 and 35) can be pended; source 0 stays zero.
        write_reg(&mut d, SETIP_BASE, u32::MAX);
        write_reg(&mut d, SETIP_BASE + 4, u32::MAX);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(1 << 3));
        assert_eq!(d.read(SETIP_BASE + 4, 4), Ok(1 << 3));
    }

    #[test]
    fn msi_mode_programs_targets_and_queues_messages() {
        let mut m = msi_m();
        // M IMSIC base 0x2400_0000, S IMSIC base 0x2800_0000; lhxw = 1 maps hart
        // indices to consecutive 4 KiB IMSIC pages.
        write_reg(&mut m, MMSICFGADDR, 0x2400_0000 >> 12);
        write_reg(&mut m, SMSICFGADDR, 0x2800_0000 >> 12);
        write_reg(&mut m, SMSICFGADDRH, 0);
        let cfg_h = MSICFGADDRH_L | (1 << 12);
        write_reg(&mut m, MMSICFGADDRH, cfg_h);
        // Locked: further M and S MSI config writes are ignored.
        write_reg(&mut m, MMSICFGADDR, 0);
        write_reg(&mut m, MMSICFGADDRH, 0);
        write_reg(&mut m, SMSICFGADDR, 0x9999);
        assert_eq!(m.read(MMSICFGADDR, 4), Ok(0x24000));
        assert_eq!(m.read(MMSICFGADDRH, 4), Ok(u64::from(cfg_h)));
        assert_eq!(m.read(SMSICFGADDR, 4), Ok(0x28000));
        // Before the lock the S configuration accepts writes with its own mask.
        let mut unlocked = msi_m();
        write_reg(&mut unlocked, SMSICFGADDR, 0x28000);
        write_reg(&mut unlocked, SMSICFGADDRH, 0xffff_ffff);
        assert_eq!(unlocked.read(SMSICFGADDR, 4), Ok(0x28000));
        assert_eq!(unlocked.read(SMSICFGADDRH, 4), Ok(0x0070_0fff));
        // Configure source 5 as level high, enable it and target hart 1 / EIID 9.
        write_reg(&mut m, sourcecfg(5), SM_LEVEL_HIGH);
        write_reg(&mut m, SETIENUM, 5);
        write_reg(&mut m, target(5), (1 << 18) | 9);
        assert_eq!(m.read(target(5), 4), Ok((1 << 18) | 9));
        // domaincfg.IE gates delivery.
        m.request(5, true);
        assert!(m.take_msi_requests().is_empty());
        write_reg(&mut m, DOMAINCFG, DOMAINCFG_IE);
        let reqs = m.take_msi_requests();
        assert_eq!(
            reqs,
            vec![AplicMsiRequest {
                s_level: false,
                hart_idx: 1,
                guest_idx: 0,
                eiid: 9,
            }]
        );
        // Pending was cleared when the MSI was sent.
        assert_eq!(m.read(SETIP_BASE, 4), Ok(0));
        // Expected address: base 0x2400_0000 + hart 1 * 0x1000.
        assert_eq!(m.msi_address(false, 1, 0), 0x2400_1000);
        // S domain: address comes from smsiccfgaddr while lhxw/hhxs/hhxw stay M's.
        assert_eq!(m.msi_address(true, 1, 0), 0x2800_1000);
        // genmsi stores its value with guest bits cleared and queues a message.
        write_reg(&mut m, GENMSI, (2 << 18) | (3 << 12) | 7);
        assert_eq!(m.read(GENMSI, 4), Ok(u64::from((2u32 << 18) | 7)));
        assert_eq!(
            m.take_msi_requests(),
            vec![AplicMsiRequest {
                s_level: false,
                hart_idx: 2,
                guest_idx: 0,
                eiid: 7,
            }]
        );
        // S domain ignores MMSIC/SMSIC config writes and reads zero.
        let mut s = msi_s();
        write_reg(&mut s, MMSICFGADDR, 0x1234);
        assert_eq!(s.read(MMSICFGADDR, 4), Ok(0));
        write_reg(&mut s, sourcecfg(5), SM_LEVEL_HIGH);
        write_reg(&mut s, SETIENUM, 5);
        write_reg(&mut s, target(5), 0x3f000 | (2 << 18) | 11);
        // S domain only keeps guest bits in guest_idx on delivery.
        write_reg(&mut s, DOMAINCFG, DOMAINCFG_IE);
        s.request(5, true);
        assert_eq!(
            s.take_msi_requests(),
            vec![AplicMsiRequest {
                s_level: true,
                hart_idx: 2,
                guest_idx: 0x3f,
                eiid: 11,
            }]
        );
    }

    #[test]
    fn wired_enable_claim_and_line_semantics() {
        let mut d = wired(1);
        write_reg(&mut d, sourcecfg(10), SM_LEVEL_HIGH);
        write_reg(&mut d, SETIENUM, 10);
        // target low byte 0 is forced to 1; priority 5 sticks.
        write_reg(&mut d, target(10), 5);
        assert_eq!(d.read(target(10), 4), Ok(5));
        write_reg(&mut d, target(10), 0);
        assert_eq!(d.read(target(10), 4), Ok(1));
        write_reg(&mut d, target(10), 5);
        write_reg(&mut d, idc(0, IDC_IDELIVERY), 1);
        write_reg(&mut d, idc(0, IDC_ITHRESHOLD), 5);
        // threshold 5 excludes priority 5 (iprio >= threshold is masked out).
        d.request(10, true);
        assert!(!d.line(0));
        assert_eq!(d.read(idc(0, IDC_TOPI), 4), Ok(0));
        write_reg(&mut d, idc(0, IDC_ITHRESHOLD), 6);
        // domaincfg.IE still off: line stays low, topi shows the candidate.
        assert_eq!(d.read(idc(0, IDC_TOPI), 4), Ok((10 << 16) | 5));
        write_reg(&mut d, DOMAINCFG, DOMAINCFG_IE);
        assert!(d.line(0));
        // peek never claims: topi remains pending after a peek of claimi.
        assert_eq!(d.peek(idc(0, IDC_CLAIMI), 4), Ok((10 << 16) | 5));
        assert_eq!(d.read(idc(0, IDC_CLAIMI), 4), Ok((10 << 16) | 5));
        // Level-high source re-pends immediately in QEMU until input drops.
        assert_eq!(d.read(SETIP_BASE, 4), Ok(1 << 10));
        assert!(d.line(0));
        d.request(10, false);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(0));
        assert!(!d.line(0));
        assert_eq!(d.read(idc(0, IDC_CLAIMI), 4), Ok(0));
        // iforce raises the line even without pending work and is cleared by an empty claimi.
        write_reg(&mut d, idc(0, IDC_IFORCE), 1);
        assert!(d.line(0));
        assert_eq!(d.read(idc(0, IDC_CLAIMI), 4), Ok(0));
        assert_eq!(d.read(idc(0, IDC_IFORCE), 4), Ok(0));
        assert!(!d.line(0));
        // Edge rising source: only the rising transition pends.
        write_reg(&mut d, sourcecfg(12), SM_EDGE_RISE);
        write_reg(&mut d, SETIENUM, 12);
        d.request(12, false);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(0));
        d.request(12, true);
        assert_eq!(d.read(SETIP_BASE, 4), Ok(1 << 12));
        assert_eq!(d.read(idc(0, IDC_CLAIMI), 4), Ok((12 << 16) | 1));
    }

    #[test]
    fn wired_multi_hart_routing_and_priority_order() {
        let mut d = wired(2);
        write_reg(&mut d, DOMAINCFG, DOMAINCFG_IE);
        for hart in 0..2 {
            write_reg(&mut d, idc(hart, IDC_IDELIVERY), 1);
        }
        write_reg(&mut d, sourcecfg(1), SM_LEVEL_HIGH);
        write_reg(&mut d, sourcecfg(2), SM_LEVEL_HIGH);
        write_reg(&mut d, target(1), (1 << 18) | 6);
        write_reg(&mut d, target(2), (1 << 18) | 3);
        write_reg(&mut d, SETIENUM, 1);
        write_reg(&mut d, SETIENUM, 2);
        d.request(1, true);
        d.request(2, true);
        // Both target hart 1; lower priority value wins (3 before 6).
        assert!(!d.line(0));
        assert!(d.line(1));
        assert_eq!(d.read(idc(1, IDC_CLAIMI), 4), Ok((2 << 16) | 3));
        // Edge source on hart 0 routes independently.
        write_reg(&mut d, sourcecfg(3), SM_EDGE_RISE);
        write_reg(&mut d, target(3), 2);
        write_reg(&mut d, SETIENUM, 3);
        d.request(3, true);
        assert!(d.line(0));
        assert_eq!(d.read(idc(0, IDC_TOPI), 4), Ok((3 << 16) | 2));
    }

    #[test]
    fn checkpoint_roundtrip_and_fail_closed() {
        let mut d = msi_m();
        write_reg(&mut d, MMSICFGADDR, 0x24000);
        write_reg(&mut d, SMSICFGADDR, 0x28000);
        write_reg(&mut d, sourcecfg(5), SM_LEVEL_HIGH);
        write_reg(&mut d, SETIENUM, 5);
        write_reg(&mut d, target(5), (1 << 18) | (1 << 12) | 9);
        write_reg(&mut d, DOMAINCFG, DOMAINCFG_IE);
        d.request(5, true);
        // Drain queued MSI before encoding.
        assert_eq!(d.take_msi_requests().len(), 1);
        let mut bytes = Vec::new();
        d.encode_state(&mut bytes).unwrap();
        let mut restored = msi_m();
        restored.restore_state(&bytes).unwrap();
        assert_eq!(restored, d);
        // Queued events fail closed.
        d.request(5, true);
        assert_eq!(
            d.encode_state(&mut Vec::new()),
            Err(DeviceStateError::Unsupported("aplic pending event queue"))
        );
        assert_eq!(d.take_msi_requests().len(), 1);
        // Shape mismatch.
        let mut other = msi_s();
        assert_eq!(
            other.restore_state(&bytes),
            Err(DeviceStateError::ShapeMismatch("aplic geometry"))
        );
        // Invalid domaincfg bits.
        let domain_off = 12; // harts(1) + sources(4) + iprio(4) + msimode(1) + mmode(1) + children(1)
        let mut bad = bytes.clone();
        bad[domain_off] |= 0x2;
        assert_eq!(
            restored.restore_state(&bad),
            Err(DeviceStateError::Invalid("aplic domaincfg"))
        );
        // Trailing bytes and truncation.
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(
            restored.restore_state(&trailing),
            Err(DeviceStateError::TrailingBytes)
        );
        assert_eq!(
            restored.restore_state(&bytes[..bytes.len() - 1]),
            Err(DeviceStateError::Truncated)
        );
        assert_eq!(restored, d);
    }
}
