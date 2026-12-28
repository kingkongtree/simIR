# Issue-driven tracking transition (2026-12-29)

Scope: the repository moves from phase-lane tracking to issue-driven tracking. The v0.5
release closes main development; after v0.5 there are no release-wide tracking lanes, and
remaining work proceeds only as individual issues in the issue register.

## What changed

- `TODO.md` lists only individual issues with the required columns (category, goal,
  dependency order, parallel flag, P/R/E score, status, tracker), split into Open and
  Deferred tables sorted by score; phase tables, phase fields, and phase priority ladders
  are removed.
- `docs/ISSUES.md` drops the stage column and phase tags; every detail section uses
  `Category: <domain> | Status: ...`; the status model remains Covered / Open /
  Deferred-Rejected.
- Phase labels are removed from maintained documentation, source test identifiers, KB eval
  question wording, and workload comments. Append-only `docs/adr/` and `docs/audits/`
  history keeps its original text and filenames as historical records.
- `scripts/check-docs.sh` bans phase labels in maintained documents (audit history is
  exempt) and parses the ISSUES index status without a stage column; the self-test covers
  the phase-label rejection and the audit-history exemption.
- Open issues added or promoted: `DV-02` (Sail/Spike differential and RVVTS vector
  compliance, promoted from Deferred) and `DV-06` (QEMU 11.2.0 oracle re-pin and parity
  re-baseline, new). ADR 0056 keeps the frozen 11.1.3 oracle until `DV-06` closes; its
  replacement decision will be recorded as ADR 0057.
- Renamed test surface: `src/rust/simctl/tests/r2_gates.rs` is now
  `src/rust/simctl/tests/counter_batch_gates.rs`; the initrd workload gate test is
  `workloads_initrd_boot_and_match_qemu`; the cache-seed string is
  `workloads-initrd-gate-v1`. Pinned steps, traps, checksums, and assets are unchanged.

## Tracking contract after v0.5

- One register (`docs/ISSUES.md`) plus one issue-level plan (`TODO.md`) remain the only
  work-tracking surfaces; no phase lanes or phased release tracking are added.
- A new work item enters as an individual issue with acceptance criterion, domain
  identifier, dependency, and score; closing it records evidence in the covered
  capabilities table and closure documents.
- Main development ends with the v0.5 release; subsequent changes stay issue-driven and
  piecemeal, with no new release-wide development phases.
