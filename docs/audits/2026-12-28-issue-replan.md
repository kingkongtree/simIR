# Deferred issue re-evaluation and TODO replanning (2026-12-28)

Scope: re-evaluate every Deferred issue and refresh the phase plan after the R2 closures
([ADR 0046](../adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md),
[ADR 0047](../adr/0047-scalar-crypto-zk-profile-and-workload.md),
[ADR 0048](../adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md)) and the COV-09 /
ISA-03..ISA-05 closure records. This record is append-only; the live register is
[ISSUES.md](../ISSUES.md) and the execution plan is [TODO.md](../../TODO.md).

## Basis and method

- Current state: `scripts/check.sh` passes (665 workspace tests, docs gate 42 files, KB
  eval 150/150); frozen profiles, DTB bytes, rootfs digest, and the QEMU 11.1.3 oracle are
  unchanged. Reference inputs checked for this review: staged QEMU 11.2.0 source tarball,
  pinned Linux 7.3 LTS assets with 7.4 tarball staged, LLVM 21.1.8 tooling.
- Every Deferred issue was checked against its trigger, dependency, and current asset or
  consumer availability. Items with an unmet external trigger stay Deferred with explicit
  trigger text; items whose trigger is now met are promoted to Open; stale dependency and
  scoring fields are corrected. There are 26 Deferred issues before this review.

## Decisions

- **PLAT-03 promoted to Open (R2).** Its trigger explicitly included R2 workload headroom,
  and the R2 workload and ISA lanes are now closed. The `virt` board already provides the
  ACLINT/PLIC/UART/AIA devices the baseline Zephyr gate needs, so the hard PLAT-01
  dependency is removed; optional PLAT-01 presets stay nice-to-have. P1 still needs an
  env-located Zephyr image or build recipe.
- **DV-04 stays Deferred (R3).** The QEMU 11.2.0 source tarball is staged as reference
  only, but a 2026-12-28 source comparison against the pinned 11.1.3 oracle tree found no
  required behaviour delta from the ISA-03/ISA-04/ISA-05 closures: `trans_svinval.c.inc`,
  the RISC-V page-table walk in `tcg/cpu_helper.c` (PBMT/Svade/Svnapot/A-D), and the LCOFI
  paths in `tcg/pmu.c` are unchanged. The 11.2.0 IMSIC change is a container/stride
  refactor with overlap assertions. No oracle-release ADR is opened, so the trigger stays
  unmet; the trigger records the source check and the Goal keeps the delta inventory for a
  future probe.
- **Dependency and trigger refreshes, still Deferred.** COSIM-01 and RTL-01 now record
  TIM-01 as covered (the missing triggers are a real endpoint and a pinned RTL target;
  RVFI-style retire export already exists via `--rvfi-out`). HOST-01's trigger is rewritten
  to the remaining concrete guest-OS/KVM scenario; HOST-02 notes Linux 7.4 staged while
  7.5 is not pinned. PLAT-05 now depends on ISA-01, ISA-06, ISA-08, and ISA-09 (full RVA23
  breadth) in addition to PLAT-01 and COV-12. ISA-06 notes that RV32I/RV32E/RV64E need an
  architecture-width ADR first. ISA-09 records that LLVM 21 and the staged QEMU 11.2.0
  reference still do not accept Zibi. TOOL-01 uses a measurable trigger (lexical KB eval
  below 100% or a documented lexical miss). COV-12, COV-13, ISA-01, and ISA-02 gain
  explicit Trigger bullets.
- **Scoring and ordering fixes.** ISA-01 had Priority P2 with numeric P=2; the numeric
  priority is corrected to P=3 (score 2.75) to match the P2/P3 mapping used everywhere
  else. COV-13 effort is lowered from 4 to 3 (score 3.00) because the initrd manifest and
  QEMU oracle harness already exist and only the pinned dataset remains. TODO rows are
  re-sorted strictly by score descending within each phase.
- **PLAT-07 watchlist review.** The R2-style watchlist review confirms the six rows with
  the profile-delta mapping moved from ISA-05 to ISA-09 and the RTOS row pointing at the
  now-open PLAT-03. No new gate is opened by the watchlist.

## Per-issue re-evaluation (26 Deferred items before review)

| Issue | Phase | Trigger check | Verdict after review | Field changes |
|---|---|---|---|---|
| COV-12 | R2 | no consumer/full-rootfs asset | Deferred | explicit Trigger bullet |
| COV-13 | R2 | no pinned real dataset | Deferred | explicit Trigger; E 4→3, score 2.75→3.00 |
| ISA-01 | R2 | no concrete CMO consumer | Deferred | explicit Trigger; P 2→3, score 2.30→2.75 |
| ISA-02 | R2 | no threat model/first ADR | Deferred | explicit Trigger |
| ISA-06 | R2 | no consumer for remaining groups | Deferred | Trigger notes RV32 width ADR boundary |
| ISA-07 | R2 | no accelerator ISA consumer/revision | Deferred | none |
| ISA-08 | R2 | no consumer for remaining privileged groups | Deferred | none |
| ISA-09 | R2 | LLVM 21 and QEMU 11.2.0 lack Zibi | Deferred | Trigger records the 2026-12-28 tool check |
| COSIM-01 | R3 | TIM-01 covered; no real endpoint | Deferred | Trigger narrowed; Dependency TIM-01 covered |
| COSIM-02 | R3 | COSIM-01 deferred; licensed target absent | Deferred | none |
| RTL-01 | R3 | TIM-01/export covered; no RTL target | Deferred | Trigger narrowed; Dependency TIM-01 covered |
| DV-02 | R3 | DV-01 D1 adapter not accepted; Sail pin absent | Deferred | none |
| DV-03 | R3 | RTL-01 deferred; no trace consumer | Deferred | none |
| DV-04 | R3 | 11.2.0 reference staged; source check shows no required delta vs 11.1.3 | Deferred | Trigger records check; Goal inventory expanded |
| DV-05 | R3 | oracle timeout budget unchanged (25 s, `-smp 1`) | Deferred | none |
| HOST-01 | R2 | hypervisor-aia covered; guest-OS scenario absent | Deferred | Trigger rewritten |
| HOST-02 | R2 | HOST-01 K1 not accepted; Linux 7.5 not pinned | Deferred | Trigger notes 7.4 staged / 7.5 absent |
| HOST-03 | R2 | HOST-02 deferred; preemption fix not pinned | Deferred | none |
| PLAT-01 | R2 | no consumer/board requirement | Deferred | Trigger references PLAT-02/PLAT-05 |
| PLAT-02 | R2 | no server-class consumer; PLAT-01 P1 not accepted | Deferred | none |
| PLAT-03 | R2 | R2 workload headroom met | **Open** | Status Open; Dependency relaxed to none; Trigger met note |
| PLAT-04 | R2 | no pinned OpenHarmony target/image | Deferred | none |
| PLAT-05 | R2 | RVA23 breadth incomplete; no A3 gate/image | Deferred | Trigger/Dependency add ISA-06/ISA-08 |
| PLAT-06 | R2 | no QNX RISC-V BSP/licensed image | Deferred | none |
| PLAT-07 | R2 | watchlist review completed; no spin-off trigger | Deferred | acceptance review note; mapping ISA-05→ISA-09 in watchlist |
| TOOL-01 | Continuous | lexical KB eval 150/150; no documented miss | Deferred | Trigger made measurable |

## PLAT-07 watchlist review (2026-12-28)

| Direction | Current mapping | Action |
|---|---|---|
| RVA23 distribution class | ISA-06, ISA-08, ISA-09; Linux workload gates; COV-12 | Keep linked; open a rootfs gate only on a consumer trigger |
| Server Platform v1.0 and UEFI/ACPI | PLAT-02 | Gap matrix only; no board preset without golden evidence |
| FreeBSD, Xen, OP-TEE | watch entry | Open only with a concrete consumer and pinned target |
| RTOS family | PLAT-03 (Open, R2 workload headroom) | One RTOS gate first; do not duplicate per RTOS |
| Vendor silicon and verticals | watch entry | No QEMU model: external board evidence or recorded limitation only |
| Vector and AI libraries | workload coverage lanes; COV-13; PLAT-07 | Keep tracking under workload coverage, not a platform issue |

## Resulting plan

- **Open rows (5):** PLAT-03 (R2, score 3.55) is the next R2 platform item; DV-01 (R3,
  score 2.75) is the active R3 entry row; Continuous keeps PROC-01, TOOL-02, and PROC-02.
- **Deferred rows (25):** R2 keeps 17 trigger-gated Deferred rows (COV-12, COV-13,
  ISA-01, ISA-02, ISA-06, ISA-07, ISA-08, ISA-09, HOST-01, HOST-02, HOST-03, PLAT-01,
  PLAT-02, PLAT-04, PLAT-05, PLAT-06, PLAT-07) plus open PLAT-03 (18 R2 rows); R3 keeps 7
  Deferred rows (COSIM-01, COSIM-02, RTL-01, DV-02, DV-03, DV-04, DV-05) plus open DV-01
  (8 R3 rows); Continuous keeps TOOL-01 plus three open rows. No issue is closed or
  rejected in this review.
- **TODO updates:** R2/R3/Continuous tables refreshed, PLAT-03 shows Open and DV-04 stays
  Deferred with a refreshed trigger/goal, dependencies and scores updated (PLAT-03,
  PLAT-05, COV-13, ISA-01, COSIM-01, RTL-01), strict score ordering restored, and
  execution-order prose updated.
- **Validation:** docs gate (43 files) and `scripts/check.sh` pass after the register/TODO
  edits; no code, profile, oracle, or workload asset changed.
