//! Architectural state of one hart (serializable values only; no host state).
//!
//! CSR access rules and Warl behaviour live in csr.rs; trace/timing never reads host clocks
//! from here. Counters advance only through tick(), which honours mcountinhibit.

use isa::{Extension, Privilege, Profile, Reg};

use crate::csr::{MENVCFG_ADUE, MSTATUS_FS_MASK, MSTATUS_MPP_MASK, MSTATUS_MPRV, MSTATUS_RESET};
use crate::hooks::TranslationContext;
use crate::mmu;
use crate::pmp::{Pmp, PmpDecodeError};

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

    fn u32(&mut self) -> Result<u32, StateError> {
        let bytes: [u8; 4] = self.take(4)?.try_into().expect("4 bytes");
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, StateError> {
        let bytes: [u8; 8] = self.take(8)?.try_into().expect("8 bytes");
        Ok(u64::from_le_bytes(bytes))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Interrupt delegation/CSR state (C5-BOOT). mip_sw holds writable S/VS software bits;
    /// mip_hw mirrors ACLINT/PLIC lines sampled at the step boundary.
    pub(crate) mideleg: u64,
    pub(crate) mie: u64,
    pub(crate) mip_sw: u64,
    pub(crate) mip_hw: u64,
    pub(crate) menvcfg: u64,
    pub(crate) mcounteren: u64,
    pub(crate) mcountinhibit: u64,
    // Supervisor CSRs (C4).
    pub(crate) stvec: u64,
    pub(crate) scounteren: u64,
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
    /// Zihpm counter storage for mhpmcounter3..18 (no event sampling in this model).
    pub(crate) mhpmcounter: [u64; 16],
    /// Zihpm event storage for mhpmevent3..31 (WARL mask applied on write).
    pub(crate) mhpmevent: [u64; 29],
    /// LR/SC reservation: (virtual address, physical address, width, value observed).
    /// Cleared by SC or by a write to an overlapping range from any hart.
    pub(crate) reservation: Option<(u64, u64, u32, u64)>,
}

impl State {
    pub fn new(pc: u64, profile: Profile) -> Self {
        Self::with_hartid(pc, profile, 0)
    }

    /// Build state for `hartid` at `pc` (mhartid reads this value).
    pub fn with_hartid(pc: u64, profile: Profile, hartid: u32) -> Self {
        // MXL=2 (RV64) + implemented extensions. C4 implements S and U privilege modes, so
        // misa advertises S (bit 18) and U (bit 20), matching the frozen QEMU oracle's
        // rv64imafdc base; misa remains WARL (writes ignored). C5-BOOT matches the oracle
        // by not setting the B bit even though Zba/Zbb/Zbs are implemented (OpenSBI derives
        // its Base ISA banner from misa; QEMU reports rv64imafdc, not rv64imafdcb).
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
            mideleg: 0,
            mie: 0,
            mip_sw: 0,
            mip_hw: 0,
            // QEMU reset: !svade && svadu sets ADUE (X2); frozen/X1 profiles stay 0.
            menvcfg: if profile.contains(Extension::Svadu) {
                MENVCFG_ADUE
            } else {
                0
            },
            mcounteren: 0,
            mcountinhibit: 0,
            stvec: 0,
            scounteren: 0,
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
            mhpmcounter: [0; 16],
            mhpmevent: [0; 29],
            reservation: None,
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

    /// Write a floating-point register and mark mstatus.FS dirty (QEMU mark_fs_dirty).
    pub fn write_f(&mut self, reg: Reg, value: u64) {
        if let Reg::F(i) = reg {
            self.f[i as usize] = value;
            self.mstatus |= MSTATUS_FS_MASK;
        }
    }

    /// True when mstatus.FS is Initial/Clean/Dirty (FP instructions and FP CSRs legal).
    pub fn fp_enabled(&self) -> bool {
        self.mstatus & MSTATUS_FS_MASK != 0
    }

    /// Effective privilege for data loads/stores: MPRV redirects to MPP (used by M-mode
    /// firmware to access S/U memory); instruction fetch and commits use the real mode.
    pub(crate) fn effective_data_priv(&self) -> Privilege {
        // MPRV redirects data accesses only while executing in M-mode (privileged spec).
        if self.mode == Privilege::Machine && self.mstatus & MSTATUS_MPRV != 0 {
            let mpp = ((self.mstatus & MSTATUS_MPP_MASK) >> 11) as u8;
            Privilege::from_bits(mpp).unwrap_or(self.mode)
        } else {
            self.mode
        }
    }

    /// First-stage translation context for the given effective privilege; ASID comes from
    /// satp. Two-stage/H contexts are H-track only.
    pub(crate) fn translation_context(&self, privilege: Privilege) -> TranslationContext {
        TranslationContext::first_stage(privilege, mmu::satp_asid(self.satp))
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
        let eff = self.effective_data_priv();
        let ctx = self.translation_context(eff);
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
    /// `mhpmevent` storage words (X1 Zihpm, ADR 0015).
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
        state.reservation = reservation;
        Ok(state)
    }

    /// Return and clear the LR reservation, if any.
    pub(crate) fn take_reservation(&mut self) -> Option<(u64, u64, u32, u64)> {
        self.reservation.take()
    }

    /// Advance counters for one step attempt (retired=false for trap entry).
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
        assert_ne!(v & (1 << 18), 0); // S (C4)
        assert_ne!(v & (1 << 20), 0); // U (C4)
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

    fn x1_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm()
    }

    #[test]
    fn x2_svadu_profile_resets_menvcfg_adue_and_preserves_it_in_checkpoints() {
        let x2 = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let mut s = State::with_hartid(0x8000_0000, x2, 0);
        assert_eq!(s.menvcfg, MENVCFG_ADUE);
        assert_eq!(State::with_hartid(0x8000_0000, x1_profile(), 0).menvcfg, 0);
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert_eq!(State::with_hartid(0x8000_0000, frozen, 0).menvcfg, 0);
        s.menvcfg = 0;
        let mut bytes = Vec::new();
        s.encode_checkpoint(&mut bytes);
        let decoded = State::decode_checkpoint(&bytes, x2, 0).unwrap();
        assert_eq!(decoded, s);
        assert_eq!(decoded.menvcfg, 0);
    }

    #[test]
    fn checkpoint_roundtrip_covers_x1_fields_pmu_storage_and_fails_closed() {
        let x1 = x1_profile();
        let mut s = State::with_hartid(0x8000_1234, x1, 3);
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
        let decoded = State::decode_checkpoint(&bytes, x1, 3).unwrap();
        assert_eq!(decoded, s);
        assert_eq!(decoded.time, 0x3333_4444_5555_6666);
        assert_eq!(decoded.stimecmp, 0x7777_8888_9999_aaaa);
        assert_eq!(decoded.mhpmcounter[15], 0x10f);
        assert_eq!(decoded.mhpmevent[28], 0x21c);
        // Malformed payloads fail closed.
        assert_eq!(
            State::decode_checkpoint(&bytes[..bytes.len() - 1], x1, 3),
            Err(StateError::Truncated)
        );
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(
            State::decode_checkpoint(&extra, x1, 3),
            Err(StateError::TrailingBytes)
        );
        assert_eq!(
            State::decode_checkpoint(&bytes, x1, 4),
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
}
