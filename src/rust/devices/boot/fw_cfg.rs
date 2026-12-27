// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! QEMU fw_cfg MMIO frontend (`qemu,fw-cfg-mmio`, root `/fw-cfg@10100000`).
//!
//! Semantics pinned against QEMU 11.1.3 probes (`evidence/log/c6-platform/qemu-qtest.json`):
//! data at +0x00 (byte-stream reads of 1..8 bytes, writes ignored), selector at +0x08
//! (2-byte big-endian write selects a key and rewinds the cursor; the region is
//! write-only, CPU reads fault), DMA at +0x10 (reads return the "QEMU CFG" signature;
//! big-endian address writes trigger a transfer). Selector endianness pinned by
//! `fw-cfg-selector-probe.json`: an LE store of 0x0005 reads zero, the BE store 0x0500
//! selects NB_CPUS. The qtest probe's zero selector read-back is a qtest artifact: a
//! real CPU load at +0x08 takes a load access fault (QEMU's ctl ops have no .read).
//! The item set is the fixed deterministic subset simIR models; guest-controlled DMA
//! lengths are bounded by [`MAX_DMA_LEN`] and fail closed with the ERROR control bit.
//! DMA control bits follow `standard-headers/linux/qemu_fw_cfg.h`: ERROR=0x01,
//! READ=0x02, SKIP=0x04, SELECT=0x08, WRITE=0x10 (pinned by `fw_cfg_dma_repro.py`).

use fabric::{Device, DmaRequest, FabricError, Window};

use crate::codec::{DeviceStateError, StateDecoder, put_bytes, put_u16, put_u32, put_u64};

/// `FW_CFG_SIGNATURE`: the four bytes "QEMU".
pub const FW_CFG_SIGNATURE: u16 = 0x0000;
/// `FW_CFG_ID`: 3 advertises the DMA interface (and versioning).
pub const FW_CFG_ID: u16 = 0x0001;
/// `FW_CFG_UUID`: 16 zero bytes (simIR has no host UUID input).
pub const FW_CFG_UUID: u16 = 0x0002;
/// `FW_CFG_NOGRAPHIC`: 1 (both engines run with -nographic).
pub const FW_CFG_NOGRAPHIC: u16 = 0x0004;
/// `FW_CFG_NB_CPUS`: hart count as a little-endian u16.
pub const FW_CFG_NB_CPUS: u16 = 0x0005;
/// `FW_CFG_BOOT_MENU`: 0.
pub const FW_CFG_BOOT_MENU: u16 = 0x000e;
/// `FW_CFG_FILE_DIR`: big-endian count plus `FWCfgFile` records.
pub const FW_CFG_FILE_DIR: u16 = 0x0019;
/// Selector of the single modeled file entry (`etc/boot-fail-wait`).
pub const FW_CFG_BOOT_FAIL_WAIT: u16 = 0x0020;

/// DMA signature read from +0x10: "QEMU CFG" as a little-endian u64.
pub const FW_CFG_DMA_SIGNATURE: u64 = 0x4746_4320_554d_4551;

/// `FW_CFG_DMA_CTL_ERROR`.
const CTL_ERROR: u32 = 0x01;
/// `FW_CFG_DMA_CTL_READ`.
const CTL_READ: u32 = 0x02;
/// `FW_CFG_DMA_CTL_SKIP`.
const CTL_SKIP: u32 = 0x04;
/// `FW_CFG_DMA_CTL_SELECT` (key in the upper 16 control bits).
const CTL_SELECT: u32 = 0x08;
/// `FW_CFG_DMA_CTL_WRITE`.
const CTL_WRITE: u32 = 0x10;

/// Upper bound for one guest-requested DMA transfer; longer requests set ERROR. This keeps
/// per-access kernel work bounded regardless of guest-controlled length fields.
pub const MAX_DMA_LEN: usize = 64 * 1024;

/// Size of the guest-resident `FWCfgDmaAccess` structure (control/length/address, BE).
const DMA_ACCESS_SIZE: usize = 16;

/// One DMA transfer in flight. Every phase maps to exactly one [`DmaRequest`]; the kernel
/// pumps them between MMIO accesses so the device never touches guest RAM directly.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FwCfgDma {
    Idle,
    /// Read the 16-byte big-endian FWCfgDmaAccess at the guest-supplied address.
    ReadAccess {
        dma_addr: u64,
    },
    /// READ: write item bytes (zero-padded) into guest RAM.
    ReadData {
        dma_addr: u64,
        guest_addr: u64,
        payload: Vec<u8>,
    },
    /// WRITE: drain guest bytes; no modeled item is writable, so this always ends in ERROR.
    WriteData {
        dma_addr: u64,
        guest_addr: u64,
        len: usize,
    },
    /// Write the final control word (BE32) back to the access structure.
    WriteControl {
        dma_addr: u64,
        control: u32,
    },
}

/// Deterministic fw_cfg frontend with a fixed item set and a bounded DMA engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FwCfg {
    window: Window,
    /// Sorted (selector, bytes) items; built once at construction from the hart count.
    items: Vec<(u16, Vec<u8>)>,
    selector: u16,
    cursor: usize,
    dma_hi: u32,
    dma: FwCfgDma,
}

impl FwCfg {
    /// Build the frontend for a board with `harts` harts (advertised via FW_CFG_NB_CPUS).
    pub fn new(base: u64, size: u64, harts: usize) -> Self {
        let mut file_dir = Vec::with_capacity(4 + 64);
        file_dir.extend_from_slice(&1u32.to_be_bytes());
        file_dir.extend_from_slice(&4u32.to_be_bytes());
        file_dir.extend_from_slice(&FW_CFG_BOOT_FAIL_WAIT.to_be_bytes());
        file_dir.extend_from_slice(&0u16.to_be_bytes());
        let mut name = [0u8; 56];
        name[..18].copy_from_slice(b"etc/boot-fail-wait");
        file_dir.extend_from_slice(&name);
        let mut items = vec![
            (FW_CFG_SIGNATURE, b"QEMU".to_vec()),
            (FW_CFG_ID, 3u32.to_le_bytes().to_vec()),
            (FW_CFG_UUID, vec![0u8; 16]),
            (FW_CFG_NOGRAPHIC, 1u16.to_le_bytes().to_vec()),
            (
                FW_CFG_NB_CPUS,
                (harts.min(u16::MAX as usize) as u16).to_le_bytes().to_vec(),
            ),
            (FW_CFG_BOOT_MENU, 0u16.to_le_bytes().to_vec()),
            (FW_CFG_FILE_DIR, file_dir),
            (FW_CFG_BOOT_FAIL_WAIT, 0xffff_ffffu32.to_le_bytes().to_vec()),
        ];
        items.sort_by_key(|(selector, _)| *selector);
        Self {
            window: Window::new(base, size),
            items,
            selector: 0,
            cursor: 0,
            dma_hi: 0,
            dma: FwCfgDma::Idle,
        }
    }

    /// Canonical checkpoint state (ADR 0011): selector, cursor, DMA high word, DMA phase.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        put_u16(out, self.selector);
        put_u64(out, self.cursor as u64);
        put_u32(out, self.dma_hi);
        match &self.dma {
            FwCfgDma::Idle => out.push(0),
            FwCfgDma::ReadAccess { dma_addr } => {
                out.push(1);
                put_u64(out, *dma_addr);
            }
            FwCfgDma::ReadData {
                dma_addr,
                guest_addr,
                payload,
            } => {
                out.push(2);
                put_u64(out, *dma_addr);
                put_u64(out, *guest_addr);
                put_bytes(out, payload, "fw_cfg dma payload")?;
            }
            FwCfgDma::WriteData {
                dma_addr,
                guest_addr,
                len,
            } => {
                out.push(3);
                put_u64(out, *dma_addr);
                put_u64(out, *guest_addr);
                put_u64(out, *len as u64);
            }
            FwCfgDma::WriteControl { dma_addr, control } => {
                out.push(4);
                put_u64(out, *dma_addr);
                put_u32(out, *control);
            }
        }
        Ok(())
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let selector = decoder.u16()?;
        let cursor_u64 = decoder.u64()?;
        let cursor = usize::try_from(cursor_u64).map_err(|_| DeviceStateError::OutOfRange {
            field: "fw_cfg.cursor",
            value: cursor_u64,
        })?;
        let dma_hi = decoder.u32()?;
        let dma = match decoder.u8()? {
            0 => FwCfgDma::Idle,
            1 => FwCfgDma::ReadAccess {
                dma_addr: decoder.u64()?,
            },
            2 => {
                let dma_addr = decoder.u64()?;
                let guest_addr = decoder.u64()?;
                let len = decoder.u32()? as usize;
                if len > MAX_DMA_LEN {
                    return Err(DeviceStateError::OutOfRange {
                        field: "fw_cfg.read_len",
                        value: len as u64,
                    });
                }
                let payload = decoder.bytes(len)?.to_vec();
                FwCfgDma::ReadData {
                    dma_addr,
                    guest_addr,
                    payload,
                }
            }
            3 => {
                let dma_addr = decoder.u64()?;
                let guest_addr = decoder.u64()?;
                let raw_len = decoder.u64()?;
                let len = usize::try_from(raw_len)
                    .ok()
                    .filter(|len| *len <= MAX_DMA_LEN)
                    .ok_or(DeviceStateError::OutOfRange {
                        field: "fw_cfg.write_len",
                        value: raw_len,
                    })?;
                FwCfgDma::WriteData {
                    dma_addr,
                    guest_addr,
                    len,
                }
            }
            4 => {
                let dma_addr = decoder.u64()?;
                let control = decoder.u32()?;
                FwCfgDma::WriteControl { dma_addr, control }
            }
            tag => {
                return Err(DeviceStateError::BadTag {
                    field: "fw_cfg.dma",
                    value: u64::from(tag),
                });
            }
        };
        decoder.finish()?;
        self.selector = selector;
        self.cursor = cursor;
        self.dma_hi = dma_hi;
        self.dma = dma;
        Ok(())
    }

    fn item(&self, selector: u16) -> Option<&[u8]> {
        self.items
            .binary_search_by_key(&selector, |(key, _)| *key)
            .ok()
            .map(|index| self.items[index].1.as_slice())
    }

    /// Consume `width` bytes from the selected item; missing bytes read as zero (QEMU
    /// zero-fills past the item end and unknown selectors read as zero).
    fn data_read(&mut self, width: u32) -> u64 {
        let item = self.item(self.selector).unwrap_or(&[]);
        let mut value = 0u64;
        for index in 0..width as usize {
            let byte = item.get(self.cursor + index).copied().unwrap_or(0);
            value |= u64::from(byte) << (8 * index);
        }
        self.cursor = self.cursor.saturating_add(width as usize);
        value
    }

    fn start_dma(&mut self, dma_addr: u64) {
        if self.dma == FwCfgDma::Idle {
            self.dma = FwCfgDma::ReadAccess { dma_addr };
        }
    }

    /// Parse the access structure and schedule the requested operation. Read failures
    /// abort silently back to Idle (the access structure itself is untrustworthy).
    fn accept_access(&mut self, dma_addr: u64, data: Vec<u8>) {
        if data.len() != DMA_ACCESS_SIZE {
            self.dma = FwCfgDma::Idle;
            return;
        }
        let control = u32::from_be_bytes(data[0..4].try_into().expect("4 bytes"));
        let length = u32::from_be_bytes(data[4..8].try_into().expect("4 bytes")) as usize;
        let guest_addr = u64::from_be_bytes(data[8..16].try_into().expect("8 bytes"));
        if control & CTL_SELECT != 0 {
            self.selector = (control >> 16) as u16;
            self.cursor = 0;
        }
        if length > MAX_DMA_LEN {
            self.dma = FwCfgDma::WriteControl {
                dma_addr,
                control: CTL_ERROR,
            };
            return;
        }
        if control & CTL_READ != 0 {
            let item = self.item(self.selector).unwrap_or(&[]);
            let mut payload = vec![0u8; length];
            let available = item.len().saturating_sub(self.cursor);
            let copied = available.min(length);
            payload[..copied].copy_from_slice(&item[self.cursor..self.cursor + copied]);
            self.cursor = self.cursor.saturating_add(length);
            self.dma = FwCfgDma::ReadData {
                dma_addr,
                guest_addr,
                payload,
            };
        } else if control & CTL_WRITE != 0 {
            self.dma = FwCfgDma::WriteData {
                dma_addr,
                guest_addr,
                len: length,
            };
        } else if control & CTL_SKIP != 0 {
            self.cursor = self.cursor.saturating_add(length);
            self.dma = FwCfgDma::WriteControl {
                dma_addr,
                control: 0,
            };
        } else {
            self.dma = FwCfgDma::WriteControl {
                dma_addr,
                control: 0,
            };
        }
    }
}

impl Device for FwCfg {
    fn base(&self) -> u64 {
        self.window.base()
    }

    fn size(&self) -> u64 {
        self.window.size()
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if offset < 0x08 {
            return Ok(self.data_read(width));
        }
        if offset < 0x10 {
            // QEMU's ctl region is write-only: CPU reads of the selector (and the gap
            // bytes up to the DMA region) take a load access fault.
            return Err(FabricError::Unmapped {
                addr: self.window.base().saturating_add(offset),
            });
        }
        // DMA signature bytes, little-endian "QEMU CFG", sliced by the access offset.
        let shift = 8 * (offset - 0x10);
        let mask = if width == 8 {
            u64::MAX
        } else {
            (1u64 << (8 * width)) - 1
        };
        Ok((FW_CFG_DMA_SIGNATURE >> shift) & mask)
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        self.window.check(offset, width)?;
        if offset < 0x08 {
            return Ok(());
        }
        if offset == 0x08 && width == 2 {
            // QEMU's ctl ops are DEVICE_BIG_ENDIAN: an LE guest stores the key swapped.
            self.selector = (value as u16).swap_bytes();
            self.cursor = 0;
            return Ok(());
        }
        if offset >= 0x10 {
            match (offset, width) {
                (0x10, 4) => self.dma_hi = (value as u32).swap_bytes(),
                (0x14, 4) => {
                    let low = (value as u32).swap_bytes();
                    self.start_dma((u64::from(self.dma_hi) << 32) | u64::from(low));
                }
                (0x10, 8) => self.start_dma(value.swap_bytes()),
                _ => {}
            }
        }
        Ok(())
    }

    fn take_dma(&mut self) -> Option<DmaRequest> {
        match &self.dma {
            FwCfgDma::Idle => None,
            FwCfgDma::ReadAccess { dma_addr } => Some(DmaRequest {
                addr: *dma_addr,
                bytes: vec![0; DMA_ACCESS_SIZE],
                write: false,
            }),
            FwCfgDma::ReadData {
                guest_addr,
                payload,
                ..
            } => Some(DmaRequest {
                addr: *guest_addr,
                bytes: payload.clone(),
                write: true,
            }),
            FwCfgDma::WriteData {
                guest_addr, len, ..
            } => Some(DmaRequest {
                addr: *guest_addr,
                bytes: vec![0; *len],
                write: false,
            }),
            FwCfgDma::WriteControl { dma_addr, control } => Some(DmaRequest {
                addr: *dma_addr,
                bytes: control.to_be_bytes().to_vec(),
                write: true,
            }),
        }
    }

    fn complete_dma(&mut self, request: DmaRequest, data: Vec<u8>) -> Result<(), FabricError> {
        let ok = data.len() == request.bytes.len();
        match std::mem::replace(&mut self.dma, FwCfgDma::Idle) {
            FwCfgDma::ReadAccess { dma_addr } => self.accept_access(dma_addr, data),
            FwCfgDma::ReadData { dma_addr, .. } => {
                self.dma = FwCfgDma::WriteControl {
                    dma_addr,
                    control: if ok { 0 } else { CTL_ERROR },
                };
            }
            FwCfgDma::WriteData { dma_addr, .. } => {
                // No modeled item is writable: WRITE always reports ERROR (QEMU parity).
                self.dma = FwCfgDma::WriteControl {
                    dma_addr,
                    control: CTL_ERROR,
                };
            }
            FwCfgDma::WriteControl { .. } => {}
            FwCfgDma::Idle => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x1010_0000;

    fn fw(harts: usize) -> FwCfg {
        FwCfg::new(BASE, 0x18, harts)
    }

    fn select(dev: &mut FwCfg, key: u16) {
        // Guest convention: the selector store is big-endian (QEMU ctl ops parity).
        dev.write(0x08, 2, u64::from(key.swap_bytes())).unwrap();
    }

    #[test]
    fn items_match_the_qemu_probe_values() {
        let mut dev = fw(2);
        select(&mut dev, FW_CFG_SIGNATURE);
        assert_eq!(
            dev.read(0, 4).unwrap(),
            u64::from(u32::from_le_bytes(*b"QEMU"))
        );
        select(&mut dev, FW_CFG_ID);
        assert_eq!(dev.read(0, 4).unwrap(), 3);
        select(&mut dev, FW_CFG_NB_CPUS);
        assert_eq!(dev.read(0, 2).unwrap(), 2);
        select(&mut dev, FW_CFG_NOGRAPHIC);
        assert_eq!(dev.read(0, 2).unwrap(), 1);
        select(&mut dev, FW_CFG_UUID);
        assert_eq!(dev.read(0, 8).unwrap(), 0);
        assert_eq!(dev.read(0, 8).unwrap(), 0);
        // Reads past the item end zero-fill; unknown selectors read as zero.
        assert_eq!(dev.read(0, 1).unwrap(), 0);
        select(&mut dev, 0x7777);
        assert_eq!(dev.read(0, 8).unwrap(), 0);
        // Selector reads fault (QEMU's ctl ops are write-only); data writes are ignored.
        assert!(matches!(
            dev.read(0x08, 2),
            Err(FabricError::Unmapped { .. })
        ));
        select(&mut dev, FW_CFG_ID);
        dev.write(0, 4, 0xdead_beef).unwrap();
        assert_eq!(dev.read(0, 4).unwrap(), 3);
        // A little-endian key store selects the swapped (unknown) key: reads zero.
        dev.write(0x08, 2, u64::from(FW_CFG_NB_CPUS)).unwrap();
        assert_eq!(dev.read(0, 2).unwrap(), 0);
    }

    #[test]
    fn file_dir_is_big_endian_and_names_the_boot_fail_wait_file() {
        let mut dev = fw(1);
        select(&mut dev, FW_CFG_FILE_DIR);
        let mut bytes = Vec::new();
        for _ in 0..17 {
            bytes.extend_from_slice(&dev.read(0, 4).unwrap().to_le_bytes()[..4]);
        }
        assert_eq!(&bytes[0..4], &1u32.to_be_bytes());
        assert_eq!(&bytes[4..8], &4u32.to_be_bytes());
        assert_eq!(&bytes[8..10], &0x0020u16.to_be_bytes());
        assert_eq!(&bytes[10..12], &0u16.to_be_bytes());
        assert_eq!(&bytes[12..30], b"etc/boot-fail-wait");
        assert!(bytes[30..68].iter().all(|byte| *byte == 0));
        select(&mut dev, FW_CFG_BOOT_FAIL_WAIT);
        assert_eq!(dev.read(0, 4).unwrap(), 0xffff_ffff);
    }

    #[test]
    fn dma_control_bits_match_the_qemu_header() {
        // standard-headers/linux/qemu_fw_cfg.h: an earlier revision swapped
        // SKIP/SELECT/WRITE, which made SELECT|READ act as WRITE|READ on QEMU.
        assert_eq!(CTL_ERROR, 0x01);
        assert_eq!(CTL_READ, 0x02);
        assert_eq!(CTL_SKIP, 0x04);
        assert_eq!(CTL_SELECT, 0x08);
        assert_eq!(CTL_WRITE, 0x10);
    }

    #[test]
    fn dma_signature_and_byte_order_follow_qemu() {
        let mut dev = fw(1);
        assert_eq!(dev.read(0x10, 8).unwrap(), FW_CFG_DMA_SIGNATURE);
        assert_eq!(dev.read(0x10, 4).unwrap(), 0x554d_4551);
        // Guest stores the DMA address big-endian: an 8-byte write arrives byte-swapped.
        let guest_addr = 0x8000_1000u64;
        dev.write(0x10, 8, guest_addr.swap_bytes()).unwrap();
        let request = dev.take_dma().unwrap();
        assert_eq!(request.addr, guest_addr);
        assert_eq!(request.bytes.len(), DMA_ACCESS_SIZE);
        assert!(!request.write);
        // Split 4-byte writes carry the same big-endian convention.
        let mut dev = fw(1);
        dev.write(0x10, 4, u64::from(((guest_addr >> 32) as u32).swap_bytes()))
            .unwrap();
        assert_eq!(dev.take_dma(), None);
        dev.write(0x14, 4, u64::from((guest_addr as u32).swap_bytes()))
            .unwrap();
        assert_eq!(dev.take_dma().unwrap().addr, guest_addr);
    }

    fn access_bytes(control: u32, length: u32, address: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&control.to_be_bytes());
        bytes.extend_from_slice(&length.to_be_bytes());
        bytes.extend_from_slice(&address.to_be_bytes());
        bytes
    }

    #[test]
    fn dma_read_selects_zero_pads_and_writes_back_control() {
        let mut dev = fw(1);
        let dma_addr = 0x8000_2000u64;
        let guest_addr = 0x8000_3000u64;
        dev.write(0x10, 8, dma_addr.swap_bytes()).unwrap();
        let request = dev.take_dma().unwrap();
        // SELECT key 0x0001 (ID) + READ of 8 bytes: item is 4 bytes, tail zero-pads.
        let control = (u32::from(FW_CFG_ID) << 16) | CTL_SELECT | CTL_READ;
        dev.complete_dma(request, access_bytes(control, 8, guest_addr))
            .unwrap();
        let request = dev.take_dma().unwrap();
        assert!(request.write);
        assert_eq!(request.addr, guest_addr);
        assert_eq!(request.bytes, vec![3, 0, 0, 0, 0, 0, 0, 0]);
        let echoed = request.bytes.clone();
        dev.complete_dma(request, echoed).unwrap();
        let request = dev.take_dma().unwrap();
        assert_eq!(request.addr, dma_addr);
        assert_eq!(request.bytes, 0u32.to_be_bytes());
        dev.complete_dma(request, vec![0; 4]).unwrap();
        assert_eq!(dev.take_dma(), None);
    }

    #[test]
    fn dma_failures_are_bounded_and_fail_closed() {
        let mut dev = fw(1);
        let dma_addr = 0x8000_2000u64;
        // Oversized length sets ERROR without allocating guest-controlled memory.
        dev.write(0x10, 8, dma_addr.swap_bytes()).unwrap();
        let request = dev.take_dma().unwrap();
        let control = (u32::from(FW_CFG_ID) << 16) | CTL_SELECT | CTL_READ;
        dev.complete_dma(
            request,
            access_bytes(control, (MAX_DMA_LEN + 1) as u32, 0x8000_3000),
        )
        .unwrap();
        let request = dev.take_dma().unwrap();
        assert_eq!(request.bytes, CTL_ERROR.to_be_bytes());
        dev.complete_dma(request, vec![0; 4]).unwrap();
        // WRITE is never supported: the drained bytes still end in ERROR.
        dev.write(0x10, 8, dma_addr.swap_bytes()).unwrap();
        let request = dev.take_dma().unwrap();
        dev.complete_dma(request, access_bytes(CTL_WRITE, 4, 0x8000_3000))
            .unwrap();
        let request = dev.take_dma().unwrap();
        assert!(!request.write);
        dev.complete_dma(request, vec![1, 2, 3, 4]).unwrap();
        let request = dev.take_dma().unwrap();
        assert_eq!(request.bytes, CTL_ERROR.to_be_bytes());
        dev.complete_dma(request, vec![0; 4]).unwrap();
        // A failed access-structure read aborts to Idle with no control write-back.
        dev.write(0x10, 8, dma_addr.swap_bytes()).unwrap();
        let request = dev.take_dma().unwrap();
        dev.complete_dma(request, Vec::new()).unwrap();
        assert_eq!(dev.take_dma(), None);
        // SKIP advances the cursor within the selected item.
        dev.write(0x10, 8, dma_addr.swap_bytes()).unwrap();
        let request = dev.take_dma().unwrap();
        let control = (u32::from(FW_CFG_BOOT_FAIL_WAIT) << 16) | CTL_SELECT | CTL_SKIP;
        dev.complete_dma(request, access_bytes(control, 2, 0))
            .unwrap();
        let request = dev.take_dma().unwrap();
        dev.complete_dma(request, vec![0; 4]).unwrap();
        assert_eq!(dev.read(0, 2).unwrap(), 0xffff);
    }

    #[test]
    fn window_straddles_are_bad_access() {
        let mut dev = fw(1);
        assert!(matches!(
            dev.read(0x14, 8),
            Err(FabricError::Unmapped { .. })
        ));
        assert!(dev.write(0x18, 4, 0).is_err());
    }
}
