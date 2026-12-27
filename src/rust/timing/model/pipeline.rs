// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Trace-driven 5-stage in-order pipeline simulation.
//!
//! Model v1 (single issue, in-order IF/ID/EX/MEM/WB):
//! - Operand hazards: with forwarding, ALU results come from EX/MEM or MEM/WB and an
//!   immediately following consumer of a load or AMO stalls one cycle (the AMO's result comes
//!   from its memory read/write stage); without forwarding, consumers wait until the producer
//!   reaches WB (same-cycle WB-to-ID read is allowed). A branch resolved in ID also reads its
//!   operands in ID and waits for in-flight producers.
//! - Branches/jumps: the trace contains only executed instructions, so a taken transfer
//!   blocks fetching of the next trace instruction until it resolves in ID (1 bubble relative
//!   to sequential fetch) or EX (2 bubbles). Traps always resolve in EX and do not retire.
//! - Memory: loads/stores perform cache lookups when they reach MEM; the stage holds for the
//!   summed access latency, stalling upstream stages. Device/non-cacheable accesses cost one
//!   cycle and bypass the cache model.
//! - Fetch: one instruction fetch at a time into IF/ID, with I-cache latency; a fetch miss
//!   holds the IF stage. No speculation, OOO, branch prediction, store-load forwarding,
//!   multi-issue, or coherent/shared-cache MP effects are modeled.
//!
//! This 5-stage model always runs. When `TimingConfig::queue` is set, the optional
//! decoupled command/uop queue and ROB local model in `queue.rs` runs over the same parsed
//! steps and its report is attached as `TimingReport::queue`; with the default config
//! (`queue: None`) every field of the pipeline report is unchanged.

use std::collections::VecDeque;

use ir::event::{AccessEvent, AccessKind, CommitEvent, DomainKind, Event, EventTrace, TrapEvent};
use ir::{Control, Effects, RegSet};
use isa::Op;

use crate::config::{BranchResolution, OpClass, PipelineConfig, TimingConfig, TimingError};
use crate::memory::MemorySystem;
use crate::queue;
use crate::report::{CommitTiming, HazardReport, StallCounts, TimingReport};

/// Reusable configured model. `simulate` is the stateless convenience entry point.
#[derive(Debug, Clone)]
pub struct PipelineModel {
    config: TimingConfig,
}

impl PipelineModel {
    pub fn new(config: TimingConfig) -> Result<Self, TimingError> {
        config.validate()?;
        Ok(Self { config })
    }

    pub fn config(&self) -> &TimingConfig {
        &self.config
    }

    pub fn run(&self, trace: &EventTrace) -> Result<TimingReport, TimingError> {
        simulate_with(&self.config, trace)
    }
}

/// Run the timing model over one event trace with the given configuration.
pub fn simulate(trace: &EventTrace, config: &TimingConfig) -> Result<TimingReport, TimingError> {
    config.validate()?;
    simulate_with(config, trace)
}

fn simulate_with(config: &TimingConfig, trace: &EventTrace) -> Result<TimingReport, TimingError> {
    let parsed = parse_trace(trace)?;
    let steps = build_steps(parsed)?;
    let mut memory = MemorySystem::new(
        &config.memory,
        config.tlb.as_ref(),
        config.contention.as_ref(),
    );
    let mut stalls = StallCounts::default();
    let mut commits = Vec::new();
    let mut traps = 0u64;
    let hazards = config.hazards;
    let store_buffer_entries = hazards.map_or(0, |h| h.store_buffer_entries);
    let single_memory_port = hazards.is_some_and(|h| h.memory_ports == 1);
    let store_forwarding = hazards.is_some_and(|h| h.store_forwarding);
    let mut store_buffer: VecDeque<StoreBufferEntry> = VecDeque::new();
    let mut hazard_stats = HazardReport::default();

    let mut if_id: Option<usize> = None;
    let mut id_ex: Option<usize> = None;
    let mut ex_mem: Option<MemStage> = None;
    let mut mem_wb: Option<usize> = None;
    let mut fetch_inflight: Option<FetchState> = None;
    let mut next_fetch = 0usize;
    let mut cycle = 0u64;
    let max_cycles = cycle_bound(steps.len(), config);

    while next_fetch < steps.len()
        || fetch_inflight.is_some()
        || if_id.is_some()
        || id_ex.is_some()
        || ex_mem.is_some()
        || mem_wb.is_some()
    {
        cycle += 1;
        if cycle > max_cycles {
            return Err(TimingError::Simulation {
                reason: "pipeline exceeded its cycle bound",
            });
        }

        // Background store-buffer drain: the FIFO head performs its cache access and
        // counts down its service latency, one cycle of progress per cycle.
        if !store_buffer.is_empty() {
            drain_store_buffer(&mut store_buffer, &mut memory, cycle, &mut hazard_stats);
        }

        // MEM stage: first cycle looks up the cache; later cycles wait out the latency.
        let mut mem_completes = false;
        let mut front_stall = false;
        let mut data_port_busy = false;
        let mut posted_store: Option<StoreBufferEntry> = None;
        if let Some(mem) = ex_mem.as_mut() {
            if mem.remaining.is_none() {
                let step = &steps[mem.step];
                if step_has_data(step) {
                    data_port_busy = true;
                }
                if store_buffer_entries > 0 && postable_store(step) {
                    if store_buffer.len() >= store_buffer_entries as usize {
                        // Buffer full: hold the store in MEM until the FIFO head drains.
                        hazard_stats.store_buffer_full += 1;
                        stalls.memory_busy += 1;
                        front_stall = true;
                    } else {
                        let access = &step.data[0];
                        posted_store = Some(StoreBufferEntry {
                            addr: access.addr,
                            width: access.width,
                            remaining: None,
                        });
                        mem.remaining = Some(1);
                    }
                } else if store_forwarding
                    && plain_load(step)
                    && forward_match(&store_buffer, &step.data[0])
                {
                    hazard_stats.store_forwarded += 1;
                    mem.remaining = Some(1);
                } else {
                    let latency = memory_stage_latency(step, &mut memory, cycle);
                    mem.remaining = Some(latency);
                }
            }
            if !front_stall || mem.remaining.is_some() {
                let remaining = mem.remaining.unwrap_or(1);
                let next = remaining.saturating_sub(1);
                mem.remaining = Some(next);
                if next == 0 {
                    mem_completes = true;
                } else {
                    front_stall = true;
                    stalls.memory_busy += 1;
                }
            }
        }
        if mem_completes && let Some(entry) = posted_store.take() {
            store_buffer.push_back(entry);
        }

        // ID hazard detection against in-flight producers (EX and MEM). MEM/WB producers are
        // treated as visible through the same-cycle WB-to-ID register-file read.
        let mut id_stall = false;
        let mut load_use = false;
        if let Some(current) = if_id {
            let current_step = &steps[current];
            let reads = current_step.effects.reg_reads;
            if !reads.is_empty() {
                let id_ex_writes =
                    id_ex.map_or(RegSet::empty(), |index| steps[index].effects.reg_writes);
                let ex_mem_writes = ex_mem
                    .as_ref()
                    .map_or(RegSet::empty(), |mem| steps[mem.step].effects.reg_writes);
                let id_ex_is_load = id_ex.is_some_and(|index| {
                    steps[index].kind == StepKind::Retired
                        && (steps[index].effects.is_load()
                            || (steps[index].effects.mem_read && steps[index].effects.mem_write))
                });
                let id_resolved_control = current_step.kind == StepKind::Retired
                    && matches!(
                        current_step.effects.control,
                        Control::Branch | Control::Jump | Control::IndirectJump | Control::Return
                    )
                    && config.pipeline.branch_resolution == BranchResolution::Id;
                if !config.pipeline.forwarding || id_resolved_control {
                    if reads.intersects(id_ex_writes.union(ex_mem_writes)) {
                        id_stall = true;
                    }
                } else if id_ex_is_load && reads.intersects(id_ex_writes) {
                    id_stall = true;
                    load_use = true;
                }
            }
            if id_stall && !front_stall {
                if load_use {
                    stalls.load_use += 1;
                } else {
                    stalls.operand_wait += 1;
                }
            }
        }

        let if_id_advances = if_id.is_some() && !front_stall && !id_stall;
        let if_id_available_after = if_id.is_none() || if_id_advances;

        let redirect_block = if_id
            .is_some_and(|index| steps[index].redirect_resolution(&config.pipeline).is_some())
            || id_ex.is_some_and(|index| {
                steps[index].redirect_resolution(&config.pipeline) == Some(BranchResolution::Ex)
            });

        // Start a new fetch only when IF/ID can accept it and no redirect holds it.
        let fetch_structurally_ready = fetch_inflight.is_none()
            && next_fetch < steps.len()
            && !front_stall
            && if_id_available_after;
        if fetch_structurally_ready {
            if redirect_block {
                stalls.redirect_blocked += 1;
            } else if single_memory_port && data_port_busy {
                hazard_stats.structural_hazard += 1;
            } else {
                let index = next_fetch;
                next_fetch += 1;
                let latency = fetch_latency(&steps[index], &mut memory, cycle);
                stalls.fetch_latency_extra = stalls
                    .fetch_latency_extra
                    .saturating_add(u64::from(latency.saturating_sub(1)));
                fetch_inflight = Some(FetchState {
                    step: index,
                    remaining: latency,
                });
            }
        }

        // Advance the in-flight fetch by one cycle; deliver into IF/ID when complete.
        let mut delivered = None;
        if !front_stall && let Some(fetch) = fetch_inflight.as_mut() {
            if fetch.remaining > 0 {
                fetch.remaining -= 1;
            }
            if fetch.remaining == 0 && if_id_available_after {
                delivered = Some(fetch.step);
            }
        }
        if delivered.is_some() {
            fetch_inflight = None;
        }

        if let Some(step) = mem_wb {
            commits.push(CommitTiming {
                seq: steps[step].seq,
                pc: steps[step].pc,
                cycle,
            });
        }
        if id_ex.is_some_and(|index| steps[index].kind == StepKind::Trap) && !front_stall {
            traps += 1;
        }

        let ex_mem_step = ex_mem.as_ref().map(|mem| mem.step);
        let new_mem_wb = if mem_completes { ex_mem_step } else { None };
        let new_ex_mem = if front_stall {
            ex_mem
        } else {
            match id_ex {
                Some(index) if steps[index].kind == StepKind::Retired => Some(MemStage {
                    step: index,
                    remaining: None,
                }),
                _ => None,
            }
        };
        let new_id_ex = if front_stall {
            id_ex
        } else if id_stall {
            None
        } else {
            if_id
        };
        let new_if_id = if delivered.is_some() {
            delivered
        } else if if_id_advances {
            None
        } else {
            if_id
        };
        mem_wb = new_mem_wb;
        ex_mem = new_ex_mem;
        id_ex = new_id_ex;
        if_id = new_if_id;
    }

    // Flush remaining buffered stores so the cache report includes every posted store's
    // access; the reported cycle count still ends at the last retirement.
    while !store_buffer.is_empty() {
        drain_store_buffer(&mut store_buffer, &mut memory, cycle, &mut hazard_stats);
    }
    let cache = memory.report_cache();
    let cache_model = memory.report_cache_model();
    let tlb = memory.report_tlb();
    let contention = memory.report_contention();
    let hazards_report = config.hazards.map(|_| hazard_stats);
    let instructions = commits.len() as u64;
    let expected = steps
        .iter()
        .filter(|step| step.kind == StepKind::Retired)
        .count() as u64;
    if instructions != expected {
        return Err(TimingError::Simulation {
            reason: "pipeline did not retire every committed instruction",
        });
    }
    let queue = match &config.queue {
        Some(queue_config) => Some(queue::run(&steps, config, queue_config)?),
        None => None,
    };
    Ok(TimingReport {
        cycles: cycle,
        instructions,
        traps,
        stalls,
        cache,
        cache_model,
        tlb,
        contention,
        hazards: hazards_report,
        commits,
        queue,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepKind {
    Retired,
    Trap,
}

pub(crate) struct SimStep {
    pub(crate) seq: u64,
    pub(crate) pc: u64,
    pub(crate) kind: StepKind,
    pub(crate) effects: Effects,
    pub(crate) op_class: OpClass,
    next_pc: u64,
    fallthrough_pc: u64,
    pub(crate) fetch: Option<AccessEvent>,
    pub(crate) data: Vec<AccessEvent>,
}

impl SimStep {
    pub(crate) fn redirect(&self) -> bool {
        match self.kind {
            StepKind::Trap => true,
            StepKind::Retired => match self.effects.control {
                Control::None | Control::Wait => false,
                Control::Branch | Control::Jump | Control::IndirectJump | Control::Return => {
                    // A control transfer whose target equals its fallthrough does not flush
                    // fetch (e.g., a jal/jalr/mret to the next instruction).
                    self.next_pc != self.fallthrough_pc
                }
                Control::Trap => true,
            },
        }
    }

    fn redirect_resolution(&self, config: &PipelineConfig) -> Option<BranchResolution> {
        if !self.redirect() {
            return None;
        }
        if self.kind == StepKind::Trap || self.effects.control == Control::Trap {
            Some(BranchResolution::Ex)
        } else {
            Some(config.branch_resolution)
        }
    }
}

#[derive(Default)]
struct StepTrace {
    seq: u64,
    fetch: Option<AccessEvent>,
    data: Vec<AccessEvent>,
    commit: Option<CommitEvent>,
    trap: Option<TrapEvent>,
}

struct FetchState {
    step: usize,
    remaining: u32,
}

struct MemStage {
    step: usize,
    remaining: Option<u32>,
}

fn parse_trace(trace: &EventTrace) -> Result<Vec<StepTrace>, TimingError> {
    let mut closed: Vec<StepTrace> = Vec::new();
    let mut current: Option<StepTrace> = None;
    for event in trace.events() {
        // Accelerator-domain events share the typed envelope but are not hart steps; the
        // in-order CPU timing model consumes only Hart-domain events.
        if event.domain().kind != DomainKind::Hart {
            continue;
        }
        let seq = event.seq();
        if let Some(step) = current.as_ref()
            && seq < step.seq
        {
            return Err(TimingError::MalformedTrace {
                reason: "event sequence numbers must be non-decreasing",
            });
        }
        let starts_new = match current.as_ref() {
            Some(step) => step.seq != seq,
            None => true,
        };
        if starts_new {
            if let Some(step) = current.take() {
                close_step(step, &mut closed)?;
            }
            current = Some(StepTrace {
                seq,
                ..StepTrace::default()
            });
        }
        let Some(step) = current.as_mut() else {
            return Err(TimingError::MalformedTrace {
                reason: "internal trace grouping error",
            });
        };
        match event {
            Event::Access(access) => {
                if step.commit.is_some() || step.trap.is_some() {
                    return Err(TimingError::MalformedTrace {
                        reason: "access event after commit/trap in a step",
                    });
                }
                match access.kind {
                    AccessKind::Fetch => {
                        if step.fetch.is_some() {
                            return Err(TimingError::MalformedTrace {
                                reason: "step has more than one fetch access",
                            });
                        }
                        step.fetch = Some(access.clone());
                    }
                    AccessKind::Load | AccessKind::Store => step.data.push(access.clone()),
                }
            }
            Event::Commit(commit) => {
                if step.commit.is_some() || step.trap.is_some() {
                    return Err(TimingError::MalformedTrace {
                        reason: "step has more than one commit/trap event",
                    });
                }
                step.commit = Some(commit.clone());
            }
            Event::Trap(trap) => {
                if step.commit.is_some() || step.trap.is_some() {
                    return Err(TimingError::MalformedTrace {
                        reason: "step has more than one commit/trap event",
                    });
                }
                step.trap = Some(*trap);
            }
        }
    }
    if let Some(step) = current.take() {
        close_step(step, &mut closed)?;
    }
    Ok(closed)
}

fn close_step(step: StepTrace, closed: &mut Vec<StepTrace>) -> Result<(), TimingError> {
    if step.commit.is_some() && step.trap.is_some() {
        return Err(TimingError::MalformedTrace {
            reason: "step has both commit and trap events",
        });
    }
    if step.commit.is_none() && step.trap.is_none() {
        return Err(TimingError::MalformedTrace {
            reason: "step has neither commit nor trap event",
        });
    }
    if let Some(commit) = &step.commit {
        if step.fetch.is_none() {
            return Err(TimingError::MalformedTrace {
                reason: "retired instruction has no fetch access",
            });
        }
        let effects = commit.effects;
        // Vector load/store instructions emit one data access per active vector element
        // (multiple Loads or multiple Stores for one committed instruction); scalar
        // instructions keep the exact single-access validation below.
        if matches!(commit.instruction.op, Op::Vector(_)) {
            if effects.has_memory() {
                if step.data.is_empty() {
                    return Err(TimingError::MalformedTrace {
                        reason: "vector memory instruction has no access event",
                    });
                }
                if effects.mem_read && !effects.mem_write {
                    if step
                        .data
                        .iter()
                        .any(|access| access.kind != AccessKind::Load)
                    {
                        return Err(TimingError::MalformedTrace {
                            reason: "vector load instruction must have only Load access events",
                        });
                    }
                } else if effects.mem_write && !effects.mem_read {
                    if step
                        .data
                        .iter()
                        .any(|access| access.kind != AccessKind::Store)
                    {
                        return Err(TimingError::MalformedTrace {
                            reason: "vector store instruction must have only Store access events",
                        });
                    }
                } else {
                    return Err(TimingError::MalformedTrace {
                        reason: "vector read-modify-write instruction is unsupported",
                    });
                }
            } else if !step.data.is_empty() {
                return Err(TimingError::MalformedTrace {
                    reason: "non-memory instruction has an access event",
                });
            }
            closed.push(step);
            return Ok(());
        }
        // SC may fail without touching memory, so it is the one write-only op that may have
        // zero data access events; a successful SC has exactly one Store.
        let conditional_sc = matches!(commit.instruction.op, Op::ScW | Op::ScD);
        if effects.has_memory() {
            if step.data.is_empty() {
                if !conditional_sc {
                    return Err(TimingError::MalformedTrace {
                        reason: "memory instruction has no access event",
                    });
                }
            } else if effects.mem_read && !effects.mem_write {
                if step.data.len() != 1 || step.data[0].kind != AccessKind::Load {
                    return Err(TimingError::MalformedTrace {
                        reason: "load instruction must have exactly one Load access event",
                    });
                }
            } else if effects.mem_write && !effects.mem_read {
                if step.data.len() != 1 || step.data[0].kind != AccessKind::Store {
                    return Err(TimingError::MalformedTrace {
                        reason: "store instruction must have exactly one Store access event",
                    });
                }
            } else if step.data.len() != 2
                || step.data[0].kind != AccessKind::Load
                || step.data[1].kind != AccessKind::Store
            {
                // RMW (AMO): the simulator emits the old-value Load then the Store of the new value.
                return Err(TimingError::MalformedTrace {
                    reason: "AMO must have one Load then one Store access event",
                });
            }
        } else if !step.data.is_empty() {
            return Err(TimingError::MalformedTrace {
                reason: "non-memory instruction has an access event",
            });
        }
    } else if step.trap.is_some() && !step.data.is_empty() {
        return Err(TimingError::MalformedTrace {
            reason: "trap step has a data access event",
        });
    }
    closed.push(step);
    Ok(())
}

fn build_steps(parsed: Vec<StepTrace>) -> Result<Vec<SimStep>, TimingError> {
    let mut steps = Vec::with_capacity(parsed.len());
    for step in parsed {
        if let Some(commit) = step.commit {
            let len = u64::from(commit.instruction.raw.len);
            if len == 0 {
                return Err(TimingError::MalformedTrace {
                    reason: "retired instruction has zero length",
                });
            }
            steps.push(SimStep {
                seq: step.seq,
                pc: commit.pc,
                kind: StepKind::Retired,
                effects: commit.effects,
                op_class: queue::classify(&commit.instruction, &commit.effects),
                next_pc: commit.next_pc,
                fallthrough_pc: commit.pc.wrapping_add(len),
                fetch: step.fetch,
                data: step.data,
            });
        } else if let Some(trap) = step.trap {
            // A trap from a compressed instruction returns to pc+2; the fetch event width is
            // the instruction length (2 or 4), defaulting to 4 when no fetch was recorded.
            let trap_len = step
                .fetch
                .as_ref()
                .map_or(4, |fetch| u64::from(fetch.width.max(2)));
            steps.push(SimStep {
                seq: step.seq,
                pc: trap.pc,
                kind: StepKind::Trap,
                effects: Effects::default(),
                op_class: OpClass::System,
                next_pc: trap.next_pc,
                fallthrough_pc: trap.pc.wrapping_add(trap_len),
                fetch: step.fetch,
                data: step.data,
            });
        } else {
            return Err(TimingError::MalformedTrace {
                reason: "step has neither commit nor trap event",
            });
        }
    }
    Ok(steps)
}

/// One posted store waiting in the single-hart store buffer. `remaining` is `None` until the
/// FIFO head starts its background drain; then it counts down the service latency.
struct StoreBufferEntry {
    addr: u64,
    width: u32,
    remaining: Option<u32>,
}

fn step_has_data(step: &SimStep) -> bool {
    !step.data.is_empty()
}

/// A cacheable, non-device plain store (one Store access, no read) eligible for posting.
fn postable_store(step: &SimStep) -> bool {
    step.kind == StepKind::Retired
        && step.data.len() == 1
        && step.data[0].kind == AccessKind::Store
        && step.data[0].attrs.cacheable
        && !step.data[0].attrs.device
}

/// A cacheable, non-device plain load eligible for store-buffer forwarding.
fn plain_load(step: &SimStep) -> bool {
    step.kind == StepKind::Retired
        && step.data.len() == 1
        && step.data[0].kind == AccessKind::Load
        && step.data[0].attrs.cacheable
        && !step.data[0].attrs.device
}

/// True when a buffered store's byte range covers the load address (youngest wins).
fn forward_match(buffer: &VecDeque<StoreBufferEntry>, load: &AccessEvent) -> bool {
    buffer.iter().rev().any(|entry| {
        let end = entry.addr.saturating_add(u64::from(entry.width));
        load.addr >= entry.addr && load.addr < end
    })
}

/// Advance the FIFO store buffer by one cycle: the head performs its cache access, then the
/// service latency counts down and the entry leaves the buffer when it reaches zero.
fn drain_store_buffer(
    buffer: &mut VecDeque<StoreBufferEntry>,
    memory: &mut MemorySystem,
    cycle: u64,
    stats: &mut HazardReport,
) {
    let Some(head) = buffer.front_mut() else {
        return;
    };
    if head.remaining.is_none() {
        let outcome = memory.access(AccessKind::Store, head.addr, cycle);
        head.remaining = Some(outcome.latency_cycles);
    }
    let remaining = head.remaining.unwrap_or(1);
    if remaining <= 1 {
        buffer.pop_front();
        stats.store_buffer_drained += 1;
    } else {
        head.remaining = Some(remaining - 1);
    }
}

pub(crate) fn fetch_latency(step: &SimStep, memory: &mut MemorySystem, cycle: u64) -> u32 {
    if let Some(fetch) = &step.fetch
        && fetch.kind == AccessKind::Fetch
        && fetch.attrs.cacheable
        && !fetch.attrs.device
    {
        return memory
            .access(AccessKind::Fetch, fetch.addr, cycle)
            .latency_cycles;
    }
    1
}

fn memory_stage_latency(step: &SimStep, memory: &mut MemorySystem, cycle: u64) -> u32 {
    if step.data.is_empty() {
        return 1;
    }
    let mut latency = 0u32;
    for access in &step.data {
        let access_latency = if access.attrs.cacheable && !access.attrs.device {
            memory
                .access(access.kind, access.addr, cycle)
                .latency_cycles
        } else {
            1
        };
        latency = latency.saturating_add(access_latency);
    }
    latency.max(1)
}

/// Shared max-access bound helper used by both local models (accounts for TLB walks and the
/// multi-hart contention factor so validation never trips on a reachable configuration).
pub(crate) fn max_access_latency(config: &TimingConfig, extra: u32) -> u64 {
    let memory = &config.memory;
    let mut max_latency = u64::from(memory.memory_latency_cycles);
    for cache in [
        Some(&memory.l1i),
        Some(&memory.l1d),
        memory.l2.as_ref(),
        memory.l3.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        max_latency = max_latency
            .saturating_add(u64::from(cache.hit_latency()))
            .saturating_add(u64::from(cache.response_latency));
        if cache.mshrs > 0 {
            max_latency = max_latency.saturating_mul(2);
        }
    }
    if let Some(tlb) = &config.tlb {
        max_latency = max_latency.saturating_add(u64::from(tlb.walk_latency_cycles));
    }
    if let Some(contention) = &config.contention {
        let factor = u64::from(contention.harts.div_ceil(contention.shared_ports).max(1));
        max_latency = max_latency.saturating_mul(factor);
    }
    max_latency.saturating_add(u64::from(extra))
}

fn cycle_bound(step_count: usize, config: &TimingConfig) -> u64 {
    let max_latency = max_access_latency(config, 0);
    // Generous safety bound: a few memory latencies and pipeline slots per instruction.
    (step_count as u64)
        .saturating_add(1)
        .saturating_mul(max_latency.saturating_mul(8).saturating_add(64))
        .saturating_add(64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CacheConfig, HazardConfig, MemoryHierarchyConfig};
    use ir::event::EventSink;
    use ir::event::{DomainTag, MemoryAttrs};
    use isa::{Imm, Instruction, Op, Privilege, RawInsn, Reg};

    fn reg(index: u8) -> Reg {
        Reg::new(index).unwrap()
    }

    fn ins(
        op: Op,
        rd: Option<Reg>,
        rs1: Option<Reg>,
        rs2: Option<Reg>,
        imm: Option<Imm>,
    ) -> Instruction {
        Instruction {
            raw: RawInsn::word(0),
            op,
            rd,
            rs1,
            rs2,
            rs3: None,
            imm,
            csr: None,
        }
    }

    fn addi(rd: u8, rs1: u8, imm: i64) -> Instruction {
        ins(
            Op::Addi,
            Some(reg(rd)),
            Some(reg(rs1)),
            None,
            Some(Imm::I(imm)),
        )
    }

    fn add(rd: u8, rs1: u8, rs2: u8) -> Instruction {
        ins(Op::Add, Some(reg(rd)), Some(reg(rs1)), Some(reg(rs2)), None)
    }

    fn load(rd: u8, rs1: u8) -> Instruction {
        ins(Op::Ld, Some(reg(rd)), Some(reg(rs1)), None, Some(Imm::I(0)))
    }

    fn store(rs1: u8, rs2: u8) -> Instruction {
        ins(
            Op::Sd,
            None,
            Some(reg(rs1)),
            Some(reg(rs2)),
            Some(Imm::S(0)),
        )
    }

    fn branch(taken: bool) -> Instruction {
        let imm = if taken { 8 } else { 4 };
        ins(Op::Beq, None, Some(reg(1)), Some(reg(2)), Some(Imm::B(imm)))
    }

    fn base_config(forwarding: bool, branch_resolution: BranchResolution) -> TimingConfig {
        TimingConfig {
            pipeline: PipelineConfig {
                forwarding,
                branch_resolution,
            },
            memory: MemoryHierarchyConfig {
                l1i: CacheConfig::new(64, 4, 64, 1),
                l1d: CacheConfig::new(64, 4, 64, 1),
                l2: None,
                l3: None,
                memory_latency_cycles: 1,
                memory_channels: 1,
                memory_bus_bytes: 8,
            },
            queue: None,
            hazards: None,
            tlb: None,
            contention: None,
        }
    }

    fn push_fetch(trace: &mut EventTrace, seq: u64, pc: u64) {
        trace.on_event(Event::Access(AccessEvent {
            seq,
            pc,
            kind: AccessKind::Fetch,
            addr: pc,
            width: 4,
            value: None,
            attrs: MemoryAttrs::ram(),
            domain: DomainTag::hart(Privilege::Machine),
        }));
    }

    fn push_data(
        trace: &mut EventTrace,
        seq: u64,
        pc: u64,
        access: (AccessKind, u64, MemoryAttrs),
    ) {
        let (kind, addr, attrs) = access;
        trace.on_event(Event::Access(AccessEvent {
            seq,
            pc,
            kind,
            addr,
            width: 8,
            value: if kind.is_write() { Some(0) } else { None },
            attrs,
            domain: DomainTag::hart(Privilege::Machine),
        }));
    }

    fn push_retired(
        trace: &mut EventTrace,
        seq: u64,
        pc: u64,
        instruction: Instruction,
        next_pc: u64,
        data: &[(AccessKind, u64, MemoryAttrs)],
    ) {
        push_fetch(trace, seq, pc);
        for access in data {
            push_data(trace, seq, pc, *access);
        }
        let effects = ir::effects(&instruction);
        trace.on_event(Event::Commit(CommitEvent {
            seq,
            pc,
            instruction,
            next_pc,
            effects,
            domain: DomainTag::hart(Privilege::Machine),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
    }

    fn push_trap(trace: &mut EventTrace, seq: u64, pc: u64, next_pc: u64) {
        push_fetch(trace, seq, pc);
        trace.on_event(Event::Trap(TrapEvent {
            seq,
            pc,
            cause: 11,
            tval: 0,
            epc: pc,
            next_pc,
            insn: None,
            domain: DomainTag::hart(Privilege::Machine),
        }));
    }

    #[test]
    fn base_pipeline_has_one_cpi_plus_fill_and_cold_miss() {
        let mut trace = EventTrace::new();
        for i in 0..8u64 {
            let pc = 0x8000_0000 + i * 4;
            push_retired(&mut trace, i, pc, addi(1, 0, 1), pc + 4, &[]);
        }
        let report = simulate(&trace, &base_config(true, BranchResolution::Ex)).unwrap();
        assert_eq!(report.instructions, 8);
        // 8 instructions + 4 fill/drain cycles + 1 extra cycle for the cold I-cache line.
        assert_eq!(report.cycles, 13);
        assert_eq!(report.stalls.load_use, 0);
        assert_eq!(report.stalls.operand_wait, 0);
        assert_eq!(report.stalls.memory_busy, 0);
        assert_eq!(report.stalls.redirect_blocked, 0);
        assert_eq!(report.stalls.fetch_latency_extra, 1);
        assert_eq!(report.cache.l1i.accesses, 8);
        assert_eq!(report.cache.l1i.misses, 1);
        assert_eq!(report.cache.l1d.accesses, 0);
        assert_eq!(report.commits.len(), 8);
        assert_eq!(report.commits[0].cycle, 6);
        assert_eq!(report.commits[7].cycle, 13);
        assert_eq!(report.ipc(), 8.0 / 13.0);
    }

    #[test]
    fn vector_memory_step_accepts_multiple_element_accesses_and_rejects_mixed_kinds() {
        use isa::{MemKind, VecWidth, VectorInsn};

        let vector_load = Op::Vector(VectorInsn::Mem {
            is_store: false,
            kind: MemKind::Unit,
            width: VecWidth::E32,
            nf: 1,
            vd: 1,
            rs1: 2,
            rs2: 0,
            vm: true,
        });
        let mut trace = EventTrace::new();
        push_retired(
            &mut trace,
            0,
            0x8000_0000,
            ins(vector_load, Some(reg(1)), Some(reg(2)), None, None),
            0x8000_0004,
            &[
                (AccessKind::Load, 0x8000_1000, MemoryAttrs::ram()),
                (AccessKind::Load, 0x8000_1004, MemoryAttrs::ram()),
                (AccessKind::Load, 0x8000_1008, MemoryAttrs::ram()),
                (AccessKind::Load, 0x8000_100c, MemoryAttrs::ram()),
            ],
        );
        let report = simulate(&trace, &base_config(true, BranchResolution::Ex)).unwrap();
        assert_eq!(report.instructions, 1);
        assert_eq!(report.cache.l1d.accesses, 4);
        assert_eq!(report.cache.l1d.misses, 1);

        let mut mixed = EventTrace::new();
        push_retired(
            &mut mixed,
            0,
            0x8000_0000,
            ins(vector_load, Some(reg(1)), Some(reg(2)), None, None),
            0x8000_0004,
            &[
                (AccessKind::Load, 0x8000_1000, MemoryAttrs::ram()),
                (AccessKind::Store, 0x8000_1004, MemoryAttrs::ram()),
            ],
        );
        assert_eq!(
            simulate(&mixed, &base_config(true, BranchResolution::Ex)),
            Err(TimingError::MalformedTrace {
                reason: "vector load instruction must have only Load access events"
            })
        );
    }

    #[test]
    fn load_use_at_distance_one_stalls_and_distance_two_does_not() {
        let near = {
            let mut trace = EventTrace::new();
            push_retired(
                &mut trace,
                0,
                0x8000_0000,
                load(1, 2),
                0x8000_0004,
                &[(AccessKind::Load, 0x2000, MemoryAttrs::ram())],
            );
            push_retired(&mut trace, 1, 0x8000_0004, add(3, 1, 4), 0x8000_0008, &[]);
            push_retired(&mut trace, 2, 0x8000_0008, addi(5, 0, 1), 0x8000_000c, &[]);
            trace
        };
        let far = {
            let mut trace = EventTrace::new();
            push_retired(
                &mut trace,
                0,
                0x8000_0000,
                load(1, 2),
                0x8000_0004,
                &[(AccessKind::Load, 0x2000, MemoryAttrs::ram())],
            );
            push_retired(&mut trace, 1, 0x8000_0004, addi(5, 0, 1), 0x8000_0008, &[]);
            push_retired(&mut trace, 2, 0x8000_0008, add(3, 1, 4), 0x8000_000c, &[]);
            trace
        };
        let config = base_config(true, BranchResolution::Ex);
        let near_report = simulate(&near, &config).unwrap();
        let far_report = simulate(&far, &config).unwrap();
        assert_eq!(near_report.instructions, 3);
        assert_eq!(far_report.instructions, 3);
        assert_eq!(near_report.stalls.load_use, 1);
        assert_eq!(far_report.stalls.load_use, 0);
        assert_eq!(near_report.cycles, far_report.cycles + 1);
    }

    #[test]
    fn amo_rd_consumer_stalls_like_a_load_and_distance_two_does_not() {
        let near = {
            let mut trace = EventTrace::new();
            push_retired(
                &mut trace,
                0,
                0x8000_0000,
                ins(Op::AmoAddD, Some(reg(1)), Some(reg(2)), Some(reg(3)), None),
                0x8000_0004,
                &[
                    (AccessKind::Load, 0x2000, MemoryAttrs::ram()),
                    (AccessKind::Store, 0x2000, MemoryAttrs::ram()),
                ],
            );
            push_retired(&mut trace, 1, 0x8000_0004, add(4, 1, 5), 0x8000_0008, &[]);
            push_retired(&mut trace, 2, 0x8000_0008, addi(6, 0, 1), 0x8000_000c, &[]);
            trace
        };
        let far = {
            let mut trace = EventTrace::new();
            push_retired(
                &mut trace,
                0,
                0x8000_0000,
                ins(Op::AmoAddD, Some(reg(1)), Some(reg(2)), Some(reg(3)), None),
                0x8000_0004,
                &[
                    (AccessKind::Load, 0x2000, MemoryAttrs::ram()),
                    (AccessKind::Store, 0x2000, MemoryAttrs::ram()),
                ],
            );
            push_retired(&mut trace, 1, 0x8000_0004, addi(6, 0, 1), 0x8000_0008, &[]);
            push_retired(&mut trace, 2, 0x8000_0008, add(4, 1, 5), 0x8000_000c, &[]);
            trace
        };
        let config = base_config(true, BranchResolution::Ex);
        let near_report = simulate(&near, &config).unwrap();
        let far_report = simulate(&far, &config).unwrap();
        assert_eq!(near_report.stalls.load_use, 1);
        assert_eq!(far_report.stalls.load_use, 0);
        assert_eq!(near_report.cycles, far_report.cycles + 1);
    }

    #[test]
    fn forwarding_removes_alu_dependency_stalls_and_disabling_it_adds_them() {
        let dependent = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, addi(1, 0, 1), 0x8000_0004, &[]);
            push_retired(&mut trace, 1, 0x8000_0004, addi(2, 1, 1), 0x8000_0008, &[]);
            trace
        };
        let independent = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, addi(1, 0, 1), 0x8000_0004, &[]);
            push_retired(&mut trace, 1, 0x8000_0004, addi(2, 0, 1), 0x8000_0008, &[]);
            trace
        };
        let fwd = simulate(&dependent, &base_config(true, BranchResolution::Ex)).unwrap();
        let fwd_indep = simulate(&independent, &base_config(true, BranchResolution::Ex)).unwrap();
        assert_eq!(fwd.cycles, fwd_indep.cycles);
        assert_eq!(fwd.stalls.operand_wait, 0);

        let no_fwd = simulate(&dependent, &base_config(false, BranchResolution::Ex)).unwrap();
        let no_fwd_indep =
            simulate(&independent, &base_config(false, BranchResolution::Ex)).unwrap();
        assert_eq!(no_fwd.stalls.operand_wait, 2);
        assert_eq!(no_fwd.cycles, no_fwd_indep.cycles + 2);
    }

    #[test]
    fn branch_resolution_stage_sets_the_redirect_penalty() {
        let taken = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, branch(true), 0x8000_0008, &[]);
            push_retired(&mut trace, 1, 0x8000_0008, addi(1, 0, 1), 0x8000_000c, &[]);
            trace
        };
        let ex = simulate(&taken, &base_config(true, BranchResolution::Ex)).unwrap();
        let id = simulate(&taken, &base_config(true, BranchResolution::Id)).unwrap();
        assert_eq!(ex.cycles, id.cycles + 1);
        assert_eq!(ex.stalls.redirect_blocked, 2);
        assert_eq!(id.stalls.redirect_blocked, 1);
        assert_eq!(ex.instructions, 2);

        let not_taken = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, branch(false), 0x8000_0004, &[]);
            push_retired(&mut trace, 1, 0x8000_0004, addi(1, 0, 1), 0x8000_0008, &[]);
            trace
        };
        let ex_nt = simulate(&not_taken, &base_config(true, BranchResolution::Ex)).unwrap();
        let id_nt = simulate(&not_taken, &base_config(true, BranchResolution::Id)).unwrap();
        assert_eq!(ex_nt.cycles, id_nt.cycles);
        assert_eq!(ex_nt.stalls.redirect_blocked, 0);

        // A jump whose target is its own fallthrough does not flush fetch either.
        let mut fallthrough_jump = EventTrace::new();
        push_retired(
            &mut fallthrough_jump,
            0,
            0x8000_0000,
            ins(Op::Jal, Some(reg(1)), None, None, Some(Imm::J(4))),
            0x8000_0004,
            &[],
        );
        push_retired(
            &mut fallthrough_jump,
            1,
            0x8000_0004,
            addi(1, 0, 1),
            0x8000_0008,
            &[],
        );
        let jump = simulate(&fallthrough_jump, &base_config(true, BranchResolution::Ex)).unwrap();
        assert_eq!(jump.stalls.redirect_blocked, 0);
        assert_eq!(
            jump.cycles, 7,
            "2 instructions + 4 fill/drain + 1 cold line"
        );
    }

    #[test]
    fn cache_stats_include_fetches_and_data_loads() {
        let mut config = base_config(true, BranchResolution::Ex);
        config.memory.l1d = CacheConfig::new(2, 1, 64, 1);
        config.memory.memory_latency_cycles = 5;
        let mut trace = EventTrace::new();
        let addresses = [0x1000u64, 0x1040, 0x1080, 0x1000];
        for (i, addr) in addresses.into_iter().enumerate() {
            let pc = 0x8000_0000 + (i as u64) * 4;
            push_retired(
                &mut trace,
                i as u64,
                pc,
                load(1, 2),
                pc + 4,
                &[(AccessKind::Load, addr, MemoryAttrs::ram())],
            );
        }
        let report = simulate(&trace, &config).unwrap();
        assert_eq!(report.cache.l1d.accesses, 4);
        assert_eq!(report.cache.l1d.misses, 4);
        assert_eq!(report.cache.l1d.hits, 0);
        assert_eq!(report.cache.l1d.evictions, 2);
        assert_eq!(report.cache.l1i.accesses, 4);
        assert_eq!(report.cache.l1i.misses, 1);
        assert_eq!(report.cache.l1i.hits, 3);
        assert_eq!(report.cache.total_accesses, 8);
    }

    #[test]
    fn device_store_bypasses_the_data_cache() {
        let mut trace = EventTrace::new();
        push_retired(
            &mut trace,
            0,
            0x8000_0000,
            store(6, 7),
            0x8000_0004,
            &[(AccessKind::Store, 0x0010_0000, MemoryAttrs::device())],
        );
        let config = base_config(true, BranchResolution::Ex);
        let report = simulate(&trace, &config).unwrap();
        assert_eq!(report.cache.l1d.accesses, 0);
        assert_eq!(report.cache.total_accesses, 1, "only the instruction fetch");
        assert_eq!(report.cache.total_latency_cycles, 2, "cold fetch line only");
        assert_eq!(report.instructions, 1);
    }

    #[test]
    fn trap_is_modeled_as_an_ex_resolved_redirect_without_a_commit() {
        let mut trace = EventTrace::new();
        push_trap(&mut trace, 0, 0x8000_0000, 0x8000_0100);
        push_retired(&mut trace, 1, 0x8000_0100, addi(1, 0, 1), 0x8000_0104, &[]);
        let config = base_config(true, BranchResolution::Id);
        let report = simulate(&trace, &config).unwrap();
        assert_eq!(report.traps, 1);
        assert_eq!(report.instructions, 1);
        assert_eq!(report.commits.len(), 1);
        assert_eq!(report.commits[0].pc, 0x8000_0100);
        assert_eq!(report.stalls.redirect_blocked, 2, "traps resolve in EX");
    }

    #[test]
    fn malformed_traces_are_rejected() {
        let config = base_config(true, BranchResolution::Ex);
        let empty = EventTrace::new();
        let report = simulate(&empty, &config).unwrap();
        assert_eq!(report.cycles, 0);
        assert_eq!(report.instructions, 0);
        assert!(report.commits.is_empty());

        // A memory instruction without its access event.
        let mut missing_access = EventTrace::new();
        push_fetch(&mut missing_access, 0, 0x8000_0000);
        let instruction = load(1, 2);
        let effects = ir::effects(&instruction);
        missing_access.on_event(Event::Commit(CommitEvent {
            seq: 0,
            pc: 0x8000_0000,
            instruction,
            next_pc: 0x8000_0004,
            effects,
            domain: DomainTag::hart(Privilege::Machine),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
        assert_eq!(
            simulate(&missing_access, &config),
            Err(TimingError::MalformedTrace {
                reason: "memory instruction has no access event"
            })
        );

        // A step with only an access event and no commit/trap.
        let mut dangling = EventTrace::new();
        push_fetch(&mut dangling, 0, 0x8000_0000);
        assert_eq!(
            simulate(&dangling, &config),
            Err(TimingError::MalformedTrace {
                reason: "step has neither commit nor trap event"
            })
        );

        // An access event after the commit/trap closes the step.
        let mut late_access = EventTrace::new();
        push_retired(
            &mut late_access,
            0,
            0x8000_0000,
            addi(1, 0, 1),
            0x8000_0004,
            &[],
        );
        push_fetch(&mut late_access, 0, 0x8000_0000);
        assert_eq!(
            simulate(&late_access, &config),
            Err(TimingError::MalformedTrace {
                reason: "access event after commit/trap in a step"
            })
        );

        // Out-of-order sequence numbers.
        let mut out_of_order = EventTrace::new();
        push_retired(
            &mut out_of_order,
            1,
            0x8000_0000,
            addi(1, 0, 1),
            0x8000_0004,
            &[],
        );
        push_retired(
            &mut out_of_order,
            0,
            0x8000_0004,
            addi(1, 0, 1),
            0x8000_0008,
            &[],
        );
        assert_eq!(
            simulate(&out_of_order, &config),
            Err(TimingError::MalformedTrace {
                reason: "event sequence numbers must be non-decreasing"
            })
        );

        // Retired commits need their fetch access; non-memory instructions need no data
        // access; load/store kinds must match; trap steps do not carry data accesses.
        let mut no_fetch = EventTrace::new();
        let instruction = addi(1, 0, 1);
        let effects = ir::effects(&instruction);
        no_fetch.on_event(Event::Commit(CommitEvent {
            seq: 0,
            pc: 0x8000_0000,
            instruction,
            next_pc: 0x8000_0004,
            effects,
            domain: DomainTag::hart(Privilege::Machine),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
        assert_eq!(
            simulate(&no_fetch, &config),
            Err(TimingError::MalformedTrace {
                reason: "retired instruction has no fetch access"
            })
        );

        let mut extra_data = EventTrace::new();
        push_fetch(&mut extra_data, 0, 0x8000_0000);
        push_data(
            &mut extra_data,
            0,
            0x8000_0000,
            (AccessKind::Load, 0x2000, MemoryAttrs::ram()),
        );
        let instruction = addi(1, 0, 1);
        let effects = ir::effects(&instruction);
        extra_data.on_event(Event::Commit(CommitEvent {
            seq: 0,
            pc: 0x8000_0000,
            instruction,
            next_pc: 0x8000_0004,
            effects,
            domain: DomainTag::hart(Privilege::Machine),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
        assert_eq!(
            simulate(&extra_data, &config),
            Err(TimingError::MalformedTrace {
                reason: "non-memory instruction has an access event"
            })
        );

        let mut wrong_kind = EventTrace::new();
        push_fetch(&mut wrong_kind, 0, 0x8000_0000);
        push_data(
            &mut wrong_kind,
            0,
            0x8000_0000,
            (AccessKind::Store, 0x2000, MemoryAttrs::ram()),
        );
        let instruction = load(1, 2);
        let effects = ir::effects(&instruction);
        wrong_kind.on_event(Event::Commit(CommitEvent {
            seq: 0,
            pc: 0x8000_0000,
            instruction,
            next_pc: 0x8000_0004,
            effects,
            domain: DomainTag::hart(Privilege::Machine),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
        assert_eq!(
            simulate(&wrong_kind, &config),
            Err(TimingError::MalformedTrace {
                reason: "load instruction must have exactly one Load access event"
            })
        );

        let mut trap_data = EventTrace::new();
        push_fetch(&mut trap_data, 0, 0x8000_0000);
        push_data(
            &mut trap_data,
            0,
            0x8000_0000,
            (AccessKind::Load, 0x2000, MemoryAttrs::ram()),
        );
        trap_data.on_event(Event::Trap(TrapEvent {
            seq: 0,
            pc: 0x8000_0000,
            cause: 2,
            tval: 0,
            epc: 0x8000_0000,
            next_pc: 0,
            insn: None,
            domain: DomainTag::hart(Privilege::Machine),
        }));
        assert_eq!(
            simulate(&trap_data, &config),
            Err(TimingError::MalformedTrace {
                reason: "trap step has a data access event"
            })
        );

        let mut double_commit = EventTrace::new();
        push_retired(
            &mut double_commit,
            0,
            0x8000_0000,
            addi(1, 0, 1),
            0x8000_0004,
            &[],
        );
        let instruction = addi(1, 0, 1);
        let effects = ir::effects(&instruction);
        double_commit.on_event(Event::Commit(CommitEvent {
            seq: 0,
            pc: 0x8000_0000,
            instruction: instruction.clone(),
            next_pc: 0x8000_0004,
            effects,
            domain: DomainTag::hart(Privilege::Machine),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
        assert_eq!(
            simulate(&double_commit, &config),
            Err(TimingError::MalformedTrace {
                reason: "step has more than one commit/trap event"
            })
        );

        let mut commit_trap = EventTrace::new();
        push_retired(
            &mut commit_trap,
            0,
            0x8000_0000,
            addi(1, 0, 1),
            0x8000_0004,
            &[],
        );
        commit_trap.on_event(Event::Trap(TrapEvent {
            seq: 0,
            pc: 0x8000_0000,
            cause: 2,
            tval: 0,
            epc: 0x8000_0000,
            next_pc: 0,
            insn: None,
            domain: DomainTag::hart(Privilege::Machine),
        }));
        assert_eq!(
            simulate(&commit_trap, &config),
            Err(TimingError::MalformedTrace {
                reason: "step has more than one commit/trap event"
            })
        );

        let mut zero_length = EventTrace::new();
        push_fetch(&mut zero_length, 0, 0x8000_0000);
        let mut instruction = addi(1, 0, 1);
        instruction.raw = RawInsn { bits: 0, len: 0 };
        let effects = ir::effects(&instruction);
        zero_length.on_event(Event::Commit(CommitEvent {
            seq: 0,
            pc: 0x8000_0000,
            instruction,
            next_pc: 0x8000_0004,
            effects,
            domain: DomainTag::hart(Privilege::Machine),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
        assert_eq!(
            simulate(&zero_length, &config),
            Err(TimingError::MalformedTrace {
                reason: "retired instruction has zero length"
            })
        );

        // Invalid configs fail before simulation; PipelineModel validates on construction.
        let mut invalid_config = config.clone();
        invalid_config.memory.memory_latency_cycles = 0;
        assert!(matches!(
            simulate(&EventTrace::new(), &invalid_config),
            Err(TimingError::InvalidConfig {
                field: "memory_latency_cycles",
                ..
            })
        ));
        assert!(matches!(
            PipelineModel::new(invalid_config),
            Err(TimingError::InvalidConfig {
                field: "memory_latency_cycles",
                ..
            })
        ));
    }

    #[test]
    fn accelerator_domain_events_are_ignored_by_cpu_timing() {
        let mut hart_only = EventTrace::new();
        push_retired(
            &mut hart_only,
            0,
            0x8000_0000,
            addi(1, 0, 1),
            0x8000_0004,
            &[],
        );
        push_retired(
            &mut hart_only,
            1,
            0x8000_0004,
            addi(1, 0, 1),
            0x8000_0008,
            &[],
        );
        let config = base_config(true, BranchResolution::Ex);
        let expected = simulate(&hart_only, &config).unwrap();

        let mut mixed = EventTrace::new();
        mixed.on_event(Event::Access(AccessEvent {
            seq: 0,
            pc: 0,
            kind: AccessKind::Load,
            addr: 0x8000_1000,
            width: 4,
            value: Some(7),
            attrs: ir::event::MemoryAttrs::ram(),
            domain: ir::event::DomainTag::accelerator(0),
        }));
        for event in hart_only.events() {
            mixed.on_event(event.clone());
        }
        mixed.on_event(Event::Access(AccessEvent {
            seq: 1,
            pc: 1,
            kind: AccessKind::Store,
            addr: 0x8000_2000,
            width: 4,
            value: None,
            attrs: ir::event::MemoryAttrs::ram(),
            domain: ir::event::DomainTag::accelerator(0),
        }));
        assert_eq!(simulate(&mixed, &config).unwrap(), expected);
    }

    #[test]
    fn simulation_is_deterministic_and_reusable() {
        let mut trace = EventTrace::new();
        for i in 0..4u64 {
            let pc = 0x8000_0000 + i * 4;
            push_retired(&mut trace, i, pc, addi(1, 0, 1), pc + 4, &[]);
        }
        let config = base_config(true, BranchResolution::Ex);
        let first = simulate(&trace, &config).unwrap();
        let second = simulate(&trace, &config).unwrap();
        let model = PipelineModel::new(config).unwrap();
        let third = model.run(&trace).unwrap();
        assert_eq!(first, second);
        assert_eq!(first, third);
    }

    #[test]
    fn sret_return_and_sfence_are_sequential_pipeline_steps() {
        let mut trace = EventTrace::new();
        push_retired(
            &mut trace,
            0,
            0x8000_0000,
            ins(Op::Sret, None, None, None, None),
            0x8000_1000,
            &[],
        );
        push_retired(&mut trace, 1, 0x8000_1000, addi(1, 0, 1), 0x8000_1004, &[]);
        push_retired(
            &mut trace,
            2,
            0x8000_1004,
            ins(Op::SfenceVma, None, Some(reg(1)), Some(reg(2)), None),
            0x8000_1008,
            &[],
        );
        let report = simulate(&trace, &base_config(true, BranchResolution::Ex)).unwrap();
        assert_eq!(report.instructions, 3);
        assert_eq!(report.traps, 0);
        assert_eq!(report.commits.len(), 3);
        // sret is a return: it does not fall through to 0x8000_0004, but re-converges on
        // the supplied next_pc 0x8000_1000. sfence.vma is sequential (no redirect).
        assert!(report.commits[0].cycle < report.commits[1].cycle);
        assert!(report.commits[1].cycle < report.commits[2].cycle);
        assert_eq!(report.commits[2].pc, 0x8000_1004);
    }

    fn store_load_trace() -> EventTrace {
        let mut trace = EventTrace::new();
        push_retired(
            &mut trace,
            0,
            0x8000_0000,
            store(1, 2),
            0x8000_0004,
            &[(AccessKind::Store, 0x2000, MemoryAttrs::ram())],
        );
        push_retired(
            &mut trace,
            1,
            0x8000_0004,
            load(3, 4),
            0x8000_0008,
            &[(AccessKind::Load, 0x2000, MemoryAttrs::ram())],
        );
        trace
    }

    #[test]
    fn store_buffer_and_forwarding_change_cycles_and_report_hazards() {
        use crate::config::{ContentionConfig, TlbConfig};
        let trace = store_load_trace();
        let mut base = base_config(true, BranchResolution::Ex);
        // A two-cycle L1 hit latency makes a forwarded load visibly faster than a hit.
        base.memory.l1d = CacheConfig::new(64, 4, 64, 2);
        let plain = simulate(&trace, &base).unwrap();
        assert!(plain.hazards.is_none());
        assert!(plain.tlb.is_none());
        assert!(plain.contention.is_none());

        let mut buffered_config = base.clone();
        buffered_config.hazards = Some(HazardConfig {
            store_buffer_entries: 4,
            store_forwarding: false,
            memory_ports: 0,
        });
        let buffered = simulate(&trace, &buffered_config).unwrap();
        let buffered_hazards = buffered.hazards.unwrap();
        assert_eq!(buffered_hazards.store_forwarded, 0);
        assert_eq!(buffered_hazards.store_buffer_drained, 1);
        assert_eq!(buffered.cache.l1d.accesses, 2, "store drains, load probes");
        assert_eq!(buffered.cache.l1d.hits, 1);
        assert!(buffered.cycles <= plain.cycles);

        let mut forwarded_config = buffered_config.clone();
        forwarded_config.hazards = Some(HazardConfig {
            store_buffer_entries: 4,
            store_forwarding: true,
            memory_ports: 0,
        });
        let forwarded = simulate(&trace, &forwarded_config).unwrap();
        let forwarded_hazards = forwarded.hazards.unwrap();
        assert_eq!(forwarded_hazards.store_forwarded, 1);
        assert_eq!(forwarded_hazards.store_buffer_drained, 1);
        // The forwarded load never probes the cache; only the drained store touches L1D.
        assert_eq!(forwarded.cache.l1d.accesses, 1);
        assert_eq!(forwarded.cache.l1d.misses, 1);
        assert!(
            forwarded.cycles < buffered.cycles,
            "forwarding skips the load probe: forwarded={} buffered={}",
            forwarded.cycles,
            buffered.cycles
        );
        assert!(forwarded.cycles < plain.cycles);

        // A one-entry buffer backpressures a burst of stores to distinct lines.
        let mut burst = EventTrace::new();
        for (index, addr) in [0x2000u64, 0x3000, 0x4000].into_iter().enumerate() {
            let pc = 0x8000_0000 + index as u64 * 4;
            push_retired(
                &mut burst,
                index as u64,
                pc,
                store(1, 2),
                pc + 4,
                &[(AccessKind::Store, addr, MemoryAttrs::ram())],
            );
        }
        let mut slow_memory = base.clone();
        slow_memory.memory.memory_latency_cycles = 5;
        let mut tight = slow_memory.clone();
        tight.hazards = Some(HazardConfig {
            store_buffer_entries: 1,
            store_forwarding: false,
            memory_ports: 0,
        });
        let tight_report = simulate(&burst, &tight).unwrap();
        assert!(tight_report.hazards.unwrap().store_buffer_full > 0);
        assert_eq!(tight_report.hazards.unwrap().store_buffer_drained, 3);

        // TLB: two pages (fetch and data) miss once each and charge the walk latency.
        let mut tlb_config = base.clone();
        tlb_config.tlb = Some(TlbConfig::new(4, 4096, 10));
        let with_tlb = simulate(&trace, &tlb_config).unwrap();
        assert_eq!(with_tlb.cycles, plain.cycles + 20);
        let tlb_report = with_tlb.tlb.unwrap();
        assert_eq!(tlb_report.misses, 2);
        assert_eq!(tlb_report.walks, 2);
        assert_eq!(tlb_report.walk_cycles, 20);

        // Multi-hart contention: fetch and data cold L1 misses each pay the shared latency.
        let mut contended_config = base.clone();
        contended_config.memory.memory_latency_cycles = 5;
        contended_config.contention = Some(ContentionConfig::new(2, 1));
        let one = simulate(&trace, &contended_config).unwrap();
        contended_config.contention = None;
        let solo = simulate(&trace, &contended_config).unwrap();
        let contention = one.contention.unwrap();
        assert_eq!(contention.harts, 2);
        assert_eq!(contention.shared_ports, 1);
        assert_eq!(contention.shared_accesses, 2);
        // Fetch cold miss 1 + 5 = 6; data cold miss 2 + 5 = 7; both pay the shared latency.
        assert_eq!(contention.contention_cycles, 13);
        assert_eq!(one.cycles, solo.cycles + 13);
    }

    #[test]
    fn single_memory_port_blocks_fetch_starts_on_data_lookup_cycles() {
        let mut trace = EventTrace::new();
        for index in 0..12u64 {
            let pc = 0x8000_0000 + index * 4;
            push_retired(
                &mut trace,
                index,
                pc,
                load(1, 2),
                pc + 4,
                &[(AccessKind::Load, 0x2000, MemoryAttrs::ram())],
            );
        }
        let base = base_config(true, BranchResolution::Ex);
        let plain = simulate(&trace, &base).unwrap();
        let mut port_config = base.clone();
        port_config.hazards = Some(HazardConfig {
            store_buffer_entries: 0,
            store_forwarding: false,
            memory_ports: 1,
        });
        let ported = simulate(&trace, &port_config).unwrap();
        let hazards = ported.hazards.unwrap();
        assert!(hazards.structural_hazard > 0);
        assert!(
            ported.cycles > plain.cycles,
            "single port adds fetch bubbles"
        );
        // Two or more ports never conflict in the single-issue pipeline.
        let mut wide = port_config;
        wide.hazards = Some(HazardConfig {
            store_buffer_entries: 0,
            store_forwarding: false,
            memory_ports: 2,
        });
        let wide_report = simulate(&trace, &wide).unwrap();
        assert_eq!(wide_report.hazards.unwrap().structural_hazard, 0);
        assert_eq!(wide_report.cycles, plain.cycles);
    }
}
