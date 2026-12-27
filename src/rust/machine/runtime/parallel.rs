// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! L3 host multi-threading leaf: independent-machine batch execution.
//!
//! Single-machine `SmpMachine` remains a cooperative deterministic scheduler: its harts
//! share one `Memory` and device set, so running them on host threads would require a new
//! coherence/device serialization model and would change guest-visible interleavings. This
//! leaf instead parallelizes *independent* `Machine` instances (separate boards, RAM and
//! devices), which is safe in ordinary safe Rust and keeps every machine's guest-visible
//! result identical to running it sequentially.
//!
//! The leaf is explicitly L3 (`PerfTier::Fast`): only `fast` spawns host threads; `default`
//! and `semantic` run the same jobs sequentially in input order. Each spawned machine gets
//! the caller's `fast` tier, so the existing L3 relaxed properties (batched tick cadence and
//! recognized WFI/idle fast-forward) apply per machine. Output order is the input order;
//! host scheduling across independent machines is not deterministic, which is the relaxed
//! L3 property. Trace/timing/checkpoint/debug surfaces remain rejected by the fast tier.

use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use super::machine::{Machine, MachineError, RunResult};

/// One independent ELF machine job for [`run_parallel`].
#[derive(Debug, Clone)]
pub struct ParallelJob {
    pub board: crate::BoardSpec,
    pub elf: Vec<u8>,
    pub max_steps: u64,
}

/// Typed failures from a parallel batch. Job index is the caller's input index.
#[derive(Debug)]
pub enum ParallelError {
    Machine { index: usize, error: MachineError },
    WorkerPanic,
}

impl fmt::Display for ParallelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Machine { index, error } => write!(f, "parallel job {index}: {error}"),
            Self::WorkerPanic => f.write_str("parallel worker panicked"),
        }
    }
}

impl std::error::Error for ParallelError {}

/// Run independent machines, preserving the input result order.
///
/// `threads` is capped to `jobs.len()`; `0` asks for the host available parallelism (falling
/// back to 1). Only `PerfTier::Fast` actually spawns host threads; lower tiers run
/// sequentially in the caller thread so default/L2 behaviour stays deterministic.
pub fn run_parallel(
    jobs: &[ParallelJob],
    tier: crate::PerfTier,
    threads: usize,
) -> Result<Vec<RunResult>, ParallelError> {
    let workers = if tier.is_fast() && jobs.len() > 1 {
        let requested = if threads == 0 {
            thread::available_parallelism().map_or(1, usize::from)
        } else {
            threads
        };
        requested.clamp(1, jobs.len())
    } else {
        1
    };
    if workers == 1 {
        let mut results = Vec::with_capacity(jobs.len());
        for (index, job) in jobs.iter().enumerate() {
            results
                .push(run_job(job, tier).map_err(|error| ParallelError::Machine { index, error })?);
        }
        return Ok(results);
    }
    let next = AtomicUsize::new(0);
    let batches = thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    local.push((index, run_job(job, tier)));
                }
                local
            }));
        }
        let mut joined = Vec::with_capacity(jobs.len());
        for handle in handles {
            match handle.join() {
                Ok(local) => joined.extend(local),
                Err(_) => return Err(ParallelError::WorkerPanic),
            }
        }
        Ok(joined)
    })?;
    let mut ordered: Vec<Option<Result<RunResult, MachineError>>> = Vec::with_capacity(jobs.len());
    ordered.resize_with(jobs.len(), || None);
    for (index, result) in batches {
        ordered[index] = Some(result);
    }
    ordered
        .into_iter()
        .enumerate()
        .map(|(index, result)| {
            result
                .expect("every job index is assigned once")
                .map_err(|error| ParallelError::Machine { index, error })
        })
        .collect()
}

fn run_job(job: &ParallelJob, tier: crate::PerfTier) -> Result<RunResult, MachineError> {
    let mut machine = Machine::new(&job.elf, &job.board)?;
    machine.set_perf_tier(tier);
    Ok(machine.run(job.max_steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BoardSpec;

    fn tiny_elf(entry: u64, code: &[u32]) -> Vec<u8> {
        let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
        let phoff = 64u64;
        let phentsize = 56u16;
        let code_off = phoff + u64::from(phentsize);
        let mut elf = vec![0u8; code_off as usize + bytes.len()];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2;
        elf[5] = 1;
        elf[6] = 1;
        elf[16..18].copy_from_slice(&2u16.to_le_bytes());
        elf[18..20].copy_from_slice(&243u16.to_le_bytes());
        elf[20..24].copy_from_slice(&1u32.to_le_bytes());
        elf[24..32].copy_from_slice(&entry.to_le_bytes());
        elf[32..40].copy_from_slice(&phoff.to_le_bytes());
        elf[52..54].copy_from_slice(&64u16.to_le_bytes());
        elf[54..56].copy_from_slice(&phentsize.to_le_bytes());
        elf[56..58].copy_from_slice(&1u16.to_le_bytes());
        let ph = phoff as usize;
        elf[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
        elf[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
        elf[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
        elf[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
        elf[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
        elf[ph + 32..ph + 40].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        elf[ph + 40..ph + 48].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        elf[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
        elf[code_off as usize..].copy_from_slice(&bytes);
        elf
    }

    const SPIN: &[u32] = &[0x0012_8293, 0xffdf_f06f];
    const WFI_IDLE: &[u32] = &[0x1050_0073, 0xffdf_f06f];

    #[test]
    fn parallel_batch_matches_sequential_order_and_results() {
        let jobs: Vec<ParallelJob> = (0..4)
            .map(|index| ParallelJob {
                board: BoardSpec::virt(),
                elf: tiny_elf(0x8000_0000, if index % 2 == 0 { SPIN } else { WFI_IDLE }),
                max_steps: 20_000,
            })
            .collect();
        let sequential: Vec<RunResult> = jobs
            .iter()
            .map(|job| run_job(job, crate::PerfTier::Fast).unwrap())
            .collect();
        let parallel = run_parallel(&jobs, crate::PerfTier::Fast, 4).unwrap();
        assert_eq!(parallel, sequential);
        let default = run_parallel(&jobs, crate::PerfTier::Default, 4).unwrap();
        assert_eq!(default.len(), jobs.len());
        assert!(default.iter().all(|result| result.steps == 20_000));
    }

    #[test]
    fn invalid_job_reports_its_input_index() {
        let mut jobs: Vec<ParallelJob> = (0..3)
            .map(|_| ParallelJob {
                board: BoardSpec::virt(),
                elf: tiny_elf(0x8000_0000, SPIN),
                max_steps: 100,
            })
            .collect();
        jobs[1].elf.clear();
        let error = run_parallel(&jobs, crate::PerfTier::Fast, 3).unwrap_err();
        assert!(matches!(error, ParallelError::Machine { index: 1, .. }));
        let error = run_parallel(&jobs, crate::PerfTier::Semantic, 3).unwrap_err();
        assert!(matches!(error, ParallelError::Machine { index: 1, .. }));
    }
}
