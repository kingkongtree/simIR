/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */
/* Deterministic freestanding YOLOv8n float32 guest for the real-Linux YOLO gate.
 * Convolutions run through AME FP32 16x16 tiles (weights pre-packed in the program);
 * elementwise/reformat ops and im2col tile copies use RVV intrinsics. */

#include <stdint.h>
#include <riscv_vector.h>

typedef unsigned char u8;
typedef unsigned int u32;
typedef unsigned long long u64;
typedef int i32;

#define MAX_PROG_BYTES (20u * 1024u * 1024u)
#define ARENA_FLOATS (2u * 1024u * 1024u)
#define PACKA_FLOATS (65536u)

#define OP_CONV 1
#define OP_SIGMOID 2
#define OP_BINARY 3
#define OP_SPLIT2 4
#define OP_CONCAT 5
#define OP_MAXPOOL 6
#define OP_RESIZE 7
#define OP_TRANSPOSE 8
#define OP_SOFTMAX 9
#define OP_SLICE 10

static u8 g_prog[MAX_PROG_BYTES] __attribute__((aligned(8)));
static float g_arena[ARENA_FLOATS] __attribute__((aligned(8)));
static float g_packA[PACKA_FLOATS] __attribute__((aligned(64)));
static float g_c[256] __attribute__((aligned(64)));
static char g_outbuf[70000];
static u32 g_ame_tiles;
static u32 g_rvv_ops;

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
    char buf[16];
    static const char digits[] = "0123456789abcdef";
    for (int i = 15; i >= 0; i--) {
        buf[i] = digits[v & 0xf];
        v >>= 4;
    }
    sys6(64, 1, (long)buf, 16, 0, 0, 0);
}

static inline u32 rd32(const u8 *p) {
    return (u32)p[0] | ((u32)p[1] << 8) | ((u32)p[2] << 16) | ((u32)p[3] << 24);
}

static inline const u32 *tensor_entry(const u8 *prog, u32 id) {
    return (const u32 *)(prog + 40) + (unsigned long)id * 4u;
}

static inline const float *tptr(const u8 *prog, const float *blob, const float *arena, u32 id) {
    const u32 *t = tensor_entry(prog, id);
    if (t[3] & 1u) return blob + t[2];
    return arena + t[1];
}

static inline float *tptr_mut(const u8 *prog, float *arena, u32 id) {
    const u32 *t = tensor_entry(prog, id);
    return arena + t[1];
}

/* Deterministic single-precision exp without libm. */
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

/* ---- RVV helpers ---- */

static void copy_f32(float *dst, const float *src, u32 n) {
    u32 i = 0;
    for (; i + 4 <= n; i += 4) {
        vfloat32m1_t v = __riscv_vle32_v_f32m1(src + i, 4);
        __riscv_vse32_v_f32m1(dst + i, v, 4);
        g_rvv_ops += 2;
    }
    for (; i < n; i++) dst[i] = src[i];
}

static void zero_row16(float *dst) {
    vfloat32m1_t z = __riscv_vfmv_v_f_f32m1(0.0f, 4);
    __riscv_vse32_v_f32m1(dst + 0, z, 4);
    __riscv_vse32_v_f32m1(dst + 4, z, 4);
    __riscv_vse32_v_f32m1(dst + 8, z, 4);
    __riscv_vse32_v_f32m1(dst + 12, z, 4);
    g_rvv_ops += 4;
}

static void binary_vec(float *o, const float *a, const float *b, u32 n, int sub) {
    u32 i = 0;
    for (; i + 4 <= n; i += 4) {
        vfloat32m1_t va = __riscv_vle32_v_f32m1(a + i, 4);
        vfloat32m1_t vb = __riscv_vle32_v_f32m1(b + i, 4);
        vfloat32m1_t vr;
        if (sub == 0) vr = __riscv_vfmul_vv_f32m1(va, vb, 4);
        else if (sub == 1) vr = __riscv_vfadd_vv_f32m1(va, vb, 4);
        else if (sub == 2) vr = __riscv_vfsub_vv_f32m1(va, vb, 4);
        else vr = __riscv_vfdiv_vv_f32m1(va, vb, 4);
        __riscv_vse32_v_f32m1(o + i, vr, 4);
        g_rvv_ops += 4;
    }
    for (; i < n; i++) {
        float av = a[i], bv = b[i];
        o[i] = sub == 0 ? av * bv : sub == 1 ? av + bv : sub == 2 ? av - bv : av / bv;
    }
}

static void binary_scalar_left(float *o, float scalar, const float *b, u32 n, int sub) {
    u32 i = 0;
    vfloat32m1_t vs = __riscv_vfmv_v_f_f32m1(scalar, 4);
    for (; i + 4 <= n; i += 4) {
        vfloat32m1_t vb = __riscv_vle32_v_f32m1(b + i, 4);
        vfloat32m1_t vr;
        if (sub == 0) vr = __riscv_vfmul_vv_f32m1(vs, vb, 4);
        else if (sub == 1) vr = __riscv_vfadd_vv_f32m1(vs, vb, 4);
        else if (sub == 2) vr = __riscv_vfsub_vv_f32m1(vs, vb, 4);
        else vr = __riscv_vfdiv_vv_f32m1(vs, vb, 4);
        __riscv_vse32_v_f32m1(o + i, vr, 4);
        g_rvv_ops += 4;
    }
    for (; i < n; i++) {
        float bv = b[i];
        o[i] = sub == 0 ? scalar * bv : sub == 1 ? scalar + bv : sub == 2 ? scalar - bv : scalar / bv;
    }
}

static void binary_scalar(float *o, const float *a, float scalar, u32 n, int sub) {
    u32 i = 0;
    vfloat32m1_t vs = __riscv_vfmv_v_f_f32m1(scalar, 4);
    for (; i + 4 <= n; i += 4) {
        vfloat32m1_t va = __riscv_vle32_v_f32m1(a + i, 4);
        vfloat32m1_t vr;
        if (sub == 0) vr = __riscv_vfmul_vv_f32m1(va, vs, 4);
        else if (sub == 1) vr = __riscv_vfadd_vv_f32m1(va, vs, 4);
        else if (sub == 2) vr = __riscv_vfsub_vv_f32m1(va, vs, 4);
        else vr = __riscv_vfdiv_vv_f32m1(va, vs, 4);
        __riscv_vse32_v_f32m1(o + i, vr, 4);
        g_rvv_ops += 4;
    }
    for (; i < n; i++) {
        float av = a[i];
        o[i] = sub == 0 ? av * scalar : sub == 1 ? av + scalar : sub == 2 ? av - scalar : av / scalar;
    }
}

/* ---- AME helpers (FP32 16x16, descriptor 0x20300120) ---- */

static void ame_acquire_enable(void) {
    __asm__ volatile(
        ".word 0xa490002b\n" // ame.acquire x0, x0
        "li t0, 0x20300120\n"
        ".word 0xa232802b\n" // msettyp m0, t0
        ".word 0xa232822b\n" // msettyp m4, t0
        ".word 0xa232842b\n" // msettyp m8, t0
        ".word 0xa212802b\n" // asettyp ad0, t0
        :
        :
        : "t0", "memory");
}

static void ame_release(void) {
    __asm__ volatile(".word 0xa4a0002b\n" ::: "memory");
}

static inline void ame_gemm_tile(const float *a, const float *b, float *c) {
    __asm__ volatile(
        "mv s0, %[a]\n"
        "mv s1, %[b]\n"
        "mv s2, %[c]\n"
        ".word 0xa600002b\n" // mzero.2d.acc acc0
        ".word 0xa384002b\n" // mls.rm m0, s0
        ".word 0xa384822b\n" // mls.rm m4, s1
        ".word 0x9440002b\n" // mmulacc.2d acc0, m0, m4
        ".word 0xa3c0042b\n" // mmov.m.a m8, acc0
        ".word 0xa3b9042b\n" // mss.rm m8, s2
        :
        : [a] "r"(a), [b] "r"(b), [c] "r"(c)
        : "s0", "s1", "s2", "memory");
    g_ame_tiles++;
}

static void conv_ame(const float *in, const float *wp, const float *b, int C, int H, int W,
                     int OC, int K, int stride, int pad, float *out) {
    int OH = (H + 2 * pad - K) / stride + 1;
    int OW = (W + 2 * pad - K) / stride + 1;
    int M = OH * OW;
    int Ktot = C * K * K;
    int Kpad = ((Ktot + 15) / 16) * 16;
    int Mpad = ((M + 15) / 16) * 16;
    int Nt = (OC + 15) / 16;
    int Mt = Mpad / 16;
    int Kt = Kpad / 16;
    float *pa = g_packA;

    /* Pack im2col A tiles [mt][kt] row-major 16x16 with zero padding. */
    for (int mt = 0; mt < Mt; mt++) {
        int ohs[16], ows[16], valid[16];
        for (int r = 0; r < 16; r++) {
            int m = mt * 16 + r;
            valid[r] = m < M;
            if (valid[r]) {
                ohs[r] = m / OW;
                ows[r] = m % OW;
            } else {
                ohs[r] = 0;
                ows[r] = 0;
            }
        }
        for (int kt = 0; kt < Kt; kt++) {
            float *tile = pa + (mt * Kt + kt) * 256;
            int kc[16], ky[16], kx[16], kv[16];
            int kk = K * K;
            for (int ki = 0; ki < 16; ki++) {
                int k = kt * 16 + ki;
                kv[ki] = k < Ktot;
                if (kv[ki]) {
                    int c = k / kk;
                    int rem = k - c * kk;
                    kc[ki] = c;
                    ky[ki] = rem / K;
                    kx[ki] = rem - (rem / K) * K;
                } else {
                    kc[ki] = 0; ky[ki] = 0; kx[ki] = 0;
                }
            }
            for (int r = 0; r < 16; r++) {
                float *row = tile + r * 16;
                if (!valid[r]) {
                    zero_row16(row);
                    continue;
                }
                int oh = ohs[r], ow = ows[r];
                for (int ki = 0; ki < 16; ki++) {
                    if (!kv[ki]) {
                        row[ki] = 0.0f;
                        continue;
                    }
                    int ih = oh * stride + ky[ki] - pad;
                    int iw = ow * stride + kx[ki] - pad;
                    if (ih < 0 || ih >= H || iw < 0 || iw >= W) {
                        row[ki] = 0.0f;
                    } else {
                        row[ki] = in[kc[ki] * H * W + ih * W + iw];
                    }
                }
            }
        }
    }

    /* AME GEMM per output tile, writing OIHW output with bias. */
    for (int mt = 0; mt < Mt; mt++) {
        for (int nt = 0; nt < Nt; nt++) {
            __asm__ volatile(
                "mv s2, %[p]\n"
                ".word 0xa600002b\n" // mzero.2d.acc acc0
                :
                : [p] "r"(&g_c[0])
                : "s2", "memory");
            for (int kt = 0; kt < Kt; kt++) {
                const float *a = pa + (mt * Kt + kt) * 256;
                const float *bb = wp + (nt * Kt + kt) * 256;
                __asm__ volatile(
                    "mv s0, %[a]\n"
                    "mv s1, %[b]\n"
                    ".word 0xa384002b\n" // mls.rm m0, s0
                    ".word 0xa384822b\n" // mls.rm m4, s1
                    ".word 0x9440002b\n" // mmulacc.2d acc0, m0, m4
                    :
                    : [a] "r"(a), [b] "r"(bb)
                    : "s0", "s1", "memory");
                g_ame_tiles++;
            }
            __asm__ volatile(
                "mv s2, %[p]\n"
                ".word 0xa3c0042b\n" // mmov.m.a m8, acc0
                ".word 0xa3b9042b\n" // mss.rm m8, s2
                :
                : [p] "r"(&g_c[0])
                : "s2", "memory");
            for (int r = 0; r < 16; r++) {
                int m = mt * 16 + r;
                if (m >= M) break;
                for (int c = 0; c < 16; c++) {
                    int oc = nt * 16 + c;
                    if (oc < OC) out[(unsigned long)oc * M + m] = g_c[r * 16 + c] + b[oc];
                }
            }
        }
    }
}

static u64 infer(const u8 *prog, float *arena, u32 *out_numel_io, u32 *out_id_io) {
    if (prog[0] != 'Y' || prog[1] != 'O' || prog[2] != 'L' || prog[3] != 'O' ||
        prog[4] != '6' || prog[5] != '4' || prog[6] != 'P' || prog[7] != '2') {
        put_str("YOLO_PROG_BAD_MAGIC\n");
        return 0;
    }
    u32 version = rd32(prog + 8);
    u32 ntensors = rd32(prog + 12);
    u32 nops = rd32(prog + 16);
    u32 blob_floats = rd32(prog + 20);
    u32 arena_floats = rd32(prog + 24);
    u32 out_id = rd32(prog + 28);
    u32 input_id = rd32(prog + 32);
    u32 out_numel = rd32(prog + 36);
    (void)input_id;
    (void)blob_floats;
    if (version != 2 || arena_floats > ARENA_FLOATS) {
        put_str("YOLO_PROG_BAD_HEADER\n");
        return 0;
    }
    const u8 *ops = prog + 40 + (unsigned long)ntensors * 16u;
    const float *blob = (const float *)(ops + (unsigned long)nops * 52u);
    *out_numel_io = out_numel;
    *out_id_io = out_id;
    g_ame_tiles = 0;
    g_rvv_ops = 0;
    ame_acquire_enable();
    for (u32 i = 0; i < nops; i++) {
        const u32 *op = (const u32 *)(ops + (unsigned long)i * 52u);
        u32 kind = op[0];
        if (kind == OP_CONV) {
            u32 in = op[1], wi = op[2], bi = op[3], oi = op[4];
            int C = (int)op[5], H = (int)op[6], W = (int)op[7], OC = (int)op[8];
            int K = (int)op[9], stride = (int)op[10], pad = (int)op[11];
            const float *x = tptr(prog, blob, arena, in);
            const float *w = tptr(prog, blob, arena, wi);
            const float *b = tptr(prog, blob, arena, bi);
            float *o = tptr_mut(prog, arena, oi);
            if ((K == 1 && stride == 1 && pad == 0) || (K == 3 && pad == 1)) {
                conv_ame(x, w, b, C, H, W, OC, K, stride, pad, o);
            } else {
                put_str("YOLO_CONV_UNSUPPORTED\n");
                return 0;
            }
        } else if (kind == OP_SIGMOID) {
            const float *x = tptr(prog, blob, arena, op[1]);
            float *o = tptr_mut(prog, arena, op[2]);
            u32 n = op[3];
            for (u32 i = 0; i < n; i++) o[i] = 1.0f / (1.0f + yexpf(-x[i]));
        } else if (kind == OP_BINARY) {
            const float *a = tptr(prog, blob, arena, op[1]);
            const float *b = tptr(prog, blob, arena, op[2]);
            float *o = tptr_mut(prog, arena, op[3]);
            u32 n = op[4], sub = op[5];
            u32 na = tensor_entry(prog, op[1])[0];
            u32 nb = tensor_entry(prog, op[2])[0];
            if (na == n && nb >= 1 && n % nb == 0) {
                if (nb == 1) binary_scalar(o, a, b[0], n, (int)sub);
                else {
                    for (u32 i = 0; i < n; i++) {
                        float av = a[i], bv = b[i % nb];
                        o[i] = sub == 0 ? av * bv : sub == 1 ? av + bv : sub == 2 ? av - bv : av / bv;
                    }
                }
            } else if (nb == n && na >= 1 && n % na == 0) {
                if (na == 1) binary_scalar_left(o, a[0], b, n, (int)sub);
                else {
                    for (u32 i = 0; i < n; i++) {
                        float av = a[i % na], bv = b[i];
                        o[i] = sub == 0 ? av * bv : sub == 1 ? av + bv : sub == 2 ? av - bv : av / bv;
                    }
                }
            } else {
                put_str("YOLO_BINARY_SHAPE\n");
                return 0;
            }
        } else if (kind == OP_SPLIT2) {
            const float *x = tptr(prog, blob, arena, op[1]);
            float *o0 = tptr_mut(prog, arena, op[2]);
            float *o1 = tptr_mut(prog, arena, op[3]);
            u32 block = op[4];
            copy_f32(o0, x, block);
            copy_f32(o1, x + block, block);
        } else if (kind == OP_CONCAT) {
            float *o = tptr_mut(prog, arena, op[1]);
            u32 count = op[2];
            u32 ins[4] = {op[3], op[4], op[5], op[6]};
            u32 outer = op[7];
            u32 sizes[4] = {op[8], op[9], op[10], op[11]};
            u32 total = 0;
            for (u32 i = 0; i < count; i++) total += sizes[i];
            u32 out_num = tensor_entry(prog, op[1])[0];
            u32 inner = out_num / (outer * total);
            const float *src[4] = {0, 0, 0, 0};
            for (u32 i = 0; i < count; i++) src[i] = tptr(prog, blob, arena, ins[i]);
            for (u32 ou = 0; ou < outer; ou++) {
                float *orow = o + (unsigned long)ou * total * inner;
                u32 coff = 0;
                for (u32 i = 0; i < count; i++) {
                    const float *irow = src[i] + (unsigned long)ou * sizes[i] * inner;
                    copy_f32(orow + coff, irow, sizes[i] * inner);
                    coff += sizes[i] * inner;
                }
            }
        } else if (kind == OP_MAXPOOL) {
            const float *x = tptr(prog, blob, arena, op[1]);
            float *o = tptr_mut(prog, arena, op[2]);
            int C = (int)op[3], H = (int)op[4], W = (int)op[5];
            int K = (int)op[6], stride = (int)op[7], pad = (int)op[8];
            int OH = (H + 2 * pad - K) / stride + 1;
            int OW = (W + 2 * pad - K) / stride + 1;
            for (int c = 0; c < C; c++) {
                const float *xc = x + c * H * W;
                float *oc = o + c * OH * OW;
                for (int oh = 0; oh < OH; oh++) {
                    for (int ow = 0; ow < OW; ow++) {
                        float best = -3.402823466e38f;
                        for (int ky = 0; ky < K; ky++) {
                            int ih = oh * stride + ky - pad;
                            if (ih < 0 || ih >= H) continue;
                            for (int kx = 0; kx < K; kx++) {
                                int iw = ow * stride + kx - pad;
                                if (iw < 0 || iw >= W) continue;
                                float v = xc[ih * W + iw];
                                if (v > best) best = v;
                            }
                        }
                        oc[oh * OW + ow] = best;
                    }
                }
            }
        } else if (kind == OP_RESIZE) {
            const float *x = tptr(prog, blob, arena, op[1]);
            float *o = tptr_mut(prog, arena, op[2]);
            int C = (int)op[3], Hin = (int)op[4], Win = (int)op[5];
            int Hout = (int)op[6], Wout = (int)op[7];
            for (int c = 0; c < C; c++) {
                const float *xc = x + c * Hin * Win;
                float *oc = o + c * Hout * Wout;
                for (int oh = 0; oh < Hout; oh++) {
                    int ih = (oh * Hin) / Hout;
                    for (int ow = 0; ow < Wout; ow++) {
                        int iw = (ow * Win) / Wout;
                        oc[oh * Wout + ow] = xc[ih * Win + iw];
                    }
                }
            }
        } else if (kind == OP_TRANSPOSE) {
            const float *x = tptr(prog, blob, arena, op[1]);
            float *o = tptr_mut(prog, arena, op[2]);
            int perm[4] = {(int)op[3], (int)op[4], (int)op[5], (int)op[6]};
            int d[4] = {(int)op[7], (int)op[8], (int)op[9], (int)op[10]};
            int od[4];
            for (int k = 0; k < 4; k++) od[k] = d[perm[k]];
            int istride[4];
            istride[3] = 1;
            for (int k = 2; k >= 0; k--) istride[k] = istride[k + 1] * d[k + 1];
            int opos = 0;
            for (int o0 = 0; o0 < od[0]; o0++) {
                int oc0[4];
                oc0[perm[0]] = o0;
                for (int o1 = 0; o1 < od[1]; o1++) {
                    oc0[perm[1]] = o1;
                    for (int o2 = 0; o2 < od[2]; o2++) {
                        oc0[perm[2]] = o2;
                        for (int o3 = 0; o3 < od[3]; o3++) {
                            oc0[perm[3]] = o3;
                            int ip = oc0[0] * istride[0] + oc0[1] * istride[1] +
                                     oc0[2] * istride[2] + oc0[3] * istride[3];
                            o[opos++] = x[ip];
                        }
                    }
                }
            }
        } else if (kind == OP_SOFTMAX) {
            const float *x = tptr(prog, blob, arena, op[1]);
            float *o = tptr_mut(prog, arena, op[2]);
            int len = (int)op[3], inner = (int)op[4], outer = (int)op[5];
            for (int ou = 0; ou < outer; ou++) {
                for (int inn = 0; inn < inner; inn++) {
                    int base = ou * len * inner + inn;
                    float mx = x[base];
                    for (int l = 1; l < len; l++) {
                        float v = x[base + l * inner];
                        if (v > mx) mx = v;
                    }
                    float sum = 0.0f;
                    for (int l = 0; l < len; l++) {
                        float v = yexpf(x[base + l * inner] - mx);
                        o[base + l * inner] = v;
                        sum += v;
                    }
                    float inv = 1.0f / sum;
                    for (int l = 0; l < len; l++) o[base + l * inner] *= inv;
                }
            }
        } else if (kind == OP_SLICE) {
            const float *x = tptr(prog, blob, arena, op[1]);
            float *o = tptr_mut(prog, arena, op[2]);
            u32 src_off = op[3], dst_off = op[4], count = op[5];
            copy_f32(o + dst_off, x + src_off, count);
        } else {
            put_str("YOLO_OP_UNKNOWN\n");
            return 0;
        }
    }
    ame_release();
    const float *out = tptr(prog, blob, arena, out_id);
    u64 h = 0xcbf29ce484222325ULL;
    const u8 *bytes = (const u8 *)out;
    for (u32 i = 0; i < out_numel * 4u; i++) {
        h ^= bytes[i];
        h *= 0x100000001b3ULL;
    }
    return h;
}

__attribute__((noreturn)) void main(void) {
    long fd = sys6(56, -100, (long)"/data/yolo64.prog", 0, 0, 0, 0);
    if (fd < 0) {
        put_str("YOLO_PROG_OPEN_FAIL\n");
        for (;;) {}
    }
    u32 total = 0;
    while (total < MAX_PROG_BYTES) {
        u32 chunk = MAX_PROG_BYTES - total;
        if (chunk > 1048576u) chunk = 1048576u;
        long n = sys6(63, fd, (long)(g_prog + total), (long)chunk, 0, 0, 0);
        if (n <= 0) break;
        total += (u32)n;
    }
    sys6(57, fd, 0, 0, 0, 0, 0);
    put_str("SIMIR_YOLO_BEGIN\n");
    u32 out_numel = 0, out_id = 0;
    u64 h = infer(g_prog, g_arena, &out_numel, &out_id);
    if (h == 0) {
        put_str("SIMIR_YOLO_FAIL\n");
        for (;;) {}
    }
    const float *out = tptr(g_prog, (const float *)(g_prog + 40 + (unsigned long)rd32(g_prog + 12) * 16u +
                                                     (unsigned long)rd32(g_prog + 16) * 52u),
                            g_arena, out_id);
    const u8 *bytes = (const u8 *)out;
    static const char hexd[] = "0123456789abcdef";
    u32 pos = 0;
    const char *hdr = "SIMIR_YOLO_OUT_BEGIN\n";
    for (const char *p = hdr; *p; p++) g_outbuf[pos++] = *p;
    for (u32 i = 0; i < out_numel * 4u; i++) {
        g_outbuf[pos++] = hexd[bytes[i] >> 4];
        g_outbuf[pos++] = hexd[bytes[i] & 0xf];
        if (((i + 1) & 31u) == 0) g_outbuf[pos++] = '\n';
    }
    if ((out_numel * 4u) & 31u) g_outbuf[pos++] = '\n';
    const char *ftr = "SIMIR_YOLO_OUT_END\n";
    for (const char *p = ftr; *p; p++) g_outbuf[pos++] = *p;
    sys6(64, 1, (long)g_outbuf, (long)pos, 0, 0, 0);
    put_str("SIMIR_YOLO_FNV=0x");
    put_hex64(h);
    put_str("\nSIMIR_YOLO_AME_MMULACC=");
    put_hex64(g_ame_tiles);
    put_str("\nSIMIR_YOLO_RVV_CHUNKS=");
    put_hex64(g_rvv_ops);
    put_str("\nSIMIR_YOLO_DONE\nSIMIR_YOLO_OK\n");
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
