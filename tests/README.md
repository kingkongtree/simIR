# Tests

Policy: docs/architecture/cli-config-testing.md and track/COVERAGE.md.
- tests/guest/ — primary ISA/feature tests: small bare-metal RISC-V ELF binaries built from
  source, self-checking, run on simIR and QEMU/Spike/Sail. C4 adds tests/guest/priv/,
  C5-BOOT adds tests/guest/c5/ (Sv57, W|X parity, M-mode ACLINT/PLIC/UART IRQs), C5-SMP adds
  tests/guest/smp/ (N-hart harness (default 2, `SMP_HARTS` 1..=8) + 4 guests; QEMU -smp 2
  vs simctl --harts 2; common/smp_probe.c built `-DSMP_HARTS=8` by guest.rs).
  37 guest binaries total (36 pass + 1 expected negative).
- tests/cosim/ — C6-COSIM probe guests, deliberately OUTSIDE the auto-discovered
  tests/guest differential: uart_stream.c runs only on QEMU with the UART wired to a
  socket chardev (cosim-proto/tests/qemu_chardev_probe.rs, ignored; ADR 0009).
- Rust #[test] — module/interface guards only (decoder, IR/events, board/memory, MMU/PMP,
  CSR/traps, bus, config, checkpoint, timing math); timing integration tests use real guest
  traces and print TIMING_ROW data. C4 adds privilege/MMU/PMP UTs; C5-BOOT adds fabric/boot/
  DTB/CLI/IRQ UTs; C5-SMP adds SmpMachine/multi-hart DTB/CLI/per-hart ACLINT/PLIC/reservation
  UTs and the N-hart guest harness (default 2 harts, 1..=8, plus an 8-hart probe); D0 adds
  boot checkpoint identity/boot CLI, debug CSR/translate/MMIO-peek and GDB trap/SMP tests.
  Workspace UT/gate counts are in STATUS.md.
- simctl/tests/vlite.rs (**T-VLITE**, I-008) — env-located upstream riscv-tests subset
  (rv64ui/rv64um/rv64ua, via `SIM_RISCV_TESTS` or the sibling riscv-tests checkout) vs QEMU,
  a deterministic self-authored random-instruction differential (16 programs x 64 body
  instructions, UART checksum + exit compare vs QEMU), and an env-gated Spike/Sail HTIF
  tool probe (`SIM_SPIKE`/`SIM_SAIL`; runs an HTIF guest when executable binaries are set,
  not a differential against simIR; SKIP when absent — missing tools never fail the default
  check).
  Linux boot
  gates live in simctl/tests/linux_boot.rs: default L0 layout fit + cache-key test, plus
  ignored/cached/background QEMU L2/L3 full-rootfs, QEMU minimal-init UP/SMP and simIR
  minimal-init UP/SMP gates (external SIM_LINUX_FW/KERNEL, +INITRD for full L2/L3; logs in
  gitignored evidence/log; frozen testkit::ORACLE_CPU markers; ADR 0005/0006). No golden logs
  in git. All fast paths are tracked as host acceleration in track/HOST-ACCEL.md.
- No legacy harness (archived at 796a6b4c), no report dirs/checksums, no golden log files.
