// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! QEMU `virt` (riscv-virtio) device map for the QEMU-virt board presets.
//!
//! Values match the frozen QEMU 11.1.3 oracle DTB at
//! `evidence/log/virt-dtb/virt.dts` and the 1 GiB `virt-1g` boot layout
//! (`machine::board::BoardSpec::virt_1g`). The fw_cfg and virtio-mmio windows were
//! probed against QEMU 11.1.3 for the `virt-full` preset; PCIe and flash stay unmodeled.

/// ACLINT base (`clint@2000000`): MSWI at `+0x0000`, MTIMER at `+0x4000`.
pub const ACLINT_BASE: u64 = 0x0200_0000;
/// ACLINT window size (`reg` size in the oracle DTB).
pub const ACLINT_SIZE: u64 = 0x1_0000;
/// `timebase-frequency` from the oracle DTB: 10 MHz.
pub const TIMEBASE_HZ: u64 = 10_000_000;
/// Nanoseconds per 10 MHz timebase tick (1 tick = 100 ns).
pub const NS_PER_TICK: u64 = 1_000_000_000 / TIMEBASE_HZ;

/// PLIC base (`interrupt-controller@c000000`).
pub const PLIC_BASE: u64 = 0x0c00_0000;
/// PLIC aperture size as exposed in the oracle DTB (`0x600000`); only contexts 0 and 1 are
/// modeled, so only the first `0x202000` bytes contain implemented registers.
pub const PLIC_SIZE: u64 = 0x60_0000;
/// PLIC `riscv,ndev`: 95 interrupt sources, numbered 1..=95.
pub const PLIC_NDEV: u32 = 95;

/// M-level IMSIC base (`interrupt-controller@24000000`, one 4 KiB page per hart).
pub const IMSIC_M_BASE: u64 = 0x2400_0000;
/// S-level IMSIC base (`interrupt-controller@28000000`, one 4 KiB page per hart).
pub const IMSIC_S_BASE: u64 = 0x2800_0000;
/// Per-hart IMSIC MMIO page size (`IMSIC_HART_SIZE(0)` with no guest pages).
pub const IMSIC_HART_SIZE: u64 = 0x1000;
/// IMSIC `riscv,num-ids`: 255, so 256 interrupt identities (`num_irqs = num_ids + 1`).
pub const IMSIC_NUM_IDS: u32 = 0xff;
/// IMSIC interrupt identities (`1..=255`, slot 0 reserved).
pub const IMSIC_NUM_IRQS: u32 = IMSIC_NUM_IDS + 1;

/// M-level APLIC base (`interrupt-controller@c000000`).
pub const APLIC_M_BASE: u64 = 0x0c00_0000;
/// S-level APLIC base (`interrupt-controller@d000000`).
pub const APLIC_S_BASE: u64 = 0x0d00_0000;
/// APLIC aperture (`APLIC_SIZE(VIRT_CPUS_MAX) = 0x4000 + align32(8 * 32)`).
pub const APLIC_SIZE: u64 = 0x8000;
/// APLIC `riscv,num-sources`: 96 sources, numbered 1..=96 (`num_irqs = 97`).
pub const APLIC_NUM_SOURCES: u32 = 96;
/// APLIC interrupt slots (`num_irqs = num_sources + 1`).
pub const APLIC_NUM_IRQS: u32 = APLIC_NUM_SOURCES + 1;
/// APLIC priority bits advertised by QEMU `virt` (3 bits, mask 0x7).
pub const APLIC_PRIO_BITS: u32 = 3;

/// UART8250 base (`serial@10000000`).
pub const UART_BASE: u64 = 0x1000_0000;
/// UART8250 window size (`reg` size `0x100`).
pub const UART_SIZE: u64 = 0x100;
/// PLIC source for the UART8250 interrupt (`interrupts = <10>`).
pub const UART_IRQ: u32 = 10;

/// Goldfish RTC base (`rtc@101000`).
pub const RTC_BASE: u64 = 0x0010_1000;
/// Goldfish RTC window size (`reg` size `0x1000`).
pub const RTC_SIZE: u64 = 0x1000;
/// PLIC source for the Goldfish RTC alarm (`interrupts = <11>`).
pub const RTC_IRQ: u32 = 11;

/// fw_cfg MMIO base (`fw-cfg@10100000`, root node in the QEMU virt DTB).
pub const FW_CFG_BASE: u64 = 0x1010_0000;
/// fw_cfg window size (`reg` size `0x18`: data/selector/DMA address).
pub const FW_CFG_SIZE: u64 = 0x18;

/// First virtio-mmio slot base (`virtio_mmio@10001000`).
pub const VIRTIO_MMIO_BASE: u64 = 0x1000_1000;
/// Stride between consecutive virtio-mmio slots.
pub const VIRTIO_MMIO_STRIDE: u64 = 0x1000;
/// virtio-mmio DTS window size (only the first 0x200 bytes decode).
pub const VIRTIO_MMIO_SIZE: u64 = 0x1000;
/// Number of virtio-mmio slots on the QEMU virt machine.
pub const VIRTIO_MMIO_COUNT: u64 = 8;
/// PLIC source of the first slot; slot `i` uses `VIRTIO_MMIO_IRQ_BASE + i`.
pub const VIRTIO_MMIO_IRQ_BASE: u32 = 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_the_oracle_virt_dts() {
        assert_eq!(ACLINT_BASE, 0x0200_0000);
        assert_eq!(ACLINT_SIZE, 0x1_0000);
        assert_eq!(TIMEBASE_HZ, 10_000_000);
        assert_eq!(NS_PER_TICK, 100);
        assert_eq!(PLIC_BASE, 0x0c00_0000);
        assert_eq!(PLIC_SIZE, 0x60_0000);
        assert_eq!(PLIC_NDEV, 95);
        assert_eq!(IMSIC_M_BASE, 0x2400_0000);
        assert_eq!(IMSIC_S_BASE, 0x2800_0000);
        assert_eq!(IMSIC_HART_SIZE, 0x1000);
        assert_eq!(IMSIC_NUM_IDS, 0xff);
        assert_eq!(IMSIC_NUM_IRQS, 256);
        assert_eq!(APLIC_M_BASE, 0x0c00_0000);
        assert_eq!(APLIC_S_BASE, 0x0d00_0000);
        assert_eq!(APLIC_SIZE, 0x8000);
        assert_eq!(APLIC_NUM_SOURCES, 96);
        assert_eq!(APLIC_NUM_IRQS, 97);
        assert_eq!(APLIC_PRIO_BITS, 3);
        assert_eq!(UART_BASE, 0x1000_0000);
        assert_eq!(UART_SIZE, 0x100);
        assert_eq!(UART_IRQ, 10);
        assert_eq!(RTC_BASE, 0x0010_1000);
        assert_eq!(RTC_SIZE, 0x1000);
        assert_eq!(RTC_IRQ, 11);
        assert_eq!(FW_CFG_BASE, 0x1010_0000);
        assert_eq!(FW_CFG_SIZE, 0x18);
        assert_eq!(VIRTIO_MMIO_BASE, 0x1000_1000);
        assert_eq!(VIRTIO_MMIO_STRIDE, 0x1000);
        assert_eq!(VIRTIO_MMIO_SIZE, 0x1000);
        assert_eq!(VIRTIO_MMIO_COUNT, 8);
        assert_eq!(VIRTIO_MMIO_IRQ_BASE, 1);
        // The required boot devices and the test-exit/syscon page must not overlap.
        let uart = UART_BASE..UART_BASE + UART_SIZE;
        let rtc = RTC_BASE..RTC_BASE + RTC_SIZE;
        let plic = PLIC_BASE..PLIC_BASE + PLIC_SIZE;
        let aclint = ACLINT_BASE..ACLINT_BASE + ACLINT_SIZE;
        assert!(!uart.contains(&RTC_BASE));
        assert!(rtc.end <= aclint.start);
        assert!(aclint.end <= plic.start);
        assert!(plic.end <= uart.start);
        // The virtio-mmio windows sit above the UART page and below fw_cfg, without overlap.
        assert!(uart.end <= VIRTIO_MMIO_BASE);
        let virtio_end = VIRTIO_MMIO_BASE + VIRTIO_MMIO_STRIDE * VIRTIO_MMIO_COUNT;
        assert_eq!(VIRTIO_MMIO_STRIDE, VIRTIO_MMIO_SIZE);
        assert!(virtio_end <= FW_CFG_BASE);
        assert!(VIRTIO_MMIO_IRQ_BASE + VIRTIO_MMIO_COUNT as u32 - 1 < UART_IRQ);
        // AIA windows sit between the ACLINT and UART and do not overlap each other.
        let imsic_m = IMSIC_M_BASE..IMSIC_M_BASE + IMSIC_HART_SIZE;
        let imsic_s = IMSIC_S_BASE..IMSIC_S_BASE + IMSIC_HART_SIZE;
        assert!(!aia_ranges_overlap(&imsic_m, &imsic_s));
        let aplic = APLIC_M_BASE..APLIC_M_BASE + APLIC_SIZE;
        let aplic_s = APLIC_S_BASE..APLIC_S_BASE + APLIC_SIZE;
        assert!(!aia_ranges_overlap(&aplic, &aplic_s));
        assert!(aplic.end <= UART_BASE);
        assert!(aplic_s.end <= UART_BASE);
        let uart_range = UART_BASE..UART_BASE + UART_SIZE;
        assert!(!aia_ranges_overlap(&imsic_m, &uart_range));
        assert!(!aia_ranges_overlap(&imsic_s, &uart_range));
        assert!(!aia_ranges_overlap(&imsic_m, &plic));
        assert!(!aia_ranges_overlap(&imsic_s, &aplic));
        const { assert!(UART_IRQ <= APLIC_NUM_SOURCES && RTC_IRQ <= APLIC_NUM_SOURCES) };
    }

    fn aia_ranges_overlap(a: &std::ops::Range<u64>, b: &std::ops::Range<u64>) -> bool {
        a.start < b.end && b.start < a.end
    }
}
