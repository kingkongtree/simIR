/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* Minimal freestanding runtime shared by the Linux workloads (no libc, no sysroot).
 * Only raw Linux syscalls and the small memory/output helpers the workloads need. */
#ifndef SIMIR_WORKLOAD_RUNTIME_H
#define SIMIR_WORKLOAD_RUNTIME_H

#include <stddef.h>
#include <stdint.h>

long wl_syscall6(long n, long a0, long a1, long a2, long a3, long a4, long a5);
void wl_write(const void *buf, size_t len);
void wl_puts(const char *s);
void wl_put_hex16(uint64_t value);

void *memcpy(void *dst, const void *src, size_t n);
void *memset(void *dst, int c, size_t n);

#endif
