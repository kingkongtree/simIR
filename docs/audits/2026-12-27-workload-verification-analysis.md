# Workload verification analysis and sweet-spot plan (2026-12-27)

Scope: audit of the acceleration-evidence workload system, the three mandatory
verification scenarios (SMP virtualization, full tech stack, LLM core operators), the
open-source research behind the plan, and the sweet-spot (best effort-to-value) workload
recommendations. Append-only record; operation steps are in
[the operation log](2026-12-27-operation-log.md).

## 1. Baseline gap audit (before this change)

| Existing workload | Covers | Gaps found |
|---|---|---|
| `base` | Linux boot, virtio-blk, UART, boot markers | no compute payload |
| `llama2-int8` | int8 matvec, RMS-ish norm, gated MLP, residual | matvec is not real GEMM; no convolution; no attention; no RoPE; single block, 64-dim |
| `isp-conv` | one 3x3 convolution, 32x32x3, 8 channels | synthetic ISP path only; not an LLM convolution |
| `crypto` | SHA-256, X25519 Montgomery ladder | crypto domain only |
| `kvm-guest` | Linux host + KVM UP guest, MMIO exit loop | single vCPU; no SMP guest; no second hart |

Missing against the three mandatory scenarios: no SMP guest under the Linux hypervisor,
no full kernel-feature/driver/middleware stack path, and no real GEMM / real convolution /
real transformer-core operator execution.

## 2. Deep retrieval findings (inputs to the plan)

- RISC-V ratified 2026-10-20: RVA23.1/RVB23.1 profiles; E-Trace 2.0. Zibi
  (branch-with-immediate) ratified 2026-12-03; Server Platform v1.0 (2026-05). These feed
  the R5 profile/extension intake ([ISA-05](../ISSUES.md#isa-05), PROC-01) and the platform
  work (PLAT-02), not the workload gate itself.
- Vector timing references: gem5 has production RISC-V RVV 1.0 support with vector
  pipeline models; RVVTS reports Sail-RISC-V vs Spike RVV deviations (0.23% positive /
  3.73% negative); ACT4 uses Sail as the default reference model with Spike fallback;
  TestRIG generates randomized instruction streams. These justify
  [TIM-05](../ISSUES.md#tim-05) (GEM5 RVV timing rows) and
  [DV-02](../ISSUES.md#dv-02) (Sail/Spike differential and RVVTS) as the DV path,
  and shape the sweet-spot ordering below.
- LLM operator practice: llama.cpp-family kernels are int8 GEMM (K-loop, saturation),
  softmax attention, RoPE rotations, SwiGLU MLP — exactly the three operator classes the
  gate now executes in `llm-ops` with deterministic fixed-point math (no libm).
- KVM host evolution: Linux 7.5 adds G-stage PTE aging, XArray hart-vCPU MSI injection,
  misaligned MMIO fault redirect, dirty-log/G-stage TLB flush/yield callbacks, IMSIC
  `vsfile_lock`, PREEMPT_RT fixes. The new `kvm-smp` gate (2-hart SMP host, single-vCPU KVM guest) is the
  direct workload-level evidence for the virtualization direction;
  [HOST-02](../ISSUES.md#host-02) tracks the 7.5 delta adoption.

## 3. Mandatory scenarios and landed workloads

| Scenario | Mandate | Landed workload | Evidence |
|---|---|---|---|
| SMP virtualization (Linux Hypervisor + Linux VM, production-style) | real hardware-virtualization config | `kvm-smp` (2-hart SMP Linux host + Linux KVM single-vCPU guest) | markers `SIMIR_KVM_GUEST_ENTRY_OK` + `SIMIR_KVM_HOST_DONE`; QEMU oracle |
| Full tech stack (kernel features + drivers + middleware) | end-to-end | `stack` (fork/pipe/wait4, file ops, procfs, pid identity; ext4/virtio-blk, UART; JSON round-trip, KV store, ring buffer, RLE codec) | `SIMIR_WORKLOAD_DONE stack` + checksum; QEMU oracle |
| LLM core operators (real GEMM / convolution / Transformer) | real operator execution | `llm-ops` (int8 GEMM QKV, multi-channel 3x3 conv, transformer core: RMSNorm, RoPE, fixed-point softmax attention, SwiGLU MLP, residuals) | `SIMIR_WORKLOAD_DONE llm-ops` + checksum; QEMU oracle |

All three are freestanding (no libc/sysroot), deterministic (LCG weights, fixed-point
math, FNV-1a checksums), pinned against the frozen QEMU oracle, and tracked as
[COV-10](../ISSUES.md#cov-10), [COV-11](../ISSUES.md#cov-11), and the SMP half of
Known limitation: a second guest vCPU (KVM_CREATE_VCPU id 1) does not complete under Linux kvm-riscv on simIR (no guest preemption); the SMP evidence is therefore host-side SMP + single-vCPU guest, re-evaluated with Linux 7.5 (HOST-02).
[COV-09](../ISSUES.md#cov-09).

## 4. Sweet-spot recommendations (effort-to-value ranked)

Priority order follows cost first, then evidence breadth, then novelty:

1. **`stack` first (lowest cost, widest kernel evidence).** Pure user-space syscall
   pattern; no kernel rebuild, no new device, one rootfs entry. It upgrades the gate from
   "boot works" to "kernel features + drivers + middleware work", which the two-axis
   acceleration model can use to prove no semantic regression on real syscall paths.
2. **`llm-ops` second (best LLM value per line of code).** Reuses the existing workload
   pattern; executes the three mandated LLM operator classes with saturation boundaries
   and fixed-point numeric edges. Highest alignment with the acceleration evidence goal
   (llama-class compute is the flagship demo), at roughly the same cost as `stack`.
3. **`kvm-smp` third (highest value, highest risk).** Proves real hardware-virtualization
   SMP end to end (host SMP + guest vCPUs); risk is kernel KVM SMP behavior, so it is
   isolated behind its own gate and oracle run.
4. **Follow-on sweet-spot (deferred, trigger-gated).** Linux 7.5 KVM delta adoption
   ([HOST-02](../ISSUES.md#host-02)) once `kvm-smp` is pinned; ACT4/RVVTS + Sail/Spike
   differential ([DV-02](../ISSUES.md#dv-02)) and GEM5 RVV timing rows
   ([TIM-05](../ISSUES.md#tim-05)) as the R3/R4 evidence path; Server Platform v1.0
   baseline ([PLAT-02](../ISSUES.md#plat-02)) only after a concrete board consumer.

Rejected for now (not sweet): full Linux-as-guest (kernel+rootfs in initramfs) SMP VM —
too heavy for the current gate cost; RVA23.1 profile changes — a process intake
([ISA-05](../ISSUES.md#isa-05)) that is not a workload.

## 5. Acceptance and tracking

- Gate: [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) runs the new
  workloads with pinned steps/traps/checksum and QEMU oracle comparison; manifest entries
  in [workloads.manifest](../../tests/linux/workloads.manifest).
- Coverage: dump sampling for the new workloads feeds [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items)
  on the next `generate-baseline.sh` run.
- Trackers: [COV-10](../ISSUES.md#cov-10), [COV-11](../ISSUES.md#cov-11),
  [COV-09](../ISSUES.md#cov-09); TODO rows added under R2.

Recorded by: project maintainer (workload/planning). 2026-12-27.
