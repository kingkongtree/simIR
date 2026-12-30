/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */
/* Freestanding Linux guest BERT encoder: linear GEMMs through AME FP32 16x16 tiles,
 * embeddings/LayerNorm/GELU/residual/pooler through RVV intrinsics. */

#include <stdint.h>
#include <riscv_vector.h>

typedef uint8_t u8;
typedef int32_t i32;
typedef uint32_t u32;
typedef uint64_t u64;

#define V 128
#define D 128
#define T 32
#define L 4
#define H 4
#define HD 32
#define FF 256

#define PROG_MAX (3u * 1024u * 1024u)

static u8 g_prog[PROG_MAX] __attribute__((aligned(64)));
static float g_x[T * D] __attribute__((aligned(64)));
static float g_tmp[T * D] __attribute__((aligned(64)));
static float g_qkv[T * 3 * D] __attribute__((aligned(64)));
static float g_qh[T * HD] __attribute__((aligned(64)));
static float g_kh[T * HD] __attribute__((aligned(64)));
static float g_vh[T * HD] __attribute__((aligned(64)));
static float g_scores[T * T] __attribute__((aligned(64)));
static float g_ctx[T * D] __attribute__((aligned(64)));
static float g_packA[16 * FF] __attribute__((aligned(64)));
static float g_packB[T * HD] __attribute__((aligned(64)));
static float g_c[256] __attribute__((aligned(64)));
static float g_tmpff[T * FF] __attribute__((aligned(64)));
static float g_poolA[16 * D] __attribute__((aligned(64)));
static float g_poolY[16 * D] __attribute__((aligned(64)));
static float g_out[D] __attribute__((aligned(64)));
static char g_hexbuf[D * 8 + 16];
static u64 g_ame_tiles;
static u64 g_rvv_ops;

static long sys6(long n, long a0, long a1, long a2, long a3, long a4, long a5) {
    register long r0 __asm__("a0") = a0;
    register long r1 __asm__("a1") = a1;
    register long r2 __asm__("a2") = a2;
    register long r3 __asm__("a3") = a3;
    register long r4 __asm__("a4") = a4;
    register long r5 __asm__("a5") = a5;
    register long r7 __asm__("a7") = n;
    __asm__ volatile("ecall"
                     : "+r"(r0)
                     : "r"(r1), "r"(r2), "r"(r3), "r"(r4), "r"(r5), "r"(r7)
                     : "memory");
    return r0;
}

void *memcpy(void *dst, const void *src, unsigned long n) {
    u8 *d = (u8 *)dst;
    const u8 *s = (const u8 *)src;
    while (n--) *d++ = *s++;
    return dst;
}

void *memset(void *dst, int c, unsigned long n) {
    u8 *d = (u8 *)dst;
    while (n--) *d++ = (u8)c;
    return dst;
}

static void put_str(const char *s) {
    unsigned long n = 0;
    while (s[n]) n++;
    sys6(64, 1, (long)s, (long)n, 0, 0, 0);
}

static void put_hex64(u64 v) {
    char b[16];
    static const char d[] = "0123456789abcdef";
    for (int i = 15; i >= 0; i--) { b[i] = d[v & 0xf]; v >>= 4; }
    sys6(64, 1, (long)b, 16, 0, 0, 0);
}

static inline u32 rd32(const u8 *p) {
    return (u32)p[0] | ((u32)p[1] << 8) | ((u32)p[2] << 16) | ((u32)p[3] << 24);
}

static float sqrt_f(float x) {
    float y;
    __asm__("fsqrt.s %0, %1" : "=f"(y) : "f"(x));
    return y;
}

static float yexpf(float x) {
    if (x > 88.722839f) return 3.402823466e38f;
    if (x < -103.972077f) return 0.0f;
    float fx = x * 1.4426950408889634f;
    i32 k = (i32)(fx + (fx >= 0.0f ? 0.5f : -0.5f));
    float r = x - (float)k * 0.6931471805599453f;
    float p = 1.0f / 720.0f;
    p = p * r + 1.0f / 120.0f;
    p = p * r + 1.0f / 24.0f;
    p = p * r + 1.0f / 6.0f;
    p = p * r + 0.5f;
    p = p * r + 1.0f;
    p = p * r + 1.0f;
    i32 e = k + 127;
    if (e <= 0) return 0.0f;
    if (e >= 255) return 3.402823466e38f;
    union { u32 u; float f; } scale;
    scale.u = (u32)e << 23;
    return p * scale.f;
}

static float tanh_f(float x) {
    if (x > 9.0f) return 1.0f;
    if (x < -9.0f) return -1.0f;
    float e = yexpf(2.0f * x);
    return (e - 1.0f) / (e + 1.0f);
}

static float gelu_tanh(float x) {
    float inner = 0.7978845608028654f * (x + 0.044715f * x * x * x);
    return 0.5f * x * (1.0f + tanh_f(inner));
}

/* ---- RVV helpers ---- */

static inline void rvv_copy(float *dst, const float *src, int n) {
    for (int i = 0; i < n; i += 4) {
        vfloat32m1_t v = __riscv_vle32_v_f32m1(src + i, 4);
        __riscv_vse32_v_f32m1(dst + i, v, 4);
        g_rvv_ops += 2;
    }
}

static inline void rvv_zero(float *dst, int n) {
    vfloat32m1_t z = __riscv_vfmv_v_f_f32m1(0.0f, 4);
    for (int i = 0; i < n; i += 4) {
        __riscv_vse32_v_f32m1(dst + i, z, 4);
        g_rvv_ops += 1;
    }
}

static inline void rvv_copy_strided(float *dst, int dst_stride, const float *src, int src_stride,
                                    int rows, int cols) {
    for (int r = 0; r < rows; r++) {
        const float *s = src + r * src_stride;
        float *d = dst + r * dst_stride;
        for (int c = 0; c < cols; c += 4) {
            vfloat32m1_t v = __riscv_vle32_v_f32m1(s + c, 4);
            __riscv_vse32_v_f32m1(d + c, v, 4);
            g_rvv_ops += 2;
        }
    }
}

static void layer_norm(const float *x, const float *w, const float *b, float *out) {
    const float eps = 1e-5f;
    for (int r = 0; r < T; r++) {
        const float *row = x + r * D;
        float *orow = out + r * D;
        vfloat32m1_t sum = __riscv_vfmv_v_f_f32m1(0.0f, 4);
        for (int k = 0; k < D; k += 4) {
            sum = __riscv_vfadd_vv_f32m1(sum, __riscv_vle32_v_f32m1(row + k, 4), 4);
            g_rvv_ops += 2;
        }
        float s4[4];
        __riscv_vse32_v_f32m1(s4, sum, 4);
        float mean = (s4[0] + s4[1] + s4[2] + s4[3]) / (float)D;
        vfloat32m1_t meanv = __riscv_vfmv_v_f_f32m1(mean, 4);
        vfloat32m1_t var = __riscv_vfmv_v_f_f32m1(0.0f, 4);
        for (int k = 0; k < D; k += 4) {
            vfloat32m1_t v = __riscv_vle32_v_f32m1(row + k, 4);
            vfloat32m1_t d = __riscv_vfsub_vv_f32m1(v, meanv, 4);
            var = __riscv_vfadd_vv_f32m1(var, __riscv_vfmul_vv_f32m1(d, d, 4), 4);
            g_rvv_ops += 4;
        }
        __riscv_vse32_v_f32m1(s4, var, 4);
        float variance = (s4[0] + s4[1] + s4[2] + s4[3]) / (float)D;
        float inv = 1.0f / sqrt_f(variance + eps);
        vfloat32m1_t invv = __riscv_vfmv_v_f_f32m1(inv, 4);
        for (int k = 0; k < D; k += 4) {
            vfloat32m1_t v = __riscv_vle32_v_f32m1(row + k, 4);
            vfloat32m1_t wv = __riscv_vle32_v_f32m1(w + k, 4);
            vfloat32m1_t bv = __riscv_vle32_v_f32m1(b + k, 4);
            vfloat32m1_t d = __riscv_vfsub_vv_f32m1(v, meanv, 4);
            vfloat32m1_t n = __riscv_vfmul_vv_f32m1(d, invv, 4);
            n = __riscv_vfmul_vv_f32m1(n, wv, 4);
            n = __riscv_vfadd_vv_f32m1(n, bv, 4);
            __riscv_vse32_v_f32m1(orow + k, n, 4);
            g_rvv_ops += 8;
        }
    }
}

/* Pack row-major X [M,K] into AME 16x16 A tiles (mt,kt) row-major per tile. */
static void pack_a(const float *x, int M, int K, float *packed) {
    int mt_n = M / 16;
    int kt_n = K / 16;
    float *dst = packed;
    for (int mt = 0; mt < mt_n; mt++) {
        for (int kt = 0; kt < kt_n; kt++) {
            for (int r = 0; r < 16; r++) {
                const float *s = x + (mt * 16 + r) * K + kt * 16;
                float *d = dst + r * 16;
                vfloat32m1_t v0 = __riscv_vle32_v_f32m1(s + 0, 4);
                vfloat32m1_t v1 = __riscv_vle32_v_f32m1(s + 4, 4);
                vfloat32m1_t v2 = __riscv_vle32_v_f32m1(s + 8, 4);
                vfloat32m1_t v3 = __riscv_vle32_v_f32m1(s + 12, 4);
                __riscv_vse32_v_f32m1(d + 0, v0, 4);
                __riscv_vse32_v_f32m1(d + 4, v1, 4);
                __riscv_vse32_v_f32m1(d + 8, v2, 4);
                __riscv_vse32_v_f32m1(d + 12, v3, 4);
                g_rvv_ops += 8;
            }
            dst += 256;
        }
    }
}

/* ---- AME helpers (FP32 16x16, descriptor 0x20300120) ---- */

static inline void ame_acquire_enable(void) {
    __asm__ volatile(
        "mv s0, %[a]\n"
        "mv s1, %[b]\n"
        "mv s2, %[c]\n"
        ".word 0xa490002b\n" // ame.acquire x0, x0
        "li t0, 0x20300120\n"
        ".word 0xa232802b\n" // msettyp m0, t0
        ".word 0xa232822b\n" // msettyp m4, t0
        ".word 0xa232842b\n" // msettyp m8, t0
        ".word 0xa212802b\n" // asettyp ad0, t0
        :
        : [a] "r"(g_packA), [b] "r"(g_packB), [c] "r"(g_c)
        : "s0", "s1", "s2", "t0", "memory");
}

static inline void ame_release(void) {
    __asm__ volatile(".word 0xa4a0002b\n" ::: "memory");
}

static inline void ame_zero(void) {
    __asm__ volatile(
        "mv s2, %[p]\n"
        ".word 0xa600002b\n" // mzero.2d.acc acc0
        :
        : [p] "r"(&g_c[0])
        : "s2", "memory");
}

static inline void ame_load_ab(const float *a, const float *b) {
    __asm__ volatile(
        "mv s0, %[a]\n"
        "mv s1, %[b]\n"
        ".word 0xa384002b\n" // mls.rm m0, s0 (A group)
        ".word 0xa384822b\n" // mls.rm m4, s1 (B group)
        ".word 0x9440002b\n" // mmulacc.2d acc0, m0, m4
        :
        : [a] "r"(a), [b] "r"(b)
        : "s0", "s1", "memory");
    g_ame_tiles++;
}

static inline void ame_store(float *c) {
    __asm__ volatile(
        "mv s2, %[c]\n"
        ".word 0xa3c0042b\n" // mmov.m.a m8, acc0
        ".word 0xa3b9042b\n" // mss.rm m8, s2
        :
        : [c] "r"(c)
        : "s2", "memory");
}

enum {
    EPI_NONE = 0,
    EPI_BIAS = 1,
    EPI_GELU = 2,
    EPI_RESID = 3,
};

static void gemm_apacked(const float *apacked, int mt_n, int kt_n, int nt_n, const float *bpacked,
                         int N, const float *bias, const float *residual, float *out, int epi) {
    for (int mt = 0; mt < mt_n; mt++) {
        for (int nt = 0; nt < nt_n; nt++) {
            ame_zero();
            for (int kt = 0; kt < kt_n; kt++) {
                ame_load_ab(apacked + (mt * kt_n + kt) * 256,
                            bpacked + (nt * kt_n + kt) * 256);
            }
            ame_store(g_c);
            for (int r = 0; r < 16; r++) {
                float *orow = out + (mt * 16 + r) * N + nt * 16;
                const float *crow = g_c + r * 16;
                const float *brow = bias ? bias + nt * 16 : 0;
                const float *rrow = residual ? residual + (mt * 16 + r) * N + nt * 16 : 0;
                for (int c = 0; c < 16; c += 4) {
                    vfloat32m1_t v = __riscv_vle32_v_f32m1(crow + c, 4);
                    if (brow) v = __riscv_vfadd_vv_f32m1(v, __riscv_vle32_v_f32m1(brow + c, 4), 4);
                    if (rrow) v = __riscv_vfadd_vv_f32m1(v, __riscv_vle32_v_f32m1(rrow + c, 4), 4);
                    __riscv_vse32_v_f32m1(orow + c, v, 4);
                    g_rvv_ops += 3;
                    if (brow) g_rvv_ops += 2;
                    if (rrow) g_rvv_ops += 2;
                }
                if (epi == EPI_GELU) {
                    for (int c = 0; c < 16; c++) orow[c] = gelu_tanh(orow[c]);
                }
            }
        }
    }
}

/* Runtime B packing from K^T for attention scores: B = K^T, K is [T][HD]. */
static void pack_b_k_transpose(const float *k, float *bp) {
    int nt_n = T / 16, kt_n = HD / 16;
    for (int nt = 0; nt < nt_n; nt++) {
        for (int kt = 0; kt < kt_n; kt++) {
            float *tile = bp + (nt * kt_n + kt) * 256;
            for (int ki = 0; ki < 16; ki++) {
                for (int ni = 0; ni < 16; ni++) {
                    tile[ki * 16 + ni] = k[(nt * 16 + ni) * HD + kt * 16 + ki];
                }
            }
        }
    }
}

/* Runtime B packing from V for attention context: B = V, V is [T][HD]. */
static void pack_b_v(const float *v, float *bp) {
    int nt_n = HD / 16, kt_n = T / 16;
    for (int nt = 0; nt < nt_n; nt++) {
        for (int kt = 0; kt < kt_n; kt++) {
            float *tile = bp + (nt * kt_n + kt) * 256;
            for (int ki = 0; ki < 16; ki++) {
                const float *s = v + (kt * 16 + ki) * HD + nt * 16;
                float *d = tile + ki * 16;
                vfloat32m1_t v0 = __riscv_vle32_v_f32m1(s + 0, 4);
                vfloat32m1_t v1 = __riscv_vle32_v_f32m1(s + 4, 4);
                vfloat32m1_t v2 = __riscv_vle32_v_f32m1(s + 8, 4);
                vfloat32m1_t v3 = __riscv_vle32_v_f32m1(s + 12, 4);
                __riscv_vse32_v_f32m1(d + 0, v0, 4);
                __riscv_vse32_v_f32m1(d + 4, v1, 4);
                __riscv_vse32_v_f32m1(d + 8, v2, 4);
                __riscv_vse32_v_f32m1(d + 12, v3, 4);
                g_rvv_ops += 8;
            }
        }
    }
}

static void softmax_rows(float *s, int rows, int cols) {
    const float scale = 0.17677669529663687f;
    for (int r = 0; r < rows; r++) {
        float *row = s + r * cols;
        float max = row[0] * scale;
        for (int c = 1; c < cols; c++) {
            float v = row[c] * scale;
            if (v > max) max = v;
        }
        float sum = 0.0f;
        for (int c = 0; c < cols; c++) {
            float e = yexpf(row[c] * scale - max);
            row[c] = e;
            sum += e;
        }
        vfloat32m1_t inv = __riscv_vfmv_v_f_f32m1(1.0f / sum, 4);
        for (int c = 0; c < cols; c += 4) {
            vfloat32m1_t v = __riscv_vle32_v_f32m1(row + c, 4);
            __riscv_vse32_v_f32m1(row + c, __riscv_vfmul_vv_f32m1(v, inv, 4), 4);
            g_rvv_ops += 3;
        }
    }
}

static u64 fnv_bytes(const void *ptr, int n, u64 h) {
    const u8 *p = (const u8 *)ptr;
    for (int i = 0; i < n; i++) { h ^= p[i]; h *= 0x100000001b3ULL; }
    return h;
}

int main(int argc, char **argv) {
    (void)argc; (void)argv;
    long fd = sys6(56, -100, (long)"/data/bert.prog", 0, 0, 0, 0);
    if (fd < 0) { put_str("BERT_OPEN_FAIL\n"); return 2; }
    long total = 0;
    for (;;) {
        long n = sys6(63, fd, (long)(g_prog + total), (long)(PROG_MAX - (u32)total), 0, 0, 0);
        if (n <= 0) break;
        total += n;
        if ((u32)total >= PROG_MAX) break;
    }
    sys6(57, fd, 0, 0, 0, 0, 0);
    if (total < 180 || g_prog[0] != 'B' || g_prog[7] != 'P') {
        put_str("BERT_BAD_PROG\n");
        return 2;
    }
    const u32 *h = (const u32 *)(g_prog + 8);
    if (h[0] != 1 || (int)h[1] != V || (int)h[2] != D || (int)h[3] != T || (int)h[4] != L ||
        (int)h[5] != H || (int)h[6] != HD || (int)h[7] != FF) {
        put_str("BERT_BAD_HDR\n");
        return 2;
    }
    const u32 *ids32 = (const u32 *)(g_prog + 8 + 40);
    const u32 *nfl = (const u32 *)(g_prog + 8 + 40 + T * 4);
    const float *w = (const float *)(nfl + 1);
    (void)nfl;
    put_str("SIMIR_BERT_BEGIN\n");

    ame_acquire_enable();
    g_ame_tiles = 0;
    g_rvv_ops = 0;

    const float *token_emb = w; w += V * D;
    const float *pos_emb = w; w += T * D;
    const float *type_row0 = w; w += D;
    const float *emb_ln_w = w; w += D;
    const float *emb_ln_b = w; w += D;

    /* Embedding lookup + positional/type addition using RVV. */
    for (int t = 0; t < T; t++) {
        int id = (int)ids32[t];
        const float *te = token_emb + id * D;
        const float *pe = pos_emb + t * D;
        float *xrow = g_x + t * D;
        for (int d = 0; d < D; d += 4) {
            vfloat32m1_t a = __riscv_vle32_v_f32m1(te + d, 4);
            vfloat32m1_t b = __riscv_vle32_v_f32m1(pe + d, 4);
            vfloat32m1_t c = __riscv_vle32_v_f32m1(type_row0 + d, 4);
            vfloat32m1_t s = __riscv_vfadd_vv_f32m1(__riscv_vfadd_vv_f32m1(a, b, 4), c, 4);
            __riscv_vse32_v_f32m1(xrow + d, s, 4);
            g_rvv_ops += 6;
        }
    }
    layer_norm(g_x, emb_ln_w, emb_ln_b, g_tmp);
    rvv_copy(g_x, g_tmp, T * D);

    for (int layer = 0; layer < L; layer++) {
        const float *ln1_w = w; w += D;
        const float *ln1_b = w; w += D;
        const float *qkv_b = w; w += 3 * D;
        const float *out_b = w; w += D;
        const float *ln2_w = w; w += D;
        const float *ln2_b = w; w += D;
        const float *fc1_b = w; w += FF;
        const float *fc2_b = w; w += D;
        const float *qkv_w = w; w += (3 * D) * D;
        const float *out_w = w; w += D * D;
        const float *fc1_w = w; w += FF * D;
        const float *fc2_w = w; w += D * FF;

        /* LayerNorm1 -> QKV linear via AME. */
        layer_norm(g_x, ln1_w, ln1_b, g_tmp);
        pack_a(g_tmp, T, D, g_packA);
        gemm_apacked(g_packA, T / 16, D / 16, (3 * D) / 16, qkv_w, 3 * D, qkv_b, 0, g_qkv,
                     EPI_BIAS);

        /* Multi-head self-attention. */
        rvv_zero(g_ctx, T * D);
        for (int hd = 0; hd < H; hd++) {
            rvv_copy_strided(g_qh, HD, g_qkv + hd * HD, 3 * D, T, HD);
            rvv_copy_strided(g_kh, HD, g_qkv + D + hd * HD, 3 * D, T, HD);
            rvv_copy_strided(g_vh, HD, g_qkv + 2 * D + hd * HD, 3 * D, T, HD);

            /* scores = Q * K^T (AME FP32) */
            pack_a(g_qh, T, HD, g_packA);
            pack_b_k_transpose(g_kh, g_packB);
            gemm_apacked(g_packA, T / 16, HD / 16, T / 16, g_packB, T, 0, 0, g_scores, EPI_NONE);
            softmax_rows(g_scores, T, T);

            /* ctx = probs * V (AME FP32) */
            pack_a(g_scores, T, T, g_packA);
            pack_b_v(g_vh, g_packB);
            gemm_apacked(g_packA, T / 16, T / 16, HD / 16, g_packB, HD, 0, 0, g_qh, EPI_NONE);
            rvv_copy_strided(g_ctx + hd * HD, D, g_qh, HD, T, HD);
        }

        /* Attention output projection + residual into g_x. */
        pack_a(g_ctx, T, D, g_packA);
        gemm_apacked(g_packA, T / 16, D / 16, D / 16, out_w, D, out_b, g_x, g_x, EPI_RESID);

        /* FFN: LN2 -> fc1 + tanh GELU -> fc2 + residual. */
        layer_norm(g_x, ln2_w, ln2_b, g_tmp);
        pack_a(g_tmp, T, D, g_packA);
        gemm_apacked(g_packA, T / 16, D / 16, FF / 16, fc1_w, FF, fc1_b, 0, g_tmpff, EPI_GELU);
        pack_a(g_tmpff, T, FF, g_packA);
        gemm_apacked(g_packA, T / 16, FF / 16, D / 16, fc2_w, D, fc2_b, g_x, g_x, EPI_RESID);
    }

    const float *pooler_w = w; w += D * D;
    const float *pooler_b = w; w += D;

    /* Pooler on [CLS] token via AME padded to one 16-row tile. */
    rvv_zero(g_poolA, 16 * D);
    rvv_copy(g_poolA, g_x, D);
    pack_a(g_poolA, 16, D, g_packA);
    gemm_apacked(g_packA, 1, D / 16, D / 16, pooler_w, D, pooler_b, 0, g_poolY, EPI_BIAS);
    for (int i = 0; i < D; i++) g_out[i] = tanh_f(g_poolY[i]);

    ame_release();

    static const char hexd[] = "0123456789abcdef";
    for (int i = 0; i < D; i++) {
        u32 bits;
        __asm__ volatile("" : "=r"(bits) : "0"(*(u32 *)&g_out[i]));
        for (int j = 0; j < 8; j++) g_hexbuf[i * 8 + j] = hexd[(bits >> (28 - 4 * j)) & 0xf];
    }
    put_str("BERT_OUT_BEGIN\n");
    sys6(64, 1, (long)g_hexbuf, D * 8, 0, 0, 0);
    put_str("\nBERT_OUT_END\n");
    u64 ck = 0xcbf29ce484222325ULL;
    ck = fnv_bytes(g_out, D * 4, ck);
    put_str("SIMIR_BERT_FNV=0x");
    put_hex64(ck);
    put_str("\nSIMIR_WORKLOAD_DONE bert checksum=0x");
    put_hex64(ck);
    put_str("\nSIMIR_BERT_AME_MMULACC=");
    put_hex64(g_ame_tiles);
    put_str("\nSIMIR_BERT_RVV_OPS=");
    put_hex64(g_rvv_ops);
    put_str("\nSIMIR_BERT_OK\n");
    for (;;) __asm__ volatile("" ::: "memory");
}
