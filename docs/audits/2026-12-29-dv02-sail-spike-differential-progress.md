# DV-02 progress: Sail/Spike differential and RVVTS adapter (2026-12-29)

DV-02 stays **Open**. This record covers the Sail reference pin, the Sail/Spike differential
over the upstream riscv-tests ISA suite, and the RVVTS adapter scaffold; the RVVTS vector
compliance run and deviation closure remain.

## Reference pins

- **Sail RISC-V**: release tag `2026-12-28-63268e3` (commit
  63268e3e764eba0fb5b2ae508a1ef15f25d35b33), prebuilt
  `sail-riscv-Linux-x86_64.tar.gz` from the upstream release; binary
  `bin/sail_riscv_sim`, `--version` prints 63268e3. Env-level path via
  `SIM_SAIL_BIN` (worktree asset `.stage/dv-assets/sail-riscv/...`).
- **Spike**: existing prebuilt `Spike RISC-V ISA Simulator 1.1.1-dev`
  (`../fvp/temps/spike-x86_64`, sha256
  `f9295c1fb52a2a76ef21456490ff2db1ab822a722259e9934fde28f95d4bd088`). Env-level path via
  `SIM_SPIKE_BIN`; used as fallback reference with an explicit ISA string.
- **RVVTS**: source pin `chipsalliance/riscv-vector-tests` commit
  f76bff121dce91b6b23e1d37be77a5e44af914c3 fetched from the codeload tarball
  (`.stage/dv-assets/rvvts`, env `SIM_RVVTS_DIR` for prebuilt stage2 ELFs). The generator
  requires `riscv64-unknown-elf-gcc` with RVV 1.0, Go 1.19+, a patched `pspike`, and
  `riscv-pk` for user mode; this host has none of the three toolchain pieces installed and
  no prebuilt stage2 ELF tree, so RVVTS execution is currently a clean SKIP.

## Sail/Spike differential result

Tool: [tools/dv/sail_spike_diff.py](../../tools/dv/sail_spike_diff.py). Each upstream
riscv-tests source is compiled twice with LLVM 21: a simIR ELF through the patched
`write_tohost` writer (sifive_test at `0x100000`), and an unpatched HTIF ELF for Sail and
Spike. Pass/fail outcomes are compared per test; deviations are classified by side
(`simir_vs_reference`, `sail_vs_spike`, `resource`).

Command: 9 suites `rv64ui,rv64um,rv64ua,rv64uf,rv64ud,rv64uc,rv64uzba,rv64uzbb,rv64uzbs`,
150 tests, assets as pinned above, JSON summary saved in `evidence/log/`.

| Suite | Total | Match | Deviation | Skip |
|---|---:|---:|---:|---:|
| rv64ui | 54 | 53 | 1 | 0 |
| rv64um | 13 | 13 | 0 | 0 |
| rv64ua | 19 | 19 | 0 | 0 |
| rv64uf | 11 | 11 | 0 | 0 |
| rv64ud | 12 | 12 | 0 | 0 |
| rv64uc | 1 | 1 | 0 | 0 |
| rv64uzba | 8 | 8 | 0 | 0 |
| rv64uzbb | 24 | 24 | 0 | 0 |
| rv64uzbs | 8 | 8 | 0 | 0 |

- Total: 150, match 149, deviation 1, skip 0.
- Deviation `rv64ui/ma_data`: simIR PASS, Sail PASS, Spike FAIL (`tohost=668`). Classified
  `sail_vs_spike` and attributed to the Spike 1.1.1-dev fallback trapping misaligned data
  accesses (its build exposes no misaligned-access enable flag); Sail and simIR both allow
  the test's misaligned path. This is a fallback-configuration deviation, not a simIR
  deviation; recorded for the Spike reference pin refresh.
- Claim scope: per-suite outcome agreement over the listed upstream source tests, not
  full-ISA compliance and not a formal proof.

## RVVTS adapter

Tool: [tools/dv/rvvts_suite.py](../../tools/dv/rvvts_suite.py), wired into
[scripts/check-dv.sh](../../scripts/check-dv.sh) behind `SIM_RVVTS_DIR`. It collects
prebuilt stage2 ELFs, runs Sail (default) and Spike (fallback), and optionally simIR on a
converted ELF tree (`SIM_RVVTS_SIMIR_DIR`), classifying deviations by side. Without
`SIM_RVVTS_DIR` it prints `RVVTS_SUITE ... pin=f76bff12... SKIP` and exits 0.

Unit coverage: [tools/dv/test_dv_probes.py](../../tools/dv/test_dv_probes.py) adds
Sail/Spike classification and skip tests plus the RVVTS skip/pin test (13 tests pass).

## Remaining for closure

1. Provision the RVVTS generator prerequisites (RVV-capable `riscv64-unknown-elf-gcc`, Go
   1.19+, patched `pspike`, `riscv-pk`) or a prebuilt stage2 ELF tree, generate tests,
   and run simIR (sifive_test-converted) against Sail with Spike fallback.
2. Produce the pinned pass/fail summary and classify every RVVTS positive/negative
   deviation, including the reported Sail-vs-Spike RVV differences.

Status: superseded by the [DV-02 closure record](2026-12-29-dv02-sail-spike-rvvts-closure.md) (RVVTS stage2 subset generated and 10/10 matched; DV-02 closed 2026-12-29).
