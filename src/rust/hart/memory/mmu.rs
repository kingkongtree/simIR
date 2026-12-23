//! Sv39/Sv48/Sv57 page-table walk with A/D updates and PMP checks.
//!
//! C4 implemented Sv39 and Sv48; C5-BOOT adds Sv57 (5 levels, 57-bit canonical VAs). The
//! frozen C4/C5 QEMU oracle has
//! `svadu=false` and no `svade` extension, so QEMU's effective `ADUE` is true: C4 models
//! hardware A/D updates by writing the PTE back (with a PMP S-mode store check), and raises
//! page faults for invalid/misaligned/forbidden PTEs. PMP/PMA failures during a walk or on
//! the final physical access become access faults; translation failures become page faults,
//! matching QEMU's `raise_mmu_exception` mapping. The effective privilege (MPRV) and
//! SUM/MXR are applied here; paging is active only for S/U effective modes and a non-Bare
//! `satp` mode. Page-table walks themselves run as S-mode physical accesses. The X2 profile
//! enables Svadu (ADR 0017): `menvcfg.ADUE` then gates the hardware update and a missing A
//! (or D on a store) raises a page fault without writing the PTE back.
//!
//! H hooks: the context type is accepted but only `TranslationStage::FirstStage` executes in
//! C4. Two-stage translation is the H-track; no H code is reached.

use ir::event::AccessKind;
use isa::{Extension, Privilege};

use crate::bus::Bus;
use crate::csr::{MENVCFG_ADUE, MSTATUS_MXR, MSTATUS_SUM};
use crate::hooks::{TranslationContext, TranslationStage};
use crate::pmp::{Pmp, PmpAccess};
use crate::state::State;
use crate::tlb::Tlb;

pub const PGSHIFT: u64 = 12;
const PTE_SIZE: u64 = 8;

const PTE_V: u64 = 1 << 0;
const PTE_R: u64 = 1 << 1;
const PTE_W: u64 = 1 << 2;
const PTE_X: u64 = 1 << 3;
const PTE_U: u64 = 1 << 4;
const PTE_A: u64 = 1 << 6;
const PTE_D: u64 = 1 << 7;
/// Sv39/Sv48/Sv57 without Svpbmt/Svnapot/Svrs: bits 63..54 are reserved (and must be zero).
const PTE_RESERVED: u64 = 0xffc0_0000_0000_0000;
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

/// Active translation mode from satp.MODE. C5-BOOT accepts Bare/Sv39/Sv48/Sv57; other values are
/// rejected by satp WARL and treated as a page fault defensively.
pub(crate) fn satp_mode(satp: u64) -> u64 {
    (satp >> 60) & 0xf
}

pub(crate) fn satp_ppn(satp: u64) -> u64 {
    satp & ((1u64 << 44) - 1)
}

pub(crate) fn satp_asid(satp: u64) -> u16 {
    ((satp >> 44) & 0xffff) as u16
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
    translate_inner(state, va, size, access, ctx, bus, true)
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
    translate_inner(state, va, size, access, ctx, bus, false)
}

/// Translate through the per-hart TLB. Architecturally identical to the uncached reference
/// walker: only the PTE reads are elided, and only while no watched page-table page has been
/// written since the leaf was cached.
///
/// For M-mode effective privilege or satp=Bare this is the identity mapping behind a PMP
/// check. For S/U it consults the cache, walks on a miss, applies SUM/MXR and the required
/// access, writes back A/D, and PMP-checks the final physical access.
pub(crate) fn translate_cached(
    state: &State,
    tlb: &mut Tlb,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
) -> Result<u64, MmuError> {
    let (levels, va_bits) = match classify(state, ctx)? {
        Entry::Identity => return identity(state, va, size, access, ctx),
        Entry::Paging { levels, va_bits } => (levels, va_bits),
    };
    if !canonical(va, va_bits) {
        return Err(MmuError::PageFault);
    }
    let vpn = va >> PGSHIFT;
    let satp = state.satp;
    let epoch = bus.tlb_epoch();
    let (index, mut leaf) = match tlb.lookup(satp, vpn, levels, epoch) {
        Some(hit) => hit,
        None => {
            let walk = walk_leaf(state, va, levels, bus)?;
            // Every PTE on the path is a fact the cached leaf depends on, not just the leaf
            // itself: rewriting a non-leaf changes the mapping too.
            for addr in walk.pte_addrs.iter().take(walk.len) {
                bus.watch_pte_page(addr >> PGSHIFT);
            }
            (tlb.insert(satp, vpn, epoch, walk.leaf), walk.leaf)
        }
    };
    let before = leaf.pte;
    let pa = resolve_leaf(state, &mut leaf, va, size, access, ctx, bus, true)?;
    if leaf.pte != before {
        // A hardware A/D write-back changed the leaf in memory; converge the cached copy.
        tlb.update_pte(index, leaf.pte);
    }
    Ok(pa)
}

/// The leaf of one page-table walk: everything needed to finish a translation. Permissions,
/// PMP and the A/D write-back are applied to this by [`resolve_leaf`] so the cached and the
/// uncached path share one implementation of the architectural rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Leaf {
    /// Raw leaf PTE value; `resolve_leaf` refreshes it after a hardware A/D write-back.
    pub(crate) pte: u64,
    /// Physical address of the leaf PTE, i.e. the A/D write-back target.
    pub(crate) pte_addr: u64,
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

/// Whether paging applies, and with what geometry.
enum Entry {
    /// Identity mapping: only the PMP check applies (M-mode effective privilege or Bare).
    Identity,
    /// Paging active: level count and canonical VA width in bits.
    Paging { levels: u64, va_bits: u64 },
}

fn classify(state: &State, ctx: TranslationContext) -> Result<Entry, MmuError> {
    if ctx.stage != TranslationStage::FirstStage {
        // Two-stage translation is reserved for the H-track; fail closed if ever reached.
        return Err(MmuError::PageFault);
    }
    let mode = satp_mode(state.satp);
    if ctx.privilege == Privilege::Machine || mode == 0 {
        return Ok(Entry::Identity);
    }
    let (levels, va_bits) = match mode {
        8 => (3, 39),  // Sv39
        9 => (4, 48),  // Sv48
        10 => (5, 57), // Sv57 (C5-BOOT)
        _ => return Err(MmuError::PageFault),
    };
    Ok(Entry::Paging { levels, va_bits })
}

fn identity(
    state: &State,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
) -> Result<u64, MmuError> {
    if pmp_check(&state.pmp, va, size, pmp_access(access), ctx.privilege) {
        Ok(va)
    } else {
        Err(MmuError::AccessFault)
    }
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

/// Walk the page table down to the leaf PTE. Implicit PTE reads are S-mode physical accesses
/// subject to PMP (QEMU parity); PMA/transaction failures and PMP denials are access faults,
/// everything else about an unusable PTE is a page fault.
fn walk_leaf(state: &State, va: u64, levels: u64, bus: &mut impl Bus) -> Result<Walk, MmuError> {
    let mut base = satp_ppn(state.satp) << PGSHIFT;
    let mut pte_addrs = [0u64; MAX_LEVELS];
    for level in 0..levels {
        let ptshift = (levels - 1 - level) * 9;
        let idx = (va >> (PGSHIFT + ptshift)) & 0x1ff;
        let pte_addr = base + idx * PTE_SIZE;
        pte_addrs[level as usize] = pte_addr;

        if !pmp_check(
            &state.pmp,
            pte_addr,
            PTE_SIZE,
            PmpAccess::Load,
            Privilege::Supervisor,
        ) {
            return Err(MmuError::AccessFault);
        }
        let pte = match bus.read(pte_addr, 8) {
            Ok(v) => v,
            // QEMU maps PTE PMA/transaction failures to an access fault.
            Err(_) => return Err(MmuError::AccessFault),
        };
        if pte & PTE_RESERVED != 0 || pte & PTE_V == 0 {
            return Err(MmuError::PageFault);
        }
        let rwx = pte & (PTE_R | PTE_W | PTE_X);
        if rwx == 0 {
            // Non-leaf PTE: D/A/U are reserved here.
            if pte & (PTE_D | PTE_A | PTE_U) != 0 {
                return Err(MmuError::PageFault);
            }
            let ppn = (pte >> 10) & PTE_PPN_MASK;
            base = ppn << PGSHIFT;
            continue;
        }

        // Leaf PTE.
        let ppn = (pte >> 10) & PTE_PPN_MASK;
        if ptshift > 0 && (ppn & ((1u64 << ptshift) - 1)) != 0 {
            return Err(MmuError::PageFault); // misaligned superpage
        }
        return Ok(Walk {
            leaf: Leaf {
                pte,
                pte_addr,
                shift: ptshift,
            },
            pte_addrs,
            len: level as usize + 1,
        });
    }
    Err(MmuError::PageFault)
}

/// Apply the permission, SUM/MXR, A/D and final PMP rules to a walked (or cached) leaf and
/// produce the physical address. `leaf.pte` is refreshed when A/D is written back.
#[allow(clippy::too_many_arguments)]
fn resolve_leaf(
    state: &State,
    leaf: &mut Leaf,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
    update_ad: bool,
) -> Result<u64, MmuError> {
    let pte = leaf.pte;
    let rwx = pte & (PTE_R | PTE_W | PTE_X);
    // Only W without R is reserved; R|W|X is legal while W|X without R is reserved (Linux maps
    // its early kernel image PAGE_KERNEL_EXEC = R|W|X; QEMU executes it, and C4's earlier W|X
    // rejection was an over-restriction discovered by the C5-BOOT Linux bring-up).
    if rwx & PTE_W != 0 && rwx & PTE_R == 0 {
        return Err(MmuError::PageFault);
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
        if state.mstatus & MSTATUS_MXR != 0 {
            prot |= 1;
        }
    }
    let is_user_page = pte & PTE_U != 0;
    if is_user_page {
        if ctx.privilege != Privilege::User {
            if state.mstatus & MSTATUS_SUM == 0 {
                return Err(MmuError::PageFault);
            }
            // SUM permits read/write, never execute from U pages.
            prot &= 1 | 2;
        }
    } else if ctx.privilege == Privilege::User {
        return Err(MmuError::PageFault);
    }
    let needed = match access {
        AccessKind::Fetch => 4,
        AccessKind::Load => 1,
        AccessKind::Store => 2,
    };
    if prot & needed == 0 {
        return Err(MmuError::PageFault);
    }

    // Hardware A/D update. QEMU's adue = svadu ? menvcfg.ADUE : !svade; simIR has no svade,
    // so frozen/C5 and X1 profiles (no Svadu) keep ADUE effectively true, while X2 gates
    // updates on menvcfg.ADUE. With ADUE=0, missing A (or D on a store) faults without
    // touching the PTE. QEMU checks this before is_debug, so debug walks fault too.
    let adue = if state.profile.contains(Extension::Svadu) {
        state.menvcfg & MENVCFG_ADUE != 0
    } else {
        true
    };
    if !adue && (pte & PTE_A == 0 || (access == AccessKind::Store && pte & PTE_D == 0)) {
        return Err(MmuError::PageFault);
    }
    // The debugger's read-only walk skips the write-back so a peek never mutates RAM.
    let updated = pte
        | PTE_A
        | if access == AccessKind::Store {
            PTE_D
        } else {
            0
        };
    if update_ad && adue && updated != pte {
        if !pmp_check(
            &state.pmp,
            leaf.pte_addr,
            PTE_SIZE,
            PmpAccess::Store,
            Privilege::Supervisor,
        ) {
            return Err(MmuError::AccessFault);
        }
        // `write_pte` marks this as a translator-internal store: it must not invalidate the
        // cache, because the value written is derived from the cached PTE and only sets A/D,
        // which no cached translation fact depends on.
        if bus.write_pte(leaf.pte_addr, 8, updated).is_err() {
            // A PTE in non-RAM/read-only memory cannot be updated: page fault (QEMU).
            return Err(MmuError::PageFault);
        }
        leaf.pte = updated;
    }

    let ppn = (leaf.pte >> 10) & PTE_PPN_MASK;
    let vpn = va >> PGSHIFT;
    let mask = if leaf.shift == 0 {
        0
    } else {
        (1u64 << leaf.shift) - 1
    };
    let paddr = (((ppn & !mask) | (vpn & mask)) << PGSHIFT) | (va & 0xfff);
    if !pmp_check(&state.pmp, paddr, size, pmp_access(access), ctx.privilege) {
        return Err(MmuError::AccessFault);
    }
    Ok(paddr)
}

fn translate_inner(
    state: &State,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
    update_ad: bool,
) -> Result<u64, MmuError> {
    let (levels, va_bits) = match classify(state, ctx)? {
        Entry::Identity => return identity(state, va, size, access, ctx),
        Entry::Paging { levels, va_bits } => (levels, va_bits),
    };
    if !canonical(va, va_bits) {
        return Err(MmuError::PageFault);
    }
    let walk = walk_leaf(state, va, levels, bus)?;
    let mut leaf = walk.leaf;
    resolve_leaf(state, &mut leaf, va, size, access, ctx, bus, update_ad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::BusError;
    use crate::csr::{MSTATUS_MPRV, MSTATUS_MXR, MSTATUS_SUM};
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
                bytes: vec![0; 0x8000],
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
        fn fetch_half(&self, pc: u64) -> Result<u16, BusError> {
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
        s.translation_context(p)
    }

    fn tr(s: &State, ram: &mut Ram, va: u64, access: AccessKind) -> Result<u64, MmuError> {
        let p = s.effective_data_priv();
        translate(s, va, 8, access, ctx(s, p), ram)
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
        assert_eq!(s.effective_data_priv(), Privilege::Supervisor);
        s.mstatus = MSTATUS_MPRV; // MPP=U
        assert_eq!(s.effective_data_priv(), Privilege::User);
        s.mstatus = 0;
        assert_eq!(s.effective_data_priv(), Privilege::Machine);
        // In S mode MPRV has no effect (it also cannot normally be set there).
        s.mode = Privilege::Supervisor;
        s.mstatus = MSTATUS_MPRV; // MPP=U
        assert_eq!(s.effective_data_priv(), Privilege::Supervisor);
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

    fn x2_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu()
    }

    fn map_leaf_adue(ram: &mut Ram, flags: u64, adue: bool) -> State {
        let mut s = map_leaf(ram, flags);
        s.profile = x2_profile();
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
                    let c1 = s_plain.translation_context(priv_mode);
                    let c2 = s_cached.translation_context(priv_mode);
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
}
