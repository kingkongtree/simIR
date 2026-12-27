/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

#ifndef SIMIR_FFI_H
#define SIMIR_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SIMIR_ABI_VERSION 1u

enum simir_status {
    SIMIR_OK = 0,
    SIMIR_ERR_NULL = -1,
    SIMIR_ERR_ARG = -2,
    SIMIR_ERR_LOAD = -3,
    SIMIR_ERR_CHECKPOINT = -4,
    SIMIR_ERR_PANIC = -5,
    SIMIR_ERR_BUFFER = -6,
    SIMIR_ERR_BOARD = -7
};

/* Opaque handle: internal Rust layouts never cross this boundary. */
typedef struct SimirMachine SimirMachine;

typedef struct SimirRunResult {
    int32_t exit_code; /* -1 means no test-exit observed */
    uint64_t steps;
    uint64_t traps;
} SimirRunResult;

uint32_t simir_abi_version(void);

int32_t simir_machine_new(const uint8_t *board_name, size_t board_name_len,
                          const uint8_t *elf, size_t elf_len, uint32_t harts,
                          SimirMachine **out);

void simir_machine_free(SimirMachine *machine);

int32_t simir_machine_run(SimirMachine *machine, uint64_t max_steps,
                          SimirRunResult *out);

int32_t simir_machine_checkpoint_save(SimirMachine *machine, uint8_t *buffer,
                                      size_t capacity, size_t *out_len);

int32_t simir_machine_checkpoint_restore(SimirMachine *machine,
                                         const uint8_t *data, size_t len);

#ifdef __cplusplus
}
#endif

#endif /* SIMIR_FFI_H */
