// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! L3 speed-over-determinism leaf: WFI/idle fast-forward.
//!
//! The leaf only runs for a hart whose derived detector observed the tight idle loop
//! `wfi; j wfi` (see `Hart::take_idle_wfi_loop`). It advances the platform clock in batches
//! over the skipped dispatches instead of executing the no-op loop body, stopping as soon as
//! any routed interrupt line becomes pending or the caller's step budget is exhausted.
//!
//! Relaxed properties (ADR 0027): platform tick sampling granularity, timer/RTC/PLIC
//! interrupt arrival latency within a batch, and host scheduling/step cadence. Guest
//! architectural state, memory, synchronous traps and test-exit results are unchanged for
//! executed instructions. Trace, timing and checkpoint APIs reject this tier.

use hart::{Bus, Hart};

use super::super::memory::Memory;

/// Dispatches advanced per batched platform tick during idle fast-forward.
pub(crate) const IDLE_TICK_CHUNK: u64 = 1024;
/// Maximum idle loop dispatches skipped in one single-hart `run` step.
pub(crate) const IDLE_MAX_SINGLE_STEPS: u64 = 8192;
/// Maximum full idle rounds skipped in one multi-hart `run` step.
pub(crate) const IDLE_MAX_SMP_ROUNDS: u64 = 512;

/// Single-hart idle fast-forward: skip an even number of `wfi; j` loop dispatches (jump +
/// WFI pairs) while advancing the platform clock in chunks until an enabled interrupt is
/// pending or `remaining` dispatches are consumed. Returns the skipped dispatch count.
pub(crate) fn fast_forward_single(memory: &mut Memory, hart: &Hart, remaining: u64) -> u64 {
    let target = (remaining & !1).min(IDLE_MAX_SINGLE_STEPS);
    let hartid = hart.hartid();
    if target < 2 || hart.pending_interrupt_with(memory.irq_lines(hartid), memory.time()) {
        return 0;
    }
    if memory.clock_ticks() == 0 {
        return target;
    }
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
/// advancing the batched platform clock. Returns the skipped dispatch count.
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
    let target = (remaining / round).min(IDLE_MAX_SMP_ROUNDS) * round;
    if memory.clock_ticks() == 0 {
        return target;
    }
    let chunk_unit = (IDLE_TICK_CHUNK / round).max(1) * round;
    let mut skipped = 0u64;
    while skipped < target {
        let chunk = (target - skipped).min(chunk_unit);
        memory.tick_dispatches(chunk);
        skipped += chunk;
        if wakeup(memory, harts) {
            break;
        }
    }
    skipped
}
