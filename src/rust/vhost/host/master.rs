// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! vhost-user master state machine (safe). Cold negotiation happens once in [`new`];
//! runtime edges are batch-only: one eventfd write per kick, at most one non-blocking
//! eventfd read per poll while a request is in flight (ADR 0008). The machine kernel
//! never sees a socket, fd or host clock — it drives this through `fabric::VirtioBackend`.

use fabric::{BackendError, VirtioBackend, VirtioDeviceInfo, VirtioQueue};

use crate::proto::{
    self, FLAG_REPLY, FLAG_VERSION, GET_CONFIG, GET_FEATURES, GET_PROTOCOL_FEATURES, GET_QUEUE_NUM,
    SET_FEATURES, SET_MEM_TABLE, SET_OWNER, SET_PROTOCOL_FEATURES, SET_VRING_ADDR, SET_VRING_BASE,
    SET_VRING_CALL, SET_VRING_ENABLE, SET_VRING_KICK, SET_VRING_NUM, VIRTIO_F_VERSION_1,
};
use crate::transport::{Message, Transport};
use crate::{VhostError, proto::MemoryRegion};

/// Non-blocking eventfd edge owned by a host leaf. `signal` writes the kick counter;
/// `drain` reads the call counter once (false when empty). Raw fd identity is exposed
/// only for SET_VRING_KICK/CALL fd passing.
pub trait NotifyFd {
    fn raw_fd(&self) -> i32;
    fn signal(&self) -> Result<(), VhostError>;
    fn drain(&self) -> Result<bool, VhostError>;
}

/// Guest-physical to host-virtual translation window established by SET_MEM_TABLE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MemWindow {
    gpa_base: u64,
    host_base: u64,
    size: u64,
}

impl MemWindow {
    /// Translate a guest ring address to the daemon-visible userspace address; any
    /// address outside the single shared region fails closed.
    fn translate(&self, gpa: u64) -> Result<u64, VhostError> {
        let offset = gpa
            .checked_sub(self.gpa_base)
            .filter(|offset| *offset < self.size)
            .ok_or(VhostError::Protocol("ring address outside shared region"))?;
        self.host_base
            .checked_add(offset)
            .ok_or(VhostError::Protocol("host address overflow"))
    }
}

/// Single-queue vhost-user master over any [`Transport`].
pub struct VhostUserMaster<T: Transport> {
    transport: T,
    device_features: u64,
    config: Vec<u8>,
    negotiated: Option<u64>,
    queue: Option<VirtioQueue>,
    mem: Option<MemWindow>,
    kick: Option<Box<dyn NotifyFd>>,
    call: Option<Box<dyn NotifyFd>>,
    enabled: bool,
    in_flight: bool,
}

impl<T: Transport> VhostUserMaster<T> {
    /// Cold negotiation: SET_OWNER, GET_FEATURES (VERSION_1 mandatory), protocol-feature
    /// handshake (this subset negotiates 0: no REPLY_ACK/mq/logging), GET_QUEUE_NUM and
    /// one GET_CONFIG snapshot. Any malformed or refused step fails closed.
    pub fn new(mut transport: T) -> Result<Self, VhostError> {
        notify(&mut transport, SET_OWNER, &[], &[])?;
        let device_features = proto::parse_u64(&request(&mut transport, GET_FEATURES, &[])?)?;
        if device_features & VIRTIO_F_VERSION_1 == 0 {
            return Err(VhostError::Protocol("device does not offer VERSION_1"));
        }
        let _protocol = proto::parse_u64(&request(&mut transport, GET_PROTOCOL_FEATURES, &[])?)?;
        notify(
            &mut transport,
            SET_PROTOCOL_FEATURES,
            &proto::u64_payload(0),
            &[],
        )?;
        let queues = proto::parse_u64(&request(&mut transport, GET_QUEUE_NUM, &[])?)?;
        if queues == 0 {
            return Err(VhostError::Protocol("device reports zero queues"));
        }
        let reply = request(
            &mut transport,
            GET_CONFIG,
            &proto::config_request(0, proto::CONFIG_SIZE),
        )?;
        let config = proto::parse_config_reply(&reply, 0, proto::CONFIG_SIZE)?;
        Ok(Self {
            transport,
            device_features,
            config,
            negotiated: None,
            queue: None,
            mem: None,
            kick: None,
            call: None,
            enabled: false,
            in_flight: false,
        })
    }

    /// Attach the kick/call eventfd pair (created by the host leaf before bind).
    pub fn attach_notify(&mut self, kick: Box<dyn NotifyFd>, call: Box<dyn NotifyFd>) {
        self.kick = Some(kick);
        self.call = Some(call);
    }

    /// Share one contiguous GPA region with the daemon: SET_MEM_TABLE with the memfd
    /// passed via SCM_RIGHTS (mmap_offset 0). Must precede vring bring-up.
    pub fn set_mem_table(
        &mut self,
        fd: i32,
        gpa_base: u64,
        host_base: u64,
        size: u64,
    ) -> Result<(), VhostError> {
        if self.enabled {
            return Err(VhostError::Protocol("mem table after vring enable"));
        }
        if size == 0
            || !gpa_base.is_multiple_of(4096)
            || !size.is_multiple_of(4096)
            || gpa_base.checked_add(size).is_none()
        {
            return Err(VhostError::Protocol("invalid shared region geometry"));
        }
        let region = MemoryRegion {
            guest_phys_addr: gpa_base,
            memory_size: size,
            userspace_addr: host_base,
            mmap_offset: 0,
        };
        notify(
            &mut self.transport,
            SET_MEM_TABLE,
            &proto::mem_table(region),
            &[fd],
        )?;
        self.mem = Some(MemWindow {
            gpa_base,
            host_base,
            size,
        });
        Ok(())
    }

    /// Send the pinned vring bring-up sequence once features, queue, memory and fds are
    /// all present. Order matches QEMU's vhost-user start path.
    fn bring_up_vring(&mut self) -> Result<(), VhostError> {
        let (Some(queue), Some(mem), Some(kick), Some(call), Some(features)) = (
            self.queue,
            self.mem,
            self.kick.as_ref(),
            self.call.as_ref(),
            self.negotiated,
        ) else {
            return Ok(());
        };
        let _ = features;
        let desc = mem.translate(queue.descriptor)?;
        let used = mem.translate(queue.device)?;
        let avail = mem.translate(queue.driver)?;
        notify(
            &mut self.transport,
            SET_VRING_NUM,
            &proto::vring_state(0, queue.size),
            &[],
        )?;
        notify(
            &mut self.transport,
            SET_VRING_ADDR,
            &proto::vring_addr(0, desc, used, avail),
            &[],
        )?;
        notify(
            &mut self.transport,
            SET_VRING_BASE,
            &proto::vring_state(0, 0),
            &[],
        )?;
        notify(
            &mut self.transport,
            SET_VRING_KICK,
            &proto::u64_payload(0),
            &[kick.raw_fd()],
        )?;
        notify(
            &mut self.transport,
            SET_VRING_CALL,
            &proto::u64_payload(0),
            &[call.raw_fd()],
        )?;
        notify(
            &mut self.transport,
            SET_VRING_ENABLE,
            &proto::vring_state(0, 1),
            &[],
        )?;
        self.enabled = true;
        Ok(())
    }

    fn disable_vring(&mut self) -> Result<(), VhostError> {
        if self.enabled {
            notify(
                &mut self.transport,
                SET_VRING_ENABLE,
                &proto::vring_state(0, 0),
                &[],
            )?;
            self.enabled = false;
        }
        Ok(())
    }
}

impl<T: Transport> VirtioBackend for VhostUserMaster<T> {
    fn info(&self) -> VirtioDeviceInfo {
        VirtioDeviceInfo {
            device_id: 2,
            features: self.device_features,
            config: self.config.clone(),
            queue_max: proto::QUEUE_NUM_MAX,
        }
    }

    fn features(&self) -> u64 {
        self.device_features
    }

    fn set_features(&mut self, features: u64) -> Result<(), BackendError> {
        // VERSION_1 is mandatory; vendor/device bits pass through to the daemon, which
        // owns the data-plane semantics for them. Unknown bits fail closed.
        if features & VIRTIO_F_VERSION_1 == 0 || features & !self.device_features != 0 {
            return Err(BackendError::HostFailure("feature negotiation"));
        }
        notify(
            &mut self.transport,
            SET_FEATURES,
            &proto::u64_payload(features),
            &[],
        )
        .map_err(BackendError::from)?;
        self.negotiated = Some(features);
        self.bring_up_vring().map_err(BackendError::from)
    }

    fn read_config(&self, offset: u64, output: &mut [u8]) -> Result<(), BackendError> {
        let start = usize::try_from(offset).map_err(|_| BackendError::OutOfBounds {
            offset,
            len: output.len(),
        })?;
        for (index, byte) in output.iter_mut().enumerate() {
            *byte = start
                .checked_add(index)
                .and_then(|at| self.config.get(at))
                .copied()
                .unwrap_or(0);
        }
        Ok(())
    }

    fn write_config(&mut self, _offset: u64, _input: &[u8]) -> Result<(), BackendError> {
        // virtio-blk config is device-owned (read-only subset); guest writes are ignored.
        Ok(())
    }

    fn configure_queue(&mut self, index: u16, queue: VirtioQueue) -> Result<(), BackendError> {
        if index != 0 {
            return Err(BackendError::HostFailure("multiqueue"));
        }
        if !queue.ready {
            self.disable_vring().map_err(BackendError::from)?;
            self.queue = None;
            return Ok(());
        }
        if queue.size == 0 || queue.size > proto::QUEUE_NUM_MAX || !queue.size.is_power_of_two() {
            return Err(BackendError::HostFailure("queue size outside subset"));
        }
        // Ring addresses are checked against the shared region as soon as both are
        // known, independent of whether the vring can be enabled yet.
        if let Some(mem) = self.mem {
            for gpa in [queue.descriptor, queue.driver, queue.device] {
                mem.translate(gpa).map_err(BackendError::from)?;
            }
        }
        self.queue = Some(queue);
        self.bring_up_vring().map_err(BackendError::from)
    }

    fn kick(&mut self, index: u16) -> Result<(), BackendError> {
        if index != 0 || !self.enabled {
            return Err(BackendError::HostFailure("kick before vring enable"));
        }
        let kick = self
            .kick
            .as_ref()
            .ok_or(BackendError::HostFailure("missing kick fd"))?;
        kick.signal().map_err(BackendError::from)?;
        self.in_flight = true;
        Ok(())
    }

    fn poll(&mut self) -> Result<bool, BackendError> {
        // No syscall while no request is in flight: the daemon only signals the call
        // eventfd after processing a kick.
        if !self.in_flight {
            return Ok(false);
        }
        let call = self
            .call
            .as_ref()
            .ok_or(BackendError::HostFailure("missing call fd"))?;
        let signaled = call.drain().map_err(BackendError::from)?;
        if signaled {
            self.in_flight = false;
        }
        Ok(signaled)
    }

    fn reset(&mut self) {
        // Device reset stops the vring and drops negotiation; the memory table and the
        // daemon connection persist (QEMU parity). Errors leave the vring disabled.
        let _ = self.disable_vring();
        self.negotiated = None;
        self.queue = None;
        self.in_flight = false;
    }
}

/// Send a message that expects a reply and validate the reply envelope.
fn request<T: Transport>(
    transport: &mut T,
    request: u32,
    payload: &[u8],
) -> Result<Vec<u8>, VhostError> {
    transport.send(&Message {
        request,
        flags: FLAG_VERSION,
        payload: payload.to_vec(),
        fds: Vec::new(),
    })?;
    let reply = transport.recv()?;
    if reply.request != request || reply.flags & FLAG_REPLY == 0 {
        return Err(VhostError::Protocol("reply envelope mismatch"));
    }
    Ok(reply.payload)
}

/// Send a fire-and-forget message (no REPLY_ACK in this subset).
fn notify<T: Transport>(
    transport: &mut T,
    request: u32,
    payload: &[u8],
    fds: &[i32],
) -> Result<(), VhostError> {
    transport.send(&Message {
        request,
        flags: FLAG_VERSION,
        payload: payload.to_vec(),
        fds: fds.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::ScriptedTransport;

    const FEATURES: u64 = VIRTIO_F_VERSION_1 | (1 << 5); // VERSION_1 + BLK_SIZE-ish vendor bit

    fn config_reply() -> Vec<u8> {
        let mut payload = proto::config_prefix(0, proto::CONFIG_SIZE).to_vec();
        payload.extend_from_slice(&2048u64.to_le_bytes());
        payload.resize(12 + proto::CONFIG_SIZE as usize, 0);
        payload
    }

    fn cold_replies() -> Vec<Message> {
        vec![
            ScriptedTransport::reply(GET_FEATURES, proto::u64_payload(FEATURES).to_vec()),
            ScriptedTransport::reply(GET_PROTOCOL_FEATURES, proto::u64_payload(0x3ff).to_vec()),
            ScriptedTransport::reply(GET_QUEUE_NUM, proto::u64_payload(1).to_vec()),
            ScriptedTransport::reply(GET_CONFIG, config_reply()),
        ]
    }

    fn master() -> VhostUserMaster<ScriptedTransport> {
        VhostUserMaster::new(ScriptedTransport::new(cold_replies())).unwrap()
    }

    #[test]
    fn cold_negotiation_sequence_and_snapshot() {
        let master = master();
        let sent = &master.transport.sent;
        let requests: Vec<u32> = sent.iter().map(|m| m.request).collect();
        assert_eq!(
            requests,
            vec![
                SET_OWNER,
                GET_FEATURES,
                GET_PROTOCOL_FEATURES,
                SET_PROTOCOL_FEATURES,
                GET_QUEUE_NUM,
                GET_CONFIG
            ]
        );
        // Protocol features negotiate to 0 (no REPLY_ACK/mq/logging in this subset).
        assert_eq!(sent[3].payload, proto::u64_payload(0));
        let info = master.info();
        assert_eq!(info.device_id, 2);
        assert_eq!(info.features, FEATURES);
        assert_eq!(info.queue_max, 128);
        assert_eq!(
            u64::from_le_bytes(info.config[..8].try_into().unwrap()),
            2048
        );
        // Config reads past the snapshot return zero; writes are ignored.
        let mut out = [0xffu8; 4];
        master.read_config(64, &mut out).unwrap();
        assert_eq!(out, [0; 4]);
    }

    #[test]
    fn negotiation_failures_fail_closed() {
        // Missing VERSION_1 in the device offer.
        let mut replies = cold_replies();
        replies[0] = ScriptedTransport::reply(GET_FEATURES, proto::u64_payload(1).to_vec());
        assert!(VhostUserMaster::new(ScriptedTransport::new(replies)).is_err());
        // Zero queues.
        let mut replies = cold_replies();
        replies[2] = ScriptedTransport::reply(GET_QUEUE_NUM, proto::u64_payload(0).to_vec());
        assert!(VhostUserMaster::new(ScriptedTransport::new(replies)).is_err());
        // Truncated config reply.
        let mut replies = cold_replies();
        replies[3] = ScriptedTransport::reply(GET_CONFIG, vec![0; 16]);
        assert!(VhostUserMaster::new(ScriptedTransport::new(replies)).is_err());
        // Mismatched reply envelope.
        let mut replies = cold_replies();
        replies[0].request = SET_OWNER;
        assert!(VhostUserMaster::new(ScriptedTransport::new(replies)).is_err());
    }

    #[test]
    fn feature_subset_and_vring_bringup_order() {
        let mut master = master();
        // Unknown bits or missing VERSION_1 are refused before any message is sent.
        assert!(master.set_features(0).is_err());
        assert!(master.set_features(VIRTIO_F_VERSION_1 | (1 << 60)).is_err());
        // Vendor bit passthrough is accepted (the daemon owns its semantics).
        assert!(master.set_features(FEATURES).is_ok());
        assert!(master.set_features(VIRTIO_F_VERSION_1).is_ok());
        // No mem table/fds yet: negotiation alone must not emit vring messages.
        assert!(
            !master
                .transport
                .sent
                .iter()
                .any(|m| m.request == SET_VRING_NUM)
        );
        assert!(master.kick(0).is_err());
        assert!(!master.poll().unwrap());

        master
            .set_mem_table(7, 0x8000_0000, 0x7f00_0000_0000, 0x10_0000)
            .unwrap();
        let table = master
            .transport
            .sent
            .iter()
            .find(|m| m.request == SET_MEM_TABLE)
            .unwrap();
        assert_eq!(table.fds, vec![7]);
        assert_eq!(&table.payload[0..4], &1u32.to_le_bytes());
        assert_eq!(&table.payload[8..16], &0x8000_0000u64.to_le_bytes());
        assert_eq!(&table.payload[24..32], &0x7f00_0000_0000u64.to_le_bytes());

        // Geometry and ordering are fail-closed.
        assert!(master.set_mem_table(7, 0x8000_0001, 0, 0x1000).is_err());
        assert!(master.set_mem_table(7, 0x8000_0000, 0, 0).is_err());

        let queue = VirtioQueue {
            size: 8,
            descriptor: 0x8000_1000,
            driver: 0x8000_2000,
            device: 0x8000_3000,
            ready: true,
        };
        // Bad queue geometry is refused.
        let mut bad = queue;
        bad.size = 3;
        assert!(master.configure_queue(0, bad).is_err());
        assert!(master.configure_queue(1, queue).is_err());
        // Ring addresses outside the shared region fail closed.
        let mut outside = queue;
        outside.descriptor = 0x9000_0000;
        assert!(master.configure_queue(0, outside).is_err());

        // Without notify fds the vring cannot be enabled; attach scripted fds.
        assert!(master.configure_queue(0, queue).is_ok());
        assert!(!master.enabled);
        master.attach_notify(Box::new(FakeFd(11)), Box::new(FakeFd(12)));
        // Reconfigure to trigger bring-up now that fds exist.
        master.configure_queue(0, queue).unwrap();
        assert!(master.enabled);
        let tail: Vec<u32> = master
            .transport
            .sent
            .iter()
            .rev()
            .take(6)
            .map(|m| m.request)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        assert_eq!(
            tail,
            vec![
                SET_VRING_NUM,
                SET_VRING_ADDR,
                SET_VRING_BASE,
                SET_VRING_KICK,
                SET_VRING_CALL,
                SET_VRING_ENABLE
            ]
        );
        let addr = master
            .transport
            .sent
            .iter()
            .find(|m| m.request == SET_VRING_ADDR)
            .unwrap();
        // GPA 0x8000_1000 -> host_base + 0x1000.
        assert_eq!(&addr.payload[8..16], &0x7f00_0000_1000u64.to_le_bytes());
        let kick_msg = master
            .transport
            .sent
            .iter()
            .find(|m| m.request == SET_VRING_KICK)
            .unwrap();
        assert_eq!(kick_msg.fds, vec![11]);
        let call_msg = master
            .transport
            .sent
            .iter()
            .find(|m| m.request == SET_VRING_CALL)
            .unwrap();
        assert_eq!(call_msg.fds, vec![12]);

        // Kick/poll edges: one signal per kick, one drain while in flight.
        master.kick(0).unwrap();
        assert!(master.in_flight);
        assert!(master.poll().unwrap());
        assert!(!master.in_flight);
        assert!(!master.poll().unwrap());
        assert!(master.kick(1).is_err());

        // Reset disables the vring and drops negotiation; the mem table persists.
        master.reset();
        assert!(!master.enabled);
        assert!(master.negotiated.is_none());
        assert!(master.mem.is_some());
        let enable_off = master.transport.sent.last().unwrap();
        assert_eq!(enable_off.request, SET_VRING_ENABLE);
        assert_eq!(&enable_off.payload[4..8], &0u32.to_le_bytes());
        assert!(master.kick(0).is_err());
    }

    /// Scripted NotifyFd: records signals/drains without any host syscall.
    struct FakeFd(i32);

    impl NotifyFd for FakeFd {
        fn raw_fd(&self) -> i32 {
            self.0
        }
        fn signal(&self) -> Result<(), VhostError> {
            Ok(())
        }
        fn drain(&self) -> Result<bool, VhostError> {
            Ok(true)
        }
    }
}
