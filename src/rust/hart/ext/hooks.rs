//! Typed hooks for future RISC-V H (two-stage translation / virtual interrupts).
//!
//! C4 implements S/U privilege, Sv39/Sv48 and PMP only. H behavior, H CSRs and two-stage
//! translation are the H-track (after C4); this module records the interfaces those features
//! will plug into, so C4's MMU/CSR/trap code does not assume an M-only world. No code in C4
//! executes a two-stage walk or injects a virtual interrupt.

use isa::Privilege;

/// Translation context passed to the MMU. C4 constructs only first-stage contexts; the
/// H-track will add two-stage contexts and populate `vmid`/`stage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranslationContext {
    pub privilege: Privilege,
    pub asid: u16,
    pub vmid: u16,
    pub stage: TranslationStage,
}

/// Translation stage hook. C4 implements `FirstStage` only; `TwoStage` is reserved for H.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationStage {
    FirstStage,
    /// Reserved for H-track (two-stage translation); C4 never constructs it for execution.
    TwoStage,
}

impl TranslationContext {
    pub const fn first_stage(privilege: Privilege, asid: u16) -> Self {
        Self {
            privilege,
            asid,
            vmid: 0,
            stage: TranslationStage::FirstStage,
        }
    }

    /// H-track hook constructor; not executed by C4.
    pub const fn two_stage(privilege: Privilege, asid: u16, vmid: u16) -> Self {
        Self {
            privilege,
            asid,
            vmid,
            stage: TranslationStage::TwoStage,
        }
    }
}

/// HFENCE kinds reserved for the H-track. C4 decodes `sfence.vma` only; no H instruction is
/// decoded or executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HfenceKind {
    Vma,
    GuestVma,
    Guest,
    VirtualInstruction,
}

/// Virtual interrupt classes reserved for the H/AIA track. C4 has no interrupt delivery
/// (C5-BOOT owns ACLINT/PLIC and mideleg); these types keep the injection hook shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VirtualInterruptKind {
    SupervisorSoftware,
    SupervisorTimer,
    SupervisorExternal,
    GuestSoftware,
    GuestTimer,
    GuestExternal,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c4_builds_only_first_stage_contexts() {
        let ctx = TranslationContext::first_stage(Privilege::Supervisor, 7);
        assert_eq!(ctx.privilege, Privilege::Supervisor);
        assert_eq!(ctx.asid, 7);
        assert_eq!(ctx.vmid, 0);
        assert_eq!(ctx.stage, TranslationStage::FirstStage);
    }

    #[test]
    fn h_hook_types_are_data_only() {
        let h = TranslationContext::two_stage(Privilege::Supervisor, 1, 2);
        assert_eq!(h.stage, TranslationStage::TwoStage);
        assert_eq!(h.vmid, 2);
        let _ = HfenceKind::GuestVma;
        let _ = VirtualInterruptKind::GuestTimer;
    }
}
