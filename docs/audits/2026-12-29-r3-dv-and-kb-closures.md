# R3 DV lane and TOOL-01 closures: DV-05, DV-04, DV-01, TOOL-01 (2026-12-29)

Scope: closes the final Open R3 DV rows `DV-05` (kvm-smp QEMU oracle SMP parity), `DV-04`
(QEMU 11.2.0 oracle delta probe and re-pin decision), `DV-01` (upstream compliance suites,
random differential, bounded formal/Sail hooks), and the Continuous row `TOOL-01` (hybrid
knowledge-base retrieval) on top of the v0.4.0 final R2 release baseline. One runtime
semantic fix is included: the `slli.uw` 6-bit shamt decode bug exposed by the upstream
suite. No profile, board, DTB, workload pin, or frozen asset digest changes; the frozen
QEMU 11.1.3 oracle stays unchanged.

## DV-05 — kvm-smp QEMU oracle SMP flag parity

- The manifest `kvm-smp` host is 2-hart (`tests/linux/workloads.manifest`); the unified
  workload gate in [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) now
  runs its QEMU oracle with `-smp 2` instead of `-smp 1`.
- Frozen QEMU 11.1.3 probe: `SIMIR_KVM_HOST_ENTRY_OK` and `SIMIR_KVM_HOST_DONE` appear in
  2.95 s, inside the 25 s oracle timeout, matching simIR markers.
- The full ignored `workloads_linux` gate passes on every manifest workload
  (`qemu=match`): the last workload `kvm-smp` reports `steps=361478762 traps=12079
  pc=0xffffffff8010a5fa qemu=match`. No pin, digest, DTB, or profile changed.
- [cli-config-testing.md §3](../dev/cli-config-testing.md#3-workload-gate-architecture)
  records the `-smp 2` oracle parity.

## DV-04 — QEMU 11.2.0 oracle delta probe and keep 11.1.3 (ADR 0056)

- Decision: [ADR 0056](../adr/0056-qemu-11-2-oracle-delta-probe-and-keep-11-1-3.md) keeps
  the frozen QEMU 11.1.3 oracle and the staged 11.2.0 reference tree reference-only; no
  re-pin and no fork.
- Probe tooling: [qemu_delta_probe.py](../../tools/dv/qemu_delta_probe.py) with unit tests
  [test_qemu_delta_probe.py](../../tools/dv/test_qemu_delta_probe.py), the optional gate
  [check-qemu-delta.sh](../../scripts/check-qemu-delta.sh) in `scripts/check.sh`, and the
  delta-probe table in [cli-config-testing.md §6](../dev/cli-config-testing.md#6-pinned-upstream-assets-and-references).
- Source probes over the staged `qemu-11.2.0` tree and pinned `qemu-11.1.3` tree report
  five rows all `disposition=keep_11_1_3`: IMSIC stride is a container/stride refactor with
  numerically identical strides and new overlap assertions; G-stage A/D write-permission
  paths (`get_physical_address`, `riscv_cpu_tlb_fill`) are identical; PBMT/Svnapot PTE
  checks and `trans_svinval.c.inc` are unchanged; LCOFI/scountovf paths are unchanged
  while PMU counter accounting differs.
- Frozen-oracle behaviour probe: QEMU 11.1.3 DTB dumps at `aia-guests=1` and `7` with two
  harts give S-level IMSIC sizes `0x4000` (`guest_bits=1`) and `0x10000`
  (`guest_bits=3`), matching the 11.1.3 stride formula and simIR's GEILEN>=5 board window.
- Additional reference-only observations (next re-pin candidate list, no pinned gate
  change): 11.2.0 adds `Sdtrig`/`Sdext` support, makes envcfg CMO bits read-only zero when
  `Zicbom`/`Zicboz` are absent, and fixes MISA `C`/`jvt` masking.

## DV-01 — upstream compliance suites, random differential, bounded formal/Sail hooks

- D1 upstream suite adapter: [upstream_suite.py](../../tools/dv/upstream_suite.py) compiles
  upstream riscv-tests ISA sources with clang/LLD against a copied env tree whose patched
  `write_tohost` maps pass/fail to the QEMU sifive_test contract at `0x100000`; test
  bodies stay unchanged. Env-gated run over `rv64ui/um/ua/uf/ud/uc/uzba/uzbb/uzbs`:
  **150/150 pass** with the declared claim scope (listed suites only, not full-ISA and
  not formal).
- Defect found and fixed: `rv64uzba/slli_uw.S` failed because the decoder matched
  `funct7 == 0x04`, while `slli.uw` carries the 6-bit shamt with shamt[5] in funct7 bit 0
  (funct7 `0x04` or `0x05`). [decode.rs](../../src/rust/isa/syntax/decode.rs) now accepts
  both for `funct6=000010` with `Imm::Shamt(shamt6)`; regression tests cover shamt
  0/31/32/39/43/63 and the reserved `funct6=000011`; [exec.rs](../../src/rust/hart/execution/exec.rs)
  adds `slli.uw` semantics checks (`isa` unit tests 84 -> 85). The upstream suite passes
  150/150 after the fix.
- D2 random differential: [random_diff.py](../../tools/dv/random_diff.py) generates
  deterministic seeded straight-line RV64IM/Zba/Zbb/Zbs ELFs that write masked serial
  checksum bytes and exit via the sifive_test device; 16 cases x 48 ops match the frozen
  QEMU 11.1.3 serial bytes byte-exact.
- D3 bounded formal/Sail hooks: [formal_hooks.py](../../tools/dv/formal_hooks.py) runs a
  bounded exhaustive grid (1668 cases: 11 binary ALU ops x 12x12 operand grid plus
  `slli.uw` 12x7 shamt grid) and compares the guest checksum with an independent Python
  model (pass); the Sail hook runs only when `SIM_SAIL_COMMAND` is configured and
  otherwise skips cleanly. Summaries state the bound and make no formal-proof claim.
- All three hook into [scripts/check-dv.sh](../../scripts/check-dv.sh) (optional gate in
  `scripts/check.sh`, clean SKIP without assets); [cli-config-testing.md §2](../dev/cli-config-testing.md#2-scripts-and-quality-gates)
  and §7 and the [upstream-sync register](../dev/upstream-sync.md) record the adapter and
  the env-located riscv-tests source.

## TOOL-01 — hybrid knowledge-base retrieval

- K1 evaluation extension: `kb.py eval` gains `--queries FILE` and `--hybrid`, reports
  accuracy and MRR, and accepts list-form query files;
  [tools/kb/eval/hybrid_questions.json](../../tools/kb/eval/hybrid_questions.json) holds
  7 paraphrase questions whose wording uses synonym/stem variants.
- K2 optional backend: `--hybrid` fuses the lexical BM25 candidate list with the
  plural-stem and curated-synonym expanded query list by reciprocal rank (lexical weight
  1.0, expanded weight 0.70); citations, snippets, filters, and JSON fields are identical
  to the lexical path, which stays the default. No embeddings or external dependencies.
- K3 quality gate: [scripts/check-kb-hybrid.sh](../../scripts/check-kb-hybrid.sh) in
  `scripts/check.sh` measures paraphrase accuracy/MRR and requires hybrid to improve over
  lexical with zero invalid citations while the main corpus stays at 100% accuracy in
  both modes: paraphrase lexical `14% / 0.029` -> hybrid `100% / 0.252`; main corpus
  lexical `100% / 0.845`, hybrid `100% / 0.846`; citation validation invalid = 0.
- [tools/kb/README.md](../../tools/kb/README.md), [cli-config-testing.md §4](../dev/cli-config-testing.md#4-knowledge-base-architecture),
  and [test_kb.py](../../tools/kb/test_kb.py) (9 tests) are updated.

## Validation

- `scripts/check-docs.sh` OK (60 files); `scripts/test-check-docs.sh` OK (R1-R13).
- `scripts/check.sh` PASS: fmt, clippy `-D warnings`, 783 cargo tests (21 ignored), KB
  ingest/unit tests, lexical eval 154/154, hybrid quality gate OK, optional QEMU delta and
  DV gates skip cleanly without env assets.
- Env-gated evidence runs: upstream suite 150/150; random differential 16/16; bounded
  formal pass (1668 cases); QEMU delta probe five source rows `keep_11_1_3` plus two DTB
  probes pass; ignored `workloads_linux` gate 3/3 ok with all workloads `qemu=match`.
