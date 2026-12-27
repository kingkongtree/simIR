// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Simulator-neutral message envelope: session handshake/capabilities, memory-mapped
//! transactions, portal/stream beats, IRQ edges, clock/reset and sync messages.
//!
//! Sync message kinds name the three strategies (Lockstep/Barrier, Quantum/LooselyTimed,
//! Decoupled/Approx); no strategy runtime exists yet (ADR 0009). `Portal` is the AXI-Stream
//! projection (TID/TDATA/TKEEP/TLAST); see [`crate::stream`] for beat split/reassembly.

use dialect::{DialectId, Render, Verify, VerifyError, Version, verify_envelope};

use crate::tlm::{MmRequest, MmResponse};
use crate::{MAX_MM_DATA, MAX_NAME, MAX_PORTAL_DATA, MAX_WINDOWS};

/// Endpoint capability bits. Unknown bits fail verification (fail-closed negotiation).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features(pub u32);

impl Features {
    pub const MM: Self = Self(1 << 0);
    pub const PORTAL: Self = Self(1 << 1);
    pub const IRQ: Self = Self(1 << 2);
    pub const CLOCK_RESET: Self = Self(1 << 3);
    pub const SYNC: Self = Self(1 << 4);
    pub const ALL: Self = Self(0x1f);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersect(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// A declared GPA window an endpoint serves. Only declared windows are forwarded;
/// everything else stays local or fails closed (boundary checks live in the adapter).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryWindow {
    pub base: u64,
    pub size: u64,
}

/// Session capability declaration, exchanged in Hello/HelloAck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub dialect: DialectId,
    pub version: Version,
    pub name: String,
    pub max_data_len: u32,
    pub features: Features,
    pub windows: Vec<MemoryWindow>,
}

impl Capabilities {
    pub const DIALECT: &'static str = "cosim-proto";

    pub fn new(name: impl Into<String>) -> Self {
        Self {
            dialect: DialectId::new(Self::DIALECT),
            version: Version::V1_0,
            name: name.into(),
            max_data_len: MAX_MM_DATA as u32,
            features: Features::ALL,
            windows: Vec::new(),
        }
    }
}

impl Verify for Capabilities {
    fn verify(&self) -> Result<(), VerifyError> {
        verify_envelope(&self.dialect, &DialectId::new(Self::DIALECT), self.version)?;
        if self.name.is_empty() || self.name.len() > MAX_NAME {
            return Err(VerifyError::invalid("name", "1..=64 bytes"));
        }
        if self.max_data_len == 0 || self.max_data_len as usize > MAX_MM_DATA {
            return Err(VerifyError::out_of_range("max_data_len", "1..=256"));
        }
        if self.features.0 & !Features::ALL.0 != 0 {
            return Err(VerifyError::invalid("features", "unknown capability bit"));
        }
        if self.windows.len() > MAX_WINDOWS {
            return Err(VerifyError::out_of_range("windows", "at most 16 windows"));
        }
        let mut sorted = self.windows.clone();
        sorted.sort_by_key(|w| w.base);
        if sorted != self.windows {
            return Err(VerifyError::invalid(
                "windows",
                "windows must be base-sorted",
            ));
        }
        let mut prev_end: Option<u64> = None;
        for w in &self.windows {
            if w.size == 0 {
                return Err(VerifyError::invalid("windows", "empty window"));
            }
            let end = w
                .base
                .checked_add(w.size)
                .ok_or_else(|| VerifyError::out_of_range("windows", "window end overflows"))?;
            if let Some(prev) = prev_end
                && w.base < prev
            {
                return Err(VerifyError::conflict("windows", "overlapping windows"));
            }
            prev_end = Some(end);
        }
        Ok(())
    }
}

impl Render for Capabilities {
    fn render(&self) -> String {
        let windows: Vec<String> = self
            .windows
            .iter()
            .map(|w| format!("0x{:x}+0x{:x}", w.base, w.size))
            .collect();
        format!(
            "caps name={} v{} max_data={} features=0x{:x} windows=[{}]\n",
            self.name,
            self.version,
            self.max_data_len,
            self.features.0,
            windows.join(",")
        )
    }
}

/// Negotiate a session: verify both declarations, require a common dialect/major and a
/// non-empty feature intersection; the result carries the target's name/windows, the
/// minimum max_data_len and the intersected features. Fails closed on any mismatch.
pub fn negotiate(
    initiator: &Capabilities,
    target: &Capabilities,
) -> Result<Capabilities, VerifyError> {
    initiator.verify()?;
    target.verify()?;
    if initiator.version.major != target.version.major {
        return Err(VerifyError::new(
            dialect::VerifyErrorKind::UnsupportedVersion,
            "version",
            "major versions disagree",
        ));
    }
    let features = initiator.features.intersect(target.features);
    if features.0 == 0 {
        return Err(VerifyError::conflict(
            "features",
            "no common capability; session refused",
        ));
    }
    Ok(Capabilities {
        dialect: target.dialect.clone(),
        version: Version::new(
            target.version.major,
            initiator.version.minor.min(target.version.minor),
        ),
        name: target.name.clone(),
        max_data_len: initiator.max_data_len.min(target.max_data_len),
        features,
        windows: target.windows.clone(),
    })
}

/// AXI-Stream beat projection: TID (`stream_id`), TDATA (`data`), TKEEP (`keep`, one bit
/// per byte) and TLAST (`last`). Null beats (TKEEP 0) are refused fail-closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalMsg {
    pub stream_id: u32,
    pub data: Vec<u8>,
    pub keep: u64,
    pub last: bool,
}

impl Verify for PortalMsg {
    fn verify(&self) -> Result<(), VerifyError> {
        if self.data.is_empty() || self.data.len() > MAX_PORTAL_DATA {
            return Err(VerifyError::out_of_range("data", "1..=64 bytes per beat"));
        }
        let mask = if self.data.len() == 64 {
            u64::MAX
        } else {
            (1u64 << self.data.len()) - 1
        };
        if self.keep == 0 || self.keep & !mask != 0 {
            return Err(VerifyError::invalid(
                "keep",
                "TKEEP must cover 1..=len bytes, no null beats",
            ));
        }
        Ok(())
    }
}

impl Render for PortalMsg {
    fn render(&self) -> String {
        format!(
            "portal stream={} len={} keep=0x{:x} last={}\n",
            self.stream_id,
            self.data.len(),
            self.keep,
            self.last
        )
    }
}

/// Sync messages (schema only; no strategy runtime implements them). Barrier carries the agreed
/// quantum; TimeSync an absolute simulation time; Delta a loosely-timed skew allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMsg {
    Barrier { quantum: u64 },
    TimeSync { time_ps: u64 },
    Delta { delta_ps: u64 },
}

impl Verify for SyncMsg {
    fn verify(&self) -> Result<(), VerifyError> {
        match self {
            Self::Barrier { quantum } if *quantum == 0 => Err(VerifyError::invalid(
                "quantum",
                "barrier quantum must be positive",
            )),
            _ => Ok(()),
        }
    }
}

/// The closed message set. Tags are pinned by [`crate::codec`]; rendering is read-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Hello(Capabilities),
    HelloAck(Capabilities),
    MmReq(MmRequest),
    MmResp(MmResponse),
    Portal(PortalMsg),
    Irq { source: u32, asserted: bool },
    Clock { period_ps: u64 },
    Reset { asserted: bool },
    Sync(SyncMsg),
    Bye,
}

impl Verify for Message {
    fn verify(&self) -> Result<(), VerifyError> {
        match self {
            Self::Hello(c) | Self::HelloAck(c) => c.verify(),
            Self::MmReq(r) => r.verify(),
            Self::MmResp(r) => r.verify(),
            Self::Portal(p) => p.verify(),
            Self::Clock { period_ps } if *period_ps == 0 => Err(VerifyError::invalid(
                "period_ps",
                "clock period must be positive",
            )),
            Self::Sync(s) => s.verify(),
            _ => Ok(()),
        }
    }
}

impl Render for Message {
    fn render(&self) -> String {
        match self {
            Self::Hello(c) => format!("hello {}", c.render()),
            Self::HelloAck(c) => format!("hello-ack {}", c.render()),
            Self::MmReq(r) => r.render(),
            Self::MmResp(r) => r.render(),
            Self::Portal(p) => p.render(),
            Self::Irq { source, asserted } => {
                format!("irq source={source} asserted={asserted}\n")
            }
            Self::Clock { period_ps } => format!("clock period_ps={period_ps}\n"),
            Self::Reset { asserted } => format!("reset asserted={asserted}\n"),
            Self::Sync(SyncMsg::Barrier { quantum }) => {
                format!("sync barrier quantum={quantum}\n")
            }
            Self::Sync(SyncMsg::TimeSync { time_ps }) => {
                format!("sync time-sync time_ps={time_ps}\n")
            }
            Self::Sync(SyncMsg::Delta { delta_ps }) => {
                format!("sync delta delta_ps={delta_ps}\n")
            }
            Self::Bye => "bye\n".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(name: &str) -> Capabilities {
        let mut c = Capabilities::new(name);
        c.windows = vec![MemoryWindow {
            base: 0x8000_0000,
            size: 0x1000,
        }];
        c
    }

    #[test]
    fn capabilities_verify_and_negotiation_fail_closed() {
        let a = caps("initiator");
        a.verify().unwrap();
        assert!(a.render().contains("windows=[0x80000000+0x1000]"));
        let mut bad = a.clone();
        bad.name = String::new();
        assert!(bad.verify().is_err());
        let mut bad = a.clone();
        bad.features = Features(1 << 5);
        assert!(bad.verify().is_err());
        let mut bad = a.clone();
        bad.windows = vec![
            MemoryWindow {
                base: 0x2000,
                size: 1,
            },
            MemoryWindow {
                base: 0x1000,
                size: 1,
            },
        ];
        assert!(bad.verify().is_err());
        let mut bad = a.clone();
        bad.windows = vec![
            MemoryWindow {
                base: 0x1000,
                size: 0x100,
            },
            MemoryWindow {
                base: 0x1080,
                size: 0x100,
            },
        ];
        assert!(bad.verify().is_err());
        let mut bad = a.clone();
        bad.windows = vec![MemoryWindow {
            base: u64::MAX,
            size: 2,
        }];
        assert!(bad.verify().is_err());
        // Negotiation: intersection, min payload bound, target windows; empty intersection
        // and major mismatch refuse the session.
        let b = Capabilities {
            features: Features(Features::MM.0 | Features::PORTAL.0),
            max_data_len: 64,
            ..caps("target")
        };
        let n = negotiate(&a, &b).unwrap();
        assert_eq!(n.features, b.features);
        assert_eq!(n.max_data_len, 64);
        assert_eq!(n.name, "target");
        assert_eq!(n.windows, b.windows);
        let mut b2 = caps("no-common");
        b2.features = Features(0);
        assert!(negotiate(&a, &b2).is_err());
        let mut b3 = caps("future");
        b3.version = Version::new(2, 0);
        assert!(negotiate(&a, &b3).is_err());
    }

    #[test]
    fn portal_sync_and_message_verification() {
        let beat = PortalMsg {
            stream_id: 3,
            data: vec![1, 2, 3],
            keep: 0b111,
            last: true,
        };
        beat.verify().unwrap();
        assert!(beat.render().contains("last=true"));
        let mut bad = beat.clone();
        bad.keep = 0b1000;
        assert!(bad.verify().is_err());
        let mut bad = beat.clone();
        bad.keep = 0;
        assert!(bad.verify().is_err());
        let full = PortalMsg {
            stream_id: 0,
            data: vec![0; 64],
            keep: u64::MAX,
            last: false,
        };
        full.verify().unwrap();
        assert!(SyncMsg::Barrier { quantum: 0 }.verify().is_err());
        assert!(Message::Clock { period_ps: 0 }.verify().is_err());
        Message::Irq {
            source: 10,
            asserted: true,
        }
        .verify()
        .unwrap();
        Message::Bye.verify().unwrap();
        assert_eq!(Message::Bye.render(), "bye\n");
        assert_eq!(
            Message::Sync(SyncMsg::Delta { delta_ps: 100 }).render(),
            "sync delta delta_ps=100\n"
        );
    }
}
