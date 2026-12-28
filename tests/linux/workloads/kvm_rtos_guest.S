/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* Minimal VS-mode guest OS runtime for the simIR HOST-01 KVM host gate.
 * Built from source by tools/workloads/initrd.py as a flat binary loaded at
 * guest physical 0x80000000 (KVM memslot 0). It runs in VS-mode with bare
 * VS-stage translation, installs a VS trap vector, programs the Sstc timer
 * through the SBI TIME extension, receives and handles four VS timer
 * interrupts, sends an SBI IPI to itself and handles the resulting VS software
 * interrupt, issues an SBI RFENCE remote fence.i, and prints deterministic
 * summary lines through the virt UART (MMIO 0x10000000). Every UART store is a
 * GPA outside the memslot, so each byte exits to the KVM host as KVM_EXIT_MMIO
 * and the host forwards it to its stdout. SBI ecalls trap to HS and are
 * emulated by Linux kvm-riscv; no SBI call plus timer/IPI handling was exercised
 * by the marker-level kvm-guest payload. Ends by printing
 * SIMIR_KVM_GUEST_RTOS_OK and spinning; any unexpected exception or failed SBI
 * call prints SIMIR_KVM_GUEST_FAIL and requests an SBI SRST shutdown so the
 * host fails closed instead of hanging. */
        .section .text
        .option norvc
        .globl _start

.equ UART0_PHYS, 0x10000000
.equ TICK_TARGET, 4
.equ TICK_DELTA, 400000
.equ SBI_EXT_BASE, 0x10
.equ SBI_EXT_TIME, 0x54494D45
.equ SBI_EXT_IPI, 0x735049
.equ SBI_EXT_RFENCE, 0x52464E43
.equ SBI_EXT_HSM, 0x48534D
.equ SBI_EXT_SRST, 0x53525354
.equ SBI_FID_SET_TIMER, 0
.equ SBI_FID_SEND_IPI, 0
.equ SBI_FID_REMOTE_FENCE_I, 0
.equ SBI_FID_SYSTEM_RESET, 0

_start:
        la      sp, guest_stack_top
        /* s0=base spec err, s1=spec, s2=impl id, s3=timer ticks, s4=ipi count,
         * s5=rfence error, s6=probe mask */
        li      s3, 0
        li      s4, 0
        li      s6, 0

        la      a0, msg_entry
        call    putstr

        /* SBI BASE get_spec_version (a6=0) and get_impl_id (a6=1). */
        li      a7, SBI_EXT_BASE
        li      a6, 0
        li      a0, 0
        ecall
        mv      s0, a0
        mv      s1, a1
        bnez    s0, guest_fail

        li      a7, SBI_EXT_BASE
        li      a6, 1
        li      a0, 0
        ecall
        mv      s2, a1
        bnez    a0, guest_fail

        /* Probe TIME, IPI, RFENCE, HSM and SRST (a6=3, a0=extid, a1=available). */
        li      t0, SBI_EXT_TIME
        call    probe_ext
        beqz    s0, 1f
        ori     s6, s6, 1
1:
        li      t0, SBI_EXT_IPI
        call    probe_ext
        beqz    s0, 2f
        ori     s6, s6, 2
2:
        li      t0, SBI_EXT_RFENCE
        call    probe_ext
        beqz    s0, 3f
        ori     s6, s6, 4
3:
        li      t0, SBI_EXT_HSM
        call    probe_ext
        beqz    s0, 4f
        ori     s6, s6, 8
4:
        li      t0, SBI_EXT_SRST
        call    probe_ext
        beqz    s0, 5f
        ori     s6, s6, 16
5:
        la      a0, msg_sbi
        call    putstr
        mv      a0, s1
        call    puthex
        la      a0, lbl_impl
        call    putstr
        mv      a0, s2
        call    puthex
        la      a0, lbl_probe
        call    putstr
        mv      a0, s6
        call    puthex
        la      a0, msg_nl
        call    putstr

        /* Install the VS trap vector and enable VS SEI/SSI interrupts. */
        la      t0, trap_entry
        csrw    stvec, t0
        li      t0, 0x22
        csrw    sie, t0
        csrsi   sstatus, 2

        /* Arm the first VS timer through SBI TIME (KVM programs vstimecmp). */
        rdtime  t0
        li      t1, TICK_DELTA
        add     t0, t0, t1
        mv      a0, t0
        call    sbi_set_timer
        bnez    a0, guest_fail

        /* Wait until the timer handler has counted TICK_TARGET ticks. */
wait_ticks:
        li      t0, TICK_TARGET
        bne     s3, t0, wait_ticks

        /* Send an SBI IPI to this vCPU and wait for the VS software interrupt. */
        li      a7, SBI_EXT_IPI
        li      a6, SBI_FID_SEND_IPI
        li      a0, 1
        li      a1, 0
        ecall
        bnez    a0, guest_fail
wait_ipi:
        li      t0, 1
        bne     s4, t0, wait_ipi

        /* SBI RFENCE remote fence.i to this vCPU. */
        li      a7, SBI_EXT_RFENCE
        li      a6, SBI_FID_REMOTE_FENCE_I
        li      a0, 1
        li      a1, 0
        ecall
        mv      s5, a0

        /* Deterministic checksum over the observed SBI and interrupt results. */
        li      a0, 0xcbf29ce484222325
        mv      a1, s1
        call    mix64
        mv      a2, a0
        mv      a1, s2
        call    mix64
        mv      a2, a0
        mv      a1, s6
        call    mix64
        mv      a2, a0
        mv      a1, s3
        call    mix64
        mv      a2, a0
        mv      a1, s4
        call    mix64
        mv      a2, a0
        mv      a1, s5
        call    mix64
        mv      s7, a0

        la      a0, msg_ticks
        call    putstr
        mv      a0, s3
        call    puthex
        la      a0, lbl_ipi
        call    putstr
        mv      a0, s4
        call    puthex
        la      a0, lbl_rfence
        call    putstr
        mv      a0, s5
        call    puthex
        la      a0, lbl_checksum
        call    putstr
        mv      a0, s7
        call    puthex
        la      a0, msg_nl
        call    putstr
        la      a0, msg_rtos_ok
        call    putstr
1:
        j       1b

/* Probe one SBI extension: t0 = extid, returns s0 = a1 (availability). */
probe_ext:
        li      a7, SBI_EXT_BASE
        li      a6, 3
        mv      a0, t0
        ecall
        mv      s0, a1
        ret

/* SBI TIME set_timer with a0 = absolute time. Returns a0 = error code. */
sbi_set_timer:
        li      a7, SBI_EXT_TIME
        li      a6, SBI_FID_SET_TIMER
        ecall
        ret

/* Print zero-terminated string at a0 through UART0 MMIO, one byte per sb. */
putstr:
        lbu     t0, 0(a0)
        beqz    t0, 9f
        li      t1, UART0_PHYS
        sb      t0, 0(t1)
        addi    a0, a0, 1
        j       putstr
9:
        ret

/* Print a0 as 16 lowercase hex digits through UART0 MMIO. */
puthex:
        li      t0, 60
        li      t1, UART0_PHYS
        la      t2, hex_digits
1:
        srl     t3, a0, t0
        andi    t3, t3, 0xf
        add     t3, t2, t3
        lbu     t4, 0(t3)
        sb      t4, 0(t1)
        addi    t0, t0, -4
        bgez    t0, 1b
        ret

/* FNV-1a 64-bit fold: a0 = hash, a1 = value, returns a0 = updated hash. */
mix64:
        li      t2, 0x100000001b3
        li      t0, 8
1:
        andi    t1, a1, 0xff
        xor     a0, a0, t1
        mul     a0, a0, t2
        srli    a1, a1, 8
        addi    t0, t0, -1
        bnez    t0, 1b
        ret

/* Print the fail marker and request an SBI SRST shutdown so the host fails. */
guest_fail:
        la      a0, msg_fail
        call    putstr
        li      a7, SBI_EXT_SRST
        li      a6, SBI_FID_SYSTEM_RESET
        li      a0, 0
        li      a1, 0
        ecall
1:
        j       1b

        .align 2
trap_entry:
        addi    sp, sp, -128
        sd      t0, 0(sp)
        sd      t1, 8(sp)
        sd      t2, 16(sp)
        sd      t3, 24(sp)
        sd      t4, 32(sp)
        sd      t5, 40(sp)
        sd      t6, 48(sp)
        sd      a0, 56(sp)
        sd      a1, 64(sp)
        sd      a2, 72(sp)
        sd      a3, 80(sp)
        sd      a4, 88(sp)
        sd      a5, 96(sp)
        sd      a6, 104(sp)
        sd      a7, 112(sp)
        sd      ra, 120(sp)
        csrr    t0, scause
        bltz    t0, 2f
        j       trap_bad
2:
        slli    t0, t0, 1
        srli    t0, t0, 1
        li      t1, 5
        beq     t0, t1, timer_irq
        li      t1, 1
        beq     t0, t1, soft_irq
        j       trap_bad

timer_irq:
        addi    s3, s3, 1
        li      t0, TICK_TARGET
        bge     s3, t0, timer_disarm
        rdtime  t0
        li      t1, TICK_DELTA
        add     a0, t0, t1
        call    sbi_set_timer
        j       trap_done
timer_disarm:
        li      a0, -1
        call    sbi_set_timer
        j       trap_done

soft_irq:
        addi    s4, s4, 1
        li      t0, 2
        csrc    sip, t0
        j       trap_done

trap_bad:
        /* Preserved registers are already on the stack; fail and shut down. */
        j       guest_fail

trap_done:
        ld      t0, 0(sp)
        ld      t1, 8(sp)
        ld      t2, 16(sp)
        ld      t3, 24(sp)
        ld      t4, 32(sp)
        ld      t5, 40(sp)
        ld      t6, 48(sp)
        ld      a0, 56(sp)
        ld      a1, 64(sp)
        ld      a2, 72(sp)
        ld      a3, 80(sp)
        ld      a4, 88(sp)
        ld      a5, 96(sp)
        ld      a6, 104(sp)
        ld      a7, 112(sp)
        ld      ra, 120(sp)
        addi    sp, sp, 128
        sret

        .section .rodata
msg_entry:
        .asciz  "SIMIR_KVM_GUEST_ENTRY_OK\n"
msg_sbi:
        .asciz  "SIMIR_KVM_GUEST_SBI_OK spec=0x"
lbl_impl:
        .asciz  " impl=0x"
lbl_probe:
        .asciz  " probe=0x"
msg_ticks:
        .asciz  "SIMIR_KVM_GUEST_TICKS timer=0x"
lbl_ipi:
        .asciz  " ipi=0x"
lbl_rfence:
        .asciz  " rfence=0x"
lbl_checksum:
        .asciz  " checksum=0x"
msg_nl:
        .asciz  "\n"
msg_rtos_ok:
        .asciz  "SIMIR_KVM_GUEST_RTOS_OK\n"
msg_fail:
        .asciz  "SIMIR_KVM_GUEST_FAIL\n"
hex_digits:
        .ascii  "0123456789abcdef"

        .section .bss
        .align  4
guest_stack:
        .space  4096
guest_stack_top:
