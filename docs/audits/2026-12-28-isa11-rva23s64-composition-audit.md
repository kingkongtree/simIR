# ISA-11 RVA23S64 composition audit and recorded exclusion (2026-12-28)

Scope: closes `ISA-11` from the [PLAT-02 assessment](2026-12-28-plat02-server-platform-assessment.md)
under [ADR 0051](../adr/0051-rva23s64-composition-audit-and-exclusion.md). The result is a
published rule-by-rule composition matrix and a recorded exclusion: **this release does not
claim RVA23S64 compliance and adds no RVA23S64 profile alias, board preset, DTB, workload,
or coverage row.** Basis: RVA23 Profiles v1.0 (docs.riscv.org/reference/rva23/v1.0/rva23-profiles.html,
fetched 2026-12-28), RVA23.1/RVB23.1 intake ([ADR 0048](../adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md)),
LLVM 21.1.8 (`clang-21`, `llvm-mc-21`), and staged QEMU 11.1.3. Status: **Covered** =
existing profile/board evidence, **Partial** = named gap, **Gap** = absent and routed to an
issue, **Not claimed** = profile-defined timing/PMA property excluded from the simulator
contract.

Baseline: twelve opt-in profiles (`base`, `sstc`, `svadu`, `aia`, `hypervisor`,
`hypervisor-aia`, `rvv`, `rvv-fp`, `crypto`, `unpriv`, `sv`, `cmo`), the frozen `virt`
board family, and the opt-in GEILEN=7 boards. Scope correction against the earlier PLAT-02
summary: Zfh, Zkr, Sdtrig, Ssstrict, Svadu, Svvptc, Sspm, Sv48/Sv57, Zabha, Zacas, Zvbc,
Zvkng/Zvksg, Zicfilp/Zicfiss, Zvfh, and BF16 are **optional** in RVA23S64 v1.0; Zfhmin,
Zcb/Zcmop, Zfa, Zawrs, Zvfhmin, Zvbb, Supm/Ssnpm, Svnapot, Sscofpmf, Ssstateen (Sha), and
Zihpm event sampling are mandatory. Ssccfg is an RVA23.1 optional addition (ISA-09) and
Smaia/Ssaia is not an RVA23S64 rule (it is a Server Platform requirement covered by AIA).

## A1 — Requirement checklist and composition matrix

### RVA23U64 mandatory extensions (inherited by RVA23S64)

| Rule | Status | Existing profile/evidence or issue |
|---|---|---|
| RV64I | Covered | `base` RV64I little-endian, ECALL trap model ([ISA.md](../ISA.md) §2) |
| M | Covered | `base` M multiply/divide (Zmmul implied) |
| A | Covered | `base` LR/SC/AMO, `aq`/`rl`, natural alignment; Zaamo/Zalrsc included |
| F | Covered | `base` single-precision FP |
| D | Covered | `base` double-precision FP |
| C | Covered | `base` compressed integer/FP load-store (RV64 Zca+Zcd) |
| B | Covered | `base` Zba/Zbb/Zbs; Zbc in `unpriv`, Zbkb/Zbkc/Zbkx in `crypto` |
| Zicsr | Covered | `base` CSR semantics |
| Zicntr | Covered | `sstc`+ Zicntr bit, cycle/time/instret gates (ADR 0015); `base` keeps Zicntr off |
| Zihpm | Partial | `sstc`+ 16 HPM CSR slots (`hpmcounter3..18`) and 29 `mhpmevent` storage words; no event sampling/increment/overflow -> [ISA-08](../ISSUES.md#isa-08), PLAT-02 RVA_060 |
| Ziccif | Not claimed | 32-bit fetch and RVC cross-page parcels work; fetch atomicity/coherence PMA not modeled (recorded exclusion) |
| Ziccrse | Not claimed | LR/SC semantics and overlapping-write invalidation work; eventual forward progress not modeled (recorded exclusion) |
| Ziccamoa | Covered | `base` A atomics execute on RAM (no coherence PMA distinction) |
| Zicclsm | Covered | `base` misaligned loads/stores; AMO/LR/SC alignment traps |
| Za64rs | Covered | per-hart reservation on aligned LR word/dword (<=8 B) with overlapping-write invalidation; under 64 B bound |
| Zihintpause | Covered | `unpriv` `pause` (`fence w, 0` hint, [ADR 0048](../adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md)) |
| Zic64b | Covered | `cmo` 64-byte cache-block contract and DT block-size properties ([ADR 0049](../adr/0049-cmo-zicbom-zicboz-zicbop-profile-and-consumer.md)); `base` declares no block size |
| Zicbom | Covered | `cmo` `cbo.clean`/`cbo.flush`/`cbo.inval` (ADR 0049) |
| Zicbop | Covered | `cmo` `prefetch.i`/`r`/`w` hints (ADR 0049; ORI hints legal in every profile) |
| Zicboz | Covered | `cmo` `cbo.zero` aligned 64-byte zeroing (ADR 0049) |
| Zfhmin | Gap | absent -> [ISA-06](../ISSUES.md#isa-06); LLVM/QEMU rva23s64 accept `flh`/`fsh`/moves/converts |
| Zkt | Not claimed | data-independent execution latency is a design property; analytic timing and host leaves make no side-channel claim |
| V | Covered | `rvv-fp` full V at VLEN=128/ELEN=64 ([ADR 0035](../adr/0035-vector-fp-full-v-softfloat-determinism.md)); Zvfh/Zvbb/Zvkt separate rows |
| Zvfhmin | Gap | absent (SEW16 vector FP illegal) -> [ISA-06](../ISSUES.md#isa-06) |
| Zvbb | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) |
| Zvkt | Not claimed | vector latency-independence property (recorded exclusion) |
| Zihintntl | Covered | `unpriv` `ntl.p1`/`pall`/`s1`/`all` hints (ADR 0048; hint encoding legal in every profile) |
| Zicond | Covered | `unpriv` `czero.eqz`/`czero.nez` (ADR 0048) |
| Zimop | Covered | `unpriv` `mop.r.n`/`mop.rr.n` (ADR 0048) |
| Zcmop | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) (`Zc*` group) |
| Zcb | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) (`Zc*` group) |
| Zfa | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) |
| Zawrs | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) |
| Supm | Gap | absent (no PMLEN selection fields) -> [ISA-08](../ISSUES.md#isa-08) pointer masking |

### RVA23S64 mandatory additions

| Rule | Status | Existing profile/evidence or issue |
|---|---|---|
| Zifencei | Covered | `base` Zifencei |
| Ss1p13 | Covered | base supervisor 1.13 CSR/trap/translation contract ([ISA.md](../ISA.md) §7.3); RVA23 subextensions listed separately |
| Svbare | Covered | `base` `satp` Bare |
| Sv39 | Covered | `base` Sv39 with 4 KiB/2 MiB/1 GiB leaves; MMU tests |
| Svade | Covered | `sv` profile Svade bit: ADUE read-only zero, missing A/D fault without write-back (ADR 0048); `base` follows QEMU effective hardware A/D, so composition requires `sv` |
| Ssccptr | Covered | `base` page-table walks read RAM with PMP checks; MMU tests |
| Sstvecd | Covered | `base` `stvec` Direct/Vectored, Direct BASE 4-byte aligned; trap tests |
| Sstvala | Covered | `base` `stval` writes faulting virtual address and faulting instruction for illegal/virtual; trap tests |
| Sscounterenw | Covered | `sstc`+ `scounteren` writable mask covers implemented counters 0..18 when Zihpm is on |
| Svpbmt | Covered | `sv` profile PBMTE and leaf PBMT validation (ADR 0048) |
| Svinval | Covered | `sv` profile `sinval.vma`/`sfence.w.inval`/`sfence.inval.ir` (ADR 0048) |
| Svnapot | Gap | absent -> [ISA-08](../ISSUES.md#isa-08) |
| Sstc | Covered | `sstc`+ `stimecmp`/`menvcfg.STCE`/`STIP`; Linux gates (ADR 0015) |
| Sscofpmf | Gap | absent (no `scountovf`, overflow or LCOFI) -> [ISA-08](../ISSUES.md#isa-08) |
| Ssnpm | Gap | absent (no `senvcfg`/`henvcfg` PME; `hstatus.HUPMM` read-only zero) -> [ISA-08](../ISSUES.md#isa-08) |
| Ssu64xl | Covered | `base` `sstatus.UXL=2` reset/legalization (RV64 only); CSR tests |
| Sha | Partial | H and Shcounterenw/Shvstvala/Shtvala/Shvstvecd/Shvsatpa/Shgatpa covered by `hypervisor`/`hypervisor-aia` (ADR 0020, ADR 0021); Ssstateen absent (no `sstateen`/`hstateen`) -> [ISA-08](../ISSUES.md#isa-08) |

### RVA23S64 optional extensions

| Rule | Status | Existing profile/evidence or issue |
|---|---|---|
| Zvkng | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) (vector crypto) |
| Zvksg | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) (vector crypto) |
| Zabha | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) |
| Zacas | Covered | `unpriv` `amocas.w`/`d`/`q` (ADR 0048) |
| Ziccamoc | Partial | `unpriv` executes `amocas.q` on RAM; cacheability/coherence PMA attribute not modeled (recorded exclusion) |
| Zvbc | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) (vector crypto) |
| Zama16b | Gap | misaligned atomics not supported (AMO/LR/SC alignment traps); no 16-byte atomic granule -> [ISA-08](../ISSUES.md#isa-08) |
| Zfh | Gap | absent -> [ISA-06](../ISSUES.md#isa-06); LLVM rejects `fadd.h` under rva23 without `+zfh` |
| Zbc | Covered | `unpriv` `clmul`/`clmulh`/`clmulr` (ADR 0048; shared `clmul` with `crypto` Zbkc) |
| Zicfilp | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) |
| Zicfiss | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) |
| Zvfh | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) |
| Zfbfmin | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) (BF16) |
| Zvfbfmin | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) (BF16) |
| Zvfbfwma | Gap | absent -> [ISA-06](../ISSUES.md#isa-06) (BF16) |
| Sv48 | Covered | `base` MMU Sv48 support; MMU tests |
| Sv57 | Covered | `base` MMU Sv57 support; MMU tests |
| Zkr | Gap | absent (no `seed` CSR) -> [ISA-08](../ISSUES.md#isa-08) |
| Svadu | Covered | `svadu` profile ADUE gating (ADR 0017); separate from `sv` Svade, no combined profile |
| Sdtrig | Gap | absent -> [ISA-10](../ISSUES.md#isa-10) |
| Ssstrict | Partial | base decode/CSR paths trap rejected/unknown opcodes/CSRs as illegal; no explicit profile/Ssstrict reserved-space audit -> [ISA-08](../ISSUES.md#isa-08) |
| Svvptc | Covered | `sv` profile Svvptc (ADR 0048) |
| Sspm | Gap | absent -> [ISA-08](../ISSUES.md#isa-08) pointer masking |

RVA23.1/RVB23.1 add optional Svrsw60t59b, Smdbltrp/Ssdbltrp, Smcdeleg/Ssccfg,
Ssctr/Sscsrind, and Ssqosid; out of RVA23S64 v1.0 scope and tracked by
[ISA-09](../ISSUES.md#isa-09), together with Zibi.

## A2 — LLVM 21.1.8 and QEMU 11.1.3 support matrix

- **LLVM 21.1.8 profile acceptance.** `clang-21 --target=riscv64-unknown-elf
  -march=rva23s64 -mabi=lp64d -S` accepts the profile and emits `.attribute 5` with the
  mandatory set: rv64i, m, a, f, d, c, b, v, h; zicsr/zifencei/zicntr/zihpm; zic64b,
  zicbom/zicboz/zicbop, ziccamoa/ziccif/zicclsm/ziccrse, za64rs, zaamo/zalrsc; zicond,
  zihintntl/zihintpause, zimop, zmmul; zfa, zfhmin, zca/zcb/zcd/zcmop, zba/zbb/zbs, zawrs;
  zkt, zvbb, zve32x/zve32f/zve64x/zve64f/zve64d, zvfhmin, zvkb, zvkt, zvl32b/64b/128b;
  svbare/svade/svpbmt/svinval/svnapot, sstc, sscofpmf, sscounterenw, ssccptr, sstvala,
  sstvecd, ssu64xl, ssnpm, supm, ssstateen, sha and the sh* behavioral items. Optional
  Zfh, Sv48/Sv57, Svadu, Svvptc, Sspm, Zkr, Sdtrig, Ssstrict are not part of the arch string.
- **LLVM assembler probes.** `llvm-mc-21 -triple=riscv64 -mattr=+rva23s64` assembles
  `c.zext.b` (Zcb), `c.mop.1` (Zcmop), `fminm.s` (Zfa), `flh` (Zfhmin), `wrs.nto` (Zawrs),
  `mop.r.0` (Zimop), `ntl.p1` (Zihintntl), `czero.eqz` (Zicond), `vandn.vv` (Zvbb), and
  `vfwcvt.f.f.v` (Zvfhmin); `fadd.h` is rejected under the profile and requires `+zfh`.
  `+rva23u64` gives the same results. `-mattr=help` exposes all optional RVA23S64 groups:
  `+zfh`, `+zbc`, `+zabha`, `+zacas`, `+zvfh`, `+zfbfmin/+zvfbfmin/+zvfbfwma`,
  `+zvkng/+zvksg/+zvbc`, `+sv48/+sv57/+svadu/+svvptc/+sspm`, `+zkr`, `+sdtrig`, `+sdext`,
  `+svnapot`, `+sscofpmf`, `+ssstrict`, `+zama16b`, `+supm/+ssnpm/+smnpm`, and RVA23.1
  features such as `+ssccfg` and `+ssqosid`. Encodings probed: `amoadd.b` (`+zabha`),
  `amocas.d` (`+zacas`), `clmul` (`+zbc`), `vaesef.vv` (`+zvkng`), `vsm4r.vv` (`+zvksg`),
  `vclmul.vv` (`+zvbc`), `csrr a0, seed` (`+zkr`), `csrr a0, tselect` (`+sdtrig`),
  `csrr a0, dcsr` (`+sdext`), `csrr a0, scountovf` (`+sscofpmf`), and
  `csrr a0, scountinhibit` (`+ssccfg`). `+zicfilp`/`+zicfiss` are not recognized as
  non-experimental features; `+experimental-zicfilp` assembles `lpad 0` and
  `+experimental-zicfiss` assembles `sspush ra`.
- **QEMU 11.1.3 oracle acceptance.** `-cpu help` lists `rva23u64` and `rva23s64` (plus
  rva22). `-cpu rva23s64 -M virt,dumpdtb` advertises the mandatory set in
  `riscv,isa-extensions` (i, m, a, f, d, c, b, v, h; zic64b, zicbom/zicboz/zicbop,
  ziccamoa/ziccif/zicclsm/ziccrse, zicond/zicntr/zicsr/zifencei/zihintntl/zihintpause/
  zihpm/zimop, za64rs/zaamo/zalrsc/zawrs, zfa/zfhmin, zca/zcb/zcd/zcmop, zba/zbb/zbs, zkt,
  zvbb/zve32f/zve32x/zve64d/zve64f/zve64x/zvfhmin/zvkb/zvkt, sha and sh*,
  ssccptr/sscofpmf/sscounterenw/ssnpm/ssstateen/ssstrict/sstc/sstvala/sstvecd/ssu64xl/
  supm/smnpm/smstateen, svade/svinval/svnapot/svpbmt) and enables optional `sdtrig`/
  `ssstrict` by default; `mmu-type` is `riscv,sv39` and becomes `riscv,sv57` with
  `sv48=true,sv57=true`.
- **QEMU optional toggles.** `rva23s64` accepts `sv48`, `sv57`, `svadu`, `zkr`, `svvptc`,
  `sspm`, `zama16b`, and the optional unprivileged flags `zfh`, `zbc`, `zabha`, `zacas`,
  `zvfh`, `zfbfmin`, `zvfbfmin`, `zvfbfwma`, `zicfilp`, `zicfiss` (with `zcmop`), `zvkng`,
  `zvksg`, `zvbc`; DTB probes confirm additions for `svadu`, `zkr`, `svvptc`, `sspm`, and
  the unprivileged options. `ssqosid`, `ziccamoc`, and `sdext` are not CPU extension
  properties (debug CSRs/single-step are handled by the debug state and `sdtrig`);
  `ssstrict`/`ssu64xl` are advertised by the `rva23s64` profile model rather than toggles.
- **Support summary for routed gaps.** LLVM and QEMU support the missing mandatory groups
  (Zcb/Zcmop/Zfa/Zfhmin/Zawrs/Zvfhmin/Zvbb, Supm/Ssnpm, Svnapot, Sscofpmf, Ssstateen) and
  the optional groups (Zfh, Zkr, Ssstrict, Sdtrig/Sdext, Zabha, Zvbc/Zvkng/Zvksg,
  Zicfilp/Zicfiss, Zvfh, BF16) at assembler/CPU-model level; Zicfilp/Zicfiss remain
  experimental in LLVM. Toolchain support is not execution-conformance evidence.

## A3 — Disposition and recorded exclusion

- **No accepted new profile composition.** No single existing profile includes the
  mandatory set: `base` lacks Zicntr/Zihpm/Sstc/Svade/Svpbmt/Svinval/Svvptc/Zicbom/
  Zicboz/Zicbop/V; `sstc`/`svadu`/`aia`/`hypervisor*` lack CMO, V and the missing
  extensions; `sv` lacks Sstc/V/CMO; `rvv-fp` lacks Sv/Svade/CMO; `cmo` lacks
  Sstc/Sv/V; `unpriv`/`crypto` add only their groups. Composing them now would still
  lack Zcb, Zcmop, Zfa, Zfhmin, Zawrs, Zvfhmin, Zvbb, pointer masking, Svnapot, Sscofpmf,
  Ssstateen, and HPM event sampling, and would falsely claim RVA23S64.
- **Recorded exclusion:** no `rva23s64` profile, alias, board preset, DTB change, workload,
  or coverage feature this release. Frozen profile bitmasks, boards/DTB bytes, checkpoint
  identities, and workload pins are unchanged. A future RVA23S64 profile needs its own
  issue and ADR with golden decode/execution/guest/oracle evidence and explicit decisions
  on the excluded timing/PMA properties.
- **Routing:** missing unprivileged groups -> ISA-06; missing privileged/system groups,
  pointer masking, HPM event sampling/overflow and Ssstrict evidence -> ISA-08; RVA23.1/RVB23.1
  optional additions and Zibi -> ISA-09; Sdtrig/Sdext -> ISA-10 (Open). Zkt/Zvkt latency
  independence, Ziccif/Ziccrse PMA/fairness, and the Ziccamoc coherence attribute stay
  recorded exclusions.
- **Dependencies:** `ISA-11` closes; ISA-06/ISA-08 TODO wording, `docs/ISA.md` §6/§7.4,
  `docs/ISSUES.md`, `TODO.md`, `docs/dev/board-machine.md`, and
  `docs/dev/cli-config-testing.md` reference ADR 0051 and this record. PLAT-02 remains the
  Server Platform assessment and its RVA_010/RVA_020 gap rows stay valid until a future
  composition issue produces golden evidence.

## Validation

- Probes executed 2026-12-28 on the pinned LLVM 21.1.8 and staged QEMU 11.1.3 binaries:
  clang `-march=rva23s64` syntax/attribute dump, `llvm-mc -mattr=help`, profile and
  optional mnemonic/CSR encoding probes, QEMU `-cpu help`, `rva23s64` DTB dumps, and
  optional extension property probes.
- `scripts/check-docs.sh` passes after updating ADR 0051, this closure record,
  `docs/adr/README.md`, `docs/README.md`, `docs/dev/board-machine.md`,
  `docs/dev/cli-config-testing.md`, `docs/ISA.md`, `docs/ISSUES.md`, `TODO.md`, and the
  operation log.
- `scripts/check.sh` passes unchanged (no source or asset changes), including the KB eval
  150/150.

## Limits

- This is a planning/composition audit against the published RVA23 Profiles v1.0 text, not
  a certification suite or compliance test; toolchain and QEMU CPU-model acceptance do not
  establish execution conformance.
- QEMU's `rva23s64` model enables optional `sdtrig`/`ssstrict` by default, so its DTB is
  not a pure mandatory list; the LLVM arch attribute and the v1.0 rule text were used to
  separate mandatory from optional rules.
- Only the current opt-in profiles and `virt` boards were assessed; future device, profile,
  firmware, or oracle additions must revisit the affected rows.
