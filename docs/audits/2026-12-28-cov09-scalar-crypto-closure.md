# COV-09 closure record (KVM SMP and scalar crypto Zk A/B)

Date: 2026-12-28. Scope: closes COV-09. The KVM half (`kvm-smp`: 2-hart SMP Linux host
plus a single-vCPU KVM guest on the shared OpenSBI v1.9 + Linux 7.3 Image tree) was pinned
with marker and QEMU 11.1.3 oracle evidence in the
[R2 closure record](2026-12-27-r2-closure.md). This record closes the Zk crypto A/B half
under [ADR 0047](../adr/0047-scalar-crypto-zk-profile-and-workload.md).

## ISA, profile, and DTB

- Appended `Extension` bits 20..27 (`Zbkb`, `Zbkc`, `Zbkx`, `Zknd`, `Zkne`, `Zknh`,
  `Zksed`, `Zksh`) with the named `--profile crypto` constructor (bits `0xff00_eff`).
  Frozen `base`/earlier profile bitmasks, DTB `riscv,isa` strings, and checkpoint identity
  are unchanged; `aes64ks1i`/`aes64ks2` gate on `Zknd || Zkne` via `Profile::allows`.
- 27 RV64 ops implemented in decode/encode/format and `hart/execution/crypto.rs`:
  Zbkb (`pack`, `packh`, `packw`, `brev8`), Zbkc (`clmul`, `clmulh`), Zbkx (`xperm4`,
  `xperm8`), Zknd/Zkne (`aes64es/esm/ds/dsm/im`, `aes64ks1i/ks2`), Zknh (`sha256*`,
  `sha512*`), Zksed (`sm4ed/ks`), Zksh (`sm3p0/p1`). Reserved encodings rejected:
  `aes64ks1i` rnum 11, Zknh selector 10, RV32-only `aes32*`, and `clmulr` (Zbc).
- DTB advertises the eight extension names only for `crypto`; the LLVM-MC cross-check
  corpus adds a 34-instruction crypto group covering every mnemonic and SM4/ks1i
  immediates.
- Unit tests cover decode/encode/format round trips, profile gating, FIPS-197 AES-128
  encrypt/decrypt, SM4 and SHA-256("abc") known-answer vectors, SHA-512/SM3 transform
  references, and `aes64ks1i` rnum 10 (a first gate run found an out-of-bounds rcon index
  for rnum 10; fixed with a regression test).

## Real Linux `crypto-zk` initrd gate

- Manifest entry `crypto-zk` (`board = virt`, `rootfs = none`, `initrd = required`,
  `profile = crypto`); `tools/workloads/initrd.py` builds a deterministic newc cpio from
  `tests/linux/workloads/crypto-zk.c` with
  `rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh`.
  The frozen ext4 rootfs and existing eight ext4 workload pins are untouched.
- The workload runs all 27 instructions in a tight sampled loop plus AES-128 FIPS-197
  encrypt/decrypt, SM4 known vector, SHA-256("abc"), SHA-512/SM3 transform, and
  bit-manipulation reference checks; markers `SIMIR_WORKLOAD_BEGIN crypto-zk`,
  `LINUX_CRYPTO_OK`, `SIMIR_WORKLOAD_DONE crypto-zk`, `SIMIR_BOOT_OK`.
- Pinned result (simIR and QEMU 11.1.3 oracle with explicit
  `zbkb/zbkc/zbkx/zknd/zkne/zknh/zksed/zksh` CPU flags): steps 175514413, traps 93715,
  checksum 23f359187d8849af; marker and checksum matched the oracle.
- Dump evidence (`--workloads crypto-zk`, sample 25000): 21033 dump lines, 7018 decoded
  samples, seq range `0..175500000`, traps causes 2, 6 device accesses, priv `m,s,u`;
  static ELF 2051 instructions with all 27 crypto mnemonics present.
- Coverage sync regenerated ISA §8 and the ISSUES summary: `122` real / `85` formal /
  `105` none cells across twelve workloads; the new `crypto` feature is `R` (real, sampled
  dump) in `crypto-zk` only.

## Baselines, docs, and gate

- Host-walk capture (`tools/perf/option_matrix.py boot --workloads crypto-zk --configs
  reference+timing,semantic+timing,relaxed+state --reps 3 --jobs 9`) recorded 9/9
  consistent runs in [baseline.md](../performance/baseline.md#r2-workload-and-option-additions-host-walk-time);
  raw JSON stays under gitignored `evidence/log/perf/r2-crypto-zk-baseline.json`. The
  option-matrix asset payload now omits the rootfs hash for initrd-only workload sets.
- Docs: ADR 0047, `docs/ISA.md` §3/§5/§6/§7/§8, `docs/ISSUES.md` (COV-09 removed and
  added to covered capabilities; ISA-03/§6/§7.4 narrow to remaining unprivileged breadth),
  `TODO.md`, `docs/dev/{architecture,isa-ir,cli-config-testing}.md`, `docs/GLOSSARY.md`,
  `tests/README.md`, `docs/performance/{baseline,boot-baselines}.md`, `docs/README.md`.
- Residual: ISA-03 unprivileged breadth (including vector crypto), ISA-04 privileged
  breadth, ISA-05 profile refresh, and the deferred/Continuous rows stay tracked with
  their triggers; simIR claims functional crypto semantics only (no Zkt timing claim).
