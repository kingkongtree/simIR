# 0051 — RVA23S64 profile composition audit and recorded exclusion

Date: 2026-12-28. Status: accepted; closes ISA-11 with a published rule-by-rule
composition matrix and a recorded exclusion (no RVA23S64 profile alias, board preset,
DTB, workload, or coverage row in this release). Planning record only: no runtime
behavior, `SIMIR_*` switch, Cargo dependency, profile bit, board preset, DTB byte, or
workload pin changes. Builds on [ADR 0048](0048-unpriv-sv-breadth-and-u64-extension-bits.md),
[ADR 0049](0049-cmo-zicbom-zicboz-zicbop-profile-and-consumer.md), and
[ADR 0050](0050-server-platform-v1-assessment-and-exclusion.md).

## Context

[PLAT-02](0050-server-platform-v1-assessment-and-exclusion.md) recorded RVA23S64 as an
unclaimed server-platform gap and registered ISA-11 to audit the composition: map every
RVA23S64 mandatory/optional requirement to an existing profile, board, or issue, check the
LLVM 21 and QEMU 11.1.3 support matrix, then either compose an accepted subset through
profile ADRs or record an exclusion. The release ships twelve opt-in profiles (`base`,
`sstc`, `svadu`, `aia`, `hypervisor`, `hypervisor-aia`, `rvv`, `rvv-fp`, `crypto`,
`unpriv`, `sv`, `cmo`) whose pieces overlap but no single profile covers all RVA23S64
mandatory requirements.

The audit uses the RVA23 Profiles v1.0 text (fetched 2026-12-28) rather than the earlier
PLAT-02 summary, which named some optional pieces as mandatory. In v1.0, RVA23S64 requires
RVA23U64 mandatory extensions plus Zifencei, Ss1p13, Svbare, Sv39, Svade, Ssccptr, Sstvecd,
Sstvala, Sscounterenw, Svpbmt, Svinval, Svnapot, Sstc, Sscofpmf, Ssnpm, Ssu64xl, and Sha
(H + Ssstateen + Shcounterenw + Shvstvala + Shtvala + Shvstvecd + Shvsatpa + Shgatpa).
Missing mandatory pieces in this tree are Zcb/Zcmop, Zfa, Zfhmin, Zawrs, Zvfhmin, Zvbb,
Supm/Ssnpm pointer masking, Svnapot, Sscofpmf, Ssstateen, and Zihpm event
sampling/overflow. Zfh, Zkr, Sdtrig, Ssstrict, Svadu, Svvptc, Sspm, Sv48/Sv57, Zabha,
Zacas, Zvbc, Zvkng/Zvksg, Zicfilp/Zicfiss, Zvfh, and BF16 are optional; Ssccfg is an
RVA23.1 optional addition (ISA-09); AIA (Smaia/Ssaia) is not an RVA23S64 rule (it is a
Server Platform requirement already covered by the AIA profiles).

LLVM 21.1.8 and QEMU 11.1.3 both know the profile: `clang --target=riscv64 -march=rva23s64`
accepts the profile and emits a matching arch attribute, `llvm-mc -mattr=+rva23s64`
assembles probes across the mandatory groups, and QEMU `-cpu rva23s64` exists with a DTB
that advertises the mandatory extensions (plus optional `sdtrig`/`ssstrict` enabled by
default). Toolchain/oracle acceptance is necessary but not sufficient evidence for a
compliance claim; execution conformance and the unclaimed timing/PMA properties remain
open.

## Decision

1. **No RVA23S64 alias, profile, or preset; recorded exclusion.** This release does not
   claim RVA23S64 compliance and adds no RVA23S64 profile, `--board` preset, DTB property,
   workload, or coverage row. All frozen profile bitmasks, board/DTB identities, checkpoint
   identities, and workload pins stay unchanged.
2. **Composition matrix published.** The full rule-by-rule matrix for RVA23U64-inherited
   mandatory rules, RVA23S64 mandatory privileged rules, and RVA23S64 optional rules is
   published in
   [docs/audits/2026-12-28-isa11-rva23s64-composition-audit.md](../audits/2026-12-28-isa11-rva23s64-composition-audit.md)
   with statuses **Covered** (existing profile/board evidence), **Partial** (named gap),
   **Gap** (absent, routed to an issue), and **Not claimed** (profile-defined timing/PMA
   property excluded from the simulator contract).
3. **Existing pieces are named, not promoted.** Covered pieces stay in their current
   opt-in profiles: `base` (RV64I/M/A/F/D/C/B, Zicsr/Zifencei, Svbare/Sv39/Sv48/Sv57,
   Sstvecd/Sstvala/Ssccptr/Ssu64xl, misaligned access, atomics, Za64rs reservation),
   `sstc`+ (Zicntr/Zihpm storage, Sstc, Sscounterenw), `sv` (Svpbmt/Svinval/Svade/Svvptc),
   `svadu` (optional Svadu), `aia`/`hypervisor-aia` (Server Platform AIA, not RVA23),
   `hypervisor`/`hypervisor-aia` (H and the Sha behavioral items), `rvv-fp` (V at
   VLEN=128/ELEN=64), `unpriv` (Zihintpause/Zihintntl/Zicond/Zimop/Zbc/Zacas),
   `crypto` (scalar crypto), and `cmo` (Zic64b block contract, Zicbom/Zicboz/Zicbop).
   They do not compose into one profile, and Zihpm event sampling/overflow remains absent.
4. **Missing rules route through existing breadth issues.** No new issue is opened:
   - **ISA-06 (unprivileged):** mandatory Zcb/Zcmop, Zfa, Zfhmin, Zawrs, Zvfhmin, Zvbb;
     optional Zfh, Zabha, Zvbc, Zvkng/Zvksg, Zicfilp/Zicfiss, Zvfh, BF16 converts/ops.
   - **ISA-08 (privileged/system):** mandatory pointer masking (Supm/Ssnpm; optional
     Sspm), Svnapot, Sscofpmf, Ssstateen/Smstateen, and Zihpm event sampling/overflow;
     optional Zkr, Ssstrict evidence, Zama16b, and the RVA23.1 optional
     Smcdeleg/Ssccfg/Smdbltrp/Ssdbltrp items already tracked there.
   - **ISA-09:** RVA23.1/RVB23.1 optional additions and Zibi (out of RVA23S64 v1.0 scope).
   - **ISA-10:** Sdtrig/Sdext minimal debug-trigger subset (Open).
   - **Not claimed (recorded exclusion):** Zkt/Zvkt data-independent latency,
     Ziccif/Ziccrse/Ziccamoc PMA/coherence/fairness properties, and Ziccamoc's cacheability
     attribute claim; functional fetch, LR/SC, atomics, and AMOCASQ evidence is named in
     the matrix next to each excluded property.
5. **Toolchain/oracle support recorded.** LLVM 21.1.8 exposes `rva23u64`/`rva23s64`
   profile features and assembler attributes for all mandatory groups and the optional
   groups (Zicfilp/Zicfiss only under `experimental-zicfilp`/`experimental-zicfiss`);
   QEMU 11.1.3 provides `rva23s64`/`rva23u64` CPU models whose DTB covers the mandatory set
   and whose extension properties accept the optionals (no separate `ssqosid` or `sdext`
   property; `ssstrict`/`ssu64xl` are advertised by the profile model). A future RVA23S64
   profile requires its own issue and ADR: every mandatory gap closed with decode,
   execution, guest, and oracle evidence, plus an explicit decision on the unclaimed
   timing/PMA rules.

## Alternatives

- **Add an `rva23s64` profile from existing bits now:** rejected; it would lack Zcb, Zcmop,
  Zfa, Zfhmin, Zawrs, Zvfhmin, Zvbb, pointer masking, Svnapot, Sscofpmf, Ssstateen, and
  HPM event sampling, and would falsely claim a ratified profile.
- **Compose a "mostly RVA23S64" alias and document gaps:** rejected; the issue forbids any
  single RVA23S64 alias without golden evidence, and an alias would hide mandatory gaps
  and optional selection semantics.
- **Implement one missing extension under ISA-11 (for example Zfa or Zcb):** rejected;
  ISA-11 is an audit/exclusion record, while each accepted subset belongs to ISA-06,
  ISA-08, ISA-09, or ISA-10 with its own ADR, decode/execute evidence, and frozen-profile
  rules.
- **Treat LLVM `-march=rva23s64` and QEMU `rva23s64` as compliance proof:** rejected;
  assembler profile metadata and a QEMU CPU model are toolchain/oracle support, not
  execution conformance, and QEMU enables optional `sdtrig`/`ssstrict` by default.

## Consequences

- ISA-11 closes with a published composition matrix and a recorded exclusion; no source,
  test, profile bit, board preset, DTB byte, workload pin, or coverage cell changes.
- ISA-06/ISA-08 TODO wording, `docs/ISA.md` §6/§7.4, `docs/ISSUES.md`, `TODO.md`,
  `docs/dev/board-machine.md`, and `docs/dev/cli-config-testing.md` record the exclusion
  and routing; PLAT-02 remains the Server Platform assessment and its RVA_010/RVA_020 gap
  rows stay valid until a future composition issue produces golden evidence.
- RVA23S64 becomes an explicit documented non-goal for this release; future adoption is
  gated on closing the routed mandatory gaps and deciding the excluded timing/PMA
  properties before any profile or preset may be claimed.
