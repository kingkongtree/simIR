// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Byte-pinned qtest-style trace for the canonical device fabric.
//!
//! This intentionally drives `Memory` directly rather than booting a guest. Keep the trace
//! unchanged while replacing the routing implementation; any semantic change requires a
//! separately reviewed oracle update.

use std::fmt::Write as _;

use hart::Bus;
use machine::board::{
    VIRT_ACLINT_BASE, VIRT_PLIC_BASE, VIRT_RAM_BASE, VIRT_RTC_BASE, VIRT_TEST_EXIT_BASE,
    VIRT_UART_BASE,
};
use machine::{BoardSpec, Memory};

fn snapshot(memory: &Memory) -> String {
    let irq = memory.irq_lines(0);
    format!(
        " irq={}{}{}{} exit={:?}",
        u8::from(irq.msip),
        u8::from(irq.mtip),
        u8::from(irq.meip),
        u8::from(irq.seip),
        memory.test_exit()
    )
}

fn canonical_trace() -> Vec<u8> {
    let mut m = Memory::new(&BoardSpec::virt().with_harts(2)).unwrap();
    m.set_clock_ticks(1);
    let mut out = String::new();
    macro_rules! read {
        ($addr:expr, $width:expr) => {{
            let addr = $addr;
            let result = m.read(addr, $width);
            writeln!(out, "R {addr:#x}/{} {result:?}{}", $width, snapshot(&m)).unwrap();
        }};
    }
    macro_rules! write {
        ($addr:expr, $width:expr, $value:expr) => {{
            let addr = $addr;
            let value: u64 = $value;
            let result = m.write(addr, $width, value);
            writeln!(
                out,
                "W {addr:#x}/{}={value:#x} {result:?}{}",
                $width,
                snapshot(&m)
            )
            .unwrap();
        }};
    }
    macro_rules! fetch {
        ($addr:expr) => {{
            let addr = $addr;
            writeln!(out, "F {addr:#x} {:?}{}", m.fetch_half(addr), snapshot(&m)).unwrap();
        }};
    }
    macro_rules! tick {
        () => {{
            m.tick();
            writeln!(out, "T{}", snapshot(&m)).unwrap();
        }};
    }

    read!(VIRT_TEST_EXIT_BASE, 4);
    read!(VIRT_TEST_EXIT_BASE + 0xffc, 4);
    read!(VIRT_TEST_EXIT_BASE + 0xffe, 4);
    write!(VIRT_TEST_EXIT_BASE, 4, 0x7777);
    write!(VIRT_TEST_EXIT_BASE, 4, 0x1234);
    write!(VIRT_TEST_EXIT_BASE + 4, 4, 0x5555);
    fetch!(VIRT_TEST_EXIT_BASE);

    write!(VIRT_ACLINT_BASE + 0x4000, 8, u64::MAX);
    write!(VIRT_ACLINT_BASE + 0x4008, 8, u64::MAX);
    write!(VIRT_ACLINT_BASE, 4, 1);
    write!(VIRT_ACLINT_BASE + 4, 4, 1);
    read!(VIRT_ACLINT_BASE + 4, 4);
    m.set_reservation(0, VIRT_ACLINT_BASE, 4);
    write!(VIRT_ACLINT_BASE, 8, 0);
    writeln!(out, "LR0={}", m.reservation_valid(0)).unwrap();
    write!(VIRT_ACLINT_BASE, 4, 0);
    writeln!(out, "LR0={}", m.reservation_valid(0)).unwrap();
    write!(VIRT_ACLINT_BASE + 0x4000, 8, 3);
    read!(VIRT_ACLINT_BASE + 0xbff8, 8);
    tick!();
    tick!();
    read!(VIRT_ACLINT_BASE + 0xbff8, 8);
    tick!();

    write!(VIRT_PLIC_BASE + 4 * 10, 4, 1);
    write!(VIRT_PLIC_BASE + 4 * 11, 4, 1);
    write!(VIRT_PLIC_BASE + 0x2080, 4, (1 << 10) | (1 << 11));
    write!(VIRT_PLIC_BASE + 0x200000, 4, 0);
    write!(VIRT_UART_BASE + 1, 1, 2);
    read!(VIRT_UART_BASE + 2, 1);
    read!(VIRT_PLIC_BASE + 0x201004, 4);
    write!(VIRT_PLIC_BASE + 0x201004, 4, 10);
    write!(VIRT_UART_BASE, 1, u64::from(b'X'));
    write!(VIRT_UART_BASE + 1, 1, 0);
    writeln!(out, "UART={:?}", m.uart_output()).unwrap();

    write!(VIRT_RTC_BASE + 0x08, 4, 1_000);
    write!(VIRT_RTC_BASE + 0x0c, 4, 0);
    write!(VIRT_RTC_BASE + 0x10, 4, 1);
    read!(VIRT_RTC_BASE, 4);
    read!(VIRT_RTC_BASE + 4, 4);
    for _ in 0..10 {
        tick!();
    }
    read!(VIRT_PLIC_BASE + 0x201004, 4);
    write!(VIRT_RTC_BASE + 0x1c, 4, 1);
    write!(VIRT_PLIC_BASE + 0x201004, 4, 11);
    read!(VIRT_RTC_BASE + 0x18, 1);
    read!(VIRT_RTC_BASE + 0x24, 4);

    write!(VIRT_RAM_BASE, 8, 0x0123_4567_89ab_cdef);
    read!(VIRT_RAM_BASE, 8);
    fetch!(VIRT_RAM_BASE);
    read!(VIRT_RAM_BASE - 2, 4);
    write!(VIRT_TEST_EXIT_BASE, 4, 0x0001_3333);
    read!(VIRT_TEST_EXIT_BASE, 4);
    out.into_bytes()
}

#[test]
fn canonical_device_trace_is_byte_pinned() {
    let actual = canonical_trace();
    let expected = br#"R 0x100000/4 Ok(0) irq=0100 exit=None
R 0x100ffc/4 Ok(0) irq=0100 exit=None
R 0x100ffe/4 Err(BadAccess { addr: 1052670, width: 4, write: false }) irq=0100 exit=None
W 0x100000/4=0x7777 Ok(()) irq=0100 exit=None
W 0x100000/4=0x1234 Ok(()) irq=0100 exit=None
W 0x100004/4=0x5555 Err(BadAccess { addr: 1048580, width: 4, write: true }) irq=0100 exit=None
F 0x100000 Err(BadAccess { addr: 1048576, width: 2, write: false }) irq=0100 exit=None
W 0x2004000/8=0xffffffffffffffff Ok(()) irq=0000 exit=None
W 0x2004008/8=0xffffffffffffffff Ok(()) irq=0000 exit=None
W 0x2000000/4=0x1 Ok(()) irq=1000 exit=None
W 0x2000004/4=0x1 Ok(()) irq=1000 exit=None
R 0x2000004/4 Ok(1) irq=1000 exit=None
W 0x2000000/8=0x0 Err(BadAccess { addr: 33554432, width: 8, write: true }) irq=1000 exit=None
LR0=true
W 0x2000000/4=0x0 Ok(()) irq=0000 exit=None
LR0=false
W 0x2004000/8=0x3 Ok(()) irq=0000 exit=None
R 0x200bff8/8 Ok(0) irq=0000 exit=None
T irq=0000 exit=None
T irq=0000 exit=None
R 0x200bff8/8 Ok(2) irq=0000 exit=None
T irq=0100 exit=None
W 0xc000028/4=0x1 Ok(()) irq=0100 exit=None
W 0xc00002c/4=0x1 Ok(()) irq=0100 exit=None
W 0xc002080/4=0xc00 Ok(()) irq=0100 exit=None
W 0xc200000/4=0x0 Ok(()) irq=0100 exit=None
W 0x10000001/1=0x2 Ok(()) irq=0101 exit=None
R 0x10000002/1 Ok(2) irq=0101 exit=None
R 0xc201004/4 Ok(10) irq=0100 exit=None
W 0xc201004/4=0xa Ok(()) irq=0101 exit=None
W 0x10000000/1=0x58 Ok(()) irq=0101 exit=None
W 0x10000001/1=0x0 Ok(()) irq=0100 exit=None
UART=[88]
W 0x101008/4=0x3e8 Ok(()) irq=0100 exit=None
W 0x10100c/4=0x0 Ok(()) irq=0100 exit=None
W 0x101010/4=0x1 Ok(()) irq=0100 exit=None
R 0x101000/4 Ok(300) irq=0100 exit=None
R 0x101004/4 Ok(0) irq=0100 exit=None
T irq=0100 exit=None
T irq=0100 exit=None
T irq=0100 exit=None
T irq=0100 exit=None
T irq=0100 exit=None
T irq=0100 exit=None
T irq=0101 exit=None
T irq=0101 exit=None
T irq=0101 exit=None
T irq=0101 exit=None
R 0xc201004/4 Ok(11) irq=0100 exit=None
W 0x10101c/4=0x1 Ok(()) irq=0100 exit=None
W 0xc201004/4=0xb Ok(()) irq=0100 exit=None
R 0x101018/1 Err(BadAccess { addr: 1052696, width: 1, write: false }) irq=0100 exit=None
R 0x101024/4 Err(BadAccess { addr: 1052708, width: 4, write: false }) irq=0100 exit=None
W 0x80000000/8=0x123456789abcdef Ok(()) irq=0100 exit=None
R 0x80000000/8 Ok(81985529216486895) irq=0100 exit=None
F 0x80000000 Ok(52719) irq=0100 exit=None
R 0x7ffffffe/4 Err(Unmapped(2147483646)) irq=0100 exit=None
W 0x100000/4=0x13333 Ok(()) irq=0100 exit=Some(78643)
R 0x100000/4 Ok(0) irq=0100 exit=Some(78643)
"#;
    assert_eq!(actual, expected, "canonical device trace changed");
}
