# R3–R5 reconciliation operation log (2026-12-27)

Confirmer for every step: project maintainer (doc/planning maintainer). Time zone:
Asia/Shanghai. This log is append-only and retained with the reconciliation record and
the GAP verification record. Steps 1–20 predate the 2026-12-27 documentation
consolidation; tracker names `ISS-NN`/`SYS-NN` and filenames shown there are historical
and map to the unified registers/IDs recorded in the reconciliation record.

| Time | Step | Operation content | Confirmer |
|---|---|---|---|
| 2026-12-27T11:32+08:00 | 1 | Recovered previous-version TODO from git history and extracted all R3, R4, R5, Continuous, and R1 deferred/rejected entries (19 items); verified no section skipped | project maintainer |
| 2026-12-27T11:36+08:00 | 2 | Audited current tracking carriers: ISSUES.md issue statuses, TODO.md index, ISA §8 marker block, coverage.py GAPS mapping (12/12) | project maintainer |
| 2026-12-27T11:40+08:00 | 3 | Ran open-source retrieval on ratified specs (RVA23.1/RVB23.1, Zibi, E-Trace 2.0, Server Platform v1.0), gem5 RVV vector model, Sail/Spike/RVVTS differential, ACT4/TestRIG, and Linux 7.5 KVM RISC-V deltas | project maintainer |
| 2026-12-27T11:44+08:00 | 4 | Classified all items into ISA/COVERAGE (ISSUES.md) vs TIMING/COSIM/DV/RUNTIME/PLATFORM/PERF/TOOLING (ISSUES.md); created ISSUES.md with TIM-01..PLAT-02 and issue-level fields | project maintainer |
| 2026-12-27T11:47+08:00 | 5 | Rewrote ISSUES.md as ISA/coverage register only (COV-01..12, COV-09, ISA-05); preserved coverage marker blocks; retired former ISS-13..25/27/28 numbers | project maintainer |
| 2026-12-27T11:50+08:00 | 6 | Re-validated deferred/rejected dispositions; promoted TIM-01/TIM-02/DV-01 to Open with trigger evidence; kept PERF-06 Rejected and PERF-08 Deferred | project maintainer |
| 2026-12-27T11:52+08:00 | 7 | Verified GAP-01..12 registration and classification-derived gaps (11 groups / 20 issues); wrote GAP verification record with checker, time, confirmation | doc/planning maintainer |
| 2026-12-27T11:54+08:00 | 8 | Rebuilt TODO.md with per-issue dependency order, parallel flag, P/R/E + composite score, goal, status, tracker; sorted by stage and score | project maintainer |
| 2026-12-27T11:57+08:00 | 9 | Redirected moved-issue links in ISA.md, GLOSSARY.md, VERIFICATION.md, adr/README.md, dev/extension-seams.md; updated DOCS.md and docs/README.md information architecture | project maintainer |
| 2026-12-27T12:00+08:00 | 10 | Extended check-docs.sh and test-check-docs.sh for ISSUES.md, audits, and budgets; ran doc gate, self-test, link/anchor scan, pytest tools, and KB eval | project maintainer |
| 2026-12-27T12:04+08:00 | 11 | Recorded rectification items (RECT-01..RECT-08) and archived reconciliation, GAP, and operation-log records | project maintainer |
| 2026-12-27T12:20+08:00 | 12 | Upgraded KB retrieval: base query unchanged, fallback expansion (plural stem + domain synonyms) on zero hits, tag-based eval coverage; added 18 boundary/extreme/compat/edge questions (121->139); indexed .manifest sources; eval 139/139 | project maintainer |
| 2026-12-27T12:30+08:00 | 13 | Implemented `llm-ops` (GEMM/conv/transformer), `stack` (thread clone, file ops, procfs, middleware), `kvm-smp` (2-hart SMP host + KVM guest); updated manifest/init/rootfs builder/gate harness | project maintainer |
| 2026-12-27T12:38+08:00 | 14 | First gate runs: llm-ops reached MaxSteps (missing SIMIR_BOOT_OK/checksum format) -> fixed output format; stack hit MaxSteps with garbage output from fork path -> rewrote kernel features as CLONE_VM thread + sched_yield | project maintainer |
| 2026-12-27T12:57+08:00 | 15 | kvm-smp first run: vCPU1 KVM_RUN never returned (kvm-riscv guest preemption gap) -> scoped kvm-smp to single-vCPU guest on 2-hart SMP host; documented limitation in COV-09/analysis doc; re-ran gates | project maintainer |
| 2026-12-27T13:10+08:00 | 16 | Rebuilt rootfs with final sources; stack/kvm-smp gates re-running; QEMU oracle comparison scheduled after pins | project maintainer |
| 2026-12-27T13:25+08:00 | 17 | Gate results pinned and oracle-verified: llm-ops 226736343/109991/99553b53b99c5f1a, stack 185279921/97359/f3342c6e178c02c6, kvm-smp 361478762/12079 (markers+checksum match QEMU oracle); backfilled workloads_linux.rs and VERIFICATION.md; updated ISSUES/TODO/analysis records | project maintainer |
| 2026-12-27T13:30+08:00 | 18 | Full regression: check-docs OK (30 files), link scan 71 files bad=0, self-test R1-R10, pytest 27 passed, KB eval 139/139, simctl 55 tests passed | project maintainer |
| 2026-12-27T14:10+08:00 | 19 | Decomposed review §2.3 compromises into tracked issues: new DV-04 (QEMU oracle delta probe), HOST-03 (KVM second-vCPU preemption), DV-05 (kvm-smp oracle SMP flag parity), PERF-09 (perf matrix refresh), PERF-10 (semantic leaf boot cost), TOOL-02 (renderer-safe Markdown), COV-12 (full-kernel/distro-rootfs coverage), COV-13 (real-data realism); mapped remaining rows to TIM-02/TIM-05/TIM-03/DV-01/TOOL-01/HOST-01/DV-02 | project maintainer |
| 2026-12-27T15:10+08:00 | 21 | Merged SYSTEM-ISSUES into ISSUES as one register with domain-meaningful IDs (`COV-`, `ISA-`, `TIM-`, `COSIM-`, `RTL-`, `DV-`, `HOST-`, `PLAT-`, `PROC-`, `TOOL-`, `PERF-`); updated all links, TODO rows, coverage.py GAPS, and KB expectations | project maintainer |
| 2026-12-27T15:20+08:00 | 22 | Evaluated redundancy per DOCS rules and consolidated: removed CLI.md (generated `--help`/`--accel-list` owns the option table; config/output/exit/script/env rules merged into dev/cli-config-testing §1–§2); removed FEATURES.md (hierarchy + code homes condensed into dev/architecture §12 feature map); removed VERIFICATION.md (evidence rules, test inventory, pinned gate rows moved to dev/cli-config-testing §3/§7; limitations moved to ISA §6); updated DOCS.md IA/rules/budgets, check-docs/self-test, README maps, KB corpus | project maintainer |
| 2026-12-27T15:30+08:00 | 23 | Full regression after consolidation: check-docs OK (26 files), link/anchor scan 67 files bad=0, self-test R1–R10, KB eval 139/139 | project maintainer |
| 2026-12-27T19:40+08:00 | 24 | TIM-01 closed: typed `QueueConfig`/`OpClassesConfig` + `QueueReport`, decoupled CQ/UQ/RS/ROB model in `timing/model/queue.rs`, `--queue` CLI knobs and queue report lines, 12 new timing UTs and CLI tests; timing matrix 252/252 consistent, 60 pre-existing rows identical, six `queue-*` rows pinned | project maintainer |
| 2026-12-27T19:45+08:00 | 25 | TIM-02 closed: trace adapter -> SE replay ELF, pinned gem5 v26.0.0.0 config, env-located harness with delta report + provenance + calibration feedback, clean SKIP gate and hermetic fake-GEM5 tests; real GEM5 v26.0.0.0 built and 50k-instruction reference rows captured (instruction-count match on spin/mem_loop/working_set) | project maintainer |
| 2026-12-27T19:50+08:00 | 26 | R1 closure docs and gates: isa-ir/data-structures/cli-config-testing/architecture/ISA/GLOSSARY/performance docs, new gem5-reference doc, ISSUES/TODO R1 completed, KB questions added (eval 141/141), `check.sh` PASS (607 unit + 62 integration tests) | project maintainer |
| 2026-12-27T20:10+08:00 | 27 | Independent review of ADR 0026/0040/0043 and R1 commits: fixed extension-seams citation, D4 wording, cache-parity phrasing, matrix config names, duplicate memory-parallelism dimension, and consequence wording; squashed the four iterative ADR 0043 commits into one reviewed commit | project maintainer |
| 2026-12-27T20:15+08:00 | 28 | Re-planned R1 after ADR 0043: TIM-03/TIM-04 promoted Open on met triggers, TIM-06 (cache-dimension parity and typed cache-hierarchy dialect) and TIM-07 (offline O3/DSE surrogate feedback and external AI plugin) added Open, TIM-05 kept Deferred; order TIM-03/TIM-04 → TIM-06 → TIM-07 | project maintainer |

Result: complete trace from entry extraction to final TODO generation; 0 entries skipped,
0 unregistered gaps, 0 classification crossovers.
