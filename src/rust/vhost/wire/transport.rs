// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Safe transport seam. The master state machine speaks only [`Transport`]; the real
//! Unix-socket/SCM_RIGHTS implementation lives in the cfg-gated `linux` module, and unit
//! tests drive the same state machine through a scripted in-memory transport.

use crate::VhostError;

/// One vhost-user message: header fields, payload and out-of-band fds (SCM_RIGHTS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub request: u32,
    pub flags: u32,
    pub payload: Vec<u8>,
    pub fds: Vec<i32>,
}

/// Byte-message transport with fd passing. Implementations own the host I/O; the master
/// never touches a socket or fd directly.
pub trait Transport {
    fn send(&mut self, message: &Message) -> Result<(), VhostError>;
    fn recv(&mut self) -> Result<Message, VhostError>;
}

/// Scripted reply queue used by the master unit tests: replies are popped in order and
/// every sent message is recorded for shape assertions.
#[cfg(test)]
pub(crate) struct ScriptedTransport {
    pub replies: std::collections::VecDeque<Message>,
    pub sent: Vec<Message>,
}

#[cfg(test)]
impl ScriptedTransport {
    pub fn new(replies: Vec<Message>) -> Self {
        Self {
            replies: replies.into(),
            sent: Vec::new(),
        }
    }

    pub fn reply(request: u32, payload: Vec<u8>) -> Message {
        Message {
            request,
            flags: crate::proto::FLAG_VERSION | crate::proto::FLAG_REPLY,
            payload,
            fds: Vec::new(),
        }
    }
}

#[cfg(test)]
impl Transport for ScriptedTransport {
    fn send(&mut self, message: &Message) -> Result<(), VhostError> {
        self.sent.push(message.clone());
        Ok(())
    }

    fn recv(&mut self) -> Result<Message, VhostError> {
        self.replies
            .pop_front()
            .ok_or(VhostError::Protocol("scripted reply exhausted"))
    }
}
