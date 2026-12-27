// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! vhost-user wire shapes (safe codec). Message numbers and payload layouts are pinned
//! against QEMU `hw/virtio/vhost-user.c` / `subprojects/libvhost-user` and the rust-vmm
//! vhost definitions as references, not dependencies (ADR 0008). All integers are
//! little-endian; the header is 12 bytes (request, flags, size).

use crate::VhostError;

/// Protocol version 1 (the only version this subset speaks).
pub const VERSION: u32 = 1;
/// Header flags: version mask.
pub const FLAG_VERSION: u32 = 0x1;
/// Header flags: message is a reply.
pub const FLAG_REPLY: u32 = 0x4;
/// Header flags: sender requests a reply acknowledgement (not negotiated by this subset).
pub const FLAG_NEED_REPLY: u32 = 0x8;
/// Wire header size in bytes.
pub const HEADER_SIZE: usize = 12;
/// Upper bound for any single message payload (config reads are 64 bytes; the largest
/// subset payload is the 40-byte single-region memory table).
pub const MAX_PAYLOAD: usize = 8192;

pub const GET_FEATURES: u32 = 1;
pub const SET_FEATURES: u32 = 2;
pub const SET_OWNER: u32 = 3;
pub const SET_MEM_TABLE: u32 = 5;
pub const SET_VRING_NUM: u32 = 8;
pub const SET_VRING_ADDR: u32 = 9;
pub const SET_VRING_BASE: u32 = 10;
pub const GET_VRING_BASE: u32 = 11;
pub const SET_VRING_KICK: u32 = 12;
pub const SET_VRING_CALL: u32 = 13;
pub const GET_PROTOCOL_FEATURES: u32 = 15;
pub const SET_PROTOCOL_FEATURES: u32 = 16;
pub const GET_QUEUE_NUM: u32 = 17;
pub const SET_VRING_ENABLE: u32 = 18;
pub const GET_CONFIG: u32 = 24;
pub const SET_CONFIG: u32 = 25;

/// `VIRTIO_F_VERSION_1` (feature bit 32), mandatory for this subset.
pub const VIRTIO_F_VERSION_1: u64 = 1 << 32;
/// Probe-pinned vring size cap for vhost-user-blk (QEMU/qsd advertise 128).
pub const QUEUE_NUM_MAX: u32 = 128;
/// Config-space bytes fetched once at bind (virtio_blk_config is 60 bytes).
pub const CONFIG_SIZE: u32 = 64;

/// Decoded 12-byte message header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub request: u32,
    pub flags: u32,
    pub size: u32,
}

impl Header {
    pub fn encode(self) -> [u8; HEADER_SIZE] {
        let mut bytes = [0u8; HEADER_SIZE];
        bytes[0..4].copy_from_slice(&self.request.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.flags.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.size.to_le_bytes());
        bytes
    }

    /// Fail closed on short buffers, unknown version bits or oversized payloads.
    pub fn decode(bytes: &[u8]) -> Result<Self, VhostError> {
        if bytes.len() < HEADER_SIZE {
            return Err(VhostError::Protocol("short header"));
        }
        let request = u32::from_le_bytes(bytes[0..4].try_into().expect("4 bytes"));
        let flags = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
        let size = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
        if flags & FLAG_VERSION == 0 {
            return Err(VhostError::Protocol("header lacks version 1"));
        }
        if size as usize > MAX_PAYLOAD {
            return Err(VhostError::Protocol("payload exceeds subset bound"));
        }
        Ok(Self {
            request,
            flags,
            size,
        })
    }
}

/// `VhostUserU64` payload (features, protocol features, queue num, kick/call values).
pub fn u64_payload(value: u64) -> [u8; 8] {
    value.to_le_bytes()
}

pub fn parse_u64(payload: &[u8]) -> Result<u64, VhostError> {
    if payload.len() != 8 {
        return Err(VhostError::Protocol("u64 payload length"));
    }
    Ok(u64::from_le_bytes(
        payload[0..8].try_into().expect("8 bytes"),
    ))
}

/// `VhostUserVringState` payload: index + num (SET_VRING_NUM/BASE/ENABLE).
pub fn vring_state(index: u32, num: u32) -> [u8; 8] {
    let mut bytes = [0u8; 8];
    bytes[0..4].copy_from_slice(&index.to_le_bytes());
    bytes[4..8].copy_from_slice(&num.to_le_bytes());
    bytes
}

/// `VhostUserVringAddr` payload (40 bytes). Field order matches QEMU: descriptor, used,
/// avail, log. `log_guest_addr` is 0 (no logging in this subset).
pub fn vring_addr(index: u32, desc: u64, used: u64, avail: u64) -> [u8; 40] {
    let mut bytes = [0u8; 40];
    bytes[0..4].copy_from_slice(&index.to_le_bytes());
    // flags = 0: no VHOST_USER_VRING_NOFD_MASK, addresses are valid.
    bytes[8..16].copy_from_slice(&desc.to_le_bytes());
    bytes[16..24].copy_from_slice(&used.to_le_bytes());
    bytes[24..32].copy_from_slice(&avail.to_le_bytes());
    bytes
}

/// One `VhostUserMemoryRegion` (32 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRegion {
    pub guest_phys_addr: u64,
    pub memory_size: u64,
    pub userspace_addr: u64,
    pub mmap_offset: u64,
}

/// `VhostUserMemory` payload for exactly one region (8 + 32 bytes); the region's fd is
/// passed out-of-band via SCM_RIGHTS.
pub fn mem_table(region: MemoryRegion) -> [u8; 40] {
    let mut bytes = [0u8; 40];
    bytes[0..4].copy_from_slice(&1u32.to_le_bytes()); // nregions
    // bytes[4..8] padding = 0
    bytes[8..16].copy_from_slice(&region.guest_phys_addr.to_le_bytes());
    bytes[16..24].copy_from_slice(&region.memory_size.to_le_bytes());
    bytes[24..32].copy_from_slice(&region.userspace_addr.to_le_bytes());
    bytes[32..40].copy_from_slice(&region.mmap_offset.to_le_bytes());
    bytes
}

/// `VhostUserConfig` request/reply prefix (offset, size, flags).
pub fn config_prefix(offset: u32, size: u32) -> [u8; 12] {
    let mut bytes = [0u8; 12];
    bytes[0..4].copy_from_slice(&offset.to_le_bytes());
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    bytes
}

/// Full GET_CONFIG request payload: the 12-byte prefix plus `size` zero region bytes.
/// libvhost-user echoes hdr.size back as the reply length, so the request must already
/// carry the whole window (QEMU `vhost_user_get_config` parity); a prefix-only request
/// gets a truncated reply.
pub fn config_request(offset: u32, size: u32) -> Vec<u8> {
    let mut bytes = config_prefix(offset, size).to_vec();
    bytes.resize(12 + size as usize, 0);
    bytes
}

/// Validate a GET_CONFIG reply prefix and return the config bytes.
pub fn parse_config_reply(payload: &[u8], offset: u32, size: u32) -> Result<Vec<u8>, VhostError> {
    if payload.len() < 12 + size as usize {
        return Err(VhostError::Protocol("short config reply"));
    }
    let got_offset = u32::from_le_bytes(payload[0..4].try_into().expect("4 bytes"));
    let got_size = u32::from_le_bytes(payload[4..8].try_into().expect("4 bytes"));
    if got_offset != offset || got_size != size {
        return Err(VhostError::Protocol("config reply window mismatch"));
    }
    Ok(payload[12..12 + size as usize].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip_and_fail_closed_decode() {
        let header = Header {
            request: GET_FEATURES,
            flags: FLAG_VERSION | FLAG_REPLY,
            size: 8,
        };
        assert_eq!(Header::decode(&header.encode()).unwrap(), header);
        assert!(Header::decode(&[0; 11]).is_err());
        // Missing version bit is refused.
        let mut bytes = header.encode();
        bytes[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(Header::decode(&bytes).is_err());
        // Oversized payload is refused before any allocation.
        let mut bytes = header.encode();
        bytes[8..12].copy_from_slice(&(MAX_PAYLOAD as u32 + 1).to_le_bytes());
        assert!(Header::decode(&bytes).is_err());
    }

    #[test]
    fn payload_shapes_match_the_pinned_layouts() {
        assert_eq!(parse_u64(&u64_payload(0x1234)).unwrap(), 0x1234);
        assert!(parse_u64(&[0; 7]).is_err());
        let state = vring_state(0, 128);
        assert_eq!(&state[0..4], &0u32.to_le_bytes());
        assert_eq!(&state[4..8], &128u32.to_le_bytes());
        let addr = vring_addr(0, 0x1000, 0x2000, 0x3000);
        assert_eq!(addr.len(), 40);
        assert_eq!(&addr[8..16], &0x1000u64.to_le_bytes()); // desc
        assert_eq!(&addr[16..24], &0x2000u64.to_le_bytes()); // used
        assert_eq!(&addr[24..32], &0x3000u64.to_le_bytes()); // avail
        assert_eq!(&addr[32..40], &0u64.to_le_bytes()); // log
        let table = mem_table(MemoryRegion {
            guest_phys_addr: 0x8000_0000,
            memory_size: 0x1000,
            userspace_addr: 0x7f00_0000_0000,
            mmap_offset: 0,
        });
        assert_eq!(&table[0..4], &1u32.to_le_bytes());
        assert_eq!(&table[8..16], &0x8000_0000u64.to_le_bytes());
        assert_eq!(&table[32..40], &0u64.to_le_bytes());
    }

    #[test]
    fn config_reply_window_is_checked() {
        let request = config_request(0, 4);
        assert_eq!(request.len(), 16);
        assert_eq!(&request[..12], &config_prefix(0, 4));
        let mut payload = config_prefix(0, 4).to_vec();
        payload.extend_from_slice(&[1, 2, 3, 4]);
        assert_eq!(
            parse_config_reply(&payload, 0, 4).unwrap(),
            vec![1, 2, 3, 4]
        );
        assert!(parse_config_reply(&payload, 4, 4).is_err());
        assert!(parse_config_reply(&payload[..15], 0, 4).is_err());
    }
}
