// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeSet;
use std::fmt::Write as _;

use dialect::{DialectId, Render, Verify, VerifyError, Version, verify_envelope};

const MAX_ITEMS: usize = 4096;
const MAX_NESTING: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct RegId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PortId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PortKind {
    Queue,
    Portal,
    Stream,
    Dma,
    Irq,
    Clock,
    Reset,
    Blob,
}

impl PortKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Portal => "portal",
            Self::Stream => "stream",
            Self::Dma => "dma",
            Self::Irq => "irq",
            Self::Clock => "clock",
            Self::Reset => "reset",
            Self::Blob => "blob",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortIr {
    pub name: String,
    pub kind: PortKind,
    /// Owned bytes for a canonical blob port; empty and prohibited for every other kind.
    pub blob: Vec<u8>,
}

impl PortIr {
    pub fn new(name: impl Into<String>, kind: PortKind) -> Self {
        Self {
            name: name.into(),
            kind,
            blob: Vec::new(),
        }
    }

    pub fn blob(name: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            kind: PortKind::Blob,
            blob: bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrqOutIr {
    pub name: String,
    pub port: PortId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegIr {
    pub name: String,
    pub offset: u64,
    pub width: u32,
    pub reset: u64,
}

impl RegIr {
    pub fn new(name: impl Into<String>, offset: u64, width: u32, reset: u64) -> Self {
        Self {
            name: name.into(),
            offset,
            width,
            reset,
        }
    }

    pub const fn mask(&self) -> u64 {
        match self.width {
            1 => u8::MAX as u64,
            2 => u16::MAX as u64,
            4 => u32::MAX as u64,
            _ => u64::MAX,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AccessKind {
    Read,
    Write,
}

impl AccessKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Read => 0,
            Self::Write => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchOffset {
    Any,
    Exact(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    And,
    Or,
    Xor,
    Add,
    Sub,
    ShiftLeft,
    ShiftRight,
    Eq,
    NotEq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
}

impl BinaryOp {
    pub const fn name(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
            Self::Xor => "xor",
            Self::Add => "add",
            Self::Sub => "sub",
            Self::ShiftLeft => "shl",
            Self::ShiftRight => "shr",
            Self::Eq => "eq",
            Self::NotEq => "ne",
            Self::Less => "lt",
            Self::LessEq => "le",
            Self::Greater => "gt",
            Self::GreaterEq => "ge",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprIr {
    Constant(u64),
    AccessValue,
    Register(RegId),
    Unary {
        op: UnaryOp,
        value: Box<ExprIr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<ExprIr>,
        right: Box<ExprIr>,
    },
    /// Little-endian bounded blob read used by configuration-style exploratory models.
    BlobRead {
        port: PortId,
        offset: Box<ExprIr>,
        width: u32,
    },
}

impl ExprIr {
    pub const fn constant(value: u64) -> Self {
        Self::Constant(value)
    }

    pub fn binary(op: BinaryOp, left: Self, right: Self) -> Self {
        Self::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    pub fn and(left: Self, right: Self) -> Self {
        Self::binary(BinaryOp::And, left, right)
    }

    pub fn eq(left: Self, right: Self) -> Self {
        Self::binary(BinaryOp::Eq, left, right)
    }

    pub fn register(id: RegId) -> Self {
        Self::Register(id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceEffect {
    TestExit(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionIr {
    SetReg {
        register: RegId,
        value: ExprIr,
    },
    /// Export the expression as the shared test-exit effect.
    EmitTestExit(ExprIr),
    /// Accept the access without changing state.
    Accept,
    Return(ExprIr),
    Reject,
    If {
        condition: ExprIr,
        then_actions: Vec<ActionIr>,
        otherwise: Vec<ActionIr>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleIr {
    pub access: AccessKind,
    pub offset: MatchOffset,
    /// Exact access width, or any architecturally supported width (1/2/4/8).
    pub width: Option<u32>,
    pub actions: Vec<ActionIr>,
}

impl RuleIr {
    pub fn new(access: AccessKind, offset: MatchOffset, width: Option<u32>) -> Self {
        Self {
            access,
            offset,
            width,
            actions: Vec::new(),
        }
    }

    pub fn with_actions(mut self, actions: Vec<ActionIr>) -> Self {
        self.actions = actions;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIr {
    pub dialect: DialectId,
    pub version: Version,
    pub name: String,
    pub window_size: u64,
    pub registers: Vec<RegIr>,
    pub rules: Vec<RuleIr>,
    pub ports: Vec<PortIr>,
    pub irq_out: Vec<IrqOutIr>,
}

impl DeviceIr {
    pub const DIALECT: &'static str = "device";

    pub fn new(name: impl Into<String>, window_size: u64) -> Self {
        Self {
            dialect: DialectId::new(Self::DIALECT),
            version: Version::V1_0,
            name: name.into(),
            window_size,
            registers: Vec::new(),
            rules: Vec::new(),
            ports: Vec::new(),
            irq_out: Vec::new(),
        }
    }

    fn verify_expr(&self, expr: &ExprIr, path: &str, depth: usize) -> Result<(), VerifyError> {
        if depth > MAX_NESTING {
            return Err(VerifyError::out_of_range(
                path,
                "expression nesting exceeds 64",
            ));
        }
        match expr {
            ExprIr::Constant(_) | ExprIr::AccessValue => Ok(()),
            ExprIr::Register(id) => {
                self.registers
                    .get(id.0 as usize)
                    .map(|_| ())
                    .ok_or_else(|| {
                        VerifyError::out_of_range(path, format!("unknown register {}", id.0))
                    })
            }
            ExprIr::Unary { value, .. } => self.verify_expr(value, path, depth + 1),
            ExprIr::Binary { left, right, .. } => {
                self.verify_expr(left, path, depth + 1)?;
                self.verify_expr(right, path, depth + 1)
            }
            ExprIr::BlobRead {
                port,
                offset,
                width,
            } => {
                let definition = self.ports.get(port.0 as usize).ok_or_else(|| {
                    VerifyError::out_of_range(path, format!("unknown port {}", port.0))
                })?;
                if definition.kind != PortKind::Blob {
                    return Err(VerifyError::invalid(path, "blob read requires a blob port"));
                }
                if !matches!(width, 1 | 2 | 4 | 8) {
                    return Err(VerifyError::invalid(
                        path,
                        "blob read width must be 1/2/4/8",
                    ));
                }
                self.verify_expr(offset, path, depth + 1)
            }
        }
    }

    fn verify_actions(
        &self,
        actions: &[ActionIr],
        access: AccessKind,
        path: &str,
        depth: usize,
    ) -> Result<(), VerifyError> {
        if depth > MAX_NESTING {
            return Err(VerifyError::out_of_range(path, "action nesting exceeds 64"));
        }
        for (index, action) in actions.iter().enumerate() {
            let path = format!("{path}[{index}]");
            match action {
                ActionIr::SetReg { register, value } => {
                    self.registers.get(register.0 as usize).ok_or_else(|| {
                        VerifyError::out_of_range(&path, "unknown destination register")
                    })?;
                    self.verify_expr(value, &path, depth + 1)?;
                }
                ActionIr::EmitTestExit(value) => {
                    self.verify_expr(value, &path, depth + 1)?;
                }
                ActionIr::Accept | ActionIr::Reject => {}
                ActionIr::Return(value) => {
                    if access != AccessKind::Read {
                        return Err(VerifyError::invalid(
                            &path,
                            "write rules cannot return data",
                        ));
                    }
                    self.verify_expr(value, &path, depth + 1)?;
                }
                ActionIr::If {
                    condition,
                    then_actions,
                    otherwise,
                } => {
                    self.verify_expr(condition, &path, depth + 1)?;
                    self.verify_actions(then_actions, access, &path, depth + 1)?;
                    self.verify_actions(otherwise, access, &path, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    /// True when every execution path through the action list returns or rejects.
    fn always_terminates(actions: &[ActionIr]) -> bool {
        for action in actions {
            match action {
                ActionIr::Return(_) | ActionIr::Reject => return true,
                ActionIr::If {
                    then_actions,
                    otherwise,
                    ..
                } => {
                    if Self::always_terminates(then_actions) && Self::always_terminates(otherwise) {
                        return true;
                    }
                }
                ActionIr::SetReg { .. } | ActionIr::EmitTestExit(_) | ActionIr::Accept => {}
            }
        }
        false
    }
}

impl Verify for DeviceIr {
    fn verify(&self) -> Result<(), VerifyError> {
        verify_envelope(&self.dialect, &DialectId::new(Self::DIALECT), self.version)?;
        if self.name.is_empty() {
            return Err(VerifyError::invalid("name", "device name is empty"));
        }
        if self.window_size == 0 {
            return Err(VerifyError::invalid("window_size", "window is empty"));
        }
        if self.registers.len() > MAX_ITEMS
            || self.rules.len() > MAX_ITEMS
            || self.ports.len() > MAX_ITEMS
        {
            return Err(VerifyError::out_of_range("device", "too many schema items"));
        }

        let mut names = BTreeSet::new();
        let mut register_ranges = Vec::new();
        for (index, register) in self.registers.iter().enumerate() {
            let path = format!("registers[{index}]");
            if register.name.is_empty() || !names.insert(register.name.as_str()) {
                return Err(VerifyError::duplicate(
                    path,
                    "empty or duplicate register name",
                ));
            }
            if !matches!(register.width, 1 | 2 | 4 | 8) {
                return Err(VerifyError::invalid(path, "register width must be 1/2/4/8"));
            }
            let end = register
                .offset
                .checked_add(u64::from(register.width))
                .ok_or_else(|| VerifyError::out_of_range(&path, "register range overflows"))?;
            if end > self.window_size {
                return Err(VerifyError::out_of_range(path, "register exceeds window"));
            }
            if register.reset & !register.mask() != 0 {
                return Err(VerifyError::invalid(
                    path,
                    "reset value exceeds register width",
                ));
            }
            if register_ranges.iter().any(|&(base, end)| {
                register.offset < end && base < register.offset + u64::from(register.width)
            }) {
                return Err(VerifyError::conflict(path, "register ranges overlap"));
            }
            register_ranges.push((register.offset, end));
        }

        let mut port_names = BTreeSet::new();
        for (index, port) in self.ports.iter().enumerate() {
            let path = format!("ports[{index}]");
            if port.name.is_empty() || !port_names.insert(port.name.as_str()) {
                return Err(VerifyError::duplicate(path, "empty or duplicate port name"));
            }
            if port.kind != PortKind::Blob && !port.blob.is_empty() {
                return Err(VerifyError::invalid(path, "only blob ports own bytes"));
            }
        }
        for (index, irq) in self.irq_out.iter().enumerate() {
            let port = self.ports.get(irq.port.0 as usize).ok_or_else(|| {
                VerifyError::out_of_range(format!("irq_out[{index}]"), "unknown IRQ port")
            })?;
            if port.kind != PortKind::Irq {
                return Err(VerifyError::invalid(
                    format!("irq_out[{index}]"),
                    "IRQ output must reference an IRQ port",
                ));
            }
        }

        for (index, rule) in self.rules.iter().enumerate() {
            let path = format!("rules[{index}]");
            if rule
                .width
                .is_some_and(|width| !matches!(width, 1 | 2 | 4 | 8))
            {
                return Err(VerifyError::invalid(
                    path,
                    "rule width must be 1/2/4/8 or any",
                ));
            }
            if let MatchOffset::Exact(offset) = rule.offset
                && offset >= self.window_size
            {
                return Err(VerifyError::out_of_range(
                    path,
                    "rule offset exceeds window",
                ));
            }
            if rule.actions.is_empty() {
                return Err(VerifyError::invalid(path, "rule has no actions"));
            }
            self.verify_actions(&rule.actions, rule.access, &path, 0)?;
            if rule.access == AccessKind::Read && !Self::always_terminates(&rule.actions) {
                return Err(VerifyError::invalid(
                    path,
                    "read rule does not always return or reject",
                ));
            }
            for (other_index, other) in self.rules[..index].iter().enumerate() {
                if other.access != rule.access {
                    continue;
                }
                let overlap = match (other.offset, rule.offset) {
                    (MatchOffset::Any, _) | (_, MatchOffset::Any) => true,
                    (MatchOffset::Exact(left), MatchOffset::Exact(right)) => {
                        left == right && other.width == rule.width
                    }
                };
                if overlap {
                    return Err(VerifyError::conflict(
                        path,
                        format!("overlaps rules[{other_index}]"),
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Render for DeviceIr {
    fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "; {} dialect v{}; render only",
            self.dialect, self.version
        );
        let _ = writeln!(
            out,
            "device {} window=0x{:x} {{",
            self.name, self.window_size
        );
        for register in &self.registers {
            let _ = writeln!(
                out,
                "  reg {} offset=0x{:x} width={} reset=0x{:x}",
                register.name, register.offset, register.width, register.reset
            );
        }
        for port in &self.ports {
            let _ = writeln!(
                out,
                "  port {} kind={} blob_bytes={}",
                port.name,
                port.kind.name(),
                port.blob.len()
            );
        }
        for rule in &self.rules {
            let offset = match rule.offset {
                MatchOffset::Any => "any".to_string(),
                MatchOffset::Exact(offset) => format!("0x{offset:x}"),
            };
            let width = rule
                .width
                .map_or_else(|| "any".to_string(), |width| width.to_string());
            let _ = writeln!(
                out,
                "  rule {} offset={} width={} {{",
                rule.access.name(),
                offset,
                width
            );
            render_actions(&mut out, self, &rule.actions, 2);
            out.push_str("  }\n");
        }
        out.push_str("}\n");
        out
    }
}

fn render_expr(device: &DeviceIr, expr: &ExprIr) -> String {
    match expr {
        ExprIr::Constant(value) => format!("0x{value:x}"),
        ExprIr::AccessValue => "access.value".to_string(),
        ExprIr::Register(id) => device.registers.get(id.0 as usize).map_or_else(
            || format!("reg[{}]", id.0),
            |register| format!("reg.{}", register.name),
        ),
        ExprIr::Unary { value, .. } => format!("(not {})", render_expr(device, value)),
        ExprIr::Binary { op, left, right } => format!(
            "({} {} {})",
            render_expr(device, left),
            op.name(),
            render_expr(device, right)
        ),
        ExprIr::BlobRead {
            port,
            offset,
            width,
        } => format!(
            "blob[{}].read{}({})",
            port.0,
            width,
            render_expr(device, offset)
        ),
    }
}

fn render_actions(out: &mut String, device: &DeviceIr, actions: &[ActionIr], depth: usize) {
    let indent = "  ".repeat(depth);
    for action in actions {
        match action {
            ActionIr::SetReg { register, value } => {
                let _ = writeln!(
                    out,
                    "{indent}set reg[{}] = {}",
                    register.0,
                    render_expr(device, value)
                );
            }
            ActionIr::EmitTestExit(value) => {
                let _ = writeln!(
                    out,
                    "{indent}emit test_exit({})",
                    render_expr(device, value)
                );
            }
            ActionIr::Accept => {
                let _ = writeln!(out, "{indent}accept");
            }
            ActionIr::Return(value) => {
                let _ = writeln!(out, "{indent}return {}", render_expr(device, value));
            }
            ActionIr::Reject => {
                let _ = writeln!(out, "{indent}reject");
            }
            ActionIr::If {
                condition,
                then_actions,
                otherwise,
            } => {
                let _ = writeln!(out, "{indent}if {} {{", render_expr(device, condition));
                render_actions(out, device, then_actions, depth + 1);
                let _ = writeln!(out, "{indent}}} else {{");
                render_actions(out, device, otherwise, depth + 1);
                let _ = writeln!(out, "{indent}}}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_any() -> RuleIr {
        RuleIr::new(AccessKind::Read, MatchOffset::Any, None)
            .with_actions(vec![ActionIr::Return(ExprIr::constant(0))])
    }

    #[test]
    fn valid_device_verifies_and_renders_deterministically() {
        let mut ir = DeviceIr::new("demo", 0x1000);
        ir.registers.push(RegIr::new("ctrl", 0, 4, 0));
        ir.ports.push(PortIr::blob("cfg", vec![1, 2]));
        ir.rules.push(read_any());
        ir.verify().unwrap();
        assert_eq!(ir.render(), ir.render());
        assert!(ir.render().contains("reg ctrl offset=0x0 width=4"));
    }

    #[test]
    fn envelope_and_identity_failures_are_typed() {
        let mut ir = DeviceIr::new("demo", 0x1000);
        ir.rules.push(read_any());
        ir.dialect = DialectId::new("other");
        assert!(matches!(
            ir.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::UnknownDialect,
                ..
            })
        ));
        ir.dialect = DialectId::new(DeviceIr::DIALECT);
        ir.version = Version::new(2, 0);
        assert!(matches!(
            ir.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::UnsupportedVersion,
                ..
            })
        ));
        ir.version = Version::V1_0;
        ir.name.clear();
        assert!(ir.verify().is_err());
        ir.name = "demo".to_string();
        ir.window_size = 0;
        assert!(ir.verify().is_err());
    }

    #[test]
    fn register_layout_failures_are_rejected() {
        let base = || {
            let mut ir = DeviceIr::new("demo", 0x1000);
            ir.rules.push(read_any());
            ir
        };
        let mut ir = base();
        ir.registers.push(RegIr::new("a", 0, 4, 0));
        ir.registers.push(RegIr::new("a", 8, 4, 0));
        assert!(ir.verify().is_err(), "duplicate name");
        let mut ir = base();
        ir.registers.push(RegIr::new("a", 0, 4, 0));
        ir.registers.push(RegIr::new("b", 2, 4, 0));
        assert!(ir.verify().is_err(), "overlap");
        let mut ir = base();
        ir.registers.push(RegIr::new("a", 0, 4, 0x1_0000_0000));
        assert!(ir.verify().is_err(), "reset wider than register");
        let mut ir = base();
        ir.registers.push(RegIr::new("a", 0xffe, 4, 0));
        assert!(ir.verify().is_err(), "register exceeds window");
        let mut ir = base();
        ir.registers.push(RegIr::new("a", 0, 3, 0));
        assert!(ir.verify().is_err(), "bad width");
    }

    #[test]
    fn rule_and_expression_failures_are_rejected() {
        let base = || {
            let mut ir = DeviceIr::new("demo", 0x1000);
            ir.registers.push(RegIr::new("a", 0, 4, 0));
            ir
        };
        let mut ir = base();
        ir.rules.push(read_any());
        ir.rules.push(read_any());
        assert!(ir.verify().is_err(), "duplicate read rules");
        let mut ir = base();
        ir.rules.push(read_any());
        ir.rules.push(
            RuleIr::new(AccessKind::Read, MatchOffset::Exact(0), Some(4))
                .with_actions(vec![ActionIr::Return(ExprIr::constant(0))]),
        );
        assert!(ir.verify().is_err(), "any overlaps exact");
        let mut ir = base();
        ir.rules.push(
            RuleIr::new(AccessKind::Write, MatchOffset::Exact(0), Some(4))
                .with_actions(vec![ActionIr::Return(ExprIr::constant(0))]),
        );
        assert!(ir.verify().is_err(), "write cannot return");
        let mut ir = base();
        ir.rules.push(
            RuleIr::new(AccessKind::Read, MatchOffset::Any, None)
                .with_actions(vec![ActionIr::Accept]),
        );
        assert!(ir.verify().is_err(), "read without terminal");
        let mut ir = base();
        ir.rules.push(
            RuleIr::new(AccessKind::Read, MatchOffset::Any, None).with_actions(vec![
                ActionIr::If {
                    condition: ExprIr::constant(1),
                    then_actions: vec![ActionIr::Return(ExprIr::constant(0))],
                    otherwise: vec![ActionIr::Accept],
                },
            ]),
        );
        assert!(ir.verify().is_err(), "one branch lacks terminal");
        let mut ir = base();
        ir.rules.push(
            RuleIr::new(AccessKind::Read, MatchOffset::Any, None)
                .with_actions(vec![ActionIr::Return(ExprIr::register(RegId(9)))]),
        );
        assert!(ir.verify().is_err(), "unknown register");
        let mut ir = base();
        ir.rules.push(
            RuleIr::new(AccessKind::Read, MatchOffset::Any, None).with_actions(vec![
                ActionIr::Return(ExprIr::BlobRead {
                    port: PortId(0),
                    offset: Box::new(ExprIr::constant(0)),
                    width: 4,
                }),
            ]),
        );
        assert!(ir.verify().is_err(), "unknown blob port");
        let mut ir = base();
        ir.rules
            .push(RuleIr::new(AccessKind::Read, MatchOffset::Any, None));
        assert!(ir.verify().is_err(), "empty actions");
    }

    #[test]
    fn port_and_irq_binding_failures_are_rejected() {
        let mut ir = DeviceIr::new("demo", 0x1000);
        ir.rules.push(read_any());
        ir.ports.push(PortIr::new("q0", PortKind::Queue));
        ir.ports[0].blob.push(1);
        assert!(ir.verify().is_err(), "non-blob port owns bytes");
        ir.ports[0].blob.clear();
        ir.irq_out.push(IrqOutIr {
            name: "out".to_string(),
            port: PortId(0),
        });
        assert!(ir.verify().is_err(), "IRQ out must target an IRQ port");
        ir.ports[0].kind = PortKind::Irq;
        ir.verify().unwrap();
    }
}
