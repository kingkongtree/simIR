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

/// Geometry and hit latency of one cache level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheConfig {
    pub sets: u32,
    pub ways: u32,
    pub line_bytes: u32,
    pub latency_cycles: u32,
}

impl CacheConfig {
    pub const fn new(sets: u32, ways: u32, line_bytes: u32, latency_cycles: u32) -> Self {
        Self {
            sets,
            ways,
            line_bytes,
            latency_cycles,
        }
    }

    pub fn size_bytes(&self) -> u64 {
        u64::from(self.sets)
            .saturating_mul(u64::from(self.ways))
            .saturating_mul(u64::from(self.line_bytes))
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
        if self.latency_cycles == 0 || self.latency_cycles > MAX_CACHE_LATENCY_CYCLES {
            return Err(TimingError::InvalidConfig {
                field,
                reason: "latency_cycles must be in 1..=100000",
            });
        }
        Ok(())
    }
}

/// Memory hierarchy: split L1 I/D plus optional unified L2/L3 and main memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryHierarchyConfig {
    pub l1i: CacheConfig,
    pub l1d: CacheConfig,
    pub l2: Option<CacheConfig>,
    pub l3: Option<CacheConfig>,
    pub memory_latency_cycles: u32,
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

/// Complete timing configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimingConfig {
    pub pipeline: PipelineConfig,
    pub memory: MemoryHierarchyConfig,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self {
            pipeline: PipelineConfig::default(),
            memory: MemoryHierarchyConfig {
                // 32 KiB 8-way L1I and L1D (64 B lines, 1-cycle hit).
                l1i: CacheConfig::new(64, 8, 64, 1),
                l1d: CacheConfig::new(64, 8, 64, 1),
                // 256 KiB 8-way L2, 8-cycle hit.
                l2: Some(CacheConfig::new(512, 8, 64, 8)),
                // 2 MiB 16-way L3, 20-cycle hit.
                l3: Some(CacheConfig::new(2048, 16, 64, 20)),
                // 100-cycle main memory.
                memory_latency_cycles: 100,
            },
        }
    }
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
        config.memory.l1d.latency_cycles = 100_001;
        assert_eq!(
            config.validate(),
            Err(TimingError::InvalidConfig {
                field: "l1d",
                reason: "latency_cycles must be in 1..=100000"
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
}
