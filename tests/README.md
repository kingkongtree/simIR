# Tests

Evidence rules, counts, profile/oracle identities, and known limitations are defined in
[VERIFICATION.md](../docs/VERIFICATION.md). Harness architecture is documented in
[cli-config-testing.md](../docs/architecture/cli-config-testing.md).

- `tests/guest/` — base guest differentials. Small bare-metal RISC-V ELF binaries are
  built from source, self-check, and run on simIR and the frozen QEMU oracle. Areas cover
  base ISA, traps, privilege, MMU, PMP, SMP, board devices, timing payloads, and the
  expected-negative case.
- `tests/guest-{sstc,svadu,aia,hypervisor,hypervisor-aia}/` — per-profile guest suites with their own frozen
  `ORACLE_*` CPU strings, `--profile` selection, and differential tests.
- `tests/guest-rvv/` — `rvv` (Zve64x integer vector, VLEN=128) guests built with
  `-march=..._zve64x` and driven by `simctl/tests/rvv_guest.rs` with the local
  `ORACLE_RVV_CPU`.
- `tests/guest-uart-parity/` — UART8250 QEMU 11.1.3 multi-byte and lane parity guest,
  driven by `simctl/tests/uart_parity_guest.rs`.
- `tests/cosim/` — co-simulation probe guests outside the auto-discovered guest tree.
  `uart_stream.c` runs only on QEMU with a socket chardev.
- `tests/linux/` — minimal initramfs source, KVM host init, and flat VS guest payload for
  the Linux boot and KVM-host gates.
- Rust `#[test]` functions guard module and interface invariants. Timing integration tests
  use real guest traces and print `TIMING_ROW` records.
- `simctl/tests/upstream_differential.rs` — environment-gated upstream riscv-tests subset, deterministic
  self-authored random differential, and Spike/Sail tool probe.
- `simctl/tests/mc_xcheck.rs` — environment-gated LLVM MC cross-check for 32-bit and RVC
  encodings.
- `simctl/tests/linux_boot.rs`, `sstc_linux_boot.rs`, `aia_linux_boot.rs`,
  `hypervisor_aia_linux_boot.rs`, and `kvm_host_boot.rs` — ignored, cached Linux gates with external
  assets.
- No legacy harness, report directory, checksum file, or golden log is kept in git.
