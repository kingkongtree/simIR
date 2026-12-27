// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed DSE candidate and timing-profile schema.
//!
//! Candidates are offline design-space records (files exchanged with tooling); they are
//! never parsed at runtime by the timing model. The typed schema validates ranges and
//! reuses the cache-hierarchy dialect admission so unmodeled cache dimensions fail closed.
//! Named timing profiles are static typed presets admitted from measured evidence; the
//! default profile is the unchanged default `TimingConfig` (default rows byte-identical).

use std::fmt;

use dialect::Verify;

use crate::config::{
    BranchResolution, CacheConfig, ContentionConfig, HazardConfig, MemoryHierarchyConfig,
    PipelineConfig, QueueConfig, TimingConfig, TlbConfig,
};
use crate::schema::cache_dialect::{
    CacheHierarchyIr, CacheLevelIr, CacheRole, CacheScope, MemoryIr, PrefetchKindIr,
};

/// Typed candidate/profile error (`dimension` names the offending field or admission
/// dimension).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateError {
    pub dimension: &'static str,
    pub detail: String,
}

impl CandidateError {
    fn new(dimension: &'static str, detail: impl Into<String>) -> Self {
        Self {
            dimension,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for CandidateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.dimension, self.detail)
    }
}

/// Typed offline candidate: pipeline, optional decoupled queue, optional cache-hierarchy
/// dialect document, optional hazard/TLB/contention parameters. `admit()` validates and
/// converts to a `TimingConfig`; surrogate predictions are never produced here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateIr {
    pub name: String,
    pub pipeline: PipelineConfig,
    pub queue: Option<QueueConfig>,
    pub cache: Option<CacheHierarchyIr>,
    pub hazards: Option<HazardConfig>,
    pub tlb: Option<TlbConfig>,
    pub contention: Option<ContentionConfig>,
}

impl CandidateIr {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            pipeline: PipelineConfig::default(),
            queue: None,
            cache: None,
            hazards: None,
            tlb: None,
            contention: None,
        }
    }

    pub fn with_pipeline(mut self, forwarding: bool, branch_resolution: BranchResolution) -> Self {
        self.pipeline = PipelineConfig {
            forwarding,
            branch_resolution,
        };
        self
    }

    pub fn with_queue(mut self, queue: QueueConfig) -> Self {
        self.queue = Some(queue);
        self
    }

    pub fn with_cache(mut self, cache: CacheHierarchyIr) -> Self {
        self.cache = Some(cache);
        self
    }

    pub fn with_hazards(mut self, hazards: HazardConfig) -> Self {
        self.hazards = Some(hazards);
        self
    }

    pub fn with_tlb(mut self, tlb: TlbConfig) -> Self {
        self.tlb = Some(tlb);
        self
    }

    pub fn with_contention(mut self, contention: ContentionConfig) -> Self {
        self.contention = Some(contention);
        self
    }

    /// Validate the typed ranges without admitting unmodeled cache dimensions.
    pub fn verify(&self) -> Result<(), CandidateError> {
        if self.name.is_empty() {
            return Err(CandidateError::new("name", "candidate name is empty"));
        }
        if let Some(queue) = &self.queue {
            queue
                .validate()
                .map_err(|error| CandidateError::new("queue", error.to_string()))?;
        }
        if let Some(hazards) = &self.hazards {
            hazards
                .validate()
                .map_err(|error| CandidateError::new("hazards", error.to_string()))?;
        }
        if let Some(tlb) = &self.tlb {
            tlb.validate()
                .map_err(|error| CandidateError::new("tlb", error.to_string()))?;
        }
        if let Some(contention) = &self.contention {
            contention
                .validate()
                .map_err(|error| CandidateError::new("contention", error.to_string()))?;
        }
        if let Some(cache) = &self.cache {
            cache
                .verify()
                .map_err(|error| CandidateError::new("cache", error.detail))?;
        }
        Ok(())
    }

    /// Validate, admit the cache-hierarchy dialect, and return the resolved timing config.
    pub fn admit(&self) -> Result<TimingConfig, CandidateError> {
        self.verify()?;
        let memory = match &self.cache {
            Some(cache) => cache.admit().map_err(|rejection| {
                CandidateError::new(
                    match rejection.dimension {
                        "demand_mshr_reserve" => "demand_mshr_reserve",
                        "write_buffers" => "write_buffers",
                        "warmup_percentage" => "warmup_percentage",
                        "max_miss_count" => "max_miss_count",
                        "write_allocator" => "write_allocator",
                        "compressor" => "compressor",
                        "partitioning_manager" => "partitioning_manager",
                        "compression_expansions" => "compression_expansions",
                        "is_read_only" => "is_read_only",
                        "replacement_policy" => "replacement_policy",
                        "write_policy" => "write_policy",
                        "clusivity" => "clusivity",
                        "prefetcher" => "prefetcher",
                        "topology" => "topology",
                        _ => "cache",
                    },
                    rejection.detail,
                )
            })?,
            None => MemoryHierarchyConfig::default(),
        };
        let config = TimingConfig {
            pipeline: self.pipeline,
            memory,
            queue: self.queue,
            hazards: self.hazards,
            tlb: self.tlb,
            contention: self.contention,
        };
        config
            .validate()
            .map_err(|error| CandidateError::new("config", error.to_string()))?;
        Ok(config)
    }
}

/// Default timing profile name (byte-identical default rows).
pub const DEFAULT_PROFILE: &str = "default";

const PROFILE_NAMES: &[&str] = &[
    DEFAULT_PROFILE,
    "prefetch-nextline",
    "prefetch-stride-4",
    "pinned-gem5-classic",
];

pub fn profile_names() -> &'static [&'static str] {
    PROFILE_NAMES
}

fn default_levels() -> Vec<CacheLevelIr> {
    let defaults = MemoryHierarchyConfig::default();
    let l1i = defaults.l1i;
    let l1d = defaults.l1d;
    let l2 = defaults.l2.expect("default L2");
    let l3 = defaults.l3.expect("default L3");
    let to_level = |name: &str, role, scope, config: CacheConfig| {
        CacheLevelIr::new(name, role, scope)
            .with_geometry(config.sets, config.ways, config.line_bytes)
            .with_latency(
                config.tag_latency,
                config.data_latency,
                config.response_latency,
            )
    };
    vec![
        to_level("l1i", CacheRole::Instruction, CacheScope::Private, l1i),
        to_level("l1d", CacheRole::Data, CacheScope::Private, l1d),
        to_level("l2", CacheRole::Unified, CacheScope::Shared, l2),
        to_level("l3", CacheRole::Unified, CacheScope::Shared, l3),
    ]
}

fn with_prefetch(
    mut level: CacheLevelIr,
    kind: PrefetchKindIr,
    degree: u32,
    on_miss: bool,
    on_inst: bool,
) -> CacheLevelIr {
    level.prefetch.kind = kind;
    level.prefetch.degree = degree;
    level.prefetch.distance = 0;
    level.prefetch.on_miss = on_miss;
    level.prefetch.on_inst = on_inst;
    level
}

/// Build the typed candidate behind a named timing profile.
pub fn profile_candidate(name: &str) -> Result<CandidateIr, CandidateError> {
    match name {
        "prefetch-nextline" => {
            let levels = default_levels()
                .into_iter()
                .enumerate()
                .map(|(index, level)| {
                    if index <= 2 {
                        with_prefetch(level, PrefetchKindIr::NextLine, 2, true, true)
                    } else {
                        level
                    }
                })
                .collect();
            let mut candidate = CandidateIr::new("prefetch-nextline");
            candidate.cache = Some(
                CacheHierarchyIr::new("prefetch-nextline")
                    .with_levels(levels)
                    .with_memory(MemoryIr::default()),
            );
            Ok(candidate)
        }
        "prefetch-stride-4" => {
            let levels = default_levels()
                .into_iter()
                .enumerate()
                .map(|(index, level)| {
                    if index < 3 {
                        with_prefetch(level, PrefetchKindIr::Stride, 4, true, true)
                    } else {
                        level
                    }
                })
                .collect();
            let mut candidate = CandidateIr::new("prefetch-stride-4");
            candidate.cache = Some(
                CacheHierarchyIr::new("prefetch-stride-4")
                    .with_levels(levels)
                    .with_memory(MemoryIr::default()),
            );
            Ok(candidate)
        }
        "pinned-gem5-classic" => {
            // Pinned gem5 v26.0.0.0 PrivateL1PrivateL2CacheHierarchy parameter mapping
            // (ADR 0044): L1I/L1D 32 KiB 8-way, tag/data 1, response 1, mshrs 16/targets 20;
            // L2 256 KiB 4-way, tag/data 10, response 1, mshrs 20/targets 12; Stride degree 4,
            // on_miss false, on_inst false; LRU; mostly inclusive; writeback clean false.
            let stride = |mut level: CacheLevelIr| {
                level.prefetch.kind = PrefetchKindIr::Stride;
                level.prefetch.degree = 4;
                level.prefetch.distance = 0;
                level.prefetch.on_miss = false;
                level.prefetch.on_inst = false;
                level
            };
            let l1i = stride(
                CacheLevelIr::new("l1i", CacheRole::Instruction, CacheScope::Private)
                    .with_geometry(64, 8, 64)
                    .with_latency(1, 1, 1)
                    .with_mshrs(16, 20),
            );
            let l1d = stride(
                CacheLevelIr::new("l1d", CacheRole::Data, CacheScope::Private)
                    .with_geometry(64, 8, 64)
                    .with_latency(1, 1, 1)
                    .with_mshrs(16, 20),
            );
            let l2 = stride(
                CacheLevelIr::new("l2", CacheRole::Unified, CacheScope::Shared)
                    .with_geometry(512, 4, 64)
                    .with_latency(10, 10, 1)
                    .with_mshrs(20, 12),
            );
            let mut candidate = CandidateIr::new("pinned-gem5-classic");
            candidate.cache = Some(
                CacheHierarchyIr::new("pinned-gem5-classic")
                    .with_levels(vec![l1i, l1d, l2])
                    .with_memory(MemoryIr::default()),
            );
            Ok(candidate)
        }
        DEFAULT_PROFILE => Ok(CandidateIr::new(DEFAULT_PROFILE)),
        other => Err(CandidateError::new(
            "timing_profile",
            format!("unknown timing profile '{other}'"),
        )),
    }
}

/// Resolve a named timing profile to its typed, validated `TimingConfig`.
/// `default` returns `TimingConfig::default()` (byte-identical default rows).
pub fn profile(name: &str) -> Result<TimingConfig, CandidateError> {
    if name == DEFAULT_PROFILE {
        return Ok(TimingConfig::default());
    }
    profile_candidate(name)?.admit()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PrefetchKind;
    use crate::schema::cache_dialect::WritePolicyIr;

    #[test]
    fn default_profile_is_the_default_timing_config() {
        assert_eq!(profile(DEFAULT_PROFILE).unwrap(), TimingConfig::default());
        assert!(profile_names().contains(&DEFAULT_PROFILE));
        for name in profile_names() {
            assert!(
                profile(name).is_ok(),
                "profile {name} must resolve and validate"
            );
        }
        let error = profile("no-such-profile").unwrap_err();
        assert_eq!(error.dimension, "timing_profile");
    }

    #[test]
    fn profiles_are_typed_presets_with_expected_dimensions() {
        let nextline = profile("prefetch-nextline").unwrap();
        assert_eq!(nextline.memory.l1i.prefetch.kind, PrefetchKind::NextLine);
        assert_eq!(nextline.memory.l1i.prefetch.degree, 2);
        assert!(nextline.memory.l1d.prefetch.on_miss);
        assert_eq!(
            nextline.memory.l2.unwrap().prefetch.kind,
            PrefetchKind::NextLine
        );
        assert_eq!(
            nextline.memory.l3.unwrap().prefetch.kind,
            PrefetchKind::None
        );

        let stride = profile("prefetch-stride-4").unwrap();
        assert_eq!(stride.memory.l1d.prefetch.kind, PrefetchKind::Stride);
        assert_eq!(stride.memory.l1d.prefetch.degree, 4);
        assert!(stride.memory.l2.unwrap().prefetch.on_miss);

        let pinned = profile("pinned-gem5-classic").unwrap();
        assert_eq!(pinned.memory.l1i.response_latency, 1);
        assert_eq!(pinned.memory.l1i.mshrs, 16);
        assert_eq!(pinned.memory.l1i.tgts_per_mshr, 20);
        let l2 = pinned.memory.l2.unwrap();
        assert_eq!(l2.ways, 4);
        assert_eq!(l2.tag_latency, 10);
        assert_eq!(l2.data_latency, 10);
        assert_eq!(l2.response_latency, 1);
        assert_eq!(l2.mshrs, 20);
        assert_eq!(l2.tgts_per_mshr, 12);
        assert_eq!(l2.prefetch.kind, PrefetchKind::Stride);
        assert_eq!(l2.prefetch.degree, 4);
        assert!(!l2.prefetch.on_miss);
        assert!(!l2.prefetch.on_inst);
    }

    #[test]
    fn candidate_ranges_and_admission_fail_closed() {
        let mut bad_name = CandidateIr::new("");
        assert_eq!(bad_name.verify().unwrap_err().dimension, "name");
        bad_name.name = "ok".into();
        assert!(bad_name.verify().is_ok());

        let mut bad_queue = CandidateIr::new("q");
        bad_queue.queue = Some(QueueConfig {
            rob_depth: 0,
            ..QueueConfig::default()
        });
        assert_eq!(bad_queue.admit().unwrap_err().dimension, "queue");

        let mut bad_cache = CandidateIr::new("cache");
        let mut level = CacheLevelIr::new("l1i", CacheRole::Instruction, CacheScope::Private);
        level.prefetch.degree = 2;
        bad_cache.cache = Some(CacheHierarchyIr::new("bad").with_levels(vec![
            level,
            CacheLevelIr::new("l1d", CacheRole::Data, CacheScope::Private),
        ]));
        assert_eq!(bad_cache.admit().unwrap_err().dimension, "cache");

        // Unmodeled GEM5 cache dimension is rejected at candidate admission.
        let mut unmodeled = CandidateIr::new("unmodeled");
        let mut l2 = CacheLevelIr::new("l2", CacheRole::Unified, CacheScope::Shared);
        l2.write_buffers = 8;
        l2.write_policy = WritePolicyIr::WriteBack;
        unmodeled.cache = Some(CacheHierarchyIr::new("unmodeled").with_levels(vec![
            CacheLevelIr::new("l1i", CacheRole::Instruction, CacheScope::Private),
            CacheLevelIr::new("l1d", CacheRole::Data, CacheScope::Private),
            l2,
        ]));
        let error = unmodeled.admit().unwrap_err();
        assert_eq!(error.dimension, "write_buffers");

        let mut write_through = CandidateIr::new("wt");
        let mut l2 = CacheLevelIr::new("l2", CacheRole::Unified, CacheScope::Shared);
        l2.write_policy = WritePolicyIr::WriteThrough;
        write_through.cache = Some(CacheHierarchyIr::new("wt").with_levels(vec![
            CacheLevelIr::new("l1i", CacheRole::Instruction, CacheScope::Private),
            CacheLevelIr::new("l1d", CacheRole::Data, CacheScope::Private),
            l2,
        ]));
        assert_eq!(write_through.admit().unwrap_err().dimension, "write_policy");
    }

    #[test]
    fn typed_candidate_admits_pipeline_queue_and_hazard_parameters() {
        let candidate = CandidateIr::new("pipeline-plus")
            .with_pipeline(true, BranchResolution::Ex)
            .with_queue(QueueConfig::default())
            .with_hazards(HazardConfig {
                store_buffer_entries: 4,
                store_forwarding: true,
                memory_ports: 1,
            })
            .with_tlb(TlbConfig::new(8, 4096, 20))
            .with_contention(ContentionConfig::new(2, 1));
        let config = candidate.admit().unwrap();
        assert!(config.queue.is_some());
        assert_eq!(config.hazards.unwrap().store_buffer_entries, 4);
        assert_eq!(config.tlb.unwrap().walk_latency_cycles, 20);
        assert_eq!(config.contention.unwrap().harts, 2);
        assert!(config.validate().is_ok());
    }
}
