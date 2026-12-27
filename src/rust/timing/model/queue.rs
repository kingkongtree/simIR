// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Decoupled command/uop queue and ROB local timing model (ADR 0026).
//!
//! This sub-model runs only when `TimingConfig::queue` is set and reports alongside the
//! in-order 5-stage pipeline report. It is a pure function of the typed trace and the typed
//! configuration: integer-only cycle arithmetic, no host clock, no threads, no randomness.
//!
//! Structures (all bounded by `QueueConfig`):
//! - command queue (CQ, commands), fed by a single-outstanding instruction fetch that
//!   charges the I-cache hierarchy latency;
//! - uop queue (UQ, uops): the sequencer expands the CQ head command into uops, at most
//!   `issue_width` uops per cycle;
//! - reservation stations (RS, uops): a uop carries its class latency plus, for the final
//!   uop of a command with data accesses, the cache-hierarchy access latency and the
//!   `memory_latency_hook`;
//! - reorder buffer (ROB, commands): one entry allocated when a command enters the CQ and
//!   released by in-order retirement, one command per cycle.
//!
//! Issue is in order: the oldest unissued RS uop issues when its class has per-cycle
//! throughput left and the issue width has room. With `scoreboard` on, a uop also waits
//! until every X/F register it reads has no unfinished older producer (the youngest older
//! writer's completion cycle has passed; same-cycle completion is visible). Vector
//! register operands are outside `RegSet` and therefore not scoreboarded.
//!
//! Control flow follows the executed trace: a redirecting control command holds fetch from
//! its fetch delivery until it retires, then blocks fetch for the pipeline's redirect
//! penalty (ID = 1, EX = 2 cycles); a trap step is taken only after the ROB drains, charges
//! its fetch latency, and blocks fetch for the EX trap penalty (2 cycles) plus the fetch
//! latency allowance.

use std::collections::VecDeque;

use ir::{Control, Effects, RegSet};
use isa::{Instruction, Op};

use crate::config::{BranchResolution, OpClass, QueueConfig, TimingConfig, TimingError};
use crate::memory::MemorySystem;
use crate::pipeline::{SimStep, StepKind, fetch_latency, max_access_latency};
use crate::report::{CommitTiming, QueueOccupancy, QueueReport, QueueStalls};

/// Classify an instruction into the decoupled model's operation classes. Classification is a
/// structural summary over typed effects and the typed opcode, not execution semantics.
pub(crate) fn classify(instruction: &Instruction, effects: &Effects) -> OpClass {
    if matches!(instruction.op, Op::Vector(_)) {
        return OpClass::Vector;
    }
    if instruction.is_atomic() {
        return OpClass::Atomic;
    }
    match effects.control {
        Control::Branch | Control::Jump | Control::IndirectJump | Control::Return => {
            return OpClass::Control;
        }
        Control::Trap | Control::Wait => return OpClass::System,
        Control::None => {}
    }
    if effects.mem_read || effects.mem_write {
        return match (effects.mem_read, effects.mem_write) {
            (true, false) => OpClass::Load,
            (false, true) => OpClass::Store,
            _ => OpClass::Atomic,
        };
    }
    if effects.csr_read.is_some() || effects.csr_write.is_some() {
        return OpClass::System;
    }
    if matches!(
        instruction.op,
        Op::Fence | Op::FenceI | Op::SfenceVma | Op::HfenceVvma | Op::HfenceGvma | Op::Wfi
    ) {
        return OpClass::System;
    }
    if is_mul_div(instruction.op) {
        return OpClass::MulDiv;
    }
    let fp_operand =
        effects.reg_reads.iter().any(|r| r.is_f()) || effects.reg_writes.iter().any(|r| r.is_f());
    if fp_operand {
        OpClass::Float
    } else {
        OpClass::Alu
    }
}

fn is_mul_div(op: Op) -> bool {
    matches!(
        op,
        Op::Mul
            | Op::Mulh
            | Op::Mulhsu
            | Op::Mulhu
            | Op::Div
            | Op::Divu
            | Op::Rem
            | Op::Remu
            | Op::Mulw
            | Op::Divw
            | Op::Divuw
            | Op::Remw
            | Op::Remuw
    )
}

/// An in-flight command (one committed trace step) tracked from CQ intake to ROB retire.
struct CommandState {
    step: usize,
    class: OpClass,
    uops_total: u32,
    uops_decoded: u32,
    uops_completed: u32,
    memory_latency: u32,
    redirect: bool,
}

/// One reservation-station slot. `remaining` counts cycles to completion once issued.
struct RsEntry {
    cmd: usize,
    index: u32,
    issued: bool,
    remaining: u32,
}

struct FetchState {
    step: usize,
    remaining: u32,
}

fn reg_bit(reg: isa::Reg) -> usize {
    match reg {
        isa::Reg::X(index) => index as usize,
        isa::Reg::F(index) => 32 + index as usize,
    }
}

/// Data-access latency hook for one command: sum of the memory-system latencies of its data
/// accesses (device/non-cacheable accesses cost one cycle), plus the configured
/// memory-latency hook; zero for a command without data accesses.
fn data_latency(step: &SimStep, memory: &mut MemorySystem, hook: u32, cycle: u64) -> u32 {
    if step.data.is_empty() {
        return 0;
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
    latency.saturating_add(hook).max(1)
}

fn uop_latency(commands: &[CommandState], queue: &QueueConfig, cmd: usize, index: u32) -> u32 {
    let state = &commands[cmd];
    let class_latency = queue.classes.get(state.class).latency;
    if index + 1 == state.uops_total {
        class_latency.saturating_add(state.memory_latency)
    } else {
        class_latency
    }
}

fn queue_cycle_bound(step_count: usize, config: &TimingConfig, queue: &QueueConfig) -> u64 {
    let max_access_latency =
        max_access_latency(config, queue.memory_latency_hook).saturating_add(1);
    let mut max_class_latency = 1u64;
    let mut max_uops = 1u64;
    for class in [
        OpClass::Alu,
        OpClass::MulDiv,
        OpClass::Load,
        OpClass::Store,
        OpClass::Atomic,
        OpClass::Control,
        OpClass::Float,
        OpClass::Vector,
        OpClass::System,
    ] {
        let table = queue.classes.get(class);
        max_class_latency = max_class_latency.max(u64::from(table.latency));
        max_uops = max_uops.max(u64::from(table.uops));
    }
    // Generous safety bound: every command may expand to the largest uop count and each uop
    // may wait out a full access latency, a class latency, and issue/throughput slots.
    let per_uop = max_access_latency
        .saturating_add(max_class_latency)
        .saturating_add(u64::from(queue.issue_width))
        .saturating_add(16);
    let per_step = max_uops.saturating_mul(per_uop).saturating_add(64);
    (step_count as u64)
        .saturating_add(1)
        .saturating_mul(per_step.saturating_mul(4).saturating_add(64))
        .saturating_add(64)
}

pub(crate) fn run(
    steps: &[SimStep],
    config: &TimingConfig,
    queue: &QueueConfig,
) -> Result<QueueReport, TimingError> {
    let mut memory = MemorySystem::new(
        &config.memory,
        config.tlb.as_ref(),
        config.contention.as_ref(),
    );
    let mut stalls = QueueStalls::default();
    let mut occupancy = QueueOccupancy::default();
    let mut commits: Vec<CommitTiming> = Vec::new();
    let mut traps = 0u64;
    let mut uop_count = 0u64;
    let control_penalty = match config.pipeline.branch_resolution {
        BranchResolution::Id => 1u64,
        BranchResolution::Ex => 2u64,
    };
    // Traps resolve in EX in the pipeline model, independent of branch resolution.
    let trap_penalty = 2u64;

    let mut commands: Vec<CommandState> = Vec::with_capacity(steps.len());
    let mut cq: VecDeque<usize> = VecDeque::new();
    let mut uq: VecDeque<(usize, u32)> = VecDeque::new();
    let mut rs: Vec<RsEntry> = Vec::new();
    let mut rob: VecDeque<usize> = VecDeque::new();
    let mut reg_ready_at = [0u64; 64];
    let mut fetch: Option<FetchState> = None;
    let mut next_step = 0usize;
    let mut control_pending: Option<usize> = None;
    let mut redirect_until = 0u64;
    let mut cycle = 0u64;
    let max_cycles = queue_cycle_bound(steps.len(), config, queue);

    while next_step < steps.len()
        || fetch.is_some()
        || !cq.is_empty()
        || !uq.is_empty()
        || !rs.is_empty()
        || !rob.is_empty()
    {
        cycle += 1;
        if cycle > max_cycles {
            return Err(TimingError::Simulation {
                reason: "decoupled queue model exceeded its cycle bound",
            });
        }

        // (a) Advance issued uops; those reaching zero remaining complete this cycle.
        if !rs.is_empty() {
            let mut still_active = Vec::with_capacity(rs.len());
            for mut entry in rs.drain(..) {
                if entry.issued {
                    if entry.remaining <= 1 {
                        commands[entry.cmd].uops_completed += 1;
                    } else {
                        entry.remaining -= 1;
                        still_active.push(entry);
                    }
                } else {
                    still_active.push(entry);
                }
            }
            rs = still_active;
        }

        // (b) In-order retirement: one completed ROB head per cycle.
        if let Some(&cmd_id) = rob.front()
            && commands[cmd_id].uops_completed == commands[cmd_id].uops_total
        {
            rob.pop_front();
            let state = &commands[cmd_id];
            uop_count += u64::from(state.uops_total);
            commits.push(CommitTiming {
                seq: steps[state.step].seq,
                pc: steps[state.step].pc,
                cycle,
            });
            if state.redirect && control_pending == Some(cmd_id) {
                control_pending = None;
                redirect_until = cycle.saturating_add(control_penalty);
            }
        }

        // (c) In-order issue from the reservation stations: oldest unissued uop first.
        let mut issued_this_cycle = 0u32;
        let mut class_issued = [0u32; OpClass::COUNT];
        let mut scoreboard_blocked = false;
        let mut throughput_blocked = false;
        let mut issue_busy = false;
        for entry in rs.iter_mut() {
            if entry.issued {
                continue;
            }
            let cmd_id = entry.cmd;
            let uop_index = entry.index;
            let class = commands[cmd_id].class;
            let effects = steps[commands[cmd_id].step].effects;
            if queue.scoreboard && !operands_ready(&effects.reg_reads, &reg_ready_at, cycle) {
                scoreboard_blocked = true;
                break;
            }
            let class_index = class.index();
            if class_issued[class_index] >= queue.classes.get(class).throughput {
                throughput_blocked = true;
                break;
            }
            if issued_this_cycle >= queue.issue_width {
                issue_busy = true;
                break;
            }
            let latency = uop_latency(&commands, queue, cmd_id, uop_index);
            entry.issued = true;
            entry.remaining = latency;
            issued_this_cycle += 1;
            class_issued[class_index] += 1;
            if queue.scoreboard {
                mark_writes_ready(&effects.reg_writes, &mut reg_ready_at, cycle, latency);
            }
        }
        if scoreboard_blocked {
            stalls.scoreboard_wait += 1;
        }
        if throughput_blocked {
            stalls.throughput_wait += 1;
        }
        if issue_busy {
            stalls.issue_busy += 1;
        }

        // (d) Dispatch uops from the uop queue into the reservation stations in order.
        while let Some(&(cmd_id, uop_index)) = uq.front() {
            if rs.len() >= queue.reservation_stations as usize {
                stalls.reservation_full += 1;
                break;
            }
            uq.pop_front();
            rs.push(RsEntry {
                cmd: cmd_id,
                index: uop_index,
                issued: false,
                remaining: 0,
            });
        }

        // (e) Expand the command-queue head into uops, bounded by the issue width per cycle.
        let mut decoded_this_cycle = 0u32;
        while decoded_this_cycle < queue.issue_width {
            let Some(&cmd_id) = cq.front() else {
                break;
            };
            if uq.len() >= queue.uop_queue as usize {
                stalls.uop_queue_full += 1;
                break;
            }
            if commands[cmd_id].uops_decoded == 0 {
                let step_index = commands[cmd_id].step;
                let latency = data_latency(
                    &steps[step_index],
                    &mut memory,
                    queue.memory_latency_hook,
                    cycle,
                );
                commands[cmd_id].memory_latency = latency;
                stalls.memory_busy += u64::from(latency.saturating_sub(1));
            }
            let uop_index = commands[cmd_id].uops_decoded;
            uq.push_back((cmd_id, uop_index));
            commands[cmd_id].uops_decoded += 1;
            decoded_this_cycle += 1;
            if commands[cmd_id].uops_decoded == commands[cmd_id].uops_total {
                cq.pop_front();
            }
        }

        // (f) Advance the in-flight fetch by one cycle and deliver into CQ/ROB when done.
        let mut delivered: Option<usize> = None;
        if let Some(state) = fetch.as_mut() {
            state.remaining = state.remaining.saturating_sub(1);
            if state.remaining == 0 {
                delivered = Some(state.step);
            }
        }
        if let Some(step_index) = delivered {
            fetch = None;
            let op_class = steps[step_index].op_class;
            let redirecting =
                steps[step_index].kind == StepKind::Retired && steps[step_index].redirect();
            let cmd_id = commands.len();
            commands.push(CommandState {
                step: step_index,
                class: op_class,
                uops_total: queue.classes.get(op_class).uops,
                uops_decoded: 0,
                uops_completed: 0,
                memory_latency: 0,
                redirect: redirecting,
            });
            cq.push_back(cmd_id);
            rob.push_back(cmd_id);
            if redirecting {
                control_pending = Some(cmd_id);
            }
        }

        // (g) Start a fetch when the front end is free and the bounded queues have room.
        if fetch.is_none() && next_step < steps.len() {
            let step = &steps[next_step];
            if step.kind == StepKind::Trap {
                if rob.is_empty() {
                    let latency = fetch_latency(step, &mut memory, cycle);
                    stalls.fetch_latency_extra += u64::from(latency.saturating_sub(1));
                    traps += 1;
                    redirect_until = cycle
                        .saturating_add(trap_penalty)
                        .saturating_add(u64::from(latency.saturating_sub(1)));
                    next_step += 1;
                } else {
                    stalls.redirect_blocked += 1;
                }
            } else if control_pending.is_some() || cycle < redirect_until {
                stalls.redirect_blocked += 1;
            } else if rob.len() >= queue.rob_depth as usize {
                stalls.rob_full += 1;
            } else if cq.len() >= queue.command_queue as usize {
                stalls.command_queue_full += 1;
            } else {
                let latency = fetch_latency(step, &mut memory, cycle);
                stalls.fetch_latency_extra += u64::from(latency.saturating_sub(1));
                fetch = Some(FetchState {
                    step: next_step,
                    remaining: latency,
                });
                next_step += 1;
            }
        }

        occupancy.command_queue_peak = occupancy.command_queue_peak.max(cq.len() as u32);
        occupancy.uop_queue_peak = occupancy.uop_queue_peak.max(uq.len() as u32);
        occupancy.reservation_peak = occupancy.reservation_peak.max(rs.len() as u32);
        occupancy.rob_peak = occupancy.rob_peak.max(rob.len() as u32);
    }

    let retired = commits.len() as u64;
    let expected = steps
        .iter()
        .filter(|step| step.kind == StepKind::Retired)
        .count() as u64;
    if retired != expected {
        return Err(TimingError::Simulation {
            reason: "decoupled queue model did not retire every committed instruction",
        });
    }
    Ok(QueueReport {
        cycles: cycle,
        commands: retired,
        uops: uop_count,
        traps,
        stalls,
        occupancy,
        cache: memory.report_cache(),
        cache_model: memory.report_cache_model(),
        tlb: memory.report_tlb(),
        contention: memory.report_contention(),
        commits,
    })
}

/// True when every register in `reads` was last written by a producer that completes no
/// later than `cycle` (same-cycle write-back is visible, matching the pipeline model).
fn operands_ready(reads: &RegSet, reg_ready_at: &[u64; 64], cycle: u64) -> bool {
    reads.iter().all(|reg| reg_ready_at[reg_bit(reg)] <= cycle)
}

/// Record the completion cycle of every register written by a uop that issues this cycle.
/// Issue is in order, so later writers always update after earlier ones (max wins).
fn mark_writes_ready(writes: &RegSet, reg_ready_at: &mut [u64; 64], cycle: u64, latency: u32) {
    let ready = cycle.saturating_add(u64::from(latency));
    for reg in writes.iter() {
        let slot = &mut reg_ready_at[reg_bit(reg)];
        if ready > *slot {
            *slot = ready;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        CacheConfig, MemoryHierarchyConfig, OpClass, OpClassConfig, OpClassesConfig, PipelineConfig,
    };
    use crate::pipeline::PipelineModel;
    use crate::simulate;
    use ir::event::{
        AccessEvent, AccessKind, CommitEvent, DomainTag, Event, EventSink, EventTrace, MemoryAttrs,
        TrapEvent,
    };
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

    fn mul(rd: u8, rs1: u8, rs2: u8) -> Instruction {
        ins(Op::Mul, Some(reg(rd)), Some(reg(rs1)), Some(reg(rs2)), None)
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

    fn base_config() -> TimingConfig {
        TimingConfig {
            pipeline: PipelineConfig {
                forwarding: true,
                branch_resolution: BranchResolution::Ex,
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
            queue: Some(QueueConfig::default()),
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

    fn simple_addi_trace(count: u64) -> EventTrace {
        let mut trace = EventTrace::new();
        for index in 0..count {
            let pc = 0x8000_0000 + index * 4;
            push_retired(&mut trace, index, pc, addi(1, 0, 1), pc + 4, &[]);
        }
        trace
    }

    #[test]
    fn default_config_keeps_pipeline_rows_and_has_no_queue_report() {
        let trace = simple_addi_trace(8);
        let default = TimingConfig::default();
        let plain = simulate(&trace, &default).unwrap();
        assert!(plain.queue.is_none());
        // The trace fixture uses a small cache config so the cold-line row is pinned.
        let small = TimingConfig {
            queue: None,
            ..base_config()
        };
        let pipeline_only = simulate(&trace, &small).unwrap();
        assert!(pipeline_only.queue.is_none());
        assert_eq!(pipeline_only.cycles, 13);
        let with_queue = simulate(&trace, &base_config()).unwrap();
        // The 5-stage report fields are byte-identical whether or not the queue model runs.
        assert_eq!(with_queue.cycles, pipeline_only.cycles);
        assert_eq!(with_queue.instructions, pipeline_only.instructions);
        assert_eq!(with_queue.traps, pipeline_only.traps);
        assert_eq!(with_queue.stalls, pipeline_only.stalls);
        assert_eq!(with_queue.cache, pipeline_only.cache);
        assert_eq!(with_queue.commits, pipeline_only.commits);
        let queue = with_queue.queue.expect("queue report present");
        assert_eq!(queue.commands, 8);
        assert_eq!(queue.uops, 8);
        assert_eq!(queue.commits.len(), 8);
    }

    #[test]
    fn two_independent_alu_commands_pin_hand_derived_cycles() {
        let mut trace = EventTrace::new();
        push_retired(&mut trace, 0, 0x8000_0000, addi(1, 0, 1), 0x8000_0004, &[]);
        push_retired(&mut trace, 1, 0x8000_0004, addi(2, 0, 1), 0x8000_0008, &[]);
        let mut config = base_config();
        config.queue = Some(QueueConfig {
            command_queue: 4,
            uop_queue: 4,
            reservation_stations: 4,
            rob_depth: 4,
            issue_width: 2,
            scoreboard: true,
            memory_latency_hook: 0,
            classes: OpClassesConfig::default(),
        });
        let report = simulate(&trace, &config).unwrap();
        let queue = report.queue.expect("queue report");
        // Hand-derived: cold fetch line 2 cycles (one extra cycle); the fetch delivers into
        // the CQ while the previous command decodes/dispatches, so the two ALU uops never
        // contend; in-order retire is one command per cycle.
        assert_eq!(queue.cycles, 8);
        assert_eq!(queue.commands, 2);
        assert_eq!(queue.uops, 2);
        assert_eq!(queue.traps, 0);
        assert_eq!(queue.commits.len(), 2);
        assert_eq!(queue.commits[0].cycle, 7);
        assert_eq!(queue.commits[1].cycle, 8);
        assert_eq!(queue.stalls.fetch_latency_extra, 1);
        assert_eq!(queue.stalls.throughput_wait, 0);
        assert_eq!(queue.stalls.scoreboard_wait, 0);
        assert_eq!(queue.stalls.memory_busy, 0);
        assert_eq!(queue.stalls.command_queue_full, 0);
        assert_eq!(queue.stalls.rob_full, 0);
        assert_eq!(queue.stalls.uop_queue_full, 0);
        assert_eq!(queue.stalls.reservation_full, 0);
        assert_eq!(queue.stalls.issue_busy, 0);
        assert_eq!(queue.stalls.redirect_blocked, 0);
        assert_eq!(queue.occupancy.command_queue_peak, 1);
        assert_eq!(queue.occupancy.uop_queue_peak, 1);
        assert_eq!(queue.occupancy.reservation_peak, 2);
        assert_eq!(queue.occupancy.rob_peak, 2);
    }

    #[test]
    fn class_throughput_and_issue_width_bound_the_issue_stage() {
        // A four-uop command burst with class throughput 1 reports the class throughput bound.
        let burst_trace = simple_addi_trace(2);
        let burst = {
            let classes = OpClassesConfig {
                alu: OpClassConfig::new(1, 1, 4),
                ..OpClassesConfig::default()
            };
            let config = base_config();
            let config = TimingConfig {
                queue: Some(QueueConfig {
                    issue_width: 2,
                    classes,
                    ..QueueConfig::default()
                }),
                ..config
            };
            simulate(&burst_trace, &config).unwrap().queue.unwrap()
        };
        assert_eq!(burst.uops, 8);
        assert!(burst.stalls.throughput_wait > 0);
        assert_eq!(burst.stalls.issue_busy, 0);

        // Two addi commands behind a scoreboard-blocked consumer become ready together; with
        // issue width 1 the second reports the width bound, with width 2 both issue at once.
        let backlog_trace = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, mul(1, 2, 3), 0x8000_0004, &[]);
            push_retired(&mut trace, 1, 0x8000_0004, addi(4, 1, 1), 0x8000_0008, &[]);
            push_retired(&mut trace, 2, 0x8000_0008, addi(5, 0, 1), 0x8000_000c, &[]);
            trace
        };
        let with_width = |issue_width: u32| {
            let classes = OpClassesConfig {
                alu: OpClassConfig::new(1, 2, 1),
                ..OpClassesConfig::default()
            };
            let config = TimingConfig {
                queue: Some(QueueConfig {
                    issue_width,
                    classes,
                    ..QueueConfig::default()
                }),
                ..base_config()
            };
            simulate(&backlog_trace, &config).unwrap().queue.unwrap()
        };
        let single = with_width(1);
        let dual = with_width(2);
        assert!(single.stalls.issue_busy > 0);
        assert_eq!(dual.stalls.issue_busy, 0);
        // In-order retirement of one command per cycle bounds both widths to the same total.
        assert_eq!(single.cycles, dual.cycles);
    }

    #[test]
    fn scoreboard_tracks_register_dependencies_and_can_be_disabled() {
        let dependent = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, mul(1, 2, 3), 0x8000_0004, &[]);
            push_retired(&mut trace, 1, 0x8000_0004, mul(4, 1, 3), 0x8000_0008, &[]);
            push_retired(&mut trace, 2, 0x8000_0008, mul(5, 4, 3), 0x8000_000c, &[]);
            trace
        };
        let independent = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, mul(1, 2, 3), 0x8000_0004, &[]);
            push_retired(&mut trace, 1, 0x8000_0004, mul(4, 5, 6), 0x8000_0008, &[]);
            push_retired(&mut trace, 2, 0x8000_0008, mul(7, 8, 9), 0x8000_000c, &[]);
            trace
        };
        let mut on = base_config();
        on.queue = Some(QueueConfig {
            issue_width: 1,
            ..QueueConfig::default()
        });
        let mut off = on.clone();
        off.queue = Some(QueueConfig {
            issue_width: 1,
            scoreboard: false,
            ..QueueConfig::default()
        });
        let dep_on = simulate(&dependent, &on).unwrap().queue.unwrap();
        let dep_off = simulate(&dependent, &off).unwrap().queue.unwrap();
        let indep_on = simulate(&independent, &on).unwrap().queue.unwrap();
        let indep_off = simulate(&independent, &off).unwrap().queue.unwrap();
        assert!(dep_on.stalls.scoreboard_wait > 0);
        assert_eq!(dep_off.stalls.scoreboard_wait, 0);
        assert_eq!(indep_on.stalls.scoreboard_wait, 0);
        assert!(
            dep_on.cycles > dep_off.cycles,
            "scoreboard serializes the chain"
        );
        assert_eq!(dep_off.cycles, indep_off.cycles);
        assert_eq!(indep_on.cycles, indep_off.cycles);
    }

    #[test]
    fn taken_branch_redirect_uses_the_pipeline_resolution_penalty() {
        let taken = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, branch(true), 0x8000_0008, &[]);
            push_retired(&mut trace, 1, 0x8000_0008, addi(1, 0, 1), 0x8000_000c, &[]);
            trace
        };
        let ex_config = base_config();
        let mut id_config = ex_config.clone();
        id_config.pipeline.branch_resolution = BranchResolution::Id;
        let ex = simulate(&taken, &ex_config).unwrap().queue.unwrap();
        let id = simulate(&taken, &id_config).unwrap().queue.unwrap();
        assert_eq!(ex.commands, 2);
        assert_eq!(ex.cycles, id.cycles + 1);
        assert_eq!(ex.stalls.redirect_blocked, id.stalls.redirect_blocked + 1);
        assert!(id.stalls.redirect_blocked >= 1);

        let not_taken = {
            let mut trace = EventTrace::new();
            push_retired(&mut trace, 0, 0x8000_0000, branch(false), 0x8000_0004, &[]);
            push_retired(&mut trace, 1, 0x8000_0004, addi(1, 0, 1), 0x8000_0008, &[]);
            trace
        };
        let nt = simulate(&not_taken, &ex_config).unwrap().queue.unwrap();
        assert_eq!(nt.stalls.redirect_blocked, 0);
    }

    #[test]
    fn trap_drains_the_rob_and_is_not_retired() {
        let mut trace = EventTrace::new();
        push_trap(&mut trace, 0, 0x8000_0000, 0x8000_0100);
        push_retired(&mut trace, 1, 0x8000_0100, addi(1, 0, 1), 0x8000_0104, &[]);
        let report = simulate(&trace, &base_config()).unwrap();
        let queue = report.queue.unwrap();
        assert_eq!(queue.traps, 1);
        assert_eq!(queue.commands, 1);
        assert_eq!(queue.commits.len(), 1);
        assert_eq!(queue.commits[0].pc, 0x8000_0100);
        assert_eq!(queue.stalls.redirect_blocked, 2);
        assert_eq!(queue.stalls.fetch_latency_extra, 2);
        assert_eq!(queue.cycles, 10);
    }

    #[test]
    fn mshr_bounds_serialize_concurrent_queue_misses() {
        let trace = {
            let mut trace = EventTrace::new();
            push_retired(
                &mut trace,
                0,
                0x8000_0000,
                load(1, 2),
                0x8000_0004,
                &[(AccessKind::Load, 0x1000, MemoryAttrs::ram())],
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
        };
        let config = base_config();
        let plain = simulate(&trace, &config).unwrap().queue.unwrap();
        let mut bounded = config.clone();
        bounded.memory.memory_latency_cycles = 100;
        bounded.memory.l1d.mshrs = 1;
        bounded.memory.l1d.tgts_per_mshr = 1;
        let limited = simulate(&trace, &bounded).unwrap().queue.unwrap();
        assert!(limited.cache_model.unwrap().mshr_wait_cycles > 0);
        assert!(limited.cycles > plain.cycles);
    }

    #[test]
    fn memory_latency_hook_and_device_bypass_feed_the_memory_stage() {
        let load_trace = {
            let mut trace = EventTrace::new();
            push_retired(
                &mut trace,
                0,
                0x8000_0000,
                load(1, 2),
                0x8000_0004,
                &[(AccessKind::Load, 0x2000, MemoryAttrs::ram())],
            );
            trace
        };
        let plain = simulate(&load_trace, &base_config())
            .unwrap()
            .queue
            .unwrap();
        assert_eq!(plain.cycles, 9);
        assert_eq!(
            plain.stalls.memory_busy, 1,
            "cold L1D miss: 1 + 1 memory cycle"
        );
        assert_eq!(plain.cache.l1d.accesses, 1);
        assert_eq!(plain.cache.l1d.misses, 1);

        let mut hooked_config = base_config();
        hooked_config.queue = Some(QueueConfig {
            memory_latency_hook: 10,
            ..QueueConfig::default()
        });
        let hooked = simulate(&load_trace, &hooked_config)
            .unwrap()
            .queue
            .unwrap();
        assert_eq!(hooked.cycles, plain.cycles + 10);
        assert_eq!(hooked.stalls.memory_busy, 11);

        // Device stores bypass the data cache and keep the one-cycle access cost.
        let device_trace = {
            let mut trace = EventTrace::new();
            push_retired(
                &mut trace,
                0,
                0x8000_0000,
                store(6, 7),
                0x8000_0004,
                &[(AccessKind::Store, 0x0010_0000, MemoryAttrs::device())],
            );
            trace
        };
        let device = simulate(&device_trace, &base_config())
            .unwrap()
            .queue
            .unwrap();
        assert_eq!(device.cache.l1d.accesses, 0);
        assert_eq!(device.stalls.memory_busy, 0, "one-cycle device access");
    }

    #[test]
    fn bounded_queues_backpressure_and_report_full_stalls() {
        // Four uops per command plus one-entry queues exercise every backpressure counter.
        let trace = simple_addi_trace(4);
        let classes = OpClassesConfig {
            alu: OpClassConfig::new(1, 1, 4),
            ..OpClassesConfig::default()
        };
        let bounded_config = TimingConfig {
            queue: Some(QueueConfig {
                command_queue: 1,
                uop_queue: 1,
                reservation_stations: 1,
                rob_depth: 1,
                issue_width: 1,
                classes,
                ..QueueConfig::default()
            }),
            ..base_config()
        };
        let bounded = simulate(&trace, &bounded_config).unwrap().queue.unwrap();
        assert_eq!(bounded.commands, 4);
        assert_eq!(bounded.uops, 16);
        assert_eq!(bounded.occupancy.command_queue_peak, 1);
        assert_eq!(bounded.occupancy.uop_queue_peak, 1);
        assert_eq!(bounded.occupancy.reservation_peak, 1);
        assert_eq!(bounded.occupancy.rob_peak, 1);
        assert!(bounded.stalls.rob_full > 0);
        assert!(bounded.stalls.reservation_full > 0);
        assert!(bounded.stalls.uop_queue_full > 0);

        let roomy_config = TimingConfig {
            queue: Some(QueueConfig {
                classes,
                ..QueueConfig::default()
            }),
            ..base_config()
        };
        let roomy = simulate(&trace, &roomy_config).unwrap().queue.unwrap();
        assert!(bounded.cycles > roomy.cycles);
        assert_eq!(roomy.stalls.rob_full, 0);
        assert!(bounded.stalls.rob_full > roomy.stalls.rob_full);
    }

    #[test]
    fn queue_model_is_deterministic_and_reusable() {
        let trace = simple_addi_trace(4);
        let config = base_config();
        config.validate().unwrap();
        let model = PipelineModel::new(config.clone()).unwrap();
        let first = model.run(&trace).unwrap();
        let second = model.run(&trace).unwrap();
        assert_eq!(first, second);
        let direct = simulate(&trace, &config).unwrap();
        assert_eq!(first, direct);
        assert_eq!(first.queue, direct.queue);
    }

    #[test]
    fn classify_maps_op_families_to_classes() {
        let cases: &[(Instruction, OpClass)] = &[
            (addi(1, 0, 1), OpClass::Alu),
            (mul(1, 2, 3), OpClass::MulDiv),
            (load(1, 2), OpClass::Load),
            (store(2, 3), OpClass::Store),
            (
                ins(Op::AmoAddD, Some(reg(1)), Some(reg(2)), Some(reg(3)), None),
                OpClass::Atomic,
            ),
            (branch(true), OpClass::Control),
            (ins(Op::Ecall, None, None, None, None), OpClass::System),
            (
                ins(
                    Op::FaddD,
                    Some(Reg::f(1).unwrap()),
                    Some(Reg::f(2).unwrap()),
                    Some(Reg::f(3).unwrap()),
                    None,
                ),
                OpClass::Float,
            ),
        ];
        for (instruction, expected) in cases {
            let effects = ir::effects(instruction);
            assert_eq!(classify(instruction, &effects), *expected);
        }
        assert_eq!(
            OpClassConfig::new(4, 1, 4),
            OpClassesConfig::default().vector
        );
    }
}
