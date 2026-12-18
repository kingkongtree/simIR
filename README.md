# simIR — learning-first RISC-V simulator (reset 2026-12-17)

Correctness first, typed design, guest-binary evidence, few docs, no release pressure.
**Current state: C2 done (2026-12-19)** — C1 typed RV64IM+Zicsr+Zifencei slice plus C2:
`ir` (typed instruction-level IR/CFG/effects, render-only LLVM-IR-style text, typed
commit/access/trap events) and read-only `timing` (trace-driven 5-stage in-order + LRU
cache hierarchy), 4 timing guest microbenchmarks, 86 Rust UTs + 12 guest binaries matching
QEMU 11.1.3, fmt/clippy/tests/KB clean. Learn the code in
[learn/code/](learn/code/README.md); C2 model data in [track/PERF.md](track/PERF.md). Not a
beta, no release/tag, no performance/security claims.

Start here:
1. [PLAN.md](PLAN.md) — one-page plan, reviewed decisions, cycles, working rules.
2. [STATUS.md](STATUS.md) — current cycle, next C3, open risks.
3. [learn/code/README.md](learn/code/README.md) — guided code reading + exercises (code is
   learning material; source and guest tests are indexed in the KB/RAG).
4. [track/](track/) — feature, ISA, issue, coverage, perf trackers.
5. [docs/README.md](docs/README.md) — architecture, future tracks, four audience interfaces.
6. [learn/README.md](learn/README.md) — roadmap, reading list, notes, knowledge base.

Quick start:
~~~
source scripts/env.sh          # toolchain locations only (cargo, clang, lld, qemu)
scripts/build.sh --release     # -> target/release/simctl
scripts/test.sh                # Rust UTs + 12 guests vs QEMU + timing integration
scripts/check.sh               # fmt + clippy -D warnings + tests + KB ingest/tests/eval
scripts/kb.sh ingest           # rebuild code+doc index (index.sqlite gitignored)
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
scripts/kb.sh query "decode_system csr funct3" --kind code --crate isa
scripts/kb.sh query "how does the timing model handle load-use stalls" --kind code --crate timing
target/release/simctl --help   # run, timing, version
~~~
Workspace: src/rust (isa, ir, hart, timing, machine, testkit, simctl; C3 adds ISA breadth).
Guest sources: tests/guest. Code walkthroughs: learn/code/. Docs: docs/architecture. Old
evidence-heavy tree and legacy core are in git history only (61c708eb, 796a6b4c); drafts go
to ignored .stage/. Decisions (2026-12-17): 12 h/week; B/PMP in scope (B C3, PMP enforcement
C4); no OOO rush; LLVM/MLIR beyond oracle but never CPU execution IR; ARMv9/RISC-V
security/H and AI/NPU/cosim pre-embedded as interfaces and staged tracks; internal binary +
human-readable text render.
