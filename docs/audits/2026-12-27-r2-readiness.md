# R2 readiness verification report (2026-12-27)

Scope: old R2 — CPU vector, matrix, SIMD, and NPU domains. Result: **READY for release**;
functional development, test execution, and release configuration are complete with no
blocking defects. This is an append-only verification record; baseline hashes live in
[docs/BASELINES.md](../BASELINES.md).

## Functional completeness

| Capability | Evidence | State |
|---|---|---|
| `rvv` CPU vector profile (Zve64x integer, VLEN=128) | ADR 0025, ISA profile table, ISA completeness rows, register covered capabilities | Delivered |
| `rvv-fp` full V floating point profile | ADR 0035, ISA profile table, register covered capabilities | Delivered |
| Deterministic NPU accelerator domain (`virt-accel`, ACC-01) | ADR 0036, board/profile docs | Delivered |
| Matrix tile accelerator domain (ACC-02) | ADR 0037, board/profile docs | Delivered |
| Host-SIMD integer vector and matrix kernels (ACC-03) | ADR 0038, hostsimd crate and leaves | Delivered |
| GPU SIMT domain (`virt-simt`, ACC-04) | ADR 0039, simt crate and board presets | Delivered |

## Test execution evidence

- `scripts/check.sh`: rc=0; includes `cargo fmt --check`, `clippy -D warnings`, docs gate
  (26 files), docs self-test R1-R10, perf/FFI checks, `cargo test --workspace --release`,
  KB unit tests, and KB eval 139/139 = 100%.
- R2 domain tests are part of the workspace tests: `machine` accelerator/SIMT/leaf tests,
  ISA vector decode/execution tests, `accel`/`simt`/`hostsimd` unit tests, and the
  hermetic CLI/config/checkpoint/trace tests.
- Refreshed eight-workload Linux perf matrix is consistent (336 runs, 112 groups), and
  boot-gap tests are all-pass (11/11).

## Release configuration

- Profile contracts and ISA completeness rows are present in [ISA.md](../ISA.md);
  profile/board bindings and capability status are in the documentation map.
- CI/CD: [.github/workflows/ci.yml](../../.github/workflows/ci.yml) runs `scripts/check.sh`
  on push/PR to `main`; the Linux ignored workload gate remains asset-gated and uses the
  pinned upstream table in [cli-config-testing.md §6](../dev/cli-config-testing.md#6-pinned-upstream-assets-and-references).
- Dependency state: Cargo lockfile and pinned upstream assets are unchanged; no new
  third-party dependency was introduced by R2.

## Known limitations (non-blocking)

- Linux workload coverage gaps remain tracked outside R2 delivery: `COV-01` (real RVV
  Linux workload), `COV-06` (accelerator/SIMT Linux workload), and the general profile
  coverage matrix gap `COV-02`.
- External reference suites (Spike/Sail/formal) are not part of the maintained gate;
  this is recorded in ISA known limitations.
- No R2-specific release blocker or unresolved defect was found in this verification.
