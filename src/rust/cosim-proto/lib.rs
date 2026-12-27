// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! cosim-proto: the simulator-neutral transaction dialect (ADR 0009).
//!
//! Typed transactions projected directly from upstream protocols — a TLM-2.0 generic-payload
//! subset ([`tlm`]) and typed AMBA APB4 / AXI4-Lite / AXI-Stream subsets ([`amba`],
//! [`stream`]) — plus IRQ/clock/reset and sync messages ([`msg`]).
//! Pure schema + deterministic binary codec + read-only render: no host I/O, no threads,
//! no simulator SDK types, zero external crates. Adapters only translate contract ↔
//! simulator; no private transaction protocol is invented.
//!
//! Scope (ADR 0009): [`loopback`] proves self-compatibility only and is explicitly NOT
//! capability evidence. The real-adapter probe is the ignored QEMU chardev-socket test
//! (`tests/qemu_chardev_probe.rs`), which checks lossless stream transport against a live
//! QEMU. A bridge runtime, MMIO/IRQ transaction forwarding and strategy-level sync are not
//! implemented; the sync messages are schema only.
#![forbid(unsafe_code)]

mod model;
mod runtime;
mod wire;

pub use model::{amba, msg, tlm};
pub use runtime::loopback;
pub use wire::{codec, stream};

pub use codec::{ProtoError, decode, decode_frame, encode, encode_frame};
pub use msg::{Capabilities, Features, MemoryWindow, Message, PortalMsg, SyncMsg, negotiate};
pub use tlm::{MmCommand, MmRequest, MmResponse, Prot, TlmStatus};

/// Maximum memory-mapped payload bytes (TLM generic-payload data_length bound for the
/// subset; bursts are not modeled).
pub const MAX_MM_DATA: usize = 256;
/// Maximum AXI-Stream beat bytes (TDATA width bound; TKEEP is one bit per byte).
pub const MAX_PORTAL_DATA: usize = 64;
/// Maximum capability name bytes.
pub const MAX_NAME: usize = 64;
/// Maximum declared GPA windows per endpoint.
pub const MAX_WINDOWS: usize = 16;
