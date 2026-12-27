// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic binary codec and stream framing. All integers are little-endian, field
//! order is fixed, byte arrays carry a u32 length prefix; there is no map/unordered
//! encoding, so the same message always produces the same bytes. Decode is fail-closed:
//! truncated buffers, unknown tags, oversized lengths and schema violations are typed
//! errors, never panics. Framing (`encode_frame`/`decode_frame`) adds a u32 payload
//! length prefix for byte-stream transports (the QEMU chardev probe adapter uses it).

use std::fmt;

use dialect::{Verify, VerifyError};

use crate::msg::{Capabilities, Features, MemoryWindow, Message, PortalMsg, SyncMsg};
use crate::tlm::{MmCommand, MmRequest, MmResponse, Prot, TlmStatus};
use crate::{MAX_MM_DATA, MAX_NAME, MAX_PORTAL_DATA, MAX_WINDOWS};

/// Maximum framed payload bytes (bounds every message shape with the limits above).
pub const MAX_FRAME: usize = 2048;

const TAG_HELLO: u8 = 1;
const TAG_HELLO_ACK: u8 = 2;
const TAG_MM_REQ: u8 = 3;
const TAG_MM_RESP: u8 = 4;
const TAG_PORTAL: u8 = 5;
const TAG_IRQ: u8 = 6;
const TAG_CLOCK: u8 = 7;
const TAG_RESET: u8 = 8;
const TAG_SYNC_BARRIER: u8 = 9;
const TAG_SYNC_TIME: u8 = 10;
const TAG_SYNC_DELTA: u8 = 11;
const TAG_BYE: u8 = 12;

/// Typed codec failures. `Verify` wraps a schema violation found while decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    Truncated,
    UnknownTag(u8),
    TooLarge(&'static str),
    Invalid(&'static str),
    Verify(VerifyError),
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated message"),
            Self::UnknownTag(t) => write!(f, "unknown message tag {t}"),
            Self::TooLarge(field) => write!(f, "length exceeds bound at {field}"),
            Self::Invalid(detail) => write!(f, "invalid encoding: {detail}"),
            Self::Verify(e) => write!(f, "schema violation: {e}"),
        }
    }
}

impl std::error::Error for ProtoError {}

impl From<VerifyError> for ProtoError {
    fn from(e: VerifyError) -> Self {
        Self::Verify(e)
    }
}

/// Deterministic lowercase hex rendering of payload bytes (empty renders as `-`).
pub(crate) fn hex(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "-".to_string();
    }
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
        s.push(char::from_digit((b & 0xf) as u32, 16).unwrap_or('0'));
    }
    s
}

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put_u32(out, bytes.len() as u32);
    out.extend_from_slice(bytes);
}

fn put_caps(out: &mut Vec<u8>, c: &Capabilities) {
    put_u16(out, c.version.major);
    put_u16(out, c.version.minor);
    put_u32(out, c.name.len() as u32);
    out.extend_from_slice(c.name.as_bytes());
    put_u32(out, c.max_data_len);
    put_u32(out, c.features.0);
    put_u32(out, c.windows.len() as u32);
    for w in &c.windows {
        put_u64(out, w.base);
        put_u64(out, w.size);
    }
}

/// Encode one message to its deterministic wire bytes (no frame prefix).
pub fn encode(msg: &Message) -> Vec<u8> {
    let mut out = Vec::new();
    match msg {
        Message::Hello(c) => {
            out.push(TAG_HELLO);
            put_caps(&mut out, c);
        }
        Message::HelloAck(c) => {
            out.push(TAG_HELLO_ACK);
            put_caps(&mut out, c);
        }
        Message::MmReq(r) => {
            out.push(TAG_MM_REQ);
            put_u64(&mut out, r.correlation);
            out.push(r.command.tag());
            put_u64(&mut out, r.address);
            put_u32(&mut out, r.data_length);
            out.push(r.prot.bits());
            put_bytes(&mut out, &r.data);
            put_bytes(&mut out, &r.byte_enables);
        }
        Message::MmResp(r) => {
            out.push(TAG_MM_RESP);
            put_u64(&mut out, r.correlation);
            out.push(r.status.tag());
            put_bytes(&mut out, &r.data);
        }
        Message::Portal(p) => {
            out.push(TAG_PORTAL);
            put_u32(&mut out, p.stream_id);
            out.push(u8::from(p.last));
            put_u64(&mut out, p.keep);
            put_bytes(&mut out, &p.data);
        }
        Message::Irq { source, asserted } => {
            out.push(TAG_IRQ);
            put_u32(&mut out, *source);
            out.push(u8::from(*asserted));
        }
        Message::Clock { period_ps } => {
            out.push(TAG_CLOCK);
            put_u64(&mut out, *period_ps);
        }
        Message::Reset { asserted } => {
            out.push(TAG_RESET);
            out.push(u8::from(*asserted));
        }
        Message::Sync(SyncMsg::Barrier { quantum }) => {
            out.push(TAG_SYNC_BARRIER);
            put_u64(&mut out, *quantum);
        }
        Message::Sync(SyncMsg::TimeSync { time_ps }) => {
            out.push(TAG_SYNC_TIME);
            put_u64(&mut out, *time_ps);
        }
        Message::Sync(SyncMsg::Delta { delta_ps }) => {
            out.push(TAG_SYNC_DELTA);
            put_u64(&mut out, *delta_ps);
        }
        Message::Bye => out.push(TAG_BYE),
    }
    out
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], ProtoError> {
        let end = self.pos.checked_add(n).ok_or(ProtoError::Truncated)?;
        if end > self.bytes.len() {
            return Err(ProtoError::Truncated);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, ProtoError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ProtoError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, ProtoError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, ProtoError> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn bool(&mut self) -> Result<bool, ProtoError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ProtoError::Invalid("boolean flag must be 0/1")),
        }
    }

    fn bytes(&mut self, max: usize, field: &'static str) -> Result<Vec<u8>, ProtoError> {
        let len = self.u32()? as usize;
        if len > max {
            return Err(ProtoError::TooLarge(field));
        }
        Ok(self.take(len)?.to_vec())
    }

    fn caps(&mut self) -> Result<Capabilities, ProtoError> {
        let major = self.u16()?;
        let minor = self.u16()?;
        let name_bytes = self.bytes(MAX_NAME, "name")?;
        let name = String::from_utf8(name_bytes)
            .map_err(|_| ProtoError::Invalid("capability name is not UTF-8"))?;
        let max_data_len = self.u32()?;
        let features = Features(self.u32()?);
        let count = self.u32()? as usize;
        if count > MAX_WINDOWS {
            return Err(ProtoError::TooLarge("windows"));
        }
        let mut windows = Vec::with_capacity(count);
        for _ in 0..count {
            windows.push(MemoryWindow {
                base: self.u64()?,
                size: self.u64()?,
            });
        }
        Ok(Capabilities {
            dialect: dialect::DialectId::new(Capabilities::DIALECT),
            version: dialect::Version::new(major, minor),
            name,
            max_data_len,
            features,
            windows,
        })
    }
}

/// Decode one unframed message; the whole buffer must be consumed. Schema verification
/// runs on the decoded value so malformed-but-parseable input is still refused.
pub fn decode(bytes: &[u8]) -> Result<Message, ProtoError> {
    let mut r = Reader { bytes, pos: 0 };
    let tag = r.u8()?;
    let msg = match tag {
        TAG_HELLO => Message::Hello(r.caps()?),
        TAG_HELLO_ACK => Message::HelloAck(r.caps()?),
        TAG_MM_REQ => {
            let correlation = r.u64()?;
            let command = MmCommand::from_tag(r.u8()?)?;
            let address = r.u64()?;
            let data_length = r.u32()?;
            if data_length as usize > MAX_MM_DATA {
                return Err(ProtoError::TooLarge("data_length"));
            }
            let prot = Prot::from_bits(r.u8()?)?;
            let data = r.bytes(MAX_MM_DATA, "data")?;
            let byte_enables = r.bytes(MAX_MM_DATA, "byte_enables")?;
            Message::MmReq(MmRequest {
                correlation,
                command,
                address,
                data_length,
                data,
                byte_enables,
                prot,
            })
        }
        TAG_MM_RESP => {
            let correlation = r.u64()?;
            let status = TlmStatus::from_tag(r.u8()?)?;
            let data = r.bytes(MAX_MM_DATA, "data")?;
            Message::MmResp(MmResponse {
                correlation,
                status,
                data,
            })
        }
        TAG_PORTAL => {
            let stream_id = r.u32()?;
            let last = r.bool()?;
            let keep = r.u64()?;
            let data = r.bytes(MAX_PORTAL_DATA, "data")?;
            Message::Portal(PortalMsg {
                stream_id,
                data,
                keep,
                last,
            })
        }
        TAG_IRQ => Message::Irq {
            source: r.u32()?,
            asserted: r.bool()?,
        },
        TAG_CLOCK => Message::Clock {
            period_ps: r.u64()?,
        },
        TAG_RESET => Message::Reset {
            asserted: r.bool()?,
        },
        TAG_SYNC_BARRIER => Message::Sync(SyncMsg::Barrier { quantum: r.u64()? }),
        TAG_SYNC_TIME => Message::Sync(SyncMsg::TimeSync { time_ps: r.u64()? }),
        TAG_SYNC_DELTA => Message::Sync(SyncMsg::Delta { delta_ps: r.u64()? }),
        TAG_BYE => Message::Bye,
        _ => return Err(ProtoError::UnknownTag(tag)),
    };
    if r.pos != bytes.len() {
        return Err(ProtoError::Invalid("trailing bytes after message"));
    }
    msg.verify()?;
    Ok(msg)
}

/// Frame one message for a byte-stream transport: u32 LE payload length + payload.
pub fn encode_frame(msg: &Message) -> Vec<u8> {
    let payload = encode(msg);
    let mut out = Vec::with_capacity(4 + payload.len());
    put_u32(&mut out, payload.len() as u32);
    out.extend_from_slice(&payload);
    out
}

/// Decode the first frame in `bytes`; returns the message and the consumed byte count
/// (frame prefix included). `Truncated` means more bytes are needed, not a bad stream.
pub fn decode_frame(bytes: &[u8]) -> Result<(Message, usize), ProtoError> {
    if bytes.len() < 4 {
        return Err(ProtoError::Truncated);
    }
    let len = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(ProtoError::TooLarge("frame"));
    }
    let total = 4 + len;
    if bytes.len() < total {
        return Err(ProtoError::Truncated);
    }
    let msg = decode(&bytes[4..total])?;
    Ok((msg, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::negotiate;
    use dialect::Render;

    fn sample_messages() -> Vec<Message> {
        let mut caps = Capabilities::new("endpoint");
        caps.windows = vec![MemoryWindow {
            base: 0x8000_0000,
            size: 0x800_0000,
        }];
        caps.features = Features(Features::MM.0 | Features::PORTAL.0);
        let mut req = MmRequest::write(7, 0x1000_0000, vec![0xde, 0xad, 0xbe, 0xef]);
        req.byte_enables = vec![1, 1, 0, 1];
        req.prot = Prot {
            privileged: true,
            non_secure: false,
            instruction: false,
        };
        vec![
            Message::Hello(caps.clone()),
            Message::HelloAck(negotiate(&caps, &caps).unwrap()),
            Message::MmReq(req),
            Message::MmReq(MmRequest::read(8, 0x1000_0000, 4)),
            Message::MmResp(MmResponse {
                correlation: 8,
                status: TlmStatus::Ok,
                data: vec![1, 2, 3, 4],
            }),
            Message::MmResp(MmResponse {
                correlation: 9,
                status: TlmStatus::AddressError,
                data: Vec::new(),
            }),
            Message::Portal(PortalMsg {
                stream_id: 2,
                data: vec![0xa5; 8],
                keep: 0xff,
                last: true,
            }),
            Message::Irq {
                source: 10,
                asserted: true,
            },
            Message::Clock { period_ps: 1000 },
            Message::Reset { asserted: false },
            Message::Sync(SyncMsg::Barrier { quantum: 100 }),
            Message::Sync(SyncMsg::TimeSync { time_ps: 12345 }),
            Message::Sync(SyncMsg::Delta { delta_ps: 500 }),
            Message::Bye,
        ]
    }

    #[test]
    fn every_message_roundtrips_deterministically() {
        for msg in sample_messages() {
            let bytes = encode(&msg);
            assert_eq!(bytes, encode(&msg));
            assert_eq!(decode(&bytes).unwrap(), msg);
            let frame = encode_frame(&msg);
            let (decoded, consumed) = decode_frame(&frame).unwrap();
            assert_eq!(decoded, msg);
            assert_eq!(consumed, frame.len());
            assert_eq!(msg.render(), msg.render());
        }
    }

    #[test]
    fn truncated_unknown_and_oversized_inputs_are_typed_errors() {
        for msg in sample_messages() {
            let bytes = encode(&msg);
            // Every strict prefix is truncated (or an unknown tag for the 1-byte case
            // only when the tag itself is incomplete — the tag byte always parses).
            for cut in 1..bytes.len() {
                assert!(matches!(
                    decode(&bytes[..cut]),
                    Err(ProtoError::Truncated) | Err(ProtoError::UnknownTag(_))
                ));
            }
            let mut trailing = bytes.clone();
            trailing.push(0);
            assert!(matches!(
                decode(&trailing),
                Err(ProtoError::Invalid(_)) | Err(ProtoError::Verify(_))
            ));
        }
        assert_eq!(decode(&[0xff]).unwrap_err(), ProtoError::UnknownTag(0xff));
        assert!(decode(&[]).is_err());
        // Oversized declared lengths fail before allocation.
        let mut bad = vec![TAG_MM_REQ];
        bad.extend_from_slice(&[0; 8]); // correlation
        bad.push(1); // write
        bad.extend_from_slice(&[0; 8]); // address
        bad.extend_from_slice(&300u32.to_le_bytes());
        assert_eq!(
            decode(&bad).unwrap_err(),
            ProtoError::TooLarge("data_length")
        );
        // Frame bounds and partial frames.
        assert!(matches!(decode_frame(&[1, 2]), Err(ProtoError::Truncated)));
        let mut huge = 0u32.to_le_bytes().to_vec();
        huge[0] = 0xff;
        huge[1] = 0xff;
        assert!(matches!(
            decode_frame(&huge),
            Err(ProtoError::TooLarge("frame"))
        ));
        let frame = encode_frame(&Message::Bye);
        assert!(matches!(
            decode_frame(&frame[..frame.len() - 1]),
            Err(ProtoError::Truncated)
        ));
        // Two frames back to back: the first consumes exactly its own bytes.
        let mut stream = encode_frame(&Message::Bye);
        stream.extend_from_slice(&encode_frame(&Message::Clock { period_ps: 10 }));
        let (first, used) = decode_frame(&stream).unwrap();
        assert_eq!(first, Message::Bye);
        let (second, used2) = decode_frame(&stream[used..]).unwrap();
        assert_eq!(second, Message::Clock { period_ps: 10 });
        assert_eq!(used + used2, stream.len());
    }

    #[test]
    fn schema_violations_on_the_wire_are_refused() {
        // A parseable portal beat with a null TKEEP decodes structurally but fails verify.
        let beat = PortalMsg {
            stream_id: 0,
            data: vec![1],
            keep: 0,
            last: false,
        };
        let bytes = encode(&Message::Portal(beat));
        assert!(matches!(decode(&bytes), Err(ProtoError::Verify(_))));
        // Non-UTF-8 capability name.
        let mut bad = vec![TAG_HELLO];
        bad.extend_from_slice(&1u16.to_le_bytes());
        bad.extend_from_slice(&0u16.to_le_bytes());
        bad.extend_from_slice(&1u32.to_le_bytes());
        bad.push(0xff);
        assert!(matches!(decode(&bad), Err(ProtoError::Invalid(_))));
    }
}
