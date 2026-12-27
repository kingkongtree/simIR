// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Device state codecs for checkpoints (ADR 0011).
//!
//! Every native device encodes its own product state in a canonical little-endian layout.
//! Derived state (PLIC cached IRQ outputs, RAM holes, registration tables) is never
//! serialized; it is recomputed on restore. Decoding is fail-closed: truncation, trailing
//! bytes, unknown tags, out-of-range lengths and shape mismatches all reject the state
//! before it can be applied.
#![forbid(unsafe_code)]

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceStateError {
    Truncated,
    TrailingBytes,
    BadTag {
        field: &'static str,
        value: u64,
    },
    OutOfRange {
        field: &'static str,
        value: u64,
    },
    /// The encoded state does not match the target device's fixed geometry/backend shape.
    ShapeMismatch(&'static str),
    /// The state cannot be checkpointed at all (e.g. host-backed virtio data planes).
    Unsupported(&'static str),
    /// A decoded value is structurally invalid for the device.
    Invalid(&'static str),
}

impl fmt::Display for DeviceStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "device state is truncated"),
            Self::TrailingBytes => write!(f, "device state has trailing bytes"),
            Self::BadTag { field, value } => write!(f, "device state bad tag for {field}: {value}"),
            Self::OutOfRange { field, value } => {
                write!(f, "device state out-of-range value for {field}: {value}")
            }
            Self::ShapeMismatch(what) => write!(f, "device state shape mismatch: {what}"),
            Self::Unsupported(what) => write!(f, "device state unsupported: {what}"),
            Self::Invalid(what) => write!(f, "device state invalid: {what}"),
        }
    }
}

impl std::error::Error for DeviceStateError {}

pub(crate) struct StateDecoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> StateDecoder<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], DeviceStateError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(DeviceStateError::Truncated)?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or(DeviceStateError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, DeviceStateError> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16, DeviceStateError> {
        let mut bytes = [0u8; 2];
        bytes.copy_from_slice(self.take(2)?);
        Ok(u16::from_le_bytes(bytes))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, DeviceStateError> {
        let mut bytes = [0u8; 4];
        bytes.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(bytes))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, DeviceStateError> {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(bytes))
    }

    pub(crate) fn bool(&mut self, field: &'static str) -> Result<bool, DeviceStateError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(DeviceStateError::BadTag {
                field,
                value: u64::from(other),
            }),
        }
    }

    pub(crate) fn bytes(&mut self, len: usize) -> Result<&'a [u8], DeviceStateError> {
        self.take(len)
    }

    pub(crate) fn finish(self) -> Result<(), DeviceStateError> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(DeviceStateError::TrailingBytes)
        }
    }
}

pub(crate) fn put_u8(out: &mut Vec<u8>, value: u8) {
    out.push(value);
}

pub(crate) fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn put_bool(out: &mut Vec<u8>, value: bool) {
    out.push(u8::from(value));
}

pub(crate) fn put_bytes(
    out: &mut Vec<u8>,
    bytes: &[u8],
    field: &'static str,
) -> Result<(), DeviceStateError> {
    let len = u32::try_from(bytes.len()).map_err(|_| DeviceStateError::OutOfRange {
        field,
        value: bytes.len() as u64,
    })?;
    put_u32(out, len);
    out.extend_from_slice(bytes);
    Ok(())
}
