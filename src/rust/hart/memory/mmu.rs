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
//! `satp` mode. Page-table walks themselves run as S-mode physical accesses.
//!
//! H hooks: the context type is accepted but only `TranslationStage::FirstStage` executes in
//! C4. Two-stage translation is the H-track; no H code is reached.

use ir::event::AccessKind;
use isa::Privilege;

use crate::bus::Bus;
use crate::csr::{MSTATUS_MXR, MSTATUS_SUM};
use crate::hooks::{TranslationContext, TranslationStage};
use crate::pmp::{Pmp, PmpAccess};
use crate::state::State;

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

/// Translate one virtual access to a physical address. For M-mode effective privilege or
/// satp=Bare, returns the physical address after the PMP check. For S/U, walks the page
/// table (PMP-checked as S-mode physical accesses), applies SUM/MXR and updates A/D.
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
/// [`translate`], but never writes A/D bits back into page tables (a debugger read must not
/// mutate guest memory).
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

fn translate_inner(
    state: &State,
    va: u64,
    size: u64,
    access: AccessKind,
    ctx: TranslationContext,
    bus: &mut impl Bus,
    update_ad: bool,
) -> Result<u64, MmuError> {
    if ctx.stage != TranslationStage::FirstStage {
        // Two-stage translation is reserved for the H-track; fail closed if ever reached.
        return Err(MmuError::PageFault);
    }
    let mode = satp_mode(state.satp);
    if ctx.privilege == Privilege::Machine || mode == 0 {
        return if pmp_check(&state.pmp, va, size, pmp_access(access), ctx.privilege) {
            Ok(va)
        } else {
            Err(MmuError::AccessFault)
        };
    }

    let (levels, va_bits): (u64, u64) = match mode {
        8 => (3, 39),  // Sv39
        9 => (4, 48),  // Sv48
        10 => (5, 57), // Sv57 (C5-BOOT)
        _ => return Err(MmuError::PageFault),
    };
    // Canonical VA check: bits above va_bits-1 must all equal the sign bit.
    let high = va >> va_bits;
    let sign = (va >> (va_bits - 1)) & 1;
    let expected_high = if sign == 1 {
        (1u64 << (64 - va_bits)) - 1
    } else {
        0
    };
    if high != expected_high {
        return Err(MmuError::PageFault);
    }

    let mut base = satp_ppn(state.satp) << PGSHIFT;
    let vpn = va >> PGSHIFT;
    for level in 0..levels {
        let ptshift = (levels - 1 - level) * 9;
        let idx = (va >> (PGSHIFT + ptshift)) & 0x1ff;
        let pte_addr = base + idx * PTE_SIZE;

        // Implicit PTE reads are S-mode physical accesses, subject to PMP (QEMU parity).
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

        // Hardware A/D update (QEMU adue = !svade with svadu off in the frozen oracle).
        // The debugger's read-only walk skips the write-back so a peek never mutates RAM.
        let updated = pte
            | PTE_A
            | if access == AccessKind::Store {
                PTE_D
            } else {
                0
            };
        if update_ad && updated != pte {
            if !pmp_check(
                &state.pmp,
                pte_addr,
                PTE_SIZE,
                PmpAccess::Store,
                Privilege::Supervisor,
            ) {
                return Err(MmuError::AccessFault);
            }
            if bus.write(pte_addr, 8, updated).is_err() {
                // A PTE in non-RAM/read-only memory cannot be updated: page fault (QEMU).
                return Err(MmuError::PageFault);
            }
        }

        let mask = if ptshift == 0 {
            0
        } else {
            (1u64 << ptshift) - 1
        };
        let paddr = (((ppn & !mask) | (vpn & mask)) << PGSHIFT) | (va & 0xfff);
        if !pmp_check(&state.pmp, paddr, size, pmp_access(access), ctx.privilege) {
            return Err(MmuError::AccessFault);
        }
        return Ok(paddr);
    }
    Err(MmuError::PageFault)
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
    }

    impl Ram {
        fn new() -> Self {
            Self {
                bytes: vec![0; 0x8000],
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
            Ok(())
        }
        fn memory_attrs(&self, _addr: u64) -> MemoryAttrs {
            MemoryAttrs::ram()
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
}
