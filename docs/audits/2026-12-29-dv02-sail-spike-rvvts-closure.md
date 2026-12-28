# DV-02 closure: Sail/Spike differential and RVVTS vector compliance (2026-12-29)

DV-02 is closed: Sail is pinned as the default reference, Spike as the fallback, the
upstream riscv-tests differential is recorded, and an RVVTS stage2 subset is generated,
converted for simIR, and compared across simIR, Sail, and Spike with every deviation
classified. Earlier progress and blockers are in the
[progress record](2026-12-29-dv02-sail-spike-differential-progress.md).

## Reference pins

- **Sail RISC-V**: release `2026-12-28-63268e3` (commit 63268e3e764eba0fb5b2ae508a1ef15f25d35b33),
  prebuilt `sail-riscv-Linux-x86_64/bin/sail_riscv_sim` via `SIM_SAIL_BIN`.
- **Spike**: prebuilt `Spike RISC-V ISA Simulator 1.1.1-dev`
  (`../fvp/temps/spike-x86_64`, sha256
  f9295c1fb52a2a76ef21456490ff2db1ab822a722259e9934fde28f95d4bd088), env `SIM_SPIKE_BIN`.
- **RVVTS**: `chipsalliance/riscv-vector-tests` source commit
  f76bff121dce91b6b23e1d37be77a5e44af914c3; test environment submodule
  `riscv/riscv-test-env` commit a1c373ec89a3500630bafabf406108a8fc568bcc (fetched as
  tarball into `env/riscv-test-env`, env `SIM_RVVTS_DIR` for prebuilt stage2 ELFs).
- **Generator toolchain (env-level, not bundled)**: Go 1.25.1 (`go.dev` tarball),
  clang-21 wrapper named `riscv64-unknown-elf-gcc` targeting riscv64-unknown-elf with
  ld.lld (`-march=rv64gcv_zfh_zvfh -mabi=lp64d`), and `pspike` compiled from
  `pspike/pspike.cc` against the existing t3 Spike libraries
  (`fvp/temps/t3/riscv-isa-sim/build/libriscv.a`, `libfesvr.a`). Generator recipe:
  `pspike` writes stage2 patches, `build/merger` merges them, stage2 ELFs are
  compiled in machine mode at `VLEN=128 XLEN=64` for the five-instruction subset
  `vadd.vv|vsub.vv|vle8.v|vse8.v|vmerge.vvm` (10 stage2 tests). Local asset-only build
  tweaks: lld-compatible `FLAGS(5)` in the test-env `link.ld` and the clang wrapper
  dropping GCC-only `-fno-tree-loop-distribute-patterns`.
- **simIR conversion**: a copy of `env/riscv-test-env` with the
  [upstream_suite.py](../../tools/dv/upstream_suite.py) `write_tohost` patch maps
  pass/fail to sifive_test (`0x5555`/`0x3333 | test>>1<<16`); stage2 ELFs are recompiled
  with that header into `bin/stage2-simir` and run with `--profile rvv`.

## Results

Sail/Spike differential over upstream riscv-tests (`tools/dv/sail_spike_diff.py`):
9 suites, 150 tests, 149 match, 1 classified `sail_vs_spike` deviation
(`rv64ui/ma_data`: simIR PASS, Sail PASS, Spike FAIL due to its strict
misaligned-access trap).

RVVTS stage2 subset (`tools/dv/rvvts_suite.py`; Sail config `vlen_exp=7` for VLEN=128,
Spike ISA rv64gcv_zfh_zvfh_zvl128b_zve64d_zfh_zfhmin_zvfh, simIR `--profile rvv`):

| Test | simIR | Sail | Spike | Class |
|---|---|---|---|---|
| vadd_vv-0 | pass | pass | pass | match |
| vadd_vv-1 | pass | pass | pass | match |
| vadd_vv-2 | pass | pass | pass | match |
| vsub_vv-0 | pass | pass | pass | match |
| vsub_vv-1 | pass | pass | pass | match |
| vsub_vv-2 | pass | pass | pass | match |
| vle8_v-0 | pass | pass | pass | match |
| vse8_v-0 | pass | pass | pass | match |
| vmerge_vvm-0 | pass | pass | pass | match |
| vmerge_vvm-1 | pass | pass | pass | match |

- Total: 10, match 10, deviation 0. JSON summary: `evidence/log/dv02-rvvts-diff.json`.
- Configuration attribution: a first Sail run on the default `vlen_exp=8` (VLEN=256)
  config failed `vadd_vv-0` at test 4 on VLEN=128 ELFs; with `vlen_exp=7` Sail passes.
  That was a reference-config mismatch, not a model deviation.
- Initial simIR runs without `--profile rvv` trapped on vector instructions (profile not
  enabled); with `--profile rvv` all 10 tests pass at the pinned steps (`vadd_vv-0`
  9349 steps, `vle8_v-0` 7904, `vmerge_vvm-0` 13630, `vse8_v-0` 7527).
- Claim scope: the pinned Sail/Spike differential covers the 9 upstream riscv-tests ISA
  source suites; RVVTS coverage is a 10-test machine-mode VLEN=128 subset generated from
  the pinned generator, not the full 629-config RVVTS matrix; no full vector compliance
  or formal proof claim.
- Unit tests: `tools/dv/test_dv_probes.py` 13 tests pass; `scripts/check-dv.sh` passes
  (bounded formal grid 1668 cases, upstream adapter 150/150, random differential 16/16,
  Sail/Spike differential with 1 classified deviation, RVVTS adapter 10/10 with assets).
