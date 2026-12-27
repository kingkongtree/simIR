// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Simulator-neutral platform and exploratory device dialects.
//!
//! `DeviceIr` contains offsets and abstract ports, never physical addresses, interrupt-controller
//! types, ISA types or simulator SDK handles. `PlatformIr` owns physical topology and bindings.
//! Every schema is verified and rendered deterministically; rendering is never parsed back.
#![forbid(unsafe_code)]

mod model;

pub use model::device;

pub use device::{
    AccessKind, ActionIr, BinaryOp, DeviceEffect, DeviceIr, ExprIr, IrqOutIr, MatchOffset, PortId,
    PortIr, PortKind, RegId, RegIr, RuleIr, UnaryOp,
};
pub use model::platform::{
    ClockIr, DeviceBinding, DomainKind, IrqWireIr, NodeId, PlatformIr, PlatformNode, PlatformPort,
    ResetIr, WindowIr,
};
pub use model::txn::{DeviceTxn, PassthroughContract, RouteDecision, TxnAccess, TxnOutcome};
