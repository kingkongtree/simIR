// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic NPU accelerator execution domain (ACC-01, ADR 0036; ACC-02 matrix tile
//! submodule, ADR 0037).
//!
//! This leaf crate owns the typed accelerator contract and the concrete CoreMini-style
//! vertical slice used by the `virt-accel` board: a bounded command queue with mailbox
//! registers, an executable/dispatch descriptor, two device-local TCM regions (ITCM/DTCM)
//! with explicit ownership, a two-phase DMA engine using fabric's `DmaRequest` hooks, an
//! integer vector MAC unit, timeline/fence counters, and an additive matrix tile submodule
//! (`matrix`, 16 `mt` tiles, INT8/BF16/FP32 integer soft-float GEMM/transpose/streaming).
//! It never spawns host threads, reads wall-clock time, or uses host floating point.
//!
//! Determinism contract: the machine scheduler calls [`NpuDevice::tick`] once per machine
//! dispatch (one deterministic quantum). A quantum advances at most one queued command;
//! DMA commands issue one fabric `DmaRequest` whose completion is processed by the same
//! machine tick. The same schedule therefore produces the same event stream, state and
//! checksum. Accelerator observation events reuse the typed `ir` event envelope with
//! `DomainKind::Accelerator` and `DomainTag::accelerator(0)`.
#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::fmt;

use fabric::{Device, DmaRequest, FabricError, Tcm, TcmError, TcmOwner, TcmSnapshot};
use ir::Effects;
use ir::event::{AccessEvent, AccessKind, CommitEvent, DomainTag, Event, EventSink, MemoryAttrs};
use isa::{Instruction, Op, RawInsn};

pub mod matrix;
pub use matrix::{
    ElemType, MATRIX_ABI_VERSION, MATRIX_TILES, MAX_MATRIX_DIM, Tile, TileConfig, transpose_tile,
};

/// Version of the accelerator state payload carried inside the checkpoint devices section.
/// Version 2 appends the ACC-02 matrix tile state; version 1 payloads fail closed.
pub const ACCEL_STATE_VERSION: u32 = 2;
/// Stable accelerator ABI reported by the mailbox and bound to the board identity.
pub const ACCEL_ABI_VERSION: u32 = 1;
/// Stable DMA/instance id used in accelerator `DomainTag`s.
pub const ACCEL_DMA_ID: u16 = 0;
/// Bounded command queue depth (matches the Coral NPU 8-entry command-queue vocabulary).
pub const QUEUE_DEPTH: usize = 8;
/// Maximum vector lanes per `VecMac` dispatch.
pub const MAX_LANES: u32 = 8;
/// Maximum bytes in one DMA command.
pub const DMA_MAX_BYTES: u32 = 256;
/// Default per-region TCM size in bytes.
pub const DEFAULT_TCM_BYTES: u64 = 4096;
/// Maximum per-region TCM size enforced by the fabric TCM contract.
pub const TCM_MAX_BYTES: u64 = fabric::TCM_MAX_BYTES;
/// Default accelerator MMIO window size in bytes.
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
pub const REG_TCM_SIZE: u64 = 0x3c;
pub const REG_MAX_LANES: u64 = 0x40;
pub const REG_ABI_VERSION: u64 = 0x44;
/// ACC-02 matrix submodule registers (selected-tile configuration and capabilities).
pub const REG_MATRIX_TILES: u64 = 0x48;
pub const REG_MATRIX_MAX_DIM: u64 = 0x4c;
pub const REG_MATRIX_TILE: u64 = 0x50;
pub const REG_MATRIX_MTYPE: u64 = 0x54;
pub const REG_MATRIX_ROWS: u64 = 0x58;
pub const REG_MATRIX_COLS: u64 = 0x5c;
pub const REG_MATRIX_CONFIGURED: u64 = 0x60;
pub const REG_MATRIX_ABI_VERSION: u64 = 0x64;
/// Minimum accelerator MMIO window covering the ACC-01 mailbox and ACC-02 matrix registers.
pub const MIN_WINDOW_SIZE: u64 = 0x68;

/// `CTRL` write bit: reset queue/timeline/TCM/staging/error state.
pub const CTRL_RESET: u32 = 1;
/// `STATUS` bits (write-1-to-clear for `DONE` and `ERROR`).
pub const STATUS_BUSY: u32 = 1;
pub const STATUS_DONE: u32 = 2;
pub const STATUS_ERROR: u32 = 4;

/// Command kind tags used by the mailbox and checkpoint encoding.
pub const KIND_DMA_IN: u32 = 1;
pub const KIND_DMA_OUT: u32 = 2;
pub const KIND_VEC_MAC: u32 = 3;
pub const KIND_FENCE: u32 = 4;
pub const KIND_MAT_LOAD: u32 = 5;
pub const KIND_MAT_STORE: u32 = 6;
pub const KIND_MAT_MUL: u32 = 7;
pub const KIND_MAT_TRANSPOSE: u32 = 8;

/// Typed accelerator errors with stable status/checkpoint codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccelError {
    QueueFull,
    InvalidCommand,
    InvalidLength,
    Misaligned,
    TcmOutOfRange,
    TcmOwnership,
    DmaFault,
    FenceTargetAhead,
    UnsupportedOp,
    InvalidTcm,
    StateVersion,
    StateCorrupt,
    InvalidTile,
    TileShape,
    TileUnconfigured,
    TileTypeMismatch,
    MatrixRange,
    InvalidStride,
    TileOverlap,
}

impl AccelError {
    pub const fn code(self) -> u32 {
        match self {
            Self::QueueFull => 1,
            Self::InvalidCommand => 2,
            Self::InvalidLength => 3,
            Self::Misaligned => 4,
            Self::TcmOutOfRange => 5,
            Self::TcmOwnership => 6,
            Self::DmaFault => 7,
            Self::FenceTargetAhead => 8,
            Self::UnsupportedOp => 9,
            Self::InvalidTcm => 10,
            Self::StateVersion => 11,
            Self::StateCorrupt => 12,
            Self::InvalidTile => 13,
            Self::TileShape => 14,
            Self::TileUnconfigured => 15,
            Self::TileTypeMismatch => 16,
            Self::MatrixRange => 17,
            Self::InvalidStride => 18,
            Self::TileOverlap => 19,
        }
    }

    pub const fn from_code(code: u32) -> Option<Self> {
        Some(match code {
            1 => Self::QueueFull,
            2 => Self::InvalidCommand,
            3 => Self::InvalidLength,
            4 => Self::Misaligned,
            5 => Self::TcmOutOfRange,
            6 => Self::TcmOwnership,
            7 => Self::DmaFault,
            8 => Self::FenceTargetAhead,
            9 => Self::UnsupportedOp,
            10 => Self::InvalidTcm,
            11 => Self::StateVersion,
            12 => Self::StateCorrupt,
            13 => Self::InvalidTile,
            14 => Self::TileShape,
            15 => Self::TileUnconfigured,
            16 => Self::TileTypeMismatch,
            17 => Self::MatrixRange,
            18 => Self::InvalidStride,
            19 => Self::TileOverlap,
            _ => return None,
        })
    }
}

impl fmt::Display for AccelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?} (code {})", self.code())
    }
}

impl std::error::Error for AccelError {}

fn map_tcm(error: TcmError) -> AccelError {
    match error {
        TcmError::InvalidSize(_) | TcmError::OutOfRange { .. } => AccelError::TcmOutOfRange,
        TcmError::Misaligned { .. } => AccelError::Misaligned,
        TcmError::Ownership { .. } => AccelError::TcmOwnership,
        TcmError::Backing(_) => AccelError::DmaFault,
    }
}

/// Device-local TCM region selector (ITCM for operands, DTCM for outputs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcmId {
    Itcm,
    Dtcm,
}

impl TcmId {
    pub const fn index(self) -> usize {
        match self {
            Self::Itcm => 0,
            Self::Dtcm => 1,
        }
    }

    pub const fn from_u32(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Itcm),
            1 => Some(Self::Dtcm),
            _ => None,
        }
    }
}

/// Integer vector unit operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AluOp {
    Add,
    Mul,
    Mac,
}

impl AluOp {
    pub const fn from_u32(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Add),
            1 => Some(Self::Mul),
            2 => Some(Self::Mac),
            _ => None,
        }
    }

    pub const fn tag(self) -> u32 {
        match self {
            Self::Add => 0,
            Self::Mul => 1,
            Self::Mac => 2,
        }
    }

    /// Wrapping 32-bit lane operation; `Mac` computes `a * b + a`.
    pub const fn apply(self, a: u32, b: u32) -> u32 {
        match self {
            Self::Add => a.wrapping_add(b),
            Self::Mul => a.wrapping_mul(b),
            Self::Mac => a.wrapping_mul(b).wrapping_add(a),
        }
    }
}

/// One typed accelerator command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    DmaIn {
        shared: u64,
        tcm: TcmId,
        tcm_offset: u32,
        len: u32,
    },
    DmaOut {
        tcm: TcmId,
        tcm_offset: u32,
        shared: u64,
        len: u32,
    },
    VecMac {
        a_tcm_offset: u32,
        b_tcm_offset: u32,
        out_tcm_offset: u32,
        op: AluOp,
        lanes: u32,
    },
    MatLoad {
        tile: u32,
        dtcm_offset: u32,
        stride: u32,
    },
    MatStore {
        tile: u32,
        dtcm_offset: u32,
        stride: u32,
    },
    MatMul {
        a: u32,
        b: u32,
        c: u32,
        flags: u32,
    },
    MatTranspose {
        src: u32,
        dst: u32,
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
            Self::VecMac { .. } => KIND_VEC_MAC,
            Self::MatLoad { .. } => KIND_MAT_LOAD,
            Self::MatStore { .. } => KIND_MAT_STORE,
            Self::MatMul { .. } => KIND_MAT_MUL,
            Self::MatTranspose { .. } => KIND_MAT_TRANSPOSE,
            Self::Fence { .. } => KIND_FENCE,
        }
    }

    /// Validate geometry and the fence target against the number of previously issued
    /// commands. `tcm_bytes` is the per-region TCM size.
    pub fn validate(&self, issued_before: u64, tcm_bytes: u64) -> Result<(), AccelError> {
        match self {
            Self::DmaIn {
                shared,
                tcm,
                tcm_offset,
                len,
            }
            | Self::DmaOut {
                shared,
                tcm,
                tcm_offset,
                len,
            } => {
                if *len == 0 || *len > DMA_MAX_BYTES {
                    return Err(AccelError::InvalidLength);
                }
                if !len.is_multiple_of(4) {
                    return Err(AccelError::Misaligned);
                }
                if !shared.is_multiple_of(4) || !tcm_offset.is_multiple_of(4) {
                    return Err(AccelError::Misaligned);
                }
                if u64::from(*tcm_offset) + u64::from(*len) > tcm_bytes {
                    return Err(AccelError::TcmOutOfRange);
                }
                let _ = tcm.index();
                Ok(())
            }
            Self::VecMac {
                a_tcm_offset,
                b_tcm_offset,
                out_tcm_offset,
                op: _,
                lanes,
            } => {
                if *lanes == 0 || *lanes > MAX_LANES {
                    return Err(AccelError::InvalidLength);
                }
                let bytes = u64::from(*lanes) * 4;
                for offset in [a_tcm_offset, b_tcm_offset, out_tcm_offset] {
                    if !offset.is_multiple_of(4) {
                        return Err(AccelError::Misaligned);
                    }
                    if u64::from(*offset) + bytes > tcm_bytes {
                        return Err(AccelError::TcmOutOfRange);
                    }
                }
                Ok(())
            }
            Self::MatLoad {
                tile,
                dtcm_offset,
                stride,
            }
            | Self::MatStore {
                tile,
                dtcm_offset,
                stride,
            } => {
                if *tile as usize >= MATRIX_TILES {
                    return Err(AccelError::InvalidTile);
                }
                if !dtcm_offset.is_multiple_of(4) {
                    return Err(AccelError::Misaligned);
                }
                if *stride == 0 || !stride.is_multiple_of(4) {
                    return Err(AccelError::InvalidStride);
                }
                if u64::from(*dtcm_offset) >= tcm_bytes {
                    return Err(AccelError::MatrixRange);
                }
                Ok(())
            }
            Self::MatMul { a, b, c, flags } => {
                if *a as usize >= MATRIX_TILES
                    || *b as usize >= MATRIX_TILES
                    || *c as usize >= MATRIX_TILES
                {
                    return Err(AccelError::InvalidTile);
                }
                if *c == *a || *c == *b {
                    return Err(AccelError::TileOverlap);
                }
                if *flags & !3 != 0 {
                    return Err(AccelError::InvalidCommand);
                }
                Ok(())
            }
            Self::MatTranspose { src, dst } => {
                if *src as usize >= MATRIX_TILES || *dst as usize >= MATRIX_TILES {
                    return Err(AccelError::InvalidTile);
                }
                if src == dst {
                    return Err(AccelError::TileOverlap);
                }
                Ok(())
            }
            Self::Fence { target } => {
                if *target > issued_before {
                    return Err(AccelError::FenceTargetAhead);
                }
                Ok(())
            }
        }
    }
}

/// Executable descriptor (HAL-executable analogue): stable id, vector op and lane limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Executable {
    pub id: u32,
    pub op: AluOp,
    pub max_lanes: u32,
}

/// The vertical-slice executable: 8-lane integer MAC over ITCM operands into DTCM.
pub const EXEC_MAC8: Executable = Executable {
    id: 1,
    op: AluOp::Mac,
    max_lanes: MAX_LANES,
};

/// Dispatch descriptor (HAL-dispatch analogue) lowered to a typed [`Command`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dispatch {
    pub executable_id: u32,
    pub lanes: u32,
    pub a_itcm: u32,
    pub b_itcm: u32,
    pub out_dtcm: u32,
}

impl Dispatch {
    pub fn to_command(self, executable: &Executable) -> Result<Command, AccelError> {
        if self.executable_id != executable.id {
            return Err(AccelError::InvalidCommand);
        }
        if self.lanes == 0 || self.lanes > executable.max_lanes || self.lanes > MAX_LANES {
            return Err(AccelError::InvalidLength);
        }
        Ok(Command::VecMac {
            a_tcm_offset: self.a_itcm,
            b_tcm_offset: self.b_itcm,
            out_tcm_offset: self.out_dtcm,
            op: executable.op,
            lanes: self.lanes,
        })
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

    pub(crate) fn complete(&mut self) -> Result<(), AccelError> {
        if self.completed >= self.issued {
            return Err(AccelError::InvalidCommand);
        }
        self.completed = self.completed.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn note_fence(&mut self, target: u64) -> Result<(), AccelError> {
        if target > self.completed {
            return Err(AccelError::FenceTargetAhead);
        }
        self.fences = self.fences.wrapping_add(1);
        Ok(())
    }

    fn from_parts(issued: u64, completed: u64, fences: u64) -> Result<Self, AccelError> {
        if completed > issued || fences > completed {
            return Err(AccelError::StateCorrupt);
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
    pub fn push(&mut self, command: Command, tcm_bytes: u64) -> Result<u64, AccelError> {
        if self.entries.len() >= self.capacity {
            return Err(AccelError::QueueFull);
        }
        command.validate(self.timeline.issued(), tcm_bytes)?;
        let id = self.timeline.issue();
        self.entries.push_back(QueuedCommand { id, command });
        Ok(id)
    }

    pub fn pop(&mut self) -> Option<QueuedCommand> {
        self.entries.pop_front()
    }

    pub(crate) fn complete(&mut self) -> Result<(), AccelError> {
        self.timeline.complete()
    }

    pub(crate) fn note_fence(&mut self, target: u64) -> Result<(), AccelError> {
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
    ) -> Result<Self, AccelError> {
        if entries.len() > capacity {
            return Err(AccelError::StateCorrupt);
        }
        Ok(Self {
            entries,
            timeline,
            capacity,
        })
    }
}

/// Stable scenario name for the ACC-01 NPU workload.
pub const WORKLOAD_NAME: &str = "npu_mac8";
pub const WORKLOAD_A: [u32; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
pub const WORKLOAD_B: [u32; 8] = [9, 10, 11, 12, 13, 14, 15, 16];
pub const WORKLOAD_OUT: [u32; 8] = [10, 22, 36, 52, 70, 90, 112, 136];
/// FNV-1a 64-bit checksum of `WORKLOAD_OUT` in little-endian byte order.
pub const WORKLOAD_EXPECTED_CHECKSUM: u64 = 0x6ccd_d995_19df_c92d;

/// FNV-1a 64-bit digest used by the golden model and guests.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Golden reference for the workload (integer-only, independent of the device model).
pub fn golden_workload(a: &[u32; 8], b: &[u32; 8]) -> ([u32; 8], u64) {
    let mut out = [0u32; 8];
    for lane in 0..8 {
        out[lane] = AluOp::Mac.apply(a[lane], b[lane]);
    }
    let mut bytes = [0u8; 32];
    for (lane, value) in out.iter().enumerate() {
        bytes[lane * 4..lane * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    (out, fnv1a64(&bytes))
}

/// Canonical five-command workload: DMA in a/b to ITCM, 8-lane MAC to DTCM, DMA out,
/// then a fence over the four data commands.
pub fn workload_commands(a_addr: u64, b_addr: u64, out_addr: u64) -> [Command; 5] {
    [
        Command::DmaIn {
            shared: a_addr,
            tcm: TcmId::Itcm,
            tcm_offset: 0,
            len: 32,
        },
        Command::DmaIn {
            shared: b_addr,
            tcm: TcmId::Itcm,
            tcm_offset: 32,
            len: 32,
        },
        Command::VecMac {
            a_tcm_offset: 0,
            b_tcm_offset: 32,
            out_tcm_offset: 0,
            op: AluOp::Mac,
            lanes: 8,
        },
        Command::DmaOut {
            tcm: TcmId::Dtcm,
            tcm_offset: 0,
            shared: out_addr,
            len: 32,
        },
        Command::Fence { target: 4 },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveDma {
    id: u64,
    command: Command,
}

/// Concrete NPU device model: MMIO mailbox + queue + TCMs + DMA engine + vector MAC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpuDevice {
    base: u64,
    size: u64,
    tcm_bytes: u64,
    queue: CommandQueue,
    itcm: Tcm,
    dtcm: Tcm,
    tiles: [Tile; MATRIX_TILES],
    mat_tile: u32,
    /// Staged mailbox fields: `[kind, arg0, arg1, arg2, arg3, arg4]`.
    stage: [u32; 6],
    done_pending: bool,
    error: Option<AccelError>,
    cycles: u64,
    event_seq: u64,
    pending_request: Option<DmaRequest>,
    active: Option<ActiveDma>,
    events: Vec<Event>,
    /// Derived host-SIMD backend selected through the PERF-03 L2 tier + runtime probe;
    /// never serialized, default scalar keeps the L1 path unchanged.
    simd: hostsimd::Backend,
}

impl NpuDevice {
    pub fn new(base: u64, size: u64, tcm_bytes: u64) -> Result<Self, AccelError> {
        if size < MIN_WINDOW_SIZE || !size.is_multiple_of(4) || !base.is_multiple_of(4) {
            return Err(AccelError::InvalidCommand);
        }
        let itcm = Tcm::new(tcm_bytes).map_err(map_tcm)?;
        let dtcm = Tcm::new(tcm_bytes).map_err(map_tcm)?;
        Ok(Self {
            base,
            size,
            tcm_bytes,
            queue: CommandQueue::default(),
            itcm,
            dtcm,
            tiles: std::array::from_fn(|_| Tile::empty()),
            mat_tile: 0,
            stage: [0; 6],
            done_pending: false,
            error: None,
            cycles: 0,
            event_seq: 0,
            pending_request: None,
            active: None,
            events: Vec::new(),
            simd: hostsimd::Backend::Scalar,
        })
    }

    pub const fn tcm_bytes(&self) -> u64 {
        self.tcm_bytes
    }

    /// Enable/disable the derived host-SIMD integer kernels (L2 tier + runtime probe).
    /// Disabled or unsupported hosts keep the canonical scalar path.
    pub fn set_simd_enabled(&mut self, enabled: bool) {
        self.simd = if enabled {
            hostsimd::Backend::detect()
        } else {
            hostsimd::Backend::Scalar
        };
    }

    pub const fn simd_backend(&self) -> hostsimd::Backend {
        self.simd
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

    pub const fn error(&self) -> Option<AccelError> {
        self.error
    }

    pub fn itcm(&self) -> &Tcm {
        &self.itcm
    }

    pub fn dtcm(&self) -> &Tcm {
        &self.dtcm
    }

    pub fn tile(&self, index: usize) -> Option<&Tile> {
        self.tiles.get(index)
    }

    pub const fn selected_tile(&self) -> u32 {
        self.mat_tile
    }

    fn tcm(&self, id: TcmId) -> &Tcm {
        match id {
            TcmId::Itcm => &self.itcm,
            TcmId::Dtcm => &self.dtcm,
        }
    }

    fn tcm_mut(&mut self, id: TcmId) -> &mut Tcm {
        match id {
            TcmId::Itcm => &mut self.itcm,
            TcmId::Dtcm => &mut self.dtcm,
        }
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

    fn command_from_stage(&self) -> Result<Command, AccelError> {
        let [kind, arg0, arg1, arg2, arg3, arg4] = self.stage;
        let wide = u64::from(arg0) | (u64::from(arg1) << 32);
        match kind {
            KIND_DMA_IN => Ok(Command::DmaIn {
                shared: wide,
                tcm: TcmId::from_u32(arg4).ok_or(AccelError::InvalidTcm)?,
                tcm_offset: arg2,
                len: arg3,
            }),
            KIND_DMA_OUT => Ok(Command::DmaOut {
                shared: wide,
                tcm: TcmId::from_u32(arg4).ok_or(AccelError::InvalidTcm)?,
                tcm_offset: arg2,
                len: arg3,
            }),
            KIND_VEC_MAC => Ok(Command::VecMac {
                a_tcm_offset: arg0,
                b_tcm_offset: arg1,
                out_tcm_offset: arg2,
                op: AluOp::from_u32(arg3).ok_or(AccelError::UnsupportedOp)?,
                lanes: arg4,
            }),
            KIND_MAT_LOAD => Ok(Command::MatLoad {
                tile: arg0,
                dtcm_offset: arg1,
                stride: arg2,
            }),
            KIND_MAT_STORE => Ok(Command::MatStore {
                tile: arg0,
                dtcm_offset: arg1,
                stride: arg2,
            }),
            KIND_MAT_MUL => Ok(Command::MatMul {
                a: arg0,
                b: arg1,
                c: arg2,
                flags: arg3,
            }),
            KIND_MAT_TRANSPOSE => Ok(Command::MatTranspose {
                src: arg0,
                dst: arg1,
            }),
            KIND_FENCE => Ok(Command::Fence { target: wide }),
            _ => Err(AccelError::InvalidCommand),
        }
    }

    /// Validate and enqueue a typed command; a validation/queue error latches ERROR and
    /// clears the pending queue (fail-closed until reset or STATUS.ERROR W1C).
    pub fn push_command(&mut self, command: Command) -> Result<u64, AccelError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        match self.queue.push(command, self.tcm_bytes) {
            Ok(id) => Ok(id),
            Err(error) => {
                self.fault(error);
                Err(error)
            }
        }
    }

    fn fault(&mut self, error: AccelError) {
        self.error = Some(error);
        self.queue.clear();
        self.done_pending = false;
        self.pending_request = None;
        self.active = None;
        for tcm in [&mut self.itcm, &mut self.dtcm] {
            if tcm.owner() == TcmOwner::Dma {
                let _ = tcm.release_dma();
            }
        }
    }

    fn reset(&mut self) {
        self.queue.reset();
        for tcm in [&mut self.itcm, &mut self.dtcm] {
            if tcm.owner() == TcmOwner::Dma {
                let _ = tcm.release_dma();
            }
            let _ = tcm.zero();
        }
        self.tiles = std::array::from_fn(|_| Tile::empty());
        self.mat_tile = 0;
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
            domain: DomainTag::accelerator(ACCEL_DMA_ID),
        }));
    }

    fn emit_tcm_access(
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
            domain: DomainTag::accelerator(ACCEL_DMA_ID),
        }));
    }

    fn emit_commit(&mut self, id: u64, command: &Command) {
        let seq = self.event_seq;
        self.event_seq = self.event_seq.wrapping_add(1);
        let raw = 0xacc0_0000u32 | ((command.kind_tag() & 0xf) << 8) | ((id as u32) & 0xff);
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
            domain: DomainTag::accelerator(ACCEL_DMA_ID),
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
                tcm,
                tcm_offset: _,
                len,
            } => {
                let prepared = self.tcm_mut(*tcm).grant_dma().map_err(map_tcm);
                if let Err(error) = prepared {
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
                tcm,
                tcm_offset,
                shared,
                len,
            } => {
                let payload = match self.tcm_mut(*tcm).grant_dma().map_err(map_tcm) {
                    Ok(()) => self
                        .tcm(*tcm)
                        .dma_read(u64::from(*tcm_offset), u64::from(*len))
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
            Command::VecMac {
                a_tcm_offset,
                b_tcm_offset,
                out_tcm_offset,
                op,
                lanes,
            } => {
                let byte_len = u64::from(*lanes) * 4;
                let result = (|| -> Result<(), AccelError> {
                    let a = self
                        .itcm
                        .read_accel(u64::from(*a_tcm_offset), byte_len)
                        .map_err(map_tcm)?;
                    let b = self
                        .itcm
                        .read_accel(u64::from(*b_tcm_offset), byte_len)
                        .map_err(map_tcm)?;
                    let mut out = vec![0u8; byte_len as usize];
                    let simd_op = match op {
                        AluOp::Add => hostsimd::VecOp::Add,
                        AluOp::Mul => hostsimd::VecOp::Mul,
                        AluOp::Mac => hostsimd::VecOp::Madd,
                    };
                    // AluOp::Mac is a * b + a, i.e. Madd with the accumulator aliasing `a`.
                    let handled = !self.simd.is_scalar()
                        && hostsimd::vec_u32(simd_op, &a, &b, &a, &mut out, self.simd);
                    if !handled {
                        for lane in 0..*lanes as usize {
                            let av = u32::from_le_bytes(
                                a[lane * 4..lane * 4 + 4]
                                    .try_into()
                                    .map_err(|_| AccelError::StateCorrupt)?,
                            );
                            let bv = u32::from_le_bytes(
                                b[lane * 4..lane * 4 + 4]
                                    .try_into()
                                    .map_err(|_| AccelError::StateCorrupt)?,
                            );
                            out[lane * 4..lane * 4 + 4]
                                .copy_from_slice(&op.apply(av, bv).to_le_bytes());
                        }
                    }
                    self.dtcm
                        .write_accel(u64::from(*out_tcm_offset), &out)
                        .map_err(map_tcm)
                })();
                if let Err(error) = result {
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
            Command::MatLoad {
                tile,
                dtcm_offset,
                stride,
            } => {
                let result = (|| -> Result<(u32, u64), AccelError> {
                    let index = *tile as usize;
                    let tile_ref = self.tiles.get(index).ok_or(AccelError::InvalidTile)?;
                    if !tile_ref.is_configured() {
                        return Err(AccelError::TileUnconfigured);
                    }
                    let cfg = tile_ref.config();
                    let row_bytes = u64::from(cfg.row_bytes());
                    if u64::from(*stride) < row_bytes || !stride.is_multiple_of(4) {
                        return Err(AccelError::InvalidStride);
                    }
                    let last = (u64::from(cfg.rows) - 1) * u64::from(*stride) + row_bytes;
                    let read_len = (last + 3) & !3;
                    let offset = u64::from(*dtcm_offset);
                    let end = offset
                        .checked_add(read_len)
                        .ok_or(AccelError::MatrixRange)?;
                    if end > self.tcm_bytes {
                        return Err(AccelError::MatrixRange);
                    }
                    let bytes = self.dtcm.read_accel(offset, read_len).map_err(map_tcm)?;
                    self.tiles[index].load_from_bytes(&bytes, 0, *stride as usize)?;
                    Ok((read_len as u32, Self::first_u64(&bytes)))
                })();
                match result {
                    Ok((width, value)) => {
                        if let Err(error) = self.queue.complete() {
                            self.fault(error);
                            return;
                        }
                        self.emit_tcm_access(
                            id,
                            AccessKind::Load,
                            *dtcm_offset,
                            width,
                            Some(value),
                        );
                        self.emit_commit(id, &command);
                        self.done_pending = true;
                    }
                    Err(error) => {
                        self.fault(error);
                    }
                }
            }
            Command::MatStore {
                tile,
                dtcm_offset,
                stride,
            } => {
                let result = (|| -> Result<u32, AccelError> {
                    let index = *tile as usize;
                    let tile_ref = self.tiles.get(index).ok_or(AccelError::InvalidTile)?;
                    if !tile_ref.is_configured() {
                        return Err(AccelError::TileUnconfigured);
                    }
                    let cfg = tile_ref.config();
                    let row_bytes = u64::from(cfg.row_bytes());
                    if u64::from(*stride) < row_bytes || !stride.is_multiple_of(4) {
                        return Err(AccelError::InvalidStride);
                    }
                    let last = (u64::from(cfg.rows) - 1) * u64::from(*stride) + row_bytes;
                    let write_len = (last + 3) & !3;
                    let offset = u64::from(*dtcm_offset);
                    let end = offset
                        .checked_add(write_len)
                        .ok_or(AccelError::MatrixRange)?;
                    if end > self.tcm_bytes {
                        return Err(AccelError::MatrixRange);
                    }
                    let mut bytes = self.dtcm.read_accel(offset, write_len).map_err(map_tcm)?;
                    self.tiles[index].store_to_bytes(&mut bytes, 0, *stride as usize)?;
                    self.dtcm.write_accel(offset, &bytes).map_err(map_tcm)?;
                    Ok(write_len as u32)
                })();
                match result {
                    Ok(width) => {
                        if let Err(error) = self.queue.complete() {
                            self.fault(error);
                            return;
                        }
                        self.emit_tcm_access(id, AccessKind::Store, *dtcm_offset, width, None);
                        self.emit_commit(id, &command);
                        self.done_pending = true;
                    }
                    Err(error) => {
                        self.fault(error);
                    }
                }
            }
            Command::MatMul { a, b, c, flags } => {
                let result = {
                    let (Some(ta), Some(tb), Some(tc)) = (
                        self.tiles.get(*a as usize),
                        self.tiles.get(*b as usize),
                        self.tiles.get(*c as usize),
                    ) else {
                        self.fault(AccelError::InvalidTile);
                        return;
                    };
                    matrix::gemm_accumulate_with_backend(
                        ta,
                        tb,
                        tc,
                        flags & 1 != 0,
                        flags & 2 != 0,
                        self.simd,
                    )
                };
                match result {
                    Ok(out) => {
                        self.tiles[*c as usize] = out;
                        if let Err(error) = self.queue.complete() {
                            self.fault(error);
                            return;
                        }
                        self.emit_commit(id, &command);
                        self.done_pending = true;
                    }
                    Err(error) => {
                        self.fault(error);
                    }
                }
            }
            Command::MatTranspose { src, dst } => {
                let result = {
                    let Some(ts) = self.tiles.get(*src as usize) else {
                        self.fault(AccelError::InvalidTile);
                        return;
                    };
                    transpose_tile(ts)
                };
                match result {
                    Ok(out) => {
                        self.tiles[*dst as usize] = out;
                        if let Err(error) = self.queue.complete() {
                            self.fault(error);
                            return;
                        }
                        self.emit_commit(id, &command);
                        self.done_pending = true;
                    }
                    Err(error) => {
                        self.fault(error);
                    }
                }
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
            tcm,
            tcm_offset,
            len,
        } = active.command
        else {
            self.fault(AccelError::InvalidCommand);
            return Ok(());
        };
        if request.addr != shared
            || request.write
            || request.bytes.len() != len as usize
            || data.len() != len as usize
        {
            self.fault(AccelError::DmaFault);
            return Ok(());
        }
        let result = self
            .tcm_mut(tcm)
            .dma_write(u64::from(tcm_offset), &data)
            .map_err(map_tcm)
            .and_then(|()| self.tcm_mut(tcm).release_dma().map_err(map_tcm));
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
            tcm,
            tcm_offset: _,
            shared,
            len,
        } = active.command
        else {
            self.fault(AccelError::InvalidCommand);
            return Ok(());
        };
        if request.addr != shared
            || !request.write
            || data.len() != len as usize
            || data != request.bytes
        {
            self.fault(AccelError::DmaFault);
            return Ok(());
        }
        if let Err(error) = self.tcm_mut(tcm).release_dma().map_err(map_tcm) {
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

    /// Encode the versioned accelerator state payload carried in the devices section.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), AccelError> {
        if self.active.is_some() || self.pending_request.is_some() {
            return Err(AccelError::StateCorrupt);
        }
        out.extend_from_slice(&ACCEL_STATE_VERSION.to_le_bytes());
        out.extend_from_slice(&self.tcm_bytes.to_le_bytes());
        for word in self.stage {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.extend_from_slice(&self.error.map_or(0, AccelError::code).to_le_bytes());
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
        for tcm in [&self.itcm, &self.dtcm] {
            let snap = tcm.snapshot();
            out.push(match snap.owner {
                TcmOwner::Accelerator => 0,
                TcmOwner::Dma => 1,
            });
            out.extend_from_slice(&snap.size.to_le_bytes());
            out.extend_from_slice(&snap.bytes);
        }
        out.extend_from_slice(&self.mat_tile.to_le_bytes());
        for tile in &self.tiles {
            let cfg = tile.config();
            out.extend_from_slice(&cfg.elem.tag().to_le_bytes());
            out.extend_from_slice(&cfg.rows.to_le_bytes());
            out.extend_from_slice(&cfg.cols.to_le_bytes());
            out.push(u8::from(tile.is_configured()));
            if tile.is_configured() {
                out.extend_from_slice(tile.bytes());
            }
        }
        Ok(())
    }

    /// Restore a validated state payload; any mismatch fails closed without mutating `self`.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), AccelError> {
        let mut r = StateReader::new(bytes);
        let version = r.u32()?;
        if version != ACCEL_STATE_VERSION {
            return Err(AccelError::StateVersion);
        }
        let tcm_bytes = r.u64()?;
        if tcm_bytes != self.tcm_bytes {
            return Err(AccelError::StateCorrupt);
        }
        let mut stage = [0u32; 6];
        for word in &mut stage {
            *word = r.u32()?;
        }
        let error_code = r.u32()?;
        let error = if error_code == 0 {
            None
        } else {
            Some(AccelError::from_code(error_code).ok_or(AccelError::StateCorrupt)?)
        };
        let done_pending = match r.u8()? {
            0 => false,
            1 => true,
            _ => return Err(AccelError::StateCorrupt),
        };
        let cycles = r.u64()?;
        let event_seq = r.u64()?;
        let issued = r.u64()?;
        let completed = r.u64()?;
        let fences = r.u64()?;
        let timeline = Timeline::from_parts(issued, completed, fences)?;
        let capacity = r.u32()? as usize;
        if capacity != self.queue.capacity() {
            return Err(AccelError::StateCorrupt);
        }
        let count = r.u32()? as usize;
        if count > capacity {
            return Err(AccelError::StateCorrupt);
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
                return Err(AccelError::StateCorrupt);
            }
            command.validate(id, tcm_bytes)?;
            previous_id = Some(id);
            entries.push_back(QueuedCommand { id, command });
        }
        if error.is_none() && timeline.pending() != count as u64 {
            return Err(AccelError::StateCorrupt);
        }
        if error.is_some() && count != 0 {
            return Err(AccelError::StateCorrupt);
        }
        let mut tcms = Vec::with_capacity(2);
        for _ in 0..2 {
            // encode_state only accepts quiescent state (no active/pending DMA), so a valid
            // snapshot is always Accelerator-owned; reject DMA ownership as corrupt.
            let owner = match r.u8()? {
                0 => TcmOwner::Accelerator,
                _ => return Err(AccelError::StateCorrupt),
            };
            let size = r.u64()?;
            if size != tcm_bytes {
                return Err(AccelError::StateCorrupt);
            }
            let data = r.take(size as usize)?;
            let snapshot = TcmSnapshot {
                size,
                owner,
                bytes: data.to_vec(),
            };
            let tcm = Tcm::from_snapshot(&snapshot).map_err(|_| AccelError::StateCorrupt)?;
            tcms.push(tcm);
        }
        let mat_tile = r.u32()?;
        if mat_tile as usize >= MATRIX_TILES {
            return Err(AccelError::StateCorrupt);
        }
        let mut tiles = Vec::with_capacity(MATRIX_TILES);
        for _ in 0..MATRIX_TILES {
            let elem = ElemType::from_u32(r.u32()?).ok_or(AccelError::StateCorrupt)?;
            let rows = r.u32()?;
            let cols = r.u32()?;
            let cfg = TileConfig::new(elem, rows, cols).map_err(|_| AccelError::StateCorrupt)?;
            let configured = match r.u8()? {
                0 => false,
                1 => true,
                _ => return Err(AccelError::StateCorrupt),
            };
            let data = if configured {
                r.take(cfg.byte_len())?.to_vec()
            } else {
                vec![0; cfg.byte_len()]
            };
            tiles.push(
                Tile::from_state_parts(cfg, configured, data)
                    .map_err(|_| AccelError::StateCorrupt)?,
            );
        }
        r.finish()?;
        let queue = CommandQueue::restore(entries, timeline, capacity)?;
        self.queue = queue;
        self.itcm = tcms.remove(0);
        self.dtcm = tcms.remove(0);
        self.tiles = tiles.try_into().map_err(|_| AccelError::StateCorrupt)?;
        self.mat_tile = mat_tile;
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

impl Device for NpuDevice {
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
            REG_ERR_CODE => self.error.map_or(0, AccelError::code),
            REG_TCM_SIZE => self.tcm_bytes as u32,
            REG_MAX_LANES => MAX_LANES,
            REG_ABI_VERSION => ACCEL_ABI_VERSION,
            REG_MATRIX_TILES => MATRIX_TILES as u32,
            REG_MATRIX_MAX_DIM => MAX_MATRIX_DIM,
            REG_MATRIX_TILE => self.mat_tile,
            REG_MATRIX_MTYPE => self.tiles[self.mat_tile as usize].config().elem.tag(),
            REG_MATRIX_ROWS => self.tiles[self.mat_tile as usize].config().rows,
            REG_MATRIX_COLS => self.tiles[self.mat_tile as usize].config().cols,
            REG_MATRIX_CONFIGURED => u32::from(self.tiles[self.mat_tile as usize].is_configured()),
            REG_MATRIX_ABI_VERSION => MATRIX_ABI_VERSION,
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
            REG_MATRIX_TILE => {
                if value as usize >= MATRIX_TILES {
                    return Err(FabricError::BadAccess {
                        addr: self.base.saturating_add(offset),
                        width,
                        write: true,
                    });
                }
                self.mat_tile = value;
            }
            REG_MATRIX_MTYPE | REG_MATRIX_ROWS | REG_MATRIX_COLS => {
                let index = self.mat_tile as usize;
                let current = self.tiles[index].config();
                let next = match offset {
                    REG_MATRIX_MTYPE => TileConfig::new(
                        ElemType::from_u32(value).ok_or(FabricError::BadAccess {
                            addr: self.base.saturating_add(offset),
                            width,
                            write: true,
                        })?,
                        current.rows,
                        current.cols,
                    ),
                    REG_MATRIX_ROWS => TileConfig::new(current.elem, value, current.cols),
                    _ => TileConfig::new(current.elem, current.rows, value),
                }
                .map_err(|_| FabricError::BadAccess {
                    addr: self.base.saturating_add(offset),
                    width,
                    write: true,
                })?;
                self.tiles[index]
                    .configure(next)
                    .map_err(|_| FabricError::BadAccess {
                        addr: self.base.saturating_add(offset),
                        width,
                        write: true,
                    })?;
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
                self.fault(AccelError::InvalidCommand);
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
            tcm,
            tcm_offset,
            len,
        }
        | Command::DmaOut {
            shared,
            tcm,
            tcm_offset,
            len,
        } => {
            out.extend_from_slice(&shared.to_le_bytes());
            out.push(tcm.index() as u8);
            out.extend_from_slice(&tcm_offset.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
        }
        Command::VecMac {
            a_tcm_offset,
            b_tcm_offset,
            out_tcm_offset,
            op,
            lanes,
        } => {
            out.extend_from_slice(&a_tcm_offset.to_le_bytes());
            out.extend_from_slice(&b_tcm_offset.to_le_bytes());
            out.extend_from_slice(&out_tcm_offset.to_le_bytes());
            out.extend_from_slice(&op.tag().to_le_bytes());
            out.extend_from_slice(&lanes.to_le_bytes());
        }
        Command::MatLoad {
            tile,
            dtcm_offset,
            stride,
        }
        | Command::MatStore {
            tile,
            dtcm_offset,
            stride,
        } => {
            out.extend_from_slice(&tile.to_le_bytes());
            out.extend_from_slice(&dtcm_offset.to_le_bytes());
            out.extend_from_slice(&stride.to_le_bytes());
        }
        Command::MatMul { a, b, c, flags } => {
            out.extend_from_slice(&a.to_le_bytes());
            out.extend_from_slice(&b.to_le_bytes());
            out.extend_from_slice(&c.to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
        }
        Command::MatTranspose { src, dst } => {
            out.extend_from_slice(&src.to_le_bytes());
            out.extend_from_slice(&dst.to_le_bytes());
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

    fn take(&mut self, len: usize) -> Result<&'a [u8], AccelError> {
        let end = self.pos.checked_add(len).ok_or(AccelError::StateCorrupt)?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or(AccelError::StateCorrupt)?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, AccelError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, AccelError> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| AccelError::StateCorrupt)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, AccelError> {
        let bytes: [u8; 8] = self
            .take(8)?
            .try_into()
            .map_err(|_| AccelError::StateCorrupt)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn finish(self) -> Result<(), AccelError> {
        if self.pos != self.bytes.len() {
            return Err(AccelError::StateCorrupt);
        }
        Ok(())
    }
}

fn decode_command(r: &mut StateReader<'_>) -> Result<Command, AccelError> {
    let kind = r.u32()?;
    match kind {
        KIND_DMA_IN | KIND_DMA_OUT => {
            let shared = r.u64()?;
            let tcm = TcmId::from_u32(u32::from(r.u8()?)).ok_or(AccelError::StateCorrupt)?;
            let tcm_offset = r.u32()?;
            let len = r.u32()?;
            if kind == KIND_DMA_IN {
                Ok(Command::DmaIn {
                    shared,
                    tcm,
                    tcm_offset,
                    len,
                })
            } else {
                Ok(Command::DmaOut {
                    shared,
                    tcm,
                    tcm_offset,
                    len,
                })
            }
        }
        KIND_VEC_MAC => Ok(Command::VecMac {
            a_tcm_offset: r.u32()?,
            b_tcm_offset: r.u32()?,
            out_tcm_offset: r.u32()?,
            op: AluOp::from_u32(r.u32()?).ok_or(AccelError::StateCorrupt)?,
            lanes: r.u32()?,
        }),
        KIND_MAT_LOAD => Ok(Command::MatLoad {
            tile: r.u32()?,
            dtcm_offset: r.u32()?,
            stride: r.u32()?,
        }),
        KIND_MAT_STORE => Ok(Command::MatStore {
            tile: r.u32()?,
            dtcm_offset: r.u32()?,
            stride: r.u32()?,
        }),
        KIND_MAT_MUL => Ok(Command::MatMul {
            a: r.u32()?,
            b: r.u32()?,
            c: r.u32()?,
            flags: r.u32()?,
        }),
        KIND_MAT_TRANSPOSE => Ok(Command::MatTranspose {
            src: r.u32()?,
            dst: r.u32()?,
        }),
        KIND_FENCE => Ok(Command::Fence { target: r.u64()? }),
        _ => Err(AccelError::StateCorrupt),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_all(device: &mut NpuDevice, commands: &[Command]) {
        for command in commands {
            device.push_command(command.clone()).expect("valid command");
        }
    }

    #[test]
    fn golden_workload_matches_expected_checksum() {
        let (out, checksum) = golden_workload(&WORKLOAD_A, &WORKLOAD_B);
        assert_eq!(out, WORKLOAD_OUT);
        assert_eq!(checksum, WORKLOAD_EXPECTED_CHECKSUM);
        let mut bytes = [0u8; 32];
        for (lane, value) in out.iter().enumerate() {
            bytes[lane * 4..lane * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(fnv1a64(&bytes), checksum);
    }

    #[test]
    fn queue_is_bounded_ordered_and_fences_are_validated() {
        let mut queue = CommandQueue::new(2);
        let dma = Command::DmaIn {
            shared: 0x8000_1000,
            tcm: TcmId::Itcm,
            tcm_offset: 0,
            len: 32,
        };
        assert_eq!(queue.push(dma.clone(), 4096), Ok(0));
        assert_eq!(queue.push(dma.clone(), 4096), Ok(1));
        assert_eq!(queue.push(dma.clone(), 4096), Err(AccelError::QueueFull));
        assert_eq!(
            queue.push(Command::Fence { target: 3 }, 4096),
            Err(AccelError::QueueFull)
        );
        let mut queue = CommandQueue::default();
        assert_eq!(
            queue.push(Command::Fence { target: 3 }, 4096),
            Err(AccelError::FenceTargetAhead)
        );
        for i in 0..3 {
            assert_eq!(queue.push(dma.clone(), 4096), Ok(i));
        }
        assert_eq!(queue.push(Command::Fence { target: 3 }, 4096), Ok(3));
        let first = queue.pop().unwrap();
        assert_eq!(first.id, 0);
        queue.complete().unwrap();
        assert_eq!(queue.timeline().completed(), 1);
        assert_eq!(queue.timeline().pending(), 3);
        for _ in 0..2 {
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
    fn command_and_dispatch_validation_fails_closed() {
        assert_eq!(
            Command::DmaIn {
                shared: 0x8000_1000,
                tcm: TcmId::Itcm,
                tcm_offset: 0,
                len: 0
            }
            .validate(0, 4096),
            Err(AccelError::InvalidLength)
        );
        assert_eq!(
            Command::DmaIn {
                shared: 0x8000_1001,
                tcm: TcmId::Itcm,
                tcm_offset: 0,
                len: 4
            }
            .validate(0, 4096),
            Err(AccelError::Misaligned)
        );
        assert_eq!(
            Command::DmaOut {
                shared: 0x8000_1000,
                tcm: TcmId::Dtcm,
                tcm_offset: 4092,
                len: 8
            }
            .validate(0, 4096),
            Err(AccelError::TcmOutOfRange)
        );
        assert_eq!(
            Command::VecMac {
                a_tcm_offset: 0,
                b_tcm_offset: 0,
                out_tcm_offset: 0,
                op: AluOp::Add,
                lanes: 9
            }
            .validate(0, 4096),
            Err(AccelError::InvalidLength)
        );
        let dispatch = Dispatch {
            executable_id: 1,
            lanes: 8,
            a_itcm: 0,
            b_itcm: 32,
            out_dtcm: 0,
        };
        assert_eq!(
            dispatch.to_command(&EXEC_MAC8),
            Ok(Command::VecMac {
                a_tcm_offset: 0,
                b_tcm_offset: 32,
                out_tcm_offset: 0,
                op: AluOp::Mac,
                lanes: 8,
            })
        );
        assert_eq!(
            Dispatch {
                executable_id: 2,
                ..dispatch
            }
            .to_command(&EXEC_MAC8),
            Err(AccelError::InvalidCommand)
        );
        assert_eq!(
            Dispatch {
                lanes: 0,
                ..dispatch
            }
            .to_command(&EXEC_MAC8),
            Err(AccelError::InvalidLength)
        );
    }

    #[test]
    fn dma_tcm_ownership_and_events_are_deterministic() {
        let base = 0x102000;
        let mut device = NpuDevice::new(base, DEFAULT_WINDOW_SIZE, 4096).unwrap();
        // Prepare shared inputs in a tiny fake memory serviced through the DMA hooks.
        let a_addr = 0x8000_1000u64;
        let b_addr = 0x8000_2000u64;
        let out_addr = 0x8000_3000u64;
        let mut shared = vec![0u8; 0x4000];
        let a_off = (a_addr - 0x8000_0000) as usize;
        let b_off = (b_addr - 0x8000_0000) as usize;
        let out_off = (out_addr - 0x8000_0000) as usize;
        for lane in 0..8 {
            shared[a_off + lane * 4..a_off + lane * 4 + 4]
                .copy_from_slice(&WORKLOAD_A[lane].to_le_bytes());
            shared[b_off + lane * 4..b_off + lane * 4 + 4]
                .copy_from_slice(&WORKLOAD_B[lane].to_le_bytes());
        }
        let commands = workload_commands(a_addr, b_addr, out_addr);
        push_all(&mut device, &commands);
        assert_eq!(device.queue().len(), 5);
        assert_eq!(device.timeline().issued(), 5);

        for _ in 0..8 {
            device.step_quantum();
            if let Some(request) = device.take_dma() {
                let data = if request.write {
                    // Capture write data before the echo check.
                    let len = request.bytes.len();
                    let start = (request.addr - 0x8000_0000) as usize;
                    shared[start..start + len].copy_from_slice(&request.bytes);
                    request.bytes.clone()
                } else {
                    let len = request.bytes.len();
                    let start = (request.addr - 0x8000_0000) as usize;
                    shared[start..start + len].to_vec()
                };
                device.complete_dma(request, data).unwrap();
            }
            device.drain_events(None);
        }
        assert_eq!(device.timeline().issued(), 5);
        assert_eq!(device.timeline().completed(), 5);
        assert_eq!(device.timeline().fences(), 1);
        assert!(device.queue().is_empty());
        assert_eq!(device.error(), None);
        let (expected, checksum) = golden_workload(&WORKLOAD_A, &WORKLOAD_B);
        assert_eq!(expected, WORKLOAD_OUT);
        let mut got = [0u32; 8];
        for lane in 0..8 {
            got[lane] = u32::from_le_bytes(
                shared[out_off + lane * 4..out_off + lane * 4 + 4]
                    .try_into()
                    .unwrap(),
            );
        }
        assert_eq!(got, WORKLOAD_OUT);
        assert_eq!(fnv1a64(&shared[out_off..out_off + 32]), checksum);
        assert_eq!(device.itcm().owner(), TcmOwner::Accelerator);
        assert_eq!(device.dtcm().owner(), TcmOwner::Accelerator);
        assert_eq!(device.status() & STATUS_ERROR, 0);
        assert_eq!(device.status() & STATUS_BUSY, 0);
        assert_eq!(device.status() & STATUS_DONE, STATUS_DONE);
    }

    #[test]
    fn event_trace_and_state_replay_are_identical() {
        fn run_once(record: bool) -> (Vec<Event>, Vec<u8>) {
            let mut device = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
            let a_addr = 0x8000_1000u64;
            let b_addr = 0x8000_2000u64;
            let out_addr = 0x8000_3000u64;
            let mut shared = vec![0u8; 0x4000];
            let a_off = (a_addr - 0x8000_0000) as usize;
            let b_off = (b_addr - 0x8000_0000) as usize;
            for lane in 0..8 {
                shared[a_off + lane * 4..a_off + lane * 4 + 4]
                    .copy_from_slice(&WORKLOAD_A[lane].to_le_bytes());
                shared[b_off + lane * 4..b_off + lane * 4 + 4]
                    .copy_from_slice(&WORKLOAD_B[lane].to_le_bytes());
            }
            for command in workload_commands(a_addr, b_addr, out_addr) {
                device.push_command(command).unwrap();
            }
            let mut trace = ir::EventTrace::new();
            for _ in 0..8 {
                device.step_quantum();
                if let Some(request) = device.take_dma() {
                    let start = (request.addr - 0x8000_0000) as usize;
                    let len = request.bytes.len();
                    let data = if request.write {
                        shared[start..start + len].copy_from_slice(&request.bytes);
                        request.bytes.clone()
                    } else {
                        shared[start..start + len].to_vec()
                    };
                    device.complete_dma(request, data).unwrap();
                }
                if record {
                    device.drain_events(Some(&mut trace));
                } else {
                    device.drain_events(None);
                }
            }
            let mut state = Vec::new();
            device.encode_state(&mut state).unwrap();
            (trace.into_events(), state)
        }
        let (events_a, state_a) = run_once(true);
        let (events_b, state_b) = run_once(true);
        assert_eq!(events_a, events_b);
        assert_eq!(state_a, state_b);
        assert!(events_a.len() >= 7);
        assert!(
            events_a
                .iter()
                .all(|event| event.domain().kind == ir::DomainKind::Accelerator)
        );
        assert!(
            events_a
                .iter()
                .any(|event| matches!(event, Event::Access(a) if a.kind == AccessKind::Load))
        );
        assert!(
            events_a
                .iter()
                .any(|event| matches!(event, Event::Access(a) if a.kind == AccessKind::Store))
        );
        assert!(
            events_a
                .iter()
                .any(|event| matches!(event, Event::Commit(_)))
        );
        // Restore mid-workload and continue: state bytes match uninterrupted replay.
        let mut device = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
        let a_addr = 0x8000_1000u64;
        let b_addr = 0x8000_2000u64;
        let out_addr = 0x8000_3000u64;
        let mut shared = vec![0u8; 0x4000];
        let a_off = (a_addr - 0x8000_0000) as usize;
        let b_off = (b_addr - 0x8000_0000) as usize;
        for lane in 0..8 {
            shared[a_off + lane * 4..a_off + lane * 4 + 4]
                .copy_from_slice(&WORKLOAD_A[lane].to_le_bytes());
            shared[b_off + lane * 4..b_off + lane * 4 + 4]
                .copy_from_slice(&WORKLOAD_B[lane].to_le_bytes());
        }
        for command in workload_commands(a_addr, b_addr, out_addr) {
            device.push_command(command).unwrap();
        }
        for _ in 0..2 {
            device.step_quantum();
            if let Some(request) = device.take_dma() {
                let start = (request.addr - 0x8000_0000) as usize;
                let len = request.bytes.len();
                let data = if request.write {
                    shared[start..start + len].copy_from_slice(&request.bytes);
                    request.bytes.clone()
                } else {
                    shared[start..start + len].to_vec()
                };
                device.complete_dma(request, data).unwrap();
            }
            device.drain_events(None);
        }
        let mid = {
            let mut state = Vec::new();
            device.encode_state(&mut state).unwrap();
            state
        };
        let mut restored = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
        restored.restore_state(&mid).unwrap();
        for _ in 0..6 {
            restored.step_quantum();
            if let Some(request) = restored.take_dma() {
                let start = (request.addr - 0x8000_0000) as usize;
                let len = request.bytes.len();
                let data = if request.write {
                    shared[start..start + len].copy_from_slice(&request.bytes);
                    request.bytes.clone()
                } else {
                    shared[start..start + len].to_vec()
                };
                restored.complete_dma(request, data).unwrap();
            }
            restored.drain_events(None);
        }
        let mut restored_state = Vec::new();
        restored.encode_state(&mut restored_state).unwrap();
        assert_eq!(restored_state, state_a);
    }

    #[test]
    fn faults_are_fail_closed_and_reset_recovers() {
        let mut device = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
        // DMA to a shared address outside board RAM surfaces as a DmaFault when the
        // kernel reports a short/empty completion.
        device
            .push_command(Command::DmaIn {
                shared: 0x8000_1000,
                tcm: TcmId::Itcm,
                tcm_offset: 0,
                len: 4,
            })
            .unwrap();
        device.step_quantum();
        let request = device.take_dma().unwrap();
        device.complete_dma(request, Vec::new()).unwrap();
        assert_eq!(device.error(), Some(AccelError::DmaFault));
        assert_eq!(device.status() & STATUS_ERROR, STATUS_ERROR);
        assert_eq!(device.status() >> 8, AccelError::DmaFault.code());
        assert_eq!(device.itcm().owner(), TcmOwner::Accelerator);
        assert!(device.queue().is_empty());
        // Further commands stay halted until reset.
        assert!(device.push_command(Command::Fence { target: 0 }).is_err());
        let mut state = Vec::new();
        device.encode_state(&mut state).unwrap();
        let mut restored = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
        restored.restore_state(&state).unwrap();
        assert_eq!(restored.error(), Some(AccelError::DmaFault));
        // Reset restores a clean device.
        let mut out = Vec::new();
        restored.encode_state(&mut out).unwrap();
        assert_eq!(out, state);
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
        let mut recovered = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
        recovered.restore_state(&recovered_state).unwrap();
        // MMIO reset clears the error and accepts commands again.
        assert!(recovered.write(REG_CTRL, 4, u64::from(CTRL_RESET)).is_ok());
        assert_eq!(recovered.error(), None);
        assert_eq!(recovered.timeline().issued(), 0);
        assert!(recovered.push_command(Command::Fence { target: 0 }).is_ok());
    }

    #[test]
    fn incoming_dma_mismatched_completion_faults() {
        for case in 0..3 {
            let mut device = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
            device
                .push_command(Command::DmaIn {
                    shared: 0x8000_1000,
                    tcm: TcmId::Itcm,
                    tcm_offset: 0,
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
            assert_eq!(device.error(), Some(AccelError::DmaFault));
            assert_eq!(device.itcm().owner(), TcmOwner::Accelerator);
            assert!(device.queue().is_empty());
        }
    }

    #[test]
    fn optional_reference_probe_skips_when_absent() {
        let Some(probe) = std::env::var_os("SIM_ACCEL_PROBE") else {
            return;
        };
        let output = std::process::Command::new(probe)
            .arg(WORKLOAD_NAME)
            .output()
            .expect("run SIM_ACCEL_PROBE");
        assert!(
            output.status.success(),
            "probe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = format!("{} 0x{:016x}", WORKLOAD_NAME, WORKLOAD_EXPECTED_CHECKSUM);
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
    }

    fn configure_tile(device: &mut NpuDevice, tile: u32, elem: u32, rows: u32, cols: u32) {
        device.write(REG_MATRIX_TILE, 4, u64::from(tile)).unwrap();
        device.write(REG_MATRIX_MTYPE, 4, u64::from(elem)).unwrap();
        device.write(REG_MATRIX_ROWS, 4, u64::from(rows)).unwrap();
        device.write(REG_MATRIX_COLS, 4, u64::from(cols)).unwrap();
    }

    fn service_matrix_step(device: &mut NpuDevice, shared: &mut [u8], base: u64) {
        device.step_quantum();
        if let Some(request) = device.take_dma() {
            let start = (request.addr - base) as usize;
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
    fn matrix_tile_workload_streams_through_dtcm_and_replays() {
        struct Case {
            elem: u32,
            stride: u32,
            a: Vec<u8>,
            b: Vec<u8>,
            expected: Vec<u8>,
        }
        let i8_case = Case {
            elem: 0,
            stride: 4,
            a: vec![1, 2, 0, 0, 3, 4, 0, 0],
            b: vec![5, 6, 0, 0, 7, 8, 0, 0],
            expected: vec![19, 22, 0, 0, 43, 50, 0, 0],
        };
        let fp32_bits = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let fp32_case = Case {
            elem: 2,
            stride: 8,
            a: fp32_bits[..4]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
            b: fp32_bits[4..]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
            expected: [19.0f32, 22.0, 43.0, 50.0]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
        };
        for case in [i8_case, fp32_case] {
            let base = 0x102000;
            let shared_base = 0x8000_0000u64;
            let a_addr = 0x8000_1000u64;
            let b_addr = 0x8000_2000u64;
            let out_addr = 0x8000_3000u64;
            let run_once = |record: bool| -> (Vec<Event>, Vec<u8>, Vec<u8>) {
                let mut device = NpuDevice::new(base, DEFAULT_WINDOW_SIZE, 4096).unwrap();
                assert_eq!(
                    device.read(REG_MATRIX_TILES, 4).unwrap(),
                    MATRIX_TILES as u64
                );
                assert_eq!(
                    device.read(REG_MATRIX_ABI_VERSION, 4).unwrap(),
                    u64::from(MATRIX_ABI_VERSION)
                );
                configure_tile(&mut device, 0, case.elem, 2, 2);
                configure_tile(&mut device, 1, case.elem, 2, 2);
                configure_tile(&mut device, 2, case.elem, 2, 2);
                let mut shared = vec![0u8; 0x4000];
                let a_off = (a_addr - shared_base) as usize;
                let b_off = (b_addr - shared_base) as usize;
                shared[a_off..a_off + case.a.len()].copy_from_slice(&case.a);
                shared[b_off..b_off + case.b.len()].copy_from_slice(&case.b);
                for command in [
                    Command::DmaIn {
                        shared: a_addr,
                        tcm: TcmId::Dtcm,
                        tcm_offset: 0,
                        len: case.a.len() as u32,
                    },
                    Command::DmaIn {
                        shared: b_addr,
                        tcm: TcmId::Dtcm,
                        tcm_offset: 16,
                        len: case.b.len() as u32,
                    },
                    Command::MatLoad {
                        tile: 0,
                        dtcm_offset: 0,
                        stride: case.stride,
                    },
                    Command::MatLoad {
                        tile: 1,
                        dtcm_offset: 16,
                        stride: case.stride,
                    },
                    Command::MatMul {
                        a: 0,
                        b: 1,
                        c: 2,
                        flags: 0,
                    },
                    Command::MatStore {
                        tile: 2,
                        dtcm_offset: 32,
                        stride: case.stride,
                    },
                    Command::DmaOut {
                        tcm: TcmId::Dtcm,
                        tcm_offset: 32,
                        shared: out_addr,
                        len: case.expected.len() as u32,
                    },
                    Command::Fence { target: 7 },
                ] {
                    device.push_command(command).unwrap();
                }
                let mut trace = ir::EventTrace::new();
                for _ in 0..16 {
                    service_matrix_step(&mut device, &mut shared, shared_base);
                    if record {
                        device.drain_events(Some(&mut trace));
                    } else {
                        device.drain_events(None);
                    }
                }
                assert_eq!(device.error(), None);
                assert_eq!(device.timeline().issued(), 8);
                assert_eq!(device.timeline().completed(), 8);
                assert_eq!(device.timeline().fences(), 1);
                let out_off = (out_addr - shared_base) as usize;
                let got = shared[out_off..out_off + case.expected.len()].to_vec();
                assert_eq!(got, case.expected);
                let mut state = Vec::new();
                device.encode_state(&mut state).unwrap();
                (trace.into_events(), state, got)
            };
            let (events_a, state_a, out_a) = run_once(true);
            let (events_b, state_b, out_b) = run_once(true);
            assert_eq!(events_a, events_b);
            assert_eq!(state_a, state_b);
            assert_eq!(out_a, out_b);
            assert!(events_a.iter().any(
                |event| matches!(event, Event::Access(a) if a.kind == AccessKind::Load && a.attrs.device)
            ));
            assert!(events_a.iter().any(
                |event| matches!(event, Event::Access(a) if a.kind == AccessKind::Store && a.attrs.device)
            ));
            assert!(events_a.iter().any(|event| matches!(
                event,
                Event::Commit(c) if c.instruction.raw.bits >> 8 & 0xf == KIND_MAT_MUL
            )));
            assert!(
                events_a
                    .iter()
                    .all(|event| event.domain().kind == ir::DomainKind::Accelerator)
            );
            // Split/resume after the two DMA commands reproduces the uninterrupted state.
            let mut split = NpuDevice::new(base, DEFAULT_WINDOW_SIZE, 4096).unwrap();
            configure_tile(&mut split, 0, case.elem, 2, 2);
            configure_tile(&mut split, 1, case.elem, 2, 2);
            configure_tile(&mut split, 2, case.elem, 2, 2);
            let mut shared = vec![0u8; 0x4000];
            let a_off = (a_addr - shared_base) as usize;
            let b_off = (b_addr - shared_base) as usize;
            shared[a_off..a_off + case.a.len()].copy_from_slice(&case.a);
            shared[b_off..b_off + case.b.len()].copy_from_slice(&case.b);
            for command in [
                Command::DmaIn {
                    shared: a_addr,
                    tcm: TcmId::Dtcm,
                    tcm_offset: 0,
                    len: case.a.len() as u32,
                },
                Command::DmaIn {
                    shared: b_addr,
                    tcm: TcmId::Dtcm,
                    tcm_offset: 16,
                    len: case.b.len() as u32,
                },
                Command::MatLoad {
                    tile: 0,
                    dtcm_offset: 0,
                    stride: case.stride,
                },
                Command::MatLoad {
                    tile: 1,
                    dtcm_offset: 16,
                    stride: case.stride,
                },
                Command::MatMul {
                    a: 0,
                    b: 1,
                    c: 2,
                    flags: 0,
                },
                Command::MatStore {
                    tile: 2,
                    dtcm_offset: 32,
                    stride: case.stride,
                },
                Command::DmaOut {
                    tcm: TcmId::Dtcm,
                    tcm_offset: 32,
                    shared: out_addr,
                    len: case.expected.len() as u32,
                },
                Command::Fence { target: 7 },
            ] {
                split.push_command(command).unwrap();
            }
            for _ in 0..2 {
                service_matrix_step(&mut split, &mut shared, shared_base);
                split.drain_events(None);
            }
            let mid = {
                let mut state = Vec::new();
                split.encode_state(&mut state).unwrap();
                state
            };
            let mut restored = NpuDevice::new(base, DEFAULT_WINDOW_SIZE, 4096).unwrap();
            restored.restore_state(&mid).unwrap();
            for _ in 0..14 {
                service_matrix_step(&mut restored, &mut shared, shared_base);
                restored.drain_events(None);
            }
            let mut restored_state = Vec::new();
            restored.encode_state(&mut restored_state).unwrap();
            assert_eq!(restored_state, state_a);
        }
    }

    #[test]
    fn matrix_mmio_configuration_and_faults_fail_closed() {
        let mut device = NpuDevice::new(0x102000, DEFAULT_WINDOW_SIZE, 4096).unwrap();
        configure_tile(&mut device, 0, 0, 2, 2);
        assert_eq!(device.read(REG_MATRIX_TILE, 4).unwrap(), 0);
        assert_eq!(device.read(REG_MATRIX_MTYPE, 4).unwrap(), 0);
        assert_eq!(device.read(REG_MATRIX_ROWS, 4).unwrap(), 2);
        assert_eq!(device.read(REG_MATRIX_COLS, 4).unwrap(), 2);
        assert_eq!(device.read(REG_MATRIX_CONFIGURED, 4).unwrap(), 1);
        assert!(device.write(REG_MATRIX_TILE, 4, 16).is_err());
        assert!(device.write(REG_MATRIX_ROWS, 4, 0).is_err());
        assert!(device.write(REG_MATRIX_COLS, 4, 33).is_err());
        assert!(device.write(REG_MATRIX_MTYPE, 4, 3).is_err());
        assert_eq!(device.read(REG_MATRIX_ROWS, 4).unwrap(), 2);
        // Matrix validation failures are static.
        assert_eq!(
            Command::MatMul {
                a: 0,
                b: 1,
                c: 0,
                flags: 0
            }
            .validate(0, 4096),
            Err(AccelError::TileOverlap)
        );
        assert_eq!(
            Command::MatTranspose { src: 0, dst: 0 }.validate(0, 4096),
            Err(AccelError::TileOverlap)
        );
        assert_eq!(
            Command::MatLoad {
                tile: 16,
                dtcm_offset: 0,
                stride: 4
            }
            .validate(0, 4096),
            Err(AccelError::InvalidTile)
        );
        // Unconfigured tile load faults at execution.
        device
            .push_command(Command::MatLoad {
                tile: 1,
                dtcm_offset: 0,
                stride: 4,
            })
            .unwrap();
        device.step_quantum();
        assert_eq!(device.error(), Some(AccelError::TileUnconfigured));
        device.write(REG_CTRL, 4, u64::from(CTRL_RESET)).unwrap();
        assert_eq!(device.error(), None);
        assert_eq!(device.read(REG_MATRIX_CONFIGURED, 4).unwrap(), 0);
        // Shape mismatch faults at execution and reset recovers.
        configure_tile(&mut device, 0, 0, 2, 2);
        configure_tile(&mut device, 1, 0, 2, 2);
        configure_tile(&mut device, 2, 0, 2, 3);
        device
            .push_command(Command::MatMul {
                a: 0,
                b: 1,
                c: 2,
                flags: 0,
            })
            .unwrap();
        device.step_quantum();
        assert_eq!(device.error(), Some(AccelError::TileShape));
        device.write(REG_CTRL, 4, u64::from(CTRL_RESET)).unwrap();
        assert_eq!(device.error(), None);
        assert_eq!(device.read(REG_MATRIX_CONFIGURED, 4).unwrap(), 0);
    }

    #[test]
    fn malformed_state_payloads_fail_closed() {
        let mut device = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
        let mut state = Vec::new();
        device.encode_state(&mut state).unwrap();
        let mut bad = state.clone();
        bad[0] ^= 1;
        assert_eq!(device.restore_state(&bad), Err(AccelError::StateVersion));
        let mut bad = state.clone();
        bad.pop();
        assert_eq!(device.restore_state(&bad), Err(AccelError::StateCorrupt));
        let mut bad = state.clone();
        bad.push(0);
        assert_eq!(device.restore_state(&bad), Err(AccelError::StateCorrupt));
        let mut bad = state.clone();
        bad[89] = 1;
        assert_eq!(device.restore_state(&bad), Err(AccelError::StateCorrupt));
        assert!(device.restore_state(&state).is_ok());
    }

    #[test]
    fn host_simd_matches_scalar_workload_events_and_state() {
        fn run_once(simd: bool) -> (Vec<Event>, Vec<u8>, Vec<u8>) {
            let mut device = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
            device.set_simd_enabled(simd);
            let a_addr = 0x8000_1000u64;
            let b_addr = 0x8000_2000u64;
            let out_addr = 0x8000_3000u64;
            let mut shared = vec![0u8; 0x4000];
            let a_off = (a_addr - 0x8000_0000) as usize;
            let b_off = (b_addr - 0x8000_0000) as usize;
            for lane in 0..8 {
                shared[a_off + lane * 4..a_off + lane * 4 + 4]
                    .copy_from_slice(&WORKLOAD_A[lane].to_le_bytes());
                shared[b_off + lane * 4..b_off + lane * 4 + 4]
                    .copy_from_slice(&WORKLOAD_B[lane].to_le_bytes());
            }
            push_all(&mut device, &workload_commands(a_addr, b_addr, out_addr));
            let mut trace = ir::EventTrace::new();
            for _ in 0..8 {
                device.step_quantum();
                if let Some(request) = device.take_dma() {
                    let start = (request.addr - 0x8000_0000) as usize;
                    let len = request.bytes.len();
                    let data = if request.write {
                        shared[start..start + len].copy_from_slice(&request.bytes);
                        request.bytes.clone()
                    } else {
                        shared[start..start + len].to_vec()
                    };
                    device.complete_dma(request, data).unwrap();
                }
                device.drain_events(Some(&mut trace));
            }
            let mut state = Vec::new();
            device.encode_state(&mut state).unwrap();
            let out_off = (out_addr - 0x8000_0000) as usize;
            (
                trace.into_events(),
                state,
                shared[out_off..out_off + 32].to_vec(),
            )
        }
        let (events_scalar, state_scalar, out_scalar) = run_once(false);
        let (events_simd, state_simd, out_simd) = run_once(true);
        assert_eq!(events_simd, events_scalar);
        assert_eq!(state_simd, state_scalar);
        assert_eq!(out_simd, out_scalar);
        assert_eq!(out_simd, WORKLOAD_OUT.map(|v| v.to_le_bytes()).concat());
    }

    #[test]
    fn host_simd_matrix_gemm_matches_scalar_events_and_state() {
        fn run_once(simd: bool) -> (Vec<Event>, Vec<u8>, Vec<u8>) {
            let mut device = NpuDevice::new(0x102000, 0x1000, 4096).unwrap();
            device.set_simd_enabled(simd);
            configure_tile(&mut device, 0, 0, 2, 2);
            configure_tile(&mut device, 1, 0, 2, 2);
            configure_tile(&mut device, 2, 0, 2, 2);
            let a_addr = 0x8000_1000u64;
            let b_addr = 0x8000_2000u64;
            let out_addr = 0x8000_3000u64;
            let mut shared = vec![0u8; 0x4000];
            let a_off = (a_addr - 0x8000_0000) as usize;
            let b_off = (b_addr - 0x8000_0000) as usize;
            shared[a_off..a_off + 8].copy_from_slice(&[1, 2, 0, 0, 3, 4, 0, 0]);
            shared[b_off..b_off + 8].copy_from_slice(&[5, 6, 0, 0, 7, 8, 0, 0]);
            let commands = [
                Command::DmaIn {
                    shared: a_addr,
                    tcm: TcmId::Dtcm,
                    tcm_offset: 0,
                    len: 8,
                },
                Command::DmaIn {
                    shared: b_addr,
                    tcm: TcmId::Dtcm,
                    tcm_offset: 16,
                    len: 8,
                },
                Command::MatLoad {
                    tile: 0,
                    dtcm_offset: 0,
                    stride: 4,
                },
                Command::MatLoad {
                    tile: 1,
                    dtcm_offset: 16,
                    stride: 4,
                },
                Command::MatMul {
                    a: 0,
                    b: 1,
                    c: 2,
                    flags: 0,
                },
                Command::MatStore {
                    tile: 2,
                    dtcm_offset: 32,
                    stride: 4,
                },
                Command::DmaOut {
                    tcm: TcmId::Dtcm,
                    tcm_offset: 32,
                    shared: out_addr,
                    len: 8,
                },
            ];
            push_all(&mut device, &commands);
            let mut trace = ir::EventTrace::new();
            for _ in 0..12 {
                device.step_quantum();
                if let Some(request) = device.take_dma() {
                    let start = (request.addr - 0x8000_0000) as usize;
                    let len = request.bytes.len();
                    let data = if request.write {
                        shared[start..start + len].copy_from_slice(&request.bytes);
                        request.bytes.clone()
                    } else {
                        shared[start..start + len].to_vec()
                    };
                    device.complete_dma(request, data).unwrap();
                }
                device.drain_events(Some(&mut trace));
            }
            let mut state = Vec::new();
            device.encode_state(&mut state).unwrap();
            let out_off = (out_addr - 0x8000_0000) as usize;
            (
                trace.into_events(),
                state,
                shared[out_off..out_off + 8].to_vec(),
            )
        }
        let (events_scalar, state_scalar, out_scalar) = run_once(false);
        let (events_simd, state_simd, out_simd) = run_once(true);
        assert_eq!(events_simd, events_scalar);
        assert_eq!(state_simd, state_scalar);
        assert_eq!(out_simd, out_scalar);
        assert_eq!(out_simd, vec![19, 22, 0, 0, 43, 50, 0, 0]);
    }
}
