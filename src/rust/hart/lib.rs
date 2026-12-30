// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Hart: architectural state, CSRs, traps, and one-hart fetch/decode/execute.
//!
//! The hart knows only the Bus trait (fetch/read/write). Memory, test-exit, ELF loading and
//! the run loop live in the machine crate; this keeps ISA semantics independent of platform
//! policy and makes the single-hart step easy to test and teach.
//!
//! Scope: S/U/HS/VS privilege and delegation, Sv39/Sv48/Sv57 first-stage paging, two-stage
//! VS+G paging with HFENCE, 16-entry PMP, aq/rl observation, asynchronous and virtual
//! interrupts, and the extension-gated CSR sets (Zicntr, Sstc, Zihpm, Svadu, AIA, H).
#![forbid(unsafe_code)]

mod arch;
mod execution;
mod ext;
mod memory;

pub(crate) use arch::{ame, csr, debug, state, trap};
pub(crate) use execution::{exec, hart, observe};
pub(crate) use ext::hooks;
pub use memory::bus;
pub(crate) use memory::{mmu, pmp, tlb};

pub use bus::{Bus, BusError, IrqLines};
pub use csr::CsrError;
pub use hart::{Hart, StepOutcome};
pub use hooks::{HfenceKind, TranslationContext, TranslationStage, VirtualInterruptKind};
pub use ir::event::AccessKind;
pub use mmu::MmuError;
pub use pmp::{Pmp, PmpAccess, PmpDecodeError};
pub use state::{State, StateError, TrapInfo, VLENB};
pub use tlb::{Tlb, TlbStats};
pub use trap::{Trap, TrapCause};
