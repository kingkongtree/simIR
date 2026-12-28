// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

// COV-12 distro rootfs probe: dynamically linked against the pinned Debian trixie
// glibc 2.41 runtime, exercises pthreads/libm, reports the glibc version, and
// dlopen()s the pinned zlib/zstd/lzma shared libraries. Output is deterministic
// so the QEMU 11.2.0 oracle and simIR must print the same markers and checksum.

#include <dlfcn.h>
#include <gnu/libc-version.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

static uint64_t fnv(const void *data, size_t len) {
    const unsigned char *p = data;
    uint64_t h = 0xcbf29ce484222325ULL;
    for (size_t i = 0; i < len; i++) {
        h ^= p[i];
        h *= 0x100000001b3ULL;
    }
    return h;
}

struct targ {
    uint64_t a;
    uint64_t b;
    uint64_t out;
};

static void *worker(void *arg) {
    struct targ *t = arg;
    uint64_t acc = t->a;
    for (uint64_t i = 0; i < 4096; i++) {
        acc = (acc * 6364136223846793005ULL + 1442695040888963407ULL) ^ (t->b + i);
    }
    t->out = acc;
    return NULL;
}

int main(void) {
    pthread_t th[2];
    struct targ args[2] = {{0x1234, 0x5678, 0}, {0x9abc, 0xdef0, 0}};
    for (int i = 0; i < 2; i++) {
        if (pthread_create(&th[i], NULL, worker, &args[i]) != 0) {
            printf("DISTRO_PTHREAD_FAIL %d\n", i);
            return 1;
        }
    }
    for (int i = 0; i < 2; i++) {
        pthread_join(th[i], NULL);
    }
    double x = 0.0;
    for (int i = 1; i <= 64; i++) {
        x += sqrt((double)i) * 0.5;
    }
    const char *glibc = gnu_get_libc_version();
    char buf[256];
    int n = snprintf(buf, sizeof buf, "pthread=%016llx/%016llx math=%.6f glibc=%s",
                     (unsigned long long)args[0].out, (unsigned long long)args[1].out, x, glibc);
    if (n <= 0 || n >= (int)sizeof buf) {
        printf("DISTRO_FORMAT_FAIL\n");
        return 1;
    }
    uint64_t sum = fnv(buf, (size_t)n);
    printf("DISTRO_GLIBC %s\n", glibc);
    const char *libs[] = {"libz.so.1", "libzstd.so.1", "liblzma.so.5"};
    const char *syms[] = {"zlibVersion", "ZSTD_versionNumber", "lzma_version_number"};
    for (int i = 0; i < 3; i++) {
        void *h = dlopen(libs[i], RTLD_NOW);
        if (!h) {
            printf("DISTRO_DL_FAIL %s\n", libs[i]);
            return 1;
        }
        void *f = dlsym(h, syms[i]);
        if (!f) {
            printf("DISTRO_DL_SYM_FAIL %s\n", libs[i]);
            dlclose(h);
            return 1;
        }
        if (i == 0) {
            const char *v = ((const char *(*)(void))f)();
            uint64_t vh = fnv(v, strlen(v));
            sum ^= vh;
            printf("DISTRO_LIB zlib=%s hash=%016llx\n", v, (unsigned long long)vh);
        } else {
            unsigned (*fn)(void) = (unsigned (*)(void))f;
            unsigned v = fn();
            sum ^= v;
            printf("DISTRO_LIB %s=%u\n", i == 1 ? "zstd" : "lzma", v);
        }
        dlclose(h);
    }
    printf("DISTRO_PROBE checksum=0x%016llx\n", (unsigned long long)sum);
    return 0;
}
