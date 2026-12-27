// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed AMBA projections: APB4 and AXI4-Lite (fixed 32-bit data, 4-byte aligned) map
//! onto the TLM subset in [`crate::tlm`]; AXI-Stream lives in [`crate::stream`].
//! Adapters translate simulator signals ↔ these typed contracts ↔ TLM messages; the
//! mapping is total and fail-closed (unaligned/oversized inputs are typed errors).
//!
//! Response mapping: APB PSLVERR / AXI SLVERR ↔ `TlmStatus::GenericError` (a slave-side
//! error with no finer TLM distinction); OKAY ↔ `TlmStatus::Ok`. DECERR/EXOKAY are out
//! of the AXI4-Lite subset.

use dialect::{Verify, VerifyError};

use crate::tlm::{MmCommand, MmRequest, MmResponse, Prot, TlmStatus};

fn strb_to_enables(strb: u8) -> Vec<u8> {
    (0..4).map(|i| u8::from(strb & (1 << i) != 0)).collect()
}

fn enables_to_strb(enables: &[u8]) -> Result<u8, VerifyError> {
    match enables.len() {
        0 => Ok(0x0f),
        4 => {
            let mut strb = 0u8;
            for (i, &e) in enables.iter().enumerate() {
                if e > 1 {
                    return Err(VerifyError::invalid("byte_enables", "enables are 0/1"));
                }
                strb |= e << i;
            }
            Ok(strb)
        }
        _ => Err(VerifyError::conflict(
            "byte_enables",
            "APB/AXI4-Lite projection needs exactly four enables",
        )),
    }
}

fn check_aligned(addr: u64) -> Result<(), VerifyError> {
    if !addr.is_multiple_of(4) {
        return Err(VerifyError::invalid(
            "addr",
            "APB/AXI4-Lite projection is 4-byte aligned",
        ));
    }
    Ok(())
}

/// APB4 request projection: PADDR/PWRITE/PWDATA/PSTRB/PPROT. Reads carry PSTRB 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApbRequest {
    pub addr: u64,
    pub write: bool,
    pub data: u32,
    pub strb: u8,
    pub prot: Prot,
}

impl Verify for ApbRequest {
    fn verify(&self) -> Result<(), VerifyError> {
        check_aligned(self.addr)?;
        if !self.write && self.strb != 0 {
            return Err(VerifyError::conflict("strb", "APB reads carry PSTRB 0"));
        }
        Ok(())
    }
}

impl ApbRequest {
    pub fn to_mm(&self, correlation: u64) -> Result<MmRequest, VerifyError> {
        self.verify()?;
        let mut req = if self.write {
            let mut r = MmRequest::write(correlation, self.addr, self.data.to_le_bytes().to_vec());
            r.byte_enables = strb_to_enables(self.strb);
            r
        } else {
            MmRequest::read(correlation, self.addr, 4)
        };
        req.prot = self.prot;
        Ok(req)
    }

    pub fn from_mm(req: &MmRequest) -> Result<Self, VerifyError> {
        req.verify()?;
        check_aligned(req.address)?;
        if req.data_length != 4 {
            return Err(VerifyError::conflict(
                "data_length",
                "APB projection is fixed 32-bit",
            ));
        }
        let write = req.command == MmCommand::Write;
        let data = if write {
            u32::from_le_bytes([req.data[0], req.data[1], req.data[2], req.data[3]])
        } else {
            0
        };
        let strb = if write {
            enables_to_strb(&req.byte_enables)?
        } else {
            if !req.byte_enables.is_empty() {
                return Err(VerifyError::conflict(
                    "byte_enables",
                    "APB reads carry no enables",
                ));
            }
            0
        };
        Ok(Self {
            addr: req.address,
            write,
            data,
            strb,
            prot: req.prot,
        })
    }
}

/// APB4 response projection: PRDATA/PSLVERR (PREADY is a transport concern, not schema).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApbResponse {
    pub data: u32,
    pub slverr: bool,
}

impl ApbResponse {
    pub fn from_mm(resp: &MmResponse) -> Result<Self, VerifyError> {
        resp.verify()?;
        if !resp.data.is_empty() && resp.data.len() != 4 {
            return Err(VerifyError::conflict(
                "data",
                "APB response is 0 or 4 bytes",
            ));
        }
        let data = if resp.data.len() == 4 {
            u32::from_le_bytes([resp.data[0], resp.data[1], resp.data[2], resp.data[3]])
        } else {
            0
        };
        Ok(Self {
            data,
            slverr: resp.status != TlmStatus::Ok,
        })
    }
}

/// AXI4-Lite request projection: AWADDR/ARADDR, WDATA, WSTRB, AxPROT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AxiLiteRequest {
    pub addr: u64,
    pub write: bool,
    pub data: u32,
    pub strb: u8,
    pub prot: Prot,
}

impl Verify for AxiLiteRequest {
    fn verify(&self) -> Result<(), VerifyError> {
        check_aligned(self.addr)
    }
}

impl AxiLiteRequest {
    pub fn to_mm(&self, correlation: u64) -> Result<MmRequest, VerifyError> {
        self.verify()?;
        let mut req = if self.write {
            let mut r = MmRequest::write(correlation, self.addr, self.data.to_le_bytes().to_vec());
            r.byte_enables = strb_to_enables(self.strb);
            r
        } else {
            MmRequest::read(correlation, self.addr, 4)
        };
        req.prot = self.prot;
        Ok(req)
    }
}

/// AXI4-Lite response projection: BRESP/RRESP (OKAY/SLVERR subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxiResp {
    Okay,
    Slverr,
}

impl AxiResp {
    pub fn from_mm(resp: &MmResponse) -> Result<Self, VerifyError> {
        resp.verify()?;
        Ok(match resp.status {
            TlmStatus::Ok => Self::Okay,
            _ => Self::Slverr,
        })
    }

    pub const fn to_status(self) -> TlmStatus {
        match self {
            Self::Okay => TlmStatus::Ok,
            Self::Slverr => TlmStatus::GenericError,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apb_projection_roundtrips_and_fails_closed() {
        let write = ApbRequest {
            addr: 0x1000_0004,
            write: true,
            data: 0xdead_beef,
            strb: 0b1011,
            prot: Prot::default(),
        };
        let mm = write.to_mm(1).unwrap();
        assert_eq!(mm.byte_enables, vec![1, 1, 0, 1]);
        assert_eq!(ApbRequest::from_mm(&mm).unwrap(), write);
        let read = ApbRequest {
            addr: 0x1000_0000,
            write: false,
            data: 0,
            strb: 0,
            prot: Prot::default(),
        };
        let mm = read.to_mm(2).unwrap();
        assert_eq!(mm.command, MmCommand::Read);
        assert_eq!(ApbRequest::from_mm(&mm).unwrap(), read);
        // Unaligned addresses and read strobes are refused.
        let mut bad = write;
        bad.addr = 0x1000_0002;
        assert!(bad.to_mm(3).is_err());
        let mut bad = read;
        bad.strb = 1;
        assert!(bad.to_mm(3).is_err());
        // Responses: 4-byte OK read, error → PSLVERR.
        let resp = MmResponse {
            correlation: 2,
            status: TlmStatus::Ok,
            data: 0x1234_5678u32.to_le_bytes().to_vec(),
        };
        let apb = ApbResponse::from_mm(&resp).unwrap();
        assert_eq!(apb.data, 0x1234_5678);
        assert!(!apb.slverr);
        let err = MmResponse {
            correlation: 2,
            status: TlmStatus::GenericError,
            data: Vec::new(),
        };
        assert!(ApbResponse::from_mm(&err).unwrap().slverr);
        // Non-32-bit TLM payloads do not project.
        let wide = MmRequest::read(4, 0x1000_0000, 8);
        assert!(ApbRequest::from_mm(&wide).is_err());
    }

    #[test]
    fn axi_lite_projection_and_response_mapping() {
        let req = AxiLiteRequest {
            addr: 0x2000,
            write: true,
            data: 0xa5a5_5a5a,
            strb: 0x0f,
            prot: Prot {
                privileged: true,
                non_secure: true,
                instruction: false,
            },
        };
        let mm = req.to_mm(9).unwrap();
        assert_eq!(mm.prot.bits(), 0x03);
        assert_eq!(mm.data, 0xa5a5_5a5au32.to_le_bytes());
        let ok = MmResponse {
            correlation: 9,
            status: TlmStatus::Ok,
            data: Vec::new(),
        };
        assert_eq!(AxiResp::from_mm(&ok).unwrap(), AxiResp::Okay);
        assert_eq!(AxiResp::Okay.to_status(), TlmStatus::Ok);
        assert_eq!(AxiResp::Slverr.to_status(), TlmStatus::GenericError);
        let err = MmResponse {
            status: TlmStatus::DataError,
            ..ok
        };
        assert_eq!(AxiResp::from_mm(&err).unwrap(), AxiResp::Slverr);
        let mut bad = req;
        bad.addr = 0x2001;
        assert!(bad.to_mm(10).is_err());
    }
}
