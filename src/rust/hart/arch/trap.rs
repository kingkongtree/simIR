// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Synchronous trap causes and the Trap record carried to trap entry.
//!
//! Numeric codes follow the RISC-V privileged spec; using an enum keeps magic numbers out of
//! the fetch/execute paths and makes traces/exploration readable. Causes cover M/HS/VS modes
//! and delegation; `mmu_fault_cause` maps a translation failure onto its page, guest-page
//! or access fault.

use ir::event::AccessKind;
use isa::Privilege;

use crate::mmu::MmuFaultKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u64)]
pub enum TrapCause {
    InstructionMisaligned = 0,
    InstructionAccess = 1,
    IllegalInstruction = 2,
    Breakpoint = 3,
    LoadMisaligned = 4,
    LoadAccess = 5,
    StoreMisaligned = 6,
    StoreAccess = 7,
    EcallFromU = 8,
    EcallFromS = 9,
    EcallFromVS = 10,
    EcallFromM = 11,
    InstructionPageFault = 12,
    LoadPageFault = 13,
    StorePageFault = 15,
    InstructionGuestPageFault = 20,
    LoadGuestPageFault = 21,
    VirtualInstruction = 22,
    StoreGuestPageFault = 23,
}

impl TrapCause {
    pub const fn code(self) -> u64 {
        self as u64
    }

    pub const fn name(self) -> &'static str {
        match self {
            TrapCause::InstructionMisaligned => "instruction-misaligned",
            TrapCause::InstructionAccess => "instruction-access",
            TrapCause::IllegalInstruction => "illegal-instruction",
            TrapCause::Breakpoint => "breakpoint",
            TrapCause::LoadMisaligned => "load-misaligned",
            TrapCause::LoadAccess => "load-access",
            TrapCause::StoreMisaligned => "store-misaligned",
            TrapCause::StoreAccess => "store-access",
            TrapCause::EcallFromU => "ecall-from-u",
            TrapCause::EcallFromS => "ecall-from-s",
            TrapCause::EcallFromVS => "ecall-from-vs",
            TrapCause::EcallFromM => "ecall-from-m",
            TrapCause::InstructionPageFault => "instruction-page-fault",
            TrapCause::LoadPageFault => "load-page-fault",
            TrapCause::StorePageFault => "store-page-fault",
            TrapCause::InstructionGuestPageFault => "instruction-guest-page-fault",
            TrapCause::LoadGuestPageFault => "load-guest-page-fault",
            TrapCause::VirtualInstruction => "virtual-instruction",
            TrapCause::StoreGuestPageFault => "store-guest-page-fault",
        }
    }

    pub const fn ecall(mode: Privilege) -> Self {
        match mode {
            Privilege::User => TrapCause::EcallFromU,
            Privilege::Supervisor => TrapCause::EcallFromS,
            Privilege::Machine => TrapCause::EcallFromM,
        }
    }

    /// ECALL cause with hypervisor context: a VS-mode ECALL reports cause 10.
    pub const fn ecall_in(mode: Privilege, virt: bool) -> Self {
        match mode {
            Privilege::User => TrapCause::EcallFromU,
            Privilege::Supervisor if virt => TrapCause::EcallFromVS,
            Privilege::Supervisor => TrapCause::EcallFromS,
            Privilege::Machine => TrapCause::EcallFromM,
        }
    }
}

/// Map an MMU fault class and access kind onto the architectural synchronous cause
/// (QEMU raise_mmu_exception: a two-stage failure is a guest-page fault, a PMP/PMA denial is
/// an access fault, and any remaining translation failure is a page fault).
pub(crate) fn mmu_fault_cause(access: AccessKind, kind: MmuFaultKind) -> TrapCause {
    match (access, kind) {
        (AccessKind::Fetch, MmuFaultKind::Page) => TrapCause::InstructionPageFault,
        (AccessKind::Fetch, MmuFaultKind::GuestPage) => TrapCause::InstructionGuestPageFault,
        (AccessKind::Fetch, MmuFaultKind::Access) => TrapCause::InstructionAccess,
        (AccessKind::Load, MmuFaultKind::Page) => TrapCause::LoadPageFault,
        (AccessKind::Load, MmuFaultKind::GuestPage) => TrapCause::LoadGuestPageFault,
        (AccessKind::Load, MmuFaultKind::Access) => TrapCause::LoadAccess,
        (AccessKind::Store, MmuFaultKind::Page) => TrapCause::StorePageFault,
        (AccessKind::Store, MmuFaultKind::GuestPage) => TrapCause::StoreGuestPageFault,
        (AccessKind::Store, MmuFaultKind::Access) => TrapCause::StoreAccess,
    }
}

/// One synchronous trap awaiting entry: cause, faulting value, and instruction PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trap {
    pub cause: TrapCause,
    pub tval: u64,
    pub epc: u64,
}

impl Trap {
    pub const fn new(cause: TrapCause, tval: u64, epc: u64) -> Self {
        Self { cause, tval, epc }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cause_codes_matcprivileged_spec() {
        assert_eq!(TrapCause::InstructionMisaligned.code(), 0);
        assert_eq!(TrapCause::InstructionAccess.code(), 1);
        assert_eq!(TrapCause::IllegalInstruction.code(), 2);
        assert_eq!(TrapCause::Breakpoint.code(), 3);
        assert_eq!(TrapCause::LoadAccess.code(), 5);
        assert_eq!(TrapCause::StoreAccess.code(), 7);
        assert_eq!(TrapCause::EcallFromU.code(), 8);
        assert_eq!(TrapCause::EcallFromS.code(), 9);
        assert_eq!(TrapCause::EcallFromVS.code(), 10);
        assert_eq!(TrapCause::EcallFromM.code(), 11);
        assert_eq!(TrapCause::InstructionGuestPageFault.code(), 20);
        assert_eq!(TrapCause::LoadGuestPageFault.code(), 21);
        assert_eq!(TrapCause::VirtualInstruction.code(), 22);
        assert_eq!(TrapCause::StoreGuestPageFault.code(), 23);
    }

    #[test]
    fn ecall_cause_depends_on_privilege() {
        assert_eq!(TrapCause::ecall(Privilege::User), TrapCause::EcallFromU);
        assert_eq!(
            TrapCause::ecall(Privilege::Supervisor),
            TrapCause::EcallFromS
        );
        assert_eq!(TrapCause::ecall(Privilege::Machine), TrapCause::EcallFromM);
        assert_eq!(
            TrapCause::ecall_in(Privilege::Supervisor, true),
            TrapCause::EcallFromVS
        );
        assert_eq!(
            TrapCause::ecall_in(Privilege::Supervisor, false),
            TrapCause::EcallFromS
        );
        assert_eq!(
            TrapCause::ecall_in(Privilege::User, true),
            TrapCause::EcallFromU
        );
    }
}
