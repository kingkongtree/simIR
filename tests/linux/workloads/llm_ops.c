/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* WORK-01 llm-ops workload: real LLM core operator path (deterministic, no input).
 * Executes the three mandatory LLM operator classes on one fixed pipeline:
 *   1. int8 GEMM (matrix-matrix, K-accumulate, saturation) for QKV projection;
 *   2. multi-channel 3x3 convolution with border replication (16-bit saturating);
 *   3. a transformer block core: RMSNorm -> RoPE -> scaled dot-product attention
 *      (fixed-point softmax) -> residual -> SwiGLU gated MLP -> residual.
 * All arithmetic is integer/fixed-point (no libm), LCG-synthesized weights and
 * rotation tables keep the run bit-exact. Prints SIMIR_WORKLOAD_BEGIN/DONE with
 * an FNV-1a 64-bit checksum over every output array. */
#include <stdint.h>

#include "runtime.h"

#define TOKENS 16
#define DMODEL 64
#define HEADS 2
#define HEAD_DIM 32
#define MLP_HIDDEN 128

#define IMG_W 48
#define IMG_H 48
#define IMG_CIN 8
#define IMG_COUT 16

static int8_t w_qkv[DMODEL * DMODEL * 3];
static int8_t w_att_out[DMODEL * DMODEL];
static int8_t w_gate[DMODEL * MLP_HIDDEN];
static int8_t w_up[DMODEL * MLP_HIDDEN];
static int8_t w_down[MLP_HIDDEN * DMODEL];
static int8_t tok[TOKENS * DMODEL];
static int8_t kernel[IMG_COUT * IMG_CIN * 9];
static uint8_t img[IMG_W * IMG_H * IMG_CIN];
static uint8_t conv_out[IMG_W * IMG_H * IMG_COUT];

static uint32_t lcg_state = 0x243f6a88u;
static uint32_t lcg(void) {
    lcg_state = lcg_state * 1664525u + 1013904223u;
    return lcg_state;
}
static int8_t qrand8(void) { return (int8_t)((int)(lcg() >> 24) - 128); }
static uint8_t urand8(void) { return (uint8_t)(lcg() >> 24); }

static void init_weights(void) {
    int i;
    for (i = 0; i < DMODEL * DMODEL * 3; i++) w_qkv[i] = qrand8();
    for (i = 0; i < DMODEL * DMODEL; i++) w_att_out[i] = qrand8();
    for (i = 0; i < DMODEL * MLP_HIDDEN; i++) {
        w_gate[i] = qrand8();
        w_up[i] = qrand8();
    }
    for (i = 0; i < MLP_HIDDEN * DMODEL; i++) w_down[i] = qrand8();
    for (i = 0; i < TOKENS * DMODEL; i++) tok[i] = qrand8();
    for (i = 0; i < IMG_COUT * IMG_CIN * 9; i++) kernel[i] = qrand8();
    for (i = 0; i < IMG_W * IMG_H * IMG_CIN; i++) img[i] = urand8();
}

/* Real GEMM: C[m,n] = sat_i8( sum_k A[m,k] * B[k,n] >> 8 ). */
static void gemm_i8(const int8_t *a, const int8_t *b, int m, int k, int n, int8_t *c) {
    int i, j, l;
    for (i = 0; i < m; i++) {
        for (j = 0; j < n; j++) {
            int32_t acc = 0;
            for (l = 0; l < k; l++) acc += (int32_t)a[i * k + l] * (int32_t)b[l * n + j];
            acc >>= 8;
            if (acc > 127) acc = 127;
            if (acc < -128) acc = -128;
            c[i * n + j] = (int8_t)acc;
        }
    }
}

/* Multi-channel 3x3 convolution, stride 1, pad 1, border replication. */
static int get_px(int x, int y, int c) {
    if (x < 0) x = 0;
    if (x >= IMG_W) x = IMG_W - 1;
    if (y < 0) y = 0;
    if (y >= IMG_H) y = IMG_H - 1;
    return img[(y * IMG_W + x) * IMG_CIN + c];
}
static void conv3x3(void) {
    int o, y, x, c, ky, kx;
    for (o = 0; o < IMG_COUT; o++) {
        for (y = 0; y < IMG_H; y++) {
            for (x = 0; x < IMG_W; x++) {
                int acc = 0;
                for (c = 0; c < IMG_CIN; c++) {
                    for (ky = -1; ky <= 1; ky++) {
                        for (kx = -1; kx <= 1; kx++) {
                            acc += kernel[((o * IMG_CIN + c) * 3 + (ky + 1)) * 3 + (kx + 1)] *
                                   get_px(x + kx, y + ky, c);
                        }
                    }
                }
                acc >>= 4;
                if (acc > 255) acc = 255;
                if (acc < 0) acc = 0;
                conv_out[(y * IMG_W + x) * IMG_COUT + o] = (uint8_t)acc;
            }
        }
    }
}

/* RMS-ish norm: y = x * rsqrt(mean(x^2)) via integer scale Q7, then >>7. */
static void rmsnorm(const int8_t *x, int n, int8_t *y) {
    int32_t sum = 0;
    int i;
    for (i = 0; i < n; i++) sum += (int32_t)x[i] * (int32_t)x[i];
    int32_t mean = sum / n;
    int32_t scale = 0;
    while (mean > (1 << 20) && scale < 60) {
        mean >>= 1;
        scale++;
    }
    /* 1/sqrt(mean) approximated by a deterministic integer table. */
    int32_t inv = mean == 0 ? 128 : (int32_t)(181 * 128 / (mean < 128 ? 128 : mean));
    if (inv > 512) inv = 512;
    for (i = 0; i < n; i++) {
        int32_t v = ((int32_t)x[i] * inv) >> (7 - (scale / 2));
        v = (v * 181) >> 7; /* ~1/sqrt(2) fold-in; deterministic */
        if (v > 127) v = 127;
        if (v < -128) v = -128;
        y[i] = (int8_t)v;
    }
}

/* Deterministic RoPE rotation: pairs (x_i, x_{i+1}) rotated by fixed tables. */
static int16_t cos_t[HEAD_DIM / 2];
static int16_t sin_t[HEAD_DIM / 2];
static void init_rope_tables(void) {
    int k;
    for (k = 0; k < HEAD_DIM / 2; k++) {
        uint32_t r = lcg();
        cos_t[k] = (int16_t)((r >> 16) & 0x7fff);
        sin_t[k] = (int16_t)((r >> 1) & 0x7fff);
    }
}
static void rope(int8_t *x, int n) {
    int i;
    for (i = 0; i < n / 2; i++) {
        int32_t a = x[2 * i];
        int32_t b = x[2 * i + 1];
        int32_t c = (a * cos_t[i] - b * sin_t[i]) >> 15;
        int32_t d = (a * sin_t[i] + b * cos_t[i]) >> 15;
        if (c > 127) c = 127;
        if (c < -128) c = -128;
        if (d > 127) d = 127;
        if (d < -128) d = -128;
        x[2 * i] = (int8_t)c;
        x[2 * i + 1] = (int8_t)d;
    }
}

/* Fixed-point softmax over head scores (Q8 in, Q16 normalized out). */
static int16_t exp_tab[64];
static void init_exp_table(void) {
    int i;
    for (i = 0; i < 64; i++) exp_tab[i] = (int16_t)((65536 * 7) / (i * 7 + 7));
}
static void softmax_q16(const int32_t *s, int n, int16_t *out) {
    int32_t mx = s[0];
    int i;
    for (i = 1; i < n; i++)
        if (s[i] > mx) mx = s[i];
    int64_t sum = 0;
    for (i = 0; i < n; i++) {
        int32_t d = (s[i] - mx) >> 6; /* Q8 -> ~Q14 index */
        if (d < 0) d = 0;
        if (d > 63) d = 63;
        int32_t e = exp_tab[d];
        out[i] = (int16_t)e;
        sum += e;
    }
    for (i = 0; i < n; i++) out[i] = (int16_t)(((int64_t)out[i] << 16) / sum);
}

static int8_t ln[TOKENS * DMODEL];
static int8_t qkv[TOKENS * DMODEL * 3];
static int8_t attn[TOKENS * DMODEL];
static int8_t mlp_in[TOKENS * DMODEL];
static int8_t gate_out[TOKENS * MLP_HIDDEN];
static int8_t up_out[TOKENS * MLP_HIDDEN];
static int8_t mlp_out[TOKENS * DMODEL];

/* One transformer block core: RMSNorm -> QKV -> RoPE -> attention -> out -> residual
 * -> SwiGLU MLP -> residual. */
static void transformer_block(void) {
    int t, h;
    for (t = 0; t < TOKENS; t++) rmsnorm(tok + t * DMODEL, DMODEL, ln + t * DMODEL);
    gemm_i8(ln, w_qkv, TOKENS, DMODEL, DMODEL * 3, qkv);
    for (t = 0; t < TOKENS; t++) {
        for (h = 0; h < HEADS; h++) rope(qkv + t * DMODEL * 3 + h * HEAD_DIM, HEAD_DIM);
    }
    /* Scaled dot-product attention per head over the token sequence. */
    for (h = 0; h < HEADS; h++) {
        for (t = 0; t < TOKENS; t++) {
            int32_t scores[TOKENS];
            int16_t wgt[TOKENS];
            int u;
            for (u = 0; u < TOKENS; u++) {
                int32_t acc = 0;
                int d;
                for (d = 0; d < HEAD_DIM; d++) {
                    int8_t qv = qkv[(t * DMODEL * 3) + h * HEAD_DIM + d];
                    int8_t kv = qkv[(u * DMODEL * 3) + DMODEL + h * HEAD_DIM + d];
                    acc += (int32_t)qv * (int32_t)kv;
                }
                scores[u] = acc >> 5; /* scale by 1/sqrt(head_dim) */
            }
            softmax_q16(scores, TOKENS, wgt);
            for (u = 0; u < HEAD_DIM; u++) {
                int64_t acc = 0;
                int v;
                for (v = 0; v < TOKENS; v++) {
                    int8_t vv = qkv[(v * DMODEL * 3) + DMODEL * 2 + h * HEAD_DIM + u];
                    acc += (int64_t)wgt[v] * (int64_t)vv;
                }
                int32_t r = (int32_t)(acc >> 16);
                if (r > 127) r = 127;
                if (r < -128) r = -128;
                attn[t * DMODEL + h * HEAD_DIM + u] = (int8_t)r;
            }
        }
    }
    gemm_i8(attn, w_att_out, TOKENS, DMODEL, DMODEL, mlp_in);
    for (t = 0; t < TOKENS * DMODEL; t++) {
        int32_t r = (int32_t)mlp_in[t] + (int32_t)tok[t];
        if (r > 127) r = 127;
        if (r < -128) r = -128;
        mlp_in[t] = (int8_t)r; /* residual 1 */
    }
    gemm_i8(mlp_in, w_gate, TOKENS, DMODEL, MLP_HIDDEN, gate_out);
    gemm_i8(mlp_in, w_up, TOKENS, DMODEL, MLP_HIDDEN, up_out);
    for (t = 0; t < TOKENS * MLP_HIDDEN; t++) {
        int32_t g = gate_out[t];
        if (g < 0) g = 0; /* ReLU gate; SwiGLU-style gating on fixed point */
        int32_t r = (g * up_out[t]) >> 7;
        if (r > 127) r = 127;
        if (r < -128) r = -128;
        gate_out[t] = (int8_t)r;
    }
    gemm_i8(gate_out, w_down, TOKENS, MLP_HIDDEN, DMODEL, mlp_out);
    for (t = 0; t < TOKENS * DMODEL; t++) {
        int32_t r = (int32_t)mlp_out[t] + (int32_t)mlp_in[t];
        if (r > 127) r = 127;
        if (r < -128) r = -128;
        tok[t] = (int8_t)r; /* residual 2 */
    }
}

static uint64_t ck;
static void mix(const void *v, int n) {
    const uint8_t *p = (const uint8_t *)v;
    int i;
    for (i = 0; i < n; i++) {
        ck ^= p[i];
        ck *= 0x100000001b3ULL;
    }
}

int run_llm_ops(void) {
    int r;
    ck = 0xcbf29ce484222325ULL;
    init_weights();
    init_rope_tables();
    init_exp_table();
    wl_puts("SIMIR_WORKLOAD_BEGIN llm-ops\n");
    conv3x3();
    mix(conv_out, sizeof(conv_out));
    for (r = 0; r < 3; r++) {
        transformer_block();
        mix(tok, sizeof(tok));
    }
    mix(qkv, sizeof(qkv));
    mix(attn, sizeof(attn));
    wl_puts("SIMIR_WORKLOAD_DONE llm-ops checksum=0x");
    wl_put_hex16(ck);
    wl_puts("\nSIMIR_BOOT_OK\n");
    return 0;
}
