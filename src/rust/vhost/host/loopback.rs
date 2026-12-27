// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! In-process loopback slave for equivalence tests (ADR 0008): a second mapping of the
//! machine's shared memfd, walking the same split vring the canonical frontend builds.
//! It speaks the `fabric::VirtioBackend` seam only — no socket, no daemon — so machine
//! tests can compare canonical-blk and host-path outcomes byte-for-byte on one guest.
//! Sector pattern and request layout match `devices::virtio_blk` exactly.

use fabric::{BackendError, SharedBacking, VirtioBackend, VirtioDeviceInfo, VirtioQueue};

use crate::linux::Memfd;
use crate::proto::{QUEUE_NUM_MAX, VIRTIO_F_VERSION_1};

const SECTOR_SIZE: usize = 512;
const MAX_BLK_DATA: usize = 1024 * 1024;
const F_NEXT: u16 = 1;
const F_WRITE: u16 = 2;
const BLK_T_IN: u32 = 0;
const BLK_T_OUT: u32 = 1;
const BLK_T_FLUSH: u32 = 4;
const BLK_S_OK: u8 = 0;
const BLK_S_IOERR: u8 = 1;
const BLK_S_UNSUPP: u8 = 2;

/// Deterministic sector image over a shared-memfd alias. `kick` processes all pending
/// avail entries synchronously (the "daemon" runs in-process); `poll` reports the
/// completion edge once, mirroring the call-eventfd drain of the real master.
pub struct LoopbackBlk {
    mem: Memfd,
    gpa_base: u64,
    disk: Vec<u8>,
    queue: Option<VirtioQueue>,
    negotiated: bool,
    last_avail: u16,
    used_idx: u16,
    pending: bool,
}

impl LoopbackBlk {
    /// `mem` must be a second mapping of the machine's shared RAM (same fd); `gpa_base`
    /// is that region's guest-physical base.
    pub fn new(mem: Memfd, gpa_base: u64, sectors: u64) -> Self {
        let disk: Vec<u8> = (0..sectors as usize * SECTOR_SIZE)
            .map(|index| ((index / SECTOR_SIZE) * 7 + 13) as u8)
            .collect();
        Self {
            mem,
            gpa_base,
            disk,
            queue: None,
            negotiated: false,
            last_avail: 0,
            used_idx: 0,
            pending: false,
        }
    }

    /// Borrow the owned image bytes (equivalence assertions).
    pub fn image_slice(&self) -> &[u8] {
        &self.disk
    }

    fn offset(&self, gpa: u64, len: usize) -> Result<usize, BackendError> {
        let offset = gpa
            .checked_sub(self.gpa_base)
            .filter(|offset| *offset + len as u64 <= self.mem.len() as u64)
            .ok_or(BackendError::HostFailure(
                "loopback ring outside shared region",
            ))?;
        Ok(offset as usize)
    }

    fn read_u16(&self, gpa: u64) -> Result<u16, BackendError> {
        let at = self.offset(gpa, 2)?;
        Ok(u16::from_le_bytes(
            self.mem.as_bytes()[at..at + 2].try_into().unwrap(),
        ))
    }

    fn read_u32(&self, gpa: u64) -> Result<u32, BackendError> {
        let at = self.offset(gpa, 4)?;
        Ok(u32::from_le_bytes(
            self.mem.as_bytes()[at..at + 4].try_into().unwrap(),
        ))
    }

    fn read_u64(&self, gpa: u64) -> Result<u64, BackendError> {
        let at = self.offset(gpa, 8)?;
        Ok(u64::from_le_bytes(
            self.mem.as_bytes()[at..at + 8].try_into().unwrap(),
        ))
    }

    fn write_u16(&mut self, gpa: u64, value: u16) -> Result<(), BackendError> {
        let at = self.offset(gpa, 2)?;
        self.mem.as_bytes_mut()[at..at + 2].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn write_u32(&mut self, gpa: u64, value: u32) -> Result<(), BackendError> {
        let at = self.offset(gpa, 4)?;
        self.mem.as_bytes_mut()[at..at + 4].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn capacity(&self) -> u64 {
        (self.disk.len() / SECTOR_SIZE) as u64
    }

    fn range_ok(&self, sector: u64, len: usize) -> bool {
        len != 0
            && len.is_multiple_of(SECTOR_SIZE)
            && len <= MAX_BLK_DATA
            && sector
                .checked_add((len / SECTOR_SIZE) as u64)
                .is_some_and(|end| end <= self.capacity())
    }

    /// Walk one descriptor chain and complete it into the used ring. Malformed chains
    /// report IOERR in the status byte (the canonical frontend instead stops the queue;
    /// equivalence guests only issue well-formed chains).
    fn process_chain(&mut self, queue: VirtioQueue, head: u16) -> Result<u32, BackendError> {
        let mut descs: Vec<(u64, u32, u16)> = Vec::new();
        let mut index = head;
        for _ in 0..queue.size {
            let at = queue.descriptor + u64::from(index) * 16;
            let addr = self.read_u64(at)?;
            let len = self.read_u32(at + 8)?;
            let flags = self.read_u16(at + 12)?;
            let next = self.read_u16(at + 14)?;
            descs.push((addr, len, flags));
            if flags & F_NEXT == 0 {
                break;
            }
            index = next;
        }
        // header + at least one status descriptor; last must be device-writable.
        let Some(&(status_addr, status_len, status_flags)) = descs.last() else {
            return Err(BackendError::HostFailure("loopback empty chain"));
        };
        if descs.len() < 2 || status_len < 1 || status_flags & F_WRITE == 0 {
            return Err(BackendError::HostFailure("loopback malformed chain"));
        }
        let (header_addr, header_len, _) = descs[0];
        if header_len < 16 {
            return Err(BackendError::HostFailure("loopback short header"));
        }
        let request_type = self.read_u32(header_addr)?;
        let sector = self.read_u64(header_addr + 8)?;
        let data = &descs[1..descs.len() - 1];
        let data_len: usize = data.iter().map(|(_, len, _)| *len as usize).sum();
        let mut status = BLK_S_OK;
        let mut used_len = 1u32;
        match request_type {
            BLK_T_IN => {
                if !self.range_ok(sector, data_len)
                    || data.iter().any(|(_, _, flags)| flags & F_WRITE == 0)
                {
                    status = BLK_S_IOERR;
                } else {
                    let start = sector as usize * SECTOR_SIZE;
                    let mut cursor = 0usize;
                    for &(addr, len, _) in data {
                        let at = self.offset(addr, len as usize)?;
                        self.mem.as_bytes_mut()[at..at + len as usize].copy_from_slice(
                            &self.disk[start + cursor..start + cursor + len as usize],
                        );
                        cursor += len as usize;
                    }
                    used_len = data_len as u32 + 1;
                }
            }
            BLK_T_OUT => {
                if !self.range_ok(sector, data_len)
                    || data.iter().any(|(_, _, flags)| flags & F_WRITE != 0)
                {
                    status = BLK_S_IOERR;
                } else {
                    let start = sector as usize * SECTOR_SIZE;
                    let mut payload = Vec::with_capacity(data_len);
                    for &(addr, len, _) in data {
                        let at = self.offset(addr, len as usize)?;
                        payload.extend_from_slice(&self.mem.as_bytes()[at..at + len as usize]);
                    }
                    self.disk[start..start + data_len].copy_from_slice(&payload);
                }
            }
            BLK_T_FLUSH => {}
            _ => status = BLK_S_UNSUPP,
        }
        let at = self.offset(status_addr, 1)?;
        self.mem.as_bytes_mut()[at] = status;
        Ok(used_len)
    }
}

impl VirtioBackend for LoopbackBlk {
    fn info(&self) -> VirtioDeviceInfo {
        VirtioDeviceInfo {
            device_id: 2,
            features: VIRTIO_F_VERSION_1,
            config: self.capacity().to_le_bytes().to_vec(),
            queue_max: QUEUE_NUM_MAX,
        }
    }

    fn features(&self) -> u64 {
        VIRTIO_F_VERSION_1
    }

    fn set_features(&mut self, features: u64) -> Result<(), BackendError> {
        if features != VIRTIO_F_VERSION_1 {
            return Err(BackendError::HostFailure("loopback feature subset"));
        }
        self.negotiated = true;
        Ok(())
    }

    fn read_config(&self, offset: u64, output: &mut [u8]) -> Result<(), BackendError> {
        let capacity = self.capacity().to_le_bytes();
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        for (index, byte) in output.iter_mut().enumerate() {
            *byte = start
                .checked_add(index)
                .and_then(|at| capacity.get(at))
                .copied()
                .unwrap_or(0);
        }
        Ok(())
    }

    fn write_config(&mut self, _offset: u64, _input: &[u8]) -> Result<(), BackendError> {
        Ok(())
    }

    fn configure_queue(&mut self, index: u16, queue: VirtioQueue) -> Result<(), BackendError> {
        if index != 0 {
            return Err(BackendError::HostFailure("loopback multiqueue"));
        }
        if !queue.ready {
            self.queue = None;
            return Ok(());
        }
        if queue.size == 0 || queue.size > QUEUE_NUM_MAX || !queue.size.is_power_of_two() {
            return Err(BackendError::HostFailure("loopback queue size"));
        }
        self.queue = Some(queue);
        self.last_avail = 0;
        self.used_idx = 0;
        Ok(())
    }

    fn kick(&mut self, index: u16) -> Result<(), BackendError> {
        let queue = self
            .queue
            .filter(|_| index == 0 && self.negotiated)
            .ok_or(BackendError::HostFailure("loopback kick before bring-up"))?;
        let avail_idx = self.read_u16(queue.driver + 2)?;
        while self.last_avail != avail_idx {
            let slot = u64::from(self.last_avail % queue.size as u16);
            let head = self.read_u16(queue.driver + 4 + slot * 2)?;
            let used_len = self.process_chain(queue, head)?;
            let used_slot = u64::from(self.used_idx % queue.size as u16);
            self.write_u32(queue.device + 4 + used_slot * 8, u32::from(head))?;
            self.write_u32(queue.device + 8 + used_slot * 8, used_len)?;
            self.used_idx = self.used_idx.wrapping_add(1);
            self.write_u16(queue.device + 2, self.used_idx)?;
            self.last_avail = self.last_avail.wrapping_add(1);
            self.pending = true;
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<bool, BackendError> {
        let signaled = self.pending;
        self.pending = false;
        Ok(signaled)
    }

    fn reset(&mut self) {
        self.queue = None;
        self.negotiated = false;
        self.pending = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fabric::SharedBacking;

    const BASE: u64 = 0x8000_0000;
    const DESC: u64 = BASE + 0x1000;
    const AVAIL: u64 = BASE + 0x2000;
    const USED: u64 = BASE + 0x3000;
    const HEADER: u64 = BASE + 0x4000;
    const DATA: u64 = BASE + 0x5000;
    const STATUS: u64 = BASE + 0x6000;

    /// Build a 3-descriptor chain (header/data/status) and publish it in the avail ring.
    fn setup(bytes: &mut [u8], request_type: u32, sector: u64, data_flags: u16) {
        bytes[(HEADER - BASE) as usize..(HEADER - BASE) as usize + 4]
            .copy_from_slice(&request_type.to_le_bytes());
        bytes[(HEADER - BASE) as usize + 8..(HEADER - BASE) as usize + 16]
            .copy_from_slice(&sector.to_le_bytes());
        let write_desc =
            |bytes: &mut [u8], index: usize, addr: u64, len: u32, flags: u16, next: u16| {
                let at = (DESC - BASE) as usize + index * 16;
                bytes[at..at + 8].copy_from_slice(&addr.to_le_bytes());
                bytes[at + 8..at + 12].copy_from_slice(&len.to_le_bytes());
                bytes[at + 12..at + 14].copy_from_slice(&flags.to_le_bytes());
                bytes[at + 14..at + 16].copy_from_slice(&next.to_le_bytes());
            };
        write_desc(bytes, 0, HEADER, 16, F_NEXT, 1);
        write_desc(bytes, 1, DATA, 512, F_NEXT | data_flags, 2);
        write_desc(bytes, 2, STATUS, 1, F_WRITE, 0);
        let at = (AVAIL - BASE) as usize;
        bytes[at + 2..at + 4].copy_from_slice(&1u16.to_le_bytes());
        bytes[at + 4..at + 6].copy_from_slice(&0u16.to_le_bytes());
    }

    fn queue() -> VirtioQueue {
        VirtioQueue {
            size: 8,
            descriptor: DESC,
            driver: AVAIL,
            device: USED,
            ready: true,
        }
    }

    #[test]
    fn in_and_out_requests_match_the_canonical_pattern() {
        let mut mem = Memfd::new(0x10_000).unwrap();
        setup(mem.as_bytes_mut(), BLK_T_IN, 1, F_WRITE);
        let alias = Memfd::from_fd(mem.dup_fd().unwrap(), 0x10_000).unwrap();
        let mut blk = LoopbackBlk::new(alias, BASE, 16);
        assert_eq!(blk.info().queue_max, 128);
        assert!(blk.set_features(0).is_err());
        blk.set_features(VIRTIO_F_VERSION_1).unwrap();
        blk.configure_queue(0, queue()).unwrap();
        assert!(blk.kick(1).is_err());
        blk.kick(0).unwrap();
        let bytes = mem.as_bytes();
        // Sector 1 pattern byte: 1*7+13 = 20.
        assert!(
            bytes[(DATA - BASE) as usize..(DATA - BASE) as usize + 512]
                .iter()
                .all(|byte| *byte == 20)
        );
        assert_eq!(bytes[(STATUS - BASE) as usize], BLK_S_OK);
        let used = (USED - BASE) as usize;
        assert_eq!(
            u16::from_le_bytes(bytes[used + 2..used + 4].try_into().unwrap()),
            1
        );
        assert_eq!(
            u32::from_le_bytes(bytes[used + 4..used + 8].try_into().unwrap()),
            0
        );
        assert_eq!(
            u32::from_le_bytes(bytes[used + 8..used + 12].try_into().unwrap()),
            513
        );
        // One completion edge, then silence.
        assert!(blk.poll().unwrap());
        assert!(!blk.poll().unwrap());
        // OUT: guest payload lands in the owned image.
        let bytes = mem.as_bytes_mut();
        bytes[(DATA - BASE) as usize..(DATA - BASE) as usize + 512].fill(0xaa);
        setup(bytes, BLK_T_OUT, 2, 0);
        let avail = (AVAIL - BASE) as usize;
        bytes[avail + 2..avail + 4].copy_from_slice(&2u16.to_le_bytes());
        blk.kick(0).unwrap();
        assert_eq!(blk.image_slice()[2 * 512..3 * 512], [0xaa; 512][..]);
        assert!(blk.poll().unwrap());
        // Reset drops negotiation; the media persists.
        blk.reset();
        assert!(blk.kick(0).is_err());
        assert_eq!(blk.image_slice()[2 * 512], 0xaa);
    }

    #[test]
    fn out_of_range_requests_report_ioerr() {
        let mut mem = Memfd::new(0x10_000).unwrap();
        setup(mem.as_bytes_mut(), BLK_T_IN, 16, F_WRITE); // capacity is 16 sectors
        let alias = Memfd::from_fd(mem.dup_fd().unwrap(), 0x10_000).unwrap();
        let mut blk = LoopbackBlk::new(alias, BASE, 16);
        blk.set_features(VIRTIO_F_VERSION_1).unwrap();
        blk.configure_queue(0, queue()).unwrap();
        blk.kick(0).unwrap();
        assert_eq!(mem.as_bytes()[(STATUS - BASE) as usize], BLK_S_IOERR);
        let used = (USED - BASE) as usize;
        assert_eq!(
            u32::from_le_bytes(mem.as_bytes()[used + 8..used + 12].try_into().unwrap()),
            1
        );
    }
}
