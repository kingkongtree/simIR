/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* WORK-01 ISP 3x3 convolution workload (deterministic, no input).
 * Applies an 8-channel 3x3 convolution over a 32x32x3 uint8 image with border
 * replication, saturating to uint8, repeated for a fixed frame count. Prints
 * SIMIR_WORKLOAD_BEGIN/DONE markers with a 64-bit checksum. */
#include <stdint.h>

#include "runtime.h"

#define W 32
#define H 32
#define CIN 3
#define COUT 8
#define FRAMES 12

static uint8_t img[W * H * CIN];
static uint8_t out[W * H * COUT];
static int8_t kernel[COUT * CIN * 3 * 3];

static uint32_t lcg_state = 0x9e3779b9u;
static uint32_t lcg(void) {
    lcg_state = lcg_state * 1103515245u + 12345u;
    return lcg_state;
}

static void init(void) {
    int i;
    for (i = 0; i < W * H * CIN; i++) img[i] = (uint8_t)(lcg() >> 24);
    for (i = 0; i < COUT * CIN * 9; i++) kernel[i] = (int8_t)((int)(lcg() >> 26) - 32);
}

static int clamp_u8(int v) { return v < 0 ? 0 : (v > 255 ? 255 : v); }

static int get_px(int x, int y, int c) {
    if (x < 0) x = 0;
    if (x >= W) x = W - 1;
    if (y < 0) y = 0;
    if (y >= H) y = H - 1;
    return img[(y * W + x) * CIN + c];
}

int run_isp_conv(void) {
    int f, o, y, x, c, ky, kx;
    uint64_t sum = 0xcbf29ce484222325ULL;
    init();
    for (f = 0; f < FRAMES; f++) {
        for (o = 0; o < COUT; o++) {
            for (y = 0; y < H; y++) {
                for (x = 0; x < W; x++) {
                    int acc = 0;
                    for (c = 0; c < CIN; c++) {
                        for (ky = -1; ky <= 1; ky++) {
                            for (kx = -1; kx <= 1; kx++) {
                                int k = kernel[((o * CIN + c) * 3 + (ky + 1)) * 3 + (kx + 1)];
                                acc += k * get_px(x + kx, y + ky, c);
                            }
                        }
                    }
                    int v = clamp_u8((acc >> 4) + 128);
                    out[(y * W + x) * COUT + o] = (uint8_t)v;
                    sum ^= (uint64_t)v;
                    sum *= 0x100000001b3ULL;
                }
            }
        }
        /* Feed the output back into the input for the next frame (deterministic). */
        for (y = 0; y < H; y++) {
            for (x = 0; x < W; x++) {
                for (c = 0; c < CIN; c++) {
                    img[(y * W + x) * CIN + c] =
                        out[(y * W + x) * COUT + c];
                }
            }
        }
    }
    wl_puts("SIMIR_WORKLOAD_BEGIN isp-conv\n");
    wl_puts("SIMIR_WORKLOAD_DONE isp-conv checksum=0x");
    wl_put_hex16(sum);
    wl_puts("\nSIMIR_BOOT_OK\n");
    return 0;
}
