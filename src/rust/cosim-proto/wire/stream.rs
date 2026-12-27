// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! AXI-Stream beat split/reassembly over [`PortalMsg`] (TDATA/TKEEP/TLAST/TID).
//! Pure functions: adapters use them to project a simulator byte stream onto typed
//! portal beats and back. The QEMU chardev probe adapter splits the guest UART payload
//! into 8-byte beats and reassembles them; keep masks drop unkept bytes on join.

use dialect::{Verify, VerifyError};

use crate::MAX_PORTAL_DATA;
use crate::msg::PortalMsg;

/// Split `bytes` into fixed-width beats on stream 0; the final beat carries TLAST and a
/// partial TKEEP when the payload is not a multiple of `width`. Empty input → no beats.
pub fn beats(bytes: &[u8], width: usize) -> Result<Vec<PortalMsg>, VerifyError> {
    if width == 0 || width > MAX_PORTAL_DATA {
        return Err(VerifyError::out_of_range("width", "1..=64 bytes per beat"));
    }
    let mut out = Vec::new();
    let mut chunks = bytes.chunks(width).peekable();
    while let Some(chunk) = chunks.next() {
        let keep = if chunk.len() == 64 {
            u64::MAX
        } else {
            (1u64 << chunk.len()) - 1
        };
        out.push(PortalMsg {
            stream_id: 0,
            data: chunk.to_vec(),
            keep,
            last: chunks.peek().is_none(),
        });
    }
    Ok(out)
}

/// Reassemble kept bytes from a beat sequence: one stream id, TLAST only on the final
/// beat, every beat verified. Unkept bytes are dropped (TKEEP semantics).
pub fn join(beat_list: &[PortalMsg]) -> Result<Vec<u8>, VerifyError> {
    let mut out = Vec::new();
    for (i, beat) in beat_list.iter().enumerate() {
        beat.verify()?;
        if i > 0 && beat.stream_id != beat_list[0].stream_id {
            return Err(VerifyError::conflict(
                "stream_id",
                "beats must stay on one stream",
            ));
        }
        if beat.last && i + 1 != beat_list.len() {
            return Err(VerifyError::conflict(
                "last",
                "TLAST only on the final beat",
            ));
        }
        for (j, &b) in beat.data.iter().enumerate() {
            if beat.keep & (1u64 << j) != 0 {
                out.push(b);
            }
        }
    }
    if !beat_list.is_empty() && !beat_list[beat_list.len() - 1].last {
        return Err(VerifyError::conflict("last", "final beat must carry TLAST"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_join_roundtrip_with_partial_keep() {
        let payload: Vec<u8> = (0..64u8)
            .map(|i| i.wrapping_mul(7).wrapping_add(13))
            .collect();
        let split = beats(&payload, 8).unwrap();
        assert_eq!(split.len(), 8);
        assert!(split.iter().all(|b| b.keep == 0xff));
        assert!(split[..7].iter().all(|b| !b.last));
        assert!(split[7].last);
        assert_eq!(join(&split).unwrap(), payload);
        // 13 bytes at width 8: second beat keeps only 5 bytes.
        let split = beats(&payload[..13], 8).unwrap();
        assert_eq!(split.len(), 2);
        assert_eq!(split[1].keep, 0b1_1111);
        assert_eq!(join(&split).unwrap(), payload[..13]);
        // Unkept bytes are dropped on join.
        let mut masked = split.clone();
        masked[0].keep = 0b1010_1010;
        let joined = join(&masked).unwrap();
        assert_eq!(joined.len(), 4 + 5);
        assert_eq!(
            joined[..4],
            [payload[1], payload[3], payload[5], payload[7]]
        );
        assert!(beats(&[], 8).unwrap().is_empty());
        assert!(join(&[]).unwrap().is_empty());
        assert!(beats(&payload, 0).is_err());
        assert!(beats(&payload, 65).is_err());
    }

    #[test]
    fn join_rejects_mixed_streams_and_misplaced_tlast() {
        let payload = [1u8, 2, 3, 4];
        let mut split = beats(&payload, 2).unwrap();
        split[1].stream_id = 9;
        assert!(join(&split).is_err());
        let mut split = beats(&payload, 2).unwrap();
        split[0].last = true;
        assert!(join(&split).is_err());
        let mut split = beats(&payload, 2).unwrap();
        split[1].last = false;
        assert!(join(&split).is_err());
    }
}
