// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! One-hart fetch/decode/execute/trap machine.
//!
//! Step flow: fetch through the MMU/PMP (alignment, page and access faults), decode to a
//! typed Instruction (illegal/profile -> illegal-instruction trap with tval = raw bits),
//! execute (exec.rs), then retire or enter a trap. Bus errors on load/store become access
//! faults; no memory or test-exit policy lives here (machine owns that).

use ir::event::{AccessKind, EventSink};
use isa::{
    Extension, Instruction, Op, Privilege, Profile, RawInsn, Reg, decode, decode_compressed,
};

use crate::bus::{Bus, IrqLines};
use crate::exec::{Exec, LoweredInsn, lower_insn};
use crate::mmu::{self, MmuError};
use crate::observe::{CommitRegs, Observation};
use crate::pmp::PmpAccess;
use crate::state::State;
use crate::tlb::{Tlb, TlbStats};
use crate::trap::{Trap, TrapCause, mmu_fault_cause};

/// Result of one step attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    Retired,
    Trapped,
    /// Hart is halted in architectural Debug Mode (Sdext DM seam, ADR 0052).
    Halted,
}

/// Result of one block-loop call: exact step attempts, trap entries, and halt state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlockRun {
    pub steps: u64,
    pub traps: u64,
    pub halted: bool,
}

/// Direct-mapped predecoded block-cache entry. Keyed by virtual pc and valid only while the
/// fetch-translation, TLB and code-write epochs still match the values at decode time.
#[derive(Clone)]
struct CachedInsn {
    pc: u64,
    ins: Instruction,
    required: Extension,
    lowered: Option<LoweredInsn>,
    lowering_checked: bool,
    mode: Privilege,
    virt: bool,
    fetch_epoch: u64,
    tlb_epoch: u64,
    code_epoch: u64,
    changes_fetch: bool,
}

enum CachedHit {
    Full {
        ins: Instruction,
        required: Extension,
        changes_fetch: bool,
    },
    Lowered {
        low: LoweredInsn,
        changes_fetch: bool,
        raw: RawInsn,
    },
}

/// Derived one-page fetch translation cache used on block-cache misses: for the same
/// virtual page and unchanged fetch/TLB epochs (and mode/virtualization) the translated
/// physical page and uniform PMP result are reused.
#[derive(Clone, Copy)]
struct FetchPage {
    va_page: u64,
    pa_page: u64,
    pmp_ok: bool,
    mode: Privilege,
    virt: bool,
    fetch_epoch: u64,
    tlb_epoch: u64,
}

const BLOCK_CACHE_SIZE: usize = 65536;
const BLOCK_CACHE_LOG: u32 = 16;
const DECODE_CACHE_SIZE: usize = 256;
type DecodeCache = Box<[Option<(u64, Instruction)>; DECODE_CACHE_SIZE]>;

struct BlockCache {
    entries: Vec<Option<CachedInsn>>,
}

impl BlockCache {
    fn new() -> Self {
        Self {
            entries: vec![None; BLOCK_CACHE_SIZE],
        }
    }

    #[inline]
    fn slot(pc: u64) -> usize {
        let mixed = (pc >> 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (mixed >> (64 - BLOCK_CACHE_LOG)) as usize & (BLOCK_CACHE_SIZE - 1)
    }
}

/// CSRs whose writes can alter instruction-fetch translation or PMP/config rules. Other
/// CSR writes (status/interrupt/counter/handler registers) are handled live and must not
/// invalidate cached fetch results.
const FETCH_FETCHING_CSRS: &[u16] = &[
    0x180, // satp
    0x280, // vsatp
    0x680, // hgatp
    0x30a, // menvcfg
    0x60a, // henvcfg
    0x3a0, // pmpcfg0
    0x3a2, // pmpcfg2
];

#[inline]
fn csr_changes_fetch(ins: &Instruction) -> bool {
    let Some(addr) = ins.csr else {
        return false;
    };
    let bits = addr.bits();
    FETCH_FETCHING_CSRS.contains(&bits) || (0x3b0..=0x3ef).contains(&bits)
}

/// Instructions that may change the fetch environment: privilege/translation/PMP/fence
/// state or a fetched-state CSR. Only these bump `fetch_epoch` and invalidate the block
/// cache; ordinary status/counter CSR traffic leaves cached instructions valid.
#[inline]
fn instruction_changes_fetch_state(ins: &Instruction) -> bool {
    match ins.op {
        Op::SfenceVma
        | Op::HfenceVvma
        | Op::HfenceGvma
        | Op::SinvalVma
        | Op::SfenceWInval
        | Op::SfenceInvalIr
        | Op::FenceI => true,
        Op::Csrrw | Op::Csrrs | Op::Csrrc | Op::Csrrwi | Op::Csrrsi | Op::Csrrci => {
            csr_changes_fetch(ins)
        }
        _ => false,
    }
}

/// Instructions that can alter interrupt enable/pending/mode state, so the semantic
/// `IRQ_CACHE` leaf's derived pending selection must be recomputed after them.
#[inline]
fn instruction_resets_irq_state(ins: &Instruction) -> bool {
    matches!(
        ins.op,
        Op::Csrrw
            | Op::Csrrs
            | Op::Csrrc
            | Op::Csrrwi
            | Op::Csrrsi
            | Op::Csrrci
            | Op::Mret
            | Op::Sret
    )
}

/// One validated host first-stage data page translation for the native leaf. A hit reuses
/// the already permission/A-D/PMP-resolved physical page only while every input that can
/// change the translation or its checks is identical; any environment change clears the pair.
#[derive(Clone, Copy)]
pub(super) struct PageTranslationEntry {
    pub(super) va_page: u64,
    pub(super) va_offset: u16,
    pub(super) width: u8,
    pub(super) satp: u64,
    pub(super) mode: Privilege,
    pub(super) mstatus_flags: u64,
    pub(super) menvcfg: u64,
    pub(super) tlb_epoch: u64,
    pub(super) pa_page: u64,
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
    /// Immutable profile capability bits hoisted out of the hot loop.
    has_sdtrig: bool,
    has_sdext: bool,
    has_c: bool,
    has_h: bool,
    /// Derived fetch-state generation: bumped on traps, mode/translation/PMP/CSR/fence
    /// changes, debug transitions, and restores. Never serialized.
    fetch_epoch: u64,
    /// Derived raw-encoding decode cache (decode depends only on bits and length).
    decode_cache: Option<DecodeCache>,
    /// Derived block-level instruction cache used by [`Hart::run_block`].
    block_cache: Option<Box<BlockCache>>,
    /// True while `run_block` is executing so canonical misses populate the block cache.
    block_fill: bool,
    /// True when the caller already sampled the step boundary (tick/interrupt lines) before
    /// falling back to `step_inner`, so the fallback skips duplicate sampling.
    boundary_done: bool,
    /// Derived fetch-page translation cache; never serialized.
    fetch_pages: [Option<FetchPage>; 8],
    /// True only when the semantic `IRQ_CACHE` leaf is enabled; permits skipping the
    /// per-step line sync when the sampled lines and hardware state are unchanged.
    irq_cache_leaf: bool,
    last_irq_lines: Option<IrqLines>,
    last_irq_gen: Option<u64>,
    /// Semantic `IRQ_CACHE` leaf derived pending-interrupt selection cache. Valid only
    /// while the sampled lines, interrupt-relevant CSRs and mode are unchanged.
    can_cache_pending: bool,
    pending_cache_valid: bool,
    cached_pending: Option<u64>,
    /// Ring of recently watched physical code pages, skipping redundant bus registrations
    /// on sequential cache fills within the same page.
    watched_code_pages: [u64; 4],
    /// Gated native lowered-block leaf (ADR 0059); derives per-instruction lowered forms.
    pub(super) native_dbt: bool,
    /// Gated native leaf data-page translation fast slots (load/store), cleared on every
    /// fetch-epoch invalidation, restore, and satp/status/PMP change.
    pub(super) data_page_cache: [Option<PageTranslationEntry>; 512],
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
            has_sdtrig: profile.contains(Extension::Sdtrig),
            has_sdext: profile.contains(Extension::Sdext),
            has_c: profile.contains(Extension::C),
            has_h: profile.contains(Extension::H),
            fetch_epoch: 0,
            decode_cache: None,
            block_cache: None,
            block_fill: false,
            boundary_done: false,
            fetch_pages: [None; 8],
            irq_cache_leaf: false,
            last_irq_lines: None,
            last_irq_gen: None,
            can_cache_pending: false,
            pending_cache_valid: false,
            cached_pending: None,
            watched_code_pages: [u64::MAX; 4],
            native_dbt: false,
            data_page_cache: [None; 512],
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

    /// Enable/disable the gated native lowered-block leaf (ADR 0059). Changing the leaf
    /// drops derived block entries so lowering is recomputed consistently.
    pub fn set_native_dbt(&mut self, enabled: bool) {
        if self.native_dbt != enabled {
            self.native_dbt = enabled;
            self.block_cache = None;
        }
    }

    /// Enable/disable the semantic `IRQ_CACHE` leaf fast path (skips per-step line sync
    /// when the sampled platform lines and hart hardware fields are unchanged).
    pub fn set_irq_cache_leaf(&mut self, enabled: bool) {
        self.irq_cache_leaf = enabled;
        self.can_cache_pending = enabled && !self.has_h && !self.profile.contains(Extension::Sstc);
        self.last_irq_lines = None;
        self.last_irq_gen = None;
        self.pending_cache_valid = false;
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

    /// Invalidate every derived fetch/instruction cache after an environment change.
    #[inline]
    fn bump_fetch_epoch(&mut self) {
        self.fetch_epoch = self.fetch_epoch.wrapping_add(1);
        self.data_page_cache = [None; 512];
    }

    /// Decode `bits`/`len` through the canonical decoder with a derived raw-encoding cache.
    /// The decoded instruction is a pure function of the encoding and profile-independent,
    /// so cached entries never need invalidation.
    fn decode_cached(&mut self, bits: u32, len: u8) -> Result<Instruction, ()> {
        let key = u64::from(bits) | (u64::from(len) << 32);
        if self.decode_cache.is_none() {
            self.decode_cache = Some(Box::new(std::array::from_fn(|_| None)));
        }
        let cache = self.decode_cache.as_mut().expect("decode cache");
        let index =
            (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as usize & (DECODE_CACHE_SIZE - 1);
        if let Some((cached_key, ins)) = &cache[index]
            && *cached_key == key
        {
            return Ok(ins.clone());
        }
        let ins = if len == 2 {
            decode_compressed(bits as u16).map_err(|_| ())?
        } else {
            decode(bits).map_err(|_| ())?
        };
        cache[index] = Some((key, ins.clone()));
        Ok(ins)
    }

    #[inline]
    fn bump_for_insn(&mut self, ins: &Instruction) {
        if instruction_changes_fetch_state(ins) {
            self.bump_fetch_epoch();
        }
    }

    #[inline]
    fn watch_code_page_once(&mut self, bus: &mut impl Bus, page: u64) {
        if self.watched_code_pages.contains(&page) {
            return;
        }
        self.watched_code_pages = [
            self.watched_code_pages[1],
            self.watched_code_pages[2],
            self.watched_code_pages[3],
            page,
        ];
        bus.watch_code_page(page);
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
        self.block_cache = None;
        self.fetch_pages = [None; 8];
        self.last_irq_lines = None;
        self.last_irq_gen = None;
        self.pending_cache_valid = false;
        self.watched_code_pages = [u64::MAX; 4];
        self.data_page_cache = [None; 512];
        self.bump_fetch_epoch();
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

    /// Raw platform ticks until the earliest Sstc timer wake candidate for idle
    /// fast-forward clamping; derived from current architectural timer registers.
    pub fn raw_ticks_until_timer_event(&self) -> Option<u64> {
        self.state.raw_ticks_until_timer_event()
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
        self.bump_fetch_epoch();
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
        if result.is_ok() {
            self.pending_cache_valid = false;
            self.bump_fetch_epoch();
        }
        result
    }

    /// External Debug Module seam (ADR 0052): halt in Debug Mode with the supplied cause
    /// (3 haltreq, 6 group, 7 other; pass 1 for ebreak only via the retired EBREAK path).
    pub fn debug_halt(&mut self, cause: u64) {
        self.state.debug_halt(cause);
        self.pending_cache_valid = false;
        self.bump_fetch_epoch();
    }

    /// External Debug Module seam: resume from Debug Mode to dpc/dcsr.prv; when
    /// `dcsr.step` is set the next step re-enters Debug Mode with cause 4.
    pub fn debug_resume(&mut self) -> bool {
        let resumed = self.state.debug_resume();
        self.pending_cache_valid = false;
        self.bump_fetch_epoch();
        resumed
    }

    /// True while the hart is halted in Debug Mode.
    pub fn in_debug_mode(&self) -> bool {
        self.state.debug_mode()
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

    /// Run up to `max_steps` step attempts through the block-level interpreted loop.
    ///
    /// Each iteration advances the platform tick first (matching the machine's per-step
    /// order), samples interrupt lines at the step boundary, and reuses a predecoded
    /// canonical `isa::decode` instruction while the fetch/TLB/code-write epochs are
    /// unchanged. Every miss, interrupt, trap or environment change falls back to the
    /// canonical [`Hart::step_inner`] path, so execution semantics stay single-path.
    /// Observers, Sdtrig/Sdext profiles, idle detection and buses without code-write
    /// tracking run the canonical per-step loop without caching.
    pub fn run_block(&mut self, bus: &mut impl Bus, max_steps: u64) -> BlockRun {
        let mut run = BlockRun::default();
        if max_steps == 0 {
            return run;
        }
        let can_cache = !self.has_sdtrig && !self.has_sdext && bus.caches_instructions();
        if !can_cache {
            return self.run_block_canonical(bus, max_steps);
        }
        if self.block_cache.is_none() {
            self.block_cache = Some(Box::new(BlockCache::new()));
        }
        self.block_fill = true;
        while run.steps < max_steps {
            bus.tick_step();
            run.steps += 1;
            if self.state.debug_mode() {
                run.halted = true;
                break;
            }
            self.state.debug.icount_write_suppressed = false;
            self.state.time = bus.time();
            let mut lines_unchanged = false;
            if self.irq_cache_leaf
                && let Some(irq_gen) = bus.irq_generation()
                && self.last_irq_gen == Some(irq_gen)
                && let Some(lines) = self.last_irq_lines
                && self.state.mip_hw == lines.mip_bits()
                && self.state.hgeip == lines.hgeip
            {
                lines_unchanged = true;
            }
            if !lines_unchanged {
                let lines = bus.irq_lines(self.state.hartid);
                self.state.sync_irq_lines(lines);
                if self.irq_cache_leaf {
                    self.last_irq_lines = Some(lines);
                    self.last_irq_gen = bus.irq_generation();
                }
                self.pending_cache_valid = false;
            }
            let pending_code = if self.can_cache_pending && self.pending_cache_valid {
                self.cached_pending
            } else {
                let pending = if self.state.mie == 0 && !self.has_h {
                    None
                } else {
                    self.state.pending_interrupt()
                };
                if self.can_cache_pending {
                    self.cached_pending = pending;
                    self.pending_cache_valid = true;
                }
                pending
            };
            if pending_code.is_some() {
                self.pending_cache_valid = false;
                match self.step_inner(bus, None) {
                    StepOutcome::Retired => {}
                    StepOutcome::Trapped => {
                        run.traps += 1;
                        break;
                    }
                    StepOutcome::Halted => {
                        run.halted = true;
                        break;
                    }
                }
                if bus.block_stop_pending() {
                    break;
                }
                continue;
            }
            let pc = self.state.pc;
            let hit = self.lookup_cached(pc, bus);
            let outcome = match hit {
                Some(CachedHit::Full {
                    ins,
                    required,
                    changes_fetch,
                }) => self.fast_step_hit(&ins, required, changes_fetch, pc, bus),
                Some(CachedHit::Lowered {
                    low,
                    changes_fetch,
                    raw,
                }) => self.fast_step_lowered(&low, changes_fetch, raw, pc, bus),
                None => {
                    self.boundary_done = true;
                    self.step_inner(bus, None)
                }
            };
            match outcome {
                StepOutcome::Retired => {
                    if bus.block_stop_pending() || self.wfi_loop_hit {
                        break;
                    }
                }
                StepOutcome::Trapped => {
                    run.traps += 1;
                    break;
                }
                StepOutcome::Halted => {
                    run.halted = true;
                    break;
                }
            }
        }
        self.block_fill = false;
        run
    }

    fn run_block_canonical(&mut self, bus: &mut impl Bus, max_steps: u64) -> BlockRun {
        let mut run = BlockRun::default();
        while run.steps < max_steps {
            bus.tick_step();
            run.steps += 1;
            match self.step_inner(bus, None) {
                StepOutcome::Retired => {
                    if bus.block_stop_pending() || self.wfi_loop_hit {
                        break;
                    }
                }
                StepOutcome::Trapped => {
                    run.traps += 1;
                    break;
                }
                StepOutcome::Halted => {
                    run.halted = true;
                    break;
                }
            }
        }
        run
    }

    #[inline]
    fn lookup_cached(&mut self, pc: u64, bus: &impl Bus) -> Option<CachedHit> {
        let slot = BlockCache::slot(pc);
        let entry = self.block_cache.as_ref()?.entries[slot].as_ref()?;
        if entry.pc != pc
            || entry.mode != self.state.mode
            || entry.virt != self.state.virtual_enabled
            || entry.fetch_epoch != self.fetch_epoch
            || entry.tlb_epoch != bus.tlb_epoch()
            || entry.code_epoch != bus.code_epoch()
        {
            return None;
        }
        if self.native_dbt {
            if let Some(low) = entry.lowered {
                return Some(CachedHit::Lowered {
                    low,
                    changes_fetch: entry.changes_fetch,
                    raw: entry.ins.raw,
                });
            }
            let (ins, required, changes_fetch, raw, checked) = (
                entry.ins.clone(),
                entry.required,
                entry.changes_fetch,
                entry.ins.raw,
                entry.lowering_checked,
            );
            if !checked {
                // Lower lazily on the first hit: straight-line boot code executes most cached
                // instructions once, so lowering at fill would be pure overhead.
                let low = lower_insn(&ins);
                if let Some(cache) = self.block_cache.as_mut()
                    && let Some(slot_entry) = cache.entries[slot].as_mut()
                {
                    slot_entry.lowered = low;
                    slot_entry.lowering_checked = true;
                }
                if let Some(low) = low {
                    return Some(CachedHit::Lowered {
                        low,
                        changes_fetch,
                        raw,
                    });
                }
            }
            return Some(CachedHit::Full {
                ins,
                required,
                changes_fetch,
            });
        }
        Some(CachedHit::Full {
            ins: entry.ins.clone(),
            required: entry.required,
            changes_fetch: entry.changes_fetch,
        })
    }

    /// Update the derived tight `wfi; j wfi` idle detector after a cached retire. Mirrors
    /// the canonical post-execute update in `step_inner` without mutating architectural state.
    fn track_idle_retire(&mut self, jal_zero: bool, pc: u64, next: u64) {
        if !self.idle_detect {
            return;
        }
        if self.wfi_this_step {
            self.wfi_this_step = false;
            self.wfi_last_pc = Some(pc);
            if self.wfi_loop == Some((pc, next)) {
                self.wfi_loop_hit = true;
            }
        } else if self.wfi_last_pc.is_some() && jal_zero && self.wfi_last_pc == Some(next) {
            self.wfi_loop = Some((next, pc));
        } else if self.wfi_last_pc.is_some() || self.wfi_loop.is_some() {
            self.wfi_last_pc = None;
            self.wfi_loop = None;
        }
    }

    fn fast_step_lowered(
        &mut self,
        low: &LoweredInsn,
        changes_fetch: bool,
        raw: RawInsn,
        pc: u64,
        bus: &mut impl Bus,
    ) -> StepOutcome {
        let mut obs = Observation::inactive();
        self.state.bins = u64::from(raw.bits);
        self.state.guest_phys_fault_addr = 0;
        self.state.two_stage_lookup = self.state.virtual_enabled;
        self.state.two_stage_indirect_lookup = false;
        let stepping = self.state.dcsr_step();
        let next = pc.wrapping_add(u64::from(raw.len));
        match self.execute_lowered(low, pc, next, bus, &mut obs) {
            Exec::Next(next) => {
                self.state.pc = next;
                self.state.tick(true);
                if changes_fetch {
                    self.bump_fetch_epoch();
                }
                let jal_zero = matches!(low, LoweredInsn::Jal { rd, .. } if *rd == Reg::ZERO);
                self.track_idle_retire(jal_zero, pc, next);
                if stepping {
                    self.state.enter_debug_step(next);
                }
                StepOutcome::Retired
            }
            Exec::Trap(trap) => self.take_trap(trap, Some(raw), &mut obs),
        }
    }

    fn fast_step_hit(
        &mut self,
        ins: &Instruction,
        required: Extension,
        changes_fetch: bool,
        pc: u64,
        bus: &mut impl Bus,
    ) -> StepOutcome {
        if (matches!(required, Extension::F | Extension::D | Extension::V)
            && !self.state.fp_enabled())
            || (matches!(required, Extension::Zve64x | Extension::V)
                && !self.state.vector_enabled())
        {
            self.boundary_done = true;
            return self.step_inner(bus, None);
        }
        let mut obs = Observation::inactive();
        self.state.bins = u64::from(ins.raw.bits);
        // A successful canonical fetch resets these fault-reporting fields; keep the cached
        // path state-identical.
        self.state.guest_phys_fault_addr = 0;
        self.state.two_stage_lookup = self.state.virtual_enabled;
        self.state.two_stage_indirect_lookup = false;
        let stepping = self.state.dcsr_step();
        let raw = ins.raw;
        match self.execute(ins, pc, bus, &mut obs) {
            Exec::Next(next) => {
                self.state.pc = next;
                self.state.tick(true);
                if changes_fetch {
                    self.bump_fetch_epoch();
                }
                if instruction_resets_irq_state(ins) {
                    self.pending_cache_valid = false;
                }
                let jal_zero =
                    matches!(ins.op, Op::Jal) && ins.rd.unwrap_or(Reg::ZERO) == Reg::ZERO;
                self.track_idle_retire(jal_zero, pc, next);
                if stepping {
                    self.state.enter_debug_step(next);
                }
                StepOutcome::Retired
            }
            Exec::Trap(trap) => self.take_trap(trap, Some(raw), &mut obs),
        }
    }

    fn step_inner(&mut self, bus: &mut impl Bus, sink: Option<&mut dyn EventSink>) -> StepOutcome {
        let skip_boundary = std::mem::take(&mut self.boundary_done);
        if !skip_boundary {
            if self.state.debug_mode() {
                return StepOutcome::Halted;
            }
            self.state.debug.icount_write_suppressed = false;
        }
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
        if !skip_boundary {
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
                self.pending_cache_valid = false;
                if self.idle_detect {
                    self.wfi_last_pc = None;
                    self.wfi_loop = None;
                }
                let source_mode = self.state.mode;
                let stepping = self.state.dcsr_step();
                if self.has_sdtrig {
                    self.state.trigger_icount_event(source_mode);
                }
                let target_mode = self.state.enter_interrupt(code);
                let handler_pc = self.state.pc;
                let mut trap_pc = pc;
                let mut trap_epc = pc;
                let mut trap_cause = (1u64 << 63) | code;
                let trap_tval = 0;
                if self.has_sdtrig
                    && self
                        .state
                        .trigger_trap(source_mode, target_mode, code, true)
                {
                    self.state
                        .enter_trap(TrapCause::Breakpoint.code(), 0, handler_pc);
                    trap_pc = handler_pc;
                    trap_epc = handler_pc;
                    trap_cause = TrapCause::Breakpoint.code();
                }
                let next_pc = self.state.pc;
                obs.trap(trap_pc, trap_cause, trap_tval, trap_epc, next_pc, None);
                self.state.tick(false);
                if stepping {
                    self.state.enter_debug_step(next_pc);
                }
                return StepOutcome::Trapped;
            }
        }
        // Icount `pending` fires just before the next instruction in an enabled mode.
        if self.has_sdtrig
            && let Some(tval) = self.state.trigger_pending_icount(pc)
        {
            return self.take_trap(Trap::new(TrapCause::Breakpoint, tval, pc), None, &mut obs);
        }
        // IALIGN is 16 with C and 32 without it. Fetch parcels are 16-bit; a 32-bit
        // instruction may straddle a page boundary when pc % 4 == 2 (QEMU does the same
        // two-parcel fetch), and a fault on the upper parcel reports that parcel's address.
        let c_enabled = self.has_c;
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
        let (bits, len, code_pages) = if c_enabled && (lo & 0x3) != 0x3 {
            (u32::from(lo), 2u8, [Some(lo_pa >> 12), None])
        } else {
            let hi_pc = pc.wrapping_add(2);
            // Same physical page for both parcels (pc offset leaves room for 2 more bytes):
            // translation and page permissions are already resolved, so the upper parcel
            // needs only the per-parcel PMP fetch check and one bus parcel fetch.
            let same_page = !self.state.virtual_enabled && (pc & 0xfff) <= 0xffc;
            let (hi, hi_pa) = if same_page {
                let hi_pa = lo_pa.wrapping_add(2);
                if !self.fetch_pmp_ok(hi_pa, bus) {
                    return self.take_trap(
                        Trap::new(TrapCause::InstructionAccess, hi_pc, pc),
                        None,
                        &mut obs,
                    );
                }
                match bus.fetch_half(hi_pa) {
                    Ok(v) => (v, hi_pa),
                    Err(_) => {
                        return self.take_trap(
                            Trap::new(TrapCause::InstructionAccess, hi_pc, pc),
                            None,
                            &mut obs,
                        );
                    }
                }
            } else {
                match self.fetch_parcel(bus, hi_pc, pc) {
                    Ok(v) => v,
                    Err(trap) => return self.take_trap(trap, None, &mut obs),
                }
            };
            (
                u32::from(lo) | (u32::from(hi) << 16),
                4u8,
                [Some(lo_pa >> 12), Some(hi_pa >> 12)],
            )
        };
        // QEMU saves the raw instruction bits in env::bins at insn_start for htinst/mtinst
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
        let raw = RawInsn { bits, len };
        if self.has_sdtrig
            && let Some(tval) = self.state.trigger_exec(pc, bits, len)
        {
            return self.take_trap(
                Trap::new(TrapCause::Breakpoint, tval, pc),
                Some(raw),
                &mut obs,
            );
        }
        let ins = match self.decode_cached(bits, len) {
            Ok(ins) => ins,
            Err(()) => {
                return self.take_trap(
                    Trap::new(TrapCause::IllegalInstruction, u64::from(bits), pc),
                    Some(raw),
                    &mut obs,
                );
            }
        };
        let required = Profile::required_extension(ins.op);
        if !self.profile.allows_required(&ins, required) {
            return self.take_trap(
                Trap::new(TrapCause::IllegalInstruction, u64::from(bits), pc),
                Some(raw),
                &mut obs,
            );
        }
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
        // Sdext: EBREAK in a mode whose dcsr.ebreakX bit is set enters Debug Mode directly
        // (cause 1 beats step cause 4). Debug Mode itself is halted and never executes here.
        if ins.op == Op::Ebreak
            && self.has_sdext
            && self.state.debug_ebreak_enabled(self.state.mode)
        {
            self.state.enter_debug_ebreak(pc, ins.raw.len);
            self.bump_fetch_epoch();
            return StepOutcome::Halted;
        }
        if self.block_fill && self.block_cache.is_some() {
            for page in code_pages.into_iter().flatten() {
                self.watch_code_page_once(bus, page);
            }
            let entry = CachedInsn {
                pc,
                ins: ins.clone(),
                required,
                lowered: None,
                lowering_checked: false,
                mode: self.state.mode,
                virt: self.state.virtual_enabled,
                fetch_epoch: self.fetch_epoch,
                tlb_epoch: bus.tlb_epoch(),
                code_epoch: bus.code_epoch(),
                changes_fetch: instruction_changes_fetch_state(&ins),
            };
            if let Some(cache) = self.block_cache.as_mut() {
                cache.entries[BlockCache::slot(pc)] = Some(entry);
            }
        }
        let stepping = self.state.dcsr_step();
        let source_mode = self.state.mode;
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
                if self.has_sdtrig {
                    self.state.trigger_icount_event(source_mode);
                }
                self.bump_for_insn(&ins);
                if instruction_resets_irq_state(&ins) {
                    self.pending_cache_valid = false;
                }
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
                if stepping {
                    self.state.enter_debug_step(next);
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
        let mode = self.state.mode;
        // QEMU tlb_fill clears guest_phys_fault_addr on entry; a successful translation
        // followed by a bus fetch failure reports two_stage from the mmu index and no
        // indirect guest-physical address.
        self.state.guest_phys_fault_addr = 0;
        self.state.two_stage_lookup = virt;
        self.state.two_stage_indirect_lookup = false;
        let va_page = addr & !0xfff;
        let fetch_slot = ((va_page >> 12) as usize) & 7;
        if self.block_fill
            && !virt
            && let Some(page) = self.fetch_pages[fetch_slot]
            && page.va_page == va_page
            && page.mode == mode
            && page.virt == virt
            && page.fetch_epoch == self.fetch_epoch
            && page.tlb_epoch == bus.tlb_epoch()
        {
            let pa = page.pa_page | (addr & 0xfff);
            if !page.pmp_ok && !self.state.pmp.check(pa, 2, PmpAccess::Fetch, mode) {
                return Err(Trap::new(TrapCause::InstructionAccess, addr, epc));
            }
            return match bus.fetch_half(pa) {
                Ok(v) => Ok((v, pa)),
                Err(_) => Err(Trap::new(TrapCause::InstructionAccess, addr, epc)),
            };
        }
        let ctx = self.state.translation_context(mode, virt);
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
        if self.block_fill && !virt {
            let pa_page = pa & !0xfff;
            self.fetch_pages[fetch_slot] = Some(FetchPage {
                va_page,
                pa_page,
                pmp_ok: self.state.pmp.check(pa_page, 4096, PmpAccess::Fetch, mode),
                mode,
                virt,
                fetch_epoch: self.fetch_epoch,
                tlb_epoch: bus.tlb_epoch(),
            });
        }
        match bus.fetch_half(pa) {
            Ok(v) => Ok((v, pa)),
            Err(_) => Err(Trap::new(TrapCause::InstructionAccess, addr, epc)),
        }
    }

    #[inline]
    fn fetch_pmp_ok(&self, pa: u64, bus: &impl Bus) -> bool {
        if self.block_fill && !self.state.virtual_enabled {
            let pa_page = pa & !0xfff;
            let epoch = bus.tlb_epoch();
            if self.fetch_pages.iter().flatten().any(|page| {
                page.pa_page == pa_page
                    && page.pmp_ok
                    && page.mode == self.state.mode
                    && page.virt == self.state.virtual_enabled
                    && page.fetch_epoch == self.fetch_epoch
                    && page.tlb_epoch == epoch
            }) {
                return true;
            }
        }
        self.state
            .pmp
            .check(pa, 2, PmpAccess::Fetch, self.state.mode)
    }

    fn take_trap(
        &mut self,
        trap: Trap,
        insn: Option<RawInsn>,
        obs: &mut Observation<'_>,
    ) -> StepOutcome {
        self.pending_cache_valid = false;
        if self.idle_detect {
            self.wfi_last_pc = None;
            self.wfi_loop = None;
            self.wfi_this_step = false;
            self.wfi_loop_hit = false;
        }
        // Synchronous delegation: a trap from below M goes to S when medeleg[cause] is
        // set (or stays in VS when hedeleg delegates a guest trap); M never delegates.
        // Asynchronous delivery goes through `enter_interrupt`, following mideleg/hideleg.
        let source_mode = self.state.mode;
        if self.has_sdtrig {
            self.state.trigger_icount_event(source_mode);
        }
        // Mode/virtualization changes are validated per cached block entry, so trap entry
        // does not globally invalidate translated/decoded instructions.
        let cause = trap.cause.code();
        let target_mode = self.state.enter_trap(cause, trap.tval, trap.epc);
        let handler_pc = self.state.pc;
        let mut trap_pc = trap.epc;
        let mut trap_epc = trap.epc;
        let mut trap_cause = cause;
        let mut trap_tval = trap.tval;
        if self.has_sdtrig
            && self
                .state
                .trigger_trap(source_mode, target_mode, cause, false)
        {
            self.state
                .enter_trap(TrapCause::Breakpoint.code(), 0, handler_pc);
            trap_pc = handler_pc;
            trap_epc = handler_pc;
            trap_cause = TrapCause::Breakpoint.code();
            trap_tval = 0;
        }
        let next_pc = self.state.pc;
        obs.trap(trap_pc, trap_cause, trap_tval, trap_epc, next_pc, insn);
        self.state.tick(false);
        if self.state.dcsr_step() {
            self.state.enter_debug_step(next_pc);
        }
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
        watched: Vec<u64>,
        code_epoch: u64,
    }

    impl RamBus {
        fn new() -> Self {
            Self {
                mem: vec![0u8; 0x4000],
                writes: Vec::new(),
                watched: Vec::new(),
                code_epoch: 0,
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
            let first = addr >> 12;
            let last = addr.saturating_add(u64::from(width) - 1) >> 12;
            if self
                .watched
                .iter()
                .any(|page| *page >= first && *page <= last)
            {
                self.code_epoch = self.code_epoch.wrapping_add(1);
            }
            Ok(())
        }
        fn memory_attrs(&self, _addr: u64) -> MemoryAttrs {
            MemoryAttrs::ram()
        }
        fn irq_lines(&self, _hart: u32) -> crate::bus::IrqLines {
            crate::bus::IrqLines::default()
        }
        fn watch_code_page(&mut self, page: u64) {
            if let Err(index) = self.watched.binary_search(&page) {
                self.watched.insert(index, page);
            }
        }
        fn code_epoch(&self) -> u64 {
            self.code_epoch
        }
        fn caches_instructions(&self) -> bool {
            true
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

    // ---- ADR 0049 CMO (Zicbom/Zicboz/Zicbop) guest execution and envcfg gating ------

    const CBO_INVAL: u32 = 0x0005_200f;
    const CBO_CLEAN: u32 = 0x0015_200f;
    const CBO_FLUSH: u32 = 0x0025_200f;
    const CBO_ZERO: u32 = 0x0045_200f;
    const CBO_CBIE: u64 = 0x30;
    const CBO_CBCFE: u64 = 1 << 6;
    const CBO_CBZE: u64 = 1 << 7;

    fn cmo_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop()
    }

    #[test]
    fn cmo_profile_executes_cache_management_and_prefetch() {
        let reg = |i: u8| isa::Reg::new(i).unwrap();
        let mut bus = RamBus::new();
        let mut h = Hart::new(RAM_BASE, cmo_profile());
        let addr = RAM_BASE + 0x2000;
        for o in 0..128u64 {
            bus.put(addr + o, 1, 0xa5);
        }
        // cbo.zero aligns rs1 down to the 64-byte block and writes eight 8-byte zeros.
        h.state.write_x(reg(10), addr + 13);
        assert_eq!(step_word(&mut h, &mut bus, CBO_ZERO), StepOutcome::Retired);
        for o in 0..64u64 {
            assert_eq!(bus.mem[(addr - RAM_BASE + o) as usize], 0, "zero byte {o}");
        }
        for o in 64..128u64 {
            assert_eq!(bus.mem[(addr - RAM_BASE + o) as usize], 0xa5, "tail {o}");
        }
        assert_eq!(bus.writes.len(), 8);
        assert!(
            bus.writes
                .iter()
                .all(|&(a, w, v)| w == 8 && v == 0 && (a < addr + 64))
        );
        bus.writes.clear();
        // clean/flush/inval retire without data writes (coherent memory model).
        for word in [CBO_CLEAN, CBO_FLUSH, CBO_INVAL] {
            assert_eq!(
                step_word(&mut h, &mut bus, word),
                StepOutcome::Retired,
                "{word:#x}"
            );
        }
        assert!(bus.writes.is_empty());
        // Zicbop prefetch hints are NOPs in the cmo profile and in the frozen base profile.
        for word in [0x0005_6013u32, 0x0215_6013, 0x0435_6013, 0xfe05_6013] {
            assert_eq!(
                step_word(&mut h, &mut bus, word),
                StepOutcome::Retired,
                "{word:#x}"
            );
            let mut base_bus = RamBus::new();
            let mut base = Hart::new(RAM_BASE, Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs());
            assert_eq!(
                step_word(&mut base, &mut base_bus, word),
                StepOutcome::Retired,
                "{word:#x} base"
            );
            assert!(base_bus.writes.is_empty());
        }
        // cbo.zero on an unmapped block reports a store access fault at the aligned base.
        h.state.write_x(reg(10), 0x9000_0013);
        assert_eq!(step_word(&mut h, &mut bus, CBO_ZERO), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 7);
        assert_eq!(h.state().csr_read(isa::csr::MTVAL).unwrap(), 0x9000_0000);
    }

    fn cmo_attempt(
        profile: Profile,
        mode: isa::Privilege,
        virt: bool,
        menvcfg: u64,
        henvcfg: u64,
        senvcfg: u64,
        word: u32,
    ) -> (StepOutcome, isa::Privilege, u64, Option<u64>) {
        let mut bus = RamBus::new();
        let mut h = Hart::new(RAM_BASE, profile);
        let reg10 = isa::Reg::new(10).unwrap();
        h.state.write_x(reg10, RAM_BASE + 0x2000);
        if mode != isa::Privilege::Machine {
            h.state.pmp.addr_write(0, (1u64 << 54) - 1);
            h.state.pmp.cfg_write(0, 0x1f);
        }
        h.state.mode = mode;
        h.state.virtual_enabled = virt;
        h.state.menvcfg = menvcfg;
        h.state.henvcfg = henvcfg;
        h.state.senvcfg = senvcfg;
        let outcome = step_word(&mut h, &mut bus, word);
        let (cause, scause) = match h.state().mode() {
            isa::Privilege::Machine => (h.state().csr_read(isa::csr::MCAUSE).unwrap(), None),
            isa::Privilege::Supervisor => (0, Some(h.state().csr_read(isa::csr::SCAUSE).unwrap())),
            isa::Privilege::User => (0, None),
        };
        (outcome, h.state().mode(), cause, scause)
    }

    #[test]
    fn cmo_envcfg_gating_across_privilege_and_guest_modes() {
        let cmo = cmo_profile();
        let base = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        // Base profile: cbo.* is an illegal instruction even in M mode.
        let mut bus = RamBus::new();
        let mut h = Hart::new(RAM_BASE, base);
        assert_eq!(step_word(&mut h, &mut bus, CBO_ZERO), StepOutcome::Trapped);
        assert_eq!(h.state().csr_read(isa::csr::MCAUSE).unwrap(), 2);

        // M mode ignores envcfg enables.
        for word in [CBO_INVAL, CBO_CLEAN, CBO_FLUSH, CBO_ZERO] {
            let (out, _, _, _) = cmo_attempt(cmo, isa::Privilege::Machine, false, 0, 0, 0, word);
            assert_eq!(out, StepOutcome::Retired, "{word:#x} M");
        }
        // S mode V=0: menvcfg field gates each group (CBIE any nonzero, CBCFE/CBZE bits).
        for (word, mask) in [
            (CBO_INVAL, CBO_CBIE),
            (CBO_CLEAN, CBO_CBCFE),
            (CBO_FLUSH, CBO_CBCFE),
            (CBO_ZERO, CBO_CBZE),
        ] {
            for enabled in [0u64, mask] {
                let (out, _, cause, _) =
                    cmo_attempt(cmo, isa::Privilege::Supervisor, false, enabled, 0, 0, word);
                if enabled == 0 {
                    assert_eq!(out, StepOutcome::Trapped, "{word:#x} S off");
                    assert_eq!(cause, 2, "{word:#x} S off cause");
                } else {
                    assert_eq!(out, StepOutcome::Retired, "{word:#x} S on");
                }
            }
            // Unrelated groups stay illegal.
            let other = if mask == CBO_CBZE {
                CBO_CBCFE
            } else {
                CBO_CBZE
            };
            let (out, _, cause, _) =
                cmo_attempt(cmo, isa::Privilege::Supervisor, false, other, 0, 0, word);
            assert_eq!(out, StepOutcome::Trapped, "{word:#x} S wrong bit");
            assert_eq!(cause, 2, "{word:#x} S wrong bit cause");
        }
        // CBIE is a 2-bit field: values 1 (flush) and 3 (inval) both enable.
        for cbie in [0x10u64, CBO_CBIE] {
            let (out, _, _, _) = cmo_attempt(
                cmo,
                isa::Privilege::Supervisor,
                false,
                cbie,
                0,
                0,
                CBO_INVAL,
            );
            assert_eq!(out, StepOutcome::Retired, "cbie {cbie:#x}");
        }
        // U mode V=0: menvcfg and senvcfg both need the enable; illegal traps delegate.
        for (word, mask) in [(CBO_ZERO, CBO_CBZE), (CBO_INVAL, CBO_CBIE)] {
            let (out, _, cause, _) =
                cmo_attempt(cmo, isa::Privilege::User, false, mask, 0, 0, word);
            assert_eq!(out, StepOutcome::Trapped, "{word:#x} U senvcfg off");
            assert_eq!(cause, 2);
            let (out, _, _, _) = cmo_attempt(cmo, isa::Privilege::User, false, mask, 0, mask, word);
            assert_eq!(out, StepOutcome::Retired, "{word:#x} U on");
        }
        // Delegated illegal instruction from U reaches S with stval = raw bits.
        let mut bus = RamBus::new();
        let mut h = Hart::new(RAM_BASE, cmo);
        h.state.pmp.addr_write(0, (1u64 << 54) - 1);
        h.state.pmp.cfg_write(0, 0x1f);
        h.state.csr_write(isa::csr::MEDELEG, 1 << 2).unwrap();
        h.state.mode = isa::Privilege::User;
        assert_eq!(step_word(&mut h, &mut bus, CBO_ZERO), StepOutcome::Trapped);
        assert_eq!(h.state().mode(), isa::Privilege::Supervisor);
        assert_eq!(h.state().csr_read(isa::csr::SCAUSE).unwrap(), 2);
        assert_eq!(
            h.state().csr_read(isa::csr::STVAL).unwrap(),
            u64::from(CBO_ZERO)
        );

        // VS/VU: menvcfg first (illegal when off), then henvcfg/senvcfg raise virtual
        // instruction faults (cause 22), matching QEMU check_zicbo_envcfg.
        let cmo_h = Profile::from_bits(cmo.bits() | (1u64 << Extension::H as u32)).unwrap();
        let (out, _, cause, _) = cmo_attempt(
            cmo_h,
            isa::Privilege::Supervisor,
            true,
            0,
            CBO_CBZE,
            0,
            CBO_ZERO,
        );
        assert_eq!(out, StepOutcome::Trapped);
        assert_eq!(cause, 2, "VS menvcfg off is illegal");
        let (out, _, cause, _) = cmo_attempt(
            cmo_h,
            isa::Privilege::Supervisor,
            true,
            CBO_CBZE,
            0,
            0,
            CBO_ZERO,
        );
        assert_eq!(out, StepOutcome::Trapped);
        assert_eq!(cause, 22, "VS henvcfg off is virtual");
        let (out, _, _, _) = cmo_attempt(
            cmo_h,
            isa::Privilege::Supervisor,
            true,
            CBO_CBZE,
            CBO_CBZE,
            0,
            CBO_ZERO,
        );
        assert_eq!(out, StepOutcome::Retired, "VS enabled cbo.zero");
        let (out, _, cause, _) = cmo_attempt(
            cmo_h,
            isa::Privilege::User,
            true,
            CBO_CBZE,
            CBO_CBZE,
            0,
            CBO_ZERO,
        );
        assert_eq!(out, StepOutcome::Trapped);
        assert_eq!(cause, 22, "VU senvcfg off is virtual");
        let (out, _, _, _) = cmo_attempt(
            cmo_h,
            isa::Privilege::User,
            true,
            CBO_CBZE,
            CBO_CBZE,
            CBO_CBZE,
            CBO_ZERO,
        );
        assert_eq!(out, StepOutcome::Retired, "VU enabled cbo.zero");
    }

    #[test]
    fn block_engine_self_modifying_code_and_traps_match_canonical() {
        // 0x00: addi a2,x0,1       (cached and executed once)
        // 0x04: auipc t0,0         (t0 = 0x80000004)
        // 0x08: addi t0,t0,-4      (t0 = 0x80000000)
        // 0x0c: lui  a1,0x00700
        // 0x10: addi a1,a1,0x613   (a1 = 0x00700613 = addi a2,x0,7)
        // 0x14: sw   a1,0(t0)      (overwrite 0x00 while its page is code-watched)
        // 0x18: jalr x0,0(t0)      (jump back to 0x00; must execute the new word)
        let words = [
            0x0010_0613u32,
            0x0000_0297,
            0xffc2_8293,
            0x0070_05b7,
            0x6135_8593,
            0x00b2_a023,
            0x0002_8067,
        ];
        let init = |bus: &mut RamBus| {
            for (index, word) in words.iter().enumerate() {
                bus.put(RAM_BASE + (index * 4) as u64, 4, u64::from(*word));
            }
        };
        let mut canonical_bus = RamBus::new();
        init(&mut canonical_bus);
        let mut canonical = Hart::new(RAM_BASE, profile());
        for _ in 0..8 {
            assert_eq!(canonical.step(&mut canonical_bus), StepOutcome::Retired);
        }
        let mut block_bus = RamBus::new();
        init(&mut block_bus);
        let mut block = Hart::new(RAM_BASE, profile());
        let run = block.run_block(&mut block_bus, 8);
        assert_eq!(run.steps, 8);
        assert_eq!(run.traps, 0);
        assert!(!run.halted);
        let a2 = isa::Reg::new(12).unwrap();
        assert_eq!(
            block.state.read_x(a2),
            7,
            "self-modified instruction must be re-fetched"
        );
        assert_eq!(block.state.read_x(a2), canonical.state.read_x(a2));
        assert_eq!(block.state.pc, canonical.state.pc);
        assert!(block_bus.code_epoch > 0, "store must bump the code epoch");
        assert!(
            block_bus.watched.contains(&(RAM_BASE >> 12)),
            "cached code page must be watched"
        );

        // Same guest with the gated native lowered leaf enabled must match the canonical
        // engine and re-fetch the self-modified instruction through its store path.
        let mut native_bus = RamBus::new();
        init(&mut native_bus);
        let mut native = Hart::new(RAM_BASE, profile());
        native.set_native_dbt(true);
        let run = native.run_block(&mut native_bus, 8);
        assert_eq!(run.steps, 8);
        assert_eq!(run.traps, 0);
        assert!(!run.halted);
        assert_eq!(native.state.read_x(a2), 7);
        assert_eq!(native.state.pc, canonical.state.pc);

        // Trap path parity: ECALL at entry ends the block with one trapped step.
        let mut trap_bus = RamBus::new();
        trap_bus.put(RAM_BASE, 4, 0x0000_0073);
        let mut trap_block = Hart::new(RAM_BASE, profile());
        let run = trap_block.run_block(&mut trap_bus, 4);
        assert_eq!(run.steps, 1);
        assert_eq!(run.traps, 1);
        assert!(!run.halted);
        let mut trap_canonical_bus = RamBus::new();
        trap_canonical_bus.put(RAM_BASE, 4, 0x0000_0073);
        let mut trap_canonical = Hart::new(RAM_BASE, profile());
        assert_eq!(
            trap_canonical.step(&mut trap_canonical_bus),
            StepOutcome::Trapped
        );
        assert_eq!(trap_block.state.pc, trap_canonical.state.pc);

        // Odd pc with C enabled is an instruction-misaligned trap in both engines.
        let mut misaligned_bus = RamBus::new();
        let mut misaligned = Hart::new(RAM_BASE + 1, profile());
        let run = misaligned.run_block(&mut misaligned_bus, 4);
        assert_eq!(run.steps, 1);
        assert_eq!(run.traps, 1);
        let mut misaligned_canonical_bus = RamBus::new();
        let mut misaligned_canonical = Hart::new(RAM_BASE + 1, profile());
        assert_eq!(
            misaligned_canonical.step(&mut misaligned_canonical_bus),
            StepOutcome::Trapped
        );
        assert_eq!(misaligned.state.pc, misaligned_canonical.state.pc);
    }
}
