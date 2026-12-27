// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Exploratory IR frontends. Native models remain the production default.

use platform_ir::{AccessKind, ActionIr, BinaryOp, DeviceIr, ExprIr, MatchOffset, RuleIr};

/// The QEMU `sifive_test`/`syscon` finisher expressed without a physical address.
///
/// Reads anywhere in the window return zero. Only a four-byte write at offset zero is
/// accepted; low-16-bit pass/fail statuses emit an effect and all other values are ignored.
pub fn test_exit_ir() -> DeviceIr {
    let value = || ExprIr::AccessValue;
    let status = || ExprIr::and(value(), ExprIr::constant(0xffff));
    let is_status = |status_value| ExprIr::eq(status(), ExprIr::constant(status_value));
    let exit = ActionIr::If {
        condition: ExprIr::binary(BinaryOp::Or, is_status(0x5555), is_status(0x3333)),
        then_actions: vec![ActionIr::EmitTestExit(value())],
        otherwise: vec![ActionIr::Accept],
    };
    DeviceIr {
        rules: vec![
            RuleIr::new(AccessKind::Read, MatchOffset::Any, None)
                .with_actions(vec![ActionIr::Return(ExprIr::constant(0))]),
            RuleIr::new(AccessKind::Write, MatchOffset::Exact(0), Some(4)).with_actions(vec![exit]),
        ],
        ..DeviceIr::new("sifive-test-exit", 0x1000)
    }
}

#[cfg(test)]
mod tests {
    use dialect::{Render, Verify};

    use super::*;

    #[test]
    fn test_exit_schema_is_valid_and_render_is_deterministic() {
        let device = test_exit_ir();
        device.verify().unwrap();
        assert_eq!(device.render(), device.render());
        assert!(device.render().contains("emit test_exit(access.value)"));
        assert!(!device.render().contains("0x100000"));
    }
}
