# Tests

Evidence rules and test counts are defined in
[cli-config-testing.md §7](../docs/dev/cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence);
the workload gate and pinned assets are documented in
[cli-config-testing.md §3](../docs/dev/cli-config-testing.md#3-workload-gate-architecture).

- `tests/linux/workloads/` — freestanding static Linux workloads (`init.c`, `runtime.c`,
  `llama2_int8.c`, `isp_conv.c`, `crypto.c`, `llm_ops.c`, `stack.c`) plus the KVM host init
  and flat VS guest. They use raw syscalls and clang/LLD only: no libc, glibc sysroot, or
  libgcc.
- `tests/linux/workloads.manifest` — unified gate entries (`base`, `llama2-int8`,
  `isp-conv`, `crypto`, `kvm-guest`, `llm-ops`, `stack`, `kvm-smp`) with
  board/profile/append/markers/rootfs settings.
- `src/rust/simctl/tests/workloads_linux.rs` — ignored final gate: boots each manifest
  workload on OpenSBI v1.9 + Linux 7.3 + the freestanding ext4 rootfs, pins steps/traps
  and workload checksums, and compares the stop marker with QEMU 11.1.3.
- Rust `#[test]` functions cover module invariants, the ISA/IR/board/device/timing model,
  accelerators and SIMT, checkpoints, GDB, trace rendering, and the dump log filters.
- `src/rust/simctl/tests/{checkpoint_cli,config_doctor,gdb,mc_xcheck,perf,platform_cli,trace_golden}.rs`
  are hermetic CLI/integration tests; `mc_xcheck` uses LLVM MC when present.
- No legacy harness, report directory, checksum file, or golden log is kept in git.
