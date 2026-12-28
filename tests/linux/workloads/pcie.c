/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* PLAT-09 Linux PCIe enumeration gate (initramfs /init). Runs identically on simIR
 * virt-aia-pcie-1g + aia and the QEMU 11.2.0 `-M virt,aia=aplic-imsic` oracle with
 * `-device pci-testdev,bus=pcie.0`: reads sysfs config identity, writes the config
 * command register through sysfs, maps BAR0 via resource0 and verifies the QEMU
 * pci-testdev byte protocol (mmio-no-eventfd test), including one counted write. */
#include <stddef.h>
#include <stdint.h>

#include "runtime.h"

#define SYS_mount 40
#define SYS_openat 56
#define SYS_read 63
#define SYS_close 57
#define SYS_pread64 67
#define SYS_pwrite64 68
#define SYS_mmap 222
#define AT_FDCWD (-100)
#define O_RDONLY 0
#define O_RDWR 2

static int fails;

static long open_file(const char *path, int flags) {
    return wl_syscall6(SYS_openat, AT_FDCWD, (long)path, flags, 0, 0, 0);
}

static long read_text(const char *path, char *buf, long cap) {
    long fd = open_file(path, O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    long n = wl_syscall6(SYS_read, fd, (long)buf, cap - 1, 0, 0, 0);
    wl_syscall6(SYS_close, fd, 0, 0, 0, 0, 0);
    if (n < 0) {
        return -1;
    }
    buf[n] = 0;
    return n;
}

static int contains(const char *haystack, const char *needle) {
    for (const char *p = haystack; *p; p++) {
        size_t i = 0;
        while (needle[i] && p[i] == needle[i]) {
            i++;
        }
        if (!needle[i]) {
            return 1;
        }
    }
    return 0;
}

static int starts_with(const char *text, const char *prefix) {
    while (*prefix) {
        if (*text++ != *prefix++) {
            return 0;
        }
    }
    return 1;
}

static void check(int ok, const char *what) {
    if (!ok) {
        fails++;
        wl_puts("PCIE_FAIL ");
        wl_puts(what);
        wl_puts("\n");
    }
}

static void build_path(char *out, const char *dir, const char *file) {
    size_t len = 0;
    while (dir[len]) {
        out[len] = dir[len];
        len++;
    }
    size_t i = 0;
    while (file[i]) {
        out[len + i] = file[i];
        i++;
    }
    out[len + i] = 0;
}

__attribute__((noreturn)) void _start(void) {
    wl_syscall6(SYS_mount, (long)"sysfs", (long)"/sys", (long)"sysfs", 0, 0, 0);
    wl_syscall6(SYS_mount, (long)"proc", (long)"/proc", (long)"proc", 0, 0, 0);
    char buf[512];
    char path[192];
    const char *host = "/sys/bus/pci/devices/0000:00:00.0/";
    const char *ep = "/sys/bus/pci/devices/0000:00:01.0/";

    build_path(path, host, "vendor");
    check(read_text(path, buf, sizeof(buf)) > 0 && contains(buf, "0x1b36"), "host vendor");
    build_path(path, host, "device");
    check(read_text(path, buf, sizeof(buf)) > 0 && contains(buf, "0x0008"), "host device");
    build_path(path, host, "class");
    check(read_text(path, buf, sizeof(buf)) > 0 && contains(buf, "0x060000"), "host class");
    wl_puts("PCIE_HOST 1b36:0008 class=0x060000\n");

    build_path(path, ep, "vendor");
    check(read_text(path, buf, sizeof(buf)) > 0 && contains(buf, "0x1b36"), "ep vendor");
    build_path(path, ep, "device");
    check(read_text(path, buf, sizeof(buf)) > 0 && contains(buf, "0x0005"), "ep device");
    build_path(path, ep, "class");
    check(read_text(path, buf, sizeof(buf)) > 0 && contains(buf, "0x00ff00"), "ep class");
    wl_puts("PCIE_ENDPOINT 1b36:0005 class=0x00ff00\n");

    build_path(path, ep, "resource");
    long n = read_text(path, buf, sizeof(buf));
    check(n > 0 && starts_with(buf, "0x0000000040000000 0x0000000040000fff"), "bar0 resource");
    wl_puts("PCIE_BAR0 base=0x40000000\n");

    // Enable memory decode through the sysfs config attribute.
    build_path(path, ep, "config");
    long cf = open_file(path, O_RDWR);
    check(cf >= 0, "config open");
    if (cf >= 0) {
        uint32_t cmd = 0;
        long rn = wl_syscall6(SYS_pread64, cf, (long)&cmd, 4, 4, 0, 0);
        check(rn == 4, "config read command");
        cmd |= 2;
        long wn = wl_syscall6(SYS_pwrite64, cf, (long)&cmd, 4, 4, 0, 0);
        check(wn == 4, "config write command");
        wl_syscall6(SYS_close, cf, 0, 0, 0, 0, 0);
    }
    build_path(path, ep, "resource0");
    long bf = open_file(path, O_RDWR);
    check(bf >= 0, "resource0 open");
    if (bf >= 0) {
        long map = wl_syscall6(SYS_mmap, 0, 0x1000, 3, 1, bf, 0);
        check((long)map >= 0, "resource0 mmap");
        if ((long)map >= 0) {
            volatile uint8_t *bar = (volatile uint8_t *)map;
            bar[0] = 0; /* select mmio-no-eventfd (test index 0) */
            check(bar[1] == 1, "test width");
            check(*(volatile uint32_t *)(bar + 4) == 0x800, "test offset");
            check(bar[8] == 0xfa, "test data");
            const char *want = "mmio-no-eventfd";
            int name_ok = 1;
            for (int i = 0; i < 16; i++) {
                if (bar[16 + i] != (uint8_t)want[i]) {
                    name_ok = 0;
                }
            }
            check(name_ok, "test name");
            bar[0x800] = 0xfa;
            check(*(volatile uint32_t *)(bar + 12) == 1, "test count");
            wl_puts("PCIE_BAR0_TEST mmio-no-eventfd count=1\n");
        }
    }
    if (fails == 0) {
        wl_puts("PCIE_LINUX_OK\n");
    } else {
        wl_puts("PCIE_LINUX_FAILED\n");
    }
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
