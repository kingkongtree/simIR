// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Cold-bound device backend contracts.
//!
//! Backends are owned by device frontends after board construction. They do not appear in the
//! kernel router and perform no host I/O. `CaptureHandle` preserves the bounded UART test
//! backend; `NullBackend` is an explicit discard/no-input choice. Blob and virtio contracts are
//! typed seams for the block frontends, not host-acceleration claims.

use std::collections::VecDeque;
use std::fmt;

/// Maximum captured TX bytes; later bytes are dropped and the prefix is retained.
pub const MAX_TX_CAPTURE: usize = 1024 * 1024;
/// Maximum queued RX bytes; later bytes are dropped.
pub const MAX_RX_QUEUE: usize = 64 * 1024;

/// Byte-stream backend used by UART-style frontends.
pub trait ByteBackend {
    fn write_tx(&mut self, byte: u8);
    fn push_rx(&mut self, byte: u8);
    fn read_rx(&mut self) -> Option<u8>;
    fn rx_pending(&self) -> usize;
    fn clear_rx(&mut self);
    fn clear(&mut self);

    fn output(&self) -> &[u8] {
        &[]
    }

    fn take_output(&mut self) -> Vec<u8> {
        Vec::new()
    }
}

/// Deterministic bounded byte capture, the default console backend.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureHandle {
    rx: VecDeque<u8>,
    tx: Vec<u8>,
}

impl CaptureHandle {
    pub fn push_rx_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.push_rx(byte);
        }
    }

    /// Queued RX bytes in pop order (bounded by `MAX_RX_QUEUE`).
    pub fn rx_bytes(&self) -> Vec<u8> {
        self.rx.iter().copied().collect()
    }

    /// Captured TX bytes in write order (bounded by `MAX_TX_CAPTURE`).
    pub fn tx_bytes(&self) -> &[u8] {
        &self.tx
    }

    /// Rebuild a capture handle from byte snapshots. Overflow is fail-closed so restored
    /// state can never exceed the same bounds as incrementally captured state.
    pub fn from_bytes(rx: &[u8], tx: &[u8]) -> Result<Self, BackendError> {
        if rx.len() > MAX_RX_QUEUE || tx.len() > MAX_TX_CAPTURE {
            return Err(BackendError::SnapshotOverflow {
                rx: rx.len(),
                tx: tx.len(),
            });
        }
        Ok(Self {
            rx: rx.iter().copied().collect(),
            tx: tx.to_vec(),
        })
    }
}

impl ByteBackend for CaptureHandle {
    fn write_tx(&mut self, byte: u8) {
        if self.tx.len() < MAX_TX_CAPTURE {
            self.tx.push(byte);
        }
    }

    fn push_rx(&mut self, byte: u8) {
        if self.rx.len() < MAX_RX_QUEUE {
            self.rx.push_back(byte);
        }
    }

    fn read_rx(&mut self) -> Option<u8> {
        self.rx.pop_front()
    }

    fn rx_pending(&self) -> usize {
        self.rx.len()
    }

    fn clear_rx(&mut self) {
        self.rx.clear();
    }

    fn clear(&mut self) {
        self.rx.clear();
        self.tx.clear();
    }

    fn output(&self) -> &[u8] {
        &self.tx
    }

    fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.tx)
    }
}

/// Explicit no-input, discard-output backend.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NullBackend;

impl ByteBackend for NullBackend {
    fn write_tx(&mut self, _byte: u8) {}
    fn push_rx(&mut self, _byte: u8) {}
    fn read_rx(&mut self) -> Option<u8> {
        None
    }
    fn rx_pending(&self) -> usize {
        0
    }
    fn clear_rx(&mut self) {}
    fn clear(&mut self) {}
}

/// Statically dispatched built-in byte backend. Selection happens at construction, not per MMIO.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BytePort {
    Capture(CaptureHandle),
    Null(NullBackend),
}

impl Default for BytePort {
    fn default() -> Self {
        Self::Capture(CaptureHandle::default())
    }
}

impl From<CaptureHandle> for BytePort {
    fn from(value: CaptureHandle) -> Self {
        Self::Capture(value)
    }
}

impl From<NullBackend> for BytePort {
    fn from(value: NullBackend) -> Self {
        Self::Null(value)
    }
}

impl ByteBackend for BytePort {
    fn write_tx(&mut self, byte: u8) {
        match self {
            Self::Capture(backend) => backend.write_tx(byte),
            Self::Null(backend) => backend.write_tx(byte),
        }
    }

    fn push_rx(&mut self, byte: u8) {
        match self {
            Self::Capture(backend) => backend.push_rx(byte),
            Self::Null(backend) => backend.push_rx(byte),
        }
    }

    fn read_rx(&mut self) -> Option<u8> {
        match self {
            Self::Capture(backend) => backend.read_rx(),
            Self::Null(backend) => backend.read_rx(),
        }
    }

    fn rx_pending(&self) -> usize {
        match self {
            Self::Capture(backend) => backend.rx_pending(),
            Self::Null(backend) => backend.rx_pending(),
        }
    }

    fn clear_rx(&mut self) {
        match self {
            Self::Capture(backend) => backend.clear_rx(),
            Self::Null(backend) => backend.clear_rx(),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Capture(backend) => backend.clear(),
            Self::Null(backend) => backend.clear(),
        }
    }

    fn output(&self) -> &[u8] {
        match self {
            Self::Capture(backend) => backend.output(),
            Self::Null(backend) => backend.output(),
        }
    }

    fn take_output(&mut self) -> Vec<u8> {
        match self {
            Self::Capture(backend) => backend.take_output(),
            Self::Null(backend) => backend.take_output(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendError {
    OutOfBounds {
        offset: u64,
        len: usize,
    },
    /// Typed fail-closed host/backend failure (negotiation, protocol, resource). The
    /// static label names the failed step; no host errno strings enter the contract.
    HostFailure(&'static str),
    /// Byte backend snapshots must respect the same bounds as incremental capture.
    SnapshotOverflow {
        rx: usize,
        tx: usize,
    },
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { offset, len } => {
                write!(f, "backend range 0x{offset:x}..+0x{len:x} is out of bounds")
            }
            Self::HostFailure(step) => write!(f, "host backend failed closed: {step}"),
            Self::SnapshotOverflow { rx, tx } => {
                write!(f, "byte backend snapshot exceeds bounds: rx={rx} tx={tx}")
            }
        }
    }
}

impl std::error::Error for BackendError {}

/// Byte-addressable bounded storage used by firmware/configuration-style devices.
pub trait BlobBackend {
    fn len(&self) -> usize;
    fn read(&self, offset: u64, output: &mut [u8]) -> Result<(), BackendError>;
    fn write(&mut self, offset: u64, input: &[u8]) -> Result<(), BackendError>;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Owned canonical blob backend.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlobHandle {
    bytes: Vec<u8>,
}

impl BlobHandle {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }
}

impl BlobBackend for BlobHandle {
    fn len(&self) -> usize {
        self.bytes.len()
    }

    fn read(&self, offset: u64, output: &mut [u8]) -> Result<(), BackendError> {
        let start = usize::try_from(offset).map_err(|_| BackendError::OutOfBounds {
            offset,
            len: output.len(),
        })?;
        let end = start
            .checked_add(output.len())
            .filter(|end| *end <= self.bytes.len())
            .ok_or(BackendError::OutOfBounds {
                offset,
                len: output.len(),
            })?;
        output.copy_from_slice(&self.bytes[start..end]);
        Ok(())
    }

    fn write(&mut self, offset: u64, input: &[u8]) -> Result<(), BackendError> {
        let start = usize::try_from(offset).map_err(|_| BackendError::OutOfBounds {
            offset,
            len: input.len(),
        })?;
        let end = start
            .checked_add(input.len())
            .filter(|end| *end <= self.bytes.len())
            .ok_or(BackendError::OutOfBounds {
                offset,
                len: input.len(),
            })?;
        self.bytes[start..end].copy_from_slice(input);
        Ok(())
    }
}

/// Data-plane contract for a single virtio queue. Transport registers remain in the frontend.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VirtioQueue {
    pub size: u32,
    pub descriptor: u64,
    pub driver: u64,
    pub device: u64,
    pub ready: bool,
}

/// Cold device facts fetched once at bind time (ADR 0008). The transport frontend keeps
/// this snapshot for its control plane; the live data plane stays behind `VirtioBackend`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtioDeviceInfo {
    pub device_id: u32,
    pub features: u64,
    /// Device config space bytes (read-only for blk); reads past the end return zero.
    pub config: Vec<u8>,
    pub queue_max: u32,
}

/// Backend seam for virtio data-plane implementations. No socket, fd or host clock enters this
/// contract; a host implementation belongs to a leaf crate and is explicitly selected at bind.
pub trait VirtioBackend {
    fn info(&self) -> VirtioDeviceInfo;
    fn features(&self) -> u64;
    /// Accept the guest-negotiated driver features (DRIVER_OK edge). Fail closed when the
    /// subset is violated (unsupported bits or missing VERSION_1).
    fn set_features(&mut self, features: u64) -> Result<(), BackendError>;
    fn read_config(&self, offset: u64, output: &mut [u8]) -> Result<(), BackendError>;
    fn write_config(&mut self, offset: u64, input: &[u8]) -> Result<(), BackendError>;
    fn configure_queue(&mut self, index: u16, queue: VirtioQueue) -> Result<(), BackendError>;
    fn kick(&mut self, index: u16) -> Result<(), BackendError>;
    fn poll(&mut self) -> Result<bool, BackendError>;
    fn reset(&mut self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_and_null_preserve_explicit_byte_semantics() {
        let mut capture = CaptureHandle::default();
        capture.push_rx_bytes(b"ab");
        assert_eq!(capture.read_rx(), Some(b'a'));
        capture.write_tx(b'X');
        assert_eq!(capture.output(), b"X");
        assert_eq!(capture.take_output(), b"X");
        assert!(capture.output().is_empty());

        let mut null = NullBackend;
        null.push_rx(b'a');
        null.write_tx(b'X');
        assert_eq!(null.read_rx(), None);
        assert!(null.output().is_empty());
    }

    #[test]
    fn blob_access_is_checked_before_copying() {
        let mut blob = BlobHandle::new(vec![0; 8]);
        blob.write(2, &[1, 2, 3]).unwrap();
        let mut output = [0; 3];
        blob.read(2, &mut output).unwrap();
        assert_eq!(output, [1, 2, 3]);
        let original = blob.clone();
        assert!(blob.write(7, &[1, 2]).is_err());
        assert_eq!(blob, original);
        assert!(blob.read(u64::MAX, &mut output).is_err());
    }

    #[test]
    fn capture_snapshot_rebuilds_and_enforces_bounds() {
        let mut capture = CaptureHandle::default();
        capture.push_rx_bytes(b"ab");
        let _ = capture.read_rx();
        capture.write_tx(b'X');
        let rebuilt = CaptureHandle::from_bytes(&capture.rx_bytes(), capture.tx_bytes()).unwrap();
        assert_eq!(rebuilt.rx_bytes(), b"b");
        assert_eq!(rebuilt.tx_bytes(), b"X");
        assert_eq!(rebuilt, capture);

        assert!(CaptureHandle::from_bytes(&vec![0; MAX_RX_QUEUE + 1], &[]).is_err());
        assert!(CaptureHandle::from_bytes(&[], &vec![0; MAX_TX_CAPTURE + 1]).is_err());
    }
}
