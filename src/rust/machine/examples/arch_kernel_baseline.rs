// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Evidence-only baseline for the existing RAM/MMIO dispatch paths.
//! This is not a performance gate and makes no host-acceleration claim.

use std::hint::black_box;
use std::time::Instant;

use devices::goldfish_rtc;
use devices::virt::RTC_BASE;
use hart::Bus;
use machine::{BoardSpec, Memory, VIRT_RAM_BASE};

const N: u64 = 100_000;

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
    let mut memory = Memory::new(&BoardSpec::virt()).unwrap();
    memory
        .write(VIRT_RAM_BASE + 0x1000, 8, 0x1122_3344_5566_7788)
        .unwrap();
    let mut results = Vec::new();
    results.push(measure("ram_read8", |_| {
        memory.read(VIRT_RAM_BASE + 0x1000, 8).unwrap()
    }));
    results.push(measure("ram_write8", |i| {
        memory.write(VIRT_RAM_BASE + 0x1000, 8, i).unwrap();
        0
    }));
    results.push(measure("ram_fetch_half", |_| {
        u64::from(memory.fetch_half(VIRT_RAM_BASE + 0x1000).unwrap())
    }));
    results.push(measure("rtc_time_low_read", |_| {
        memory.read(RTC_BASE + goldfish_rtc::TIME_LOW, 4).unwrap()
    }));
    results.push(measure("rtc_irq_enabled_write", |i| {
        memory
            .write(RTC_BASE + goldfish_rtc::IRQ_ENABLED, 4, i & 1)
            .unwrap();
        0
    }));
    let report = format!(
        "{{\"kind\":\"arch-kernel-baseline\",\"note\":\"evidence only; not a gate or performance claim\",\"results\":{{{}}}}}\n",
        results.join(",")
    );
    print!("{report}");
    if let Some(path) = std::env::args_os().nth(1) {
        std::fs::write(path, report).unwrap();
    }
}
