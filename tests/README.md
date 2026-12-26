# Tests

Policy: [cli-config-testing.md](../docs/architecture/cli-config-testing.md) and
[COVERAGE.md](../docs/track/COVERAGE.md).

- tests/guest/ — primary ISA/feature evidence: small bare-metal RISC-V ELF binaries built
  from source, self-checking, run on simIR and QEMU. Areas: priv/ (S/U privilege, MMU incl.
  Sv57, W|X parity, PMP, S-mode delegated/vectored IRQ), c5/ (M-mode ACLINT/PLIC/UART IRQs),
  smp/ (N-hart harness, default 2, `SMP_HARTS` 1..=8, plus 4 guests; QEMU -smp 2 vs simctl
  --harts 2; common/smp_probe.c built `-DSMP_HARTS=8` by guest.rs), platform/
  (qemu-virt-full devices).
  38 guest binaries total (37 pass + 1 expected negative).
- tests/guest-{x1,x2,aia,h,h-virt}/ — per-profile guest suites with their own frozen
  `ORACLE_*` CPU strings, `--profile` selection and simctl differential tests
  (x1/x2/aia/h/h-virt; `h-virt` runs QEMU `-machine virt,aia=aplic-imsic,aia-guests=1`).
- tests/guest-uart-parity/ — UART8250 QEMU 11.1.3 multi-byte/lane parity guest
  (`uart_parity.c`, T-UART-PARITY, I-062), driven by simctl/tests/uart_parity_guest.rs
  against `simctl run --board qemu-virt`.
- tests/cosim/ — cosim-proto probe guests, deliberately OUTSIDE the auto-discovered
  tests/guest differential: uart_stream.c runs only on QEMU with the UART wired to a
  socket chardev (cosim-proto/tests/qemu_chardev_probe.rs, ignored; ADR 0009).
- Rust #[test] — module/interface guards only (decoder, IR/events, board/memory, MMU/PMP,
  CSR/traps, bus, config, checkpoint, timing math); timing integration tests use real guest
  traces and print TIMING_ROW data. Coverage includes privilege/MMU/PMP, fabric/boot/DTB/CLI/
  IRQ, SmpMachine/multi-hart DTB/CLI/per-hart ACLINT/PLIC/reservation and the N-hart guest
  harness (default 2 harts, 1..=8, plus an 8-hart probe), boot checkpoint identity/boot CLI,
  debug CSR/translate/MMIO-peek and GDB trap/SMP. Workspace UT/gate counts come from
  scripts/check.sh output.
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
  gitignored evidence/log; frozen testkit::ORACLE_CPU markers; ADR 0005/0006). Per-profile
  Linux gates live in simctl/tests/{x1,aia,h_virt}_linux_boot.rs; the h-virt gate requires
  the Linux 7.3 LTS KVM/AIA markers (`kvm [1]: hypervisor extension available`,
  `kvm [1]: AIA available with 1 guest external interrupts`, `guest-index-bits: 1`,
  no PLIC; ADR 0021). No golden logs
  in git. All fast paths are tracked as host acceleration in docs/track/HOST-ACCEL.md.
- No legacy harness, no report dirs/checksums, no golden log files.
