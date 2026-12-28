/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* COV-13 real-data workload: reads the pinned public-domain Project Gutenberg
 * eBook #11 text from the deterministic initramfs at /data/corpus.txt and computes
 * byte/line/word counts plus an FNV-1a checksum folded with those features.
 * Freestanding raw-syscall initramfs /init, deterministic output/checksum.
 * Prints SIMIR_WORKLOAD_BEGIN/DONE realdata plus REALDATA_INPUT, LINUX_REALDATA_OK
 * and SIMIR_BOOT_OK. */
#include <stdint.h>

#include "runtime.h"

static uint8_t buf[4096];
static const char corpus_path[] = "/data/corpus.txt";
static uint64_t ck;
static uint64_t bytes_total;
static uint64_t lines;
static uint64_t words;

static void mix_byte(uint8_t byte) {
    ck ^= byte;
    ck *= 0x100000001b3ULL;
}

static void mix64(uint64_t value) {
    for (int i = 0; i < 8; i++) {
        mix_byte((uint8_t)(value >> (8 * i)));
    }
}

static void put_dec(uint64_t value) {
    char reversed[20];
    char digits[20];
    int count = 0;
    if (value == 0) {
        wl_puts("0");
        return;
    }
    while (value != 0) {
        reversed[count++] = (char)('0' + (value % 10));
        value /= 10;
    }
    for (int i = 0; i < count; i++) {
        digits[i] = reversed[count - 1 - i];
    }
    wl_write(digits, (size_t)count);
}

__attribute__((noreturn)) void _start(void) {
    wl_puts("SIMIR_WORKLOAD_BEGIN realdata\n");
    ck = 0xcbf29ce484222325ULL;
    long fd = wl_syscall6(56, -100, (long)corpus_path, 0, 0, 0, 0);
    if (fd < 0) {
        wl_puts("REALDATA_INPUT_ERROR open\nSIMIR_BOOT_OK\n");
    } else {
        int in_word = 0;
        for (;;) {
            long n = wl_syscall6(63, fd, (long)buf, (long)sizeof(buf), 0, 0, 0);
            if (n <= 0) {
                break;
            }
            for (long i = 0; i < n; i++) {
                uint8_t byte = buf[i];
                mix_byte(byte);
                bytes_total++;
                if (byte == '\n') {
                    lines++;
                }
                int letter = (byte >= 'A' && byte <= 'Z') || (byte >= 'a' && byte <= 'z');
                if (letter && !in_word) {
                    words++;
                    in_word = 1;
                } else if (!letter) {
                    in_word = 0;
                }
            }
        }
        wl_syscall6(57, fd, 0, 0, 0, 0, 0);
        mix64(lines);
        mix64(words);
        mix64(bytes_total);
        wl_puts("REALDATA_INPUT bytes=");
        put_dec(bytes_total);
        wl_puts(" lines=");
        put_dec(lines);
        wl_puts(" words=");
        put_dec(words);
        wl_puts("\nLINUX_REALDATA_OK 0x");
        wl_put_hex16(ck);
        wl_puts("\nSIMIR_WORKLOAD_DONE realdata checksum=0x");
        wl_put_hex16(ck);
        wl_puts("\nSIMIR_BOOT_OK\n");
    }
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
