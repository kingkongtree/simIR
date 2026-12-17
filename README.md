# simIR — learning-first RISC-V simulator (reset 2026-12-17)

Correctness first, typed design, guest-binary evidence, few docs, no release pressure.
**Current state: C1 done and polished after owner review** — typed RV64IM+Zicsr+Zifencei
decoder/hart/machine/testkit/simctl, 8 guest binaries matching QEMU 11.1.3, 50 Rust UTs,
fmt/clippy/tests/KB clean. Learn the code in [learn/code/](learn/code/README.md). Not a beta,
no release/tag, no performance/security claims.

Start here:
1. [PLAN.md](PLAN.md) — one-page plan, reviewed decisions, cycles, working rules.
2. [STATUS.md](STATUS.md) — current cycle, next C2, open risks.
3. [learn/code/README.md](learn/code/README.md) — guided code reading + exercises (code is
   learning material; source and guest tests are indexed in the KB/RAG).
4. [track/](track/) — feature, ISA, issue, coverage, perf trackers.
5. [docs/README.md](docs/README.md) — architecture, future tracks, four audience interfaces.
6. [learn/README.md](learn/README.md) — roadmap, reading list, notes, knowledge base.

Quick start:
~~~
source scripts/env.sh          # toolchain locations only (cargo, clang, lld, qemu)
scripts/build.sh --release     # -> target/release/simctl
scripts/test.sh                # 50 Rust UTs + 8 guest binaries vs QEMU
scripts/check.sh               # fmt + clippy -D warnings + tests + KB ingest/tests/eval
scripts/kb.sh ingest           # rebuild code+doc index (index.sqlite gitignored)
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
scripts/kb.sh query "decode_system csr funct3" --kind code --crate isa
~~~
Workspace: src/rust (isa, hart, machine, testkit, simctl; C2 adds ir/timing). Guest sources:
tests/guest. Code walkthroughs: learn/code/. Docs: docs/architecture. Old evidence-heavy tree
and legacy core are in git history only (61c708eb, 796a6b4c); drafts go to ignored .stage/.
Decisions (2026-12-17): 12 h/week; B/PMP in scope (B C3, PMP enforcement C4); no OOO rush;
LLVM/MLIR beyond oracle but never CPU execution IR; ARMv9/RISC-V security/H and AI/NPU/cosim
pre-embedded as interfaces and staged tracks; internal binary + human-readable text render.
