/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* R2 real Linux scalar-crypto workload (COV-09, ADR 0047): executes all 27 RV64
 * Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh instructions in user mode under the
 * `crypto` profile. A tight 29-instruction loop keeps every instruction position
 * sampled by the 25000-step dump; known-answer and software-reference checks cover
 * AES-128 (FIPS-197), SM4, SHA-256("abc"), SHA-512/SM3 transforms and the
 * bit-manipulation forms. Freestanding raw-syscall initramfs /init, deterministic
 * output/checksum. Prints SIMIR_WORKLOAD_BEGIN/DONE crypto-zk plus LINUX_CRYPTO_OK
 * and SIMIR_BOOT_OK. */
#include <stdint.h>

#include "runtime.h"

static uint64_t ck;
static int fails;

static void mix(const void *ptr, int n) {
    const uint8_t *p = (const uint8_t *)ptr;
    for (int i = 0; i < n; i++) {
        ck ^= p[i];
        ck *= 0x100000001b3ULL;
    }
}

static void mix64(uint64_t v) { mix(&v, 8); }

static void expect_u64(uint64_t got, uint64_t want) {
    if (got != want) {
        fails++;
    }
    mix64(got);
}

/* ---------------- instruction wrappers ---------------- */
static inline uint64_t i_pack(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("pack %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_packh(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("packh %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_packw(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("packw %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_brev8(uint64_t a) {
    uint64_t r;
    __asm__ volatile("brev8 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_clmul(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("clmul %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_clmulh(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("clmulh %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_xperm4(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("xperm4 %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_xperm8(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("xperm8 %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_aes64es(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("aes64es %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_aes64esm(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("aes64esm %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_aes64ds(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("aes64ds %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_aes64dsm(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("aes64dsm %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_aes64im(uint64_t a) {
    uint64_t r;
    __asm__ volatile("aes64im %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static uint64_t i_aes64ks1i(uint64_t a, unsigned rnum) {
    uint64_t r = 0;
#define KS1I_CASE(N)                                                           \
    case N:                                                                    \
        __asm__ volatile("aes64ks1i %0, %1, " #N : "=r"(r) : "r"(a));          \
        break;
    switch (rnum) {
        KS1I_CASE(0)
        KS1I_CASE(1)
        KS1I_CASE(2)
        KS1I_CASE(3)
        KS1I_CASE(4)
        KS1I_CASE(5)
        KS1I_CASE(6)
        KS1I_CASE(7)
        KS1I_CASE(8)
        KS1I_CASE(9)
        KS1I_CASE(10)
        default:
            break;
    }
#undef KS1I_CASE
    return r;
}
static inline uint64_t i_aes64ks2(uint64_t a, uint64_t b) {
    uint64_t r;
    __asm__ volatile("aes64ks2 %0, %1, %2" : "=r"(r) : "r"(a), "r"(b));
    return r;
}
static inline uint64_t i_sha256sum0(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sha256sum0 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sha256sum1(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sha256sum1 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sha256sig0(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sha256sig0 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sha256sig1(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sha256sig1 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sha512sum0(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sha512sum0 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sha512sum1(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sha512sum1 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sha512sig0(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sha512sig0 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sha512sig1(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sha512sig1 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sm3p0(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sm3p0 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static inline uint64_t i_sm3p1(uint64_t a) {
    uint64_t r;
    __asm__ volatile("sm3p1 %0, %1" : "=r"(r) : "r"(a));
    return r;
}
static uint64_t i_sm4ed(uint64_t a, uint64_t b, unsigned bs) {
    uint64_t r = 0;
#define SM4_CASE(N)                                                            \
    case N:                                                                    \
        __asm__ volatile("sm4ed %0, %1, %2, " #N : "=r"(r) : "r"(a), "r"(b));  \
        break;
    switch (bs) {
        SM4_CASE(0)
        SM4_CASE(1)
        SM4_CASE(2)
        SM4_CASE(3)
        default:
            break;
    }
#undef SM4_CASE
    return r;
}
static uint64_t i_sm4ks(uint64_t a, uint64_t b, unsigned bs) {
    uint64_t r = 0;
#define SM4KS_CASE(N)                                                          \
    case N:                                                                    \
        __asm__ volatile("sm4ks %0, %1, %2, " #N : "=r"(r) : "r"(a), "r"(b));  \
        break;
    switch (bs) {
        SM4KS_CASE(0)
        SM4KS_CASE(1)
        SM4KS_CASE(2)
        SM4KS_CASE(3)
        default:
            break;
    }
#undef SM4KS_CASE
    return r;
}

/* Tight loop over all 27 crypto instructions: 29 instructions per iteration, so
 * the 25000-step sample stride walks every instruction position. */
static void crypto_loop(long n) {
    uint64_t v0 = 0x0123456789abcdefULL;
    uint64_t v1 = 0xfedcba9876543210ULL;
    __asm__ volatile(
        "1:\n"
        "pack %0, %0, %1\n"
        "packh %1, %1, %0\n"
        "packw %0, %0, %1\n"
        "brev8 %1, %0\n"
        "clmul %0, %0, %1\n"
        "clmulh %1, %1, %0\n"
        "xperm4 %0, %0, %1\n"
        "xperm8 %1, %1, %0\n"
        "aes64es %0, %0, %1\n"
        "aes64esm %1, %1, %0\n"
        "aes64ds %0, %0, %1\n"
        "aes64dsm %1, %1, %0\n"
        "aes64im %0, %0\n"
        "aes64ks1i %1, %0, 7\n"
        "aes64ks2 %0, %0, %1\n"
        "sha256sum0 %1, %0\n"
        "sha256sum1 %0, %1\n"
        "sha256sig0 %1, %0\n"
        "sha256sig1 %0, %1\n"
        "sha512sum0 %1, %0\n"
        "sha512sum1 %0, %1\n"
        "sha512sig0 %1, %0\n"
        "sha512sig1 %0, %1\n"
        "sm3p0 %1, %0\n"
        "sm3p1 %0, %1\n"
        "sm4ed %1, %1, %0, 0\n"
        "sm4ks %0, %0, %1, 1\n"
        "addi %[n], %[n], -1\n"
        "bnez %[n], 1b\n"
        : "+r"(v0), "+r"(v1), [n] "+r"(n)
        :
        : "memory");
    mix64(v0);
    mix64(v1);
}

/* ---------------- bit-manipulation references ---------------- */
static uint64_t ref_brev8(uint64_t x) {
    uint64_t o = 0;
    for (int i = 0; i < 8; i++) {
        uint32_t b = (uint32_t)((x >> (8 * i)) & 0xff);
        uint32_t r = 0;
        for (int j = 0; j < 8; j++) {
            r = (r << 1) | ((b >> j) & 1);
        }
        o |= (uint64_t)r << (8 * i);
    }
    return o;
}

static uint64_t ref_clmul(uint64_t a, uint64_t b) {
    uint64_t o = 0;
    for (int i = 0; i < 64; i++) {
        if ((b >> i) & 1) {
            o ^= a << i;
        }
    }
    return o;
}

static uint64_t ref_clmulh(uint64_t a, uint64_t b) {
    uint64_t o = 0;
    for (int i = 1; i < 64; i++) {
        if ((b >> i) & 1) {
            o ^= a >> (64 - i);
        }
    }
    return o;
}

static uint64_t ref_xperm4(uint64_t a, uint64_t b) {
    uint64_t o = 0;
    for (int i = 0; i < 16; i++) {
        uint32_t idx = (uint32_t)((b >> (4 * i)) & 0xf);
        o |= ((a >> (4 * idx)) & 0xf) << (4 * i);
    }
    return o;
}

static uint64_t ref_xperm8(uint64_t a, uint64_t b) {
    uint64_t o = 0;
    for (int i = 0; i < 8; i++) {
        uint32_t idx = (uint32_t)((b >> (8 * i)) & 0xff);
        if (idx < 8) {
            o |= ((a >> (8 * idx)) & 0xff) << (8 * i);
        }
    }
    return o;
}

static uint64_t ref_packw(uint64_t a, uint64_t b) {
    uint32_t v = (uint32_t)((a & 0xffff) | ((b & 0xffff) << 16));
    return (uint64_t)(int64_t)(int32_t)v;
}

static void check_bitmanip(void) {
    uint64_t x = 0x0123456789abcdefULL;
    for (int round = 0; round < 8; round++) {
        uint64_t a = x;
        uint64_t b = x * 0x9e3779b97f4a7c15ULL + 0x1234567ULL;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;

        expect_u64(i_pack(a, b), (a & 0xffffffffULL) | ((b & 0xffffffffULL) << 32));
        expect_u64(i_packh(a, b), (a & 0xff) | ((b & 0xff) << 8));
        expect_u64(i_packw(a, b), ref_packw(a, b));
        expect_u64(i_brev8(a), ref_brev8(a));
        expect_u64(i_clmul(a, b), ref_clmul(a, b));
        expect_u64(i_clmulh(a, b), ref_clmulh(a, b));
        expect_u64(i_xperm4(a, b), ref_xperm4(a, b));
        expect_u64(i_xperm8(a, b), ref_xperm8(a, b));
    }
    // Known xperm8 result: byte 7..0 of a emitted in order selected by b nibbles.
    expect_u64(
        i_xperm8(0x1122334455667788ULL, 0x0001020304050607ULL),
        0x8877665544332211ULL);
    // Out-of-range xperm8 index clears that byte.
    expect_u64(i_xperm8(~0ULL, 0x0808080808080808ULL), 0);
}

/* ---------------- AES-128 (FIPS-197) ---------------- */
typedef struct {
    uint64_t lo;
    uint64_t hi;
} aes_rk;

static void aes128_key_schedule(const uint8_t key[16], aes_rk rk[11]) {
    uint64_t lo, hi;
    memcpy(&lo, key, 8);
    memcpy(&hi, key + 8, 8);
    rk[0].lo = lo;
    rk[0].hi = hi;
    for (int r = 1; r < 11; r++) {
        uint64_t t = i_aes64ks1i(hi, (unsigned)(r - 1));
        uint64_t nlo = i_aes64ks2(t, lo);
        uint64_t nhi = i_aes64ks2(nlo, hi);
        lo = nlo;
        hi = nhi;
        rk[r].lo = lo;
        rk[r].hi = hi;
    }
}

static void aes128_encrypt(const uint8_t key[16], const uint8_t pt[16], uint8_t out[16]) {
    aes_rk rk[11];
    aes128_key_schedule(key, rk);
    uint64_t lo, hi;
    memcpy(&lo, pt, 8);
    memcpy(&hi, pt + 8, 8);
    lo ^= rk[0].lo;
    hi ^= rk[0].hi;
    for (int r = 1; r < 10; r++) {
        uint64_t nlo = i_aes64esm(lo, hi) ^ rk[r].lo;
        uint64_t nhi = i_aes64esm(hi, lo) ^ rk[r].hi;
        lo = nlo;
        hi = nhi;
    }
    uint64_t clo = i_aes64es(lo, hi) ^ rk[10].lo;
    uint64_t chi = i_aes64es(hi, lo) ^ rk[10].hi;
    memcpy(out, &clo, 8);
    memcpy(out + 8, &chi, 8);
}

static void aes128_decrypt(const uint8_t key[16], const uint8_t ct[16], uint8_t out[16]) {
    aes_rk rk[11];
    aes128_key_schedule(key, rk);
    uint64_t lo, hi;
    memcpy(&lo, ct, 8);
    memcpy(&hi, ct + 8, 8);
    lo ^= rk[10].lo;
    hi ^= rk[10].hi;
    for (int r = 9; r >= 1; r--) {
        uint64_t dlo = i_aes64im(rk[r].lo);
        uint64_t dhi = i_aes64im(rk[r].hi);
        uint64_t nlo = i_aes64dsm(lo, hi) ^ dlo;
        uint64_t nhi = i_aes64dsm(hi, lo) ^ dhi;
        lo = nlo;
        hi = nhi;
    }
    uint64_t plo = i_aes64ds(lo, hi) ^ rk[0].lo;
    uint64_t phi = i_aes64ds(hi, lo) ^ rk[0].hi;
    memcpy(out, &plo, 8);
    memcpy(out + 8, &phi, 8);
}

static void check_aes128(void) {
    static const uint8_t key[16] = {0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
                                    0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f};
    static const uint8_t pt[16] = {0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77,
                                   0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff};
    static const uint8_t expected[16] = {0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30,
                                         0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4, 0xc5, 0x5a};
    uint8_t ct[16];
    uint8_t back[16];
    aes128_encrypt(key, pt, ct);
    aes128_decrypt(key, ct, back);
    for (int i = 0; i < 16; i++) {
        if (ct[i] != expected[i]) {
            fails++;
        }
        if (back[i] != pt[i]) {
            fails++;
        }
    }
    mix(ct, 16);
    mix(back, 16);
    // aes64ks1i rnum=10 has no rotation and zero rcon; exercise it explicitly.
    mix64(i_aes64ks1i(0x0102030405060708ULL, 10));
}

/* ---------------- SM4 known vector ---------------- */
static uint32_t swap32(uint32_t x) {
    return (x >> 24) | ((x >> 8) & 0x0000ff00u) | ((x << 8) & 0x00ff0000u) | (x << 24);
}

static void check_sm4(void) {
    static const uint32_t FK[4] = {0xa3b1bac6u, 0x56aa3350u, 0x677d9197u, 0xb27022dcu};
    static const uint32_t CK[32] = {
        0x00070e15u, 0x1c232a31u, 0x383f464du, 0x545b6269u, 0x70777e85u, 0x8c939aa1u,
        0xa8afb6bdu, 0xc4cbd2d9u, 0xe0e7eef5u, 0xfc030a11u, 0x181f262du, 0x343b4249u,
        0x50575e65u, 0x6c737a81u, 0x888f969du, 0xa4abb2b9u, 0xc0c7ced5u, 0xdce3eaf1u,
        0xf8ff060du, 0x141b2229u, 0x30373e45u, 0x4c535a61u, 0x686f767du, 0x848b9299u,
        0xa0a7aeb5u, 0xbcc3cad1u, 0xd8dfe6edu, 0xf4fb0209u, 0x10171e25u, 0x2c333a41u,
        0x484f565du, 0x646b7279u,
    };
    static const uint32_t key[4] = {0x01234567u, 0x89abcdefu, 0xfedcba98u, 0x76543210u};
    static const uint32_t expected[4] = {0x681edf34u, 0xd206965eu, 0x86b3e94fu, 0x536e4246u};
    // The instructions work on the byte-swapped word representation R = bswap(W);
    // the ciphertext is (X35, X34, X33, X32).
    uint32_t k[4];
    for (int i = 0; i < 4; i++) {
        k[i] = swap32(key[i]) ^ swap32(FK[i]);
    }
    uint32_t rk[32];
    for (int r = 0; r < 32; r++) {
        uint32_t b = k[1] ^ k[2] ^ k[3] ^ swap32(CK[r]);
        uint64_t acc = 0;
        for (unsigned bs = 0; bs < 4; bs++) {
            acc = i_sm4ks(acc, (uint64_t)b, bs);
        }
        rk[r] = k[0] ^ (uint32_t)acc;
        k[0] = k[1];
        k[1] = k[2];
        k[2] = k[3];
        k[3] = rk[r];
    }
    uint32_t x[4];
    for (int i = 0; i < 4; i++) {
        x[i] = swap32(key[i]);
    }
    for (int r = 0; r < 32; r++) {
        uint32_t b = x[1] ^ x[2] ^ x[3] ^ rk[r];
        uint64_t acc = 0;
        for (unsigned bs = 0; bs < 4; bs++) {
            acc = i_sm4ed(acc, (uint64_t)b, bs);
        }
        uint32_t next = x[0] ^ (uint32_t)acc;
        x[0] = x[1];
        x[1] = x[2];
        x[2] = x[3];
        x[3] = next;
    }
    uint32_t ct[4] = {swap32(x[3]), swap32(x[2]), swap32(x[1]), swap32(x[0])};
    for (int i = 0; i < 4; i++) {
        if (ct[i] != expected[i]) {
            fails++;
        }
    }
    mix(ct, 16);
    mix(rk, sizeof(rk));
}

/* ---------------- SHA-256 single block "abc" ---------------- */
static uint32_t rotr32(uint32_t x, unsigned n) { return (x >> n) | (x << (32 - n)); }
static uint64_t rotr64(uint64_t x, unsigned n) { return (x >> n) | (x << (64 - n)); }
static uint32_t rotl32(uint32_t x, unsigned n) { return (x << n) | (x >> (32 - n)); }

static void check_sha256(void) {
    static const uint32_t K[64] = {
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
    static const uint32_t expect_h[8] = {0xba7816bfu, 0x8f01cfeau, 0x414140deu, 0x5dae2223u,
                                         0xb00361a3u, 0x96177a9cu, 0xb410ff61u, 0xf20015adu};
    uint8_t block[64];
    memset(block, 0, sizeof(block));
    block[0] = 'a';
    block[1] = 'b';
    block[2] = 'c';
    block[3] = 0x80;
    block[63] = 24;
    uint32_t w[64];
    for (int i = 0; i < 16; i++) {
        w[i] = ((uint32_t)block[i * 4] << 24) | ((uint32_t)block[i * 4 + 1] << 16) |
               ((uint32_t)block[i * 4 + 2] << 8) | (uint32_t)block[i * 4 + 3];
    }
    for (int i = 16; i < 64; i++) {
        uint32_t s0 = (uint32_t)i_sha256sig0((uint64_t)w[i - 15]);
        uint32_t s1 = (uint32_t)i_sha256sig1((uint64_t)w[i - 2]);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint32_t h[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au,
                     0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
    uint32_t a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7];
    for (int i = 0; i < 64; i++) {
        uint32_t s1 = (uint32_t)i_sha256sum1((uint64_t)e);
        uint32_t ch = (e & f) ^ (~e & g);
        uint32_t t1 = hh + s1 + ch + K[i] + w[i];
        uint32_t s0 = (uint32_t)i_sha256sum0((uint64_t)a);
        uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint32_t t2 = s0 + maj;
        hh = g;
        g = f;
        f = e;
        e = d + t1;
        d = c;
        c = b;
        b = a;
        a = t1 + t2;
    }
    uint32_t out[8] = {h[0] + a, h[1] + b, h[2] + c, h[3] + d,
                       h[4] + e, h[5] + f, h[6] + g, h[7] + hh};
    for (int i = 0; i < 8; i++) {
        if (out[i] != expect_h[i]) {
            fails++;
        }
    }
    mix(out, sizeof(out));
}

static void check_sha512_sm3(void) {
    uint64_t y = 0x0123456789abcdefULL;
    for (int round = 0; round < 8; round++) {
        uint64_t x = y;
        y ^= y << 13;
        y ^= y >> 7;
        y ^= y << 17;
        expect_u64(i_sha512sig0(x), rotr64(x, 1) ^ rotr64(x, 8) ^ (x >> 7));
        expect_u64(i_sha512sig1(x), rotr64(x, 19) ^ rotr64(x, 61) ^ (x >> 6));
        expect_u64(i_sha512sum0(x), rotr64(x, 28) ^ rotr64(x, 34) ^ rotr64(x, 39));
        expect_u64(i_sha512sum1(x), rotr64(x, 14) ^ rotr64(x, 18) ^ rotr64(x, 41));
        uint32_t w = (uint32_t)x;
        expect_u64(i_sm3p0(x), (uint64_t)(int64_t)(int32_t)(w ^ rotl32(w, 9) ^ rotl32(w, 17)));
        expect_u64(i_sm3p1(x), (uint64_t)(int64_t)(int32_t)(w ^ rotl32(w, 15) ^ rotl32(w, 23)));
    }
    // Cross-check the transform helpers against the SHA-256 software forms.
    uint32_t q = 0x9e3779b9u;
    if ((uint32_t)i_sha256sig0((uint64_t)q) != (rotr32(q, 7) ^ rotr32(q, 18) ^ (q >> 3))) {
        fails++;
    }
    if ((uint32_t)i_sha256sig1((uint64_t)q) != (rotr32(q, 17) ^ rotr32(q, 19) ^ (q >> 10))) {
        fails++;
    }
    if ((uint32_t)i_sha256sum0((uint64_t)q) != (rotr32(q, 2) ^ rotr32(q, 13) ^ rotr32(q, 22))) {
        fails++;
    }
    if ((uint32_t)i_sha256sum1((uint64_t)q) != (rotr32(q, 6) ^ rotr32(q, 11) ^ rotr32(q, 25))) {
        fails++;
    }
    mix64(q);
}

__attribute__((noreturn)) void _start(void) {
    wl_puts("SIMIR_WORKLOAD_BEGIN crypto-zk\n");
    ck = 0xcbf29ce484222325ULL;
    fails = 0;
    crypto_loop(60000);
    check_bitmanip();
    check_aes128();
    check_sm4();
    check_sha256();
    check_sha512_sm3();
    mix64((uint64_t)fails);
    wl_puts(fails == 0 ? "LINUX_CRYPTO_OK\n" : "LINUX_CRYPTO_FAIL\n");
    wl_puts("SIMIR_WORKLOAD_DONE crypto-zk checksum=0x");
    wl_put_hex16(ck);
    wl_puts("\nSIMIR_BOOT_OK\n");
    for (;;) {
        __asm__ volatile("" ::: "memory");
    }
}
