/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* External C caller fixture for the stable versioned embedding surface (PERF-05 A3). */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "simir_ffi.h"

static int read_file(const char *path, unsigned char **data, size_t *len) {
    FILE *f = fopen(path, "rb");
    if (!f) return 0;
    if (fseek(f, 0, SEEK_END) != 0) { fclose(f); return 0; }
    long n = ftell(f);
    if (n <= 0 || fseek(f, 0, SEEK_SET) != 0) { fclose(f); return 0; }
    unsigned char *buf = (unsigned char *)malloc((size_t)n);
    if (!buf) { fclose(f); return 0; }
    if (fread(buf, 1, (size_t)n, f) != (size_t)n) {
        free(buf);
        fclose(f);
        return 0;
    }
    fclose(f);
    *data = buf;
    *len = (size_t)n;
    return 1;
}

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: %s guest.elf\n", argv[0]);
        return 2;
    }
    if (simir_abi_version() != SIMIR_ABI_VERSION) {
        fprintf(stderr, "unexpected abi version\n");
        return 1;
    }
    unsigned char *elf = NULL;
    size_t elf_len = 0;
    if (!read_file(argv[1], &elf, &elf_len)) {
        fprintf(stderr, "cannot read guest\n");
        return 1;
    }
    SimirMachine *machine = NULL;
    const char *board = "virt";
    int32_t rc = simir_machine_new((const uint8_t *)board, strlen(board), elf, elf_len,
                                   1, &machine);
    if (rc != SIMIR_OK || !machine) {
        fprintf(stderr, "machine_new failed: %d\n", rc);
        free(elf);
        return 1;
    }
    SimirRunResult result;
    rc = simir_machine_run(machine, 100, &result);
    if (rc != SIMIR_OK || result.exit_code != 0 || result.traps != 0) {
        fprintf(stderr, "run failed: rc=%d exit=%d traps=%llu\n", rc,
                result.exit_code, (unsigned long long)result.traps);
        simir_machine_free(machine);
        free(elf);
        return 1;
    }
    size_t ckpt_len = 0;
    if (simir_machine_checkpoint_save(machine, NULL, 0, &ckpt_len) != SIMIR_ERR_BUFFER ||
        ckpt_len == 0) {
        fprintf(stderr, "checkpoint size probe failed\n");
        simir_machine_free(machine);
        free(elf);
        return 1;
    }
    unsigned char *ckpt = (unsigned char *)malloc(ckpt_len);
    if (!ckpt) {
        simir_machine_free(machine);
        free(elf);
        return 1;
    }
    if (simir_machine_checkpoint_save(machine, ckpt, ckpt_len, &ckpt_len) != SIMIR_OK) {
        fprintf(stderr, "checkpoint save failed\n");
        free(ckpt);
        simir_machine_free(machine);
        free(elf);
        return 1;
    }
    SimirMachine *restored = NULL;
    rc = simir_machine_new((const uint8_t *)board, strlen(board), elf, elf_len, 1, &restored);
    if (rc != SIMIR_OK || !restored) {
        fprintf(stderr, "restored machine_new failed: %d\n", rc);
        return 1;
    }
    if (simir_machine_checkpoint_restore(restored, ckpt, ckpt_len) != SIMIR_OK) {
        fprintf(stderr, "checkpoint restore failed\n");
        return 1;
    }
    SimirRunResult restored_result;
    rc = simir_machine_run(restored, 0, &restored_result);
    if (rc != SIMIR_OK || restored_result.steps != result.steps ||
        restored_result.traps != result.traps) {
        fprintf(stderr, "restored result mismatch\n");
        return 1;
    }
    SimirMachine *bad = NULL;
    rc = simir_machine_new((const uint8_t *)board, strlen(board), NULL, 0, 1, &bad);
    if (rc != SIMIR_ERR_NULL) {
        fprintf(stderr, "expected null rejection, got %d\n", rc);
        return 1;
    }
    simir_machine_free(NULL);
    simir_machine_free(machine);
    simir_machine_free(restored);
    free(elf);
    printf("simir ffi fixture ok: steps=%llu checkpoint=%zu\n",
           (unsigned long long)result.steps, ckpt_len);
    free(ckpt);
    return 0;
}
