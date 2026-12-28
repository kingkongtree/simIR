# 0014 — H/AIA/X-track phasing: one vertical stage at a time on a frozen oracle

Date: 2026-12-22/23 (owner request "implement full extensions, AIA, real virtualization, full GDB symbols" with the
standing strictness bar; this ADR records the four-track staging agreed before starting the
work, and is referenced by [0015](0015-x1-oracle-profile-sstc-zicntr-zihpm.md) and
[0016](0016-gdb-elf-symbols.md)).
Status: accepted; X1 (stage 1) and the GDB-symbol stage are implemented in the same working
tree; AIA, H1+T2, H2 and H3 are not started.

## Context
The model reached a clean boundary after [0013](0013-real-tlb-translation-cache.md): C5-BOOT
(Sv57, async interrupts, fabric devices), C5-SMP (cooperative round-robin multi-hart),
C5-PLATFORM checkpoints ([0011](0011-checkpoint-container.md) v2) and the GDB RSP leaf
([0012](0012-gdb-rsp-leaf.md)) are all in place, and every one of them is pinned by the frozen
C4/C5 QEMU oracle (`testkit::ORACLE_CPU`: `rv64,h=false,sstc=false,zicntr=false,zihpm=false`).
What is still missing for a KVM-host-capable RISC-V platform is a *set of extensions* (Sstc,
Zicntr/Zihpm, AIA, H/VS, Svadu/CMO as needed), each of which changes a different layer and
none of which the frozen oracle can arbitrate.

Three facts constrain any staging:
- **The only oracle is vendor QEMU 11.1.3.** Every new capability needs an independent CPU
  property string (a new profile) or a probe; re-recording the frozen gates is not acceptable
  because their logs are the evidence for C4/C5/C5-SMP.
- **Each layer has a different failure mode.** A CSR predicate bug is caught at a few dozen
  guest instructions; a two-stage walk bug only shows up under a realistic page-table shape;
  an AIA guest-interrupt-file bug is hard to arbitrate at all because the oracle itself is
  thin there. Interleaving those in one branch would make every failure expensive to localise.
- **Wall-clock cost is dominated by simulated Linux**, not by unit tests: a minimal-init boot
  is ~1.6e8 steps (~2 min in release), a Buildroot userspace boot is longer, and a KVM guest
  would be hours. Stage order must keep the expensive gates at the end.

## Decision
1. **Four tracks, in this order, each with its own oracle profile and its own evidence.**
   - **X1 — Sstc + Zicntr/Zihpm.** New profile (ADR 0015), new CSRs and masks, `STATE_ABI` 2.
     Kills the `rdtime` trap into M-mode / OpenSBI emulation that every S/U guest otherwise
     pays (I-051). Cheap, high leverage, unblocks honest S-mode timing.
   - **GDB symbols — pulled forward between X1 and AIA.** Zero-dependency ELF `.symtab` +
     minimal `.debug_line` (ADR 0016). Good marginal value per line while the large H/AIA
     work is not started; explicitly *not* a full DWARF expression evaluator.
   - **AIA — IMSIC/APLIC + DTB + Linux 6.12.99 running AIA.** Needs X1 in place because
     `time`/`stimecmp` move into the guest. Acceptance: DTB advertises AIA, Linux boots and
     reports APLIC/IMSIC without falling back to PLIC-only.
   - **H1+T2 — HS/VS, `hgatp`, two-stage walk, `HFENCE.VVMA/GVMA`.** Extend the TLB tag
     (stage/VMID), add a G-stage watch set, keep the uncached two-stage walker as the golden
     model and add a two-stage differential, plus a new HS/VS guest harness and linker.
   - **H2 — `hstatus.VGEIN`, VS-timer, AIA guest interrupt files, `hgeie/hgeip`.**
   - **H3 (marker level only) — Linux 6.12.99 with `CONFIG_KVM=y` as host, launching a VS
     guest.** The gate stops at a guest-entry marker. **Expect hours of wall-clock**; this is
     an honest expectation, not a claim that the run is cheap.
   - **X2 (Svadu) is after H1.** The A/D write-back argument from ADR 0013 §3 (a PTE store must
     not bump the TLB epoch) has to be redone for hard/extension A/D updates and for the
     G-stage PTE pages; doing it before two-stage exists would mean redoing it.
2. **Every new capability is a new profile; the frozen one is not touched.** X1 adds
   `Extension::Sstc`/`Zihpm` at the end of the bitmask, a constructor, a CLI `--profile c5|x1`
   and a DTB extension list. `testkit::ORACLE_CPU`, `testkit/lib.rs`,
   `simctl/tests/linux_boot.rs`, the default board profile and all existing gate cache
   semantics are unchanged. Each stage re-runs the full frozen gate set (fmt, clippy, release
   unit/integration, guest differential, GDB, checkpoint, Linux UP/SMP gates) on top.
3. **"Full extensions" is redefined as "the set a Linux KVM host needs":** X1, X2 (A/D update),
   AIA, H (HS/VS + two-stage + AIA virtualisation), CMO (as needed). Breadth extensions
   without a Linux/KVM consumer are not staged here.
4. **Explicitly out of scope** (so they are not silently assumed):
   - Spike/Sail as a second oracle (only the existing env-gated probe).
   - JIT / DMI fast paths (Tier 5, host acceleration; unchanged).
   - `HashMap` caches anywhere in the model (determinism).
   - Serialising derived state (TLB, PLIC routes, profile-derived fields) into checkpoints.
   - Any full-rootfs simIR Linux claim (I-055 stands: minimal-init only).
   - An SMP concurrency model (harts stay cooperative round-robin).
5. **Hard compromises, stated up front.**
   - QEMU 11.1.3 is the only oracle; where QEMU is thin (e.g. VS guest interrupt file
     arbitration under AIA×H) the evidence will be a probe transcript plus a documented
     assumption, not a differential claim.
   - The frozen profile cannot be edited; a bug that would require changing it becomes a new
     profile + a new gate, which is deliberately expensive.
   - Each stage documents what it does *not* model in the model itself (e.g. X1 does not
     sample host PMU events, only stores `mhpmevent`/`mhpmcounter` values), not only in the
     ADR.
6. **Most likely failure points (tracked so they are not discovered late).**
   - H3 KVM-guest wall-clock cost on the canonical interpreter (hours; could exceed budget).
   - Two-stage TLB observability: tag/watch/A-D/PMP interactions that are correct but differ
     from QEMU in unspecified windows.
   - AIA×H coupling: VS guest interrupt files have the weakest independent oracle.

## Alternatives rejected
- **One monolithic "full extensions + H + AIA" branch.** Every layer would be debugged through
  the most expensive gate, and the frozen C4/C5 evidence could not be separated from new
  regressions.
- **Edit the frozen `ORACLE_CPU` and re-record the gates.** Destroys the C4/C5 evidence
  baseline and violates the "frozen oracle" rule; ADR 0003/0005/0006 rely on it.
- **AIA before X1** (so Linux timer behaviour is unchanged): AIA without Sstc still traps
  `rdtime` into M-mode/OpenSBI for every S/U context, so the timer path stays contaminated.
- **GDB symbols deferred until after H.** The symbol work is mostly independent (an ELF/DWARF
  parser in `simctl`) and is needed to debug the H gates; pulling it forward costs no
  architectural risk.
- **Second oracle (Spike/Sail) now.** Would give independent arbitration but is a much larger
  project than the staged work; the existing env-gated probe remains a smoke test only.

## Consequences
- The tracker (`docs/FEATURES.md`, `docs/ISSUES.md`, `docs/ISA.md`) carries one row per
  stage with its oracle profile and evidence path, so a stage can be finished, parked or
  dropped without ambiguity.
- ADR 0015 (X1) and ADR 0016 (GDB symbols) are the first two concrete instantiations; both
  documented their cross-check against the vendor QEMU source at the listed line numbers and
  their rejected alternatives.
- Any statement elsewhere that "no TLB / no symbols / no extensions" is stale once the
  corresponding stage lands; the stage ADRs supersede those statements rather than editing
  history.

## Addendum (2026-12-23) — X2 pulled ahead of AIA/H1
Owner decision: X2 (Svadu, [0017](0017-x2-svadu-profile.md)) moves ahead of AIA and H1.
The S-mode first-stage `menvcfg.ADUE` gate is independent of `hgatp`/two-stage translation and
was a small vertical slice on the new X2 profile (`--profile x2`), so implementing it now does
not have to be redone. The H-specific remainder stays with H1: `henvcfg.ADUE`, two-stage and
G-stage A/D updates, and the G-stage PTE-page epoch rules. The staged order after this change
is X1 -> GDB symbols -> X2 -> AIA -> H1+T2 -> H2 -> H3; the frozen oracle and all existing
gate semantics are still untouched.

## Addendum (2026-12-23, second) — community-follow re-phasing
[0018](0018-community-follow-strategy-and-rephasing.md) records the community-follow strategy
(assess before a large feature/milestone; latest active LTS as mainline, latest dev/forked as
reference) and re-phases the remaining stages to meaningful names: **X-AIA** (was AIA, on
the Linux 7.3 LTS mainline), **H-STAGE2** (was H1+T2), **H-VIRT-IRQ** (was H2),
**H-KVM-BOOT** (was H3 marker); X-CMO and the T-track items keep their tiers. ADR 0014's
constraints (one vertical stage at a time, frozen QEMU 11.1.3 oracle and `ORACLE_*`
profiles, one new profile/evidence per capability) are unchanged; 6.12.99 remains a
legacy-LTS bring-up asset.

## Addendum (2026-12-23, third) — X-AIA implemented
[X-AIA](0019-x-aia-smaia-ssaia-profile-aia-devices-linux.md) lands as `--profile aia` (bits
0x1ffff: Smaia/Ssaia appended after X2's bit 14), `qemu-virt-aia(-1g)` boards, AIA CSRs,
IMSIC/APLIC devices, DTB and the ignored/cached Linux 7.3 LTS gate; T-UART-PARITY (I-062)
lands in the same iteration. The frozen oracle/profile/gates are untouched. 7.3 LTS boots
with `zicbom=false,zicboz=false`, so **X-CMO remains conditional** (It6 decision point).
Next stage: **H-STAGE2** on a new `h` profile.
