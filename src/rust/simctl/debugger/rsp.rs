// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! GDB Remote Serial Protocol wire codec (ADR 0012).
//!
//! Zero-dependency, fail-closed encoder/decoder for one packet frame (`$payload#checksum`):
//! escapes `#`, `$`, `}`, `*`, expands RLE `*<count>`, and bounds every decoded packet to
//! `MAX_PACKET`. Socket I/O and command semantics live in `gdb.rs`; this module only owns
//! the wire format so it can be unit-tested without a peer.

use std::fmt;

/// Maximum decoded packet payload size, advertised as `PacketSize=1000` (hex).
pub(crate) const MAX_PACKET: usize = 0x1000;

/// Fail-closed wire decoding errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RspError {
    /// Wire bytes do not start with `$`.
    NotAPacket,
    /// No unescaped `#` terminator before the end of the wire bytes.
    MissingChecksum,
    /// The two checksum characters are missing.
    TruncatedChecksum,
    /// Extra bytes after the two checksum characters.
    TrailingBytes,
    /// Checksum characters are not hexadecimal digits.
    BadChecksumHex,
    /// Checksum over the escaped payload does not match.
    ChecksumMismatch { expected: u8, found: u8 },
    /// Decoded payload exceeds [`MAX_PACKET`].
    Oversize,
    /// `}` is not followed by an escaped special byte (`# $ } *`).
    BadEscape,
    /// `*` is not followed by a legal printable repeat count.
    BadRunLength,
}

impl fmt::Display for RspError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAPacket => write!(f, "RSP frame does not start with '$'"),
            Self::MissingChecksum => write!(f, "RSP frame has no '#' checksum terminator"),
            Self::TruncatedChecksum => write!(f, "RSP frame checksum is truncated"),
            Self::TrailingBytes => write!(f, "RSP frame has trailing bytes after the checksum"),
            Self::BadChecksumHex => write!(f, "RSP frame checksum is not hexadecimal"),
            Self::ChecksumMismatch { expected, found } => {
                write!(
                    f,
                    "RSP checksum mismatch: expected {expected:02x}, found {found:02x}"
                )
            }
            Self::Oversize => write!(f, "RSP packet exceeds {MAX_PACKET} bytes"),
            Self::BadEscape => write!(f, "RSP frame has an invalid escaped byte"),
            Self::BadRunLength => write!(f, "RSP frame has an invalid run-length repeat"),
        }
    }
}

impl std::error::Error for RspError {}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn hex_digit(nibble: u8) -> u8 {
    debug_assert!(nibble < 16);
    if nibble < 10 {
        b'0' + nibble
    } else {
        b'a' + nibble - 10
    }
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

/// Escape one payload byte into `wire`, updating the running wire checksum.
fn push_escaped(wire: &mut Vec<u8>, byte: u8, sum: &mut u8) {
    if matches!(byte, b'#' | b'$' | b'}' | b'*') {
        wire.push(b'}');
        *sum = sum.wrapping_add(b'}');
        let escaped = byte ^ 0x20;
        wire.push(escaped);
        *sum = sum.wrapping_add(escaped);
    } else {
        wire.push(byte);
        *sum = sum.wrapping_add(byte);
    }
}

/// Encode one payload as `$escaped#xx` with lowercase hex checksum.
pub(crate) fn encode_packet(payload: &[u8]) -> Result<Vec<u8>, RspError> {
    if payload.len() > MAX_PACKET {
        return Err(RspError::Oversize);
    }
    let mut wire = Vec::with_capacity(payload.len() + 4);
    wire.push(b'$');
    let mut sum = 0u8;
    for &byte in payload {
        push_escaped(&mut wire, byte, &mut sum);
    }
    wire.push(b'#');
    wire.push(hex_digit(sum >> 4));
    wire.push(hex_digit(sum & 0x0f));
    Ok(wire)
}

/// Strictly decode one frame `$payload#xx`: escapes, RLE and `MAX_PACKET` are enforced.
pub(crate) fn decode_packet(wire: &[u8]) -> Result<Vec<u8>, RspError> {
    if wire.first() != Some(&b'$') {
        return Err(RspError::NotAPacket);
    }
    // Locate the terminator while skipping escaped bytes, so a payload '#' (escaped as
    // '}' + 0x03) never ends the frame early.
    let mut hash_pos = None;
    let mut scan = 1usize;
    while scan < wire.len() {
        match wire[scan] {
            b'}' => scan += 2,
            b'#' => {
                hash_pos = Some(scan);
                break;
            }
            _ => scan += 1,
        }
    }
    let hash_pos = hash_pos.ok_or(RspError::MissingChecksum)?;
    if wire.len() < hash_pos + 3 {
        return Err(RspError::TruncatedChecksum);
    }
    if wire.len() > hash_pos + 3 {
        return Err(RspError::TrailingBytes);
    }
    let hi = hex_nibble(wire[hash_pos + 1]).ok_or(RspError::BadChecksumHex)?;
    let lo = hex_nibble(wire[hash_pos + 2]).ok_or(RspError::BadChecksumHex)?;
    let found = checksum(&wire[1..hash_pos]);
    let expected = (hi << 4) | lo;
    if found != expected {
        return Err(RspError::ChecksumMismatch { expected, found });
    }

    let mut out = Vec::new();
    let mut last: Option<u8> = None;
    let mut i = 1usize;
    while i < hash_pos {
        let byte = if wire[i] == b'}' {
            // An escaped byte is a literal payload byte: `}`-escaped `*` must never be
            // interpreted as a run-length marker.
            i += 1;
            if i >= hash_pos {
                return Err(RspError::BadEscape);
            }
            let escaped = wire[i] ^ 0x20;
            if !matches!(escaped, b'#' | b'$' | b'}' | b'*') {
                return Err(RspError::BadEscape);
            }
            i += 1;
            if out.len() >= MAX_PACKET {
                return Err(RspError::Oversize);
            }
            out.push(escaped);
            last = Some(escaped);
            continue;
        } else {
            let byte = wire[i];
            i += 1;
            byte
        };
        if byte == b'*' {
            if i >= hash_pos {
                return Err(RspError::BadRunLength);
            }
            let count = wire[i];
            i += 1;
            if !(32..=126).contains(&count) || count == b'#' || count == b'$' {
                return Err(RspError::BadRunLength);
            }
            let Some(prev) = last else {
                return Err(RspError::BadRunLength);
            };
            let extra = usize::from(count - 29);
            if out.len() + extra > MAX_PACKET {
                return Err(RspError::Oversize);
            }
            out.extend(std::iter::repeat_n(prev, extra));
        } else {
            if out.len() >= MAX_PACKET {
                return Err(RspError::Oversize);
            }
            out.push(byte);
            last = Some(byte);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire_from_payload(payload: &[u8]) -> Vec<u8> {
        encode_packet(payload).expect("encode test payload")
    }

    #[test]
    fn encodes_and_decodes_plain_and_empty_packets() {
        let ok = wire_from_payload(b"OK");
        assert_eq!(ok, b"$OK#9a");
        assert_eq!(decode_packet(&ok).unwrap(), b"OK");
        let empty = wire_from_payload(b"");
        assert_eq!(empty, b"$#00");
        assert_eq!(decode_packet(&empty).unwrap(), b"");
        assert_eq!(wire_from_payload(b"S05"), b"$S05#b8");
    }

    #[test]
    fn escapes_the_four_special_bytes_and_roundtrips() {
        let payload = b"#$}*mid#$}*";
        let wire = wire_from_payload(payload);
        let body = &wire[1..wire.len() - 3];
        assert!(body.windows(2).any(|pair| pair[0] == b'}'));
        assert_eq!(decode_packet(&wire).unwrap(), payload);
        // Uppercase checksum hex digits are accepted.
        let upper = b"$OK#9A";
        assert_eq!(decode_packet(upper).unwrap(), b"OK");
    }

    #[test]
    fn expands_run_length_encoding_and_bounds_it() {
        // '0' + '*' + ' ' (32) => 1 + (32-29) = 4 zeros.
        let wire = b"$0* #7a";
        assert_eq!(decode_packet(wire).unwrap(), b"0000");
        // 'a' + '*' + '!' (33) => 1 + 4 = 5 'a's.
        let sum = checksum(b"a*!");
        let mut rle = vec![b'$'];
        rle.extend_from_slice(b"a*!");
        rle.push(b'#');
        rle.push(hex_digit(sum >> 4));
        rle.push(hex_digit(sum & 0x0f));
        assert_eq!(decode_packet(&rle).unwrap(), b"aaaaa");
        // A repeat at the start of the payload has no previous byte.
        let mut no_prev = b"$* ".to_vec();
        let sum = checksum(&no_prev[1..]);
        no_prev.push(b'#');
        no_prev.push(hex_digit(sum >> 4));
        no_prev.push(hex_digit(sum & 0x0f));
        assert_eq!(decode_packet(&no_prev).unwrap_err(), RspError::BadRunLength);
        // Counts '#' (the frame delimiter) cannot appear raw; '$', control and DEL are
        // rejected as run-length counts.
        for count in [b'$', 0x1f, 0x7f] {
            let body = [b'0', b'*', count];
            let sum = checksum(&body);
            let mut wire = vec![b'$'];
            wire.extend_from_slice(&body);
            wire.push(b'#');
            wire.push(hex_digit(sum >> 4));
            wire.push(hex_digit(sum & 0x0f));
            assert_eq!(decode_packet(&wire).unwrap_err(), RspError::BadRunLength);
        }
        // RLE expansion past MAX_PACKET fails closed.
        let mut body = vec![b'0'];
        for _ in 0..44 {
            body.extend_from_slice(b"*~"); // 1 + 44*97 = 4269 > 4096
        }
        let sum = checksum(&body);
        let mut big = vec![b'$'];
        big.extend_from_slice(&body);
        big.push(b'#');
        big.push(hex_digit(sum >> 4));
        big.push(hex_digit(sum & 0x0f));
        assert_eq!(decode_packet(&big).unwrap_err(), RspError::Oversize);
    }

    #[test]
    fn rejects_malformed_frames_fail_closed() {
        assert_eq!(decode_packet(b"+OK").unwrap_err(), RspError::NotAPacket);
        assert_eq!(
            decode_packet(b"$OK").unwrap_err(),
            RspError::MissingChecksum
        );
        assert_eq!(
            decode_packet(b"$OK#9").unwrap_err(),
            RspError::TruncatedChecksum
        );
        assert_eq!(
            decode_packet(b"$OK#9ax").unwrap_err(),
            RspError::TrailingBytes
        );
        assert_eq!(
            decode_packet(b"$OK#zz").unwrap_err(),
            RspError::BadChecksumHex
        );
        assert_eq!(
            decode_packet(b"$OK#00").unwrap_err(),
            RspError::ChecksumMismatch {
                expected: 0,
                found: 0x9a
            }
        );
        // '}A' decodes to 0x61 ('a'), which is not an escapable byte.
        let wire = b"$}A#be";
        assert_eq!(decode_packet(wire).unwrap_err(), RspError::BadEscape);
        // A literal '}' at the end of the payload would swallow the '#' terminator during
        // framing, so the frame fails closed as missing its checksum.
        let wire = b"$}#7d";
        assert_eq!(decode_packet(wire).unwrap_err(), RspError::MissingChecksum);
        // Oversize plain payload is rejected by both encoder and decoder.
        let too_big = vec![b'a'; MAX_PACKET + 1];
        assert_eq!(encode_packet(&too_big).unwrap_err(), RspError::Oversize);
        let sum = checksum(&too_big);
        let mut wire = vec![b'$'];
        wire.extend_from_slice(&too_big);
        wire.push(b'#');
        wire.push(hex_digit(sum >> 4));
        wire.push(hex_digit(sum & 0x0f));
        assert_eq!(decode_packet(&wire).unwrap_err(), RspError::Oversize);
    }
}
