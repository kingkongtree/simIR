# 0011 — C5-PLATFORM checkpoint container: versioned, fail-closed, transactional

Date: 2026-12-22 (format v2, boot identity and `boot` checkpoint CLI added 2026-12-22).
Status: accepted and implemented (Tier 1, ADR 0010). Pushed for ELF-loaded machines in
14ccb8e4; format v2 + boot-loaded checkpoints + `--checkpoint-at` boot pause in the D0
debug-hardening change.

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

The first delivery could only checkpoint ELF-loaded machines: boot-loaded
machines had no ELF digest and failed closed (`ImageUnavailable`). D0 closes that
gap: a real OpenSBI/Linux boot takes minutes in the canonical interpreter, so a
boot checkpoint must be restorable seconds after the boot, and the identity of
the four boot assets must be bound exactly as an ELF digest is.

## Decision
1. **Own container format** in `machine::checkpoint` (core crates stay
   zero-dependency; SHA-256 is hand-written in `machine::sha256`). One
   little-endian file: 140-byte header (magic `SIMIRCHK`, format version 2 + ABI,
   state/device ABI, flags/reserved must be zero, section count, payload length,
   build artifact id, image identity field, payload SHA-256) followed by exactly
   nine sections in fixed ASCII key order, each framed
   `key_len u16 + key + codec_version u32 + len u32 + data`:
   `board`, `boot`, `devices`, `harts`, `memory`, `meta`, `profile`, `ram`,
   `scheduler`. `inspect_checkpoint` validates framing/checksum;
   `verify_checkpoint` also checks the running build artifact id and `meta`
   version.
2. **Build/image identity binding.** Artifact id = build-time hash over
   workspace version, profile, source digest (`machine::identity`,
   `machine/build.rs`). The header image field is a source identity
   (`machine::machine::ImageSource`):
   - ELF-loaded machine: SHA-256 of the loaded ELF bytes; `boot` section is the
     1-byte kind `[0]`.
   - Boot-loaded machine: `BootIdentity` — a 160-byte descriptor of four
     `len u64 LE + SHA-256` entries in fixed order (firmware, kernel, initrd,
     DTB), with digest `SHA-256("simir-boot-v1\0" || descriptor)`; the header
     carries the digest and the `boot` section carries `[1] + descriptor`
     (161 bytes). Restoring against different boot assets fails closed with
     `BootMismatch { expected, found }`.
   Restore fails closed on mismatch (`ArtifactMismatch`, `ImageMismatch`,
   `BootMismatch`); an ELF checkpoint cannot be restored into a boot machine or
   vice versa.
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
   `BootMachine::save_checkpoint`/`restore_checkpoint` delegate to the inner
   `Machine`/`SmpMachine`; after a restore the serial scan/emit cursors reset to
   the restored UART buffer length, so output produced before the checkpoint is
   neither rescanned nor re-emitted.
7. **Typed CLI.** `simctl run|boot --checkpoint-in F [--checkpoint-out F]
   [--checkpoint-at N]`, `simctl debug gdb ... [--checkpoint-in F]
   [--checkpoint-out F]`, `simctl ckpt read|verify F`, `simctl --version` reports
   `profile`, `artifact`, `source`. `--max-steps` is a cumulative total budget;
   `--checkpoint-at N` is an absolute cumulative step count (N > 0, N <=
   max_steps, requires `--checkpoint-out`); reaching N without guest exit pauses
   with exit 0 and a stderr note (a restored checkpoint already at/past N pauses
   immediately and re-saves unchanged). Boot reports `simctl: boot checkpoint
   restored: <bytes> bytes in <us> us` and `simctl: boot checkpoint saved:
   <bytes> bytes at step <N> (pc=0x...) in <us> us`; `debug gdb` saves at session
   end (`simctl: gdb checkpoint saved: ...`). Restore/save failures are typed
   exit 2.
8. **Acceptance gates** (not a capability claim beyond them):
   - `machine/tests/checkpoint.rs` + `checkpoint_tests.rs`: full roundtrip,
     malformed-header and section-framing matrix, device codec rejection,
     board/profile/image/artifact mismatch, failed restore leaves machine intact,
     reservation asymmetry, boot identity binding (ELF vs boot kinds, digest
     mismatch, SMP boot digest distinct from UP), debug RAM-only access and safe
     MMIO peeks without guest mutation.
   - `simctl/tests/checkpoint_cli.rs` (4): uninterrupted vs paused+resumed runs
     produce byte-identical final checkpoints for single-hart and 2-hart SMP;
     boot pause/resume binds boot identity and reaches a byte-identical final
     checkpoint; tamper/truncation/board/image/hart-count/boot-asset mismatch and
     bad usage exit 2.
   - Real Linux boot evidence (gitignored `evidence/log/d0-linux-ckpt/`): cold
     `simctl boot linux` to 150M cumulative steps with `--checkpoint-at` saves a
     ~1 GiB checkpoint; a second process restores it and reaches
     `SIMIR_LINUX_INIT_OK`, recording checkpoint size and save/restore/run wall
     time. This is evidence for the boot checkpoint path, not a boot-time
     performance claim.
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
- Bind boot checkpoints to a single whole-image hash or asset paths: rejected —
  a single concatenated hash hides which asset changed and paths are mutable
  host state; the 4-entry length+SHA-256 descriptor identifies the exact bytes
  in a stable order and rejects any single-asset change (`BootMismatch`).
- Wall-clock or elapsed-time checkpoint trigger: rejected — functional results
  stay deterministic; `--checkpoint-at` is a cumulative step count.

## Consequences
- A checkpoint is valid only for the same build artifact, source identity (ELF
  bytes or the four boot asset bytes) and board/profile; this is deliberate
  (fail-closed) and documented in the CLI.
- Format/state/device ABIs and per-section codec versions are independent so a
  future change can reject or migrate section by section; format version 1
  (8 sections, no `boot`) is rejected by the version check — no legacy format
  is carried.
- `--checkpoint-at` pauses without running the guest-exit path; resumed serial
  output starts at the restore point, so resumed final checkpoints (and the
  post-restore stdout) match the uninterrupted run's suffix.
- Boot checkpoints store the full machine state (RAM pages, devices, harts), so
  a 1 GiB `qemu-virt-1g` checkpoint is of that order; restore is fast compared
  with a cold boot because the interpreter no longer re-executes firmware/kernel.
- Test count and KB docs are synced in the same change (COVERAGE.md).
