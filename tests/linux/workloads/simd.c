/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* R2 real Linux SIMD workload: RVV Zve64x integer, V vector FP, scalar F/D floating
 * point, A atomics, and B bit-manipulation executed in user mode under the rvv-fp
 * profile. Freestanding raw-syscall initramfs /init, deterministic output/checksum.
 * Prints SIMIR_WORKLOAD_BEGIN/DONE simd plus LINUX_SIMD_OK and SIMIR_BOOT_OK. */
#include <stdint.h>

#include "runtime.h"

static uint32_t va[16] __attribute__((aligned(64))) = {
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
};
static uint32_t vb[16] __attribute__((aligned(64))) = {
    17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71, 73, 79,
};
static uint32_t vo_sum[16] __attribute__((aligned(64)));
static uint32_t vo_mul[16] __attribute__((aligned(64)));
static uint32_t vof_add[16] __attribute__((aligned(64)));
static uint32_t vof_mul[16] __attribute__((aligned(64)));
static uint32_t atomic_word;
static uint64_t feat_out[2];

static uint64_t ck;

static void mix(const void *ptr, int n) {
    const uint8_t *p = (const uint8_t *)ptr;
    for (int i = 0; i < n; i++) {
        ck ^= p[i];
        ck *= 0x100000001b3ULL;
    }
}

/* 13-instruction loop body (coprime with the 25000-step dump sampling interval so
 * sampled decode lines cover every instruction position): Zve64x ALU + memory and
 * V vector FP arithmetic. */
static void rvv_loop(long n) {
    __asm__ volatile(
        "1:\n"
        "vsetvli t0, zero, e32, m1, ta, ma\n"
        "vle32.v v1, (%[a])\n"
        "vle32.v v2, (%[b])\n"
        "vadd.vv v3, v1, v2\n"
        "vmul.vv v4, v1, v2\n"
        "vadd.vv v3, v3, v1\n"
        "vse32.v v3, (%[sum])\n"
        "vse32.v v4, (%[mul])\n"
        "vfadd.vv v5, v1, v2\n"
        "vfmul.vv v6, v1, v2\n"
        "vse32.v v5, (%[fadd])\n"
        "vse32.v v6, (%[fmul])\n"
        "addi %[n], %[n], -1\n"
        "bnez %[n], 1b\n"
        : [n] "+r"(n)
        : [a] "r"(va), [b] "r"(vb), [sum] "r"(vo_sum), [mul] "r"(vo_mul),
          [fadd] "r"(vof_add), [fmul] "r"(vof_mul)
        : "t0", "v1", "v2", "v3", "v4", "v5", "v6", "memory");
}

/* 9-instruction loop body (coprime with 25000): scalar F and D arithmetic, A atomic
 * read-modify-write, and B andn/rori. */
static void scalar_loop(long n) {
    __asm__ volatile(
        "fmv.w.x fa0, zero\n"
        "fmv.w.x fa1, zero\n"
        "fmv.w.x fa2, zero\n"
        "fmv.d.x fa3, zero\n"
        "fmv.d.x fa4, zero\n"
        "fmv.d.x fa5, zero\n"
        "li t0, 0\n"
        "1:\n"
        "fadd.s fa0, fa0, fa1\n"
        "fmul.s fa0, fa0, fa2\n"
        "fadd.d fa3, fa3, fa4\n"
        "fmul.d fa3, fa3, fa5\n"
        "amoadd.w t1, t0, (%[atomic])\n"
        "andn t2, t1, t0\n"
        "rori t3, t2, 3\n"
        "addi %[n], %[n], -1\n"
        "bnez %[n], 1b\n"
        "fmv.x.w t0, fa0\n"
        "fmv.x.d t1, fa3\n"
        "sw t0, 0(%[out])\n"
        "sd t1, 8(%[out])\n"
        : [n] "+r"(n)
        : [atomic] "r"(&atomic_word), [out] "r"(feat_out)
        : "t0", "t1", "t2", "t3", "fa0", "fa1", "fa2", "fa3", "fa4", "fa5", "memory");
}

__attribute__((noreturn)) void _start(void) {
    wl_puts("SIMIR_WORKLOAD_BEGIN simd\n");
    ck = 0xcbf29ce484222325ULL;
    rvv_loop(50000);
    scalar_loop(50000);
    mix(va, sizeof(va));
    mix(vb, sizeof(vb));
    mix(vo_sum, sizeof(vo_sum));
    mix(vo_mul, sizeof(vo_mul));
    mix(vof_add, sizeof(vof_add));
    mix(vof_mul, sizeof(vof_mul));
    mix(feat_out, sizeof(feat_out));
    mix(&atomic_word, sizeof(atomic_word));
    wl_puts("LINUX_SIMD_OK 0x");
    wl_put_hex16(ck);
    wl_puts("\nSIMIR_WORKLOAD_DONE simd checksum=0x");
    wl_put_hex16(ck);
    wl_puts("\nSIMIR_BOOT_OK\n");
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
