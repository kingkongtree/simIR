// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! In-process loopback slave: the self-compatibility half of the dialect.
//!
//! Pure message handling over one declared RAM window — no I/O, no threads, no clocks.
//! This proves the schema/codec/session mechanics are self-consistent (initiator and
//! slave speak the same dialect); per ADR 0009 it is explicitly NOT capability
//! evidence. Real-adapter evidence comes from the ignored QEMU chardev probe.

use dialect::{Verify, VerifyError};

use crate::msg::{Capabilities, Features, MemoryWindow, Message, PortalMsg, SyncMsg, negotiate};
use crate::tlm::{MmCommand, MmRequest, MmResponse, TlmStatus};

/// A minimal external-endpoint stand-in: serves MMIO inside one window, sinks portal
/// beats, records IRQ edges/clock/reset/barrier traffic for assertions.
#[derive(Debug, Clone)]
pub struct LoopbackSlave {
    pub caps: Capabilities,
    pub ram: Vec<u8>,
    pub irq_edges: Vec<(u32, bool)>,
    pub portal_beats: Vec<PortalMsg>,
    pub clock_periods: Vec<u64>,
    pub reset_asserts: u64,
    pub barriers: u64,
}

impl LoopbackSlave {
    pub fn new(base: u64, size: usize) -> Self {
        let mut caps = Capabilities::new("loopback-slave");
        caps.features = Features::ALL;
        caps.windows = vec![MemoryWindow {
            base,
            size: size as u64,
        }];
        Self {
            caps,
            ram: vec![0; size],
            irq_edges: Vec::new(),
            portal_beats: Vec::new(),
            clock_periods: Vec::new(),
            reset_asserts: 0,
            barriers: 0,
        }
    }

    fn window(&self) -> MemoryWindow {
        self.caps.windows[0]
    }

    fn serve(&mut self, req: &MmRequest) -> MmResponse {
        let w = self.window();
        let len = req.data_length as u64;
        let in_window = req.address >= w.base
            && req
                .address
                .checked_add(len)
                .is_some_and(|end| end <= w.base + w.size);
        if !in_window {
            return MmResponse {
                correlation: req.correlation,
                status: TlmStatus::AddressError,
                data: Vec::new(),
            };
        }
        let offset = (req.address - w.base) as usize;
        let data = match req.command {
            MmCommand::Write => {
                for (i, &b) in req.data.iter().enumerate() {
                    let enabled = req.byte_enables.is_empty() || req.byte_enables[i] == 1;
                    if enabled {
                        self.ram[offset + i] = b;
                    }
                }
                Vec::new()
            }
            MmCommand::Read => self.ram[offset..offset + len as usize].to_vec(),
        };
        MmResponse {
            correlation: req.correlation,
            status: TlmStatus::Ok,
            data,
        }
    }

    /// Handle one initiator message; returns the reply messages (possibly none).
    /// Wrong-direction messages (responses/acks sent to the slave) are typed conflicts.
    pub fn handle(&mut self, msg: &Message) -> Result<Vec<Message>, VerifyError> {
        msg.verify()?;
        match msg {
            Message::Hello(theirs) => Ok(vec![Message::HelloAck(negotiate(theirs, &self.caps)?)]),
            Message::MmReq(req) => Ok(vec![Message::MmResp(self.serve(req))]),
            Message::Portal(beat) => {
                self.portal_beats.push(beat.clone());
                Ok(Vec::new())
            }
            Message::Irq { source, asserted } => {
                self.irq_edges.push((*source, *asserted));
                Ok(Vec::new())
            }
            Message::Clock { period_ps } => {
                self.clock_periods.push(*period_ps);
                Ok(Vec::new())
            }
            Message::Reset { asserted } => {
                if *asserted {
                    self.reset_asserts += 1;
                }
                Ok(Vec::new())
            }
            Message::Sync(SyncMsg::Barrier { quantum }) => {
                self.barriers += 1;
                // Barrier completion carries the agreed quantum as the sync time.
                Ok(vec![Message::Sync(SyncMsg::TimeSync { time_ps: *quantum })])
            }
            Message::Sync(_) => Ok(Vec::new()),
            Message::Bye => Ok(Vec::new()),
            Message::HelloAck(_) | Message::MmResp(_) => Err(VerifyError::conflict(
                "direction",
                "slave does not accept acks or responses",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_serves_windowed_mmio_with_byte_enables() {
        let mut slave = LoopbackSlave::new(0x8000_0000, 16);
        let mut write = MmRequest::write(1, 0x8000_0002, vec![0xaa, 0xbb, 0xcc, 0xdd]);
        write.byte_enables = vec![1, 0, 1, 0];
        let resp = slave.handle(&Message::MmReq(write)).unwrap();
        assert_eq!(resp.len(), 1);
        assert_eq!(slave.ram[2..6], [0xaa, 0, 0xcc, 0]);
        let read = MmRequest::read(2, 0x8000_0002, 4);
        let resp = slave.handle(&Message::MmReq(read)).unwrap();
        let Message::MmResp(resp) = &resp[0] else {
            panic!("expected mm-resp");
        };
        assert_eq!(resp.status, TlmStatus::Ok);
        assert_eq!(resp.data, vec![0xaa, 0, 0xcc, 0]);
        // Outside the window (both ends) → AddressError, no data, RAM untouched.
        for addr in [0x7fff_ffffu64, 0x8000_000f] {
            let resp = slave
                .handle(&Message::MmReq(MmRequest::read(3, addr, 4)))
                .unwrap();
            let Message::MmResp(resp) = &resp[0] else {
                panic!("expected mm-resp");
            };
            assert_eq!(resp.status, TlmStatus::AddressError);
            assert!(resp.data.is_empty());
        }
        // Overflowing address arithmetic stays fail-closed.
        let resp = slave
            .handle(&Message::MmReq(MmRequest::read(4, u64::MAX - 1, 4)))
            .unwrap();
        let Message::MmResp(resp) = &resp[0] else {
            panic!("expected mm-resp");
        };
        assert_eq!(resp.status, TlmStatus::AddressError);
    }

    #[test]
    fn handshake_sync_and_wrong_direction_are_typed() {
        let mut slave = LoopbackSlave::new(0x1000, 8);
        let initiator = Capabilities::new("initiator");
        let ack = slave.handle(&Message::Hello(initiator.clone())).unwrap();
        let Message::HelloAck(negotiated) = &ack[0] else {
            panic!("expected hello-ack");
        };
        assert_eq!(negotiated.name, "loopback-slave");
        assert_eq!(negotiated.windows, slave.caps.windows);
        let barrier = Message::Sync(SyncMsg::Barrier { quantum: 100 });
        let reply = slave.handle(&barrier).unwrap();
        assert_eq!(
            reply,
            vec![Message::Sync(SyncMsg::TimeSync { time_ps: 100 })]
        );
        assert_eq!(slave.barriers, 1);
        assert!(slave.handle(&Message::Bye).unwrap().is_empty());
        assert!(
            slave
                .handle(&Message::MmResp(MmResponse {
                    correlation: 0,
                    status: TlmStatus::Ok,
                    data: Vec::new(),
                }))
                .is_err()
        );
        assert!(slave.handle(&Message::HelloAck(initiator)).is_err());
    }
}
