# Tests

Evidence rules and test counts are defined in
[cli-config-testing.md §7](../docs/dev/cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence);
the workload gate and pinned assets are documented in
[cli-config-testing.md §3](../docs/dev/cli-config-testing.md#3-workload-gate-architecture).

- `tests/linux/workloads/` — freestanding static Linux workloads (`init.c`, `runtime.c`,
  `llama2_int8.c`, `isp_conv.c`, `crypto.c`, `llm_ops.c`, `stack.c`), the KVM host init
  and flat VS guest (`kvm_init.c`, `kvm_guest.S`), the HOST-01 KVM guest OS runtime
  (`kvm_rtos_init.c`, `kvm_rtos_guest.S`), and the R2 initrd workloads (`simd.c`, `smp.c`,
  `simt.c`, `crypto-zk.c`, `cmo.c`, `realdata.c`) built into `/init` initramfs by
  `tools/workloads/initrd.py`.
  `realdata.c` reads the pinned public-domain Project Gutenberg #11 text packed as
  `/data/corpus.txt` from the env-located `SIM_REALDATA_DATASET` asset (fetched and
  verified by `scripts/fetch-realdata-dataset.sh`). They use raw syscalls and clang/LLD
  only: no libc, glibc sysroot, or libgcc. The freestanding workload rootfs is built by
  `scripts/build-workload-rootfs.sh` without libc, glibc sysroot, or libgcc; the opt-in
  COV-12 dynamic glibc probe `distro_probe.c` and Debian rootfs are separate env-located
  assets built by `scripts/build-distro-rootfs.sh`, not part of the freestanding rootfs.
- `tests/linux/workloads.manifest` — unified gate entries (`base`, `llama2-int8`,
  `isp-conv`, `crypto`, `kvm-guest`, `llm-ops`, `stack`, `kvm-smp`) plus the R2 initrd
  entries (`simd`, `smp`, `simt`, `crypto-zk`, `cmo`, `realdata`) plus the HOST-01 KVM initrd
  entries (`kvm-rtos`, `kvm-rtos-smp`) and the COV-12 opt-in `distro` entry
  with board/profile/append/markers settings.
- `src/rust/simctl/tests/workloads_linux.rs` — ignored final gate: boots each manifest
  workload on OpenSBI v1.9 + Linux 7.3 + the freestanding ext4 rootfs (or deterministic
  initramfs for the initrd entries), pins steps/traps and workload checksums, and compares
  the stop marker with QEMU 11.1.3; the KVM initrd entries also require paused+resumed
  stdout equality and byte-identical final checkpoints for mid-runtime checkpoint/resume.
- `src/rust/simctl/tests/cov12_distro_linux.rs` — ignored opt-in COV-12 gate: boots the
  `distro` entry on the full-config Linux 7.3 Image and pinned Debian trixie riscv64
  rootfs, checks the glibc probe checksum and steps/traps, and matches QEMU 11.1.3 markers
  and checksum; it runs only with `SIM_DISTRO_KERNEL`/`SIM_DISTRO_ROOTFS` set.
- `src/rust/simctl/tests/workloads_zephyr.rs` — ignored Zephyr RTOS gate: boots upstream
  v4.4.3 hello/shell and 2-core SMP Pi ELFs from `SIM_ZEPHYR_ASSETS` (built by
  `scripts/build-zephyr-workloads.sh`, env-located, never committed) through
  `run --stop-marker` on `virt-256m`, pins image digests, steps/traps/pc, and compares
  console markers with QEMU 11.1.3.
- Rust `#[test]` functions cover module invariants, the ISA/IR/board/device/timing model,
  accelerators and SIMT, checkpoints, GDB, trace rendering, and the dump log filters.
- `src/rust/simctl/tests/{checkpoint_cli,config_doctor,gdb,mc_xcheck,perf,platform_cli,trace_golden}.rs`
  are hermetic CLI/integration tests; `mc_xcheck` uses LLVM MC when present, including the
  `unpriv`/`sv` corpus.
- No legacy harness, report directory, checksum file, or golden log is kept in git.
