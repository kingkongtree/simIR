---
kind: doc
audience: owner agent maintainer user
updated: 2026-12-26
---
# simIR — learning-first RISC-V simulator

- A RISC-V simulator used as a teaching vehicle: ISA, IR, pipeline/timing, security and
  heterogeneous/accelerator engineering.
- Correctness first, typed design, guest-binary evidence, few docs, no release pressure.
- Not a beta: no release, tag or external kit; treat it as an open learning project under
  construction. If a beta ever opens, this file becomes its single entry point.

## Principles

- **Evidence, not claims:**
  - every capability is locked by self-checking guest binaries, differentially tested
    against a frozen QEMU 11.1.3 oracle (`testkit::ORACLE_CPU` + per-profile `ORACLE_*`);
  - Linux boot gates are ignored/cached/background runs; L0 placement fit is the only
    default boot check; a QEMU boot is never reported as a simIR Linux claim.
- **One vertical capability at a time** on a frozen oracle:
  - new capability = new opt-in profile + new test files (+ an ADR for the decision);
  - frozen gates are never modified to make a check pass.
- **Docs state the current truth only** — rules in [docs/DOCS.md](docs/DOCS.md);
  history lives in git and [docs/adr/](docs/adr/README.md).

## Quick start

~~~
source scripts/env.sh          # toolchain locations only (cargo, clang, lld, qemu)
scripts/build.sh --release     # -> target/release/simctl
scripts/test.sh                # Rust UTs + guest/QEMU differential + integration
scripts/check.sh               # fmt + clippy -D warnings + docs gate + tests + KB eval
scripts/kb.sh ingest           # rebuild code+doc index (index.sqlite gitignored)
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
target/release/simctl --help   # run, timing, boot, inspect, ckpt, debug gdb, doctor, version
~~~

- Profiles (`--profile c5|x1|x2|aia|h|h-virt`, default `c5`): each later profile only appends
  extensions onto the frozen base (Sstc/Zicntr/Zihpm; Svadu; Smaia/Ssaia; H; AIA×H).
- Global `--config FILE` (flat `key=value`) and `--print-config`; `simctl doctor` checks
  build/config/tool paths (env-located tools unset = SKIP).
- Boards: `qemu-virt`, `qemu-virt-1g`, `bare`, `qemu-virt-aia`/`-1g`,
  `qemu-virt-h-virt`/`-1g`, `qemu-virt-full`.

## Start here (by reader)

- **Owner (you decide scope, rhythm, direction-changing designs):**
  - progress = the [docs/PLAN.md](docs/PLAN.md) stage table + a 10-line summary each session;
  - open issues/risks = [docs/track/ISSUES.md](docs/track/ISSUES.md);
  - reading path = [docs/REFERENCES.md](docs/REFERENCES.md) (what to read per area, upstream
    pins, borrowing register) + [docs/GLOSSARY.md](docs/GLOSSARY.md);
  - you never review every file; decisions that constrain future work get an ADR.
- **AI agent / maintainer / contributor:**
  - work protocol, review checklist and hard boundaries =
    [docs/DOCS.md](docs/DOCS.md) ("Work protocol");
  - build/test/doc mechanics = quick start above +
    [docs/architecture/cli-config-testing.md](docs/architecture/cli-config-testing.md);
  - design + how to read/modify the code = [docs/architecture/](docs/architecture/README.md)
    (crate map, end-to-end flow, per-area read/modify guides).
- **Third-party developer (peripheral, IR frontend, host backend, co-sim adapter):**
  - [docs/architecture/extension-seams.md](docs/architecture/extension-seams.md) —
    source-level integration, evidence gates, dependency tiers; no plugin ABI or
    API-stability promise.

## Document map

- [docs/PLAN.md](docs/PLAN.md) — requirements, stage table (the one status home), hard rules, roles.
- [docs/README.md](docs/README.md) — full document map.
- [docs/architecture/](docs/architecture/README.md) — design + code walkthrough per
  subsystem; [extension-seams.md](docs/architecture/extension-seams.md);
  [future-tracks.md](docs/architecture/future-tracks.md).
- [docs/adr/](docs/adr/README.md) — append-only decision records (the history interface).
- [docs/track/](docs/track/) — FEATURES / ISA / COVERAGE matrices, PERF data, HOST-ACCEL gates,
  ISSUES (open work, risks, decisions awaiting the owner).
- [docs/REFERENCES.md](docs/REFERENCES.md) — external reading, upstream version pins (the
  single home for external SHAs), borrowing register (ADR 0010/0018).
- [docs/GLOSSARY.md](docs/GLOSSARY.md) — plain-language terms; every new doc term lands here.
- [tools/kb/README.md](tools/kb/README.md) — the knowledge base (docs + code retrieval, eval
  gate); query it with `scripts/kb.sh query "..."`.

## Layout

- `src/rust` workspace: isa, ir, hart, fabric, devices, timing, machine, platform-ir,
  devir, dialect, vhost, cosim-proto, testkit, simctl (+ optional jit/future accel/ffi).
  Each crate keeps `.rs` files in a layered module tree directly under the crate directory.
- `tests/guest*/` self-checking guests (base, x1, x2, aia, h, h-virt, uart-parity) driven by
  `src/rust/simctl/tests/`; `tests/linux/` boot-gate assets (minimal init; KVM host init +
  flat VS guest payload).
- `docs/` — every document except this one: `PLAN.md` (requirements + stage table),
  `architecture/`, `track/`, `adr/`, `REFERENCES.md`, `GLOSSARY.md`, `DOCS.md` (rules +
  work protocol).
- Scratch goes to gitignored `.stage/`; run evidence to gitignored `evidence/log/`.
