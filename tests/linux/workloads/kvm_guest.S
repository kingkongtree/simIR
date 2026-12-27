/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* Minimal VS-mode guest payload for the simIR KVM host boot gate.
 * Built from source by scripts/build-workload-rootfs.sh as a flat binary loaded at
 * guest physical 0x80000000 (KVM memslot 0). It runs in VS-mode with bare
 * VS-stage translation and prints SIMIR_KVM_GUEST_ENTRY_OK one byte at a time
 * through the virt UART (MMIO 0x10000000). That GPA is not backed by a
 * memslot, so every explicit `sb` exits to the KVM host as KVM_EXIT_MMIO and
 * proves the guest/exit loop without any SBI or interrupt setup. Then it spins. */
        .section .text
        .option norvc
        .globl _start
_start:
        la      t0, guest_msg
1:
        lbu     t1, 0(t0)
        beqz    t1, 2f
        li      t2, 0x10000000
        sb      t1, 0(t2)
        addi    t0, t0, 1
        j       1b
2:
        j       2b

guest_msg:
        .asciz "SIMIR_KVM_GUEST_ENTRY_OK\n"
