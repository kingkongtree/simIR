// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Timing/op-graph dialect schema.
//!
//! This is a separate typed schedule/resource schema for offline calibration and
//! design-space features, not the functional instruction IR and not a runtime input. It
//! carries typed operation-class nodes, dependency edges with distances, and external
//! feature columns (for example offline IREE dispatch metadata) with exact integer values.
//! Verification fails closed on unknown dialect/version, duplicate ids/edges, dangling
//! endpoints, self loops, and out-of-range feature values; rendering is deterministic text
//! that is never parsed back (docs/dev/ir-dialects.md §3).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use dialect::{DialectId, Render, Verify, VerifyError, Version, verify_envelope};

use crate::config::OpClass;

const MAX_ITEMS: usize = 4096;

/// Node dependency edge kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EdgeKind {
    Data,
    Control,
    Resource,
}

impl EdgeKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Control => "control",
            Self::Resource => "resource",
        }
    }
}

/// Typed unit of one feature column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FeatureUnit {
    Count,
    Cycles,
    Bytes,
    PartsPerMillion,
}

impl FeatureUnit {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Cycles => "cycles",
            Self::Bytes => "bytes",
            Self::PartsPerMillion => "ppm",
        }
    }
}

/// One operation-class node of the op graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpNode {
    pub id: String,
    pub class: OpClass,
    /// Number of dynamic occurrences represented by this node (>= 1).
    pub count: u32,
}

impl OpNode {
    pub fn new(id: impl Into<String>, class: OpClass, count: u32) -> Self {
        Self {
            id: id.into(),
            class,
            count,
        }
    }
}

/// One typed dependency edge between two op nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    /// Dependency distance in dynamic instructions (>= 1).
    pub distance: u32,
}

impl OpEdge {
    pub fn new(
        from: impl Into<String>,
        to: impl Into<String>,
        kind: EdgeKind,
        distance: u32,
    ) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            kind,
            distance,
        }
    }
}

/// One typed exact-integer feature column; ratios use parts per million.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureColumn {
    pub name: String,
    pub unit: FeatureUnit,
    pub value: i64,
}

impl FeatureColumn {
    pub fn new(name: impl Into<String>, unit: FeatureUnit, value: i64) -> Self {
        Self {
            name: name.into(),
            unit,
            value,
        }
    }
}

/// Telemetry/edge annotations stay outside timing model computation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpGraphIr {
    pub dialect: DialectId,
    pub version: Version,
    pub name: String,
    pub ops: Vec<OpNode>,
    pub edges: Vec<OpEdge>,
    pub features: Vec<FeatureColumn>,
}

impl OpGraphIr {
    pub const DIALECT: &'static str = "timing-opgraph";
    pub const VERSION: Version = Version::V1_0;

    /// Empty graph skeleton with the correct envelope.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            dialect: DialectId::new(Self::DIALECT),
            version: Self::VERSION,
            name: name.into(),
            ops: Vec::new(),
            edges: Vec::new(),
            features: Vec::new(),
        }
    }

    pub fn with_ops(mut self, ops: Vec<OpNode>) -> Self {
        self.ops = ops;
        self
    }

    pub fn with_edges(mut self, edges: Vec<OpEdge>) -> Self {
        self.edges = edges;
        self
    }

    pub fn with_features(mut self, features: Vec<FeatureColumn>) -> Self {
        self.features = features;
        self
    }
}

impl Verify for OpGraphIr {
    fn verify(&self) -> Result<(), VerifyError> {
        verify_envelope(&self.dialect, &DialectId::new(Self::DIALECT), self.version)?;
        if self.name.is_empty() {
            return Err(VerifyError::invalid("name", "op-graph name is empty"));
        }
        if self.ops.len() > MAX_ITEMS
            || self.edges.len() > MAX_ITEMS
            || self.features.len() > MAX_ITEMS
        {
            return Err(VerifyError::out_of_range(
                "opgraph",
                "too many schema items",
            ));
        }
        let mut ids = BTreeSet::new();
        for (index, op) in self.ops.iter().enumerate() {
            let path = format!("ops[{index}]");
            if op.id.is_empty() || !ids.insert(op.id.as_str()) {
                return Err(VerifyError::duplicate(path, "empty or duplicate op id"));
            }
            if op.count == 0 {
                return Err(VerifyError::invalid(path, "op count must be >= 1"));
            }
        }
        let mut seen_edges = BTreeSet::new();
        for (index, edge) in self.edges.iter().enumerate() {
            let path = format!("edges[{index}]");
            if !ids.contains(edge.from.as_str()) || !ids.contains(edge.to.as_str()) {
                return Err(VerifyError::out_of_range(
                    path,
                    "edge endpoint references an unknown op id",
                ));
            }
            if edge.from == edge.to {
                return Err(VerifyError::conflict(path, "self edges are not allowed"));
            }
            if edge.distance == 0 {
                return Err(VerifyError::invalid(path, "edge distance must be >= 1"));
            }
            if !seen_edges.insert((edge.from.as_str(), edge.to.as_str(), edge.kind)) {
                return Err(VerifyError::duplicate(path, "duplicate edge"));
            }
        }
        let mut feature_names = BTreeSet::new();
        for (index, feature) in self.features.iter().enumerate() {
            let path = format!("features[{index}]");
            if feature.name.is_empty() || !feature_names.insert(feature.name.as_str()) {
                return Err(VerifyError::duplicate(
                    path,
                    "empty or duplicate feature name",
                ));
            }
            if feature.unit == FeatureUnit::PartsPerMillion
                && !(0..=1_000_000).contains(&feature.value)
            {
                return Err(VerifyError::out_of_range(
                    path,
                    "ppm feature must be in 0..=1000000",
                ));
            }
            if feature.value < 0 && feature.unit != FeatureUnit::Cycles {
                return Err(VerifyError::out_of_range(
                    path,
                    "only cycle deltas may be negative",
                ));
            }
        }
        Ok(())
    }
}

impl Render for OpGraphIr {
    fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "dialect {} version {}", self.dialect, self.version);
        let _ = writeln!(out, "op-graph {} ({} ops)", self.name, self.ops.len());
        for op in &self.ops {
            let _ = writeln!(
                out,
                "  op {} class={} count={}",
                op.id,
                op.class.name(),
                op.count
            );
        }
        for edge in &self.edges {
            let _ = writeln!(
                out,
                "  edge {} -> {} kind={} distance={}",
                edge.from,
                edge.to,
                edge.kind.name(),
                edge.distance
            );
        }
        for feature in &self.features {
            let _ = writeln!(
                out,
                "  feature {} unit={} value={}",
                feature.name,
                feature.unit.name(),
                feature.value
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> OpGraphIr {
        OpGraphIr::new("tiny-dispatch")
            .with_ops(vec![
                OpNode::new("load0", OpClass::Load, 10),
                OpNode::new("add0", OpClass::Alu, 20),
                OpNode::new("store0", OpClass::Store, 10),
            ])
            .with_edges(vec![
                OpEdge::new("load0", "add0", EdgeKind::Data, 2),
                OpEdge::new("add0", "store0", EdgeKind::Data, 1),
            ])
            .with_features(vec![
                FeatureColumn::new("branch_density", FeatureUnit::PartsPerMillion, 125_000),
                FeatureColumn::new("dispatch_overhead_cycles", FeatureUnit::Cycles, -3),
                FeatureColumn::new("working_set", FeatureUnit::Bytes, 1_048_576),
            ])
    }

    #[test]
    fn valid_graph_verifies_and_renders_deterministically() {
        let graph = sample();
        assert!(graph.verify().is_ok());
        let text = graph.render();
        assert_eq!(text, graph.render());
        assert!(text.contains("dialect timing-opgraph version 1.0"));
        assert!(text.contains("op load0 class=load count=10"));
        assert!(text.contains("edge load0 -> add0 kind=data distance=2"));
        assert!(text.contains("feature branch_density unit=ppm value=125000"));
    }

    #[test]
    fn envelope_and_schema_violations_fail_closed() {
        let mut wrong_dialect = sample();
        wrong_dialect.dialect = DialectId::new("device");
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

        let duplicate = OpGraphIr::new("dup").with_ops(vec![
            OpNode::new("a", OpClass::Alu, 1),
            OpNode::new("a", OpClass::Load, 1),
        ]);
        assert!(matches!(
            duplicate.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::Duplicate,
                ..
            })
        ));

        let dangling = OpGraphIr::new("dangling")
            .with_ops(vec![OpNode::new("a", OpClass::Alu, 1)])
            .with_edges(vec![OpEdge::new("a", "missing", EdgeKind::Data, 1)]);
        assert!(matches!(
            dangling.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::OutOfRange,
                ..
            })
        ));

        let self_edge = OpGraphIr::new("self")
            .with_ops(vec![OpNode::new("a", OpClass::Alu, 1)])
            .with_edges(vec![OpEdge::new("a", "a", EdgeKind::Control, 1)]);
        assert!(matches!(
            self_edge.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::Conflict,
                ..
            })
        ));

        let duplicate_edge = OpGraphIr::new("dup-edge")
            .with_ops(vec![
                OpNode::new("a", OpClass::Alu, 1),
                OpNode::new("b", OpClass::Alu, 1),
            ])
            .with_edges(vec![
                OpEdge::new("a", "b", EdgeKind::Data, 1),
                OpEdge::new("a", "b", EdgeKind::Data, 3),
            ]);
        assert!(matches!(
            duplicate_edge.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::Duplicate,
                ..
            })
        ));

        let zero_distance = OpGraphIr::new("dist")
            .with_ops(vec![
                OpNode::new("a", OpClass::Alu, 1),
                OpNode::new("b", OpClass::Alu, 1),
            ])
            .with_edges(vec![OpEdge::new("a", "b", EdgeKind::Data, 0)]);
        assert!(matches!(
            zero_distance.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::InvalidValue,
                ..
            })
        ));

        let bad_ppm = OpGraphIr::new("ppm")
            .with_ops(vec![OpNode::new("a", OpClass::Alu, 1)])
            .with_features(vec![FeatureColumn::new(
                "ratio",
                FeatureUnit::PartsPerMillion,
                1_000_001,
            )]);
        assert!(matches!(
            bad_ppm.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::OutOfRange,
                ..
            })
        ));

        let empty_name = OpGraphIr::new("");
        assert!(matches!(
            empty_name.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::InvalidValue,
                ..
            })
        ));
    }
}
