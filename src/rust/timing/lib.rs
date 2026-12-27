// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Trace-driven timing models: a 5-stage in-order pipeline with an LRU cache hierarchy, and
//! an optional decoupled command/uop queue and ROB local model.
//!
//! Timing is a pure observer: it consumes the typed event trace emitted by a hart (fetch/data
//! access events plus commit/trap events) and never mutates architectural state. Without a
//! trace consumer the simulator and guest-visible behaviour are unchanged. The models are
//! analytical models with explicit parameters and limitations, not hardware claims.
#![forbid(unsafe_code)]

mod model;
mod schema;

pub(crate) use model::{cache, memory, pipeline, queue};
pub(crate) use schema::{config, opgraph, report};

pub use cache::{CacheReport, CacheStats};
pub use config::{
    BranchResolution, CacheConfig, ContentionConfig, HazardConfig, MemoryHierarchyConfig, OpClass,
    OpClassConfig, OpClassesConfig, PipelineConfig, QueueConfig, TimingConfig, TimingError,
    TlbConfig,
};
pub use opgraph::{EdgeKind, FeatureColumn, FeatureUnit, OpEdge, OpGraphIr, OpNode};
pub use pipeline::{PipelineModel, simulate};
pub use report::{
    CommitTiming, ContentionReport, HazardReport, QueueOccupancy, QueueReport, QueueStalls,
    StallCounts, TimingReport, TlbReport,
};
