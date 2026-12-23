//! CSR access and trap-entry/return state transitions.
//!
//! Metadata (existence, minimum privilege, read-only) comes from isa::csr. Architectural
//! values live in State. Unknown/privileged/read-only writes are illegal instructions, never
//! silent no-ops; WARL fields are legalized. C4 implements S/U privilege, synchronous
//! `medeleg`, S-mode CSRs, `satp`, `mcounteren`/`scounteren`, 16-entry PMP and the frozen
//! oracle's Zicntr-off policy. Asynchronous interrupts (`mideleg`/`mie`/`mip`/`sip`
//! delivery), ACLINT/PLIC and Sv57 are C5-BOOT.

use std::fmt;

use isa::CsrAddr;
use isa::Extension;
use isa::csr::{self, Privilege};

use crate::bus::IrqLines;
use crate::state::State;

/// True for pmpcfg0-15 (0x3a0-0x3af) and pmpaddr0-63 (0x3b0-0x3ef): the CSRs whose writes
/// change PMP rules. A cached translation was produced by implicit PTE reads that PMP gated
/// and a cache hit skips those reads, so a rule change must drop the whole cache.
pub(crate) fn is_pmp_csr(addr: CsrAddr) -> bool {
    (csr::PMPCFG0.bits()..=0x3ef).contains(&addr.bits())
}

pub(crate) const MSTATUS_SIE: u64 = 1 << 1;
pub(crate) const MSTATUS_MIE: u64 = 1 << 3;
pub(crate) const MSTATUS_SPIE: u64 = 1 << 5;
pub(crate) const MSTATUS_MPIE: u64 = 1 << 7;
pub(crate) const MSTATUS_SPP: u64 = 1 << 8;
pub(crate) const MSTATUS_MPP_MASK: u64 = 0b11 << 11;
pub(crate) const MSTATUS_MPP_U: u64 = 0;
pub(crate) const MSTATUS_MPP_S: u64 = 1 << 11;
pub(crate) const MSTATUS_MPP_MACHINE: u64 = 3 << 11;
pub(crate) const MSTATUS_FS_MASK: u64 = 0b11 << 13;
pub(crate) const MSTATUS_MPRV: u64 = 1 << 17;
pub(crate) const MSTATUS_SUM: u64 = 1 << 18;
pub(crate) const MSTATUS_MXR: u64 = 1 << 19;
pub(crate) const MSTATUS_TVM: u64 = 1 << 20;
pub(crate) const MSTATUS_TW: u64 = 1 << 21;
pub(crate) const MSTATUS_TSR: u64 = 1 << 22;
pub(crate) const MSTATUS_UXL_SHIFT: u32 = 32;
pub(crate) const MSTATUS_SXL_SHIFT: u32 = 34;
pub(crate) const MSTATUS_UXL_MASK: u64 = 0b11 << MSTATUS_UXL_SHIFT;
pub(crate) const MSTATUS_SXL_MASK: u64 = 0b11 << MSTATUS_SXL_SHIFT;
const MSTATUS_SD: u64 = 1 << 63;

/// QEMU 11.1.3 reset mstatus: SXL=UXL=2 (RV64), MPP=U, MIE/MPRV/FS=0.
pub(crate) const MSTATUS_RESET: u64 = (2u64 << MSTATUS_UXL_SHIFT) | (2u64 << MSTATUS_SXL_SHIFT);

pub(crate) const MSTATUS_WRITE_MASK: u64 = MSTATUS_SIE
    | MSTATUS_MIE
    | MSTATUS_SPIE
    | MSTATUS_MPIE
    | MSTATUS_SPP
    | MSTATUS_MPP_MASK
    | MSTATUS_FS_MASK
    | MSTATUS_MPRV
    | MSTATUS_SUM
    | MSTATUS_MXR
    | MSTATUS_TVM
    | MSTATUS_TW
    | MSTATUS_TSR;

/// sstatus view mask (SIE/SPIE/SPP/FS/SUM/MXR/UXL; SD is derived on read).
pub(crate) const SSTATUS_READ_MASK: u64 = MSTATUS_SIE
    | MSTATUS_SPIE
    | MSTATUS_SPP
    | MSTATUS_FS_MASK
    | MSTATUS_SUM
    | MSTATUS_MXR
    | MSTATUS_UXL_MASK;

const MCOUNTINHIBIT_MASK: u64 = 0b101; // CY + IR
const MCOUNTINHIBIT_MASK_X1: u64 = 0x7fffd; // CY + IR + HPM3..18
pub(crate) const MCOUNTEREN_MASK: u64 = 0x7; // CY | TM | IR (Zicntr/Zihpm off in oracle)
pub(crate) const MCOUNTEREN_MASK_X1: u64 = 0x7ffff; // CY | TM | IR | HPM3..18
/// Zihpm mhpmevent write mask: ~MHPMEVENT_FILTER_MASK | MINH | UINH | SINH
/// (QEMU probe: write ~0 -> 0xf3ff_ffff_ffff_ffff).
pub(crate) const MHPMEVENT_WRITE_MASK: u64 = 0xf3ff_ffff_ffff_ffff;

/// Frozen QEMU 11.1.3 `medeleg` write mask (probe: write ~0 -> 0xf4b7ff). Bits for causes
/// C4 never generates (H/VS/guest, SW check) are storage-only; C4 generates synchronous
/// causes 0..9, 12, 13, 15 and delegates only when mode <= S.
pub(crate) const MEDELEG_MASK: u64 = 0x0000_0000_00f4_b7ff;

/// Frozen QEMU 11.1.3 interrupt CSR masks (probe: mideleg ~0 -> 0x666, mie ~0 ->
/// 0xffff_ffff_ffff_0aaa, mip ~0 -> 0x6e6 with MTIP high, menvcfg ~0 -> 0xf1).
pub(crate) const MIDELEG_MASK: u64 = 0x666;
pub(crate) const MIE_WRITE_MASK: u64 = 0xffff_ffff_ffff_0aaa;
const MIP_SW_MASK: u64 = 0x666;
const S_INTERRUPT_MASK: u64 = (1 << 1) | (1 << 5) | (1 << 9);
const MENVCFG_MASK: u64 = 0xf1;
pub(crate) const MENVCFG_ADUE: u64 = 1 << 61;
const MENVCFG_STCE: u64 = 1 << 63;
const MIP_STIP: u64 = 1 << 5;

const SATP_MASK: u64 = u64::MAX;
pub(crate) const SATP_MODE_BARE: u64 = 0;
pub(crate) const SATP_MODE_SV39: u64 = 8;
pub(crate) const SATP_MODE_SV48: u64 = 9;
pub(crate) const SATP_MODE_SV57: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsrError {
    Unknown(CsrAddr),
    Privilege(CsrAddr),
    ReadOnly(CsrAddr),
    /// FP CSR access while mstatus.FS == Off (illegal instruction, QEMU fs() check).
    FpDisabled(CsrAddr),
    /// CSR access made illegal by TVM/TSR/TW-style privilege controls (e.g. satp with TVM).
    Illegal(CsrAddr),
}

impl fmt::Display for CsrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CsrError::Unknown(c) => write!(f, "unknown CSR 0x{:03x}", c.bits()),
            CsrError::Privilege(c) => {
                write!(f, "insufficient privilege for CSR 0x{:03x}", c.bits())
            }
            CsrError::ReadOnly(c) => write!(f, "write to read-only CSR 0x{:03x}", c.bits()),
            CsrError::FpDisabled(c) => {
                write!(f, "FP CSR 0x{:03x} accessed with mstatus.FS=0", c.bits())
            }
            CsrError::Illegal(c) => write!(f, "illegal access to CSR 0x{:03x}", c.bits()),
        }
    }
}

impl std::error::Error for CsrError {}

fn with_sd(mstatus: u64) -> u64 {
    if mstatus & MSTATUS_FS_MASK == MSTATUS_FS_MASK {
        mstatus | MSTATUS_SD
    } else {
        mstatus & !MSTATUS_SD
    }
}

impl State {
    /// QEMU `ctr` predicate for cycle/time/instret/hpmcounter3..18 (ADR 0015).
    fn check_counter_access(&self, addr: CsrAddr) -> Result<(), CsrError> {
        let bits = addr.bits();
        if !(csr::CYCLE.bits()..=0xc12).contains(&bits) {
            return Ok(());
        }
        let index = bits - csr::CYCLE.bits();
        if self.mode < Privilege::Machine && (self.mcounteren >> index) & 1 == 0 {
            return Err(CsrError::Illegal(addr));
        }
        if self.mode == Privilege::User && (self.scounteren >> index) & 1 == 0 {
            return Err(CsrError::Illegal(addr));
        }
        Ok(())
    }

    /// QEMU `sstc` predicate for stimecmp: M allowed, S requires mcounteren.TM and
    /// menvcfg.STCE, lower modes fail the metadata privilege check.
    fn check_stimecmp_access(&self, addr: CsrAddr) -> Result<(), CsrError> {
        if addr != csr::STIMECMP || self.mode == Privilege::Machine {
            return Ok(());
        }
        let tm = (self.mcounteren >> 1) & 1 != 0;
        let stce = self.menvcfg & MENVCFG_STCE != 0;
        if !(tm && stce) {
            return Err(CsrError::Illegal(addr));
        }
        Ok(())
    }

    /// Read a CSR with privilege/read-only/TVM legality from isa metadata.
    pub fn csr_read(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
        if self.mode < spec.min_priv {
            return Err(CsrError::Privilege(addr));
        }
        if matches!(addr, csr::FFLAGS | csr::FRM | csr::FCSR) && !self.fp_enabled() {
            return Err(CsrError::FpDisabled(addr));
        }
        // TVM: S-mode accesses to satp are illegal; M-mode is allowed.
        if addr == csr::SATP
            && self.mode == Privilege::Supervisor
            && self.mstatus & MSTATUS_TVM != 0
        {
            return Err(CsrError::Illegal(addr));
        }
        self.check_counter_access(addr)?;
        self.check_stimecmp_access(addr)?;
        self.read_csr_value(addr)
    }

    /// Debugger read of an implemented CSR: bypasses privilege, FP-enable, TVM and
    /// counter/Sstc predicates (the debugger acts for the whole machine), but still rejects
    /// unknown CSRs and honors read masks and derived SD. Never mutates state.
    pub fn debug_csr_read(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
        self.read_csr_value(addr)
    }

    fn read_csr_value(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        let value = match addr {
            csr::MSTATUS => with_sd(self.mstatus),
            csr::SSTATUS => {
                let mut v = self.mstatus & SSTATUS_READ_MASK;
                if self.mstatus & MSTATUS_FS_MASK == MSTATUS_FS_MASK {
                    v |= MSTATUS_SD;
                }
                v
            }
            csr::MISA => self.misa,
            csr::MEDELEG => self.medeleg,
            csr::MIDELEG => self.mideleg,
            csr::MIE => self.mie,
            csr::MIP => self.mip_value(),
            csr::MENVCFG => self.menvcfg,
            csr::MCOUNTEREN => self.mcounteren,
            csr::MTVEC => self.mtvec,
            csr::MEPC => self.mepc,
            csr::MCAUSE => self.mcause,
            csr::MTVAL => self.mtval,
            csr::MSCRATCH => self.mscratch,
            csr::MCOUNTINHIBIT => self.mcountinhibit,
            csr::SIE => self.mie & self.mideleg,
            csr::SIP => self.mip_value() & self.mideleg,
            csr::STVEC => self.stvec,
            csr::SCOUNTEREN => self.scounteren,
            csr::SSCRATCH => self.sscratch,
            csr::SEPC => self.sepc,
            csr::SCAUSE => self.scause,
            csr::STVAL => self.stval,
            csr::SATP => self.satp,
            csr::PMPCFG0 => self.pmp.cfg_read(0),
            csr::PMPCFG2 => self.pmp.cfg_read(8),
            a if (0x3b0..=0x3bf).contains(&a.bits()) => {
                self.pmp.addr_read((a.bits() - 0x3b0) as usize)
            }
            csr::MCYCLE => self.cycle,
            csr::MINSTRET => self.instret,
            csr::CYCLE => self.cycle,
            csr::TIME => self.time,
            csr::INSTRET => self.instret,
            csr::STIMECMP => self.stimecmp,
            a if (csr::HPMCOUNTER3.bits()..=0xc12).contains(&a.bits()) => {
                self.mhpmcounter[(a.bits() - csr::HPMCOUNTER3.bits()) as usize]
            }
            a if (csr::MHPMCOUNTER3.bits()..=0xb12).contains(&a.bits()) => {
                self.mhpmcounter[(a.bits() - csr::MHPMCOUNTER3.bits()) as usize]
            }
            a if (csr::MHPMEVENT3.bits()..=0x33f).contains(&a.bits()) => {
                self.mhpmevent[(a.bits() - csr::MHPMEVENT3.bits()) as usize]
            }
            csr::MHARTID => u64::from(self.hartid),
            csr::MVENDORID | csr::MARCHID | csr::MIMPID => 0,
            csr::FFLAGS => u64::from(self.fcsr & 0x1f),
            csr::FRM => u64::from((self.fcsr >> 5) & 0x7),
            csr::FCSR => u64::from(self.fcsr & 0xff),
            _ => return Err(CsrError::Unknown(addr)),
        };
        Ok(value)
    }

    /// Write a CSR with privilege/read-only/WARL rules.
    pub fn csr_write(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
        if self.mode < spec.min_priv {
            return Err(CsrError::Privilege(addr));
        }
        if spec.read_only {
            return Err(CsrError::ReadOnly(addr));
        }
        if matches!(addr, csr::FFLAGS | csr::FRM | csr::FCSR) && !self.fp_enabled() {
            return Err(CsrError::FpDisabled(addr));
        }
        if addr == csr::SATP
            && self.mode == Privilege::Supervisor
            && self.mstatus & MSTATUS_TVM != 0
        {
            return Err(CsrError::Illegal(addr));
        }
        self.check_counter_access(addr)?;
        self.check_stimecmp_access(addr)?;
        self.write_csr_value(addr, value)
    }

    /// Debugger write of an implemented CSR: bypasses privilege, FP-enable, TVM and
    /// counter/Sstc predicates (debugger register writes set FP CSRs even with FS=Off,
    /// matching the debug spec), while keeping read-only and WARL rules. FP CSR writes still
    /// mark FS Dirty.
    pub fn debug_csr_write(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
        if spec.read_only {
            return Err(CsrError::ReadOnly(addr));
        }
        self.write_csr_value(addr, value)
    }

    fn write_csr_value(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        match addr {
            csr::MSTATUS => self.write_mstatus_value(value),
            csr::SSTATUS => {
                // sstatus writes only the sstatus-visible mask; SXL/MPP/MIE/... untouched.
                let old = self.mstatus;
                let mut mask = SSTATUS_READ_MASK;
                // UXL: QEMU includes UXL only when the written value has a non-zero field;
                // otherwise the old UXL is preserved.
                if value & MSTATUS_UXL_MASK == 0 {
                    mask &= !MSTATUS_UXL_MASK;
                }
                let new = (old & !mask) | (value & mask);
                self.write_mstatus_value(new);
            }
            csr::MISA => { /* WARL: exposed ISA fixed for this slice; write ignored */ }
            csr::MEDELEG => self.medeleg = value & MEDELEG_MASK,
            csr::MIDELEG => self.mideleg = value & MIDELEG_MASK,
            csr::MIE => self.mie = value & MIE_WRITE_MASK,
            csr::MIP => self.write_mip(value),
            csr::MENVCFG => {
                let mut mask = MENVCFG_MASK;
                if self.profile.contains(Extension::Sstc) {
                    mask |= MENVCFG_STCE;
                }
                if self.profile.contains(Extension::Svadu) {
                    mask |= MENVCFG_ADUE;
                }
                let old_stce = self.menvcfg & MENVCFG_STCE != 0;
                let new = value & mask;
                let new_stce = new & MENVCFG_STCE != 0;
                if self.profile.contains(Extension::Sstc) {
                    if old_stce && !new_stce {
                        // QEMU riscv_timer_stce_changed(disable): clear STIP.
                        self.mip_sw &= !MIP_STIP;
                    } else if !old_stce && new_stce {
                        // QEMU riscv_timer_stce_changed(enable): STIP follows timecmp,
                        // never a stale software STIP.
                        self.mip_sw &= !MIP_STIP;
                    }
                }
                self.menvcfg = new;
            }
            csr::MCOUNTEREN => {
                let mask = if self.profile.contains(Extension::Zihpm) {
                    MCOUNTEREN_MASK_X1
                } else {
                    MCOUNTEREN_MASK
                };
                self.mcounteren = value & mask;
            }
            csr::SCOUNTEREN => {
                let mask = if self.profile.contains(Extension::Zihpm) {
                    MCOUNTEREN_MASK_X1
                } else {
                    MCOUNTEREN_MASK
                };
                self.scounteren = value & mask;
            }
            csr::MTVEC => {
                if (value & 0b11) < 2 {
                    self.mtvec = value;
                }
            }
            csr::STVEC => {
                if (value & 0b11) < 2 {
                    self.stvec = value;
                }
            }
            csr::MEPC => self.mepc = value & self.epc_mask,
            csr::SEPC => self.sepc = value & self.epc_mask,
            csr::MCAUSE => self.mcause = value,
            csr::SCAUSE => self.scause = value,
            csr::MTVAL => self.mtval = value,
            csr::STVAL => self.stval = value,
            csr::MSCRATCH => self.mscratch = value,
            csr::SSCRATCH => self.sscratch = value,
            csr::SATP => {
                // WARL: accept Bare/Sv39/Sv48/Sv57 (C5-BOOT adds Sv57, matching QEMU);
                // reserved modes keep the old value.
                let mode = (value >> 60) & 0xf;
                if matches!(
                    mode,
                    SATP_MODE_BARE | SATP_MODE_SV39 | SATP_MODE_SV48 | SATP_MODE_SV57
                ) {
                    self.satp = value & SATP_MASK;
                }
            }
            csr::SIE => {
                // S-mode interrupt-enable alias: only bits delegated by mideleg are visible.
                let mask = self.mideleg & MIE_WRITE_MASK;
                self.mie = (self.mie & !mask) | (value & mask);
            }
            csr::SIP => {
                // QEMU sip writable mask: delegated SSIP only (STIP/SEIP are read-only here;
                // SEIP software can be written through mip).
                let mask = self.mideleg & (1 << 1);
                self.mip_sw = (self.mip_sw & !mask) | (value & mask);
            }
            csr::MCOUNTINHIBIT => {
                let mask = if self.profile.contains(Extension::Zihpm) {
                    MCOUNTINHIBIT_MASK_X1
                } else {
                    MCOUNTINHIBIT_MASK
                };
                self.mcountinhibit = value & mask;
            }
            csr::MCYCLE => self.cycle = value,
            csr::MINSTRET => self.instret = value,
            csr::STIMECMP => self.stimecmp = value,
            a if (csr::MHPMCOUNTER3.bits()..=0xb12).contains(&a.bits()) => {
                let index = (a.bits() - csr::MHPMCOUNTER3.bits()) as usize;
                self.mhpmcounter[index] = value;
            }
            a if (csr::MHPMEVENT3.bits()..=0x33f).contains(&a.bits()) => {
                let index = (a.bits() - csr::MHPMEVENT3.bits()) as usize;
                self.mhpmevent[index] = value & MHPMEVENT_WRITE_MASK;
            }
            csr::PMPCFG0 => self.pmp.cfg_write(0, value),
            csr::PMPCFG2 => self.pmp.cfg_write(8, value),
            a if (0x3b0..=0x3bf).contains(&a.bits()) => {
                self.pmp.addr_write((a.bits() - 0x3b0) as usize, value)
            }
            csr::FFLAGS => {
                self.fcsr = (self.fcsr & !0x1f) | (value as u32 & 0x1f);
                self.mstatus |= MSTATUS_FS_MASK; // FS becomes Dirty
            }
            csr::FRM => {
                self.fcsr = (self.fcsr & !0xe0) | (((value as u32) & 0x7) << 5);
                self.mstatus |= MSTATUS_FS_MASK;
            }
            csr::FCSR => {
                self.fcsr = (value as u32) & 0xff;
                self.mstatus |= MSTATUS_FS_MASK;
            }
            _ => return Err(CsrError::Unknown(addr)),
        }
        Ok(())
    }

    /// Legalize and write mstatus (shared by mstatus and sstatus writes). Matches QEMU's
    /// write mask: MPP is WARL over {U,S,M}; SXL/UXL are legalized to 2 (RV64) when written
    /// non-zero; SD is derived on read and never stored; FS=3 sets SD on reads.
    fn write_mstatus_value(&mut self, value: u64) {
        let old = self.mstatus;
        let mut val = value;
        // MPP: reserved encoding 2 preserves the old value (QEMU legalize_mpp).
        let mpp = (val >> 11) & 0b11;
        if mpp == 2 {
            val = (val & !MSTATUS_MPP_MASK) | (old & MSTATUS_MPP_MASK);
        }
        let mut mask = MSTATUS_WRITE_MASK;
        // SXL/UXL: QEMU includes the field in the write mask only when written non-zero.
        if val & MSTATUS_UXL_MASK != 0 {
            mask |= MSTATUS_UXL_MASK;
            val = (val & !MSTATUS_UXL_MASK) | (2u64 << MSTATUS_UXL_SHIFT);
        }
        if val & MSTATUS_SXL_MASK != 0 {
            mask |= MSTATUS_SXL_MASK;
            val = (val & !MSTATUS_SXL_MASK) | (2u64 << MSTATUS_SXL_SHIFT);
        }
        let mut new = (old & !mask) | (val & mask);
        new &= !MSTATUS_SD;
        self.mstatus = new;
    }

    /// Current mip value: writable software bits OR platform hardware lines, plus the
    /// Sstc STIP level (STCE=1 and time >= stimecmp).
    pub(crate) fn mip_value(&self) -> u64 {
        let mut v = (self.mip_sw & MIP_SW_MASK) | self.mip_hw;
        if self.profile.contains(Extension::Sstc)
            && self.menvcfg & MENVCFG_STCE != 0
            && self.time >= self.stimecmp
        {
            v |= MIP_STIP;
        }
        v
    }

    /// Sample platform interrupt lines at a step boundary (ACLINT/PLIC).
    pub(crate) fn sync_irq_lines(&mut self, lines: IrqLines) {
        self.mip_hw = lines.mip_bits();
    }

    fn write_mip(&mut self, value: u64) {
        let mut mask = MIP_SW_MASK;
        if self.profile.contains(Extension::Sstc)
            && self.mode == Privilege::Machine
            && self.menvcfg & MENVCFG_STCE != 0
        {
            // QEMU write_mip: with Sstc and STCE=1, M-mode cannot write STIP.
            mask &= !MIP_STIP;
        }
        self.mip_sw = (self.mip_sw & !MIP_SW_MASK) | (value & mask);
    }

    /// Pick the enabled pending interrupt for the current mode, or None.
    ///
    /// QEMU 11.1.3 with the frozen profile (H off, AIA off) chooses interrupts in two
    /// groups: all non-delegated (M-level) pending bits first, lowest cause first, then all
    /// delegated (S-level) pending bits, lowest cause first. It does not use the privileged
    /// spec's MEI > MSI > MTI > SEI > SSI > STI order, and it does not interleave the groups.
    /// Probes: S-mode with mideleg=0x222, SIE=1, delegated SSIP(1)+M-level MSIP(3) -> MSI(3)
    /// first; delegated SEIP(9)+M-level MEIP(11) -> MEI(11) first; within a group the lowest
    /// cause wins (e.g. undelegated STIP+MTIP -> STIP(5), SSIP+MSIP -> SSIP(1)).
    ///
    /// Only bits 1/5/9 can be delegated (mideleg mask 0x666). A delegated bit is an S-level
    /// interrupt: enabled below S or in S with sstatus.SIE=1, and never taken in M. An
    /// undelegated bit (including S-capable bits 1/5/9 when mideleg is clear) is an M-level
    /// interrupt: enabled below M or in M with mstatus.MIE=1, including while in S/U.
    pub(crate) fn pending_interrupt(&self) -> Option<u64> {
        let pending = self.mip_value() & self.mie;
        let m_enabled = self.mode < Privilege::Machine
            || (self.mode == Privilege::Machine && self.mstatus & MSTATUS_MIE != 0);
        let s_enabled = self.mode < Privilege::Supervisor
            || (self.mode == Privilege::Supervisor && self.mstatus & MSTATUS_SIE != 0);
        if m_enabled {
            let m = pending & !self.mideleg;
            for code in [1u64, 3, 5, 7, 9, 11] {
                if m & (1 << code) != 0 {
                    return Some(code);
                }
            }
        }
        if s_enabled {
            let s = pending & self.mideleg & S_INTERRUPT_MASK;
            for code in [1u64, 5, 9] {
                if s & (1 << code) != 0 {
                    return Some(code);
                }
            }
        }
        None
    }

    /// Enter an asynchronous trap for interrupt cause code (without the interrupt bit).
    /// S-level delegated interrupts target S; M-level interrupts target M. The target PC
    /// honours direct/vectored mode (vectored interrupt target = BASE + 4*code).
    pub(crate) fn enter_interrupt(&mut self, code: u64) -> Privilege {
        let cause = (1u64 << 63) | code;
        let to_s = code < 64 && (self.mideleg >> code) & 1 != 0;
        if to_s {
            let old = self.mstatus;
            let old_sie = old & MSTATUS_SIE != 0;
            let mut new = old & !(MSTATUS_SIE | MSTATUS_SPIE | MSTATUS_SPP);
            if old_sie {
                new |= MSTATUS_SPIE;
            }
            if self.mode == Privilege::Supervisor {
                new |= MSTATUS_SPP;
            }
            self.mstatus = new;
            self.sepc = self.pc & self.epc_mask;
            self.scause = cause;
            self.stval = 0;
            self.mode = Privilege::Supervisor;
            self.pc = trap_vector(self.stvec, code, true);
            Privilege::Supervisor
        } else {
            let old = self.mstatus;
            let old_mie = old & MSTATUS_MIE != 0;
            let mut new = old & !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP_MASK);
            if old_mie {
                new |= MSTATUS_MPIE;
            }
            new |= match self.mode {
                Privilege::User => MSTATUS_MPP_U,
                Privilege::Supervisor => MSTATUS_MPP_S,
                Privilege::Machine => MSTATUS_MPP_MACHINE,
            };
            self.mstatus = new;
            self.mepc = self.pc & self.epc_mask;
            self.mcause = cause;
            self.mtval = 0;
            self.mode = Privilege::Machine;
            self.pc = trap_vector(self.mtvec, code, true);
            Privilege::Machine
        }
    }

    /// Enter a synchronous trap; delegate to S when mode <= S and medeleg[cause] is set.
    /// Returns the target privilege (Supervisor or Machine).
    pub(crate) fn enter_trap(&mut self, cause: u64, tval: u64, epc: u64) -> Privilege {
        let delegated =
            self.mode <= Privilege::Supervisor && cause < 64 && ((self.medeleg >> cause) & 1) != 0;
        if delegated {
            let old = self.mstatus;
            let old_sie = old & MSTATUS_SIE != 0;
            let mut new = old & !(MSTATUS_SIE | MSTATUS_SPIE | MSTATUS_SPP);
            if old_sie {
                new |= MSTATUS_SPIE;
            }
            if self.mode == Privilege::Supervisor {
                new |= MSTATUS_SPP;
            }
            self.mstatus = new;
            self.sepc = epc & self.epc_mask;
            self.scause = cause;
            self.stval = tval;
            self.mode = Privilege::Supervisor;
            self.pc = self.stvec & !0b11;
            Privilege::Supervisor
        } else {
            let old = self.mstatus;
            let old_mie = old & MSTATUS_MIE != 0;
            let mut new = old & !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP_MASK);
            if old_mie {
                new |= MSTATUS_MPIE;
            }
            new |= match self.mode {
                Privilege::User => MSTATUS_MPP_U,
                Privilege::Supervisor => MSTATUS_MPP_S,
                Privilege::Machine => MSTATUS_MPP_MACHINE,
            };
            self.mstatus = new;
            self.mepc = epc & self.epc_mask;
            self.mcause = cause;
            self.mtval = tval;
            self.mode = Privilege::Machine;
            self.pc = self.mtvec & !0b11;
            Privilege::Machine
        }
    }

    /// Force an M-mode trap (test helper / M-mode-only diagnostics).
    #[cfg(test)]
    pub(crate) fn enter_m_trap(&mut self, cause: u64, tval: u64, epc: u64) {
        let saved = self.medeleg;
        self.medeleg = 0;
        let _ = self.enter_trap(cause, tval, epc);
        self.medeleg = saved;
    }

    /// Return from an M-mode trap (mret): legal only in M; restore MIE/MPIE/MPP, clear MPRV
    /// when returning to a less-privileged mode, set MPP=U (least-privileged supported).
    pub(crate) fn leave_m_trap(&mut self) -> u64 {
        let mepc = self.mepc;
        let old = self.mstatus;
        let target = (old & MSTATUS_MPP_MASK) >> 11;
        let target = Privilege::from_bits(target as u8).unwrap_or(Privilege::Machine);
        let mpie = old & MSTATUS_MPIE != 0;
        let mut new = old & !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP_MASK | MSTATUS_MPRV);
        if mpie {
            new |= MSTATUS_MIE;
        }
        new |= MSTATUS_MPIE | MSTATUS_MPP_U;
        if target == Privilege::Machine {
            // MPRV is preserved only when returning to M; target M means MPP was M.
            new |= old & MSTATUS_MPRV;
        }
        self.mstatus = new;
        self.mode = target;
        mepc
    }

    /// Return from an S-mode trap (sret): legal in S (and M as QEMU allows); TSR is checked
    /// in execute. Restores SIE/SPIE/SPP, clears MPRV, sets SPP=U.
    pub(crate) fn leave_s_trap(&mut self) -> u64 {
        let sepc = self.sepc;
        let old = self.mstatus;
        let target = if old & MSTATUS_SPP != 0 {
            Privilege::Supervisor
        } else {
            Privilege::User
        };
        let spie = old & MSTATUS_SPIE != 0;
        let mut new = old & !(MSTATUS_SIE | MSTATUS_SPIE | MSTATUS_SPP | MSTATUS_MPRV);
        if spie {
            new |= MSTATUS_SIE;
        }
        new |= MSTATUS_SPIE;
        self.mstatus = new;
        self.mode = target;
        sepc
    }
}

/// Direct/vectored trap target: exceptions always use BASE; interrupts use BASE + 4*code
/// when tvec.MODE=1.
fn trap_vector(tvec: u64, code: u64, interrupt: bool) -> u64 {
    if interrupt && (tvec & 0b11) == 1 {
        (tvec & !0b11).wrapping_add(4 * code)
    } else {
        tvec & !0b11
    }
}

/// True when an instruction is a legal WFI in the given privilege mode/TW state.
pub(crate) fn wfi_legal(mode: Privilege, mstatus: u64) -> bool {
    match mode {
        Privilege::Machine => true,
        Privilege::Supervisor => mstatus & MSTATUS_TW == 0,
        // QEMU with RVS: U-mode WFI is illegal regardless of TW.
        Privilege::User => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trap::TrapCause;
    use isa::Profile;

    fn state() -> State {
        State::new(0x8000_0000, Profile::rv64im_zicsr_zifencei())
    }

    #[test]
    fn unknown_csr_is_illegal() {
        let s = state();
        assert_eq!(
            s.csr_read(CsrAddr(0x7ff)),
            Err(CsrError::Unknown(CsrAddr(0x7ff)))
        );
    }

    #[test]
    fn readonly_csr_rejects_write() {
        let mut s = state();
        assert_eq!(
            s.csr_write(csr::MHARTID, 1),
            Err(CsrError::ReadOnly(csr::MHARTID))
        );
        assert_eq!(s.csr_write(csr::MCYCLE, 1), Ok(()));
        let old = s.csr_read(csr::MISA).unwrap();
        s.csr_write(csr::MISA, !0).unwrap();
        assert_eq!(s.csr_read(csr::MISA).unwrap(), old);
    }

    #[test]
    fn privilege_is_enforced() {
        let mut s = state();
        s.csr_write(csr::MSCRATCH, 7).unwrap();
        assert_eq!(s.csr_read(csr::MCYCLE).unwrap(), 0);
        s.mode = Privilege::Supervisor;
        assert_eq!(
            s.csr_read(csr::MSCRATCH),
            Err(CsrError::Privilege(csr::MSCRATCH))
        );
        assert_eq!(
            s.csr_write(csr::MSCRATCH, 9),
            Err(CsrError::Privilege(csr::MSCRATCH))
        );
        assert!(s.csr_read(csr::SSTATUS).is_ok());
        assert_eq!(
            s.csr_read(csr::MSTATUS),
            Err(CsrError::Privilege(csr::MSTATUS))
        );
        s.mode = Privilege::User;
        assert_eq!(
            s.csr_read(csr::SSTATUS),
            Err(CsrError::Privilege(csr::SSTATUS))
        );
    }

    #[test]
    fn debug_csr_access_bypasses_privilege_and_fp_gating() {
        let mut s = state();
        s.mode = Privilege::User;
        assert!(s.debug_csr_read(csr::MSTATUS).is_ok());
        assert!(s.debug_csr_read(csr::MHARTID).is_ok());
        // Debugger writes bypass privilege but keep read-only and WARL rules.
        s.debug_csr_write(csr::MSTATUS, (3 << 11) | (1 << 13))
            .unwrap();
        assert_eq!((s.debug_csr_read(csr::MSTATUS).unwrap() >> 11) & 0b11, 3);
        assert_eq!(
            s.debug_csr_write(csr::MHARTID, 1),
            Err(CsrError::ReadOnly(csr::MHARTID))
        );
        // FP CSRs are writable by the debugger even with FS=Off, and mark FS Dirty.
        let mut t = state();
        assert_eq!(
            t.csr_write(csr::FFLAGS, 1),
            Err(CsrError::FpDisabled(csr::FFLAGS))
        );
        t.debug_csr_write(csr::FFLAGS, 0x1f).unwrap();
        assert_eq!(t.debug_csr_read(csr::FFLAGS).unwrap(), 0x1f);
        assert!(t.fp_enabled());
        // Unknown CSRs stay rejected for the debugger too.
        assert_eq!(
            t.debug_csr_read(CsrAddr(0x7ff)),
            Err(CsrError::Unknown(CsrAddr(0x7ff)))
        );
        assert_eq!(
            t.debug_csr_write(CsrAddr(0x7ff), 0),
            Err(CsrError::Unknown(CsrAddr(0x7ff)))
        );
    }

    #[test]
    fn trap_info_follows_current_privilege() {
        let mut s = state();
        s.mcause = 2;
        s.mepc = 0x8000_0000;
        s.mtval = 0xdead;
        let m = s.trap_info();
        assert_eq!(
            (m.cause, m.epc, m.tval, m.delegated),
            (2, 0x8000_0000, 0xdead, false)
        );
        s.mode = Privilege::Supervisor;
        s.scause = 13;
        s.sepc = 0x8000_1000;
        s.stval = 0x4000;
        let st = s.trap_info();
        assert_eq!(
            (st.cause, st.epc, st.tval, st.delegated),
            (13, 0x8000_1000, 0x4000, true)
        );
    }

    #[test]
    fn mcountinhibit_controls_counters() {
        let mut s = state();
        s.tick(true);
        assert_eq!(s.csr_read(csr::MCYCLE).unwrap(), 1);
        assert_eq!(s.csr_read(csr::MINSTRET).unwrap(), 1);
        s.csr_write(csr::MCOUNTINHIBIT, 0b101).unwrap();
        s.tick(true);
        assert_eq!(s.csr_read(csr::MCYCLE).unwrap(), 1);
        assert_eq!(s.csr_read(csr::MINSTRET).unwrap(), 1);
        s.csr_write(csr::MCOUNTINHIBIT, 0).unwrap();
        s.tick(false);
        assert_eq!(s.csr_read(csr::MCYCLE).unwrap(), 2);
        assert_eq!(s.csr_read(csr::MINSTRET).unwrap(), 1);
    }

    #[test]
    fn mtvec_and_mepc_warl() {
        let mut s = state();
        s.csr_write(csr::MTVEC, 0x8000_1001).unwrap();
        assert_eq!(s.csr_read(csr::MTVEC).unwrap(), 0x8000_1001);
        s.csr_write(csr::MTVEC, 0x8000_1003).unwrap();
        assert_eq!(s.csr_read(csr::MTVEC).unwrap(), 0x8000_1001);
        s.csr_write(csr::MEPC, 0x8000_1003).unwrap();
        assert_eq!(s.csr_read(csr::MEPC).unwrap(), 0x8000_1000);
        s.csr_write(csr::STVEC, 0x8000_2001).unwrap();
        assert_eq!(s.csr_read(csr::STVEC).unwrap(), 0x8000_2001);
        s.csr_write(csr::STVEC, 0x8000_2003).unwrap();
        assert_eq!(s.csr_read(csr::STVEC).unwrap(), 0x8000_2001);
    }

    #[test]
    fn mstatus_reset_and_write_mask_match_qemu_oracle() {
        let mut s = state();
        assert_eq!(s.csr_read(csr::MSTATUS).unwrap(), MSTATUS_RESET);
        s.csr_write(csr::MSTATUS, !0).unwrap();
        assert_eq!(s.csr_read(csr::MSTATUS).unwrap(), 0x8000_000a_007e_79aa);
        assert_eq!(s.csr_read(csr::SSTATUS).unwrap(), 0x8000_0002_000c_6122);
        // Reserved MPP=2 keeps the old MPP; 0/1/3 are accepted.
        s.csr_write(csr::MSTATUS, 2 << 11).unwrap();
        assert_eq!(
            s.csr_read(csr::MSTATUS).unwrap() & MSTATUS_MPP_MASK,
            3 << 11
        );
        s.csr_write(csr::MSTATUS, 1 << 11).unwrap();
        assert_eq!(
            s.csr_read(csr::MSTATUS).unwrap() & MSTATUS_MPP_MASK,
            1 << 11
        );
        s.csr_write(csr::MSTATUS, 0).unwrap();
        assert_eq!(s.csr_read(csr::MSTATUS).unwrap() & MSTATUS_MPP_MASK, 0);
        assert_eq!(s.csr_read(csr::MSTATUS).unwrap() & MSTATUS_FS_MASK, 0);
    }

    #[test]
    fn sstatus_view_and_write() {
        let mut s = state();
        s.csr_write(csr::SSTATUS, 0x000c_6122).unwrap();
        let m = s.csr_read(csr::MSTATUS).unwrap();
        assert_ne!(m & MSTATUS_SIE, 0);
        assert_ne!(m & MSTATUS_SPIE, 0);
        assert_ne!(m & MSTATUS_SPP, 0);
        assert_ne!(m & MSTATUS_SUM, 0);
        assert_ne!(m & MSTATUS_MXR, 0);
        // sstatus writes do not touch M-mode-only fields.
        assert_eq!(m & MSTATUS_MPP_MASK, 0);
        s.csr_write(csr::MSTATUS, MSTATUS_MPRV | (3 << 11)).unwrap();
        s.csr_write(csr::SSTATUS, 0).unwrap();
        let m = s.csr_read(csr::MSTATUS).unwrap();
        assert_ne!(m & MSTATUS_MPRV, 0);
        assert_eq!(m & MSTATUS_MPP_MASK, 3 << 11);
    }

    #[test]
    fn medeleg_and_counteren_masks_match_qemu_oracle() {
        let mut s = state();
        s.csr_write(csr::MEDELEG, !0).unwrap();
        assert_eq!(s.csr_read(csr::MEDELEG).unwrap(), MEDELEG_MASK);
        s.csr_write(csr::MCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::MCOUNTEREN).unwrap(), 0x7);
        s.mode = Privilege::Supervisor;
        s.csr_write(csr::SCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::SCOUNTEREN).unwrap(), 0x7);
        assert_eq!(s.csr_read(csr::SIE).unwrap(), 0);
        assert_eq!(s.csr_read(csr::SIP).unwrap(), 0);
        s.csr_write(csr::SIE, !0).unwrap();
        assert_eq!(s.csr_read(csr::SIE).unwrap(), 0);
    }

    #[test]
    fn satp_warl_accepts_bare_sv39_sv48_sv57() {
        let mut s = state();
        // C5-BOOT WARL: mode 0 (Bare), 8 (Sv39), 9 (Sv48), 10 (Sv57); reserved modes are
        // rejected and an ignored write leaves the previous value.
        let old = (8u64 << 60) | 0x4321;
        s.csr_write(csr::SATP, old).unwrap();
        assert_eq!(s.csr_read(csr::SATP).unwrap(), old);
        for mode in [1u64, 2, 7, 11, 15] {
            s.csr_write(csr::SATP, (mode << 60) | 0x1111).unwrap();
            assert_eq!(
                s.csr_read(csr::SATP).unwrap(),
                old,
                "mode {mode} must be ignored"
            );
        }
        s.csr_write(csr::SATP, (9u64 << 60) | 0x2222).unwrap();
        assert_eq!(s.csr_read(csr::SATP).unwrap(), (9u64 << 60) | 0x2222);
        s.csr_write(csr::SATP, (10u64 << 60) | 0x3333).unwrap();
        assert_eq!(s.csr_read(csr::SATP).unwrap(), (10u64 << 60) | 0x3333);
        s.csr_write(csr::SATP, 0).unwrap();
        assert_eq!(s.csr_read(csr::SATP).unwrap(), 0);
    }

    #[test]
    fn satp_warl_and_tvm() {
        let mut s = state();
        s.csr_write(csr::SATP, !0).unwrap(); // Sv15 invalid: keep old
        assert_eq!(s.csr_read(csr::SATP).unwrap(), 0);
        for (mode, expect) in [(8u64, 8u64), (9, 9), (10, 10), (0, 0)] {
            s.csr_write(csr::SATP, (mode << 60) | 0x12345).unwrap();
            assert_eq!(s.csr_read(csr::SATP).unwrap() >> 60, expect);
        }
        s.csr_write(csr::MSTATUS, MSTATUS_TVM).unwrap();
        s.mode = Privilege::Supervisor;
        assert_eq!(s.csr_read(csr::SATP), Err(CsrError::Illegal(csr::SATP)));
        assert_eq!(s.csr_write(csr::SATP, 0), Err(CsrError::Illegal(csr::SATP)));
        s.mode = Privilege::Machine;
        assert!(s.csr_read(csr::SATP).is_ok());
    }

    #[test]
    fn pmp_csrs_follow_oracle_geometry() {
        let mut s = state();
        s.csr_write(csr::PMPCFG0, !0).unwrap();
        assert_eq!(s.csr_read(csr::PMPCFG0).unwrap(), 0x9f9f_9f9f_9f9f_9f9f);
        s.csr_write(csr::PMPADDR0, !0).unwrap();
        assert_eq!(s.csr_read(csr::pmpaddr(0)).unwrap(), 0);
        s.csr_write(csr::pmpaddr(15), !0).unwrap();
        assert_eq!(s.csr_read(csr::pmpaddr(15)).unwrap(), 0x003f_ffff_ffff_ffff);
    }

    #[test]
    fn trap_entry_and_mret_restore_mstatus_and_mode() {
        let mut s = state();
        s.csr_write(csr::MTVEC, 0x8000_1001).unwrap();
        s.csr_write(csr::MSTATUS, MSTATUS_MIE | MSTATUS_MPP_MACHINE)
            .unwrap();
        s.enter_m_trap(11, 0, 0x8000_0010);
        assert_eq!(s.mode, Privilege::Machine);
        assert_eq!(s.pc, 0x8000_1000);
        assert_eq!(s.csr_read(csr::MCAUSE).unwrap(), 11);
        assert_eq!(s.csr_read(csr::MEPC).unwrap(), 0x8000_0010);
        let m = s.csr_read(csr::MSTATUS).unwrap();
        assert_eq!(m & MSTATUS_MIE, 0);
        assert_ne!(m & MSTATUS_MPIE, 0);
        assert_eq!(m & MSTATUS_MPP_MASK, MSTATUS_MPP_MACHINE);
        let ret = s.leave_m_trap();
        assert_eq!(ret, 0x8000_0010);
        assert_eq!(s.mode, Privilege::Machine);
        let m = s.csr_read(csr::MSTATUS).unwrap();
        assert_ne!(m & MSTATUS_MIE, 0);
        assert_ne!(m & MSTATUS_MPIE, 0);
        assert_eq!(m & MSTATUS_MPP_MASK, MSTATUS_MPP_U);
    }

    #[test]
    fn synchronous_medeleg_delegates_to_s_and_honors_mpp_spp() {
        let mut s = state();
        s.csr_write(csr::MTVEC, 0x8000_1000).unwrap();
        s.csr_write(csr::STVEC, 0x8000_2000).unwrap();
        s.csr_write(csr::MEDELEG, 1 << TrapCause::LoadPageFault.code())
            .unwrap();
        s.mode = Privilege::Supervisor;
        s.enter_trap(TrapCause::LoadPageFault.code(), 0xdead, 0x8000_3000);
        assert_eq!(s.mode, Privilege::Supervisor);
        assert_eq!(s.pc, 0x8000_2000);
        assert_eq!(s.csr_read(csr::SCAUSE).unwrap(), 13);
        assert_eq!(s.csr_read(csr::STVAL).unwrap(), 0xdead);
        assert_eq!(s.csr_read(csr::SEPC).unwrap(), 0x8000_3000);
        assert_ne!(s.mstatus & MSTATUS_SPP, 0, "trap from S sets SPP=S");
        assert_eq!(s.mstatus & MSTATUS_SIE, 0);
        s.mode = Privilege::Machine;
        assert_eq!(s.csr_read(csr::MCAUSE).unwrap(), 0);
        s.mode = Privilege::Supervisor;
        // sret returns to SPP (S) and sets SPP=U.
        let pc = s.leave_s_trap();
        assert_eq!(pc, 0x8000_3000);
        assert_eq!(s.mode, Privilege::Supervisor);
        assert_eq!(s.mstatus & MSTATUS_SPP, 0);
        // Not-delegated cause traps to M even from S; MPP records S.
        s.mode = Privilege::Supervisor;
        s.enter_trap(TrapCause::IllegalInstruction.code(), 0x1234, 0x8000_4000);
        assert_eq!(s.mode, Privilege::Machine);
        assert_eq!(s.csr_read(csr::MCAUSE).unwrap(), 2);
        assert_eq!(
            s.csr_read(csr::MSTATUS).unwrap() & MSTATUS_MPP_MASK,
            MSTATUS_MPP_S
        );
    }

    #[test]
    fn mret_clears_mprv_only_when_leaving_m() {
        let mut s = state();
        s.csr_write(csr::MEPC, 0x8000_0010).unwrap();
        s.csr_write(csr::MSTATUS, MSTATUS_MPP_S | MSTATUS_MPRV)
            .unwrap();
        let _ = s.leave_m_trap();
        assert_eq!(s.mode, Privilege::Supervisor);
        s.mode = Privilege::Machine;
        assert_eq!(s.csr_read(csr::MSTATUS).unwrap() & MSTATUS_MPRV, 0);
        s.csr_write(csr::MSTATUS, MSTATUS_MPP_MACHINE | MSTATUS_MPRV)
            .unwrap();
        let _ = s.leave_m_trap();
        assert_eq!(s.mode, Privilege::Machine);
        assert_ne!(s.csr_read(csr::MSTATUS).unwrap() & MSTATUS_MPRV, 0);
    }

    #[test]
    fn wfi_legality_matches_qemu_rvs_behavior() {
        assert!(wfi_legal(Privilege::Machine, 0));
        assert!(wfi_legal(Privilege::Machine, MSTATUS_TW));
        assert!(wfi_legal(Privilege::Supervisor, 0));
        assert!(!wfi_legal(Privilege::Supervisor, MSTATUS_TW));
        assert!(!wfi_legal(Privilege::User, 0));
        assert!(!wfi_legal(Privilege::User, MSTATUS_TW));
    }

    #[test]
    fn interrupt_csr_masks_match_qemu_oracle() {
        let mut s = state();
        s.csr_write(csr::MIDELEG, !0).unwrap();
        assert_eq!(s.csr_read(csr::MIDELEG).unwrap(), MIDELEG_MASK);
        s.csr_write(csr::MIE, !0).unwrap();
        assert_eq!(s.csr_read(csr::MIE).unwrap(), MIE_WRITE_MASK);
        s.csr_write(csr::MENVCFG, !0).unwrap();
        assert_eq!(s.csr_read(csr::MENVCFG).unwrap(), 0xf1);
        s.csr_write(csr::MIP, !0).unwrap();
        assert_eq!(s.csr_read(csr::MIP).unwrap(), 0x666);
        s.csr_write(csr::MIP, 0).unwrap();
        assert_eq!(s.csr_read(csr::MIP).unwrap(), 0);
        // Hardware lines: MTIP is bit 7; a software write cannot set/clear it.
        s.sync_irq_lines(IrqLines {
            mtip: true,
            ..IrqLines::default()
        });
        assert_eq!(s.csr_read(csr::MIP).unwrap(), 0x80);
        s.csr_write(csr::MIP, !0).unwrap();
        assert_eq!(s.csr_read(csr::MIP).unwrap(), 0x6e6);
        s.csr_write(csr::MIP, 0).unwrap();
        assert_eq!(s.csr_read(csr::MIP).unwrap(), 0x80);
        // Only delegated S bits appear in sie/sip; sip writes only SSIP.
        s.csr_write(csr::MIDELEG, 0x222).unwrap();
        assert_eq!(s.csr_read(csr::SIE).unwrap(), 0x222);
        s.csr_write(csr::SIE, 0x888).unwrap();
        assert_eq!(s.csr_read(csr::SIE).unwrap(), 0);
        s.csr_write(csr::SIP, 0x222).unwrap();
        assert_eq!(s.csr_read(csr::SIP).unwrap(), 0x2);
        assert_eq!(s.csr_read(csr::MIP).unwrap(), 0x82);
        s.csr_write(csr::SIP, 0).unwrap();
        assert_eq!(s.csr_read(csr::MIP).unwrap(), 0x80);
    }

    #[test]
    fn machine_interrupt_priority_trap_and_vector() {
        let mut s = state();
        s.csr_write(csr::MTVEC, 0x8000_1001).unwrap(); // vectored
        s.csr_write(csr::MIE, (1 << 7) | (1 << 11)).unwrap();
        s.sync_irq_lines(IrqLines {
            mtip: true,
            meip: true,
            ..IrqLines::default()
        });
        s.csr_write(csr::MSTATUS, MSTATUS_MIE).unwrap();
        s.pc = 0x8000_0004;
        assert_eq!(s.pending_interrupt(), Some(7)); // QEMU ctz: MTI (7) before MEI (11)
        let target = s.enter_interrupt(7);
        assert_eq!(target, Privilege::Machine);
        assert_eq!(s.csr_read(csr::MCAUSE).unwrap(), (1u64 << 63) | 7);
        assert_eq!(s.csr_read(csr::MEPC).unwrap(), 0x8000_0004);
        assert_eq!(s.csr_read(csr::MTVAL).unwrap(), 0);
        assert_eq!(s.pc, 0x8000_1000 + 4 * 7);
        let ms = s.csr_read(csr::MSTATUS).unwrap();
        assert_eq!(ms & MSTATUS_MIE, 0);
        assert_ne!(ms & MSTATUS_MPIE, 0);
        assert_eq!(ms & MSTATUS_MPP_MASK, MSTATUS_MPP_MACHINE);
        // Direct mode (MODE=0) vectors all interrupts to BASE; sync traps always use BASE.
        s.csr_write(csr::MTVEC, 0x8000_2000).unwrap();
        s.pc = 0x8000_0008;
        s.enter_interrupt(11);
        assert_eq!(s.pc, 0x8000_2000);
    }

    #[test]
    fn delegated_s_interrupts_and_enable_rules() {
        let mut s = state();
        s.csr_write(csr::MIDELEG, 0x222).unwrap();
        s.csr_write(csr::MIE, 0x222).unwrap();
        s.csr_write(csr::STVEC, 0x8000_2001).unwrap(); // vectored
        s.sync_irq_lines(IrqLines {
            mtip: true,
            ..IrqLines::default()
        });
        // In M with MIE/SIE set, delegated S interrupts cannot interrupt M.
        s.mstatus = MSTATUS_MIE | MSTATUS_SIE;
        assert_eq!(s.pending_interrupt(), None);
        // In S with SIE=0, S-level interrupts are masked; M-level interrupts still enabled.
        s.mstatus = 0;
        s.mode = Privilege::Supervisor;
        s.mie = 1 << 7; // MTIE: hardware MTIP is an M-level interrupt
        assert_eq!(s.pending_interrupt(), Some(7));
        // A delegated S timer is software STIP (mip_sw bit 5), not hardware MTIP; when both
        // are pending, the M-level interrupt wins.
        s.mip_sw = 1 << 5;
        s.mie = (1 << 5) | (1 << 7);
        assert_eq!(s.pending_interrupt(), Some(7));
        s.mstatus = MSTATUS_SIE;
        assert_eq!(s.pending_interrupt(), Some(7)); // QEMU: M-level MTI group first, then S STI
        s.mie = 1 << 5; // only S-level pending
        s.sync_irq_lines(IrqLines::default());
        s.pc = 0x8000_0010;
        assert_eq!(s.pending_interrupt(), Some(5));
        let target = s.enter_interrupt(5);
        assert_eq!(target, Privilege::Supervisor);
        assert_eq!(s.csr_read(csr::SCAUSE).unwrap(), (1u64 << 63) | 5);
        assert_eq!(s.csr_read(csr::SEPC).unwrap(), 0x8000_0010);
        assert_eq!(s.csr_read(csr::STVAL).unwrap(), 0);
        assert_eq!(s.pc, 0x8000_2000 + 4 * 5);
        let ss = s.csr_read(csr::SSTATUS).unwrap();
        assert_eq!(ss & MSTATUS_SIE, 0);
        assert_ne!(ss & MSTATUS_SPIE, 0);
        assert_ne!(ss & MSTATUS_SPP, 0);
        // U mode enables S-level interrupts without SIE; M-level interrupts are also on.
        s.mode = Privilege::User;
        s.mstatus = 0;
        s.mie = 1 << 5;
        assert_eq!(s.pending_interrupt(), Some(5));
        s.mie = (1 << 5) | (1 << 9);
        s.mip_sw = (1 << 5) | (1 << 9); // STIP + software SEIP
        assert_eq!(s.pending_interrupt(), Some(5)); // QEMU ctz: STI (5) before SEI (9)
        s.mip_sw = 1 << 9; // SEI only
        assert_eq!(s.pending_interrupt(), Some(9));
    }

    #[test]
    fn undelegated_s_bits_are_m_level_and_qemu_ctz_priority() {
        // mideleg=0: SSIP/STIP/SEIP are M-level interrupts, like QEMU.
        let mut s = state();
        s.mode = Privilege::Machine;
        s.mstatus = MSTATUS_MIE;
        s.csr_write(csr::MIE, (1 << 1) | (1 << 3) | (1 << 5) | (1 << 9))
            .unwrap();
        s.mip_sw = (1 << 1) | (1 << 5); // SSIP + STIP
        s.sync_irq_lines(IrqLines {
            seip: true,
            ..IrqLines::default()
        });
        // QEMU ctz: 1 (SSIP) beats 3/5/9; all are M-level because mideleg=0.
        assert_eq!(s.pending_interrupt(), Some(1));
        assert_eq!(s.enter_interrupt(1), Privilege::Machine);
        assert_eq!(s.csr_read(csr::MCAUSE).unwrap(), (1u64 << 63) | 1);
        // STIP vs MTIP with both enabled and undelegated: QEMU picks STIP (5).
        let mut s = state();
        s.mode = Privilege::Machine;
        s.mstatus = MSTATUS_MIE;
        s.csr_write(csr::MIE, (1 << 5) | (1 << 7)).unwrap();
        s.mip_sw = 1 << 5;
        s.sync_irq_lines(IrqLines {
            mtip: true,
            ..IrqLines::default()
        });
        assert_eq!(s.pending_interrupt(), Some(5));
        // With SSIP delegated and MSIP pending: M takes MSI (3); S takes SSI (1).
        let mut s = state();
        s.csr_write(csr::MIDELEG, 0x222).unwrap();
        s.csr_write(csr::MIE, (1 << 1) | (1 << 3)).unwrap();
        s.mip_sw = 1 << 1;
        s.sync_irq_lines(IrqLines {
            msip: true,
            ..IrqLines::default()
        });
        s.mstatus = MSTATUS_MIE;
        s.mode = Privilege::Machine;
        assert_eq!(s.pending_interrupt(), Some(3));
        s.mode = Privilege::Supervisor;
        s.mstatus = MSTATUS_SIE;
        assert_eq!(s.pending_interrupt(), Some(3)); // QEMU: M-level MSI group first
        s.sync_irq_lines(IrqLines::default());
        assert_eq!(s.pending_interrupt(), Some(1)); // then delegated SSI
    }

    #[test]
    fn mixed_m_and_s_interrupt_groups_take_m_level_first() {
        // QEMU picks all M-level (non-delegated) pending bits before delegated S bits, even
        // when the S bit has a lower cause number. S-mode: delegated SSIP(1) + M-level
        // MSIP(3) -> MSI(3) first (M handler sees the original S PC).
        let mut s = state();
        s.csr_write(csr::MIDELEG, 0x222).unwrap();
        s.csr_write(csr::MIE, (1 << 1) | (1 << 3)).unwrap();
        s.mip_sw = 1 << 1;
        s.sync_irq_lines(IrqLines {
            msip: true,
            ..IrqLines::default()
        });
        s.mode = Privilege::Supervisor;
        s.mstatus = MSTATUS_SIE;
        assert_eq!(s.pending_interrupt(), Some(3));
        // Delegated SEIP(9) + M-level MEIP(11): MEI(11) first even though 9 < 11.
        let mut s = state();
        s.csr_write(csr::MIDELEG, 0x222).unwrap();
        s.csr_write(csr::MIE, (1 << 9) | (1 << 11)).unwrap();
        s.mip_sw = 1 << 9; // software SEIP; delegated to S
        s.sync_irq_lines(IrqLines {
            meip: true,
            ..IrqLines::default()
        });
        s.mode = Privilege::Supervisor;
        s.mstatus = MSTATUS_SIE;
        assert_eq!(s.pending_interrupt(), Some(11));
        // Within the S group the lowest cause wins: delegated SSIP(1)+SEIP(9) -> 1.
        let mut s = state();
        s.csr_write(csr::MIDELEG, 0x222).unwrap();
        s.csr_write(csr::MIE, (1 << 1) | (1 << 9)).unwrap();
        s.mip_sw = (1 << 1) | (1 << 9);
        s.mode = Privilege::Supervisor;
        s.mstatus = MSTATUS_SIE;
        assert_eq!(s.pending_interrupt(), Some(1));
    }

    // ---- X1: Sstc + Zicntr + Zihpm (ADR 0015) ----------------------------------------

    fn x1_state() -> State {
        State::new(
            0x8000_0000,
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm(),
        )
    }

    #[test]
    fn frozen_profile_keeps_x1_csrs_unknown_and_masks_frozen() {
        let mut s = state();
        for addr in [
            csr::CYCLE,
            csr::TIME,
            csr::INSTRET,
            csr::STIMECMP,
            csr::HPMCOUNTER3,
            csr::MHPMCOUNTER3,
            csr::MHPMEVENT3,
            CsrAddr(0xc12),
            CsrAddr(0x33f),
        ] {
            assert_eq!(s.csr_read(addr), Err(CsrError::Unknown(addr)), "{addr:?}");
            assert_eq!(
                s.csr_write(addr, 0),
                Err(CsrError::Unknown(addr)),
                "{addr:?}"
            );
            assert_eq!(
                s.debug_csr_read(addr),
                Err(CsrError::Unknown(addr)),
                "{addr:?}"
            );
        }
        s.csr_write(csr::MCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::MCOUNTEREN).unwrap(), MCOUNTEREN_MASK);
        s.mode = Privilege::Supervisor;
        s.csr_write(csr::SCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::SCOUNTEREN).unwrap(), MCOUNTEREN_MASK);
        s.mode = Privilege::Machine;
        s.csr_write(csr::MCOUNTINHIBIT, !0).unwrap();
        assert_eq!(s.csr_read(csr::MCOUNTINHIBIT).unwrap(), MCOUNTINHIBIT_MASK);
        s.csr_write(csr::MENVCFG, !0).unwrap();
        assert_eq!(s.csr_read(csr::MENVCFG).unwrap(), MENVCFG_MASK);
        // A bus time sample never derives STIP without the Sstc profile bit.
        s.time = 0x10;
        s.stimecmp = 0;
        assert_eq!(s.mip_value() & MIP_STIP, 0);
    }

    fn x2_state() -> State {
        State::new(
            0x8000_0000,
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu(),
        )
    }

    #[test]
    fn x2_menvcfg_reset_and_adue_warl_match_qemu_probe() {
        let mut s = x2_state();
        // evidence/log/x2/qemu-x2-probe.log: svadu=true reset=0x2000_0000_0000_0000.
        assert_eq!(s.csr_read(csr::MENVCFG).unwrap(), MENVCFG_ADUE);
        s.csr_write(csr::MENVCFG, !0).unwrap();
        assert_eq!(
            s.csr_read(csr::MENVCFG).unwrap(),
            MENVCFG_MASK | MENVCFG_ADUE | MENVCFG_STCE
        );
        s.csr_write(csr::MENVCFG, 0).unwrap();
        assert_eq!(s.csr_read(csr::MENVCFG).unwrap(), 0);
        s.csr_write(csr::MENVCFG, MENVCFG_ADUE).unwrap();
        assert_eq!(s.csr_read(csr::MENVCFG).unwrap(), MENVCFG_ADUE);
        // ADUE is X2-only: X1 and frozen profiles reject it.
        for mut other in [x1_state(), state()] {
            other.csr_write(csr::MENVCFG, !0).unwrap();
            assert_eq!(other.csr_read(csr::MENVCFG).unwrap() & MENVCFG_ADUE, 0);
        }
    }

    #[test]
    fn x1_warl_masks_and_reset_values_match_qemu_probe() {
        let mut s = x1_state();
        // Reset values (evidence/log/x1/qemu-x1-probe.log).
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 0);
        assert_eq!(s.csr_read(csr::MHPMCOUNTER3).unwrap(), 0);
        assert_eq!(s.csr_read(csr::MHPMEVENT3).unwrap(), 0);
        assert_eq!(s.csr_read(csr::TIME).unwrap(), 0);
        assert_eq!(s.csr_read(csr::CYCLE).unwrap(), 0);
        s.csr_write(csr::MCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::MCOUNTEREN).unwrap(), MCOUNTEREN_MASK_X1);
        s.mode = Privilege::Supervisor;
        s.csr_write(csr::SCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::SCOUNTEREN).unwrap(), MCOUNTEREN_MASK_X1);
        s.mode = Privilege::Machine;
        s.csr_write(csr::MCOUNTINHIBIT, !0).unwrap();
        assert_eq!(
            s.csr_read(csr::MCOUNTINHIBIT).unwrap(),
            MCOUNTINHIBIT_MASK_X1
        );
        s.csr_write(csr::MENVCFG, !0).unwrap();
        assert_eq!(
            s.csr_read(csr::MENVCFG).unwrap(),
            MENVCFG_MASK | MENVCFG_STCE
        );
    }

    #[test]
    fn x1_counters_follow_ctr_predicate_and_stay_read_only() {
        let mut s = x1_state();
        s.cycle = 0x11;
        s.instret = 0x22;
        s.time = 0x33;
        // M-mode reads regardless of mcounteren; writes are read-only.
        assert_eq!(s.csr_read(csr::CYCLE).unwrap(), 0x11);
        assert_eq!(s.csr_read(csr::TIME).unwrap(), 0x33);
        assert_eq!(s.csr_read(csr::INSTRET).unwrap(), 0x22);
        for addr in [csr::CYCLE, csr::TIME, csr::INSTRET] {
            assert_eq!(s.csr_write(addr, 1), Err(CsrError::ReadOnly(addr)));
        }
        // S-mode reads need the matching mcounteren bit.
        s.mode = Privilege::Supervisor;
        assert_eq!(s.csr_read(csr::CYCLE), Err(CsrError::Illegal(csr::CYCLE)));
        s.mode = Privilege::Machine;
        s.csr_write(csr::MCOUNTEREN, 0x1).unwrap();
        s.mode = Privilege::Supervisor;
        assert_eq!(s.csr_read(csr::CYCLE).unwrap(), 0x11);
        assert_eq!(s.csr_read(csr::TIME), Err(CsrError::Illegal(csr::TIME)));
        // U-mode needs mcounteren and scounteren bits.
        s.mode = Privilege::Machine;
        s.csr_write(csr::MCOUNTEREN, 0x7).unwrap();
        s.mode = Privilege::User;
        assert_eq!(s.csr_read(csr::CYCLE), Err(CsrError::Illegal(csr::CYCLE)));
        s.mode = Privilege::Supervisor;
        s.csr_write(csr::SCOUNTEREN, 0x7).unwrap();
        s.mode = Privilege::User;
        assert_eq!(s.csr_read(csr::CYCLE).unwrap(), 0x11);
        assert_eq!(s.csr_read(csr::TIME).unwrap(), 0x33);
        assert_eq!(s.csr_read(csr::INSTRET).unwrap(), 0x22);
        // S-mode ignores scounteren.
        s.mode = Privilege::Supervisor;
        s.csr_write(csr::SCOUNTEREN, 0).unwrap();
        assert_eq!(s.csr_read(csr::CYCLE).unwrap(), 0x11);
        // Debugger reads bypass the counter predicate but keep read-only/write WARL.
        s.mode = Privilege::User;
        assert_eq!(s.debug_csr_read(csr::CYCLE).unwrap(), 0x11);
        assert_eq!(s.debug_csr_read(csr::TIME).unwrap(), 0x33);
        assert_eq!(
            s.debug_csr_write(csr::CYCLE, 1),
            Err(CsrError::ReadOnly(csr::CYCLE))
        );
        // hpmcounter3 is gated by mcounteren bit 3 under the same ctr predicate.
        s.mode = Privilege::Machine;
        s.csr_write(csr::MCOUNTEREN, 0x7).unwrap();
        s.mode = Privilege::Supervisor;
        assert_eq!(
            s.csr_read(csr::HPMCOUNTER3),
            Err(CsrError::Illegal(csr::HPMCOUNTER3))
        );
        s.mode = Privilege::Machine;
        s.csr_write(csr::MCOUNTEREN, 0x7ffff).unwrap();
        s.mode = Privilege::Supervisor;
        assert_eq!(s.csr_read(csr::HPMCOUNTER3).unwrap(), 0);
    }

    #[test]
    fn x1_pmu_storage_and_event_warl_mask() {
        let mut s = x1_state();
        s.csr_write(csr::MHPMCOUNTER3, 0x1111_2222).unwrap();
        assert_eq!(s.csr_read(csr::MHPMCOUNTER3).unwrap(), 0x1111_2222);
        assert_eq!(s.csr_read(csr::HPMCOUNTER3).unwrap(), 0x1111_2222);
        assert_eq!(
            s.csr_write(csr::HPMCOUNTER3, 1),
            Err(CsrError::ReadOnly(csr::HPMCOUNTER3))
        );
        // Highest implemented counter is 18 (mhpmcounter18 0xb12 / hpmcounter18 0xc12).
        s.csr_write(CsrAddr(0xb12), 0x3333).unwrap();
        assert_eq!(s.csr_read(CsrAddr(0xc12)).unwrap(), 0x3333);
        // mhpmevent3..31 are storage-only CSRs with the probed WARL mask.
        s.csr_write(csr::MHPMEVENT3, !0).unwrap();
        assert_eq!(s.csr_read(csr::MHPMEVENT3).unwrap(), MHPMEVENT_WRITE_MASK);
        assert_eq!(MHPMEVENT_WRITE_MASK, 0xf3ff_ffff_ffff_ffff);
        s.csr_write(csr::MHPMEVENT3, 0).unwrap();
        s.csr_write(CsrAddr(0x33f), 0x5).unwrap();
        assert_eq!(s.csr_read(CsrAddr(0x33f)).unwrap(), 0x5);
        assert_eq!(s.csr_read(csr::MHPMEVENT3).unwrap(), 0);
        // Counter indices 19..31 are unimplemented (QEMU traps on them).
        assert_eq!(
            s.csr_read(CsrAddr(0xb13)),
            Err(CsrError::Unknown(CsrAddr(0xb13)))
        );
        assert_eq!(
            s.csr_read(CsrAddr(0xc13)),
            Err(CsrError::Unknown(CsrAddr(0xc13)))
        );
        assert_eq!(
            s.csr_write(CsrAddr(0xb13), 1),
            Err(CsrError::Unknown(CsrAddr(0xb13)))
        );
    }

    #[test]
    fn x1_sstc_stimecmp_predicate_and_stip_level() {
        let mut s = x1_state();
        // Reset stimecmp=0, STCE=0: no derived STIP even at time 0 >= 0.
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 0);
        assert_eq!(s.csr_read(csr::MIP).unwrap(), 0);
        // M-mode writes/reads stimecmp unconditionally.
        s.csr_write(csr::STIMECMP, 0x0123_4567_89ab_cdef).unwrap();
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 0x0123_4567_89ab_cdef);
        // S-mode requires both mcounteren.TM and menvcfg.STCE.
        s.mode = Privilege::Supervisor;
        assert_eq!(
            s.csr_read(csr::STIMECMP),
            Err(CsrError::Illegal(csr::STIMECMP))
        );
        assert_eq!(
            s.csr_write(csr::STIMECMP, 0),
            Err(CsrError::Illegal(csr::STIMECMP))
        );
        s.mode = Privilege::Machine;
        s.csr_write(csr::MENVCFG, MENVCFG_STCE).unwrap();
        s.mode = Privilege::Supervisor;
        assert_eq!(
            s.csr_read(csr::STIMECMP),
            Err(CsrError::Illegal(csr::STIMECMP)),
            "STCE alone is not enough without mcounteren.TM"
        );
        s.mode = Privilege::Machine;
        s.csr_write(csr::MCOUNTEREN, 1 << 1).unwrap();
        s.mode = Privilege::Supervisor;
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 0x0123_4567_89ab_cdef);
        s.csr_write(csr::STIMECMP, 0x100).unwrap();
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 0x100);
        // U-mode fails the Supervisor privilege check.
        s.mode = Privilege::User;
        assert_eq!(
            s.csr_read(csr::STIMECMP),
            Err(CsrError::Privilege(csr::STIMECMP))
        );
        // Debugger bypasses the Sstc predicate.
        assert_eq!(s.debug_csr_read(csr::STIMECMP).unwrap(), 0x100);
        s.debug_csr_write(csr::STIMECMP, 0x200).unwrap();
        assert_eq!(s.debug_csr_read(csr::STIMECMP).unwrap(), 0x200);
        // STIP level: STCE=1 and time >= stimecmp.
        s.mode = Privilege::Machine;
        s.csr_write(csr::STIMECMP, 0x10).unwrap();
        s.time = 0x0f;
        assert_eq!(s.csr_read(csr::MIP).unwrap() & MIP_STIP, 0);
        s.time = 0x10;
        assert_eq!(s.csr_read(csr::MIP).unwrap() & MIP_STIP, MIP_STIP);
        // write_mip masks STIP while Sstc + STCE=1 in M-mode.
        s.csr_write(csr::MIP, MIP_STIP).unwrap();
        assert_eq!(s.csr_read(csr::MIP).unwrap() & MIP_STIP, MIP_STIP);
        // STCE 1 -> 0 clears the derived/pending STIP.
        s.csr_write(csr::MENVCFG, 0).unwrap();
        assert_eq!(s.csr_read(csr::MIP).unwrap() & MIP_STIP, 0);
        // With STCE off STIP is software-writable; enabling STCE clears it.
        s.csr_write(csr::STIMECMP, 0x1000).unwrap();
        s.csr_write(csr::MIP, MIP_STIP).unwrap();
        assert_eq!(s.csr_read(csr::MIP).unwrap() & MIP_STIP, MIP_STIP);
        s.csr_write(csr::MENVCFG, MENVCFG_STCE).unwrap();
        assert_eq!(
            s.csr_read(csr::MIP).unwrap() & MIP_STIP,
            0,
            "STCE 0->1 drops a stale software STIP while time < stimecmp"
        );
        s.time = 0x1000;
        assert_eq!(s.csr_read(csr::MIP).unwrap() & MIP_STIP, MIP_STIP);
    }
}
