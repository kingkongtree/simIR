# Tests

Policy: docs/architecture/cli-config-testing.md and track/COVERAGE.md.
- tests/guest/ — primary ISA/feature tests: small bare-metal RISC-V ELF binaries built from
  source, self-checking, run on simIR and QEMU/Spike/Sail. P1 builds this harness.
- Rust #[test] — module/interface guards only (decoder, IR/events, board/memory, MMU, bus,
  config, checkpoint, timing math); timing integration tests use real guest traces and print
  TIMING_ROW data. The C5 board slice adds board/Machine UTs, a board probe guest, default L0
  Linux-layout fit, and ignored L2/L3 real-QEMU Linux boot gates (external SIM_LINUX_* assets,
  cache/logs in gitignored evidence/log; background/local qwen4 for expensive boots). Linux
  boot is gated on C5; gates are QEMU board-conformance only now, not a simIR Linux claim
  (no golden logs in git). All fast paths are tracked as host acceleration in
  track/HOST-ACCEL.md.
- No legacy harness (archived at 796a6b4c), no report dirs/checksums, no golden log files.
