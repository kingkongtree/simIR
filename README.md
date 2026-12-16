# simIR — reset workspace (2026-12-17)

This repository is restarting around a small set of ideas: **correctness first, typed design,
guest-binary tests, learnable documentation, no release pressure**.

Start here:

1. [PLAN.md](PLAN.md) — one-page plan, scope, team, cadence.
2. [STATUS.md](STATUS.md) — where we are today and what happens next.
3. [track/](track/) — feature, ISA, issue, coverage and perf trackers.
4. [docs/README.md](docs/README.md) — architecture, four audience interfaces, design docs.
5. [learn/README.md](learn/README.md) — learning path, reading list, notes, knowledge base.

The previous evidence-heavy tree is preserved in git history at commit
796a6b4c9074e7eee08b25329f60e5206b829b54827af80faeb4c2adb6a033ce (old docs, tests,
scripts, reports, learn subtree). Nothing in that tree is an active claim. No release/tag
is implied by this reset.

The existing Rust core under src/rust is kept temporarily as a behavioural reference; it is
not the target architecture. See docs/architecture/README.md.
