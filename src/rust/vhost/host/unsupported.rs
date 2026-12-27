// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed stub for hosts other than x86_64 Linux (ADR 0008): `connect` fails closed with
//! `UnsupportedHost`; no fallback semantics are invented. The transport type exists only
//! so the public signature stays uniform across platforms.

use crate::VhostError;
use crate::master::VhostUserMaster;
use crate::transport::{Message, Transport};

/// Never constructed; every operation reports the unsupported host.
pub struct UnsupportedTransport;

impl Transport for UnsupportedTransport {
    fn send(&mut self, _message: &Message) -> Result<(), VhostError> {
        Err(VhostError::UnsupportedHost)
    }

    fn recv(&mut self) -> Result<Message, VhostError> {
        Err(VhostError::UnsupportedHost)
    }
}

pub fn connect(_path: &str) -> Result<VhostUserMaster<UnsupportedTransport>, VhostError> {
    Err(VhostError::UnsupportedHost)
}
