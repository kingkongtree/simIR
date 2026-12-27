// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! TLM-2.0 generic-payload subset projection (LT/AT base fields).
//!
//! Mapping to `tlm::tlm_generic_payload`: `command` ↔ TLM_READ/WRITE_COMMAND,
//! `address` ↔ address, `data_length` ↔ data_length (independent of payload direction,
//! as in TLM), `data` ↔ data_ptr contents (write payload; reads carry no payload),
//! `byte_enables` ↔ byte_enable_ptr/length (empty = all bytes enabled), `prot` ↔ the
//! AxPROT extension, `correlation` ↔ the AT nonblocking phase/id extension.
//! [`TlmStatus`] names the standard TLM-2.0 response statuses (burst error is out of
//! scope: no bursts). Extensions beyond these are ignorable and not modeled.

use dialect::{Render, Verify, VerifyError};

use crate::MAX_MM_DATA;
use crate::codec::hex;

/// AxPROT[2:0] projection: bit0 privileged, bit1 non-secure, bit2 instruction fetch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Prot {
    pub privileged: bool,
    pub non_secure: bool,
    pub instruction: bool,
}

impl Prot {
    pub const fn bits(self) -> u8 {
        (self.privileged as u8) | ((self.non_secure as u8) << 1) | ((self.instruction as u8) << 2)
    }

    pub fn from_bits(bits: u8) -> Result<Self, VerifyError> {
        if bits & !0x07 != 0 {
            return Err(VerifyError::invalid("prot", "AxPROT has only three bits"));
        }
        Ok(Self {
            privileged: bits & 1 != 0,
            non_secure: bits & 2 != 0,
            instruction: bits & 4 != 0,
        })
    }
}

/// TLM command subset (TLM_IGNORE_COMMAND is not modeled).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmCommand {
    Read,
    Write,
}

impl MmCommand {
    pub const fn tag(self) -> u8 {
        match self {
            Self::Read => 0,
            Self::Write => 1,
        }
    }

    pub fn from_tag(tag: u8) -> Result<Self, VerifyError> {
        match tag {
            0 => Ok(Self::Read),
            1 => Ok(Self::Write),
            _ => Err(VerifyError::invalid("command", "unknown TLM command tag")),
        }
    }
}

/// Standard TLM-2.0 response statuses (subset without TLM_BURST_ERROR_RESPONSE).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlmStatus {
    Ok,
    Incomplete,
    AddressError,
    DataError,
    CommandError,
    GenericError,
}

impl TlmStatus {
    pub const fn tag(self) -> u8 {
        match self {
            Self::Ok => 0,
            Self::Incomplete => 1,
            Self::AddressError => 2,
            Self::DataError => 3,
            Self::CommandError => 4,
            Self::GenericError => 5,
        }
    }

    pub fn from_tag(tag: u8) -> Result<Self, VerifyError> {
        match tag {
            0 => Ok(Self::Ok),
            1 => Ok(Self::Incomplete),
            2 => Ok(Self::AddressError),
            3 => Ok(Self::DataError),
            4 => Ok(Self::CommandError),
            5 => Ok(Self::GenericError),
            _ => Err(VerifyError::invalid(
                "status",
                "unknown TLM response status",
            )),
        }
    }
}

/// Memory-mapped request. `data_length` is the TLM data_length: for writes it equals
/// `data.len()`; for reads it is the requested byte count and `data` stays empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmRequest {
    pub correlation: u64,
    pub command: MmCommand,
    pub address: u64,
    pub data_length: u32,
    pub data: Vec<u8>,
    /// Per-byte 0/1 enables; empty means every byte is enabled (TLM byte_enable_length 0).
    pub byte_enables: Vec<u8>,
    pub prot: Prot,
}

impl MmRequest {
    pub fn read(correlation: u64, address: u64, len: u32) -> Self {
        Self {
            correlation,
            command: MmCommand::Read,
            address,
            data_length: len,
            data: Vec::new(),
            byte_enables: Vec::new(),
            prot: Prot::default(),
        }
    }

    pub fn write(correlation: u64, address: u64, data: Vec<u8>) -> Self {
        let len = data.len() as u32;
        Self {
            correlation,
            command: MmCommand::Write,
            address,
            data_length: len,
            data,
            byte_enables: Vec::new(),
            prot: Prot::default(),
        }
    }
}

impl Verify for MmRequest {
    fn verify(&self) -> Result<(), VerifyError> {
        if self.data_length == 0 || self.data_length as usize > MAX_MM_DATA {
            return Err(VerifyError::out_of_range(
                "data_length",
                "1..=256 bytes (no bursts in the subset)",
            ));
        }
        match self.command {
            MmCommand::Write if self.data.len() != self.data_length as usize => {
                return Err(VerifyError::conflict(
                    "data",
                    "write payload length must equal data_length",
                ));
            }
            MmCommand::Read if !self.data.is_empty() => {
                return Err(VerifyError::conflict(
                    "data",
                    "read requests carry no payload",
                ));
            }
            _ => {}
        }
        if !self.byte_enables.is_empty() {
            if self.byte_enables.len() != self.data_length as usize {
                return Err(VerifyError::conflict(
                    "byte_enables",
                    "byte-enable length must equal data_length",
                ));
            }
            if self.byte_enables.iter().any(|&b| b > 1) {
                return Err(VerifyError::invalid("byte_enables", "enables are 0/1"));
            }
        }
        Ok(())
    }
}

impl Render for MmRequest {
    fn render(&self) -> String {
        format!(
            "mm-req corr={} cmd={:?} addr=0x{:x} len={} prot=0x{:x} data={} be={}\n",
            self.correlation,
            self.command,
            self.address,
            self.data_length,
            self.prot.bits(),
            hex(&self.data),
            self.byte_enables.len()
        )
    }
}

/// Memory-mapped response. On `Ok` reads the data length matches the request's
/// `data_length`; `Ok` writes carry no data. Error statuses carry no data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmResponse {
    pub correlation: u64,
    pub status: TlmStatus,
    pub data: Vec<u8>,
}

impl Verify for MmResponse {
    fn verify(&self) -> Result<(), VerifyError> {
        if self.data.len() > MAX_MM_DATA {
            return Err(VerifyError::out_of_range("data", "at most 256 bytes"));
        }
        if self.status != TlmStatus::Ok && !self.data.is_empty() {
            return Err(VerifyError::conflict(
                "data",
                "error responses carry no data",
            ));
        }
        Ok(())
    }
}

impl Render for MmResponse {
    fn render(&self) -> String {
        format!(
            "mm-resp corr={} status={:?} data={}\n",
            self.correlation,
            self.status,
            hex(&self.data)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_response_verification_is_fail_closed() {
        let write = MmRequest::write(1, 0x1000, vec![0xaa, 0xbb]);
        write.verify().unwrap();
        assert!(write.render().contains("data=aabb"));
        let read = MmRequest::read(2, 0x1000, 4);
        read.verify().unwrap();
        // Write payload must match data_length; reads carry no payload.
        let mut bad = write.clone();
        bad.data_length = 3;
        assert!(bad.verify().is_err());
        let mut bad = read.clone();
        bad.data = vec![0];
        assert!(bad.verify().is_err());
        // Length bounds and byte-enable shape.
        assert!(MmRequest::read(3, 0, 0).verify().is_err());
        assert!(MmRequest::read(3, 0, 257).verify().is_err());
        let mut bad = write.clone();
        bad.byte_enables = vec![1];
        assert!(bad.verify().is_err());
        let mut bad = write.clone();
        bad.byte_enables = vec![1, 2];
        assert!(bad.verify().is_err());
        let mut ok = write;
        ok.byte_enables = vec![1, 0];
        ok.verify().unwrap();
        // Responses: error statuses carry no data.
        let resp = MmResponse {
            correlation: 2,
            status: TlmStatus::Ok,
            data: vec![1, 2, 3, 4],
        };
        resp.verify().unwrap();
        let bad = MmResponse {
            status: TlmStatus::AddressError,
            ..resp
        };
        assert!(bad.verify().is_err());
    }

    #[test]
    fn prot_and_status_tags_roundtrip_and_reject_unknowns() {
        for bits in 0..=7u8 {
            let prot = Prot::from_bits(bits).unwrap();
            assert_eq!(prot.bits(), bits);
        }
        assert!(Prot::from_bits(0x08).is_err());
        for status in [
            TlmStatus::Ok,
            TlmStatus::Incomplete,
            TlmStatus::AddressError,
            TlmStatus::DataError,
            TlmStatus::CommandError,
            TlmStatus::GenericError,
        ] {
            assert_eq!(TlmStatus::from_tag(status.tag()).unwrap(), status);
        }
        assert!(TlmStatus::from_tag(6).is_err());
        assert_eq!(
            MmCommand::from_tag(MmCommand::Write.tag()).unwrap(),
            MmCommand::Write
        );
        assert!(MmCommand::from_tag(2).is_err());
    }
}
