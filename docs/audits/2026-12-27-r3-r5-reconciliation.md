# R3–R5 reconciliation and TODO replanning record (2026-12-27)

Scope: the previous release-lane TODO (R3–R5 plus Continuous and deferred/rejected
residuals), re-evaluated with open-source information retrieval and re-registered as
issue-level work. This record is append-only audit evidence; operation steps and
confirmers are in [the operation log](2026-12-27-operation-log.md) and GAP checks in
[the GAP verification record](2026-12-27-gap-verification-record.md). Identifiers below
use the unified domain scheme in [ISSUES.md](../ISSUES.md); earlier `ISS-NN`/`SYS-NN`
trackers were merged into it (history note: retired numbers remain vacant and are not
reused).

## Checklist (100% of extracted entries plus new candidates)

Sources: every R3/R4/R5 item, every Continuous item, and every deferred/rejected item from
the previous TODO. Status integrates open-source findings (ratified list 2026-10-20/12-03,
gem5 RVV vector model, Sail/Spike/RVVTS differential, Linux 7.5 KVM RISC-V deltas, RISC-V
Server Platform v1.0).

| Source entry | Issue | Phase | Category | Goal | Status | Verdict |
|---|---|---|---|---|---|---|
| TIM-01 | TIM-01 | R3 | TIMING | Deterministic ROB/queue local timing | Open | Gate closed; status promoted |
| TIM-02 | TIM-02 | R3 | TIMING | GEM5 pipeline reference harness | Open | Gate closed; depends TIM-01 |
| TIM-03 | TIM-03 | R3 | TIMING | Memory/multi-hart/hazard timing | Deferred | Trigger = TIM-01/02 evidence |
| TIM-04 | TIM-04 | R3 | TIMING | Offline calibration/op-graph dialect | Deferred | Trigger = TIM-01/02 evidence |
| COSIM-01 | COSIM-01 | R4 | COSIM | External co-sim bridge runtime | Deferred | Trigger = TIM-01 trace schema |
| COSIM-02 | COSIM-02 | R4 | COSIM | TLM/Fast Models/LISA adapters | Deferred | Licensed target trigger kept |
| RTL-01 | RTL-01 | R4 | COSIM | RVFI trace and Verilator lockstep | Deferred | Pinned RTL target trigger kept |
| DV-01 | DV-01 | R4 | DV | Compliance/random DV/formal hooks | Open | No internal blocker; CI assets only |
| ISA-01 | ISA-01 | R5 | ISA | CMO Zicbom/Zicboz/Zicbop | Deferred | Consumer trigger kept |
| ISA-02 | ISA-02 | R5 | ISA | Security/isolation/IOMMU subset | Deferred | Scenario/ADR trigger kept |
| ISA-03 | ISA-03 | R5 | ISA | Additional unprivileged ISA breadth | Open | Registered |
| ISA-04 | ISA-04 | R5 | ISA | Additional privileged/system breadth | Open | Registered |
| HOST-01 | HOST-01 | R5 | RUNTIME | KVM host completeness | Deferred | Non-ISA direction |
| PLAT-01 | PLAT-01 | R5 | PLATFORM | Platform devices and board presets | Deferred | Non-ISA direction |
| PROC-01 | PROC-01 | Continuous | TOOLING | Official list/dependency sync | Open | Non-ISA direction |
| PROC-02 | PROC-02 | Continuous | TOOLING | Docs drift/dev-experience gate | Open | Non-ISA direction |
| TOOL-01 | TOOL-01 | Continuous | TOOLING | Hybrid knowledge-base retrieval | Deferred | Non-ISA direction |
| PERF-06 | PERF-06 | R1 | PERF | O3b two-stage TLB/permission cache | Rejected | Re-evaluated; rejection stands |
| PERF-08 N3-N4 | PERF-08 | R1 | PERF | Native DBT and hart threading | Deferred | Spike gate stands |
| WORK-01 W3 | COV-09 | R5 | COVERAGE | KVM guest SMP and Zk crypto A/B | Open | Registered |
| New (search) | TIM-05 | R3 | TIMING | GEM5 RVV vector timing reference | Deferred | New: gem5 RVV 1.0 vector model |
| New (search) | DV-02 | R4 | DV | Sail/Spike differential and RVVTS | Deferred | New: Sail default ACT4 reference |
| New (search) | DV-03 | R4 | DV | E-Trace 2.0 trace conformance | Deferred | New: E-Trace 2.0 ratified 2026-10-20 |
| New (search) | HOST-02 | R5 | RUNTIME | Linux 7.5 KVM host delta adoption | Deferred | New: Linux 7.5 KVM changes |
| New (search) | PLAT-02 | R5 | PLATFORM | RISC-V Server Platform v1.0 baseline | Deferred | New: Server Platform v1.0 |
| New (search) | ISA-05 | R5 | ISA | RVA23.1/RVB23.1 refresh and Zibi | Open | New: ratified 2026-10-20/12-03 |

Coverage check: 19 previous entries extracted (4 R3 + 4 R4 + 6 R5 + 3 Continuous + 2 R1
residual) and 6 new candidates recorded = 25/25 rows, zero skipped. Related coverage gaps
are enumerated separately in [the GAP verification record](2026-12-27-gap-verification-record.md).

## Classification boundary and numbering

All work items now live in one register, [ISSUES.md](../ISSUES.md), with globally unique
domain identifiers: `COV-` (coverage/workload gaps), `ISA-` (ISA breadth), `TIM-`
(timing), `COSIM-`/`RTL-` (co-simulation and RTL), `DV-` (differential/formal/trace
verification), `HOST-` (virtualization runtime), `PLAT-` (platform/device presets), `PROC-`
and `TOOL-` (process/tooling), and `PERF-` (performance model leaves). The earlier split
into two registers (`ISS-NN`/`SYS-NN`) was retired when the unified scheme landed; retired
numbers stay vacant.

Cross-document references were redirected to the unified anchors:
[ISA.md](../ISA.md) §7, [GLOSSARY.md](../GLOSSARY.md),
[dev/extension-seams.md](../dev/extension-seams.md), and
[dev/cli-config-testing.md](../dev/cli-config-testing.md).


## ID migration map (2026-12-27 consolidation)

| Old | New | Old | New | Old | New | Old | New |
|---|---|---|---|---|---|---|---|
| ISS-01 | COV-01 | ISS-09 | ISA-01 | ISS-26 | COV-09 | ISS-30 | COV-10 |
| ISS-02 | COV-02 | ISS-10 | ISA-03 | ISS-27 | PERF-06 | ISS-31 | COV-11 |
| ISS-03 | COV-03 | ISS-11 | ISA-04 | ISS-28 | PERF-08 | ISS-32 | COV-12 |
| ISS-04 | COV-04 | ISS-12 | ISA-02 | ISS-29 | ISA-05 | ISS-33 | COV-13 |
| ISS-05 | COV-05 | ISS-13 | TIM-01 | ISS-14 | TIM-02 | ISS-15 | TIM-03 |
| ISS-06 | COV-06 | ISS-16 | TIM-04 | ISS-17 | COSIM-01 | ISS-18 | COSIM-02 |
| ISS-07 | COV-07 | ISS-19 | RTL-01 | ISS-20 | DV-01 | ISS-21 | HOST-01 |
| ISS-08 | COV-08 | ISS-22 | PLAT-01 | ISS-23 | PROC-01 | ISS-24 | PROC-02 |
| SYS-01 | TIM-01 | SYS-02 | TIM-02 | SYS-03 | TIM-03 | SYS-04 | TIM-04 |
| SYS-05 | COSIM-01 | SYS-06 | COSIM-02 | SYS-07 | RTL-01 | SYS-08 | DV-01 |
| SYS-09 | HOST-01 | SYS-10 | PLAT-01 | SYS-11 | PROC-01 | SYS-12 | PROC-02 |
| SYS-13 | TOOL-01 | SYS-14 | PERF-06 | SYS-15 | PERF-08 | SYS-16 | TIM-05 |
| SYS-17 | DV-02 | SYS-18 | DV-03 | SYS-19 | HOST-02 | SYS-20 | PLAT-02 |
| SYS-21 | DV-04 | SYS-22 | HOST-03 | SYS-23 | DV-05 | SYS-24 | PERF-09 |
| SYS-25 | PERF-10 | SYS-26 | TOOL-02 | — | — | — | — |

## Deferred / rejected re-evaluation

- `TIM-01`/`TIM-02` moved from Deferred to Open: the pre-R3 gate (two-axis model, toolchain
  verification, unified workload matrix) is closed, so the former trigger was satisfied.
- `TIM-03`/`TIM-04`/`TIM-05` stay Deferred until `TIM-01`/`TIM-02` evidence rows exist.
- `COSIM-01`/`COSIM-02`/`RTL-01`/`DV-03` stay Deferred on trace-schema or licensed/pinned
  target triggers.
- `DV-01` moved to Open because its only blocker is optional CI assets, not an internal
  dependency.
- `PERF-06` rejection re-checked against current evidence: no VS-heavy gate and no measured
  win, so Rejected stands. `PERF-08` stays Deferred under the ADR 0029 spike gate.
- `HOST-01`/`HOST-02`, `PLAT-01`/`PLAT-02`, `TOOL-01`, `ISA-01`, `ISA-02` keep external
  triggers.

## Rectification items

| Ref | Non-conforming finding | Rectification action | Owner | Due | Status |
|---|---|---|---|---|---|
| RECT-01 | Non-ISA/coverage items mixed into the ISA/coverage register | Split, then unified again into one register with domain identifiers; redirect cross-doc links | Doc/planning maintainer | 2026-12-27 | Fixed in this audit |
| RECT-02 | Issue tracker missing dependency/risk/effort/score/goal fields | Rebuilt [TODO.md](../../TODO.md) with full issue-level fields and score formula | Planning maintainer | 2026-12-27 | Fixed in this audit |
| RECT-03 | Status distortion: TIM-01/02 listed Deferred after pre-R3 gate closed | Promote `TIM-01`/`TIM-02` to Open; record trigger evidence | Planning maintainer | 2026-12-27 | Fixed in this audit |
| RECT-04 | Moved issue links in ISA/GLOSSARY/dev/ADR references | Redirect to unified issue anchors | Doc maintainer | 2026-12-27 | Fixed in this audit |
| RECT-05 | No permanent audit record for reconciliation and GAP checks | Archive reconciliation, GAP record, operation log under docs/audits/ | Doc maintainer | 2026-12-27 | Fixed in this audit |
| RECT-06 | New documentation files not covered by docs gate | Register ISSUES.md and audits in DOCS.md, docs/README.md, check-docs.sh, self-test fixture | Doc/tooling maintainer | 2026-12-27 | Fixed in this audit |
| RECT-07 | Issue-field completeness not machine-checked | Add a check-docs rule or self-test asserting required TODO columns and register coverage (tracked by PROC-02) | Tooling maintainer | 2027-01-09 | Open |
| RECT-08 | New register and audit records not represented in KB eval corpus (tracked by PROC-02) | Add representative questions for ISSUES.md and audit records, then rerun KB eval | Tooling maintainer | 2027-01-16 | Open |
