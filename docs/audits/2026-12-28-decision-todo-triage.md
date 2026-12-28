# Decision-only dependency-free TODO triage (2026-12-28)

Scope: after `COV-13` closed ([real-data closure](2026-12-28-cov13-realdata-closure.md)),
review TODO rows with no unfinished dependency whose remaining blocker is a project-owner
decision rather than an engineering dependency or a missing internal asset. Statuses are
unchanged until the owner decides; this record is an input to the next replan.

## Basis

- Source: [TODO.md](../../TODO.md) dependency/status columns and [ISSUES.md](../ISSUES.md)
  triggers. A row qualifies when every dependency in its chain is `none` or covered.
- Excluded: rows with unfinished issue dependencies (`HOST-02`, `HOST-03`, `ISA-09`,
  `ISA-06`, `ISA-08`, `ISA-02`, `PLAT-04`, `PLAT-05`, `PLAT-07`, `DV-02`, `DV-03`,
  `COSIM-01`, `COSIM-02`, `RTL-01`), and continuous `PROC-01`/`TOOL-02`/`PROC-02` which
  are already Open and need no decision to proceed.

## Decision candidates

| Issue | Lane/score | Decision needed | Notes when approved |
|---|---|---|---|
| `DV-05` | R3 / 3.10 / E2 | Allow raising the QEMU oracle timeout budget (or shorten the boot window) so the `kvm-smp` oracle can run `-smp 2` instead of the documented `-smp 1` parity note. | Smallest decision; measured `-smp 2` markers/checksum either match simIR and update the pin, or keep the note. |
| `DV-04` | R3 / 3.00 / E3 | Decide whether to open an oracle-release ADR / reference-only QEMU 11.2.0 fork proactively. | 2026-12-28 source check found no required behaviour delta over 11.1.3; otherwise frozen oracle stays. |
| `DV-01` | R3 / 2.75 / E4 / Open | Choose target upstream compliance suites and CI asset policy (which adapters run env-gated, no vendoring). | Already Open; scope decision unlocks D1 upstream suite adapter. |
| `HOST-01` | R2 / 2.75 / E4 | Choose the concrete guest-OS/KVM runtime scenario and scope (SBI/interrupts, guest OS, checkpoint, SMP beyond flat VS payload). | K1 gate gap matrix starts once a scenario is named. |
| `ISA-01` | R2 / 2.75 / E4 | Decide whether to fund CMO (`Zicbom`/`Zicboz`/`Zicbop`) without a current consumer or designate an RVA23 platform consumer. | Needs an ADR with profile impact and observable effect definition. |
| `PLAT-02` | R2 / 2.30 / E4 | Decide to target RISC-V Server Platform v1.0 as the server-class consumer. | `PLAT-01` preset contract is covered, so the consumer decision is the remaining trigger for gap analysis. |
| `COV-12` | R2 / 2.20 / E5 | Choose the full-config kernel + distro-rootfs consumer (distribution, middleware, build recipe, env-located asset path). | Frozen lean gate stays unchanged; opt-in manifest entry only. |
| `ISA-07` | R2 / 2.00 / E4 | Decide whether CPU-executed `Zve`/`Zvt` or Coral NPU ISA contracts belong in CPU ISA scope versus the existing `virt-accel`/`virt-simt` domains. | Needs pinned manual revision for any accepted subset. |
| `PLAT-06` | R2 / 1.70 / E4 | Decide whether to pursue a licensed QNX SDP RISC-V BSP and evaluation image. | Vendor/licensing decision; no legal asset path today. |
| `TOOL-01` | Continuous / 2.55 / E3 | Decide whether to add optional hybrid semantic KB retrieval proactively. | Lexical KB eval is 150/150, so the trigger is not met; optional improvement only. |

## Suggested first decisions

1. `DV-05`: smallest approval (oracle timeout budget) with the highest score among candidates.
2. `PLAT-02`: preset contract is now covered; only the server-platform target decision is
   missing.
3. `COV-12` / `HOST-01` / `ISA-01`: each becomes startable once a concrete target or
   consumer is named; otherwise they stay on their triggers.

## Owner decision (2026-12-28)

- Approved starting all candidates except `PLAT-06`: `DV-05`, `DV-04`, `TOOL-01`,
  `HOST-01`, `ISA-01`, `PLAT-02`, `COV-12`, and `ISA-07` (with `DV-01` already Open) were
  promoted to Open in [ISSUES.md](../ISSUES.md) and [TODO.md](../../TODO.md).
- `PLAT-06` was not started and remains trigger-gated Deferred until a licensed QNX
  RISC-V BSP/evaluation image is supplied.
- R2 and R3 return to Active with the approved Open rows; Dependency relations and
  P/R/E scores are unchanged.
