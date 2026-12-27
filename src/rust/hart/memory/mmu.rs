// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Sv39/Sv48/Sv57 page-table walk with A/D updates and PMP checks.
//!
//! First-stage paging covers Sv39/Sv48/Sv57 (3/4/5 levels). The frozen base QEMU oracle has
//! `svadu=false` and no `svade` extension, so QEMU's effective `ADUE` is true: hardware A/D
//! updates write the PTE back (with a PMP S-mode store check), and invalid/misaligned/
//! forbidden PTEs raise page faults. PMP/PMA failures during a walk or on the final
//! physical access become access faults; translation failures become page faults, matching
//! QEMU's `raise_mmu_exception` mapping. The effective privilege (MPRV) and SUM/MXR are
//! applied here; paging is active only for S/U effective modes and a non-Bare `satp` mode.
//! Page-table walks themselves run as S-mode physical accesses. The `svadu` profile enables
//! Svadu (ADR 0017): `menvcfg.ADUE` then gates the hardware update and a missing A (or D on
//! a store) raises a page fault without writing the PTE back.
//!
//! H (ADR 0020): a `TranslationStage::TwoStage` context runs VS-stage (Sv39/Sv48/Sv57)
//! followed by G-stage (Sv39x4/Sv48x4/Sv57x4: 11-bit root index, 41/50/59-bit non-negative
//! GPAs). A VS leaf yields a GPA that G-stage maps to a physical address, and the final
//! access is PMP-checked in the original effective mode. VS-stage PTE accesses (and VS A/D
//! write-backs) are themselves G-stage translated, so a G-stage failure during an indirect
//! PTE access reports a guest-page fault against the VS PTE's GPA. All rules mirror QEMU
//! 11.1.3 `get_physical_address`/`riscv_cpu_tlb_fill`; the full fault detail (kind,
//! two-stage/indirect flags, guest-physical fault address) is carried by [`MmuFault`] and
//! collapsed by [`coarse`] for callers that only need page-vs-access.

use ir::event::AccessKind;
use isa::{Extension, Privilege};

use crate::bus::Bus;
use crate::csr::{
    HENVCFG_ADUE, MENVCFG_ADUE, MENVCFG_PBMTE, MSTATUS_MPRV, MSTATUS_MXR, MSTATUS_SUM,
};
use crate::hooks::{TranslationContext, TranslationStage};
use crate::pmp::{Pmp, PmpAccess};
use crate::state::State;
use crate::tlb::{Tlb, TlbStage};

pub const PGSHIFT: u64 = 12;
const PTE_SIZE: u64 = 8;

const PTE_V: u64 = 1 << 0;
const PTE_R: u64 = 1 << 1;
const PTE_W: u64 = 1 << 2;
const PTE_X: u64 = 1 << 3;
const PTE_U: u64 = 1 << 4;
const PTE_A: u64 = 1 << 6;
const PTE_D: u64 = 1 << 7;
/// Sv39/Sv48/Sv57 without Svnapot/Svrs/Svrsw60t59b: bits 60..54 are reserved. PBMT
/// (bits 62:61) and N (bit 63) are checked separately so Svpbmt leaves may set PBMT.
const PTE_RESERVED: u64 = 0x1fc0_0000_0000_0000;
const PTE_PBMT: u64 = 0x6000_0000_0000_0000;
const PTE_N: u64 = 0x8000_0000_0000_0000;
/// PPN is bits 53..10 (44 bits on RV64 Sv39/Sv48).
const PTE_PPN_MASK: u64 = (1u64 << 44) - 1;

/// Translation failure class; callers map to architectural access vs page faults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmuError {
    /// Invalid PTE, non-canonical VA, permission/SUM/MXR failure, misaligned superpage.
    PageFault,
    /// PMP/PMA or bus failure on a PTE access or final physical access.
    AccessFault,
}

/// Full architectural fault class for the H-aware path (QEMU `raise_mmu_exception`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MmuFaultKind {
    Page,
    GuestPage,
    Access,
}

/// Detailed translation fault: maps directly onto the trap cause, `two_stage_lookup` /
/// `two_stage_indirect_lookup` latches and `guest_phys_fault_addr` (written to htval/mtval2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MmuFault {
    pub(crate) kind: MmuFaultKind,
    /// QEMU `mmuidx_2stage(mmu_idx)`: the access used a two-stage context.
    pub(crate) two_stage: bool,
    /// G-stage failure while translating a VS-stage PTE (guest-physical htval is `guest_phys`).
    pub(crate) indirect: bool,
    /// Guest-physical fault address already shifted right by 2, as htval expects (0 when
    /// the fault has no guest-physical address, e.g. PMP denials or direct VS faults).
    pub(crate) guest_phys: u64,
}

impl MmuFault {
    const fn new(kind: MmuFaultKind, two_stage: bool, indirect: bool, guest_phys: u64) -> Self {
        Self {
            kind,
            two_stage,
            indirect,
            guest_phys,
        }
    }
}

/// Failure inside one walk or resolve step before it is mapped to [`MmuFault`].
///
/// * `Translate`: invalid PTE/VA/permission/AD failure (page fault class).
/// * `Pmp` / `Pma`: implicit PTE access denied by PMP / failed at the bus (access fault).
/// * `GStage { pte_gpa }`: a VS-stage PTE access failed at G-stage (indirect guest fault).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageFail {
    Translate,
    Pmp,
    Pma,
    GStage { pte_gpa: u64 },
}

/// Single-stage (host) or identity failure mapping.
fn single_fault(fail: StageFail) -> MmuFault {
    match fail {
        StageFail::Translate => MmuFault::new(MmuFaultKind::Page, false, false, 0),
        StageFail::Pmp | StageFail::Pma | StageFail::GStage { .. } => {
            MmuFault::new(MmuFaultKind::Access, false, false, 0)
        }
    }
}

/// VS-stage failure mapping in a two-stage context.
fn vs_fault(fail: StageFail) -> MmuFault {
    match fail {
        StageFail::Translate => MmuFault::new(MmuFaultKind::Page, true, false, 0),
        StageFail::Pmp | StageFail::Pma => MmuFault::new(MmuFaultKind::Access, true, false, 0),
        StageFail::GStage { pte_gpa } => {
            MmuFault::new(MmuFaultKind::GuestPage, true, true, pte_gpa >> 2)
        }
    }
}

/// Active translation mode from satp.MODE. Bare, Sv39, Sv48 and Sv57 are accepted; other
/// values are rejected by satp WARL and treated as a page fault defensively.
pub(crate) fn satp_mode(satp: u64) -> u64 {
    (satp >> 60) & 0xf
}

pub(crate) fn satp_ppn(satp: u64) -> u64 {
    satp & ((1u64 << 44) - 1)
}

pub(crate) fn satp_asid(satp: u64) -> u16 {
    ((satp >> 44) & 0xffff) as u16
}

/// hgatp.MODE / VMID / PPN (RV64 format: mode 63:60, vmid 57:44, ppn 43:0).
pub(crate) fn hgatp_mode(hgatp: u64) -> u64 {
    (hgatp >> 60) & 0xf
}

pub(crate) fn hgatp_vmid(hgatp: u64) -> u16 {
    ((hgatp >> 44) & 0x3fff) as u16
}

pub(crate) fn hgatp_ppn(hgatp: u64) -> u64 {
    hgatp & ((1u64 << 44) - 1)
}

/// True when a data access under `virt` needs translation rather than a bare identity
/// mapping: either the VS-stage root (`satp` while V=1, `vsatp` for background two-stage)
/// or `hgatp` enables paging.
pub(crate) fn paging_active(state: &State, virt: bool) -> bool {
    if virt {
        let root = if state.virtual_enabled {
            state.satp
        } else {
            state.vsatp
        };
        satp_mode(root) != 0 || hgatp_mode(state.hgatp) != 0
    } else {
        satp_mode(state.satp) != 0
    }
}

fn pmp_access(access: AccessKind) -> PmpAccess {
    match access {
        AccessKind::Fetch => PmpAccess::Fetch,
        AccessKind::Load => PmpAccess::Load,
        AccessKind::Store => PmpAccess::Store,
    }
}

fn pmp_check(pmp: &Pmp, addr: u64, size: u64, access: PmpAccess, mode: Privilege) -> bool {
    pmp.check(addr, size, access, mode)
}

/// The uncached reference walker: reads every PTE from memory on every call, so it is the
/// golden model the differential test compares `translate_cached` against. Execution never
/// calls it; the debugger goes through `translate_read_only`.
#[cfg(test)]
pub(crate) fn translate(
    state: &State,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
) -> Result<u64, MmuError> {
    translate_fault(state, va, size, access, ctx, bus).map_err(coarse)
}

/// Uncached reference walker with the full architectural fault detail (tests).
#[cfg(test)]
pub(crate) fn translate_fault(
    state: &State,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
) -> Result<u64, MmuFault> {
    let mut slot: Option<&mut Tlb> = None;
    translate_impl(state, &mut slot, va, size, access, ctx, bus, true)
}

/// Read-only translation for the debugger: same walk and permission/PMP/canonical checks as
/// the reference walker, but never writes A/D bits back into page tables (a debugger read
/// must not mutate guest memory). It deliberately bypasses the TLB: a cached leaf whose A/D
/// bits are still clear would let a later guest access skip the write-back the uncached path
/// performs.
pub(crate) fn translate_read_only(
    state: &State,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
) -> Result<u64, MmuError> {
    let mut slot: Option<&mut Tlb> = None;
    translate_impl(state, &mut slot, va, size, access, ctx, bus, false).map_err(coarse)
}

/// Translate through the per-hart TLB, reporting the precise H fault (guest-page fault,
/// indirect G-stage failure, guest-physical fault address) for trap/htval routing.
pub(crate) fn translate_cached_fault(
    state: &State,
    tlb: &mut Tlb,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
) -> Result<u64, MmuFault> {
    let mut slot = Some(tlb);
    translate_impl(state, &mut slot, va, size, access, ctx, bus, true)
}

/// Translate through the per-hart TLB. Architecturally identical to the uncached reference
/// walker: only the PTE reads are elided, and only while no watched page-table page has been
/// written since the leaf was cached. Both stages of a two-stage context are cached; see the
/// [`crate::tlb`] module for the tags and invalidation rules. Execution calls
/// [`translate_cached_fault`] directly (it needs the fault detail); tests use this coarse
/// wrapper.
#[cfg(test)]
pub(crate) fn translate_cached(
    state: &State,
    tlb: &mut Tlb,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
) -> Result<u64, MmuError> {
    translate_cached_fault(state, tlb, va, size, access, ctx, bus).map_err(coarse)
}

/// Collapse a detailed H-aware fault to the two architectural classes existing callers use.
fn coarse(fault: MmuFault) -> MmuError {
    match fault.kind {
        MmuFaultKind::Access => MmuError::AccessFault,
        MmuFaultKind::Page | MmuFaultKind::GuestPage => MmuError::PageFault,
    }
}

/// The leaf of one page-table walk or one stage's translation: everything needed to finish a
/// translation. Permissions and the A/D write-back are applied by [`check_and_resolve`] so
/// the cached and the uncached path share one implementation of the architectural rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Leaf {
    /// Raw leaf PTE value; refreshed after a hardware A/D write-back.
    pub(crate) pte: u64,
    /// Physical address of the leaf PTE, i.e. the A/D write-back target.
    pub(crate) pte_addr: u64,
    /// Guest physical address of the leaf PTE for a VS-stage leaf (equal to `pte_addr`
    /// for host and G-stage leaves). The VS A/D write-back is a guest-physical store that
    /// G-stage must permit.
    pub(crate) pte_gpa: u64,
    /// `level * 9` of the leaf: 0 for a 4 KiB page, 9/18/27 for a superpage.
    pub(crate) shift: u64,
}

/// Deepest walk (Sv57) bounds the PTE-address trail a cached leaf must watch.
const MAX_LEVELS: usize = 5;

/// A completed walk plus every PTE address it read, the leaf last.
pub(crate) struct Walk {
    pub(crate) leaf: Leaf,
    pub(crate) pte_addrs: [u64; MAX_LEVELS],
    pub(crate) len: usize,
}

/// Active-walk geometry. `widened` is 0 for a first-stage walk and 2 for G-stage
/// (Sv39x4/Sv48x4/Sv57x4), widening the first-level index by two bits and the address by
/// the same.
#[derive(Debug, Clone, Copy)]
struct Geometry {
    levels: u64,
    va_bits: u64,
    widened: u64,
}

fn geometry(mode: u64, widened: u64) -> Option<Geometry> {
    let levels = match mode {
        8 => 3,  // Sv39 / Sv39x4
        9 => 4,  // Sv48 / Sv48x4
        10 => 5, // Sv57 / Sv57x4
        _ => return None,
    };
    Some(Geometry {
        levels,
        va_bits: PGSHIFT + levels * 9 + widened,
        widened,
    })
}

/// First-stage (host or VS) geometry: 39/48/57-bit sign-extended VAs.
fn first_stage_geometry(mode: u64) -> Option<Geometry> {
    geometry(mode, 0)
}

/// G-stage geometry: 41/50/59-bit non-negative GPAs (`addr >> va_bits == 0`).
fn gstage_geometry(mode: u64) -> Option<Geometry> {
    geometry(mode, 2)
}

/// Canonical VA check: bits above va_bits-1 must all equal the sign bit.
fn canonical(va: u64, va_bits: u64) -> bool {
    let high = va >> va_bits;
    let sign = (va >> (va_bits - 1)) & 1;
    let expected_high = if sign == 1 {
        (1u64 << (64 - va_bits)) - 1
    } else {
        0
    };
    high == expected_high
}

/// What one walked PTE means before any privilege/permission/AD rule is applied.
enum PteStep {
    /// Non-leaf: the next table base address.
    Next(u64),
    /// Leaf PTE (caller applies the leaf rules).
    Leaf,
}

/// Shared PTE decode/validation for host, G-stage and VS walks (QEMU
/// `get_physical_address` loop body): reserved bits, V, non-leaf reserved D/A/U, and leaf
/// PPN alignment.
fn decode_pte(pte: u64, ptshift: u64, pbmt_allowed: bool) -> Result<PteStep, StageFail> {
    if pte & (PTE_RESERVED | PTE_N) != 0 || pte & PTE_V == 0 {
        return Err(StageFail::Translate);
    }
    let pbmt = pte & PTE_PBMT;
    // PBMT is reserved without Svpbmt/PBMTE; value 3 is reserved for future standard use.
    if (pbmt != 0 && !pbmt_allowed) || pbmt == PTE_PBMT {
        return Err(StageFail::Translate);
    }
    let rwx = pte & (PTE_R | PTE_W | PTE_X);
    if rwx == 0 {
        // Non-leaf PTE: D/A/U/PBMT are reserved here.
        if pte & (PTE_D | PTE_A | PTE_U | PTE_PBMT) != 0 {
            return Err(StageFail::Translate);
        }
        let ppn = (pte >> 10) & PTE_PPN_MASK;
        return Ok(PteStep::Next(ppn << PGSHIFT));
    }
    let ppn = (pte >> 10) & PTE_PPN_MASK;
    if ptshift > 0 && (ppn & ((1u64 << ptshift) - 1)) != 0 {
        return Err(StageFail::Translate); // misaligned superpage
    }
    Ok(PteStep::Leaf)
}

/// QEMU `pbmte = menvcfg.PBMTE`; a two-stage first-stage walk while V=1 additionally
/// requires `henvcfg.PBMTE`. Both require the Svpbmt extension in the active profile.
fn pbmt_first_stage(state: &State, ctx: TranslationContext) -> bool {
    if !state.profile.contains(Extension::Svpbmt) || state.menvcfg & MENVCFG_PBMTE == 0 {
        return false;
    }
    if ctx.stage == TranslationStage::TwoStage && state.virtual_enabled {
        state.henvcfg & MENVCFG_PBMTE != 0
    } else {
        true
    }
}

/// G-stage PBMT is gated by menvcfg only (QEMU `first_stage=false` walk).
fn pbmt_gstage(state: &State) -> bool {
    state.profile.contains(Extension::Svpbmt) && state.menvcfg & MENVCFG_PBMTE != 0
}

/// QEMU `adue = svadu ? menvcfg.ADUE : !svade`. A VS-stage walk while V=1 additionally
/// requires `henvcfg.ADUE` (QEMU gates this on `first_stage && two_stage && virt_enabled`;
/// background MPRV+MPV uses menvcfg only).
fn adue_menvcfg(state: &State) -> bool {
    if state.profile.contains(Extension::Svadu) {
        state.menvcfg & MENVCFG_ADUE != 0
    } else {
        !state.profile.contains(Extension::Svade)
    }
}

fn adue_first_stage(state: &State, ctx: TranslationContext) -> bool {
    let adue = adue_menvcfg(state);
    if ctx.stage == TranslationStage::TwoStage && state.virtual_enabled {
        adue && state.henvcfg & HENVCFG_ADUE != 0
    } else {
        adue
    }
}

/// G-stage ADUE is gated by menvcfg only (never henvcfg).
fn adue_gstage(state: &State) -> bool {
    adue_menvcfg(state)
}

/// First-stage MXR (QEMU `get_physical_address`): mstatus.MXR always applies for a
/// first-stage walk, background two-stage also ORs vsstatus.MXR, and while V=1 the saved HS
/// mstatus also applies (so it overrides both VS- and G-stage execute-only permissions).
fn mxr_first_stage(state: &State, ctx: TranslationContext) -> bool {
    let mut mxr = state.mstatus & MSTATUS_MXR != 0;
    if ctx.stage == TranslationStage::TwoStage && !state.virtual_enabled {
        mxr |= state.vsstatus & MSTATUS_MXR != 0;
    }
    if state.virtual_enabled {
        mxr |= state.mstatus_hs & MSTATUS_MXR != 0;
    }
    mxr
}

/// G-stage MXR: while V=1 only the HS mstatus applies; with V=0 (background two-stage) the
/// host mstatus applies. The VS/guest status never grants execute permission at G-stage.
fn gstage_mxr(state: &State) -> bool {
    let status = if state.virtual_enabled {
        state.mstatus_hs
    } else {
        state.mstatus
    };
    status & MSTATUS_MXR != 0
}

/// SUM source for a first-stage walk. QEMU `riscv_env_mmu_index` selects vsstatus when an
/// MPRV data access modifies the privilege and the access is two-stage (background), else
/// mstatus (which while V=1 holds the VS status). SUM never applies to U-mode accesses, and
/// the G-stage walk always uses U-mode with SUM clear.
fn sum_enabled(state: &State, ctx: TranslationContext) -> bool {
    let mode_modified = state.mode == Privilege::Machine && state.mstatus & MSTATUS_MPRV != 0;
    let status = if mode_modified && ctx.stage == TranslationStage::TwoStage {
        state.vsstatus
    } else {
        state.mstatus
    };
    status & MSTATUS_SUM != 0
}

/// Result of the leaf permission/AD rules: the PTE value after a possible A/D update and
/// the physical/guest-physical address the leaf maps `addr` to.
struct LeafCheck {
    updated: u64,
    paddr: u64,
}

/// Apply the leaf rules shared by every stage (QEMU `get_physical_address` leaf block):
/// reserved RWX, R/W/X protection (MXR, U bit vs privilege/SUM), the required access, and
/// the ADUE rule (missing A, or D on a store, faults with ADUE=0; otherwise `updated` sets
/// them). The write-back itself is done by the caller after any stage-specific store checks.
#[allow(clippy::too_many_arguments)]
fn check_and_resolve(
    leaf: &Leaf,
    addr: u64,
    access: AccessKind,
    privilege: Privilege,
    sum: bool,
    mxr: bool,
    adue: bool,
    pbmt_allowed: bool,
) -> Result<LeafCheck, StageFail> {
    let pte = leaf.pte;
    let pbmt = pte & PTE_PBMT;
    // Cached leaves re-check PBMT so a later PBMTE/henvcfg change fails closed.
    if (pbmt != 0 && !pbmt_allowed) || pbmt == PTE_PBMT {
        return Err(StageFail::Translate);
    }
    let rwx = pte & (PTE_R | PTE_W | PTE_X);
    // Only W without R is reserved; R|W|X is legal while W|X without R is reserved (Linux maps
    // its early kernel image PAGE_KERNEL_EXEC = R|W|X; QEMU executes it).
    if rwx & PTE_W != 0 && rwx & PTE_R == 0 {
        return Err(StageFail::Translate);
    }
    let mut prot = 0u8;
    if rwx & PTE_R != 0 {
        prot |= 1;
    }
    if rwx & PTE_W != 0 {
        prot |= 2;
    }
    if rwx & PTE_X != 0 {
        prot |= 4;
        if mxr {
            prot |= 1;
        }
    }
    if pte & PTE_U != 0 {
        if privilege != Privilege::User {
            if !sum {
                return Err(StageFail::Translate);
            }
            // SUM permits read/write, never execute from U pages.
            prot &= 1 | 2;
        }
    } else if privilege != Privilege::Supervisor {
        // Supervisor PTE flags require S mode; U-mode (and hence G-stage, which walks as U)
        // cannot use a non-U leaf.
        return Err(StageFail::Translate);
    }
    let needed = match access {
        AccessKind::Fetch => 4,
        AccessKind::Load => 1,
        AccessKind::Store => 2,
    };
    if prot & needed == 0 {
        return Err(StageFail::Translate);
    }
    // Hardware A/D update. With ADUE=0 a missing A (or D on a store) faults without touching
    // the PTE; QEMU checks this before is_debug, so debug walks fault too.
    let updated = pte
        | PTE_A
        | if access == AccessKind::Store {
            PTE_D
        } else {
            0
        };
    if !adue && updated != pte {
        return Err(StageFail::Translate);
    }
    let ppn = (pte >> 10) & PTE_PPN_MASK;
    let vpn = addr >> PGSHIFT;
    let mask = if leaf.shift == 0 {
        0
    } else {
        (1u64 << leaf.shift) - 1
    };
    let paddr = (((ppn & !mask) | (vpn & mask)) << PGSHIFT) | (addr & 0xfff);
    Ok(LeafCheck { updated, paddr })
}

/// Walk a host first-stage page table down to the leaf PTE. Implicit PTE reads are S-mode
/// physical accesses subject to PMP (QEMU parity): PMP denials, PMA/transaction failures
/// and unusable PTEs map through [`single_fault`] the same way as before.
fn walk_host_leaf(
    state: &State,
    va: u64,
    geom: Geometry,
    pbmt_allowed: bool,
    bus: &mut impl Bus,
) -> Result<Walk, StageFail> {
    let mut base = satp_ppn(state.satp) << PGSHIFT;
    let mut pte_addrs = [0u64; MAX_LEVELS];
    for level in 0..geom.levels {
        let ptshift = (geom.levels - 1 - level) * 9;
        let idx_bits = if level == 0 { 9 + geom.widened } else { 9 };
        let idx = (va >> (PGSHIFT + ptshift)) & ((1u64 << idx_bits) - 1);
        let pte_addr = base + idx * PTE_SIZE;
        pte_addrs[level as usize] = pte_addr;

        if !pmp_check(
            &state.pmp,
            pte_addr,
            PTE_SIZE,
            PmpAccess::Load,
            Privilege::Supervisor,
        ) {
            return Err(StageFail::Pmp);
        }
        let pte = bus.read(pte_addr, 8).map_err(|_| StageFail::Pma)?;
        match decode_pte(pte, ptshift, pbmt_allowed)? {
            PteStep::Next(next_base) => base = next_base,
            PteStep::Leaf => {
                return Ok(Walk {
                    leaf: Leaf {
                        pte,
                        pte_addr,
                        pte_gpa: pte_addr,
                        shift: ptshift,
                    },
                    pte_addrs,
                    len: level as usize + 1,
                });
            }
        }
    }
    Err(StageFail::Translate)
}

/// Walk a G-stage page table down to the leaf PTE. Same PTE/PMP/PMA rules as the host walk
/// except for the widened root index; `hgatp` supplies the root.
fn walk_gstage_leaf(
    state: &State,
    gpa: u64,
    geom: Geometry,
    pbmt_allowed: bool,
    bus: &mut impl Bus,
) -> Result<Walk, StageFail> {
    let mut base = hgatp_ppn(state.hgatp) << PGSHIFT;
    let mut pte_addrs = [0u64; MAX_LEVELS];
    for level in 0..geom.levels {
        let ptshift = (geom.levels - 1 - level) * 9;
        let idx_bits = if level == 0 { 9 + geom.widened } else { 9 };
        let idx = (gpa >> (PGSHIFT + ptshift)) & ((1u64 << idx_bits) - 1);
        let pte_addr = base + idx * PTE_SIZE;
        pte_addrs[level as usize] = pte_addr;

        if !pmp_check(
            &state.pmp,
            pte_addr,
            PTE_SIZE,
            PmpAccess::Load,
            Privilege::Supervisor,
        ) {
            return Err(StageFail::Pmp);
        }
        let pte = bus.read(pte_addr, 8).map_err(|_| StageFail::Pma)?;
        match decode_pte(pte, ptshift, pbmt_allowed)? {
            PteStep::Next(next_base) => base = next_base,
            PteStep::Leaf => {
                return Ok(Walk {
                    leaf: Leaf {
                        pte,
                        pte_addr,
                        pte_gpa: pte_addr,
                        shift: ptshift,
                    },
                    pte_addrs,
                    len: level as usize + 1,
                });
            }
        }
    }
    Err(StageFail::Translate)
}

/// Walk a VS-stage page table down to the leaf PTE. The table bases are guest-physical: every
/// level first G-stage translates `base` (as a U-mode load) to get the host address of the
/// PTE, while the PTE's own read is a host S-mode physical access subject to PMP/PMA. Any
/// G-stage failure on a level reports the VS PTE's GPA (`base + idx*8 >> 2` is the htval
/// encoding) via `StageFail::GStage`.
#[allow(clippy::too_many_arguments)]
fn walk_vs_leaf(
    state: &State,
    tlb: &mut Option<&mut Tlb>,
    va: u64,
    root_ppn: u64,
    geom: Geometry,
    update_ad: bool,
    pbmt_allowed: bool,
    bus: &mut impl Bus,
) -> Result<Walk, StageFail> {
    let mut base = root_ppn << PGSHIFT;
    let mut pte_addrs = [0u64; MAX_LEVELS];
    for level in 0..geom.levels {
        let ptshift = (geom.levels - 1 - level) * 9;
        let idx_bits = if level == 0 { 9 + geom.widened } else { 9 };
        let idx = (va >> (PGSHIFT + ptshift)) & ((1u64 << idx_bits) - 1);
        let pte_gpa = base + idx * PTE_SIZE;
        let vbase = gstage_translate(state, tlb, base, AccessKind::Load, update_ad, bus)
            .map_err(|_| StageFail::GStage { pte_gpa })?;
        let pte_addr = vbase + idx * PTE_SIZE;
        pte_addrs[level as usize] = pte_addr;

        if !pmp_check(
            &state.pmp,
            pte_addr,
            PTE_SIZE,
            PmpAccess::Load,
            Privilege::Supervisor,
        ) {
            return Err(StageFail::Pmp);
        }
        let pte = bus.read(pte_addr, 8).map_err(|_| StageFail::Pma)?;
        match decode_pte(pte, ptshift, pbmt_allowed)? {
            PteStep::Next(next_base) => base = next_base,
            PteStep::Leaf => {
                return Ok(Walk {
                    leaf: Leaf {
                        pte,
                        pte_addr,
                        pte_gpa,
                        shift: ptshift,
                    },
                    pte_addrs,
                    len: level as usize + 1,
                });
            }
        }
    }
    Err(StageFail::Translate)
}

/// Translate a guest physical address through G-stage (`hgatp`) for a U-mode access.
/// A Bare `hgatp` maps identity without any G-stage canonical/PTE/PMP rules. G-stage leaves
/// are cached under `TlbStage::GStage`; their A/D write-back is a host S-mode store to the
/// G-stage PTE, PMP-checked and written through `write_pte` (no epoch bump).
fn gstage_translate(
    state: &State,
    tlb: &mut Option<&mut Tlb>,
    gpa: u64,
    access: AccessKind,
    update_ad: bool,
    bus: &mut impl Bus,
) -> Result<u64, StageFail> {
    let hgatp = state.hgatp;
    let mode = hgatp_mode(hgatp);
    if mode == 0 {
        return Ok(gpa);
    }
    let geom = gstage_geometry(mode).ok_or(StageFail::Translate)?;
    if gpa >> geom.va_bits != 0 {
        return Err(StageFail::Translate);
    }
    let vpn = gpa >> PGSHIFT;
    let epoch = bus.tlb_epoch();
    let mxr = gstage_mxr(state);
    let adue = adue_gstage(state);
    let pbmt_allowed = pbmt_gstage(state);
    let (index, leaf) = match tlb
        .as_deref_mut()
        .and_then(|t| t.lookup_stage(TlbStage::GStage, hgatp, 0, vpn, geom.levels, epoch))
    {
        Some(hit) => (Some(hit.0), hit.1),
        None => {
            let walk = walk_gstage_leaf(state, gpa, geom, pbmt_allowed, bus)?;
            for addr in walk.pte_addrs.iter().take(walk.len) {
                bus.watch_pte_page(addr >> PGSHIFT);
            }
            let index = tlb
                .as_deref_mut()
                .map(|t| t.insert_stage(TlbStage::GStage, hgatp, 0, vpn, epoch, walk.leaf));
            (index, walk.leaf)
        }
    };
    let check = check_and_resolve(
        &leaf,
        gpa,
        access,
        Privilege::User,
        false,
        mxr,
        adue,
        pbmt_allowed,
    )?;
    if update_ad && check.updated != leaf.pte {
        if !pmp_check(
            &state.pmp,
            leaf.pte_addr,
            PTE_SIZE,
            PmpAccess::Store,
            Privilege::Supervisor,
        ) {
            return Err(StageFail::Pmp);
        }
        if bus.write_pte(leaf.pte_addr, 8, check.updated).is_err() {
            return Err(StageFail::Translate);
        }
        if let (Some(i), Some(t)) = (index, tlb.as_deref_mut()) {
            t.update_pte(i, check.updated);
        }
    }
    Ok(check.paddr)
}

/// Apply the host first-stage leaf rules, write back A/D, and PMP-check the final access.
#[allow(clippy::too_many_arguments)]
fn resolve_host_leaf(
    state: &State,
    leaf: &mut Leaf,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
    update_ad: bool,
) -> Result<u64, StageFail> {
    let mxr = mxr_first_stage(state, ctx);
    let sum = sum_enabled(state, ctx);
    let adue = adue_first_stage(state, ctx);
    let pbmt_allowed = pbmt_first_stage(state, ctx);
    let check = check_and_resolve(
        leaf,
        va,
        access,
        ctx.privilege,
        sum,
        mxr,
        adue,
        pbmt_allowed,
    )?;
    if update_ad && check.updated != leaf.pte {
        if !pmp_check(
            &state.pmp,
            leaf.pte_addr,
            PTE_SIZE,
            PmpAccess::Store,
            Privilege::Supervisor,
        ) {
            return Err(StageFail::Pmp);
        }
        // `write_pte` marks this as a translator-internal store: it must not invalidate the
        // cache, because the value written is derived from the cached PTE and only sets A/D,
        // which no cached translation fact depends on.
        if bus.write_pte(leaf.pte_addr, 8, check.updated).is_err() {
            // A PTE in non-RAM/read-only memory cannot be updated: page fault (QEMU).
            return Err(StageFail::Translate);
        }
        leaf.pte = check.updated;
    }
    if !pmp_check(
        &state.pmp,
        check.paddr,
        size,
        pmp_access(access),
        ctx.privilege,
    ) {
        return Err(StageFail::Pmp);
    }
    Ok(check.paddr)
}

/// Apply the VS-stage leaf rules and return the GPA. The A/D write-back is a guest-physical
/// store that must first be permitted by G-stage (re-translated with store semantics against
/// `pte_gpa`); that store can itself update G-stage A/D bits. It is then a host S-mode store
/// to `pte_addr` (PMP-checked) written through `write_pte`. The final PMP check happens after
/// G-stage maps the GPA.
#[allow(clippy::too_many_arguments)]
fn resolve_vs_leaf(
    state: &State,
    tlb: &mut Option<&mut Tlb>,
    leaf: &mut Leaf,
    va: u64,
    access: AccessKind,
    ctx: TranslationContext,
    update_ad: bool,
    bus: &mut impl Bus,
) -> Result<u64, StageFail> {
    let mxr = mxr_first_stage(state, ctx);
    let sum = sum_enabled(state, ctx);
    let adue = adue_first_stage(state, ctx);
    let pbmt_allowed = pbmt_first_stage(state, ctx);
    let check = check_and_resolve(
        leaf,
        va,
        access,
        ctx.privilege,
        sum,
        mxr,
        adue,
        pbmt_allowed,
    )?;
    if update_ad && check.updated != leaf.pte {
        let pte_gpa = leaf.pte_gpa;
        gstage_translate(state, tlb, pte_gpa, AccessKind::Store, update_ad, bus)
            .map_err(|_| StageFail::GStage { pte_gpa })?;
        if !pmp_check(
            &state.pmp,
            leaf.pte_addr,
            PTE_SIZE,
            PmpAccess::Store,
            Privilege::Supervisor,
        ) {
            return Err(StageFail::Pmp);
        }
        if bus.write_pte(leaf.pte_addr, 8, check.updated).is_err() {
            return Err(StageFail::Translate);
        }
        leaf.pte = check.updated;
    }
    Ok(check.paddr)
}

/// Two-stage translation (VS-stage then G-stage) with the precise QEMU fault mapping:
/// VS-stage failures are page/access faults with `two_stage=true`; VS table walk failures
/// at G-stage are indirect guest-page faults carrying the VS PTE's GPA; G-stage failures on
/// the final GPA are guest-page faults (translate/PMA) or access faults (PMP), and the final
/// PMP check is an access fault in the original effective mode.
#[allow(clippy::too_many_arguments)]
fn translate_two_stage(
    state: &State,
    tlb: &mut Option<&mut Tlb>,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
    update_ad: bool,
) -> Result<u64, MmuFault> {
    let root_satp = if state.virtual_enabled {
        state.satp
    } else {
        state.vsatp
    };
    let vs_mode = satp_mode(root_satp);
    let gpa = if vs_mode == 0 {
        va
    } else {
        let geom = first_stage_geometry(vs_mode).ok_or_else(|| vs_fault(StageFail::Translate))?;
        if !canonical(va, geom.va_bits) {
            return Err(vs_fault(StageFail::Translate));
        }
        let vpn = va >> PGSHIFT;
        let vmid = hgatp_vmid(state.hgatp);
        let epoch = bus.tlb_epoch();
        let (index, mut leaf) = match tlb
            .as_deref_mut()
            .and_then(|t| t.lookup_stage(TlbStage::Guest, root_satp, vmid, vpn, geom.levels, epoch))
        {
            Some(hit) => (Some(hit.0), hit.1),
            None => {
                let walk = walk_vs_leaf(
                    state,
                    tlb,
                    va,
                    satp_ppn(root_satp),
                    geom,
                    update_ad,
                    pbmt_first_stage(state, ctx),
                    bus,
                )
                .map_err(vs_fault)?;
                // Every VS PTE on the path is watched at its host physical address, so a
                // guest store that rewrites the table bumps the epoch even without a fence.
                for addr in walk.pte_addrs.iter().take(walk.len) {
                    bus.watch_pte_page(addr >> PGSHIFT);
                }
                let index = tlb.as_deref_mut().map(|t| {
                    t.insert_stage(TlbStage::Guest, root_satp, vmid, vpn, epoch, walk.leaf)
                });
                (index, walk.leaf)
            }
        };
        let before = leaf.pte;
        let gpa = resolve_vs_leaf(state, tlb, &mut leaf, va, access, ctx, update_ad, bus)
            .map_err(vs_fault)?;
        if leaf.pte != before
            && let (Some(i), Some(t)) = (index, tlb.as_deref_mut())
        {
            t.update_pte(i, leaf.pte);
        }
        gpa
    };
    let pa = if hgatp_mode(state.hgatp) == 0 {
        gpa
    } else {
        match gstage_translate(state, tlb, gpa, access, update_ad, bus) {
            Ok(pa) => pa,
            Err(StageFail::Translate) => {
                return Err(MmuFault::new(
                    MmuFaultKind::GuestPage,
                    true,
                    false,
                    gpa >> 2,
                ));
            }
            Err(StageFail::Pmp) => {
                return Err(MmuFault::new(MmuFaultKind::Access, true, false, 0));
            }
            Err(StageFail::Pma) => {
                return Err(MmuFault::new(MmuFaultKind::Access, true, false, gpa >> 2));
            }
            Err(StageFail::GStage { .. }) => {
                return Err(MmuFault::new(
                    MmuFaultKind::GuestPage,
                    true,
                    false,
                    gpa >> 2,
                ));
            }
        }
    };
    if !pmp_check(&state.pmp, pa, size, pmp_access(access), ctx.privilege) {
        return Err(MmuFault::new(MmuFaultKind::Access, true, false, 0));
    }
    Ok(pa)
}

#[allow(clippy::too_many_arguments)]
fn translate_impl(
    state: &State,
    tlb: &mut Option<&mut Tlb>,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
    update_ad: bool,
) -> Result<u64, MmuFault> {
    if ctx.privilege == Privilege::Machine {
        return identity(state, va, size, access, ctx).map_err(single_fault);
    }
    if ctx.stage == TranslationStage::TwoStage {
        return translate_two_stage(state, tlb, va, size, access, ctx, bus, update_ad);
    }
    let mode = satp_mode(state.satp);
    if mode == 0 {
        return identity(state, va, size, access, ctx).map_err(single_fault);
    }
    let geom = first_stage_geometry(mode).ok_or_else(|| single_fault(StageFail::Translate))?;
    if !canonical(va, geom.va_bits) {
        return Err(single_fault(StageFail::Translate));
    }
    let vpn = va >> PGSHIFT;
    let satp = state.satp;
    let epoch = bus.tlb_epoch();
    let (index, mut leaf) = match tlb
        .as_deref_mut()
        .and_then(|t| t.lookup(satp, vpn, geom.levels, epoch))
    {
        Some(hit) => (Some(hit.0), hit.1),
        None => {
            let pbmt_allowed = pbmt_first_stage(state, ctx);
            let walk = walk_host_leaf(state, va, geom, pbmt_allowed, bus).map_err(single_fault)?;
            // Every PTE on the path is a fact the cached leaf depends on, not just the leaf
            // itself: rewriting a non-leaf changes the mapping too.
            for addr in walk.pte_addrs.iter().take(walk.len) {
                bus.watch_pte_page(addr >> PGSHIFT);
            }
            let index = tlb
                .as_deref_mut()
                .map(|t| t.insert(satp, vpn, epoch, walk.leaf));
            (index, walk.leaf)
        }
    };
    let before = leaf.pte;
    let pa = resolve_host_leaf(state, &mut leaf, va, size, access, ctx, bus, update_ad)
        .map_err(single_fault)?;
    if leaf.pte != before {
        // A hardware A/D write-back changed the leaf in memory; converge the cached copy.
        if let (Some(i), Some(t)) = (index, tlb.as_deref_mut()) {
            t.update_pte(i, leaf.pte);
        }
    }
    Ok(pa)
}

fn identity(
    state: &State,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
) -> Result<u64, StageFail> {
    if pmp_check(&state.pmp, va, size, pmp_access(access), ctx.privilege) {
        Ok(va)
    } else {
        Err(StageFail::Pmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::BusError;
    use crate::csr::{
        HENVCFG_ADUE, MENVCFG_ADUE, MENVCFG_PBMTE, MSTATUS_MPRV, MSTATUS_MPV, MSTATUS_MXR,
        MSTATUS_SUM,
    };
    use crate::pmp::Pmp;
    use ir::event::MemoryAttrs;
    use isa::Profile;

    const BASE: u64 = 0x8000_0000;
    const ROOT: u64 = BASE + 0x1000;
    const L1: u64 = BASE + 0x2000;
    const L0: u64 = BASE + 0x3000;
    const DATA: u64 = BASE + 0x4000;
    const VA: u64 = 0x4000_0000;

    struct Ram {
        bytes: Vec<u8>,
        /// Sorted page numbers a cached leaf was read from, mirroring `machine::Memory`.
        watch: Vec<u64>,
        epoch: u64,
        suppress: bool,
    }

    impl Ram {
        fn new() -> Self {
            Self {
                bytes: vec![0; 0x20000],
                watch: Vec::new(),
                epoch: 0,
                suppress: false,
            }
        }
        fn off(&self, addr: u64, width: u64) -> Result<usize, BusError> {
            let o = addr.checked_sub(BASE).ok_or(BusError::Unmapped(addr))?;
            let o = usize::try_from(o).map_err(|_| BusError::Unmapped(addr))?;
            let w = usize::try_from(width).map_err(|_| BusError::Unmapped(addr))?;
            if o.checked_add(w).is_none_or(|e| e > self.bytes.len()) {
                return Err(BusError::Unmapped(addr));
            }
            Ok(o)
        }
        fn pte(&mut self, addr: u64, val: u64) {
            let o = (addr - BASE) as usize;
            self.bytes[o..o + 8].copy_from_slice(&val.to_le_bytes());
        }
        fn leaf(pa: u64, flags: u64) -> u64 {
            (((pa >> 12) & 0xffff_fffffff) << 10) | flags
        }
        fn nonleaf(pa: u64) -> u64 {
            (((pa >> 12) & 0xffff_fffffff) << 10) | PTE_V
        }
        /// A guest-visible PTE store: goes through `Bus::write`, so it bumps the epoch exactly
        /// like a real store to a page-table page.
        fn poke_pte(&mut self, addr: u64, val: u64) {
            Bus::write(self, addr, 8, val).expect("PTE page is RAM");
        }
    }

    impl Bus for Ram {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            let o = self.off(pc, 2)?;
            Ok(u16::from_le_bytes([self.bytes[o], self.bytes[o + 1]]))
        }
        fn read(&mut self, addr: u64, width: u32) -> Result<u64, BusError> {
            let o = self.off(addr, u64::from(width))?;
            let mut b = [0u8; 8];
            for (i, slot) in b.iter_mut().enumerate().take(width as usize) {
                *slot = self.bytes[o + i];
            }
            Ok(u64::from_le_bytes(b))
        }
        fn write(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
            let o = self.off(addr, u64::from(width))?;
            let bytes = value.to_le_bytes();
            self.bytes[o..o + width as usize].copy_from_slice(&bytes[..width as usize]);
            if !self.suppress {
                let first = addr >> PGSHIFT;
                let last = (addr + u64::from(width) - 1) >> PGSHIFT;
                if (first..=last).any(|page| self.watch.binary_search(&page).is_ok()) {
                    self.epoch = self.epoch.wrapping_add(1);
                }
            }
            Ok(())
        }
        fn memory_attrs(&self, _addr: u64) -> MemoryAttrs {
            MemoryAttrs::ram()
        }
        fn watch_pte_page(&mut self, page: u64) {
            if let Err(index) = self.watch.binary_search(&page) {
                self.watch.insert(index, page);
            }
        }
        fn tlb_epoch(&self) -> u64 {
            self.epoch
        }
        fn write_pte(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
            self.suppress = true;
            let result = Bus::write(self, addr, width, value);
            self.suppress = false;
            result
        }
    }

    fn state() -> State {
        let mut s = State::new(BASE, Profile::rv64im_zicsr_zifencei());
        s.pmp.addr_write(0, (1u64 << 54) - 1);
        s.pmp.cfg_write(0, 0x1f); // NAPOT allow-all RWX
        s.satp = (8u64 << 60) | ((ROOT >> 12) & 0xffff_fffffff);
        s
    }

    fn map_leaf(ram: &mut Ram, flags: u64) -> State {
        ram.pte(ROOT + 8, Ram::nonleaf(L1)); // root[1] -> L1
        ram.pte(L1, Ram::nonleaf(L0)); // L1[0] -> L0
        ram.pte(L0, Ram::leaf(DATA, flags)); // L0[0] -> DATA
        state()
    }

    fn ctx(s: &State, p: Privilege) -> TranslationContext {
        s.translation_context(p, false)
    }

    fn tr(s: &State, ram: &mut Ram, va: u64, access: AccessKind) -> Result<u64, MmuError> {
        let (p, virt) = s.effective_data_priv();
        translate(s, va, 8, access, s.translation_context(p, virt), ram)
    }

    #[test]
    fn debug_translate_skips_ad_write_back_but_keeps_checks() {
        let mut ram = Ram::new();
        let s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_read_only(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        let o = (L0 - BASE) as usize;
        let read_pte = |ram: &Ram| u64::from_le_bytes(ram.bytes[o..o + 8].try_into().unwrap());
        assert_eq!(read_pte(&ram) & (PTE_A | PTE_D), 0);
        // A real load still updates A.
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(read_pte(&ram) & (PTE_A | PTE_D), PTE_A);
        // Permissions and canonical checks still apply to the read-only walk.
        let mut ro_ram = Ram::new();
        let ro = map_leaf(&mut ro_ram, PTE_V | PTE_R);
        let rc = ctx(&ro, Privilege::Supervisor);
        assert_eq!(
            translate_read_only(&ro, VA, 8, AccessKind::Store, rc, &mut ro_ram),
            Err(MmuError::PageFault)
        );
        assert_eq!(
            translate_read_only(
                &ro,
                0x0000_0040_0000_0000,
                8,
                AccessKind::Load,
                rc,
                &mut ro_ram
            ),
            Err(MmuError::PageFault)
        );
    }

    #[test]
    fn mprv_effective_privilege_applies_only_in_m_mode() {
        let mut s = state();
        s.mstatus = (1u64 << 11) | MSTATUS_MPRV; // MPP=S
        assert_eq!(s.effective_data_priv(), (Privilege::Supervisor, false));
        s.mstatus = MSTATUS_MPRV; // MPP=U
        assert_eq!(s.effective_data_priv(), (Privilege::User, false));
        s.mstatus = 0;
        assert_eq!(s.effective_data_priv(), (Privilege::Machine, false));
        // In S mode MPRV has no effect (it also cannot normally be set there).
        s.mode = Privilege::Supervisor;
        s.mstatus = MSTATUS_MPRV; // MPP=U
        assert_eq!(s.effective_data_priv(), (Privilege::Supervisor, false));
    }

    #[test]
    fn mprv_sum_mxr_follow_effective_privilege() {
        // U=1 RW page, MPRV=1 MPP=S: SUM gates S access; effective U is allowed.
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D);
        s.mstatus = (1u64 << 11) | MSTATUS_MPRV; // MPP=S, SUM=0
        assert_eq!(
            tr(&s, &mut ram, VA, AccessKind::Load),
            Err(MmuError::PageFault)
        );
        s.mstatus |= MSTATUS_SUM;
        assert_eq!(tr(&s, &mut ram, VA, AccessKind::Load), Ok(DATA));
        assert_eq!(tr(&s, &mut ram, VA, AccessKind::Store), Ok(DATA));
        // Effective U: U=1 allowed, U=0 faults.
        s.mstatus = MSTATUS_MPRV; // MPP=U
        assert_eq!(tr(&s, &mut ram, VA, AccessKind::Load), Ok(DATA));
        s.mstatus = MSTATUS_MPRV; // MPP=U
        ram.pte(L0, Ram::leaf(DATA, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D));
        assert_eq!(
            tr(&s, &mut ram, VA, AccessKind::Load),
            Err(MmuError::PageFault)
        );

        // X-only S page: MPRV MPP=S, MXR=0 faults; MXR=1 allows loads, not stores.
        ram.pte(L0, Ram::leaf(DATA, PTE_V | PTE_X | PTE_A | PTE_D));
        s.mstatus = (1u64 << 11) | MSTATUS_MPRV;
        assert_eq!(
            tr(&s, &mut ram, VA, AccessKind::Load),
            Err(MmuError::PageFault)
        );
        s.mstatus |= MSTATUS_MXR;
        assert_eq!(tr(&s, &mut ram, VA, AccessKind::Load), Ok(DATA));
        assert_eq!(
            tr(&s, &mut ram, VA, AccessKind::Store),
            Err(MmuError::PageFault)
        );
    }

    #[test]
    fn pte_negative_matrix_and_pmp_priority() {
        // Noncanonical Sv39 VA (bit 38 set, upper bits zero).
        let mut ram = Ram::new();
        let s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, 0x0000_0040_0000_0000, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );

        // Invalid PTE, reserved PTE bits, W without R.
        let cases = [
            (0u64, MmuError::PageFault),
            (
                PTE_V | PTE_R | PTE_W | PTE_A | PTE_D | (1u64 << 60),
                MmuError::PageFault,
            ),
            (PTE_V | PTE_W | PTE_A | PTE_D, MmuError::PageFault),
        ];
        for (flags, want) in cases {
            let mut ram = Ram::new();
            let s = map_leaf(&mut ram, flags);
            let c = ctx(&s, Privilege::Supervisor);
            assert_eq!(
                translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
                Err(want),
                "flags={flags:#x}"
            );
        }
        let mut ram = Ram::new();
        let s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        ram.pte(ROOT + 8, Ram::nonleaf(L1));
        ram.pte(L1, Ram::leaf(DATA, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D)); // 2 MiB leaf, PA not aligned
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );

        // PTE read denied by PMP (no rules -> default deny for S) is an access fault.
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        s.pmp = Pmp::new();
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::AccessFault)
        );

        // A/D update write denied by a read-only PMP rule is an access fault.
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W); // A/D clear
        s.pmp.cfg_write(0, 0x19); // NAPOT R only
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::AccessFault)
        );

        // Final access PMP denial: load allowed by R-only rule, store denied.
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        s.pmp.cfg_write(0, 0x19); // NAPOT R only
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Store, c, &mut ram),
            Err(MmuError::AccessFault)
        );
    }

    #[test]
    fn hardware_ad_update_sets_a_then_d_in_leaf_pte() {
        let mut ram = Ram::new();
        let s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W); // A/D clear
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        let pte = ram.read(L0, 8).unwrap();
        assert_eq!(pte & (PTE_A | PTE_D), PTE_A);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Store, c, &mut ram),
            Ok(DATA)
        );
        let pte = ram.read(L0, 8).unwrap();
        assert_eq!(pte & (PTE_A | PTE_D), PTE_A | PTE_D);
    }

    fn svadu_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu()
    }

    fn map_leaf_adue(ram: &mut Ram, flags: u64, adue: bool) -> State {
        let mut s = map_leaf(ram, flags);
        s.profile = svadu_profile();
        s.menvcfg = if adue { MENVCFG_ADUE } else { 0 };
        s
    }

    #[test]
    fn svadu_adue_gates_ad_faults_and_write_back() {
        // ADUE=0: A/D must already be set; faults leave the PTE untouched.
        let cases = [
            (
                PTE_V | PTE_R | PTE_W,
                AccessKind::Load,
                Err(MmuError::PageFault),
            ),
            (
                PTE_V | PTE_R | PTE_W,
                AccessKind::Store,
                Err(MmuError::PageFault),
            ),
            (PTE_V | PTE_R | PTE_W | PTE_A, AccessKind::Load, Ok(DATA)),
            (
                PTE_V | PTE_R | PTE_W | PTE_A,
                AccessKind::Store,
                Err(MmuError::PageFault),
            ),
            (
                PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
                AccessKind::Load,
                Ok(DATA),
            ),
            (
                PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
                AccessKind::Store,
                Ok(DATA),
            ),
            (
                PTE_V | PTE_R | PTE_X,
                AccessKind::Fetch,
                Err(MmuError::PageFault),
            ),
            (PTE_V | PTE_R | PTE_X | PTE_A, AccessKind::Fetch, Ok(DATA)),
        ];
        for (flags, access, want) in cases {
            let mut ram = Ram::new();
            let s = map_leaf_adue(&mut ram, flags, false);
            let c = ctx(&s, Privilege::Supervisor);
            let before = ram.read(L0, 8).unwrap();
            assert_eq!(
                translate(&s, VA, 8, access, c, &mut ram),
                want,
                "flags={flags:#x} {access:?}"
            );
            assert_eq!(
                ram.read(L0, 8).unwrap(),
                before,
                "ADUE=0 must not write back"
            );
        }

        // ADUE=1: load/fetch set A, store sets A|D.
        let mut ram = Ram::new();
        let s = map_leaf_adue(&mut ram, PTE_V | PTE_R | PTE_W, true);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A);
        let mut ram = Ram::new();
        let s = map_leaf_adue(&mut ram, PTE_V | PTE_R | PTE_W, true);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Store, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A | PTE_D);
        let mut ram = Ram::new();
        let s = map_leaf_adue(&mut ram, PTE_V | PTE_R | PTE_W | PTE_X, true);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Fetch, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A);

        // Debug read-only walk keeps the ADUE check (faults) but never writes A/D.
        let mut ram = Ram::new();
        let s = map_leaf_adue(&mut ram, PTE_V | PTE_R | PTE_W, false);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_read_only(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );
        let mut ram = Ram::new();
        let s = map_leaf_adue(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A, false);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_read_only(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A);

        // Cached walker: ADUE=0 fault does not write back; raising ADUE proceeds and
        // converges the cached leaf after the A/D write-back.
        let mut ram = Ram::new();
        let mut s = map_leaf_adue(&mut ram, PTE_V | PTE_R | PTE_W, false);
        let mut tlb = Tlb::new();
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Store, c, &mut ram),
            Err(MmuError::PageFault)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), 0);
        s.menvcfg = MENVCFG_ADUE;
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Store, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A | PTE_D);
    }

    #[test]
    fn svpbmt_leaf_pbmt_requires_profile_and_pbmte() {
        for (pbmt, legal) in [
            (1u64 << 61, true),
            (1u64 << 62, true),
            ((1u64 << 61) | (1u64 << 62), false),
        ] {
            let leaf = PTE_V | PTE_R | PTE_W | PTE_A | PTE_D | pbmt;
            // Base profile: PBMT is reserved even if menvcfg.PBMTE is manually set.
            let mut ram = Ram::new();
            let mut s = map_leaf(&mut ram, leaf);
            s.menvcfg = MENVCFG_PBMTE;
            let c = ctx(&s, Privilege::Supervisor);
            assert_eq!(
                translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
                Err(MmuError::PageFault),
                "base pbmt={pbmt:#x}"
            );
            // sv profile with PBMTE clear: PBMT is still reserved.
            let mut ram = Ram::new();
            let mut s = map_leaf(&mut ram, leaf);
            s.profile = sv_profile();
            let c = ctx(&s, Privilege::Supervisor);
            assert_eq!(
                translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
                Err(MmuError::PageFault),
                "pbmte=0 pbmt={pbmt:#x}"
            );
            // sv profile with PBMTE set: PMA/NC (1/2) are legal, encoding 3 is reserved.
            let mut ram = Ram::new();
            let mut s = map_leaf(&mut ram, leaf);
            s.profile = sv_profile();
            s.menvcfg = MENVCFG_PBMTE;
            let c = ctx(&s, Privilege::Supervisor);
            let got = translate(&s, VA, 8, AccessKind::Load, c, &mut ram);
            if legal {
                assert_eq!(got, Ok(DATA), "pbmt={pbmt:#x}");
            } else {
                assert_eq!(got, Err(MmuError::PageFault), "pbmt={pbmt:#x}");
            }
        }
        // Non-leaf PBMT is reserved (Svpbmt) even with PBMTE; N and bits 60..54 stay reserved.
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        s.profile = sv_profile();
        s.menvcfg = MENVCFG_PBMTE;
        ram.pte(ROOT + 8, Ram::nonleaf(L1) | (1u64 << 61));
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );
        for reserved in [PTE_N, 1u64 << 60, 1u64 << 59, 1u64 << 54] {
            let mut ram = Ram::new();
            let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D | reserved);
            s.profile = sv_profile();
            s.menvcfg = MENVCFG_PBMTE;
            let c = ctx(&s, Privilege::Supervisor);
            assert_eq!(
                translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
                Err(MmuError::PageFault),
                "reserved={reserved:#x}"
            );
        }
    }

    #[test]
    fn svade_disables_hardware_ad_update() {
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W);
        s.profile = sv_profile();
        // Even a manually set ADUE bit cannot override Svade's software A/D contract.
        s.menvcfg = MENVCFG_ADUE;
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), 0);
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        s.profile = sv_profile();
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Store, c, &mut ram),
            Ok(DATA)
        );
    }

    #[test]
    fn svvptc_invalid_to_valid_pte_needs_no_fence() {
        let mut ram = Ram::new();
        let s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        let mut tlb = Tlb::new();
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        // Guest store clears the PTE: the cached leaf is dropped through page watching.
        ram.poke_pte(L0, 0);
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );
        // Guest store makes it valid again: Svvptc requires no SFENCE.VMA and the new
        // mapping is visible immediately.
        ram.poke_pte(L0, Ram::leaf(DATA, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D));
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
    }

    fn sv_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc()
    }

    #[test]
    fn svpbmt_two_stage_vs_walk_requires_henvcfg_pbmte() {
        // H+Svpbmt profile built from bits (no dedicated named profile).
        let hsv = Profile::from_bits(h_profile().bits() | sv_profile().bits()).unwrap();
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D | (1u64 << 61),
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        s.profile = hsv;
        s.menvcfg = MENVCFG_PBMTE;
        s.henvcfg = 0;
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(pf(true, 0))
        );
        s.henvcfg = MENVCFG_PBMTE;
        assert_eq!(tr_fault(&s, &mut ram, VA, AccessKind::Load), Ok(H_DATA));
    }

    #[test]
    fn wx_leaf_is_allowed_for_linux_early_kernel_mapping() {
        // PAGE_KERNEL_EXEC = V|R|W|X|A|D|G; QEMU/Linux execute W+X leaves during early boot.
        let mut ram = Ram::new();
        let s = map_leaf(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_X | PTE_A | PTE_D | (1 << 5),
        );
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Fetch, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Store, c, &mut ram),
            Ok(DATA)
        );
        // W|X without R is the reserved encoding; only R|W|X is legal.
        let mut ram = Ram::new();
        let s = map_leaf(&mut ram, PTE_V | PTE_W | PTE_X | PTE_A | PTE_D);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );
    }

    #[test]
    fn sv57_five_level_walk_and_canonical_check() {
        let mut ram = Ram::new();
        // Five-level tables: root L4 0x80001000, L3 0x80002000, L2 0x80003000,
        // L1 0x80004000, L0 0x80005000, data 0x80006000.
        ram.pte(ROOT, Ram::nonleaf(0x80002000));
        ram.pte(0x80002000, Ram::nonleaf(0x80003000));
        ram.pte(0x80003000 + 8, Ram::nonleaf(0x80004000)); // VA 0x4000_0000 -> L2[1]
        ram.pte(0x80004000, Ram::nonleaf(0x80005000));
        ram.pte(
            0x80005000,
            Ram::leaf(0x80006000, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D),
        );
        let mut s = state();
        s.satp = (10u64 << 60) | ((ROOT >> 12) & 0xffff_fffffff);
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(0x80006000)
        );
        // Sv57 canonical: bit 56 is the sign bit; bit 56 set with upper bits zero faults.
        assert_eq!(
            translate(&s, 0x0100_0000_0000_0000, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );
        // Too few levels for Sv48 would fault on the same noncanonical VA; Sv57 accepts only
        // sign-extended VAs. A canonical high VA with no mapping also page-faults.
        assert_eq!(
            translate(&s, 0xff00_0000_0000_0000, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );
    }

    /// Deterministic 64-bit LCG so a failing world replays exactly; the core crates take no
    /// third-party dependency, and std's `RandomState` is seeded per process.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 11
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// Second Sv39 level-1 table, holding the superpage leaf.
    const L1_SUPER: u64 = BASE + 0x5000;
    /// A VA inside the 2 MiB superpage that `diff_world` maps onto BASE.
    const SUPER_VA: u64 = 0x0010_0000;
    /// A VA whose root entry stays zero, i.e. an unmapped hole.
    const HOLE_VA: u64 = 0x8000_0000;

    /// A Sv39 world with a 4 KiB leaf, a 2 MiB superpage and a hole. Built without randomness
    /// so both walkers start from byte-identical memory.
    fn diff_world(ram: &mut Ram) -> State {
        ram.pte(ROOT + 8, Ram::nonleaf(L1)); // VA 0x4000_0000 -> L1 -> L0 -> DATA
        ram.pte(L1, Ram::nonleaf(L0));
        ram.pte(L0, Ram::leaf(DATA, PTE_V | PTE_R | PTE_W | PTE_X));
        ram.pte(ROOT, Ram::nonleaf(L1_SUPER)); // VA 0..2 MiB -> one superpage leaf at BASE
        ram.pte(L1_SUPER, Ram::leaf(BASE, PTE_V | PTE_R | PTE_W));
        state()
    }

    /// The translation cache must be architecturally invisible: across a long randomized run
    /// mixing translations, unfenced page-table rewrites, ASID/SUM/MXR changes and fences, the
    /// cached walker returns exactly the reference walker's results and leaves exactly the
    /// same memory image (A/D write-backs included).
    #[test]
    fn cached_walker_is_bit_identical_to_the_uncached_reference() {
        let mut plain = Ram::new();
        let mut cached = Ram::new();
        let mut s_plain = diff_world(&mut plain);
        let mut s_cached = diff_world(&mut cached);
        assert_eq!(plain.bytes, cached.bytes);
        let mut tlb = Tlb::new();
        let mut rng = Rng(0x515A_5E5B_C05A_B1E5);

        let vas = [
            VA,
            VA + 8,
            SUPER_VA,
            SUPER_VA + 0x1000,
            HOLE_VA,
            0x0000_0040_0000_0000,
        ];
        let ptes = [ROOT, ROOT + 8, L1, L0, L1_SUPER];
        let accesses = [AccessKind::Load, AccessKind::Store, AccessKind::Fetch];
        let privs = [Privilege::Supervisor, Privilege::User, Privilege::Machine];
        let leaf_flags = [
            0,
            PTE_V,
            PTE_V | PTE_R,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_W | PTE_U,
            PTE_V | PTE_X,
            PTE_V | PTE_R | PTE_W | PTE_X | PTE_A | PTE_D,
            PTE_V | PTE_W,
            PTE_V | PTE_R | PTE_U,
        ];

        for step in 0..6000usize {
            match rng.below(10) {
                // Translate one access in both worlds and compare result and memory.
                op if op < 6 => {
                    let va = vas[rng.below(vas.len())];
                    let access = accesses[rng.below(accesses.len())];
                    let priv_mode = privs[rng.below(privs.len())];
                    let size = 1u64 << rng.below(4);
                    let c1 = s_plain.translation_context(priv_mode, false);
                    let c2 = s_cached.translation_context(priv_mode, false);
                    let a = translate(&s_plain, va, size, access, c1, &mut plain);
                    let b =
                        translate_cached(&s_cached, &mut tlb, va, size, access, c2, &mut cached);
                    assert_eq!(
                        a, b,
                        "step {step}: va={va:#x} {access:?} {priv_mode:?} size={size}"
                    );
                    assert_eq!(plain.bytes, cached.bytes, "step {step}: memory diverged");
                }
                // Rewrite a page-table entry in both worlds, with no fence anywhere: the
                // cached world must notice through the bus epoch alone.
                op if op < 8 => {
                    let addr = ptes[rng.below(ptes.len())];
                    let value = if rng.below(4) == 0 {
                        Ram::nonleaf([L0, L1, L1_SUPER][rng.below(3)])
                    } else {
                        let target = [DATA, BASE][rng.below(2)];
                        Ram::leaf(target, leaf_flags[rng.below(leaf_flags.len())])
                    };
                    plain.poke_pte(addr, value);
                    cached.poke_pte(addr, value);
                }
                // Change SUM/MXR and the ASID identically in both worlds.
                8 => {
                    let bits = rng.next() & (MSTATUS_SUM | MSTATUS_MXR);
                    s_plain.mstatus = bits;
                    s_cached.mstatus = bits;
                    let satp =
                        (8u64 << 60) | ((rng.next() & 3) << 44) | ((ROOT >> 12) & 0xffff_fffffff);
                    s_plain.satp = satp;
                    s_cached.satp = satp;
                }
                // A scoped or full SFENCE.VMA; only the cached world has anything to drop.
                _ => {
                    let addr = (rng.below(2) == 0).then_some(vas[rng.below(vas.len())]);
                    let asid = (rng.below(2) == 0).then_some(satp_asid(s_cached.satp));
                    tlb.sfence(addr, asid);
                }
            }
        }
        assert_eq!(plain.bytes, cached.bytes, "final memory image diverged");
        // The run must actually have exercised both sides of the cache, or it proves nothing.
        let stats = tlb.stats();
        assert!(stats.hits > 100, "cache never hit: {stats:?}");
        assert!(stats.walks > 100, "cache never missed: {stats:?}");
        assert!(
            stats.epoch_drops > 0,
            "unfenced PTE rewrites never invalidated: {stats:?}"
        );
    }

    /// Rewriting a PTE without executing any fence must not be served from the cache. This is
    /// the property that makes the cache invisible unconditionally rather than only when the
    /// guest is disciplined about SFENCE.VMA.
    #[test]
    fn an_unfenced_pte_rewrite_is_never_served_from_the_cache() {
        let mut ram = Ram::new();
        let s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        let c = ctx(&s, Privilege::Supervisor);
        let mut tlb = Tlb::new();
        let load = |tlb: &mut Tlb, ram: &mut Ram| {
            translate_cached(&s, tlb, VA, 8, AccessKind::Load, c, ram)
        };
        assert_eq!(load(&mut tlb, &mut ram), Ok(DATA));
        assert_eq!(tlb.stats().hits, 0);
        assert_eq!(load(&mut tlb, &mut ram), Ok(DATA));
        assert_eq!(tlb.stats().hits, 1);

        // Remap the leaf to a different physical page with no fence at all.
        let other = BASE + 0x7000;
        ram.poke_pte(L0, Ram::leaf(other, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D));
        assert_eq!(load(&mut tlb, &mut ram), Ok(other));
        assert_eq!(tlb.stats().epoch_drops, 1);

        // Rewriting a non-leaf PTE invalidates as well, even when the value is unchanged.
        assert_eq!(load(&mut tlb, &mut ram), Ok(other));
        assert_eq!(tlb.stats().hits, 2);
        ram.poke_pte(L1, Ram::nonleaf(L0));
        assert_eq!(load(&mut tlb, &mut ram), Ok(other));
        assert_eq!(tlb.stats().epoch_drops, 2);
    }

    /// Only the walk is cached, never the decision: SUM/MXR, the effective privilege and the
    /// required access are re-evaluated on every hit, so a change to them takes effect on the
    /// next access with no fence and no flush.
    #[test]
    fn cached_entries_re_evaluate_permissions_on_every_hit() {
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_U);
        let mut tlb = Tlb::new();
        let tr = |s: &State, tlb: &mut Tlb, ram: &mut Ram, p, access| {
            translate_cached(s, tlb, VA, 8, access, ctx(s, p), ram)
        };

        // S-mode against a U page: SUM gates it, and toggling SUM changes the cached answer.
        let c = Privilege::Supervisor;
        assert_eq!(
            tr(&s, &mut tlb, &mut ram, c, AccessKind::Load),
            Err(MmuError::PageFault)
        );
        s.mstatus |= MSTATUS_SUM;
        assert_eq!(tr(&s, &mut tlb, &mut ram, c, AccessKind::Load), Ok(DATA));
        s.mstatus &= !MSTATUS_SUM;
        assert_eq!(
            tr(&s, &mut tlb, &mut ram, c, AccessKind::Load),
            Err(MmuError::PageFault)
        );

        // U-mode against the same cached leaf is allowed, and a store needs D.
        assert_eq!(
            tr(&s, &mut tlb, &mut ram, Privilege::User, AccessKind::Store),
            Ok(DATA)
        );

        // MXR on an X-only leaf: the entry is reused, the verdict still flips.
        let mut xram = Ram::new();
        let mut xs = map_leaf(&mut xram, PTE_V | PTE_X | PTE_A | PTE_D);
        let mut xtlb = Tlb::new();
        assert_eq!(
            tr(&xs, &mut xtlb, &mut xram, c, AccessKind::Load),
            Err(MmuError::PageFault)
        );
        xs.mstatus |= MSTATUS_MXR;
        assert_eq!(tr(&xs, &mut xtlb, &mut xram, c, AccessKind::Load), Ok(DATA));
        assert_eq!(
            tr(&xs, &mut xtlb, &mut xram, c, AccessKind::Store),
            Err(MmuError::PageFault)
        );
        assert!(xtlb.stats().hits > 0);
    }

    /// A hardware A/D write-back must not invalidate the cache that performed it: the value is
    /// derived from the cached PTE and only sets A/D, which no cached fact depends on.
    #[test]
    fn an_ad_write_back_keeps_the_entry_usable() {
        let mut ram = Ram::new();
        let s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W);
        let c = ctx(&s, Privilege::Supervisor);
        let mut tlb = Tlb::new();
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A);
        assert_eq!(tlb.stats().epoch_drops, 0);
        // The store sets D through the same cached entry.
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Store, c, &mut ram),
            Ok(DATA)
        );
        assert_eq!(ram.read(L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A | PTE_D);
        assert_eq!(tlb.stats().epoch_drops, 0);
        assert_eq!(tlb.stats().hits, 1);
        // The uncached reference leaves the same bits behind.
        let mut plain = Ram::new();
        let s2 = map_leaf(&mut plain, PTE_V | PTE_R | PTE_W);
        let c2 = ctx(&s2, Privilege::Supervisor);
        translate(&s2, VA, 8, AccessKind::Load, c2, &mut plain).unwrap();
        translate(&s2, VA, 8, AccessKind::Store, c2, &mut plain).unwrap();
        assert_eq!(plain.bytes, ram.bytes);
    }

    /// A satp change needs no fence: satp is part of every tag, so the old address space can
    /// never be served into the new one.
    #[test]
    fn a_satp_change_is_immediate_without_a_fence() {
        let mut ram = Ram::new();
        let mut s = map_leaf(&mut ram, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D);
        let mut tlb = Tlb::new();
        let c = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(DATA)
        );
        // Switch to a root whose entry for this VA is zero: the hole must fault at once.
        let empty_root = BASE + 0x6000;
        s.satp = (8u64 << 60) | ((empty_root >> 12) & 0xffff_fffffff);
        let c2 = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Load, c2, &mut ram),
            Err(MmuError::PageFault)
        );
        // Same ASID field, different root PPN: still no false hit.
        s.satp = (8u64 << 60) | (1 << 44) | ((ROOT >> 12) & 0xffff_fffffff);
        let c3 = ctx(&s, Privilege::Supervisor);
        assert_eq!(
            translate_cached(&s, &mut tlb, VA, 8, AccessKind::Load, c3, &mut ram),
            Ok(DATA)
        );
        assert_eq!(tlb.stats().epoch_drops, 0);
    }

    // ---- H (ADR 0020): two-stage translation ----

    fn h_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h()
    }

    fn h_state() -> State {
        let mut s = State::new(BASE, h_profile());
        s.pmp.addr_write(0, (1u64 << 54) - 1);
        s.pmp.cfg_write(0, 0x1f); // NAPOT allow-all RWX
        s
    }

    // Host physical pages of the two-stage world.
    const H_VS_ROOT: u64 = BASE + 0x8000;
    const H_VS_L1: u64 = BASE + 0x9000;
    const H_VS_L0: u64 = BASE + 0xa000;
    const H_DATA: u64 = BASE + 0xb000;
    const H_G_ROOT: u64 = BASE + 0xc000;
    const H_G_L1: u64 = BASE + 0xd000;
    const H_ALT: u64 = BASE + 0xf000;
    // Guest-physical windows: the VS tables live in the 0x20_0000 2 MiB window and the data
    // pages in the separate 0x40_0000 window, so G-stage can map one without the other.
    const GPA_VS_ROOT: u64 = 0x0020_8000;
    const GPA_VS_L1: u64 = 0x0020_9000;
    const GPA_VS_L0: u64 = 0x0020_a000;
    const GPA_DATA: u64 = 0x0040_b000;
    const GPA_ALT: u64 = 0x0040_f000;
    const H_VMID: u64 = 3;

    fn hgatp_val(vmid: u64, root: u64) -> u64 {
        (8u64 << 60) | ((vmid & 0x3fff) << 44) | ((root >> 12) & 0xffff_fffffff)
    }

    const fn pf(two_stage: bool, guest_phys: u64) -> MmuFault {
        MmuFault::new(MmuFaultKind::Page, two_stage, false, guest_phys)
    }

    const fn gpf(indirect: bool, guest_phys: u64) -> MmuFault {
        MmuFault::new(MmuFaultKind::GuestPage, true, indirect, guest_phys)
    }

    const fn af(two_stage: bool, guest_phys: u64) -> MmuFault {
        MmuFault::new(MmuFaultKind::Access, two_stage, false, guest_phys)
    }

    /// Two-stage Sv39 world with MPRV disabled: VS tables map VA -> GPA_DATA, G-stage maps
    /// the VS table window (GPA 0x20_0000..) and the data window (GPA 0x40_0000..) to RAM.
    fn two_stage_world(ram: &mut Ram, vs_flags: u64, g_flags: u64) -> State {
        ram.pte(H_VS_ROOT + 8, Ram::nonleaf(GPA_VS_L1));
        ram.pte(H_VS_L1, Ram::nonleaf(GPA_VS_L0));
        ram.pte(H_VS_L0, Ram::leaf(GPA_DATA, vs_flags));
        ram.pte(H_G_ROOT, Ram::nonleaf(H_G_L1));
        ram.pte(H_G_L1 + 8, Ram::leaf(BASE, g_flags));
        ram.pte(H_G_L1 + 16, Ram::leaf(BASE, g_flags));
        let mut s = h_state();
        s.satp = (8u64 << 60) | ((GPA_VS_ROOT >> 12) & 0xffff_fffffff);
        s.hgatp = hgatp_val(H_VMID, H_G_ROOT);
        s
    }

    /// Two-stage world running in VS mode (V=1) with henvcfg.ADUE set.
    fn vs_world(ram: &mut Ram, vs_flags: u64, g_flags: u64) -> State {
        let mut s = two_stage_world(ram, vs_flags, g_flags);
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.henvcfg = HENVCFG_ADUE;
        s
    }

    fn tr_fault(s: &State, ram: &mut Ram, va: u64, access: AccessKind) -> Result<u64, MmuFault> {
        let (p, virt) = s.effective_data_priv();
        translate_fault(s, va, 8, access, s.translation_context(p, virt), ram)
    }

    fn tr_cached_fault(
        s: &State,
        tlb: &mut Tlb,
        ram: &mut Ram,
        va: u64,
        access: AccessKind,
    ) -> Result<u64, MmuFault> {
        let (p, virt) = s.effective_data_priv();
        translate_cached_fault(s, tlb, va, 8, access, s.translation_context(p, virt), ram)
    }

    #[test]
    fn two_stage_golden_mapping_offsets_and_permissions() {
        // Load through VS -> GPA_DATA -> G-stage -> H_DATA: both A bits are set.
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_W | PTE_U,
        );
        assert_eq!(tr_fault(&s, &mut ram, VA, AccessKind::Load), Ok(H_DATA));
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A);
        assert_eq!(ram.read(H_G_L1 + 16, 8).unwrap() & (PTE_A | PTE_D), PTE_A);
        // The page offset is preserved through both stages; a store sets D in both leaves.
        assert_eq!(
            tr_fault(&s, &mut ram, VA + 0x123, AccessKind::Store),
            Ok(H_DATA + 0x123)
        );
        assert_eq!(
            ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D),
            PTE_A | PTE_D
        );
        assert_eq!(
            ram.read(H_G_L1 + 16, 8).unwrap() & (PTE_A | PTE_D),
            PTE_A | PTE_D
        );
        // The VS leaf is RW, not X: fetch fails in the VS stage with no guest-physical addr.
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Fetch),
            Err(pf(true, 0))
        );

        // Final G leaf without U: G-stage walks as U and refuses the non-U leaf.
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        ram.pte(
            H_G_L1 + 16,
            Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D),
        );
        assert_eq!(
            tr_fault(&s, &mut ram, VA + 0x123, AccessKind::Load),
            Err(gpf(false, (GPA_DATA + 0x123) >> 2))
        );

        // Final G leaf read-only: load succeeds, store is a final-stage guest-page fault.
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_U | PTE_A | PTE_D,
        );
        assert_eq!(tr_fault(&s, &mut ram, VA, AccessKind::Load), Ok(H_DATA));
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Store),
            Err(gpf(false, GPA_DATA >> 2))
        );

        // VS leaf read-only: store fails in the VS stage itself.
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Store),
            Err(pf(true, 0))
        );
    }

    #[test]
    fn two_stage_fault_classes_and_indirect_guest_phys_addr() {
        // Final G-stage miss: guest-page fault with the final GPA (not the PTE's).
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        ram.pte(H_G_L1 + 16, 0);
        assert_eq!(
            tr_fault(&s, &mut ram, VA + 0x123, AccessKind::Load),
            Err(gpf(false, (GPA_DATA + 0x123) >> 2))
        );

        // GPA outside the G-stage canonical width (Sv39x4 allows 41 bits).
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        ram.pte(
            H_VS_L0,
            Ram::leaf(1 << 41, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D),
        );
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(gpf(false, (1u64 << 41) >> 2))
        );

        // Final G-stage walk reads a PTE outside RAM: access fault carrying the final GPA.
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        ram.pte(H_G_L1 + 16, Ram::nonleaf(BASE + 0x30000));
        assert_eq!(
            tr_fault(&s, &mut ram, VA + 0x123, AccessKind::Load),
            Err(af(true, (GPA_DATA + 0x123) >> 2))
        );

        // G-stage denies the root table window: indirect guest-page fault against the VS
        // root PTE's GPA (the PTE the walk was about to read).
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        ram.pte(H_G_L1 + 8, 0);
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(gpf(true, (GPA_VS_ROOT + 8) >> 2))
        );

        // G-stage root outside RAM: the VS table translation fails at the bus, still an
        // indirect guest-page fault against the VS PTE's GPA.
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        s.hgatp = hgatp_val(H_VMID, BASE + 0x30000);
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(gpf(true, (GPA_VS_ROOT + 8) >> 2))
        );

        // PMP allows only the G-stage tables: the implicit VS PTE read is an access fault.
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        s.pmp = Pmp::new();
        s.pmp.addr_write(0, H_G_ROOT >> 2);
        s.pmp.addr_write(1, (H_G_ROOT + 0x2000) >> 2);
        s.pmp.cfg_write(1, 0x0f); // TOR RWX: [H_G_ROOT, H_G_ROOT + 0x2000)
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(af(true, 0))
        );

        // G-stage maps the VS table window to RAM outside the bar: the VS PTE read fails at
        // the bus, which is an access fault (not a guest-page fault).
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        ram.pte(
            H_G_L1 + 8,
            Ram::leaf(0x8020_0000, PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D),
        );
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(af(true, 0))
        );
    }

    #[test]
    fn two_stage_vs_ad_write_back_requires_gstage_store() {
        // VS leaf needs A; its write-back is a GPA store that a read-only G-stage leaf denies.
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_U | PTE_A | PTE_D,
        );
        // The data window stays writable so only the VS PTE's data GPA is write-protected.
        ram.pte(
            H_G_L1 + 16,
            Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D),
        );
        let before = ram.read(H_VS_L0, 8).unwrap();
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(gpf(true, GPA_VS_L0 >> 2))
        );
        assert_eq!(ram.read(H_VS_L0, 8).unwrap(), before);
        assert_eq!(before & (PTE_A | PTE_D), 0);

        // G-stage allows the store, but PMP (R-only) denies the host VS PTE write.
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        s.pmp.cfg_write(0, 0x19); // NAPOT R only
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(af(true, 0))
        );
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), 0);

        // A G-stage A/D write-back needs PMP S-store too; denial leaves the G PTE untouched.
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        ram.pte(H_G_L1 + 16, Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U));
        s.pmp.cfg_write(0, 0x19); // NAPOT R only
        let g_before = ram.read(H_G_L1 + 16, 8).unwrap();
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(af(true, 0))
        );
        assert_eq!(ram.read(H_G_L1 + 16, 8).unwrap(), g_before);
        assert_eq!(g_before & (PTE_A | PTE_D), 0);
    }

    #[test]
    fn two_stage_adue_and_background_privilege_rules() {
        // V=1: the VS first stage needs both menvcfg.ADUE and henvcfg.ADUE.
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        s.henvcfg = 0;
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(pf(true, 0))
        );
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), 0);
        s.henvcfg = HENVCFG_ADUE;
        s.menvcfg = 0;
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(pf(true, 0))
        );
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), 0);
        s.menvcfg = MENVCFG_ADUE;
        assert_eq!(tr_fault(&s, &mut ram, VA, AccessKind::Load), Ok(H_DATA));
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A);

        // G-stage ADUE is gated by menvcfg only; henvcfg.ADUE alone does not enable it.
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        ram.pte(H_G_L1 + 16, Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U));
        s.menvcfg = 0;
        s.henvcfg = HENVCFG_ADUE;
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(gpf(false, GPA_DATA >> 2))
        );
        assert_eq!(ram.read(H_G_L1 + 16, 8).unwrap() & (PTE_A | PTE_D), 0);
        s.menvcfg = MENVCFG_ADUE;
        assert_eq!(tr_fault(&s, &mut ram, VA, AccessKind::Load), Ok(H_DATA));
        assert_eq!(ram.read(H_G_L1 + 16, 8).unwrap() & (PTE_A | PTE_D), PTE_A);

        // Background MPRV+MPV: SUM and the VS first-stage ADUE source come from vsstatus and
        // menvcfg; henvcfg does not gate a background VS walk.
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W | PTE_U,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        s.vsatp = s.satp;
        s.satp = 0;
        s.virtual_enabled = false;
        s.mode = Privilege::Machine;
        s.mstatus = (1u64 << 11) | MSTATUS_MPRV | MSTATUS_MPV; // MPP=S, MPV=1
        s.henvcfg = 0;
        s.menvcfg = MENVCFG_ADUE;
        s.vsstatus = 0;
        assert_eq!(s.effective_data_priv(), (Privilege::Supervisor, true));
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(pf(true, 0))
        );
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), 0);
        // mstatus.SUM does not apply: the background two-stage access reads vsstatus.SUM.
        s.mstatus |= MSTATUS_SUM;
        assert_eq!(
            tr_fault(&s, &mut ram, VA, AccessKind::Load),
            Err(pf(true, 0))
        );
        s.vsstatus |= MSTATUS_SUM;
        assert_eq!(tr_fault(&s, &mut ram, VA, AccessKind::Load), Ok(H_DATA));
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A);
    }

    #[test]
    fn two_stage_debug_read_only_and_cache_invalidation() {
        // Debug read-only keeps the A/D checks but writes neither stage's A/D bits.
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_W | PTE_U,
        );
        let (p, virt) = s.effective_data_priv();
        let c = s.translation_context(p, virt);
        assert_eq!(
            translate_read_only(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Ok(H_DATA)
        );
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), 0);
        assert_eq!(ram.read(H_G_L1 + 8, 8).unwrap() & (PTE_A | PTE_D), 0);
        assert_eq!(ram.read(H_G_L1 + 16, 8).unwrap() & (PTE_A | PTE_D), 0);

        // Cached two-stage walk: A/D write-backs leave both stages' cached leaves usable.
        let mut ram = Ram::new();
        let s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_W | PTE_U,
        );
        let mut tlb = Tlb::new();
        assert_eq!(
            tr_cached_fault(&s, &mut tlb, &mut ram, VA, AccessKind::Load),
            Ok(H_DATA)
        );
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), PTE_A);
        assert_eq!(ram.read(H_G_L1 + 16, 8).unwrap() & (PTE_A | PTE_D), PTE_A);
        assert_eq!(tlb.stats().epoch_drops, 0);
        assert_eq!(
            tr_cached_fault(&s, &mut tlb, &mut ram, VA, AccessKind::Store),
            Ok(H_DATA)
        );
        assert_eq!(
            ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D),
            PTE_A | PTE_D
        );
        assert_eq!(
            ram.read(H_G_L1 + 16, 8).unwrap() & (PTE_A | PTE_D),
            PTE_A | PTE_D
        );
        assert_eq!(tlb.stats().epoch_drops, 0);
        assert!(tlb.stats().hits >= 2);

        // Rewriting a G-stage PTE bumps the epoch: the cached VS walk is dropped and redone.
        ram.poke_pte(
            H_G_L1 + 8,
            Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D),
        );
        assert_eq!(
            tr_cached_fault(&s, &mut tlb, &mut ram, VA, AccessKind::Load),
            Ok(H_DATA)
        );
        assert!(tlb.stats().epoch_drops > 0);

        // Rewriting the VS leaf remaps the guest with no fence.
        ram.poke_pte(
            H_VS_L0,
            Ram::leaf(GPA_ALT, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D),
        );
        assert_eq!(
            tr_cached_fault(&s, &mut tlb, &mut ram, VA, AccessKind::Load),
            Ok(H_ALT)
        );

        // A debug walk with henvcfg.ADUE clear faults and leaves the VS leaf untouched.
        let mut ram = Ram::new();
        let mut s = vs_world(
            &mut ram,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D,
        );
        s.henvcfg = 0;
        let (p, virt) = s.effective_data_priv();
        let c = s.translation_context(p, virt);
        assert_eq!(
            translate_read_only(&s, VA, 8, AccessKind::Load, c, &mut ram),
            Err(MmuError::PageFault)
        );
        assert_eq!(ram.read(H_VS_L0, 8).unwrap() & (PTE_A | PTE_D), 0);
    }

    #[test]
    fn gstage_sv39x4_widened_root_index_and_vs_superpage() {
        // Sv39x4 root index is 11 bits: bit 39 of the GPA selects root[512].
        let mut ram = Ram::new();
        ram.pte(H_VS_ROOT + 8, Ram::nonleaf(GPA_VS_L1));
        ram.pte(H_VS_L1, Ram::nonleaf(GPA_VS_L0));
        let high_gpa = 0x0080_0020_b000;
        ram.pte(
            H_VS_L0,
            Ram::leaf(high_gpa, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D),
        );
        let g_root = BASE + 0x10000;
        let g_l1 = BASE + 0x12000;
        ram.pte(g_root, Ram::nonleaf(g_l1));
        ram.pte(g_root + 512 * 8, Ram::nonleaf(g_l1));
        ram.pte(
            g_l1 + 8,
            Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D),
        );
        let mut s = h_state();
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.henvcfg = HENVCFG_ADUE;
        s.satp = (8u64 << 60) | ((GPA_VS_ROOT >> 12) & 0xffff_fffffff);
        s.hgatp = hgatp_val(H_VMID, g_root);
        assert_eq!(tr_fault(&s, &mut ram, VA, AccessKind::Load), Ok(H_DATA));

        // VS 2 MiB superpage: the leaf covers VA 0x20_0000.. and maps to GPA 0x20_0000..
        let mut ram = Ram::new();
        ram.pte(H_VS_ROOT, Ram::nonleaf(GPA_VS_L1));
        ram.pte(
            H_VS_L1 + 8,
            Ram::leaf(0x0020_0000, PTE_V | PTE_R | PTE_W | PTE_A | PTE_D),
        );
        ram.pte(H_G_ROOT, Ram::nonleaf(H_G_L1));
        ram.pte(
            H_G_L1 + 8,
            Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D),
        );
        ram.pte(
            H_G_L1 + 16,
            Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D),
        );
        let mut s = h_state();
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.henvcfg = HENVCFG_ADUE;
        s.satp = (8u64 << 60) | ((GPA_VS_ROOT >> 12) & 0xffff_fffffff);
        s.hgatp = hgatp_val(H_VMID, H_G_ROOT);
        assert_eq!(
            tr_fault(&s, &mut ram, 0x0020_0000 + 0x1234, AccessKind::Load),
            Ok(BASE + 0x1234)
        );

        // VS Bare (satp=0) with G-stage active: the VA is the GPA.
        let mut ram = Ram::new();
        ram.pte(H_G_ROOT, Ram::nonleaf(H_G_L1));
        ram.pte(
            H_G_L1 + 16,
            Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D),
        );
        let mut s = h_state();
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.henvcfg = HENVCFG_ADUE;
        s.satp = 0;
        s.hgatp = hgatp_val(H_VMID, H_G_ROOT);
        assert_eq!(
            tr_fault(&s, &mut ram, GPA_DATA + 0x40, AccessKind::Load),
            Ok(H_DATA + 0x40)
        );

        // Both stages Bare: identity plus the final PMP check in the original mode.
        let mut ram = Ram::new();
        let mut s = h_state();
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.satp = 0;
        s.hgatp = 0;
        assert_eq!(
            tr_fault(&s, &mut ram, BASE + 0x5000, AccessKind::Load),
            Ok(BASE + 0x5000)
        );
        s.pmp.cfg_write(0, 0x19); // NAPOT R only
        assert_eq!(
            tr_fault(&s, &mut ram, BASE + 0x5000, AccessKind::Load),
            Ok(BASE + 0x5000)
        );
        assert_eq!(
            tr_fault(&s, &mut ram, BASE + 0x5000, AccessKind::Store),
            Err(af(true, 0))
        );
    }

    /// Two-stage world for the differential test: VS 4 KiB leaves at two VAs, a VS 2 MiB
    /// superpage, a hole, and host first-stage tables for V=0 accesses.
    fn two_stage_diff_world(ram: &mut Ram) -> State {
        ram.pte(H_VS_ROOT, Ram::nonleaf(GPA_VS_L1));
        ram.pte(H_VS_ROOT + 8, Ram::nonleaf(GPA_VS_L1));
        ram.pte(H_VS_L1, Ram::nonleaf(GPA_VS_L0));
        ram.pte(H_VS_L1 + 8, Ram::leaf(0x0020_0000, PTE_V | PTE_R | PTE_W));
        ram.pte(H_VS_L0, Ram::leaf(GPA_DATA, PTE_V | PTE_R | PTE_W));
        ram.pte(H_VS_L0 + 8, Ram::leaf(GPA_ALT, PTE_V | PTE_R | PTE_W));
        ram.pte(H_G_ROOT, Ram::nonleaf(H_G_L1));
        ram.pte(H_G_L1 + 8, Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U));
        ram.pte(H_G_L1 + 16, Ram::leaf(BASE, PTE_V | PTE_R | PTE_W | PTE_U));
        // Host tables for V=0 first-stage accesses.
        ram.pte(ROOT + 8, Ram::nonleaf(L1));
        ram.pte(L1, Ram::nonleaf(L0));
        ram.pte(L0, Ram::leaf(DATA, PTE_V | PTE_R | PTE_W));
        ram.pte(ROOT, Ram::nonleaf(L1_SUPER));
        ram.pte(L1_SUPER, Ram::leaf(BASE, PTE_V | PTE_R | PTE_W));
        let mut s = h_state();
        s.satp = (8u64 << 60) | ((ROOT >> 12) & 0xffff_fffffff);
        s.vsatp = (8u64 << 60) | ((GPA_VS_ROOT >> 12) & 0xffff_fffffff);
        s.hgatp = hgatp_val(H_VMID, H_G_ROOT);
        s.virtual_enabled = true;
        s.mode = Privilege::Supervisor;
        s.henvcfg = HENVCFG_ADUE;
        s
    }

    /// The two-stage cache must be architecturally invisible: across a long randomized run
    /// mixing two-stage and host/background translations, unfenced page-table rewrites in
    /// both stages, status/ADUE changes and HFENCE/SFENCE, `translate_cached_fault` returns
    /// exactly `translate_fault`'s result (fault kind, flags and guest-physical address
    /// included) and leaves a byte-identical memory image.
    #[test]
    fn two_stage_cached_walker_is_bit_identical_to_the_uncached_reference() {
        let mut plain = Ram::new();
        let mut cached = Ram::new();
        let mut s_plain = two_stage_diff_world(&mut plain);
        let mut s_cached = two_stage_diff_world(&mut cached);
        assert_eq!(plain.bytes, cached.bytes);
        let mut tlb = Tlb::new();
        let mut rng = Rng(0x2A57_7A9E_5B0C_1D3F);

        let vas = [
            VA,
            VA + 0x1000,
            VA + 0x0020_0000,
            0x0020_0000 + 0x40,
            0x0020_8000,
            HOLE_VA,
            0x0000_0040_0000_0000,
        ];
        let gpas = [GPA_DATA, GPA_ALT, GPA_VS_ROOT, 0x0020_0000];
        let ptes = [
            H_VS_ROOT,
            H_VS_ROOT + 8,
            H_VS_L1,
            H_VS_L1 + 8,
            H_VS_L0,
            H_VS_L0 + 8,
            H_G_ROOT,
            H_G_L1 + 8,
            H_G_L1 + 16,
        ];
        let accesses = [AccessKind::Load, AccessKind::Store, AccessKind::Fetch];
        let flags_pool = [
            0u64,
            PTE_V,
            PTE_V | PTE_R,
            PTE_V | PTE_R | PTE_W,
            PTE_V | PTE_R | PTE_W | PTE_U,
            PTE_V | PTE_R | PTE_X,
            PTE_V | PTE_R | PTE_W | PTE_X | PTE_A | PTE_D,
            PTE_V | PTE_R | PTE_U,
            PTE_V | PTE_R | PTE_W | PTE_A | PTE_D,
            PTE_V | PTE_W,
        ];
        let rand_status = |r: &mut Rng| -> u64 {
            let mut v = 0;
            if r.below(2) == 0 {
                v |= MSTATUS_SUM;
            }
            if r.below(2) == 0 {
                v |= MSTATUS_MXR;
            }
            v
        };

        for step in 0..4000usize {
            match rng.below(12) {
                // Translate one access in both worlds and compare result and memory.
                op if op < 6 => {
                    let va = vas[rng.below(vas.len())];
                    let access = accesses[rng.below(accesses.len())];
                    let size = 1u64 << rng.below(4);
                    let (p1, v1) = s_plain.effective_data_priv();
                    let (p2, v2) = s_cached.effective_data_priv();
                    let c1 = s_plain.translation_context(p1, v1);
                    let c2 = s_cached.translation_context(p2, v2);
                    let a = translate_fault(&s_plain, va, size, access, c1, &mut plain);
                    let b = translate_cached_fault(
                        &s_cached,
                        &mut tlb,
                        va,
                        size,
                        access,
                        c2,
                        &mut cached,
                    );
                    assert_eq!(
                        a, b,
                        "step {step}: va={va:#x} {access:?} size={size} {p1:?}/{v1}"
                    );
                    assert_eq!(plain.bytes, cached.bytes, "step {step}: memory diverged");
                }
                // Rewrite one page-table entry in both worlds with no fence anywhere.
                op if op < 8 => {
                    let addr = ptes[rng.below(ptes.len())];
                    let value = match rng.below(12) {
                        0 if addr == H_VS_ROOT || addr == H_VS_ROOT + 8 => Ram::nonleaf(GPA_VS_L1),
                        1 if addr == H_VS_L1 || addr == H_VS_L1 + 8 => Ram::nonleaf(GPA_VS_L0),
                        2 if addr == H_G_ROOT || addr == H_G_L1 + 8 || addr == H_G_L1 + 16 => {
                            Ram::nonleaf(H_G_L1)
                        }
                        3 if (H_G_ROOT..=H_G_L1 + 24).contains(&addr) => {
                            Ram::nonleaf(BASE + 0x30000)
                        }
                        _ => {
                            let pa = if addr >= H_G_ROOT {
                                [BASE, 0x8020_0000][rng.below(2)]
                            } else if addr == H_VS_ROOT || addr == H_VS_ROOT + 8 {
                                [GPA_DATA, GPA_ALT, GPA_VS_L1][rng.below(3)]
                            } else {
                                [GPA_DATA, GPA_ALT, 0x0080_0020_b000][rng.below(3)]
                            };
                            Ram::leaf(pa, flags_pool[rng.below(flags_pool.len())])
                        }
                    };
                    plain.poke_pte(addr, value);
                    cached.poke_pte(addr, value);
                }
                // Switch privilege/V mode, ADUE bits and status in both worlds identically.
                op if op < 10 => {
                    let scenario = rng.below(6);
                    let vmid = rng.next() & 3;
                    let asid = (rng.next() & 0xf) << 44;
                    let mpp = if rng.below(2) == 0 { 1u64 << 11 } else { 0 };
                    let sum_mxr = rand_status(&mut rng);
                    let vs_bits = rand_status(&mut rng);
                    let hs_bits = rand_status(&mut rng);
                    let adue_m = rng.below(4) != 0;
                    let adue_h = rng.below(2) == 0;
                    for s in [&mut s_plain, &mut s_cached] {
                        s.menvcfg = if adue_m { MENVCFG_ADUE } else { 0 };
                        s.henvcfg = if adue_h { HENVCFG_ADUE } else { 0 };
                        s.mstatus_hs = hs_bits;
                        s.vsstatus = vs_bits;
                        match scenario {
                            0 => {
                                s.virtual_enabled = true;
                                s.mode = if mpp == 0 {
                                    Privilege::User
                                } else {
                                    Privilege::Supervisor
                                };
                                s.satp =
                                    (8u64 << 60) | asid | ((GPA_VS_ROOT >> 12) & 0xffff_fffffff);
                                s.vsatp = 0;
                                s.hgatp = hgatp_val(vmid, H_G_ROOT);
                                s.mstatus = sum_mxr;
                            }
                            1 => {
                                s.virtual_enabled = false;
                                s.mode = if mpp == 0 {
                                    Privilege::User
                                } else {
                                    Privilege::Supervisor
                                };
                                s.satp = (8u64 << 60) | asid | ((ROOT >> 12) & 0xffff_fffffff);
                                s.hgatp = 0;
                                s.mstatus = sum_mxr;
                            }
                            2 => {
                                s.virtual_enabled = false;
                                s.mode = Privilege::Machine;
                                s.mstatus = mpp | MSTATUS_MPRV | MSTATUS_MPV | sum_mxr;
                                s.satp = 0;
                                s.vsatp =
                                    (8u64 << 60) | asid | ((GPA_VS_ROOT >> 12) & 0xffff_fffffff);
                                s.hgatp = hgatp_val(vmid, H_G_ROOT);
                            }
                            3 => {
                                s.virtual_enabled = false;
                                s.mode = Privilege::Machine;
                                s.mstatus = sum_mxr;
                                s.satp = (8u64 << 60) | asid | ((ROOT >> 12) & 0xffff_fffffff);
                                s.hgatp = 0;
                            }
                            4 => {
                                s.virtual_enabled = true;
                                s.mode = if mpp == 0 {
                                    Privilege::User
                                } else {
                                    Privilege::Supervisor
                                };
                                s.satp = 0;
                                s.vsatp = 0;
                                s.hgatp = hgatp_val(vmid, H_G_ROOT);
                                s.mstatus = sum_mxr;
                            }
                            _ => {
                                s.virtual_enabled = false;
                                s.mode = Privilege::Machine;
                                s.mstatus = mpp | MSTATUS_MPRV | MSTATUS_MPV | sum_mxr;
                                s.satp = 0;
                                s.vsatp = 0;
                                s.hgatp = hgatp_val(vmid, H_G_ROOT);
                            }
                        }
                    }
                }
                // A scoped or full HFENCE.VVMA / HFENCE.GVMA / SFENCE.VMA / flush.
                _ => {
                    let vmid = (rng.next() & 3) as u16;
                    let addr_va = (rng.below(2) == 0).then_some(vas[rng.below(vas.len())]);
                    let addr_gpa = (rng.below(2) == 0).then_some(gpas[rng.below(gpas.len())]);
                    let asid = (rng.below(2) == 0).then_some((rng.next() & 0xf) as u16);
                    let vmid_scope = (rng.below(2) == 0).then_some((rng.next() & 3) as u16);
                    match rng.below(5) {
                        0 => tlb.hfence_vvma(vmid, addr_va, asid),
                        1 => tlb.hfence_gvma(addr_gpa, vmid_scope),
                        2 => tlb.sfence_guest(vmid, addr_va, asid),
                        3 => tlb.sfence(addr_va, asid),
                        _ => tlb.flush(),
                    }
                }
            }
        }
        assert_eq!(plain.bytes, cached.bytes, "final memory image diverged");
        let stats = tlb.stats();
        assert!(stats.hits > 20, "cache never hit: {stats:?}");
        assert!(stats.walks > 20, "cache never missed: {stats:?}");
        assert!(
            stats.epoch_drops > 20,
            "unfenced PTE rewrites never invalidated: {stats:?}"
        );
    }
}
