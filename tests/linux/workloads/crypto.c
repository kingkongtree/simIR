/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* WORK-01 software crypto workload (deterministic, no input).
 * SHA-256 over a fixed message followed by an X25519 scalar multiplication
 * (RFC 7748 Montgomery ladder, 5x51-bit limbs with 128-bit intermediate
 * products). Prints SIMIR_WORKLOAD_BEGIN/DONE markers with a 64-bit checksum. */
#include <stdint.h>

#include "runtime.h"

/* ---------------- SHA-256 ---------------- */
static uint32_t rotr32(uint32_t x, int n) { return (x >> n) | (x << (32 - n)); }

static void sha256(const uint8_t *msg, size_t len, uint8_t out[32]) {
    static const uint32_t k[64] = {
        0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u, 0x3956c25bu, 0x59f111f1u,
        0x923f82a4u, 0xab1c5ed5u, 0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u,
        0x72be5d74u, 0x80deb1feu, 0x9bdc06a7u, 0xc19bf174u, 0xe49b69c1u, 0xefbe4786u,
        0x0fc19dc6u, 0x240ca1ccu, 0x2de92c6fu, 0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau,
        0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u, 0xc6e00bf3u, 0xd5a79147u,
        0x06ca6351u, 0x14292967u, 0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu, 0x53380d13u,
        0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u, 0xa2bfe8a1u, 0xa81a664bu,
        0xc24b8b70u, 0xc76c51a3u, 0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u,
        0x19a4c116u, 0x1e376c08u, 0x2748774cu, 0x34b0bcb5u, 0x391c0cb3u, 0x4ed8aa4au,
        0x5b9cca4fu, 0x682e6ff3u, 0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u,
        0x90befffau, 0xa4506cebu, 0xbef9a3f7u, 0xc67178f2u,
    };
    uint32_t h[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au,
                     0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
    uint8_t block[64];
    uint32_t w[64];
    size_t off = 0;
    uint64_t bits = (uint64_t)len * 8;
    int first = 1;
    while (off < len || first) {
        first = 0;
        size_t chunk = len - off;
        if (chunk > 64) chunk = 64;
        memset(block, 0, sizeof(block));
        memcpy(block, msg + off, chunk);
        off += chunk;
        int last = off == len;
        if (last) {
            block[chunk] = 0x80;
            if (chunk >= 56) {
                for (int i = 0; i < 16; i++) {
                    w[i] = ((uint32_t)block[i * 4] << 24) | ((uint32_t)block[i * 4 + 1] << 16) |
                           ((uint32_t)block[i * 4 + 2] << 8) | (uint32_t)block[i * 4 + 3];
                }
                goto compress;
            }
            for (int i = 0; i < 8; i++) block[63 - i] = (uint8_t)(bits >> (i * 8));
        }
        for (int i = 0; i < 16; i++) {
            w[i] = ((uint32_t)block[i * 4] << 24) | ((uint32_t)block[i * 4 + 1] << 16) |
                   ((uint32_t)block[i * 4 + 2] << 8) | (uint32_t)block[i * 4 + 3];
        }
    compress:;
        for (int i = 16; i < 64; i++) {
            uint32_t s0 = rotr32(w[i - 15], 7) ^ rotr32(w[i - 15], 18) ^ (w[i - 15] >> 3);
            uint32_t s1 = rotr32(w[i - 2], 17) ^ rotr32(w[i - 2], 19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16] + s0 + w[i - 7] + s1;
        }
        uint32_t a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7];
        for (int i = 0; i < 64; i++) {
            uint32_t s1 = rotr32(e, 6) ^ rotr32(e, 11) ^ rotr32(e, 25);
            uint32_t ch = (e & f) ^ (~e & g);
            uint32_t t1 = hh + s1 + ch + k[i] + w[i];
            uint32_t s0 = rotr32(a, 2) ^ rotr32(a, 13) ^ rotr32(a, 22);
            uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
            uint32_t t2 = s0 + maj;
            hh = g; g = f; f = e; e = d + t1;
            d = c; c = b; b = a; a = t1 + t2;
        }
        h[0] += a; h[1] += b; h[2] += c; h[3] += d;
        h[4] += e; h[5] += f; h[6] += g; h[7] += hh;
        if (last) break;
    }
    for (int i = 0; i < 8; i++) {
        out[i * 4] = (uint8_t)(h[i] >> 24);
        out[i * 4 + 1] = (uint8_t)(h[i] >> 16);
        out[i * 4 + 2] = (uint8_t)(h[i] >> 8);
        out[i * 4 + 3] = (uint8_t)h[i];
    }
}

/* ---------------- X25519 ---------------- */
typedef uint64_t u64;
typedef unsigned __int128 u128;
typedef struct { u64 l[5]; } fe;

static void fe_frombytes(fe *o, const uint8_t s[32]) {
    u64 h0, h1, h2, h3;
    memcpy(&h0, s, 8);
    memcpy(&h1, s + 8, 8);
    memcpy(&h2, s + 16, 8);
    memcpy(&h3, s + 24, 8);
    o->l[0] = h0 & 0x7ffffffffffffULL;
    o->l[1] = ((h0 >> 51) | (h1 << 13)) & 0x7ffffffffffffULL;
    o->l[2] = ((h1 >> 38) | (h2 << 26)) & 0x7ffffffffffffULL;
    o->l[3] = ((h2 >> 25) | (h3 << 39)) & 0x7ffffffffffffULL;
    o->l[4] = (h3 >> 12) & 0x7ffffffffffffULL;
}
static void fe_tobytes(uint8_t s[32], const fe *f) {
    fe t = *f;
    for (int i = 0; i < 2; i++) {
        u64 c = t.l[0] >> 51; t.l[0] &= 0x7ffffffffffffULL;
        t.l[1] += c; c = t.l[1] >> 51; t.l[1] &= 0x7ffffffffffffULL;
        t.l[2] += c; c = t.l[2] >> 51; t.l[2] &= 0x7ffffffffffffULL;
        t.l[3] += c; c = t.l[3] >> 51; t.l[3] &= 0x7ffffffffffffULL;
        t.l[4] += c; c = t.l[4] >> 51; t.l[4] &= 0x7ffffffffffffULL;
        t.l[0] += c * 19;
    }
    u64 h0 = t.l[0] | (t.l[1] << 51);
    u64 h1 = (t.l[1] >> 13) | (t.l[2] << 38);
    u64 h2 = (t.l[2] >> 26) | (t.l[3] << 25);
    u64 h3 = (t.l[3] >> 39) | (t.l[4] << 12);
    memcpy(s, &h0, 8); memcpy(s + 8, &h1, 8);
    memcpy(s + 16, &h2, 8); memcpy(s + 24, &h3, 8);
}
static void fe_add(fe *o, const fe *a, const fe *b) {
    for (int i = 0; i < 5; i++) o->l[i] = a->l[i] + b->l[i];
}
static void fe_sub(fe *o, const fe *a, const fe *b) {
    /* add 2*p to keep limbs non-negative: p = 2^255-19 */
    u64 r0 = a->l[0] + 0xfffffffffffdaULL - b->l[0];
    u64 r1 = a->l[1] + 0xffffffffffffeULL - b->l[1];
    u64 r2 = a->l[2] + 0xffffffffffffeULL - b->l[2];
    u64 r3 = a->l[3] + 0xffffffffffffeULL - b->l[3];
    u64 r4 = a->l[4] + 0xffffffffffffeULL - b->l[4];
    o->l[0] = r0; o->l[1] = r1; o->l[2] = r2; o->l[3] = r3; o->l[4] = r4;
}
static void fe_mul(fe *o, const fe *a, const fe *b) {
    u64 a0 = a->l[0], a1 = a->l[1], a2 = a->l[2], a3 = a->l[3], a4 = a->l[4];
    u64 b0 = b->l[0], b1 = b->l[1], b2 = b->l[2], b3 = b->l[3], b4 = b->l[4];
    u64 b1_19 = b1 * 19, b2_19 = b2 * 19, b3_19 = b3 * 19, b4_19 = b4 * 19;
    u128 t0 = (u128)a0 * b0 + (u128)a1 * b4_19 + (u128)a2 * b3_19 + (u128)a3 * b2_19 +
              (u128)a4 * b1_19;
    u128 t1 = (u128)a0 * b1 + (u128)a1 * b0 + (u128)a2 * b4_19 + (u128)a3 * b3_19 +
              (u128)a4 * b2_19;
    u128 t2 = (u128)a0 * b2 + (u128)a1 * b1 + (u128)a2 * b0 + (u128)a3 * b4_19 +
              (u128)a4 * b3_19;
    u128 t3 = (u128)a0 * b3 + (u128)a1 * b2 + (u128)a2 * b1 + (u128)a3 * b0 +
              (u128)a4 * b4_19;
    u128 t4 = (u128)a0 * b4 + (u128)a1 * b3 + (u128)a2 * b2 + (u128)a3 * b1 +
              (u128)a4 * b0;
    u64 c;
    t1 += (u64)(t0 >> 51); o->l[0] = (u64)t0 & 0x7ffffffffffffULL;
    t2 += (u64)(t1 >> 51); o->l[1] = (u64)t1 & 0x7ffffffffffffULL;
    t3 += (u64)(t2 >> 51); o->l[2] = (u64)t2 & 0x7ffffffffffffULL;
    t4 += (u64)(t3 >> 51); o->l[3] = (u64)t3 & 0x7ffffffffffffULL;
    c = (u64)(t4 >> 51); o->l[4] = (u64)t4 & 0x7ffffffffffffULL;
    o->l[0] += c * 19;
    c = o->l[0] >> 51; o->l[0] &= 0x7ffffffffffffULL;
    o->l[1] += c;
}
static void fe_sq(fe *o, const fe *a) { fe_mul(o, a, a); }
static void fe_mul_a24(fe *o, const fe *a) {
    /* a24 = 121665 */
    u128 t0 = (u128)a->l[0] * 121665;
    u128 t1 = (u128)a->l[1] * 121665 + (t0 >> 51);
    u128 t2 = (u128)a->l[2] * 121665 + (t1 >> 51);
    u128 t3 = (u128)a->l[3] * 121665 + (t2 >> 51);
    u128 t4 = (u128)a->l[4] * 121665 + (t3 >> 51);
    o->l[0] = (u64)t0 & 0x7ffffffffffffULL;
    o->l[1] = (u64)t1 & 0x7ffffffffffffULL;
    o->l[2] = (u64)t2 & 0x7ffffffffffffULL;
    o->l[3] = (u64)t3 & 0x7ffffffffffffULL;
    o->l[4] = (u64)t4 & 0x7ffffffffffffULL;
    o->l[0] += (u64)(t4 >> 51) * 19;
}
static void fe_swap(fe *a, fe *b, u64 swap) {
    u64 mask = 0 - swap;
    for (int i = 0; i < 5; i++) {
        u64 d = (a->l[i] ^ b->l[i]) & mask;
        a->l[i] ^= d; b->l[i] ^= d;
    }
}

static void x25519(uint8_t out[32], const uint8_t scalar_in[32], const uint8_t base_in[32]) {
    uint8_t scalar[32];
    memcpy(scalar, scalar_in, 32);
    scalar[0] &= 248;
    scalar[31] &= 127;
    scalar[31] |= 64;
    fe x1, x2, z2, x3, z3, a, aa, b, bb, e, c, d, da, cb;
    fe_frombytes(&x1, base_in);
    fe one = {{1, 0, 0, 0, 0}};
    fe zero = {{0, 0, 0, 0, 0}};
    x2 = one; z2 = zero; x3 = x1; z3 = one;
    u64 swap = 0;
    for (int t = 254; t >= 0; t--) {
        u64 kt = (scalar[t >> 3] >> (t & 7)) & 1;
        swap ^= kt;
        fe_swap(&x2, &x3, swap);
        fe_swap(&z2, &z3, swap);
        swap = kt;
        fe_add(&a, &x2, &z2); fe_sq(&aa, &a);
        fe_sub(&b, &x2, &z2); fe_sq(&bb, &b);
        fe_sub(&e, &aa, &bb);
        fe_add(&c, &x3, &z3);
        fe_sub(&d, &x3, &z3);
        fe_mul(&da, &d, &a);
        fe_mul(&cb, &c, &b);
        fe_add(&x3, &da, &cb); fe_sq(&x3, &x3);
        fe_sub(&c, &da, &cb); fe_sq(&c, &c);
        fe_mul(&z3, &x1, &c);
        fe_mul(&x2, &aa, &bb);
        fe_mul_a24(&c, &e);
        fe_add(&c, &c, &aa);
        fe_mul(&z2, &e, &c);
    }
    fe_swap(&x2, &x3, swap);
    fe_swap(&z2, &z3, swap);
    /* invert z2 via z2^(p-2) = z2^(2^255-21): exponent bits 254..0 are all 1
     * except bits 2 and 4 (p - 2 = 0x7fff...ffeb). */
    fe zinv, t;
    zinv = z2;
    for (int i = 254; i >= 0; i--) {
        fe_sq(&t, &zinv);
        if (i != 2 && i != 4) fe_mul(&t, &t, &z2);
        zinv = t;
    }
    fe_mul(&t, &x2, &zinv);
    fe_tobytes(out, &t);
}

int run_crypto(void) {
    static uint8_t msg[4096];
    uint8_t digest[32];
    uint32_t lcg_state = 0x243f6a88u;
    for (int i = 0; i < (int)sizeof(msg); i++) {
        lcg_state = lcg_state * 1664525u + 1013904223u;
        msg[i] = (uint8_t)(lcg_state >> 24);
    }
    /* SHA-256 over 64 chunks of the message (fixed workload). */
    for (int round = 0; round < 64; round++) {
        msg[0] = (uint8_t)round;
        sha256(msg, sizeof(msg), digest);
        msg[sizeof(msg) - 1] ^= digest[0];
    }
    uint8_t base[32];
    for (int i = 0; i < 32; i++) base[i] = (uint8_t)(i * 7 + 1);
    base[31] &= 127;
    uint8_t shared[32];
    for (int round = 0; round < 4; round++) {
        uint8_t scalar[32];
        for (int i = 0; i < 32; i++) scalar[i] = (uint8_t)(digest[i] ^ (round * 17));
        x25519(shared, scalar, base);
        for (int i = 0; i < 32; i++) digest[i] ^= shared[i];
    }
    uint64_t sum = 0xcbf29ce484222325ULL;
    for (int i = 0; i < 32; i++) {
        sum ^= digest[i];
        sum *= 0x100000001b3ULL;
    }
    for (int i = 0; i < 32; i++) {
        sum ^= shared[i];
        sum *= 0x100000001b3ULL;
    }
    wl_puts("SIMIR_WORKLOAD_BEGIN crypto\n");
    wl_puts("SIMIR_WORKLOAD_DONE crypto checksum=0x");
    wl_put_hex16(sum);
    wl_puts("\nSIMIR_BOOT_OK\n");
    return 0;
}
