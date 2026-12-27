// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Build identity used by checkpoint headers (ADR 0011).
//!
//! `SOURCE_DIGEST_HEX` is injected by `build.rs` (canonical SHA-256 of workspace sources).
//! `artifact_id` binds the simIR package version and source digest so checkpoints from a
//! different build fail closed instead of silently restoring into changed code.

use crate::sha256::{hex, sha256};

pub const SOURCE_DIGEST_HEX: &str = env!("SIMIR_SOURCE_DIGEST");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 32-byte build artifact id: SHA-256 of a domain-separated version + source digest frame.
pub fn artifact_id() -> [u8; 32] {
    let mut input = Vec::new();
    input.extend_from_slice(b"simir-artifact-v1\0");
    input.extend_from_slice(VERSION.as_bytes());
    input.push(0);
    input.extend_from_slice(SOURCE_DIGEST_HEX.as_bytes());
    sha256(&input)
}

pub fn artifact_hex() -> String {
    hex(&artifact_id())
}
