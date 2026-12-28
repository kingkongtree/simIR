# 0013 — Real TLB: an architecturally invisible translation cache in the functional model

Date: 2026-12-22 (H-track preparation; owner request "implement a real TLB" with the standing
strictness bar: full extensions, AIA, real VM, GDB, checkpoints, real address translation).
Status: accepted and implemented for first-stage Sv39/Sv48/Sv57. Supersedes the "no TLB"
decisions in [0004 §4](0004-c4-privilege-mmu-pmp.md) and the rejected alternative "Adding a
TLB in C5-BOOT" in [0005](0005-c5-boot-sv57-irq-devices-linux.md); it does not change any
decision those ADRs made about PTE format, A/D policy, PMP or trap priority.

## Context
C4 shipped a purely functional walker: every fetch/load/store re-read all PTEs from memory.
That is the easiest thing to make correct and it made the C4/C5 QEMU differential tractable,
but it is not what hardware does, and the H-track makes the gap structural rather than
cosmetic: two-stage (VS + G) translation multiplies walk cost per access, and per-VMID /
per-ASID translation state is exactly what a TLB is for. Translation caching had been parked
as a deferred "fast path" (STATUS.md's TLB/JIT bullet, `core-system-runtime.md` §2's
"translation cache only ... later"), i.e. as host acceleration rather than model; the owner
asked for it as a first-class part of the model instead.

Constraints that shaped the decision: core crates stay zero-dependency and
`#![forbid(unsafe_code)]`; no `SIMIR_*` runtime switches; no second execution path; the
checkpoint container is versioned and fail-closed (ADR 0011); IR/timing goldens must not
move; and no performance number may be claimed without a measurement.

## Decision
1. **Cache the walk, never the decision.** An entry holds exactly three facts: the leaf PTE
   value, that PTE's physical address, and the leaf's page shift (`hart/memory/tlb.rs`,
   `mmu::Leaf`). MXR/SUM, the U bit against the effective privilege, the required access, the
   final PMP check and the hardware A/D write-back all re-run on every hit through the shared
   `mmu::resolve_leaf`. Consequence: `mstatus`, privilege, MPRV and PMP *matching* need no
   invalidation hook at all, because nothing about them is cached.
2. **Five-rule invalidation protocol.**
   - `satp` is part of every tag (mode + ASID + root PPN compared exactly), so a new address
     space can never be served an old entry and a `satp` write needs no fence.
   - *Bus epoch watch*: the walk registers every PTE page it read
     (`Bus::watch_pte_page`); any store to a watched page bumps `Bus::tlb_epoch`
     (`machine::Memory`), and an entry is reused only while its epoch matches. This makes the
     cache invisible **unconditionally** — even when software rewrites a page table without
     executing `sfence.vma`.
   - `SFENCE.VMA` drops entries scoped by rs1 (address, masked to the leaf granularity) and
     rs2 (ASID), x0 meaning "all". It is no longer an ordering no-op.
   - A PMP *rule* change (pmpcfg0-15 / pmpaddr0-63, guest or debugger write) flushes
     everything: a hit skips the implicit PTE reads that PMP gated. QEMU flushes too.
   - Checkpoint restore starts cold.
3. **The A/D write-back is a translator-internal store** (`Bus::write_pte`) and must not bump
   the epoch. Its value is derived from the cached PTE and only sets A/D, which no cached
   translation fact depends on; a redundant write of an identical value is invisible. Every
   slot holding that PTE address is refreshed, because a superpage can be cached under
   several tags.
4. **Fixed geometry, deterministic replacement.** 64 sets x 4 ways = 256 entries, Fibonacci
   hashing (std's `RandomState` is seeded per process), per-set round-robin victim. A leaf may
   sit at any level, and the level decides how many low VPN bits the tag ignores, so a lookup
   probes one set per possible leaf level (3 for Sv39, 4 for Sv48, 5 for Sv57). No knob.
5. **Derived state, never serialized.** The TLB lives in `Hart`, not in `State` (`State` stays
   "serializable values only"), and no checkpoint section changes: `FORMAT_ABI`/`STATE_ABI`/
   `DEVICE_ABI` remain 1 and existing checkpoints still restore.
6. **The uncached walker is kept as the golden model** (`mmu::translate`, `#[cfg(test)]`) and a
   6000-step randomized differential test asserts bit-identical *results* and bit-identical
   *memory images* across translations, unfenced PTE rewrites, ASID/SUM/MXR changes and fences.
7. **Counters are observation-only.** `TlbStats` (lookups/hits/walks/evictions/flushes/
   fence_drops/epoch_drops) is exposed via `Hart::tlb_stats`. No IR event was added, so no
   event/timing golden moves.
8. **Bus seam follows the reservation-hook precedent**: three trait methods with default
   no-ops, implemented only by `machine::Memory` (sorted `Vec<u64>` watch set + epoch, hooked
   into both RAM store paths and `ram_write`, so DMA/host-backend stores are covered too).
   Test buses inherit the defaults.
9. **Two-stage translation is untouched**: still fail-closed. The H-track extends the *tag*
   (stage, VMID) and adds `HFENCE.VVMA`/`HFENCE.GVMA` scoping rather than building a second
   cache.

## Cross-check against the frozen oracle (vendor QEMU 11.1.3)
Read from `fvp/vendor-rem/upstream-qemu/qemu-11.1.3` to confirm each invalidation rule is at
least as strict as the oracle the differential gates compare against:
- `sfence.vma` translates to `gen_helper_tlb_flush`, i.e. a whole-hart flush that ignores
  rs1/rs2 (`target/riscv/tcg/insn_trans/trans_privileged.c.inc:155`,
  `target/riscv/tcg/op_helper.c:591`). simIR's address/ASID scoping is strictly finer; a full
  flush is always a conservative superset, so neither is observable.
- `satp` writes and `mstatus.MXR` changes flush (`target/riscv/tcg/csr.c:2018`, `:2079`),
  because QEMU caches the permission verdict in the entry. simIR caches no verdict, so it
  needs neither hook — that is the concrete payoff of decision 1.
- `pmpcfg`/`pmpaddr`/`mseccfg` writes flush (`target/riscv/tcg/pmp.c:555`, `:617`, `:700`),
  matching rule 4 (simIR flushes on the CSR write, which also covers `mseccfg`-adjacent rule
  changes because ePMP is not modelled yet).
- QEMU does *not* snoop guest stores to page-table pages: without `sfence.vma` it serves the
  stale mapping. The epoch watch is the one place simIR is stricter than the oracle, inside
  the window the privileged spec leaves unspecified. It is unobservable for the frozen gates
  (Linux and every guest test fence after rewriting a page table, and both Linux gates replay
  bit-identical step/trap counts with the cache on), and it removes a whole class of
  "stale translation" divergence for future H-track guests that share page tables.

## Alternatives rejected
- **Host-acceleration fast path outside the model** (the HOST-ACCEL framing): would create two
  execution paths and still leave the H-track without per-VMID translation state.
- **Cache the permission verdict** (QEMU's `CPUTLBEntry` prot flags): faster per hit, but then
  SUM/MXR/MPRV, privilege and PMP each need their own invalidation hook — four more ways to be
  observably wrong. Re-running the checks against a cached leaf costs a handful of ALU ops.
- **Fence-only invalidation** (strictly the RISC-V contract, and what QEMU relies on): correct
  only if the guest is disciplined about `sfence.vma` and remote shootdowns. The epoch watch
  costs one binary search per store and buys an unconditional claim, which is the point of the
  stricter bar.
- **`HashMap` keyed by (satp, vpn)**: needs a self-written deterministic hasher anyway, and is
  slower and unbounded compared with a fixed set-associative array.
- **One shared TLB for all harts**: real harts have private TLBs, and sharing would require a
  coherence story for `SFENCE.VMA` that the architecture deliberately leaves to software IPI
  shootdown.
- **Serialize the TLB into the checkpoint**: would bump `STATE_ABI`, invalidate every existing
  boot checkpoint, and restore state that is by definition re-derivable.

## Consequences
- A hit replaces 3-5 PMP-checked bus reads with one set probe; the uncached path is unchanged
  and remains the reference.
- Per-store cost when the watch set is non-empty: one binary search (bounded scan, and a store
  wider than 64 pages bumps the epoch unconditionally instead of scanning). Per newly watched
  page-table page: one sorted-`Vec` insert, bounded by the distinct PTE pages the guest uses.
- During early boot, while Linux is *writing* page tables, the epoch moves constantly and the
  cache degenerates to the uncached walker — the same work as before, plus the watch overhead.
- `sfence.vma` now has a modelled effect, so any text claiming "no TLB / ordering NOP" is
  stale: `docs/dev/core-system-runtime.md` §2 and `hart/memory/mmu.rs`'s header are
  updated by this change; ADR 0004/0005 keep their historical wording and are superseded here.
- The H-track must widen the tag (stage/VMID), add HFENCE scoping, and make the G-stage watch
  set cover the second-stage PTE pages; the differential test must then run against a
  two-stage reference walker.
- **No performance claim is made in this ADR.** Hit rates and wall-clock deltas belong in
  `docs/performance/baseline.md` and only after the Linux UP/SMP gates measure them.

## Later note (2026-12-23, ADR 0015)
The TLB itself still serialises nothing and its design decisions above are unchanged. The
"`STATE_ABI` remains 1" sentence in Decision 5 was true when this ADR was written; the X1
profile (ADR 0015) later bumped `STATE_ABI` to 2 to carry `stimecmp`/`time` and the Zihpm
storage words. That bump is independent of the TLB: no TLB fact is serialised, and a restore
still starts with a cold TLB. "Existing checkpoints still restore" holds for ABI-2 checkpoints
only; ABI-1 checkpoints fail closed by version.
