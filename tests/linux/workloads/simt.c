/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* R2 real Linux SIMT workload: boots on virt-simt-1g with the rvv profile, runs an RVV
 * Zve64x vadd SIMD checksum (QEMU SIMD-only oracle path) and, on simIR, drives the SIMT
 * mailbox at 0x0010_3000 through /dev/mem with pagemap-translated physical buffers for
 * the canonical simt_warp8 workload (x/y DMA in, VecMac + DotReduce, DMA out, fence).
 * Never touches /dev/mem or the SIMT mailbox when `simir.qemu_oracle=1` is on cmdline. */
#include <stdint.h>

#include "runtime.h"

#define SYS_mount 40
#define SYS_openat 56
#define SYS_read 63
#define SYS_close 57
#define SYS_pread64 67
#define SYS_mmap 222
#define AT_FDCWD (-100)
#define O_RDONLY 0
#define O_RDWR 2
#define PROT_RW 3
#define MAP_SHARED 1

#define SIMT_PHYS 0x00103000u
#define SIMT_WINDOW 0x1000u

#define REG_STATUS 0x04u
#define REG_COMPLETED 0x0cu
#define REG_Q_KIND 0x18u
#define REG_Q_ARG0 0x1cu
#define REG_Q_ARG1 0x20u
#define REG_Q_ARG2 0x24u
#define REG_Q_ARG3 0x28u
#define REG_Q_ARG4 0x2cu
#define REG_Q_PUSH 0x34u
#define REG_ERR_CODE 0x38u
#define REG_ABI_VERSION 0x48u

static uint32_t va[16] __attribute__((aligned(64))) = {
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
};
static uint32_t vb[16] __attribute__((aligned(64))) = {
    5, 7, 9, 11, 13, 15, 17, 19, 21, 23, 25, 27, 29, 31, 33, 35,
};
static uint32_t vo[16] __attribute__((aligned(64)));
static uint32_t xbuf[8] __attribute__((aligned(4096))) = {1, 2, 3, 4, 5, 6, 7, 8};
static uint32_t ybuf[8] __attribute__((aligned(4096))) = {9, 10, 11, 12, 13, 14, 15, 16};
static uint32_t obuf[9] __attribute__((aligned(4096)));

static uint64_t mix_bytes(uint64_t h, const void *ptr, int n) {
    const uint8_t *p = (const uint8_t *)ptr;
    for (int i = 0; i < n; i++) {
        h ^= p[i];
        h *= 0x100000001b3ULL;
    }
    return h;
}

static int cmdline_has(const char *needle) {
    char buf[256];
    wl_syscall6(SYS_mount, (long)"proc", (long)"/proc", (long)"proc", 0, 0, 0);
    long fd = wl_syscall6(SYS_openat, AT_FDCWD, (long)"/proc/cmdline", O_RDONLY, 0, 0, 0);
    if (fd < 0) {
        return 0;
    }
    long n = wl_syscall6(SYS_read, fd, (long)buf, (long)(sizeof(buf) - 1), 0, 0, 0);
    wl_syscall6(SYS_close, fd, 0, 0, 0, 0, 0);
    if (n <= 0) {
        return 0;
    }
    buf[n] = 0;
    for (long i = 0; i + 1 < n; i++) {
        long j = 0;
        while (needle[j] && buf[i + j] == needle[j]) {
            j++;
        }
        if (!needle[j]) {
            return 1;
        }
    }
    return 0;
}

static void rvv_simd_loop(long n) {
    __asm__ volatile(
        "1:\n"
        "vsetvli t0, zero, e32, m1, ta, ma\n"
        "vle32.v v1, (%[a])\n"
        "vle32.v v2, (%[b])\n"
        "vadd.vv v3, v1, v2\n"
        "vse32.v v3, (%[o])\n"
        "addi %[n], %[n], -1\n"
        "bnez %[n], 1b\n"
        : [n] "+r"(n)
        : [a] "r"(va), [b] "r"(vb), [o] "r"(vo)
        : "t0", "v1", "v2", "v3", "memory");
}

static uint64_t phys_of(const volatile void *ptr) {
    uint64_t va_addr = (uint64_t)(uintptr_t)ptr;
    uint64_t entry = 0;
    long fd = wl_syscall6(SYS_openat, AT_FDCWD, (long)"/proc/self/pagemap", O_RDONLY, 0, 0, 0);
    if (fd < 0) {
        return 0;
    }
    long got = wl_syscall6(SYS_pread64, fd, (long)&entry, 8, (long)((va_addr >> 12) * 8), 0, 0);
    wl_syscall6(SYS_close, fd, 0, 0, 0, 0, 0);
    if (got != 8 || !(entry & (1ULL << 63))) {
        return 0;
    }
    uint64_t pfn = entry & ((1ULL << 55) - 1);
    if (pfn == 0) {
        return 0;
    }
    return (pfn << 12) | (va_addr & 0xFFF);
}

static void mmio_write(volatile uint32_t *base, uint32_t off, uint32_t value) {
    base[off / 4] = value;
}

static uint32_t mmio_read(volatile uint32_t *base, uint32_t off) {
    return base[off / 4];
}

static int run_simt(void) {
    volatile uint32_t *x = xbuf;
    volatile uint32_t *y = ybuf;
    volatile uint32_t *out = obuf;
    for (int i = 0; i < 8; i++) {
        x[i] = (uint32_t)(i + 1);
        y[i] = (uint32_t)(i + 9);
        out[i] = 0;
    }
    out[8] = 0;
    uint64_t px = phys_of(xbuf);
    uint64_t py = phys_of(ybuf);
    uint64_t po = phys_of(obuf);
    if (px == 0 || py == 0 || po == 0) {
        return -1;
    }
    long fd = wl_syscall6(SYS_openat, AT_FDCWD, (long)"/dev/mem", O_RDWR, 0, 0, 0);
    if (fd < 0) {
        return -2;
    }
    long map = wl_syscall6(SYS_mmap, 0, SIMT_WINDOW, PROT_RW, MAP_SHARED, fd, SIMT_PHYS);
    wl_syscall6(SYS_close, fd, 0, 0, 0, 0, 0);
    if (map < 0) {
        return -3;
    }
    volatile uint32_t *mmio = (volatile uint32_t *)(uintptr_t)map;
    if (mmio_read(mmio, REG_ABI_VERSION) != 1) {
        return -4;
    }
    /* DmaIn x (shared offset 0, len 32). */
    mmio_write(mmio, REG_Q_KIND, 1);
    mmio_write(mmio, REG_Q_ARG0, (uint32_t)(px & 0xFFFFFFFFu));
    mmio_write(mmio, REG_Q_ARG1, (uint32_t)(px >> 32));
    mmio_write(mmio, REG_Q_ARG2, 0);
    mmio_write(mmio, REG_Q_ARG3, 32);
    mmio_write(mmio, REG_Q_ARG4, 0);
    mmio_write(mmio, REG_Q_PUSH, 1);
    /* DmaIn y (shared offset 32, len 32). */
    mmio_write(mmio, REG_Q_KIND, 1);
    mmio_write(mmio, REG_Q_ARG0, (uint32_t)(py & 0xFFFFFFFFu));
    mmio_write(mmio, REG_Q_ARG1, (uint32_t)(py >> 32));
    mmio_write(mmio, REG_Q_ARG2, 32);
    mmio_write(mmio, REG_Q_ARG3, 32);
    mmio_write(mmio, REG_Q_ARG4, 0);
    mmio_write(mmio, REG_Q_PUSH, 1);
    /* Run VecMac (kernel tag 1). */
    mmio_write(mmio, REG_Q_KIND, 3);
    mmio_write(mmio, REG_Q_ARG0, 1);
    mmio_write(mmio, REG_Q_ARG1, 0);
    mmio_write(mmio, REG_Q_ARG2, 32);
    mmio_write(mmio, REG_Q_ARG3, 64);
    mmio_write(mmio, REG_Q_ARG4, 0);
    mmio_write(mmio, REG_Q_PUSH, 1);
    /* Run DotReduce (kernel tag 2). */
    mmio_write(mmio, REG_Q_KIND, 3);
    mmio_write(mmio, REG_Q_ARG0, 2);
    mmio_write(mmio, REG_Q_ARG1, 0);
    mmio_write(mmio, REG_Q_ARG2, 32);
    mmio_write(mmio, REG_Q_ARG3, 96);
    mmio_write(mmio, REG_Q_ARG4, 0);
    mmio_write(mmio, REG_Q_PUSH, 1);
    /* DmaOut (shared offset 64, len 36). */
    mmio_write(mmio, REG_Q_KIND, 2);
    mmio_write(mmio, REG_Q_ARG0, (uint32_t)(po & 0xFFFFFFFFu));
    mmio_write(mmio, REG_Q_ARG1, (uint32_t)(po >> 32));
    mmio_write(mmio, REG_Q_ARG2, 64);
    mmio_write(mmio, REG_Q_ARG3, 36);
    mmio_write(mmio, REG_Q_ARG4, 0);
    mmio_write(mmio, REG_Q_PUSH, 1);
    /* Fence target 5. */
    mmio_write(mmio, REG_Q_KIND, 4);
    mmio_write(mmio, REG_Q_ARG0, 5);
    mmio_write(mmio, REG_Q_ARG1, 0);
    mmio_write(mmio, REG_Q_ARG2, 0);
    mmio_write(mmio, REG_Q_ARG3, 0);
    mmio_write(mmio, REG_Q_ARG4, 0);
    mmio_write(mmio, REG_Q_PUSH, 1);
    for (long spin = 0; spin < 4000000; spin++) {
        if (mmio_read(mmio, REG_ERR_CODE) != 0) {
            return -5;
        }
        if (mmio_read(mmio, REG_COMPLETED) >= 6) {
            break;
        }
    }
    if (mmio_read(mmio, REG_COMPLETED) < 6 || mmio_read(mmio, REG_ERR_CODE) != 0) {
        return -6;
    }
    (void)out;
    (void)mmio_read(mmio, REG_STATUS);
    return 0;
}

__attribute__((noreturn)) void _start(void) {
    int qemu = cmdline_has("simir.qemu_oracle=1");
    wl_puts("SIMIR_WORKLOAD_BEGIN simt\n");
    rvv_simd_loop(30000);
    uint64_t simd_ck = 0xcbf29ce484222325ULL;
    simd_ck = mix_bytes(simd_ck, va, sizeof(va));
    simd_ck = mix_bytes(simd_ck, vb, sizeof(vb));
    simd_ck = mix_bytes(simd_ck, vo, sizeof(vo));
    wl_puts("LINUX_SIMD_OK 0x");
    wl_put_hex16(simd_ck);
    wl_puts("\n");
    if (!qemu) {
        int rc = run_simt();
        uint64_t ck = 0xcbf29ce484222325ULL;
        if (rc != 0) {
            wl_puts("SIMIR_WORKLOAD_FAIL simt rc=");
            wl_put_hex16((uint64_t)(uint32_t)(-rc));
            wl_puts("\n");
        } else {
            ck = mix_bytes(ck, obuf, 36);
            wl_puts("LINUX_SIMT_OK 0x");
            wl_put_hex16(ck);
            wl_puts("\n");
        }
    }
    wl_puts("SIMIR_WORKLOAD_DONE simt checksum=0x");
    wl_put_hex16(simd_ck);
    wl_puts("\nSIMIR_BOOT_OK\n");
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
