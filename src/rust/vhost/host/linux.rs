// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! The only unsafe module in the workspace's host path (ADR 0008): direct `extern "C"`
//! libc declarations for memfd/mmap/eventfd and SCM_RIGHTS socket I/O. No libc crate.
//! Everything here is x86_64 Linux only; the crate root gates the module and every other
//! module stays safe. Raw pointers never escape: [`Memfd`] exposes slices through the
//! `fabric::SharedBacking` seam and [`EventFd`] only non-blocking counter edges.

use std::fmt;
use std::io::{Read, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use fabric::SharedBacking;

use crate::VhostError;
use crate::master::{NotifyFd, VhostUserMaster};
use crate::proto::{self, HEADER_SIZE};
use crate::transport::{Message, Transport};

const PROT_READ_WRITE: i32 = 0x1 | 0x2;
const MAP_SHARED: i32 = 0x1;
const MFD_CLOEXEC: u32 = 0x1;
const EFD_NONBLOCK: i32 = 0o4000;
const EFD_CLOEXEC: i32 = 0o2000000;
const SOL_SOCKET: i32 = 1;
const SCM_RIGHTS: i32 = 1;
const MSG_NOSIGNAL: i32 = 0x4000;
const MSG_CTRUNC: i32 = 0x8;
const EAGAIN: i32 = 11;
const EINTR: i32 = 4;
/// Upper bound for fds carried by one subset message (mem table: 1, kick/call: 1).
const MAX_FDS: usize = 8;
/// `CMSG_SPACE(MAX_FDS * 4)` on x86_64: aligned cmsghdr (16) + aligned fd array (32).
const CONTROL_SPACE: usize = 48;

// x86_64 Linux glibc layouts. `Msghdr` field order and padding match `struct msghdr`;
// `Cmsghdr` is 16 bytes with 8-byte alignment.
#[repr(C)]
struct Iovec {
    base: *mut u8,
    len: usize,
}

#[repr(C)]
struct Msghdr {
    name: *mut u8,
    namelen: u32,
    iov: *mut Iovec,
    iovlen: usize,
    control: *mut u8,
    controllen: usize,
    flags: i32,
}

// The read/write signatures below are ABI-compatible with libc (pointer type only);
// the runtime-symbol lint cannot see through the raw-pointer spelling.
#[allow(unknown_lints, suspicious_runtime_symbol_definitions)]
unsafe extern "C" {
    fn memfd_create(name: *const u8, flags: u32) -> i32;
    fn ftruncate(fd: i32, length: i64) -> i32;
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn munmap(addr: *mut u8, len: usize) -> i32;
    fn eventfd(initval: u32, flags: i32) -> i32;
    fn close(fd: i32) -> i32;
    fn read(fd: i32, buf: *mut u8, count: usize) -> isize;
    fn write(fd: i32, buf: *const u8, count: usize) -> isize;
    fn sendmsg(fd: i32, msg: *const Msghdr, flags: i32) -> isize;
    fn recvmsg(fd: i32, msg: *mut Msghdr, flags: i32) -> isize;
    fn dup(fd: i32) -> i32;
    fn __errno_location() -> *mut i32;
}

fn errno() -> i32 {
    unsafe { *__errno_location() }
}

fn os_error(site: &'static str) -> VhostError {
    VhostError::Os {
        site,
        errno: errno(),
    }
}

fn io_error(site: &'static str, error: &std::io::Error) -> VhostError {
    match error.kind() {
        std::io::ErrorKind::UnexpectedEof
        | std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::ConnectionReset => VhostError::Closed,
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => VhostError::Os {
            site,
            errno: EAGAIN,
        },
        _ => VhostError::Os {
            site,
            errno: error.raw_os_error().unwrap_or(0),
        },
    }
}

const fn cmsg_align(len: usize) -> usize {
    (len + 7) & !7
}

const fn cmsg_space(len: usize) -> usize {
    cmsg_align(16) + cmsg_align(len)
}

/// Non-blocking eventfd counter edge. `signal` adds 1 (kick); `drain` consumes the whole
/// counter once and reports whether it was non-zero (call). Both are single syscalls.
#[derive(Debug)]
pub struct EventFd {
    fd: i32,
}

impl EventFd {
    pub fn new() -> Result<Self, VhostError> {
        let fd = unsafe { eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC) };
        if fd < 0 {
            return Err(os_error("eventfd"));
        }
        Ok(Self { fd })
    }

    /// Take ownership of an existing eventfd (e.g. one received via SCM_RIGHTS).
    pub fn from_fd(fd: i32) -> Self {
        Self { fd }
    }
}

impl NotifyFd for EventFd {
    fn raw_fd(&self) -> i32 {
        self.fd
    }

    fn signal(&self) -> Result<(), VhostError> {
        let value = 1u64.to_le_bytes();
        loop {
            let wrote = unsafe { write(self.fd, value.as_ptr(), value.len()) };
            if wrote == value.len() as isize {
                return Ok(());
            }
            let err = errno();
            if wrote < 0 && err == EINTR {
                continue;
            }
            return Err(VhostError::Os {
                site: "eventfd write",
                errno: err,
            });
        }
    }

    fn drain(&self) -> Result<bool, VhostError> {
        let mut value = [0u8; 8];
        loop {
            let got = unsafe { read(self.fd, value.as_mut_ptr(), value.len()) };
            if got == value.len() as isize {
                return Ok(true);
            }
            let err = errno();
            if got < 0 && err == EINTR {
                continue;
            }
            if got < 0 && err == EAGAIN {
                return Ok(false);
            }
            return Err(VhostError::Os {
                site: "eventfd read",
                errno: err,
            });
        }
    }
}

impl Drop for EventFd {
    fn drop(&mut self) {
        unsafe { close(self.fd) };
    }
}

/// The kick/call pair created before bind; the master passes the raw fds to the daemon
/// via SET_VRING_KICK/CALL and keeps the owning ends for signal/drain.
pub fn eventfd_pair() -> Result<(EventFd, EventFd), VhostError> {
    Ok((EventFd::new()?, EventFd::new()?))
}

/// Anonymous shared-memory file mapped into this process. The same fd is passed to the
/// daemon (SCM_RIGHTS) so both sides see one physical region; guest RAM access through
/// `SharedBacking` stays a plain slice access with no syscall.
pub struct Memfd {
    fd: i32,
    addr: *mut u8,
    len: usize,
}

// Safety: the mapping is private to this value; `&Memfd` only exposes immutable slices
// and `&mut Memfd` is exclusive. Moving the owner across threads is sound; the type is
// deliberately not `Sync` (no shared mutable aliasing through `&Memfd`).
unsafe impl Send for Memfd {}

impl Memfd {
    /// Create a zero-filled page-aligned memfd and map it (the machine's shared RAM).
    pub fn new(size: u64) -> Result<Self, VhostError> {
        let len = Self::validate(size)?;
        let fd = unsafe { memfd_create(c"simir-shared-ram".as_ptr().cast::<u8>(), MFD_CLOEXEC) };
        if fd < 0 {
            return Err(os_error("memfd_create"));
        }
        if unsafe { ftruncate(fd, size as i64) } < 0 {
            let error = os_error("ftruncate");
            unsafe { close(fd) };
            return Err(error);
        }
        Self::map(fd, len)
    }

    /// Map an already-owned fd (e.g. received via SCM_RIGHTS or `dup_fd`). Takes
    /// ownership: the fd is closed on drop or on mapping failure.
    pub fn from_fd(fd: i32, size: u64) -> Result<Self, VhostError> {
        let len = Self::validate(size)?;
        Self::map(fd, len)
    }

    fn validate(size: u64) -> Result<usize, VhostError> {
        if size == 0 || !size.is_multiple_of(4096) {
            return Err(VhostError::Protocol("memfd geometry"));
        }
        usize::try_from(size).map_err(|_| VhostError::Protocol("memfd size overflow"))
    }

    fn map(fd: i32, len: usize) -> Result<Self, VhostError> {
        let addr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ_WRITE,
                MAP_SHARED,
                fd,
                0,
            )
        };
        if addr == usize::MAX as *mut u8 {
            let error = os_error("mmap");
            unsafe { close(fd) };
            return Err(error);
        }
        Ok(Self { fd, addr, len })
    }

    /// Raw fd for SET_MEM_TABLE fd passing (ownership stays here).
    pub fn fd(&self) -> i32 {
        self.fd
    }

    /// Duplicate the fd so a second mapping (loopback slave) can alias the same region.
    pub fn dup_fd(&self) -> Result<i32, VhostError> {
        let fd = unsafe { dup(self.fd) };
        if fd < 0 {
            return Err(os_error("dup"));
        }
        Ok(fd)
    }

    /// Host-virtual base reported as `userspace_addr` in SET_MEM_TABLE.
    pub fn host_base(&self) -> u64 {
        self.addr as u64
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        false
    }
}

impl SharedBacking for Memfd {
    fn as_bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.addr, self.len) }
    }

    fn as_bytes_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.addr, self.len) }
    }

    fn clone_box(&self) -> Box<dyn SharedBacking> {
        // Byte snapshot only: fd identity is not preserved (test-only path).
        Box::new(SnapshotBacking(self.as_bytes().to_vec()))
    }
}

impl fmt::Debug for Memfd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Memfd")
            .field("fd", &self.fd)
            .field("len", &self.len)
            .finish()
    }
}

impl Drop for Memfd {
    fn drop(&mut self) {
        unsafe {
            munmap(self.addr, self.len);
            close(self.fd);
        }
    }
}

/// Heap snapshot produced by `Memfd::clone_box`.
#[derive(Debug)]
struct SnapshotBacking(Vec<u8>);

impl SharedBacking for SnapshotBacking {
    fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }

    fn clone_box(&self) -> Box<dyn SharedBacking> {
        Box::new(SnapshotBacking(self.0.clone()))
    }
}

/// Real Unix-socket transport: stream I/O plus SCM_RIGHTS fd passing. Reads carry a 5s
/// timeout so a silent daemon fails closed instead of hanging the run.
pub struct UnixTransport {
    stream: UnixStream,
}

impl UnixTransport {
    pub fn new(stream: UnixStream) -> Result<Self, VhostError> {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(|error| io_error("set_read_timeout", &error))?;
        Ok(Self { stream })
    }
}

impl Transport for UnixTransport {
    fn send(&mut self, message: &Message) -> Result<(), VhostError> {
        let header = proto::Header {
            request: message.request,
            flags: message.flags | proto::FLAG_VERSION,
            size: message.payload.len() as u32,
        };
        let mut bytes = header.encode().to_vec();
        bytes.extend_from_slice(&message.payload);
        if message.fds.is_empty() {
            return self
                .stream
                .write_all(&bytes)
                .map_err(|error| io_error("send", &error));
        }
        if message.fds.len() > MAX_FDS {
            return Err(VhostError::Protocol("too many fds for one message"));
        }
        let mut control = [0u8; CONTROL_SPACE];
        let cmsg_len = 16 + message.fds.len() * 4;
        control[0..8].copy_from_slice(&cmsg_len.to_ne_bytes());
        control[8..12].copy_from_slice(&SOL_SOCKET.to_ne_bytes());
        control[12..16].copy_from_slice(&SCM_RIGHTS.to_ne_bytes());
        for (index, fd) in message.fds.iter().enumerate() {
            control[16 + index * 4..20 + index * 4].copy_from_slice(&fd.to_ne_bytes());
        }
        let mut iov = Iovec {
            base: bytes.as_mut_ptr(),
            len: bytes.len(),
        };
        let msg = Msghdr {
            name: std::ptr::null_mut(),
            namelen: 0,
            iov: &mut iov,
            iovlen: 1,
            control: control.as_mut_ptr(),
            controllen: cmsg_space(message.fds.len() * 4),
            flags: 0,
        };
        let sent = unsafe { sendmsg(self.stream.as_raw_fd(), &msg, MSG_NOSIGNAL) };
        if sent < 0 {
            return Err(os_error("sendmsg"));
        }
        // Fds ride with the first byte; any short send continues as plain stream data.
        let sent = sent as usize;
        if sent < bytes.len() {
            self.stream
                .write_all(&bytes[sent..])
                .map_err(|error| io_error("send tail", &error))?;
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<Message, VhostError> {
        let mut header = [0u8; HEADER_SIZE];
        let mut filled = 0;
        let mut fds = Vec::new();
        let mut control = [0u8; CONTROL_SPACE];
        while filled < HEADER_SIZE {
            let mut iov = Iovec {
                base: header[filled..].as_mut_ptr(),
                len: HEADER_SIZE - filled,
            };
            let mut msg = Msghdr {
                name: std::ptr::null_mut(),
                namelen: 0,
                iov: &mut iov,
                iovlen: 1,
                control: control.as_mut_ptr(),
                controllen: control.len(),
                flags: 0,
            };
            let got = unsafe { recvmsg(self.stream.as_raw_fd(), &mut msg, 0) };
            if got < 0 {
                let err = errno();
                if err == EINTR {
                    continue;
                }
                return Err(VhostError::Os {
                    site: "recvmsg",
                    errno: err,
                });
            }
            if got == 0 {
                return Err(VhostError::Closed);
            }
            filled += got as usize;
            if msg.flags & MSG_CTRUNC != 0 {
                return Err(VhostError::Protocol("control message truncated"));
            }
            let mut offset = 0;
            while offset + 16 <= msg.controllen {
                let len = usize::from_ne_bytes(control[offset..offset + 8].try_into().unwrap());
                let level =
                    i32::from_ne_bytes(control[offset + 8..offset + 12].try_into().unwrap());
                let kind =
                    i32::from_ne_bytes(control[offset + 12..offset + 16].try_into().unwrap());
                if len < 16 || offset + len > msg.controllen {
                    return Err(VhostError::Protocol("malformed control message"));
                }
                if level == SOL_SOCKET && kind == SCM_RIGHTS {
                    let mut at = offset + 16;
                    while at + 4 <= offset + len {
                        fds.push(i32::from_ne_bytes(control[at..at + 4].try_into().unwrap()));
                        at += 4;
                    }
                }
                offset += cmsg_align(len);
            }
        }
        let header = proto::Header::decode(&header)?;
        let mut payload = vec![0u8; header.size as usize];
        if !payload.is_empty() {
            self.stream
                .read_exact(&mut payload)
                .map_err(|error| io_error("recv payload", &error))?;
        }
        Ok(Message {
            request: header.request,
            flags: header.flags,
            payload,
            fds,
        })
    }
}

/// Connect to an operator-provided vhost-user socket, run cold negotiation and attach a
/// fresh kick/call eventfd pair. The caller then shares RAM via `set_mem_table`.
pub fn connect(path: &str) -> Result<VhostUserMaster<UnixTransport>, VhostError> {
    let stream = UnixStream::connect(path).map_err(|error| io_error("connect", &error))?;
    let mut master = VhostUserMaster::new(UnixTransport::new(stream)?)?;
    let (kick, call) = eventfd_pair()?;
    master.attach_notify(Box::new(kick), Box::new(call));
    Ok(master)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memfd_backing_roundtrip_and_second_mapping_alias() {
        let mut mem = Memfd::new(8192).unwrap();
        assert_eq!(mem.len(), 8192);
        assert!(!mem.is_empty());
        assert!(mem.host_base() != 0);
        assert!(mem.as_bytes().iter().all(|byte| *byte == 0));
        let pattern: Vec<u8> = (0..8192).map(|index| (index % 251) as u8).collect();
        mem.as_bytes_mut().copy_from_slice(&pattern);
        // A second mapping of the same file sees the writes (the daemon's view).
        let alias = Memfd::from_fd(mem.dup_fd().unwrap(), 8192).unwrap();
        assert_eq!(alias.as_bytes(), &pattern[..]);
        // clone_box is a byte snapshot, not an alias.
        let snapshot = mem.clone_box();
        assert_eq!(snapshot.as_bytes(), &pattern[..]);
        mem.as_bytes_mut()[0] = 0xff;
        assert_eq!(snapshot.as_bytes()[0], pattern[0]);
        assert_eq!(alias.as_bytes()[0], 0xff);
        // Geometry fails closed before any syscall.
        assert!(Memfd::new(0).is_err());
        assert!(Memfd::new(4095).is_err());
    }

    #[test]
    fn eventfd_edges_are_nonblocking() {
        let fd = EventFd::new().unwrap();
        assert!(!fd.drain().unwrap());
        fd.signal().unwrap();
        fd.signal().unwrap();
        // One drain consumes the whole counter.
        assert!(fd.drain().unwrap());
        assert!(!fd.drain().unwrap());
        let (kick, call) = eventfd_pair().unwrap();
        assert_ne!(kick.raw_fd(), call.raw_fd());
    }

    #[test]
    fn unix_transport_roundtrips_payloads_and_fds() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut sender = UnixTransport::new(a).unwrap();
        let mut receiver = UnixTransport::new(b).unwrap();
        let mut mem = Memfd::new(4096).unwrap();
        mem.as_bytes_mut()[..4].copy_from_slice(&[1, 2, 3, 4]);
        let payload = proto::mem_table(proto::MemoryRegion {
            guest_phys_addr: 0x8000_0000,
            memory_size: 4096,
            userspace_addr: mem.host_base(),
            mmap_offset: 0,
        });
        sender
            .send(&Message {
                request: proto::SET_MEM_TABLE,
                flags: proto::FLAG_VERSION,
                payload: payload.to_vec(),
                fds: vec![mem.fd()],
            })
            .unwrap();
        let got = receiver.recv().unwrap();
        assert_eq!(got.request, proto::SET_MEM_TABLE);
        assert_eq!(got.payload, payload);
        assert_eq!(got.fds.len(), 1);
        // The received fd maps the same physical pages.
        let daemon_view = Memfd::from_fd(got.fds[0], 4096).unwrap();
        assert_eq!(&daemon_view.as_bytes()[..4], &[1, 2, 3, 4]);
        // Reply direction without fds.
        receiver
            .send(&Message {
                request: proto::GET_FEATURES,
                flags: proto::FLAG_VERSION | proto::FLAG_REPLY,
                payload: proto::u64_payload(proto::VIRTIO_F_VERSION_1).to_vec(),
                fds: Vec::new(),
            })
            .unwrap();
        let reply = sender.recv().unwrap();
        assert_eq!(reply.flags & proto::FLAG_REPLY, proto::FLAG_REPLY);
        assert_eq!(
            proto::parse_u64(&reply.payload).unwrap(),
            proto::VIRTIO_F_VERSION_1
        );
        assert!(reply.fds.is_empty());
        // Peer close is typed, not a panic.
        drop(receiver);
        drop(mem);
        assert_eq!(sender.recv().unwrap_err(), VhostError::Closed);
    }
}
