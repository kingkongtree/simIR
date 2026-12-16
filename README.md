# simIR — learning-first RISC-V simulator (reset 2026-12-17)

Correctness first, typed design, guest-binary evidence, few docs, no release pressure.
**Current state: Cycle C1 done** — typed RV64IM+Zicsr+Zifencei decoder/core + 8 guest binaries
passing on both simIR and QEMU 11.1.3; fmt/clippy/tests clean. Not a beta, no release/tag.

Start here:
1. [PLAN.md](PLAN.md) — one-page plan, working rules, cycles.
2. [STATUS.md](STATUS.md) — current cycle, next steps.
3. [track/](track/) — feature, ISA, issue, coverage, perf trackers.
4. [docs/README.md](docs/README.md) — architecture + four audience interfaces.
5. [learn/README.md](learn/README.md) — roadmap, reading list, notes, knowledge base.

Quick start:
~~~
source scripts/env.sh          # toolchain locations only (cargo, clang, lld, qemu)
scripts/build.sh --release     # -> target/release/simctl
scripts/test.sh                # Rust UTs + guest binaries vs QEMU
scripts/check.sh               # fmt + clippy -D warnings + tests + KB ingest
scripts/kb.sh query "typed decoder"
~~~
Working tree: src/rust (sim-isa, sim-core, sim-ctl), tests/guest, docs, learn, tools/kb,
track, scripts. Old evidence-heavy tree and legacy core are in git history only
(61c708eb, 796a6b4c); intermediate drafts go to ignored .stage/.
