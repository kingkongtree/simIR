# ISA-01 CMO closure (2026-12-28)

Scope: closes `ISA-01` (CMO extensions Zicbom/Zicboz/Zicbop) from the
[decision triage](2026-12-28-decision-todo-triage.md) under
[ADR 0049](../adr/0049-cmo-zicbom-zicboz-zicbop-profile-and-consumer.md). The ADR names the
consumer, observable effects, profile impact, and oracle before implementation; the closure
adds opt-in `Extension` bits 38..40 (`cmo` profile), typed decode/encode/format/execute
paths, envcfg legality, DTB block-size advertisement, Rust guest/LLVM-MC evidence, and the
QEMU-matched Linux 7.3 initrd workload `cmo`. Every frozen profile bitmask, earlier DTB
byte sequence, oracle string, legacy checkpoint, and existing workload pin stays unchanged.

## Consumer, observable effects, and oracle

- **Consumer:** the freestanding Linux 7.3 user-mode initrd workload `cmo`
  ([cmo.c](../../tests/linux/workloads/cmo.c)) under `--profile cmo`: `cbo.zero` clears the
  aligned 64-byte block from an unaligned pointer while preserving the neighbouring block,
  `cbo.clean`/`cbo.flush` publish/invalidate a buffer without data loss, `prefetch.i/r/w`
  hints retire as NOPs, then one >25000-step phase per executed CMO mnemonic keeps every one
  sampled by the 25000-step dump. Deterministic `SIMIR_WORKLOAD_BEGIN/DONE cmo` markers,
  checksum 0x5d71c9b6cdb11f65, `LINUX_CMO_OK`, and `SIMIR_BOOT_OK` are pinned.
- **Observable effects:** coherent memory model. `cbo.zero` aligns `rs1` down to the
  64-byte block, probes store permission for the whole block through the effective
  translation (PMP and two-stage guest translation included), performs eight 8-byte zero
  stores visible to later loads/observers/checkpoints, and raises the store fault class on
  translation/bus failure. `cbo.clean`/`cbo.flush`/`cbo.inval` probe load-or-store
  permission on the block (store fault class on failure) and move no data; prefetch hints
  do no translation or access and are legal in every profile. No private cache hierarchy or
  dirty-state model is introduced (ADR 0044 timing dialect stays separate).
- **Legality (QEMU `check_zicbo_envcfg` order):** M unrestricted; S (V=0) needs
  `menvcfg.CBCFE` (clean/flush), any nonzero `menvcfg.CBIE` field (inval), or
  `menvcfg.CBZE` (zero), else illegal cause 2; U (V=0) additionally needs the same bit in
  `senvcfg`; VS/VU check menvcfg first (illegal), then `henvcfg` and, for VU, `senvcfg`
  give virtual-instruction cause 22; missing faults delegate normally.
- **Oracle:** QEMU 11.1.3 TCG with the pinned rv64 oracle CPU plus
  `zicbom=true,zicboz=true,zicbop=true` (h/sstc/svadu off) defines CMO legality and block
  effects and boots the same Linux 7.3 initrd, matching markers and checksum; LLVM 21 pins
  encodings; QEMU `hw/riscv/fdt-common.c` pins block-size property names.

## Typed model and encodings

- `Extension` bits 38..40 = `Zicbom`, `Zicboz`, `Zicbop`; `Extension::ALL` grows to 41 bits
  (mask 0x1ff_ffff_ffff). `Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop()`
  (bits 0x1c0_0000_0eff) is selected by `--profile cmo`; `required_extension` maps
  CboClean/Flush/Inval to Zicbom, CboZero to Zicboz, PrefetchI/R/W to Zicbop, while
  `allows` keeps prefetch hints legal everywhere because they alias ORI with `rd=x0`.
- MISC-MEM (`0x0f`) funct3=2, `rd=0`, `funct7=0`, bits 24:20 selector:
  `cbo.inval` `0x0005200f`, `cbo.clean` `0x0015200f`, `cbo.flush` `0x0025200f`,
  `cbo.zero` `0x0045200f`; selectors 3/5..31 and nonzero rd/funct7 are reserved errors.
  Zicbop prefetch is ORI `rd=x0` with `imm[4:0]` 0/1/3:
  `prefetch.i 0(a0)` `0x00056013`, `prefetch.i 32(a0)` `0x02056013`,
  `prefetch.i -32(a0)` `0xfe056013`, `prefetch.r 32(a0)` `0x02156013`,
  `prefetch.w 64(a0)` `0x04356013`; offset = `imm & !0x1f` (multiple of 32 in
  [-2048, 2016]); non-hint low-5 selectors and `ori x0, x0, imm` stay ORI.
- IR effects read `rs1`, write no rd, and mark only `cbo.zero` as a memory write. Decode,
  encode, format, and the LLVM-MC corpus group (`MATTR_CMO`) round-trip and reassemble
  identically.

## DTB, CLI/config, and checkpoint identity

- The `cmo` profile advertises `zicbom`/`zicboz`/`zicbop` in `riscv,isa-extensions` and
  emits `riscv,cbom-block-size`/`riscv,cboz-block-size`/`riscv,cbop-block-size` `<64>` on
  the CPU node; frozen profiles emit none and keep byte-identical DTBs.
- `--profile cmo`/`cmo` config value/config doctor resolve the new named profile and keep
  the default `virt` board; the profile high word is part of checkpoint identity.
- Linux 7.3 boot under the `cmo` DTB sees the DT extensions, OpenSBI 1.9 sets
  `menvcfg.CBIE/CBCFE/CBZE`, and the user-mode workload executes all tested CMO operations.

## Guest evidence

- Rust guest tests in [hart.rs](../../src/rust/hart/execution/hart.rs):
  `cmo_profile_executes_cache_management_and_prefetch` (aligned-down `cbo.zero` writes
  eight 8-byte zeros, tail untouched, clean/flush/inval retire without writes, prefetch
  hints retire in both `cmo` and frozen `base`, unmapped `cbo.zero` traps store access
  cause 7 at the aligned base) and
  `cmo_envcfg_gating_across_privilege_and_guest_modes` (base rejects all cbo.*; M ignores
  envcfg; S/U gate per CBCFE/CBIE/CBZE and senvcfg; CBIE values 1/3 enable; delegated
  illegal reaches S with stval = raw bits; VS/VU menvcfg/henvcfg/senvcfg ordering gives
  causes 2 vs 22 and enabled VS/VU zeroing retires).
- ISA tests cover profile bits, required extensions, reserved encodings, format text, IR
  effects; machine tests cover CMO DTB advertisement/block sizes and checkpoint identity;
  simctl tests cover CLI/config profile acceptance; `mc_xcheck` covers the LLVM-MC corpus.

## Linux initrd gate and QEMU oracle

- Manifest `cmo` (`board = virt`, `rootfs = none`, `initrd = required`, `profile = cmo`,
  `append = console=ttyS0 rdinit=/init simir.workload=cmo`, stop `SIMIR_BOOT_OK`).
- [initrd.py](../../tools/workloads/initrd.py) builds `/init` from `cmo.c` with
  `-march=rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop`.
- Gate result (`SIM_WORKLOAD_ONLY=cmo`, `workloads_r2_initrd`):
  `WORKLOAD_GATE workload=cmo steps=175339194 traps=93384 pc=0xffffffff805d37fa checksum=SIMIR_WORKLOAD_DONE cmo checksum=0x5d71c9b6cdb11f65 qemu=match`.
- The QEMU 11.1.3 oracle uses the pinned rv64 oracle CPU with
  `zicbom=true,zicboz=true,zicbop=true` and the same firmware/kernel/initrd/append; the
  Linux boot log reports the zicbom/zicboz extensions and emits identical markers and
  checksum.

## Dump evidence and coverage sync

- `scripts/collect-dump-evidence.sh --workloads cmo --jobs 1` captured `20608`
  dump lines, `7012` decoded samples over `0..175325000`, `9` trap causes,
  `5` device accesses, priv modes `m,s,u`; the dump samples include
  `cbo.clean`, `cbo.flush`, `cbo.zero`, `prefetch.i`, `prefetch.r`, and `prefetch.w`.
- `coverage.py` adds the `cmo` feature (mnemonic classifier and runtime marker), drops
  `GAP-09`, and regenerates ISA §8 / ISSUES summary: `141` real / `139` formal / `152`
  none cells over 14 workloads × 27 features; the `cmo` feature is `R` in the `cmo` column
  and `-`/`F` elsewhere; remaining gaps are GAP-10 (ISA-06), GAP-12 (ISA-08), GAP-11
  (ISA-02).
- `cbo.inval` stays illegal in Linux U-mode (`senvcfg.CBIE=0`) so the Linux workload does
  not execute it; Rust guest tests cover `cbo.inval` in M/S/U/VS/VU.

## Validation

- `cargo test --release` targeted runs: `isa` 83 tests, `hart` CMO guest tests, `machine`
  CMO DTB/checkpoint tests, `simctl` config-doctor profile acceptance, and `mc_xcheck`
  LLVM-MC corpus all pass.
- `scripts/check-docs.sh` OK (50 files); `scripts/check.sh` PASS (672 unit / 65
  integration / 18 ignored tests, KB eval 150/150).

## Limits

- No private cache hierarchy, dirty/clean tracking, or timing-cache interaction is added;
  clean/flush/inval are permission probes with no data movement, and prefetch has no
  timing effect.
- Block size is fixed at 64 bytes for the `cmo` profile (QEMU 11.1.3 virt default); no
  per-platform block-size configuration or larger blocks.
- `cbo.zero` is modeled as eight 8-byte stores so observer granularity stays the existing
  bus store width.
- RV32, PMP granular-block corner cases beyond existing translation probes, speculative
  effects, and a full Linux guest using CMO remain out of scope.

## Files changed

- `src/rust/isa/metadata/profile.rs`, `src/rust/isa/syntax/{types,decode,encode,format}.rs`,
  `src/rust/ir/graph/effects.rs`, `src/rust/hart/execution/{exec,hart}.rs`,
  `src/rust/machine/load/{dtb,boot}.rs`, `src/rust/simctl/frontend/cli.rs`,
  `src/rust/simctl/tests/{workloads_linux,mc_xcheck,config_doctor}.rs`,
  `src/rust/machine/state/checkpoint.rs`.
- `tests/linux/workloads/cmo.c`, `tests/linux/workloads.manifest`,
  `tools/workloads/{initrd.py,coverage.py}`, `scripts/collect-dump-evidence.sh`.
- `docs/adr/0049-cmo-zicbom-zicboz-zicbop-profile-and-consumer.md`,
  `docs/ISA.md`, `docs/ISSUES.md`, `TODO.md`, `docs/dev/cli-config-testing.md`,
  `tests/README.md`, `docs/README.md`, operation log step 45.
