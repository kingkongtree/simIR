//! Synchronous trap causes and the Trap record carried to trap entry.
//!
//! Numeric codes follow the RISC-V privileged spec; using an enum keeps magic numbers out of
//! the fetch/execute paths and makes traces/teaching readable. C1 implements M-mode trap
//! entry only; page-fault variants are reserved for the MMU cycle.

use isa::Privilege;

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
    EcallFromM = 11,
    InstructionPageFault = 12,
    LoadPageFault = 13,
    StorePageFault = 15,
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
            TrapCause::EcallFromM => "ecall-from-m",
            TrapCause::InstructionPageFault => "instruction-page-fault",
            TrapCause::LoadPageFault => "load-page-fault",
            TrapCause::StorePageFault => "store-page-fault",
        }
    }

    pub const fn ecall(mode: Privilege) -> Self {
        match mode {
            Privilege::User => TrapCause::EcallFromU,
            Privilege::Supervisor => TrapCause::EcallFromS,
            Privilege::Machine => TrapCause::EcallFromM,
        }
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
    fn cause_codes_match_privileged_spec() {
        assert_eq!(TrapCause::InstructionMisaligned.code(), 0);
        assert_eq!(TrapCause::InstructionAccess.code(), 1);
        assert_eq!(TrapCause::IllegalInstruction.code(), 2);
        assert_eq!(TrapCause::Breakpoint.code(), 3);
        assert_eq!(TrapCause::LoadAccess.code(), 5);
        assert_eq!(TrapCause::StoreAccess.code(), 7);
        assert_eq!(TrapCause::EcallFromU.code(), 8);
        assert_eq!(TrapCause::EcallFromS.code(), 9);
        assert_eq!(TrapCause::EcallFromM.code(), 11);
    }

    #[test]
    fn ecall_cause_depends_on_privilege() {
        assert_eq!(TrapCause::ecall(Privilege::User), TrapCause::EcallFromU);
        assert_eq!(
            TrapCause::ecall(Privilege::Supervisor),
            TrapCause::EcallFromS
        );
        assert_eq!(TrapCause::ecall(Privilege::Machine), TrapCause::EcallFromM);
    }
}
