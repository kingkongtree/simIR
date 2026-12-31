// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared typed trace-view contract leaf.
//!
//! This crate owns the presentation-only contracts shared by the CLI dump, offline
//! trace exporters, the MCP server, and future direct-manipulation GUI clients:
//!
//! - trace filter masks and range/sampling predicates;
//! - deterministic text rendering helpers for typed event fields;
//! - typed event projections plus selection, view, action, evidence, and capability
//!   schemas with a canonical JSON projection, and a read-only `RecordSink` adapter over
//!   the existing `ir::event::Event` observer stream.
//!
//! The leaf reads `isa`/`ir` types only. It performs no execution, no host I/O, no
//! observer mutation, and no parsing of rendered text back into data. Rendered text is
//! presentation only; typed records stay the source of truth.
#![forbid(unsafe_code)]

pub mod filter;
pub mod render;
pub mod schema;
pub mod sink;
pub mod workbench;

pub use filter::TraceFilter;
pub use schema::{
    ActionKind, ActionSpec, Capability, CapabilityProfile, DEFAULT_PAGE_ROWS, ErrorCode,
    EvidenceRef, MAX_PAGE_ROWS, PageInfo, PageSpec, RecordRegs, SCHEMA_ID, SelectionSpec, SeqRange,
    SessionState, TOOL_RESULT_SCHEMA_ID, TraceError, TraceRecord, TraceRecordKind, ViewKind,
    ViewSpec,
};
pub use sink::RecordSink;
