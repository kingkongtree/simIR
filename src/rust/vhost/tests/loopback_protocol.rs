// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Protocol-level integration test (ADR 0008): the real `VhostUserMaster` + `UnixTransport`
//! talk to an independently written minimal slave over a Unix socketpair, with real
//! memfd/eventfd fds passed via SCM_RIGHTS. The slave parses payloads by hand (no proto
//! helpers) so the wire codec is checked against a second implementation. Runs by default
//! on x86_64 Linux; compiled out elsewhere.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use fabric::{SharedBacking, VirtioBackend, VirtioQueue};
use vhost::linux::{EventFd, Memfd, UnixTransport};
use vhost::proto::{FLAG_REPLY, FLAG_VERSION, VIRTIO_F_VERSION_1};
use vhost::transport::{Message, Transport};
use vhost::{NotifyFd, VhostUserMaster, proto};

const BASE: u64 = 0x8000_0000;
const SIZE: u64 = 0x10_000;

fn reply(io: &mut UnixTransport, request: u32, payload: &[u8]) {
    io.send(&Message {
        request,
        flags: FLAG_VERSION | FLAG_REPLY,
        payload: payload.to_vec(),
        fds: Vec::new(),
    })
    .unwrap();
}

fn u32_at(payload: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(payload[at..at + 4].try_into().unwrap())
}

fn u64_at(payload: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(payload[at..at + 8].try_into().unwrap())
}

/// Minimal slave: answers the cold handshake, records every message, adopts the passed
/// fds and echoes each kick on the call eventfd from a service thread.
fn spawn_slave(stream: UnixStream) -> (Arc<Mutex<Vec<Message>>>, impl FnOnce()) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let stop = Arc::new(AtomicBool::new(false));
    let service_stop = Arc::clone(&stop);
    let (fd_tx, fd_rx) = mpsc::channel::<(i32, i32)>();
    let service = thread::spawn(move || {
        let mut pair: Option<(EventFd, EventFd)> = None;
        while !service_stop.load(Ordering::Relaxed) {
            if let Ok((kick, call)) = fd_rx.try_recv() {
                pair = Some((EventFd::from_fd(kick), EventFd::from_fd(call)));
            }
            if let Some((kick, call)) = &pair
                && kick.drain().unwrap()
            {
                call.signal().unwrap();
            }
            thread::sleep(Duration::from_micros(200));
        }
    });
    let reader = thread::spawn(move || {
        let mut io = UnixTransport::new(stream).unwrap();
        let mut kick_fd = None;
        loop {
            let Ok(msg) = io.recv() else { return };
            match msg.request {
                proto::GET_FEATURES => {
                    reply(&mut io, msg.request, &VIRTIO_F_VERSION_1.to_le_bytes())
                }
                proto::GET_PROTOCOL_FEATURES => reply(&mut io, msg.request, &0u64.to_le_bytes()),
                proto::GET_QUEUE_NUM => reply(&mut io, msg.request, &1u64.to_le_bytes()),
                proto::GET_CONFIG => {
                    // Hand-built config reply: prefix + capacity 32 sectors + zero fill.
                    let mut payload = Vec::new();
                    payload.extend_from_slice(&0u32.to_le_bytes());
                    payload.extend_from_slice(&64u32.to_le_bytes());
                    payload.extend_from_slice(&0u32.to_le_bytes());
                    payload.extend_from_slice(&32u64.to_le_bytes());
                    payload.resize(12 + 64, 0);
                    reply(&mut io, msg.request, &payload);
                }
                proto::SET_MEM_TABLE => {
                    assert_eq!(u32_at(&msg.payload, 0), 1); // one region
                    let size = u64_at(&msg.payload, 16);
                    assert_eq!(msg.fds.len(), 1);
                    let mem = Memfd::from_fd(msg.fds[0], size).unwrap();
                    // The passed fd maps the same pages: the pre-bind write is visible.
                    assert_eq!(&mem.as_bytes()[0x4000..0x4004], &[9, 8, 7, 6]);
                }
                proto::SET_VRING_KICK => {
                    assert_eq!(msg.fds.len(), 1);
                    kick_fd = Some(msg.fds[0]);
                }
                proto::SET_VRING_CALL => {
                    assert_eq!(msg.fds.len(), 1);
                    if let Some(kick) = kick_fd {
                        fd_tx.send((kick, msg.fds[0])).unwrap();
                    }
                }
                _ => {}
            }
            log.lock().unwrap().push(msg);
        }
    });
    let shutdown = move || {
        stop.store(true, Ordering::Relaxed);
        // Closing the master side happens when the caller drops the master; the reader
        // then sees EOF. Join both threads via the stop flag + reader exit.
        service.join().unwrap();
        reader.join().unwrap();
    };
    (seen, shutdown)
}

#[test]
fn master_and_independent_slave_complete_the_subset_roundtrip() {
    let (master_stream, slave_stream) = UnixStream::pair().unwrap();
    let (seen, shutdown) = spawn_slave(slave_stream);
    let mut master = VhostUserMaster::new(UnixTransport::new(master_stream).unwrap()).unwrap();
    let (kick, call) = vhost::eventfd_pair().unwrap();
    master.attach_notify(Box::new(kick), Box::new(call));

    let info = master.info();
    assert_eq!(info.device_id, 2);
    assert_eq!(info.features, VIRTIO_F_VERSION_1);
    assert_eq!(u64::from_le_bytes(info.config[..8].try_into().unwrap()), 32);

    let mut mem = Memfd::new(SIZE).unwrap();
    // Pre-bind write: the slave must see it through the SCM_RIGHTS-passed fd.
    mem.as_bytes_mut()[0x4000..0x4004].copy_from_slice(&[9, 8, 7, 6]);
    master
        .set_mem_table(mem.fd(), BASE, mem.host_base(), SIZE)
        .unwrap();
    master.set_features(VIRTIO_F_VERSION_1).unwrap();
    let queue = VirtioQueue {
        size: 8,
        descriptor: BASE + 0x1000,
        driver: BASE + 0x2000,
        device: BASE + 0x3000,
        ready: true,
    };
    master.configure_queue(0, queue).unwrap();

    // Kick edge crosses the real socketpair fds: slave drains kick, signals call.
    master.kick(0).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !master.poll().unwrap() {
        assert!(Instant::now() < deadline, "call edge never arrived");
        thread::sleep(Duration::from_micros(200));
    }
    assert!(!master.poll().unwrap());

    // Reset disables the vring on the wire.
    master.reset();
    assert!(master.kick(0).is_err());

    // Wait for the slave to log the reset message before asserting the sequence.
    let deadline = Instant::now() + Duration::from_secs(5);
    while seen.lock().unwrap().len() < 15 {
        assert!(Instant::now() < deadline, "slave did not log the reset");
        thread::sleep(Duration::from_micros(200));
    }
    let messages = seen.lock().unwrap().clone();
    let requests: Vec<u32> = messages.iter().map(|m| m.request).collect();
    assert_eq!(
        requests,
        vec![
            proto::SET_OWNER,
            proto::GET_FEATURES,
            proto::GET_PROTOCOL_FEATURES,
            proto::SET_PROTOCOL_FEATURES,
            proto::GET_QUEUE_NUM,
            proto::GET_CONFIG,
            proto::SET_MEM_TABLE,
            proto::SET_FEATURES,
            proto::SET_VRING_NUM,
            proto::SET_VRING_ADDR,
            proto::SET_VRING_BASE,
            proto::SET_VRING_KICK,
            proto::SET_VRING_CALL,
            proto::SET_VRING_ENABLE,
            proto::SET_VRING_ENABLE, // reset
        ]
    );
    // SET_VRING_ADDR carries daemon-visible addresses translated from GPAs.
    let addr = &messages[9].payload;
    assert_eq!(u64_at(addr, 8), mem.host_base() + 0x1000); // desc
    assert_eq!(u64_at(addr, 16), mem.host_base() + 0x3000); // used
    assert_eq!(u64_at(addr, 24), mem.host_base() + 0x2000); // avail
    // SET_MEM_TABLE geometry as seen by the slave.
    let table = &messages[6].payload;
    assert_eq!(u64_at(table, 8), BASE);
    assert_eq!(u64_at(table, 16), SIZE);
    assert_eq!(u64_at(table, 24), mem.host_base());
    assert_eq!(u64_at(table, 32), 0); // mmap_offset
    // Final enable is 0 (reset).
    assert_eq!(u32_at(&messages[14].payload, 4), 0);

    drop(master);
    shutdown();
}
