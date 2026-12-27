// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed configuration for the in-order pipeline and cache hierarchy.
//!
//! Defaults are small, documented model parameters: they are not measurements of any
//! hardware and no hardware-accuracy claim is made. Every experiment varies one dimension.

use std::fmt;

// Resource guards for the model: reject configurations that would allocate huge
// tables or make a single step take an unbounded number of cycles. These are limits of this
// implementation, not hardware limits.
const MAX_CACHE_LINES: u64 = 1_048_576;
const MAX_CACHE_LINE_BYTES: u32 = 65_536;
const MAX_CACHE_LATENCY_CYCLES: u32 = 100_000;
const MAX_MEMORY_LATENCY_CYCLES: u32 = 1_000_000;
const MAX_QUEUE_DEPTH: u32 = 1024;
const MAX_ISSUE_WIDTH: u32 = 16;
const MAX_CLASS_LATENCY_CYCLES: u32 = 100_000;
const MAX_CLASS_THROUGHPUT: u32 = 16;
const MAX_CLASS_UOPS: u32 = 64;
const MAX_MEMORY_HOOK_CYCLES: u32 = 1_000_000;
const MAX_STORE_BUFFER_ENTRIES: u32 = 64;
const MAX_MEMORY_PORTS: u32 = 8;
const MAX_TLB_ENTRIES: u32 = 1024;
const MAX_TLB_PAGE_BYTES: u32 = 1 << 30;
const MAX_CONTENTION_HARTS: u32 = 8;
const MAX_SHARED_PORTS: u32 = 16;

/// Cache replacement policy. `Lru` is the default; `Fifo` keeps insertion order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReplacementPolicy {
    #[default]
    Lru,
    Fifo,
}

impl ReplacementPolicy {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lru => "lru",
            Self::Fifo => "fifo",
        }
    }
}

/// Prefetcher kind modeled by the timing cache levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrefetchKind {
    #[default]
    None,
    /// Consecutive lines after the accessed line (`degree` lines).
    NextLine,
    /// Repeated-stride lines (`degree` prefetches at `distance` skipped strides).
    Stride,
}

impl PrefetchKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::NextLine => "next-line",
            Self::Stride => "stride",
        }
    }
}

/// Per-level prefetcher parameters. Defaults disable prefetching, so existing rows are
/// unchanged. `degree`/`distance` must be zero when the kind is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefetchConfig {
    pub kind: PrefetchKind,
    pub degree: u32,
    pub distance: u32,
    pub page_bytes: u32,
    pub on_miss: bool,
    pub on_read: bool,
    pub on_write: bool,
    pub on_data: bool,
    pub on_inst: bool,
}

impl Default for PrefetchConfig {
    fn default() -> Self {
        Self {
            kind: PrefetchKind::None,
            degree: 0,
            distance: 0,
            page_bytes: 4096,
            on_miss: false,
            on_read: true,
            on_write: true,
            on_data: true,
            on_inst: true,
        }
    }
}

impl PrefetchConfig {
    pub(crate) fn validate(&self, field: &'static str) -> Result<(), TimingError> {
        if self.kind == PrefetchKind::None {
            if self.degree != 0 || self.distance != 0 {
                return Err(TimingError::InvalidConfig {
                    field,
                    reason: "prefetch degree/distance must be 0 when prefetch is none",
                });
            }
            return Ok(());
        }
        if self.degree == 0 || self.degree > 64 {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "prefetch degree must be in 1..=64",
            });
        }
        if self.distance > 64 {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "prefetch distance must be in 0..=64",
            });
        }
        if self.page_bytes < 4096
            || !self.page_bytes.is_power_of_two()
            || self.page_bytes > MAX_TLB_PAGE_BYTES
        {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "prefetch page_bytes must be a power of two in 4096..=1073741824",
            });
        }
        Ok(())
    }
}

/// Geometry, latencies, and cache-hierarchy policy of one cache level.
///
/// Hit latency is `tag_latency + data_latency` with `sequential_access`, or
/// `max(tag_latency, data_latency)` otherwise. A miss additionally charges the level's
/// `response_latency` on the return path. `CacheConfig::new` sets symmetric tag/data
/// latencies with zero response latency so existing configurations stay byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheConfig {
    pub sets: u32,
    pub ways: u32,
    pub line_bytes: u32,
    pub tag_latency: u32,
    pub data_latency: u32,
    pub response_latency: u32,
    pub sequential_access: bool,
    pub replacement: ReplacementPolicy,
    pub prefetch: PrefetchConfig,
    pub write_allocate: bool,
    pub writeback_clean: bool,
    /// MSHR count; 0 keeps the analytic model unlimited (prior rows). Positive values bound
    /// simultaneous misses to `mshrs * tgts_per_mshr` targets.
    pub mshrs: u32,
    pub tgts_per_mshr: u32,
}

impl CacheConfig {
    pub const fn new(sets: u32, ways: u32, line_bytes: u32, latency_cycles: u32) -> Self {
        Self {
            sets,
            ways,
            line_bytes,
            tag_latency: latency_cycles,
            data_latency: latency_cycles,
            response_latency: 0,
            sequential_access: false,
            replacement: ReplacementPolicy::Lru,
            prefetch: PrefetchConfig {
                kind: PrefetchKind::None,
                degree: 0,
                distance: 0,
                page_bytes: 4096,
                on_miss: false,
                on_read: true,
                on_write: true,
                on_data: true,
                on_inst: true,
            },
            write_allocate: true,
            writeback_clean: false,
            mshrs: 0,
            tgts_per_mshr: 0,
        }
    }

    pub fn size_bytes(&self) -> u64 {
        u64::from(self.sets)
            .saturating_mul(u64::from(self.ways))
            .saturating_mul(u64::from(self.line_bytes))
    }

    /// Demand hit latency derived from tag/data latencies and the sequential-access mode.
    pub fn hit_latency(&self) -> u32 {
        if self.sequential_access {
            self.tag_latency.saturating_add(self.data_latency)
        } else {
            self.tag_latency.max(self.data_latency)
        }
    }

    /// True when any extended cache dimension differs from the default 5-stage behavior; the
    /// CLI prints its optional `cache-model:` row only in this case.
    pub fn uses_extended_dimensions(&self) -> bool {
        self.tag_latency != self.data_latency
            || self.response_latency != 0
            || self.sequential_access
            || self.replacement != ReplacementPolicy::Lru
            || self.prefetch.kind != PrefetchKind::None
            || !self.write_allocate
            || self.writeback_clean
            || self.mshrs != 0
            || self.tgts_per_mshr != 0
    }

    pub(crate) fn validate(&self, field: &'static str) -> Result<(), TimingError> {
        if self.sets == 0 {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "sets must be > 0",
            });
        }
        if self.ways == 0 {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "ways must be > 0",
            });
        }
        if self.line_bytes < 4 || !self.line_bytes.is_power_of_two() {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "line_bytes must be a power of two and >= 4",
            });
        }
        if self.line_bytes > MAX_CACHE_LINE_BYTES {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "line_bytes must be <= 65536",
            });
        }
        let lines = u64::from(self.sets) * u64::from(self.ways);
        if lines > MAX_CACHE_LINES {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "sets*ways must be <= 1048576 lines",
            });
        }
        if self.tag_latency == 0 || self.tag_latency > MAX_CACHE_LATENCY_CYCLES {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "tag_latency must be in 1..=100000",
            });
        }
        if self.data_latency == 0 || self.data_latency > MAX_CACHE_LATENCY_CYCLES {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "data_latency must be in 1..=100000",
            });
        }
        if self.response_latency > MAX_CACHE_LATENCY_CYCLES {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "response_latency must be in 0..=100000",
            });
        }
        self.prefetch.validate(field)?;
        if self.mshrs > MAX_TLB_ENTRIES {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "mshrs must be in 0..=1024",
            });
        }
        if self.mshrs == 0 {
            if self.tgts_per_mshr != 0 {
                return Err(TimingError::InvalidConfig {
                    field,
                    reason: "tgts_per_mshr must be 0 when mshrs is 0",
                });
            }
        } else if self.tgts_per_mshr == 0 || self.tgts_per_mshr > 64 {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "tgts_per_mshr must be in 1..=64 when mshrs > 0",
            });
        }
        Ok(())
    }
}

/// Memory hierarchy: split L1 I/D plus optional unified L2/L3 and main memory.
///
/// `memory_channels` and `memory_bus_bytes` model the pinned memory organization; the
/// multi-hart contention rule scales effective memory ports by
/// `channels * max(1, bus_bytes / 8)`, so the single-channel 64-bit defaults keep the
/// existing contention rows byte-identical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryHierarchyConfig {
    pub l1i: CacheConfig,
    pub l1d: CacheConfig,
    pub l2: Option<CacheConfig>,
    pub l3: Option<CacheConfig>,
    pub memory_latency_cycles: u32,
    pub memory_channels: u32,
    pub memory_bus_bytes: u32,
}

impl Default for MemoryHierarchyConfig {
    fn default() -> Self {
        Self {
            // 32 KiB 8-way L1I and L1D (64 B lines, 1-cycle hit).
            l1i: CacheConfig::new(64, 8, 64, 1),
            l1d: CacheConfig::new(64, 8, 64, 1),
            // 256 KiB 8-way L2, 8-cycle hit.
            l2: Some(CacheConfig::new(512, 8, 64, 8)),
            // 2 MiB 16-way L3, 20-cycle hit.
            l3: Some(CacheConfig::new(2048, 16, 64, 20)),
            // 100-cycle main memory, single 64-bit channel.
            memory_latency_cycles: 100,
            memory_channels: 1,
            memory_bus_bytes: 8,
        }
    }
}

/// Where the branch decision is resolved (determines the flush penalty).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BranchResolution {
    /// Branch/jump outcome resolved in ID (one wrong-path fetch slot; lower penalty).
    Id,
    /// Branch/jump outcome resolved in EX (two wrong-path fetch slots; classic 5-stage).
    #[default]
    Ex,
}

/// Pipeline knobs (single-issue, in-order 5-stage).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipelineConfig {
    /// Forward ALU results from EX/MEM and MEM/WB and load results from MEM/WB.
    pub forwarding: bool,
    /// Stage where a taken branch/jump redirects fetch.
    pub branch_resolution: BranchResolution,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            forwarding: true,
            branch_resolution: BranchResolution::Ex,
        }
    }
}

/// Instruction classes for the decoupled queue local model. Each class carries its own
/// issue-to-complete latency, per-cycle issue throughput, and uop expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpClass {
    Alu,
    MulDiv,
    Load,
    Store,
    Atomic,
    Control,
    Float,
    Vector,
    System,
}

impl OpClass {
    pub const COUNT: usize = 9;

    pub const fn index(self) -> usize {
        match self {
            OpClass::Alu => 0,
            OpClass::MulDiv => 1,
            OpClass::Load => 2,
            OpClass::Store => 3,
            OpClass::Atomic => 4,
            OpClass::Control => 5,
            OpClass::Float => 6,
            OpClass::Vector => 7,
            OpClass::System => 8,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            OpClass::Alu => "alu",
            OpClass::MulDiv => "mul_div",
            OpClass::Load => "load",
            OpClass::Store => "store",
            OpClass::Atomic => "atomic",
            OpClass::Control => "control",
            OpClass::Float => "float",
            OpClass::Vector => "vector",
            OpClass::System => "system",
        }
    }
}

/// One operation class: issue-to-complete latency in cycles, maximum issues per cycle,
/// and uops expanded from each command (scalar classes use one uop; the vector class can
/// split one vector command into several lane-group uops).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpClassConfig {
    pub latency: u32,
    pub throughput: u32,
    pub uops: u32,
}

impl OpClassConfig {
    pub const fn new(latency: u32, throughput: u32, uops: u32) -> Self {
        Self {
            latency,
            throughput,
            uops,
        }
    }
}

/// Per-class parameter table of the decoupled queue model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpClassesConfig {
    pub alu: OpClassConfig,
    pub mul_div: OpClassConfig,
    pub load: OpClassConfig,
    pub store: OpClassConfig,
    pub atomic: OpClassConfig,
    pub control: OpClassConfig,
    pub float: OpClassConfig,
    pub vector: OpClassConfig,
    pub system: OpClassConfig,
}

impl Default for OpClassesConfig {
    fn default() -> Self {
        // Model parameters, not hardware claims: one-cycle ALU issue, multi-cycle
        // multiply/divide and FP, multi-uop vector commands.
        Self {
            alu: OpClassConfig::new(1, 1, 1),
            mul_div: OpClassConfig::new(4, 1, 1),
            load: OpClassConfig::new(1, 1, 1),
            store: OpClassConfig::new(1, 1, 1),
            atomic: OpClassConfig::new(1, 1, 1),
            control: OpClassConfig::new(1, 1, 1),
            float: OpClassConfig::new(4, 1, 1),
            vector: OpClassConfig::new(4, 1, 4),
            system: OpClassConfig::new(1, 1, 1),
        }
    }
}

impl OpClassesConfig {
    pub const fn get(&self, class: OpClass) -> OpClassConfig {
        match class {
            OpClass::Alu => self.alu,
            OpClass::MulDiv => self.mul_div,
            OpClass::Load => self.load,
            OpClass::Store => self.store,
            OpClass::Atomic => self.atomic,
            OpClass::Control => self.control,
            OpClass::Float => self.float,
            OpClass::Vector => self.vector,
            OpClass::System => self.system,
        }
    }

    fn entries(&self) -> [(&'static str, OpClassConfig); OpClass::COUNT] {
        [
            ("queue.classes.alu", self.alu),
            ("queue.classes.mul_div", self.mul_div),
            ("queue.classes.load", self.load),
            ("queue.classes.store", self.store),
            ("queue.classes.atomic", self.atomic),
            ("queue.classes.control", self.control),
            ("queue.classes.float", self.float),
            ("queue.classes.vector", self.vector),
            ("queue.classes.system", self.system),
        ]
    }

    fn validate(&self) -> Result<(), TimingError> {
        for (field, class) in self.entries() {
            if class.latency == 0 || class.latency > MAX_CLASS_LATENCY_CYCLES {
                return Err(TimingError::InvalidConfig {
                    field,
                    reason: "latency must be in 1..=100000",
                });
            }
            if class.throughput == 0 || class.throughput > MAX_CLASS_THROUGHPUT {
                return Err(TimingError::InvalidConfig {
                    field,
                    reason: "throughput must be in 1..=16 issues per cycle",
                });
            }
            if class.uops == 0 || class.uops > MAX_CLASS_UOPS {
                return Err(TimingError::InvalidConfig {
                    field,
                    reason: "uops must be in 1..=64",
                });
            }
        }
        Ok(())
    }
}

/// Decoupled command/uop queue and ROB local model parameters (ADR 0026). Structures are
/// the command queue (CQ, commands), uop queue (UQ, uops), reservation stations (RS,
/// uops), and reorder buffer (ROB, commands). `scoreboard` enables register-dependency
/// waits; `memory_latency_hook` is added to the cache-hierarchy latency of data-access
/// commands. All values are model parameters, not hardware measurements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueConfig {
    pub command_queue: u32,
    pub uop_queue: u32,
    pub reservation_stations: u32,
    pub rob_depth: u32,
    pub issue_width: u32,
    pub scoreboard: bool,
    pub memory_latency_hook: u32,
    pub classes: OpClassesConfig,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            command_queue: 8,
            uop_queue: 16,
            reservation_stations: 8,
            rob_depth: 16,
            issue_width: 2,
            scoreboard: true,
            memory_latency_hook: 0,
            classes: OpClassesConfig::default(),
        }
    }
}

impl QueueConfig {
    pub fn validate(&self) -> Result<(), TimingError> {
        for (field, value) in [
            ("queue.command_queue", self.command_queue),
            ("queue.uop_queue", self.uop_queue),
            ("queue.reservation_stations", self.reservation_stations),
            ("queue.rob_depth", self.rob_depth),
        ] {
            if value == 0 || value > MAX_QUEUE_DEPTH {
                return Err(TimingError::InvalidConfig {
                    field,
                    reason: "must be in 1..=1024 entries",
                });
            }
        }
        if self.issue_width == 0 || self.issue_width > MAX_ISSUE_WIDTH {
            return Err(TimingError::InvalidConfig {
                field: "queue.issue_width",
                reason: "must be in 1..=16 issues per cycle",
            });
        }
        if self.memory_latency_hook > MAX_MEMORY_HOOK_CYCLES {
            return Err(TimingError::InvalidConfig {
                field: "queue.memory_latency_hook",
                reason: "must be in 0..=1000000 cycles",
            });
        }
        self.classes.validate()
    }
}

/// Single-hart hazard parameters for the 5-stage pipeline.
///
/// All values are model parameters, not hardware measurements. `store_buffer_entries = 0`
/// keeps stores synchronous in MEM; a positive capacity posts cacheable plain stores into a
/// FIFO store buffer whose head drains its cache access in the background. `memory_ports`
/// models structural hazards: `0` means no port conflict rule, `1` blocks a new instruction
/// fetch while the MEM stage holds a data-access step. `store_forwarding` forwards a
/// buffered store's data to a younger load to an address inside the store's byte range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HazardConfig {
    pub store_buffer_entries: u32,
    pub store_forwarding: bool,
    pub memory_ports: u32,
}

impl HazardConfig {
    pub fn validate(&self) -> Result<(), TimingError> {
        if self.store_buffer_entries > MAX_STORE_BUFFER_ENTRIES {
            return Err(TimingError::InvalidConfig {
                field: "hazards.store_buffer_entries",
                reason: "must be in 0..=64 entries",
            });
        }
        if self.store_forwarding && self.store_buffer_entries == 0 {
            return Err(TimingError::InvalidConfig {
                field: "hazards.store_forwarding",
                reason: "requires store_buffer_entries > 0",
            });
        }
        if self.memory_ports > MAX_MEMORY_PORTS {
            return Err(TimingError::InvalidConfig {
                field: "hazards.memory_ports",
                reason: "must be in 0..=8 ports",
            });
        }
        Ok(())
    }
}

/// Fully-associative LRU translation lookaside buffer parameters. A miss charges
/// `walk_latency_cycles` and fills the entry; device/non-cacheable accesses bypass it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlbConfig {
    pub entries: u32,
    pub page_bytes: u32,
    pub walk_latency_cycles: u32,
}

impl TlbConfig {
    pub const fn new(entries: u32, page_bytes: u32, walk_latency_cycles: u32) -> Self {
        Self {
            entries,
            page_bytes,
            walk_latency_cycles,
        }
    }

    pub fn validate(&self) -> Result<(), TimingError> {
        if self.entries == 0 || self.entries > MAX_TLB_ENTRIES {
            return Err(TimingError::InvalidConfig {
                field: "tlb.entries",
                reason: "must be in 1..=1024 entries",
            });
        }
        if self.page_bytes < 4096
            || !self.page_bytes.is_power_of_two()
            || self.page_bytes > MAX_TLB_PAGE_BYTES
        {
            return Err(TimingError::InvalidConfig {
                field: "tlb.page_bytes",
                reason: "must be a power of two in 4096..=1073741824",
            });
        }
        if self.walk_latency_cycles == 0 || self.walk_latency_cycles > MAX_CACHE_LATENCY_CYCLES {
            return Err(TimingError::InvalidConfig {
                field: "tlb.walk_latency_cycles",
                reason: "must be in 1..=100000",
            });
        }
        Ok(())
    }
}

/// Multi-hart shared-memory contention parameters. `harts` identical harts share the
/// hierarchy's shared levels and memory over `shared_ports` request slots; an access that
/// misses L1 pays `ceil(harts / shared_ports) - 1` extra times its shared latency. This is
/// an analytic contention model, not a cycle-accurate SMP simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentionConfig {
    pub harts: u32,
    pub shared_ports: u32,
}

impl ContentionConfig {
    pub const fn new(harts: u32, shared_ports: u32) -> Self {
        Self {
            harts,
            shared_ports,
        }
    }

    pub fn validate(&self) -> Result<(), TimingError> {
        if self.harts == 0 || self.harts > MAX_CONTENTION_HARTS {
            return Err(TimingError::InvalidConfig {
                field: "contention.harts",
                reason: "must be in 1..=8 harts",
            });
        }
        if self.shared_ports == 0 || self.shared_ports > MAX_SHARED_PORTS {
            return Err(TimingError::InvalidConfig {
                field: "contention.shared_ports",
                reason: "must be in 1..=16 ports",
            });
        }
        Ok(())
    }
}

/// Complete timing configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimingConfig {
    pub pipeline: PipelineConfig,
    pub memory: MemoryHierarchyConfig,
    /// Optional decoupled queue/ROB local model. `None` (default) keeps the in-order
    /// 5-stage model only, so existing rows stay byte-identical; `Some` adds the decoupled
    /// sub-model report alongside the pipeline report.
    pub queue: Option<QueueConfig>,
    /// Optional 5-stage single-hart hazard model (posted store buffer, forwarding, shared
    /// memory ports); `None` (default) keeps the existing pipeline rows.
    pub hazards: Option<HazardConfig>,
    /// Optional TLB/page-walk latency model; `None` (default) charges no walk cost.
    pub tlb: Option<TlbConfig>,
    /// Optional multi-hart shared-port contention model; `None` (default) is single-hart.
    pub contention: Option<ContentionConfig>,
}

impl TimingConfig {
    pub fn validate(&self) -> Result<(), TimingError> {
        self.memory.l1i.validate("l1i")?;
        self.memory.l1d.validate("l1d")?;
        if let Some(l2) = &self.memory.l2 {
            l2.validate("l2")?;
        }
        if let Some(l3) = &self.memory.l3 {
            l3.validate("l3")?;
        }
        if self.memory.memory_latency_cycles == 0
            || self.memory.memory_latency_cycles > MAX_MEMORY_LATENCY_CYCLES
        {
            return Err(TimingError::InvalidConfig {
                field: "memory_latency_cycles",
                reason: "must be in 1..=1000000",
            });
        }
        if self.memory.memory_channels == 0 || self.memory.memory_channels > MAX_SHARED_PORTS {
            return Err(TimingError::InvalidConfig {
                field: "memory_channels",
                reason: "must be in 1..=16 channels",
            });
        }
        if self.memory.memory_bus_bytes == 0
            || self.memory.memory_bus_bytes > 64
            || !self.memory.memory_bus_bytes.is_power_of_two()
        {
            return Err(TimingError::InvalidConfig {
                field: "memory_bus_bytes",
                reason: "must be a power of two in 1..=64 bytes",
            });
        }
        if let Some(queue) = &self.queue {
            queue.validate()?;
        }
        if let Some(hazards) = &self.hazards {
            hazards.validate()?;
        }
        if let Some(tlb) = &self.tlb {
            tlb.validate()?;
        }
        if let Some(contention) = &self.contention {
            contention.validate()?;
        }
        Ok(())
    }
}

/// Typed timing errors (configuration or malformed/unsupported trace input).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimingError {
    InvalidConfig {
        field: &'static str,
        reason: &'static str,
    },
    MalformedTrace {
        reason: &'static str,
    },
    Simulation {
        reason: &'static str,
    },
}

impl fmt::Display for TimingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimingError::InvalidConfig { field, reason } => {
                write!(f, "invalid timing config: {field}: {reason}")
            }
            TimingError::MalformedTrace { reason } => {
                write!(f, "malformed event trace: {reason}")
            }
            TimingError::Simulation { reason } => write!(f, "timing simulation failed: {reason}"),
        }
    }
}

impl std::error::Error for TimingError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid_and_sized_as_documented() {
        let config = TimingConfig::default();
        assert!(config.validate().is_ok());
        assert_eq!(config.memory.l1i.size_bytes(), 32 * 1024);
        assert_eq!(config.memory.l1d.size_bytes(), 32 * 1024);
        assert_eq!(config.memory.l2.unwrap().size_bytes(), 256 * 1024);
        assert_eq!(config.memory.l3.unwrap().size_bytes(), 2 * 1024 * 1024);
        assert_eq!(config.memory.memory_latency_cycles, 100);
    }

    #[test]
    fn invalid_cache_geometry_is_rejected() {
        let mut config = TimingConfig::default();
        config.memory.l1d.sets = 0;
        assert_eq!(
            config.validate(),
            Err(TimingError::InvalidConfig {
                field: "l1d",
                reason: "sets must be > 0"
            })
        );
        let mut config = TimingConfig::default();
        config.memory.l2 = Some(CacheConfig::new(1, 0, 64, 8));
        assert!(matches!(
            config.validate(),
            Err(TimingError::InvalidConfig { field: "l2", .. })
        ));
        let mut config = TimingConfig::default();
        config.memory.l1i.line_bytes = 48;
        assert!(matches!(
            config.validate(),
            Err(TimingError::InvalidConfig { field: "l1i", .. })
        ));
        let mut config = TimingConfig::default();
        config.memory.memory_latency_cycles = 0;
        assert!(matches!(
            config.validate(),
            Err(TimingError::InvalidConfig {
                field: "memory_latency_cycles",
                ..
            })
        ));

        // Resource bounds keep CLI-reachable configurations from allocating huge tables or
        // making a step take an unbounded number of cycles.
        let mut config = TimingConfig::default();
        config.memory.l1i = CacheConfig::new(u32::MAX, 8, 64, 1);
        assert_eq!(
            config.validate(),
            Err(TimingError::InvalidConfig {
                field: "l1i",
                reason: "sets*ways must be <= 1048576 lines"
            })
        );
        let mut config = TimingConfig::default();
        config.memory.l1d = CacheConfig {
            data_latency: 100_001,
            ..config.memory.l1d
        };
        assert_eq!(
            config.validate(),
            Err(TimingError::InvalidConfig {
                field: "l1d",
                reason: "data_latency must be in 1..=100000"
            })
        );
        let mut config = TimingConfig::default();
        config.memory.l1i.line_bytes = 131_072;
        assert_eq!(
            config.validate(),
            Err(TimingError::InvalidConfig {
                field: "l1i",
                reason: "line_bytes must be <= 65536"
            })
        );
        let mut config = TimingConfig::default();
        config.memory.memory_latency_cycles = 1_000_001;
        assert_eq!(
            config.validate(),
            Err(TimingError::InvalidConfig {
                field: "memory_latency_cycles",
                reason: "must be in 1..=1000000"
            })
        );
    }

    #[test]
    fn default_queue_config_is_disabled_and_valid_when_enabled() {
        let config = TimingConfig::default();
        assert!(config.queue.is_none(), "default stays on the 5-stage model");
        assert!(config.validate().is_ok());
        let queue = QueueConfig::default();
        assert_eq!(queue.command_queue, 8);
        assert_eq!(queue.uop_queue, 16);
        assert_eq!(queue.reservation_stations, 8);
        assert_eq!(queue.rob_depth, 16);
        assert_eq!(queue.issue_width, 2);
        assert!(queue.scoreboard);
        assert_eq!(queue.memory_latency_hook, 0);
        assert_eq!(queue.classes.vector, OpClassConfig::new(4, 1, 4));
        assert!(queue.validate().is_ok());
    }

    #[test]
    fn invalid_queue_geometry_is_rejected() {
        assert_eq!(
            QueueConfig {
                command_queue: 0,
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.command_queue",
                reason: "must be in 1..=1024 entries"
            })
        );
        assert!(matches!(
            QueueConfig {
                uop_queue: 2048,
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.uop_queue",
                ..
            })
        ));
        assert!(matches!(
            QueueConfig {
                reservation_stations: 0,
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.reservation_stations",
                ..
            })
        ));
        assert!(matches!(
            QueueConfig {
                rob_depth: 0,
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.rob_depth",
                ..
            })
        ));
        assert!(matches!(
            QueueConfig {
                issue_width: 32,
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.issue_width",
                ..
            })
        ));
        assert!(matches!(
            QueueConfig {
                memory_latency_hook: 1_000_001,
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.memory_latency_hook",
                ..
            })
        ));

        // Class table validation is fail-closed, including zero throughput/uops and bounds.
        assert_eq!(
            QueueConfig {
                classes: OpClassesConfig {
                    alu: OpClassConfig::new(0, 1, 1),
                    ..OpClassesConfig::default()
                },
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.classes.alu",
                reason: "latency must be in 1..=100000"
            })
        );
        assert_eq!(
            QueueConfig {
                classes: OpClassesConfig {
                    vector: OpClassConfig::new(4, 0, 4),
                    ..OpClassesConfig::default()
                },
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.classes.vector",
                reason: "throughput must be in 1..=16 issues per cycle"
            })
        );
        assert_eq!(
            QueueConfig {
                classes: OpClassesConfig {
                    load: OpClassConfig::new(1, 1, 65),
                    ..OpClassesConfig::default()
                },
                ..QueueConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.classes.load",
                reason: "uops must be in 1..=64"
            })
        );

        // The queue table is validated through TimingConfig::validate too.
        assert!(
            TimingConfig {
                queue: Some(QueueConfig::default()),
                ..TimingConfig::default()
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            TimingConfig {
                queue: Some(QueueConfig {
                    rob_depth: 0,
                    ..QueueConfig::default()
                }),
                ..TimingConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "queue.rob_depth",
                ..
            })
        ));
        // OpClass indexing covers the full table in a stable order.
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
            assert!(class.index() < OpClass::COUNT);
            assert!(!class.name().is_empty());
        }
    }

    #[test]
    fn default_hazard_tlb_and_contention_models_are_disabled_and_validated() {
        let config = TimingConfig::default();
        assert!(config.hazards.is_none());
        assert!(config.tlb.is_none());
        assert!(config.contention.is_none());

        let hazards = HazardConfig {
            store_buffer_entries: 4,
            store_forwarding: true,
            memory_ports: 1,
        };
        assert!(hazards.validate().is_ok());
        assert_eq!(
            HazardConfig {
                store_buffer_entries: 65,
                ..HazardConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "hazards.store_buffer_entries",
                reason: "must be in 0..=64 entries"
            })
        );
        assert_eq!(
            HazardConfig {
                store_buffer_entries: 0,
                store_forwarding: true,
                memory_ports: 0,
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "hazards.store_forwarding",
                reason: "requires store_buffer_entries > 0"
            })
        );
        assert!(matches!(
            HazardConfig {
                memory_ports: 9,
                ..HazardConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "hazards.memory_ports",
                ..
            })
        ));

        let tlb = TlbConfig::new(16, 4096, 20);
        assert!(tlb.validate().is_ok());
        assert_eq!(
            TlbConfig::new(0, 4096, 20).validate(),
            Err(TimingError::InvalidConfig {
                field: "tlb.entries",
                reason: "must be in 1..=1024 entries"
            })
        );
        assert_eq!(
            TlbConfig::new(16, 2048, 20).validate(),
            Err(TimingError::InvalidConfig {
                field: "tlb.page_bytes",
                reason: "must be a power of two in 4096..=1073741824"
            })
        );
        assert_eq!(
            TlbConfig::new(16, 4096, 0).validate(),
            Err(TimingError::InvalidConfig {
                field: "tlb.walk_latency_cycles",
                reason: "must be in 1..=100000"
            })
        );

        let contention = ContentionConfig::new(2, 1);
        assert!(contention.validate().is_ok());
        assert!(matches!(
            ContentionConfig::new(9, 1).validate(),
            Err(TimingError::InvalidConfig {
                field: "contention.harts",
                ..
            })
        ));
        assert!(matches!(
            ContentionConfig::new(2, 0).validate(),
            Err(TimingError::InvalidConfig {
                field: "contention.shared_ports",
                ..
            })
        ));

        assert!(
            TimingConfig {
                hazards: Some(hazards),
                tlb: Some(tlb),
                contention: Some(contention),
                ..TimingConfig::default()
            }
            .validate()
            .is_ok()
        );
        assert!(matches!(
            TimingConfig {
                tlb: Some(TlbConfig::new(16, 4096, 0)),
                ..TimingConfig::default()
            }
            .validate(),
            Err(TimingError::InvalidConfig {
                field: "tlb.walk_latency_cycles",
                ..
            })
        ));
    }
}
