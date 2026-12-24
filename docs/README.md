# Docs — map and rules

Top-level truth lives in PLAN.md, STATUS.md and track/. This directory holds design docs and
five audience interfaces. Legacy process/evidence docs (agent/human/beta/features/reviews/
release and the old learn tree) are archived in git history at 796a6b4c and are not active.

## Five interfaces (one per audience)
| Audience | Entry | What it answers |
|---|---|---|
| Owner (human) | [interfaces/owner-human.md](interfaces/owner-human.md) | decisions, learning, what to read, how progress is shown |
| Owner (AI agents) | [interfaces/owner-agent.md](interfaces/owner-agent.md) | how agents work, review rules, boundaries, reporting |
| Maintainer / contributor | [interfaces/maintainer.md](interfaces/maintainer.md) | build/test, crate map, style, how to add ISA/tests/docs |
| Beta / 3rd-party user | [interfaces/beta-user.md](interfaces/beta-user.md) | current status (reset, not ready), future scope, reporting |
| Ecosystem / 3rd-party developer | [interfaces/ecosystem-developer.md](interfaces/ecosystem-developer.md) | adding peripherals, IR frontends, host backends, co-sim adapters; evidence gates |

## Architecture (reviewed 2026-12-17; C5-SMP pushed 2026-12-21; C6 ARCH/CORE/IR/EXT/HOSTACCEL/COSIM-probe pushed 2026-12-22 as `28df3df4`, ADR 0007/0008/0009; C5-PLATFORM checkpoint + GDB RSP leaf pushed `14ccb8e4`, ADR 0011/0012; X1 `0ce95c4a` adds real TLB ADR 0013, X1 profile ADR 0015, GDB ELF symbols ADR 0016 and H/AIA/X phasing ADR 0014; X2 Svadu ADR 0017 committed `46c26ade`; ADR 0018 community-follow strategy + H/X/A/T re-phasing committed `e2967e94`; working tree implements X-AIA ADR 0019 — Smaia/Ssaia `--profile aia`, AIA CSRs, IMSIC/APLIC, AIA boards/DTB, AIA guests + Linux 7.3 LTS gate — T-UART-PARITY I-062 fixed, H-STAGE2 ADR 0020 — `--profile h` (H bit 17, bits `0x27fff`), H/VS CSRs and traps, two-stage VS+G-stage translation with `henvcfg.ADUE`/G-stage A/D, stage/VMID-tagged TLB + `HFENCE.VVMA/GVMA`, H checkpoint 1443 B, DTB `h`, `tests/guest-h` 4 guests vs `ORACLE_H_CPU` — and the NEMU A-track reference/plan assessment (I-071); Tier 1 complete, H-STAGE2 delivered, next H-VIRT-IRQ)
Start with [architecture/README.md](architecture/README.md) — goals, crate map, decisions,
open questions per cycle.
- [architecture/isa-ir.md](architecture/isa-ir.md) — typed ISA, decoder/encoder, CSR, bytes/
  typed/text, IR and LLVM/MLIR boundaries.
- [architecture/core-system-runtime.md](architecture/core-system-runtime.md) — hart, MMU/traps,
  fabric/devices, machine runtime, checkpoint, security/H hooks.
- [architecture/timing-perf.md](architecture/timing-perf.md) — 5-stage in-order + cache,
  timing IR, experiments, validation (OOO deferred).
- [architecture/cli-config-testing.md](architecture/cli-config-testing.md) — CLI/config,
  scripts, testkit/guest protocol, KB/RAG code indexing.
- [architecture/future-tracks.md](architecture/future-tracks.md) — LLVM/MLIR role, ARMv9/
  RISC-V H/security/coherence pre-embedding, Fast Models/AMBA PV/LISA cosim, Verilator/formal,
  host acceleration/SMP/SIMD/SMT, NPU/GPU/AI (IREE/Coral/EQueue), timing IR/dialect;
  §9 dependency tiers, dialect-first extension template, the Tier 1-5 deferred re-ranking and
  §9.5 community-follow strategy + H/X/A/T re-phased names (ADR 0018).

## Learning and code
- [learn/code/](../learn/code/README.md) — guided walkthroughs of key code and main flows;
  source, guest tests and scripts are in the KB/RAG with line citations.
- [learn/README.md](../learn/README.md), [ROADMAP.md](../learn/ROADMAP.md),
  [REFERENCES.md](../learn/REFERENCES.md) — 12 h/week plan, reading, notes, KB.
- [learn/rag/README.md](../learn/rag/README.md) — knowledge base config/eval (code+docs).

## Subdocs
- Feature details: docs/features/<feature>/ (created with the feature; updated when done)
- ISA details: docs/isa/<extension>/ (created with the extension; status in track/ISA.md)
- ADRs: docs/adr/ (short, only decisions that constrain future work; C2: 0001-ir-events-timing;
  C3: 0002-c3-isa-breadth; C5-BOARD/Linux boot + frozen C4/C5 oracle + milestone split:
  0003-board-machine-linux-boot; C4: 0004-c4-privilege-mmu-pmp; C5-BOOT:
  0005-c5-boot-sv57-irq-devices-linux; C5-SMP: 0006-c5-smp-multi-hart; C6: 0007-c6-platform-
  kernel-device-seams, 0008-c6-hostaccel-vhost-leaf, 0009-c6-cosim-probe-gated;
  deferred re-evaluation: 0010-dependency-tiers-dialect-first; C5-PLATFORM: 0011-checkpoint-
  container, 0012-gdb-rsp-leaf; X-track: 0013-real-tlb-translation-cache, 0014-h-aia-x-t-
  phasing, 0015-x1-oracle-profile-sstc-zicntr-zihpm, 0016-gdb-elf-symbols, 0017-x2-svadu-
  profile, 0018-community-follow-strategy-and-rephasing; all fast paths
  (DMI/JIT/fast fetch/memory) are tracked as host acceleration in track/HOST-ACCEL.md and deferred)
- Architecture evolution: update the relevant architecture doc + ADR when a decision changes;
  no dual truth.

## Update rules
1. One fact, one place: status in track/; design rationale in architecture/; learning in
   learn/; never copy status tables into several docs.
2. A doc is done only when its code/tests are done; update both in the same change.
3. No reports, checksums, exit/acceptance/audit files, or per-task dashboards.
4. Link files, don't restate them. Keep top-level docs within one screen where possible.
5. Old claims must be deleted or marked historical; no dual truth.
