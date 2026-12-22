# 0011 — C5-PLATFORM checkpoint container: versioned, fail-closed, transactional

Date: 2026-12-22. Status: accepted and implemented (Tier 1, ADR 0010).

## Context
C5-PLATFORM checkpoint (F-CKPT) was deferred through C3-C6 with an unlanded
dependency note, while C4/C5 added architectural state (S/U, MMU/PMP, async IRQ),
devices (ACLINT/PLIC/UART/RTC/test-exit, fw_cfg/virtio-mmio) and `SmpMachine`
(per-hart state, bus reservation table, round-robin cursor). The C5-SMP review
found I-061: LR/SC reservation state exists twice (architectural state plus the
bus table) and a naive save would restore a reservation the bus never saw.
QEMU savevm/migration gives a useful pattern (versioned sections, derived state
excluded, strict validation on load) but its stream/migration machinery is not
borrowed.

## Decision
1. **Own container format** in `machine::checkpoint` (core crates stay
   zero-dependency; SHA-256 is hand-written in `machine::sha256`). One
   little-endian file: 140-byte header (magic `SIMIRCHK`, format version + ABI,
   state/device ABI, flags/reserved must be zero, section count, payload length,
   build artifact id, ELF image SHA-256, payload SHA-256) followed by exactly
   eight sections in fixed ASCII key order, each framed
   `key_len u16 + key + codec_version u32 + len u32 + data`:
   `board`, `devices`, `harts`, `memory`, `meta`, `profile`, `ram`, `scheduler`.
   `inspect_checkpoint` validates framing/checksum; `verify_checkpoint` also
   checks the running build artifact id and `meta` version.
2. **Build/image identity binding.** Artifact id = build-time hash over
   workspace version, profile, source digest (`machine::identity`,
   `machine/build.rs`); ELF image SHA-256 = digest of the loaded ELF bytes.
   Restore fails closed on mismatch (`ArtifactMismatch`, `ImageMismatch`).
   Boot-loaded machines have no ELF digest and refuse checkpoint/restore
   (`ImageUnavailable`); no compatibility seam is claimed for boot assets.
3. **Derived state is never serialized.** PLIC cached IRQ outputs/routes are
   recomputed on restore (levels refreshed without emitting input writes);
   registration/lookup tables are rebuilt from the board; sparse RAM serializes
   only allocated 4 KiB pages in canonical order. Host-backed devices, shared
   RAM backings and IR frontends are not checkpointable and fail closed
   (`DeviceStateError::Unsupported`).
4. **Device codecs** live next to each model via `devices::codec`
   (`StateDecoder`, canonical LE writers): product state only, fixed geometry,
   strict truncation/trailing/tag/range/shape rejection. `engines`-style caches
   and host resources (paths, IRQ lines) stay out of the state.
5. **I-061 seam (resolved):** the `memory` section stores the bus reservation
   table per hart; `harts` stores the architectural `State` reservation. On
   restore both are cross-checked (`ReservationMismatch`): a bus entry without a
   matching CPU reservation, or with a different PA/width, rejects the file. A
   CPU-side LR with no bus entry is accepted (a remote write may have cleared
   only the bus table), so the legal asymmetry is preserved rather than
   "re-derived" by dropping state.
6. **Transactional restore.** `Machine`/`SmpMachine::restore_checkpoint`
   decodes and validates container, identity, board, profile, hart count, hart
   states (`validate_restore`), devices, memory section (clock/stats/IRQ
   levels/reservations), RAM and scheduler kind/cursor (single vs SMP, cursor in
   range) before touching live state; then commits hart state, memory and
   counters. A failed restore leaves the machine unchanged.
7. **Typed CLI.** `simctl run --checkpoint-out F [--checkpoint-in F]
   [--checkpoint-at N]`, `simctl ckpt read|verify F`, `simctl --version` reports
   `profile`, `artifact`, `source`. `--max-steps` is a cumulative total budget;
   `--checkpoint-at N` is an absolute cumulative step count (N > 0, N <=
   max_steps, requires `--checkpoint-out`); reaching N without guest exit pauses
   with exit 0 and a stderr note; restore/save failures are typed exit 2.
8. **Acceptance gates** (not a capability claim beyond them):
   - `machine/tests/checkpoint.rs` + UTs: full roundtrip, malformed-header and
     section-framing matrix, device codec rejection, board/profile/image/artifact
     mismatch, failed restore leaves machine intact, reservation asymmetry.
   - `simctl/tests/checkpoint_cli.rs`: uninterrupted vs paused+resumed runs
     produce byte-identical final checkpoints for single-hart and 2-hart SMP;
     tamper/truncation/board/image/hart-count mismatch and bad usage exit 2.
   - No QEMU oracle for checkpoints (QEMU savevm is not comparable); the
     equivalence gate is save/restore vs uninterrupted re-run.

## Alternatives
- Reuse QEMU savevm/migration wire format: rejected — large stateful protocol,
  different device inventory, dual compatibility surface, no gain for our
  typed state.
- Text/JSON snapshot: rejected — larger, nondeterministic ordering risk, and
  weaker fail-closed framing; binary canonical codecs keep the dialect-first
  rule.
- Drop reservations on restore or rebuild the bus table from CPU state only:
  rejected — silently changes guest-visible SC outcomes (the I-061 bug class);
  cross-check + explicit legal asymmetry keeps semantics exact.
- Serialize derived state (PLIC outputs, RAM holes, kernel caches): rejected —
  double truth and stale caches; recompute on restore instead.
- Checkpoint boot-loaded (OpenSBI/Linux) machines: deferred — needs an asset
  image identity instead of ELF SHA-256; `ImageUnavailable` fails closed today.

## Consequences
- A checkpoint is valid only for the same build artifact, ELF image bytes and
  board/profile; this is deliberate (fail-closed) and documented in the CLI.
- Format/state/device ABIs and per-section codec versions are independent so a
  future change can reject or migrate section by section; no legacy v8 format
  is carried.
- `--checkpoint-at` pauses without running the guest-exit path; guest output
  and serial are replayed from the resumed machine, so resumed final
  checkpoints (and stdout) match the uninterrupted run.
- Test count and KB docs are synced in the same change (COVERAGE.md).
