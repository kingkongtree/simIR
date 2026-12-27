// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed instruction-level IR/CFG, effects, and the observation event schema.
//!
//! This crate is types and pure analysis: it lifts decoded ISA instructions into a typed
//! instruction-level IR, classifies their register/memory/CSR/control effects, builds a CFG
//! from a decoded code region, and defines the typed event schema (commit, memory access,
//! trap) that a hart emits to observers such as timing or trace sinks.
//!
//! It never executes guest code, never mutates architectural state, and never formats text
//! that feeds back into execution: the LLVM-IR-style rendering is presentation only.
#![forbid(unsafe_code)]

mod fusion;
mod graph;
mod schema;
mod text;

pub(crate) use graph::{cfg, effects};
pub use schema::event;
pub(crate) use text::render;

pub use cfg::{BasicBlock, BlockId, Cfg, CfgError, Edge, EdgeKind, IrInst, lift};
pub use effects::{Control, Effects, RegSet, effects};
pub use event::{
    AccessEvent, AccessKind, CommitEvent, DomainKind, DomainTag, Event, EventSink, EventTrace,
    ExecutionDomain, MemoryAttrs, TrapEvent,
};
pub use fusion::{EffectsFusionCache, FUSION_CACHE_SLOTS};
