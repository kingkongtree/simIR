# GAP verification record (2026-12-27)

Permanent audit record: every identified GAP, including gaps surfaced while classifying
R3–R5 items, is checked for formal registration and end-to-end status tracking. Checker:
doc/planning maintainer. Check time: 2026-12-27T11:52:00+08:00. Confirmation: confirmed
against the registers and the coverage generator.

## Coverage GAPs (GAP-01..GAP-12)

| GAP | Gap | Stage | Category | Registered issue | Tracker carrier | Checker | Check time | Confirmation |
|---|---|---|---|---|---|---|---|---|
| GAP-01 | Linux RVV workload real execution | R5 | COVERAGE | COV-01 | [ISSUES.md](../ISSUES.md#cov-01) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-02 | Profile matrix workload coverage | R5 | COVERAGE | COV-02 | [ISSUES.md](../ISSUES.md#cov-02) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-03 | SMP Linux boot workload gate | R5 | COVERAGE | COV-04 | [ISSUES.md](../ISSUES.md#cov-04) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-04 | Kernel F/D/A/B sampling | R5 | COVERAGE | COV-03 | [ISSUES.md](../ISSUES.md#cov-03) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-05 | Zicntr/Zihpm coverage | R5 | COVERAGE | COV-05 | [ISSUES.md](../ISSUES.md#cov-05) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-06 | parallel-batch CLI/API coverage | R5 | COVERAGE | COV-07 | [ISSUES.md](../ISSUES.md#cov-07) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-07 | Accelerator/SIMT workload coverage | R5 | COVERAGE | COV-06 | [ISSUES.md](../ISSUES.md#cov-06) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-08 | PMP/MMU negative-path coverage | R5 | COVERAGE | COV-08 | [ISSUES.md](../ISSUES.md#cov-08) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-09 | CMO extensions | R5 | ISA | ISA-01 | [ISSUES.md](../ISSUES.md#isa-01) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-10 | Remaining B subextensions | R5 | ISA | ISA-03 | [ISSUES.md](../ISSUES.md#isa-03) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-11 | Security/IOMMU extensions | R5 | ISA | ISA-02 | [ISSUES.md](../ISSUES.md#isa-02) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| GAP-12 | Privileged/system breadth | R5 | ISA | ISA-04 | [ISSUES.md](../ISSUES.md#isa-04) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |

Generator check: [tools/workloads/coverage.py](../../tools/workloads/coverage.py) `GAPS`
maps 12/12 entries to the same issue identifiers; [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items)
and the summary block in [ISSUES.md](../ISSUES.md) are regenerated from that table.
No unmapped GAP remains; no free-floating gap exists.

## Classification-derived gaps (non-ISA/coverage items)

These items were surfaced while extracting and classifying R3–R5 work. Each is registered
and tracked with status; none is left unrecorded.

| Source | Registered issue | Stage | Category | Tracker carrier | Checker | Check time | Confirmation |
|---|---|---|---|---|---|---|---|
| TIM-01/02/03/04 | TIM-01..TIM-04 | R3 | TIMING | [ISSUES.md](../ISSUES.md#issue-index) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| COSIM-01/02, RTL-01, DV-01 | COSIM-01..DV-01 | R4 | COSIM / DV | [ISSUES.md](../ISSUES.md#issue-index) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| HOST-01, PLAT-01 | HOST-01, PLAT-01 | R5 | RUNTIME / PLATFORM | [ISSUES.md](../ISSUES.md#issue-index) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| PROC-01, PROC-02, TOOL-01 | PROC-01..TOOL-01 | Continuous | TOOLING | [ISSUES.md](../ISSUES.md#issue-index) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| PERF-06, PERF-08 N3-N4 | PERF-06, PERF-08 | R1 | PERF | [ISSUES.md](../ISSUES.md#issue-index) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered (Rejected/Deferred) |
| New: GEM5 RVV vector timing | TIM-05 | R3 | TIMING | [ISSUES.md](../ISSUES.md#tim-05) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| New: Sail/Spike/RVVTS differential | DV-02 | R4 | DV | [ISSUES.md](../ISSUES.md#dv-02) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| New: E-Trace 2.0 conformance | DV-03 | R4 | DV | [ISSUES.md](../ISSUES.md#dv-03) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| New: Linux 7.5 KVM host deltas | HOST-02 | R5 | RUNTIME | [ISSUES.md](../ISSUES.md#host-02) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| New: Server Platform v1.0 baseline | PLAT-02 | R5 | PLATFORM | [ISSUES.md](../ISSUES.md#plat-02) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |
| New: RVA23.1/RVB23.1 + Zibi | ISA-05 | R5 | ISA | [ISSUES.md](../ISSUES.md#isa-05) | doc/planning maintainer | 2026-12-27T11:52+08:00 | Confirmed registered |

## Summary

- Coverage GAPs: 12/12 registered and traceable to issue details with status and priority.
- Classification-derived gaps: 11 groups / 20 issues registered in the unified register.
- Unregistered / dangling gaps: 0.
- All entries carry checker, check time, and confirmation state; retain this record in
  place as audit evidence.
