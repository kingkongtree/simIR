// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic GPU SIMT execution domain (ACC-04, ADR 0039).
//!
//! This leaf crate owns a bounded SIMT vertical slice used by the opt-in `virt-simt` board:
//! one 8-lane warp executing a fixed kernel set through a lockstep lane interpreter over a
//! device-local shared-memory `fabric::Tcm`, a bounded command queue with mailbox registers,
//! a two-phase DMA engine over shared board RAM, and a versioned checkpoint state payload.
//! It never spawns host threads, reads wall-clock time, or uses host floating point.
//!
//! Determinism contract: the machine scheduler calls [`SimtDevice::tick`] once per machine
//! dispatch (one deterministic quantum). A quantum advances at most one queued command;
//! DMA commands issue one fabric `DmaRequest` whose completion is processed by the same
//! machine tick. All lanes execute each kernel instruction in lockstep program order; the
//! same schedule therefore produces the same event stream, state and checksum. SIMT
//! observation events reuse the typed `ir` event envelope with `DomainKind::Accelerator`
//! and `DomainTag::accelerator(1)`.
#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::fmt;

use fabric::{Device, DmaRequest, FabricError, Tcm, TcmError, TcmOwner, TcmSnapshot};
use ir::Effects;
use ir::event::{AccessEvent, AccessKind, CommitEvent, DomainTag, Event, EventSink, MemoryAttrs};
use isa::{Instruction, Op, RawInsn};

/// Version of the SIMT state payload carried inside the checkpoint devices section.
pub const SIMT_STATE_VERSION: u32 = 1;
/// Stable SIMT ABI reported by the mailbox and bound to the board identity.
pub const SIMT_ABI_VERSION: u32 = 1;
/// Stable DMA/instance id used in SIMT `DomainTag`s.
pub const SIMT_DMA_ID: u16 = 1;
/// Bounded command queue depth.
pub const QUEUE_DEPTH: usize = 8;
/// Number of lockstep lanes in the single warp.
pub const WARP_LANES: usize = 8;
/// Number of warps modeled by the vertical slice.
pub const WARPS: u32 = 1;
/// Number of 32-bit registers per lane.
pub const REGISTERS: usize = 4;
/// Maximum bytes in one DMA command.
pub const DMA_MAX_BYTES: u32 = 256;
/// Default device-local shared-memory size in bytes.
pub const DEFAULT_SHARED_BYTES: u64 = 4096;
/// Maximum shared-memory size enforced by the fabric TCM contract.
pub const SHARED_MAX_BYTES: u64 = fabric::TCM_MAX_BYTES;
/// Default SIMT MMIO window size in bytes.
pub const DEFAULT_WINDOW_SIZE: u64 = 0x1000;

/// MMIO register offsets (all registers are 32-bit, 4-byte aligned).
pub const REG_CTRL: u64 = 0x00;
pub const REG_STATUS: u64 = 0x04;
pub const REG_ISSUED: u64 = 0x08;
pub const REG_COMPLETED: u64 = 0x0c;
pub const REG_FENCES: u64 = 0x10;
pub const REG_CYCLES: u64 = 0x14;
pub const REG_Q_KIND: u64 = 0x18;
pub const REG_Q_ARG0: u64 = 0x1c;
pub const REG_Q_ARG1: u64 = 0x20;
pub const REG_Q_ARG2: u64 = 0x24;
pub const REG_Q_ARG3: u64 = 0x28;
pub const REG_Q_ARG4: u64 = 0x2c;
pub const REG_Q_DEPTH: u64 = 0x30;
pub const REG_Q_PUSH: u64 = 0x34;
pub const REG_ERR_CODE: u64 = 0x38;
pub const REG_SHARED_SIZE: u64 = 0x3c;
pub const REG_WARPS: u64 = 0x40;
pub const REG_LANES: u64 = 0x44;
pub const REG_ABI_VERSION: u64 = 0x48;
pub const REG_KERNELS: u64 = 0x4c;
/// Minimum SIMT MMIO window covering the mailbox and capability registers.
pub const MIN_WINDOW_SIZE: u64 = 0x50;

/// `CTRL` write bit: reset queue/timeline/shared-memory/staging/error state.
pub const CTRL_RESET: u32 = 1;
/// `STATUS` bits (write-1-to-clear for `DONE` and `ERROR`).
pub const STATUS_BUSY: u32 = 1;
pub const STATUS_DONE: u32 = 2;
pub const STATUS_ERROR: u32 = 4;

/// Command kind tags used by the mailbox and checkpoint encoding.
pub const KIND_DMA_IN: u32 = 1;
pub const KIND_DMA_OUT: u32 = 2;
pub const KIND_RUN: u32 = 3;
pub const KIND_FENCE: u32 = 4;

/// Typed SIMT errors with stable status/checkpoint codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimtError {
    QueueFull,
    InvalidCommand,
    InvalidLength,
    Misaligned,
    SharedOutOfRange,
    DmaFault,
    FenceTargetAhead,
    UnsupportedKernel,
    SharedOwnership,
    StateVersion,
    StateCorrupt,
}

impl SimtError {
    pub const fn code(self) -> u32 {
        match self {
            Self::QueueFull => 1,
            Self::InvalidCommand => 2,
            Self::InvalidLength => 3,
            Self::Misaligned => 4,
            Self::SharedOutOfRange => 5,
            Self::DmaFault => 6,
            Self::FenceTargetAhead => 7,
            Self::UnsupportedKernel => 8,
            Self::SharedOwnership => 9,
            Self::StateVersion => 10,
            Self::StateCorrupt => 11,
        }
    }

    pub const fn from_code(code: u32) -> Option<Self> {
        Some(match code {
            1 => Self::QueueFull,
            2 => Self::InvalidCommand,
            3 => Self::InvalidLength,
            4 => Self::Misaligned,
            5 => Self::SharedOutOfRange,
            6 => Self::DmaFault,
            7 => Self::FenceTargetAhead,
            8 => Self::UnsupportedKernel,
            9 => Self::SharedOwnership,
            10 => Self::StateVersion,
            11 => Self::StateCorrupt,
            _ => return None,
        })
    }
}

impl fmt::Display for SimtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?} (code {})", self.code())
    }
}

impl std::error::Error for SimtError {}

fn map_tcm(error: TcmError) -> SimtError {
    match error {
        TcmError::InvalidSize(_) | TcmError::OutOfRange { .. } => SimtError::SharedOutOfRange,
        TcmError::Misaligned { .. } => SimtError::Misaligned,
        TcmError::Ownership { .. } => SimtError::SharedOwnership,
        TcmError::Backing(_) => SimtError::DmaFault,
    }
}

/// Fixed SIMT kernel set executed by the lockstep warp interpreter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kernel {
    /// `out[i] = x[i] * y[i] + x[i]` across all lanes.
    VecMac,
    /// Warp shuffle-down tree reduction of `sum(x[i] * y[i])` into lane 0.
    DotReduce,
}

impl Kernel {
    pub const fn from_u32(value: u32) -> Option<Self> {
        match value {
            1 => Some(Self::VecMac),
            2 => Some(Self::DotReduce),
            _ => None,
        }
    }

    pub const fn tag(self) -> u32 {
        match self {
            Self::VecMac => 1,
            Self::DotReduce => 2,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::VecMac => "vec_mac",
            Self::DotReduce => "dot_reduce",
        }
    }

    /// Bytes written by one kernel invocation.
    pub const fn out_bytes(self) -> u32 {
        match self {
            Self::VecMac => (WARP_LANES as u32) * 4,
            Self::DotReduce => 4,
        }
    }

    /// Static lane program executed in lockstep by every lane.
    pub const fn program(self) -> &'static [LaneOp] {
        match self {
            Self::VecMac => &VEC_MAC_PROGRAM,
            Self::DotReduce => &DOT_REDUCE_PROGRAM,
        }
    }

    /// Validate aligned, in-range operand/output windows inside shared memory.
    pub fn validate_offsets(
        self,
        x_offset: u32,
        y_offset: u32,
        out_offset: u32,
        shared_bytes: u64,
    ) -> Result<(), SimtError> {
        let in_bytes = (WARP_LANES as u64) * 4;
        let out_bytes = u64::from(self.out_bytes());
        for (offset, bytes) in [
            (x_offset, in_bytes),
            (y_offset, in_bytes),
            (out_offset, out_bytes),
        ] {
            if !offset.is_multiple_of(4) {
                return Err(SimtError::Misaligned);
            }
            let end = u64::from(offset)
                .checked_add(bytes)
                .ok_or(SimtError::SharedOutOfRange)?;
            if end > shared_bytes {
                return Err(SimtError::SharedOutOfRange);
            }
        }
        Ok(())
    }
}

/// Number of kernels in the fixed kernel set.
pub const KERNEL_COUNT: u32 = 2;

/// One lockstep warp instruction. Operand bases index `[x, y, out]` shared-memory windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneOp {
    /// `reg[dst] = shared[base(operand) + lane*4]`.
    Load { dst: u8, operand: u8 },
    /// `shared[base(operand) + lane*4] = reg[src]`.
    Store { src: u8, operand: u8 },
    /// `shared[base(operand)] = reg[src]` from lane 0 only.
    StoreLane0 { src: u8, operand: u8 },
    /// `reg[dst] = reg[a] + reg[b]`.
    Add { dst: u8, a: u8, b: u8 },
    /// `reg[dst] = reg[a] * reg[b]`.
    Mul { dst: u8, a: u8, b: u8 },
    /// `reg[dst] = reg[a] * reg[b] + reg[c]`.
    Madd { dst: u8, a: u8, b: u8, c: u8 },
    /// `reg[dst] = reg[src]` from lane `lane + delta`, or own value at the top lanes.
    ShflDown { dst: u8, src: u8, delta: u8 },
    /// Warp execution barrier (all lanes synchronize; counted in [`Warp::barriers`]).
    Barrier,
}

const VEC_MAC_PROGRAM: [LaneOp; 4] = [
    LaneOp::Load { dst: 0, operand: 0 },
    LaneOp::Load { dst: 1, operand: 1 },
    LaneOp::Madd {
        dst: 2,
        a: 0,
        b: 1,
        c: 0,
    },
    LaneOp::Store { src: 2, operand: 2 },
];

const DOT_REDUCE_PROGRAM: [LaneOp; 11] = [
    LaneOp::Load { dst: 0, operand: 0 },
    LaneOp::Load { dst: 1, operand: 1 },
    LaneOp::Mul { dst: 2, a: 0, b: 1 },
    LaneOp::ShflDown {
        dst: 3,
        src: 2,
        delta: 4,
    },
    LaneOp::Add { dst: 2, a: 2, b: 3 },
    LaneOp::ShflDown {
        dst: 3,
        src: 2,
        delta: 2,
    },
    LaneOp::Add { dst: 2, a: 2, b: 3 },
    LaneOp::ShflDown {
        dst: 3,
        src: 2,
        delta: 1,
    },
    LaneOp::Add { dst: 2, a: 2, b: 3 },
    LaneOp::Barrier,
    LaneOp::StoreLane0 { src: 2, operand: 2 },
];

/// Deterministic per-warp lane state (registers and barrier count).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warp {
    regs: [[u32; WARP_LANES]; REGISTERS],
    barriers: u64,
}

impl Default for Warp {
    fn default() -> Self {
        Self {
            regs: [[0u32; WARP_LANES]; REGISTERS],
            barriers: 0,
        }
    }
}

impl Warp {
    pub fn regs(&self) -> &[[u32; WARP_LANES]; REGISTERS] {
        &self.regs
    }

    pub fn reg(&self, reg: usize, lane: usize) -> Option<u32> {
        self.regs.get(reg)?.get(lane).copied()
    }

    pub const fn barriers(&self) -> u64 {
        self.barriers
    }
}

/// Execute a lane program across all warp lanes in lockstep against shared-memory `tcm`.
/// `bases` holds the shared-memory offsets for operand bases `[x, y, out]`.
pub fn run_warp(tcm: &mut Tcm, program: &[LaneOp], bases: [u32; 3]) -> Result<Warp, SimtError> {
    let mut warp = Warp::default();
    for op in program {
        match *op {
            LaneOp::Load { dst, operand } => {
                let dst = reg_index(dst)?;
                let base = operand_base(&bases, operand)?;
                for (lane, reg) in warp.regs[dst].iter_mut().enumerate() {
                    let offset = u64::from(base) + (lane as u64) * 4;
                    let bytes = tcm.read_accel(offset, 4).map_err(map_tcm)?;
                    *reg =
                        u32::from_le_bytes(bytes.try_into().map_err(|_| SimtError::StateCorrupt)?);
                }
            }
            LaneOp::Store { src, operand } => {
                let src = reg_index(src)?;
                let base = operand_base(&bases, operand)?;
                for (lane, &value) in warp.regs[src].iter().enumerate() {
                    let offset = u64::from(base) + (lane as u64) * 4;
                    tcm.write_accel(offset, &value.to_le_bytes())
                        .map_err(map_tcm)?;
                }
            }
            LaneOp::StoreLane0 { src, operand } => {
                let src = reg_index(src)?;
                let base = operand_base(&bases, operand)?;
                tcm.write_accel(u64::from(base), &warp.regs[src][0].to_le_bytes())
                    .map_err(map_tcm)?;
            }
            LaneOp::Add { dst, a, b } => {
                let (dst, a, b) = (reg_index(dst)?, reg_index(a)?, reg_index(b)?);
                for lane in 0..WARP_LANES {
                    warp.regs[dst][lane] = warp.regs[a][lane].wrapping_add(warp.regs[b][lane]);
                }
            }
            LaneOp::Mul { dst, a, b } => {
                let (dst, a, b) = (reg_index(dst)?, reg_index(a)?, reg_index(b)?);
                for lane in 0..WARP_LANES {
                    warp.regs[dst][lane] = warp.regs[a][lane].wrapping_mul(warp.regs[b][lane]);
                }
            }
            LaneOp::Madd { dst, a, b, c } => {
                let (dst, a, b, c) = (reg_index(dst)?, reg_index(a)?, reg_index(b)?, reg_index(c)?);
                for lane in 0..WARP_LANES {
                    warp.regs[dst][lane] = warp.regs[a][lane]
                        .wrapping_mul(warp.regs[b][lane])
                        .wrapping_add(warp.regs[c][lane]);
                }
            }
            LaneOp::ShflDown { dst, src, delta } => {
                let (dst, src) = (reg_index(dst)?, reg_index(src)?);
                let delta = usize::from(delta);
                if delta == 0 || delta >= WARP_LANES {
                    return Err(SimtError::InvalidCommand);
                }
                let source = warp.regs[src];
                for lane in 0..WARP_LANES {
                    warp.regs[dst][lane] = if lane + delta < WARP_LANES {
                        source[lane + delta]
                    } else {
                        source[lane]
                    };
                }
            }
            LaneOp::Barrier => {
                warp.barriers = warp.barriers.wrapping_add(1);
            }
        }
    }
    Ok(warp)
}

fn reg_index(index: u8) -> Result<usize, SimtError> {
    let index = usize::from(index);
    if index >= REGISTERS {
        return Err(SimtError::InvalidCommand);
    }
    Ok(index)
}

fn operand_base(bases: &[u32; 3], operand: u8) -> Result<u32, SimtError> {
    bases
        .get(usize::from(operand))
        .copied()
        .ok_or(SimtError::InvalidCommand)
}

/// Run one fixed kernel over shared-memory `tcm` with validated operand/output windows.
pub fn run_kernel(
    tcm: &mut Tcm,
    kernel: Kernel,
    x_offset: u32,
    y_offset: u32,
    out_offset: u32,
) -> Result<Warp, SimtError> {
    kernel.validate_offsets(x_offset, y_offset, out_offset, tcm.size())?;
    run_warp(tcm, kernel.program(), [x_offset, y_offset, out_offset])
}

/// One typed SIMT command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    DmaIn {
        shared: u64,
        shared_offset: u32,
        len: u32,
    },
    DmaOut {
        shared_offset: u32,
        shared: u64,
        len: u32,
    },
    Run {
        kernel: u32,
        x_offset: u32,
        y_offset: u32,
        out_offset: u32,
    },
    Fence {
        target: u64,
    },
}

impl Command {
    pub const fn kind_tag(&self) -> u32 {
        match self {
            Self::DmaIn { .. } => KIND_DMA_IN,
            Self::DmaOut { .. } => KIND_DMA_OUT,
            Self::Run { .. } => KIND_RUN,
            Self::Fence { .. } => KIND_FENCE,
        }
    }

    /// Validate geometry and the fence target against previously issued commands.
    pub fn validate(&self, issued_before: u64, shared_bytes: u64) -> Result<(), SimtError> {
        match self {
            Self::DmaIn {
                shared,
                shared_offset,
                len,
            }
            | Self::DmaOut {
                shared_offset,
                shared,
                len,
            } => {
                if *len == 0 || *len > DMA_MAX_BYTES {
                    return Err(SimtError::InvalidLength);
                }
                if !len.is_multiple_of(4) || !shared.is_multiple_of(4) {
                    return Err(SimtError::Misaligned);
                }
                if !shared_offset.is_multiple_of(4) {
                    return Err(SimtError::Misaligned);
                }
                let end = u64::from(*shared_offset)
                    .checked_add(u64::from(*len))
                    .ok_or(SimtError::SharedOutOfRange)?;
                if end > shared_bytes {
                    return Err(SimtError::SharedOutOfRange);
                }
                Ok(())
            }
            Self::Run {
                kernel,
                x_offset,
                y_offset,
                out_offset,
            } => {
                let kernel = Kernel::from_u32(*kernel).ok_or(SimtError::UnsupportedKernel)?;
                kernel.validate_offsets(*x_offset, *y_offset, *out_offset, shared_bytes)
            }
            Self::Fence { target } => {
                if *target > issued_before {
                    return Err(SimtError::FenceTargetAhead);
                }
                Ok(())
            }
        }
    }
}

/// Deterministic issue/complete/fence progress counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timeline {
    issued: u64,
    completed: u64,
    fences: u64,
}

impl Timeline {
    pub const fn issued(&self) -> u64 {
        self.issued
    }

    pub const fn completed(&self) -> u64 {
        self.completed
    }

    pub const fn fences(&self) -> u64 {
        self.fences
    }

    pub const fn pending(&self) -> u64 {
        self.issued.saturating_sub(self.completed)
    }

    pub(crate) fn issue(&mut self) -> u64 {
        let id = self.issued;
        self.issued = self.issued.wrapping_add(1);
        id
    }

    pub(crate) fn complete(&mut self) -> Result<(), SimtError> {
        if self.completed >= self.issued {
            return Err(SimtError::InvalidCommand);
        }
        self.completed = self.completed.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn note_fence(&mut self, target: u64) -> Result<(), SimtError> {
        if target > self.completed {
            return Err(SimtError::FenceTargetAhead);
        }
        self.fences = self.fences.wrapping_add(1);
        Ok(())
    }

    fn from_parts(issued: u64, completed: u64, fences: u64) -> Result<Self, SimtError> {
        if completed > issued || fences > completed {
            return Err(SimtError::StateCorrupt);
        }
        Ok(Self {
            issued,
            completed,
            fences,
        })
    }
}

/// A queued command with its stable issue id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedCommand {
    pub id: u64,
    pub command: Command,
}

/// Bounded FIFO command queue with a deterministic timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandQueue {
    entries: VecDeque<QueuedCommand>,
    timeline: Timeline,
    capacity: usize,
}

impl Default for CommandQueue {
    fn default() -> Self {
        Self::new(QUEUE_DEPTH)
    }
}

impl CommandQueue {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            timeline: Timeline::default(),
            capacity: capacity.clamp(1, QUEUE_DEPTH),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    pub fn entries(&self) -> impl Iterator<Item = &QueuedCommand> {
        self.entries.iter()
    }

    /// Enqueue a command after validation; returns its stable issue id.
    pub fn push(&mut self, command: Command, shared_bytes: u64) -> Result<u64, SimtError> {
        if self.entries.len() >= self.capacity {
            return Err(SimtError::QueueFull);
        }
        command.validate(self.timeline.issued(), shared_bytes)?;
        let id = self.timeline.issue();
        self.entries.push_back(QueuedCommand { id, command });
        Ok(id)
    }

    pub fn pop(&mut self) -> Option<QueuedCommand> {
        self.entries.pop_front()
    }

    pub(crate) fn complete(&mut self) -> Result<(), SimtError> {
        self.timeline.complete()
    }

    pub(crate) fn note_fence(&mut self, target: u64) -> Result<(), SimtError> {
        self.timeline.note_fence(target)
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(crate) fn reset(&mut self) {
        self.entries.clear();
        self.timeline = Timeline::default();
    }

    pub(crate) fn restore(
        entries: VecDeque<QueuedCommand>,
        timeline: Timeline,
        capacity: usize,
    ) -> Result<Self, SimtError> {
        if entries.len() > capacity {
            return Err(SimtError::StateCorrupt);
        }
        Ok(Self {
            entries,
            timeline,
            capacity,
        })
    }
}

/// Stable scenario name for the ACC-04 SIMT workload.
pub const WORKLOAD_NAME: &str = "simt_warp8";
pub const WORKLOAD_X: [u32; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
pub const WORKLOAD_Y: [u32; 8] = [9, 10, 11, 12, 13, 14, 15, 16];
pub const WORKLOAD_MAC_OUT: [u32; 8] = [10, 22, 36, 52, 70, 90, 112, 136];
pub const WORKLOAD_DOT: u32 = 492;
pub const WORKLOAD_OUT: [u32; 9] = [10, 22, 36, 52, 70, 90, 112, 136, 492];
/// FNV-1a 64-bit checksum of `WORKLOAD_OUT` in little-endian byte order.
pub const WORKLOAD_EXPECTED_CHECKSUM: u64 = 0xf64d_c497_95f8_03a6;

/// FNV-1a 64-bit digest used by the golden model and guests.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Golden reference for the workload (integer-only, independent of the warp model).
pub fn golden_workload(x: &[u32; 8], y: &[u32; 8]) -> ([u32; 9], u64) {
    let mut out = [0u32; 9];
    let mut dot = 0u32;
    for lane in 0..8 {
        out[lane] = x[lane].wrapping_mul(y[lane]).wrapping_add(x[lane]);
        dot = dot.wrapping_add(x[lane].wrapping_mul(y[lane]));
    }
    out[8] = dot;
    let mut bytes = [0u8; 36];
    for (index, value) in out.iter().enumerate() {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    (out, fnv1a64(&bytes))
}

/// Canonical six-command workload: DMA in x/y, run `VecMac`, run `DotReduce`, DMA out
/// the contiguous 36-byte result, then a fence over the five data commands.
pub fn workload_commands(x_addr: u64, y_addr: u64, out_addr: u64) -> [Command; 6] {
    [
        Command::DmaIn {
            shared: x_addr,
            shared_offset: 0,
            len: 32,
        },
        Command::DmaIn {
            shared: y_addr,
            shared_offset: 32,
            len: 32,
        },
        Command::Run {
            kernel: Kernel::VecMac.tag(),
            x_offset: 0,
            y_offset: 32,
            out_offset: 64,
        },
        Command::Run {
            kernel: Kernel::DotReduce.tag(),
            x_offset: 0,
            y_offset: 32,
            out_offset: 96,
        },
        Command::DmaOut {
            shared_offset: 64,
            shared: out_addr,
            len: 36,
        },
        Command::Fence { target: 5 },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveDma {
    id: u64,
    command: Command,
}

/// Concrete SIMT device model: MMIO mailbox + queue + shared TCM + DMA + warp kernels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimtDevice {
    base: u64,
    size: u64,
    shared_bytes: u64,
    queue: CommandQueue,
    shared: Tcm,
    /// Staged mailbox fields: `[kind, arg0, arg1, arg2, arg3, arg4]`.
    stage: [u32; 6],
    done_pending: bool,
    error: Option<SimtError>,
    cycles: u64,
    event_seq: u64,
    pending_request: Option<DmaRequest>,
    active: Option<ActiveDma>,
    events: Vec<Event>,
}

impl SimtDevice {
    pub fn new(base: u64, size: u64, shared_bytes: u64) -> Result<Self, SimtError> {
        if size < MIN_WINDOW_SIZE || !size.is_multiple_of(4) || !base.is_multiple_of(4) {
            return Err(SimtError::InvalidCommand);
        }
        let shared = Tcm::new(shared_bytes).map_err(map_tcm)?;
        Ok(Self {
            base,
            size,
            shared_bytes,
            queue: CommandQueue::default(),
            shared,
            stage: [0; 6],
            done_pending: false,
            error: None,
            cycles: 0,
            event_seq: 0,
            pending_request: None,
            active: None,
            events: Vec::new(),
        })
    }

    pub const fn shared_bytes(&self) -> u64 {
        self.shared_bytes
    }

    pub fn queue(&self) -> &CommandQueue {
        &self.queue
    }

    pub fn timeline(&self) -> &Timeline {
        self.queue.timeline()
    }

    pub const fn cycles(&self) -> u64 {
        self.cycles
    }

    pub const fn error(&self) -> Option<SimtError> {
        self.error
    }

    pub fn shared(&self) -> &Tcm {
        &self.shared
    }

    fn status(&self) -> u32 {
        let mut status = 0;
        if !self.queue.is_empty() {
            status |= STATUS_BUSY;
        }
        if self.done_pending {
            status |= STATUS_DONE;
        }
        if self.error.is_some() {
            status |= STATUS_ERROR;
        }
        if let Some(error) = self.error {
            status |= error.code() << 8;
        }
        status
    }

    fn command_from_stage(&self) -> Result<Command, SimtError> {
        let [kind, arg0, arg1, arg2, arg3, _arg4] = self.stage;
        let wide = u64::from(arg0) | (u64::from(arg1) << 32);
        match kind {
            KIND_DMA_IN => Ok(Command::DmaIn {
                shared: wide,
                shared_offset: arg2,
                len: arg3,
            }),
            KIND_DMA_OUT => Ok(Command::DmaOut {
                shared_offset: arg2,
                shared: wide,
                len: arg3,
            }),
            KIND_RUN => Ok(Command::Run {
                kernel: arg0,
                x_offset: arg1,
                y_offset: arg2,
                out_offset: arg3,
            }),
            KIND_FENCE => Ok(Command::Fence { target: wide }),
            _ => Err(SimtError::InvalidCommand),
        }
    }

    /// Validate and enqueue a typed command; a validation/queue error latches ERROR and
    /// clears the pending queue (fail-closed until reset or STATUS.ERROR W1C).
    pub fn push_command(&mut self, command: Command) -> Result<u64, SimtError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        match self.queue.push(command, self.shared_bytes) {
            Ok(id) => Ok(id),
            Err(error) => {
                self.fault(error);
                Err(error)
            }
        }
    }

    fn fault(&mut self, error: SimtError) {
        self.error = Some(error);
        self.queue.clear();
        self.done_pending = false;
        self.pending_request = None;
        self.active = None;
        if self.shared.owner() == TcmOwner::Dma {
            let _ = self.shared.release_dma();
        }
    }

    fn reset(&mut self) {
        self.queue.reset();
        if self.shared.owner() == TcmOwner::Dma {
            let _ = self.shared.release_dma();
        }
        let _ = self.shared.zero();
        self.stage = [0; 6];
        self.done_pending = false;
        self.error = None;
        self.cycles = 0;
        self.event_seq = 0;
        self.pending_request = None;
        self.active = None;
        self.events.clear();
    }

    fn emit_access(
        &mut self,
        id: u64,
        kind: AccessKind,
        addr: u64,
        width: u32,
        value: Option<u64>,
    ) {
        let seq = self.event_seq;
        self.event_seq = self.event_seq.wrapping_add(1);
        self.events.push(Event::Access(AccessEvent {
            seq,
            pc: id,
            kind,
            addr,
            width,
            value,
            attrs: MemoryAttrs::ram(),
            domain: DomainTag::accelerator(SIMT_DMA_ID),
        }));
    }

    fn emit_shared_access(
        &mut self,
        id: u64,
        kind: AccessKind,
        offset: u32,
        width: u32,
        value: Option<u64>,
    ) {
        let seq = self.event_seq;
        self.event_seq = self.event_seq.wrapping_add(1);
        self.events.push(Event::Access(AccessEvent {
            seq,
            pc: id,
            kind,
            addr: u64::from(offset),
            width,
            value,
            attrs: MemoryAttrs::device(),
            domain: DomainTag::accelerator(SIMT_DMA_ID),
        }));
    }

    fn emit_commit(&mut self, id: u64, command: &Command) {
        let seq = self.event_seq;
        self.event_seq = self.event_seq.wrapping_add(1);
        let raw = 0x51a0_0000u32 | ((command.kind_tag() & 0xf) << 8) | ((id as u32) & 0xff);
        let instruction = Instruction {
            raw: RawInsn::word(raw),
            op: Op::Fence,
            rd: None,
            rs1: None,
            rs2: None,
            rs3: None,
            imm: None,
            csr: None,
        };
        self.events.push(Event::Commit(CommitEvent {
            seq,
            pc: id,
            instruction,
            next_pc: id.wrapping_add(1),
            effects: Effects::default(),
            domain: DomainTag::accelerator(SIMT_DMA_ID),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
    }

    /// Drain observation events to `sink` (or discard them when observation is off).
    pub fn drain_events(&mut self, sink: Option<&mut dyn EventSink>) {
        match sink {
            Some(sink) => {
                for event in self.events.drain(..) {
                    sink.on_event(event);
                }
            }
            None => self.events.clear(),
        }
    }

    /// One deterministic cooperative quantum: advance at most one queued command.
    pub fn step_quantum(&mut self) {
        self.cycles = self.cycles.wrapping_add(1);
        if self.error.is_some() || self.pending_request.is_some() || self.queue.is_empty() {
            return;
        }
        let Some(entry) = self.queue.pop() else {
            return;
        };
        let QueuedCommand { id, command } = entry;
        match &command {
            Command::DmaIn {
                shared,
                shared_offset: _,
                len,
            } => {
                if let Err(error) = self.shared.grant_dma().map_err(map_tcm) {
                    self.fault(error);
                    return;
                }
                self.active = Some(ActiveDma {
                    id,
                    command: command.clone(),
                });
                self.pending_request = Some(DmaRequest {
                    addr: *shared,
                    bytes: vec![0u8; *len as usize],
                    write: false,
                });
            }
            Command::DmaOut {
                shared_offset,
                shared,
                len,
            } => {
                let payload = match self.shared.grant_dma().map_err(map_tcm) {
                    Ok(()) => self
                        .shared
                        .dma_read(u64::from(*shared_offset), u64::from(*len))
                        .map_err(map_tcm),
                    Err(error) => Err(error),
                };
                match payload {
                    Ok(bytes) => {
                        self.active = Some(ActiveDma {
                            id,
                            command: command.clone(),
                        });
                        self.pending_request = Some(DmaRequest {
                            addr: *shared,
                            bytes,
                            write: true,
                        });
                    }
                    Err(error) => self.fault(error),
                }
            }
            Command::Run {
                kernel,
                x_offset,
                y_offset,
                out_offset,
            } => {
                let kernel = match Kernel::from_u32(*kernel) {
                    Some(kernel) => kernel,
                    None => {
                        self.fault(SimtError::UnsupportedKernel);
                        return;
                    }
                };
                if let Err(error) =
                    run_kernel(&mut self.shared, kernel, *x_offset, *y_offset, *out_offset)
                {
                    self.fault(error);
                    return;
                }
                if let Err(error) = self.queue.complete() {
                    self.fault(error);
                    return;
                }
                let in_width = (WARP_LANES as u32) * 4;
                self.emit_shared_access(id, AccessKind::Load, *x_offset, in_width, None);
                self.emit_shared_access(id, AccessKind::Load, *y_offset, in_width, None);
                self.emit_shared_access(
                    id,
                    AccessKind::Store,
                    *out_offset,
                    kernel.out_bytes(),
                    None,
                );
                self.emit_commit(id, &command);
                self.done_pending = true;
            }
            Command::Fence { target } => {
                if let Err(error) = self.queue.note_fence(*target) {
                    self.fault(error);
                    return;
                }
                if let Err(error) = self.queue.complete() {
                    self.fault(error);
                    return;
                }
                self.emit_commit(id, &command);
                self.done_pending = true;
            }
        }
    }

    fn first_u64(bytes: &[u8]) -> u64 {
        let mut buf = [0u8; 8];
        let len = bytes.len().min(8);
        buf[..len].copy_from_slice(&bytes[..len]);
        u64::from_le_bytes(buf)
    }

    fn finish_dma_in(
        &mut self,
        active: ActiveDma,
        request: DmaRequest,
        data: Vec<u8>,
    ) -> Result<(), FabricError> {
        let Command::DmaIn {
            shared,
            shared_offset,
            len,
        } = active.command
        else {
            self.fault(SimtError::InvalidCommand);
            return Ok(());
        };
        if request.addr != shared
            || request.write
            || request.bytes.len() != len as usize
            || data.len() != len as usize
        {
            self.fault(SimtError::DmaFault);
            return Ok(());
        }
        let result = self
            .shared
            .dma_write(u64::from(shared_offset), &data)
            .map_err(map_tcm)
            .and_then(|()| self.shared.release_dma().map_err(map_tcm));
        if let Err(error) = result {
            self.fault(error);
            return Ok(());
        }
        if let Err(error) = self.queue.complete() {
            self.fault(error);
            return Ok(());
        }
        self.emit_access(
            active.id,
            AccessKind::Load,
            shared,
            len,
            Some(Self::first_u64(&data)),
        );
        self.emit_commit(active.id, &active.command);
        self.done_pending = true;
        Ok(())
    }

    fn finish_dma_out(
        &mut self,
        active: ActiveDma,
        request: DmaRequest,
        data: Vec<u8>,
    ) -> Result<(), FabricError> {
        let Command::DmaOut {
            shared_offset: _,
            shared,
            len,
        } = active.command
        else {
            self.fault(SimtError::InvalidCommand);
            return Ok(());
        };
        if request.addr != shared
            || !request.write
            || data.len() != len as usize
            || data != request.bytes
        {
            self.fault(SimtError::DmaFault);
            return Ok(());
        }
        if let Err(error) = self.shared.release_dma().map_err(map_tcm) {
            self.fault(error);
            return Ok(());
        }
        if let Err(error) = self.queue.complete() {
            self.fault(error);
            return Ok(());
        }
        self.emit_access(active.id, AccessKind::Store, shared, len, None);
        self.emit_commit(active.id, &active.command);
        self.done_pending = true;
        Ok(())
    }

    /// Encode the versioned SIMT state payload carried in the devices section.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), SimtError> {
        if self.active.is_some() || self.pending_request.is_some() {
            return Err(SimtError::StateCorrupt);
        }
        out.extend_from_slice(&SIMT_STATE_VERSION.to_le_bytes());
        out.extend_from_slice(&self.shared_bytes.to_le_bytes());
        for word in self.stage {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.extend_from_slice(&self.error.map_or(0, SimtError::code).to_le_bytes());
        out.push(u8::from(self.done_pending));
        out.extend_from_slice(&self.cycles.to_le_bytes());
        out.extend_from_slice(&self.event_seq.to_le_bytes());
        let timeline = self.queue.timeline();
        out.extend_from_slice(&timeline.issued().to_le_bytes());
        out.extend_from_slice(&timeline.completed().to_le_bytes());
        out.extend_from_slice(&timeline.fences().to_le_bytes());
        out.extend_from_slice(&(self.queue.capacity() as u32).to_le_bytes());
        out.extend_from_slice(&(self.queue.len() as u32).to_le_bytes());
        for entry in self.queue.entries() {
            out.extend_from_slice(&entry.id.to_le_bytes());
            encode_command(out, &entry.command);
        }
        let snap = self.shared.snapshot();
        out.push(match snap.owner {
            TcmOwner::Accelerator => 0,
            TcmOwner::Dma => 1,
        });
        out.extend_from_slice(&snap.size.to_le_bytes());
        out.extend_from_slice(&snap.bytes);
        Ok(())
    }

    /// Restore a validated state payload; any mismatch fails closed without mutating `self`.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), SimtError> {
        let mut r = StateReader::new(bytes);
        let version = r.u32()?;
        if version != SIMT_STATE_VERSION {
            return Err(SimtError::StateVersion);
        }
        let shared_bytes = r.u64()?;
        if shared_bytes != self.shared_bytes {
            return Err(SimtError::StateCorrupt);
        }
        let mut stage = [0u32; 6];
        for word in &mut stage {
            *word = r.u32()?;
        }
        let error_code = r.u32()?;
        let error = if error_code == 0 {
            None
        } else {
            Some(SimtError::from_code(error_code).ok_or(SimtError::StateCorrupt)?)
        };
        let done_pending = match r.u8()? {
            0 => false,
            1 => true,
            _ => return Err(SimtError::StateCorrupt),
        };
        let cycles = r.u64()?;
        let event_seq = r.u64()?;
        let issued = r.u64()?;
        let completed = r.u64()?;
        let fences = r.u64()?;
        let timeline = Timeline::from_parts(issued, completed, fences)?;
        let capacity = r.u32()? as usize;
        if capacity != self.queue.capacity() {
            return Err(SimtError::StateCorrupt);
        }
        let count = r.u32()? as usize;
        if count > capacity {
            return Err(SimtError::StateCorrupt);
        }
        let mut entries = VecDeque::with_capacity(count);
        let mut previous_id: Option<u64> = None;
        for _ in 0..count {
            let id = r.u64()?;
            let command = decode_command(&mut r)?;
            if id < timeline.completed()
                || id >= timeline.issued()
                || previous_id.is_some_and(|prev| id <= prev)
            {
                return Err(SimtError::StateCorrupt);
            }
            command.validate(id, shared_bytes)?;
            previous_id = Some(id);
            entries.push_back(QueuedCommand { id, command });
        }
        if error.is_none() && timeline.pending() != count as u64 {
            return Err(SimtError::StateCorrupt);
        }
        if error.is_some() && count != 0 {
            return Err(SimtError::StateCorrupt);
        }
        // encode_state only accepts quiescent state (no active/pending DMA), so a valid
        // snapshot is always Accelerator-owned; reject DMA ownership as corrupt.
        let owner = match r.u8()? {
            0 => TcmOwner::Accelerator,
            _ => return Err(SimtError::StateCorrupt),
        };
        let size = r.u64()?;
        if size != shared_bytes {
            return Err(SimtError::StateCorrupt);
        }
        let data = r.take(size as usize)?;
        let snapshot = TcmSnapshot {
            size,
            owner,
            bytes: data.to_vec(),
        };
        let shared = Tcm::from_snapshot(&snapshot).map_err(|_| SimtError::StateCorrupt)?;
        r.finish()?;
        let queue = CommandQueue::restore(entries, timeline, capacity)?;
        self.queue = queue;
        self.shared = shared;
        self.stage = stage;
        self.error = error;
        self.done_pending = done_pending;
        self.cycles = cycles;
        self.event_seq = event_seq;
        self.pending_request = None;
        self.active = None;
        self.events.clear();
        Ok(())
    }
}

impl Device for SimtDevice {
    fn base(&self) -> u64 {
        self.base
    }

    fn size(&self) -> u64 {
        self.size
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        if width != 4 || !offset.is_multiple_of(4) || offset + 4 > self.size {
            return Err(FabricError::BadAccess {
                addr: self.base.saturating_add(offset),
                width,
                write: false,
            });
        }
        let value = match offset {
            REG_CTRL => 0u32,
            REG_STATUS => self.status(),
            REG_ISSUED => self.timeline().issued() as u32,
            REG_COMPLETED => self.timeline().completed() as u32,
            REG_FENCES => self.timeline().fences() as u32,
            REG_CYCLES => self.cycles as u32,
            REG_Q_KIND => self.stage[0],
            REG_Q_ARG0 => self.stage[1],
            REG_Q_ARG1 => self.stage[2],
            REG_Q_ARG2 => self.stage[3],
            REG_Q_ARG3 => self.stage[4],
            REG_Q_ARG4 => self.stage[5],
            REG_Q_DEPTH => self.queue.len() as u32,
            REG_Q_PUSH => 0,
            REG_ERR_CODE => self.error.map_or(0, SimtError::code),
            REG_SHARED_SIZE => self.shared_bytes as u32,
            REG_WARPS => WARPS,
            REG_LANES => WARP_LANES as u32,
            REG_ABI_VERSION => SIMT_ABI_VERSION,
            REG_KERNELS => KERNEL_COUNT,
            _ => {
                return Err(FabricError::BadAccess {
                    addr: self.base.saturating_add(offset),
                    width,
                    write: false,
                });
            }
        };
        Ok(u64::from(value))
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        if width != 4 || !offset.is_multiple_of(4) || offset + 4 > self.size {
            return Err(FabricError::BadAccess {
                addr: self.base.saturating_add(offset),
                width,
                write: true,
            });
        }
        let value = value as u32;
        match offset {
            REG_CTRL => {
                if value & !CTRL_RESET != 0 {
                    return Err(FabricError::BadAccess {
                        addr: self.base.saturating_add(offset),
                        width,
                        write: true,
                    });
                }
                if value & CTRL_RESET != 0 {
                    self.reset();
                }
            }
            REG_STATUS => {
                if value & !(STATUS_DONE | STATUS_ERROR) != 0 {
                    return Err(FabricError::BadAccess {
                        addr: self.base.saturating_add(offset),
                        width,
                        write: true,
                    });
                }
                if value & STATUS_DONE != 0 {
                    self.done_pending = false;
                }
                if value & STATUS_ERROR != 0 && self.error.is_some() {
                    // A fault cleared the pending queue but left its abandoned IDs in the
                    // timeline; clear the timeline with the error so recovered state stays
                    // checkpointable (pending == queue length).
                    self.error = None;
                    self.queue.reset();
                }
            }
            REG_Q_KIND => self.stage[0] = value,
            REG_Q_ARG0 => self.stage[1] = value,
            REG_Q_ARG1 => self.stage[2] = value,
            REG_Q_ARG2 => self.stage[3] = value,
            REG_Q_ARG3 => self.stage[4] = value,
            REG_Q_ARG4 => self.stage[5] = value,
            REG_Q_PUSH => {
                if value != 1 {
                    return Err(FabricError::BadAccess {
                        addr: self.base.saturating_add(offset),
                        width,
                        write: true,
                    });
                }
                match self.command_from_stage() {
                    Ok(command) => {
                        let _ = self.push_command(command);
                    }
                    Err(error) => self.fault(error),
                }
            }
            _ => {
                return Err(FabricError::BadAccess {
                    addr: self.base.saturating_add(offset),
                    width,
                    write: true,
                });
            }
        }
        Ok(())
    }

    fn tick(&mut self, _ticks: u64) {
        self.step_quantum();
    }

    fn take_dma(&mut self) -> Option<DmaRequest> {
        self.pending_request.take()
    }

    fn complete_dma(&mut self, request: DmaRequest, data: Vec<u8>) -> Result<(), FabricError> {
        let Some(active) = self.active.take() else {
            return Err(FabricError::BadAccess {
                addr: request.addr,
                width: request.bytes.len().min(u32::MAX as usize) as u32,
                write: request.write,
            });
        };
        self.pending_request = None;
        match active.command {
            Command::DmaIn { .. } => self.finish_dma_in(active, request, data),
            Command::DmaOut { .. } => self.finish_dma_out(active, request, data),
            _ => {
                self.fault(SimtError::InvalidCommand);
                Ok(())
            }
        }
    }
}

fn encode_command(out: &mut Vec<u8>, command: &Command) {
    out.extend_from_slice(&command.kind_tag().to_le_bytes());
    match command {
        Command::DmaIn {
            shared,
            shared_offset,
            len,
        }
        | Command::DmaOut {
            shared_offset,
            shared,
            len,
        } => {
            out.extend_from_slice(&shared.to_le_bytes());
            out.extend_from_slice(&shared_offset.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
        }
        Command::Run {
            kernel,
            x_offset,
            y_offset,
            out_offset,
        } => {
            out.extend_from_slice(&kernel.to_le_bytes());
            out.extend_from_slice(&x_offset.to_le_bytes());
            out.extend_from_slice(&y_offset.to_le_bytes());
            out.extend_from_slice(&out_offset.to_le_bytes());
        }
        Command::Fence { target } => out.extend_from_slice(&target.to_le_bytes()),
    }
}

struct StateReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> StateReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], SimtError> {
        let end = self.pos.checked_add(len).ok_or(SimtError::StateCorrupt)?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or(SimtError::StateCorrupt)?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, SimtError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, SimtError> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| SimtError::StateCorrupt)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, SimtError> {
        let bytes: [u8; 8] = self
            .take(8)?
            .try_into()
            .map_err(|_| SimtError::StateCorrupt)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn finish(self) -> Result<(), SimtError> {
        if self.pos != self.bytes.len() {
            return Err(SimtError::StateCorrupt);
        }
        Ok(())
    }
}

fn decode_command(r: &mut StateReader<'_>) -> Result<Command, SimtError> {
    let kind = r.u32()?;
    match kind {
        KIND_DMA_IN | KIND_DMA_OUT => {
            let shared = r.u64()?;
            let shared_offset = r.u32()?;
            let len = r.u32()?;
            if kind == KIND_DMA_IN {
                Ok(Command::DmaIn {
                    shared,
                    shared_offset,
                    len,
                })
            } else {
                Ok(Command::DmaOut {
                    shared_offset,
                    shared,
                    len,
                })
            }
        }
        KIND_RUN => Ok(Command::Run {
            kernel: r.u32()?,
            x_offset: r.u32()?,
            y_offset: r.u32()?,
            out_offset: r.u32()?,
        }),
        KIND_FENCE => Ok(Command::Fence { target: r.u64()? }),
        _ => Err(SimtError::StateCorrupt),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARED_BASE: u64 = 0x8000_0000;
    const X_ADDR: u64 = 0x8000_1000;
    const Y_ADDR: u64 = 0x8000_2000;
    const OUT_ADDR: u64 = 0x8000_3000;

    fn push_all(device: &mut SimtDevice, commands: &[Command]) {
        for command in commands {
            device.push_command(command.clone()).expect("valid command");
        }
    }

    fn load_inputs(shared: &mut [u8]) {
        let x_off = (X_ADDR - SHARED_BASE) as usize;
        let y_off = (Y_ADDR - SHARED_BASE) as usize;
        for lane in 0..8 {
            shared[x_off + lane * 4..x_off + lane * 4 + 4]
                .copy_from_slice(&WORKLOAD_X[lane].to_le_bytes());
            shared[y_off + lane * 4..y_off + lane * 4 + 4]
                .copy_from_slice(&WORKLOAD_Y[lane].to_le_bytes());
        }
    }

    fn service_step(device: &mut SimtDevice, shared: &mut [u8]) {
        device.step_quantum();
        if let Some(request) = device.take_dma() {
            let start = (request.addr - SHARED_BASE) as usize;
            let len = request.bytes.len();
            let data = if request.write {
                shared[start..start + len].copy_from_slice(&request.bytes);
                request.bytes.clone()
            } else {
                shared[start..start + len].to_vec()
            };
            device.complete_dma(request, data).unwrap();
        }
    }

    #[test]
    fn golden_workload_matches_expected_checksum() {
        let (out, checksum) = golden_workload(&WORKLOAD_X, &WORKLOAD_Y);
        assert_eq!(&out[..8], &WORKLOAD_MAC_OUT);
        assert_eq!(out[8], WORKLOAD_DOT);
        assert_eq!(out, WORKLOAD_OUT);
        assert_eq!(checksum, WORKLOAD_EXPECTED_CHECKSUM);
        let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(fnv1a64(&bytes), checksum);
    }

    #[test]
    fn warp_interpreter_executes_fixed_kernels_lockstep() {
        let mut tcm = Tcm::new(4096).unwrap();
        for lane in 0..8 {
            tcm.write_accel(lane as u64 * 4, &WORKLOAD_X[lane].to_le_bytes())
                .unwrap();
            tcm.write_accel(32 + lane as u64 * 4, &WORKLOAD_Y[lane].to_le_bytes())
                .unwrap();
        }
        let mac = run_kernel(&mut tcm, Kernel::VecMac, 0, 32, 64).unwrap();
        assert_eq!(mac.barriers(), 0);
        assert_eq!(mac.reg(0, 0), Some(1));
        assert_eq!(mac.reg(1, 7), Some(16));
        assert_eq!(mac.reg(2, 0), Some(10));
        let mut out = [0u32; 8];
        for (lane, slot) in out.iter_mut().enumerate() {
            let bytes = tcm.read_accel(64 + lane as u64 * 4, 4).unwrap();
            *slot = u32::from_le_bytes(bytes.try_into().unwrap());
        }
        assert_eq!(out, WORKLOAD_MAC_OUT);
        let dot = run_kernel(&mut tcm, Kernel::DotReduce, 0, 32, 96).unwrap();
        assert_eq!(dot.barriers(), 1);
        assert_eq!(dot.reg(2, 0), Some(WORKLOAD_DOT));
        let result = tcm.read_accel(96, 4).unwrap();
        assert_eq!(u32::from_le_bytes(result.try_into().unwrap()), WORKLOAD_DOT);
        assert_eq!(Kernel::VecMac.name(), "vec_mac");
        assert_eq!(Kernel::DotReduce.name(), "dot_reduce");
    }

    #[test]
    fn queue_is_bounded_ordered_and_fences_are_validated() {
        let mut queue = CommandQueue::new(2);
        let dma = Command::DmaIn {
            shared: X_ADDR,
            shared_offset: 0,
            len: 32,
        };
        assert_eq!(queue.push(dma.clone(), 4096), Ok(0));
        assert_eq!(queue.push(dma.clone(), 4096), Ok(1));
        assert_eq!(queue.push(dma.clone(), 4096), Err(SimtError::QueueFull));
        let mut queue = CommandQueue::default();
        assert_eq!(
            queue.push(Command::Fence { target: 3 }, 4096),
            Err(SimtError::FenceTargetAhead)
        );
        for i in 0..3 {
            assert_eq!(queue.push(dma.clone(), 4096), Ok(i));
        }
        assert_eq!(queue.push(Command::Fence { target: 3 }, 4096), Ok(3));
        for _ in 0..3 {
            queue.pop();
            queue.complete().unwrap();
        }
        let fence = queue.pop().unwrap();
        assert_eq!(fence.command, Command::Fence { target: 3 });
        queue.note_fence(3).unwrap();
        queue.complete().unwrap();
        assert_eq!(queue.timeline().issued(), 4);
        assert_eq!(queue.timeline().completed(), 4);
        assert_eq!(queue.timeline().fences(), 1);
        assert!(queue.pop().is_none());
    }

    #[test]
    fn command_validation_fails_closed() {
        assert_eq!(
            Command::DmaIn {
                shared: X_ADDR,
                shared_offset: 0,
                len: 0
            }
            .validate(0, 4096),
            Err(SimtError::InvalidLength)
        );
        assert_eq!(
            Command::DmaIn {
                shared: X_ADDR + 1,
                shared_offset: 0,
                len: 4
            }
            .validate(0, 4096),
            Err(SimtError::Misaligned)
        );
        assert_eq!(
            Command::DmaOut {
                shared_offset: 4092,
                shared: OUT_ADDR,
                len: 8
            }
            .validate(0, 4096),
            Err(SimtError::SharedOutOfRange)
        );
        assert_eq!(
            Command::Run {
                kernel: 9,
                x_offset: 0,
                y_offset: 32,
                out_offset: 64
            }
            .validate(0, 4096),
            Err(SimtError::UnsupportedKernel)
        );
        assert_eq!(
            Command::Run {
                kernel: Kernel::VecMac.tag(),
                x_offset: 2,
                y_offset: 32,
                out_offset: 64
            }
            .validate(0, 4096),
            Err(SimtError::Misaligned)
        );
        assert_eq!(
            Command::Run {
                kernel: Kernel::VecMac.tag(),
                x_offset: 0,
                y_offset: 32,
                out_offset: 4068
            }
            .validate(0, 4096),
            Err(SimtError::SharedOutOfRange)
        );
    }

    #[test]
    fn workload_dma_events_and_state_replay_identically() {
        let run_once = |record: bool| -> (Vec<Event>, Vec<u8>, Vec<u8>) {
            let mut device = SimtDevice::new(0x103000, DEFAULT_WINDOW_SIZE, 4096).unwrap();
            let mut shared = vec![0u8; 0x4000];
            load_inputs(&mut shared);
            push_all(&mut device, &workload_commands(X_ADDR, Y_ADDR, OUT_ADDR));
            assert_eq!(device.queue().len(), 6);
            let mut trace = ir::EventTrace::new();
            for _ in 0..12 {
                service_step(&mut device, &mut shared);
                if record {
                    device.drain_events(Some(&mut trace));
                } else {
                    device.drain_events(None);
                }
            }
            assert_eq!(device.error(), None);
            assert_eq!(device.timeline().issued(), 6);
            assert_eq!(device.timeline().completed(), 6);
            assert_eq!(device.timeline().fences(), 1);
            assert!(device.queue().is_empty());
            assert_eq!(device.shared().owner(), TcmOwner::Accelerator);
            assert_eq!(device.status() & STATUS_ERROR, 0);
            assert_eq!(device.status() & STATUS_DONE, STATUS_DONE);
            let out_off = (OUT_ADDR - SHARED_BASE) as usize;
            let got = shared[out_off..out_off + 36].to_vec();
            assert_eq!(fnv1a64(&got), WORKLOAD_EXPECTED_CHECKSUM);
            let mut state = Vec::new();
            device.encode_state(&mut state).unwrap();
            (trace.into_events(), state, got)
        };
        let (events_a, state_a, out_a) = run_once(true);
        let (events_b, state_b, out_b) = run_once(true);
        assert_eq!(out_a, out_b);
        assert_eq!(events_a, events_b);
        assert_eq!(state_a, state_b);
        assert_eq!(
            out_a,
            WORKLOAD_OUT
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>()
        );
        assert!(events_a.iter().all(|event| {
            event.domain().kind == ir::DomainKind::Accelerator
                && event.domain() == DomainTag::accelerator(SIMT_DMA_ID)
        }));
        assert!(events_a.iter().any(|event| {
            matches!(event, Event::Access(a) if a.kind == AccessKind::Load && a.attrs == MemoryAttrs::ram())
        }));
        assert!(events_a.iter().any(|event| {
            matches!(event, Event::Access(a) if a.kind == AccessKind::Store && a.attrs == MemoryAttrs::ram())
        }));
        assert!(events_a.iter().any(|event| {
            matches!(event, Event::Access(a) if a.kind == AccessKind::Store && a.attrs.device)
        }));
        assert_eq!(
            events_a
                .iter()
                .filter(|event| matches!(event, Event::Commit(_)))
                .count(),
            6
        );

        // Split/resume after the two DMA-in commands reproduces the uninterrupted state.
        let mut split = SimtDevice::new(0x103000, DEFAULT_WINDOW_SIZE, 4096).unwrap();
        let mut shared = vec![0u8; 0x4000];
        load_inputs(&mut shared);
        push_all(&mut split, &workload_commands(X_ADDR, Y_ADDR, OUT_ADDR));
        for _ in 0..2 {
            service_step(&mut split, &mut shared);
            split.drain_events(None);
        }
        let mid = {
            let mut state = Vec::new();
            split.encode_state(&mut state).unwrap();
            state
        };
        let mut restored = SimtDevice::new(0x103000, DEFAULT_WINDOW_SIZE, 4096).unwrap();
        restored.restore_state(&mid).unwrap();
        for _ in 0..10 {
            service_step(&mut restored, &mut shared);
            restored.drain_events(None);
        }
        let mut restored_state = Vec::new();
        restored.encode_state(&mut restored_state).unwrap();
        assert_eq!(restored_state, state_a);
    }

    #[test]
    fn faults_are_fail_closed_and_reset_recovers() {
        let mut device = SimtDevice::new(0x103000, DEFAULT_WINDOW_SIZE, 4096).unwrap();
        device
            .push_command(Command::DmaIn {
                shared: X_ADDR,
                shared_offset: 0,
                len: 4,
            })
            .unwrap();
        device.step_quantum();
        let request = device.take_dma().unwrap();
        device.complete_dma(request, Vec::new()).unwrap();
        assert_eq!(device.error(), Some(SimtError::DmaFault));
        assert_eq!(device.status() & STATUS_ERROR, STATUS_ERROR);
        assert_eq!(device.status() >> 8, SimtError::DmaFault.code());
        assert_eq!(device.shared().owner(), TcmOwner::Accelerator);
        assert!(device.queue().is_empty());
        assert!(device.push_command(Command::Fence { target: 0 }).is_err());
        let mut state = Vec::new();
        device.encode_state(&mut state).unwrap();
        let mut restored = SimtDevice::new(0x103000, DEFAULT_WINDOW_SIZE, 4096).unwrap();
        restored.restore_state(&state).unwrap();
        assert_eq!(restored.error(), Some(SimtError::DmaFault));
        // STATUS.ERROR W1C clears the error and abandoned timeline IDs so a recovered
        // device checkpoints cleanly.
        restored
            .write(REG_STATUS, 4, u64::from(STATUS_ERROR))
            .unwrap();
        assert_eq!(restored.error(), None);
        assert_eq!(restored.timeline().issued(), 0);
        assert_eq!(restored.timeline().completed(), 0);
        assert!(restored.push_command(Command::Fence { target: 0 }).is_ok());
        restored.step_quantum();
        assert_eq!(restored.timeline().issued(), 1);
        assert_eq!(restored.timeline().completed(), 1);
        let mut recovered_state = Vec::new();
        restored.encode_state(&mut recovered_state).unwrap();
        let mut recovered = SimtDevice::new(0x103000, DEFAULT_WINDOW_SIZE, 4096).unwrap();
        recovered.restore_state(&recovered_state).unwrap();
        // MMIO reset clears the error and accepts commands again.
        recovered.write(REG_CTRL, 4, u64::from(CTRL_RESET)).unwrap();
        assert_eq!(recovered.error(), None);
        assert_eq!(recovered.timeline().issued(), 0);
        assert!(recovered.push_command(Command::Fence { target: 0 }).is_ok());
    }

    #[test]
    fn incoming_dma_mismatched_completion_faults() {
        for case in 0..3 {
            let mut device = SimtDevice::new(0x103000, DEFAULT_WINDOW_SIZE, 4096).unwrap();
            device
                .push_command(Command::DmaIn {
                    shared: X_ADDR,
                    shared_offset: 0,
                    len: 4,
                })
                .unwrap();
            device.step_quantum();
            let mut request = device.take_dma().unwrap();
            match case {
                0 => request.addr += 4,
                1 => request.write = true,
                _ => request.bytes.clear(),
            }
            device.complete_dma(request, vec![0xAA; 4]).unwrap();
            assert_eq!(device.error(), Some(SimtError::DmaFault));
            assert_eq!(device.shared().owner(), TcmOwner::Accelerator);
            assert!(device.queue().is_empty());
        }
    }

    #[test]
    fn malformed_state_payloads_fail_closed() {
        let mut device = SimtDevice::new(0x103000, 0x1000, 4096).unwrap();
        let mut state = Vec::new();
        device.encode_state(&mut state).unwrap();
        let mut bad = state.clone();
        bad[0] ^= 1;
        assert_eq!(device.restore_state(&bad), Err(SimtError::StateVersion));
        let mut bad = state.clone();
        bad.pop();
        assert_eq!(device.restore_state(&bad), Err(SimtError::StateCorrupt));
        let mut bad = state.clone();
        bad.push(0);
        assert_eq!(device.restore_state(&bad), Err(SimtError::StateCorrupt));
        // A quiescent checkpoint can never have DMA-owned shared memory; owner byte 1 is
        // rejected rather than restoring a device that later faults with SharedOwnership.
        let mut bad = state.clone();
        bad[89] = 1;
        assert_eq!(device.restore_state(&bad), Err(SimtError::StateCorrupt));
        assert!(device.restore_state(&state).is_ok());
    }

    #[test]
    fn optional_reference_probe_skips_when_absent() {
        let Some(probe) = std::env::var_os("SIM_SIMT_PROBE") else {
            return;
        };
        let output = std::process::Command::new(probe)
            .arg(WORKLOAD_NAME)
            .output()
            .expect("run SIM_SIMT_PROBE");
        assert!(
            output.status.success(),
            "probe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = format!("{} 0x{:016x}", WORKLOAD_NAME, WORKLOAD_EXPECTED_CHECKSUM);
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
    }
}
