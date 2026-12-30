// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Architectural state of one hart (serializable values only; no host state).
//!
//! CSR access rules and Warl behaviour live in csr.rs; trace/timing never reads host clocks
//! from here. Counters advance only through tick(), which honours mcountinhibit.

use isa::{Extension, Privilege, Profile, Reg};

use crate::csr::{
    HVICTL_VALID_MASK, HVIEN_WRITABLE_MASK, HVIP_WRITABLE_MASK, HVIPRIO_WRITABLE_IRQS,
    LOCAL_INTERRUPTS, MENVCFG_ADUE, MSTATUS_FS_MASK, MSTATUS_MPP_MASK, MSTATUS_MPRV, MSTATUS_MPV,
    MSTATUS_RESET, MSTATUS_VS, SENVCFG_MASK, default_hviprio, default_iprio_m, default_iprio_s,
};
use crate::ame::{AME_ACC_BYTES, AME_FFLAGS_MASK, AME_MREG_BYTES, AME_STATUS_UN, AmeState};
use crate::debug::{DebugState, NUM_TRIGGERS, Trigger, valid_dcsr, valid_trigger};
use crate::hooks::TranslationContext;
use crate::mmu;
use crate::pmp::{Pmp, PmpDecodeError};

/// Vector register file width in bytes (VLEN=128 for the `rvv` profile, ADR 0025).
pub const VLENB: usize = 16;
/// Writable `vstart` bits: lg2(VLEN) = 7 (values 0..=127).
pub(crate) const VSTART_MAX: u64 = (VLENB as u64) * 8 - 1;
/// `vtype` bits defined by Zve64x: vill (bit 63) plus vma/vta/vsew/vlmul (bits 7:0).
const VTYPE_VALID_MASK: u64 = (1u64 << 63) | 0xff;

/// Trap registers active for the current privilege, for debugger stop reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrapInfo {
    /// Raw cause register (MCAUSE or SCAUSE); bit 63 is set for interrupts.
    pub cause: u64,
    /// Raw exception pc (MEPC or SEPC).
    pub epc: u64,
    /// Raw trap value (MTVAL or STVAL).
    pub tval: u64,
    /// True when the trap state lives in the S-level CSRs (delegated or taken in S/U).
    pub delegated: bool,
}

/// Fail-closed decode errors for the hart state checkpoint payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    Truncated,
    TrailingBytes,
    InvalidMode(u8),
    InvalidFcsr(u32),
    InvalidPmp(PmpDecodeError),
    InvalidReservationTag(u8),
    InvalidReservationWidth(u32),
    InvalidAiaSelect(u16),
    InvalidAiaPriority(&'static str),
    InvalidHInterrupt(&'static str),
    InvalidSenvcfg(u64),
    InvalidRvvVtype(u64),
    InvalidRvvVl(u64),
    InvalidRvvVstart(u64),
    InvalidRvvVxrm(u64),
    InvalidRvvVxsat(u64),
    InvalidRvvVcsr(u64),
    InvalidVirtualEnabled(u8),
    InvalidXatp(&'static str),
    InvalidDebugState(&'static str),
    InvalidDebugModeTag(u8),
    InvalidAmeState(&'static str),
    VirtualInMachineMode,
    HartIdMismatch { expected: u32, found: u32 },
    ProfileMismatch,
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => write!(f, "hart state payload truncated"),
            Self::TrailingBytes => write!(f, "hart state payload has trailing bytes"),
            Self::InvalidMode(bits) => write!(f, "invalid privilege mode {bits}"),
            Self::InvalidFcsr(value) => write!(f, "invalid fcsr 0x{value:x}"),
            Self::InvalidPmp(e) => write!(f, "{e}"),
            Self::InvalidReservationTag(tag) => write!(f, "invalid reservation tag {tag}"),
            Self::InvalidReservationWidth(width) => {
                write!(f, "invalid reservation width {width}")
            }
            Self::InvalidAiaSelect(select) => write!(f, "invalid AIA select 0x{select:x}"),
            Self::InvalidAiaPriority(field) => write!(f, "invalid AIA priority {field}"),
            Self::InvalidHInterrupt(name) => write!(f, "invalid H interrupt state {name}"),
            Self::InvalidSenvcfg(value) => write!(f, "invalid senvcfg 0x{value:x}"),
            Self::InvalidRvvVtype(value) => write!(f, "invalid rvv vtype 0x{value:x}"),
            Self::InvalidRvvVl(value) => write!(f, "invalid rvv vl 0x{value:x}"),
            Self::InvalidRvvVstart(value) => write!(f, "invalid rvv vstart 0x{value:x}"),
            Self::InvalidRvvVxrm(value) => write!(f, "invalid rvv vxrm 0x{value:x}"),
            Self::InvalidRvvVxsat(value) => write!(f, "invalid rvv vxsat 0x{value:x}"),
            Self::InvalidRvvVcsr(value) => write!(f, "invalid rvv vcsr 0x{value:x}"),
            Self::InvalidVirtualEnabled(tag) => {
                write!(f, "invalid virtual_enabled tag {tag}")
            }
            Self::InvalidXatp(name) => write!(f, "invalid {name} mode"),
            Self::InvalidDebugState(name) => write!(f, "invalid debug state {name}"),
            Self::InvalidDebugModeTag(tag) => write!(f, "invalid debug_mode tag {tag}"),
            Self::InvalidAmeState(name) => write!(f, "invalid AME state {name}"),
            Self::VirtualInMachineMode => {
                write!(f, "virtual_enabled set while in Machine mode")
            }
            Self::HartIdMismatch { expected, found } => {
                write!(f, "hart id mismatch: expected {expected}, found {found}")
            }
            Self::ProfileMismatch => write!(f, "profile-derived hart fields mismatch"),
        }
    }
}

impl std::error::Error for StateError {}

fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// VLMAX for a legal `vtype` value (vill clear): VLEN * LMUL / SEW with VLEN=128 bits,
/// ELEN=64, LMUL 1/8..8 and SEW 8/16/32/64. Returns `None` for reserved/illegal vtype.
pub(crate) fn vector_vlmax(vtype: u64) -> Option<u64> {
    let vsew = (vtype >> 3) & 0x7;
    let vlmul = vtype & 0x7;
    if vsew > 3 || vlmul == 4 {
        return None;
    }
    let sew_bits = 8u64 << vsew;
    // Fractional LMUL groups need ELEN >> (8 - vlmul) >= SEW.
    if vlmul >= 5 && (64u64 >> (8 - vlmul)) < sew_bits {
        return None;
    }
    let (num, den) = if vlmul <= 3 {
        (1u64 << vlmul, 1u64)
    } else {
        (1u64, 1u64 << (8 - vlmul))
    };
    let vlmax = (VLENB as u64) * 8 * num / (sew_bits * den);
    (vlmax > 0).then_some(vlmax)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], StateError> {
        let end = self.pos.checked_add(len).ok_or(StateError::Truncated)?;
        let slice = self.bytes.get(self.pos..end).ok_or(StateError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, StateError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, StateError> {
        let bytes: [u8; 2] = self.take(2)?.try_into().expect("2 bytes");
        Ok(u16::from_le_bytes(bytes))
    }

    fn u32(&mut self) -> Result<u32, StateError> {
        let bytes: [u8; 4] = self.take(4)?.try_into().expect("4 bytes");
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, StateError> {
        let bytes: [u8; 8] = self.take(8)?.try_into().expect("8 bytes");
        Ok(u64::from_le_bytes(bytes))
    }
}

#[derive(Debug, Clone)]
pub struct State {
    pub(crate) pc: u64,
    pub(crate) x: [u64; 32],
    pub(crate) f: [u64; 32],
    /// Floating-point control/status register: frm[7:5], fflags[4:0].
    pub(crate) fcsr: u32,
    pub(crate) mode: Privilege,
    pub(crate) misa: u64,
    pub(crate) mstatus: u64,
    pub(crate) mtvec: u64,
    pub(crate) mepc: u64,
    pub(crate) mcause: u64,
    pub(crate) mtval: u64,
    pub(crate) mscratch: u64,
    pub(crate) medeleg: u64,
    /// Interrupt delegation/CSR state. mip_sw holds writable S/VS software bits; mip_hw
    /// mirrors ACLINT/PLIC lines sampled at the step boundary.
    pub(crate) mideleg: u64,
    pub(crate) mie: u64,
    pub(crate) mip_sw: u64,
    pub(crate) mip_hw: u64,
    pub(crate) menvcfg: u64,
    pub(crate) mcounteren: u64,
    pub(crate) mcountinhibit: u64,
    // Supervisor CSRs.
    pub(crate) stvec: u64,
    pub(crate) scounteren: u64,
    /// S-mode environment configuration (shared by HS and VS; no banked `vsenvcfg`).
    pub(crate) senvcfg: u64,
    pub(crate) sscratch: u64,
    pub(crate) sepc: u64,
    pub(crate) scause: u64,
    pub(crate) stval: u64,
    pub(crate) satp: u64,
    pub(crate) cycle: u64,
    pub(crate) instret: u64,
    /// PMP entries/addresses (16 entries, 54-bit pmpaddr, 4-byte granularity).
    pub(crate) pmp: Pmp,
    /// Mask applied to mepc/trap epc: ~1 with C (IALIGN=16), ~3 without C (IALIGN=32).
    pub(crate) epc_mask: u64,
    /// Hart identifier (mhartid) and boot a0 argument on multi-hart boards.
    pub(crate) hartid: u32,
    /// Selected ISA profile (not serialized; supplied by the hart/checkpoint profile).
    pub(crate) profile: Profile,
    /// Sstc timer compare (reset 0; meaningful only with `menvcfg.STCE`).
    pub(crate) stimecmp: u64,
    /// Last sampled platform time (ACLINT mtime), refreshed at every step boundary.
    pub(crate) time: u64,
    /// Sdtrig/Sdext state (ADR 0052): trigger module, context filters, dcsr/dpc/dscratch.
    pub(crate) debug: DebugState,
    /// Zihpm counter storage for mhpmcounter3..18 (no event sampling in this model).
    pub(crate) mhpmcounter: [u64; 16],
    /// Zihpm event storage for mhpmevent3..31 (WARL mask applied on write).
    pub(crate) mhpmevent: [u64; 29],
    /// AIA indirect-select CSRs (Smaia/Ssaia); reset 0.
    pub(crate) miselect: u16,
    pub(crate) siselect: u16,
    /// AIA per-interrupt priority storage (`miprio`/`siprio`, 64 bytes each).
    pub(crate) miprio: [u8; 64],
    pub(crate) siprio: [u8; 64],
    /// LR/SC reservation: (virtual address, physical address, width, value observed).
    /// Cleared by SC or by a write to an overlapping range from any hart.
    pub(crate) reservation: Option<(u64, u64, u32, u64)>,
    // Hypervisor extension (ADR 0020). `virtual_enabled` is the architectural V bit (QEMU
    // env->virt_enabled): true while executing in VS/VU mode. While it is set, the active
    // CSRs (mstatus/stvec/sscratch/sepc/scause/stval/satp) hold the VS values swapped in at
    // VS entry; the `_hs` fields hold the HS-level copies swapped out.
    pub(crate) virtual_enabled: bool,
    pub(crate) mstatus_hs: u64,
    pub(crate) stvec_hs: u64,
    pub(crate) sscratch_hs: u64,
    pub(crate) sepc_hs: u64,
    pub(crate) scause_hs: u64,
    pub(crate) stval_hs: u64,
    pub(crate) satp_hs: u64,
    pub(crate) vsstatus: u64,
    pub(crate) vstvec: u64,
    pub(crate) vsscratch: u64,
    pub(crate) vsepc: u64,
    pub(crate) vscause: u64,
    pub(crate) vstval: u64,
    pub(crate) vsatp: u64,
    pub(crate) hstatus: u64,
    pub(crate) hedeleg: u64,
    pub(crate) hideleg: u64,
    pub(crate) htimedelta: u64,
    pub(crate) hcounteren: u64,
    pub(crate) henvcfg: u64,
    pub(crate) hgatp: u64,
    pub(crate) hgeie: u64,
    /// H-AIA guest external interrupt state (ADR 0021): sampled guest file lines,
    /// virtual interrupt enables/pending/priority, hvictl and VS-level indirect select.
    /// `geilen` is platform-injected from the board's S-level IMSIC guest count and is
    /// never serialized.
    pub(crate) hgeip: u64,
    pub(crate) hvien: u64,
    pub(crate) hvip: u64,
    pub(crate) hvictl: u64,
    pub(crate) vsie: u64,
    pub(crate) vsiselect: u16,
    pub(crate) hviprio: [u8; 64],
    pub(crate) geilen: u8,
    pub(crate) htval: u64,
    pub(crate) htinst: u64,
    pub(crate) vstimecmp: u64,
    pub(crate) mtval2: u64,
    pub(crate) mtinst: u64,
    /// Transient trap-reporting latches (QEMU two_stage_lookup / guest_phys_fault_addr /
    /// bins / two_stage_indirect_lookup); never serialized.
    pub(crate) two_stage_lookup: bool,
    pub(crate) two_stage_indirect_lookup: bool,
    pub(crate) guest_phys_fault_addr: u64,
    pub(crate) bins: u64,
    /// Vector extension state (ADR 0025, Zve64x, VLEN=128): 32 x 16-byte vector
    /// registers (little-endian lane bytes), the `vtype` CSR value (bit 63 is `vill`),
    /// `vl`, `vstart`, `vxrm` (0..=3) and `vxsat`. Serialized only for profiles that
    /// contain Zve64x; frozen profiles keep their exact checkpoint payload length.
    pub(crate) v: [[u8; VLENB]; 32],
    pub(crate) vtype: u64,
    pub(crate) vl: u64,
    pub(crate) vstart: u64,
    pub(crate) vxrm: u8,
    pub(crate) vxsat: bool,
    /// AME (Ztt) v0.6 opt-in pilot state (ADR 0069); serialized only for `ame`.
    pub(crate) ame: AmeState,
}

// Transient trap-reporting latches (`two_stage_lookup`, `two_stage_indirect_lookup`,
// `guest_phys_fault_addr`, `bins`) hold QEMU env scratch between fetch/translate/trap and
// are neither serialized nor part of architectural state identity, so equality ignores
// them (a restored state starts with them cleared).
impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        self.pc == other.pc
            && self.x == other.x
            && self.f == other.f
            && self.fcsr == other.fcsr
            && self.mode == other.mode
            && self.misa == other.misa
            && self.mstatus == other.mstatus
            && self.mtvec == other.mtvec
            && self.mepc == other.mepc
            && self.mcause == other.mcause
            && self.mtval == other.mtval
            && self.mscratch == other.mscratch
            && self.medeleg == other.medeleg
            && self.mideleg == other.mideleg
            && self.mie == other.mie
            && self.mip_sw == other.mip_sw
            && self.mip_hw == other.mip_hw
            && self.menvcfg == other.menvcfg
            && self.mcounteren == other.mcounteren
            && self.mcountinhibit == other.mcountinhibit
            && self.stvec == other.stvec
            && self.scounteren == other.scounteren
            && self.senvcfg == other.senvcfg
            && self.sscratch == other.sscratch
            && self.sepc == other.sepc
            && self.scause == other.scause
            && self.stval == other.stval
            && self.satp == other.satp
            && self.cycle == other.cycle
            && self.instret == other.instret
            && self.pmp == other.pmp
            && self.epc_mask == other.epc_mask
            && self.hartid == other.hartid
            && self.profile == other.profile
            && self.stimecmp == other.stimecmp
            && self.time == other.time
            && self.mhpmcounter == other.mhpmcounter
            && self.mhpmevent == other.mhpmevent
            && self.miselect == other.miselect
            && self.siselect == other.siselect
            && self.miprio == other.miprio
            && self.siprio == other.siprio
            && self.reservation == other.reservation
            && self.virtual_enabled == other.virtual_enabled
            && self.mstatus_hs == other.mstatus_hs
            && self.stvec_hs == other.stvec_hs
            && self.sscratch_hs == other.sscratch_hs
            && self.sepc_hs == other.sepc_hs
            && self.scause_hs == other.scause_hs
            && self.stval_hs == other.stval_hs
            && self.satp_hs == other.satp_hs
            && self.vsstatus == other.vsstatus
            && self.vstvec == other.vstvec
            && self.vsscratch == other.vsscratch
            && self.vsepc == other.vsepc
            && self.vscause == other.vscause
            && self.vstval == other.vstval
            && self.vsatp == other.vsatp
            && self.hstatus == other.hstatus
            && self.hedeleg == other.hedeleg
            && self.hideleg == other.hideleg
            && self.htimedelta == other.htimedelta
            && self.hcounteren == other.hcounteren
            && self.henvcfg == other.henvcfg
            && self.hgatp == other.hgatp
            && self.hgeie == other.hgeie
            && self.hgeip == other.hgeip
            && self.hvien == other.hvien
            && self.hvip == other.hvip
            && self.hvictl == other.hvictl
            && self.vsie == other.vsie
            && self.vsiselect == other.vsiselect
            && self.hviprio == other.hviprio
            && self.geilen == other.geilen
            && self.htval == other.htval
            && self.htinst == other.htinst
            && self.vstimecmp == other.vstimecmp
            && self.mtval2 == other.mtval2
            && self.mtinst == other.mtinst
            && self.v == other.v
            && self.vtype == other.vtype
            && self.vl == other.vl
            && self.vstart == other.vstart
            && self.vxrm == other.vxrm
            && self.vxsat == other.vxsat
            && self.ame == other.ame
    }
}

impl Eq for State {}

impl State {
    pub fn new(pc: u64, profile: Profile) -> Self {
        Self::with_hartid(pc, profile, 0)
    }

    /// Build state for `hartid` at `pc` (mhartid reads this value).
    pub fn with_hartid(pc: u64, profile: Profile, hartid: u32) -> Self {
        // MXL=2 (RV64) + implemented extensions. S (bit 18) and U (bit 20) are always set,
        // matching the frozen QEMU oracle's rv64imafdc base; misa remains WARL (writes
        // ignored). The B bit stays clear even though Zba/Zbb/Zbs are implemented so the
        // reported base matches the oracle (OpenSBI derives its Base ISA banner from misa;
        // QEMU reports rv64imafdc, not rv64imafdcb).
        let mut misa = (2u64 << 62) | (1 << 18) | (1 << 20);
        if profile.contains(Extension::I) {
            misa |= 1 << 8;
        }
        if profile.contains(Extension::M) {
            misa |= 1 << 12;
        }
        if profile.contains(Extension::A) {
            misa |= 1 << 0;
        }
        if profile.contains(Extension::C) {
            misa |= 1 << 2;
        }
        if profile.contains(Extension::D) {
            misa |= 1 << 3;
        }
        if profile.contains(Extension::F) {
            misa |= 1 << 5;
        }
        if profile.contains(Extension::H) {
            misa |= 1 << 7;
        }
        if profile.contains(Extension::V) {
            misa |= 1 << 21;
        }
        let epc_mask = if profile.contains(Extension::C) {
            !1u64
        } else {
            !3u64
        };
        Self {
            hartid,
            pc,
            x: [0; 32],
            f: [0; 32],
            fcsr: 0,
            mode: Privilege::Machine,
            misa,
            // QEMU 11.1.3 reset state: SXL=UXL=2 (RV64), MPP=U, FS=Off, MIE=MPRV=0.
            mstatus: MSTATUS_RESET,
            mtvec: 0,
            mepc: 0,
            mcause: 0,
            mtval: 0,
            mscratch: 0,
            medeleg: 0,
            // QEMU H reset: mideleg bits 10, 6, 2 and 12 are read-only 1 (HS interrupts).
            mideleg: if profile.contains(Extension::H) {
                0x1444
            } else {
                0
            },
            mie: 0,
            mip_sw: 0,
            mip_hw: 0,
            // QEMU reset: !svade && svadu sets ADUE; profiles without Svadu stay 0.
            menvcfg: if profile.contains(Extension::Svadu) {
                MENVCFG_ADUE
            } else {
                0
            },
            mcounteren: 0,
            mcountinhibit: 0,
            stvec: 0,
            scounteren: 0,
            senvcfg: 0,
            sscratch: 0,
            sepc: 0,
            scause: 0,
            stval: 0,
            satp: 0,
            cycle: 0,
            instret: 0,
            pmp: Pmp::new(),
            epc_mask,
            profile,
            stimecmp: 0,
            time: 0,
            debug: DebugState::reset(),
            mhpmcounter: [0; 16],
            mhpmevent: [0; 29],
            miselect: 0,
            siselect: 0,
            // QEMU TCG reset initializes priorities from `default_iprio` (ext slot 0).
            miprio: if profile.contains(Extension::Smaia) {
                default_iprio_m()
            } else {
                [0; 64]
            },
            siprio: if profile.contains(Extension::Ssaia) {
                default_iprio_s()
            } else {
                [0; 64]
            },
            reservation: None,
            virtual_enabled: false,
            mstatus_hs: if profile.contains(Extension::H) {
                MSTATUS_RESET
            } else {
                0
            },
            stvec_hs: 0,
            sscratch_hs: 0,
            sepc_hs: 0,
            scause_hs: 0,
            stval_hs: 0,
            satp_hs: 0,
            vsstatus: if profile.contains(Extension::H) {
                MSTATUS_RESET
            } else {
                0
            },
            vstvec: 0,
            vsscratch: 0,
            vsepc: 0,
            vscause: 0,
            vstval: 0,
            vsatp: 0,
            hstatus: 0,
            hedeleg: 0,
            hideleg: 0,
            htimedelta: 0,
            hcounteren: 0,
            henvcfg: 0,
            hgatp: 0,
            hgeie: 0,
            hgeip: 0,
            hvien: 0,
            hvip: 0,
            hvictl: 0,
            vsie: 0,
            vsiselect: 0,
            // QEMU TCG reset seeds hviprio from miprio for the non-rdzero guest slots.
            hviprio: if profile.contains(Extension::H) && profile.contains(Extension::Ssaia) {
                default_hviprio()
            } else {
                [0; 64]
            },
            geilen: 0,
            htval: 0,
            htinst: 0,
            vstimecmp: 0,
            mtval2: 0,
            mtinst: 0,
            two_stage_lookup: false,
            two_stage_indirect_lookup: false,
            guest_phys_fault_addr: 0,
            bins: 0,
            v: [[0; VLENB]; 32],
            // QEMU reset: vill=1 (vtype reads 1<<63), vl/vstart/vxrm/vxsat zero.
            vtype: if profile.contains(Extension::Zve64x) {
                1u64 << 63
            } else {
                0
            },
            vl: 0,
            vstart: 0,
            vxrm: 0,
            vxsat: false,
            ame: AmeState::reset(),
        }
    }

    pub fn pc(&self) -> u64 {
        self.pc
    }

    /// Hart identifier reported by the read-only mhartid CSR.
    pub fn hartid(&self) -> u32 {
        self.hartid
    }

    pub fn mode(&self) -> Privilege {
        self.mode
    }

    /// Trap registers active for the current privilege: M-level CSRs in M-mode, S-level
    /// CSRs otherwise (trap entry switches `mode` to the target privilege). Used for debugger
    /// stop reasons and register inspection.
    pub fn trap_info(&self) -> TrapInfo {
        if self.mode == Privilege::Machine {
            TrapInfo {
                cause: self.mcause,
                epc: self.mepc,
                tval: self.mtval,
                delegated: false,
            }
        } else {
            TrapInfo {
                cause: self.scause,
                epc: self.sepc,
                tval: self.stval,
                delegated: true,
            }
        }
    }

    /// Read an integer register; x0 always reads zero. F-register arguments yield 0.
    pub fn read_x(&self, reg: Reg) -> u64 {
        match reg {
            Reg::X(0) | Reg::F(_) => 0,
            Reg::X(i) => self.x[i as usize],
        }
    }

    /// Write an integer register; writes to x0 are dropped. F-register arguments are ignored.
    pub fn write_x(&mut self, reg: Reg, value: u64) {
        if let Reg::X(i) = reg
            && i != 0
        {
            self.x[i as usize] = value;
        }
    }

    /// Read a floating-point register (raw 64-bit bits; NaN boxing is handled by FP ops).
    pub fn read_f(&self, reg: Reg) -> u64 {
        match reg {
            Reg::F(i) => self.f[i as usize],
            Reg::X(_) => 0,
        }
    }

    /// Mark mstatus.FS dirty (QEMU mark_fs_dirty): the active mstatus always, and the
    /// saved HS copy too while running in VS mode (V=1).
    pub(crate) fn mark_fs_dirty(&mut self) {
        self.mstatus |= MSTATUS_FS_MASK;
        if self.virtual_enabled {
            self.mstatus_hs |= MSTATUS_FS_MASK;
        }
    }

    /// Write a floating-point register and mark mstatus.FS dirty (QEMU mark_fs_dirty).
    pub fn write_f(&mut self, reg: Reg, value: u64) {
        if let Reg::F(i) = reg {
            self.f[i as usize] = value;
            self.mark_fs_dirty();
        }
    }

    /// True when mstatus.FS is Initial/Clean/Dirty (FP instructions and FP CSRs legal).
    /// While V=1 the saved HS mstatus.FS must also be enabled (QEMU fp_enabled).
    #[inline]
    pub fn fp_enabled(&self) -> bool {
        self.mstatus & MSTATUS_FS_MASK != 0
            && (!self.virtual_enabled || self.mstatus_hs & MSTATUS_FS_MASK != 0)
    }

    /// True when the `rvv` profile is active and mstatus.VS is not Off: vector
    /// instructions and vector CSRs are legal only in this state. While V=1 the saved
    /// HS mstatus.VS must also be enabled (QEMU `riscv_cpu_vector_enabled`).
    #[inline]
    pub(crate) fn vector_enabled(&self) -> bool {
        self.profile.contains(Extension::Zve64x)
            && self.mstatus & MSTATUS_VS != 0
            && (!self.virtual_enabled || self.mstatus_hs & MSTATUS_VS != 0)
    }

    /// Mark mstatus.VS Dirty after a vector instruction (QEMU `mark_vs_dirty`): the
    /// active mstatus always, and the saved HS copy too while running in VS mode (V=1).
    pub(crate) fn mark_vs_dirty(&mut self) {
        if self.profile.contains(Extension::Zve64x) {
            self.mstatus |= MSTATUS_VS;
            if self.virtual_enabled {
                self.mstatus_hs |= MSTATUS_VS;
            }
        }
    }

    /// Mark only the active mstatus.VS Dirty (QEMU vector CSR write handlers set
    /// `env->mstatus |= MSTATUS_VS` without touching the HS bank).
    pub(crate) fn mark_vs_dirty_active(&mut self) {
        if self.profile.contains(Extension::Zve64x) {
            self.mstatus |= MSTATUS_VS;
        }
    }

    /// Effective data privilege and virtualization: MPRV redirects to MPP (and MPV redirects
    /// to two-stage translation when MPP != M); instruction fetch and commits use the real
    /// mode and V bit.
    pub(crate) fn effective_data_priv(&self) -> (Privilege, bool) {
        if self.mode == Privilege::Machine && self.mstatus & MSTATUS_MPRV != 0 {
            let mpp = ((self.mstatus & MSTATUS_MPP_MASK) >> 11) as u8;
            let mode = Privilege::from_bits(mpp).unwrap_or(self.mode);
            let virt = self.mstatus & MSTATUS_MPV != 0 && mode != Privilege::Machine;
            (mode, virt)
        } else {
            (self.mode, self.virtual_enabled)
        }
    }

    /// Translation context for the given effective privilege and virtualization. The ASID
    /// comes from the active satp while V=1 (VS-stage root swapped in) and from vsatp for a
    /// background two-stage access (MPRV+MPV, V=0).
    pub(crate) fn translation_context(
        &self,
        privilege: Privilege,
        virt: bool,
    ) -> TranslationContext {
        if virt {
            let root_satp = if self.virtual_enabled {
                self.satp
            } else {
                self.vsatp
            };
            TranslationContext::two_stage(
                privilege,
                mmu::satp_asid(root_satp),
                mmu::hgatp_vmid(self.hgatp),
            )
        } else {
            TranslationContext::first_stage(privilege, mmu::satp_asid(self.satp))
        }
    }

    /// Debugger virtual-to-physical translation: same walk/PMP/permission checks as a guest
    /// data access, but the page-table walk never writes A/D bits back (a debugger probe must
    /// not mutate guest memory).
    pub fn debug_translate(
        &self,
        va: u64,
        size: u64,
        access: ir::event::AccessKind,
        bus: &mut impl crate::bus::Bus,
    ) -> Result<u64, mmu::MmuError> {
        let (eff, virt) = self.effective_data_priv();
        let ctx = self.translation_context(eff, virt);
        mmu::translate_read_only(self, va, size, access, ctx, bus)
    }

    /// Current LR reservation, if any (checkpoint/diagnostics).
    pub fn reservation(&self) -> Option<(u64, u64, u32, u64)> {
        self.reservation
    }

    /// Deterministic little-endian state payload (checkpoint `state_abi = 2`).
    ///
    /// Derived fields (`misa`, `epc_mask`) are recomputed from the profile on decode and
    /// never serialized; `x0` is implicit zero. The payload carries the 25 architectural
    /// u64 words (adding `stimecmp`/`time` over ABI 1), then the 16 `mhpmcounter` and 29
    /// `mhpmevent` storage words (Zihpm, ADR 0015); capability sections append after
    /// them (Smaia/Ssaia ADR 0019, H ADR 0020, H-AIA ADR 0021, senvcfg ADR 0022).
    pub fn encode_checkpoint(&self, out: &mut Vec<u8>) {
        put_u64(out, self.pc);
        for value in &self.x[1..] {
            put_u64(out, *value);
        }
        for value in &self.f {
            put_u64(out, *value);
        }
        put_u32(out, self.fcsr);
        out.push(self.mode.bits());
        for value in [
            self.mstatus,
            self.mtvec,
            self.mepc,
            self.mcause,
            self.mtval,
            self.mscratch,
            self.medeleg,
            self.mideleg,
            self.mie,
            self.mip_sw,
            self.mip_hw,
            self.menvcfg,
            self.mcounteren,
            self.mcountinhibit,
            self.stvec,
            self.scounteren,
            self.sscratch,
            self.sepc,
            self.scause,
            self.stval,
            self.satp,
            self.cycle,
            self.instret,
            self.stimecmp,
            self.time,
        ] {
            put_u64(out, value);
        }
        put_u32(out, self.hartid);
        out.extend_from_slice(self.pmp.raw_cfg());
        for value in self.pmp.raw_addr() {
            put_u64(out, *value);
        }
        match self.reservation {
            Some((va, pa, width, value)) => {
                out.push(1);
                put_u64(out, va);
                put_u64(out, pa);
                put_u32(out, width);
                put_u64(out, value);
            }
            None => out.push(0),
        }
        for value in self.mhpmcounter {
            put_u64(out, value);
        }
        for value in self.mhpmevent {
            put_u64(out, value);
        }
        // AIA appended sections: profiles without Smaia keep the exact 1226-byte payload.
        if self.profile.contains(Extension::Smaia) {
            put_u16(out, self.miselect);
            out.extend_from_slice(&self.miprio);
        }
        if self.profile.contains(Extension::Ssaia) {
            put_u16(out, self.siselect);
            out.extend_from_slice(&self.siprio);
        }
        // Hypervisor section (ADR 0020): V bit plus the 27 swapped/H/VS words (217 bytes).
        if self.profile.contains(Extension::H) {
            out.push(u8::from(self.virtual_enabled));
            for value in [
                self.mstatus_hs,
                self.stvec_hs,
                self.sscratch_hs,
                self.sepc_hs,
                self.scause_hs,
                self.stval_hs,
                self.satp_hs,
                self.vsstatus,
                self.vstvec,
                self.vsscratch,
                self.vsepc,
                self.vscause,
                self.vstval,
                self.vsatp,
                self.hstatus,
                self.hedeleg,
                self.hideleg,
                self.htimedelta,
                self.hcounteren,
                self.henvcfg,
                self.hgatp,
                self.hgeie,
                self.htval,
                self.htinst,
                self.vstimecmp,
                self.mtval2,
                self.mtinst,
            ] {
                put_u64(out, value);
            }
        }
        // H-AIA section (ADR 0021): profiles without H+Ssaia skip it (base 1226, aia
        // 1358, h 1451 bytes including the senvcfg section below); H+Ssaia appends 106 bytes.
        if self.profile.contains(Extension::H) && self.profile.contains(Extension::Ssaia) {
            put_u16(out, self.vsiselect);
            for value in [self.hvictl, self.hvien, self.hvip, self.vsie, self.hgeip] {
                put_u64(out, value);
            }
            out.extend_from_slice(&self.hviprio);
        }
        // S-mode envcfg section (ADR 0022): the shared HS/VS `senvcfg` word appended for
        // H profiles only (8 bytes) so frozen base/sstc/svadu/aia payloads stay unchanged
        // (h = 1451 bytes, hypervisor-aia = 1689 bytes).
        if self.profile.contains(Extension::H) {
            put_u64(out, self.senvcfg);
        }
        // Vector section (ADR 0025): 32 x 16-byte registers + six 8-byte CSR words,
        // appended only for profiles containing Zve64x (rvv = 1226 + 560 = 1786 bytes;
        // frozen payloads stay unchanged).
        if self.profile.contains(Extension::Zve64x) {
            for reg in &self.v {
                out.extend_from_slice(reg);
            }
            let vxrm = u64::from(self.vxrm);
            let vxsat = u64::from(self.vxsat as u8);
            for value in [
                self.vtype,
                self.vl,
                self.vstart,
                vxrm,
                vxsat,
                (vxrm << 1) | vxsat,
            ] {
                put_u64(out, value);
            }
        }
        // Debug section (ADR 0052): appended only for Sdtrig/Sdext profiles; frozen
        // profile payloads stay byte-for-byte unchanged.
        if self.profile.contains(Extension::Sdtrig) {
            put_u64(out, self.debug.tselect);
            put_u64(out, self.debug.mcontext);
            put_u64(out, self.debug.scontext);
            for trigger in &self.debug.triggers {
                put_u64(out, trigger.tdata1);
                put_u64(out, trigger.tdata2);
                put_u64(out, trigger.tdata3);
            }
        }
        if self.profile.contains(Extension::Sdext) {
            out.push(u8::from(self.debug.debug_mode));
            for value in [
                self.debug.dcsr,
                self.debug.dpc,
                self.debug.dscratch[0],
                self.debug.dscratch[1],
            ] {
                put_u64(out, value);
            }
        }
        // AME pilot section (ADR 0069): appended only for the opt-in `ame` profile so
        // frozen profile checkpoint payloads stay byte-for-byte unchanged.
        if self.profile.contains(Extension::Ame) {
            for reg in &self.ame.m {
                out.extend_from_slice(reg);
            }
            out.extend_from_slice(&self.ame.acc);
            for value in self.ame.md {
                put_u32(out, value);
            }
            for value in self.ame.ad {
                put_u32(out, value);
            }
            out.push(u8::from(self.ame.owned));
            put_u32(out, self.ame.amestype);
            out.push(self.ame.amefflags);
            out.push(u8::from(self.ame.amexsat));
            out.push(self.ame.amestatus);
        }
    }

    /// Decode a payload produced by [`State::encode_checkpoint`] for `profile` and
    /// `hartid`; bounds, masks and trailing bytes fail closed.
    pub fn decode_checkpoint(
        bytes: &[u8],
        profile: Profile,
        hartid: u32,
    ) -> Result<Self, StateError> {
        let mut cur = Cursor::new(bytes);
        let pc = cur.u64()?;
        let mut x = [0u64; 32];
        for slot in &mut x[1..] {
            *slot = cur.u64()?;
        }
        let mut f = [0u64; 32];
        for slot in &mut f {
            *slot = cur.u64()?;
        }
        let fcsr = cur.u32()?;
        if fcsr > 0xff {
            return Err(StateError::InvalidFcsr(fcsr));
        }
        let mode_bits = cur.u8()?;
        let mode = Privilege::from_bits(mode_bits).ok_or(StateError::InvalidMode(mode_bits))?;
        let mut words = [0u64; 25];
        for word in &mut words {
            *word = cur.u64()?;
        }
        let found_hartid = cur.u32()?;
        if found_hartid != hartid {
            return Err(StateError::HartIdMismatch {
                expected: hartid,
                found: found_hartid,
            });
        }
        let cfg: [u8; crate::pmp::PMP_ENTRIES] = cur
            .take(crate::pmp::PMP_ENTRIES)?
            .try_into()
            .expect("16 bytes");
        let mut addr = [0u64; crate::pmp::PMP_ENTRIES];
        for slot in &mut addr {
            *slot = cur.u64()?;
        }
        let pmp = Pmp::from_raw(cfg, addr).map_err(StateError::InvalidPmp)?;
        let reservation = match cur.u8()? {
            0 => None,
            1 => {
                let va = cur.u64()?;
                let pa = cur.u64()?;
                let width = cur.u32()?;
                if !matches!(width, 4 | 8) {
                    return Err(StateError::InvalidReservationWidth(width));
                }
                let value = cur.u64()?;
                Some((va, pa, width, value))
            }
            tag => return Err(StateError::InvalidReservationTag(tag)),
        };
        let mut mhpmcounter = [0u64; 16];
        for slot in &mut mhpmcounter {
            *slot = cur.u64()?;
        }
        let mut mhpmevent = [0u64; 29];
        for slot in &mut mhpmevent {
            *slot = cur.u64()?;
        }
        let mut miselect = 0u16;
        let mut miprio = [0u8; 64];
        if profile.contains(Extension::Smaia) {
            miselect = cur.u16()?;
            if miselect > 0x1ff {
                return Err(StateError::InvalidAiaSelect(miselect));
            }
            miprio.copy_from_slice(cur.take(64)?);
            if miprio[11] != 0 {
                return Err(StateError::InvalidAiaPriority("miprio external line"));
            }
        }
        let mut siselect = 0u16;
        let mut siprio = [0u8; 64];
        if profile.contains(Extension::Ssaia) {
            siselect = cur.u16()?;
            if siselect > 0x1ff {
                return Err(StateError::InvalidAiaSelect(siselect));
            }
            siprio.copy_from_slice(cur.take(64)?);
            if siprio[9] != 0 {
                return Err(StateError::InvalidAiaPriority("siprio external line"));
            }
        }
        let mut virtual_enabled = false;
        let mut hwords = [0u64; 27];
        if profile.contains(Extension::H) {
            virtual_enabled = match cur.u8()? {
                0 => false,
                1 => true,
                tag => return Err(StateError::InvalidVirtualEnabled(tag)),
            };
            for word in &mut hwords {
                *word = cur.u64()?;
            }
            if virtual_enabled && mode == Privilege::Machine {
                return Err(StateError::VirtualInMachineMode);
            }
            let valid_xatp = |value: u64| matches!(value >> 60, 0 | 8 | 9 | 10);
            if !valid_xatp(hwords[20]) {
                return Err(StateError::InvalidXatp("hgatp"));
            }
            if !valid_xatp(hwords[6]) {
                return Err(StateError::InvalidXatp("satp_hs"));
            }
            if !valid_xatp(hwords[13]) {
                return Err(StateError::InvalidXatp("vsatp"));
            }
        }
        let mut vsiselect = 0u16;
        let mut hvictl = 0u64;
        let mut hvien = 0u64;
        let mut hvip = 0u64;
        let mut vsie = 0u64;
        let mut hgeip = 0u64;
        let mut hviprio = [0u8; 64];
        if profile.contains(Extension::H) && profile.contains(Extension::Ssaia) {
            vsiselect = cur.u16()?;
            if vsiselect > 0x1ff {
                return Err(StateError::InvalidAiaSelect(vsiselect));
            }
            hvictl = cur.u64()?;
            hvien = cur.u64()?;
            hvip = cur.u64()?;
            vsie = cur.u64()?;
            hgeip = cur.u64()?;
            if hvictl & !HVICTL_VALID_MASK != 0 {
                return Err(StateError::InvalidHInterrupt("hvictl"));
            }
            if hvien & !HVIEN_WRITABLE_MASK != 0 {
                return Err(StateError::InvalidHInterrupt("hvien"));
            }
            if hvip & !HVIP_WRITABLE_MASK != 0 {
                return Err(StateError::InvalidHInterrupt("hvip"));
            }
            if vsie & !LOCAL_INTERRUPTS != 0 {
                return Err(StateError::InvalidHInterrupt("vsie"));
            }
            if hgeip & !0xfe != 0 {
                return Err(StateError::InvalidHInterrupt("hgeip"));
            }
            hviprio.copy_from_slice(cur.take(64)?);
            for (irq, prio) in hviprio.iter().enumerate() {
                if *prio != 0 && HVIPRIO_WRITABLE_IRQS & (1u64 << irq) == 0 {
                    return Err(StateError::InvalidAiaPriority("hviprio slot"));
                }
            }
        }
        let mut senvcfg = 0u64;
        if profile.contains(Extension::H) {
            senvcfg = cur.u64()?;
            if senvcfg & !SENVCFG_MASK != 0 {
                return Err(StateError::InvalidSenvcfg(senvcfg));
            }
        }
        let mut v = [[0u8; VLENB]; 32];
        let mut vtype = 0u64;
        let mut vl = 0u64;
        let mut vstart = 0u64;
        let mut vxrm = 0u8;
        let mut vxsat = false;
        if profile.contains(Extension::Zve64x) {
            for reg in &mut v {
                reg.copy_from_slice(cur.take(VLENB)?);
            }
            vtype = cur.u64()?;
            vl = cur.u64()?;
            vstart = cur.u64()?;
            let raw_vxrm = cur.u64()?;
            let raw_vxsat = cur.u64()?;
            let raw_vcsr = cur.u64()?;
            if vtype & !VTYPE_VALID_MASK != 0 {
                return Err(StateError::InvalidRvvVtype(vtype));
            }
            if vtype & (1u64 << 63) != 0 {
                if vtype != 1u64 << 63 {
                    return Err(StateError::InvalidRvvVtype(vtype));
                }
                if vl != 0 {
                    return Err(StateError::InvalidRvvVl(vl));
                }
            } else {
                let vlmax = vector_vlmax(vtype).ok_or(StateError::InvalidRvvVtype(vtype))?;
                if vl > vlmax {
                    return Err(StateError::InvalidRvvVl(vl));
                }
            }
            if vstart > VSTART_MAX {
                return Err(StateError::InvalidRvvVstart(vstart));
            }
            if vstart != 0 && vtype & (1u64 << 63) != 0 {
                return Err(StateError::InvalidRvvVstart(vstart));
            }
            if raw_vxrm > 3 {
                return Err(StateError::InvalidRvvVxrm(raw_vxrm));
            }
            if raw_vxsat > 1 {
                return Err(StateError::InvalidRvvVxsat(raw_vxsat));
            }
            let expected_vcsr = (raw_vxrm << 1) | raw_vxsat;
            if raw_vcsr != expected_vcsr {
                return Err(StateError::InvalidRvvVcsr(raw_vcsr));
            }
            vxrm = raw_vxrm as u8;
            vxsat = raw_vxsat == 1;
        }
        let epc_mask = if profile.contains(Extension::C) {
            !1u64
        } else {
            !3u64
        };
        let mut debug = DebugState::reset();
        if profile.contains(Extension::Sdtrig) {
            debug.tselect = cur.u64()?;
            if debug.tselect >= NUM_TRIGGERS as u64 {
                return Err(StateError::InvalidDebugState("tselect"));
            }
            debug.mcontext = cur.u64()?;
            if debug.mcontext & !0x1fff != 0 {
                return Err(StateError::InvalidDebugState("mcontext"));
            }
            debug.scontext = cur.u64()?;
            if debug.scontext & !0xffff_ffff != 0 {
                return Err(StateError::InvalidDebugState("scontext"));
            }
            for slot in &mut debug.triggers {
                *slot = Trigger {
                    tdata1: cur.u64()?,
                    tdata2: cur.u64()?,
                    tdata3: cur.u64()?,
                };
                if !valid_trigger(slot) {
                    return Err(StateError::InvalidDebugState("trigger"));
                }
            }
        }
        if profile.contains(Extension::Sdext) {
            debug.debug_mode = match cur.u8()? {
                0 => false,
                1 => true,
                tag => return Err(StateError::InvalidDebugModeTag(tag)),
            };
            debug.dcsr = cur.u64()?;
            if !valid_dcsr(debug.dcsr) {
                return Err(StateError::InvalidDebugState("dcsr"));
            }
            debug.dpc = cur.u64()?;
            if debug.dpc & !epc_mask != 0 {
                return Err(StateError::InvalidDebugState("dpc"));
            }
            debug.dscratch[0] = cur.u64()?;
            debug.dscratch[1] = cur.u64()?;
        }
        let mut ame = AmeState::reset();
        if profile.contains(Extension::Ame) {
            for reg in &mut ame.m {
                reg.copy_from_slice(cur.take(AME_MREG_BYTES)?);
            }
            ame.acc.copy_from_slice(cur.take(AME_ACC_BYTES)?);
            for slot in &mut ame.md {
                *slot = cur.u32()?;
            }
            for slot in &mut ame.ad {
                *slot = cur.u32()?;
            }
            ame.owned = match cur.u8()? {
                0 => false,
                1 => true,
                _ => return Err(StateError::InvalidAmeState("owned")),
            };
            ame.amestype = cur.u32()?;
            ame.amefflags = cur.u8()?;
            if ame.amefflags > AME_FFLAGS_MASK {
                return Err(StateError::InvalidAmeState("amefflags"));
            }
            ame.amexsat = match cur.u8()? {
                0 => false,
                1 => true,
                _ => return Err(StateError::InvalidAmeState("amexsat")),
            };
            ame.amestatus = cur.u8()?;
            if ame.amestatus & !AME_STATUS_UN != 0 {
                return Err(StateError::InvalidAmeState("amestatus"));
            }
        }
        if cur.pos != bytes.len() {
            return Err(StateError::TrailingBytes);
        }
        let mut state = State::with_hartid(pc, profile, hartid);
        state.x = x;
        state.f = f;
        state.fcsr = fcsr;
        state.mode = mode;
        state.profile = profile;
        [
            state.mstatus,
            state.mtvec,
            state.mepc,
            state.mcause,
            state.mtval,
            state.mscratch,
            state.medeleg,
            state.mideleg,
            state.mie,
            state.mip_sw,
            state.mip_hw,
            state.menvcfg,
            state.mcounteren,
            state.mcountinhibit,
            state.stvec,
            state.scounteren,
            state.sscratch,
            state.sepc,
            state.scause,
            state.stval,
            state.satp,
            state.cycle,
            state.instret,
            state.stimecmp,
            state.time,
        ] = words;
        state.pmp = pmp;
        state.mhpmcounter = mhpmcounter;
        state.mhpmevent = mhpmevent;
        state.miselect = miselect;
        state.siselect = siselect;
        state.miprio = miprio;
        state.siprio = siprio;
        state.reservation = reservation;
        state.debug = debug;
        if profile.contains(Extension::H) {
            state.virtual_enabled = virtual_enabled;
            [
                state.mstatus_hs,
                state.stvec_hs,
                state.sscratch_hs,
                state.sepc_hs,
                state.scause_hs,
                state.stval_hs,
                state.satp_hs,
                state.vsstatus,
                state.vstvec,
                state.vsscratch,
                state.vsepc,
                state.vscause,
                state.vstval,
                state.vsatp,
                state.hstatus,
                state.hedeleg,
                state.hideleg,
                state.htimedelta,
                state.hcounteren,
                state.henvcfg,
                state.hgatp,
                state.hgeie,
                state.htval,
                state.htinst,
                state.vstimecmp,
                state.mtval2,
                state.mtinst,
            ] = hwords;
        }
        if profile.contains(Extension::H) && profile.contains(Extension::Ssaia) {
            state.vsiselect = vsiselect;
            state.hvictl = hvictl;
            state.hvien = hvien;
            state.hvip = hvip;
            state.vsie = vsie;
            state.hgeip = hgeip;
            state.hviprio = hviprio;
        }
        state.senvcfg = senvcfg;
        if profile.contains(Extension::Ame) {
            state.ame = ame;
        }
        if !profile.contains(Extension::Ame)
            && state.mstatus & crate::csr::MSTATUS_MS_MASK != 0
        {
            return Err(StateError::ProfileMismatch);
        }
        if profile.contains(Extension::Zve64x) {
            state.v = v;
            state.vtype = vtype;
            state.vl = vl;
            state.vstart = vstart;
            state.vxrm = vxrm;
            state.vxsat = vxsat;
        }
        Ok(state)
    }

    /// Return and clear the LR reservation, if any.
    pub(crate) fn take_reservation(&mut self) -> Option<(u64, u64, u32, u64)> {
        self.reservation.take()
    }

    /// Advance counters for one step attempt (retired=false for trap entry).
    #[inline]
    pub(crate) fn tick(&mut self, retired: bool) {
        if self.mcountinhibit & 0b001 == 0 {
            self.cycle = self.cycle.wrapping_add(1);
        }
        if retired && self.mcountinhibit & 0b100 == 0 {
            self.instret = self.instret.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::csr::MSTATUS_MPP_U;

    fn state() -> State {
        State::new(0x8000_0000, Profile::rv64im_zicsr_zifencei())
    }

    #[test]
    fn x0_is_hardwired_zero() {
        let mut s = state();
        s.write_x(Reg::ZERO, 123);
        assert_eq!(s.read_x(Reg::ZERO), 0);
        s.write_x(Reg::RA, 123);
        assert_eq!(s.read_x(Reg::RA), 123);
    }

    #[test]
    fn misa_advertises_base_extensions_and_su_modes() {
        let s = state();
        let v = s.misa;
        assert_eq!(v >> 62, 2);
        assert_ne!(v & (1 << 8), 0); // I
        assert_ne!(v & (1 << 12), 0); // M
        assert_ne!(v & (1 << 18), 0); // S
        assert_ne!(v & (1 << 20), 0); // U
        assert_eq!(v & (1 << 2), 0); // no A in this profile
        assert_eq!(v & (1 << 5), 0); // no F in this profile
        assert_eq!(v & (1 << 1), 0); // no B bit
    }

    #[test]
    fn reset_mstatus_matches_qemu_c4_oracle() {
        let s = state();
        assert_eq!(s.mstatus, MSTATUS_RESET);
        assert_eq!(s.mstatus & MSTATUS_MPP_MASK, MSTATUS_MPP_U);
        assert_eq!((s.mstatus >> 32) & 3, 2, "UXL=2");
        assert_eq!((s.mstatus >> 34) & 3, 2, "SXL=2");
        assert_eq!(s.mstatus & MSTATUS_MPRV, 0);
        assert_eq!(s.mode, Privilege::Machine);
    }

    fn sstc_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm()
    }

    #[test]
    fn svadu_profile_resets_menvcfg_adue_and_preserves_it_in_checkpoints() {
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let mut s = State::with_hartid(0x8000_0000, svadu, 0);
        assert_eq!(s.menvcfg, MENVCFG_ADUE);
        assert_eq!(
            State::with_hartid(0x8000_0000, sstc_profile(), 0).menvcfg,
            0
        );
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert_eq!(State::with_hartid(0x8000_0000, frozen, 0).menvcfg, 0);
        s.menvcfg = 0;
        let mut bytes = Vec::new();
        s.encode_checkpoint(&mut bytes);
        let decoded = State::decode_checkpoint(&bytes, svadu, 0).unwrap();
        assert_eq!(decoded, s);
        assert_eq!(decoded.menvcfg, 0);
    }

    #[test]
    fn checkpoint_roundtrip_covers_sstc_fields_pmu_storage_and_fails_closed() {
        let sstc = sstc_profile();
        let mut s = State::with_hartid(0x8000_1234, sstc, 3);
        s.cycle = 0x1111;
        s.instret = 0x2222;
        s.time = 0x3333_4444_5555_6666;
        s.stimecmp = 0x7777_8888_9999_aaaa;
        s.menvcfg = 0x8000_0000_0000_00f1;
        s.mcounteren = 0x7ffff;
        s.scounteren = 0x7ffff;
        s.mcountinhibit = 0x7fffd;
        for (i, slot) in s.mhpmcounter.iter_mut().enumerate() {
            *slot = 0x100 + i as u64;
        }
        for (i, slot) in s.mhpmevent.iter_mut().enumerate() {
            *slot = 0x200 + i as u64;
        }
        let mut bytes = Vec::new();
        s.encode_checkpoint(&mut bytes);
        // ABI 2: 25 u64 words (with stimecmp/time) + 16 mhpmcounter + 29 mhpmevent.
        let expected = 8 + 31 * 8 + 32 * 8 + 4 + 1 + 25 * 8 + 4 + 16 + 16 * 8 + 1 + 16 * 8 + 29 * 8;
        assert_eq!(expected, 1226);
        assert_eq!(bytes.len(), expected);
        let decoded = State::decode_checkpoint(&bytes, sstc, 3).unwrap();
        assert_eq!(decoded, s);
        assert_eq!(decoded.time, 0x3333_4444_5555_6666);
        assert_eq!(decoded.stimecmp, 0x7777_8888_9999_aaaa);
        assert_eq!(decoded.mhpmcounter[15], 0x10f);
        assert_eq!(decoded.mhpmevent[28], 0x21c);
        // Malformed payloads fail closed.
        assert_eq!(
            State::decode_checkpoint(&bytes[..bytes.len() - 1], sstc, 3),
            Err(StateError::Truncated)
        );
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(
            State::decode_checkpoint(&extra, sstc, 3),
            Err(StateError::TrailingBytes)
        );
        assert_eq!(
            State::decode_checkpoint(&bytes, sstc, 4),
            Err(StateError::HartIdMismatch {
                expected: 4,
                found: 3
            })
        );
        // Profile-derived fields come from the decode profile, not the payload.
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let other = State::decode_checkpoint(&bytes, frozen, 3).unwrap();
        assert_ne!(other, s);
        assert_eq!(other.misa, State::with_hartid(0x8000_1234, frozen, 3).misa);
    }

    #[test]
    fn checkpoint_roundtrip_preserves_frozen_profile_state() {
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let mut s = State::with_hartid(0x8000_0000, frozen, 0);
        s.x[1] = 7;
        s.reservation = Some((0x8000_1000, 0x8000_1000, 4, 0));
        let mut bytes = Vec::new();
        s.encode_checkpoint(&mut bytes);
        let decoded = State::decode_checkpoint(&bytes, frozen, 0).unwrap();
        assert_eq!(decoded, s);
    }

    #[test]
    fn aia_checkpoint_appends_selects_and_priorities_fail_closed() {
        let aia =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia();
        let mut s = State::with_hartid(0x8000_0000, aia, 2);
        s.miselect = 0x30;
        s.siselect = 0x80;
        s.miprio[0..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        s.siprio[0..8].copy_from_slice(&[8, 7, 6, 5, 4, 3, 2, 1]);
        let mut bytes = Vec::new();
        s.encode_checkpoint(&mut bytes);
        // 1226 + (2 + 64) for Smaia + (2 + 64) for Ssaia.
        assert_eq!(bytes.len(), 1226 + 132);
        let decoded = State::decode_checkpoint(&bytes, aia, 2).unwrap();
        assert_eq!(decoded, s);
        // Truncation and trailing bytes fail closed at the AIA tail.
        assert_eq!(
            State::decode_checkpoint(&bytes[..bytes.len() - 1], aia, 2),
            Err(StateError::Truncated)
        );
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(
            State::decode_checkpoint(&extra, aia, 2),
            Err(StateError::TrailingBytes)
        );
        // Selecting a larger file (0x1ff is the max) is rejected as is a non-zero external
        // priority slot.
        let mut bad_select = bytes.clone();
        let miselect_at = 1226;
        bad_select[miselect_at..miselect_at + 2].copy_from_slice(&0x200u16.to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad_select, aia, 2),
            Err(StateError::InvalidAiaSelect(0x200))
        );
        let mut bad_prio = bytes.clone();
        bad_prio[miselect_at + 2 + 11] = 1;
        assert_eq!(
            State::decode_checkpoint(&bad_prio, aia, 2),
            Err(StateError::InvalidAiaPriority("miprio external line"))
        );
        // An older profile rejects the AIA-extended payload (trailing bytes fail closed).
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        assert_eq!(
            State::decode_checkpoint(&bytes, svadu, 2),
            Err(StateError::TrailingBytes)
        );
    }

    #[test]
    fn checkpoint_appends_vbit_and_hypervisor_words_fail_closed() {
        let h = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        let mut s = State::with_hartid(0x8000_0000, h, 1);
        assert_eq!(s.mideleg, 0x1444);
        assert_eq!(s.mstatus_hs, MSTATUS_RESET);
        assert_eq!(s.vsstatus, MSTATUS_RESET);
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.mstatus_hs = 0x0000_0000_0006_0000;
        s.vsstatus = 0x0000_000a_0000_6020;
        s.vstvec = 0x8000_1000;
        s.hstatus = 0x0000_0002_0000_0200;
        s.hedeleg = 0x4b1ff;
        s.hideleg = 0x444;
        s.htimedelta = 0xffff_ffff_ffff_fff0;
        s.hcounteren = 0x7ffff;
        s.henvcfg = 0xe000_0000_0000_00f1;
        s.hgatp = 0xa000_0000_0012_3456;
        s.vsatp = 0x8000_0000_0012_3456;
        s.vstimecmp = 0x1234;
        s.htval = 0x5678;
        s.htinst = 0x9abc;
        s.mtval2 = 0xdef0;
        s.mtinst = 0x1111;
        s.senvcfg = 0xf1;
        let mut bytes = Vec::new();
        s.encode_checkpoint(&mut bytes);
        // 1226 + (1 + 27 * 8) hypervisor section + 8-byte senvcfg section (ADR 0022).
        assert_eq!(bytes.len(), 1226 + 217 + 8);
        assert_eq!(bytes.len(), 1451);
        let decoded = State::decode_checkpoint(&bytes, h, 1).unwrap();
        assert_eq!(decoded, s);
        assert_eq!(decoded.senvcfg, 0xf1);
        // Truncation and trailing bytes fail closed at the H tail.
        assert_eq!(
            State::decode_checkpoint(&bytes[..bytes.len() - 1], h, 1),
            Err(StateError::Truncated)
        );
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(
            State::decode_checkpoint(&extra, h, 1),
            Err(StateError::TrailingBytes)
        );
        // Invalid V tag and V=1 in Machine mode fail closed.
        let mut bad_tag = bytes.clone();
        bad_tag[1226] = 2;
        assert_eq!(
            State::decode_checkpoint(&bad_tag, h, 1),
            Err(StateError::InvalidVirtualEnabled(2))
        );
        let mut bad_mode = bytes.clone();
        bad_mode[8 + 31 * 8 + 32 * 8 + 4] = Privilege::Machine.bits();
        assert_eq!(
            State::decode_checkpoint(&bad_mode, h, 1),
            Err(StateError::VirtualInMachineMode)
        );
        // Reserved hgatp/satp_hs/vsatp modes fail closed.
        for (offset, name) in [
            (1226 + 1 + 20 * 8, "hgatp"),
            (1226 + 1 + 6 * 8, "satp_hs"),
            (1226 + 1 + 13 * 8, "vsatp"),
        ] {
            let mut bad = bytes.clone();
            bad[offset + 7] = 0x50;
            assert_eq!(
                State::decode_checkpoint(&bad, h, 1),
                Err(StateError::InvalidXatp(name))
            );
        }
        // Reserved senvcfg bits fail closed at the appended section.
        let mut bad_cfg = bytes.clone();
        bad_cfg[1226 + 217] = 0x02;
        assert_eq!(
            State::decode_checkpoint(&bad_cfg, h, 1),
            Err(StateError::InvalidSenvcfg(2))
        );
        // An older profile rejects the H-extended payload (trailing bytes fail closed).
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        assert_eq!(
            State::decode_checkpoint(&bytes, svadu, 1),
            Err(StateError::TrailingBytes)
        );
    }

    #[test]
    fn hypervisor_aia_checkpoint_appends_guest_interrupt_state_fail_closed() {
        let hypervisor_aia =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h();
        let mut s = State::with_hartid(0x8000_0000, hypervisor_aia, 0);
        // Reset seeds hviprio from the M-level default table for the writable guest slots.
        assert_eq!(s.hviprio, default_hviprio());
        assert_eq!(s.hviprio[1], 20);
        assert_eq!(s.hviprio[13], 255);
        assert_eq!(s.hviprio[0], 0, "rdzero slot");
        assert_eq!(s.hviprio[3], 0, "non-writable slot");
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.hstatus = (1u64 << 12) | 0x0000_0002_0000_0200;
        s.vsiselect = 0x70;
        s.hvictl = (1u64 << 30) | (0x123 << 16) | (1u64 << 8) | 0x42;
        s.hvien = (1u64 << 16) | (1u64 << 17);
        s.hvip = (1u64 << 2) | (1u64 << 16);
        s.vsie = (1u64 << 16) | (1u64 << 17);
        s.hgeip = 0x2;
        s.hviprio[1] = 0x11;
        s.hviprio[5] = 0x22;
        s.hviprio[20] = 0x33;
        s.senvcfg = 0x50;
        let mut bytes = Vec::new();
        s.encode_checkpoint(&mut bytes);
        // 1226 base + 132 AIA + 217 H + (2 + 5*8 + 64) H-AIA + 8 senvcfg (ADR 0022).
        assert_eq!(bytes.len(), 1226 + 132 + 217 + 106 + 8);
        assert_eq!(bytes.len(), 1689);
        let decoded = State::decode_checkpoint(&bytes, hypervisor_aia, 0).unwrap();
        assert_eq!(decoded, s);
        // geilen is platform-injected and never serialized: decoding starts at 0.
        assert_eq!(decoded.geilen, 0);
        // Truncation and trailing bytes fail closed at the H-AIA tail.
        assert_eq!(
            State::decode_checkpoint(&bytes[..bytes.len() - 1], hypervisor_aia, 0),
            Err(StateError::Truncated)
        );
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(
            State::decode_checkpoint(&extra, hypervisor_aia, 0),
            Err(StateError::TrailingBytes)
        );
        let tail = 1226 + 132 + 217;
        let mut bad = bytes.clone();
        bad[tail..tail + 2].copy_from_slice(&0x200u16.to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad, hypervisor_aia, 0),
            Err(StateError::InvalidAiaSelect(0x200))
        );
        // Each reserved/mask violation fails closed with a named field.
        for (offset, bit, name) in [
            (tail + 2, 1u64 << 31, "hvictl"),
            (tail + 2 + 8, 1u64 << 2, "hvien"),
            (tail + 2 + 16, 1u64 << 3, "hvip"),
            (tail + 2 + 24, 1u64 << 2, "vsie"),
            (tail + 2 + 32, 1u64 << 0, "hgeip"),
            (tail + 2 + 32, 1u64 << 8, "hgeip"),
        ] {
            let mut bad = bytes.clone();
            let cur = u64::from_le_bytes(bad[offset..offset + 8].try_into().unwrap());
            bad[offset..offset + 8].copy_from_slice(&(cur | bit).to_le_bytes());
            assert_eq!(
                State::decode_checkpoint(&bad, hypervisor_aia, 0),
                Err(StateError::InvalidHInterrupt(name)),
                "{name}"
            );
        }
        // GEILEN=7 uses all seven hgeip bits (1..=7); the full mask round-trips.
        let mut seven = bytes.clone();
        seven[tail + 2 + 32..tail + 2 + 40].copy_from_slice(&0xfeu64.to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&seven, hypervisor_aia, 0)
                .unwrap()
                .hgeip,
            0xfe
        );
        // A non-zero priority in a rdzero/non-writable hviprio slot fails closed.
        for slot in [0usize, 3, 63] {
            let mut bad = bytes.clone();
            bad[tail + 2 + 40 + slot] = 1;
            assert_eq!(
                State::decode_checkpoint(&bad, hypervisor_aia, 0),
                Err(StateError::InvalidAiaPriority("hviprio slot")),
                "slot {slot}"
            );
        }
        // A writable slot round-trips (slot 23 = the last hviprio1/2 entry).
        let mut ok = bytes.clone();
        ok[tail + 2 + 40 + 23] = 0x44;
        assert_eq!(
            State::decode_checkpoint(&ok, hypervisor_aia, 0)
                .unwrap()
                .hviprio[23],
            0x44
        );
        // Older profiles whose sections are a prefix of H+Ssaia reject the appended bytes as
        // trailing; the H-only profile misreads the interleaved AIA section and fails closed.
        let h = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        let aia =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia();
        assert_eq!(
            State::decode_checkpoint(&bytes, aia, 0),
            Err(StateError::TrailingBytes)
        );
        assert!(State::decode_checkpoint(&bytes, h, 0).is_err());
        // H without Ssaia and Ssaia without H keep their exact payload sizes (H profiles
        // append the 8-byte senvcfg word; frozen non-H profiles stay unchanged).
        let mut h_only = State::with_hartid(0x8000_0000, h, 0);
        assert_eq!(h_only.hviprio, [0; 64], "H without Ssaia has no hviprio");
        h_only.virtual_enabled = true;
        h_only.mode = Privilege::Supervisor;
        let mut hb = Vec::new();
        h_only.encode_checkpoint(&mut hb);
        assert_eq!(hb.len(), 1226 + 217 + 8);
        assert_eq!(hb.len(), 1451);
        let a = State::with_hartid(0x8000_0000, aia, 0);
        let mut ab = Vec::new();
        a.encode_checkpoint(&mut ab);
        assert_eq!(ab.len(), 1226 + 132);
        assert_eq!(ab.len(), 1358);
    }

    fn rvv_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x()
    }

    #[test]
    fn rvv_checkpoint_appends_vector_section_and_fails_closed() {
        let rvv = rvv_profile();
        let mut s = State::with_hartid(0x8000_0000, rvv, 0);
        assert_eq!(s.vtype, 1u64 << 63, "vill is set at reset");
        assert_eq!(s.vl, 0);
        assert_eq!(s.vstart, 0);
        assert!(!s.vxsat);
        s.mstatus = MSTATUS_RESET | 0x600;
        s.vtype = 0xd0; // e32 m1 ta ma
        s.vl = 2;
        s.vstart = 3;
        s.vxrm = 2;
        s.vxsat = true;
        for (i, reg) in s.v.iter_mut().enumerate() {
            for (j, b) in reg.iter_mut().enumerate() {
                *b = (i * 16 + j) as u8;
            }
        }
        let mut bytes = Vec::new();
        s.encode_checkpoint(&mut bytes);
        // 1226 base + 512 vector registers + 6*8 CSR words (vtype, vl, vstart, vxrm,
        // vxsat, vcsr).
        assert_eq!(bytes.len(), 1226 + 512 + 48);
        assert_eq!(bytes.len(), 1786);
        let decoded = State::decode_checkpoint(&bytes, rvv, 0).unwrap();
        assert_eq!(decoded, s);
        assert_eq!(decoded.v[3][5], 3 * 16 + 5);
        assert_eq!(decoded.vl, 2);
        assert_eq!(decoded.vxrm, 2);
        assert!(decoded.vxsat);
        // Truncation, trailing bytes and the frozen profile view fail closed.
        assert_eq!(
            State::decode_checkpoint(&bytes[..bytes.len() - 1], rvv, 0),
            Err(StateError::Truncated)
        );
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(
            State::decode_checkpoint(&extra, rvv, 0),
            Err(StateError::TrailingBytes)
        );
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        assert_eq!(svadu.bits(), 0x7fff);
        let svadu_state = State::with_hartid(0x8000_0000, svadu, 0);
        let mut svadu_bytes = Vec::new();
        svadu_state.encode_checkpoint(&mut svadu_bytes);
        assert_eq!(svadu_bytes.len(), 1226);
        assert_eq!(
            State::decode_checkpoint(&bytes, svadu, 0),
            Err(StateError::TrailingBytes)
        );
        assert_eq!(
            State::decode_checkpoint(&svadu_bytes, rvv, 0),
            Err(StateError::Truncated)
        );
        // Field tampering at the rvv section tail fails closed with a named error.
        let tail = 1226 + 512;
        let mut bad = bytes.clone();
        bad[tail + 7] = 0x80;
        assert!(matches!(
            State::decode_checkpoint(&bad, rvv, 0),
            Err(StateError::InvalidRvvVtype(_))
        ));
        let mut bad = bytes.clone();
        bad[tail + 8..tail + 16].copy_from_slice(&5u64.to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad, rvv, 0),
            Err(StateError::InvalidRvvVl(5))
        );
        let mut bad = bytes.clone();
        bad[tail + 16..tail + 24].copy_from_slice(&200u64.to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad, rvv, 0),
            Err(StateError::InvalidRvvVstart(200))
        );
        let mut bad = bytes.clone();
        bad[tail + 24..tail + 32].copy_from_slice(&4u64.to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad, rvv, 0),
            Err(StateError::InvalidRvvVxrm(4))
        );
        let mut bad = bytes.clone();
        bad[tail + 32..tail + 40].copy_from_slice(&2u64.to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad, rvv, 0),
            Err(StateError::InvalidRvvVxsat(2))
        );
        let mut bad = bytes.clone();
        bad[tail + 40..tail + 48].copy_from_slice(&0u64.to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad, rvv, 0),
            Err(StateError::InvalidRvvVcsr(0))
        );
        // Illegal vtype encodings fail closed: LMUL=4, reserved SEW, bit 8 set.
        for vt in [0x04u64, 0x20u64, 0x100u64] {
            let mut bad = bytes.clone();
            bad[tail..tail + 8].copy_from_slice(&vt.to_le_bytes());
            assert_eq!(
                State::decode_checkpoint(&bad, rvv, 0),
                Err(StateError::InvalidRvvVtype(vt)),
                "vtype 0x{vt:x}"
            );
        }
        // vill with config bits or nonzero vl fails closed.
        let mut bad = bytes.clone();
        bad[tail..tail + 8].copy_from_slice(&((1u64 << 63) | 0xd0).to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad, rvv, 0),
            Err(StateError::InvalidRvvVtype((1u64 << 63) | 0xd0))
        );
        let mut bad = bytes.clone();
        bad[tail..tail + 8].copy_from_slice(&(1u64 << 63).to_le_bytes());
        assert_eq!(
            State::decode_checkpoint(&bad, rvv, 0),
            Err(StateError::InvalidRvvVl(2))
        );
    }
}
