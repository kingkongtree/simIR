//! cosim-proto: the simulator-neutral transaction dialect (C6-COSIM probe phase, ADR 0009).
//!
//! C1 of the cosim track: typed transactions projected directly from upstream protocols —
//! a TLM-2.0 generic-payload subset ([`tlm`]) and typed AMBA APB4 / AXI4-Lite / AXI-Stream
//! subsets ([`amba`], [`stream`]) — plus IRQ/clock/reset and sync messages ([`msg`]).
//! Pure schema + deterministic binary codec + read-only render: no host I/O, no threads,
//! no simulator SDK types, zero external crates. Adapters only translate contract ↔
//! simulator; no private transaction protocol is invented.
//!
//! Probe-gated scope (plan §16 R3): [`loopback`] proves self-compatibility only and is
//! explicitly NOT capability evidence. The real-adapter probe is the ignored QEMU
//! chardev-socket test (`tests/qemu_chardev_probe.rs`); the C2 bridge runtime and the
//! three sync strategies stay deferred until that probe succeeds. If the probe fails,
//! cosim leaves C6 with only the ADR.
#![forbid(unsafe_code)]

mod model;
mod runtime;
mod wire;

pub use model::{amba, msg, tlm};
pub use runtime::loopback;
pub use wire::{codec, stream};

pub use codec::{ProtoError, decode, decode_frame, encode, encode_frame};
pub use msg::{Capabilities, Features, MemoryWindow, Message, PortalMsg, SyncMsg, negotiate};
pub use tlm::{MmCommand, MmRequest, MmResponse, Prot, TlmStatus};

/// Maximum memory-mapped payload bytes (TLM generic-payload data_length bound for the
/// subset; bursts are not modeled).
pub const MAX_MM_DATA: usize = 256;
/// Maximum AXI-Stream beat bytes (TDATA width bound; TKEEP is one bit per byte).
pub const MAX_PORTAL_DATA: usize = 64;
/// Maximum capability name bytes.
pub const MAX_NAME: usize = 64;
/// Maximum declared GPA windows per endpoint.
pub const MAX_WINDOWS: usize = 16;
