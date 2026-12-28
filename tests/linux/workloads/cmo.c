/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* R2 Linux CMO workload (ISA-01, ADR 0049): user-mode freestanding init running
 * under the `cmo` profile (base + Zicbom/Zicboz/Zicbop) on simIR and the QEMU
 * 11.1.3 oracle. It verifies cbo.zero's aligned-down 64-byte block zeroing,
 * cbo.clean/cbo.flush data preservation and prefetch.i/r/w hints, then runs one
 * >25000-step phase per executed CMO mnemonic so the 25000-step dump samples every one.
 * cbo.inval stays illegal in U-mode under Linux (senvcfg.CBIE=0) and is covered
 * by the Rust M/S/U/VS guest tests. Prints SIMIR_WORKLOAD_BEGIN/DONE cmo plus
 * LINUX_CMO_OK and SIMIR_BOOT_OK. */
#include <stdint.h>

#include "runtime.h"

static uint64_t ck;
static int fails;

static void mix(const void *ptr, int n) {
    const uint8_t *p = (const uint8_t *)ptr;
    for (int i = 0; i < n; i++) {
        ck ^= p[i];
        ck *= 0x100000001b3ULL;
    }
}

static void expect_u8(uint8_t got, uint8_t want) {
    if (got != want) {
        fails++;
    }
    mix(&got, 1);
}

static volatile uint8_t cmo_area[128] __attribute__((aligned(64)));

static void fill_area(uint8_t value) {
    for (int i = 0; i < 128; i++) {
        cmo_area[i] = value;
    }
}

static inline void cmo_clean(const void *p) {
    __asm__ volatile("cbo.clean (%0)" ::"r"(p) : "memory");
}
static inline void cmo_flush_offset32(const void *p) {
    uintptr_t q = (uintptr_t)p + 32;
    __asm__ volatile("cbo.flush (%0)" ::"r"(q) : "memory");
}
static inline void cmo_zero(const void *p) {
    __asm__ volatile("cbo.zero (%0)" ::"r"(p) : "memory");
}
static inline void cmo_prefetch_i(const void *p) {
    __asm__ volatile("prefetch.i 0(%0)" ::"r"(p) : "memory");
}
static inline void cmo_prefetch_r(const void *p) {
    __asm__ volatile("prefetch.r 32(%0)" ::"r"(p) : "memory");
}
static inline void cmo_prefetch_w(const void *p) {
    __asm__ volatile("prefetch.w 64(%0)" ::"r"(p) : "memory");
}

static void check_zero_and_preserve(void) {
    /* cbo.zero(%p + 13) zeroes the aligned 64-byte block containing it. */
    fill_area(0xa5);
    cmo_zero((const void *)(cmo_area + 13));
    for (int i = 0; i < 128; i++) {
        expect_u8(cmo_area[i], i < 64 ? 0x00 : 0xa5);
    }
    /* clean/flush preserve data; prefetch hints are side-effect free. */
    fill_area(0x3c);
    cmo_clean((const void *)cmo_area);
    cmo_flush_offset32((const void *)cmo_area);
    cmo_prefetch_i((const void *)cmo_area);
    cmo_prefetch_r((const void *)cmo_area);
    cmo_prefetch_w((const void *)cmo_area);
    for (int i = 0; i < 128; i++) {
        expect_u8(cmo_area[i], 0x3c);
    }
}

/* Each phase runs ~300000 simulation steps, so the 25000-step dump sampler is
 * guaranteed to capture at least one instance of that phase's CMO mnemonic. */
static void cmo_phases(void) {
    for (int i = 0; i < 100000; i++) {
        cmo_clean((const void *)cmo_area);
    }
    for (int i = 0; i < 100000; i++) {
        cmo_flush_offset32((const void *)cmo_area);
    }
    for (int i = 0; i < 100000; i++) {
        cmo_prefetch_i((const void *)cmo_area);
    }
    for (int i = 0; i < 100000; i++) {
        cmo_prefetch_r((const void *)cmo_area);
    }
    for (int i = 0; i < 100000; i++) {
        cmo_prefetch_w((const void *)cmo_area);
    }
    for (int i = 0; i < 100000; i++) {
        cmo_zero((const void *)(cmo_area + 67));
    }
    if (cmo_area[64] != 0) {
        fails++;
    }
}

__attribute__((noreturn)) void _start(void) {
    wl_puts("SIMIR_WORKLOAD_BEGIN cmo\n");
    ck = 0xcbf29ce484222325ULL;
    fails = 0;
    check_zero_and_preserve();
    cmo_phases();
    /* Final deterministic state: first block 0x5a, second block zeroed. */
    fill_area(0x5a);
    cmo_zero((const void *)(cmo_area + 64 + 7));
    for (int i = 0; i < 128; i++) {
        expect_u8(cmo_area[i], i < 64 ? 0x5a : 0x00);
    }
    if (fails != 0) {
        wl_puts("LINUX_CMO_FAIL\n");
    } else {
        wl_puts("LINUX_CMO_OK\n");
    }
    wl_puts("SIMIR_WORKLOAD_DONE cmo checksum=0x");
    wl_put_hex16(ck);
    wl_puts("\nSIMIR_BOOT_OK\n");
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
