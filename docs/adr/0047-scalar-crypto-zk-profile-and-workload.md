# 0047 — Scalar cryptography extensions, `crypto` profile, and `crypto-zk` Linux gate

Date: 2026-12-28. Status: accepted; closes the Zk crypto A/B remainder of COV-09 on top of
[ADR 0015](0015-x1-oracle-profile-sstc-zicntr-zihpm.md),
[ADR 0025](0025-x-rvv-appended-cpu-vector-profile.md),
[ADR 0035](0035-vector-fp-full-v-softfloat-determinism.md), and
[ADR 0046](0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md). No runtime
inference, new Cargo dependency, or `SIMIR_*` switch is added.

## Context

COV-09 tracks a Linux KVM SMP workload plus a Zk crypto A/B on the shared Linux 7.3 +
QEMU 11.1.3 tree. The KVM half (`kvm-smp` host + single-vCPU guest) was already pinned, but
simIR had no scalar cryptography extensions: Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh were
absent from the decoder, profile model, DTB advertisement, and Linux workloads, while the
Ratified RISC-V Cryptography Extensions Volume I (v1.0.1, manual snapshot 20260120) defines
their RV64 subset. The frozen `base` profile, its DTB bytes, checkpoint identity, the ext4
rootfs digest, and existing workload pins must stay unchanged.

## Decision

1. **Append-only `crypto` profile.** Append eight `Extension` bits 20..27
   (`Zbkb`, `Zbkc`, `Zbkx`, `Zknd`, `Zkne`, `Zknh`, `Zksed`, `Zksh`) and the named
   constructor `rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh()`
   (bits `0xff00_eff`) selected by `--profile crypto`. `base` and all earlier profile
   bitmasks, DTB `riscv,isa` strings, and checkpoint identity stay unchanged. The shared
   key-schedule instructions `aes64ks1i`/`aes64ks2` are allowed by `Zknd || Zkne` through
   an explicit `Profile::allows` rule.
2. **RV64 scalar-crypto subset only (27 ops).** Implement Zbkb (`pack`, `packh`, `packw`,
   `brev8`), Zbkc (`clmul`, `clmulh`), Zbkx (`xperm4`, `xperm8`), Zknd/Zkne (`aes64es`,
   `aes64esm`, `aes64ds`, `aes64dsm`, `aes64im`, `aes64ks1i`, `aes64ks2`), Zknh
   (`sha256*`, `sha512*` transforms), Zksed (`sm4ed`, `sm4ks`), and Zksh (`sm3p0`,
   `sm3p1`). RV32-only encodings (`aes32*`, `zip`/`unzip`), `clmulr` (Zbc, not Zbkc),
   vector crypto, and other Zk* subsets stay out and remain tracked in ISA-03. Functional
   semantics follow the manual's byte-order definitions (AES-64 half-register rounds,
   SM4 byte-swapped word folds); simIR makes no Zkt timing-equivalence claim.
3. **Typed ISA and DTB plumbing.** Decode rejects reserved encodings (`aes64ks1i` rnum 11,
   Zknh selector 10, RV32-only aes32*, clmulr); encode/format round-trip; the `crypto`
   profile advertises the eight extension names in the DTB CPU node; the LLVM-MC corpus
   gains a crypto group. Unit tests cover decode/encode/format, profile gating, FIPS-197
   AES-128 encrypt/decrypt, SM4 and SHA-256 known-answer vectors, and transform references.
4. **Real Linux `crypto-zk` initrd gate.** A new manifest workload `crypto-zk`
   (`rootfs = none`, `initrd = required`, `profile = crypto`) runs a freestanding `/init`
   that executes all 27 instructions in a tight sampled loop plus known-answer and
   software-reference checks, prints `SIMIR_WORKLOAD_BEGIN crypto-zk`, `LINUX_CRYPTO_OK`,
   `SIMIR_WORKLOAD_DONE crypto-zk checksum=0x...`, and `SIMIR_BOOT_OK`, and is matched
   marker-for-marker and checksum-for-checksum against the frozen QEMU 11.1.3 oracle with
   explicit `zbkb/zbkc/zbkx/zknd/zkne/zknh/zksed/zksh` CPU flags. The frozen ext4 rootfs
   and the existing eight ext4 workload pins are untouched; dump evidence and coverage.py
   add a `crypto` feature and the `crypto-zk` dump feeds ISA §8.

## Alternatives

- **Enable crypto in `base` or an existing profile:** rejected; frozen profile bits, DTB
  strings, checkpoint identity, and oracle CPU strings are pinned.
- **Extend the existing ext4 `crypto` workload:** rejected; it is a software crypto
  workload in the frozen rootfs image, so changing it would rebuild the frozen asset and
  invalidate pinned workload rows.
- **Add RV32-only encodings and other Zk* groups now:** rejected; the repository is RV64
  only and the remaining unprivileged groups stay in the ISA breadth register.
- **Claim constant-time/Zkt timing:** rejected; the functional core is not a cycle model
  for scalar data-independent timing.

## Consequences

- COV-09 closes with its KVM SMP and Zk crypto A/B evidence; ISA-03 and ISA §6/§7.4 narrow
  to the remaining unprivileged breadth (including vector crypto).
- `crypto` remains an opt-in profile with appended bits; existing profiles, DTB bytes,
  rootfs digest, and Linux workload pins stay frozen.
- The `crypto-zk` gate, QEMU oracle flags, dump coverage, and audit record extend the
  ADR 0046 initrd lane without changing its existing rows.
