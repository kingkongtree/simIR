/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* R2 real Linux SMP workload: two-hart Linux boot running a deterministic two-thread
 * shared-memory workload (sched_setaffinity pins one thread per CPU, clone thread,
 * atomic shared counter, sched_yield handshake). Freestanding raw-syscall initramfs
 * /init with a deterministic checksum independent of scheduling interleavings. */
#include <stdint.h>

#include "runtime.h"

#define SYS_getpid 172
#define SYS_gettid 178
#define SYS_clone 220
#define SYS_sched_yield 124
#define SYS_sched_setaffinity 122
#define SYS_exit 93
#define CLONE_VM 0x100
#define CLONE_FS 0x200
#define CLONE_FILES 0x400
#define CLONE_SIGHAND 0x800
#define CLONE_THREAD 0x10000

static uint8_t worker_stack[8192] __attribute__((aligned(16)));
static uint64_t atomic_count;
static volatile uint64_t worker_hash;
static volatile int worker_ready;

static uint64_t mix_bytes(uint64_t h, const void *ptr, int n) {
    const uint8_t *p = (const uint8_t *)ptr;
    for (int i = 0; i < n; i++) {
        h ^= p[i];
        h *= 0x100000001b3ULL;
    }
    return h;
}

static uint64_t compute_hash(int tag) {
    uint8_t buf[128];
    uint64_t h = 0xcbf29ce484222325ULL;
    for (int i = 0; i < (int)sizeof(buf); i++) {
        buf[i] = (uint8_t)(i * 31 + tag * 17 + 5);
    }
    h = mix_bytes(h, buf, (int)sizeof(buf));
    for (int round = 0; round < 64; round++) {
        __atomic_fetch_add(&atomic_count, 1ULL, __ATOMIC_SEQ_CST);
        h = mix_bytes(h, &h, 8);
    }
    return h;
}

static void set_cpu(int cpu) {
    uint64_t mask = 1ULL << cpu;
    wl_syscall6(SYS_sched_setaffinity, 0, 8, (long)&mask, 0, 0, 0);
}

static void worker_thread(void) {
    set_cpu(1);
    uint64_t h = compute_hash(1);
    __atomic_store_n(&worker_hash, h, __ATOMIC_SEQ_CST);
    __atomic_store_n(&worker_ready, 1, __ATOMIC_SEQ_CST);
    wl_syscall6(SYS_exit, 0, 0, 0, 0, 0, 0);
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}

__attribute__((noreturn)) void _start(void) {
    set_cpu(0);
    wl_puts("SIMIR_WORKLOAD_BEGIN smp\n");
    long child = wl_syscall6(
        SYS_clone,
        CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD,
        (long)(worker_stack + sizeof(worker_stack)),
        0,
        0,
        0,
        0);
    if (child < 0) {
        wl_puts("SIMIR_WORKLOAD_FAIL smp clone\n");
    }
    if (child == 0) {
        worker_thread();
    }
    uint64_t h0 = compute_hash(0);
    while (!__atomic_load_n(&worker_ready, __ATOMIC_SEQ_CST)) {
        wl_syscall6(SYS_sched_yield, 0, 0, 0, 0, 0, 0);
    }
    uint64_t h1 = __atomic_load_n(&worker_hash, __ATOMIC_SEQ_CST);
    uint64_t total = __atomic_load_n(&atomic_count, __ATOMIC_SEQ_CST);
    uint64_t pid = (uint64_t)wl_syscall6(SYS_getpid, 0, 0, 0, 0, 0, 0);
    uint64_t tid = (uint64_t)wl_syscall6(SYS_gettid, 0, 0, 0, 0, 0, 0);
    uint64_t ck = 0xcbf29ce484222325ULL;
    ck = mix_bytes(ck, &h0, 8);
    ck = mix_bytes(ck, &h1, 8);
    ck = mix_bytes(ck, &total, 8);
    ck = mix_bytes(ck, &pid, 8);
    ck = mix_bytes(ck, &tid, 8);
    wl_puts("LINUX_SMP_OK\n");
    wl_puts("SIMIR_WORKLOAD_DONE smp checksum=0x");
    wl_put_hex16(ck);
    wl_puts("\nSIMIR_BOOT_OK\n");
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
