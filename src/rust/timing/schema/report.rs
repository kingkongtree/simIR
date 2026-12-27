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

/// Peak occupancies of the decoupled queue model structures. Command queue and ROB entries
/// are counted in commands; uop queue and reservation-station entries in uops.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueOccupancy {
    pub command_queue_peak: u32,
    pub uop_queue_peak: u32,
    pub reservation_peak: u32,
    pub rob_peak: u32,
}

/// Stall counters of the decoupled queue model. Counters are cycles in which at least one
/// command or uop was blocked, except `memory_busy` (sum of extra data-access latency
/// cycles beyond the first) and `fetch_latency_extra` (sum of I-cache latency minus one, as
/// in `StallCounts`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueStalls {
    /// Sum of (I-cache fetch latency - 1) over fetched steps.
    pub fetch_latency_extra: u64,
    /// Sum of (data-access latency - 1) over commands with data accesses; the access
    /// latency is the cache-hierarchy latency plus the configured memory-latency hook.
    pub memory_busy: u64,
    /// Cycles the next fetched command waited for a command-queue slot.
    pub command_queue_full: u64,
    /// Cycles the next fetched command waited for a ROB entry.
    pub rob_full: u64,
    /// Cycles the command-queue head waited for uop-queue space.
    pub uop_queue_full: u64,
    /// Cycles the uop-queue head waited for a reservation-station slot.
    pub reservation_full: u64,
    /// Cycles at least one ready uop stayed in the reservation stations because the
    /// per-cycle issue width was exhausted.
    pub issue_busy: u64,
    /// Cycles at least one reservation-station uop had still-unfinished register producers.
    pub scoreboard_wait: u64,
    /// Cycles a uop had ready operands but its class had already used its per-cycle
    /// throughput.
    pub throughput_wait: u64,
    /// Cycles fetch was held for a control redirect, a trap drain, or a redirect penalty.
    pub redirect_blocked: u64,
}

/// Single-hart hazard statistics of the 5-stage pipeline (present when
/// `TimingConfig::hazards` is set). `store_buffer_full` counts MEM cycles a store waited for
/// a buffer slot; `store_forwarded` counts loads served by a buffered store's data;
/// `store_buffer_drained` counts buffered stores that completed their cache access;
/// `structural_hazard` counts fetch starts blocked by the shared memory port.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HazardReport {
    pub store_buffer_full: u64,
    pub store_forwarded: u64,
    pub store_buffer_drained: u64,
    pub structural_hazard: u64,
}

/// Extended cache-model report (present only when a cache-dimension extension is active).
/// `mshr_wait_cycles` counts cycles added while waiting for a bounded MSHR target slot;
/// `prefetches_*` count lines filled by each level's prefetcher.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheModelReport {
    pub mshr_wait_cycles: u64,
    pub prefetches_l1i: u64,
    pub prefetches_l1d: u64,
    pub prefetches_l2: u64,
    pub prefetches_l3: u64,
}

/// Translation lookaside buffer report (present when `TimingConfig::tlb` is set).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TlbReport {
    pub accesses: u64,
    pub hits: u64,
    pub misses: u64,
    pub walks: u64,
    pub walk_cycles: u64,
}

/// Multi-hart shared-port contention report (present when `TimingConfig::contention` is
/// set). `shared_accesses` counts accesses that missed L1 and paid the contention rule;
/// `contention_cycles` is the total added latency.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContentionReport {
    pub harts: u32,
    pub shared_ports: u32,
    pub shared_accesses: u64,
    pub contention_cycles: u64,
}

/// Report of the decoupled queue/ROB local model (present when `TimingConfig::queue` is set).
/// It is a self-contained pure-model result: same trace + config gives the same report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueReport {
    /// Total cycles from the first fetch start through the last command retirement.
    pub cycles: u64,
    /// Retired commands (committed trace instructions).
    pub commands: u64,
    /// Uops expanded from the retired commands.
    pub uops: u64,
    /// Trap events modeled as drains plus redirect penalty (no commit).
    pub traps: u64,
    pub stalls: QueueStalls,
    pub occupancy: QueueOccupancy,
    /// Cache-hierarchy report of the queue model's own access stream (fetch at front-end
    /// intake, data accesses at command decode).
    pub cache: CacheReport,
    /// Extended cache-model report; `None` with the default cache dimensions.
    pub cache_model: Option<CacheModelReport>,
    /// TLB report of the queue model's own access stream; `None` when TLB is disabled.
    pub tlb: Option<TlbReport>,
    /// Multi-hart contention report of the queue model's own access stream; `None` when
    /// contention is disabled.
    pub contention: Option<ContentionReport>,
    pub commits: Vec<CommitTiming>,
}

impl QueueReport {
    /// Commands per cycle; 0 when the trace is empty.
    pub fn ipc(&self) -> f64 {
        if self.cycles == 0 {
            0.0
        } else {
            self.commands as f64 / self.cycles as f64
        }
    }

    /// Cycles per retired command; 0 when nothing retired.
    pub fn cpi(&self) -> f64 {
        if self.commands == 0 {
            0.0
        } else {
            self.cycles as f64 / self.commands as f64
        }
    }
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
    /// Extended cache-model report; `None` with the default cache dimensions.
    pub cache_model: Option<CacheModelReport>,
    /// TLB report of the pipeline access stream; `None` when TLB is disabled.
    pub tlb: Option<TlbReport>,
    /// Multi-hart contention report of the pipeline access stream; `None` when disabled.
    pub contention: Option<ContentionReport>,
    /// Single-hart hazard report; `None` when the hazard model is disabled.
    pub hazards: Option<HazardReport>,
    pub commits: Vec<CommitTiming>,
    /// Decoupled queue/ROB sub-model report; `None` under the default config.
    pub queue: Option<QueueReport>,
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
