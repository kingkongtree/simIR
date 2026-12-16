# src/rust — legacy functional baseline (reference only)

This is the old working simulator: sim-core (ISA/MMU/devices/checkpoint) and sim-ctl (CLI).
It is kept temporarily as a behavioural reference and regression baseline; it is NOT the
target architecture and no old claim is active. Known issues from the 2026-12-17 audit are
listed in track/ISA.md, track/ISSUES.md and docs/architecture/.

Target architecture and module boundaries: docs/architecture/README.md.
Build: scripts/build.sh (or scripts/env.sh + cargo). Tests: scripts/test.sh.
Old integration harness/reports and scripts were removed from HEAD and remain in git history
at 796a6b4c; do not resurrect their report/process patterns.
