// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Device-IR evidence-only probe: construction-time lowering vs access-time dispatch,
//! and IR vs native test-exit through the same `Memory` kernel. Not a gate or perf claim.

use std::hint::black_box;
use std::time::Instant;

use devir::lower_device;
use hart::Bus;
use machine::memory::{FrontendPlan, TestExitFrontend};
use machine::{BoardSpec, Memory, VIRT_TEST_EXIT_BASE};

const N: u64 = 100_000;
const TB: u64 = VIRT_TEST_EXIT_BASE;

fn measure(name: &str, mut access: impl FnMut(u64) -> u64) -> String {
    for i in 0..1_000 {
        black_box(access(black_box(i)));
    }
    let start = Instant::now();
    let mut sum = 0u64;
    for i in 0..N {
        sum = sum.wrapping_add(black_box(access(black_box(i))));
    }
    let elapsed = start.elapsed();
    black_box(sum);
    format!(
        "\"{name}\":{{\"iterations\":{N},\"total_ns\":{},\"ns_per_access\":{:.3}}}",
        elapsed.as_nanos(),
        elapsed.as_secs_f64() * 1e9 / N as f64
    )
}

fn main() {
    let board = BoardSpec::virt();
    let mut native = Memory::new(&board).unwrap();
    let mut ir = Memory::with_frontends(
        &board,
        &fabric::BackendPlan::default(),
        &FrontendPlan {
            test_exit: TestExitFrontend::Ir(devices::test_exit_ir()),
        },
    )
    .unwrap();

    // Construction cost: one lowering vs one native construction (cold path, once per board).
    let schema = devices::test_exit_ir();
    let start = Instant::now();
    for _ in 0..1_000 {
        black_box(lower_device(black_box(&schema), TB, 0x1000).unwrap());
    }
    let lower_ns = start.elapsed().as_nanos() / 1_000;
    let start = Instant::now();
    for _ in 0..1_000 {
        black_box(devices::TestExit::new(TB, 0x1000));
    }
    let native_ns = start.elapsed().as_nanos() / 1_000;

    let mut results = Vec::new();
    results.push(measure("native_test_exit_read4", |_| {
        native.read(TB, 4).unwrap()
    }));
    results.push(measure("ir_test_exit_read4", |_| ir.read(TB, 4).unwrap()));
    results.push(measure("native_test_exit_write4", |i| {
        native.write(TB, 4, i).unwrap();
        0
    }));
    results.push(measure("ir_test_exit_write4", |i| {
        ir.write(TB, 4, i).unwrap();
        0
    }));
    let report = format!(
        "{{\"kind\":\"device-ir-lowering\",\"note\":\"evidence only; not a gate or performance claim\",\"construction_ns_per_call\":{{\"lower_device\":{lower_ns},\"native_new\":{native_ns}}},\"results\":{{{}}}}}\n",
        results.join(",")
    );
    print!("{report}");
    if let Some(path) = std::env::args_os().nth(1) {
        std::fs::write(path, report).unwrap();
    }
}
