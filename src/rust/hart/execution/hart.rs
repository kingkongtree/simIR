// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! One-hart fetch/decode/execute/trap machine.
//!
//! Step flow: fetch through the MMU/PMP (alignment, page and access faults), decode to a
//! typed Instruction (illegal/profile -> illegal-instruction trap with tval = raw bits),
//! execute (exec.rs), then retire or enter a trap. Bus errors on load/store become access
//! faults; no memory or test-exit policy lives here (machine owns that).

use ir::event::{AccessKind, EventSink};
use isa::{Extension, Op, Profile, RawInsn, Reg, decode, decode_compressed};

use crate::bus::{Bus, IrqLines};
use crate::exec::Exec;
use crate::mmu::{self, MmuError};
use crate::observe::{CommitRegs, Observation};
use crate::state::State;
use crate::tlb::{Tlb, TlbStats};
use crate::trap::{Trap, TrapCause, mmu_fault_cause};

/// Result of one step attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    Retired,
    Trapped,
}

pub struct Hart {
    pub(crate) state: State,
    profile: Profile,
    /// Observation-only step sequence; never serialized or used by execution.
    obs_seq: u64,
    /// Per-hart translation cache. Derived state: it changes no architectural result, is
    /// never serialized, and starts cold on every restore.
    pub(crate) tlb: Tlb,
    /// Derived L3 idle-loop detector: last legal WFI pc, tight `wfi; j` loop
    /// `(wfi_pc, resume_pc)`, and one-shot hit/current-step flags. Never serialized.
    wfi_last_pc: Option<u64>,
    wfi_loop: Option<(u64, u64)>,
    pub(crate) wfi_this_step: bool,
    wfi_loop_hit: bool,
    /// True only under the L3 fast tier; keeps L1/L2 hot paths free of detector work.
    pub(crate) idle_detect: bool,
    /// Derived L2 IR/dialect fusion cache for observed commit effects; never serialized.
    effects_fusion: Option<ir::EffectsFusionCache>,
    /// Derived L2 host-SIMD backend for selected integer vector ops; never serialized.
    /// Defaults to scalar so L1 and hosts without SIMD keep the canonical path.
    pub(crate) simd: hostsimd::Backend,
}

impl Hart {
    pub fn new(entry: u64, profile: Profile) -> Self {
        Self::with_hartid(entry, profile, 0)
    }

    /// Build a hart with architectural hart id `hartid` (mhartid).
    pub fn with_hartid(entry: u64, profile: Profile, hartid: u32) -> Self {
        Self {
            state: State::with_hartid(entry, profile, hartid),
            profile,
            obs_seq: 0,
            tlb: Tlb::new(),
            wfi_last_pc: None,
            wfi_loop: None,
            wfi_this_step: false,
            wfi_loop_hit: false,
            idle_detect: false,
            effects_fusion: None,
            simd: hostsimd::Backend::Scalar,
        }
    }

    /// Enable/disable the derived L2 host-SIMD integer vector kernels. Disabled or
    /// unsupported hosts keep the canonical scalar path; never enters checkpoint state.
    pub fn set_simd_kernels(&mut self, enabled: bool) {
        self.simd = if enabled {
            hostsimd::Backend::detect()
        } else {
            hostsimd::Backend::Scalar
        };
    }

    pub const fn simd_backend(&self) -> hostsimd::Backend {
        self.simd
    }

    /// Enable/disable the derived L3 WFI idle-loop detector. Disabling clears all detector
    /// state; L1/L2 leave it disabled.
    pub fn set_idle_detect(&mut self, enabled: bool) {
        self.idle_detect = enabled;
        if !enabled {
            self.wfi_last_pc = None;
            self.wfi_loop = None;
            self.wfi_this_step = false;
            self.wfi_loop_hit = false;
        }
    }

    /// Enable/disable the derived L2 IR/dialect fusion cache used by observed commits.
    /// L1 leaves it disabled; the cache never enters architectural state or checkpoints.
    pub fn set_effects_fusion(&mut self, enabled: bool) {
        if enabled {
            if self.effects_fusion.is_none() {
                self.effects_fusion = Some(ir::EffectsFusionCache::new());
            }
        } else {
            self.effects_fusion = None;
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn hartid(&self) -> u32 {
        self.state.hartid
    }

    pub fn profile(&self) -> Profile {
        self.profile
    }

    /// Platform-injected GEILEN (S-level IMSIC guest count; QEMU virt caps at 7).
    pub fn set_geilen(&mut self, geilen: u8) {
        self.state.geilen = geilen.min(7);
    }

    /// Write an integer register (boot ABI setup and tests). x0 stays zero.
    pub fn write_register(&mut self, reg: isa::Reg, value: u64) {
        self.state.write_x(reg, value);
    }

    /// Direct pc write for debug/checkpoint-restore seams (no derived cache depends on pc).
    pub fn set_pc(&mut self, pc: u64) {
        self.state.pc = pc;
    }

    /// Pre-validate a checkpoint state against this hart's immutable identity (hartid and
    /// profile-derived fields) without mutating anything; used by transactional restore.
    pub fn validate_restore(&self, state: &State) -> Result<(), crate::state::StateError> {
        if state.hartid != self.state.hartid {
            return Err(crate::state::StateError::HartIdMismatch {
                expected: self.state.hartid,
                found: state.hartid,
            });
        }
        if state.misa != self.state.misa
            || state.epc_mask != self.state.epc_mask
            || state.profile != self.state.profile
        {
            return Err(crate::state::StateError::ProfileMismatch);
        }
        Ok(())
    }

    /// Replace architectural state after compatibility checks; observation sequence resets
    /// and the translation cache starts cold (a checkpoint never carries derived state).
    pub fn restore_state(&mut self, state: State) -> Result<(), crate::state::StateError> {
        self.validate_restore(&state)?;
        let geilen = self.state.geilen;
        self.state = state;
        self.state.geilen = geilen;
        self.obs_seq = 0;
        self.tlb.flush();
        self.wfi_last_pc = None;
        self.wfi_loop = None;
        self.wfi_this_step = false;
        self.wfi_loop_hit = false;
        Ok(())
    }

    /// L3 idle-loop fast-forward hook: `Some(resume_pc)` once a tight `wfi; j wfi` loop has
    /// just executed a WFI and the hart is back at the jump instruction's pc. Clears the
    /// one-shot flag; the detector itself is derived and resets on any non-loop step/trap.
    #[inline]
    pub fn take_idle_wfi_loop(&mut self) -> Option<u64> {
        if !self.wfi_loop_hit {
            return None;
        }
        self.wfi_loop_hit = false;
        self.wfi_loop
            .map(|(_, resume)| resume)
            .filter(|resume| self.state.pc == *resume)
    }

    /// L3 multi-hart idle detection: `Some(resume_pc)` when this hart is parked at the
    /// resume pc of a detected tight `wfi; j wfi` loop.
    #[inline]
    pub fn idle_wfi_resume_pc(&self) -> Option<u64> {
        self.wfi_loop
            .map(|(_, resume)| resume)
            .filter(|resume| self.state.pc == *resume)
    }

    /// True when the hart would take an interrupt for the supplied platform lines/time.
    /// Used by the L3 idle fast-forward leaf to stop before a wakeup event without mutating
    /// architectural state.
    pub fn pending_interrupt_with(&self, lines: IrqLines, time: u64) -> bool {
        let mut state = self.state.clone();
        state.time = time;
        state.sync_irq_lines(lines);
        state.pending_interrupt().is_some()
    }

    /// Translation-cache counters (observation-only; two runs may differ here and nowhere).
    pub fn tlb_stats(&self) -> TlbStats {
        self.tlb.stats()
    }

    /// `SFENCE.VMA rs1, rs2`: drop cached translations scoped by address and/or ASID, where
    /// `None` is the x0 encoding ("all"). Now that a TLB exists the fence has an effect on
    /// the cache, and none at all on architectural state.
    pub(crate) fn sfence_vma(&mut self, addr: Option<u64>, asid: Option<u16>) {
        self.tlb.sfence(addr, asid);
    }

    /// `SFENCE.VMA` executed with V=1: the same guest-VMID scope as `HFENCE.VVMA`.
    pub(crate) fn sfence_guest(&mut self, vmid: u16, addr: Option<u64>, asid: Option<u16>) {
        self.tlb.sfence_guest(vmid, addr, asid);
    }

    /// `SFENCE.VMA` executed with V=1, or `HFENCE.VVMA`: drop VS-stage entries of the current
    /// VMID scoped by guest virtual address and ASID (never a full flush).
    pub(crate) fn hfence_vvma(&mut self, vmid: u16, addr: Option<u64>, asid: Option<u16>) {
        self.tlb.hfence_vvma(vmid, addr, asid);
    }

    /// `HFENCE.GVMA rs1, rs2`: drop G-stage entries scoped by guest physical address and
    /// VMID.
    pub(crate) fn hfence_gvma(&mut self, addr: Option<u64>, vmid: Option<u16>) {
        self.tlb.hfence_gvma(addr, vmid);
    }

    /// A PMP rule changed. Cached leaves were produced by implicit PTE reads that PMP gated,
    /// and a hit skips those reads, so every entry must go (QEMU also flushes on rule updates).
    pub(crate) fn flush_tlb(&mut self) {
        self.tlb.flush();
    }

    /// Debugger CSR read: bypasses privilege/FP-enable/TVM legality, keeps unknown checks.
    pub fn debug_csr_read(&self, addr: isa::CsrAddr) -> Result<u64, crate::csr::CsrError> {
        self.state.debug_csr_read(addr)
    }

    /// Debugger CSR write: bypasses privilege/FP-enable/TVM legality, keeps read-only/WARL.
    pub fn debug_csr_write(
        &mut self,
        addr: isa::CsrAddr,
        value: u64,
    ) -> Result<(), crate::csr::CsrError> {
        let result = self.state.debug_csr_write(addr, value);
        if result.is_ok() && (crate::csr::is_pmp_csr(addr) || crate::csr::is_xatp_csr(addr)) {
            self.flush_tlb();
        }
        result
    }

    /// Trap registers active for the current privilege (debugger stop reasons).
    pub fn trap_info(&self) -> crate::state::TrapInfo {
        self.state.trap_info()
    }

    /// Debugger virtual-to-physical translation: same walk/PMP/permission checks as a guest
    /// data access, but the page-table walk never writes A/D bits back (a debugger probe must
    /// not mutate guest memory).
    pub fn debug_translate(
        &self,
        va: u64,
        size: u64,
        access: AccessKind,
        bus: &mut impl Bus,
    ) -> Result<u64, MmuError> {
        self.state.debug_translate(va, size, access, bus)
    }

    /// Execute one step attempt against the given bus.
    pub fn step(&mut self, bus: &mut impl Bus) -> StepOutcome {
        self.step_inner(bus, None)
    }

    /// Execute one step attempt and emit typed commit/access/trap events to `sink`.
    ///
    /// Observation is read-only and optional: the same step returns the same outcome and
    /// leaves the same architectural state as `step`.
    pub fn step_observed(&mut self, bus: &mut impl Bus, sink: &mut dyn EventSink) -> StepOutcome {
        self.step_inner(bus, Some(sink))
    }

    fn step_inner(&mut self, bus: &mut impl Bus, sink: Option<&mut dyn EventSink>) -> StepOutcome {
        let pc = self.state.pc;
        if self.idle_detect {
            self.wfi_this_step = false;
            self.wfi_loop_hit = false;
        }
        let mut obs = match sink {
            Some(sink) => {
                let seq = self.obs_seq;
                self.obs_seq = self.obs_seq.wrapping_add(1);
                Observation::active(sink, seq, self.state.mode)
            }
            None => Observation::inactive(),
        };
        // Asynchronous interrupts: sample ACLINT/PLIC lines at the step boundary and take
        // the highest-priority enabled pending interrupt before fetching. Delegated S-level
        // interrupts target S, M-level interrupts target M (virtual interrupts follow
        // hideleg); vectored tvec uses BASE + 4*cause. A taken interrupt records a trap
        // event with no fetch event.
        // Sstc/Zicntr time source: sample platform time at the step boundary before
        // interrupt lines are evaluated so `time`/`mip.STIP` see the same instant.
        self.state.time = bus.time();
        self.state.sync_irq_lines(bus.irq_lines(self.state.hartid));
        if let Some(code) = self.state.pending_interrupt() {
            if self.idle_detect {
                self.wfi_last_pc = None;
                self.wfi_loop = None;
            }
            self.state.enter_interrupt(code);
            let next_pc = self.state.pc;
            obs.trap(pc, (1u64 << 63) | code, 0, pc, next_pc, None);
            self.state.tick(false);
            return StepOutcome::Trapped;
        }
        // IALIGN is 16 with C and 32 without it. Fetch parcels are 16-bit; a 32-bit
        // instruction may straddle a page boundary when pc % 4 == 2 (QEMU does the same
        // two-parcel fetch), and a fault on the upper parcel reports that parcel's address.
        let c_enabled = self.profile.contains(Extension::C);
        let align_mask = if c_enabled { 1 } else { 3 };
        if pc & align_mask != 0 {
            return self.take_trap(
                Trap::new(TrapCause::InstructionMisaligned, pc, pc),
                None,
                &mut obs,
            );
        }
        let (lo, lo_pa) = match self.fetch_parcel(bus, pc, pc) {
            Ok(v) => v,
            Err(trap) => return self.take_trap(trap, None, &mut obs),
        };
        let (bits, len) = if c_enabled && (lo & 0x3) != 0x3 {
            (u32::from(lo), 2u8)
        } else {
            let hi_pc = pc.wrapping_add(2);
            let (hi, _) = match self.fetch_parcel(bus, hi_pc, pc) {
                Ok(v) => v,
                Err(trap) => return self.take_trap(trap, None, &mut obs),
            };
            (u32::from(lo) | (u32::from(hi) << 16), 4u8)
        };
        // QEMU saves the raw instruction bits in env->bins at insn_start for htinst/mtinst
        // transformation and for illegal/virtual-instruction tval.
        self.state.bins = u64::from(bits);
        if obs.is_active() {
            // Fetch events use the virtual pc and the physical region's attributes.
            let attrs = bus.memory_attrs(lo_pa);
            obs.access(
                pc,
                AccessKind::Fetch,
                pc,
                u32::from(len),
                Some(u64::from(bits)),
                attrs,
            );
        }
        let decoded = if len == 2 {
            decode_compressed(bits as u16).map_err(|_| ())
        } else {
            decode(bits).map_err(|_| ())
        };
        let raw = RawInsn { bits, len };
        let ins = match decoded {
            Ok(ins) => ins,
            Err(()) => {
                return self.take_trap(
                    Trap::new(TrapCause::IllegalInstruction, u64::from(bits), pc),
                    Some(raw),
                    &mut obs,
                );
            }
        };
        if !self.profile.allows(&ins) {
            return self.take_trap(
                Trap::new(TrapCause::IllegalInstruction, u64::from(bits), pc),
                Some(raw),
                &mut obs,
            );
        }
        let required = Profile::required_extension(ins.op);
        // FP instructions require mstatus.FS != Off (QEMU REQUIRE_FPU); FP CSR accesses are
        // checked inside State::csr_read/csr_write. Full-V vector FP instructions require
        // both FP and vector state enabled.
        if matches!(required, Extension::F | Extension::D | Extension::V)
            && !self.state.fp_enabled()
        {
            return self.take_trap(
                Trap::new(TrapCause::IllegalInstruction, u64::from(bits), pc),
                Some(raw),
                &mut obs,
            );
        }
        // Vector instructions require mstatus.VS != Off (QEMU REQUIRE_RVV).
        if matches!(required, Extension::Zve64x | Extension::V) && !self.state.vector_enabled() {
            return self.take_trap(
                Trap::new(TrapCause::IllegalInstruction, u64::from(bits), pc),
                Some(raw),
                &mut obs,
            );
        }
        // Source operands are sampled before execution so the commit record carries the
        // pre-state values even when rd aliases rs1/rs2. The plain path has no observer and
        // skips these reads.
        let sources = if obs.is_active() {
            CommitRegs {
                rs1_rdata: register_value(&self.state, ins.rs1),
                rs2_rdata: register_value(&self.state, ins.rs2),
                rs3_rdata: register_value(&self.state, ins.rs3),
                rd_wdata: 0,
            }
        } else {
            CommitRegs::default()
        };
        match self.execute(&ins, pc, bus, &mut obs) {
            Exec::Next(next) => {
                self.state.pc = next;
                self.state.tick(true);
                if self.idle_detect {
                    if self.wfi_this_step {
                        self.wfi_this_step = false;
                        self.wfi_last_pc = Some(pc);
                        if self.wfi_loop == Some((pc, next)) {
                            self.wfi_loop_hit = true;
                        }
                    } else if self.wfi_last_pc.is_some()
                        && matches!(ins.op, Op::Jal)
                        && ins.rd.unwrap_or(Reg::ZERO) == Reg::ZERO
                        && self.wfi_last_pc == Some(next)
                    {
                        let wfi_pc = next;
                        self.wfi_loop = Some((wfi_pc, pc));
                    } else if self.wfi_last_pc.is_some() || self.wfi_loop.is_some() {
                        self.wfi_last_pc = None;
                        self.wfi_loop = None;
                    }
                }
                if obs.is_active() {
                    let regs = CommitRegs {
                        rd_wdata: register_value(&self.state, ins.rd),
                        ..sources
                    };
                    let effects = match self.effects_fusion.as_mut() {
                        Some(cache) => cache.effects(&ins),
                        None => ir::effects(&ins),
                    };
                    obs.commit(pc, &ins, next, regs, effects);
                }
                StepOutcome::Retired
            }
            Exec::Trap(trap) => self.take_trap(trap, Some(raw), &mut obs),
        }
    }

    /// Fetch one 16-bit parcel through the MMU/PMP (fetch uses the real privilege mode;
    /// MPRV never redirects instruction fetch). Returns the parcel and its physical address
    /// for event attributes. Page faults carry the parcel's virtual address as tval; bus/PMP
    /// failures are access faults. For a 32-bit instruction at pc%4==2, the upper parcel's
    /// fault has epc=pc and tval=hi_pc, preserving the straddle contract.
    fn fetch_parcel(
        &mut self,
        bus: &mut impl Bus,
        addr: u64,
        epc: u64,
    ) -> Result<(u16, u64), Trap> {
        let virt = self.state.virtual_enabled;
        let ctx = self.state.translation_context(self.state.mode, virt);
        // QEMU tlb_fill clears guest_phys_fault_addr on entry; a successful translation
        // followed by a bus fetch failure reports two_stage from the mmu index and no
        // indirect guest-physical address.
        self.state.guest_phys_fault_addr = 0;
        self.state.two_stage_lookup = virt;
        self.state.two_stage_indirect_lookup = false;
        let pa = match mmu::translate_cached_fault(
            &self.state,
            &mut self.tlb,
            addr,
            2,
            AccessKind::Fetch,
            ctx,
            bus,
        ) {
            Ok(pa) => pa,
            Err(fault) => {
                self.state.two_stage_lookup = fault.two_stage;
                self.state.two_stage_indirect_lookup = fault.indirect;
                self.state.guest_phys_fault_addr = fault.guest_phys;
                return Err(Trap::new(
                    mmu_fault_cause(AccessKind::Fetch, fault.kind),
                    addr,
                    epc,
                ));
            }
        };
        match bus.fetch_half(pa) {
            Ok(v) => Ok((v, pa)),
            Err(_) => Err(Trap::new(TrapCause::InstructionAccess, addr, epc)),
        }
    }

    fn take_trap(
        &mut self,
        trap: Trap,
        insn: Option<RawInsn>,
        obs: &mut Observation<'_>,
    ) -> StepOutcome {
        if self.idle_detect {
            self.wfi_last_pc = None;
            self.wfi_loop = None;
            self.wfi_this_step = false;
            self.wfi_loop_hit = false;
        }
        // Synchronous delegation: a trap from below M goes to S when medeleg[cause] is
        // set (or stays in VS when hedeleg delegates a guest trap); M never delegates.
        // Asynchronous delivery goes through `enter_interrupt`, following mideleg/hideleg.
        self.state
            .enter_trap(trap.cause.code(), trap.tval, trap.epc);
        let next_pc = self.state.pc;
        obs.trap(
            trap.epc,
            trap.cause.code(),
            trap.tval,
            trap.epc,
            next_pc,
            insn,
        );
        self.state.tick(false);
        StepOutcome::Trapped
    }
}

/// Raw 64-bit value of the register an instruction operand names (`x` or `f`); 0 for an
/// absent operand and for `x0`.
fn register_value(state: &State, reg: Option<Reg>) -> u64 {
    match reg {
        Some(r @ Reg::X(_)) => state.read_x(r),
        Some(r @ Reg::F(_)) => state.read_f(r),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::BusError;
    use ir::event::{AccessKind, Event, EventTrace, MemoryAttrs};

    struct Words(Vec<u32>);

    impl Bus for Words {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            let idx = (pc.wrapping_sub(0x8000_0000) / 4) as usize;
            let w = self.0.get(idx).ok_or(BusError::Unmapped(pc))?;
            Ok(if pc & 2 == 0 {
                *w as u16
            } else {
                (*w >> 16) as u16
            })
        }
        fn read(&mut self, addr: u64, _width: u32) -> Result<u64, BusError> {
            Err(BusError::Unmapped(addr))
        }
        fn write(&mut self, addr: u64, _width: u32, _value: u64) -> Result<(), BusError> {
            Err(BusError::Unmapped(addr))
        }
        fn memory_attrs(&self, _addr: u64) -> ir::event::MemoryAttrs {
            ir::event::MemoryAttrs::ram()
        }
    }

    fn profile() -> Profile {
        Profile::rv64im_zicsr_zifencei()
    }

    #[test]
    fn fetch_faults_become_access_and_misaligned_traps() {
        let mut bus = Words(vec![]);
        let mut h = Hart::new(0x8000_0000, profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 1);
        assert_eq!(h.state().csr_read(isa::csr::MEPC).unwrap(), 0x8000_0000);

        let mut h = Hart::new(0x8000_0002, profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 0);
    }

    #[test]
    fn illegal_word_traps_with_tval_and_enters_m_mode() {
        let mut bus = Words(vec![0x0000_0000]); // invalid opcode
        let mut h = Hart::new(0x8000_0000, profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 2);
        assert_eq!(h.state().csr_read(isa::csr::MTVAL).unwrap(), 0);
        assert_eq!(h.state().mode(), isa::Privilege::Machine);
    }

    #[test]
    fn mret_in_m_mode_stays_in_m_and_restores_mie() {
        use isa::Privilege;
        use isa::csr::{MCAUSE, MEPC, MSTATUS};
        let mut bus = Words(vec![0x3020_0073]); // mret
        let mut h = Hart::new(0x8000_0000, profile());
        h.state.csr_write(MEPC, 0x8000_0010).unwrap();
        h.state
            .csr_write(MSTATUS, (3 << 11) | (1 << 3) | (1 << 7))
            .unwrap();
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(h.state.pc(), 0x8000_0010);
        assert_eq!(h.state.mode(), Privilege::Machine);
        let m = h.state.csr_read(MSTATUS).unwrap();
        assert_ne!(m & (1 << 3), 0, "MIE restored from MPIE");
        assert_eq!(
            m & (3 << 11),
            0,
            "mret sets MPP to U (least-privileged supported)"
        );
        assert_eq!(h.state.csr_read(MCAUSE).unwrap(), 0);
    }

    #[test]
    fn mret_below_m_is_illegal_and_cannot_lower_privilege() {
        use isa::Privilege;
        use isa::csr::{MCAUSE, MEPC, MSTATUS, MTVAL};
        let mut bus = Words(vec![0x3020_0073]); // mret
        let mut h = Hart::new(0x8000_0000, profile());
        // S/U fetches require a PMP rule (default deny). Allow the code page, then run
        // MRET in U-mode; MRET below M is illegal and traps to M with MPP=U.
        h.state.pmp.addr_write(0, (0x8000_0000 >> 2) | 0x1ff);
        h.state.pmp.cfg_write(0, 0x1f); // NAPOT 4 KiB, RWX
        h.state.mode = Privilege::User;
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(MCAUSE).unwrap(), 2);
        assert_eq!(h.state.csr_read(MTVAL).unwrap(), 0x3020_0073);
        assert_eq!(h.state.csr_read(MEPC).unwrap(), 0x8000_0000);
        assert_eq!(h.state.mode(), Privilege::Machine);
        assert_eq!(
            h.state.csr_read(MSTATUS).unwrap() & (3 << 11),
            0,
            "trap from U sets MPP=U"
        );
    }

    #[test]
    fn retire_advances_pc_and_counters() {
        let mut bus = Words(vec![0x0010_0073]); // ebreak -> trap, not retire
        let mut h = Hart::new(0x8000_0000, profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 3);
        assert_eq!(h.state().csr_read(isa::csr::MEPC).unwrap(), 0x8000_0000);
        assert_eq!(h.state().csr_read(isa::csr::MCYCLE).unwrap(), 1);
        assert_eq!(h.state().csr_read(isa::csr::MINSTRET).unwrap(), 0);
    }

    #[test]
    fn observed_step_emits_fetch_and_commit_without_changing_state() {
        let mut bus = Words(vec![0x0010_0093]); // addi x1, x0, 1
        let mut h = Hart::new(0x8000_0000, profile());
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);

        let events = trace.events();
        assert_eq!(events.len(), 2);
        match &events[0] {
            Event::Access(access) => {
                assert_eq!(access.seq, 0);
                assert_eq!(access.kind, AccessKind::Fetch);
                assert_eq!(access.pc, 0x8000_0000);
                assert_eq!(access.addr, 0x8000_0000);
                assert_eq!(access.width, 4);
                assert_eq!(access.attrs, MemoryAttrs::ram());
            }
            other => panic!("expected fetch access, got {other:?}"),
        }
        match &events[1] {
            Event::Commit(commit) => {
                assert_eq!(commit.seq, 0);
                assert_eq!(commit.pc, 0x8000_0000);
                assert_eq!(commit.next_pc, 0x8000_0004);
                assert_eq!(commit.instruction.op, isa::Op::Addi);
                assert_eq!(commit.effects.reg_writes.bits(), 1 << 1);
            }
            other => panic!("expected commit, got {other:?}"),
        }

        let mut plain_bus = Words(vec![0x0010_0093]);
        let mut plain = Hart::new(0x8000_0000, profile());
        assert_eq!(plain.step(&mut plain_bus), StepOutcome::Retired);
        assert_eq!(h.state(), plain.state());
    }

    #[test]
    fn commit_event_captures_pre_state_sources_and_post_state_rd() {
        // addi x5, x0, 7 ; addi x5, x5, 1  (rd aliases rs1 on the second instruction)
        let mut bus = Words(vec![0x0070_0293, 0x0012_8293]);
        let mut h = Hart::new(0x8000_0000, profile());
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);

        let commits: Vec<_> = trace.commits().collect();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].rs1_rdata, 0, "x0 always reads zero");
        assert_eq!(commits[0].rs2_rdata, 0);
        assert_eq!(commits[0].rs3_rdata, 0);
        assert_eq!(commits[0].rd_wdata, 7);
        assert_eq!(commits[1].rs1_rdata, 7, "source value is the pre-state");
        assert_eq!(commits[1].rd_wdata, 8, "rd value is the post-state");
        assert_eq!(h.state().read_x(Reg::X(5)), 8);
    }

    #[test]
    fn observed_trap_emits_fetch_then_trap_event() {
        let mut bus = Words(vec![0x0000_0000]); // illegal instruction
        let mut h = Hart::new(0x8000_0000, profile());
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Trapped);
        let events = trace.events();
        assert_eq!(events.len(), 2);
        assert!(matches!(events[0], Event::Access(_)));
        match &events[1] {
            Event::Trap(trap) => {
                assert_eq!(trap.seq, 0);
                assert_eq!(trap.pc, 0x8000_0000);
                assert_eq!(trap.cause, 2);
                assert_eq!(trap.tval, 0);
                assert_eq!(trap.epc, 0x8000_0000);
                assert_eq!(trap.next_pc, 0);
                assert_eq!(trap.insn, Some(RawInsn::word(0)), "illegal bits are known");
            }
            other => panic!("expected trap event, got {other:?}"),
        }
    }

    struct DataBus {
        words: Vec<u32>,
        write_seen: Option<(u64, u32, u64)>,
    }

    impl Bus for DataBus {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            let idx = (pc.wrapping_sub(0x8000_0000) / 4) as usize;
            let w = self.words.get(idx).ok_or(BusError::Unmapped(pc))?;
            Ok(if pc & 2 == 0 {
                *w as u16
            } else {
                (*w >> 16) as u16
            })
        }
        fn read(&mut self, addr: u64, width: u32) -> Result<u64, BusError> {
            if addr == 0x200 && width == 8 {
                Ok(0x1122_3344_5566_7788)
            } else {
                Err(BusError::Unmapped(addr))
            }
        }
        fn write(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
            self.write_seen = Some((addr, width, value));
            Ok(())
        }
        fn memory_attrs(&self, addr: u64) -> MemoryAttrs {
            if (0x0010_0000..0x0010_1000).contains(&addr) {
                MemoryAttrs::device()
            } else {
                MemoryAttrs::ram()
            }
        }
    }

    #[test]
    fn observed_load_and_store_emit_data_access_events() {
        // addi x6, x0, 512; ld x5, 0(x6); sd x7, 0(x6)
        let mut bus = DataBus {
            words: vec![0x2000_0313, 0x0003_3283, 0x0073_3023],
            write_seen: None,
        };
        let mut h = Hart::new(0x8000_0000, profile());
        let mut trace = EventTrace::new();
        for _ in 0..3 {
            assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);
        }
        let events = trace.events();
        assert_eq!(events.len(), 8);
        match &events[3] {
            Event::Access(access) => {
                assert_eq!(access.seq, 1);
                assert_eq!(access.kind, AccessKind::Load);
                assert_eq!(access.addr, 0x200);
                assert_eq!(access.width, 8);
                assert_eq!(access.value, Some(0x1122_3344_5566_7788));
                assert_eq!(access.attrs, MemoryAttrs::ram());
                assert_eq!(access.domain, ir::DomainTag::hart(isa::Privilege::Machine));
            }
            other => panic!("expected load access, got {other:?}"),
        }
        match &events[6] {
            Event::Access(access) => {
                assert_eq!(access.seq, 2);
                assert_eq!(access.kind, AccessKind::Store);
                assert_eq!(access.addr, 0x200);
                assert_eq!(access.width, 8);
                assert_eq!(access.value, Some(0));
            }
            other => panic!("expected store access, got {other:?}"),
        }
        assert_eq!(bus.write_seen, Some((0x200, 8, 0)));
        assert_eq!(
            h.state().read_x(isa::Reg::new(5).unwrap()),
            0x1122_3344_5566_7788
        );
    }

    // ---- RVC fetch, page straddle, IALIGN and extension gating ----------------------

    use std::collections::BTreeMap;

    struct HalfBus {
        halves: BTreeMap<u64, u16>,
    }

    impl HalfBus {
        fn new(halves: &[(u64, u16)]) -> Self {
            Self {
                halves: halves.iter().copied().collect(),
            }
        }
    }

    impl Bus for HalfBus {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            self.halves.get(&pc).copied().ok_or(BusError::Unmapped(pc))
        }
        fn read(&mut self, addr: u64, _width: u32) -> Result<u64, BusError> {
            Err(BusError::Unmapped(addr))
        }
        fn write(&mut self, addr: u64, _width: u32, _value: u64) -> Result<(), BusError> {
            Err(BusError::Unmapped(addr))
        }
        fn memory_attrs(&self, _addr: u64) -> MemoryAttrs {
            MemoryAttrs::ram()
        }
    }

    fn minimal_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()
    }

    #[test]
    fn rvc_fetch_advances_by_instruction_length_and_keeps_fetch_widths() {
        // c.addi a0, 1 ; c.addi a0, 1   at 0x8000_0000 / 0x8000_0002
        let mut bus = HalfBus::new(&[(0x8000_0000, 0x0505), (0x8000_0002, 0x0505)]);
        let mut h = Hart::new(0x8000_0000, minimal_profile());
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);
        assert_eq!(h.state().pc, 0x8000_0002);
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);
        assert_eq!(h.state().pc, 0x8000_0004);
        assert_eq!(h.state().read_x(isa::Reg::new(10).unwrap()), 2);
        let fetches: Vec<_> = trace
            .events()
            .iter()
            .filter_map(|e| match e {
                Event::Access(a) if a.kind == AccessKind::Fetch => Some((a.width, a.value)),
                _ => None,
            })
            .collect();
        assert_eq!(fetches, vec![(2, Some(0x0505)), (2, Some(0x0505))]);
    }

    #[test]
    fn unaligned_32_bit_instruction_at_pc_mod_4_eq_2_fetches_both_halves() {
        // addi a0, a0, 1 = 0x0015_0513; low half at 0x...02, high at 0x...04.
        let mut bus = HalfBus::new(&[(0x8000_0002, 0x0513), (0x8000_0004, 0x0015)]);
        let mut h = Hart::new(0x8000_0002, minimal_profile());
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);
        assert_eq!(h.state().pc, 0x8000_0006);
        assert_eq!(h.state().read_x(isa::Reg::new(10).unwrap()), 1);
        match &trace.events()[0] {
            Event::Access(a) => {
                assert_eq!(a.kind, AccessKind::Fetch);
                assert_eq!(
                    (a.addr, a.width, a.value),
                    (0x8000_0002, 4, Some(0x0015_0513))
                );
            }
            other => panic!("expected fetch, got {other:?}"),
        }
    }

    #[test]
    fn page_straddle_fault_reports_upper_parcel_and_mepc_keeps_pc() {
        // 32-bit instruction at 0x8000_0ffe: low parcel mapped, upper parcel on unmapped page.
        let mut bus = HalfBus::new(&[(0x8000_0ffe, 0x0513)]);
        let mut h = Hart::new(0x8000_0ffe, minimal_profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 1);
        assert_eq!(h.state().csr_read(isa::csr::MEPC).unwrap(), 0x8000_0ffe);
        assert_eq!(h.state().csr_read(isa::csr::MTVAL).unwrap(), 0x8000_1000);
        assert_eq!(h.state().pc, 0); // mtvec default 0
    }

    #[test]
    fn compressed_instruction_at_page_end_does_not_prefetch_next_page() {
        // c.addi a0, 1 at the last 2 bytes of a page: no fault, advances to 0x...1000.
        let mut bus = HalfBus::new(&[(0x8000_0ffe, 0x0505)]);
        let mut h = Hart::new(0x8000_0ffe, minimal_profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(h.state().pc, 0x8000_1000);
        assert_eq!(h.state().read_x(isa::Reg::new(10).unwrap()), 1);
    }

    #[test]
    fn without_c_ialign_is_32_and_16_bit_encodings_are_illegal() {
        // Without C: pc % 4 != 0 is an instruction-address-misaligned trap.
        let mut bus = HalfBus::new(&[(0x8000_0002, 0x0505), (0x8000_0004, 0x0000)]);
        let mut h = Hart::new(0x8000_0002, profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 0);
        assert_eq!(h.state().csr_read(isa::csr::MTVAL).unwrap(), 0x8000_0002);

        // At an aligned pc the 16-bit parcel is read as a 32-bit word and fails to decode.
        let mut bus = HalfBus::new(&[(0x8000_0000, 0x0505), (0x8000_0002, 0x0000)]);
        let mut h = Hart::new(0x8000_0000, profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 2);
        assert_eq!(h.state().csr_read(isa::csr::MTVAL).unwrap(), 0x0000_0505);
    }

    #[test]
    fn profile_gating_rejects_a_f_b_ops_without_extension() {
        // Profile without A/F/B: AMO, FP and bitmanip words all decode but are rejected
        // by profile.
        for (word, label) in [
            (0x00b6_36afu32, "amoadd.d"),
            (0x00a5_7553, "fadd.s"),
            (0x6005_9513, "clz"),
        ] {
            let mut bus = Words(vec![word]);
            let mut h = Hart::new(0x8000_0000, profile());
            assert_eq!(h.step(&mut bus), StepOutcome::Trapped, "{label}");
            assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 2, "{label}");
            assert_eq!(
                h.state().csr_read(isa::csr::MTVAL).unwrap(),
                u64::from(word),
                "{label}"
            );
        }
    }

    #[test]
    fn fp_requires_mstatus_fs_and_updates_fs_flags_and_registers() {
        // fadd.s fa2, fa0, fa1 (rm=dyn); fdiv.s fa2, fa0, fa1 (rm=dyn).
        let fadd = 0x00b5_7653u32;
        let fdiv = 0x18b5_7653u32;

        // FS=0: FP instruction and FP CSR access are illegal.
        let mut bus = Words(vec![fadd, 0x0030_22f3 /* csrr t0, fcsr */]);
        let mut h = Hart::new(0x8000_0000, minimal_profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 2);
        assert_eq!(
            h.state().csr_read(isa::csr::MTVAL).unwrap(),
            u64::from(fadd)
        );

        // A trap redirects pc to mtvec (0), so use a fresh hart for the FP CSR case.
        let mut bus = Words(vec![0x0030_22f3 /* csrr t0, fcsr */]);
        let mut h = Hart::new(0x8000_0000, minimal_profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 2);
        assert_eq!(h.state().csr_read(isa::csr::MTVAL).unwrap(), 0x0030_22f3);

        // Enable FS (Initial) and run 1.0 + 2.0 -> 3.0 with no flags; FS becomes Dirty.
        let mut bus = Words(vec![fadd]);
        let mut h = Hart::new(0x8000_0000, minimal_profile());
        h.state.csr_write(isa::csr::MSTATUS, 0x2000).unwrap();
        h.state
            .write_f(isa::Reg::f(10).unwrap(), 0xffff_ffff_3f80_0000);
        h.state
            .write_f(isa::Reg::f(11).unwrap(), 0xffff_ffff_4000_0000);
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(
            h.state.read_f(isa::Reg::f(12).unwrap()),
            0xffff_ffff_4040_0000
        );
        assert_eq!(h.state.fcsr & 0x1f, 0);
        assert_eq!(h.state.mstatus & 0x6000, 0x6000);

        // 1.0 / 0.0 raises DZ (architectural fflags bit 3) and produces +inf.
        let mut bus = Words(vec![fdiv]);
        let mut h = Hart::new(0x8000_0000, minimal_profile());
        h.state.csr_write(isa::csr::MSTATUS, 0x2000).unwrap();
        h.state
            .write_f(isa::Reg::f(10).unwrap(), 0xffff_ffff_3f80_0000);
        h.state
            .write_f(isa::Reg::f(11).unwrap(), 0xffff_ffff_0000_0000);
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(h.state.fcsr & 0x1f, 0x8);
        assert_eq!(
            h.state.read_f(isa::Reg::f(12).unwrap()),
            0xffff_ffff_7f80_0000
        );
    }

    #[test]
    fn base_misa_matches_oracle_without_b_bit() {
        let h = Hart::new(0x8000_0000, minimal_profile());
        let misa = h.state.csr_read(isa::csr::MISA).unwrap();
        // MXL=2 (RV64) and I/M/A/F/D/C; the B bit stays clear while Zba/Zbb/Zbs remain
        // implemented, matching QEMU's rv64imafdc base (OpenSBI Base ISA parity).
        assert_eq!(misa >> 62, 2);
        for bit in [0u32, 2, 3, 5, 8, 12] {
            assert_ne!(misa & (1 << bit), 0, "misa bit {bit}");
        }
        assert_eq!(misa & (1 << 1), 0, "B bit must stay clear like the oracle");
    }

    struct IrqBus {
        words: Vec<u32>,
        mtip: bool,
        fetches: core::cell::Cell<usize>,
    }

    impl Bus for IrqBus {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            self.fetches.set(self.fetches.get() + 1);
            let idx = (pc.wrapping_sub(0x8000_0000) / 4) as usize;
            let w = self.words.get(idx).ok_or(BusError::Unmapped(pc))?;
            Ok(if pc & 2 == 0 {
                *w as u16
            } else {
                (*w >> 16) as u16
            })
        }
        fn read(&mut self, addr: u64, _width: u32) -> Result<u64, BusError> {
            Err(BusError::Unmapped(addr))
        }
        fn write(&mut self, addr: u64, _width: u32, _value: u64) -> Result<(), BusError> {
            Err(BusError::Unmapped(addr))
        }
        fn memory_attrs(&self, _addr: u64) -> ir::event::MemoryAttrs {
            ir::event::MemoryAttrs::ram()
        }
        fn irq_lines(&self, _hart: u32) -> crate::bus::IrqLines {
            crate::bus::IrqLines {
                mtip: self.mtip,
                ..crate::bus::IrqLines::default()
            }
        }
    }

    #[test]
    fn async_interrupt_traps_before_fetch_and_mret_resumes() {
        // 0x8000_0000: addi x1, x0, 1 ; addi x1, x1, 1 ; ... ; 0x8000_0020: mret
        let mut words = vec![0x0010_0093u32, 0x0010_8093];
        words.resize(8, 0);
        words.push(0x3020_0073);
        let mut bus = IrqBus {
            words,
            mtip: true,
            fetches: core::cell::Cell::new(0),
        };
        let mut h = Hart::new(0x8000_0000, profile());
        h.state.csr_write(isa::csr::MIE, 1 << 7).unwrap();
        h.state.csr_write(isa::csr::MSTATUS, 0x8).unwrap();
        h.state.csr_write(isa::csr::MTVEC, 0x8000_0020).unwrap();
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Trapped);
        assert_eq!(bus.fetches.get(), 0, "interrupt must be taken before fetch");
        assert_eq!(
            h.state.csr_read(isa::csr::MCAUSE).unwrap(),
            (1u64 << 63) | 7
        );
        assert_eq!(h.state.csr_read(isa::csr::MEPC).unwrap(), 0x8000_0000);
        assert_eq!(h.state.pc(), 0x8000_0020);
        let events = trace.events();
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], Event::Trap(t) if t.cause == ((1u64 << 63) | 7)));
        bus.mtip = false;
        assert_eq!(h.step(&mut bus), StepOutcome::Retired); // mret
        assert_eq!(h.state.pc(), 0x8000_0000);
        assert_eq!(h.state.read_x(isa::Reg::RA), 0);
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(h.state.read_x(isa::Reg::RA), 1);
    }

    // ---- sstc profile: time sampling and Sstc S timer interrupt (ADR 0015) ------------

    struct TimeBus {
        words: Vec<u32>,
        time: u64,
    }

    impl Bus for TimeBus {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            let idx = (pc.wrapping_sub(0x8000_0000) / 4) as usize;
            let w = self.words.get(idx).ok_or(BusError::Unmapped(pc))?;
            Ok(if pc & 2 == 0 {
                *w as u16
            } else {
                (*w >> 16) as u16
            })
        }
        fn read(&mut self, addr: u64, _width: u32) -> Result<u64, BusError> {
            Err(BusError::Unmapped(addr))
        }
        fn write(&mut self, addr: u64, _width: u32, _value: u64) -> Result<(), BusError> {
            Err(BusError::Unmapped(addr))
        }
        fn memory_attrs(&self, _addr: u64) -> MemoryAttrs {
            MemoryAttrs::ram()
        }
        fn time(&self) -> u64 {
            self.time
        }
    }

    fn sstc_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm()
    }

    #[test]
    fn bus_time_is_sampled_at_every_step_boundary() {
        let mut bus = TimeBus {
            words: vec![0x0010_0093, 0x0010_8093], // addi x1, x0, 1 ; addi x1, x1, 1
            time: 0x1234,
        };
        let mut h = Hart::new(0x8000_0000, sstc_profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(h.state().time, 0x1234);
        assert_eq!(h.state().csr_read(isa::csr::TIME).unwrap(), 0x1234);
        bus.time = 0x5678;
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(h.state().time, 0x5678);
        assert_eq!(h.state().csr_read(isa::csr::TIME).unwrap(), 0x5678);
    }

    #[test]
    fn stimecmp_expiry_raises_delegated_s_timer_interrupt() {
        let mut bus = TimeBus {
            words: vec![0x0010_0093],
            time: 0x0ff,
        };
        let mut h = Hart::new(0x8000_0000, sstc_profile());
        let s = &mut h.state;
        s.csr_write(isa::csr::MIDELEG, 1 << 5).unwrap();
        s.csr_write(isa::csr::MIE, 1 << 5).unwrap();
        s.csr_write(isa::csr::STVEC, 0x8000_0200).unwrap();
        s.csr_write(isa::csr::MCOUNTEREN, 1 << 1).unwrap();
        s.csr_write(isa::csr::MENVCFG, 1 << 63).unwrap();
        s.csr_write(isa::csr::STIMECMP, 0x100).unwrap();
        s.mode = isa::Privilege::Supervisor;
        s.mstatus |= 1 << 1; // SIE
        // Before expiry STIP is low and the interrupt is not pending.
        assert_eq!(
            h.state().debug_csr_read(isa::csr::MIP).unwrap() & (1 << 5),
            0
        );
        assert_eq!(h.state().pending_interrupt(), None);
        // At expiry the step boundary samples time, derives STIP and takes cause 5 in S.
        bus.time = 0x100;
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state().time, 0x100);
        assert_eq!(
            h.state().csr_read(isa::csr::SCAUSE).unwrap(),
            (1u64 << 63) | 5
        );
        assert_eq!(h.state().csr_read(isa::csr::SEPC).unwrap(), 0x8000_0000);
        assert_eq!(h.state().csr_read(isa::csr::STVAL).unwrap(), 0);
        assert_eq!(h.state().mode(), isa::Privilege::Supervisor);
        assert_eq!(h.state().pc(), 0x8000_0200);
        assert_ne!(
            h.state().debug_csr_read(isa::csr::MIP).unwrap() & (1 << 5),
            0
        );
    }

    // ---- ADR 0048 unpriv/sv breadth execution and guest legality ----------------------

    const RAM_BASE: u64 = 0x8000_0000;

    struct RamBus {
        mem: Vec<u8>,
        writes: Vec<(u64, u32, u64)>,
    }

    impl RamBus {
        fn new() -> Self {
            Self {
                mem: vec![0u8; 0x4000],
                writes: Vec::new(),
            }
        }
        fn set_word(&mut self, word: u32) {
            self.mem[0..4].copy_from_slice(&word.to_le_bytes());
        }
        fn put(&mut self, addr: u64, width: u32, value: u64) {
            let o = (addr - RAM_BASE) as usize;
            self.mem[o..o + width as usize].copy_from_slice(&value.to_le_bytes()[..width as usize]);
        }
    }

    impl Bus for RamBus {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            let Some(o) = pc.checked_sub(RAM_BASE).map(|v| v as usize) else {
                return Err(BusError::Unmapped(pc));
            };
            if o + 2 > self.mem.len() {
                return Err(BusError::Unmapped(pc));
            }
            Ok(u16::from_le_bytes([self.mem[o], self.mem[o + 1]]))
        }
        fn read(&mut self, addr: u64, width: u32) -> Result<u64, BusError> {
            if !(1..=8).contains(&width) {
                return Err(BusError::Unmapped(addr));
            }
            let Some(o) = addr.checked_sub(RAM_BASE).map(|v| v as usize) else {
                return Err(BusError::Unmapped(addr));
            };
            if o + width as usize > self.mem.len() {
                return Err(BusError::Unmapped(addr));
            }
            let mut b = [0u8; 8];
            b[..width as usize].copy_from_slice(&self.mem[o..o + width as usize]);
            Ok(u64::from_le_bytes(b))
        }
        fn write(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
            if !(1..=8).contains(&width) {
                return Err(BusError::Unmapped(addr));
            }
            let Some(o) = addr.checked_sub(RAM_BASE).map(|v| v as usize) else {
                return Err(BusError::Unmapped(addr));
            };
            if o + width as usize > self.mem.len() {
                return Err(BusError::Unmapped(addr));
            }
            let bytes = value.to_le_bytes();
            self.mem[o..o + width as usize].copy_from_slice(&bytes[..width as usize]);
            self.writes.push((addr, width, value));
            Ok(())
        }
        fn memory_attrs(&self, _addr: u64) -> MemoryAttrs {
            MemoryAttrs::ram()
        }
        fn irq_lines(&self, _hart: u32) -> crate::bus::IrqLines {
            crate::bus::IrqLines::default()
        }
    }

    fn unpriv_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas(
        )
    }

    fn sv_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc()
    }

    fn step_word(h: &mut Hart, bus: &mut RamBus, word: u32) -> StepOutcome {
        bus.set_word(word);
        h.state.pc = RAM_BASE;
        h.step(bus)
    }

    #[test]
    fn unpriv_profile_executes_breadth_ops() {
        let reg = |i: u8| isa::Reg::new(i).unwrap();
        let mut bus = RamBus::new();
        let mut h = Hart::new(RAM_BASE, unpriv_profile());

        // Zbc clmulr a0, a1, a2.
        h.state.write_x(reg(11), 1u64 << 63);
        h.state.write_x(reg(12), 1);
        assert_eq!(
            step_word(&mut h, &mut bus, 0x0ac5_a533),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 1);

        // Zicond czero.eqz / czero.nez a0, a1, a2.
        h.state.write_x(reg(11), 0x55);
        h.state.write_x(reg(12), 0);
        assert_eq!(
            step_word(&mut h, &mut bus, 0x0ec5_d533),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 0);
        h.state.write_x(reg(12), 1);
        assert_eq!(
            step_word(&mut h, &mut bus, 0x0ec5_d533),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 0x55);
        h.state.write_x(reg(12), 1);
        assert_eq!(
            step_word(&mut h, &mut bus, 0x0ec5_f533),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 0);
        h.state.write_x(reg(12), 0);
        assert_eq!(
            step_word(&mut h, &mut bus, 0x0ec5_f533),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 0x55);

        // Zihintpause and Zihintntl hints retire without architectural side effects.
        assert_eq!(
            step_word(&mut h, &mut bus, 0x0100_000f),
            StepOutcome::Retired
        );
        assert_eq!(h.state.pc, RAM_BASE + 4);
        for word in [0x0020_0033u32, 0x0030_0033, 0x0040_0033, 0x0050_0033] {
            assert_eq!(step_word(&mut h, &mut bus, word), StepOutcome::Retired);
            assert_eq!(h.state.read_x(isa::Reg::ZERO), 0);
        }

        // Zimop MOP.R.n / MOP.RR.n write zero to rd.
        for word in [
            0x81c5_c573u32,
            0x85d5_c573,
            0xcdf5_c573,
            0x82c5_c573,
            0xc6c5_c573,
            0xcec5_c573,
        ] {
            h.state.write_x(reg(10), 0xdead_beef);
            assert_eq!(
                step_word(&mut h, &mut bus, word),
                StepOutcome::Retired,
                "{word:#x}"
            );
            assert_eq!(h.state.read_x(reg(10)), 0, "{word:#x}");
        }
    }

    #[test]
    fn unpriv_profile_executes_amocas_w_d_q() {
        let reg = |i: u8| isa::Reg::new(i).unwrap();
        let mut bus = RamBus::new();
        let mut h = Hart::new(RAM_BASE, unpriv_profile());
        let addr = RAM_BASE + 0x2000;
        h.state.write_x(reg(12), addr);

        // amocas.w mismatch: rd gets sign-extended old value, no store.
        bus.put(addr, 4, 0x5566_7788);
        h.state.write_x(reg(11), 0x1122_3344);
        bus.writes.clear();
        assert_eq!(
            step_word(&mut h, &mut bus, 0x28b6_252f),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 0x5566_7788);
        assert!(bus.writes.is_empty(), "amocas.w mismatch must not write");

        // amocas.w match: compares the low 32 bits, sign-extends the old value.
        bus.put(addr, 4, 0x89ab_cdef);
        h.state.write_x(reg(11), 0x89ab_cdef);
        bus.writes.clear();
        assert_eq!(
            step_word(&mut h, &mut bus, 0x28b6_252f),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 0xffff_ffff_89ab_cdef);
        assert_eq!(bus.writes, vec![(addr, 4, 0x89ab_cdef)]);

        // amocas.d mismatch and match.
        let daddr = RAM_BASE + 0x2010;
        bus.put(daddr, 8, 0x0123_4567_89ab_cdef);
        h.state.write_x(reg(12), daddr);
        h.state.write_x(reg(11), 0);
        bus.writes.clear();
        assert_eq!(
            step_word(&mut h, &mut bus, 0x28b6_352f),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 0x0123_4567_89ab_cdef);
        assert!(bus.writes.is_empty());
        h.state.write_x(reg(11), 0x0123_4567_89ab_cdef);
        bus.writes.clear();
        assert_eq!(
            step_word(&mut h, &mut bus, 0x28b6_352f),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), 0x0123_4567_89ab_cdef);
        assert_eq!(bus.writes, vec![(daddr, 8, 0x0123_4567_89ab_cdef)]);

        // amocas.q a0, a2, (a4): even register pairs, two 8-byte accesses.
        let qaddr = RAM_BASE + 0x2040;
        let lo = 0x1111_2222_3333_4444u64;
        let hi = 0x5555_6666_7777_8888u64;
        bus.put(qaddr, 8, lo);
        bus.put(qaddr + 8, 8, hi);
        h.state.write_x(reg(14), qaddr);
        h.state.write_x(reg(12), lo);
        h.state.write_x(reg(13), hi ^ 1);
        bus.writes.clear();
        assert_eq!(
            step_word(&mut h, &mut bus, 0x28c7_452f),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), lo);
        assert_eq!(h.state.read_x(reg(11)), hi);
        assert!(bus.writes.is_empty());
        h.state.write_x(reg(12), lo);
        h.state.write_x(reg(13), hi);
        h.state.write_x(reg(10), 0);
        h.state.write_x(reg(11), 0);
        bus.writes.clear();
        assert_eq!(
            step_word(&mut h, &mut bus, 0x28c7_452f),
            StepOutcome::Retired
        );
        assert_eq!(h.state.read_x(reg(10)), lo);
        assert_eq!(h.state.read_x(reg(11)), hi);
        assert_eq!(bus.writes, vec![(qaddr, 8, lo), (qaddr + 8, 8, hi)]);
    }

    #[test]
    fn unpriv_and_sv_ops_are_profile_gated() {
        for word in [
            0x0ac5_a533u32, // clmulr
            0x0ec5_d533,    // czero.eqz
            0x85d5_c573,    // mop.r.5
            0x28b6_252f,    // amocas.w
            0x16b5_0073,    // sinval.vma
            0x1800_0073,    // sfence.w.inval
            0x1810_0073,    // sfence.inval.ir
        ] {
            let mut bus = Words(vec![word]);
            let mut h = Hart::new(RAM_BASE, profile());
            assert_eq!(h.step(&mut bus), StepOutcome::Trapped, "{word:#x}");
            assert_eq!(
                h.state().csr_read(isa::csr::MCAUSE).unwrap(),
                2,
                "{word:#x}"
            );
            assert_eq!(
                h.state().csr_read(isa::csr::MTVAL).unwrap(),
                u64::from(word),
                "{word:#x}"
            );
        }
        // NTL hint encodings are legal HINTs in the frozen base profile too.
        let mut bus = Words(vec![0x0020_0033]);
        let mut h = Hart::new(RAM_BASE, profile());
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
    }

    #[test]
    fn sv_svinval_legality_and_guest_trap_delegation() {
        for word in [0x16b5_0073u32, 0x1800_0073, 0x1810_0073] {
            // M mode always legal.
            let mut bus = Words(vec![word]);
            let mut h = Hart::new(RAM_BASE, sv_profile());
            assert_eq!(h.step(&mut bus), StepOutcome::Retired, "{word:#x} M");
            // S mode: legal with TVM=0, illegal with TVM=1.
            for (tvm, expect) in [(false, StepOutcome::Retired), (true, StepOutcome::Trapped)] {
                let mut bus = Words(vec![word]);
                let mut h = Hart::new(RAM_BASE, sv_profile());
                h.state.pmp.addr_write(0, (1u64 << 54) - 1);
                h.state.pmp.cfg_write(0, 0x1f);
                h.state.mode = isa::Privilege::Supervisor;
                h.state.mstatus = if tvm { 1u64 << 20 } else { 0 };
                assert_eq!(h.step(&mut bus), expect, "{word:#x} S tvm={tvm}");
                if tvm {
                    assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 2);
                }
            }
            // U mode illegal; medeleg[2] delivers the guest trap to S.
            let mut bus = Words(vec![word]);
            let mut h = Hart::new(RAM_BASE, sv_profile());
            h.state.pmp.addr_write(0, (1u64 << 54) - 1);
            h.state.pmp.cfg_write(0, 0x1f);
            h.state.csr_write(isa::csr::MEDELEG, 1 << 2).unwrap();
            h.state.mode = isa::Privilege::User;
            assert_eq!(h.step(&mut bus), StepOutcome::Trapped, "{word:#x} U");
            assert_eq!(h.state().mode(), isa::Privilege::Supervisor);
            assert_eq!(h.state().csr_read(isa::csr::SCAUSE).unwrap(), 2);
            assert_eq!(
                h.state().csr_read(isa::csr::STVAL).unwrap(),
                u64::from(word)
            );
        }
    }
}
