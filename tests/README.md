# Tests

Policy: docs/architecture/cli-config-testing.md and track/COVERAGE.md.
- tests/guest/ — primary ISA/feature tests: small bare-metal RISC-V ELF binaries built from
  source, self-checking, run on simIR and QEMU/Spike/Sail. C1 builds this harness; C4 adds
  tests/guest/priv/ (10 guests: S/U, CSR privilege matrix, FP CSRs, Sv39, Sv48, SUM/MXR/MPRV,
  PMP, trap matrix, basic modes). 28 guest binaries total (27 pass + 1 expected negative).
- Rust #[test] — module/interface guards only (decoder, IR/events, board/memory, MMU/PMP,
  CSR/traps, bus, config, checkpoint, timing math); timing integration tests use real guest
  traces and print TIMING_ROW data. C4 adds 158 Rust UTs. C5-BOARD adds board/Machine UTs, a
  board probe guest, default L0 Linux-layout fit, and ignored L2/L3 real-QEMU Linux boot
  gates (external SIM_LINUX_* assets, cache/logs in gitignored evidence/log; background/local
  qwen4 for expensive boots; frozen testkit::ORACLE_CPU markers). Linux boot is gated on
  C5-BOOT; gates are QEMU board-conformance only now, not a simIR Linux claim (no golden logs
  in git). C4's guest harness is tests/guest/priv/ (M-mode setup -> S/U with Sv39/Sv48 page
  tables, PMP, mapped test-exit, full-GPR-save M/S trap handlers); see tests/guest/README.md
  and ADR 0004. All fast paths are tracked as host acceleration in track/HOST-ACCEL.md.
- No legacy harness (archived at 796a6b4c), no report dirs/checksums, no golden log files.
