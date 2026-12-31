# ADR 0076 — Maintainer profile boundary and open-source license compatibility

- Status: accepted
- Date: 2026-12-31

## Context

ADR 0073 and ADR 0074 define `user` and `developer` capability profiles for the local MCP
surface. A third role was proposed for simIR's own developers/agents (`maintainer`) to expose
repository source and comments, design context, change impact, static lowering inspection,
test maps, and oracle/fixture provenance. The open question is whether this profile is a
paid/protected commercial boundary and whether gating it conflicts with the repository's
Apache-2.0 license, DCO, or TRADEMARK policy.

## Decision

- `maintainer` is a **local trust/role profile**, a strict superset of `developer`. It is
  not a paid entitlement, license-key gate, or DRM boundary.
- Maintainer-profile implementation, contracts, tests, and documentation live in this
  repository under Apache-2.0 with the same SPDX headers, DCO sign-off, and docs gates as
  all other code. No existing local functionality is restricted by license checks.
- Commercial capability remains an orthogonal hosted-service layer per ADR 0075: paid
  curated/updated knowledge packs, private SoC references, managed hosted MCP endpoints,
  CI/evaluation services, and support/SLA. Private content or proprietary data are not
  committed to this Apache-2.0 tree; they stay in separate licensed packages/services and
  keep their own terms, notices, and license metadata.
- The profile gate exists to avoid accidental or automated over-exposure when a user or
  third-party agent runs `simir mcp` (default profile remains `user`; `maintainer` is
  selected explicitly and stays stdio/local with no network listener). It is an audit and
  least-privilege boundary for agents, not a technical defense against a local user who
  already has the repository checkout and can read its files.
- Security-sensitive assets (oracle binaries, external model outputs, private fixtures)
  are referenced by pinned metadata and evidence paths where the license permits; third-party
  oracle content is not vendored or relicensed into the Apache-2.0 tree.
- Trademark and branding remain governed by [TRADEMARK.md](../../TRADEMARK.md); license
  obligations and attribution remain governed by [LICENSE](../../LICENSE) and
  [NOTICE](../../NOTICE). No CLA is added; contributions remain DCO-signed.

## Why this does not conflict with Apache-2.0

Apache-2.0 grants broad rights to use, modify, and distribute the covered source and does
not impose field-of-use restrictions. Placing a license-key or paid gate on local maintainer
commands implemented and shipped in this Apache-2.0 repository would create a license and
expectation conflict: a recipient could still copy/redistribute the code under Apache-2.0,
while local builds would be artificially blocked or need a closed driver. Keeping the
maintainer profile open-source and free of license checks avoids that conflict while the
commercial boundary operates only on separately delivered hosted/private value.

## Alternatives considered

- **Paid maintainer profile in the open-source binary**: rejected; conflicts with Apache-2.0
  redistribution expectations and adds a closed license-check path to a zero-dependency
  local tool.
- **Separate proprietary maintainer edition**: rejected; code inspection tools mostly read
  content already present in the public checkout, and a fork would duplicate the MCP
  contract, tests, and documentation gates.
- **No separate profile (fold into `developer`)**: rejected; third-party `developer`
  exposure should stay minimal (`trace_raw_query` and `gdb_control`), while internal tools
  touch wider repository/oracle metadata and deserve an explicit audited role.
- **Treat profile as local DRM/obfuscation**: rejected; it cannot protect files the local
  user can already read and would complicate support, tests, and SBOM/deny checks.

## Consequences

- TOOL-09 tracks the maintainer profile and internal tools as open-source work; its
  acceptance does not depend on billing, entitlement keys, or hosted services.
- Hosted/paid offerings reuse the same MCP contracts and schemas, but add authentication,
  entitlement, privacy, and audit in the hosted gateway per ADR 0075.
- User/developer capabilities, default profile, local offline completeness, and existing
  execution/checkpoint/profile/timing semantics remain unchanged.
