// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared trace filter masks and predicates.
//!
//! Layer/category masks match the CLI dump contract so the CLI, MCP queries, and GUI
//! view-port queries select the same records for a given filter.

/// IR layer records derived from commits.
pub const LAYER_IR: u8 = 1 << 0;
/// Dialect layer records derived from accesses and traps.
pub const LAYER_DIALECT: u8 = 1 << 1;
/// Canonical typed event layer records.
pub const LAYER_EVENT: u8 = 1 << 2;
/// All dump layers.
pub const ALL_LAYERS: u8 = LAYER_IR | LAYER_DIALECT | LAYER_EVENT;

/// Decoded instruction text/category.
pub const CAT_DECODE: u16 = 1 << 0;
/// Register/CSR/memory/control effects summary.
pub const CAT_EFFECTS: u16 = 1 << 1;
/// Memory-access records.
pub const CAT_MEMORY: u16 = 1 << 2;
/// CSR-access records.
pub const CAT_CSR: u16 = 1 << 3;
/// Control-flow records.
pub const CAT_CONTROL: u16 = 1 << 4;
/// Device/MMIO records.
pub const CAT_DEVICE: u16 = 1 << 5;
/// Trap/interrupt records.
pub const CAT_TRAP: u16 = 1 << 6;
/// Commit records.
pub const CAT_COMMIT: u16 = 1 << 7;
/// All dump categories.
pub const ALL_CATEGORIES: u16 = CAT_DECODE
    | CAT_EFFECTS
    | CAT_MEMORY
    | CAT_CSR
    | CAT_CONTROL
    | CAT_DEVICE
    | CAT_TRAP
    | CAT_COMMIT;

/// Inclusive step-index range (`seq`) plus category/layer masks and stride sampling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceFilter {
    pub layers: u8,
    pub categories: u16,
    pub from: Option<u64>,
    pub to: Option<u64>,
    /// Emit only every Nth event sequence (`1` = every event).
    pub sample: u64,
}

impl Default for TraceFilter {
    fn default() -> Self {
        Self {
            layers: ALL_LAYERS,
            categories: ALL_CATEGORIES,
            from: None,
            to: None,
            sample: 1,
        }
    }
}

impl TraceFilter {
    pub fn layer_enabled(&self, layer: u8) -> bool {
        self.layers & layer != 0
    }

    pub fn category_enabled(&self, category: u16) -> bool {
        self.categories & category != 0
    }

    pub fn in_range(&self, seq: u64) -> bool {
        let in_steps =
            self.from.is_none_or(|from| seq >= from) && self.to.is_none_or(|to| seq <= to);
        in_steps && (self.sample <= 1 || seq.is_multiple_of(self.sample))
    }

    /// Deterministic JSON projection used by view/selection and MCP contracts.
    pub fn to_json(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::from("{\"layers\":");
        let _ = write!(out, "{}", self.layers);
        out.push_str(",\"categories\":");
        let _ = write!(out, "{}", self.categories);
        out.push_str(",\"from\":");
        match self.from {
            Some(value) => {
                let _ = write!(out, "{value}");
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"to\":");
        match self.to {
            Some(value) => {
                let _ = write!(out, "{value}");
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"sample\":");
        let _ = write!(out, "{}", self.sample);
        out.push('}');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_filter_accepts_every_event() {
        let filter = TraceFilter::default();
        assert_eq!(filter.layers, ALL_LAYERS);
        assert_eq!(filter.categories, ALL_CATEGORIES);
        assert!(filter.layer_enabled(LAYER_IR));
        assert!(filter.category_enabled(CAT_COMMIT));
        assert!(filter.in_range(0));
        assert!(filter.in_range(42));
    }

    #[test]
    fn range_and_sample_match_cli_dump_semantics() {
        let filter = TraceFilter {
            from: Some(2),
            to: Some(9),
            sample: 3,
            ..TraceFilter::default()
        };
        assert!(!filter.in_range(1));
        assert!(!filter.in_range(2));
        assert!(filter.in_range(3));
        assert!(filter.in_range(6));
        assert!(filter.in_range(9));
        assert!(!filter.in_range(10));
    }

    #[test]
    fn json_projection_is_stable() {
        let filter = TraceFilter {
            layers: LAYER_IR,
            categories: CAT_DECODE,
            from: Some(1),
            to: None,
            sample: 2,
        };
        assert_eq!(
            filter.to_json(),
            "{\"layers\":1,\"categories\":1,\"from\":1,\"to\":null,\"sample\":2}"
        );
    }
}
