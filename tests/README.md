# Tests

Policy: docs/architecture/cli-config-testing.md and track/COVERAGE.md.
- tests/guest/ — primary ISA/feature tests: small bare-metal RISC-V ELF binaries built from
  source, self-checking, run on simIR and QEMU/Spike/Sail. P1 builds this harness.
- Rust #[test] — module/interface guards only (decoder, IR/events, MMU, bus, config,
  checkpoint, timing math); timing integration tests use real guest traces and print
  TIMING_ROW data (no golden logs).
- No legacy harness (archived at 796a6b4c), no report dirs/checksums, no golden log files.
