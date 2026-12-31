# 0074 — MCP interface contract and MCP-first development

Date: 2026-12-31. Status: accepted as the MCP tool/resource/result/profile/action contract and
the MCP-first backend development workflow. No execution, event enum, checkpoint, profile,
or timing contract changes.

## Context

Agent + MCP is the primary user interface; the user capability profile is a strict subset of
the developer profile. MCP clients are sensitive to context budget, schema ambiguity, and
error recovery, while the backend must also serve the direct-manipulation GUI and headless
CLI. Designing tools ad hoc would produce noisy payloads, duplicated formatting rules, and
profile leaks. The typed `trace-view` leaf already owns capability IDs, profiles, action
state guards, evidence references, bounded page contracts, stable error codes, view specs,
and canonical JSON.

## Decision

1. **MCP is a first-class transport over typed backend capabilities, not a wrapper over CLI
   text.** The default server is local stdio JSON-RPC 2.0 (`simir mcp`, selecting `user` or
   `developer` profile with protocol-version negotiation); no network listener is enabled
   by default. Tools call typed backend functions directly and return canonical structured
   results plus a concise text summary. CLI/GUI/MCP share one capability registry and one
   contract; shell-argument emulation and CLI output scraping are rejected.
2. **Closed capability catalog and profile gating.** `Capability::ALL` is the closed tool
   catalog; every capability has a unique `simir.*` name, a developer allow path, and a
   user allow path where user is a strict subset. `session_control` actions are additionally
   gated by `CapabilityProfile::allows_action`: GDB attach/detach are developer-only while
   pause, resume, step, checkpoint, dump start/stop, restore, and verify are available to
   users. `simir.capabilities` returns the profile-filtered catalog, schema versions,
   bounds, and allowed actions; denied calls return `not_allowed` with a corrective hint.
3. **Bounded, model-friendly result envelope.** Tool results use
   `simir.mcp.result/0.1`: `ok`, `data`, optional `page`, `evidence`, `warnings`, and
   structured `error`. Page metadata uses `PageInfo` (`returned`, `next_cursor`,
   `truncated`, `sampled`, `total`); requests use `PageSpec::bounded` with default 256 and
   hard maximum 4096 inline rows. Cursors are opaque, bound to the query and session
   revision, and return `stale_cursor` when invalidated. Domain errors are tool results with
   `isError: true` and `TraceError` (`ErrorCode` plus hint), not JSON-RPC protocol errors;
   JSON-RPC errors are reserved for transport/parse failures. Canonical JSON is compact and
   deterministic; list rows use `TraceRecord::to_row_json` so the schema appears once per
   envelope instead of once per row.
4. **Summary-first with evidence references; resources for large payloads.** Query tools
   return bounded summaries or slices plus `EvidenceRef` links and cursors; raw event
   slices, logs, artifacts, and checkpoints are addressable through `simir://session/{id}/…`
   resources and `artifact_read` with range/limit. No tool streams an unbounded raw trace,
   full dump, or complete log into model context. `sampled` and `truncated` are explicit;
   approximate values never masquerade as exact.
5. **Server-side rendering with shared view specs.** `render_view` accepts a `ViewSpec`
   and `SelectionSpec` and returns bounded Markdown/plain text from fixed templates over
   typed projections; rendered text is presentation only and never parsed back. Agents pass
   view specs rather than assembling raw field strings; GUI deep links consume the same
   view specs. `SelectionSpec` defaults `raw_required = true`, so summaries keep drill-down
   paths to raw evidence.
6. **Controlled actions with annotations and idempotency.** Read-only tools are marked
   read-only/idempotent; control tools carry destructive/idempotency annotations, require a
   request ID, validate the `SessionState` action table, and return the resulting state or
   a typed error. Control calls are serialized by the session state machine; invalid
   transitions return `invalid_state` with the allowed actions and reason. Breakpoint/GDB
   mutations stay in the developer profile.
7. **Local safety and auditability.** MCP runs locally by default; path access is confined
   to the selected session workspace/artifacts; arbitrary host execution, arbitrary file
   paths, and unbounded queries are rejected. Every control call and profile denial is
   recorded in the structured session log with request ID, profile, action, and outcome.
8. **MCP-first development workflow.** For each new capability: add/reuse a `Capability`
   catalog entry and profile/action gate in `trace-view`; implement a typed headless
   backend function with bounded result/page/error behavior; add tool/resource wiring with
   annotations and summary-first payload; add a deterministic render template and view
   spec; add golden contract tests for JSON, profile isolation, state guards, padding,
   stale cursors, and budget behavior. CLI and GUI reuse the same backend and specs; tests
   assert user cannot call developer-only capabilities/actions and that renderer output is
   never parsed back.

## Alternatives rejected

- Wrapping `simir` CLI output strings as MCP tools: brittle, not token-efficient, and
  impossible to bound or type reliably.
- One tool per panel/button or raw SQL/raw dump tools: increases schema and tool-selection
  noise and risks context flooding; bounded summary tools plus resources are used instead.
- Repeated schema fields on every row or pretty-printed JSON: wastes tokens; envelope-level
  schema plus compact row projections is used.
- Returning summaries without raw evidence references: prevents verification and violates
  the continuous raw-evidence rule.
- Exposing GDB/raw queries to the user profile: breaks the strict subset boundary; denied
  with a typed error instead.

## Consequences

- The MCP surface is small, versioned, profile-gated, and testable before any server code
  exists; `trace-view` remains the single contract source.
- Token efficiency comes from summary-first responses, bounded pages, compact row
  projections, error hints, and resource references rather than hidden truncation.
- GUI/CLI/MCP stay consistent because they share capability IDs, action guards, selection
  and view specs, deterministic rendering, and evidence references.
- Future MCP transport/runtime packages remain outside the core dependency policy; the
  `trace-view` contract and `simctl` library facade are the stable bases.
