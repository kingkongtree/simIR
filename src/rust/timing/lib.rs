// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Trace-driven 5-stage in-order pipeline and cache timing model.
//!
//! Timing is a pure observer: it consumes the typed event trace emitted by a hart (fetch/data
//! access events plus commit/trap events) and never mutates architectural state. Without a
//! trace consumer the simulator and guest-visible behaviour are unchanged. The model is an
//! analytical model with explicit parameters and limitations, not a hardware claim.
#![forbid(unsafe_code)]

mod model;
mod schema;

pub(crate) use model::{cache, pipeline};
pub(crate) use schema::{config, report};

pub use cache::{CacheReport, CacheStats};
pub use config::{
    BranchResolution, CacheConfig, MemoryHierarchyConfig, PipelineConfig, TimingConfig, TimingError,
};
pub use pipeline::{PipelineModel, simulate};
pub use report::{CommitTiming, StallCounts, TimingReport};
