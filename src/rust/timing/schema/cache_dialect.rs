// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Cache-hierarchy dialect schema and pinned GEM5 classic-cache dimension mapping.
//!
//! This is a separate typed resource schema (`timing-cache-hierarchy` 1.0), never the
//! functional instruction IR and never runtime inference input. It names cache hierarchy
//! dimensions in simIR vocabulary (level role/scope, geometry, latency split, MSHRs,
//! prefetcher, replacement/write policy, memory organization) and records a pinned 1:1
//! mapping to GEM5 classic-cache parameters with a modeled or rejected-at-admission status
//! per dimension (`GEM5_CLASSIC_DIMENSIONS`). Verification fails closed on envelope,
//! duplicate names, and range errors; admission converts a valid hierarchy to the timing
//! model configuration or returns a typed rejection for every unmodeled dimension value.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use dialect::{DialectId, Render, Verify, VerifyError, Version, verify_envelope};

use crate::config::{
    CacheConfig, MemoryHierarchyConfig, PrefetchConfig, PrefetchKind, ReplacementPolicy,
};

const MAX_LEVELS: usize = 8;
const MAX_LATENCY: u32 = 100_000;
const MAX_RESOURCE: u32 = 1024;

/// Cache level role in the hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CacheRole {
    Instruction,
    Data,
    Unified,
}

impl CacheRole {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Instruction => "instruction",
            Self::Data => "data",
            Self::Unified => "unified",
        }
    }
}

/// Cache level sharing scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CacheScope {
    Private,
    Shared,
}

impl CacheScope {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Shared => "shared",
        }
    }
}

/// Replacement policy dimension (model supports `Lru` and `Fifo`; others are rejected).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplacementPolicyIr {
    Lru,
    Fifo,
    Random,
    TreePlru,
    WeightedLru,
}

impl ReplacementPolicyIr {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lru => "lru",
            Self::Fifo => "fifo",
            Self::Random => "random",
            Self::TreePlru => "tree_plru",
            Self::WeightedLru => "weighted_lru",
        }
    }
}

/// Write policy dimension (GEM5 classic caches are write-back; write-through is rejected).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePolicyIr {
    WriteBack,
    WriteThrough,
}

impl WritePolicyIr {
    pub const fn name(self) -> &'static str {
        match self {
            Self::WriteBack => "writeback",
            Self::WriteThrough => "writethrough",
        }
    }
}

/// Clusivity dimension (only mostly-inclusive is modeled; exclusive is rejected).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusivityIr {
    MostlyInclusive,
    MostlyExclusive,
}

impl ClusivityIr {
    pub const fn name(self) -> &'static str {
        match self {
            Self::MostlyInclusive => "mostly_inclusive",
            Self::MostlyExclusive => "mostly_exclusive",
        }
    }
}

/// Prefetcher kind dimension; `Other` carries an unmodeled GEM5 prefetcher class name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefetchKindIr {
    None,
    NextLine,
    Stride,
    Other(String),
}

impl PrefetchKindIr {
    pub fn name(&self) -> &str {
        match self {
            Self::None => "none",
            Self::NextLine => "next-line",
            Self::Stride => "stride",
            Self::Other(name) => name.as_str(),
        }
    }
}

/// Per-level prefetcher dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefetchIr {
    pub kind: PrefetchKindIr,
    pub degree: u32,
    pub distance: u32,
    pub page_bytes: u32,
    pub on_miss: bool,
    pub on_read: bool,
    pub on_write: bool,
    pub on_data: bool,
    pub on_inst: bool,
}

impl Default for PrefetchIr {
    fn default() -> Self {
        Self {
            kind: PrefetchKindIr::None,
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

/// One cache level in simIR dialect vocabulary with the full pinned GEM5 classic-cache
/// parameter surface; admission rejects unmodeled values explicitly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheLevelIr {
    pub name: String,
    pub role: CacheRole,
    pub scope: CacheScope,
    pub sets: u32,
    pub ways: u32,
    pub line_bytes: u32,
    pub tag_latency: u32,
    pub data_latency: u32,
    pub response_latency: u32,
    pub sequential_access: bool,
    pub mshrs: u32,
    pub tgts_per_mshr: u32,
    pub demand_mshr_reserve: u32,
    pub prefetch: PrefetchIr,
    pub replacement: ReplacementPolicyIr,
    pub write_policy: WritePolicyIr,
    pub write_allocate: bool,
    pub writeback_clean: bool,
    pub write_buffers: u32,
    pub clusivity: ClusivityIr,
    pub is_read_only: bool,
    pub write_allocator: bool,
    pub compressor: bool,
    pub partitioning: bool,
    pub max_miss_count: u32,
    pub warmup_percentage: u32,
    pub move_contractions: bool,
    pub replace_expansions: bool,
}

impl CacheLevelIr {
    /// A level with all defaults and the given identity/geometry placement.
    pub fn new(name: impl Into<String>, role: CacheRole, scope: CacheScope) -> Self {
        Self {
            name: name.into(),
            role,
            scope,
            sets: 64,
            ways: 8,
            line_bytes: 64,
            tag_latency: 1,
            data_latency: 1,
            response_latency: 0,
            sequential_access: false,
            mshrs: 0,
            tgts_per_mshr: 0,
            demand_mshr_reserve: 0,
            prefetch: PrefetchIr::default(),
            replacement: ReplacementPolicyIr::Lru,
            write_policy: WritePolicyIr::WriteBack,
            write_allocate: true,
            writeback_clean: false,
            write_buffers: 0,
            clusivity: ClusivityIr::MostlyInclusive,
            is_read_only: false,
            write_allocator: false,
            compressor: false,
            partitioning: false,
            max_miss_count: 0,
            warmup_percentage: 0,
            move_contractions: true,
            replace_expansions: true,
        }
    }

    pub fn with_latency(mut self, tag: u32, data: u32, response: u32) -> Self {
        self.tag_latency = tag;
        self.data_latency = data;
        self.response_latency = response;
        self
    }

    pub fn with_geometry(mut self, sets: u32, ways: u32, line_bytes: u32) -> Self {
        self.sets = sets;
        self.ways = ways;
        self.line_bytes = line_bytes;
        self
    }

    pub fn with_mshrs(mut self, mshrs: u32, tgts_per_mshr: u32) -> Self {
        self.mshrs = mshrs;
        self.tgts_per_mshr = tgts_per_mshr;
        self
    }

    pub fn with_prefetch(mut self, kind: PrefetchKindIr, degree: u32, distance: u32) -> Self {
        self.prefetch = PrefetchIr {
            kind,
            degree,
            distance,
            ..PrefetchIr::default()
        };
        self
    }
}

/// Memory organization dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryIr {
    pub latency_cycles: u32,
    pub channels: u32,
    pub bus_bytes_per_cycle: u32,
}

impl Default for MemoryIr {
    fn default() -> Self {
        Self {
            latency_cycles: 100,
            channels: 1,
            bus_bytes_per_cycle: 8,
        }
    }
}

/// Typed rejection returned by `CacheHierarchyIr::admit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmissionRejection {
    pub dimension: &'static str,
    pub detail: String,
}

impl AdmissionRejection {
    fn new(dimension: &'static str, detail: impl Into<String>) -> Self {
        Self {
            dimension,
            detail: detail.into(),
        }
    }
}

/// Typed cache-hierarchy dialect document (`timing-cache-hierarchy` 1.0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheHierarchyIr {
    pub dialect: DialectId,
    pub version: Version,
    pub name: String,
    pub levels: Vec<CacheLevelIr>,
    pub memory: MemoryIr,
}

impl CacheHierarchyIr {
    pub const DIALECT: &'static str = "timing-cache-hierarchy";
    pub const VERSION: Version = Version::V1_0;

    pub fn new(name: impl Into<String>) -> Self {
        Self {
            dialect: DialectId::new(Self::DIALECT),
            version: Self::VERSION,
            name: name.into(),
            levels: Vec::new(),
            memory: MemoryIr::default(),
        }
    }

    pub fn with_levels(mut self, levels: Vec<CacheLevelIr>) -> Self {
        self.levels = levels;
        self
    }

    pub fn with_memory(mut self, memory: MemoryIr) -> Self {
        self.memory = memory;
        self
    }

    /// Validate and admit this dialect document into the timing model configuration.
    pub fn admit(&self) -> Result<MemoryHierarchyConfig, AdmissionRejection> {
        if let Err(error) = self.verify() {
            return Err(AdmissionRejection::new(
                "schema",
                format!("{:?}: {}", error.kind, error.detail),
            ));
        }
        let mut l1i = None;
        let mut l1d = None;
        let mut unified = Vec::new();
        for level in &self.levels {
            match (level.role, level.scope) {
                (CacheRole::Instruction, CacheScope::Private) => {
                    if l1i.replace(level).is_some() {
                        return Err(AdmissionRejection::new(
                            "topology",
                            "more than one private instruction L1",
                        ));
                    }
                }
                (CacheRole::Data, CacheScope::Private) => {
                    if l1d.replace(level).is_some() {
                        return Err(AdmissionRejection::new(
                            "topology",
                            "more than one private data L1",
                        ));
                    }
                }
                (CacheRole::Unified, CacheScope::Shared) => unified.push(level),
                (role, scope) => {
                    return Err(AdmissionRejection::new(
                        "topology",
                        format!(
                            "unsupported level role/scope combination {} {}",
                            role.name(),
                            scope.name()
                        ),
                    ));
                }
            }
        }
        let (Some(l1i), Some(l1d)) = (l1i, l1d) else {
            return Err(AdmissionRejection::new(
                "topology",
                "requires one private instruction L1 and one private data L1",
            ));
        };
        if unified.len() > 2 {
            return Err(AdmissionRejection::new(
                "topology",
                "at most L2 and L3 unified shared levels are modeled",
            ));
        }
        let l2 = unified.first().copied();
        let l3 = unified.get(1).copied();
        for (level, is_l1d) in [
            (Some(l1i), false),
            (Some(l1d), true),
            (l2, false),
            (l3, false),
        ] {
            if let Some(level) = level {
                admit_level(level, is_l1d)?;
            }
        }
        Ok(MemoryHierarchyConfig {
            l1i: convert_level(l1i)?,
            l1d: convert_level(l1d)?,
            l2: l2.map(convert_level).transpose()?,
            l3: l3.map(convert_level).transpose()?,
            memory_latency_cycles: self.memory.latency_cycles,
            memory_channels: self.memory.channels,
            memory_bus_bytes: self.memory.bus_bytes_per_cycle,
        })
    }
}

fn admit_level(level: &CacheLevelIr, is_l1d: bool) -> Result<(), AdmissionRejection> {
    if !level.write_allocate && !is_l1d {
        return Err(AdmissionRejection::new(
            "write_allocate",
            format!(
                "{}: write-no-allocate is modeled for the L1 data cache only",
                level.name
            ),
        ));
    }
    if level.demand_mshr_reserve != 0 {
        return Err(AdmissionRejection::new(
            "demand_mshr_reserve",
            format!("{}: nonzero reserve is not modeled", level.name),
        ));
    }
    if level.write_buffers != 0 {
        return Err(AdmissionRejection::new(
            "write_buffers",
            format!("{}: write buffers are not modeled", level.name),
        ));
    }
    if level.warmup_percentage != 0 {
        return Err(AdmissionRejection::new(
            "warmup_percentage",
            format!("{}: warmup percentage is not modeled", level.name),
        ));
    }
    if level.max_miss_count != 0 {
        return Err(AdmissionRejection::new(
            "max_miss_count",
            format!("{}: diagnostic miss counter is not modeled", level.name),
        ));
    }
    if level.write_allocator {
        return Err(AdmissionRejection::new(
            "write_allocator",
            format!("{}: write allocator is not modeled", level.name),
        ));
    }
    if level.compressor {
        return Err(AdmissionRejection::new(
            "compressor",
            format!("{}: cache compression is not modeled", level.name),
        ));
    }
    if level.partitioning {
        return Err(AdmissionRejection::new(
            "partitioning_manager",
            format!("{}: cache partitioning is not modeled", level.name),
        ));
    }
    if !level.move_contractions || !level.replace_expansions {
        return Err(AdmissionRejection::new(
            "compression_expansions",
            format!(
                "{}: compression expansion handling is not modeled",
                level.name
            ),
        ));
    }
    if level.is_read_only && level.role != CacheRole::Instruction {
        return Err(AdmissionRejection::new(
            "is_read_only",
            format!(
                "{}: read-only data/unified levels are not modeled",
                level.name
            ),
        ));
    }
    match level.replacement {
        ReplacementPolicyIr::Lru | ReplacementPolicyIr::Fifo => {}
        other => {
            return Err(AdmissionRejection::new(
                "replacement_policy",
                format!(
                    "{}: replacement policy {} is not modeled",
                    level.name,
                    other.name()
                ),
            ));
        }
    }
    if level.write_policy != WritePolicyIr::WriteBack {
        return Err(AdmissionRejection::new(
            "write_policy",
            format!(
                "{}: write policy {} is not modeled",
                level.name,
                level.write_policy.name()
            ),
        ));
    }
    if level.clusivity != ClusivityIr::MostlyInclusive {
        return Err(AdmissionRejection::new(
            "clusivity",
            format!(
                "{}: clusivity {} is not modeled",
                level.name,
                level.clusivity.name()
            ),
        ));
    }
    if let PrefetchKindIr::Other(name) = &level.prefetch.kind {
        return Err(AdmissionRejection::new(
            "prefetcher",
            format!("{}: prefetcher {name} is not modeled", level.name),
        ));
    }
    Ok(())
}

fn convert_level(level: &CacheLevelIr) -> Result<CacheConfig, AdmissionRejection> {
    let prefetch_kind = match level.prefetch.kind {
        PrefetchKindIr::None => PrefetchKind::None,
        PrefetchKindIr::NextLine => PrefetchKind::NextLine,
        PrefetchKindIr::Stride => PrefetchKind::Stride,
        PrefetchKindIr::Other(ref name) => {
            return Err(AdmissionRejection::new(
                "prefetcher",
                format!("{}: prefetcher {name} is not modeled", level.name),
            ));
        }
    };
    let replacement = match level.replacement {
        ReplacementPolicyIr::Lru => ReplacementPolicy::Lru,
        ReplacementPolicyIr::Fifo => ReplacementPolicy::Fifo,
        _ => {
            return Err(AdmissionRejection::new(
                "replacement_policy",
                format!(
                    "{}: replacement policy {} is not modeled",
                    level.name,
                    level.replacement.name()
                ),
            ));
        }
    };
    let config = CacheConfig {
        sets: level.sets,
        ways: level.ways,
        line_bytes: level.line_bytes,
        tag_latency: level.tag_latency,
        data_latency: level.data_latency,
        response_latency: level.response_latency,
        sequential_access: level.sequential_access,
        replacement,
        prefetch: PrefetchConfig {
            kind: prefetch_kind,
            degree: level.prefetch.degree,
            distance: level.prefetch.distance,
            page_bytes: level.prefetch.page_bytes,
            on_miss: level.prefetch.on_miss,
            on_read: level.prefetch.on_read,
            on_write: level.prefetch.on_write,
            on_data: level.prefetch.on_data,
            on_inst: level.prefetch.on_inst,
        },
        write_allocate: level.write_allocate,
        writeback_clean: level.writeback_clean,
        mshrs: level.mshrs,
        tgts_per_mshr: level.tgts_per_mshr,
    };
    config
        .validate("level")
        .map_err(|error| AdmissionRejection::new("schema", error.to_string()))?;
    Ok(config)
}

impl Verify for CacheHierarchyIr {
    fn verify(&self) -> Result<(), VerifyError> {
        verify_envelope(&self.dialect, &DialectId::new(Self::DIALECT), self.version)?;
        if self.name.is_empty() {
            return Err(VerifyError::invalid("name", "hierarchy name is empty"));
        }
        if self.levels.is_empty() || self.levels.len() > MAX_LEVELS {
            return Err(VerifyError::out_of_range(
                "levels",
                "must contain 1..=8 cache levels",
            ));
        }
        if self.memory.latency_cycles == 0 || self.memory.latency_cycles > 1_000_000 {
            return Err(VerifyError::out_of_range(
                "memory.latency_cycles",
                "must be in 1..=1000000",
            ));
        }
        if self.memory.channels == 0 || self.memory.channels > 16 {
            return Err(VerifyError::out_of_range(
                "memory.channels",
                "must be in 1..=16",
            ));
        }
        if self.memory.bus_bytes_per_cycle == 0
            || self.memory.bus_bytes_per_cycle > 64
            || !self.memory.bus_bytes_per_cycle.is_power_of_two()
        {
            return Err(VerifyError::out_of_range(
                "memory.bus_bytes_per_cycle",
                "must be a power of two in 1..=64",
            ));
        }
        let mut names = BTreeSet::new();
        for (index, level) in self.levels.iter().enumerate() {
            let path = format!("levels[{index}]");
            if level.name.is_empty() || !names.insert(level.name.as_str()) {
                return Err(VerifyError::duplicate(
                    path,
                    "empty or duplicate level name",
                ));
            }
            if level.sets == 0
                || level.ways == 0
                || level.sets > MAX_LATENCY
                || level.ways > MAX_LATENCY
            {
                return Err(VerifyError::out_of_range(
                    path,
                    "sets and ways must be in 1..=100000",
                ));
            }
            if level.line_bytes < 4
                || !level.line_bytes.is_power_of_two()
                || level.line_bytes > 65_536
            {
                return Err(VerifyError::invalid(
                    path,
                    "line_bytes must be a power of two in 4..=65536",
                ));
            }
            if level.tag_latency == 0
                || level.tag_latency > MAX_LATENCY
                || level.data_latency == 0
                || level.data_latency > MAX_LATENCY
                || level.response_latency > MAX_LATENCY
            {
                return Err(VerifyError::out_of_range(
                    path,
                    "latencies out of range (tag/data 1..=100000, response 0..=100000)",
                ));
            }
            if level.mshrs > MAX_RESOURCE || level.tgts_per_mshr > 64 {
                return Err(VerifyError::out_of_range(
                    path,
                    "mshrs must be 0..=1024 and tgts_per_mshr 0..=64",
                ));
            }
            if level.mshrs == 0 && level.tgts_per_mshr != 0 {
                return Err(VerifyError::conflict(
                    path,
                    "tgts_per_mshr must be 0 when mshrs is 0",
                ));
            }
            if level.mshrs > 0 && level.tgts_per_mshr == 0 {
                return Err(VerifyError::conflict(
                    path,
                    "tgts_per_mshr must be >= 1 when mshrs > 0",
                ));
            }
            if level.demand_mshr_reserve > MAX_RESOURCE {
                return Err(VerifyError::out_of_range(
                    path,
                    "demand_mshr_reserve must be <= 1024",
                ));
            }
            let prefetch = &level.prefetch;
            match prefetch.kind {
                PrefetchKindIr::None => {
                    if prefetch.degree != 0 || prefetch.distance != 0 {
                        return Err(VerifyError::conflict(
                            path,
                            "prefetch degree/distance must be 0 when kind is none",
                        ));
                    }
                }
                _ => {
                    if prefetch.degree == 0 || prefetch.degree > 64 || prefetch.distance > 64 {
                        return Err(VerifyError::out_of_range(
                            path,
                            "prefetch degree must be 1..=64 and distance 0..=64",
                        ));
                    }
                }
            }
            if prefetch.page_bytes < 4096
                || !prefetch.page_bytes.is_power_of_two()
                || prefetch.page_bytes > (1 << 30)
            {
                return Err(VerifyError::invalid(
                    path,
                    "prefetch page_bytes must be a power of two in 4096..=1073741824",
                ));
            }
            if level.warmup_percentage > 100 {
                return Err(VerifyError::out_of_range(
                    path,
                    "warmup_percentage must be in 0..=100",
                ));
            }
        }
        Ok(())
    }
}

impl Render for CacheHierarchyIr {
    fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "dialect {} version {}", self.dialect, self.version);
        let _ = writeln!(
            out,
            "cache-hierarchy {} ({} levels)",
            self.name,
            self.levels.len()
        );
        for level in &self.levels {
            let _ = writeln!(
                out,
                "  level {} role={} scope={} sets={} ways={} line={}",
                level.name,
                level.role.name(),
                level.scope.name(),
                level.sets,
                level.ways,
                level.line_bytes
            );
            let _ = writeln!(
                out,
                "    latency tag={} data={} response={} sequential={}",
                level.tag_latency,
                level.data_latency,
                level.response_latency,
                level.sequential_access
            );
            let _ = writeln!(
                out,
                "    mshrs={} tgts_per_mshr={} replacement={} write={} allocate={} clean={} clusivity={}",
                level.mshrs,
                level.tgts_per_mshr,
                level.replacement.name(),
                level.write_policy.name(),
                level.write_allocate,
                level.writeback_clean,
                level.clusivity.name()
            );
            let prefetch = &level.prefetch;
            let _ = writeln!(
                out,
                "    prefetch kind={} degree={} distance={} page={} on_miss={} on_inst={}",
                prefetch.kind.name(),
                prefetch.degree,
                prefetch.distance,
                prefetch.page_bytes,
                prefetch.on_miss,
                prefetch.on_inst
            );
        }
        let _ = writeln!(
            out,
            "  memory latency={} channels={} bus_bytes={}",
            self.memory.latency_cycles, self.memory.channels, self.memory.bus_bytes_per_cycle
        );
        out
    }
}

/// Admission status of one mapped dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DimensionStatus {
    /// Modeled in the timing cache hierarchy with typed validation and unit tests.
    Modeled,
    /// Accepted in the dialect schema but rejected at candidate admission until modeled.
    RejectedAtAdmission,
}

/// One row of the pinned simIR <-> GEM5 classic-cache dimension mapping record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DimensionMapping {
    /// Dimension name in simIR cache-hierarchy dialect vocabulary.
    pub simir: &'static str,
    /// GEM5 classic-cache parameter or structural dimension (pinned `gem5 26.0.0.0`).
    pub gem5: &'static str,
    /// Unit or domain of both sides.
    pub unit: &'static str,
    /// One-line semantic mapping and modeled subset limits.
    pub semantic: &'static str,
    pub status: DimensionStatus,
}

/// Pinned 1:1 dimension mapping record against GEM5 classic caches (`BaseCache`,
/// `BaseTags`, `BasePrefetcher`, and the pinned `PrivateL1PrivateL2CacheHierarchy` memory
/// organization). Dimensions whose value is unmodeled fail at `admit()` with a typed
/// `AdmissionRejection`.
pub const GEM5_CLASSIC_DIMENSIONS: &[DimensionMapping] = &[
    DimensionMapping {
        simir: "levels topology (role, scope, level presence)",
        gem5: "cache hierarchy instances (inst/data/unified, private/shared, L1/L2/L3 presence)",
        unit: "topology",
        semantic: "one private instruction L1, one private data L1, optional unified shared L2/L3",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "line_bytes",
        gem5: "block_size (system.cache_line_size)",
        unit: "bytes",
        semantic: "power-of-two line size in 4..=65536; same line geometry on both sides",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "sets",
        gem5: "size / (assoc * block_size) (size parameter)",
        unit: "sets",
        semantic: "set count derived from the GEM5 size/assoc/block_size geometry",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "ways",
        gem5: "assoc",
        unit: "ways",
        semantic: "set associativity count",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "tag_latency",
        gem5: "tag_latency",
        unit: "cycles",
        semantic: "tag lookup latency; sequential hit = tag + data, parallel = max(tag, data)",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "data_latency",
        gem5: "data_latency",
        unit: "cycles",
        semantic: "data access latency on the same hit-latency composition",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "response_latency",
        gem5: "response_latency",
        unit: "cycles",
        semantic: "return-path latency charged on a miss at the level",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "sequential_access",
        gem5: "sequential_access",
        unit: "bool",
        semantic: "false = parallel max(tag, data); true = sequential tag + data",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "mshrs",
        gem5: "mshrs",
        unit: "count",
        semantic: "0 keeps the analytic model unlimited; positive values bound in-flight miss targets",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "tgts_per_mshr",
        gem5: "tgts_per_mshr",
        unit: "count",
        semantic: "targets per MSHR multiply the per-level in-flight capacity (mshrs * tgts_per_mshr)",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "prefetch.kind",
        gem5: "prefetcher",
        unit: "class",
        semantic: "null/NextLine (next-line) and Stride modeled; any other prefetcher class rejected at admission",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "prefetch.degree / prefetch.distance",
        gem5: "StridePrefetcher.degree (distance = stride skip)",
        unit: "lines / strides",
        semantic: "degree lines ahead for next-line; degree stride targets starting distance skipped strides ahead",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "prefetch.page_bytes",
        gem5: "prefetcher.page_bytes",
        unit: "bytes",
        semantic: "prefetch targets stop at a page boundary of this size",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "prefetch.on_miss",
        gem5: "prefetcher.on_miss",
        unit: "bool",
        semantic: "notify the prefetcher only on misses when true, on every access when false",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "prefetch.on_read / on_write / on_data / on_inst",
        gem5: "prefetcher.on_read / on_write / on_data / on_inst",
        unit: "bool",
        semantic: "per-access-kind prefetcher notification gates",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "replacement",
        gem5: "replacement_policy (tags)",
        unit: "policy",
        semantic: "Lru and Fifo modeled; Random/TreePlru/WeightedLru and other policies rejected at admission",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "write_allocate",
        gem5: "write_allocator = null (allocate) vs no-allocate",
        unit: "bool",
        semantic: "false skips the L1D fill on a store miss; write-no-allocate on other levels and write-allocating allocators with limits are rejected at admission",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "writeback_clean",
        gem5: "writeback_clean",
        unit: "bool",
        semantic: "count clean evictions as writebacks when true",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "write_policy",
        gem5: "classic Cache write-back only",
        unit: "policy",
        semantic: "WriteBack modeled; WriteThrough rejected at admission",
        status: DimensionStatus::RejectedAtAdmission,
    },
    DimensionMapping {
        simir: "clusivity",
        gem5: "clusivity",
        unit: "enum",
        semantic: "mostly_inclusive modeled; mostly_exclusive rejected at admission",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "is_read_only",
        gem5: "is_read_only",
        unit: "bool",
        semantic: "instruction levels are read-only by role; read-only data/unified levels rejected at admission",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "memory.latency_cycles",
        gem5: "memory controller + DRAM effective access latency (pinned SingleChannelDDR3_1600)",
        unit: "cycles",
        semantic: "main-memory latency charged when every probed cache level misses",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "memory.channels",
        gem5: "memory channels (pinned single channel)",
        unit: "channels",
        semantic: "scales effective shared memory ports in the contention rule",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "memory.bus_bytes_per_cycle",
        gem5: "memory bus width (64-bit = 8 bytes)",
        unit: "bytes",
        semantic: "scales effective shared memory ports above a 64-bit baseline",
        status: DimensionStatus::Modeled,
    },
    DimensionMapping {
        simir: "demand_mshr_reserve",
        gem5: "demand_mshr_reserve",
        unit: "count",
        semantic: "only 0 accepted; nonzero MSHR reservation rejected at admission",
        status: DimensionStatus::RejectedAtAdmission,
    },
    DimensionMapping {
        simir: "write_buffers",
        gem5: "write_buffers",
        unit: "count",
        semantic: "only 0 accepted; GEM5 default 8 write buffers rejected at admission",
        status: DimensionStatus::RejectedAtAdmission,
    },
    DimensionMapping {
        simir: "warmup_percentage / max_miss_count",
        gem5: "warmup_percentage / max_miss_count",
        unit: "percent / count",
        semantic: "only 0 accepted; warmup state and diagnostic miss limits rejected at admission",
        status: DimensionStatus::RejectedAtAdmission,
    },
    DimensionMapping {
        simir: "write_allocator / compressor / partitioning",
        gem5: "write_allocator / compressor / partitioning_manager",
        unit: "bool (enabled)",
        semantic: "only disabled accepted; write coalescing, compression, and partitioning rejected at admission",
        status: DimensionStatus::RejectedAtAdmission,
    },
    DimensionMapping {
        simir: "move_contractions / replace_expansions",
        gem5: "move_contractions / replace_expansions",
        unit: "bool",
        semantic: "only default true accepted; compression expansion handling rejected when disabled",
        status: DimensionStatus::RejectedAtAdmission,
    },
    DimensionMapping {
        simir: "prefetcher queue / virtual address / hit-trigger controls",
        gem5: "Queued prefetcher latency, queue_size, queue_filter, queue_squash, prefetch_on_access, prefetch_on_pf_hit, use_virtual_addresses",
        unit: "queued prefetcher behavior",
        semantic: "not modeled: prefetches install immediately on effective addresses; custom queued settings rejected at admission",
        status: DimensionStatus::RejectedAtAdmission,
    },
    DimensionMapping {
        simir: "custom address ranges",
        gem5: "addr_ranges",
        unit: "address range",
        semantic: "single system RAM range implicit; custom ranges rejected at admission",
        status: DimensionStatus::RejectedAtAdmission,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> CacheHierarchyIr {
        CacheHierarchyIr::new("classic-two-level").with_levels(vec![
            CacheLevelIr::new("l1i", CacheRole::Instruction, CacheScope::Private)
                .with_geometry(64, 8, 64)
                .with_latency(1, 1, 1),
            CacheLevelIr::new("l1d", CacheRole::Data, CacheScope::Private)
                .with_geometry(64, 8, 64)
                .with_latency(1, 1, 1),
            CacheLevelIr::new("l2", CacheRole::Unified, CacheScope::Shared)
                .with_geometry(512, 4, 64)
                .with_latency(10, 10, 1)
                .with_mshrs(20, 12)
                .with_prefetch(PrefetchKindIr::Stride, 4, 0),
        ])
    }

    #[test]
    fn valid_hierarchy_admits_into_timing_config_and_renders_deterministically() {
        let hierarchy = sample();
        assert!(hierarchy.verify().is_ok());
        let admitted = hierarchy.admit().unwrap();
        assert_eq!(admitted.l1i.tag_latency, 1);
        assert_eq!(admitted.l1i.response_latency, 1);
        assert_eq!(admitted.l1d.ways, 8);
        let l2 = admitted.l2.unwrap();
        assert_eq!(l2.sets, 512);
        assert_eq!(l2.tag_latency, 10);
        assert_eq!(l2.hit_latency(), 10);
        assert_eq!(l2.mshrs, 20);
        assert_eq!(l2.tgts_per_mshr, 12);
        assert_eq!(l2.prefetch.kind, PrefetchKind::Stride);
        assert_eq!(l2.prefetch.degree, 4);
        assert!(admitted.l3.is_none());
        assert_eq!(admitted.memory_latency_cycles, 100);
        let text = hierarchy.render();
        assert_eq!(text, hierarchy.render());
        assert!(text.contains("dialect timing-cache-hierarchy version 1.0"));
        assert!(text.contains("level l1i role=instruction scope=private sets=64 ways=8 line=64"));
        assert!(text.contains("prefetch kind=stride degree=4 distance=0 page=4096"));
    }

    #[test]
    fn envelope_duplicate_and_range_violations_fail_closed() {
        let mut wrong_dialect = sample();
        wrong_dialect.dialect = DialectId::new("timing-opgraph");
        assert!(matches!(
            wrong_dialect.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::UnknownDialect,
                ..
            })
        ));
        let mut wrong_version = sample();
        wrong_version.version = Version::new(2, 0);
        assert!(matches!(
            wrong_version.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::UnsupportedVersion,
                ..
            })
        ));
        let duplicate = CacheHierarchyIr::new("dup").with_levels(vec![
            CacheLevelIr::new("l1i", CacheRole::Instruction, CacheScope::Private),
            CacheLevelIr::new("l1i", CacheRole::Data, CacheScope::Private),
        ]);
        assert!(matches!(
            duplicate.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::Duplicate,
                ..
            })
        ));
        let mut bad_line = sample();
        bad_line.levels[0].line_bytes = 48;
        assert!(matches!(
            bad_line.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::InvalidValue,
                ..
            })
        ));
        let mut bad_latency = sample();
        bad_latency.levels[0].tag_latency = 0;
        assert!(matches!(
            bad_latency.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::OutOfRange,
                ..
            })
        ));
        let mut empty_prefetch = sample();
        empty_prefetch.levels[0].prefetch.degree = 2;
        assert!(matches!(
            empty_prefetch.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::Conflict,
                ..
            })
        ));
        let mut bad_mshr = sample();
        bad_mshr.levels[0].mshrs = 4;
        assert!(matches!(
            bad_mshr.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::Conflict,
                ..
            })
        ));
        let empty = CacheHierarchyIr::new("empty");
        assert!(matches!(
            empty.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::OutOfRange,
                ..
            })
        ));
    }

    #[test]
    fn unmodeled_dimensions_are_rejected_at_admission_with_typed_dimensions() {
        type LevelMutation = Box<dyn Fn(&mut CacheLevelIr)>;
        let cases: Vec<(&'static str, LevelMutation)> = vec![
            (
                "demand_mshr_reserve",
                Box::new(|level| level.demand_mshr_reserve = 1),
            ),
            ("write_buffers", Box::new(|level| level.write_buffers = 8)),
            (
                "warmup_percentage",
                Box::new(|level| level.warmup_percentage = 10),
            ),
            ("max_miss_count", Box::new(|level| level.max_miss_count = 5)),
            (
                "write_allocator",
                Box::new(|level| level.write_allocator = true),
            ),
            ("compressor", Box::new(|level| level.compressor = true)),
            (
                "partitioning_manager",
                Box::new(|level| level.partitioning = true),
            ),
            (
                "compression_expansions",
                Box::new(|level| level.move_contractions = false),
            ),
            (
                "compression_expansions",
                Box::new(|level| level.replace_expansions = false),
            ),
            ("is_read_only", Box::new(|level| level.is_read_only = true)),
            (
                "replacement_policy",
                Box::new(|level| level.replacement = ReplacementPolicyIr::Random),
            ),
            (
                "replacement_policy",
                Box::new(|level| level.replacement = ReplacementPolicyIr::TreePlru),
            ),
            (
                "write_policy",
                Box::new(|level| level.write_policy = WritePolicyIr::WriteThrough),
            ),
            (
                "clusivity",
                Box::new(|level| level.clusivity = ClusivityIr::MostlyExclusive),
            ),
            (
                "prefetcher",
                Box::new(|level| {
                    level.prefetch.kind = PrefetchKindIr::Other("TemporalPrefetcher".into());
                    level.prefetch.degree = 1;
                }),
            ),
        ];
        for (dimension, mutate) in cases {
            let mut hierarchy = sample();
            // Mutate the L2 level so is_read_only is not on an instruction level.
            mutate(&mut hierarchy.levels[2]);
            let rejection = hierarchy.admit().expect_err("must reject unmodeled value");
            assert_eq!(rejection.dimension, dimension, "{}", rejection.detail);
        }

        let mut topology = sample();
        topology.levels[2].scope = CacheScope::Private;
        let rejection = topology
            .admit()
            .expect_err("private unified level is rejected");
        assert_eq!(rejection.dimension, "topology");

        let mut missing_l1 = sample();
        missing_l1.levels.remove(1);
        let rejection = missing_l1.admit().expect_err("data L1 is required");
        assert_eq!(rejection.dimension, "topology");

        let mut too_many_unified = sample();
        let mut extra = CacheLevelIr::new("l3", CacheRole::Unified, CacheScope::Shared);
        extra.prefetch = PrefetchIr::default();
        too_many_unified.levels.push(extra.clone());
        too_many_unified.levels.push(CacheLevelIr::new(
            "l4",
            CacheRole::Unified,
            CacheScope::Shared,
        ));
        let rejection = too_many_unified.admit().expect_err("L4 is rejected");
        assert_eq!(rejection.dimension, "topology");
    }

    #[test]
    fn write_no_allocate_is_l1d_only_and_rejected_elsewhere() {
        let mut l1d_only = sample();
        l1d_only.levels[1].write_allocate = false;
        let admitted = l1d_only.admit().expect("L1D write-no-allocate is modeled");
        assert!(!admitted.l1d.write_allocate);
        assert!(admitted.l1i.write_allocate);
        assert!(admitted.l2.expect("l2").write_allocate);

        for index in [0, 2] {
            let mut hierarchy = sample();
            hierarchy.levels[index].write_allocate = false;
            let rejection = hierarchy
                .admit()
                .expect_err("write-no-allocate outside L1D is rejected");
            assert_eq!(rejection.dimension, "write_allocate");
        }
    }

    #[test]
    fn dimension_matrix_covers_the_pinned_gem5_classic_cache_surface() {
        let names: BTreeSet<&str> = GEM5_CLASSIC_DIMENSIONS
            .iter()
            .map(|mapping| mapping.gem5)
            .collect();
        for needle in [
            "block_size",
            "assoc",
            "tag_latency",
            "data_latency",
            "response_latency",
            "sequential_access",
            "mshrs",
            "tgts_per_mshr",
            "demand_mshr_reserve",
            "prefetcher",
            "on_miss",
            "replacement_policy",
            "writeback_clean",
            "clusivity",
            "write_allocator",
            "is_read_only",
            "write_buffers",
            "compressor",
            "partitioning_manager",
            "warmup_percentage",
            "max_miss_count",
            "move_contractions",
            "replace_expansions",
        ] {
            assert!(
                names.iter().any(|name| name.contains(needle)),
                "missing GEM5 dimension {needle}"
            );
        }
        assert!(
            GEM5_CLASSIC_DIMENSIONS
                .iter()
                .any(|mapping| mapping.status == DimensionStatus::Modeled)
        );
        assert!(
            GEM5_CLASSIC_DIMENSIONS
                .iter()
                .any(|mapping| mapping.status == DimensionStatus::RejectedAtAdmission)
        );
    }
}
