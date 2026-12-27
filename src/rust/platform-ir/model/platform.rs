// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeSet;
use std::fmt::Write as _;

use dialect::{DialectId, Render, Verify, VerifyError, Version, verify_envelope};

use crate::PortKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NodeId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainKind {
    Processor,
    Accelerator,
    Memory,
    External,
}

impl DomainKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Processor => "processor",
            Self::Accelerator => "accelerator",
            Self::Memory => "memory",
            Self::External => "external",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowIr {
    pub base: u64,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformPort {
    pub name: String,
    pub kind: PortKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformNode {
    pub name: String,
    pub compatible: Vec<String>,
    pub domain: DomainKind,
    pub windows: Vec<WindowIr>,
    pub ports: Vec<PlatformPort>,
}

impl PlatformNode {
    pub fn new(name: impl Into<String>, domain: DomainKind) -> Self {
        Self {
            name: name.into(),
            compatible: Vec::new(),
            domain,
            windows: Vec::new(),
            ports: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockIr {
    pub name: String,
    pub hz: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetIr {
    pub name: String,
    pub asserted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrqWireIr {
    pub from: NodeId,
    pub from_port: u32,
    pub to: NodeId,
    pub to_port: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceBinding {
    pub node: NodeId,
    pub frontend: String,
    pub backend: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformIr {
    pub dialect: DialectId,
    pub version: Version,
    pub nodes: Vec<PlatformNode>,
    pub irq_wires: Vec<IrqWireIr>,
    pub clocks: Vec<ClockIr>,
    pub resets: Vec<ResetIr>,
    pub bindings: Vec<DeviceBinding>,
}

impl PlatformIr {
    pub const DIALECT: &'static str = "platform";

    pub fn new() -> Self {
        Self {
            dialect: DialectId::new(Self::DIALECT),
            version: Version::V1_0,
            nodes: Vec::new(),
            irq_wires: Vec::new(),
            clocks: Vec::new(),
            resets: Vec::new(),
            bindings: Vec::new(),
        }
    }

    fn node(&self, id: NodeId, path: &str) -> Result<&PlatformNode, VerifyError> {
        self.nodes
            .get(id.0 as usize)
            .ok_or_else(|| VerifyError::out_of_range(path, format!("unknown node {}", id.0)))
    }

    fn irq_port(&self, node: NodeId, port: u32, path: &str) -> Result<(), VerifyError> {
        let node = self.node(node, path)?;
        let definition = node
            .ports
            .get(port as usize)
            .ok_or_else(|| VerifyError::out_of_range(path, format!("unknown port {port}")))?;
        if definition.kind != PortKind::Irq {
            return Err(VerifyError::invalid(
                path,
                "IRQ wire endpoint is not an IRQ port",
            ));
        }
        Ok(())
    }
}

impl Default for PlatformIr {
    fn default() -> Self {
        Self::new()
    }
}

impl Verify for PlatformIr {
    fn verify(&self) -> Result<(), VerifyError> {
        verify_envelope(&self.dialect, &DialectId::new(Self::DIALECT), self.version)?;
        let mut names = BTreeSet::new();
        for (index, node) in self.nodes.iter().enumerate() {
            let path = format!("nodes[{index}]");
            if node.name.is_empty() || !names.insert(node.name.as_str()) {
                return Err(VerifyError::duplicate(path, "empty or duplicate node name"));
            }
            let mut port_names = BTreeSet::new();
            for port in &node.ports {
                if port.name.is_empty() || !port_names.insert(port.name.as_str()) {
                    return Err(VerifyError::duplicate(
                        &path,
                        "empty or duplicate port name",
                    ));
                }
            }
            for (window_index, window) in node.windows.iter().enumerate() {
                let end = window
                    .base
                    .checked_add(window.size)
                    .ok_or_else(|| VerifyError::out_of_range(&path, "window address overflows"))?;
                if window.size == 0 {
                    return Err(VerifyError::invalid(&path, "window is empty"));
                }
                for previous in &node.windows[..window_index] {
                    let previous_end =
                        previous.base.checked_add(previous.size).ok_or_else(|| {
                            VerifyError::out_of_range(&path, "previous window overflows")
                        })?;
                    if window.base < previous_end && previous.base < end {
                        return Err(VerifyError::conflict(&path, "node windows overlap"));
                    }
                }
            }
        }
        for (index, wire) in self.irq_wires.iter().enumerate() {
            let path = format!("irq_wires[{index}]");
            self.irq_port(wire.from, wire.from_port, &path)?;
            self.irq_port(wire.to, wire.to_port, &path)?;
        }
        if self.clocks.iter().any(|clock| clock.hz == 0) {
            return Err(VerifyError::invalid(
                "clocks",
                "clock frequency must be non-zero",
            ));
        }
        for (index, binding) in self.bindings.iter().enumerate() {
            let path = format!("bindings[{index}]");
            self.node(binding.node, &path)?;
            if binding.frontend.is_empty() {
                return Err(VerifyError::invalid(path, "frontend is empty"));
            }
        }
        Ok(())
    }
}

impl Render for PlatformIr {
    fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "; {} dialect v{}; render only",
            self.dialect, self.version
        );
        for (index, node) in self.nodes.iter().enumerate() {
            let _ = writeln!(
                out,
                "node {index} {} domain={} compatible={:?} {{",
                node.name,
                node.domain.name(),
                node.compatible
            );
            for window in &node.windows {
                let _ = writeln!(
                    out,
                    "  window base=0x{:x} size=0x{:x}",
                    window.base, window.size
                );
            }
            for (port_index, port) in node.ports.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  port {port_index} {} kind={}",
                    port.name,
                    port.kind.name()
                );
            }
            out.push_str("}\n");
        }
        for wire in &self.irq_wires {
            let _ = writeln!(
                out,
                "irq {}.{} -> {}.{}",
                wire.from.0, wire.from_port, wire.to.0, wire.to_port
            );
        }
        for clock in &self.clocks {
            let _ = writeln!(out, "clock {} hz={}", clock.name, clock.hz);
        }
        for reset in &self.resets {
            let _ = writeln!(out, "reset {} asserted={}", reset.name, reset.asserted);
        }
        for binding in &self.bindings {
            let _ = writeln!(
                out,
                "bind node={} frontend={} backend={:?}",
                binding.node.0, binding.frontend, binding.backend
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn platform() -> PlatformIr {
        let mut p = PlatformIr::new();
        let mut device = PlatformNode::new("/soc/demo", DomainKind::Accelerator);
        device.compatible.push("vendor,demo".to_string());
        device.windows.push(WindowIr {
            base: 0x1000,
            size: 0x1000,
        });
        device.ports.push(PlatformPort {
            name: "irq".to_string(),
            kind: PortKind::Irq,
        });
        let mut controller = PlatformNode::new("/soc/irqc", DomainKind::Processor);
        controller.ports.push(PlatformPort {
            name: "in".to_string(),
            kind: PortKind::Irq,
        });
        p.nodes.push(device);
        p.nodes.push(controller);
        p.irq_wires.push(IrqWireIr {
            from: NodeId(0),
            from_port: 0,
            to: NodeId(1),
            to_port: 0,
        });
        p.clocks.push(ClockIr {
            name: "tick".to_string(),
            hz: 10_000_000,
        });
        p.resets.push(ResetIr {
            name: "cold".to_string(),
            asserted: false,
        });
        p.bindings.push(DeviceBinding {
            node: NodeId(0),
            frontend: "native".to_string(),
            backend: None,
        });
        p
    }

    #[test]
    fn valid_platform_verifies_and_renders_deterministically() {
        let p = platform();
        p.verify().unwrap();
        assert_eq!(p.render(), p.render());
        assert!(p.render().contains("irq 0.0 -> 1.0"));
    }

    #[test]
    fn topology_failures_are_rejected() {
        let mut p = platform();
        p.nodes[0].windows.push(WindowIr {
            base: 0x1800,
            size: 0x100,
        });
        assert!(p.verify().is_err(), "overlapping windows");
        let mut p = platform();
        p.nodes[0].windows[0].size = 0;
        assert!(p.verify().is_err(), "empty window");
        let mut p = platform();
        p.nodes.push(p.nodes[0].clone());
        assert!(p.verify().is_err(), "duplicate node name");
        let mut p = platform();
        p.irq_wires[0].to = NodeId(9);
        assert!(p.verify().is_err(), "unknown wire endpoint");
        let mut p = platform();
        p.nodes[1].ports[0].kind = PortKind::Queue;
        assert!(p.verify().is_err(), "wire endpoint is not IRQ");
        let mut p = platform();
        p.clocks[0].hz = 0;
        assert!(p.verify().is_err(), "zero clock");
        let mut p = platform();
        p.bindings[0].frontend.clear();
        assert!(p.verify().is_err(), "empty frontend");
        let mut p = platform();
        p.bindings[0].node = NodeId(9);
        assert!(p.verify().is_err(), "unknown binding node");
    }
}
