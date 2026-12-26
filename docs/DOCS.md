---
kind: doc
audience: maintainer
updated: 2026-12-26
---
# Documentation standards

This repository is documented as a released product. Documents describe current behaviour,
contracts, implementation, evidence, and decided history. Development-stage status,
phase names, issue numbers, and work-in-progress notes do not belong in release
documentation. Future capability planning and cross-release tracking live only in
[TODO.md](../TODO.md).

## Information architecture

Each fact has one home:

| Document | Owns |
|---|---|
| [README.md](../README.md) | Product overview and quick start |
| [ISA.md](ISA.md) | Architectural contract, extension dependencies, runtime profile compositions, official specification stages, and ratified-manual completeness matrix |
| [CLI.md](CLI.md) | Command surface, options, boards, config, scripts, environment variables |
| [FEATURES.md](FEATURES.md) | Feature/subfeature hierarchy, code homes, ISA contract links |
| [VERIFICATION.md](VERIFICATION.md) | Evidence rules, test inventory, oracle/profile matrix, coverage, known limitations, exclusions |
| [performance/](performance/README.md) | Performance baseline: cost KPIs, boot gates, host profiles, timing rows, two-axis accuracy×speed contract, workload matrix (`performance/workloads.md`), and baseline-capture schema (`performance/baseline.md`) |
| [architecture/](architecture/README.md) | Design rationale, invariants, and code walkthroughs |
| [dev/](dev/README.md) | Third-party developer guide: code organization, control/data flow, data structures, interfaces, IR and dialects, with diagrams |
| [adr/](adr/README.md) | Append-only historical decisions |
| [notes/](notes/x-rvv-profile-plan.md) | Design appendices referenced by ADRs |
| [TODO.md](../TODO.md) | Single planning and tracking document for capabilities outside the current release |
| [REFERENCES.md](REFERENCES.md) | External references and pinned upstream identifiers |
| [GLOSSARY.md](GLOSSARY.md) | Terms used across documents |

Do not repeat an ISA contract in FEATURES.md, CLI.md, or VERIFICATION.md. Link to
[ISA.md](ISA.md). Do not repeat CLI syntax in ISA.md, FEATURES.md, or VERIFICATION.md.
Link to [CLI.md](CLI.md). Implementation detail belongs in FEATURES.md and architecture
documents. Evidence and limitations belong in VERIFICATION.md.

## Writing rules

1. State current behaviour only. Do not describe development stages, phase codes, old
   cycle names, owner decisions, open issues, pending work, or upcoming plans in release,
   architecture, developer, or reference docs. Decisions are recorded in
   [adr/](adr/README.md). Release exclusions are summarized in
   [VERIFICATION.md §7](VERIFICATION.md#7-known-limitations-and-exclusions). Future
   capability planning, priority, risk/benefit, impact, and phased plans live only in
   [TODO.md](../TODO.md), which is exempt from this current-state rule.
2. Use formal names with clear ownership. ISA extensions use their canonical
   architectural names. Runtime profiles are named compositions defined in [ISA.md](ISA.md).
   Implementation features use hierarchical dotted IDs: `domain.feature` and
   `domain.feature.subfeature`.
3. Prefer readable structure. Use one idea per sentence or bullet. Do not join many clauses
   with semicolons. Use tables for matrices and short comparisons, and nested lists for
   hierarchies.
4. Keep limitations honest. A missing capability is described as a limitation or exclusion
   in [VERIFICATION.md §7](VERIFICATION.md#7-known-limitations-and-exclusions). Never imply
   support without evidence in this repository.
5. Put the update date only in front matter. Do not put dates, commit hashes, or history
   narration in body text. History lives in git and ADRs.
6. Link every referenced file, module, and document. Use relative Markdown links. Code
   links point at repository paths from the document's location. Section references use
   `Document.md §N` or anchors. No bare repository paths in prose.
7. Keep code fences minimal. Architecture and developer documents must name a `Source:`
   link before every fenced block. Use `text` or `rust` for data/excerpt blocks and
   `mermaid` for architecture, flow, and sequence diagrams. Rendered text and diagrams
   are documentation only and are never parsed back into code.
8. Front matter is required on every maintained document:

   ```yaml
   ---
   kind: doc|isa|feature|architecture|adr|note
   audience: user maintainer
   updated: YYYY-MM-DD
   ---
   ```

9. ADRs are append-only. Never rewrite an old ADR to describe current behaviour. Create a
   new ADR and mark the old decision superseded when needed.
10. Maintained documents must not contain legacy phase codes, flat phase-style feature
    IDs, issue numbers, or development track references. Runtime profile names such as
    `base`, `sstc`, `svadu`, `aia`, `hypervisor`, `hypervisor-aia`, and `rvv` are API identifiers and are allowed.

## Size budgets

| File | Maximum lines |
|---|---|
| `README.md` | 110 |
| `docs/README.md` | 100 |
| `docs/DOCS.md` | 180 |
| `docs/REFERENCES.md` | 260 |
| `docs/GLOSSARY.md` | 130 |
| `docs/ISA.md` | 300 |
| `docs/CLI.md` | 280 |
| `docs/FEATURES.md` | 420 |
| `docs/VERIFICATION.md` | 360 |
| `docs/performance/*.md` | 200 each |
| `docs/architecture/*.md` | 520 each |
| `docs/dev/*.md` | 460 each |
| `TODO.md` | 900 |

## Format gate

`scripts/check-docs.sh` is the release documentation gate. It checks:

- required files and front matter
- status/track vocabulary, phase codes, legacy profile/board names, and issue references
- fenced blocks and `Source:` references in architecture and developer documents
- relative file links and section references in maintained documents
- line budgets

`scripts/test-check-docs.sh` self-tests each negative rule on a temporary fixture. Update
both scripts when the documentation rules change.
