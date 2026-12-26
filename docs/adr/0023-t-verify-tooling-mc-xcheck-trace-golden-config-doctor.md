# 0023 — T-VERIFY-TOOLING: LLVM MC cross-check, trace golden gates, flat key=value config and doctor

Date: 2026-12-26 (T-track, follows [0010](0010-dependency-tiers-dialect-first.md) and
[0018](0018-community-follow-strategy-and-rephasing.md); closes the remaining
T-RVFI-TRACE/T-TIMING-TEXT seams of I-066).
Status: accepted and implemented 2026-12-26 in `ae59f1b6` on top of `cccebb76`. Frozen profiles, `testkit::ORACLE_CPU`,
guest harnesses, checkpoint payloads and existing gate files are untouched; no new Cargo
dependency and no `SIMIR_*` runtime environment switch.

## Context
T-RVFI-TRACE and T-TIMING-TEXT (commit `cccebb76`) delivered the render-only trace
surfaces, but three verification seams stayed open in I-066: no external assembler
cross-check of the ISA decoder/formatter, no golden or equivalence gates for the trace
streams beyond format smoke tests, and no typed config file, global flags or self-check
command (`simctl doctor`). The owner fixed the config representation as a **flat
`key=value`** file, so no TOML/JSON parser or external crate is introduced.

## Decision
1. **T-MC-XCHECK (`simctl/tests/mc_xcheck.rs`).** `SIM_LLVM_MC` is added to the
   bootstrap/tool-discovery list in `scripts/env.sh`, and the test is gated on it: unset,
   empty or non-executable means PASS with `mc_xcheck: SKIP (...)`. Corpus: 202 canonical
   32-bit instructions covering RV64IMAFDC+Zicsr+Zifencei+Zba/Zbb/Zbs+H and 38 explicit
   RVC instructions. For every line the test runs `llvm-mc -triple=riscv64 -mattr=...
   -show-encoding -M no-aliases` (no `+c` for the 32-bit corpus, `+c` for RVC), decodes
   with `isa::decode` / `isa::decode_compressed`, pins raw bits, checks mnemonic equality
   (32-bit), checks `isa::encode(decode(word)) == word` (32-bit), rewrites
   `isa::format_instruction` output to llvm-mc syntax (only the U-type shifted-immediate
   convention differs: `lui`/`auipc` operands are shifted back `>> 12`), and reassembles
   the whole simIR text batch with `llvm-mc` (re-compressed with `+c`) requiring
   byte-identical encodings. Illegal words (`0x00000000`, `0xffffffff`, `0x0000000b`)
   must be rejected by simIR and reported by `llvm-mc -disassemble` (`c.unimp` /
   `invalid instruction encoding`). `fence` is excluded from the roundtrip corpus because
   simIR's typed `Instruction` does not retain pred/succ/fm fields and `encode`
   canonicalizes to `0x0000_000f`; a dedicated test pins that limitation so it cannot drift
   silently. The cross-check is an env-gated external oracle only; core never links LLVM
   or `llvm-mc`, and missing tools SKIP rather than fail.
2. **T-TRACE-GOLDEN.** Two layers, both over typed `EventTrace` (render text is never
   parsed back):
   - `simctl/trace.rs` unit gates: pinned exact `render_events` and `render_rvfi` text for
     a fixed trace, a pinned FNV-1a 64-bit `trace_digest` over the rendered event dump plus
     a separator and typed debug encoding of every event (so operand values, effects,
     domains and attributes all contribute; the golden digest is fixed), and
     `first_trace_diff` comparing `Event`s element-wise with the first mismatch or length
     difference reported.
   - `simctl/tests/trace_golden.rs` integration gates on a hermetic inline ELF (no
     toolchain/QEMU): a checkpoint split at step 4 must partition events and RVFI records
     exactly (modulo the per-run `seq`/`rvfi_order` counters) so first + tail equals the
     uninterrupted run; `--profile c5` and `--profile x1` must produce byte-identical
     events and RVFI streams; `simctl timing --events-out` must equal `simctl run
     --events-out`.
3. **T-CONFIG-DOCTOR (flat `key=value` config, global flags, `simctl doctor`).**
   - Global flags are recognized only before the subcommand: `--config FILE` (at most one)
     and `--print-config` (at most one). The file is parsed in `cli.rs` (I/O stays in
     `main.rs`): blank lines and full-line `#` comments are ignored, inline comments are
     not supported, each line must be `key=value` with non-empty trimmed key/value, and
     duplicate keys are rejected. Keys: `board`, `profile`, `harts`, `max_steps`,
     `stop_marker`, `append`; unknown keys, bad numbers, out-of-range harts, zero
     `max_steps` and invalid board/profile values fail closed with exit 2 and
     `simctl: config <path>: config line N: ...`.
   - Precedence: CLI flag > `--config` file > built-in defaults. There is one config file,
     no project-default discovery and no multi-file merge. Applicable keys: run
     (`board, profile, harts, max_steps`), timing (`board, profile, max_steps`; timing
     stays single-hart), boot (`board, profile, harts, max_steps, stop_marker, append`),
     debug (`board, profile, harts`); a config `profile` selects the AIA/H-virt default
     board only when neither config nor CLI sets `board`; `--dtb` (CLI) replaces config
     board/harts and only conflicts with CLI `--board`/`--harts`.
   - `--print-config` runs full command validation, writes resolved `key=value` lines for
     the applicable keys in canonical order on stdout and exits 0 without execution;
     without a subcommand it prints only config-set entries. It is rejected with `--dtb`
     (board/harts come from the DTB at run time), help, version, inspect, ckpt and doctor
     (exit 2).
   - `simctl doctor` is a read-only diagnostic: prints `simctl doctor: N ok, M skip,
     F fail` and one `[OK]/[SKIP]/[FAIL] <name>: <detail>` line per check for `build`
     (version/profile/artifact/source), `config` (OK path or SKIP when not given), and
     env-located tools `SIM_QEMU`, `SIM_CC`, `SIM_LLD`, `SIM_LLVM_MC`, `SIM_OBJDUMP`
     (unset/empty = SKIP; set but missing/non-executable = FAIL). Any FAIL exits 2;
     otherwise 0. Env is read only as tool discovery; no execution and no files written.

## Alternatives rejected
- **TOML/JSON config or serde/clap.** The flat `key=value` format covers the six typed
  keys with a line-numbered fail-closed hand parser; adding a parser crate violates the
  no-new-dependency rule (ADR 0010).
- **Runtime `SIMIR_*` switches or environment defaults for config keys.** Environment is
  tool discovery only; every runtime knob stays a typed option or config file value.
- **Multiple config files / project-default config discovery.** One explicit `--config`
  file keeps precedence and tests trivial; merge/discovery can be decided later if a
  concrete need appears.
- **Parsing rendered trace text back for golden comparison.** Render text is presentation
  only; comparison and digest work on typed events, and the golden gate pins the text as a
  format regression only.
- **Making the MC cross-check mandatory or a runtime link to LLVM.** Missing `llvm-mc` is a
  SKIP (like V-lite's env-located tools), and core keeps its typed decoder/encoder as the
  single source of truth.
- **Silently excluding `fence` from the cross-check.** The limitation is pinned by a test
  (`fence_pred_succ_bits_are_not_modeled`) so future modeling changes are visible.

## Later note (2026-12-26, [0024](0024-t-isa-edge-fidelity-fence-rvc-straddle-timing.md))
The FENCE pred/succ/fm limitation described in §1 is superseded: FENCE fields are now typed
(`Imm::Fence(FenceSpec)`), `fence` and ordered atomics are in the MC roundtrip corpus, and
`fence_pred_succ_bits_are_not_modeled` is replaced by
`fence_fields_and_atomic_ordering_are_modeled`.

## Consequences
- I-066 T-track seams are closed (T-RVFI-TRACE, T-TIMING-TEXT, T-TRACE-GOLDEN,
  T-MC-XCHECK, T-CONFIG-DOCTOR); remaining documented P3 limits (GDB/checkpoint limits,
  self-authored random generator, tool-only Spike/Sail probe) and demand-gated
  T-RTL-LOCKSTEP/T-FORMAL stay open.
- New gates: `simctl/tests/mc_xcheck.rs` (3 tests, env-gated), `simctl/tests/trace_golden.rs`
  (3 hermetic tests), `simctl/tests/config_doctor.rs` (4 tests), plus cli config/doctor UTs
  and 2 trace module UTs. `scripts/env.sh` adds only the `SIM_LLVM_MC` tool location.
- CLI adds global `--config/--print-config`, `simctl doctor`, and the flat config keys;
  `--format/--log`, project-default config, timing subcommands and clap/serde remain open
  (ISSUES "Pending owner decisions").
- No change to frozen profiles, oracles, guest harnesses, checkpoint layout or existing
  Linux gate caches.
