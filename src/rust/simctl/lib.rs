// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! simctl library facade: typed CLI/dispatch, trace presentation, debugger, and frontend.
//!
//! The binary target (`simir`) is a thin wrapper over [`app::run`]. Library callers and
//! later workbench modules reuse [`app::run_args`] or add sibling modules inside this
//! crate. Core execution, ISA/device semantics, and observation invariants stay in the
//! lower crates.
#![forbid(unsafe_code)]

pub mod app;
pub mod debugger;
pub mod dump;
pub mod frontend;
pub mod json;
pub mod mcp;
pub mod trace;

#[cfg(test)]
mod mcp_tests;
