// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! L3 speed-over-determinism leaf: generalized WFI/idle-deadline fast-forward.
//!
//! The leaf runs only for harts whose derived detector observed the tight idle loop
//! `wfi; j wfi` (see `Hart::take_idle_wfi_loop`) or whose parked idle slot can be skipped
//! while other harts run. It advances the platform clock over the skipped dispatches
//! instead of executing the no-op loop body, stopping before the earliest ACLINT/RTC or
//! Sstc timer deadline, before any pending enabled interrupt, or at the caller's step
//! budget.
//!
//! Relaxed properties (ADR 0027): platform tick sampling granularity, timer/RTC/PLIC
//! interrupt arrival latency within a batch, and host scheduling/step cadence. Guest
//! architectural state, memory, synchronous traps and test-exit results are unchanged for
//! executed instructions. Trace, timing and checkpoint APIs reject this tier.

use hart::{Bus, Hart};

use super::super::memory::Memory;

/// Dispatches advanced per batched platform tick when no deadline clamp is safe.
pub(crate) const IDLE_TICK_CHUNK: u64 = 1024;

/// Raw ticks until the earliest clocked or timer event across the supplied harts.
fn next_event_raw(memory: &Memory, harts: &[Hart]) -> Option<u64> {
    let mut best = memory.raw_ticks_until_clock_event();
    for hart in harts {
        if let Some(raw) = hart.raw_ticks_until_timer_event() {
            best = Some(best.map_or(raw, |current| current.min(raw)));
        }
    }
    best
}

/// Number of full dispatches that may be skipped while keeping timer lines unchanged.
fn safe_dispatches_before(raw: Option<u64>, clock_ticks: u64) -> u64 {
    match raw {
        None => u64::MAX,
        Some(0) => 0,
        Some(raw) => raw.div_ceil(clock_ticks).saturating_sub(1),
    }
}

/// Single-hart idle fast-forward: skip an even number of `wfi; j` loop dispatches (jump +
/// WFI pairs) while advancing the platform clock until an enabled interrupt is pending, a
/// timer deadline would change, or `remaining` dispatches are consumed. Returns the skipped
/// dispatch count.
pub(crate) fn fast_forward_single(memory: &mut Memory, hart: &Hart, remaining: u64) -> u64 {
    let target = remaining & !1;
    let hartid = hart.hartid();
    if target < 2 || hart.pending_interrupt_with(memory.irq_lines(hartid), memory.time()) {
        return 0;
    }
    if memory.clock_ticks() == 0 {
        return target;
    }
    let clock_ticks = memory.clock_ticks();
    if let Some(raw) = next_event_raw(memory, std::slice::from_ref(hart)) {
        let deadline = safe_dispatches_before(Some(raw), clock_ticks);
        let capped = target.min(deadline) & !1;
        if capped == 0 {
            return 0;
        }
        memory.tick_dispatches(capped);
        return capped;
    }
    if memory.idle_batch_safe() {
        memory.tick_dispatches(target);
        return target;
    }
    // External wake sources (host backends/accelerators) keep the bounded batched schedule
    // so an asynchronous wakeup is observed within one chunk.
    let mut skipped = 0u64;
    while skipped < target {
        let chunk = (target - skipped).min(IDLE_TICK_CHUNK & !1);
        memory.tick_dispatches(chunk);
        skipped += chunk;
        if hart.pending_interrupt_with(memory.irq_lines(hartid), memory.time()) {
            break;
        }
    }
    skipped
}

/// Multi-hart idle fast-forward: when every hart is parked at the resume pc of its own
/// tight `wfi; j` loop, skip full `2 * harts` rounds (one jump + one WFI per hart) while
/// advancing the batched platform clock up to the earliest deadline. Returns the skipped
/// dispatch count.
pub(crate) fn fast_forward_smp(memory: &mut Memory, harts: &[Hart], remaining: u64) -> u64 {
    let round = 2 * harts.len() as u64;
    if round == 0 || remaining < round {
        return 0;
    }
    if harts.iter().any(|hart| hart.idle_wfi_resume_pc().is_none()) {
        return 0;
    }
    let wakeup = |memory: &Memory, harts: &[Hart]| {
        let time = memory.time();
        harts
            .iter()
            .enumerate()
            .any(|(index, hart)| hart.pending_interrupt_with(memory.irq_lines(index as u32), time))
    };
    if wakeup(memory, harts) {
        return 0;
    }
    let possible = (remaining / round) * round;
    if memory.clock_ticks() == 0 {
        return possible;
    }
    let clock_ticks = memory.clock_ticks();
    let raw = next_event_raw(memory, harts);
    let target = if let Some(raw) = raw {
        let safe = safe_dispatches_before(Some(raw), clock_ticks);
        possible.min((safe / round) * round)
    } else if memory.idle_batch_safe() {
        possible
    } else {
        let chunk_unit = (IDLE_TICK_CHUNK / round).max(1) * round;
        let mut skipped = 0u64;
        while skipped < possible {
            let chunk = (possible - skipped).min(chunk_unit);
            memory.tick_dispatches(chunk);
            skipped += chunk;
            if wakeup(memory, harts) {
                break;
            }
        }
        return skipped;
    };
    if target < round {
        return 0;
    }
    memory.tick_dispatches(target);
    target
}
