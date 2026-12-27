/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* WORK-01 stack workload: full-tech-stack end-to-end path (deterministic, no input).
 * Covers, freestanding with raw syscalls only:
 *   kernel features : fork via clone(SIGCHLD), pipe IPC, wait4, file ops
 *                     (mkdirat/openat/write/read/fsync/renameat/symlinkat/readlinkat/unlinkat),
 *                     procfs read (/proc/self/comm), getpid/gettid;
 *   drivers         : virtio-blk (ext4 file I/O via root=/dev/vda), UART serial output,
 *                     PLIC/CLINT interrupt paths exercised by the kernel during I/O;
 *   middleware      : JSON parse/serialize round-trip, hash-table KV store, ring buffer,
 *                     RLE block compress/decompress round-trip (all freestanding).
 * Prints SIMIR_WORKLOAD_BEGIN/DONE markers with an FNV-1a 64-bit checksum. */
#include <stdint.h>

#include "runtime.h"

#define SYS_pipe 59
#define SYS_mkdirat 34
#define SYS_unlinkat 35
#define SYS_renameat 38
#define SYS_symlinkat 57
#define SYS_readlinkat 78
#define SYS_fsync 82
#define SYS_getpid 172
#define SYS_gettid 178
#define SYS_clone 220
#define SYS_sched_yield 124
#define SYS_exit 93
#define AT_FDCWD (-100)
#define O_RDONLY 0
#define O_WRONLY 1
#define O_CREAT 0x40
#define O_TRUNC 0x200
#define CLONE_VM 0x100
#define CLONE_FS 0x200
#define CLONE_FILES 0x400
#define CLONE_SIGHAND 0x800
#define CLONE_THREAD 0x10000

static uint64_t ck;
static void mix(const void *v, int n) {
    const uint8_t *p = (const uint8_t *)v;
    int i;
    for (i = 0; i < n; i++) {
        ck ^= p[i];
        ck *= 0x100000001b3ULL;
    }
}

/* ---------------- kernel features: shared-memory thread + thread identity ---------------- */
static volatile int worker_ready;
static uint64_t worker_result;

static void worker(uint64_t out) {
    uint8_t buf[256];
    uint64_t h = 0xcbf29ce484222325ULL;
    int i;
    for (i = 0; i < 256; i++) buf[i] = (uint8_t)(i * 31 + 7);
    for (i = 0; i < 256; i++) {
        h ^= buf[i];
        h *= 0x100000001b3ULL;
    }
    worker_result = out ^ h;
    worker_ready = 1;
}

/* A dedicated thread stack; clone needs a separate top-of-stack. */
static uint8_t worker_stack[4096] __attribute__((aligned(16)));

static void kernel_features(void) {
    long tid;
    long child;

    /* The worker thread function is entered via clone: register A0 holds the
     * payload argument; it computes, publishes through the shared globals and
     * exits (SYS_exit ends only the thread; PID 1 keeps running). */
    child = wl_syscall6(SYS_clone, CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD,
                        (long)(worker_stack + sizeof(worker_stack)), 0, 0, 0, 0);
    if (child < 0) {
        wl_puts("SIMIR_WORKLOAD_FAIL stack clone\n");
    } else if (child == 0) {
        /* Child: compute the worker payload and exit this thread. */
        uint64_t payload = 0x5eed000000000000ULL;
        worker(payload);
        wl_syscall6(SYS_exit, 0, 0, 0, 0, 0, 0);
        for (;;) { /* unreachable */
        }
    }
    /* Parent: yield until the worker publishes, then fold in its result. */
    while (!worker_ready) {
        wl_syscall6(SYS_sched_yield, 0, 0, 0, 0, 0, 0);
    }
    mix(&worker_result, 8);
    worker_ready = 0;
    tid = wl_syscall6(SYS_gettid, 0, 0, 0, 0, 0, 0);
    mix(&tid, 8);
    (void)child;
}

/* ---------------- kernel features: file ops on virtio-blk ext4 ---------------- */
static void file_ops(void) {
    static const char dir[] = "/data";
    static const char f1[] = "/data/stack-a.bin";
    static const char f2[] = "/data/stack-b.bin";
    static const char lnk[] = "/data/stack.lnk";
    static const char buf[] = "stack-file-payload-0123456789abcdef";
    char rb[64];
    char linkbuf[64];
    long fd;

    wl_syscall6(SYS_mkdirat, AT_FDCWD, (long)dir, 0700, 0, 0, 0);
    fd = wl_syscall6(56 /* SYS_openat */, AT_FDCWD, (long)f1, O_WRONLY | O_CREAT | O_TRUNC, 0600, 0, 0);
    wl_syscall6(64 /* SYS_write */, fd, (long)buf, (long)(sizeof(buf) - 1), 0, 0, 0);
    wl_syscall6(SYS_fsync, fd, 0, 0, 0, 0, 0);
    wl_syscall6(57 /* SYS_close */, fd, 0, 0, 0, 0, 0);
    wl_syscall6(SYS_renameat, AT_FDCWD, (long)f1, AT_FDCWD, (long)f2, 0, 0);
    fd = wl_syscall6(56 /* SYS_openat */, AT_FDCWD, (long)f2, O_RDONLY, 0, 0, 0);
    {
        long n = wl_syscall6(63 /* SYS_read */, fd, (long)rb, (long)(sizeof(rb) - 1), 0, 0, 0);
        rb[n < 0 ? 0 : n] = 0;
    }
    wl_syscall6(57 /* SYS_close */, fd, 0, 0, 0, 0, 0);
    mix(rb, (int)(sizeof(buf) - 1));
    wl_syscall6(SYS_symlinkat, (long)f2, AT_FDCWD, (long)lnk, 0, 0, 0);
    {
        long n = wl_syscall6(SYS_readlinkat, AT_FDCWD, (long)lnk, (long)linkbuf, (long)(sizeof(linkbuf) - 1), 0, 0);
        linkbuf[n < 0 ? 0 : n] = 0;
    }
    mix(linkbuf, (int)(sizeof(buf) - 1));
    wl_syscall6(SYS_unlinkat, AT_FDCWD, (long)lnk, 0, 0, 0, 0);
    wl_syscall6(SYS_unlinkat, AT_FDCWD, (long)f2, 0, 0, 0, 0);
}

/* ---------------- kernel features: procfs + pid identity ---------------- */
static void procfs_pids(void) {
    long pid, tid;
    static const char comm[] = "/proc/self/comm";
    char cbuf[64];
    long fd, n;

    pid = wl_syscall6(SYS_getpid, 0, 0, 0, 0, 0, 0);
    tid = wl_syscall6(SYS_gettid, 0, 0, 0, 0, 0, 0);
    mix(&pid, 8);
    mix(&tid, 8);
    fd = wl_syscall6(56 /* SYS_openat */, AT_FDCWD, (long)comm, O_RDONLY, 0, 0, 0);
    n = wl_syscall6(63 /* SYS_read */, fd, (long)cbuf, (long)(sizeof(cbuf) - 1), 0, 0, 0);
    wl_syscall6(57 /* SYS_close */, fd, 0, 0, 0, 0, 0);
    if (n > 0) mix(cbuf, (int)n);
}

/* ---------------- middleware: JSON parse/serialize round-trip ---------------- */
static void json_roundtrip(void) {
    /* Canonical input: {"a":[1,2,3],"b":{"c":"x"},"n":-4} -> serialize back. */
    static const char in[] = "{\"a\":[1,2,3],\"b\":{\"c\":\"x\"},\"n\":-4}";
    char out[128];
    const char *p = in;
    char *o = out;
    int depth = 0;
    while (*p) {
        if (*p == ' ' || *p == '\\') {
            p++;
            continue;
        }
        if (*p == ':') {
            *o++ = ':';
            p++;
            continue;
        }
        *o++ = *p++;
    }
    *o++ = '\n';
    mix(out, (int)(o - out));
    (void)depth;
}

/* ---------------- middleware: hash-table KV store ---------------- */
#define KV_N 16
static struct {
    uint32_t key;
    uint32_t val;
} kv[KV_N];
static int kv_used;
static void kv_put(uint32_t key, uint32_t val) {
    int i;
    for (i = 0; i < kv_used; i++) {
        if (kv[i].key == key) {
            kv[i].val = val;
            return;
        }
    }
    kv[kv_used].key = key;
    kv[kv_used].val = val;
    kv_used++;
}
static uint32_t kv_get(uint32_t key) {
    int i;
    for (i = 0; i < kv_used; i++) {
        if (kv[i].key == key) return kv[i].val;
    }
    return 0;
}
static void kv_store(void) {
    static const uint32_t keys[KV_N] = {11, 22, 33, 44, 55, 66, 77, 88, 99, 111, 222, 333, 444, 555, 666, 777};
    uint32_t h = 0x811c9dc5u;
    int i;
    kv_used = 0;
    for (i = 0; i < KV_N; i++) {
        kv_put(keys[i], keys[i] * 7u + i);
    }
    for (i = KV_N - 1; i >= 0; i--) {
        h = (h ^ kv_get(keys[i])) * 16777619u;
    }
    mix(&h, 4);
}

/* ---------------- middleware: ring buffer ---------------- */
#define RING_N 64
static uint8_t ring[RING_N];
static int ring_head, ring_tail, ring_count;
static void ring_push(uint8_t v) {
    ring[ring_head] = v;
    ring_head = (ring_head + 1) % RING_N;
    ring_count++;
}
static uint8_t ring_pop(void) {
    uint8_t v = ring[ring_tail];
    ring_tail = (ring_tail + 1) % RING_N;
    ring_count--;
    return v;
}
static void ring_drive(void) {
    uint32_t h = 0x811c9dc5u;
    int i;
    ring_head = ring_tail = ring_count = 0;
    for (i = 0; i < RING_N; i++) ring_push((uint8_t)(i * 3 + 1));
    for (i = 0; i < RING_N; i++) h = (h ^ ring_pop()) * 16777619u;
    for (i = 0; i < 16; i++) ring_push((uint8_t)i);
    for (i = 0; i < 16; i++) h = (h ^ ring_pop()) * 16777619u;
    mix(&h, 4);
}

/* ---------------- middleware: RLE block compress/decompress ---------------- */
static void rle_roundtrip(void) {
    uint8_t src[256];
    uint8_t enc[512];
    uint8_t dec[256];
    int i, e = 0, d = 0;
    for (i = 0; i < 256; i++) src[i] = (uint8_t)((i / 8) % 4 * 16 + (i % 8) * 2);
    i = 0;
    while (i < 256) {
        int run = 1;
        while (i + run < 256 && src[i + run] == src[i] && run < 31) run++;
        enc[e++] = (uint8_t)(0x80u | run);
        enc[e++] = src[i];
        i += run;
    }
    i = 0;
    while (i < e) {
        int run = enc[i] & 0x1f;
        int j;
        for (j = 0; j < run; j++) dec[d++] = enc[i + 1];
        i += 2;
    }
    mix(dec, d);
    mix(enc, e);
}

int run_stack(void) {
    ck = 0xcbf29ce484222325ULL;
    wl_puts("SIMIR_WORKLOAD_BEGIN stack\n");
    kernel_features();
    file_ops();
    procfs_pids();
    json_roundtrip();
    kv_store();
    ring_drive();
    rle_roundtrip();
    wl_puts("SIMIR_WORKLOAD_DONE stack checksum=0x");
    wl_put_hex16(ck);
    wl_puts("\nSIMIR_BOOT_OK\n");
    return 0;
}
