# 0059 — Safe-Rust native lowered-block leaf (gated `dbt` re-adoption)

Date: 2026-12-29. Status: accepted. Amends the `dbt` rejection in ADR 0029/ADR 0042;
`intra-machine-mt` remains unavailable by ADR 0060.

## Context

The PERF-14 entry condition asks for a fresh profile after PERF-11/PERF-13 and allows a
gated leaf with real-workload makespan and differential evidence. The refreshed profile
([PERF-11/12/13 closure audit](../audits/2026-12-29-perf11-13-closure.md)) showed ISA decode
plus canonical execute at about 17–18% of Linux boot samples, below the 25% example
yardstick, while block-loop bookkeeping, fetch/translation, PMP/TLB, and RAM paths held
the remaining time. ADR 0042 therefore left `dbt` unavailable without a new adoption ADR.

The controlled optimization preference is to take aggressive, gated risk when the leaf
stays state-accuracy-only, opt-in, fail-closed, and does not add a second architectural
semantics definition.

## Decision

Adopt the existing `dbt` leaf as `AccelLeaves::NATIVE_DBT` under `Speed::Native`
(`NATIVE = RELAXED | NATIVE_DBT`), implemented as a safe-Rust lowered-block backend inside
the canonical block loop:

- `Hart::run_block` keeps the canonical decoder as the only decoder and `Hart::execute`
  as the only full ISA semantics path. It lazily lowers a selected subset (integer ALU,
  shifts, branches/jumps, and base load/store width/sign cases via the same `load`/`store`
  helpers) on the first cache hit into `LoweredInsn`; unsupported or privileged operations
  stay on the canonical path on the same step.
- `NATIVE_DBT` also installs the block engine's host-side fast slots: an 8-entry fetch-page
  translation/PMP cache, a 512-slot data-page translation cache keyed by effective mode,
  `satp`, `mstatus` SUM/MXR, `menvcfg`, access kind/size/offset, fetch-derived epoch, and
  page-walk TLB epoch, and a 65536-entry predecoded block cache. Every fast slot is derived
  host state, is cleared on restore or fetch-epoch change, and never enters a checkpoint.
- Native speed stays state-accuracy only: any accuracy above `state` with `--speed
  native` fails closed, matching relaxed cadence. Accuracy-bound trace, dump, and event
  surfaces stay on reference/semantic paths.
- Idle/deadline handling shares the relaxed contract: the tight `wfi; j wfi` detector now
  runs in block hits, `run_block` yields on a detected idle loop, and the fast-forward
  engine clamps to the earliest clocked ACLINT/RTC or Sstc timer deadline instead of fixed
  caps/chunks.

## Evidence

Same-host release measurements on Xeon Gold 6133, same assets and stop markers:

| Row | Reference/semantic | Native (`--speed native --accuracy state`) | Speedup |
|---|---:|---:|---:|
| Bare 100,000,006-step loop | reference 6.96 s | 5.60 s | 1.24x |
| Linux `base` full run (185,464,406 steps, 98,611 traps) | reference 33.735 s; semantic 33.311 s | 31.182 s | 1.082x vs reference; 1.068x vs semantic |
| Linux `kvm-guest` most complex row (176,068,146 steps, 5,869 traps) | reference 33.493 s | 31.996 s | 1.047x |

Refreshed 3-repetition same-host baseline (16 default manifest workloads, 4 configs):
native was fastest on all 13 non-SMP rows at 1.031–1.088x reference; SMP rows kept
reference fastest (native 0.942–0.947x). Native Linux `base` ended on the same
`SIMIR_BOOT_OK` marker with pinned `steps=185464406`, `traps=98611`,
`pc=0xffffffff805d37fa`; bare ended `guest PASS (steps=100000006 traps=0)`. Relative to the
documented ADR 0058 baseline (173.06 s Linux, 47.29 s bare), the combined result is about
5.55x Linux and 8.45x bare.

Verification required and retained: `cargo test --workspace --release`, the explicit Linux
workload QEMU differential gate, checkpoint byte-identity for semantic/relaxed/native
leaves, the self-modifying-code/trap block-engine parity test with the native leaf active
(`Hart::set_native_dbt(true)`), and `scripts/check.sh` (fmt, clippy, docs, KB). The leaf
keeps SMC re-fetch, TLB/PMP invalidation, A/D updates, trap entry, and interrupt sampling
unchanged; event/trace ordering is rejected by construction.

## Alternatives rejected

- Unsafe JIT/LLVM machine-code emission: violates the safe-core boundary and a 17–18%
  decode+execute share cannot justify a second semantics path.
- Replacing canonical execution or decoding: rejected; lowered cases reuse canonical
  helpers and fall back on the same step for anything else.
- Making native the default tier: rejected; it stays opt-in and state-only.

## Consequences

- `dbt` is available at `Speed::Native`; `intra-machine-mt` stays unavailable (ADR 0060).
- PERF-14 closes under covered capabilities; reference/semantic behavior, checkpoint ABI,
  and event/trace contracts are unchanged.
- Native results remain advisory same-host throughput numbers; QEMU remains the oracle.
