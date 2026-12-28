# 0018 — Community-follow strategy and top-down re-phasing of H/X/A/T tracks

Date: 2026-12-23. Status: accepted (owner request: "community-follow strategy: before
starting a large feature/milestone, evaluate with the latest LTS as the main line and the
latest dev/forked as reference (add references.md); use this strategy to re-evaluate the
remaining H/X/A/T track todo/deferred items --- top-down re-phasing to meaningful names if
necessary").
Docs-only: no code, frozen oracle, profile, CLI or gate change. Amends the stage names and
Linux mainline pin of [0014](0014-h-aia-x-t-phasing.md) (its one-vertical-stage rule, frozen
oracle and hard compromises stand); the dependency tiers in [docs/dev/extension-seams.md §5](../dev/extension-seams.md#5-external-dependency-tiers-and-borrowing-boundaries) are re-ranked accordingly.

## Context
ADR 0014 staged X1 -> GDB symbols -> X2 -> AIA -> H1+T2 -> H2 -> H3 on a frozen QEMU 11.1.3
oracle, with Linux 6.12.99 as the AIA/H acceptance kernel. It used terse stage codes and a
pre-assessment kernel pin. The 2026-12-23 community assessment found:
- **Linux kernel:** newest active LTS is **7.3** (released 2026-10-18, projected EOL Oct
  2028); other active LTS lines are 6.18 and 6.12 (EOL Dec 2028) and 6.6/6.1 (EOL Dec 2027);
  latest stable is 7.4 (2026-12-21). The local 6.12.99 tree (`.stage/vendor/linux-6.12`,
  built with `CONFIG_KVM=y` + RISCV_APLIC/IMSIC) is an older LTS asset, not the newest LTS.
- **QEMU:** no LTS line. Latest stable is **11.2.0** (2026-12-16), latest 11.1 point release
  **11.1.4** (2026-11-28), and master is in the 12.0 development cycle. 11.2.0 carries
  RISC-V fixes directly relevant to the staged work: explicit S-mode IMSIC stride, MIP
  atomic/BQL-safe, G-stage write-permission check for VS-stage A/D updates, Svnapot PTE
  check before A/D update, virtual-instruction exception on svinval, LCOFI handling.
- **OpenSBI:** the project asset is v1.9 (`fw_dynamic.bin`); AIA needs >= 1.2. **LLVM/clang:**
  LLVM 21 env pin (`scripts/env.sh`).
- Remaining A-track (Coral NPU/IREE) and T-track (tests/verification/tooling: V-lite
  delivered, I-062 UART parity open, Tier 2 seams) items were mixed across the ADR 0010
  tiers and terse names.

## Decision
1. **Community-follow strategy** (standing; recorded in `docs/dev/cli-config-testing.md` §6 and the
   borrowing rules in `docs/dev/extension-seams.md` §5):
   - **Trigger:** before any large feature/milestone starts, one short timeboxed community
     assessment for the dependencies that milestone touches (kernel, QEMU, OpenSBI,
     toolchain). Not every cycle, not a research project.
   - **Mainline = latest active LTS.** For Linux, the newest kernel.org longterm line (7.3 at
     this assessment). New Linux-facing milestones claim against this mainline.
   - **Reference = latest dev/forked.** Latest upstream stable/dev trees and relevant forks
     are read for behavior, fixes and known issues; never copied, never a required gate,
     never silent re-pinning. Forks with another target domain (e.g. host-KVM VFIO/IOMMU
     passthrough) are recorded as out of scope.
   - **Frozen oracle stays frozen.** QEMU 11.1.3, `ORACLE_CPU`/`ORACLE_X1_CPU`/
     `ORACLE_X2_CPU`, `testkit/lib.rs`, `simctl/tests/linux_boot.rs`, default board profile
     and existing gate semantics are untouched. Deltas from latest trees are probed and
     recorded in the milestone ADR; a version change is a new profile/asset decision, never
     a silent drift.
   - **Recording:** each assessment row (date, mainline, reference, project pin/asset,
     decision) lives in `docs/dev/cli-config-testing.md` §6; borrowed patterns/evidence bars land in
     `docs/dev/extension-seams.md` §5. Reference tarballs/logs are gitignored (`.stage/vendor/`,
     `evidence/log/`) and missing network never blocks default gates. ADR 0010 tiers still
     apply (env-located Tier 1 skips when absent; core stays zero third-party crates; no
     vendored/linked Tier 3 stacks).
2. **2026-12-23 assessment** (summary in `docs/dev/cli-config-testing.md` §6):

   | Dependency | Mainline (LTS/stable) | Reference (latest dev/forked) | Pin/asset | Decision |
   |---|---|---|---|---|
   | Linux kernel | **7.3 LTS** (2026-10-18, EOL Oct 2028); other LTS 6.18/6.12 (EOL Dec 2028), 6.6/6.1 (Dec 2027); latest stable 7.4 (2026-12-21) | linux-next (7.5 dev), stable 7.4, avpatel/linux riscv_aia (merged to mainline), Ventana dev-upstream (KVM VFIO/IOMMU, out of scope) | 6.12.99 built Image/vmlinux in gitignored `.stage/vendor/linux-6.12` (legacy-LTS bring-up asset, KVM+AIA); 7.4 tarball incomplete | X-AIA/H-STAGE2/H-VIRT-IRQ/H-KVM-BOOT claim against Linux 7.3 LTS; build 7.3 assets at X-AIA start; keep 6.12.99 only as bring-up/fallback; no fork/BSP claims |
   | QEMU | no LTS line; latest stable **11.2.0** (2026-12-16), latest 11.1 point 11.1.4 (2026-11-28) | master (12.0 dev cycle); Ventana dev-upstream (host KVM+IOMMU/VFIO, not a TCG AIA×H reference); local old forks qemu-xuantie 8.2.94 / sifive-qemu 5.0.50 (older, unused) | frozen oracle **11.1.3** (2026-10-28) with `ORACLE_CPU`/`ORACLE_X1_CPU`/`ORACLE_X2_CPU`; 11.2.0 tarball in gitignored `.stage/vendor/qemu-11.2.0.tar.xz` (reference only) | keep 11.1.3 as the only gate oracle; read 11.2.0/master fixes as reference for X-AIA/H-STAGE2/H-VIRT-IRQ; probe deltas, never re-pin silently |
   | OpenSBI | pinned release v1.9 (AIA needs >= 1.2; no newer requirement in this pass) | upstream master | `fw_dynamic.bin` v1.9 asset | unchanged |
   | LLVM/clang | LLVM 21 env pin (`scripts/env.sh`) | upstream main | `SIM_CC`/`SIM_LLD`/`llvm-mc` | unchanged; Tier 1 tooling only |

3. **Top-down re-phasing to meaningful names.** The owner's H/X/A/T maps to H-track
   (hypervisor), X-track (extension profiles), A-track (accelerator/AI) and T-track
   (tests/verification/tooling — the repo's V-track plus Tier 1-2 test seams; V-track stays
   an alias). Old codes (X1/X2/H1+T2/H2/H3) remain historical aliases in ADR 0015/0017 and
   frozen CLI/profile identifiers (`--profile x1|x2` are not renamed).

   | Old | Meaningful name | Scope | Status |
   |---|---|---|---|
   | X1 | **X-TIME** | Sstc + Zicntr + Zihpm profile | delivered `0ce95c4a` (ADR 0015) |
   | X2 | **X-SVADU** | Svadu + `menvcfg.ADUE` | delivered `46c26ade` (ADR 0017) |
   | (AIA) | **X-AIA** | IMSIC/APLIC + DTB + Linux 7.3 LTS running AIA without PLIC-only fallback | next (one vertical stage) |
   | H1+T2 | **H-STAGE2** | HS/VS, `hgatp`, two-stage walk, HFENCE.VVMA/GVMA, TLB tag stage/VMID, G-stage watch set, golden walker diff, HS/VS harness/linker, `henvcfg.ADUE`/G-stage A/D + G-stage PTE-page epoch rules | planned |
   | H2 | **H-VIRT-IRQ** | VGEIN, VS-timer, AIA guest interrupt files, `hgeie`/`hgeip` | planned |
   | H3 marker | **H-KVM-BOOT** | Linux 7.3 LTS `CONFIG_KVM=y` host launching a VS guest, marker level; hours of wall-clock expected | planned |
   | (CMO) | **X-CMO** | Zicbom/Zicboz/Zicbop only if the mainline LTS or a concrete consumer needs them | deferred/conditional |
   | A-track | **A-CORAL-SPIKE / A-CORAL-IMPL / A-GPU** | Coral NPU + IREE design/reading spike (Tier 3); implementation demand-gated (Tier 4); GPU later | design/reading only |
   | V-lite | **T-VLITE** | upstream riscv-tests subset + random diff + Spike/Sail tool probe | delivered (I-008) |
   | I-062 | **T-UART-PARITY** | UART8250 multi-byte parity after a dedicated QEMU probe (frozen 11.1.3 + latest 11.2.0 reference) | Tier 1 remaining, open |
   | Tier 2 | **T-RVFI-TRACE, T-MC-XCHECK, T-TIMING-TEXT** | RVFI trace render/compare; LLVM MC/riscv-opcodes cross-check; timing/event text export | planned, Tier 2 |
   | CLI config | **T-CONFIG-DOCTOR** | typed config file, global flags, `check doctor` | planned, deferred |
   | V tier 3 | **T-RTL-LOCKSTEP, T-FORMAL** | Verilator/RVFI RTL lockstep; riscv-formal/Sail RTL-side formal | Tier 3 after pinned RTL target/spec |
   | Tier 4 | **T-COSIM-BRIDGE, T-DEVICES-EXT, T-FFI** | C2 cosim bridge/adapters, further devices (I-057/I-064), stable C ABI | Tier 4 demand-gated |

4. **Re-evaluated remaining todo/deferred:**
   - **X-track:** X-TIME and X-SVADU are delivered; next is **X-AIA** on the Linux 7.3 LTS
     mainline (build the 7.3 asset first); **X-CMO** stays conditional.
   - **H-track:** **H-STAGE2 -> H-VIRT-IRQ -> H-KVM-BOOT** in order. QEMU 11.2.0's G-stage
     write-permission/A-D fix is reference for H-STAGE2; its explicit S-mode IMSIC stride
     and LCOFI handling are reference for X-AIA/H-VIRT-IRQ. The AIA×H thin-oracle compromise
     from ADR 0014 stands (probe transcript + documented assumption, not a differential).
   - **A-track:** remains design/reading only; no runtime dependency or code staged; latest
     upstream IREE/Coral NPU are references; implementation waits for a concrete scenario +
     ADR (Tier 4).
   - **T-track:** **T-UART-PARITY** is the remaining Tier 1 item and can run before or
     interleaved with X-AIA; Tier 2 (**T-RVFI-TRACE**, **T-MC-XCHECK**, **T-TIMING-TEXT**)
     and **T-CONFIG-DOCTOR** are the next zero-dependency seams; Tier 3/4 stay deferred as
     before; no capability or performance claim.
   - **Unchanged:** frozen oracle/profiles/testkit/linux_boot/default board, no `SIMIR_*`
     switch, no full-rootfs simIR Linux claim, no SMP host-thread/SMT model, no JIT/DMI fast
     paths (Tier 5), no reports/audits.

## Alternatives rejected
- **Re-pin everything to the very latest (QEMU 11.2.0, Linux 7.4) now:** breaks the frozen
  oracle evidence for C4/C5/C5-SMP and makes a non-LTS stable release the mainline;
  reference-only avoids dual truth.
- **Keep Linux 6.12.99 as mainline because it is already built:** it is an older LTS, not
  the newest LTS; keeping it as a bring-up asset while claiming against 7.3 honors the
  strategy without discarding build evidence.
- **Keep terse codes only:** codes do not say what a stage is; meaningful names become the
  planning vocabulary while frozen identifiers keep working unchanged.
- **Copy behavior from LTS/dev trees or embed fork features (e.g. Ventana VFIO):** violates
  the borrowing register rule (patterns/evidence bars, not code) and the target domain
  (TCG AIA×H, not host passthrough).

## Consequences
- `docs/dev/cli-config-testing.md` §6 carries the pins and assessment summary; the
  borrowing and dependency-tier rules live in [docs/dev/extension-seams.md §5](../dev/extension-seams.md#5-external-dependency-tiers-and-borrowing-boundaries); `docs/ISA.md`, `docs/FEATURES.md`, `docs/ISSUES.md`, and `docs/ISA.md §8` use the meaningful names;
  ADR 0014 gains an addendum pointer only.
- No code, test, oracle, profile, CLI or gate change. The next milestone (X-AIA) starts with
  building the Linux 7.3 LTS asset and a milestone ADR; the 6.12.99 asset stays a bring-up
  fallback only.
