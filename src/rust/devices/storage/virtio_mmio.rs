// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Modern virtio-mmio (version 2) transport frontend (`virtio,mmio`).
//!
//! Semantics pinned against QEMU 11.1.3 probes (`evidence/log/c6-platform/qemu-qtest.json`):
//! the DTS window is 0x1000 but only the first 0x200 bytes decode (offsets >= 0x200 are
//! unmapped); register accesses below 0x100 must be 4 bytes wide (other widths read 0 and
//! writes are ignored); config space at 0x100+ allows byte-granular access. Empty slots
//! report magic/version/vendor with device ID 0. Legacy-only registers are ignored in v2.
//!
//! The data plane never touches guest RAM directly: descriptor/avail/used walks and sector
//! payloads flow through the two-phase [`fabric::Device::take_dma`]/`complete_dma` seam, one
//! bounded request per phase. Malformed chains or failed transfers stop the queue
//! (fail-closed, no panic); request payloads are capped at [`MAX_BLK_DATA`].
//!
//! Host mode (ADR 0008): the frontend keeps only a cold [`fabric::VirtioDeviceInfo`]
//! snapshot and emits batch edge events ([`HostEvents`]); the dynamic backend lives in
//! the machine layer, so this model stays `Clone + Eq` and no dyn dispatch enters MMIO.

use fabric::{
    Device, DmaRequest, FabricError, VirtioBackend, VirtioDeviceInfo, VirtioQueue, Window,
};

use crate::codec::{
    DeviceStateError, StateDecoder, put_bool, put_bytes, put_u8, put_u16, put_u32, put_u64,
};
use crate::virtio_blk::{
    BLK_S_IOERR, BLK_S_OK, BLK_S_UNSUPP, BLK_T_FLUSH, BLK_T_IN, BLK_T_OUT, MAX_BLK_DATA,
    VIRTIO_F_VERSION_1, VirtioBlk,
};

/// `VIRTIO_MMIO_MAGIC_VALUE` ("virt" little-endian).
pub const VIRTIO_MMIO_MAGIC: u32 = 0x7472_6976;
/// Modern transport version.
pub const VIRTIO_MMIO_VERSION: u32 = 2;
/// QEMU's virtio-mmio vendor ID.
pub const VIRTIO_MMIO_VENDOR: u32 = 0x554d_4551;
/// virtio-blk device ID.
pub const VIRTIO_ID_BLK: u32 = 2;
/// Maximum queue size advertised by `QUEUE_NUM_MAX`.
pub const QUEUE_NUM_MAX: u32 = 256;
/// Decoded register/config region; the rest of the 0x1000 DTS window is unmapped.
pub const DECODE_SIZE: u64 = 0x200;

const F_NEXT: u16 = 1;
const F_WRITE: u16 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FEATURES_OK: u8 = 8;
const INT_VRING: u32 = 1;

/// Statically dispatched data-plane choice; no dyn dispatch enters the MMIO path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VirtioDataPlane {
    Empty,
    Blk(VirtioBlk),
    /// Host passthrough: a bind-time snapshot only; the live backend is machine-owned.
    Host(VirtioDeviceInfo),
}

/// Batch edge events drained by the machine after MMIO writes (ADR 0008). One drain per
/// pump pass; the kernel never sees a socket, fd or host clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HostEvents {
    /// Guest wrote status 0: stop the vring and drop negotiation.
    pub reset: bool,
    /// Queue geometry/ready changed (0x044/0x0c0); carries the full snapshot.
    pub queue: Option<VirtioQueue>,
    /// DRIVER_OK edge: the negotiated driver feature word.
    pub features: Option<u64>,
    /// Queue notify (0x050) passed the bring-up guards.
    pub kick: bool,
}

/// One phase of the descriptor walk; each maps to exactly one [`DmaRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum BlkPhase {
    #[default]
    Idle,
    AvailIdx,
    AvailRing,
    Descriptor,
    Header,
    DataOut,
    DataIn,
    Status,
    UsedElem,
    UsedIdx,
}

/// Per-request walk state. `broken` stops the queue permanently (until device reset) after
/// a malformed chain or a failed DMA transfer; the guest sees no used-ring progress.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct BlkWork {
    phase: BlkPhase,
    broken: bool,
    head: u16,
    desc_idx: u16,
    chain: u16,
    /// 0: expecting the 16-byte request header; 1: data descriptors then status byte.
    stage: u8,
    cur_addr: u64,
    cur_len: u32,
    cur_flags: u16,
    cur_next: u16,
    req_type: u32,
    sector: u64,
    /// OUT: accumulated guest payload; IN: sector payload read from the image.
    data: Vec<u8>,
    /// IN: device-writable data descriptors in chain order.
    data_descs: Vec<(u64, u32)>,
    data_len: usize,
    in_index: usize,
    in_offset: usize,
    /// Device-writable bytes reported in the used element (IN data + status byte).
    used_len: u32,
    status: u8,
    status_addr: u64,
    overflow: bool,
}

/// Modern virtio-mmio frontend with one queue (index 0) and an optional blk data plane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtioMmio {
    window: Window,
    backend: VirtioDataPlane,
    device_features_sel: u32,
    driver_features_sel: u32,
    driver_features: [u32; 2],
    queue_sel: u32,
    queue: VirtioQueue,
    last_avail: u16,
    used_idx: u16,
    status: u8,
    isr: u32,
    work: BlkWork,
    host_events: HostEvents,
}

impl VirtioMmio {
    /// An empty slot: magic/version/vendor only, device ID 0 (QEMU probe parity).
    pub fn new(base: u64, size: u64) -> Self {
        Self::with_backend(base, size, VirtioDataPlane::Empty)
    }

    /// Bind a canonical blk image once during cold construction.
    pub fn with_blk(base: u64, size: u64, blk: VirtioBlk) -> Self {
        Self::with_backend(base, size, VirtioDataPlane::Blk(blk))
    }

    /// Bind a host backend snapshot once during cold construction (ADR 0008). The live
    /// backend is injected into the machine layer; this model only mirrors registers.
    pub fn with_host(base: u64, size: u64, info: VirtioDeviceInfo) -> Self {
        Self::with_backend(base, size, VirtioDataPlane::Host(info))
    }

    fn with_backend(base: u64, size: u64, backend: VirtioDataPlane) -> Self {
        Self {
            window: Window::new(base, size),
            backend,
            device_features_sel: 0,
            driver_features_sel: 0,
            driver_features: [0; 2],
            queue_sel: 0,
            queue: VirtioQueue::default(),
            last_avail: 0,
            used_idx: 0,
            status: 0,
            isr: 0,
            work: BlkWork::default(),
            host_events: HostEvents::default(),
        }
    }

    /// Level-triggered PLIC output: high while any interrupt status bit is set.
    pub fn irq_pending(&self) -> bool {
        self.isr != 0
    }

    /// The bound canonical image, if any (diagnostics/tests).
    pub fn image(&self) -> Option<&[u8]> {
        match &self.backend {
            VirtioDataPlane::Blk(blk) => Some(blk.image_slice()),
            VirtioDataPlane::Empty | VirtioDataPlane::Host(_) => None,
        }
    }

    /// The host snapshot, if this slot is in host mode (machine bind/diagnostics).
    pub fn host_info(&self) -> Option<&VirtioDeviceInfo> {
        match &self.backend {
            VirtioDataPlane::Host(info) => Some(info),
            VirtioDataPlane::Empty | VirtioDataPlane::Blk(_) => None,
        }
    }

    /// Drain the pending host edge events (one call per machine pump pass).
    pub fn take_host_events(&mut self) -> HostEvents {
        std::mem::take(&mut self.host_events)
    }

    /// Raise the vring interrupt after the host backend reports completion.
    pub fn host_interrupt(&mut self) {
        self.isr |= INT_VRING;
    }

    /// Fail-closed stop after a host backend error: no further kicks until device reset.
    pub fn fail_host(&mut self) {
        self.work.broken = true;
        self.work.phase = BlkPhase::Idle;
    }

    fn encode_phase(out: &mut Vec<u8>, phase: BlkPhase) {
        let tag = match phase {
            BlkPhase::Idle => 0,
            BlkPhase::AvailIdx => 1,
            BlkPhase::AvailRing => 2,
            BlkPhase::Descriptor => 3,
            BlkPhase::Header => 4,
            BlkPhase::DataOut => 5,
            BlkPhase::DataIn => 6,
            BlkPhase::Status => 7,
            BlkPhase::UsedElem => 8,
            BlkPhase::UsedIdx => 9,
        };
        put_u8(out, tag);
    }

    fn decode_phase(tag: u8) -> Result<BlkPhase, DeviceStateError> {
        Ok(match tag {
            0 => BlkPhase::Idle,
            1 => BlkPhase::AvailIdx,
            2 => BlkPhase::AvailRing,
            3 => BlkPhase::Descriptor,
            4 => BlkPhase::Header,
            5 => BlkPhase::DataOut,
            6 => BlkPhase::DataIn,
            7 => BlkPhase::Status,
            8 => BlkPhase::UsedElem,
            9 => BlkPhase::UsedIdx,
            other => {
                return Err(DeviceStateError::BadTag {
                    field: "virtio.phase",
                    value: u64::from(other),
                });
            }
        })
    }

    fn encode_queue(out: &mut Vec<u8>, queue: VirtioQueue) {
        put_u32(out, queue.size);
        put_u64(out, queue.descriptor);
        put_u64(out, queue.driver);
        put_u64(out, queue.device);
        put_bool(out, queue.ready);
    }

    fn decode_queue(decoder: &mut StateDecoder<'_>) -> Result<VirtioQueue, DeviceStateError> {
        Ok(VirtioQueue {
            size: decoder.u32()?,
            descriptor: decoder.u64()?,
            driver: decoder.u64()?,
            device: decoder.u64()?,
            ready: decoder.bool("virtio.queue.ready")?,
        })
    }

    /// Canonical checkpoint state (ADR 0011): blk image bytes plus transport and walk state.
    /// Host-backed slots fail closed because the live backend is machine-owned.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        match &self.backend {
            VirtioDataPlane::Empty => out.push(0),
            VirtioDataPlane::Blk(blk) => {
                out.push(1);
                put_bytes(out, blk.image_slice(), "virtio-blk image")?;
            }
            VirtioDataPlane::Host(_) => {
                return Err(DeviceStateError::Unsupported("virtio-mmio host backend"));
            }
        }
        put_u32(out, self.device_features_sel);
        put_u32(out, self.driver_features_sel);
        put_u32(out, self.driver_features[0]);
        put_u32(out, self.driver_features[1]);
        put_u32(out, self.queue_sel);
        Self::encode_queue(out, self.queue);
        put_u16(out, self.last_avail);
        put_u16(out, self.used_idx);
        put_u8(out, self.status);
        put_u32(out, self.isr);
        Self::encode_phase(out, self.work.phase);
        put_bool(out, self.work.broken);
        put_u16(out, self.work.head);
        put_u16(out, self.work.desc_idx);
        put_u16(out, self.work.chain);
        put_u8(out, self.work.stage);
        put_u64(out, self.work.cur_addr);
        put_u32(out, self.work.cur_len);
        put_u16(out, self.work.cur_flags);
        put_u16(out, self.work.cur_next);
        put_u32(out, self.work.req_type);
        put_u64(out, self.work.sector);
        put_bytes(out, &self.work.data, "virtio.work.data")?;
        let descs = u32::try_from(self.work.data_descs.len()).map_err(|_| {
            DeviceStateError::OutOfRange {
                field: "virtio.work.data_descs",
                value: self.work.data_descs.len() as u64,
            }
        })?;
        put_u32(out, descs);
        for &(addr, len) in &self.work.data_descs {
            put_u64(out, addr);
            put_u32(out, len);
        }
        put_u64(out, self.work.data_len as u64);
        put_u64(out, self.work.in_index as u64);
        put_u64(out, self.work.in_offset as u64);
        put_u32(out, self.work.used_len);
        put_u8(out, self.work.status);
        put_u64(out, self.work.status_addr);
        put_bool(out, self.work.overflow);
        Ok(())
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let backend_tag = decoder.u8()?;
        let image = match (backend_tag, &self.backend) {
            (0, VirtioDataPlane::Empty) => None,
            (1, VirtioDataPlane::Blk(target)) => {
                let len = decoder.u32()? as usize;
                let raw = decoder.bytes(len)?;
                let blk = VirtioBlk::new(raw.to_vec())
                    .map_err(|_| DeviceStateError::Invalid("virtio-blk image"))?;
                if blk.capacity_sectors() != target.capacity_sectors() {
                    return Err(DeviceStateError::ShapeMismatch("virtio-blk capacity"));
                }
                Some(blk)
            }
            (0, _) | (1, _) => return Err(DeviceStateError::ShapeMismatch("virtio backend")),
            (2, _) => {
                return Err(DeviceStateError::Unsupported("virtio-mmio host backend"));
            }
            (tag, _) => {
                return Err(DeviceStateError::BadTag {
                    field: "virtio.backend",
                    value: u64::from(tag),
                });
            }
        };
        let device_features_sel = decoder.u32()?;
        let driver_features_sel = decoder.u32()?;
        let driver_features = [decoder.u32()?, decoder.u32()?];
        let queue_sel = decoder.u32()?;
        let queue = Self::decode_queue(&mut decoder)?;
        let last_avail = decoder.u16()?;
        let used_idx = decoder.u16()?;
        let status = decoder.u8()?;
        let isr = decoder.u32()?;
        let phase = Self::decode_phase(decoder.u8()?)?;
        let broken = decoder.bool("virtio.work.broken")?;
        let head = decoder.u16()?;
        let desc_idx = decoder.u16()?;
        let chain = decoder.u16()?;
        let stage = decoder.u8()?;
        let cur_addr = decoder.u64()?;
        let cur_len = decoder.u32()?;
        let cur_flags = decoder.u16()?;
        let cur_next = decoder.u16()?;
        let req_type = decoder.u32()?;
        let sector = decoder.u64()?;
        let data_len_raw = decoder.u32()? as usize;
        if data_len_raw > MAX_BLK_DATA {
            return Err(DeviceStateError::OutOfRange {
                field: "virtio.work.data",
                value: data_len_raw as u64,
            });
        }
        let data = decoder.bytes(data_len_raw)?.to_vec();
        let desc_count = decoder.u32()? as usize;
        if desc_count > QUEUE_NUM_MAX as usize {
            return Err(DeviceStateError::OutOfRange {
                field: "virtio.work.data_descs",
                value: desc_count as u64,
            });
        }
        let mut data_descs = Vec::with_capacity(desc_count);
        for _ in 0..desc_count {
            let addr = decoder.u64()?;
            let len = decoder.u32()?;
            data_descs.push((addr, len));
        }
        let data_len_raw = decoder.u64()?;
        let data_len = usize::try_from(data_len_raw).map_err(|_| DeviceStateError::OutOfRange {
            field: "virtio.work.data_len",
            value: data_len_raw,
        })?;
        let in_index_raw = decoder.u64()?;
        let in_index = usize::try_from(in_index_raw).map_err(|_| DeviceStateError::OutOfRange {
            field: "virtio.work.in_index",
            value: in_index_raw,
        })?;
        let in_offset_raw = decoder.u64()?;
        let in_offset =
            usize::try_from(in_offset_raw).map_err(|_| DeviceStateError::OutOfRange {
                field: "virtio.work.in_offset",
                value: in_offset_raw,
            })?;
        let used_len = decoder.u32()?;
        let status_byte = decoder.u8()?;
        let status_addr = decoder.u64()?;
        let overflow = decoder.bool("virtio.work.overflow")?;
        decoder.finish()?;

        if queue.size != 0 && (queue.size > self.queue_num_max() || !queue.size.is_power_of_two()) {
            return Err(DeviceStateError::Invalid("virtio.queue.size"));
        }
        if isr & !INT_VRING != 0 {
            return Err(DeviceStateError::Invalid("virtio.isr"));
        }
        if stage > 1 {
            return Err(DeviceStateError::Invalid("virtio.work.stage"));
        }
        if status_byte > BLK_S_UNSUPP {
            return Err(DeviceStateError::Invalid("virtio.work.status"));
        }
        if data_len > MAX_BLK_DATA && !overflow {
            return Err(DeviceStateError::Invalid("virtio.work.data_len"));
        }
        if in_index > data_descs.len() || in_offset > data.len() {
            return Err(DeviceStateError::Invalid("virtio.work.cursor"));
        }

        let backend = match image {
            Some(blk) => VirtioDataPlane::Blk(blk),
            None => VirtioDataPlane::Empty,
        };
        self.backend = backend;
        self.device_features_sel = device_features_sel;
        self.driver_features_sel = driver_features_sel;
        self.driver_features = driver_features;
        self.queue_sel = queue_sel;
        self.queue = queue;
        self.last_avail = last_avail;
        self.used_idx = used_idx;
        self.status = status;
        self.isr = isr;
        self.work = BlkWork {
            phase,
            broken,
            head,
            desc_idx,
            chain,
            stage,
            cur_addr,
            cur_len,
            cur_flags,
            cur_next,
            req_type,
            sector,
            data,
            data_descs,
            data_len,
            in_index,
            in_offset,
            used_len,
            status: status_byte,
            status_addr,
            overflow,
        };
        self.host_events = HostEvents::default();
        Ok(())
    }

    fn blk(&self) -> Option<&VirtioBlk> {
        match &self.backend {
            VirtioDataPlane::Blk(blk) => Some(blk),
            VirtioDataPlane::Empty | VirtioDataPlane::Host(_) => None,
        }
    }

    fn present(&self) -> bool {
        !matches!(self.backend, VirtioDataPlane::Empty)
    }

    fn device_id(&self) -> u32 {
        match &self.backend {
            VirtioDataPlane::Blk(_) => VIRTIO_ID_BLK,
            VirtioDataPlane::Host(info) => info.device_id,
            VirtioDataPlane::Empty => 0,
        }
    }

    fn queue_num_max(&self) -> u32 {
        match &self.backend {
            VirtioDataPlane::Host(info) => info.queue_max,
            VirtioDataPlane::Empty | VirtioDataPlane::Blk(_) => QUEUE_NUM_MAX,
        }
    }

    fn device_features(&self) -> u64 {
        match &self.backend {
            VirtioDataPlane::Blk(blk) => blk.features(),
            VirtioDataPlane::Host(info) => info.features,
            VirtioDataPlane::Empty => 0,
        }
    }

    fn driver_features(&self) -> u64 {
        u64::from(self.driver_features[0]) | (u64::from(self.driver_features[1]) << 32)
    }

    fn reset(&mut self) {
        self.device_features_sel = 0;
        self.driver_features_sel = 0;
        self.driver_features = [0; 2];
        self.queue_sel = 0;
        self.queue = VirtioQueue::default();
        self.last_avail = 0;
        self.used_idx = 0;
        self.status = 0;
        self.isr = 0;
        self.work = BlkWork::default();
        if let VirtioDataPlane::Blk(blk) = &mut self.backend {
            blk.reset();
        }
        if self.host_info().is_some() {
            self.host_events = HostEvents {
                reset: true,
                ..HostEvents::default()
            };
        }
    }

    fn notify(&mut self, index: u32) {
        if index != 0
            || !self.present()
            || !self.queue.ready
            || self.queue.size == 0
            || self.status & STATUS_DRIVER_OK == 0
            || self.driver_features() & VIRTIO_F_VERSION_1 == 0
            || self.work.broken
            || self.work.phase != BlkPhase::Idle
        {
            return;
        }
        match &self.backend {
            VirtioDataPlane::Blk(_) => self.work.phase = BlkPhase::AvailIdx,
            VirtioDataPlane::Host(_) => self.host_events.kick = true,
            VirtioDataPlane::Empty => {}
        }
    }

    fn write_status(&mut self, value: u32) {
        let value = value as u8;
        if value == 0 {
            self.reset();
            return;
        }
        if value & STATUS_FEATURES_OK != 0 {
            let driver = self.driver_features();
            let device = self.device_features();
            if driver & !device != 0 || driver & VIRTIO_F_VERSION_1 == 0 {
                // QEMU's virtio core refuses FEATURES_OK on an invalid negotiation.
                self.status = value & !STATUS_FEATURES_OK;
                return;
            }
        }
        let had_driver_ok = self.status & STATUS_DRIVER_OK != 0;
        self.status = value;
        if !had_driver_ok && value & STATUS_DRIVER_OK != 0 && self.host_info().is_some() {
            self.host_events.features = Some(self.driver_features());
        }
    }

    fn set_queue_address(high_part: bool, slot: &mut u64, value: u32) {
        if high_part {
            *slot = (*slot & 0xffff_ffff) | (u64::from(value) << 32);
        } else {
            *slot = (*slot & !0xffff_ffff) | u64::from(value);
        }
    }

    /// Descriptor-table/ring address for the current phase, or None when guest-supplied
    /// arithmetic overflows (the queue is stopped fail-closed).
    fn ring_addr(&mut self, base: u64, offset: u64) -> Option<u64> {
        let addr = base.checked_add(offset);
        if addr.is_none() {
            self.work.broken = true;
            self.work.phase = BlkPhase::Idle;
        }
        addr
    }

    fn read_request(&mut self, addr: u64, len: usize) -> Option<DmaRequest> {
        Some(DmaRequest {
            addr,
            bytes: vec![0; len],
            write: false,
        })
    }

    fn write_request(&mut self, addr: u64, bytes: Vec<u8>) -> Option<DmaRequest> {
        Some(DmaRequest {
            addr,
            bytes,
            write: true,
        })
    }

    fn stop_queue(&mut self) {
        self.work.broken = true;
        self.work.phase = BlkPhase::Idle;
        self.work.data = Vec::new();
        self.work.data_descs = Vec::new();
    }

    /// Begin the status/used tail once the chain's final (status) descriptor is parsed.
    fn finish_request(&mut self) {
        let Some(capacity) = self.blk().map(VirtioBlk::capacity_sectors) else {
            self.stop_queue();
            return;
        };
        let sectors = self.work.data_len / 512;
        let range_ok = self
            .work
            .sector
            .checked_add(sectors as u64)
            .is_some_and(|end| end <= capacity);
        match self.work.req_type {
            BLK_T_IN | BLK_T_OUT => {
                if self.work.overflow || !self.work.data_len.is_multiple_of(512) || !range_ok {
                    self.work.status = BLK_S_IOERR;
                } else if self.work.req_type == BLK_T_IN && self.work.data_len > 0 {
                    let payload = match &self.backend {
                        VirtioDataPlane::Blk(blk) => {
                            blk.read_sectors(self.work.sector, self.work.data_len)
                        }
                        VirtioDataPlane::Empty | VirtioDataPlane::Host(_) => None,
                    };
                    match payload {
                        Some(data) => self.work.data = data,
                        None => self.work.status = BLK_S_IOERR,
                    }
                }
            }
            BLK_T_FLUSH => {
                if self.work.data_len != 0 {
                    self.work.status = BLK_S_IOERR;
                }
            }
            _ => self.work.status = BLK_S_UNSUPP,
        }
        if self.work.req_type == BLK_T_OUT && self.work.status == BLK_S_OK && self.work.data_len > 0
        {
            let written = match &mut self.backend {
                VirtioDataPlane::Blk(blk) => blk.write_sectors(self.work.sector, &self.work.data),
                VirtioDataPlane::Empty | VirtioDataPlane::Host(_) => false,
            };
            if !written {
                self.work.status = BLK_S_IOERR;
            }
        }
        if self.work.req_type == BLK_T_IN
            && self.work.status == BLK_S_OK
            && !self.work.data_descs.is_empty()
        {
            self.work.in_index = 0;
            self.work.in_offset = 0;
            self.work.phase = BlkPhase::DataIn;
        } else {
            self.work.phase = BlkPhase::Status;
        }
    }

    /// Advance the descriptor walk after the current descriptor has been consumed.
    fn accept_descriptor(&mut self, data: &[u8]) {
        self.work.cur_addr = u64::from_le_bytes(data[0..8].try_into().expect("8 bytes"));
        self.work.cur_len = u32::from_le_bytes(data[8..12].try_into().expect("4 bytes"));
        self.work.cur_flags = u16::from_le_bytes(data[12..14].try_into().expect("2 bytes"));
        self.work.cur_next = u16::from_le_bytes(data[14..16].try_into().expect("2 bytes"));
        self.work.chain += 1;
        if u32::from(self.work.chain) > self.queue.size {
            self.stop_queue();
            return;
        }
        if self.work.stage == 0 {
            // The first descriptor must be the 16-byte device-readable request header.
            if self.work.cur_len != 16
                || self.work.cur_flags & F_WRITE != 0
                || self.work.cur_flags & F_NEXT == 0
            {
                self.stop_queue();
                return;
            }
            self.work.phase = BlkPhase::Header;
            return;
        }
        if self.work.cur_flags & F_NEXT != 0 {
            // A data descriptor. IN targets are recorded for the payload write-back; OUT
            // payloads are drained now (unless the request already exceeded the cap).
            let writable = self.work.cur_flags & F_WRITE != 0;
            match self.work.req_type {
                BLK_T_IN if writable => {
                    self.work
                        .data_descs
                        .push((self.work.cur_addr, self.work.cur_len));
                    self.work.used_len = self.work.used_len.saturating_add(self.work.cur_len);
                }
                BLK_T_OUT if !writable => {}
                BLK_T_IN | BLK_T_OUT => {
                    // Wrong direction for a known request type: malformed chain.
                    self.stop_queue();
                    return;
                }
                _ => {
                    // Unknown request types still consume the chain; the status byte
                    // reports UNSUPP and no sector payload is transferred (QEMU parity).
                    if writable {
                        self.work.used_len = self.work.used_len.saturating_add(self.work.cur_len);
                    }
                }
            }
            self.work.data_len = self
                .work
                .data_len
                .saturating_add(self.work.cur_len as usize);
            if self.work.data_len > MAX_BLK_DATA {
                self.work.overflow = true;
            }
            if self.work.req_type == BLK_T_OUT && !self.work.overflow {
                self.work.phase = BlkPhase::DataOut;
            } else {
                self.work.desc_idx = self.work.cur_next;
                self.work.phase = BlkPhase::Descriptor;
            }
            return;
        }
        // Final descriptor: the device-writable status byte.
        if self.work.cur_len != 1 || self.work.cur_flags & F_WRITE == 0 {
            self.stop_queue();
            return;
        }
        self.work.status_addr = self.work.cur_addr;
        self.work.used_len = self.work.used_len.saturating_add(1);
        self.finish_request();
    }
}

impl Device for VirtioMmio {
    fn base(&self) -> u64 {
        self.window.base()
    }

    fn size(&self) -> u64 {
        self.window.size()
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        if offset
            .checked_add(u64::from(width))
            .is_none_or(|end| end > DECODE_SIZE)
        {
            return Err(FabricError::Unmapped {
                addr: self.window.base().saturating_add(offset),
            });
        }
        if offset >= 0x100 {
            let mut bytes = [0u8; 8];
            match &self.backend {
                VirtioDataPlane::Blk(blk) => {
                    blk.config_read(offset - 0x100, &mut bytes[..width as usize]);
                }
                VirtioDataPlane::Host(info) => {
                    let start = (offset - 0x100) as usize;
                    for (index, byte) in bytes[..width as usize].iter_mut().enumerate() {
                        *byte = info.config.get(start + index).copied().unwrap_or(0);
                    }
                }
                VirtioDataPlane::Empty => {}
            }
            return Ok(bytes[..width as usize]
                .iter()
                .enumerate()
                .fold(0, |value, (index, byte)| {
                    value | (u64::from(*byte) << (8 * index))
                }));
        }
        if width != 4 {
            return Ok(0);
        }
        let present = self.present();
        Ok(u64::from(match offset {
            0x000 => VIRTIO_MMIO_MAGIC,
            0x004 => VIRTIO_MMIO_VERSION,
            0x008 => self.device_id(),
            0x00c => VIRTIO_MMIO_VENDOR,
            0x010 if present => {
                let features = self.device_features();
                match self.device_features_sel {
                    0 => features as u32,
                    1 => (features >> 32) as u32,
                    _ => 0,
                }
            }
            0x034 if present && self.queue_sel == 0 => self.queue_num_max(),
            0x044 if present && self.queue_sel == 0 => u32::from(self.queue.ready),
            0x060 => self.isr,
            0x070 => u32::from(self.status),
            0x0b0 | 0x0b4 if present => 0xffff_ffff,
            _ => 0,
        }))
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        if offset
            .checked_add(u64::from(width))
            .is_none_or(|end| end > DECODE_SIZE)
        {
            return Err(FabricError::Unmapped {
                addr: self.window.base().saturating_add(offset),
            });
        }
        if offset >= 0x100 || width != 4 || !self.present() {
            // Config writes are device-owned (ignored); empty slots ignore all writes.
            return Ok(());
        }
        let value = value as u32;
        let queue_selected = self.queue_sel == 0;
        match offset {
            0x014 => self.device_features_sel = value,
            0x020 if self.driver_features_sel < 2 => {
                self.driver_features[self.driver_features_sel as usize] = value;
            }
            0x024 => self.driver_features_sel = value,
            0x030 => self.queue_sel = value,
            0x038 if queue_selected => {
                if value != 0 && value <= self.queue_num_max() && value.is_power_of_two() {
                    self.queue.size = value;
                }
            }
            0x044 if queue_selected => {
                self.queue.ready = value & 1 != 0;
                self.last_avail = 0;
                self.used_idx = 0;
                if !self.queue.ready {
                    self.work.phase = BlkPhase::Idle;
                }
                if self.host_info().is_some() {
                    self.host_events.queue = Some(self.queue);
                }
            }
            0x050 => self.notify(value),
            0x064 => self.isr &= !value,
            0x070 => self.write_status(value),
            0x080 if queue_selected => {
                Self::set_queue_address(false, &mut self.queue.descriptor, value);
            }
            0x084 if queue_selected => {
                Self::set_queue_address(true, &mut self.queue.descriptor, value);
            }
            0x090 if queue_selected => {
                Self::set_queue_address(false, &mut self.queue.driver, value);
            }
            0x094 if queue_selected => {
                Self::set_queue_address(true, &mut self.queue.driver, value);
            }
            0x0a0 if queue_selected => {
                Self::set_queue_address(false, &mut self.queue.device, value);
            }
            0x0a4 if queue_selected => {
                Self::set_queue_address(true, &mut self.queue.device, value);
            }
            0x0c0 if queue_selected && value == 1 => {
                self.queue.ready = false;
                self.last_avail = 0;
                self.used_idx = 0;
                self.work.phase = BlkPhase::Idle;
                if self.host_info().is_some() {
                    self.host_events.queue = Some(self.queue);
                }
            }
            // Legacy-only registers (0x028/0x03c/0x040), sel registers and everything
            // else are write-ignored in v2, matching QEMU.
            _ => {}
        }
        Ok(())
    }

    fn irq_level(&self) -> Option<bool> {
        Some(self.irq_pending())
    }

    fn take_dma(&mut self) -> Option<DmaRequest> {
        if self.work.broken || self.work.phase == BlkPhase::Idle {
            return None;
        }
        let size = u64::from(self.queue.size);
        if size == 0 {
            return None;
        }
        match self.work.phase {
            BlkPhase::Idle => None,
            BlkPhase::AvailIdx => self.read_request(self.queue.driver, 4),
            BlkPhase::AvailRing => {
                let offset = 4 + 2 * (u64::from(self.last_avail) % size);
                let addr = self.ring_addr(self.queue.driver, offset)?;
                self.read_request(addr, 2)
            }
            BlkPhase::Descriptor => {
                let offset = 16 * u64::from(self.work.desc_idx);
                let addr = self.ring_addr(self.queue.descriptor, offset)?;
                self.read_request(addr, 16)
            }
            BlkPhase::Header => self.read_request(self.work.cur_addr, 16),
            BlkPhase::DataOut => self.read_request(self.work.cur_addr, self.work.cur_len as usize),
            BlkPhase::DataIn => {
                let (addr, len) = self.work.data_descs[self.work.in_index];
                let end = self.work.in_offset + len as usize;
                let bytes = self.work.data[self.work.in_offset..end].to_vec();
                self.write_request(addr, bytes)
            }
            BlkPhase::Status => self.write_request(self.work.status_addr, vec![self.work.status]),
            BlkPhase::UsedElem => {
                let offset = 4 + 8 * (u64::from(self.used_idx) % size);
                let addr = self.ring_addr(self.queue.device, offset)?;
                let mut bytes = Vec::with_capacity(8);
                bytes.extend_from_slice(&u32::from(self.work.head).to_le_bytes());
                bytes.extend_from_slice(&self.work.used_len.to_le_bytes());
                self.write_request(addr, bytes)
            }
            BlkPhase::UsedIdx => {
                let addr = self.ring_addr(self.queue.device, 2)?;
                let idx = self.used_idx.wrapping_add(1).to_le_bytes().to_vec();
                self.write_request(addr, idx)
            }
        }
    }

    fn complete_dma(&mut self, request: DmaRequest, data: Vec<u8>) -> Result<(), FabricError> {
        if data.len() != request.bytes.len() {
            // Failed transfer (range outside board RAM): stop the queue fail-closed.
            self.stop_queue();
            return Ok(());
        }
        match self.work.phase {
            BlkPhase::AvailIdx => {
                let avail_idx = u16::from_le_bytes(data[2..4].try_into().expect("2 bytes"));
                self.work.phase = if avail_idx == self.last_avail {
                    BlkPhase::Idle
                } else {
                    BlkPhase::AvailRing
                };
            }
            BlkPhase::AvailRing => {
                let head = u16::from_le_bytes(data[0..2].try_into().expect("2 bytes"));
                if u32::from(head) >= self.queue.size {
                    self.stop_queue();
                    return Ok(());
                }
                let work = &mut self.work;
                work.head = head;
                work.desc_idx = head;
                work.chain = 0;
                work.stage = 0;
                work.data = Vec::new();
                work.data_descs = Vec::new();
                work.data_len = 0;
                work.used_len = 0;
                work.overflow = false;
                work.status = BLK_S_OK;
                work.phase = BlkPhase::Descriptor;
            }
            BlkPhase::Descriptor => self.accept_descriptor(&data),
            BlkPhase::Header => {
                let work = &mut self.work;
                work.req_type = u32::from_le_bytes(data[0..4].try_into().expect("4 bytes"));
                work.sector = u64::from_le_bytes(data[8..16].try_into().expect("8 bytes"));
                work.stage = 1;
                work.desc_idx = work.cur_next;
                work.phase = BlkPhase::Descriptor;
            }
            BlkPhase::DataOut => {
                let work = &mut self.work;
                work.data.extend_from_slice(&data);
                work.desc_idx = work.cur_next;
                work.phase = BlkPhase::Descriptor;
            }
            BlkPhase::DataIn => {
                let work = &mut self.work;
                work.in_offset += work.data_descs[work.in_index].1 as usize;
                work.in_index += 1;
                work.phase = if work.in_index < work.data_descs.len() {
                    BlkPhase::DataIn
                } else {
                    BlkPhase::Status
                };
            }
            BlkPhase::Status => self.work.phase = BlkPhase::UsedElem,
            BlkPhase::UsedElem => self.work.phase = BlkPhase::UsedIdx,
            BlkPhase::UsedIdx => {
                self.used_idx = self.used_idx.wrapping_add(1);
                self.last_avail = self.last_avail.wrapping_add(1);
                self.isr |= INT_VRING;
                // Continue the batch: the next pump pass re-reads the avail index.
                self.work.phase = BlkPhase::AvailIdx;
            }
            BlkPhase::Idle => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const BASE: u64 = 0x1000_8000;
    const RAM_BASE: u64 = 0x8000_0000;

    fn image(sectors: usize) -> Vec<u8> {
        (0..sectors * 512)
            .map(|index| ((index / 512) * 7 + 13) as u8)
            .collect()
    }

    fn blk_dev(sectors: usize) -> VirtioMmio {
        VirtioMmio::with_blk(BASE, 0x1000, VirtioBlk::new(image(sectors)).unwrap())
    }

    /// Minimal guest RAM for DMA pumping: byte map keyed by physical address.
    struct GuestRam(BTreeMap<u64, u8>);

    impl GuestRam {
        fn new() -> Self {
            Self(BTreeMap::new())
        }

        fn store(&mut self, addr: u64, bytes: &[u8]) {
            for (index, byte) in bytes.iter().enumerate() {
                self.0.insert(addr + index as u64, *byte);
            }
        }

        fn load(&self, addr: u64, len: usize) -> Option<Vec<u8>> {
            (0..len as u64)
                .map(|offset| self.0.get(&(addr + offset)).copied())
                .collect()
        }

        fn u16(&self, addr: u64) -> u16 {
            u16::from_le_bytes(self.load(addr, 2).unwrap().try_into().unwrap())
        }

        fn u32(&self, addr: u64) -> u32 {
            u32::from_le_bytes(self.load(addr, 4).unwrap().try_into().unwrap())
        }
    }

    /// Pump the two-phase DMA seam to completion (bounded like the machine kernel).
    fn pump(dev: &mut VirtioMmio, ram: &mut GuestRam) {
        for _ in 0..4096 {
            let Some(request) = dev.take_dma() else {
                return;
            };
            let data = if request.write {
                ram.store(request.addr, &request.bytes);
                request.bytes.clone()
            } else {
                ram.load(request.addr, request.bytes.len())
                    .unwrap_or_default()
            };
            dev.complete_dma(request, data).unwrap();
        }
        panic!("DMA pump did not quiesce within the bounded budget");
    }

    const DESC: u64 = RAM_BASE + 0x1000;
    const AVAIL: u64 = RAM_BASE + 0x2000;
    const USED: u64 = RAM_BASE + 0x3000;
    const HEADER: u64 = RAM_BASE + 0x4000;
    const DATA: u64 = RAM_BASE + 0x5000;
    const STATUS: u64 = RAM_BASE + 0x6000;

    fn descriptor(addr: u64, len: u32, flags: u16, next: u16) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&addr.to_le_bytes());
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&next.to_le_bytes());
        bytes
    }

    /// Lay out a classic 3-descriptor chain (header, data, status) and bring the device
    /// to DRIVER_OK with queue 0 ready.
    fn setup_request(
        dev: &mut VirtioMmio,
        ram: &mut GuestRam,
        req_type: u32,
        sector: u64,
        data_len: u32,
        data_writable: bool,
    ) {
        ram.store(DESC, &descriptor(HEADER, 16, F_NEXT, 1));
        ram.store(
            DESC + 16,
            &descriptor(
                DATA,
                data_len,
                F_NEXT | if data_writable { F_WRITE } else { 0 },
                2,
            ),
        );
        ram.store(DESC + 32, &descriptor(STATUS, 1, F_WRITE, 0));
        let mut header = Vec::new();
        header.extend_from_slice(&req_type.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        header.extend_from_slice(&sector.to_le_bytes());
        ram.store(HEADER, &header);
        ram.store(AVAIL, &[0, 0, 1, 0]); // flags=0, idx=1
        ram.store(AVAIL + 4, &0u16.to_le_bytes()); // ring[0] = head 0
        ram.store(USED, &[0; 64]);

        dev.write(0x020, 4, 0).unwrap(); // driver features low
        dev.write(0x024, 4, 1).unwrap(); // sel high
        dev.write(0x020, 4, 1).unwrap(); // VERSION_1
        dev.write(0x070, 4, 1 | 2).unwrap(); // ACK | DRIVER
        dev.write(0x070, 4, 1 | 2 | 8).unwrap(); // + FEATURES_OK
        assert_eq!(dev.read(0x070, 4).unwrap() & 8, 8);
        dev.write(0x038, 4, 8).unwrap(); // queue size 8
        for (offset, addr) in [(0x080, DESC), (0x090, AVAIL), (0x0a0, USED)] {
            dev.write(offset, 4, addr as u32 as u64).unwrap();
            dev.write(offset + 4, 4, addr >> 32).unwrap();
        }
        dev.write(0x044, 4, 1).unwrap(); // ready
        dev.write(0x070, 4, 1 | 2 | 8 | 4).unwrap(); // + DRIVER_OK
    }

    #[test]
    fn empty_slot_matches_the_qemu_probe_and_decodes_only_0x200() {
        let mut dev = VirtioMmio::new(BASE, 0x1000);
        assert_eq!(dev.read(0x000, 4).unwrap(), u64::from(VIRTIO_MMIO_MAGIC));
        assert_eq!(dev.read(0x004, 4).unwrap(), 2);
        assert_eq!(dev.read(0x008, 4).unwrap(), 0);
        assert_eq!(dev.read(0x00c, 4).unwrap(), u64::from(VIRTIO_MMIO_VENDOR));
        assert_eq!(dev.read(0x034, 4).unwrap(), 0);
        assert_eq!(dev.read(0x100, 8).unwrap(), 0);
        assert_eq!(dev.read(0x010, 1).unwrap(), 0);
        dev.write(0x070, 4, 0xff).unwrap();
        assert_eq!(dev.read(0x070, 4).unwrap(), 0);
        assert_eq!(dev.take_dma(), None);
        assert!(matches!(
            dev.read(0x200, 4),
            Err(FabricError::Unmapped { addr }) if addr == BASE + 0x200
        ));
        assert!(dev.write(0x200, 4, 0).is_err());
        assert!(dev.read(0x1fc, 8).is_err());
        assert!(!dev.irq_pending());
    }

    #[test]
    fn blk_probe_values_and_feature_negotiation() {
        let mut dev = blk_dev(2048);
        assert_eq!(dev.read(0x008, 4).unwrap(), 2);
        assert_eq!(dev.read(0x010, 4).unwrap(), 0);
        dev.write(0x014, 4, 1).unwrap();
        assert_eq!(dev.read(0x010, 4).unwrap(), 1);
        dev.write(0x014, 4, 2).unwrap();
        assert_eq!(dev.read(0x010, 4).unwrap(), 0);
        assert_eq!(dev.read(0x034, 4).unwrap(), 256);
        assert_eq!(dev.read(0x0fc, 4).unwrap(), 0);
        assert_eq!(dev.read(0x0b0, 4).unwrap(), 0xffff_ffff);
        assert_eq!(dev.read(0x0b4, 4).unwrap(), 0xffff_ffff);
        assert_eq!(dev.read(0x100, 8).unwrap(), 2048);
        assert_eq!(dev.read(0x100, 1).unwrap(), 0);
        assert_eq!(dev.read(0x101, 1).unwrap(), 8);
        // FEATURES_OK without VERSION_1 is refused.
        dev.write(0x070, 4, 1 | 2 | 8).unwrap();
        assert_eq!(dev.read(0x070, 4).unwrap() & 8, 0);
        // Unsupported feature bits are refused.
        dev.write(0x020, 4, 1).unwrap();
        dev.write(0x070, 4, 1 | 2 | 8).unwrap();
        assert_eq!(dev.read(0x070, 4).unwrap() & 8, 0);
        dev.write(0x020, 4, 0).unwrap();
        dev.write(0x024, 4, 1).unwrap();
        dev.write(0x020, 4, 1).unwrap();
        dev.write(0x070, 4, 1 | 2 | 8).unwrap();
        assert_eq!(dev.read(0x070, 4).unwrap() & 8, 8);
        // Legacy registers are ignored in v2.
        dev.write(0x040, 4, 0x8000).unwrap();
        assert_eq!(dev.read(0x040, 4).unwrap(), 0);
    }

    #[test]
    fn read_request_transfers_sectors_and_raises_the_vring_interrupt() {
        let mut dev = blk_dev(2048);
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, BLK_T_IN, 3, 1024, true);
        dev.write(0x050, 4, 0).unwrap();
        pump(&mut dev, &mut ram);
        let payload = ram.load(DATA, 1024).unwrap();
        assert_eq!(payload[0], 3 * 7 + 13);
        assert_eq!(payload[512], 4 * 7 + 13);
        assert_eq!(ram.load(STATUS, 1).unwrap(), vec![BLK_S_OK]);
        assert_eq!(ram.u16(USED + 2), 1); // used.idx
        assert_eq!(ram.u32(USED + 4), 0); // used.ring[0].id = head
        assert_eq!(ram.u32(USED + 8), 1025); // len = data + status byte
        assert!(dev.irq_pending());
        assert_eq!(dev.read(0x060, 4).unwrap(), 1);
        dev.write(0x064, 4, 1).unwrap();
        assert!(!dev.irq_pending());
        assert_eq!(dev.take_dma(), None);
    }

    #[test]
    fn write_request_updates_the_image_and_reports_len_one() {
        let mut dev = blk_dev(2048);
        let mut ram = GuestRam::new();
        ram.store(DATA, &vec![0xaa; 512]);
        setup_request(&mut dev, &mut ram, BLK_T_OUT, 5, 512, false);
        dev.write(0x050, 4, 0).unwrap();
        pump(&mut dev, &mut ram);
        assert_eq!(ram.load(STATUS, 1).unwrap(), vec![BLK_S_OK]);
        assert_eq!(ram.u32(USED + 8), 1); // only the status byte is device-writable
        assert_eq!(dev.image().unwrap()[5 * 512..6 * 512], vec![0xaa; 512][..]);
        // A follow-up read observes the written sector (media persists across requests).
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, BLK_T_IN, 5, 512, true);
        dev.write(0x050, 4, 0).unwrap();
        pump(&mut dev, &mut ram);
        assert_eq!(ram.load(DATA, 512).unwrap(), vec![0xaa; 512]);
    }

    #[test]
    fn error_statuses_and_malformed_chains_fail_closed() {
        // Out-of-range sector: IOERR, still completes the used ring.
        let mut dev = blk_dev(4);
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, BLK_T_IN, 3, 1024, true);
        dev.write(0x050, 4, 0).unwrap();
        pump(&mut dev, &mut ram);
        assert_eq!(ram.load(STATUS, 1).unwrap(), vec![BLK_S_IOERR]);
        assert_eq!(ram.u16(USED + 2), 1);
        // Unsupported request type: UNSUPP.
        let mut dev = blk_dev(4);
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, 16, 0, 512, true);
        dev.write(0x050, 4, 0).unwrap();
        pump(&mut dev, &mut ram);
        assert_eq!(ram.load(STATUS, 1).unwrap(), vec![BLK_S_UNSUPP]);
        // Unaligned data length: IOERR.
        let mut dev = blk_dev(4);
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, BLK_T_IN, 0, 513, true);
        dev.write(0x050, 4, 0).unwrap();
        pump(&mut dev, &mut ram);
        assert_eq!(ram.load(STATUS, 1).unwrap(), vec![BLK_S_IOERR]);
        // Header outside RAM: the queue stops without touching the used ring.
        let mut dev = blk_dev(4);
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, BLK_T_IN, 0, 512, true);
        ram.store(DESC, &descriptor(0x9000_0000, 16, F_NEXT, 1));
        dev.write(0x050, 4, 0).unwrap();
        pump(&mut dev, &mut ram);
        assert_eq!(ram.u16(USED + 2), 0);
        assert!(!dev.irq_pending());
        assert!(dev.work.broken);
        // A later notify cannot revive the broken queue until device reset.
        dev.write(0x050, 4, 0).unwrap();
        assert_eq!(dev.take_dma(), None);
        dev.write(0x070, 4, 0).unwrap();
        assert!(!dev.work.broken);
        assert_eq!(dev.read(0x044, 4).unwrap(), 0);
        assert_eq!(dev.read(0x070, 4).unwrap(), 0);
    }

    #[test]
    fn flush_and_zero_length_requests_complete_without_data() {
        let mut dev = blk_dev(4);
        let mut ram = GuestRam::new();
        // FLUSH: header + status only (2 descriptors).
        ram.store(DESC, &descriptor(HEADER, 16, F_NEXT, 1));
        ram.store(DESC + 16, &descriptor(STATUS, 1, F_WRITE, 0));
        let mut header = Vec::new();
        header.extend_from_slice(&BLK_T_FLUSH.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        header.extend_from_slice(&0u64.to_le_bytes());
        ram.store(HEADER, &header);
        ram.store(AVAIL, &[0, 0, 1, 0]);
        ram.store(AVAIL + 4, &0u16.to_le_bytes());
        dev.write(0x024, 4, 1).unwrap();
        dev.write(0x020, 4, 1).unwrap();
        dev.write(0x070, 4, 1 | 2 | 8 | 4).unwrap();
        dev.write(0x038, 4, 8).unwrap();
        for (offset, addr) in [(0x080, DESC), (0x090, AVAIL), (0x0a0, USED)] {
            dev.write(offset, 4, addr as u32 as u64).unwrap();
            dev.write(offset + 4, 4, addr >> 32).unwrap();
        }
        dev.write(0x044, 4, 1).unwrap();
        dev.write(0x050, 4, 0).unwrap();
        pump(&mut dev, &mut ram);
        assert_eq!(ram.load(STATUS, 1).unwrap(), vec![BLK_S_OK]);
        assert_eq!(ram.u32(USED + 8), 1);
    }

    #[test]
    fn notify_requires_driver_ok_and_ready_queue() {
        let mut dev = blk_dev(4);
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, BLK_T_IN, 0, 512, true);
        // Drop DRIVER_OK: notify is inert.
        dev.write(0x070, 4, 1 | 2 | 8).unwrap();
        dev.write(0x050, 4, 0).unwrap();
        assert_eq!(dev.take_dma(), None);
        // Nonzero queue index is inert (only queue 0 exists).
        dev.write(0x070, 4, 1 | 2 | 8 | 4).unwrap();
        dev.write(0x050, 4, 1).unwrap();
        assert_eq!(dev.take_dma(), None);
        dev.write(0x050, 4, 0).unwrap();
        assert!(dev.take_dma().is_some());
    }

    fn host_info(sectors: u64) -> VirtioDeviceInfo {
        let mut config = sectors.to_le_bytes().to_vec();
        config.resize(64, 0);
        VirtioDeviceInfo {
            device_id: 2,
            features: VIRTIO_F_VERSION_1,
            config,
            queue_max: 128,
        }
    }

    #[test]
    fn host_snapshot_registers_mirror_the_bind_info() {
        let mut dev = VirtioMmio::with_host(BASE, 0x1000, host_info(2048));
        assert_eq!(dev.read(0x008, 4).unwrap(), 2);
        assert_eq!(dev.read(0x010, 4).unwrap(), 0);
        dev.write(0x014, 4, 1).unwrap();
        assert_eq!(dev.read(0x010, 4).unwrap(), 1); // VERSION_1 lives in the high word
        assert_eq!(dev.read(0x034, 4).unwrap(), 128);
        assert_eq!(dev.read(0x100, 8).unwrap(), 2048);
        assert_eq!(dev.read(0x108, 8).unwrap(), 0); // past the snapshot reads zero
        assert!(dev.image().is_none());
        assert_eq!(dev.host_info().unwrap().queue_max, 128);
        // The host cap bounds queue size writes (256 is refused, 128 accepted).
        dev.write(0x038, 4, 256).unwrap();
        assert_eq!(dev.queue.size, 0);
        dev.write(0x038, 4, 128).unwrap();
        assert_eq!(dev.queue.size, 128);
        // Config writes stay device-owned.
        dev.write(0x100, 4, 99).unwrap();
        assert_eq!(dev.read(0x100, 8).unwrap(), 2048);
    }

    #[test]
    fn host_plane_emits_batch_edges_and_never_dma() {
        let mut dev = VirtioMmio::with_host(BASE, 0x1000, host_info(2048));
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, BLK_T_IN, 0, 512, true);
        let events = dev.take_host_events();
        assert!(!events.reset);
        assert_eq!(events.features, Some(VIRTIO_F_VERSION_1));
        assert!(
            events
                .queue
                .is_some_and(|queue| queue.ready && queue.size == 8)
        );
        assert!(!events.kick);
        // Notify raises the kick edge only; the host path never enters the DMA walk.
        dev.write(0x050, 4, 0).unwrap();
        assert!(dev.take_host_events().kick);
        assert_eq!(dev.take_dma(), None);
        // Completion interrupt is injected by the machine, acked by the guest.
        dev.host_interrupt();
        assert!(dev.irq_pending());
        assert_eq!(dev.read(0x060, 4).unwrap(), 1);
        dev.write(0x064, 4, 1).unwrap();
        assert!(!dev.irq_pending());
        // Queue reset (0x0c0) emits a not-ready snapshot.
        dev.write(0x0c0, 4, 1).unwrap();
        let events = dev.take_host_events();
        assert!(events.queue.is_some_and(|queue| !queue.ready));
        // Status 0 emits the reset edge and clears the registers.
        dev.write(0x070, 4, 0).unwrap();
        assert!(dev.take_host_events().reset);
        assert_eq!(dev.read(0x070, 4).unwrap(), 0);
        assert_eq!(dev.read(0x044, 4).unwrap(), 0);
    }

    #[test]
    fn host_fail_closed_stop_survives_until_reset() {
        let mut dev = VirtioMmio::with_host(BASE, 0x1000, host_info(4));
        let mut ram = GuestRam::new();
        setup_request(&mut dev, &mut ram, BLK_T_IN, 0, 512, true);
        dev.take_host_events();
        dev.fail_host();
        dev.write(0x050, 4, 0).unwrap();
        assert!(!dev.take_host_events().kick);
        dev.write(0x070, 4, 0).unwrap();
        assert!(dev.take_host_events().reset);
        // After reset the guest can bring the queue up again.
        setup_request(&mut dev, &mut ram, BLK_T_IN, 0, 512, true);
        dev.write(0x050, 4, 0).unwrap();
        assert!(dev.take_host_events().kick);
    }
}
