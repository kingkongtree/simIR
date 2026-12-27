// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Output types of the timing model.

use crate::cache::CacheReport;

/// Counters explaining where cycles went. They are observations, not a strictly additive
/// partition: a fetch miss and a downstream stall can overlap in time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StallCounts {
    /// Cycles the ID stage was held by a load-use dependency (forwarding on).
    pub load_use: u64,
    /// Cycles the ID stage was held by operand dependencies (forwarding off, or an
    /// ID-resolved branch waiting for its operands).
    pub operand_wait: u64,
    /// Extra cycles the MEM stage was busy beyond its base one cycle (data cache latency).
    pub memory_busy: u64,
    /// Sum of (I-cache latency - 1) over instruction fetches.
    pub fetch_latency_extra: u64,
    /// Cycles fetch was ready but held for a taken branch/jump/trap redirect.
    pub redirect_blocked: u64,
}

/// Retirement time of one committed instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitTiming {
    pub seq: u64,
    pub pc: u64,
    /// Cycle in which the instruction completed WB (1-based, including pipeline fill).
    pub cycle: u64,
}

/// Complete timing report for one trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimingReport {
    /// Total cycles from the first fetch through the last retirement (fill + drain).
    pub cycles: u64,
    /// Retired instructions (traps are counted separately and are not retired).
    pub instructions: u64,
    /// Trap events modeled as pipeline redirects (no commit).
    pub traps: u64,
    pub stalls: StallCounts,
    pub cache: CacheReport,
    pub commits: Vec<CommitTiming>,
}

impl TimingReport {
    /// Instructions per cycle; 0 when the trace is empty.
    pub fn ipc(&self) -> f64 {
        if self.cycles == 0 {
            0.0
        } else {
            self.instructions as f64 / self.cycles as f64
        }
    }

    /// Cycles per retired instruction; 0 when nothing retired.
    pub fn cpi(&self) -> f64 {
        if self.instructions == 0 {
            0.0
        } else {
            self.cycles as f64 / self.instructions as f64
        }
    }
}
