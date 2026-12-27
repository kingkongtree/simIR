// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! IR/native equivalence for the exploratory test-exit frontend (D2).
//!
//! Drives `Memory` directly with identical access sequences against the native production
//! frontend and the explicitly selected lowered `DeviceIr` frontend. Results, effects, IRQ
//! snapshots, fetch rejection, attributes and reservation invalidation must agree exactly.
//! The default construction path stays native; IR is opt-in through `FrontendPlan` only.

use hart::Bus;
use machine::board::{BoardError, VIRT_TEST_EXIT_BASE};
use machine::memory::{FrontendPlan, TestExitFrontend};
use machine::{BoardSpec, Memory};

const TB: u64 = VIRT_TEST_EXIT_BASE;

fn pair() -> (Memory, Memory) {
    let board = BoardSpec::virt().with_harts(2);
    let native = Memory::new(&board).unwrap();
    let ir = Memory::with_frontends(
        &board,
        &fabric::BackendPlan::default(),
        &FrontendPlan {
            test_exit: TestExitFrontend::Ir(devices::test_exit_ir()),
        },
    )
    .unwrap();
    (native, ir)
}

fn snapshot(memory: &Memory) -> String {
    let irq = memory.irq_lines(0);
    format!(
        "irq={}{}{}{} exit={:?}",
        u8::from(irq.msip),
        u8::from(irq.mtip),
        u8::from(irq.meip),
        u8::from(irq.seip),
        memory.test_exit()
    )
}

#[test]
fn ir_and_native_test_exit_reads_agree_across_the_window() {
    let (mut native, mut ir) = pair();
    for offset in [0u64, 1, 2, 4, 8, 0x100, 0xffc, 0xffe, 0xfff, 0x1000] {
        for width in [1u32, 2, 4, 8, 3, 0] {
            let addr = TB + offset;
            assert_eq!(
                native.read(addr, width),
                ir.read(addr, width),
                "read {addr:#x}/{width}"
            );
            assert_eq!(
                snapshot(&native),
                snapshot(&ir),
                "after read {addr:#x}/{width}"
            );
        }
    }
}

#[test]
fn ir_and_native_test_exit_writes_agree_including_ignored_statuses() {
    let (mut native, mut ir) = pair();
    for offset in [0u64, 1, 4, 0xffc] {
        for width in [1u32, 2, 4, 8] {
            for value in [
                0x5555u64,
                0x3333,
                0x7777,
                0x1234,
                0x1_3333,
                0xdead_5555,
                0,
                u64::MAX,
            ] {
                let addr = TB + offset;
                assert_eq!(
                    native.write(addr, width, value),
                    ir.write(addr, width, value),
                    "write {addr:#x}/{width}={value:#x}"
                );
                assert_eq!(
                    native.test_exit(),
                    ir.test_exit(),
                    "effect after {addr:#x}/{width}={value:#x}"
                );
                assert_eq!(snapshot(&native), snapshot(&ir));
                native.clear_test_exit();
                ir.clear_test_exit();
            }
        }
    }
}

#[test]
fn ir_frontend_preserves_fetch_attributes_and_reservation_semantics() {
    let (mut native, mut ir) = pair();
    for addr in [TB, TB + 2, TB + 0xffe] {
        assert_eq!(native.fetch_half(addr), ir.fetch_half(addr));
        assert_eq!(native.memory_attrs(addr), ir.memory_attrs(addr));
    }
    // A failed device write keeps the reservation; a successful one clears it.
    native.set_reservation(0, TB, 4);
    ir.set_reservation(0, TB, 4);
    assert!(native.write(TB + 4, 4, 0x5555).is_err());
    assert!(ir.write(TB + 4, 4, 0x5555).is_err());
    assert!(native.reservation_valid(0) && ir.reservation_valid(0));
    native.write(TB, 4, 0x5555).unwrap();
    ir.write(TB, 4, 0x5555).unwrap();
    assert!(!native.reservation_valid(0) && !ir.reservation_valid(0));
    assert_eq!(native.test_exit(), ir.test_exit());
}

#[test]
fn invalid_ir_plans_fail_closed_at_construction() {
    let board = BoardSpec::virt();
    let backends = fabric::BackendPlan::default();
    let mut wrong_window = devices::test_exit_ir();
    wrong_window.window_size = 0x2000;
    let plan = FrontendPlan {
        test_exit: TestExitFrontend::Ir(wrong_window),
    };
    assert!(matches!(
        Memory::with_frontends(&board, &backends, &plan),
        Err(BoardError::DeviceIr(devir::LowerError::WindowSize { .. }))
    ));
    let mut unnamed = devices::test_exit_ir();
    unnamed.name.clear();
    let plan = FrontendPlan {
        test_exit: TestExitFrontend::Ir(unnamed),
    };
    assert!(matches!(
        Memory::with_frontends(&board, &backends, &plan),
        Err(BoardError::DeviceIr(devir::LowerError::Verify(_)))
    ));
}
