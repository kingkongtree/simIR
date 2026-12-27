// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Loopback self-compatibility session for cosim-proto (ADR 0009).
//!
//! Drives a full initiator ↔ slave session over an in-process message channel where
//! every hop goes through the framed binary codec (encode_frame → decode_frame), so the
//! schema, codec, negotiation, windowed MMIO, portal streams, IRQ/clock/reset forwarding
//! and barrier sync are exercised together. Per ADR 0009 this proves self-compatibility
//! only — it is NOT evidence that any real simulator can be bridged; that evidence is
//! the ignored QEMU chardev probe (qemu_chardev_probe.rs).

use cosim_proto::loopback::LoopbackSlave;
use cosim_proto::msg::{Capabilities, Features, Message, SyncMsg};
use cosim_proto::stream::{beats, join};
use cosim_proto::tlm::{MmRequest, TlmStatus};
use cosim_proto::{decode_frame, encode_frame};
use dialect::Verify;

/// One channel hop: frame, decode, verify — the wire path every real adapter reuses.
fn hop(msg: &Message) -> Message {
    let frame = encode_frame(msg);
    let (decoded, consumed) = decode_frame(&frame).expect("frame decodes");
    assert_eq!(consumed, frame.len());
    decoded.verify().expect("decoded message verifies");
    decoded
}

#[test]
fn loopback_session_is_self_compatible_end_to_end() {
    let base = 0x8000_0000u64;
    let mut slave = LoopbackSlave::new(base, 64);
    let initiator = Capabilities::new("simir-initiator");
    assert_eq!(initiator.features, Features::ALL);

    // Handshake: negotiated caps carry the slave window and the feature intersection.
    let ack = slave
        .handle(&hop(&Message::Hello(initiator.clone())))
        .unwrap();
    assert_eq!(ack.len(), 1);
    let ack = hop(&ack[0]);
    let Message::HelloAck(negotiated) = &ack else {
        panic!("expected hello-ack");
    };
    assert_eq!(negotiated.features, Features::ALL);
    assert_eq!(negotiated.windows, slave.caps.windows);
    assert_eq!(negotiated.max_data_len, 256);

    // Windowed MMIO: byte-enabled write, read-back, out-of-window AddressError.
    let mut write = MmRequest::write(1, base + 8, vec![0x11, 0x22, 0x33, 0x44]);
    write.byte_enables = vec![1, 1, 0, 1];
    let resp = slave.handle(&hop(&Message::MmReq(write))).unwrap();
    let Message::MmResp(resp) = hop(&resp[0]) else {
        panic!("expected mm-resp");
    };
    assert_eq!(resp.status, TlmStatus::Ok);
    assert!(resp.data.is_empty());
    let resp = slave
        .handle(&hop(&Message::MmReq(MmRequest::read(2, base + 8, 4))))
        .unwrap();
    let Message::MmResp(resp) = hop(&resp[0]) else {
        panic!("expected mm-resp");
    };
    assert_eq!(resp.data, vec![0x11, 0x22, 0, 0x44]);
    let resp = slave
        .handle(&hop(&Message::MmReq(MmRequest::read(3, base + 62, 4))))
        .unwrap();
    let Message::MmResp(resp) = hop(&resp[0]) else {
        panic!("expected mm-resp");
    };
    assert_eq!(resp.status, TlmStatus::AddressError);

    // Portal stream: 20-byte payload split into 8-byte beats, sunk and reassembled.
    let payload: Vec<u8> = (0..20u8)
        .map(|i| i.wrapping_mul(3).wrapping_add(1))
        .collect();
    let split = beats(&payload, 8).unwrap();
    assert_eq!(split.len(), 3);
    for beat in &split {
        assert!(
            slave
                .handle(&hop(&Message::Portal(beat.clone())))
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(slave.portal_beats, split);
    assert_eq!(join(&slave.portal_beats).unwrap(), payload);

    // IRQ edges, clock, reset and barrier sync forward deterministically.
    for msg in [
        Message::Irq {
            source: 10,
            asserted: true,
        },
        Message::Irq {
            source: 10,
            asserted: false,
        },
        Message::Clock { period_ps: 1000 },
        Message::Reset { asserted: true },
        Message::Reset { asserted: false },
    ] {
        assert!(slave.handle(&hop(&msg)).unwrap().is_empty());
    }
    assert_eq!(slave.irq_edges, vec![(10, true), (10, false)]);
    assert_eq!(slave.clock_periods, vec![1000]);
    assert_eq!(slave.reset_asserts, 1);
    let reply = slave
        .handle(&hop(&Message::Sync(SyncMsg::Barrier { quantum: 100 })))
        .unwrap();
    assert_eq!(
        hop(&reply[0]),
        Message::Sync(SyncMsg::TimeSync { time_ps: 100 })
    );
    assert_eq!(slave.barriers, 1);

    // Teardown: Bye is accepted and the session leaves no pending replies.
    assert!(slave.handle(&hop(&Message::Bye)).unwrap().is_empty());
}
