//! Hart: architectural state, CSRs, traps, and one-hart fetch/decode/execute.
//!
//! The hart knows only the Bus trait (fetch/read/write). Memory, test-exit, ELF loading and
//! the run loop live in the machine crate; this keeps ISA semantics independent of platform
//! policy and makes the single-hart step easy to test and teach.
//!
//! C4: S/U privilege, synchronous medeleg, Sv39/Sv48 MMU, 16-entry PMP, typed H hooks
//! (types only), and aq/rl observation. Asynchronous interrupts, devices and Sv57 are
//! C5-BOOT; H behavior is the H-track.
#![forbid(unsafe_code)]

mod arch;
mod execution;
mod ext;
mod memory;

pub(crate) use arch::{csr, state, trap};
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
pub use state::{State, StateError, TrapInfo};
pub use tlb::{Tlb, TlbStats};
pub use trap::{Trap, TrapCause};
