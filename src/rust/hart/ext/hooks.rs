// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed hooks for RISC-V H (two-stage translation and virtual interrupts).
//!
//! `TranslationContext`/`TranslationStage` are the MMU's translation input: first-stage
//! contexts carry an ASID, two-stage contexts add a VMID for the G-stage walk. `HfenceKind`
//! and `VirtualInterruptKind` name the HFENCE and virtual-interrupt classes; the execution
//! and CSR paths dispatch HFENCE and virtual interrupts by opcode/CSR address, not through
//! these enums. Guest interrupt files (VGEIN) are not modeled.

use isa::Privilege;

/// Translation context passed to the MMU. First-stage contexts carry `asid`; two-stage
/// contexts populate `vmid` and select the VS-stage + G-stage walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranslationContext {
    pub privilege: Privilege,
    pub asid: u16,
    pub vmid: u16,
    pub stage: TranslationStage,
}

/// Translation stage: one-level first-stage paging or VS-stage + G-stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationStage {
    FirstStage,
    /// Two-stage translation (VS-stage, then G-stage) for guest accesses.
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

    /// Two-stage constructor (`vmid` tags the G-stage walk).
    pub const fn two_stage(privilege: Privilege, asid: u16, vmid: u16) -> Self {
        Self {
            privilege,
            asid,
            vmid,
            stage: TranslationStage::TwoStage,
        }
    }
}

/// HFENCE/TLB-invalidate tags: `Vma` = local first-stage, `GuestVma` = HFENCE.VVMA,
/// `Guest` = HFENCE.GVMA (all VMIDs), plus the `VirtualInstruction` trap-class tag. The
/// execution path decodes `hfence.vvma`/`hfence.gvma` and tags the TLB directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HfenceKind {
    Vma,
    GuestVma,
    Guest,
    VirtualInstruction,
}

/// Virtual interrupt classes. Pending virtual interrupts are derived from `mip`/`hideleg`
/// and delivered to VS mode; guest interrupt files (VGEIN) are not modeled.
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
    fn first_stage_context_keeps_asid_and_zero_vmid() {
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
