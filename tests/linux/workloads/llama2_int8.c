/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* WORK-01 llama2.c-style int8 inference workload (deterministic, no input).
 * Runs a tiny quantized transformer block: int8 embedding lookup, RMS-ish norm,
 * int8 matvec (int32 accumulate), SwiGLU-style gate/up, and a residual add.
 * Prints SIMIR_WORKLOAD_BEGIN/DONE markers with a 64-bit checksum. */
#include <stdint.h>

#include "runtime.h"

#define DIM 64
#define HIDDEN 128
#define TOKENS 24

static int8_t w_q[DIM * DIM];
static int8_t w_k[DIM * DIM];
static int8_t w_v[DIM * DIM];
static int8_t w_gate[DIM * HIDDEN];
static int8_t w_up[DIM * HIDDEN];
static int8_t w_down[HIDDEN * DIM];
static int8_t emb[TOKENS * DIM];

static uint32_t lcg_state = 0x12345678u;
static uint32_t lcg(void) {
    lcg_state = lcg_state * 1664525u + 1013904223u;
    return lcg_state;
}
static int8_t qrand(void) { return (int8_t)((int)(lcg() >> 24) - 128); }

static void init_weights(void) {
    int i;
    for (i = 0; i < DIM * DIM; i++) {
        w_q[i] = qrand();
        w_k[i] = qrand();
        w_v[i] = qrand();
    }
    for (i = 0; i < DIM * HIDDEN; i++) {
        w_gate[i] = qrand();
        w_up[i] = qrand();
    }
    for (i = 0; i < HIDDEN * DIM; i++) w_down[i] = qrand();
    for (i = 0; i < TOKENS * DIM; i++) emb[i] = qrand();
}

/* y[out] = clamp_i8((sum_i w[out*in+i] * x[i]) >> 8) */
static void matvec_i8(const int8_t *w, const int8_t *x, int in, int out, int8_t *y) {
    int o, i;
    for (o = 0; o < out; o++) {
        int32_t acc = 0;
        const int8_t *row = w + o * in;
        for (i = 0; i < in; i++) acc += (int32_t)row[i] * (int32_t)x[i];
        acc >>= 8;
        if (acc > 127) acc = 127;
        if (acc < -128) acc = -128;
        y[o] = (int8_t)acc;
    }
}

static uint64_t checksum_state;
static void mix(const int8_t *v, int n) {
    int i;
    for (i = 0; i < n; i++) {
        checksum_state ^= (uint8_t)v[i];
        checksum_state *= 0x100000001b3ULL;
    }
}

int run_llama2_int8(void) {
    static int8_t x[DIM], q[DIM], k[DIM], v[DIM], gate[HIDDEN], up[HIDDEN], y[DIM];
    static int8_t res[DIM];
    int t, i;
    init_weights();
    checksum_state = 0xcbf29ce484222325ULL;
    for (i = 0; i < DIM; i++) res[i] = 0;
    for (t = 0; t < TOKENS; t++) {
        const int8_t *tok = emb + (t * 7) % TOKENS * DIM;
        for (i = 0; i < DIM; i++) x[i] = (int8_t)(tok[i] + res[i] / 4);
        matvec_i8(w_q, x, DIM, DIM, q);
        matvec_i8(w_k, x, DIM, DIM, k);
        matvec_i8(w_v, x, DIM, DIM, v);
        matvec_i8(w_gate, q, DIM, HIDDEN, gate);
        matvec_i8(w_up, k, DIM, HIDDEN, up);
        for (i = 0; i < HIDDEN; i++) {
            int16_t g = (int16_t)gate[i];
            int16_t u = (int16_t)up[i];
            int16_t s = (int16_t)((g > 0 ? g : 0) * (u > 0 ? u : 0) >> 6);
            gate[i] = (int8_t)(s > 127 ? 127 : (s < -128 ? -128 : s));
        }
        matvec_i8(w_down, gate, HIDDEN, DIM, y);
        for (i = 0; i < DIM; i++) {
            int16_t r = (int16_t)res[i] + (int16_t)y[i] + (int16_t)v[i] / 8;
            res[i] = (int8_t)(r > 127 ? 127 : (r < -128 ? -128 : r));
        }
        mix(res, DIM);
    }
    wl_puts("SIMIR_WORKLOAD_BEGIN llama2-int8\n");
    wl_puts("SIMIR_WORKLOAD_DONE llama2-int8 checksum=0x");
    wl_put_hex16(checksum_state);
    wl_puts("\nSIMIR_BOOT_OK\n");
    return 0;
}
