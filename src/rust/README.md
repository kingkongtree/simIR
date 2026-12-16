# src/rust — new architecture workspace (C1)

- **sim-isa**: typed ISA types, decoder/encoder, extension profiles, CSR metadata. No execution,
  memory, I/O, env or LLVM dependency.
- **sim-core**: memory/ELF, state + typed CSR access, single-Hart machine and traps.
- **sim-ctl**: thin typed CLI (run/version/help) + guest differential integration test.
First slice: RV64IM + Zicsr + Zifencei, 32-bit, M-mode, sparse RAM + test-exit.
Design: docs/architecture/. Status/gaps: track/ISA.md. Legacy core is in git history
(61c708eb); no old code is active.
Build/test: scripts/build.sh, scripts/test.sh, scripts/check.sh.
