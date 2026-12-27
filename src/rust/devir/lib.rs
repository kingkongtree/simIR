// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Construction-time lowering for the exploratory `DeviceIr` dialect.
//!
//! Verification, names and schema traversal end in [`lower_device`]. Execution sees only numeric
//! register/port indices, pre-sorted rules and compact expression/action enums. No string lookup,
//! `DeviceIr` traversal or allocation is performed by an MMIO access.
#![forbid(unsafe_code)]

use std::fmt;

use dialect::{Verify, VerifyError};
use fabric::{Device, DeviceEffect, FabricError};
use platform_ir::{
    AccessKind, ActionIr, BinaryOp, DeviceIr, ExprIr, MatchOffset, PortKind, UnaryOp,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LowerError {
    Verify(VerifyError),
    WindowSize { schema: u64, binding: u64 },
    UnsupportedPort { index: usize, kind: PortKind },
    UnsupportedIrqOutputs,
}

impl fmt::Display for LowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Verify(error) => error.fmt(f),
            Self::WindowSize { schema, binding } => write!(
                f,
                "device IR window 0x{schema:x} does not match binding 0x{binding:x}"
            ),
            Self::UnsupportedPort { index, kind } => {
                write!(
                    f,
                    "device IR port {index} has unlowered {} kind",
                    kind.name()
                )
            }
            Self::UnsupportedIrqOutputs => {
                f.write_str("device IR IRQ outputs require a native or external adapter")
            }
        }
    }
}

impl std::error::Error for LowerError {}

impl From<VerifyError> for LowerError {
    fn from(value: VerifyError) -> Self {
        Self::Verify(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Register {
    value: u64,
    mask: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LoweredExpr {
    Constant(u64),
    AccessValue,
    Register(usize),
    Unary(UnaryOp, Box<Self>),
    Binary(BinaryOp, Box<Self>, Box<Self>),
    BlobRead {
        port: usize,
        offset: Box<Self>,
        width: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LoweredAction {
    SetReg {
        register: usize,
        value: LoweredExpr,
    },
    EmitTestExit(LoweredExpr),
    Accept,
    Return(LoweredExpr),
    Reject,
    If {
        condition: LoweredExpr,
        then_actions: Box<[Self]>,
        otherwise: Box<[Self]>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoweredRule {
    offset: u64,
    width: Option<u32>,
    actions: Box<[LoweredAction]>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct RuleSet {
    exact: Box<[LoweredRule]>,
    any: Option<Box<[LoweredAction]>>,
}

impl RuleSet {
    fn lower(ir: &DeviceIr, access: AccessKind) -> Self {
        let mut exact = Vec::new();
        let mut any = None;
        for rule in ir.rules.iter().filter(|rule| rule.access == access) {
            let actions = lower_actions(&rule.actions);
            match rule.offset {
                MatchOffset::Any => any = Some(actions),
                MatchOffset::Exact(offset) => exact.push(LoweredRule {
                    offset,
                    width: rule.width,
                    actions,
                }),
            }
        }
        exact.sort_by_key(|rule| (rule.offset, rule.width.unwrap_or(0)));
        Self {
            exact: exact.into_boxed_slice(),
            any,
        }
    }

    fn actions(&self, offset: u64, width: u32) -> Option<&[LoweredAction]> {
        let start = self.exact.partition_point(|rule| rule.offset < offset);
        let end = self.exact.partition_point(|rule| rule.offset <= offset);
        self.exact[start..end]
            .iter()
            .find(|rule| rule.width.is_none_or(|expected| expected == width))
            .map(|rule| &*rule.actions)
            .or(self.any.as_deref())
    }
}

/// A verified, bound device. Abstract schema names and physical topology are absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweredDevice {
    base: u64,
    size: u64,
    registers: Box<[Register]>,
    blobs: Box<[Box<[u8]>]>,
    rules: [RuleSet; 2],
    effect: Option<DeviceEffect>,
}

/// Verify, bind and lower once. The schema is not retained by the returned device.
pub fn lower_device(ir: &DeviceIr, base: u64, size: u64) -> Result<LoweredDevice, LowerError> {
    ir.verify()?;
    if ir.window_size != size {
        return Err(LowerError::WindowSize {
            schema: ir.window_size,
            binding: size,
        });
    }
    if !ir.irq_out.is_empty() {
        return Err(LowerError::UnsupportedIrqOutputs);
    }
    let mut blobs = Vec::with_capacity(ir.ports.len());
    for (index, port) in ir.ports.iter().enumerate() {
        if port.kind != PortKind::Blob {
            return Err(LowerError::UnsupportedPort {
                index,
                kind: port.kind,
            });
        }
        blobs.push(port.blob.clone().into_boxed_slice());
    }
    let registers = ir
        .registers
        .iter()
        .map(|register| Register {
            value: register.reset,
            mask: register.mask(),
        })
        .collect::<Vec<_>>()
        .into_boxed_slice();
    Ok(LoweredDevice {
        base,
        size,
        registers,
        blobs: blobs.into_boxed_slice(),
        rules: [
            RuleSet::lower(ir, AccessKind::Read),
            RuleSet::lower(ir, AccessKind::Write),
        ],
        effect: None,
    })
}

impl LoweredDevice {
    pub fn rule_count(&self) -> usize {
        self.rules
            .iter()
            .map(|rules| rules.exact.len() + usize::from(rules.any.is_some()))
            .sum()
    }

    pub fn effect(&self) -> Option<DeviceEffect> {
        self.effect
    }

    pub fn clear_effect(&mut self) {
        self.effect = None;
    }

    fn bad(&self, offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: self.base.saturating_add(offset),
            width,
            write,
        }
    }

    fn check_range(&self, offset: u64, width: u32, write: bool) -> Result<(), FabricError> {
        if !matches!(width, 1 | 2 | 4 | 8)
            || offset
                .checked_add(u64::from(width))
                .is_none_or(|end| end > self.size)
        {
            return Err(self.bad(offset, width, write));
        }
        Ok(())
    }
}

fn lower_expr(expr: &ExprIr) -> LoweredExpr {
    match expr {
        ExprIr::Constant(value) => LoweredExpr::Constant(*value),
        ExprIr::AccessValue => LoweredExpr::AccessValue,
        ExprIr::Register(id) => LoweredExpr::Register(id.0 as usize),
        ExprIr::Unary { op, value } => LoweredExpr::Unary(*op, Box::new(lower_expr(value))),
        ExprIr::Binary { op, left, right } => {
            LoweredExpr::Binary(*op, Box::new(lower_expr(left)), Box::new(lower_expr(right)))
        }
        ExprIr::BlobRead {
            port,
            offset,
            width,
        } => LoweredExpr::BlobRead {
            port: port.0 as usize,
            offset: Box::new(lower_expr(offset)),
            width: *width,
        },
    }
}

fn lower_actions(actions: &[ActionIr]) -> Box<[LoweredAction]> {
    actions
        .iter()
        .map(|action| match action {
            ActionIr::SetReg { register, value } => LoweredAction::SetReg {
                register: register.0 as usize,
                value: lower_expr(value),
            },
            ActionIr::EmitTestExit(value) => LoweredAction::EmitTestExit(lower_expr(value)),
            ActionIr::Accept => LoweredAction::Accept,
            ActionIr::Return(value) => LoweredAction::Return(lower_expr(value)),
            ActionIr::Reject => LoweredAction::Reject,
            ActionIr::If {
                condition,
                then_actions,
                otherwise,
            } => LoweredAction::If {
                condition: lower_expr(condition),
                then_actions: lower_actions(then_actions),
                otherwise: lower_actions(otherwise),
            },
        })
        .collect::<Vec<_>>()
        .into_boxed_slice()
}

fn eval(
    expr: &LoweredExpr,
    access_value: u64,
    registers: &[Register],
    blobs: &[Box<[u8]>],
) -> Option<u64> {
    match expr {
        LoweredExpr::Constant(value) => Some(*value),
        LoweredExpr::AccessValue => Some(access_value),
        LoweredExpr::Register(index) => registers.get(*index).map(|register| register.value),
        LoweredExpr::Unary(UnaryOp::Not, value) => {
            Some(!eval(value, access_value, registers, blobs)?)
        }
        LoweredExpr::Binary(op, left, right) => {
            let left = eval(left, access_value, registers, blobs)?;
            let right = eval(right, access_value, registers, blobs)?;
            Some(match op {
                BinaryOp::And => left & right,
                BinaryOp::Or => left | right,
                BinaryOp::Xor => left ^ right,
                BinaryOp::Add => left.wrapping_add(right),
                BinaryOp::Sub => left.wrapping_sub(right),
                BinaryOp::ShiftLeft if right < 64 => left << right,
                BinaryOp::ShiftRight if right < 64 => left >> right,
                BinaryOp::ShiftLeft | BinaryOp::ShiftRight => 0,
                BinaryOp::Eq => u64::from(left == right),
                BinaryOp::NotEq => u64::from(left != right),
                BinaryOp::Less => u64::from(left < right),
                BinaryOp::LessEq => u64::from(left <= right),
                BinaryOp::Greater => u64::from(left > right),
                BinaryOp::GreaterEq => u64::from(left >= right),
            })
        }
        LoweredExpr::BlobRead {
            port,
            offset,
            width,
        } => {
            let offset = usize::try_from(eval(offset, access_value, registers, blobs)?).ok()?;
            let end = offset.checked_add(*width as usize)?;
            let bytes = blobs.get(*port)?.get(offset..end)?;
            Some(bytes.iter().enumerate().fold(0, |value, (index, byte)| {
                value | (u64::from(*byte) << (8 * index))
            }))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Continue,
    Return(u64),
    Reject,
}

fn execute(
    actions: &[LoweredAction],
    access_value: u64,
    registers: &mut [Register],
    blobs: &[Box<[u8]>],
    effect: &mut Option<DeviceEffect>,
) -> Control {
    for action in actions {
        let control = match action {
            LoweredAction::SetReg { register, value } => {
                let Some(value) = eval(value, access_value, registers, blobs) else {
                    return Control::Reject;
                };
                let Some(register) = registers.get_mut(*register) else {
                    return Control::Reject;
                };
                register.value = value & register.mask;
                Control::Continue
            }
            LoweredAction::EmitTestExit(value) => {
                let Some(value) = eval(value, access_value, registers, blobs) else {
                    return Control::Reject;
                };
                *effect = Some(DeviceEffect::TestExit(value as u32));
                Control::Continue
            }
            LoweredAction::Accept => Control::Continue,
            LoweredAction::Return(value) => match eval(value, access_value, registers, blobs) {
                Some(value) => Control::Return(value),
                None => Control::Reject,
            },
            LoweredAction::Reject => Control::Reject,
            LoweredAction::If {
                condition,
                then_actions,
                otherwise,
            } => match eval(condition, access_value, registers, blobs) {
                Some(0) => execute(otherwise, access_value, registers, blobs, effect),
                Some(_) => execute(then_actions, access_value, registers, blobs, effect),
                None => Control::Reject,
            },
        };
        if control != Control::Continue {
            return control;
        }
    }
    Control::Continue
}

impl Device for LoweredDevice {
    fn base(&self) -> u64 {
        self.base
    }

    fn size(&self) -> u64 {
        self.size
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.check_range(offset, width, false)?;
        let Self {
            registers,
            blobs,
            rules,
            effect,
            ..
        } = self;
        let Some(actions) = rules[AccessKind::Read.index()].actions(offset, width) else {
            return Err(self.bad(offset, width, false));
        };
        match execute(actions, 0, registers, blobs, effect) {
            Control::Return(value) => Ok(value),
            Control::Continue | Control::Reject => Err(self.bad(offset, width, false)),
        }
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        self.check_range(offset, width, true)?;
        let Self {
            registers,
            blobs,
            rules,
            effect,
            ..
        } = self;
        let Some(actions) = rules[AccessKind::Write.index()].actions(offset, width) else {
            return Err(self.bad(offset, width, true));
        };
        match execute(actions, value, registers, blobs, effect) {
            Control::Continue => Ok(()),
            Control::Return(_) | Control::Reject => Err(self.bad(offset, width, true)),
        }
    }

    fn take_effect(&mut self) -> Option<DeviceEffect> {
        self.effect.take()
    }
}

#[cfg(test)]
mod tests {
    use platform_ir::{PortIr, RegId, RegIr, RuleIr};

    use super::*;

    fn stateful_device() -> DeviceIr {
        let mut ir = DeviceIr::new("stateful", 0x1000);
        ir.registers.push(RegIr::new("value", 0, 4, 1));
        ir.ports
            .push(PortIr::blob("config", vec![0x78, 0x56, 0x34]));
        ir.rules = vec![
            RuleIr::new(AccessKind::Read, MatchOffset::Exact(0), Some(4))
                .with_actions(vec![ActionIr::Return(ExprIr::register(RegId(0)))]),
            RuleIr::new(AccessKind::Write, MatchOffset::Exact(0), Some(4)).with_actions(vec![
                ActionIr::SetReg {
                    register: RegId(0),
                    value: ExprIr::AccessValue,
                },
            ]),
            RuleIr::new(AccessKind::Read, MatchOffset::Exact(4), Some(2)).with_actions(vec![
                ActionIr::Return(ExprIr::BlobRead {
                    port: platform_ir::PortId(0),
                    offset: Box::new(ExprIr::constant(0)),
                    width: 2,
                }),
            ]),
            RuleIr::new(AccessKind::Write, MatchOffset::Exact(8), Some(4)).with_actions(vec![
                ActionIr::If {
                    condition: ExprIr::eq(ExprIr::AccessValue, ExprIr::constant(0x5555)),
                    then_actions: vec![ActionIr::EmitTestExit(ExprIr::AccessValue)],
                    otherwise: vec![ActionIr::Accept],
                },
            ]),
        ];
        ir
    }

    #[test]
    fn lowering_preserves_state_blob_and_effect_semantics() {
        let ir = stateful_device();
        let mut device = lower_device(&ir, 0x1000, 0x1000).unwrap();
        assert_eq!(device.rule_count(), 4);
        assert_eq!(device.read(0, 4), Ok(1));
        device.write(0, 4, 0x1_0000_00aa).unwrap();
        assert_eq!(device.read(0, 4), Ok(0xaa));
        assert_eq!(device.read(4, 2), Ok(0x5678));
        device.write(8, 4, 0x7777).unwrap();
        assert_eq!(device.effect(), None);
        device.write(8, 4, 0x5555).unwrap();
        assert_eq!(device.effect(), Some(DeviceEffect::TestExit(0x5555)));
        assert_eq!(device.take_effect(), Some(DeviceEffect::TestExit(0x5555)));
        assert_eq!(device.take_effect(), None);
        assert!(device.read(0, 2).is_err());
        assert!(device.write(4, 4, 1).is_err());
    }

    #[test]
    fn verification_and_binding_fail_closed() {
        let mut ir = stateful_device();
        ir.registers.push(RegIr::new("overlap", 2, 4, 0));
        assert!(matches!(
            lower_device(&ir, 0, 0x1000),
            Err(LowerError::Verify(_))
        ));
        assert!(matches!(
            lower_device(&stateful_device(), 0, 0x2000),
            Err(LowerError::WindowSize { .. })
        ));
        let mut unsupported = DeviceIr::new("queue", 0x1000);
        unsupported.ports.push(PortIr::new("q0", PortKind::Queue));
        assert!(matches!(
            lower_device(&unsupported, 0, 0x1000),
            Err(LowerError::UnsupportedPort { .. })
        ));
    }

    #[test]
    fn out_of_bounds_blob_read_is_an_access_error_not_a_panic() {
        let mut ir = DeviceIr::new("blob", 0x1000);
        ir.ports.push(PortIr::blob("bytes", vec![1]));
        ir.rules.push(
            RuleIr::new(AccessKind::Read, MatchOffset::Any, None).with_actions(vec![
                ActionIr::Return(ExprIr::BlobRead {
                    port: platform_ir::PortId(0),
                    offset: Box::new(ExprIr::constant(1)),
                    width: 1,
                }),
            ]),
        );
        let mut device = lower_device(&ir, 0, 0x1000).unwrap();
        assert!(device.read(0, 1).is_err());
    }
}
