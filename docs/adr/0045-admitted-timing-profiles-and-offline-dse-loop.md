# 0045 — Admitted timing profiles and offline DSE loop admission evidence

Date: 2026-12-27. Status: accepted; implements the four-layer offline loop, pinned
`RiscvO3CPU` reference preset, typed candidate/profile schema, and third-axis timing
profiles of [ADR 0043](0043-offline-o3-dse-surrogate-feedback-plugin.md) on top of
[ADR 0026](0026-deterministic-timing-rob-local-model-and-offline-feedback.md) and
[ADR 0044](0044-cache-hierarchy-dialect-and-gem5-classic-dimension-mapping.md).

## Decision

1. **Typed candidate/profile schema.** `CandidateIr` (`timing/schema/candidate.rs`)
   validates typed pipeline, optional queue, optional `CacheHierarchyIr`, hazard, TLB, and
   contention parameters and admits to a `TimingConfig`; unmodeled cache dimensions fail
   with a typed `CandidateError` naming the dimension. Named profiles
   (`timing::profile`, `profile_names`): `default`, `prefetch-nextline`,
   `prefetch-stride-4`, `pinned-gem5-classic`. `default` equals `TimingConfig::default`
   (byte-identical rows). A non-default `--timing-profile` selects the static preset,
   requires accuracy `timing`, is rejected under relaxed/native/state accuracy, and cannot
   be combined with individual timing-model flags. Profiles enter the tree as static typed
   parameters plus pinned provenance below.
2. **Pinned GEM5 O3 reference preset.** `tools/gem5/gem5_pinned_o3.py` pins `RiscvO3CPU`
   with the same classic cache hierarchy, memory, and instruction bound as
   `gem5_pinned.py`; the harness `--cpu o3` selects it and records `cpu_preset` and its own
   `gem5_pinned_config_sha256` (pinned `8514daf9defb74de...`) as a separate provenance
   identity. Rows stay delta-only reference rows; absent GEM5 skips cleanly.
3. **Offline DSE loop (`tools/dse/dse.py`, stdlib only).** `features` builds typed feature
   rows; `score`/`replay` run deterministic exact-rational surrogate ranking (pinned
   weights hash, scorer version `dse-surrogate-v1`, seed) that replays bit-identically;
   `search` performs staged grid plus active-neighbor proposal, surrogate top-k
   pre-filtering, parallel exact `simir timing` replay (`--repeats` determinism check), and
   reproducible archive/Pareto/mapping output; `grid` emits the typed candidate set; `admit`
   accepts a candidate only when an exact-replay measured row exists; `plugin` invokes an
   env-located external executable through a file contract and prints SKIP when absent.
   Surrogate predictions are never evidence rows, gates, or releases, and all records carry
   `runtime_inference: false`.
4. **Admitted profiles and pinned evidence (200k-step `working_set`).** Deterministic
   replay admitted `prefetch-nextline` (candidate hash `8e92c1cf0fe912de...`, measured row
   `7683410e7d842435...`, 635,956 cycles, archive sha256 `140c3f321e74f7ef...`); measured
   archive rows also cover `default` (721,972), ancestors `prefetch-nextline-deg4`
   (617,404), and `prefetch-nextline-deg8` (607,164) with Pareto cost trade-offs recorded.
   Pinned O3 reference rows (2,000 dispatches): `mem_loop` simIR 3,258 vs GEM5 O3 2,150
   cycles (IPC +51.5%), `working_set` simIR 45,753 vs GEM5 O3 2,400 (+1806.9%), trace
   prefixes `f24753eae608209c`/`e487d58d010f3af4`; rows are measured reference deltas, not
   cycle truth. Full tables and reproduction commands live in
   [dse-loop.md](../performance/dse-loop.md).

## Consequences

- The offline loop is reproducible and audit-visible from files, hashes, and pinned rows;
  no plugin ABI, dynamic loading, runtime inference, new external Cargo dependency, or
  default-gate dependency is introduced.
- Admitted profile rows and default rows are measured through deterministic replay; a new
  candidate or dimension needs new measured rows and an updated admission record.
