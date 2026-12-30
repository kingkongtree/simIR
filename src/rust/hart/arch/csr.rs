// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! CSR access and trap-entry/return state transitions.
//!
//! Metadata (existence, minimum privilege, read-only) comes from isa::csr. Architectural
//! values live in State. Unknown/privileged/read-only writes are illegal instructions, never
//! silent no-ops; WARL fields are legalized. The model implements S/U privilege with
//! synchronous `medeleg`, S-mode CSRs, `satp` (Sv39/Sv48/Sv57), `mcounteren`/`scounteren`,
//! 16-entry PMP and the frozen oracle's Zicntr-off policy, plus asynchronous interrupt CSRs
//! (`mideleg`/`mie`/`mip`/`sip`) and the AIA/H CSRs enabled by the active profile.

use std::fmt;

use isa::CsrAddr;
use isa::Extension;
use isa::Reg;
use isa::csr::{self, Privilege};

use crate::ame::is_ame_csr;
use crate::bus::IrqLines;
use crate::state::{State, VLENB, VSTART_MAX};
use crate::trap::TrapCause;

/// True for pmpcfg0-15 (0x3a0-0x3af) and pmpaddr0-63 (0x3b0-0x3ef): the CSRs whose writes
/// change PMP rules. A cached translation was produced by implicit PTE reads that PMP gated
/// and a cache hit skips those reads, so a rule change must drop the whole cache.
pub(crate) fn is_pmp_csr(addr: CsrAddr) -> bool {
    (csr::PMPCFG0.bits()..=0x3ef).contains(&addr.bits())
}

/// True for the AIA indirect/priority CSRs that need the raw `(new_val, wr_mask)` RMW
/// semantics and may delegate to the hart's IMSIC.
pub(crate) fn is_aia_csr(addr: CsrAddr) -> bool {
    matches!(
        addr,
        csr::MISELECT
            | csr::MIREG
            | csr::MTOPEI
            | csr::MTOPI
            | csr::SISELECT
            | csr::SIREG
            | csr::STOPEI
            | csr::STOPI
    )
}

/// True for the address-translation CSRs (`satp`, `vsatp`, `hgatp`). While the TLB tag
/// already carries the full register value, a legalized xatp write also drops the cache
/// like QEMU's flush on a translation-root change.
pub(crate) fn is_xatp_csr(addr: CsrAddr) -> bool {
    matches!(addr, csr::SATP | csr::VSATP | csr::HGATP)
}

/// True for the Sdtrig/Sdext CSRs added by ADR 0052 (trigger module, context filters,
/// core debug registers). These bypass the H-specific raw CSR path and dispatch through
/// the debug state handlers.
pub(crate) fn is_debug_csr(addr: CsrAddr) -> bool {
    matches!(
        addr,
        csr::SCONTEXT
            | csr::MSCONTEXT
            | csr::TSELECT
            | csr::TDATA1
            | csr::TDATA2
            | csr::TDATA3
            | csr::TINFO
            | csr::MCONTEXT
            | csr::DCSR
            | csr::DPC
            | csr::DSCRATCH0
            | csr::DSCRATCH1
    )
}

/// Result of an AIA CSR RMW: either completed locally or deferred to the hart's IMSIC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AiaOutcome {
    Done(u64),
    Imsic {
        privilege: Privilege,
        virt: bool,
        vgein: u8,
        isel: u16,
        new_val: u64,
        wr_mask: u64,
    },
    /// VS-level `vstopi`/`stopi` read: the caller may supply the selected guest file's
    /// TOPEI priority for `query_gein` (state alone cannot reach the bus).
    Vstopi {
        query_gein: Option<u8>,
    },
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
const MSTATUS_SDT: u64 = 1 << 24;
pub(crate) const MSTATUS_VS: u64 = 0x600;
pub(crate) const MSTATUS_MS_SHIFT: u32 = 25;
pub(crate) const MSTATUS_MS_MASK: u64 = 0x3 << MSTATUS_MS_SHIFT;
pub(crate) const MSTATUS_TVM: u64 = 1 << 20;
pub(crate) const MSTATUS_TW: u64 = 1 << 21;
pub(crate) const MSTATUS_TSR: u64 = 1 << 22;
pub(crate) const MSTATUS_GVA: u64 = 1 << 38;
pub(crate) const MSTATUS_MPV: u64 = 1 << 39;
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
const MCOUNTINHIBIT_MASK_SSTC: u64 = 0x7fffd; // CY + IR + HPM3..18
pub(crate) const MCOUNTEREN_MASK: u64 = 0x7; // CY | TM | IR (Zicntr/Zihpm off in oracle)
pub(crate) const MCOUNTEREN_MASK_SSTC: u64 = 0x7ffff; // CY | TM | IR | HPM3..18
/// Zihpm mhpmevent write mask: ~MHPMEVENT_FILTER_MASK | MINH | UINH | SINH
/// (QEMU probe: write ~0 -> 0xf3ff_ffff_ffff_ffff).
pub(crate) const MHPMEVENT_WRITE_MASK: u64 = 0xf3ff_ffff_ffff_ffff;

/// Frozen QEMU 11.1.3 `medeleg` write mask (probe: write ~0 -> 0xf4b7ff). Bits for causes
/// the model never generates are storage-only; delegation applies to causes the core
/// raises and only when the trap comes from a mode below M.
pub(crate) const MEDELEG_MASK: u64 = 0x0000_0000_00f4_b7ff;

/// Frozen QEMU 11.1.3 interrupt CSR masks (probe: mideleg ~0 -> 0x666, mie ~0 ->
/// 0xffff_ffff_ffff_0aaa, mip ~0 -> 0x6e6 with MTIP high, menvcfg ~0 -> 0xf1).
pub(crate) const MIDELEG_MASK: u64 = 0x666;
pub(crate) const MIE_WRITE_MASK: u64 = 0xffff_ffff_ffff_0aaa;
const MIP_SW_MASK: u64 = 0x666;
const S_INTERRUPT_MASK: u64 = (1 << 1) | (1 << 5) | (1 << 9);
const MENVCFG_MASK: u64 = 0xf1;
/// QEMU 11.1.3 `write_senvcfg`: FIOM|CBIE|CBCFE|CBZE only (no extension-gated bits in
/// this profile surface); `senvcfg` is shared by HS and VS (no banked `vsenvcfg`).
pub(crate) const SENVCFG_MASK: u64 = 0xf1;
pub(crate) const MENVCFG_ADUE: u64 = 1 << 61;
pub(crate) const MENVCFG_PBMTE: u64 = 1 << 62;
const MENVCFG_STCE: u64 = 1 << 63;
const MIP_STIP: u64 = 1 << 5;
const MIP_SEIP: u64 = 1 << 9;
const MIP_VSSIP: u64 = 1 << 2;
const MIP_VSTIP: u64 = 1 << 6;
const MIP_VSEIP: u64 = 1 << 10;
const MIP_SGEIP: u64 = 1 << 12;

// Hypervisor-extension CSR bits and masks (QEMU 11.1.3 cpu_bits.h / tcg/csr.c).
const HSTATUS_VSBE: u64 = 1 << 5;
const HSTATUS_GVA: u64 = 1 << 6;
const HSTATUS_SPV: u64 = 1 << 7;
const HSTATUS_SPVP: u64 = 1 << 8;
const HSTATUS_VGEIN: u64 = 0x3f << 12;
pub(crate) const HSTATUS_VTVM: u64 = 1 << 20;
pub(crate) const HSTATUS_VTW: u64 = 1 << 21;
pub(crate) const HSTATUS_VTSR: u64 = 1 << 22;
const HSTATUS_HUKTE: u64 = 1 << 24;
const HSTATUS_VSXL_MASK: u64 = 0b11 << 32;
const HSTATUS_HUPMM: u64 = 0b11 << 48;
const HENVCFG_DTE: u64 = 1 << 59;
pub(crate) const HENVCFG_ADUE: u64 = 1 << 61;
const HENVCFG_PBMTE: u64 = MENVCFG_PBMTE;
const HENVCFG_STCE: u64 = 1 << 63;
const HENVCFG_CONNECTED: u64 = HENVCFG_PBMTE | HENVCFG_STCE | HENVCFG_ADUE | HENVCFG_DTE;
const HENVCFG_MASK: u64 = 0xf1;
const S_MODE_INTERRUPTS: u64 = 0x222;
const VS_MODE_INTERRUPTS: u64 = 0x444;
const HS_MODE_INTERRUPTS: u64 = 0x1444;
pub(crate) const LOCAL_INTERRUPTS: u64 = !0xFFFFu64;
const DELEGABLE_INTS: u64 = 0x666;
const ALL_INTS: u64 = 0xffff_ffff_ffff_1eee;
const VS_DELEGABLE_INTS: u64 = (VS_MODE_INTERRUPTS | LOCAL_INTERRUPTS) & !(1 << 13);
const HEDELEG_MASK: u64 = 0x4b1ff;
const MVIP_WRITABLE_MASK: u64 = S_MODE_INTERRUPTS | LOCAL_INTERRUPTS;
const SIP_WRITABLE_MASK: u64 = (1 << 1) | LOCAL_INTERRUPTS;
const HIP_WRITABLE_MASK: u64 = MIP_VSSIP;
pub(crate) const HVIP_WRITABLE_MASK: u64 = VS_MODE_INTERRUPTS | LOCAL_INTERRUPTS;
const VSIP_WRITABLE_MASK: u64 = MIP_VSSIP | LOCAL_INTERRUPTS;
pub(crate) const HVIEN_WRITABLE_MASK: u64 = LOCAL_INTERRUPTS;
pub(crate) const HVICTL_VALID_MASK: u64 = (1 << 30) | (0xfff << 16) | (1 << 8) | 0xff;
const HVICTL_VTI: u64 = 1 << 30;
const HVICTL_IID_SHIFT: u32 = 16;
const HVICTL_IPRIOM: u64 = 1 << 8;
/// `hviprio` guest-priority slots writable through hviprio1/2 (rdzero=0 entries).
pub(crate) const HVIPRIO_WRITABLE_IRQS: u64 = (1 << 1) | (1 << 5) | (0x7ff << 13);
/// QEMU `hviprio_index2irq` / `hviprio_index2rdzero`: byte position in hviprio1/2 to
/// guest interrupt number, and which positions read as zero / ignore writes.
const HVIPRIO_INDEX2IRQ: [usize; 16] = [0, 1, 4, 5, 8, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23];
const HVIPRIO_INDEX2RDZERO: [bool; 16] = [
    true, false, true, false, true, false, false, false, false, false, false, false, false, false,
    false, false,
];

/// True for the interrupt/delegation CSRs that follow QEMU's raw `(new_val, wr_mask)`
/// read-modify-write handlers under the H extension.
pub(crate) fn is_h_raw_csr(addr: CsrAddr) -> bool {
    matches!(
        addr,
        csr::MIDELEG
            | csr::HIDELEG
            | csr::MIE
            | csr::MIP
            | csr::SIE
            | csr::SIP
            | csr::HVIP
            | csr::HIP
            | csr::HIE
            | csr::HVIEN
            | csr::VSIE
            | csr::VSIP
    )
}

/// True for the H-extension AIA CSRs (Smaia/Ssaia + H): handled through the
/// `h-aia` raw RMW path and the VS-translated indirection/TOPEI registers.
pub(crate) fn is_h_aia_csr(addr: CsrAddr) -> bool {
    matches!(
        addr,
        csr::MISELECT
            | csr::MIREG
            | csr::MTOPEI
            | csr::MTOPI
            | csr::SISELECT
            | csr::SIREG
            | csr::STOPEI
            | csr::STOPI
            | csr::VSISELECT
            | csr::VSIREG
            | csr::VSTOPEI
            | csr::VSTOPI
    )
}

/// AIA priority/select constants matching QEMU 11.1.3 `cpu_bits.h` (RV64, no H).
const IPRIO_MMAX: u8 = 255;
const IPRIO_DEFAULT_M: u8 = 16;
const IPRIO_DEFAULT_S: u8 = 19;
const IRQ_M_EXT: usize = 11;
const IRQ_S_EXT: usize = 9;
/// Bits QEMU excludes from `mirq_pending` (MIP_SGEIP, VSSIP, VSTIP, VSEIP).
const MIP_H_EXCLUDE: u64 = (1 << 12) | (1 << 2) | (1 << 6) | (1 << 10);
const ISELECT_MASK_AIA: u16 = 0x1ff;
pub(crate) const ISELECT_IMSIC_TOPEI: u16 = 0x200;
const ISELECT_IPRIO_FIRST: u16 = 0x30;
const ISELECT_IPRIO_LAST: u16 = 0x3f;
const ISELECT_IMSIC_FIRST: u16 = 0x70;
const ISELECT_IMSIC_LAST: u16 = 0xff;

/// Raw QEMU 11.1.3 `default_iprio[64]` table (0 entries mean "unimplemented").
const fn build_default_iprio() -> [u8; 64] {
    let mut t = [0u8; 64];
    let mut i = 48;
    while i < 64 {
        t[i] = IPRIO_MMAX;
        i += 1;
    }
    let mut i = 24;
    while i < 32 {
        t[i] = IPRIO_MMAX;
        i += 1;
    }
    t[47] = 4;
    t[23] = 5;
    t[46] = 6;
    t[45] = 7;
    t[22] = 8;
    t[44] = 9;
    t[43] = 10;
    t[21] = 11;
    t[42] = 12;
    t[41] = 13;
    t[20] = 14;
    t[40] = 15;
    t[11] = 16;
    t[3] = 17;
    t[7] = 18;
    t[9] = 19;
    t[1] = 20;
    t[5] = 21;
    t[12] = 22;
    t[10] = 23;
    t[2] = 24;
    t[6] = 25;
    t[39] = 26;
    t[19] = 27;
    t[38] = 28;
    t[37] = 29;
    t[18] = 30;
    t[36] = 31;
    t[35] = 32;
    t[17] = 33;
    t[34] = 34;
    t[33] = 35;
    t[16] = 36;
    t[32] = 37;
    t
}

const DEFAULT_IPRIO: [u8; 64] = build_default_iprio();

/// QEMU `riscv_cpu_default_priority`: table value, or 255 for unimplemented/out of range.
pub(crate) fn default_priority(irq: u64) -> u8 {
    if irq > 63 {
        return IPRIO_MMAX;
    }
    let p = DEFAULT_IPRIO[irq as usize];
    if p == 0 { IPRIO_MMAX } else { p }
}

const fn build_reset_iprio(ext_irq: usize) -> [u8; 64] {
    let raw = build_default_iprio();
    let mut out = [0u8; 64];
    let mut i = 0;
    while i < 64 {
        out[i] = if raw[i] == 0 { IPRIO_MMAX } else { raw[i] };
        i += 1;
    }
    out[ext_irq] = 0;
    out
}

/// QEMU TCG reset `miprio[64]` (external interrupt slot stays 0 / read-only).
pub(crate) const fn default_iprio_m() -> [u8; 64] {
    build_reset_iprio(IRQ_M_EXT)
}

/// QEMU TCG reset `siprio[64]` (external interrupt slot stays 0 / read-only).
pub(crate) const fn default_iprio_s() -> [u8; 64] {
    build_reset_iprio(IRQ_S_EXT)
}

/// QEMU TCG reset `hviprio[64]`: zero everywhere except the writable guest slots,
/// which copy the reset M-level priorities (rdzero=1 slots stay zero).
pub(crate) const fn default_hviprio() -> [u8; 64] {
    let m = default_iprio_m();
    let mut out = [0u8; 64];
    let mut i = 0;
    while i < 16 {
        if !HVIPRIO_INDEX2RDZERO[i] {
            out[HVIPRIO_INDEX2IRQ[i]] = m[HVIPRIO_INDEX2IRQ[i]];
        }
        i += 1;
    }
    out
}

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
    /// Access from VS/VU mode to an HS/VS CSR raises a virtual instruction exception.
    VirtualInstruction(CsrAddr),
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
            CsrError::VirtualInstruction(c) => {
                write!(f, "virtual instruction fault for CSR 0x{:03x}", c.bits())
            }
        }
    }
}

impl std::error::Error for CsrError {}

fn with_sd(mstatus: u64, vs: bool) -> u64 {
    let dirty =
        mstatus & MSTATUS_FS_MASK == MSTATUS_FS_MASK || (vs && mstatus & MSTATUS_VS == MSTATUS_VS);
    if dirty {
        mstatus | MSTATUS_SD
    } else {
        mstatus & !MSTATUS_SD
    }
}

/// True for the seven Zve64x vector CSRs (vstart/vxsat/vxrm/vcsr/vl/vtype/vlenb).
fn is_vector_csr(addr: CsrAddr) -> bool {
    matches!(
        addr,
        csr::VSTART | csr::VXSAT | csr::VXRM | csr::VCSR | csr::VL | csr::VTYPE | csr::VLENB
    )
}

/// Move VS-level interrupt bits (2/6/10) up by one to their S-level positions (1/5/9).
fn shift_vs_up(x: u64) -> u64 {
    let v = x & (VS_MODE_INTERRUPTS >> 1);
    (x & !(VS_MODE_INTERRUPTS >> 1)) | (v << 1)
}

/// QEMU `legalize_xatp` (RV64): accept a Bare/Sv39/Sv48/Sv57 root when it changes the
/// value; an unsupported mode or an unchanged write keeps the old CSR contents.
fn legalize_xatp(old: u64, val: u64) -> u64 {
    let mode = (val >> 60) & 0xf;
    let valid = matches!(
        mode,
        SATP_MODE_BARE | SATP_MODE_SV39 | SATP_MODE_SV48 | SATP_MODE_SV57
    );
    if valid && val != old { val } else { old }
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
        if is_debug_csr(addr) {
            let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
            if self.debug_csr_blocked(addr) {
                return Err(CsrError::Illegal(addr));
            }
            if self.mode < spec.min_priv {
                return Err(CsrError::Privilege(addr));
            }
            return self.read_debug_csr(addr);
        }
        if self.profile.contains(Extension::H) {
            self.h_csr_check(addr, false)?;
            return if is_h_aia_csr(addr) {
                self.h_aia_local_read(addr)
            } else if is_h_raw_csr(addr) {
                self.h_raw_read(addr)
            } else {
                self.h_read_csr_value(addr)
            };
        }
        let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
        if self.mode < spec.min_priv {
            return Err(CsrError::Privilege(addr));
        }
        if is_vector_csr(addr) && !self.vector_enabled() {
            return Err(CsrError::Illegal(addr));
        }
        if is_ame_csr(addr) && !self.ame_csr_legality(addr, false) {
            return Err(CsrError::Illegal(addr));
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
        if is_debug_csr(addr) {
            if self.debug_csr_blocked(addr) {
                return Err(CsrError::Illegal(addr));
            }
            return self.read_debug_csr(addr);
        }
        if self.profile.contains(Extension::H) {
            return if is_h_aia_csr(addr) {
                self.h_aia_local_read(addr)
            } else if is_h_raw_csr(addr) {
                self.h_raw_read(addr)
            } else {
                self.h_read_csr_value(addr)
            };
        }
        self.read_csr_value(addr)
    }

    fn read_csr_value(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        let value = match addr {
            csr::MSTATUS => {
                let mut v = with_sd(self.mstatus, self.profile.contains(Extension::Zve64x));
                if self.profile.contains(Extension::Ame) && self.ame_ms() == 3 {
                    v |= MSTATUS_SD;
                }
                v
            }
            csr::SSTATUS => {
                let mut v = self.mstatus & self.sstatus_read_mask();
                let vs_dirty = self.profile.contains(Extension::Zve64x)
                    && self.mstatus & MSTATUS_VS == MSTATUS_VS;
                let ame_dirty = self.profile.contains(Extension::Ame) && self.ame_ms() == 3;
                if self.mstatus & MSTATUS_FS_MASK == MSTATUS_FS_MASK || vs_dirty || ame_dirty {
                    v |= MSTATUS_SD;
                }
                v
            }
            csr::AMENLEN
            | csr::AMEUDSZ
            | csr::AMESTYPE
            | csr::AMEOWN
            | csr::AMEFFLAGS
            | csr::AMEXSAT
            | csr::AMESTATUS => self
                .ame_csr_read_value(addr)
                .ok_or(CsrError::Unknown(addr))?,
            csr::VSTART => self.vstart,
            csr::VXSAT => u64::from(self.vxsat),
            csr::VXRM => u64::from(self.vxrm),
            csr::VCSR => (u64::from(self.vxrm) << 1) | u64::from(self.vxsat),
            csr::VL => self.vl,
            csr::VTYPE => self.vtype,
            csr::VLENB => VLENB as u64,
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
            csr::SENVCFG => self.senvcfg,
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
            csr::MISELECT => u64::from(self.miselect),
            csr::SISELECT => u64::from(self.siselect),
            csr::MTOPI => self.mtopi_value(),
            csr::STOPI => self.stopi_value(),
            csr::MIREG | csr::SIREG => self.aia_reg_read(addr)?,
            csr::MTOPEI | csr::STOPEI => return Err(CsrError::Illegal(addr)),
            _ => return Err(CsrError::Unknown(addr)),
        };
        Ok(value)
    }

    /// Write a CSR with privilege/read-only/WARL rules.
    pub fn csr_write(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        if is_debug_csr(addr) {
            let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
            if self.mode < spec.min_priv {
                return Err(CsrError::Privilege(addr));
            }
            if spec.read_only {
                return Err(CsrError::ReadOnly(addr));
            }
            if self.debug_csr_blocked(addr) {
                return Err(CsrError::Illegal(addr));
            }
            return self.write_debug_csr(addr, value);
        }
        if self.profile.contains(Extension::H) {
            self.h_csr_op(addr, value, u64::MAX, true)?;
            return Ok(());
        }
        let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
        if self.mode < spec.min_priv {
            return Err(CsrError::Privilege(addr));
        }
        if spec.read_only {
            return Err(CsrError::ReadOnly(addr));
        }
        if is_vector_csr(addr) && !self.vector_enabled() {
            return Err(CsrError::Illegal(addr));
        }
        if is_ame_csr(addr) && !self.ame_csr_legality(addr, true) {
            return Err(CsrError::Illegal(addr));
        }
        if self.profile.contains(Extension::Ame)
            && self.ame_owned()
            && matches!(addr, csr::MSTATUS | csr::SSTATUS | csr::VSSTATUS)
            && ((value >> MSTATUS_MS_SHIFT) & 0x3) == 0
        {
            return Err(CsrError::Illegal(addr));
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
        if is_debug_csr(addr) {
            if self.debug_csr_blocked(addr) {
                return Err(CsrError::Illegal(addr));
            }
            return self.write_debug_csr(addr, value);
        }
        if self.profile.contains(Extension::H) {
            if is_h_aia_csr(addr) {
                match self.h_aia_local_rmw(addr, value, u64::MAX)? {
                    AiaOutcome::Done(_) | AiaOutcome::Vstopi { .. } => {}
                    AiaOutcome::Imsic { virt, .. } => {
                        return Err(if self.virtual_enabled && virt {
                            CsrError::VirtualInstruction(addr)
                        } else {
                            CsrError::Illegal(addr)
                        });
                    }
                }
            } else if is_h_raw_csr(addr) {
                self.h_raw_op(addr, value, u64::MAX)?;
            } else {
                self.h_write_csr_value(addr, value)?;
            }
            return Ok(());
        }
        self.write_csr_value(addr, value)
    }

    fn write_csr_value(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        match addr {
            csr::MSTATUS => self.write_mstatus_value(value),
            csr::SSTATUS => {
                // sstatus writes only the sstatus-visible mask; SXL/MPP/MIE/... untouched.
                let old = self.mstatus;
                let mut mask = self.sstatus_read_mask();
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
                // Svade (ADR 0048) makes hardware A/D update disabled and ADUE read-only 0.
                if self.profile.contains(Extension::Svadu)
                    && !self.profile.contains(Extension::Svade)
                {
                    mask |= MENVCFG_ADUE;
                }
                if self.profile.contains(Extension::Svpbmt) {
                    mask |= MENVCFG_PBMTE;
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
                    MCOUNTEREN_MASK_SSTC
                } else {
                    MCOUNTEREN_MASK
                };
                self.mcounteren = value & mask;
            }
            csr::SCOUNTEREN => {
                let mask = if self.profile.contains(Extension::Zihpm) {
                    MCOUNTEREN_MASK_SSTC
                } else {
                    MCOUNTEREN_MASK
                };
                self.scounteren = value & mask;
            }
            csr::SENVCFG => self.senvcfg = value & SENVCFG_MASK,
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
                // WARL: accept Bare/Sv39/Sv48/Sv57 (matching QEMU); reserved modes keep
                // the old value.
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
                    MCOUNTINHIBIT_MASK_SSTC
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
            csr::VSTART => {
                self.vstart = value & VSTART_MAX;
                self.mark_vs_dirty_active();
            }
            csr::VXSAT => {
                self.vxsat = value & 1 != 0;
                self.mark_vs_dirty_active();
            }
            csr::VXRM => {
                self.vxrm = (value & 3) as u8;
                self.mark_vs_dirty_active();
            }
            csr::VCSR => {
                self.vxsat = value & 1 != 0;
                self.vxrm = ((value >> 1) & 3) as u8;
                self.mark_vs_dirty_active();
            }
            csr::MISELECT => self.miselect = (value as u16) & ISELECT_MASK_AIA,
            csr::SISELECT => self.siselect = (value as u16) & ISELECT_MASK_AIA,
            // MTOPI/STOPI are read-only (no write handler in QEMU).
            csr::MTOPI | csr::STOPI => return Err(CsrError::ReadOnly(addr)),
            csr::MIREG | csr::SIREG => self.aia_reg_write(addr, value)?,
            csr::MTOPEI | csr::STOPEI => return Err(CsrError::Illegal(addr)),
            csr::AMESTYPE | csr::AMEFFLAGS | csr::AMEXSAT | csr::AMESTATUS => {
                if !self.ame_csr_write_value(addr, value) {
                    return Err(CsrError::Illegal(addr));
                }
            }
            _ => return Err(CsrError::Unknown(addr)),
        }
        Ok(())
    }

    /// Legalize and write mstatus (shared by mstatus and sstatus writes). Matches QEMU's
    /// write mask: MPP is WARL over {U,S,M}; SXL/UXL are legalized to 2 (RV64) when written
    /// non-zero; SD is derived on read and never stored; FS=3 sets SD on reads.
    fn sstatus_read_mask(&self) -> u64 {
        let mut mask = SSTATUS_READ_MASK;
        if self.profile.contains(Extension::Zve64x) {
            mask |= MSTATUS_VS;
        }
        if self.profile.contains(Extension::Ame) {
            mask |= MSTATUS_MS_MASK;
        }
        mask
    }

    fn write_mstatus_value(&mut self, value: u64) {
        let old = self.mstatus;
        let mut val = value;
        // MPP: reserved encoding 2 preserves the old value (QEMU legalize_mpp).
        let mpp = (val >> 11) & 0b11;
        if mpp == 2 {
            val = (val & !MSTATUS_MPP_MASK) | (old & MSTATUS_MPP_MASK);
        }
        let mut mask = MSTATUS_WRITE_MASK;
        if self.profile.contains(Extension::Zve64x) {
            mask |= MSTATUS_VS;
        }
        if self.profile.contains(Extension::Ame) {
            mask |= MSTATUS_MS_MASK;
        }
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
    #[inline]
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

    /// Raw platform ticks until an Sstc timer line can next change, or `None` when Sstc is
    /// absent/disabled or no future comparison is pending. Used only to clamp relaxed idle
    /// fast-forward to the next possible wakeup; never mutates or serializes state.
    pub(crate) fn raw_ticks_until_timer_event(&self) -> Option<u64> {
        if !self.profile.contains(Extension::Sstc) || self.menvcfg & MENVCFG_STCE == 0 {
            return None;
        }
        let mut best: Option<u64> = None;
        let mut note = |delta: u64| {
            if delta != 0 {
                best = Some(best.map_or(delta, |current| current.min(delta)));
            }
        };
        note(self.stimecmp.wrapping_sub(self.time));
        if self.henvcfg & HENVCFG_STCE != 0 {
            note(
                self.vstimecmp
                    .wrapping_sub(self.time.wrapping_add(self.htimedelta)),
            );
        }
        best
    }

    /// Sample platform interrupt lines at a step boundary (ACLINT/PLIC).
    #[inline]
    pub(crate) fn sync_irq_lines(&mut self, lines: IrqLines) {
        // M-mode firmware (OpenSBI) read-modify-writes `mip`, latching the external SEIP
        // line into the software-writable bit. Like QEMU's PLIC `set_irq(EXT, 0)`, a
        // falling external line clears that latched software SEIP; otherwise the line
        // would stay asserted forever after the PLIC deasserts.
        if self.mip_hw & MIP_SEIP != 0 && !lines.seip {
            self.mip_sw &= !MIP_SEIP;
        }
        self.mip_hw = lines.mip_bits();
        self.hgeip = lines.hgeip;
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

    // ---- Hypervisor extension (H) CSRs, interrupts and traps (ADR 0020) ----

    /// True when the virtual timer line is asserted: Sstc enabled at both M and HS levels
    /// and `vstimecmp <= time + htimedelta` (wrapping compare like QEMU's timer).
    fn vstip_active(&self) -> bool {
        self.profile.contains(Extension::Sstc)
            && self.menvcfg & MENVCFG_STCE != 0
            && self.henvcfg & HENVCFG_STCE != 0
            && self.vstimecmp <= self.time.wrapping_add(self.htimedelta)
    }

    /// `hstatus.VGEIN` guest index (6 bits).
    fn vgein(&self) -> u8 {
        ((self.hstatus & HSTATUS_VGEIN) >> 12) as u8
    }

    /// SGEIP bit derived from the guest external interrupt lines and `hgeie`.
    fn sgeip_bit(&self) -> u64 {
        if self.profile.contains(Extension::H) && (self.hgeie & self.hgeip) != 0 {
            MIP_SGEIP
        } else {
            0
        }
    }

    /// `env->mip` equivalent under H: software, platform and SGEIP bits.
    pub(crate) fn mip_env_h(&self) -> u64 {
        self.mip_value() | self.sgeip_bit()
    }

    /// Virtual supervisor interrupt bits derived from the selected guest file and timer.
    fn mip_derived_vs(&self) -> u64 {
        let mut v = 0;
        if self.hgeip & (1u64 << self.vgein()) != 0 {
            v |= MIP_VSEIP;
        }
        if self.vstip_active() {
            v |= MIP_VSTIP;
        }
        v
    }

    /// H-visible mip value: environment bits plus derived VSEIP and VSTIP.
    pub(crate) fn mip_value_h(&self) -> u64 {
        self.mip_env_h() | self.mip_derived_vs()
    }

    /// QEMU `riscv_csrrw_check` under H: existence, read-only, predicates (FP/TVM/VTVM/
    /// sstc/counters) and the H-aware effective privilege check. Failed predicate or
    /// privilege checks raise a virtual instruction fault when V=1 targets an HS/VS CSR.
    fn h_csr_check(&self, addr: CsrAddr, write: bool) -> Result<(), CsrError> {
        let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
        if write && spec.read_only {
            return Err(CsrError::ReadOnly(addr));
        }
        match addr {
            csr::FFLAGS | csr::FRM | csr::FCSR => {
                if !self.fp_enabled() {
                    return Err(CsrError::Illegal(addr));
                }
            }
            a if is_vector_csr(a) => {
                if !self.vector_enabled() {
                    return Err(CsrError::Illegal(a));
                }
            }
            csr::SATP => {
                if self.mode == Privilege::Supervisor
                    && !self.virtual_enabled
                    && self.mstatus & MSTATUS_TVM != 0
                {
                    return Err(CsrError::Illegal(addr));
                }
                if self.mode == Privilege::Supervisor
                    && self.virtual_enabled
                    && self.hstatus & HSTATUS_VTVM != 0
                {
                    return Err(CsrError::VirtualInstruction(addr));
                }
            }
            csr::HGATP
                if self.mode == Privilege::Supervisor
                    && !self.virtual_enabled
                    && self.mstatus & MSTATUS_TVM != 0 =>
            {
                return Err(CsrError::Illegal(addr));
            }
            csr::STIMECMP | csr::VSTIMECMP if self.mode != Privilege::Machine => {
                let tm = (self.mcounteren >> 1) & 1 != 0;
                let stce = self.menvcfg & MENVCFG_STCE != 0;
                if !(tm && stce) {
                    return Err(CsrError::Illegal(addr));
                }
                if self.virtual_enabled {
                    let htm = (self.hcounteren >> 1) & 1 != 0;
                    let hstce = self.henvcfg & HENVCFG_STCE != 0;
                    if !(htm && hstce) {
                        return Err(CsrError::VirtualInstruction(addr));
                    }
                }
            }
            _ => {}
        }
        let bits = addr.bits();
        if (csr::CYCLE.bits()..=0xc12).contains(&bits) {
            let index = u32::from(bits - csr::CYCLE.bits());
            let ct = 1u64 << index;
            if self.mode < Privilege::Machine && self.mcounteren & ct == 0 {
                return Err(CsrError::Illegal(addr));
            }
            if self.virtual_enabled
                && (self.hcounteren & ct == 0
                    || (self.mode == Privilege::User && self.scounteren & ct == 0))
            {
                return Err(CsrError::VirtualInstruction(addr));
            }
            if self.mode == Privilege::User && self.scounteren & ct == 0 {
                return Err(CsrError::Illegal(addr));
            }
        }
        // HS mode acts at effective privilege 2; a CSR's privilege is encoded in bits 9:8.
        let mut effective = self.mode.bits();
        if self.mode == Privilege::Supervisor && !self.virtual_enabled {
            effective = 2;
        }
        let csr_priv = ((bits >> 8) & 0b11) as u8;
        if effective < csr_priv {
            return if csr_priv <= 2 && self.virtual_enabled {
                Err(CsrError::VirtualInstruction(addr))
            } else {
                Err(CsrError::Illegal(addr))
            };
        }
        Ok(())
    }

    /// Read side of the CSRs whose H implementation is QEMU's raw `(new_val, wr_mask)` RMW
    /// handler evaluated with a zero write mask.
    fn h_raw_read(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        let value = match addr {
            csr::MIDELEG => self.mideleg,
            csr::HIDELEG => self.hideleg & VS_DELEGABLE_INTS,
            csr::MIE => self.mie,
            csr::MIP => self.mip_value_h(),
            csr::SIE => self.h_sie_read()?,
            csr::SIP => self.h_sip_read()?,
            csr::HVIP => self.h_hvip_read(false),
            csr::HIP => self.mip_value_h() & HS_MODE_INTERRUPTS,
            csr::HIE => self.mie & HS_MODE_INTERRUPTS,
            csr::HVIEN => self.hvien,
            csr::VSIE => self.h_vsie_read(),
            csr::VSIP => self.h_vsip_read(),
            _ => return Err(CsrError::Unknown(addr)),
        };
        Ok(value)
    }

    /// VS-level `sie` view: delegated local interrupts plus VS-mode bits shifted down.
    fn h_vsie_read(&self) -> u64 {
        let alias = (LOCAL_INTERRUPTS | VS_MODE_INTERRUPTS) & self.hideleg;
        let nalias = LOCAL_INTERRUPTS & (!self.hideleg & self.hvien);
        let r = self.mie & alias;
        let m = (r & !VS_MODE_INTERRUPTS) | ((r & VS_MODE_INTERRUPTS) >> 1);
        m | (self.vsie & nalias)
    }

    /// Bits of the VS-level `sip` view sourced from `hideleg` or `hvien`.
    fn h_vsip_mask(&self) -> u64 {
        (self.hideleg & VS_MODE_INTERRUPTS) | (self.hvien & !self.hideleg)
    }

    /// VS-level `sip` view: VS-mode pending bits shifted down.
    fn h_vsip_read(&self) -> u64 {
        let mask = self.h_vsip_mask();
        let r = self.h_hvip_read(true) & mask;
        (r & !VS_MODE_INTERRUPTS) | ((r & VS_MODE_INTERRUPTS) >> 1)
    }

    /// QEMU `rmw_hvip64` alias/nalias masks for HVIP and VSIP.
    fn h_hvip_alias(&self, is_vsip: bool) -> (u64, u64) {
        let mut alias = (self.hideleg | !self.hvien) | VS_MODE_INTERRUPTS;
        let mut nalias = !self.hideleg & self.hvien;
        if is_vsip {
            alias &= self.hideleg | !VS_MODE_INTERRUPTS;
            nalias &= self.hideleg | self.hvien;
            alias &= self.hideleg | self.hvien;
        }
        (alias, nalias)
    }

    /// HVIP/VSIP read view (alias of mip and hvip storage).
    fn h_hvip_read(&self, is_vsip: bool) -> u64 {
        let (alias, nalias) = self.h_hvip_alias(is_vsip);
        let mip = if is_vsip {
            self.mip_value_h()
        } else {
            self.mip_env_h()
        };
        (mip & alias) | (self.hvip & nalias)
    }

    /// `sie` read under H; VS-mode with `hvictl.VTI` faults even on read.
    fn h_sie_read(&self) -> Result<u64, CsrError> {
        let alias = (S_MODE_INTERRUPTS | LOCAL_INTERRUPTS) & self.mideleg;
        if self.virtual_enabled {
            if self.hvictl & HVICTL_VTI != 0 {
                return Err(CsrError::VirtualInstruction(csr::SIE));
            }
            return Ok(self.h_vsie_read() & alias);
        }
        Ok(self.mie & alias)
    }

    /// `sip` read under H; VS-mode with `hvictl.VTI` faults even on read.
    fn h_sip_read(&self) -> Result<u64, CsrError> {
        let outer = self.mideleg & (S_MODE_INTERRUPTS | LOCAL_INTERRUPTS);
        if self.virtual_enabled {
            if self.hvictl & HVICTL_VTI != 0 {
                return Err(CsrError::VirtualInstruction(csr::SIP));
            }
            return Ok(self.h_vsip_read() & outer);
        }
        let mut alias = (S_MODE_INTERRUPTS | LOCAL_INTERRUPTS) & self.mideleg;
        if self.profile.contains(Extension::Sstc)
            && self.mode == Privilege::Machine
            && self.menvcfg & MENVCFG_STCE != 0
        {
            alias &= !MIP_STIP;
        }
        Ok(self.mip_value_h() & alias & outer)
    }

    /// Execute one raw `(new_val, wr_mask)` H/delegation CSR operation.
    pub(crate) fn h_raw_op(
        &mut self,
        addr: CsrAddr,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<u64, CsrError> {
        let old = match addr {
            csr::MIDELEG => self.h_rmw_mideleg64(new_val, wr_mask),
            csr::HIDELEG => self.h_rmw_hideleg64(new_val, wr_mask),
            csr::MIE => self.h_rmw_mie64(new_val, wr_mask),
            csr::MIP => self.h_rmw_mip64(true, new_val, wr_mask),
            csr::SIE => self.h_rmw_sie64(new_val, wr_mask)?,
            csr::SIP => self.h_rmw_sip64(new_val, wr_mask)?,
            csr::HVIP => self.h_rmw_hvip64(false, new_val, wr_mask),
            csr::HIP => self.h_rmw_hip64(new_val, wr_mask),
            csr::HIE => self.h_rmw_hie64(new_val, wr_mask),
            csr::HVIEN => self.h_rmw_hvien64(new_val, wr_mask),
            csr::VSIE => self.h_rmw_vsie64(new_val, wr_mask),
            csr::VSIP => self.h_rmw_vsip64(new_val, wr_mask),
            _ => return Err(CsrError::Unknown(addr)),
        };
        Ok(old)
    }

    /// Execute a H-aware CSR read-modify-write, returning the local outcome for the
    /// caller to dispatch IMSIC-backed operations to the bus.
    pub(crate) fn h_csr_rmw(
        &mut self,
        addr: CsrAddr,
        new_val: u64,
        wr_mask: u64,
        do_write: bool,
    ) -> Result<AiaOutcome, CsrError> {
        self.h_csr_check(addr, do_write)?;
        let wm = if do_write { wr_mask } else { 0 };
        // QEMU's hvictl.VTI check lives in write_stimecmp, which riscv_csrrw_do64 only
        // calls for a non-zero write mask: a `csrrs`/`csrrc` whose non-x0 source is zero
        // is a plain read of vstimecmp.
        if wm != 0 && addr == csr::STIMECMP && self.virtual_enabled && self.hvictl & HVICTL_VTI != 0
        {
            return Err(CsrError::VirtualInstruction(addr));
        }
        if is_h_aia_csr(addr) {
            return self.h_aia_local_rmw(addr, new_val, wm);
        }
        if is_h_raw_csr(addr) {
            return Ok(AiaOutcome::Done(self.h_raw_op(addr, new_val, wm)?));
        }
        let old = self.h_read_csr_value(addr)?;
        if do_write && wr_mask != 0 {
            let merged = (old & !wr_mask) | (new_val & wr_mask);
            self.h_write_csr_value(addr, merged)?;
        }
        Ok(AiaOutcome::Done(old))
    }

    /// Execute a H-aware CSR read-modify-write locally (fail closed for IMSIC-backed
    /// registers, which have no bus access on this path).
    pub(crate) fn h_csr_op(
        &mut self,
        addr: CsrAddr,
        new_val: u64,
        wr_mask: u64,
        do_write: bool,
    ) -> Result<u64, CsrError> {
        match self.h_csr_rmw(addr, new_val, wr_mask, do_write)? {
            AiaOutcome::Done(v) => Ok(v),
            AiaOutcome::Imsic { virt, .. } => Err(if self.virtual_enabled && virt {
                CsrError::VirtualInstruction(addr)
            } else {
                CsrError::Illegal(addr)
            }),
            AiaOutcome::Vstopi { .. } => Ok(self.h_aia_vstopi_value(None)),
        }
    }

    /// Translate the VS-mode aliases of HS-level AIA CSRs (SISELECT/SIREG/STOPEI).
    fn h_aia_xlate_vs(&self, addr: CsrAddr) -> CsrAddr {
        if !self.virtual_enabled {
            return addr;
        }
        match addr {
            csr::SISELECT => csr::VSISELECT,
            csr::SIREG => csr::VSIREG,
            csr::STOPEI => csr::VSTOPEI,
            _ => addr,
        }
    }

    /// QEMU `rmw_xireg_aia` done-path error: virtual instruction fault when V=1
    /// targets a guest (virtual) indirect register, illegal instruction otherwise.
    fn h_aia_ireg_error(&self, addr: CsrAddr, virt: bool, isel_reserved: bool) -> CsrError {
        if self.virtual_enabled && virt && !isel_reserved {
            CsrError::VirtualInstruction(addr)
        } else {
            CsrError::Illegal(addr)
        }
    }

    /// QEMU `rmw_xtopei` done-path error.
    fn h_aia_topei_error(&self, addr: CsrAddr, virt: bool) -> CsrError {
        if self.virtual_enabled && virt {
            CsrError::VirtualInstruction(addr)
        } else {
            CsrError::Illegal(addr)
        }
    }

    /// QEMU `rmw_xireg_aia`: local iprio access or IMSIC dispatch for the selected
    /// indirect register window.
    fn h_aia_xireg_rmw(
        &mut self,
        addr: CsrAddr,
        eff: CsrAddr,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<AiaOutcome, CsrError> {
        let isel = match eff {
            csr::MIREG => self.miselect,
            csr::SIREG => self.siselect,
            csr::VSIREG => self.vsiselect,
            _ => return Err(CsrError::Unknown(addr)),
        };
        let in_iprio = (ISELECT_IPRIO_FIRST..=ISELECT_IPRIO_LAST).contains(&isel);
        let in_imsic = (ISELECT_IMSIC_FIRST..=ISELECT_IMSIC_LAST).contains(&isel);
        if !in_iprio && !in_imsic {
            return Err(CsrError::Illegal(addr));
        }
        let virt = eff == csr::VSIREG;
        match eff {
            csr::MIREG if !self.profile.contains(Extension::Smaia) => {
                return Err(CsrError::Illegal(addr));
            }
            csr::SIREG | csr::VSIREG if !self.profile.contains(Extension::Ssaia) => {
                return Err(CsrError::Illegal(addr));
            }
            _ => {}
        }
        if in_iprio {
            if virt {
                return Err(self.h_aia_ireg_error(addr, true, false));
            }
            let m_side = eff == csr::MIREG;
            let Some((firq, old)) = self.aia_iprio_old(m_side, isel) else {
                return Err(self.h_aia_ireg_error(addr, false, false));
            };
            if wr_mask != 0 {
                let merged = (old & !wr_mask) | (new_val & wr_mask);
                let ext = if m_side { IRQ_M_EXT } else { IRQ_S_EXT };
                let iprio = if m_side {
                    &mut self.miprio
                } else {
                    &mut self.siprio
                };
                for i in 0..8 {
                    // M/S external IRQ priority is read-only zero in QEMU.
                    if firq + i == ext {
                        continue;
                    }
                    iprio[firq + i] = ((merged >> (8 * i)) & 0xff) as u8;
                }
            }
            return Ok(AiaOutcome::Done(old));
        }
        let privilege = if eff == csr::MIREG {
            Privilege::Machine
        } else {
            Privilege::Supervisor
        };
        let vgein = if virt { self.vgein() } else { 0 };
        if virt && (vgein == 0 || self.geilen < vgein) {
            return Err(self.h_aia_ireg_error(addr, true, false));
        }
        Ok(AiaOutcome::Imsic {
            privilege,
            virt,
            vgein,
            isel,
            new_val,
            wr_mask,
        })
    }

    /// Local H-AIA RMW path (V=1 translates SISELECT/SIREG/STOPEI to their VS CSRs).
    fn h_aia_local_rmw(
        &mut self,
        addr: CsrAddr,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<AiaOutcome, CsrError> {
        let eff = self.h_aia_xlate_vs(addr);
        match eff {
            csr::MISELECT | csr::SISELECT | csr::VSISELECT => {
                let old = match eff {
                    csr::MISELECT => self.miselect,
                    csr::SISELECT => self.siselect,
                    _ => self.vsiselect,
                };
                let m = (wr_mask as u16) & ISELECT_MASK_AIA;
                if m != 0 {
                    match eff {
                        csr::MISELECT => {
                            self.miselect = (self.miselect & !m) | ((new_val as u16) & m);
                        }
                        csr::SISELECT => {
                            self.siselect = (self.siselect & !m) | ((new_val as u16) & m);
                        }
                        _ => {
                            self.vsiselect = (self.vsiselect & !m) | ((new_val as u16) & m);
                        }
                    }
                }
                Ok(AiaOutcome::Done(u64::from(old)))
            }
            csr::MIREG | csr::SIREG | csr::VSIREG => {
                self.h_aia_xireg_rmw(addr, eff, new_val, wr_mask)
            }
            csr::MTOPEI => Ok(AiaOutcome::Imsic {
                privilege: Privilege::Machine,
                virt: false,
                vgein: 0,
                isel: ISELECT_IMSIC_TOPEI,
                new_val,
                wr_mask,
            }),
            csr::STOPEI => Ok(AiaOutcome::Imsic {
                privilege: Privilege::Supervisor,
                virt: false,
                vgein: 0,
                isel: ISELECT_IMSIC_TOPEI,
                new_val,
                wr_mask,
            }),
            csr::VSTOPEI => {
                let vgein = self.vgein();
                if vgein == 0 || self.geilen < vgein {
                    return Err(self.h_aia_topei_error(addr, true));
                }
                Ok(AiaOutcome::Imsic {
                    privilege: Privilege::Supervisor,
                    virt: true,
                    vgein,
                    isel: ISELECT_IMSIC_TOPEI,
                    new_val,
                    wr_mask,
                })
            }
            csr::MTOPI => Ok(AiaOutcome::Done(self.mtopi_value())),
            csr::STOPI => {
                if self.virtual_enabled {
                    Ok(AiaOutcome::Vstopi {
                        query_gein: self.h_aia_vstopi_query_gein(),
                    })
                } else {
                    Ok(AiaOutcome::Done(self.stopi_value()))
                }
            }
            csr::VSTOPI => Ok(AiaOutcome::Vstopi {
                query_gein: self.h_aia_vstopi_query_gein(),
            }),
            _ => Err(CsrError::Unknown(addr)),
        }
    }

    /// Read-only H-AIA path for direct CSR reads (no bus: IMSIC registers fail closed).
    fn h_aia_local_read(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        let eff = self.h_aia_xlate_vs(addr);
        match eff {
            csr::MISELECT => Ok(u64::from(self.miselect)),
            csr::SISELECT => Ok(u64::from(self.siselect)),
            csr::VSISELECT => Ok(u64::from(self.vsiselect)),
            csr::MIREG | csr::SIREG | csr::VSIREG => {
                let isel = match eff {
                    csr::MIREG => self.miselect,
                    csr::SIREG => self.siselect,
                    _ => self.vsiselect,
                };
                let in_iprio = (ISELECT_IPRIO_FIRST..=ISELECT_IPRIO_LAST).contains(&isel);
                let in_imsic = (ISELECT_IMSIC_FIRST..=ISELECT_IMSIC_LAST).contains(&isel);
                if !in_iprio && !in_imsic {
                    return Err(CsrError::Illegal(addr));
                }
                let virt = eff == csr::VSIREG;
                match eff {
                    csr::MIREG if !self.profile.contains(Extension::Smaia) => {
                        return Err(CsrError::Illegal(addr));
                    }
                    csr::SIREG | csr::VSIREG if !self.profile.contains(Extension::Ssaia) => {
                        return Err(CsrError::Illegal(addr));
                    }
                    _ => {}
                }
                if in_iprio {
                    if virt {
                        return Err(self.h_aia_ireg_error(addr, true, false));
                    }
                    let m_side = eff == csr::MIREG;
                    match self.aia_iprio_old(m_side, isel) {
                        Some((_, old)) => Ok(old),
                        None => Err(self.h_aia_ireg_error(addr, false, false)),
                    }
                } else {
                    let vgein = if virt { self.vgein() } else { 0 };
                    if virt && (vgein == 0 || self.geilen < vgein) {
                        Err(self.h_aia_ireg_error(addr, true, false))
                    } else {
                        Err(CsrError::Illegal(addr))
                    }
                }
            }
            csr::MTOPEI | csr::STOPEI => Err(CsrError::Illegal(addr)),
            csr::VSTOPEI => Err(self.h_aia_topei_error(addr, true)),
            csr::MTOPI => Ok(self.mtopi_value()),
            csr::STOPI => {
                if self.virtual_enabled {
                    Ok(self.h_aia_vstopi_value(None))
                } else {
                    Ok(self.stopi_value())
                }
            }
            csr::VSTOPI => Ok(self.h_aia_vstopi_value(None)),
            _ => Err(CsrError::Unknown(addr)),
        }
    }

    /// Guest external interrupt file whose TOPEI `vstopi` should consult, if any.
    fn h_aia_vstopi_query_gein(&self) -> Option<u8> {
        let gein = self.vgein();
        if gein == 0 || gein > self.geilen {
            return None;
        }
        let vsgein = if self.hgeip & (1u64 << gein) != 0 {
            MIP_VSEIP
        } else {
            0
        };
        if self.mie & (self.mip_env_h() | vsgein) & MIP_VSEIP != 0 {
            Some(gein)
        } else {
            None
        }
    }

    /// QEMU `read_vstopi`: select the highest-priority virtual supervisor interrupt
    /// from the guest external file, `hvictl` VTI injection and pending VS interrupts.
    pub(crate) fn h_aia_vstopi_value(&self, topei: Option<u64>) -> u64 {
        let gein = u32::from(self.vgein());
        let hviid = ((self.hvictl >> HVICTL_IID_SHIFT) & 0xfff) as u32;
        let hviprio = (self.hvictl & 0xff) as u32;
        let mut siid = [0u32; 5];
        let mut siprio = [0u32; 5];
        let mut scount = 0usize;
        if gein != 0 {
            let vsgein = if self.hgeip & (1u64 << gein) != 0 {
                MIP_VSEIP
            } else {
                0
            };
            let vseip = self.mie & (self.mip_env_h() | vsgein) & MIP_VSEIP;
            if gein <= u32::from(self.geilen) && vseip != 0 {
                siid[scount] = IRQ_S_EXT as u32;
                siprio[scount] = u32::from(IPRIO_MMAX) + 1;
                if let Some(t) = topei
                    && t != 0
                {
                    siprio[scount] = (t & 0x7ff) as u32;
                }
                scount += 1;
            }
        } else if hviid == IRQ_S_EXT as u32 && hviprio != 0 {
            siid[scount] = IRQ_S_EXT as u32;
            siprio[scount] = hviprio;
            scount += 1;
        }
        if self.hvictl & HVICTL_VTI != 0 {
            if hviid != IRQ_S_EXT as u32 {
                siid[scount] = hviid;
                siprio[scount] = hviprio;
                scount += 1;
            }
        } else {
            let irq = self.vsirq_pending();
            if irq != IRQ_S_EXT as u64 && irq > 0 && irq <= 63 {
                siid[scount] = irq as u32;
                siprio[scount] = u32::from(self.hviprio[irq as usize]);
                scount += 1;
            }
        }
        let mut iid = 0u32;
        let mut iprio = u32::MAX;
        for s in 0..scount {
            if siprio[s] < iprio {
                iid = siid[s];
                iprio = siprio[s];
            }
        }
        if iid != 0 {
            if self.hvictl & HVICTL_IPRIOM != 0 {
                if iprio > u32::from(IPRIO_MMAX) {
                    iprio = u32::from(IPRIO_MMAX);
                }
                if iprio == 0 && default_priority(u64::from(iid)) > IPRIO_DEFAULT_S {
                    iprio = u32::from(IPRIO_MMAX);
                }
            } else {
                iprio = 1;
            }
        } else {
            iprio = 0;
        }
        (u64::from(iid & 0xfff) << 16) | u64::from(iprio)
    }

    fn h_rmw_mideleg64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        let mask = wr_mask & DELEGABLE_INTS;
        let old = self.mideleg;
        self.mideleg = (old & !mask) | (new_val & mask);
        self.mideleg |= HS_MODE_INTERRUPTS;
        old
    }

    fn h_rmw_hideleg64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        let mask = wr_mask & VS_DELEGABLE_INTS;
        let old = self.hideleg & VS_DELEGABLE_INTS;
        self.hideleg = (self.hideleg & !mask) | (new_val & mask);
        old
    }

    fn h_rmw_mie64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        let mask = wr_mask & ALL_INTS;
        let old = self.mie;
        self.mie = (old & !mask) | (new_val & mask);
        old
    }

    /// QEMU `rmw_mip64` with mvien=0: update writable software pending bits,
    /// forbid STIP/VSTIP writes under Sstc+STCE, and report the pre-update level.
    fn h_rmw_mip64(&mut self, include_derived: bool, new_val: u64, wr_mask: u64) -> u64 {
        let mut mask = wr_mask & DELEGABLE_INTS;
        if self.profile.contains(Extension::Sstc)
            && self.mode == Privilege::Machine
            && self.menvcfg & MENVCFG_STCE != 0
        {
            mask &= !MIP_STIP;
            if self.henvcfg & HENVCFG_STCE != 0 {
                mask &= !MIP_VSTIP;
            }
        }
        let mut old = self.mip_env_h();
        // QEMU riscv_cpu_update_mip skips a VSTIP-only write while the virtual timer line
        // is asserted; VSTIP is derived from the timer, not from software storage.
        if mask != 0 && !(mask == MIP_VSTIP && self.vstip_active()) {
            self.mip_sw = (self.mip_sw & !mask) | (new_val & mask);
        }
        if include_derived {
            old |= self.mip_derived_vs();
        }
        old
    }

    fn h_rmw_mvip64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        let mut alias = self.mideleg & (S_MODE_INTERRUPTS | LOCAL_INTERRUPTS);
        if self.profile.contains(Extension::Sstc)
            && self.mode == Privilege::Machine
            && self.menvcfg & MENVCFG_STCE != 0
        {
            alias &= !MIP_STIP;
        }
        let wm = wr_mask & alias & MVIP_WRITABLE_MASK;
        let r = self.h_rmw_mip64(true, new_val, wm);
        r & alias
    }

    /// QEMU `rmw_hvip64`: HVIP itself (is_vsip=false) and the VSIP alias path
    /// (is_vsip=true).
    fn h_rmw_hvip64(&mut self, is_vsip: bool, new_val: u64, wr_mask: u64) -> u64 {
        let (alias, nalias) = self.h_hvip_alias(is_vsip);
        let wm_mip = wr_mask & alias & HVIP_WRITABLE_MASK;
        let wm_hvip = wr_mask & nalias & HVIP_WRITABLE_MASK;
        let ret_mip = self.h_rmw_mip64(is_vsip, new_val, wm_mip);
        let old_hvip = self.hvip;
        if wm_hvip != 0 {
            self.hvip = (self.hvip & !wm_hvip) | (new_val & wm_hvip);
        }
        (ret_mip & alias) | (old_hvip & nalias)
    }

    fn h_rmw_hip64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        let r = self.h_rmw_mip64(true, new_val, wr_mask & HIP_WRITABLE_MASK);
        r & HS_MODE_INTERRUPTS
    }

    fn h_rmw_hie64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        self.h_rmw_mie64(new_val, wr_mask & HS_MODE_INTERRUPTS) & HS_MODE_INTERRUPTS
    }

    fn h_rmw_hvien64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        let mask = wr_mask & HVIEN_WRITABLE_MASK;
        let old = self.hvien;
        self.hvien = (self.hvien & !mask) | (new_val & mask);
        old
    }

    fn h_rmw_vsie64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        let alias = (LOCAL_INTERRUPTS | VS_MODE_INTERRUPTS) & self.hideleg;
        let nalias = LOCAL_INTERRUPTS & (!self.hideleg & self.hvien);
        let nv = shift_vs_up(new_val);
        let wm = shift_vs_up(wr_mask);
        let r = self.h_rmw_mie64(nv, wm & alias);
        let rval_vs = self.vsie & nalias;
        let wm_vsie = wm & nalias;
        self.vsie = (self.vsie & !wm_vsie) | (nv & wm_vsie);
        let mut m = r & alias;
        let vs = m & VS_MODE_INTERRUPTS;
        m = (m & !VS_MODE_INTERRUPTS) | (vs >> 1);
        m | rval_vs
    }

    fn h_rmw_sie64(&mut self, new_val: u64, wr_mask: u64) -> Result<u64, CsrError> {
        let alias = (S_MODE_INTERRUPTS | LOCAL_INTERRUPTS) & self.mideleg;
        if self.virtual_enabled {
            if self.hvictl & HVICTL_VTI != 0 {
                return Err(CsrError::VirtualInstruction(csr::SIE));
            }
            return Ok(self.h_rmw_vsie64(new_val, wr_mask) & alias);
        }
        Ok(self.h_rmw_mie64(new_val, wr_mask & alias) & alias)
    }

    fn h_rmw_vsip64(&mut self, new_val: u64, wr_mask: u64) -> u64 {
        let mask = self.h_vsip_mask();
        let nv = shift_vs_up(new_val);
        let wm = shift_vs_up(wr_mask);
        let r = self.h_rmw_hvip64(true, nv, wm & mask & VSIP_WRITABLE_MASK);
        let m = r & mask;
        (m & !VS_MODE_INTERRUPTS) | ((m & VS_MODE_INTERRUPTS) >> 1)
    }

    fn h_rmw_sip64(&mut self, new_val: u64, wr_mask: u64) -> Result<u64, CsrError> {
        let outer = self.mideleg & (S_MODE_INTERRUPTS | LOCAL_INTERRUPTS);
        if self.virtual_enabled {
            if self.hvictl & HVICTL_VTI != 0 {
                return Err(CsrError::VirtualInstruction(csr::SIP));
            }
            return Ok(self.h_rmw_vsip64(new_val, wr_mask) & outer);
        }
        let mask = self.mideleg & SIP_WRITABLE_MASK;
        Ok(self.h_rmw_mvip64(new_val, wr_mask & mask) & outer)
    }

    /// Read an 8-byte `hviprio1/2` window (rdzero entries read as zero).
    fn h_read_hviprio(&self, first: usize) -> u64 {
        let mut v = 0u64;
        for i in 0..8 {
            let idx = first + i;
            if idx >= HVIPRIO_INDEX2IRQ.len() || HVIPRIO_INDEX2RDZERO[idx] {
                continue;
            }
            v |= u64::from(self.hviprio[HVIPRIO_INDEX2IRQ[idx]]) << (8 * i);
        }
        v
    }

    /// Write an 8-byte `hviprio1/2` window (rdzero entries are forced to zero).
    fn h_write_hviprio(&mut self, first: usize, val: u64) {
        for i in 0..8 {
            let idx = first + i;
            if idx >= HVIPRIO_INDEX2IRQ.len() {
                continue;
            }
            let irq = HVIPRIO_INDEX2IRQ[idx];
            self.hviprio[irq] = if HVIPRIO_INDEX2RDZERO[idx] {
                0
            } else {
                ((val >> (8 * i)) & 0xff) as u8
            };
        }
    }

    /// Read a CSR value under H: H/VS registers, H-relative time/stimecmp and the
    /// virtualized active S-mode bank, falling back to the shared implementation.
    fn h_read_csr_value(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        let value = match addr {
            csr::TIME => {
                if self.virtual_enabled {
                    self.time.wrapping_add(self.htimedelta)
                } else {
                    self.time
                }
            }
            csr::STIMECMP => {
                if self.virtual_enabled {
                    self.vstimecmp
                } else {
                    self.stimecmp
                }
            }
            csr::VSSTATUS => self.vsstatus,
            csr::VSTVEC => self.vstvec,
            csr::VSSCRATCH => self.vsscratch,
            csr::VSEPC => self.vsepc,
            csr::VSCAUSE => self.vscause,
            csr::VSTVAL => self.vstval,
            csr::VSTIMECMP => self.vstimecmp,
            csr::VSATP => self.vsatp,
            csr::HSTATUS => (self.hstatus & !(HSTATUS_VSXL_MASK | HSTATUS_VSBE)) | (2u64 << 32),
            csr::HEDELEG => self.hedeleg,
            csr::HTIMEDELTA => self.htimedelta,
            csr::HCOUNTEREN => self.hcounteren,
            csr::HGEIE => self.hgeie,
            csr::HGEIP => self.hgeip,
            csr::HVICTL => self.hvictl,
            csr::HVIPRIO1 => self.h_read_hviprio(0),
            csr::HVIPRIO2 => self.h_read_hviprio(8),
            csr::HENVCFG => self.henvcfg & (!HENVCFG_CONNECTED | self.menvcfg),
            csr::HTVAL => self.htval,
            csr::HTINST => self.htinst,
            csr::HGATP => self.hgatp,
            csr::MTVAL2 => self.mtval2,
            csr::MTINST => self.mtinst,
            _ => self.read_csr_value(addr)?,
        };
        Ok(value)
    }

    /// Write a CSR value under H (WARL rules; raw RMW CSRs are dispatched before this).
    fn h_write_csr_value(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        match addr {
            csr::MSTATUS => self.h_write_mstatus_value(value),
            csr::SSTATUS => {
                let old = self.mstatus;
                let mut mask = SSTATUS_READ_MASK;
                if value & MSTATUS_UXL_MASK == 0 {
                    mask &= !MSTATUS_UXL_MASK;
                }
                let new = (old & !mask) | (value & mask);
                self.h_write_mstatus_value(new);
            }
            csr::MENVCFG => self.h_write_menvcfg_value(value),
            csr::SATP => self.satp = legalize_xatp(self.satp, value),
            csr::STIMECMP => {
                if self.virtual_enabled {
                    self.vstimecmp = value;
                } else {
                    self.stimecmp = value;
                }
            }
            csr::VSSTATUS => self.write_vsstatus_value(value),
            csr::VSTVEC => {
                if (value & 0b11) < 2 {
                    self.vstvec = value;
                }
            }
            csr::VSSCRATCH => self.vsscratch = value,
            csr::VSEPC => self.vsepc = value,
            csr::VSCAUSE => self.vscause = value,
            csr::VSTVAL => self.vstval = value,
            csr::VSTIMECMP => self.vstimecmp = value,
            csr::VSATP => self.vsatp = legalize_xatp(self.vsatp, value),
            csr::HSTATUS => self.write_hstatus_value(value),
            csr::HEDELEG => self.hedeleg = value & HEDELEG_MASK,
            csr::HTIMEDELTA => self.htimedelta = value,
            csr::HCOUNTEREN => {
                let mask = if self.profile.contains(Extension::Zihpm) {
                    MCOUNTEREN_MASK_SSTC
                } else {
                    MCOUNTEREN_MASK
                };
                self.hcounteren = value & mask;
            }
            csr::HGEIE => {
                // Only GEILEN:1 bits implemented; BIT0 is never implemented.
                let mask = if self.geilen >= 63 {
                    !1u64
                } else {
                    ((1u64 << self.geilen) - 1) << 1
                };
                self.hgeie = value & mask;
            }
            csr::HVICTL => self.hvictl = value & HVICTL_VALID_MASK,
            csr::HVIPRIO1 => self.h_write_hviprio(0, value),
            csr::HVIPRIO2 => self.h_write_hviprio(8, value),
            csr::HENVCFG => self.h_write_henvcfg_value(value),
            csr::HTVAL => self.htval = value,
            csr::HTINST => { /* QEMU write_ignore: keep the trap-written value */ }
            csr::HGATP => self.hgatp = legalize_xatp(self.hgatp, value),
            csr::MTVAL2 => self.mtval2 = value,
            csr::MTINST => self.mtinst = value,
            _ => self.write_csr_value(addr, value)?,
        }
        Ok(())
    }

    /// QEMU `write_mstatus` under H: MPP WARL, UXL/SXL legalize only reserved 3 to 2.
    fn h_write_mstatus_value(&mut self, value: u64) {
        let old = self.mstatus;
        let mut val = value;
        let mpp = (val >> 11) & 0b11;
        if mpp == 2 {
            val = (val & !MSTATUS_MPP_MASK) | (old & MSTATUS_MPP_MASK);
        }
        let mut mask = MSTATUS_WRITE_MASK;
        if val & MSTATUS_UXL_MASK != 0 {
            mask |= MSTATUS_UXL_MASK;
            if (val & MSTATUS_UXL_MASK) == MSTATUS_UXL_MASK {
                val = (val & !MSTATUS_UXL_MASK) | (2u64 << MSTATUS_UXL_SHIFT);
            }
        }
        if val & MSTATUS_SXL_MASK != 0 {
            mask |= MSTATUS_SXL_MASK;
            if (val & MSTATUS_SXL_MASK) == MSTATUS_SXL_MASK {
                val = (val & !MSTATUS_SXL_MASK) | (2u64 << MSTATUS_SXL_SHIFT);
            }
        }
        let mut new = (old & !mask) | (val & mask);
        new &= !MSTATUS_SD;
        self.mstatus = new;
    }

    fn write_vsstatus_value(&mut self, value: u64) {
        let mut mask = u64::MAX;
        let mut val = value;
        if val & MSTATUS_UXL_MASK == 0 {
            mask &= !MSTATUS_UXL_MASK;
        } else if (val & MSTATUS_UXL_MASK) == MSTATUS_UXL_MASK {
            val = (val & !MSTATUS_UXL_MASK) | (2u64 << MSTATUS_UXL_SHIFT);
        }
        if self.henvcfg & HENVCFG_DTE != 0 {
            if val & MSTATUS_SDT != 0 {
                val &= !MSTATUS_SIE;
            }
        } else {
            val &= !MSTATUS_SDT;
        }
        self.vsstatus = (self.vsstatus & !mask) | (val & mask);
    }

    fn write_hstatus_value(&mut self, value: u64) {
        // No Svukte/Ssnpm in this profile: HUKTE and HUPMM are read-only zero.
        let mask = !(HSTATUS_HUKTE | HSTATUS_HUPMM);
        self.hstatus = (self.hstatus & !mask) | (value & mask);
    }

    fn h_write_henvcfg_value(&mut self, value: u64) {
        let mask = HENVCFG_MASK | (self.menvcfg & HENVCFG_CONNECTED);
        self.henvcfg = value & mask;
        if self.henvcfg & HENVCFG_DTE == 0 {
            self.vsstatus &= !MSTATUS_SDT;
        }
    }

    /// QEMU `write_menvcfg` with the RV64 connected-field chain to `henvcfg`.
    fn h_write_menvcfg_value(&mut self, value: u64) {
        let mut mask = HENVCFG_MASK;
        if self.profile.contains(Extension::Sstc) {
            mask |= MENVCFG_STCE;
        }
        if self.profile.contains(Extension::Svadu) && !self.profile.contains(Extension::Svade) {
            mask |= MENVCFG_ADUE;
        }
        if self.profile.contains(Extension::Svpbmt) {
            mask |= MENVCFG_PBMTE;
        }
        if value & HENVCFG_DTE == 0 {
            self.mstatus &= !MSTATUS_SDT;
        }
        let old_stce = self.menvcfg & MENVCFG_STCE != 0;
        let new = value & mask;
        if self.profile.contains(Extension::Sstc) && old_stce != (new & MENVCFG_STCE != 0) {
            self.mip_sw &= !MIP_STIP;
        }
        self.menvcfg = new;
        let cur = self.henvcfg;
        self.h_write_henvcfg_value(cur);
    }

    /// Transform a faulting instruction for htinst/mtinst (QEMU `riscv_transformed_insn`):
    /// expand a compressed load/store into its 32-bit form (clearing bit 1 to mark the 16-bit
    /// origin), zero the base offset field, then place `taddr - (base + imm)` masked to the
    /// access size into the rs1 field. Non-memory instructions and fetches yield 0.
    fn h_transformed_insn(&self, insn: u64, taddr: u64) -> u64 {
        let mut xinsn = 0u64;
        let mut access_rs1 = 0u32;
        let mut access_imm = 0u64;
        let mut access_size = 0u64;
        if insn & 0x3 != 0x3 {
            let c = insn & 0xffff;
            let op = c & 0x3;
            let func = (c >> 13) & 0x7;
            let rs1s = 8 + ((c >> 7) & 0x7);
            let rs2s = 8 + ((c >> 2) & 0x7);
            let rd = (c >> 7) & 0x1f;
            let rs2 = (c >> 2) & 0x1f;
            let ld_imm = (((c >> 10) & 0x7) << 3) | (((c >> 5) & 0x3) << 6);
            let lw_imm = (((c >> 6) & 1) << 2) | (((c >> 10) & 0x7) << 3) | (((c >> 5) & 1) << 6);
            let lwsp_imm =
                (((c >> 4) & 0x7) << 2) | (((c >> 12) & 1) << 5) | (((c >> 2) & 0x3) << 6);
            let ldsp_imm =
                (((c >> 5) & 0x3) << 3) | (((c >> 12) & 1) << 5) | (((c >> 2) & 0x7) << 6);
            let swsp_imm = (((c >> 9) & 0xf) << 2) | (((c >> 7) & 0x3) << 6);
            let sdsp_imm = (((c >> 10) & 0x7) << 3) | (((c >> 7) & 0x7) << 6);
            match (op, func) {
                (0, 1) => {
                    // C.FLD
                    xinsn = 0x3007 | (rs2s << 7);
                    access_rs1 = rs1s as u32;
                    access_imm = ld_imm;
                    access_size = 8;
                }
                (0, 2) => {
                    // C.LW
                    xinsn = 0x2003 | (rs2s << 7);
                    access_rs1 = rs1s as u32;
                    access_imm = lw_imm;
                    access_size = 4;
                }
                (0, 3) => {
                    // C.LD (RV64)
                    xinsn = 0x3003 | (rs2s << 7);
                    access_rs1 = rs1s as u32;
                    access_imm = ld_imm;
                    access_size = 8;
                }
                (0, 5) => {
                    // C.FSD
                    xinsn = 0x3027 | (rs2s << 20);
                    access_rs1 = rs1s as u32;
                    access_imm = ld_imm;
                    access_size = 8;
                }
                (0, 6) => {
                    // C.SW
                    xinsn = 0x2023 | (rs2s << 20);
                    access_rs1 = rs1s as u32;
                    access_imm = lw_imm;
                    access_size = 4;
                }
                (0, 7) => {
                    // C.SD (RV64)
                    xinsn = 0x3023 | (rs2s << 20);
                    access_rs1 = rs1s as u32;
                    access_imm = ld_imm;
                    access_size = 8;
                }
                (2, 1) => {
                    // C.FLDSP
                    xinsn = 0x3007 | (rd << 7);
                    access_rs1 = 2;
                    access_imm = ldsp_imm;
                    access_size = 8;
                }
                (2, 2) => {
                    // C.LWSP
                    xinsn = 0x2003 | (rd << 7);
                    access_rs1 = 2;
                    access_imm = lwsp_imm;
                    access_size = 4;
                }
                (2, 3) => {
                    // C.LDSP (RV64)
                    xinsn = 0x3003 | (rd << 7);
                    access_rs1 = 2;
                    access_imm = ldsp_imm;
                    access_size = 8;
                }
                (2, 5) => {
                    // C.FSDSP
                    xinsn = 0x3027 | (rs2 << 20);
                    access_rs1 = 2;
                    access_imm = sdsp_imm;
                    access_size = 8;
                }
                (2, 6) => {
                    // C.SWSP
                    xinsn = 0x2023 | (rs2 << 20);
                    access_rs1 = 2;
                    access_imm = swsp_imm;
                    access_size = 4;
                }
                (2, 7) => {
                    // C.SDSP (RV64)
                    xinsn = 0x3023 | (rs2 << 20);
                    access_rs1 = 2;
                    access_imm = sdsp_imm;
                    access_size = 8;
                }
                _ => {}
            }
            // Bit 1 clear marks the transformed instruction as originally 16-bit.
            xinsn &= !0x2;
        } else {
            let insn32 = insn as u32;
            match insn32 & 0x7f {
                0x2f => {
                    // ATOMIC (LR/SC/AMO)
                    xinsn = u64::from(insn32);
                    access_rs1 = (insn32 >> 15) & 0x1f;
                    access_size = 1u64 << ((insn32 >> 12) & 0x7);
                }
                0x03 | 0x07 => {
                    // LOAD / FP_LOAD: clear the I-immediate field.
                    xinsn = u64::from(insn32 & !(0xfff << 20));
                    access_rs1 = (insn32 >> 15) & 0x1f;
                    access_imm = sign_extend(u64::from(insn32 >> 20), 12) as u64;
                    access_size = 1u64 << ((insn32 >> 12) & 0x7);
                }
                0x23 | 0x27 => {
                    // STORE / FP_STORE: clear the S-immediate fields.
                    xinsn = u64::from(insn32 & !((0x1f << 7) | (0x7f << 25)));
                    access_rs1 = (insn32 >> 15) & 0x1f;
                    let lo = u64::from((insn32 >> 7) & 0x1f);
                    let hi = (sign_extend(u64::from(insn32 >> 25), 7) as u64) << 5;
                    access_imm = lo | hi;
                    access_size = 1u64 << ((insn32 >> 12) & 0x7);
                }
                0x73 => {
                    // SYSTEM: HLV/HSV family (QEMU OPC_RISC_HLVHSV = 0x4073).
                    if insn32 & (0x7f | (0x7 << 12)) == 0x4073 {
                        xinsn = u64::from(insn32);
                        access_rs1 = (insn32 >> 15) & 0x1f;
                        let w = ((insn32 >> 25) >> 1) & 0x3;
                        access_size = 1u64 << (1u64 << w);
                    }
                }
                _ => {}
            }
        }
        if access_size != 0 {
            let base = self
                .read_x(Reg::X(access_rs1 as u8))
                .wrapping_add(access_imm);
            let offset = taddr.wrapping_sub(base) & (access_size - 1);
            xinsn = (xinsn & !(0x1f << 15)) | ((offset & 0x1f) << 15);
        }
        xinsn
    }

    /// QEMU `riscv_cpu_swap_hypervisor_regs`: move the active S-mode CSR bank between the
    /// HS and VS banks based on `virtual_enabled` (the flag itself is not changed).
    fn swap_hypervisor_regs(&mut self) {
        let mask = MSTATUS_MXR
            | MSTATUS_SUM
            | MSTATUS_SPP
            | MSTATUS_SPIE
            | MSTATUS_SIE
            | MSTATUS_UXL_MASK
            | MSTATUS_VS
            | MSTATUS_FS_MASK;
        if self.virtual_enabled {
            self.vsstatus = self.mstatus & mask;
            self.mstatus = (self.mstatus & !mask) | self.mstatus_hs;
            self.vstvec = self.stvec;
            self.stvec = self.stvec_hs;
            self.vsscratch = self.sscratch;
            self.sscratch = self.sscratch_hs;
            self.vsepc = self.sepc;
            self.sepc = self.sepc_hs;
            self.vscause = self.scause;
            self.scause = self.scause_hs;
            self.vstval = self.stval;
            self.stval = self.stval_hs;
            self.vsatp = self.satp;
            self.satp = self.satp_hs;
        } else {
            self.mstatus_hs = self.mstatus & mask;
            self.mstatus = (self.mstatus & !mask) | self.vsstatus;
            self.stvec_hs = self.stvec;
            self.stvec = self.vstvec;
            self.sscratch_hs = self.sscratch;
            self.sscratch = self.vsscratch;
            self.sepc_hs = self.sepc;
            self.sepc = self.vsepc;
            self.scause_hs = self.scause;
            self.scause = self.vscause;
            self.stval_hs = self.stval;
            self.stval = self.vstval;
            self.satp_hs = self.satp;
            self.satp = self.vsatp;
        }
    }

    /// QEMU `do_interrupt` under H: choose the target privilege/virtualization, swap the
    /// HS/VS CSR banks, fill the trap CSRs (htval/htinst/mtval2/mtinst/GVA/MPV/SPV/SPVP)
    /// and clear transient translation latches.
    fn h_enter_trap(&mut self, async_: bool, cause: u64, tval: u64, epc: u64) -> Privilege {
        let prev_virt = self.virtual_enabled;
        let prev_priv = self.mode;
        let deleg = if async_ { self.mideleg } else { self.medeleg };
        let hdeleg = if async_ { self.hideleg } else { self.hedeleg };
        let to_s = prev_priv <= Privilege::Supervisor && cause < 64 && ((deleg >> cause) & 1) != 0;
        let vsmode_exc = prev_virt && cause < 64 && ((hdeleg >> cause) & 1) != 0;
        let mut write_gva = false;
        let mut tinst = 0u64;
        if !async_ {
            let addr_class = matches!(cause, 4 | 5 | 6 | 7 | 13 | 15 | 21 | 23);
            let inst_class = matches!(cause, 0 | 1 | 12 | 20);
            if addr_class {
                write_gva = self.two_stage_lookup;
                if self.two_stage_indirect_lookup {
                    tinst = 0x3000 | if cause == 23 { 0x20 } else { 0 };
                } else {
                    tinst = self.h_transformed_insn(self.bins, tval);
                }
            } else if inst_class {
                write_gva = self.two_stage_lookup;
                if self.two_stage_indirect_lookup {
                    tinst = 0x3000;
                }
            }
        }
        if to_s {
            let mut cause = cause;
            let mut htval = 0u64;
            let mut virt_out = prev_virt;
            if vsmode_exc {
                if async_ && matches!(cause, 2 | 6 | 10) {
                    cause -= 1;
                }
                write_gva = false;
            } else if prev_virt {
                self.swap_hypervisor_regs();
                self.hstatus = (self.hstatus & !(HSTATUS_SPVP | HSTATUS_SPV))
                    | if prev_priv == Privilege::Supervisor {
                        HSTATUS_SPVP
                    } else {
                        0
                    }
                    | HSTATUS_SPV;
                htval = self.guest_phys_fault_addr;
                virt_out = false;
            } else {
                self.hstatus &= !HSTATUS_SPV;
                htval = self.guest_phys_fault_addr;
                virt_out = false;
            }
            if write_gva {
                self.hstatus |= HSTATUS_GVA;
            } else {
                self.hstatus &= !HSTATUS_GVA;
            }
            let old = self.mstatus;
            let old_sie = old & MSTATUS_SIE != 0;
            let mut new = old & !(MSTATUS_SIE | MSTATUS_SPIE | MSTATUS_SPP);
            if old_sie {
                new |= MSTATUS_SPIE;
            }
            if prev_priv == Privilege::Supervisor {
                new |= MSTATUS_SPP;
            }
            self.mstatus = new;
            self.scause = cause | if async_ { 1u64 << 63 } else { 0 };
            self.sepc = epc & self.epc_mask;
            self.stval = tval;
            self.htval = htval;
            self.htinst = tinst;
            self.mode = Privilege::Supervisor;
            self.virtual_enabled = virt_out;
            self.pc = trap_vector(self.stvec, cause, async_);
            self.reservation = None;
            self.two_stage_lookup = false;
            self.two_stage_indirect_lookup = false;
            return Privilege::Supervisor;
        }
        if prev_virt {
            self.swap_hypervisor_regs();
        }
        let mut ms = self.mstatus;
        if prev_virt {
            ms |= MSTATUS_MPV;
            if tval != 0 {
                ms |= MSTATUS_GVA;
            }
        } else {
            ms &= !MSTATUS_MPV;
        }
        self.mtval2 = self.guest_phys_fault_addr;
        let old_mie = ms & MSTATUS_MIE != 0;
        let mut new = ms & !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP_MASK);
        if old_mie {
            new |= MSTATUS_MPIE;
        }
        new |= match prev_priv {
            Privilege::User => MSTATUS_MPP_U,
            Privilege::Supervisor => MSTATUS_MPP_S,
            Privilege::Machine => MSTATUS_MPP_MACHINE,
        };
        self.mstatus = new;
        self.mcause = cause | if async_ { 1u64 << 63 } else { 0 };
        self.mepc = epc & self.epc_mask;
        self.mtval = tval;
        self.mtinst = tinst;
        self.mode = Privilege::Machine;
        self.virtual_enabled = false;
        self.pc = trap_vector(self.mtvec, cause, async_);
        self.reservation = None;
        self.two_stage_lookup = false;
        self.two_stage_indirect_lookup = false;
        Privilege::Machine
    }

    /// H-aware interrupt selection (QEMU `riscv_cpu_local_irq_pending`): M-level group,
    /// then HS-level group, then VS-level group with delegated VS bits shifted down and
    /// mapped back to supervisor cause numbers on delivery.
    fn h_pending_interrupt(&self) -> Option<u64> {
        let pending = self.mip_value_h() & self.mie;
        let (mie_en, hsie_en, vsie_en) = if self.virtual_enabled {
            (
                true,
                true,
                self.mode < Privilege::Supervisor
                    || (self.mode == Privilege::Supervisor && self.mstatus & MSTATUS_SIE != 0),
            )
        } else {
            (
                self.mode < Privilege::Machine
                    || (self.mode == Privilege::Machine && self.mstatus & MSTATUS_MIE != 0),
                self.mode < Privilege::Supervisor
                    || (self.mode == Privilege::Supervisor && self.mstatus & MSTATUS_SIE != 0),
                false,
            )
        };
        let smaia = self.profile.contains(Extension::Smaia);
        let ssaia = self.profile.contains(Extension::Ssaia);
        if mie_en {
            let m = pending & !self.mideleg;
            if m != 0 {
                let irq = pending_to_irq(m, &self.miprio, IRQ_M_EXT, IPRIO_DEFAULT_M, smaia);
                return if irq != 0 { Some(irq) } else { None };
            }
        }
        if hsie_en {
            let h = pending & self.mideleg & !self.hideleg;
            if h != 0 {
                let irq = pending_to_irq(h, &self.siprio, IRQ_S_EXT, IPRIO_DEFAULT_S, ssaia);
                return if irq != 0 { Some(irq) } else { None };
            }
        }
        if vsie_en {
            let d = self.vs_pending_mask();
            if d != 0 {
                let virq = pending_to_irq(d, &self.hviprio, IRQ_S_EXT, IPRIO_DEFAULT_S, ssaia);
                if virq == 0 {
                    return None;
                }
                return Some(if virq > 12 && virq <= 63 {
                    virq
                } else {
                    virq + 1
                });
            }
        }
        None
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
    #[inline]
    pub(crate) fn pending_interrupt(&self) -> Option<u64> {
        if self.profile.contains(Extension::H) {
            return self.h_pending_interrupt();
        }
        if self.mie == 0 {
            return None;
        }
        let pending = self.mip_value() & self.mie;
        if pending == 0 {
            return None;
        }
        let m_enabled = self.mode < Privilege::Machine
            || (self.mode == Privilege::Machine && self.mstatus & MSTATUS_MIE != 0);
        let s_enabled = self.mode < Privilege::Supervisor
            || (self.mode == Privilege::Supervisor && self.mstatus & MSTATUS_SIE != 0);
        if m_enabled {
            let m = pending & !self.mideleg;
            if self.profile.contains(Extension::Smaia) {
                if m != 0 {
                    let irq = pending_to_irq(m, &self.miprio, IRQ_M_EXT, IPRIO_DEFAULT_M, true);
                    return if irq != 0 { Some(irq) } else { None };
                }
            } else {
                let m = m & 0xAAA; // causes 1, 3, 5, 7, 9, 11
                if m != 0 {
                    return Some(u64::from(m.trailing_zeros()));
                }
            }
        }
        if s_enabled {
            if self.profile.contains(Extension::Ssaia) {
                let s = pending & self.mideleg;
                if s != 0 {
                    let irq = pending_to_irq(s, &self.siprio, IRQ_S_EXT, IPRIO_DEFAULT_S, true);
                    return if irq != 0 { Some(irq) } else { None };
                }
            } else {
                let s = pending & self.mideleg & S_INTERRUPT_MASK;
                if s != 0 {
                    return Some(u64::from(s.trailing_zeros()));
                }
            }
        }
        None
    }

    /// Read a local AIA indirect register (`mireg`/`sireg` iprio range) with no side effects.
    fn aia_reg_read(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        let m_side = addr == csr::MIREG;
        let isel = if m_side { self.miselect } else { self.siselect };
        match self.aia_iprio_old(m_side, isel) {
            Some((_, old)) => Ok(old),
            None => Err(CsrError::Illegal(addr)),
        }
    }

    fn aia_reg_write(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        match self.aia_local_rmw(addr, value, u64::MAX)? {
            AiaOutcome::Done(_) => Ok(()),
            AiaOutcome::Imsic { .. } | AiaOutcome::Vstopi { .. } => Err(CsrError::Illegal(addr)),
        }
    }

    /// Decode an `iprio` register (RV64: even isel, eight 8-bit priorities) and return its
    /// window index plus current value; `None` for an odd/reserved isel.
    fn aia_iprio_old(&self, m_side: bool, isel: u16) -> Option<(usize, u64)> {
        if !(ISELECT_IPRIO_FIRST..=ISELECT_IPRIO_LAST).contains(&isel) || isel & 1 != 0 {
            return None;
        }
        let firq = ((isel as usize - ISELECT_IPRIO_FIRST as usize) / 2) * 8;
        let iprio = if m_side { &self.miprio } else { &self.siprio };
        let mut old = 0u64;
        for i in 0..8 {
            old |= u64::from(iprio[firq + i]) << (8 * i);
        }
        Some((firq, old))
    }

    /// Execute an AIA CSR read-modify-write for one CSR instruction.
    ///
    /// Mirrors QEMU's `rmw_xiselect`/`rmw_xireg_aia`/`rmw_xtopei`/`read_mtopi` raw
    /// `(new_val, wr_mask)` interface: local registers (select, iprio, topi) complete here,
    /// while IMSIC-backed registers are returned as [`AiaOutcome::Imsic`] for the bus to
    /// dispatch to the hart's IMSIC.
    pub(crate) fn aia_rmw(
        &mut self,
        addr: CsrAddr,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<AiaOutcome, CsrError> {
        let spec = csr::lookup_profile(addr, self.profile).ok_or(CsrError::Unknown(addr))?;
        if self.mode < spec.min_priv {
            return Err(CsrError::Privilege(addr));
        }
        // Read-only (MTOPI/STOPI) only rejects a write; a pure read (wr_mask=0) is legal.
        // `exec` additionally traps a write-intent instruction whose source value is zero.
        if spec.read_only && wr_mask != 0 {
            return Err(CsrError::ReadOnly(addr));
        }
        self.aia_local_rmw(addr, new_val, wr_mask)
    }

    fn aia_local_rmw(
        &mut self,
        addr: CsrAddr,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<AiaOutcome, CsrError> {
        match addr {
            csr::MISELECT => {
                let old = u64::from(self.miselect);
                if wr_mask != 0 {
                    let m = (wr_mask as u16) & ISELECT_MASK_AIA;
                    self.miselect = (self.miselect & !m) | ((new_val as u16) & m);
                }
                Ok(AiaOutcome::Done(old))
            }
            csr::SISELECT => {
                let old = u64::from(self.siselect);
                if wr_mask != 0 {
                    let m = (wr_mask as u16) & ISELECT_MASK_AIA;
                    self.siselect = (self.siselect & !m) | ((new_val as u16) & m);
                }
                Ok(AiaOutcome::Done(old))
            }
            csr::MIREG | csr::SIREG => {
                let m_side = addr == csr::MIREG;
                let isel = if m_side { self.miselect } else { self.siselect };
                if (ISELECT_IPRIO_FIRST..=ISELECT_IPRIO_LAST).contains(&isel) {
                    let Some((firq, old)) = self.aia_iprio_old(m_side, isel) else {
                        return Err(CsrError::Illegal(addr));
                    };
                    if wr_mask != 0 {
                        let merged = (old & !wr_mask) | (new_val & wr_mask);
                        let ext = if m_side { IRQ_M_EXT } else { IRQ_S_EXT };
                        let iprio = if m_side {
                            &mut self.miprio
                        } else {
                            &mut self.siprio
                        };
                        for i in 0..8 {
                            // M/S external IRQ priority is read-only zero in QEMU.
                            if firq + i == ext {
                                continue;
                            }
                            iprio[firq + i] = ((merged >> (8 * i)) & 0xff) as u8;
                        }
                    }
                    Ok(AiaOutcome::Done(old))
                } else if (ISELECT_IMSIC_FIRST..=ISELECT_IMSIC_LAST).contains(&isel) {
                    Ok(AiaOutcome::Imsic {
                        privilege: if m_side {
                            Privilege::Machine
                        } else {
                            Privilege::Supervisor
                        },
                        virt: false,
                        vgein: 0,
                        isel,
                        new_val,
                        wr_mask,
                    })
                } else {
                    Err(CsrError::Illegal(addr))
                }
            }
            csr::MTOPEI => Ok(AiaOutcome::Imsic {
                privilege: Privilege::Machine,
                virt: false,
                vgein: 0,
                isel: ISELECT_IMSIC_TOPEI,
                new_val,
                wr_mask,
            }),
            csr::STOPEI => Ok(AiaOutcome::Imsic {
                privilege: Privilege::Supervisor,
                virt: false,
                vgein: 0,
                isel: ISELECT_IMSIC_TOPEI,
                new_val,
                wr_mask,
            }),
            csr::MTOPI => Ok(AiaOutcome::Done(self.mtopi_value())),
            csr::STOPI => Ok(AiaOutcome::Done(self.stopi_value())),
            _ => Err(CsrError::Unknown(addr)),
        }
    }

    fn mtopi_value(&self) -> u64 {
        let irq = self.mirq_pending();
        if irq == 0 || irq > 63 {
            return 0;
        }
        let mut iprio = self.miprio[irq as usize];
        if iprio == 0 && default_priority(irq) > IPRIO_DEFAULT_M {
            iprio = IPRIO_MMAX;
        }
        ((irq & 0xfff) << 16) | u64::from(iprio)
    }

    fn stopi_value(&self) -> u64 {
        let irq = self.sirq_pending();
        if irq == 0 || irq > 63 {
            return 0;
        }
        let mut iprio = self.siprio[irq as usize];
        if iprio == 0 && default_priority(irq) > IPRIO_DEFAULT_S {
            iprio = IPRIO_MMAX;
        }
        ((irq & 0xfff) << 16) | u64::from(iprio)
    }

    /// QEMU `riscv_cpu_mirq_pending`: non-delegated pending interrupts with H bits excluded.
    fn mirq_pending(&self) -> u64 {
        let pending = self.mip_value_h() & self.mie;
        let m = pending & !self.mideleg & !MIP_H_EXCLUDE;
        pending_to_irq(
            m,
            &self.miprio,
            IRQ_M_EXT,
            IPRIO_DEFAULT_M,
            self.profile.contains(Extension::Smaia),
        )
    }

    /// QEMU `riscv_cpu_sirq_pending`: HS-level delegated pending interrupts.
    fn sirq_pending(&self) -> u64 {
        let pending = self.mip_value_h() & self.mie;
        let s = pending & self.mideleg & !self.hideleg;
        pending_to_irq(
            s,
            &self.siprio,
            IRQ_S_EXT,
            IPRIO_DEFAULT_S,
            self.profile.contains(Extension::Ssaia),
        )
    }

    /// Pending VS-level interrupt bits: delegated VS bits shifted down plus hvip/hvien
    /// injected bits enabled by vsie.
    fn vs_pending_mask(&self) -> u64 {
        let pending = self.mip_value_h() & self.mie;
        let mut d = pending & self.mideleg & self.hideleg;
        let vsbits = d & VS_MODE_INTERRUPTS;
        d = (d & !VS_MODE_INTERRUPTS) | (vsbits >> 1);
        d | (self.hvip & self.hvien & !self.hideleg & self.vsie)
    }

    /// QEMU `riscv_cpu_vsirq_pending`: pending virtual supervisor interrupts.
    fn vsirq_pending(&self) -> u64 {
        pending_to_irq(
            self.vs_pending_mask(),
            &self.hviprio,
            IRQ_S_EXT,
            IPRIO_DEFAULT_S,
            self.profile.contains(Extension::Ssaia),
        )
    }

    /// Enter an asynchronous trap for interrupt cause code (without the interrupt bit).
    /// S-level delegated interrupts target S; M-level interrupts target M. The target PC
    /// honours direct/vectored mode (vectored interrupt target = BASE + 4*code).
    pub(crate) fn enter_interrupt(&mut self, code: u64) -> Privilege {
        if self.profile.contains(Extension::H) {
            return self.h_enter_trap(true, code, 0, self.pc);
        }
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
        if self.profile.contains(Extension::H) {
            return self.h_enter_trap(false, cause, tval, epc);
        }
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
        if self.profile.contains(Extension::H) {
            let retpc = self.mepc & self.epc_mask;
            let old = self.mstatus;
            let target = Privilege::from_bits(((old & MSTATUS_MPP_MASK) >> 11) as u8)
                .unwrap_or(Privilege::Machine);
            let prev_virt = old & MSTATUS_MPV != 0 && target != Privilege::Machine;
            let mpie = old & MSTATUS_MPIE != 0;
            let mut new = old & !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP_MASK | MSTATUS_MPV);
            if mpie {
                new |= MSTATUS_MIE;
            }
            new |= MSTATUS_MPIE | MSTATUS_MPP_U;
            if target != Privilege::Machine {
                new &= !MSTATUS_MPRV;
            }
            self.mstatus = new;
            if prev_virt {
                self.swap_hypervisor_regs();
            }
            self.mode = target;
            self.virtual_enabled = prev_virt;
            self.reservation = None;
            return retpc;
        }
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
        if self.profile.contains(Extension::H) {
            let retpc = self.sepc & self.epc_mask;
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
            let mut prev_virt = self.virtual_enabled;
            if !self.virtual_enabled {
                prev_virt = self.hstatus & HSTATUS_SPV != 0;
                self.hstatus &= !HSTATUS_SPV;
                if prev_virt {
                    self.swap_hypervisor_regs();
                }
            }
            self.mode = target;
            self.virtual_enabled = prev_virt;
            self.reservation = None;
            return retpc;
        }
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

/// QEMU `riscv_cpu_pending_to_irq`: lowest pending cause without AIA, otherwise the
/// priority-ordered highest-priority cause (ties go to the higher interrupt number).
/// Returns 0 when nothing is pending (or only bit 0, which is never a valid cause).
fn pending_to_irq(
    pending: u64,
    iprio: &[u8; 64],
    extirq: usize,
    extirq_def_prio: u8,
    aia_enabled: bool,
) -> u64 {
    if pending == 0 {
        return 0;
    }
    let mut irq = pending.trailing_zeros() as usize;
    if !aia_enabled {
        return irq as u64;
    }
    let mut pending = pending >> irq;
    let mut best_irq = 0u64;
    let mut best_prio = u32::MAX;
    while pending != 0 {
        let mut prio = u32::from(iprio[irq]);
        if prio == 0 {
            if irq == extirq {
                prio = u32::from(extirq_def_prio);
            } else if default_priority(irq as u64) < extirq_def_prio {
                prio = 1;
            } else {
                prio = u32::from(IPRIO_MMAX);
            }
        }
        if pending & 1 != 0 && prio <= best_prio {
            best_irq = irq as u64;
            best_prio = prio;
        }
        irq += 1;
        pending >>= 1;
    }
    best_irq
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

/// WFI legality under H (QEMU `helper_wfi` with RVS present): the illegal-instruction
/// check runs before the virtual-instruction check, so VS-mode WFI with mstatus.TW set is
/// illegal while VU-mode WFI and VS-mode WFI with hstatus.VTW raise a virtual-instruction
/// trap. `None` means legal (modeled as a NOP).
pub(crate) fn wfi_trap_h(
    mode: Privilege,
    mstatus: u64,
    hstatus: u64,
    virt: bool,
) -> Option<TrapCause> {
    let tw = mstatus & MSTATUS_TW != 0;
    if (mode == Privilege::Supervisor && tw) || (mode == Privilege::User && !virt) {
        Some(TrapCause::IllegalInstruction)
    } else if virt && (mode == Privilege::User || hstatus & HSTATUS_VTW != 0) {
        Some(TrapCause::VirtualInstruction)
    } else {
        None
    }
}

/// Sign-extend the low `bits` bits of `value` to a signed 64-bit value.
fn sign_extend(value: u64, bits: u32) -> i64 {
    let shift = 64 - bits;
    ((value << shift) as i64) >> shift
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
        // senvcfg: QEMU 11.1.3 write mask FIOM|CBIE|CBCFE|CBZE; U-mode raises privilege.
        assert_eq!(s.csr_read(csr::SENVCFG).unwrap(), 0);
        s.csr_write(csr::SENVCFG, !0).unwrap();
        assert_eq!(s.csr_read(csr::SENVCFG).unwrap(), SENVCFG_MASK);
        s.mode = Privilege::User;
        assert_eq!(
            s.csr_read(csr::SENVCFG),
            Err(CsrError::Privilege(csr::SENVCFG))
        );
        assert_eq!(
            s.csr_write(csr::SENVCFG, 0),
            Err(CsrError::Privilege(csr::SENVCFG))
        );
        s.mode = Privilege::Supervisor;
        assert_eq!(s.csr_read(csr::SIE).unwrap(), 0);
        assert_eq!(s.csr_read(csr::SIP).unwrap(), 0);
        s.csr_write(csr::SIE, !0).unwrap();
        assert_eq!(s.csr_read(csr::SIE).unwrap(), 0);
    }

    #[test]
    fn satp_warl_accepts_bare_sv39_sv48_sv57() {
        let mut s = state();
        // WARL: mode 0 (Bare), 8 (Sv39), 9 (Sv48), 10 (Sv57); reserved modes are rejected
        // and an ignored write leaves the previous value.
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

    // ---- sstc profile: Sstc + Zicntr + Zihpm (ADR 0015) --------------------------------

    fn sstc_state() -> State {
        State::new(
            0x8000_0000,
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm(),
        )
    }

    #[test]
    fn frozen_profile_keeps_sstc_csrs_unknown_and_masks_frozen() {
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

    fn svadu_state() -> State {
        State::new(
            0x8000_0000,
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu(),
        )
    }

    #[test]
    fn svadu_menvcfg_reset_and_adue_warl_match_qemu_probe() {
        let mut s = svadu_state();
        // evidence/log/svadu/qemu-svadu-probe.log: svadu=true reset=0x2000_0000_0000_0000.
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
        // ADUE is svadu-only: the sstc and base profiles reject it.
        for mut other in [sstc_state(), state()] {
            other.csr_write(csr::MENVCFG, !0).unwrap();
            assert_eq!(other.csr_read(csr::MENVCFG).unwrap() & MENVCFG_ADUE, 0);
        }
    }

    #[test]
    fn sv_menvcfg_pbmte_warl_and_henvcfg_connection() {
        let sv = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc();
        let mut s = State::new(0x8000_0000, sv);
        assert_eq!(s.csr_read(csr::MENVCFG).unwrap(), 0);
        s.csr_write(csr::MENVCFG, !0).unwrap();
        // Svpbmt makes PBMTE writable; Svade keeps ADUE read-only zero; Sstc absent.
        assert_eq!(
            s.csr_read(csr::MENVCFG).unwrap(),
            MENVCFG_MASK | MENVCFG_PBMTE
        );
        s.csr_write(csr::MENVCFG, 0).unwrap();
        assert_eq!(s.csr_read(csr::MENVCFG).unwrap(), 0);
        // The svadu profile has no PBMTE; PBMTE is tied to the Svpbmt extension bit.
        let mut svadu = svadu_state();
        svadu.csr_write(csr::MENVCFG, !0).unwrap();
        assert_eq!(svadu.csr_read(csr::MENVCFG).unwrap() & MENVCFG_PBMTE, 0);
        // With H, henvcfg.PBMTE follows menvcfg.PBMTE through the connected-field mask.
        let hsv = Profile::from_bits(
            h_profile().bits()
                | Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc()
                    .bits(),
        )
        .unwrap();
        let mut h = State::new(0x8000_0000, hsv);
        h.csr_write(csr::MENVCFG, !0).unwrap();
        assert_eq!(
            h.csr_read(csr::MENVCFG).unwrap() & MENVCFG_PBMTE,
            MENVCFG_PBMTE
        );
        h.csr_write(csr::HENVCFG, !0).unwrap();
        assert_eq!(
            h.csr_read(csr::HENVCFG).unwrap() & MENVCFG_PBMTE,
            MENVCFG_PBMTE
        );
        h.csr_write(csr::MENVCFG, 0).unwrap();
        assert_eq!(h.csr_read(csr::MENVCFG).unwrap() & MENVCFG_PBMTE, 0);
        h.csr_write(csr::HENVCFG, !0).unwrap();
        assert_eq!(h.csr_read(csr::HENVCFG).unwrap() & MENVCFG_PBMTE, 0);
    }

    #[test]
    fn sstc_warl_masks_and_reset_values_match_qemu_probe() {
        let mut s = sstc_state();
        // Reset values (evidence/log/sstc/qemu-sstc-probe.log).
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 0);
        assert_eq!(s.csr_read(csr::MHPMCOUNTER3).unwrap(), 0);
        assert_eq!(s.csr_read(csr::MHPMEVENT3).unwrap(), 0);
        assert_eq!(s.csr_read(csr::TIME).unwrap(), 0);
        assert_eq!(s.csr_read(csr::CYCLE).unwrap(), 0);
        s.csr_write(csr::MCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::MCOUNTEREN).unwrap(), MCOUNTEREN_MASK_SSTC);
        s.mode = Privilege::Supervisor;
        s.csr_write(csr::SCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::SCOUNTEREN).unwrap(), MCOUNTEREN_MASK_SSTC);
        s.mode = Privilege::Machine;
        s.csr_write(csr::MCOUNTINHIBIT, !0).unwrap();
        assert_eq!(
            s.csr_read(csr::MCOUNTINHIBIT).unwrap(),
            MCOUNTINHIBIT_MASK_SSTC
        );
        s.csr_write(csr::MENVCFG, !0).unwrap();
        assert_eq!(
            s.csr_read(csr::MENVCFG).unwrap(),
            MENVCFG_MASK | MENVCFG_STCE
        );
    }

    #[test]
    fn counters_follow_ctr_predicate_and_stay_read_only() {
        let mut s = sstc_state();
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
    fn sstc_pmu_storage_and_event_warl_mask() {
        let mut s = sstc_state();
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
    fn sstc_stimecmp_predicate_and_stip_level() {
        let mut s = sstc_state();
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

    fn aia_state() -> State {
        State::new(
            0x8000_0000,
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia(),
        )
    }

    #[test]
    fn aia_default_priority_table_and_reset_iprio() {
        assert_eq!(default_priority(11), 16);
        assert_eq!(default_priority(3), 17);
        assert_eq!(default_priority(7), 18);
        assert_eq!(default_priority(9), 19);
        assert_eq!(default_priority(1), 20);
        assert_eq!(default_priority(5), 21);
        assert_eq!(default_priority(47), 4);
        assert_eq!(default_priority(32), 37);
        assert_eq!(default_priority(0), 255);
        assert_eq!(default_priority(64), 255);
        let m = default_iprio_m();
        let s = default_iprio_s();
        assert_eq!(m[11], 0);
        assert_eq!(m[3], 17);
        assert_eq!(m[0], 255);
        assert_eq!(m[63], 255);
        assert_eq!(s[9], 0);
        assert_eq!(s[11], 16);
        let aia = aia_state();
        assert_eq!(aia.miprio, m);
        assert_eq!(aia.siprio, s);
        // Frozen profiles keep zero priority storage (never consulted without AIA).
        let svadu = svadu_state();
        assert_eq!(svadu.miprio, [0; 64]);
        assert_eq!(svadu.siprio, [0; 64]);
    }

    #[test]
    fn aia_select_and_iprio_raw_rmw_match_qemu() {
        let mut s = aia_state();
        // miselect mask is 9 bits; CSRRW gets old value and writes all bits.
        assert_eq!(
            s.aia_rmw(csr::MISELECT, !0, u64::MAX).unwrap(),
            AiaOutcome::Done(0)
        );
        assert_eq!(s.miselect, 0x1ff);
        // A write mask with no low 9 bits leaves select unchanged.
        assert_eq!(
            s.aia_rmw(csr::MISELECT, 0, 0xffff_ffff_ffff_fe00).unwrap(),
            AiaOutcome::Done(0x1ff)
        );
        assert_eq!(s.miselect, 0x1ff);
        // Pure read (wr_mask=0) never mutates.
        assert_eq!(
            s.aia_rmw(csr::MISELECT, 0, 0).unwrap(),
            AiaOutcome::Done(0x1ff)
        );
        assert_eq!(s.miselect, 0x1ff);
        s.miselect = 0x32; // firq 8..15 -> irqs 8..15
        let old = s.aia_rmw(csr::MIREG, 0, 0).unwrap();
        let expect = 0xffu64
            | (19 << 8)
            | (23 << 16)
            | (22 << 32)
            | (0xff << 40)
            | (0xff << 48)
            | (0xff << 56);
        assert_eq!(old, AiaOutcome::Done(expect));
        // CSRRW-style write: every byte except external IRQ 11 (byte 3) is replaced.
        let new_val = 0x0102_0304_0506_0708u64;
        assert_eq!(
            s.aia_rmw(csr::MIREG, new_val, u64::MAX).unwrap(),
            AiaOutcome::Done(expect)
        );
        assert_eq!(s.miprio[8], 0x08);
        assert_eq!(s.miprio[9], 0x07);
        assert_eq!(s.miprio[10], 0x06);
        assert_eq!(s.miprio[11], 0);
        assert_eq!(s.miprio[12], 0x04);
        assert_eq!(s.miprio[15], 0x01);
        // CSRRS-style (new=ones, mask=byte0): only byte 0 gets 0xff.
        assert!(matches!(
            s.aia_rmw(csr::MIREG, u64::MAX, 0xff).unwrap(),
            AiaOutcome::Done(_)
        ));
        assert_eq!(s.miprio[8], 0xff);
        assert_eq!(s.miprio[9], 0x07);
        // CSRRC-style (new=0, mask=byte0): clears byte 0 only.
        s.aia_rmw(csr::MIREG, 0, 0xff).unwrap();
        assert_eq!(s.miprio[8], 0);
        assert_eq!(s.miprio[9], 0x07);
        // Odd isel (RV64) and non-AIA isel are illegal.
        s.miselect = 0x31;
        assert_eq!(
            s.aia_rmw(csr::MIREG, 0, 0),
            Err(CsrError::Illegal(csr::MIREG))
        );
        s.miselect = 0x40;
        assert_eq!(
            s.aia_rmw(csr::MIREG, 0, 0),
            Err(CsrError::Illegal(csr::MIREG))
        );
        // Direct csr_read path exposes local iprio and rejects MTOPI writes.
        s.miselect = 0x30;
        let reset = default_iprio_m();
        let mut exp0 = 0u64;
        for (i, b) in reset.iter().take(8).enumerate() {
            exp0 |= u64::from(*b) << (8 * i);
        }
        assert_eq!(s.csr_read(csr::MIREG).unwrap(), exp0);
        assert_eq!(
            s.csr_write(csr::MTOPI, !0),
            Err(CsrError::ReadOnly(csr::MTOPI))
        );
        assert_eq!(
            s.csr_write(csr::MIREG, 0),
            Ok(()),
            "full write via csr_write uses wr_mask=all ones"
        );
    }

    #[test]
    fn aia_imsic_indirect_and_topei_delegate_to_bus() {
        let mut s = aia_state();
        s.miselect = 0x70;
        assert_eq!(
            s.aia_rmw(csr::MIREG, 1, u64::MAX).unwrap(),
            AiaOutcome::Imsic {
                privilege: Privilege::Machine,
                virt: false,
                vgein: 0,
                isel: 0x70,
                new_val: 1,
                wr_mask: u64::MAX,
            }
        );
        s.siselect = 0xc0;
        assert_eq!(
            s.aia_rmw(csr::SIREG, 1, u64::MAX).unwrap(),
            AiaOutcome::Imsic {
                privilege: Privilege::Supervisor,
                virt: false,
                vgein: 0,
                isel: 0xc0,
                new_val: 1,
                wr_mask: u64::MAX,
            }
        );
        assert_eq!(
            s.aia_rmw(csr::MTOPEI, 0, u64::MAX).unwrap(),
            AiaOutcome::Imsic {
                privilege: Privilege::Machine,
                virt: false,
                vgein: 0,
                isel: 0x200,
                new_val: 0,
                wr_mask: u64::MAX,
            }
        );
        assert_eq!(
            s.aia_rmw(csr::STOPEI, 0, 0).unwrap(),
            AiaOutcome::Imsic {
                privilege: Privilege::Supervisor,
                virt: false,
                vgein: 0,
                isel: 0x200,
                new_val: 0,
                wr_mask: 0,
            }
        );
        // Direct csr_read/csr_write cannot reach the IMSIC and fail closed.
        assert_eq!(s.csr_read(csr::MTOPEI), Err(CsrError::Illegal(csr::MTOPEI)));
        assert_eq!(
            s.csr_write(csr::STOPEI, 1),
            Err(CsrError::Illegal(csr::STOPEI))
        );
        // Privilege gating and profile gating.
        s.mode = Privilege::Supervisor;
        assert_eq!(
            s.aia_rmw(csr::MIREG, 0, 0),
            Err(CsrError::Privilege(csr::MIREG))
        );
        s.mode = Privilege::User;
        assert_eq!(
            s.aia_rmw(csr::SISELECT, 0, 0),
            Err(CsrError::Privilege(csr::SISELECT))
        );
        let mut svadu = svadu_state();
        assert_eq!(
            svadu.aia_rmw(csr::MISELECT, 0, 0),
            Err(CsrError::Unknown(csr::MISELECT))
        );
        assert_eq!(
            svadu.csr_read(csr::MISELECT),
            Err(CsrError::Unknown(csr::MISELECT))
        );
    }

    #[test]
    fn aia_pending_interrupt_and_mtopi_follow_priority_order() {
        let mut s = aia_state();
        s.mstatus |= MSTATUS_MIE;
        // External M line (11, prio 16) + timer M line (7, prio 18): external wins.
        s.mie = (1 << 11) | (1 << 7);
        s.mip_hw = (1 << 11) | (1 << 7);
        assert_eq!(s.pending_interrupt(), Some(11));
        // mtopi: irq 11<<16, iprio[11] stays 0 and default 16 is not > 16 -> 0.
        assert_eq!(s.csr_read(csr::MTOPI).unwrap(), 11u64 << 16);
        // Raise machine software interrupt 3 (MSIP line, default prio 17): external wins.
        s.mip_hw |= 1 << 3;
        s.mie |= 1 << 3;
        assert_eq!(s.pending_interrupt(), Some(11));
        // Guest boosts MSI priority (byte 3 of mireg window 0x30) to 1 -> MSI wins.
        s.miselect = 0x30;
        s.aia_rmw(csr::MIREG, 1u64 << (8 * 3), 0xffu64 << (8 * 3))
            .unwrap();
        assert_eq!(s.miprio[3], 1);
        assert_eq!(s.pending_interrupt(), Some(3));
        assert_eq!(s.csr_read(csr::MTOPI).unwrap(), (3u64 << 16) | 1);
        // Clearing priority to 0 falls back to 255 (default 17 not < 16).
        s.aia_rmw(csr::MIREG, 0, 0xffu64 << (8 * 3)).unwrap();
        assert_eq!(s.miprio[3], 0);
        assert_eq!(s.pending_interrupt(), Some(11));
        // mtopi fallback: irq 3 with priority 0 -> default 17 > 16 -> 255.
        s.mie = 1 << 3;
        s.mip_hw = 1 << 3;
        assert_eq!(s.csr_read(csr::MTOPI).unwrap(), (3u64 << 16) | 255);
        // S-level delegated external line (9, default 19) with siprio 0.
        let mut t = aia_state();
        t.mideleg = 1 << 9;
        t.mie = 1 << 9;
        t.mip_hw = 1 << 9;
        t.mode = Privilege::Supervisor;
        t.mstatus |= MSTATUS_SIE;
        assert_eq!(t.pending_interrupt(), Some(9));
        assert_eq!(t.csr_read(csr::STOPI).unwrap(), 9u64 << 16);
        // S external IRQ priority (irq 9) is read-only zero in QEMU.
        t.siselect = 0x32;
        t.aia_rmw(csr::SIREG, 5u64 << 8, 0xffu64 << 8).unwrap();
        assert_eq!(t.siprio[9], 0);
        // A delegated software interrupt's priority is writable and can outrank SEIP.
        t.mideleg |= 1 << 1;
        t.mie |= 1 << 1;
        t.mip_hw |= 1 << 1;
        t.siselect = 0x30;
        t.aia_rmw(csr::SIREG, 5u64 << 8, 0xffu64 << 8).unwrap();
        assert_eq!(t.siprio[1], 5);
        assert_eq!(t.pending_interrupt(), Some(1));
    }

    #[test]
    fn aia_csr_ops_use_raw_masks_and_bus_dispatch() {
        // Exercise the CSR instruction path with a recording bus.
        use crate::bus::{Bus, BusError, IrqLines};
        use crate::exec::Exec;
        use crate::hart::Hart;
        use crate::observe::Observation;
        use isa::{Instruction, Op, RawInsn, Reg};

        struct RecBus {
            calls: Vec<(u32, Privilege, bool, u32, u16, u64, u64)>,
            fail: bool,
        }
        impl Bus for RecBus {
            fn fetch_half(&mut self, _pc: u64) -> Result<u16, BusError> {
                Ok(0)
            }
            fn read(&mut self, _addr: u64, _width: u32) -> Result<u64, BusError> {
                Ok(0)
            }
            fn write(&mut self, _addr: u64, _width: u32, _value: u64) -> Result<(), BusError> {
                Ok(())
            }
            fn memory_attrs(&self, _addr: u64) -> ir::event::MemoryAttrs {
                ir::event::MemoryAttrs::ram()
            }
            fn irq_lines(&self, _hart: u32) -> IrqLines {
                IrqLines::default()
            }
            fn imsic_rmw(
                &mut self,
                hart: u32,
                privilege: Privilege,
                virt: bool,
                vgein: u32,
                isel: u16,
                new_val: u64,
                wr_mask: u64,
            ) -> Result<u64, BusError> {
                self.calls
                    .push((hart, privilege, virt, vgein, isel, new_val, wr_mask));
                if self.fail {
                    Err(BusError::BadAccess {
                        addr: 0,
                        width: 8,
                        write: true,
                    })
                } else {
                    Ok(0x1234)
                }
            }
        }

        let t0 = Reg::x(5).unwrap();
        let mut hart = Hart::new(0x8000_0000, aia_state().profile);
        let mut bus = RecBus {
            calls: Vec::new(),
            fail: false,
        };
        // csrrw zero, stopei, zero: write-all to stopei -> isel 0x200, wr_mask all ones.
        let ins = Instruction {
            raw: RawInsn { bits: 0, len: 4 },
            op: Op::Csrrw,
            rd: Some(Reg::ZERO),
            rs1: Some(Reg::ZERO),
            rs2: None,
            rs3: None,
            imm: None,
            csr: Some(csr::STOPEI),
        };
        let mut obs = Observation::inactive();
        let out = hart.execute(&ins, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Next(_)));
        assert_eq!(
            bus.calls,
            vec![(0, Privilege::Supervisor, false, 0, 0x200, 0, u64::MAX)]
        );
        // Bus rejection maps to an illegal-instruction trap and does not write rd.
        bus.fail = true;
        let ins = Instruction {
            raw: RawInsn {
                bits: 0x151,
                len: 4,
            },
            op: Op::Csrrs,
            rd: Some(t0),
            rs1: Some(t0),
            rs2: None,
            rs3: None,
            imm: None,
            csr: Some(csr::STOPEI),
        };
        let out = hart.execute(&ins, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Trap(_)));
        assert_eq!(hart.state().read_x(t0), 0);
    }

    fn h_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h()
    }

    fn h_state() -> State {
        State::new(0x8000_0000, h_profile())
    }

    #[test]
    fn h_reset_and_csr_warl_match_qemu_oracle() {
        let mut s = h_state();
        assert_ne!(s.csr_read(csr::MISA).unwrap() & (1 << 7), 0, "misa.H");
        assert_eq!(s.csr_read(csr::MIDELEG).unwrap(), 0x1444);
        s.csr_write(csr::MIDELEG, !0).unwrap();
        assert_eq!(s.csr_read(csr::MIDELEG).unwrap(), 0x1666);
        s.csr_write(csr::MIDELEG, 0).unwrap();
        assert_eq!(s.csr_read(csr::MIDELEG).unwrap(), 0x1444);
        s.csr_write(csr::HIDELEG, !0).unwrap();
        assert_eq!(s.csr_read(csr::HIDELEG).unwrap(), VS_DELEGABLE_INTS);
        s.csr_write(csr::HIDELEG, 0).unwrap();
        assert_eq!(s.csr_read(csr::HIDELEG).unwrap(), 0);
        s.csr_write(csr::HEDELEG, !0).unwrap();
        assert_eq!(s.csr_read(csr::HEDELEG).unwrap(), HEDELEG_MASK);
        s.csr_write(csr::HCOUNTEREN, !0).unwrap();
        assert_eq!(s.csr_read(csr::HCOUNTEREN).unwrap(), MCOUNTEREN_MASK_SSTC);
        // hstatus: VSXL reads 2, VSBE reads 0, HUKTE/HUPMM read-only zero.
        assert_eq!(s.csr_read(csr::HSTATUS).unwrap(), 2u64 << 32);
        s.csr_write(csr::HSTATUS, !0).unwrap();
        assert_eq!(
            s.csr_read(csr::HSTATUS).unwrap(),
            !(HSTATUS_HUKTE | HSTATUS_HUPMM | HSTATUS_VSXL_MASK | HSTATUS_VSBE) | (2u64 << 32)
        );
        s.csr_write(csr::HSTATUS, 0).unwrap();
        assert_eq!(s.csr_read(csr::HSTATUS).unwrap(), 2u64 << 32);
        // henvcfg connected fields (ADUE/STCE/PBMTE/DTE) follow menvcfg.
        assert_eq!(s.csr_read(csr::HENVCFG).unwrap(), 0);
        s.csr_write(csr::HENVCFG, !0).unwrap();
        assert_eq!(
            s.csr_read(csr::HENVCFG).unwrap(),
            HENVCFG_MASK | MENVCFG_ADUE
        );
        s.csr_write(csr::MENVCFG, 0).unwrap();
        assert_eq!(s.csr_read(csr::HENVCFG).unwrap(), HENVCFG_MASK);
        s.csr_write(csr::HENVCFG, !0).unwrap();
        assert_eq!(s.csr_read(csr::HENVCFG).unwrap(), HENVCFG_MASK);
        // legalize_xatp accepts Bare/Sv39/Sv48/Sv57 and keeps old on reserved mode.
        for addr in [csr::SATP, csr::VSATP, csr::HGATP] {
            s.csr_write(addr, (8u64 << 60) | 0x1234).unwrap();
            assert_eq!(s.csr_read(addr).unwrap(), (8u64 << 60) | 0x1234);
            s.csr_write(addr, (15u64 << 60) | 0x9999).unwrap();
            assert_eq!(s.csr_read(addr).unwrap(), (8u64 << 60) | 0x1234);
        }
        s.csr_write(csr::HTIMEDELTA, !0).unwrap();
        assert_eq!(s.csr_read(csr::HTIMEDELTA).unwrap(), !0);
        s.csr_write(csr::HTVAL, 0x1234_5678).unwrap();
        assert_eq!(s.csr_read(csr::HTVAL).unwrap(), 0x1234_5678);
        s.csr_write(csr::MTVAL2, 0xabcd).unwrap();
        s.csr_write(csr::MTINST, 0x1234).unwrap();
        assert_eq!(s.csr_read(csr::MTVAL2).unwrap(), 0xabcd);
        assert_eq!(s.csr_read(csr::MTINST).unwrap(), 0x1234);
        s.htinst = 0xbeef;
        s.csr_write(csr::HTINST, 0x55).unwrap();
        assert_eq!(s.csr_read(csr::HTINST).unwrap(), 0xbeef);
        // GEILEN=0: hgeie is read-only zero and hgeip always reads zero.
        s.csr_write(csr::HGEIE, !0).unwrap();
        assert_eq!(s.csr_read(csr::HGEIE).unwrap(), 0);
        assert_eq!(s.csr_read(csr::HGEIP).unwrap(), 0);
        // vsstatus resets to the RV64 XVL=2 status value.
        assert_eq!(s.csr_read(csr::VSSTATUS).unwrap(), MSTATUS_RESET);
    }

    #[test]
    fn h_csr_privilege_virtual_instruction_and_predicates() {
        let mut s = h_state();
        // HS (V=0, S) accesses HS CSRs at effective privilege 2.
        s.mode = Privilege::Supervisor;
        assert!(s.csr_read(csr::HSTATUS).is_ok());
        assert_eq!(s.csr_write(csr::HSTATUS, 0), Ok(()));
        s.mstatus |= MSTATUS_TVM;
        for addr in [csr::HGATP, csr::SATP] {
            assert_eq!(s.csr_read(addr), Err(CsrError::Illegal(addr)), "{addr:?}");
            assert_eq!(
                s.csr_write(addr, 0),
                Err(CsrError::Illegal(addr)),
                "{addr:?}"
            );
        }
        assert!(s.csr_read(csr::VSATP).is_ok());
        s.mstatus &= !MSTATUS_TVM;
        // VS: HS/VS CSRs raise virtual instruction, M CSRs are illegal, S CSRs work.
        s.virtual_enabled = true;
        for addr in [csr::HSTATUS, csr::VSATP, csr::VSSTATUS, csr::HEDELEG] {
            assert_eq!(
                s.csr_read(addr),
                Err(CsrError::VirtualInstruction(addr)),
                "{addr:?}"
            );
            assert_eq!(
                s.csr_write(addr, 0),
                Err(CsrError::VirtualInstruction(addr)),
                "{addr:?}"
            );
        }
        assert_eq!(
            s.csr_read(csr::MSTATUS),
            Err(CsrError::Illegal(csr::MSTATUS))
        );
        assert!(s.csr_read(csr::SSTATUS).is_ok());
        s.hstatus = HSTATUS_VTVM;
        assert_eq!(
            s.csr_read(csr::SATP),
            Err(CsrError::VirtualInstruction(csr::SATP))
        );
        assert_eq!(
            s.csr_write(csr::SATP, 0),
            Err(CsrError::VirtualInstruction(csr::SATP))
        );
        s.hstatus = 0;
        assert!(s.csr_read(csr::SATP).is_ok());
        // VU: S CSRs raise virtual instruction; M CSRs stay illegal.
        s.mode = Privilege::User;
        assert_eq!(
            s.csr_read(csr::SSTATUS),
            Err(CsrError::VirtualInstruction(csr::SSTATUS))
        );
        assert_eq!(
            s.csr_read(csr::MSTATUS),
            Err(CsrError::Illegal(csr::MSTATUS))
        );
        // U (V=0): S CSRs are illegal (not virtual).
        s.virtual_enabled = false;
        assert_eq!(
            s.csr_read(csr::SSTATUS),
            Err(CsrError::Illegal(csr::SSTATUS))
        );

        // Sstc predicate for stimecmp/vstimecmp under H.
        let mut s = h_state();
        s.mode = Privilege::Supervisor;
        s.mcounteren = 1 << 1;
        assert_eq!(
            s.csr_read(csr::STIMECMP),
            Err(CsrError::Illegal(csr::STIMECMP))
        );
        s.menvcfg |= MENVCFG_STCE;
        assert!(s.csr_read(csr::STIMECMP).is_ok());
        assert!(s.csr_write(csr::STIMECMP, 1234).is_ok());
        s.virtual_enabled = true;
        assert_eq!(
            s.csr_read(csr::STIMECMP),
            Err(CsrError::VirtualInstruction(csr::STIMECMP))
        );
        s.hcounteren = 1 << 1;
        assert_eq!(
            s.csr_read(csr::STIMECMP),
            Err(CsrError::VirtualInstruction(csr::STIMECMP))
        );
        s.mode = Privilege::Machine;
        s.csr_write(csr::HENVCFG, HENVCFG_STCE).unwrap();
        s.mode = Privilege::Supervisor;
        s.virtual_enabled = false;
        assert_eq!(s.csr_read(csr::VSTIMECMP).unwrap(), 0);
        assert!(s.csr_write(csr::VSTIMECMP, 0x55).is_ok());
        s.virtual_enabled = true;
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 0x55);
        assert!(s.csr_write(csr::STIMECMP, 0x66).is_ok());
        s.virtual_enabled = false;
        assert_eq!(s.csr_read(csr::VSTIMECMP).unwrap(), 0x66);
        s.mode = Privilege::Machine;
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 1234);

        // Counter predicates: mcounteren -> hcounteren/scounteren (VI vs Illegal).
        let mut c = h_state();
        c.mode = Privilege::Supervisor;
        assert_eq!(c.csr_read(csr::TIME), Err(CsrError::Illegal(csr::TIME)));
        c.mcounteren = 1 << 1;
        assert!(c.csr_read(csr::TIME).is_ok());
        c.virtual_enabled = true;
        assert_eq!(
            c.csr_read(csr::TIME),
            Err(CsrError::VirtualInstruction(csr::TIME))
        );
        c.hcounteren = 1 << 1;
        assert!(c.csr_read(csr::TIME).is_ok());
        c.mode = Privilege::User;
        assert_eq!(
            c.csr_read(csr::TIME),
            Err(CsrError::VirtualInstruction(csr::TIME))
        );
        c.scounteren = 1 << 1;
        assert!(c.csr_read(csr::TIME).is_ok());
        c.virtual_enabled = false;
        c.mode = Privilege::Supervisor;
        assert!(c.csr_read(csr::TIME).is_ok());
    }

    #[test]
    fn h_senvcfg_is_shared_between_hs_and_vs() {
        let mut s = h_state();
        // QEMU 11.1.3 `[CSR_SENVCFG]` is an S-mode CSR with no banked vsenvcfg: HS (V=0)
        // and VS (V=1) swap one shared word (the Linux KVM host path).
        assert_eq!(s.csr_read(csr::SENVCFG).unwrap(), 0);
        s.mode = Privilege::Supervisor;
        s.csr_write(csr::SENVCFG, !0).unwrap();
        assert_eq!(s.csr_read(csr::SENVCFG).unwrap(), SENVCFG_MASK);
        s.virtual_enabled = true;
        assert_eq!(s.csr_read(csr::SENVCFG).unwrap(), SENVCFG_MASK);
        s.csr_write(csr::SENVCFG, 0x50).unwrap();
        s.virtual_enabled = false;
        assert_eq!(s.csr_read(csr::SENVCFG).unwrap(), 0x50);
        assert_eq!(s.senvcfg, 0x50);
        // M-mode accesses the same storage word.
        s.mode = Privilege::Machine;
        s.csr_write(csr::SENVCFG, 0x31).unwrap();
        assert_eq!(s.csr_read(csr::SENVCFG).unwrap(), 0x31);
        // U-mode: illegal without V, virtual instruction under V=1.
        s.mode = Privilege::User;
        assert_eq!(
            s.csr_read(csr::SENVCFG),
            Err(CsrError::Illegal(csr::SENVCFG))
        );
        s.virtual_enabled = true;
        assert_eq!(
            s.csr_read(csr::SENVCFG),
            Err(CsrError::VirtualInstruction(csr::SENVCFG))
        );
    }

    #[test]
    fn h_vti_gates_stimecmp_only_on_nonzero_write_mask() {
        // QEMU checks hvictl.VTI inside write_stimecmp, which riscv_csrrw_do64 calls
        // only for a non-zero write mask.
        let mut s = h_state();
        s.mode = Privilege::Supervisor;
        s.mcounteren = 1 << 1;
        s.menvcfg |= MENVCFG_STCE;
        s.hcounteren = 1 << 1;
        s.henvcfg |= HENVCFG_STCE;
        s.virtual_enabled = true;
        s.vstimecmp = 0x1234_5678;
        s.hvictl = HVICTL_VTI;
        assert_eq!(s.csr_read(csr::STIMECMP).unwrap(), 0x1234_5678);
        // csrrs rd, stimecmp, rs1 with rs1 != x0 and value 0: do_write with a zero mask.
        assert_eq!(
            s.h_csr_rmw(csr::STIMECMP, u64::MAX, 0, true).unwrap(),
            AiaOutcome::Done(0x1234_5678)
        );
        assert_eq!(s.vstimecmp, 0x1234_5678);
        // A non-zero write mask traps with virtual instruction and leaves the timer alone.
        assert_eq!(
            s.h_csr_rmw(csr::STIMECMP, u64::MAX, 1, true),
            Err(CsrError::VirtualInstruction(csr::STIMECMP))
        );
        assert_eq!(
            s.csr_write(csr::STIMECMP, 0x99),
            Err(CsrError::VirtualInstruction(csr::STIMECMP))
        );
        assert_eq!(s.vstimecmp, 0x1234_5678);
        // VSTIMECMP (HS CSR, V=0) is outside the VTI rule.
        s.virtual_enabled = false;
        assert!(s.csr_write(csr::VSTIMECMP, 0x99).is_ok());
        assert_eq!(s.vstimecmp, 0x99);
    }

    #[test]
    fn h_raw_interrupt_csrs_follow_qemu_rmw_semantics() {
        let mut s = h_state();
        s.csr_write(csr::HIDELEG, 0x444).unwrap();
        assert_eq!(s.csr_read(csr::HIDELEG).unwrap(), 0x444);
        // hie exposes mie's HS bits only.
        s.csr_write(csr::HIE, !0).unwrap();
        assert_eq!(s.csr_read(csr::HIE).unwrap(), HS_MODE_INTERRUPTS);
        assert_eq!(s.csr_read(csr::MIE).unwrap(), HS_MODE_INTERRUPTS);
        s.csr_write(csr::HIE, 0).unwrap();
        assert_eq!(s.csr_read(csr::MIE).unwrap(), 0);
        s.csr_write(csr::MIE, !0).unwrap();
        assert_eq!(s.csr_read(csr::MIE).unwrap(), ALL_INTS);
        s.csr_write(csr::MIE, 0).unwrap();
        // hvip software pending bits; hip shows VS bits and only VSSIP is writable.
        s.csr_write(csr::HVIP, 0x444).unwrap();
        assert_eq!(s.csr_read(csr::HVIP).unwrap(), 0x444);
        assert_eq!(s.csr_read(csr::HIP).unwrap(), 0x444);
        s.csr_write(csr::HVIP, 0).unwrap();
        assert_eq!(s.csr_read(csr::HIP).unwrap(), 0);
        s.csr_write(csr::HIP, MIP_VSSIP).unwrap();
        assert_eq!(s.csr_read(csr::HIP).unwrap(), MIP_VSSIP);
        s.csr_write(csr::HIP, !0).unwrap();
        assert_eq!(s.csr_read(csr::HIP).unwrap(), MIP_VSSIP);
        s.csr_write(csr::HIP, 0).unwrap();
        assert_eq!(s.csr_read(csr::HIP).unwrap(), 0);
        // vsie/vsip shift VS bit 1 to mie/mip bit 2 under hideleg.
        s.csr_write(csr::VSIE, 1 << 1).unwrap();
        assert_eq!(s.csr_read(csr::VSIE).unwrap(), 1 << 1);
        assert_eq!(s.csr_read(csr::MIE).unwrap(), MIP_VSSIP);
        s.csr_write(csr::VSIP, 1 << 1).unwrap();
        assert_eq!(s.csr_read(csr::VSIP).unwrap(), 1 << 1);
        assert_eq!(s.csr_read(csr::MIP).unwrap(), MIP_VSSIP);
        // With hideleg clear, vsie/vsip writes are ignored.
        let mut t = h_state();
        t.csr_write(csr::VSIE, 1 << 1).unwrap();
        t.csr_write(csr::VSIP, 1 << 1).unwrap();
        assert_eq!(t.csr_read(csr::VSIE).unwrap(), 0);
        assert_eq!(t.csr_read(csr::VSIP).unwrap(), 0);
        assert_eq!(t.csr_read(csr::MIE).unwrap(), 0);
        assert_eq!(t.csr_read(csr::MIP).unwrap(), 0);
    }

    #[test]
    fn h_traps_from_vs_swap_banks_and_report_htval_htinst() {
        let mut s = h_state();
        // While V=1 the active S CSRs are the VS bank and the *_hs fields hold HS.
        s.mstatus_hs = MSTATUS_RESET | MSTATUS_SIE;
        s.stvec_hs = 0x8000_2000;
        s.sscratch_hs = 0xaaaa;
        s.sepc_hs = 0x1111;
        s.scause_hs = 0x33;
        s.stval_hs = 0x44;
        s.satp_hs = (8u64 << 60) | 0x11;
        s.mstatus = (2u64 << 32) | MSTATUS_SIE;
        s.stvec = 0x8000_3000;
        s.sscratch = 0xbbbb;
        s.sepc = 0x2222;
        s.scause = 0x55;
        s.stval = 0x66;
        s.satp = (8u64 << 60) | 0x22;
        s.vsstatus = s.mstatus;
        s.vstvec = s.stvec;
        s.vsscratch = s.sscratch;
        s.vsepc = s.sepc;
        s.vscause = s.scause;
        s.vstval = s.stval;
        s.vsatp = s.satp;
        s.mode = Privilege::Supervisor;
        s.virtual_enabled = true;
        s.medeleg = MEDELEG_MASK;
        s.hedeleg = 0;
        s.hideleg = 0;
        s.hstatus = 0;
        s.two_stage_lookup = true;
        s.two_stage_indirect_lookup = false;
        s.guest_phys_fault_addr = 0x1234_5000;
        s.bins = 0x2b303; // ld t1, 0(t0)
        s.x[5] = 0x2000_0000; // t0 = faulting base, offset 0
        let target = s.enter_trap(TrapCause::LoadPageFault.code(), 0x2000_0000, 0x8000_9000);
        assert_eq!(target, Privilege::Supervisor);
        assert_eq!(s.mode, Privilege::Supervisor);
        assert!(!s.virtual_enabled);
        assert_eq!(s.pc, 0x8000_2000);
        assert_eq!(s.csr_read(csr::SCAUSE).unwrap(), 13);
        assert_eq!(s.csr_read(csr::STVAL).unwrap(), 0x2000_0000);
        assert_eq!(s.csr_read(csr::SEPC).unwrap(), 0x8000_9000);
        assert_eq!(s.csr_read(csr::HTVAL).unwrap(), 0x1234_5000);
        // ld t1, 0(t0) with offset 0: imm cleared and rs1 replaced by the offset.
        assert_eq!(s.csr_read(csr::HTINST).unwrap(), 0x3303);
        let hs = s.csr_read(csr::HSTATUS).unwrap();
        assert_ne!(hs & HSTATUS_SPV, 0);
        assert_ne!(hs & HSTATUS_SPVP, 0);
        assert_ne!(hs & HSTATUS_GVA, 0);
        // Swap moved HS into active CSRs and saved the VS bank.
        assert_eq!(s.csr_read(csr::VSATP).unwrap(), (8u64 << 60) | 0x22);
        assert_eq!(s.csr_read(csr::VSTVEC).unwrap(), 0x8000_3000);
        assert_eq!(s.csr_read(csr::VSSCRATCH).unwrap(), 0xbbbb);
        assert_eq!(s.csr_read(csr::VSEPC).unwrap(), 0x2222);
        assert_eq!(s.csr_read(csr::VSCAUSE).unwrap(), 0x55);
        assert_eq!(s.csr_read(csr::VSTVAL).unwrap(), 0x66);
        assert_eq!(
            s.csr_read(csr::VSSTATUS).unwrap(),
            (2u64 << 32) | MSTATUS_SIE
        );
        assert_eq!(s.satp, (8u64 << 60) | 0x11);
        assert_eq!(s.sscratch, 0xaaaa);
        assert_eq!(s.mstatus, MSTATUS_RESET | MSTATUS_SPIE | MSTATUS_SPP);
        assert!(!s.two_stage_lookup && !s.two_stage_indirect_lookup);
        // sret returns to VS and swaps the banks back.
        let ret = s.leave_s_trap();
        assert_eq!(ret, 0x8000_9000);
        assert_eq!(s.mode, Privilege::Supervisor);
        assert!(s.virtual_enabled);
        assert_eq!(s.hstatus & HSTATUS_SPV, 0);
        assert_eq!(s.stvec, 0x8000_3000);
        assert_eq!(s.sscratch, 0xbbbb);
        assert_eq!(s.satp, (8u64 << 60) | 0x22);
        assert_eq!(s.sepc, 0x2222);
        assert_eq!(s.scause, 0x55);
        assert_eq!(s.stval, 0x66);
        assert_eq!(s.mstatus, (2u64 << 34) | (2u64 << 32) | MSTATUS_SIE);
        assert_eq!(s.stvec_hs, 0x8000_2000);
        assert_eq!(s.sepc_hs, 0x8000_9000);
        assert_eq!(s.satp_hs, (8u64 << 60) | 0x11);

        // Ecall from VS: GVA cleared, no htinst, transient latch cleared.
        s.guest_phys_fault_addr = 0;
        s.two_stage_lookup = true;
        s.two_stage_indirect_lookup = false;
        let epc = 0x8000_a000;
        let target = s.enter_trap(TrapCause::EcallFromVS.code(), 0, epc);
        assert_eq!(target, Privilege::Supervisor);
        assert_eq!(s.mode, Privilege::Supervisor);
        assert!(!s.virtual_enabled);
        assert_eq!(
            s.csr_read(csr::SCAUSE).unwrap(),
            TrapCause::EcallFromVS.code()
        );
        assert_eq!(s.csr_read(csr::HTINST).unwrap(), 0);
        assert_eq!(s.csr_read(csr::HTVAL).unwrap(), 0);
        let hs = s.csr_read(csr::HSTATUS).unwrap();
        assert_eq!(hs & HSTATUS_GVA, 0);
        assert_ne!(hs & HSTATUS_SPV, 0);
        assert_ne!(hs & HSTATUS_SPVP, 0);
        assert_eq!(s.csr_read(csr::SEPC).unwrap(), epc & s.epc_mask);
        assert!(!s.two_stage_lookup);

        // Indirect G-stage faults: htinst records the implicit access.
        for (cause, expected_tinst) in [
            (TrapCause::StoreGuestPageFault, 0x3020u64),
            (TrapCause::InstructionGuestPageFault, 0x3000),
        ] {
            let mut s = h_state();
            s.mode = Privilege::Supervisor;
            s.virtual_enabled = true;
            s.stvec = 0x8000_2000;
            s.stvec_hs = 0x8000_1000;
            s.medeleg = MEDELEG_MASK;
            s.hedeleg = 0;
            s.hideleg = 0;
            s.hstatus = 0;
            s.two_stage_lookup = true;
            s.two_stage_indirect_lookup = true;
            s.guest_phys_fault_addr = 0x80;
            let target = s.enter_trap(cause.code(), 0x2000_1000, 0x8000_0000);
            assert_eq!(target, Privilege::Supervisor);
            assert_eq!(s.csr_read(csr::HTINST).unwrap(), expected_tinst);
            assert_eq!(s.csr_read(csr::HTVAL).unwrap(), 0x80);
            assert_ne!(s.csr_read(csr::HSTATUS).unwrap() & HSTATUS_GVA, 0);
            assert_eq!(s.csr_read(csr::SCAUSE).unwrap(), cause.code());
        }

        // Undelegated guest fault from VU traps to M with MPV/GVA/mtval2/mtinst.
        let mut s = h_state();
        s.mode = Privilege::User;
        s.virtual_enabled = true;
        s.medeleg = 0;
        s.hedeleg = 0;
        s.mtvec = 0x8000_4000;
        s.stvec = 0x8000_5000;
        s.vstvec = 0x8000_5000;
        s.stvec_hs = 0x8000_6000;
        s.hstatus = 0;
        s.two_stage_lookup = true;
        s.two_stage_indirect_lookup = true;
        s.guest_phys_fault_addr = 0x88;
        s.mstatus = (2u64 << 32) | MSTATUS_MIE;
        s.mstatus_hs = (2u64 << 32) | (2u64 << 34);
        let target = s.enter_trap(
            TrapCause::StoreGuestPageFault.code(),
            0x2000_2000,
            0x8000_7000,
        );
        assert_eq!(target, Privilege::Machine);
        assert_eq!(s.mode, Privilege::Machine);
        assert!(!s.virtual_enabled);
        assert_eq!(s.pc, 0x8000_4000);
        assert_eq!(s.mcause, TrapCause::StoreGuestPageFault.code());
        assert_eq!(s.mepc, 0x8000_7000);
        assert_eq!(s.mtval, 0x2000_2000);
        assert_eq!(s.mtval2, 0x88);
        assert_eq!(s.mtinst, 0x3020);
        assert_ne!(s.mstatus & MSTATUS_MPV, 0);
        assert_ne!(s.mstatus & MSTATUS_GVA, 0);
        assert_eq!(s.mstatus & MSTATUS_MPP_MASK, MSTATUS_MPP_U);
        assert_ne!(s.mstatus & MSTATUS_MPIE, 0);
        assert_eq!(s.mstatus & MSTATUS_MIE, 0);
        // Swap happened: HS bank is active and the VS bank is saved.
        assert_eq!(s.stvec, 0x8000_6000);
        assert_eq!(s.csr_read(csr::VSTVEC).unwrap(), 0x8000_5000);
        assert_eq!(s.vsstatus, 2u64 << 32);
    }

    #[test]
    fn h_vsmode_delegated_exception_stays_in_vs() {
        let mut s = h_state();
        s.medeleg = MEDELEG_MASK;
        s.hedeleg = 1 << TrapCause::InstructionPageFault.code();
        s.mode = Privilege::Supervisor;
        s.virtual_enabled = true;
        s.mstatus = (2u64 << 32) | MSTATUS_SIE;
        s.stvec = 0x8000_4000;
        s.vstvec = 0x8000_4000;
        s.sepc = 0x100;
        s.hstatus = HSTATUS_SPV | HSTATUS_SPVP;
        s.two_stage_lookup = true;
        s.guest_phys_fault_addr = 0x1234;
        s.htval = 0x9999;
        let target = s.enter_trap(TrapCause::InstructionPageFault.code(), 0xdead, 0x8000_8000);
        assert_eq!(target, Privilege::Supervisor);
        assert_eq!(s.mode, Privilege::Supervisor);
        assert!(s.virtual_enabled);
        assert_eq!(s.pc, 0x8000_4000);
        assert_eq!(s.scause, TrapCause::InstructionPageFault.code());
        assert_eq!(s.sepc, 0x8000_8000);
        assert_eq!(s.stval, 0xdead);
        // No swap: htval/htinst use this trap's local values and GVA is cleared.
        assert_eq!(s.htval, 0);
        assert_eq!(s.htinst, 0);
        assert_eq!(s.hstatus & HSTATUS_GVA, 0);
        assert_ne!(s.hstatus & HSTATUS_SPV, 0, "SPV preserved (no HS entry)");
        assert_eq!(s.mstatus, (2u64 << 32) | MSTATUS_SPIE | MSTATUS_SPP);
        assert!(!s.two_stage_lookup);
        assert!(!s.two_stage_indirect_lookup);
        assert_eq!(s.stvec, 0x8000_4000);
        assert_eq!(s.stvec_hs, 0);
    }

    #[test]
    fn h_pending_interrupt_groups_and_virtual_delivery() {
        let mut s = h_state();
        s.mode = Privilege::Supervisor;
        s.virtual_enabled = true;
        s.mstatus = 2u64 << 32;
        s.mideleg = 0x1444;
        s.hideleg = 0x444;
        s.stvec = 0x8000_5000;
        s.mie = MIP_VSSIP;
        s.mip_sw = MIP_VSSIP;
        // VS interrupt not enabled while VS sstatus.SIE=0.
        assert_eq!(s.pending_interrupt(), None);
        s.mstatus |= MSTATUS_SIE;
        // VS bit 2 shifts down to pending cause 1 and delivers as supervisor cause 2.
        assert_eq!(s.pending_interrupt(), Some(2));
        s.pc = 0x8000_1234;
        let target = s.enter_interrupt(2);
        assert_eq!(target, Privilege::Supervisor);
        assert_eq!(s.mode, Privilege::Supervisor);
        assert!(s.virtual_enabled);
        assert_eq!(s.pc, 0x8000_5000);
        assert_eq!(s.scause, (1u64 << 63) | 1);
        assert_eq!(s.sepc, 0x8000_1234);
        assert_eq!(s.mstatus, (2u64 << 32) | MSTATUS_SPIE | MSTATUS_SPP);
        assert_eq!(s.hstatus & (HSTATUS_SPV | HSTATUS_SPVP), 0);
        // HIDELEG clear: the pending bit stays an HS-level interrupt (cause 6).
        let mut h = h_state();
        h.mode = Privilege::Supervisor;
        h.virtual_enabled = true;
        h.mstatus = (2u64 << 32) | MSTATUS_SIE;
        h.mie = MIP_VSTIP;
        h.mip_sw = MIP_VSTIP;
        h.hideleg = 0;
        assert_eq!(h.pending_interrupt(), Some(6));
        // Machine-level pending bits preempt below M regardless of mideleg.
        let mut m = h_state();
        m.mode = Privilege::Supervisor;
        m.mstatus = MSTATUS_SIE;
        m.mie = 1 << 11;
        m.mip_hw = 1 << 11;
        assert_eq!(m.pending_interrupt(), Some(11));
    }

    #[test]
    fn h_instruction_legality_wfi_sret_and_fences() {
        use crate::bus::{Bus, BusError, IrqLines};
        use crate::exec::Exec;
        use crate::hart::Hart;
        use crate::mmu::Leaf;
        use crate::observe::Observation;
        use crate::tlb::TlbStage;
        use isa::{Instruction, Op, RawInsn};

        struct NullBus;
        impl Bus for NullBus {
            fn fetch_half(&mut self, _pc: u64) -> Result<u16, BusError> {
                Ok(0)
            }
            fn read(&mut self, _addr: u64, _width: u32) -> Result<u64, BusError> {
                Ok(0)
            }
            fn write(&mut self, _addr: u64, _width: u32, _value: u64) -> Result<(), BusError> {
                Ok(())
            }
            fn memory_attrs(&self, _addr: u64) -> ir::event::MemoryAttrs {
                ir::event::MemoryAttrs::ram()
            }
            fn irq_lines(&self, _hart: u32) -> IrqLines {
                IrqLines::default()
            }
        }
        fn run(hart: &mut Hart, bus: &mut NullBus, op: Op) -> Exec {
            let ins = Instruction {
                raw: RawInsn {
                    bits: 0x0000_0073,
                    len: 4,
                },
                op,
                rd: None,
                rs1: None,
                rs2: None,
                rs3: None,
                imm: None,
                csr: None,
            };
            let mut obs = Observation::inactive();
            hart.execute(&ins, 0x1000, bus, &mut obs)
        }

        let mut hart = Hart::new(0x8000_0000, h_profile());
        let mut bus = NullBus;
        // WFI: TW check (Illegal) runs before the VTW check (VirtualInstruction).
        let wfi_cases: &[(Privilege, bool, u64, u64, Option<TrapCause>)] = &[
            (Privilege::Machine, false, 0, 0, None),
            (Privilege::Supervisor, false, 0, 0, None),
            (
                Privilege::Supervisor,
                false,
                MSTATUS_TW,
                0,
                Some(TrapCause::IllegalInstruction),
            ),
            (
                Privilege::User,
                false,
                0,
                0,
                Some(TrapCause::IllegalInstruction),
            ),
            (
                Privilege::User,
                false,
                0,
                HSTATUS_VTW,
                Some(TrapCause::IllegalInstruction),
            ),
            (Privilege::Supervisor, true, 0, 0, None),
            (
                Privilege::Supervisor,
                true,
                0,
                HSTATUS_VTW,
                Some(TrapCause::VirtualInstruction),
            ),
            (
                Privilege::Supervisor,
                true,
                MSTATUS_TW,
                HSTATUS_VTW,
                Some(TrapCause::IllegalInstruction),
            ),
            (
                Privilege::Supervisor,
                true,
                MSTATUS_TW,
                0,
                Some(TrapCause::IllegalInstruction),
            ),
            (
                Privilege::User,
                true,
                0,
                0,
                Some(TrapCause::VirtualInstruction),
            ),
            (
                Privilege::User,
                true,
                0,
                HSTATUS_VTW,
                Some(TrapCause::VirtualInstruction),
            ),
        ];
        for &(mode, virt, mstatus, hstatus, expect) in wfi_cases {
            hart.state.mode = mode;
            hart.state.virtual_enabled = virt;
            hart.state.mstatus = mstatus;
            hart.state.hstatus = hstatus;
            let out = run(&mut hart, &mut bus, Op::Wfi);
            match expect {
                None => assert!(matches!(out, Exec::Next(_)), "wfi {mode:?} V={virt}"),
                Some(c) => assert!(
                    matches!(out, Exec::Trap(t) if t.cause == c),
                    "wfi {mode:?} V={virt}: {expect:?}"
                ),
            }
        }
        // SRET: V=1 VU/VTSR virtual first, then ordinary mode/TSR legality.
        let sret_cases: &[(Privilege, bool, u64, u64, Option<TrapCause>)] = &[
            (Privilege::Machine, false, 0, 0, None),
            (Privilege::Machine, false, MSTATUS_TSR, 0, None),
            (Privilege::Supervisor, false, 0, 0, None),
            (
                Privilege::Supervisor,
                false,
                MSTATUS_TSR,
                0,
                Some(TrapCause::IllegalInstruction),
            ),
            (
                Privilege::User,
                false,
                0,
                0,
                Some(TrapCause::IllegalInstruction),
            ),
            (Privilege::Supervisor, true, 0, 0, None),
            (
                Privilege::Supervisor,
                true,
                0,
                HSTATUS_VTSR,
                Some(TrapCause::VirtualInstruction),
            ),
            (
                Privilege::User,
                true,
                0,
                0,
                Some(TrapCause::VirtualInstruction),
            ),
            (
                Privilege::User,
                true,
                0,
                HSTATUS_VTSR,
                Some(TrapCause::VirtualInstruction),
            ),
        ];
        for &(mode, virt, mstatus, hstatus, expect) in sret_cases {
            hart.state.mode = mode;
            hart.state.virtual_enabled = virt;
            hart.state.mstatus = mstatus;
            hart.state.hstatus = hstatus;
            let out = run(&mut hart, &mut bus, Op::Sret);
            match expect {
                None => assert!(matches!(out, Exec::Next(_)), "sret {mode:?} V={virt}"),
                Some(c) => assert!(
                    matches!(out, Exec::Trap(t) if t.cause == c),
                    "sret {mode:?} V={virt}: {expect:?}"
                ),
            }
        }
        // SFENCE.VMA: V=1 ignores TVM but VTVM/VU are virtual; V=0 is TVM-gated.
        let sfence_cases: &[(Privilege, bool, u64, u64, Option<TrapCause>)] = &[
            (Privilege::Machine, false, 0, 0, None),
            (Privilege::Supervisor, false, 0, 0, None),
            (
                Privilege::Supervisor,
                false,
                MSTATUS_TVM,
                0,
                Some(TrapCause::IllegalInstruction),
            ),
            (
                Privilege::User,
                false,
                0,
                0,
                Some(TrapCause::IllegalInstruction),
            ),
            (Privilege::Supervisor, true, 0, 0, None),
            (Privilege::Supervisor, true, MSTATUS_TVM, 0, None),
            (
                Privilege::Supervisor,
                true,
                0,
                HSTATUS_VTVM,
                Some(TrapCause::VirtualInstruction),
            ),
            (
                Privilege::Supervisor,
                true,
                MSTATUS_TVM,
                HSTATUS_VTVM,
                Some(TrapCause::VirtualInstruction),
            ),
            (
                Privilege::User,
                true,
                0,
                0,
                Some(TrapCause::VirtualInstruction),
            ),
        ];
        for &(mode, virt, mstatus, hstatus, expect) in sfence_cases {
            hart.state.mode = mode;
            hart.state.virtual_enabled = virt;
            hart.state.mstatus = mstatus;
            hart.state.hstatus = hstatus;
            let out = run(&mut hart, &mut bus, Op::SfenceVma);
            match expect {
                None => assert!(matches!(out, Exec::Next(_)), "sfence {mode:?} V={virt}"),
                Some(c) => assert!(
                    matches!(out, Exec::Trap(t) if t.cause == c),
                    "sfence {mode:?} V={virt}: {expect:?}"
                ),
            }
        }
        // Svinval shares the SFENCE.VMA legality matrix: sinval.vma and both ordering
        // fences are legal in M and S (TVM=0), illegal in U, and virtual traps under V=1.
        for op in [Op::SinvalVma, Op::SfenceWInval, Op::SfenceInvalIr] {
            for &(mode, virt, mstatus, hstatus, expect) in sfence_cases {
                hart.state.mode = mode;
                hart.state.virtual_enabled = virt;
                hart.state.mstatus = mstatus;
                hart.state.hstatus = hstatus;
                let out = run(&mut hart, &mut bus, op);
                match expect {
                    None => assert!(matches!(out, Exec::Next(_)), "{op:?} {mode:?} V={virt}"),
                    Some(c) => assert!(
                        matches!(out, Exec::Trap(t) if t.cause == c),
                        "{op:?} {mode:?} V={virt}: {expect:?}"
                    ),
                }
            }
        }
        // sinval.vma drops TLB entries like sfence.vma; the two ordering fences do not.
        let mut sv_hart = Hart::new(
            0x8000_0000,
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc(),
        );
        let leaf2 = Leaf {
            pte: 0xef,
            pte_addr: 0x8000_3000,
            pte_gpa: 0x8000_3000,
            shift: 0,
        };
        let satp_v = (8u64 << 60) | (0x11u64 << 44) | 0x3000;
        sv_hart
            .tlb
            .insert_stage(TlbStage::Host, satp_v, 0, 0x1234, 0, leaf2);
        sv_hart.state.mode = Privilege::Supervisor;
        sv_hart.state.mstatus = 0;
        assert!(matches!(
            run(&mut sv_hart, &mut bus, Op::SfenceWInval),
            Exec::Next(_)
        ));
        assert!(matches!(
            run(&mut sv_hart, &mut bus, Op::SfenceInvalIr),
            Exec::Next(_)
        ));
        assert_eq!(sv_hart.tlb.entries(), 1);
        assert!(matches!(
            run(&mut sv_hart, &mut bus, Op::SinvalVma),
            Exec::Next(_)
        ));
        assert_eq!(sv_hart.tlb.entries(), 0);
        // HFENCE.VVMA/GVMA: V=1 always virtual; HS gvma is TVM-gated, vvma is not.
        for op in [Op::HfenceVvma, Op::HfenceGvma] {
            let is_gvma = matches!(op, Op::HfenceGvma);
            for mode in [Privilege::Supervisor, Privilege::User] {
                hart.state.mode = mode;
                hart.state.virtual_enabled = true;
                hart.state.mstatus = 0;
                hart.state.hstatus = 0;
                let out = run(&mut hart, &mut bus, op);
                assert!(
                    matches!(out, Exec::Trap(t) if t.cause == TrapCause::VirtualInstruction),
                    "hfence {mode:?} V=1"
                );
            }
            hart.state.virtual_enabled = false;
            hart.state.mode = Privilege::Machine;
            hart.state.mstatus = MSTATUS_TVM;
            assert!(matches!(run(&mut hart, &mut bus, op), Exec::Next(_)));
            hart.state.mode = Privilege::User;
            hart.state.mstatus = 0;
            let out = run(&mut hart, &mut bus, op);
            assert!(matches!(
                out,
                Exec::Trap(t) if t.cause == TrapCause::IllegalInstruction
            ));
            hart.state.mode = Privilege::Supervisor;
            hart.state.mstatus = MSTATUS_TVM;
            let out = run(&mut hart, &mut bus, op);
            if is_gvma {
                assert!(matches!(
                    out,
                    Exec::Trap(t) if t.cause == TrapCause::IllegalInstruction
                ));
            } else {
                assert!(matches!(out, Exec::Next(_)));
            }
            hart.state.mstatus = 0;
            assert!(matches!(run(&mut hart, &mut bus, op), Exec::Next(_)));
        }

        // V=1 SFENCE.VMA drops only VS-stage entries of the current hgatp.VMID.
        let mut hart = Hart::new(0x8000_0000, h_profile());
        let leaf = || Leaf {
            pte: 0xef,
            pte_addr: 0x8000_3000,
            pte_gpa: 0x8000_3000,
            shift: 0,
        };
        let hgatp_v = (8u64 << 60) | (3u64 << 44) | 0x1000;
        let vsatp_v = (8u64 << 60) | (0x25u64 << 44) | 0x2000;
        let host_satp = (8u64 << 60) | (0x11u64 << 44) | 0x3000;
        hart.tlb
            .insert_stage(TlbStage::Guest, vsatp_v, 3, 0x1234, 0, leaf());
        hart.tlb
            .insert_stage(TlbStage::Guest, vsatp_v, 4, 0x1234, 0, leaf());
        hart.tlb
            .insert_stage(TlbStage::GStage, hgatp_v, 0, 0x40000, 0, leaf());
        hart.tlb
            .insert_stage(TlbStage::Host, host_satp, 0, 0x1234, 0, leaf());
        hart.state.mode = Privilege::Supervisor;
        hart.state.virtual_enabled = true;
        hart.state.hstatus = 0;
        hart.state.hgatp = hgatp_v;
        assert!(matches!(
            run(&mut hart, &mut bus, Op::SfenceVma),
            Exec::Next(_)
        ));
        assert_eq!(hart.tlb_stats().fence_drops, 1);
        hart.state.virtual_enabled = false;
        hart.state.mode = Privilege::Supervisor;
        hart.state.mstatus = 0;
        assert!(matches!(
            run(&mut hart, &mut bus, Op::HfenceGvma),
            Exec::Next(_)
        ));
        assert_eq!(hart.tlb_stats().fence_drops, 2);
        // VMID 3's VS entries are gone; VMID 4's remain until its own fence.
        assert!(matches!(
            run(&mut hart, &mut bus, Op::HfenceVvma),
            Exec::Next(_)
        ));
        assert_eq!(hart.tlb_stats().fence_drops, 2);
        hart.state.hgatp = hgatp_v + (1u64 << 44);
        assert!(matches!(
            run(&mut hart, &mut bus, Op::HfenceVvma),
            Exec::Next(_)
        ));
        assert_eq!(hart.tlb_stats().fence_drops, 3);
    }

    fn hypervisor_aia_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h()
    }

    fn hypervisor_aia_state() -> State {
        let mut s = State::new(0x8000_0000, hypervisor_aia_profile());
        s.geilen = 1;
        s
    }

    #[test]
    fn hypervisor_aia_reset_warl_and_guest_file_lines() {
        use crate::bus::IrqLines;
        let mut s = hypervisor_aia_state();
        // Reset: H-AIA CSRs exist and read zero; hviprio1/2 seed the writable slots from
        // the reset M-level table (rdzero positions stay zero).
        assert_eq!(s.csr_read(csr::HGEIE).unwrap(), 0);
        assert_eq!(s.csr_read(csr::HGEIP).unwrap(), 0);
        assert_eq!(s.csr_read(csr::HVIEN).unwrap(), 0);
        assert_eq!(s.csr_read(csr::HVICTL).unwrap(), 0);
        assert_eq!(s.csr_read(csr::VSISELECT).unwrap(), 0);
        assert_eq!(s.csr_read(csr::HVIP).unwrap(), 0);
        assert_eq!(s.csr_read(csr::VSTOPI).unwrap(), 0);
        assert_eq!(s.csr_read(csr::HVIPRIO1).unwrap(), 0xffff_ff00_1500_1400);
        assert_eq!(s.csr_read(csr::HVIPRIO2).unwrap(), 0x0508_0b0e_1b1e_2124);
        // hgeie masks GEILEN:1 bits; hstatus.VGEIN is writable without clamping.
        for (geilen, mask) in [(0u8, 0u64), (1, 0x2), (3, 0xe), (7, 0xfe)] {
            s.geilen = geilen;
            s.csr_write(csr::HGEIE, !0).unwrap();
            assert_eq!(s.csr_read(csr::HGEIE).unwrap(), mask, "geilen {geilen}");
        }
        s.geilen = 1;
        s.csr_write(csr::HGEIE, 0).unwrap();
        s.csr_write(csr::HSTATUS, !0).unwrap();
        assert_eq!(
            (s.csr_read(csr::HSTATUS).unwrap() & HSTATUS_VGEIN) >> 12,
            0x3f
        );
        s.csr_write(csr::HSTATUS, 0).unwrap();
        // hgeip is read-only to software (direct and debug writes).
        assert_eq!(
            s.csr_write(csr::HGEIP, 0),
            Err(CsrError::ReadOnly(csr::HGEIP))
        );
        assert_eq!(
            s.debug_csr_write(csr::HGEIP, 0),
            Err(CsrError::ReadOnly(csr::HGEIP))
        );
        // Guest file line -> SGEIP (hgeie & hgeip) and VSEIP (selected guest file).
        s.csr_write(csr::HSTATUS, 1 << 12).unwrap();
        s.csr_write(csr::HGEIE, !0).unwrap();
        assert_eq!(s.csr_read(csr::HGEIE).unwrap(), 0x2);
        s.sync_irq_lines(IrqLines {
            hgeip: 0x2,
            ..Default::default()
        });
        assert_eq!(s.csr_read(csr::HGEIP).unwrap(), 0x2);
        assert_ne!(s.mip_value_h() & MIP_SGEIP, 0);
        assert_ne!(s.mip_value_h() & MIP_VSEIP, 0);
        assert_eq!(
            s.csr_read(csr::HIP).unwrap() & (MIP_SGEIP | MIP_VSEIP),
            MIP_SGEIP | MIP_VSEIP
        );
        assert_eq!(
            s.csr_read(csr::MIP).unwrap() & (MIP_SGEIP | MIP_VSEIP),
            MIP_SGEIP | MIP_VSEIP
        );
        s.sync_irq_lines(IrqLines::default());
        assert_eq!(s.mip_value_h() & (MIP_SGEIP | MIP_VSEIP), 0);
        // SGEIP requires hgeie; VSEIP requires the selected guest index only.
        s.csr_write(csr::HGEIE, 0).unwrap();
        s.sync_irq_lines(IrqLines {
            hgeip: 0x2,
            ..Default::default()
        });
        assert_eq!(s.mip_value_h() & MIP_SGEIP, 0);
        assert_ne!(s.mip_value_h() & MIP_VSEIP, 0);
        s.csr_write(csr::HSTATUS, 0).unwrap();
        assert_eq!(s.mip_value_h() & MIP_VSEIP, 0, "VGEIN=0 selects bit 0");
        s.csr_write(csr::HSTATUS, 2 << 12).unwrap();
        assert_eq!(s.mip_value_h() & MIP_VSEIP, 0, "VGEIN=2 selects bit 2");
        // VSTIP is derived from the Sstc virtual timer when enabled at both levels.
        let mut v = hypervisor_aia_state();
        assert_eq!(v.mip_value_h() & MIP_VSTIP, 0);
        v.csr_write(csr::MENVCFG, 1 << 63).unwrap();
        v.csr_write(csr::HENVCFG, 1 << 63).unwrap();
        v.htimedelta = 0x1000;
        v.time = 0x100;
        v.csr_write(csr::VSTIMECMP, 0x1100).unwrap();
        assert_ne!(v.mip_value_h() & MIP_VSTIP, 0);
        assert_eq!(
            v.csr_read(csr::MIP).unwrap() & MIP_VSTIP,
            MIP_VSTIP,
            "MIP exposes the derived virtual timer line"
        );
        v.csr_write(csr::MIP, 0).unwrap();
        assert_ne!(
            v.mip_value_h() & MIP_VSTIP,
            0,
            "a MIP write cannot clear the derived virtual timer line"
        );
        v.vstimecmp = 0x1101;
        assert_eq!(v.mip_value_h() & MIP_VSTIP, 0);
        v.time = 0x101;
        assert_ne!(v.mip_value_h() & MIP_VSTIP, 0);
    }

    #[test]
    fn hypervisor_aia_raw_interrupt_csrs_and_views() {
        let mut s = hypervisor_aia_state();
        // HVIEN: local-interrupt mask only; raw RMW returns the unmasked old value.
        assert_eq!(s.h_raw_op(csr::HVIEN, !0, u64::MAX).unwrap(), 0);
        assert_eq!(s.csr_read(csr::HVIEN).unwrap(), LOCAL_INTERRUPTS);
        assert_eq!(s.h_raw_op(csr::HVIEN, 0, 1 << 1).unwrap(), LOCAL_INTERRUPTS);
        assert_eq!(s.csr_read(csr::HVIEN).unwrap(), LOCAL_INTERRUPTS);
        s.csr_write(csr::HVIEN, 0).unwrap();
        assert_eq!(s.csr_read(csr::HVIEN).unwrap(), 0);
        // HVICTL WARL keeps VTI, IID, IPRIOM and the injected priority field.
        s.csr_write(csr::HVICTL, !0).unwrap();
        assert_eq!(s.csr_read(csr::HVICTL).unwrap(), HVICTL_VALID_MASK);
        s.csr_write(csr::HVICTL, 0).unwrap();
        assert_eq!(s.csr_read(csr::HVICTL).unwrap(), 0);
        // HVIPRIO1/2: rdzero slots ignore writes; merged RMW updates writable bytes.
        s.csr_write(csr::HVIPRIO1, !0).unwrap();
        assert_eq!(s.csr_read(csr::HVIPRIO1).unwrap(), 0xffff_ff00_ff00_ff00);
        assert_eq!(s.hviprio[0], 0);
        assert_eq!(s.hviprio[1], 0xff);
        assert_eq!(s.hviprio[4], 0);
        s.csr_write(csr::HVIPRIO2, !0).unwrap();
        assert_eq!(s.csr_read(csr::HVIPRIO2).unwrap(), !0);
        assert_eq!(s.csr_read(csr::HVIPRIO1).unwrap(), 0xffff_ff00_ff00_ff00);
        s.csr_write(csr::HVIPRIO1, 0).unwrap();
        s.csr_write(csr::HVIPRIO2, 0).unwrap();
        assert_eq!(s.h_csr_op(csr::HVIPRIO1, 0xaa00, 0xff00, true).unwrap(), 0);
        assert_eq!(s.hviprio[1], 0xaa);
        assert_eq!(s.csr_read(csr::HVIPRIO1).unwrap(), 0xaa00);
        assert_eq!(s.h_csr_op(csr::HVIPRIO1, 0x55, 0xff, true).unwrap(), 0xaa00);
        assert_eq!(s.hviprio[0], 0, "rdzero slot ignores the write");
        assert_eq!(s.csr_read(csr::HVIPRIO1).unwrap(), 0xaa00);
        // HVIP: with hideleg=0x444 and hvien=LOCAL, VS bits land in mip and local bits
        // in the hvip storage; the read view recombines both.
        s.csr_write(csr::HIDELEG, 0x444).unwrap();
        s.csr_write(csr::HVIEN, !0).unwrap();
        s.csr_write(csr::HVIP, !0).unwrap();
        assert_eq!(s.csr_read(csr::HVIP).unwrap(), 0x444 | LOCAL_INTERRUPTS);
        assert_eq!(s.hvip, LOCAL_INTERRUPTS);
        assert_eq!(s.mip_sw & 0x444, 0x444);
        s.csr_write(csr::HVIP, 0).unwrap();
        assert_eq!(s.csr_read(csr::HVIP).unwrap(), 0);
        assert_eq!(s.hvip, 0);
        // HIP/IP: only VSSIP is writable; HIE exposes mie's HS bits.
        s.csr_write(csr::HIP, !0).unwrap();
        assert_eq!(s.csr_read(csr::HIP).unwrap(), MIP_VSSIP);
        assert_eq!(s.mip_sw, MIP_VSSIP);
        s.csr_write(csr::HIP, 0).unwrap();
        assert_eq!(s.csr_read(csr::HIP).unwrap(), 0);
        s.csr_write(csr::HIE, !0).unwrap();
        assert_eq!(s.csr_read(csr::HIE).unwrap(), HS_MODE_INTERRUPTS);
        assert_eq!(s.csr_read(csr::MIE).unwrap(), HS_MODE_INTERRUPTS);
        s.csr_write(csr::HIE, 0).unwrap();
        assert_eq!(s.mie, 0);
        // VSIE: delegated VS bits alias mie through the shift; local bits follow hvien.
        s.csr_write(csr::HIDELEG, 0x444).unwrap();
        s.csr_write(csr::HVIEN, !0).unwrap();
        s.csr_write(csr::VSIE, 1 << 1).unwrap();
        assert_eq!(s.csr_read(csr::VSIE).unwrap(), 1 << 1);
        assert_eq!(s.csr_read(csr::MIE).unwrap(), MIP_VSSIP);
        s.csr_write(csr::VSIE, 1 << 16).unwrap();
        assert_eq!(s.csr_read(csr::VSIE).unwrap(), 1 << 16);
        assert_eq!(s.vsie, 1 << 16);
        assert_eq!(s.mie, 0, "a local VSIE write does not touch mie");
        s.csr_write(csr::HIDELEG, 0).unwrap();
        assert_eq!(s.csr_read(csr::VSIE).unwrap(), 1 << 16);
        s.csr_write(csr::HVIEN, 0).unwrap();
        assert_eq!(s.csr_read(csr::VSIE).unwrap(), 0);
        // VSIP: delegated VSSIP writes through to mip_sw and reads back shifted.
        s.csr_write(csr::HIDELEG, 0x444).unwrap();
        s.csr_write(csr::HVIEN, !0).unwrap();
        s.csr_write(csr::VSIP, 1 << 1).unwrap();
        assert_eq!(s.csr_read(csr::VSIP).unwrap(), 1 << 1);
        assert_eq!(s.mip_sw & MIP_VSSIP, MIP_VSSIP);
        s.csr_write(csr::VSIP, 0).unwrap();
        assert_eq!(s.csr_read(csr::VSIP).unwrap(), 0);
        // V=1 with VTI: sie/sip fault even on reads; HS/VS CSRs raise virtual instruction.
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.hvictl = HVICTL_VTI;
        assert_eq!(
            s.csr_read(csr::SIE),
            Err(CsrError::VirtualInstruction(csr::SIE))
        );
        assert_eq!(
            s.csr_write(csr::SIE, 0),
            Err(CsrError::VirtualInstruction(csr::SIE))
        );
        assert_eq!(
            s.csr_read(csr::SIP),
            Err(CsrError::VirtualInstruction(csr::SIP))
        );
        assert_eq!(
            s.csr_write(csr::SIP, 0),
            Err(CsrError::VirtualInstruction(csr::SIP))
        );
        assert_eq!(
            s.csr_read(csr::HVIEN),
            Err(CsrError::VirtualInstruction(csr::HVIEN))
        );
        s.hvictl = 0;
        assert!(s.csr_read(csr::SIE).is_ok());
        assert!(s.csr_read(csr::SIP).is_ok());
        assert!(s.h_raw_op(csr::SIE, 0, 0).is_ok());
        // The H-AIA CSRs exist only under H + Ssaia (not in the frozen or H-only profiles).
        let h = h_state();
        for addr in [
            csr::HVIEN,
            csr::HVICTL,
            csr::HVIPRIO1,
            csr::HVIPRIO2,
            csr::VSISELECT,
            csr::VSIREG,
            csr::VSTOPEI,
            csr::VSTOPI,
        ] {
            assert_eq!(
                h.csr_read(addr),
                Err(CsrError::Unknown(addr)),
                "h-only {addr:?}"
            );
        }
        let a = aia_state();
        assert_eq!(a.csr_read(csr::HVIP), Err(CsrError::Unknown(csr::HVIP)));
    }

    #[test]
    fn hypervisor_aia_aia_select_iprio_and_topei_dispatch() {
        let mut s = hypervisor_aia_state();
        // VSISELECT RMW: 9-bit mask and old-value return.
        assert_eq!(s.csr_read(csr::VSISELECT).unwrap(), 0);
        assert_eq!(s.h_csr_op(csr::VSISELECT, !0, u64::MAX, true).unwrap(), 0);
        assert_eq!(s.csr_read(csr::VSISELECT).unwrap(), 0x1ff);
        assert_eq!(s.vsiselect, 0x1ff);
        assert_eq!(
            s.h_csr_op(csr::VSISELECT, 0, 0xffff_ffff_ffff_fe00, true)
                .unwrap(),
            0x1ff
        );
        assert_eq!(s.vsiselect, 0x1ff);
        // V=1: SISELECT/SIREG/STOPEI translate to their VS aliases.
        s.mode = Privilege::Supervisor;
        s.virtual_enabled = true;
        assert_eq!(s.csr_read(csr::SISELECT).unwrap(), 0x1ff);
        s.csr_write(csr::SISELECT, 0x70).unwrap();
        assert_eq!(s.vsiselect, 0x70);
        assert_eq!(s.siselect, 0);
        assert_eq!(
            s.csr_read(csr::VSISELECT),
            Err(CsrError::VirtualInstruction(csr::VSISELECT))
        );
        // HS SIREG iprio window: merged RMW skips the read-only external IRQ slot.
        s.virtual_enabled = false;
        s.mode = Privilege::Supervisor;
        s.siselect = 0x30;
        let old = 0x1219_15ff_1118_14ffu64;
        assert_eq!(
            s.h_csr_op(csr::SIREG, 0x0807_0605_0403_0201, u64::MAX, true)
                .unwrap(),
            old
        );
        assert_eq!(&s.siprio[0..8], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(s.csr_read(csr::SIREG).unwrap(), 0x0807_0605_0403_0201);
        s.siselect = 0x32; // irqs 8..15, byte 1 is S external IRQ 9
        let before = s.csr_read(csr::SIREG).unwrap();
        assert_eq!(s.h_csr_op(csr::SIREG, !0, u64::MAX, true).unwrap(), before);
        assert_eq!(s.siprio[9], 0, "external IRQ priority is read-only zero");
        assert_eq!(s.siprio[8], 0xff);
        assert_eq!(s.siprio[10], 0xff);
        assert_eq!(s.siprio[15], 0xff);
        // Virtual iprio access always faults (illegal at HS, virtual at VS).
        s.vsiselect = 0x30;
        assert_eq!(s.csr_read(csr::VSIREG), Err(CsrError::Illegal(csr::VSIREG)));
        assert_eq!(
            s.csr_write(csr::VSIREG, 0),
            Err(CsrError::Illegal(csr::VSIREG))
        );
        s.virtual_enabled = true;
        assert_eq!(
            s.csr_read(csr::SIREG),
            Err(CsrError::VirtualInstruction(csr::SIREG))
        );
        assert_eq!(
            s.csr_write(csr::SIREG, 0),
            Err(CsrError::VirtualInstruction(csr::SIREG))
        );
        // IMSIC windows validate hstatus.VGEIN against GEILEN.
        let mut v = hypervisor_aia_state();
        v.mode = Privilege::Supervisor;
        v.vsiselect = 0x70;
        assert_eq!(v.csr_read(csr::VSIREG), Err(CsrError::Illegal(csr::VSIREG)));
        assert_eq!(
            v.csr_write(csr::VSIREG, 1),
            Err(CsrError::Illegal(csr::VSIREG))
        );
        v.virtual_enabled = true;
        assert_eq!(
            v.h_csr_rmw(csr::SIREG, 1, u64::MAX, true),
            Err(CsrError::VirtualInstruction(csr::SIREG))
        );
        assert_eq!(
            v.csr_read(csr::SIREG),
            Err(CsrError::VirtualInstruction(csr::SIREG))
        );
        v.hstatus = 1 << 12; // VGEIN=1, GEILEN=1
        assert_eq!(v.csr_read(csr::SIREG), Err(CsrError::Illegal(csr::SIREG)));
        assert_eq!(
            v.h_csr_rmw(csr::SIREG, 1, u64::MAX, true),
            Ok(AiaOutcome::Imsic {
                privilege: Privilege::Supervisor,
                virt: true,
                vgein: 1,
                isel: 0x70,
                new_val: 1,
                wr_mask: u64::MAX,
            })
        );
        assert_eq!(
            v.csr_write(csr::SIREG, 1),
            Err(CsrError::VirtualInstruction(csr::SIREG))
        );
        v.virtual_enabled = false;
        assert_eq!(
            v.csr_write(csr::VSIREG, 1),
            Err(CsrError::Illegal(csr::VSIREG))
        );
        assert_eq!(
            v.h_csr_rmw(csr::VSIREG, 5, 0xff, true),
            Ok(AiaOutcome::Imsic {
                privilege: Privilege::Supervisor,
                virt: true,
                vgein: 1,
                isel: 0x70,
                new_val: 5,
                wr_mask: 0xff,
            })
        );
        v.hstatus = 2 << 12; // VGEIN=2 > GEILEN=1
        assert_eq!(
            v.h_csr_rmw(csr::VSIREG, 1, u64::MAX, true),
            Err(CsrError::Illegal(csr::VSIREG))
        );
        v.virtual_enabled = true;
        assert_eq!(
            v.h_csr_rmw(csr::SIREG, 1, u64::MAX, true),
            Err(CsrError::VirtualInstruction(csr::SIREG))
        );
        // TOPEI registers dispatch to the bus on the local path.
        let mut t = hypervisor_aia_state();
        t.hstatus = 1 << 12;
        assert_eq!(
            t.h_csr_rmw(csr::MTOPEI, 0, u64::MAX, true),
            Ok(AiaOutcome::Imsic {
                privilege: Privilege::Machine,
                virt: false,
                vgein: 0,
                isel: 0x200,
                new_val: 0,
                wr_mask: u64::MAX,
            })
        );
        t.mode = Privilege::Supervisor;
        assert_eq!(
            t.h_csr_rmw(csr::STOPEI, 0, 0, false),
            Ok(AiaOutcome::Imsic {
                privilege: Privilege::Supervisor,
                virt: false,
                vgein: 0,
                isel: 0x200,
                new_val: 0,
                wr_mask: 0,
            })
        );
        assert_eq!(
            t.h_csr_rmw(csr::VSTOPEI, 5, 0xff, true),
            Ok(AiaOutcome::Imsic {
                privilege: Privilege::Supervisor,
                virt: true,
                vgein: 1,
                isel: 0x200,
                new_val: 5,
                wr_mask: 0xff,
            })
        );
        // Invalid VGEIN on the guest TOPEI CSRs: illegal at HS, virtual at VS.
        t.hstatus = 0;
        assert_eq!(
            t.csr_read(csr::VSTOPEI),
            Err(CsrError::Illegal(csr::VSTOPEI))
        );
        assert_eq!(
            t.csr_write(csr::VSTOPEI, 1),
            Err(CsrError::Illegal(csr::VSTOPEI))
        );
        assert_eq!(
            t.h_csr_rmw(csr::VSTOPEI, 0, 0, false),
            Err(CsrError::Illegal(csr::VSTOPEI))
        );
        t.virtual_enabled = true;
        assert_eq!(
            t.csr_read(csr::VSTOPEI),
            Err(CsrError::VirtualInstruction(csr::VSTOPEI))
        );
        assert_eq!(
            t.csr_read(csr::STOPEI),
            Err(CsrError::VirtualInstruction(csr::STOPEI))
        );
        t.hstatus = 1 << 12;
        assert_eq!(
            t.csr_read(csr::STOPEI),
            Err(CsrError::VirtualInstruction(csr::STOPEI))
        );
        // VSTOPI/STOPI are architecturally read-only (writes are illegal, even at VS).
        assert_eq!(
            t.csr_write(csr::VSTOPI, 0),
            Err(CsrError::ReadOnly(csr::VSTOPI))
        );
        assert_eq!(
            t.h_csr_op(csr::STOPI, 0, 0, false).unwrap(),
            t.h_aia_vstopi_value(None)
        );
    }

    #[test]
    fn hypervisor_aia_vstopi_priority_and_bus_dispatch() {
        use crate::bus::{Bus, BusError, IrqLines};
        use crate::exec::Exec;
        use crate::hart::Hart;
        use crate::observe::Observation;
        use isa::{Instruction, Op, RawInsn, Reg};

        // Highest-priority virtual supervisor interrupt selection (QEMU read_vstopi).
        let s = hypervisor_aia_state();
        assert_eq!(s.h_aia_vstopi_value(None), 0);
        assert_eq!(s.h_aia_vstopi_query_gein(), None);

        // Guest external file source: priority comes from TOPEI/2 when queried.
        let mut s = hypervisor_aia_state();
        s.hstatus = 1 << 12; // VGEIN=1
        s.sync_irq_lines(IrqLines {
            hgeip: 0x2,
            ..Default::default()
        });
        s.mie = MIP_VSEIP;
        assert_eq!(s.h_aia_vstopi_query_gein(), Some(1));
        assert_eq!(s.h_aia_vstopi_value(None), 0x90001);
        assert_eq!(s.h_aia_vstopi_value(Some(0)), 0x90001);
        s.hvictl = HVICTL_IPRIOM;
        assert_eq!(s.h_aia_vstopi_value(None), 0x900ff);
        assert_eq!(s.h_aia_vstopi_value(Some((3 << 16) | 3)), 0x90003);
        assert_eq!(s.h_aia_vstopi_value(Some((0x20 << 16) | 0x20)), 0x90020);
        s.hvictl = 0;
        s.sync_irq_lines(IrqLines::default());
        assert_eq!(s.h_aia_vstopi_query_gein(), None);
        assert_eq!(s.h_aia_vstopi_value(None), 0);
        // A pending VSEIP bit in mip_sw feeds the guest file source without hgeip.
        s.mip_sw = MIP_VSEIP;
        assert_eq!(s.h_aia_vstopi_query_gein(), Some(1));
        assert_eq!(s.h_aia_vstopi_value(None), 0x90001);
        s.mie = 0;
        assert_eq!(s.h_aia_vstopi_query_gein(), None);
        s.mie = MIP_VSEIP;
        s.geilen = 0;
        assert_eq!(s.h_aia_vstopi_query_gein(), None);

        // hvictl VTI injection (VGEIN=0): IID/priority honored once, IPRIOM rules apply.
        let mut s = hypervisor_aia_state();
        s.hvictl = HVICTL_VTI | (7 << 16) | 0x10;
        assert_eq!(s.h_aia_vstopi_value(None), 0x70001);
        s.hvictl |= HVICTL_IPRIOM;
        assert_eq!(s.h_aia_vstopi_value(None), 0x70010);
        s.hvictl = HVICTL_VTI | (9 << 16) | 0x10;
        assert_eq!(s.h_aia_vstopi_value(None), 0x90001);
        s.hvictl |= HVICTL_IPRIOM;
        assert_eq!(s.h_aia_vstopi_value(None), 0x90010);
        s.hvictl = HVICTL_VTI | (9 << 16);
        assert_eq!(s.h_aia_vstopi_value(None), 0);
        s.hvictl = HVICTL_VTI | HVICTL_IPRIOM | (1 << 16);
        assert_eq!(s.h_aia_vstopi_value(None), 0x100ff);
        s.hvictl = HVICTL_VTI | HVICTL_IPRIOM | (3 << 16);
        assert_eq!(s.h_aia_vstopi_value(None), 0x30000);
        s.hvictl = (5 << 16) | 0x22;
        assert_eq!(s.h_aia_vstopi_value(None), 0, "non-VTI ignores hvictl");

        // Non-VTI pending VS interrupt from hvip/hvien/vsie and hviprio storage.
        let mut s = hypervisor_aia_state();
        s.hvien = 1 << 16;
        s.vsie = 1 << 16;
        s.hvip = 1 << 16;
        s.hideleg = 0;
        assert_eq!(s.h_aia_vstopi_value(None), 0x100001);
        s.hvictl = HVICTL_IPRIOM;
        assert_eq!(s.h_aia_vstopi_value(None), 0x100024);
        s.csr_write(csr::HVIPRIO2, 2).unwrap();
        assert_eq!(s.hviprio[16], 2);
        assert_eq!(s.h_aia_vstopi_value(None), 0x100002);

        // Non-VTI delegated VS interrupt (VSSIP -> cause 1) with reset hpvio slots.
        let mut s = hypervisor_aia_state();
        s.mideleg = 0x1666;
        s.hideleg = 0x444;
        s.mie = MIP_VSSIP;
        s.mip_sw = MIP_VSSIP;
        assert_eq!(s.h_aia_vstopi_value(None), 0x10001);
        s.hvictl = HVICTL_IPRIOM;
        assert_eq!(s.h_aia_vstopi_value(None), 0x10014);
        // vsirq_pending resolving to external IRQ 9 is skipped by vstopi.
        let mut s = hypervisor_aia_state();
        s.mideleg = 0x1666;
        s.hideleg = 0x444;
        s.mie = MIP_VSEIP;
        s.mip_sw = MIP_VSEIP;
        assert_ne!(s.vs_pending_mask(), 0);
        assert_eq!(s.h_aia_vstopi_value(None), 0);

        struct RecBus {
            calls: Vec<(u32, Privilege, bool, u32, u16, u64, u64)>,
            fail: bool,
            ret: u64,
        }
        impl Bus for RecBus {
            fn fetch_half(&mut self, _pc: u64) -> Result<u16, BusError> {
                Ok(0)
            }
            fn read(&mut self, _addr: u64, _width: u32) -> Result<u64, BusError> {
                Ok(0)
            }
            fn write(&mut self, _addr: u64, _width: u32, _value: u64) -> Result<(), BusError> {
                Ok(())
            }
            fn memory_attrs(&self, _addr: u64) -> ir::event::MemoryAttrs {
                ir::event::MemoryAttrs::ram()
            }
            fn irq_lines(&self, _hart: u32) -> IrqLines {
                IrqLines::default()
            }
            fn imsic_rmw(
                &mut self,
                hart: u32,
                privilege: Privilege,
                virt: bool,
                vgein: u32,
                isel: u16,
                new_val: u64,
                wr_mask: u64,
            ) -> Result<u64, BusError> {
                self.calls
                    .push((hart, privilege, virt, vgein, isel, new_val, wr_mask));
                if self.fail {
                    Err(BusError::BadAccess {
                        addr: 0,
                        width: 8,
                        write: false,
                    })
                } else {
                    Ok(self.ret)
                }
            }
        }

        let csr_insn = |op: Op, rd: Reg, rs1: Reg, addr: CsrAddr| Instruction {
            raw: RawInsn { bits: 0x73, len: 4 },
            op,
            rd: Some(rd),
            rs1: Some(rs1),
            rs2: None,
            rs3: None,
            imm: None,
            csr: Some(addr),
        };

        let t0 = Reg::x(5).unwrap();
        let mut hart = Hart::new(0x8000_0000, hypervisor_aia_profile());
        hart.state.geilen = 1;
        hart.state.mode = Privilege::Supervisor;
        hart.state.hstatus = 1 << 12; // VGEIN=1
        let mut bus = RecBus {
            calls: Vec::new(),
            fail: false,
            ret: 0,
        };
        let mut obs = Observation::inactive();

        // HS read of vstopei dispatches one IMSIC TOPEI read with virt=true.
        bus.ret = (9 << 16) | 9;
        let ins = csr_insn(Op::Csrrs, t0, Reg::ZERO, csr::VSTOPEI);
        let out = hart.execute(&ins, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Next(_)));
        assert_eq!(hart.state().read_x(t0), bus.ret);
        assert_eq!(
            bus.calls,
            vec![(0, Privilege::Supervisor, true, 1, 0x200, u64::MAX, 0)]
        );
        // Bus rejection at HS is an illegal instruction and leaves rd untouched.
        bus.calls.clear();
        bus.fail = true;
        hart.state.write_x(t0, 0);
        let out = hart.execute(&ins, 0x1000, &mut bus, &mut obs);
        assert!(matches!(
            out,
            Exec::Trap(t) if t.cause == TrapCause::IllegalInstruction
        ));
        assert_eq!(hart.state().read_x(t0), 0);
        assert_eq!(bus.calls.len(), 1);

        // V=1: stopei translates to the guest TOPEI; bus rejection raises VI.
        hart.state.virtual_enabled = true;
        bus.fail = false;
        bus.ret = (3 << 16) | 3;
        bus.calls.clear();
        let ins_stopei = csr_insn(Op::Csrrs, t0, Reg::ZERO, csr::STOPEI);
        let out = hart.execute(&ins_stopei, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Next(_)));
        assert_eq!(hart.state().read_x(t0), bus.ret);
        assert_eq!(
            bus.calls,
            vec![(0, Privilege::Supervisor, true, 1, 0x200, u64::MAX, 0)]
        );
        bus.fail = true;
        bus.calls.clear();
        let out = hart.execute(&ins_stopei, 0x1000, &mut bus, &mut obs);
        assert!(matches!(
            out,
            Exec::Trap(t) if t.cause == TrapCause::VirtualInstruction
        ));
        // V=1 direct vstopei and VGEIN=0 stopi fault before any bus access.
        bus.fail = false;
        bus.calls.clear();
        let ins_vstopei = csr_insn(Op::Csrrs, t0, Reg::ZERO, csr::VSTOPEI);
        let out = hart.execute(&ins_vstopei, 0x1000, &mut bus, &mut obs);
        assert!(matches!(
            out,
            Exec::Trap(t) if t.cause == TrapCause::VirtualInstruction
        ));
        assert!(bus.calls.is_empty());
        hart.state.hstatus = 0;
        let out = hart.execute(&ins_stopei, 0x1000, &mut bus, &mut obs);
        assert!(matches!(
            out,
            Exec::Trap(t) if t.cause == TrapCause::VirtualInstruction
        ));
        assert!(bus.calls.is_empty());
        hart.state.virtual_enabled = false;
        let out = hart.execute(&ins_vstopei, 0x1000, &mut bus, &mut obs);
        assert!(matches!(
            out,
            Exec::Trap(t) if t.cause == TrapCause::IllegalInstruction
        ));
        assert!(bus.calls.is_empty());

        // V=1 stopi with rd != x0 queries TOPEI from the guest file, then selects vstopi.
        hart.state.virtual_enabled = true;
        hart.state.hstatus = 1 << 12;
        hart.state.mie = MIP_VSEIP;
        hart.state.mip_sw = 0;
        hart.state.hvictl = 0;
        hart.state.sync_irq_lines(IrqLines {
            hgeip: 0x2,
            ..Default::default()
        });
        bus.ret = (9 << 16) | 9;
        bus.calls.clear();
        let ins_stopi = csr_insn(Op::Csrrs, t0, Reg::ZERO, csr::STOPI);
        let out = hart.execute(&ins_stopi, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Next(_)));
        assert_eq!(hart.state().read_x(t0), 0x90001);
        assert_eq!(
            bus.calls,
            vec![(0, Privilege::Supervisor, true, 1, 0x200, 0, 0)]
        );
        hart.state.hvictl = HVICTL_IPRIOM;
        bus.ret = (9 << 16) | 0x20;
        bus.calls.clear();
        let out = hart.execute(&ins_stopi, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Next(_)));
        assert_eq!(hart.state().read_x(t0), 0x90020);
        assert_eq!(bus.calls.len(), 1);
        // rd = x0 skips the TOPEI query entirely (QEMU ret_value == NULL).
        hart.state.hvictl = 0;
        bus.ret = (9 << 16) | 9;
        bus.calls.clear();
        let ins_x0 = csr_insn(Op::Csrrs, Reg::ZERO, Reg::ZERO, csr::STOPI);
        let out = hart.execute(&ins_x0, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Next(_)));
        assert!(bus.calls.is_empty());
        // Query returning 0 or no pending source falls back to the local value.
        bus.ret = 0;
        bus.calls.clear();
        let out = hart.execute(&ins_stopi, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Next(_)));
        assert_eq!(hart.state().read_x(t0), 0x90001);
        assert_eq!(bus.calls.len(), 1);
        hart.state.mie = 0;
        bus.calls.clear();
        let out = hart.execute(&ins_stopi, 0x1000, &mut bus, &mut obs);
        assert!(matches!(out, Exec::Next(_)));
        assert_eq!(hart.state().read_x(t0), 0);
        assert!(bus.calls.is_empty());
        // HS read of vstopi uses the same query/selection path.
        hart.state.virtual_enabled = false;
        hart.state.mie = MIP_VSEIP;
        bus.ret = (9 << 16) | 9;
        bus.calls.clear();
        let out = hart.execute(&ins_vstopei, 0x1000, &mut bus, &mut obs);
        // vstopei on the HS path is the TOPEI register itself, not vstopi.
        // (vstopi is exercised through stopi at V=1 above.)
        assert!(matches!(out, Exec::Next(_)));
        assert_eq!(hart.state().read_x(t0), bus.ret);
        assert_eq!(
            bus.calls,
            vec![(0, Privilege::Supervisor, true, 1, 0x200, u64::MAX, 0)]
        );
        // Writes to the read-only TOPI CSRs are illegal instructions.
        let ins_wr = csr_insn(Op::Csrrw, Reg::ZERO, Reg::ZERO, csr::VSTOPI);
        let out = hart.execute(&ins_wr, 0x1000, &mut bus, &mut obs);
        assert!(matches!(
            out,
            Exec::Trap(t) if t.cause == TrapCause::IllegalInstruction
        ));
    }
}
