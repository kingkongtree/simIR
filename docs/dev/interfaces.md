# Core interface specifications

This page defines the contracts between workspace crates and extension seams. It is the
reference for adding an ISA feature, device, board binding, observer, timing consumer, or
adapter without breaking dependency direction or determinism. Data layouts are in
[data-structures.md](data-structures.md); IR and dialect internals are in
[ir-dialects.md](ir-dialects.md).

## 1. Interface rules

1. **Typed at the boundary.** Every crate boundary exchanges typed structs, enums, traits,
   or references. Strings, files, and environment lookups stay at `simctl`, loaders, or
   host adapter leaves.
2. **Fail closed.** Invalid input, unsupported version, unknown dialect, unmapped access, or
   unavailable optional tool returns a typed error; it never silently falls back to a
   different semantic path.
3. **Observation is read-only.** Observers receive typed events or snapshots; they cannot
   mutate hart, machine, device, or checkpoint state.
4. **One execution path.** Features extend `Hart::step` through typed `Instruction` and the
   `Bus` contract. No parallel shortcut engine bypasses traps, profile gating, or checkpoint
   state.
5. **Deterministic and host-neutral by default.** Contract crates have no wall clock,
   randomness, thread scheduling, or OS handles. Optional host leaves are isolated and
   explicitly selected.
6. **No unsafe in contract crates.** `unsafe` is confined to a host leaf with documented
   invariants and tests.

## 2. Crate dependency contracts

Source: [Cargo.toml](../../src/rust/Cargo.toml) and crate entry points in
[architecture.md §2](architecture.md#2-workspace-layers).

| Producer | Contract exposed | Allowed consumers | Forbidden knowledge |
|---|---|---|---|
| `isa` | Typed `Instruction`, `RawInsn`, `Profile`, CSR metadata, decode/encode APIs | `ir`, `hart`, `timing`, `simctl` | Hart state, memory, files, environment |
| `ir` | `IrInst`, `Cfg`, `Effects`, typed `Event`, `EventSink`, `EventTrace` | `hart`, `timing`, `simctl`, `machine` | Execution, host time, mutable state |
| `trace-view` | Trace filter masks/range/sampling, deterministic field render helpers, typed trace/selection/view/action/evidence/capability projections and canonical JSON | `simctl`, MCP/daemon/UI clients | Execution, host I/O, observer mutation, parsing rendered text |
| `knowledge-view` | Knowledge audience/scope/citation/recipe contracts and canonical JSON sharing the trace-view page/error envelope | MCP knowledge/recipe tools and clients | Retrieval index storage, model inference, execution |
| `dialect` | `DialectId`, `Version`, `Stage`, `Verify`, `Render`, envelope checks | `platform-ir`, `cosim-proto`, adapters | Concrete schema definitions |
| `platform-ir` | Verified `DeviceIr`, `PlatformIr`, `DeviceTxn`, `PassthroughContract` | `devir`, `devices`, `machine`, adapters | Physical addresses in `DeviceIr`, execution |
| `fabric` | `Device`, `Window`, `DmaRequest`, `FabricError`, `RamStore`, route contracts | `devices`, `devir`, `machine`, `vhost` | ISA semantics, ELF, CLI, host I/O |
| `hart` | `Hart`, `State`, `Bus` trait, trap/MMU/PMP behavior, step API | `machine`, `simctl` tests | Files, board addresses, test-exit policy, timing |
| `machine` | `BoardSpec`, `Machine`, `SmpMachine`, loaders, boot, checkpoint | `simctl`, tests | ISA decode rules, device register implementation, CLI parsing |
| `timing` | `TimingConfig`, `simulate`/model entry, `TimingReport` | `simctl`, tests | Mutating execution, host clock in math |
| `simctl` | Typed CLI/config, dispatch, exit codes, trace/debug frontend, offline stdio MCP server | Users | Simulator or device internals |

## 3. Core traits and call contracts

### 3.1 Hart `Bus` contract

Source: [bus.rs](../../src/rust/hart/memory/bus.rs).

The hart sees memory and devices only through `Bus`:

| Method | Contract |
|---|---|
| `fetch_half(pc)` | Fetch one 16-bit instruction parcel. Reject device fetches and misaligned parcels with typed `BusError`. Takes `&mut self` so the L2 semantic tier can use its derived page cache; `default` keeps the scalar path. |
| `read/write(addr, width, value)` | Little-endian 1/2/4/8-byte access. Unaligned ordinary accesses are byte-wise. Reads may have device side effects. |
| `memory_attrs(addr)` | Typed memory attributes for event classification (cacheable, shareable, device, secure). |
| `time()` | Platform time source for the `time` CSR; default zero. |
| `irq_lines(hart)` | Current interrupt lines sampled at the step boundary; default none. |
| Reservation hooks | `set_reservation`, `clear_reservation`, `reservation_valid` maintain LR/SC state across harts. |
| TLB hooks | `watch_pte_page`, `tlb_epoch`, `write_pte` keep derived translation caches architecturally invisible. |
| AIA hook | `imsic_rmw` implements indirect IMSIC register read-modify-write for host and guest files. |

### 3.2 `fabric::Device` contract

Source: [fabric/lib.rs](../../src/rust/fabric/lib.rs).

| Method group | Contract |
|---|---|
| Window | `base`, `size`, `contains`, `offset_of` describe one half-open MMIO window. |
| MMIO | `read(offset, width)` and `write(offset, width, value)` return typed `FabricError` on bad width/offset. |
| Interrupt | `irq_level()` exposes level output; `set_input_level(source, level)` accepts wired inputs and returns whether the level changed. |
| Time and effects | `tick(ticks)` advances device time; `take_effect()` drains typed effects for observation/side effects. |
| DMA | `take_dma()` returns a typed `DmaRequest`; `complete_dma(request, data)` completes it or rejects a mismatched request. |

A device never calls machine internals directly. All effects, interrupts, and DMA requests
flow through typed return values or queues owned by the machine.

### 3.3 Observation contract

Source: [event.rs](../../src/rust/ir/schema/event.rs),
[observe.rs](../../src/rust/hart/execution/observe.rs).

- `ExecutionDomain` identifies the observing hart/privilege/ASID/VMID/DMA domain.
- `AccessEvent`, `CommitEvent`, and `TrapEvent` carry deterministic sequence numbers and
  typed fields; `DomainTag` separates CPU, hypervisor, DMA, accelerator (`accelerator(0)`)
  and SIMT (`accelerator(1)`) domains.
- `EventSink` accepts events without changing execution. `EventTrace` is the owned sequence
  consumed by `timing`, RVFI export, and trace tests.
- A sink implementation may drop diagnostics, but it cannot reject or alter a retired
  instruction or trap.

### 3.4 Checkpoint contract

Source: [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs),
[checkpoint CLI tests](../../src/rust/simctl/tests/checkpoint_cli.rs).

| Operation | Contract |
|---|---|
| Inspect / verify | Validate container magic, ABIs, header length, sections, checksums, identity, and profile compatibility without mutating a machine. |
| Save | Serialize only architectural/deterministic state into versioned sections for state, devices, and identity. Derived state is excluded. |
| Restore | Validate the full container and compose a replacement machine; commit only after every section validates. |
| Incompatibility | Unknown version, dialect/device ABI mismatch, wrong source identity, or wrong profile returns typed failure and leaves live state untouched. |

### 3.5 Dialect `Verify` / `Render` contract

Source: [dialect/lib.rs](../../src/rust/dialect/lib.rs).

- Each schema exposes immutable fields plus `Verify` returning typed `VerifyError` with a
  deterministic stage ordering.
- `verify_envelope` rejects a wrong `DialectId` or unsupported `Version` before schema
  checks. Diagnostics name the stage, path, and offending field.
- `Render` is a deterministic, human-readable projection. Rendering is never parsed back
  into execution or verification input.

### 3.6 Timing interface

Source: [timing/lib.rs](../../src/rust/timing/lib.rs),
[config.rs](../../src/rust/timing/schema/config.rs),
[report.rs](../../src/rust/timing/schema/report.rs).

`timing::simulate` consumes a validated `TimingConfig` and an `EventTrace` and returns a
`TimingReport`. It is a pure function over trace/config data. Configuration validation is
explicit and errors are typed. Acceleration is selected with `--accuracy
timing|events|state` and `--speed reference|semantic|relaxed|native` (plus
`--accel`/`--no-accel` leaf controls); there are no legacy tier aliases and unavailable
pairs fail closed in the CLI parser.

### 3.7 CLI and config contract

Source: [cli.rs](../../src/rust/simctl/frontend/cli.rs), [app.rs](../../src/rust/simctl/app.rs), [lib.rs](../../src/rust/simctl/lib.rs).

- The library facade exposes `app::run_args(&[String]) -> ExitCode` for embedding and keeps the
  `simir` binary as a thin wrapper; dump, trace, debugger, and frontend modules remain in the
  same crate.
- Commands are a closed enum: `run`, `timing`, `boot`, `inspect`, `ckpt`, `debug gdb`,
  `doctor`, version/help. Unknown options and conflicts fail with usage exit code 2.
- Configuration keys are typed and validated per command; CLI options override config
  values. `--print-config` prints the resolved configuration. `perf_tier` is CLI-only in
  this release.
- Library layers return typed errors; `main` maps command errors, guest failures, and
  usage errors to the exit codes printed by `simir --help` and documented in
  [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture).

## 4. Key interaction sequences

### 4.1 MMIO and DMA path

Source: [memory.rs](../../src/rust/machine/platform/memory.rs),
[route.rs](../../src/rust/fabric/device/route.rs),
[bus.rs](../../src/rust/hart/memory/bus.rs).
```mermaid
sequenceDiagram
    participant H as Hart exec
    participant B as Machine Memory Bus
    participant D as fabric Device
    participant M as Machine effect loop
    H->>B: write(addr, width, value)
    B->>B: classify RAM / device window / external route
    B->>D: write(offset, width, value)
    D-->>B: Ok or FabricError
    D-->>M: take_effect() / irq_level() / take_dma()
    M->>B: execute typed effect / DMA transfer
    B-->>H: completion or typed trap
```

### 4.2 Checkpoint split and restore

Source: [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs),
[machine.rs](../../src/rust/machine/runtime/machine.rs).
```mermaid
sequenceDiagram
    participant CLI as simctl ckpt/run
    participant M as Machine
    participant C as Checkpoint codec
    CLI->>M: save(path)
    M->>C: encode header + identity + state/device sections
    C-->>CLI: bytes written (derived TLB excluded)
    CLI->>C: verify(path)
    C-->>CLI: CheckpointInfo or typed error
    CLI->>M: restore(path)
    M->>C: decode + validate all sections
    C-->>M: validated replacement state
    M->>M: swap state only after full validation
```

### 4.3 Timing observation path

Source: [event.rs](../../src/rust/ir/schema/event.rs),
[pipeline.rs](../../src/rust/timing/model/pipeline.rs),
[report.rs](../../src/rust/timing/schema/report.rs).
```mermaid
sequenceDiagram
    participant M as Machine observed run
    participant H as Hart
    participant S as EventSink
    participant T as EventTrace
    participant P as timing model
    participant R as TimingReport
    M->>H: step
    H-->>S: Access/Commit/Trap events
    S->>T: append typed event
    M-->>T: deterministic event sequence
    T->>P: simulate(TimingConfig, trace)
    P->>R: typed report
```

### 4.4 Device IR lower and verify path

Source: [platform-ir/lib.rs](../../src/rust/platform-ir/lib.rs),
[devir/lib.rs](../../src/rust/devir/lib.rs),
[devices/model/ir.rs](../../src/rust/devices/model/ir.rs).
```mermaid
sequenceDiagram
    participant Test as schema source / test
    participant PI as platform-ir DeviceIr
    participant DV as dialect Verify
    participant DL as devir lower_device
    participant DEV as devices registry / Device
    Test->>PI: construct DeviceIr
    PI->>DV: verify_envelope + schema verify
    DV-->>PI: Ok or VerifyError
    PI->>DL: lower_device(ir, base, size)
    DL-->>DEV: LoweredDevice with numeric indices and sorted rules
    DEV->>DEV: MMIO read/write through fabric Device
```

### 4.5 External adapter boundary

Source: [extension-seams.md](extension-seams.md),
[cosim-proto/lib.rs](../../src/rust/cosim-proto/lib.rs),
[route.rs](../../src/rust/fabric/device/route.rs).

An external endpoint is reached only after a typed route decision names a backend. The
schema/codec remains host-neutral. Unknown or unclaimed windows fail closed in the default
native build. Adapter probes are env-gated, pinned, and never become default dependencies;
claims must match the probe scope (stream-only versus transaction forwarding).


### 4.6 MCP client boundary

Source: [schema.rs](../../src/rust/trace-view/schema.rs), [lib.rs](../../src/rust/simctl/lib.rs),
[mcp.rs](../../src/rust/simctl/mcp.rs),
[ADR 0074](../adr/0074-mcp-interface-contract.md).

MCP is a local stdio JSON-RPC 2.0 server (`simir mcp`, profile `user` or `developer` with
protocol-version negotiation) over the typed backend capabilities. Tools return bounded
canonical JSON plus concise text; resources carry large evidence. Tools are selected from
the closed `Capability::ALL` catalog; user is a strict subset of developer. Control actions
are additionally gated by `CapabilityProfile::allows_action` (GDB attach/detach are
developer-only) and the `SessionState` action table.

| Tool / capability | Profile | Kind | Contract summary |
|---|---|---|---|
| `simir.capabilities` | user/developer | read | Profile-filtered catalog, schema versions, bounds, allowed actions |
| `simir.session_status` | user/developer | read | State machine state, progress counters, profile, active artifacts |
| `simir.session_log` | user/developer | read | Structured log pages with level/source filters and cursor |
| `simir.session_summary` | user/developer | read | Bounded session/evidence summary with references |
| `simir.config_schema` / `simir.config_validate` | user/developer | read | Typed config schema and validation with error hints |
| `simir.session_start` | user/developer | control | Start a validated session from typed config |
| `simir.session_control` | user/developer | control | Request-ID actions gated by state and profile action table |
| `simir.trace_summary` | user/developer | read | Exact/sampled summary, counts, ranges, evidence refs |
| `simir.events_query` / `simir.event_detail` | user/developer | read | Bounded filter/seq pages and one typed record detail |
| `simir.render_view` / `simir.view_spec` | user/developer | read | Template-rendered text and structured view spec |
| `simir.artifacts_list` / `simir.artifact_read` | user/developer | read | Workspace artifact pages/range reads |
| `simir.checkpoint_verify` / `simir.checkpoint_restore` | user/developer | read/control | Verify or restore with state guard and destructive annotation |
| `simir.dialect_snapshot` | user/developer | read | Static typed IR/dialect/envelope snapshot and render |
| `simir.trace_raw_query` | developer | read | Bounded raw projection queries, allowlisted fields |
| `simir.gdb_control` | developer | control | GDB attach/detach/status control operations |

Result envelope (`simir.mcp.result/0.1`): `ok`, `data`, optional `page` (`PageInfo`),
`evidence`, `warnings`, and structured `error` (`TraceError` with stable `ErrorCode` and
hint). Domain failures are tool results with `isError`; JSON-RPC errors are reserved for
transport/parse failures. List rows use `TraceRecord::to_row_json` so the schema is carried
once per envelope. Requests use `PageSpec::bounded` (default 256, maximum 4096 rows);
cursors are opaque and revision-bound (`stale_cursor` on invalidation). Every summary
carries `EvidenceRef` links; large evidence is read through `simir://session/{id}/…`
resources or artifact ranges. `render_view` uses fixed templates over typed projections;
rendered text is presentation only. Read-only tools are annotated read-only/idempotent,
control tools carry destructive/idempotency annotations, request IDs, and serialized
state-machine checks; arbitrary host paths/execution and profile leaks fail closed with
typed errors and audit entries.

The offline stdio server is [simctl/mcp.rs](../../src/rust/simctl/mcp.rs) with tool dispatch in
[tools.rs](../../src/rust/simctl/mcp/tools.rs), offline session readers in
[session.rs](../../src/rust/simctl/mcp/session.rs) and [trace.rs](../../src/rust/simctl/mcp/trace.rs),
knowledge adapters in [knowledge.rs](../../src/rust/simctl/mcp/knowledge.rs), and a zero-dependency
JSON parser in [json.rs](../../src/rust/simctl/json.rs). `simir mcp [--profile user|developer]
[--workspace DIR]` speaks newline-delimited JSON-RPC 2.0 on stdin/stdout and serves offline session
directories discovered at the workspace root or under `.simir/sessions/<id>/`. A session
manifest uses schema `simir.session/0.1` with `id/state/profile/config/progress/artifacts`;
side files are `manifest.json`, `session.log.jsonl`, canonical `TraceRecord` lines in
`events.jsonl`, bounded files under `artifacts/`, and optional `dialect.json`. Resources
`simir://session/{id}/status|manifest|trace/summary|evidence/event/{seq}|artifacts/{name}`
mirror the bounded tools. Live single-hart ELF sessions run through an internal `mcp-worker`
child process that owns the non-Send machine: `session_start` spawns the worker, and
`session_control` supports pause/resume/step/checkpoint/restore/dump on the chunked
observation-off fast path, writing atomic manifest updates and `session.log.jsonl` entries.
`checkpoint_verify` verifies saved artifacts through `machine::verify_checkpoint`. GDB
attach/detach remains `unavailable` (use `simir debug gdb` separately). Three workflow
prompts (`diagnose_failure`, `inspect_trace`, `tune_profile`) include typed clarification
fallback when arguments are missing. Knowledge project-doc search delegates to the
structured [tools/kb/kb.py](../../tools/kb/kb.py) `query --json` backend; recipes and
external references read the committed registries; mismatched version pins return
`version_mismatch`. Tool results carry `structuredContent` (the `simir.mcp.result/0.1`
envelope) plus a concise text summary and `isError`; JSON-RPC errors cover transport/parse
failures and unknown methods. The `maintainer` role profile is a local open-source trust boundary and strict
`developer` superset (not a paid entitlement or license-key gate, per
[ADR 0076](../adr/0076-maintainer-profile-and-license-boundary.md)). `simir mcp --profile
maintainer` exposes 7 maintainer-only, repo-confined, read-only, bounded tools in
[mcp/internals.rs](../../src/rust/simctl/mcp/internals.rs): `simir.repo_search`,
`simir.repo_read`, `simir.design_context`, `simir.change_impact`, `simir.lower_inspect`,
`simir.test_map`, and `simir.oracle_inspect`. User and developer profiles receive
`not_allowed` for these capabilities; path traversal, missing evidence, stale cursors and
budget/truncation metadata follow the shared error/page contract.

Batch E direct-manipulation GUI contracts live in
[trace-view schema](../../src/rust/trace-view/schema.rs): `ViewportState`, `Bookmark`,
`BreakpointSpec`/`BreakpointStatus`, and `WorkbenchState` serialize viewport, selection,
raw-evidence visibility, pinned lanes, spatial bookmarks, and optimistic breakpoints as
client-owned state (raw evidence remains visible). Resources
`simir://session/{id}/views/{view}` expose a bounded `ViewSpec`/`SelectionSpec` with
`raw_required=true` for all 9 closed view kinds; resources/templates/list advertises the
`views/{view}` template. Direct-manipulation interaction logic is pure and testable in
[trace-view/workbench.rs](../../src/rust/trace-view/workbench.rs):
`WorkbenchController` validates viewport ranges/lane bounds, drag and box selection
(deduplicated, bounded at 4096 pinned seqs, `raw_required=true`), filter select-all,
lane pinning, bookmark add/jump/remove, optimistic breakpoint
`pending -> applied/rejected` transitions, and workspace restore invariants (rejects
hidden raw evidence). The v0.7.1 frontend consumes this controller and renders; the
commercial boundary is a pure policy contract in
[knowledge-view/gateway.rs](../../src/rust/knowledge-view/gateway.rs): local operation is
always complete/offline with no license check; hosted paid capability requires paid tier,
explicit consent, and a non-empty audit id; local trace upload is denied; optional model
selection is marked non-authoritative with required citations.


### 4.7 MCP-first interaction and knowledge surface

Source: [schema.rs](../../src/rust/trace-view/schema.rs),
[knowledge-view/lib.rs](../../src/rust/knowledge-view/lib.rs),
[tools/kb/README.md](../../tools/kb/README.md),
[ADR 0075](../adr/0075-mcp-first-ui-interaction-and-knowledge-surface.md).

MCP-first interaction is the primary agent UI and uses the same capability catalog,
profile/action gates, bounded page envelope, stable error codes/hints, evidence references,
and deterministic render templates as trace queries. Complete flows include configure,
validate, start, control, status/log/artifact review, event query/correlation, view
rendering, diagnose, tune/profile, add guest tests, and add boards. Large payloads stay in
resources/artifacts; workflow tools return summaries with raw drill-down links. MCP prompts
or elicitation, when supported by the client, use typed fallback results rather than
freeform hidden state.

Knowledge and recipes split into three layers: project-authoritative docs, external
version-pinned references (RISC-V, MLIR, performance, OS/toolchains, IREE, QEMU, GEM5), and
executable recipes with prerequisites, tool calls, validation commands, and evidence
checks. Knowledge capabilities are part of the closed catalog:

| Tool / capability | Profile | Kind | Contract summary |
|---|---|---|---|
| `simir.knowledge_search` | user/developer | read | Bounded search with scope/audience/version pin and citations |
| `simir.knowledge_get` | user/developer | read | Stable doc/section retrieval with provenance/license |
| `simir.recipes_list` / `simir.recipe_get` | user/developer | read | Recipe summaries and executable step contracts |
| `simir.explain_error` | user/developer | read | Error/symptom lookup with evidence and next validation tool |

`knowledge-view` owns `AudienceLevel` (`novice`/`customizer`/`developer`),
`KnowledgeScope` (project/external/recipes), `CitationSource`, `KnowledgeCitation`
(locator/anchor/version/source/license), `KnowledgeQuerySpec` (shared bounded page and
optional version pin), and `RecipeSummary` (prerequisites/validation/path). Provenance and
version are mandatory in results; missing evidence returns `no_evidence`, incompatible
version pins return `version_mismatch`. Audience controls explanation depth, capability
profile controls permission, and entitlement controls optional hosted tiers; they are
independent axes. Document metadata is derived into a sidecar index (audience,
prerequisites, tags, validation commands, version/source/license, anchors) without adding
front matter to maintained Markdown. Recipes are validated through backend tools and
evidence checks, never by parsing prose. An optional small model may route or summarize over
citations but is non-authoritative; a hosted paid gateway reuses the same MCP contract with
entitlement/privacy/audit controls while local core stays complete offline.

## 4.8 v0.7.1 audio/video backend contract

Implemented by [tools/viz/viz_stream.py](../../tools/viz/viz_stream.py) and
[tools/sonify/sonify.py](../../tools/sonify/sonify.py) per ADR 0078 / TOOL-11 (v0.7.1
backend-only release; frontend HCI/rendering is v0.7.2 TOOL-07):

- `simir.transport.state/0.2`: one transport maps `seq -> tick -> ms -> frame` (diagnostic
  `tick=seq`; artistic quantized 1/16 grid) and validates actions
  `play/pause/seek_seq/seek_ms/seek_frame/set_loop/clear_loop/set_speed/mute/unmute/set_solo/set_viewport`.
- `simir.viz.scene/0.1`: deterministic rows/spans/edges/legend for lanes, SIMD, memory/device,
  traps, function phrases, dialect lowering and optional graph nodes; `source_seq` provenance,
  explicit `sampled`/`dropped`/`limits`, `accessibility` metadata and `degraded` metadata for
  unavailable per-cycle pipeline/runtime routing/Transformer details.
- `simir.viz.frame/0.1`: frame 0 keyframe plus deterministic add/remove deltas bounded by
  `--max-frames`; `simir.viz.manifest/0.1` records sources, counts, scene SHA-256 and audio
  path; `simir.viz.error/0.1` gives structured `code/message/hint` CLI errors.
- Audio alignment: `--with-audio` invokes `sonify --stream` and shares the same `tick/ms`
  mapping and stable track/channel hashes; offline export hooks cover deterministic
  `viewer.html` and `timeline.svg` (ffmpeg/WebCodecs encode and browser scheduler remain
  v0.7.2 frontend scope).

## 5. Extension recipes

| Extension | Required touch points | Evidence gate |
|---|---|---|
| New ISA instruction or profile addition | Typed operation in [isa/syntax](../../src/rust/isa/syntax/mod.rs), profile bit in [profile.rs](../../src/rust/isa/metadata/profile.rs), execution in [exec.rs](../../src/rust/hart/execution/exec.rs), event fields if observable | Unit encoding/negative tests, guest differential, profile matrix, release docs |
| New device | `Device` implementation in [devices](../../src/rust/devices/lib.rs), optional `DeviceIr` schema, registry entry, board `DeviceSpec`, IRQ wiring | Device unit/edge tests, board integration, golden comparison or documented limitation |
| New board | `BoardSpec` preset in [board.rs](../../src/rust/machine/platform/board.rs), DTB/window/device data, default profile | CLI tests, DTB/FDT validation, boot/guest smoke, golden map where available |
| New observer or trace field | Typed event in [event.rs](../../src/rust/ir/schema/event.rs), emitter in [observe.rs](../../src/rust/hart/execution/observe.rs), sink consumer | Event golden tests, trace digest equality, observer read-only tests |
| New dialect or schema | `DialectId`/`Version`, model module with `Verify`/`Render`, codec if needed, optional lowering | Envelope/rejection tests, deterministic render tests, lowering equivalence |
| New timing parameter or report row | Schema in [timing/schema/config.rs](../../src/rust/timing/schema/config.rs), model in [pipeline.rs](../../src/rust/timing/model/pipeline.rs), report in [report.rs](../../src/rust/timing/schema/report.rs) | Determinism tests, config validation, baseline rows in docs/performance |
| New CLI command or option | Parser and typed args in [cli.rs](../../src/rust/simctl/frontend/cli.rs), dispatch in [app.rs](../../src/rust/simctl/app.rs) | CLI unit tests, docs update, exit-code tests |
| New co-sim adapter | Host-neutral schema/codec in [cosim-proto](../../src/rust/cosim-proto/lib.rs), host adapter leaf, typed route | Loopback tests, pinned endpoint probe or clean skip, evidence scope recorded |
| New MCP capability or tool | Catalog/profile/action gate in [schema.rs](../../src/rust/trace-view/schema.rs), typed backend function, tool/resource wiring with annotations, render template and view spec | Contract JSON golden, user profile isolation, state guards, page/cursor/budget/error tests, render-never-parsed test |
| New knowledge/recipe capability | Contract in [knowledge-view/lib.rs](../../src/rust/knowledge-view/lib.rs), catalog/profile entry in [schema.rs](../../src/rust/trace-view/schema.rs), KB/recipe metadata and eval questions, render/citation validation | Citation/version/refusal golden tests, recipe validation evidence, KB eval gate |

## 6. Compatibility rules

- Frozen ISA profiles, oracle strings, checkpoint ABIs, local evidence, and CLI option
  meanings do not change silently. New capabilities append profiles or versions and add
  their own gates.
- Public workspace trait changes require updating [data-structures.md](data-structures.md),
  this page, the matching architecture doc, and KB evaluation questions in the same change.
- Optional acceleration or external tools remain outside the default build and test path;
  missing tools fail closed for explicit requests or skip cleanly for optional probes.
- Planning for new capabilities happens only in [TODO.md](../../TODO.md); released contracts
  are recorded in release docs and rationale in ADRs.
