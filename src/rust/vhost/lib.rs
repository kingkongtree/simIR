// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! vhost-user leaf crate (ADR 0008): a self-written, probe-pinned vhost-user master subset
//! for partial-passthrough mechanism verification. Zero external crate dependencies; the
//! only dependency is the fabric contract crate.
//!
//! Layer rules: `unsafe` is confined to the cfg-gated [`linux`] module (direct `extern "C"`
//! libc declarations for memfd/mmap/eventfd/SCM_RIGHTS socket I/O). Every other module is
//! safe; the crate root denies unsafe and the linux module carries the single allow.
//! Hosts other than x86_64 Linux get a typed [`VhostError::UnsupportedHost`] from
//! [`connect`]; no fallback semantics are invented.
//!
//! Protocol subset (D6): GET/SET_FEATURES, GET/SET_PROTOCOL_FEATURES, SET_MEM_TABLE (one
//! region), SET_VRING_NUM/ADDR/BASE/KICK/CALL/ENABLE, GET_CONFIG, GET_QUEUE_NUM, SET_OWNER.
//! Single split vring, VERSION_1 + vendor feature passthrough, negotiation fails closed.
//! No multiqueue, indirect descriptors in our own slave, event_idx, logging or migration.
//! This is mechanism evidence, not a performance claim; the canonical interpreter stays
//! the semantic reference.

// deny (not forbid) so the single audited `linux` module can carry a module-level allow.
#![deny(unsafe_code)]

use std::fmt;

mod host;
mod wire;

pub use host::master;
pub use wire::{proto, transport};

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use host::linux;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use host::loopback;

pub use master::{NotifyFd, VhostUserMaster};
pub use transport::{Message, Transport};

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use host::linux::{EventFd, Memfd, UnixTransport, connect, eventfd_pair};

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub use host::unsupported::connect;

/// Typed fail-closed errors. `Os` carries the failing syscall site and errno; no host
/// string buffers or panics escape the leaf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VhostError {
    /// The real vhost-user path requires x86_64 Linux (ADR 0008).
    UnsupportedHost,
    /// A libc call failed; `site` names the call, `errno` is the raw OS error.
    Os { site: &'static str, errno: i32 },
    /// Malformed reply, truncated message or refused negotiation.
    Protocol(&'static str),
    /// The socket peer closed the connection.
    Closed,
}

impl fmt::Display for VhostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedHost => {
                write!(f, "vhost-user requires an x86_64 Linux host (ADR 0008)")
            }
            Self::Os { site, errno } => write!(f, "vhost {site} failed: errno {errno}"),
            Self::Protocol(detail) => write!(f, "vhost-user protocol violation: {detail}"),
            Self::Closed => write!(f, "vhost-user socket closed by peer"),
        }
    }
}

impl std::error::Error for VhostError {}

impl From<VhostError> for fabric::BackendError {
    fn from(value: VhostError) -> Self {
        // The fabric contract stays errno-free; the leaf error is logged by the caller
        // that owns host I/O (simctl), not by the execution kernel.
        Self::HostFailure(match value {
            VhostError::UnsupportedHost => "unsupported host",
            VhostError::Os { .. } => "host syscall",
            VhostError::Protocol(_) => "protocol",
            VhostError::Closed => "socket closed",
        })
    }
}
