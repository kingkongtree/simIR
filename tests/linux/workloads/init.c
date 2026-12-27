/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* WORK-01 base rootfs /init (freestanding static, no libc/sysroot).
 * Reads `simir.workload=NAME` from /proc/cmdline and dispatches to the matching
 * workload, or prints SIMIR_BOOT_OK for the bare base boot. Stays alive after the
 * workload because exiting PID 1 panics the kernel; gates stop at the marker. */
#include <stddef.h>
#include <stdint.h>

#include "runtime.h"

#define SYS_mount 40
#define SYS_openat 56
#define SYS_read 63
#define SYS_close 57
#define SYS_execve 221
#define AT_FDCWD (-100)
#define O_RDONLY 0

int run_llama2_int8(void);
int run_isp_conv(void);
int run_crypto(void);
int run_llm_ops(void);
int run_stack(void);

static size_t slen(const char *s) {
    size_t n = 0;
    while (s[n]) {
        n++;
    }
    return n;
}

static int streq(const char *a, const char *b) {
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return *a == *b;
}

static char *find(const char *haystack, const char *needle) {
    for (const char *p = haystack; *p; p++) {
        size_t i = 0;
        while (needle[i] && p[i] == needle[i]) {
            i++;
        }
        if (!needle[i]) {
            return (char *)p;
        }
    }
    return 0;
}

static void read_workload(char *out, size_t cap) {
    out[0] = 0;
    wl_syscall6(SYS_mount, (long)"proc", (long)"/proc", (long)"proc", 0, 0, 0);
    long fd = wl_syscall6(SYS_openat, AT_FDCWD, (long)"/proc/cmdline", O_RDONLY, 0, 0, 0);
    if (fd < 0) {
        return;
    }
    char buf[512];
    long n = wl_syscall6(SYS_read, fd, (long)buf, (long)(sizeof(buf) - 1), 0, 0, 0);
    wl_syscall6(SYS_close, fd, 0, 0, 0, 0, 0);
    if (n <= 0) {
        return;
    }
    buf[n] = 0;
    const char *key = "simir.workload=";
    char *p = find(buf, key);
    if (!p) {
        return;
    }
    p += slen(key);
    size_t i = 0;
    while (p[i] && p[i] != ' ' && p[i] != '\n' && p[i] != '\r' && i + 1 < cap) {
        out[i] = p[i];
        i++;
    }
    out[i] = 0;
}

__attribute__((noreturn)) void _start(void) {
    char name[64];
    read_workload(name, sizeof(name));
    if (name[0] == 0 || streq(name, "base")) {
        wl_puts("SIMIR_BOOT_OK\n");
    } else if (streq(name, "llama2-int8")) {
        run_llama2_int8();
    } else if (streq(name, "isp-conv")) {
        run_isp_conv();
    } else if (streq(name, "crypto")) {
        run_crypto();
    } else if (streq(name, "llm-ops")) {
        run_llm_ops();
    } else if (streq(name, "stack")) {
        run_stack();
    } else if (streq(name, "kvm-guest") || streq(name, "kvm-smp")) {
        static char arg0[] = "/workloads/kvm-host";
        char *argv[] = {arg0, 0};
        char *envp[] = {0};
        wl_syscall6(SYS_execve, (long)arg0, (long)argv, (long)envp, 0, 0, 0);
        wl_puts("SIMIR_WORKLOAD_FAIL kvm-guest exec\n");
    } else {
        wl_puts("SIMIR_WORKLOAD_FAIL unknown\n");
    }
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
