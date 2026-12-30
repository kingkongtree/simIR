# 0065 — Trace/feedback backend, flow, and interface consolidation (v0.1 refinement)

Date: 2026-12-30. Status: accepted as the interface-freeze consolidation for the
trace/feedback track. Documentation only: no code, ABI, profile, pin, or gate change.
Refines the contract of [ADR 0064](0064-accel01-decoupled-trace-api-and-device-contract.md)
against the existing repository surfaces and pins the decisions of
[ADR 0062](0062-isa12-c950-mme-ame-feasibility.md) and
[ADR 0063](0063-tool04-iree-ame-ecosystem-and-fork.md) so TOOL-03/TOOL-05/COV-14/PERF-16
can proceed without another contract round.

## Context

Checking the ADR 0064 contract against existing code, tooling, and pins surfaced six
interface conflicts that would otherwise be resolved ad hoc during implementation:

1. **Digest convention conflict.** ADR 0064 named FNV-1a-64 for every digest. Existing
   file/document provenance in `tools/calib/opgraph.py`, calibration/DSE/GEM5 harnesses,
   and checkpoint/image identity uses SHA-256; FNV-1a-64 exists only as the accelerator
   and SIMT golden workload buffer checksum (`accel::fnv1a64`) and the DTB layout digest.
2. **Canonical JSON detail.** Existing `opgraph.py::canonical_json` is compact
   `sort_keys=True` with `(",", ":")` separators. The contract must use one canonical form so
   manifests, trace lines, and OSS tooling agree byte-for-byte.
3. **Device command vocabulary mismatch.** ADR 0064 listed `matrix.elementwise`,
   `matrix.reduce`, and `barrier`, but the existing accelerator ABI (v1) has eight command
   kinds: DMA in/out, `vec.mac`, `fence`, matrix load/store/mma/transpose. Claiming
   unsupported commands would invent device ABI or force an ABI change.
4. **Envelope/version policy mismatch.** ADR 0064 contract ids are slash form
   (`simir.trace.manifest/0.1`) and allow current plus previous minor; the internal
   `dialect` framework uses `DialectId` + `Version` with a rigid 1.0 check. The external
   contract must stay independent of the internal helper without weakening internal dialects.
5. **Event extension debt.** `ir::event::Event` is a closed enum; accelerator observation
   events already reuse the envelope through `DomainTag::accelerator(id)` with fake
   `Fence` commit records whose raw bits encode `0xacc0_0000 | kind << 8 | id` and
   access events for TCM/shared DMA. Adding accelerator variants to that enum would break
   exhaustive CPU consumers (trace/RVFI/dump/timing) and blur the CPU observation schema.
6. **Duplicate IREE schema risk.** `opgraph.py` already projects `iree-dispatch-export-v1`
   into `simir-timing-opgraph-export-v1` for the `timing-opgraph` 1.0 dialect. The new
   bundle must not introduce a rival feature schema or break that existing calibration/DSE
   path.

Community movement constrains the same interface: AME (Ztt) is a pre-1.0 draft (v0.6,
encoding churn expected), upstream IREE has no AME/MME backend, the
`iree-ame` fork is a separate project, NEMU AME is Mulan PSL v2 reference-only, and
`nexus-am-ame` has no declared license. Any ISA draft version or fork status stored as a
wire enum would force schema major bumps; it belongs in manifest data and capabilities.

Priorities applied in the decisions below: feasibility, then trace/feedback data path and
flow, then interface/API decoupling and compatibility, then execution, debugging, demo
workloads, and only then ADR/issue mapping detail.

## Decision — backend model

- **Backends are manifest candidates, not a closed wire enum.** A candidate name is
  `{family}.{variant}` declared with capability `trace.mma.<backend>` (or a device
  capability). Known v0.1 candidates are `ame.ztt.v06`, `c950-mme.v06` (CPU-facing pilot
  profiles owned by ISA-13) and `virt-accel.matrix` (device path owned by ACCEL-02).
  Future AME drafts (`v0.7`, `1.0`, ...) add candidate/capability strings without a bundle
  schema change; unknown optional candidates are skipped and quarantined, unknown required
  capabilities fail closed before state mutation.
- **The PERF-16 host kernel leaf is not a separate wire backend.** It is the opt-in host
  scalar/x86 execution implementation behind the `ame.ztt.v06`/`c950-mme.v06` subset; it
  consumes ISA-13 vectors and device-contract adapters where shared, and appears nowhere as
  a manifest route.
- **Backend split stays strict.** `virt-accel.matrix` never claims CPU ISA or hart state;
  `ame.ztt.v06`/`c950-mme.v06` never claim device MMIO or device checkpoint state. Both
  consume the same manifest/trace/feedback contract. `rvv` remains a stock-baseline route
  label for stock-IREE outputs, never an AME execution backend.
- **IREE stays replaceable and offline.** Stock-IREE baseline (`ff95df24`) is the
  producer baseline; the AME-specific fork (`iree-ame`, TOOL-05) emits the same neutral
  bundle from a separate repository/CI. No IREE/MLIR runtime, header, FlatBuffer, or
  dynamic plugin enters simIR, and no simIR crate enters the fork.

## Decision — flow model

- **One file-only flow:** producer exporter → `<bundle>/manifest.json`, `trace.jsonl`,
  optional `payloads/` → simIR offline validator/replay → optional `feedback.json` →
  consumer (CPU pilot profile, device boundary, or offline DSE/calibration feature flow).
  The adapter never calls IREE and never host-infers.
- **Two replay modes stay separated.** State-accuracy replay validates schema, capabilities,
  digests, `seq`, and maps events to the device/CPU boundary, reporting event counts and
  digests with timing explicitly `unavailable`. Timing-accurate fields exist only in a
  timing run and carry `{source: "simir-timing", model, units}`. Feedback is diagnostic,
  never cycle truth or a gate.
- **Legacy opgraph path is preserved and bridged, not replaced.** `opgraph.py` keeps
  accepting `iree-dispatch-export-v1` with clean SKIP when absent. The bundle-to-feature
  path is an additive `opgraph.py` projection from `manifest.lowerings` into the existing
  `OpGraphIr` (`timing-opgraph` 1.0) schema with SHA-256 provenance; no second IREE feature
  schema and no change to `simir-timing-opgraph-export-v1` fields.

## Decision — interface model

- **Wire ids stay as declared:** `simir.trace.manifest/0.1`, `simir.trace.events/0.1`,
  `simir.feedback/0.1`, `simir.device/0.1` (slash ids). They are external contract ids,
  not `dialect::DialectId` values. When a Rust typed mirror is eventually needed, it maps
  the parsed `major.minor` into `Version` and uses the dialect conventions, but does not
  call `dialect::verify_envelope`, whose 1.0-only rule remains unchanged for internal
  dialects.
- **Version policy is contract-level:** same major is required; consumers accept the
  current minor and immediately previous minor for one review window; minor increments are
  additive optional fields/capabilities only; removing or redefining a field, capability,
  or digest meaning is a major change with a new adapter/contract id. This refines ADR
  0064 without changing internal dialect version rules.
- **Canonical form:** UTF-8, LF line endings, JSON object keys sorted lexicographically,
  compact separators `","` `":"` (no insignificant whitespace), plain decimal integers
  with no leading zeros or plus signs, arrays in semantic order (`dispatch_id`, op index,
  fusion group, event `seq`). `trace.jsonl` is one compact canonical object per line with
  a trailing LF. No floats, host timestamps, host paths outside the producer record, host
  pointers, random sources, or nondeterministic iteration enter the contract.
- **Digest algebra (supersedes the single-algorithm rule of ADR 0064):** every digest is an
  algorithm-tagged lowercase string; verification fails closed on tag/format mismatch.
  - `sha256:<64 hex>` for artifact/file/document integrity and provenance:
    `manifest_digest`, `trace_digest`, `payloads[].digest`, `report_digest` (canonical
    bytes of the report with `report_digest` omitted), and producer/source provenance.
    Aligns with `opgraph.py`, calibration/DSE/GEM5 provenance, and checkpoint/image
    identity.
  - `fnv1a64:<16 hex>` for in-memory buffer/result checksums: `result_digest` on
    `mma.*` and `device.*` records and workload expected checksums. Aligns with
    `accel::fnv1a64`, SIMT, and golden guest checksums; no cryptographic claim.
- **Fail-closed and quarantine rules are unchanged from ADR 0064:** contiguous zero-based
  `seq`, unknown required reference/capability/digest/`seq` gap/major mismatch reject before
  mutation with stable reason codes; unknown optional capability records are skipped,
  counted in `quarantine`, and never reinterpreted; unknown optional fields in known objects
  are ignored and reported. Fixtures cover valid, missing-required, unknown-optional,
  digest-mismatch, `seq`-gap, and major-mismatch cases.

## Decision — device contract reconciliation

- **v0.1 device command kind set is exactly the existing ACCEL ABI v1 tags** (names are the
  wire vocabulary; numeric tags remain authoritative in mailbox/checkpoint encoding):

  | Wire name | Existing tag |
  |---|---:|
  | `dma.in` | `KIND_DMA_IN` (1) |
  | `dma.out` | `KIND_DMA_OUT` (2) |
  | `vec.mac` | `KIND_VEC_MAC` (3) |
  | `fence` | `KIND_FENCE` (4) |
  | `matrix.load` | `KIND_MAT_LOAD` (5) |
  | `matrix.store` | `KIND_MAT_STORE` (6) |
  | `matrix.mma` | `KIND_MAT_MUL` (7) |
  | `matrix.transpose` | `KIND_MAT_TRANSPOSE` (8) |

  `matrix.elementwise`, `matrix.reduce`, and `barrier` are removed from the v0.1 claimed
  set; they can return only as capability-gated additive minor items after an accelerator
  issue defines them. This corrects the ADR 0064 command list without changing ABI.
- **Event mapping stays on the existing envelope.** `device.command`/`device.event` trace
  records carry typed fields and accelerator-local sequence; when mapped to existing
  observation events they use `DomainTag::accelerator(id)` and the existing tag encoding.
  `ir::event::Event` stays a closed Access/Commit/Trap enum in v0.1; no new variant is
  added, and CPU timing/RVFI/trace paths continue to ignore accelerator domains.
- **ABI and checkpoint identity stay unchanged in TOOL-03.** `ACCEL_ABI_VERSION = 1`,
  `ACCEL_STATE_VERSION = 2`, matrix ABI, and `STATE_ABI = 2` are not modified by tooling.
  The `simir.device/0.1` identity fields (contract version, ABI, capability set, geometry)
  become checkpoint payload data only when ACCEL-02 bumps the device state version
  additively with fail-closed mismatch validation and preserved v2 read.

## Decision — implementation shape, testability, and debt control

- **v0.1 schema, validator, fixtures, and replay/feedback adapter live in stdlib-only
  offline tooling under `tools/trace/`**, matching `tools/calib` and `tools/dse`: no new
  Cargo crate, no new dependency, no `unsafe`, no host I/O beyond explicit file arguments,
  and no runtime or profile/board/DTB change. A Rust typed mirror is added only if
  ACCEL-02 needs in-process binding, reusing the dialect conventions without changing the
  wire contract.
- **Reference and test oracles:** in-repo small fixtures for the six contract cases are
  hermetic and always run; stock IREE (`ff95df24`), QEMU 11.2.0, and NEMU are optional
  env-gated external producers with clean SKIP, matching existing tool patterns, and never
  alter frozen pins or gates. NEMU semantics are re-implemented independently (Mulan PSL v2
  code is not copied); `nexus-am-ame` is not used until its license is declared. Repeated
  runs must yield identical manifest/trace/report digests.
- **Debt held deliberately:** no extension of `OpGraphIr` to carry trace events, no
  second IREE export schema, no new accelerator/ISA event variant, no VME/RVV-patched AME
  direction, no code vendoring, and no new release tracking surface. Existing golden
  checksums (FNV) and provenance (SHA-256) remain valid unchanged.

## Follow-up mapping

- `TOOL-03` implements `tools/trace/` schema/canonicalization/digests/fixtures, the
  stock-IREE exporter baseline, the additive `opgraph.py` bundle projection, and the
  offline replay/feedback adapter with capability negotiation and the device command table
  above.
- `TOOL-05` emits the same bundle from the separate `iree-ame` fork; its repository,
  pins, license notices, and sync policy are recorded there.
- `ISA-13` owns the `ame.ztt.v06`/`c950-mme.v06` pilot profile and delta table.
- `PERF-16` implements the host scalar/x86 kernel leaf behind those candidates.
- `COV-14` consumes bundles and feedback for dev/debug/demo workloads.
- `ACCEL-02` implements the device contract prototype and may bump device state identity
  additively.

## Alternatives rejected

- **FNV-1a-64 for every digest:** weakens artifact provenance and creates a rival
  convention against existing SHA-256 tooling/checkpoints; rejected.
- **SHA-256 for device buffer results too:** would change existing accelerator/SIMT golden
  checksums and guest expectations; rejected.
- **A new Rust schema crate now:** duplicates offline tooling/tests/docs with no current
  in-process consumer; rejected for v0.1.
- **Adding accelerator variants to `ir::event::Event`:** breaks exhaustive observers and
  RVFI/timing isolation; rejected as unnecessary debt.
- **Claiming `matrix.elementwise`/`reduce`/`barrier` in v0.1:** invents unsupported device
  ABI or forces an ABI change before ACCEL-02; rejected.
- **Replacing `opgraph.py` with the bundle:** breaks the existing calibration/DSE flow and
  its pinned provenance; rejected in favor of additive projection.
- **Encoding AME draft version or IREE fork status in the wire schema:** churns with the
  community; rejected in favor of manifest data, candidate names, and capabilities.

## Consequences

- The v0.1 interface is frozen at the level needed to start implementation: exact digest
  tags and scopes, canonical bytes, capability/version policy, device command mapping,
  event-envelope boundary, backend taxonomy, and tooling location.
- Existing ABIs, checkpoints, golden checksums, profile/board/DTB pins, calibration/DSE
  flows, and the internal `dialect` framework remain unchanged; no new dependency, crate,
  or `unsafe` is introduced.
- Community evolution in AME drafts or IREE fork status changes only manifest data and
  capability strings, not the bundle schema.
