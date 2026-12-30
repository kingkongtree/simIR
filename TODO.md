# Global issue-scheduled TODO

The TODO is expressed only as individual issues with one acceptance criterion each. All
issues live in [docs/ISSUES.md](docs/ISSUES.md) as one register. Tracking is issue-driven
only: there are no phase lanes, so every row below is an issue with dependency order,
parallel flag, risk/effort scoring, and goal ownership. The v0.5 release closes main
development; after v0.5, work continues issue by issue with no new release-wide tracking
surface.

## Fields and scoring

- **Goal**: the measurable outcome the issue closes.
- **Dependency**: predecessor issue IDs in required order; `Parallel: yes/no` states
  whether the issue can run alongside its predecessor's other successors.
- **P / R / E**: priority 1..5 (P0=5, P1=4, P2=3, P3=2), risk 1..5, effort 1..5.
- **Score**: `0.45 × P + 0.30 × (6 − R) + 0.25 × (6 − E)`, rounded to 2 decimals.
  Rows are sorted by Score descending.
- **Tracker**: canonical issue detail and acceptance criteria; this table mirrors status.

## Open issues

Open issues are the active work queue. Deferred issues start only when their named
trigger fires or a new issue is opened.

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---:|---:|---:|---:|---|---|
| [TOOL-03](docs/ISSUES.md#tool-03) | TOOL | IREE offline lowering/fusion trace contract, decoupled API, and feedback | ACCEL-01 contract (covered) → TOOL-03 | yes | 3 | 3 | 4 | 2.75 | Open | [TOOL-03](docs/ISSUES.md#tool-03) |
| [COV-14](docs/ISSUES.md#cov-14) | COV | IREE/AME-derived AI/NN/RL workload and trace-driven validation | TOOL-03 → COV-14 | yes | 3 | 3 | 4 | 2.75 | Open | [COV-14](docs/ISSUES.md#cov-14) |
| [PERF-16](docs/ISSUES.md#perf-16) | PERF | Host x86 auto-vectorized/tensorized AME/MME kernel leaf (NEMU-referenced) | ADR 0062 feasibility (covered) → PERF-16 | yes | 3 | 4 | 4 | 2.45 | Open | [PERF-16](docs/ISSUES.md#perf-16) |
| [TOOL-05](docs/ISSUES.md#tool-05) | TOOL | Separate-project `iree-ame` fork and conforming trace-bundle exporter | TOOL-04 decision (covered) → TOOL-05 | yes | 3 | 4 | 5 | 2.20 | Open | [TOOL-05](docs/ISSUES.md#tool-05) |
| [ISA-13](docs/ISSUES.md#isa-13) | ISA | AME (Ztt) v0.6 / C950 MME pilot profile, ISA, and oracle | ISA-12 research (covered) → ISA-13 | yes | 3 | 5 | 5 | 1.90 | Open | [ISA-13](docs/ISSUES.md#isa-13) |
| [ACCEL-02](docs/ISSUES.md#accel-02) | ACCEL | Programmable NPU/tensor engine prototype and trace-driven feedback | ACCEL-01 contract (covered) → ACCEL-02 | yes | 2 | 5 | 5 | 1.45 | Open | [ACCEL-02](docs/ISSUES.md#accel-02) |

## Deferred issues

Deferred issues start only when their named trigger fires in [docs/ISSUES.md](docs/ISSUES.md)
or an open predecessor closes.

| ID | Category | Goal | Dependency (order) | Parallel | P | R | E | Score | Status | Tracker |
|---|---|---|---|---:|---:|---:|---:|---|---|
| [HOST-02](docs/ISSUES.md#host-02) | RUNTIME | Linux 7.5 KVM RISC-V host delta adoption | HOST-01 (covered) → HOST-02 | no | 3 | 3 | 3 | 3.00 | Deferred | [HOST-02](docs/ISSUES.md#host-02) |
| [ISA-09](docs/ISSUES.md#isa-09) | ISA | RVA23.1/RVB23.1 optional extensions and Zibi follow-up | PROC-01 (covered) → ISA-09 | yes | 3 | 3 | 3 | 3.00 | Deferred | [ISA-09](docs/ISSUES.md#isa-09) |
| [PLAT-07](docs/ISSUES.md#plat-07) | PLATFORM | Community and vendor platform direction watchlist | PROC-01 (covered) scan; PLAT-02 (assessed), ISA-09 | yes | 2 | 3 | 2 | 2.80 | Deferred | [PLAT-07](docs/ISSUES.md#plat-07) |
| [ISA-06](docs/ISSUES.md#isa-06) | ISA | Remaining unprivileged ISA breadth groups | PROC-01 (covered) → ISA-06 | yes | 3 | 3 | 4 | 2.75 | Deferred | [ISA-06](docs/ISSUES.md#isa-06) |
| [ISA-08](docs/ISSUES.md#isa-08) | ISA | Remaining privileged and system ISA breadth groups | PROC-01 (covered) → ISA-08 | yes | 3 | 3 | 4 | 2.75 | Deferred | [ISA-08](docs/ISSUES.md#isa-08) |
| [COSIM-01](docs/ISSUES.md#cosim-01) | COSIM | External co-sim bridge runtime | TIM-01 (covered) → COSIM-01 | yes | 3 | 4 | 4 | 2.45 | Deferred | [COSIM-01](docs/ISSUES.md#cosim-01) |
| [HOST-03](docs/ISSUES.md#host-03) | RUNTIME | KVM guest second-vCPU preemption gap | HOST-02 → HOST-03 | no | 3 | 4 | 4 | 2.45 | Deferred | [HOST-03](docs/ISSUES.md#host-03) |
| [PLAT-04](docs/ISSUES.md#plat-04) | PLATFORM | OpenHarmony RISC-V platform entry | PLAT-01 (covered) → PLAT-04; COV-12 (covered, standard system) | yes | 3 | 4 | 4 | 2.45 | Deferred | [PLAT-04](docs/ISSUES.md#plat-04) |
| [RTL-01](docs/ISSUES.md#rtl-01) | COSIM | RVFI trace and Verilator lockstep | TIM-01 (covered) → RTL-01 | yes | 3 | 4 | 4 | 2.45 | Deferred | [RTL-01](docs/ISSUES.md#rtl-01) |
| [DV-03](docs/ISSUES.md#dv-03) | DV | E-Trace 2.0 trace output conformance | RTL-01 → DV-03 | yes | 2 | 3 | 4 | 2.30 | Deferred | [DV-03](docs/ISSUES.md#dv-03) |
| [COSIM-02](docs/ISSUES.md#cosim-02) | COSIM | TLM, Fast Models, LISA adapters | COSIM-01 → COSIM-02 | no | 2 | 4 | 4 | 2.00 | Deferred | [COSIM-02](docs/ISSUES.md#cosim-02) |
| [PLAT-05](docs/ISSUES.md#plat-05) | PLATFORM | AOSP Android RVA23 target study | ISA-01 (covered), ISA-06, ISA-08, ISA-09 → PLAT-05; PLAT-01 (covered), COV-12 (covered) | yes | 3 | 5 | 5 | 1.90 | Deferred | [PLAT-05](docs/ISSUES.md#plat-05) |
| [PLAT-06](docs/ISSUES.md#plat-06) | PLATFORM | QNX 8 RISC-V evaluation watch | vendor BSP trigger | yes | 2 | 5 | 4 | 1.70 | Deferred | [PLAT-06](docs/ISSUES.md#plat-06) |
| [ISA-02](docs/ISSUES.md#isa-02) | ISA | Security and isolation subset after ADR (Smmtt/CoVE/AP-TEE/IOPMP) | ISA-08 → ISA-02 | no | 2 | 5 | 5 | 1.45 | Deferred | [ISA-02](docs/ISSUES.md#isa-02) |

## Execution order

Work proceeds in score order over the Open rows; a Deferred row moves to Open only when
its Issue detail trigger fires or its predecessor opens it. Closed issues are recorded in
the [covered capabilities](docs/ISSUES.md#covered-capabilities) table of the issue
register with their closure evidence, and no phase-based execution lanes are used. The
v0.5 release ends main development; afterwards tracking remains issue-only and work
continues as piecemeal issue-driven changes.

## Covered capabilities

Covered capabilities are evidenced in release documents and removed from tracking; see
the summary in [docs/ISSUES.md](docs/ISSUES.md#covered-capabilities) and the register at
[docs/ISSUES.md](docs/ISSUES.md).
