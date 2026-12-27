---
kind: note
audience: maintainer
updated: 2026-12-27
---
# Future capability issues

The global TODO list is expressed exclusively as issues tracked in
[docs/ISSUES.md](docs/ISSUES.md). This file is the issue index: it mirrors the tracker so
any reader sees the same list, the same three statuses, and no other TODO form.

| Status | Meaning |
|---|---|
| Covered (已覆盖) | Delivered and evidenced in release documents; removed from tracking. |
| Open (已规划) | Planned issue in the tracker with a defined acceptance criterion. |
| Deferred / Rejected (延期/拒绝) | Postponed to a named trigger, or evaluated and rejected. |

## Open issues

| ID | Title | Priority |
|---|---|---|
| [ISS-01](docs/ISSUES.md#iss-01) | Linux RVV workload real-execution coverage | P0 |
| [ISS-02](docs/ISSUES.md#iss-02) | Profile matrix Linux workload coverage | P1 |
| [ISS-03](docs/ISSUES.md#iss-03) | Kernel F/D/A/B real-execution sampling | P1 |
| [ISS-04](docs/ISSUES.md#iss-04) | SMP Linux boot workload gate | P1 |
| [ISS-05](docs/ISSUES.md#iss-05) | Zicntr/Zihpm workload coverage | P1 |
| [ISS-06](docs/ISSUES.md#iss-06) | Accelerator and SIMT Linux workload coverage | P2 |
| [ISS-07](docs/ISSUES.md#iss-07) | parallel-batch CLI/API coverage | P2 |
| [ISS-08](docs/ISSUES.md#iss-08) | PMP/MMU negative-path coverage | P2 |
| [ISS-10](docs/ISSUES.md#iss-10) | Additional unprivileged ISA breadth | P2 |
| [ISS-11](docs/ISSUES.md#iss-11) | Additional privileged and system ISA breadth | P2 |
| [ISS-23](docs/ISSUES.md#iss-23) | Official list and dependency change tracking | P1 |
| [ISS-24](docs/ISSUES.md#iss-24) | Documentation drift and developer-experience gate | P2 |
| [ISS-26](docs/ISSUES.md#iss-26) | KVM guest SMP and Zk crypto A/B | P1 |

## Deferred issues

| ID | Title | Priority | Trigger |
|---|---|---|---|
| [ISS-09](docs/ISSUES.md#iss-09) | CMO extensions Zicbom/Zicboz/Zicbop | P2 | concrete consumer |
| [ISS-12](docs/ISSUES.md#iss-12) | Security, isolation, and IOMMU extensions | P3 | concrete scenario |
| [ISS-13](docs/ISSUES.md#iss-13) | ROB and decoupled queue local timing | P1 | pre-R3 gate |
| [ISS-14](docs/ISSUES.md#iss-14) | GEM5 pipeline reference harness | P1 | pre-R3 gate |
| [ISS-15](docs/ISSUES.md#iss-15) | Memory-system, multi-hart, and hazard timing | P2 | pre-R3 gate |
| [ISS-16](docs/ISSUES.md#iss-16) | Offline calibration and op-graph timing dialect | P2 | pre-R3 gate |
| [ISS-17](docs/ISSUES.md#iss-17) | External co-sim bridge runtime | P2 | R2/R3 trace surfaces |
| [ISS-18](docs/ISSUES.md#iss-18) | TLM, Fast Models, and LISA adapters | P3 | licensed pinned target |
| [ISS-19](docs/ISSUES.md#iss-19) | RVFI trace and Verilator lockstep | P2 | pinned RTL target |
| [ISS-20](docs/ISSUES.md#iss-20) | Compliance, random DV, and formal hooks | P2 | RTL-01 optional, CI assets |
| [ISS-21](docs/ISSUES.md#iss-21) | KVM host completeness | P2 | marker-level KVM gate today |
| [ISS-22](docs/ISSUES.md#iss-22) | Additional platform devices and board presets | P3 | concrete consumer |
| [ISS-25](docs/ISSUES.md#iss-25) | Hybrid knowledge-base retrieval | P3 | corpus size or user need |
| [ISS-28](docs/ISSUES.md#iss-28) | Native DBT and intra-machine hart threading | P2 | ADR 0029 spike gate |

## Rejected issues

| ID | Title | Priority | Decision |
|---|---|---|---|
| [ISS-27](docs/ISSUES.md#iss-27) | O3b two-stage TLB/permission cache | P3 | entry gates not met; canonical path unchanged |

## Covered capabilities

Covered capabilities are evidenced in the release documents and removed from tracking; see
the summary in [docs/ISSUES.md](docs/ISSUES.md#covered-capabilities). Notable covered
groups: core ISA contracts and frozen base, `rvv`/`rvv-fp` vector profiles, NPU/matrix/
host-SIMD/SIMT domains, the two-axis acceleration model, the unified Linux workload harness
(five workloads, KVM UP), and the R2 performance evidence set.
