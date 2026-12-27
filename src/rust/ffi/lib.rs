// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Stable versioned C ABI leaf for embedding machine/checkpoint operations.
//!
//! Internal Rust layouts never cross the boundary: callers hold an opaque
//! [`SimirMachine`] pointer and exchange only the fixed `#[repr(C)]` result/status surface
//! declared in `include/simir_ffi.h`. All pointer validation and panic containment live in
//! the isolated `abi` module; the rest of the workspace stays safe Rust.
#![deny(unsafe_code)]

#[allow(unsafe_code)]
mod abi;

pub use abi::*;
