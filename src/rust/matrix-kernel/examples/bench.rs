// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Same-host PERF-16 measured rows for the host matrix kernel leaf (ADR 0067).
//! Run with `cargo run -p matrix-kernel --release --example bench`.

use std::time::Instant;

use hostsimd::Backend;
use matrix_ir::{DType, MmaShape};
use matrix_kernel::{active_backend, gemm_accumulate};

fn run_i8(backend: Backend, iterations: u32) {
    let shape = MmaShape::new(16, 16, 16);
    let a: Vec<u8> = (0..256).map(|i| ((i % 3) + 1) as u8).collect();
    let b: Vec<u8> = (0..256).map(|i| ((i % 5) + 1) as u8).collect();
    let mut c = vec![0u8; 256];
    let _ = gemm_accumulate(
        DType::I8,
        shape,
        &a,
        16,
        16,
        &b,
        16,
        16,
        &mut c,
        false,
        false,
        false,
        backend,
    )
    .expect("i8 gemm");
    let start = Instant::now();
    for _ in 0..iterations {
        let _ = gemm_accumulate(
            DType::I8,
            shape,
            &a,
            16,
            16,
            &b,
            16,
            16,
            &mut c,
            false,
            false,
            false,
            backend,
        )
        .expect("i8 gemm");
    }
    let elapsed = start.elapsed();
    println!(
        "{{\"dtype\":\"i8\",\"shape\":\"16x16x16\",\"requested\":\"{}\",\"used\":\"{}\",\"iterations\":{},\"ns_per_op\":{}}}",
        backend.name(),
        active_backend(DType::I8, backend).name(),
        iterations,
        elapsed.as_nanos() / u128::from(iterations),
    );
}

fn run_fp32(backend: Backend, iterations: u32) {
    let shape = MmaShape::new(16, 16, 16);
    let one = 1.0f32.to_bits();
    let a: Vec<u8> = (0..256).flat_map(|_| one.to_le_bytes()).collect();
    let mut c = vec![0u8; 256 * 4];
    let start = Instant::now();
    for _ in 0..iterations {
        gemm_accumulate(
            DType::Fp32,
            shape,
            &a,
            16,
            16,
            &a,
            16,
            16,
            &mut c,
            false,
            false,
            false,
            backend,
        )
        .expect("fp32 gemm");
    }
    let elapsed = start.elapsed();
    assert_eq!(
        u32::from_le_bytes(c[0..4].try_into().unwrap()),
        16.0f32.to_bits()
    );
    println!(
        "{{\"dtype\":\"fp32\",\"shape\":\"16x16x16\",\"requested\":\"{}\",\"used\":\"{}\",\"iterations\":{},\"ns_per_op\":{}}}",
        backend.name(),
        active_backend(DType::Fp32, backend).name(),
        iterations,
        elapsed.as_nanos() / u128::from(iterations),
    );
}

fn run_bf16(backend: Backend, iterations: u32) {
    let shape = MmaShape::new(16, 16, 16);
    let a: Vec<u8> = (0..256).flat_map(|_| 0x3f80u16.to_le_bytes()).collect();
    let mut c = vec![0u8; 256 * 2];
    let start = Instant::now();
    for _ in 0..iterations {
        gemm_accumulate(
            DType::Bf16,
            shape,
            &a,
            16,
            16,
            &a,
            16,
            16,
            &mut c,
            false,
            false,
            false,
            backend,
        )
        .expect("bf16 gemm");
    }
    let elapsed = start.elapsed();
    assert_eq!(u16::from_le_bytes(c[0..2].try_into().unwrap()), 0x4180);
    println!(
        "{{\"dtype\":\"bf16\",\"shape\":\"16x16x16\",\"requested\":\"{}\",\"used\":\"{}\",\"iterations\":{},\"ns_per_op\":{}}}",
        backend.name(),
        active_backend(DType::Bf16, backend).name(),
        iterations,
        elapsed.as_nanos() / u128::from(iterations),
    );
}

fn main() {
    println!("{{\"schema\":\"simir.perf16-bench/0.1\"}}");
    for backend in [Backend::Scalar, Backend::Sse2, Backend::Avx2] {
        if !(backend.is_scalar() || backend.is_available()) {
            continue;
        }
        run_i8(backend, 200_000);
        run_fp32(backend, 20_000);
        run_bf16(backend, 20_000);
    }
}
