// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! PERF-08 two-axis acceleration audit (ADR 0040): per-leaf equivalence, relaxed
//! checkpoint cadence-independence, and the debugger single-step path.

use machine::LEAF_SPECS;
use machine::{
    AccelLeaves, Accuracy, BoardSpec, Machine, PerfTier, SmpMachine, Speed, StepOutcome,
};

fn tiny_elf(entry: u64, code: &[u32]) -> Vec<u8> {
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut b = vec![0u8; (code_off as usize) + bytes.len()];
    b[0..4].copy_from_slice(b"\x7fELF");
    b[4] = 2;
    b[5] = 1;
    b[6] = 1;
    b[16..18].copy_from_slice(&2u16.to_le_bytes());
    b[18..20].copy_from_slice(&243u16.to_le_bytes());
    b[20..24].copy_from_slice(&1u32.to_le_bytes());
    b[24..32].copy_from_slice(&entry.to_le_bytes());
    b[32..40].copy_from_slice(&phoff.to_le_bytes());
    b[52..54].copy_from_slice(&64u16.to_le_bytes());
    b[54..56].copy_from_slice(&phentsize.to_le_bytes());
    b[56..58].copy_from_slice(&1u16.to_le_bytes());
    let ph = phoff as usize;
    b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
    b[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
    b[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
    b[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
    b[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
    b[ph + 32..ph + 40].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    b[ph + 40..ph + 48].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[(code_off as usize)..].copy_from_slice(&bytes);
    b
}

/// RAM load/store mix (`addi a0,0,1; slli a0,a0,31; addi a0,a0,0x100; addi t0,t0,1;
/// sw t0,0(a0); lw t0,0(a0); jal x0,-12`).
const MEM: &[u32] = &[
    0x0010_0513,
    0x01f5_1513,
    0x1005_0513,
    0x0012_8293,
    0x0055_2023,
    0x0005_2283,
    0xff5f_f06f,
];

/// `addi x5,x5,7; addi x6,x6,3; wfi; jal x0,-4` — deterministic prefix then tight idle loop.
const IDLE_GUEST: &[u32] = &[0x0072_8293, 0x0033_0313, 0x1050_0073, 0xffdf_f06f];

fn board(harts: u32) -> BoardSpec {
    BoardSpec::virt().with_harts(harts)
}

fn regs_snapshot(machine: &Machine) -> (u64, Vec<u64>, u64, u64) {
    let pc = machine.state().pc();
    let regs = (0..32)
        .map(|r| machine.state().read_x(isa::Reg::X(r)))
        .collect();
    (pc, regs, machine.steps(), machine.traps())
}

#[test]
fn leaf_registry_metadata_matches_two_axis_model() {
    let semantic = [
        "ram-page-cache",
        "irq-cache",
        "effects-fusion",
        "direct-memory",
        "hostsimd",
    ];
    let relaxed = ["wfi-idle-fast-forward", "parallel-batch"];
    let native_available = ["dbt"];
    let native_unavailable = ["intra-machine-mt"];
    for spec in LEAF_SPECS {
        if semantic.contains(&spec.name) {
            assert_eq!(spec.min_speed, Speed::Semantic, "{}", spec.name);
            assert!(spec.available && spec.flag.contains(spec.flag));
        } else if relaxed.contains(&spec.name) {
            assert_eq!(spec.min_speed, Speed::Relaxed, "{}", spec.name);
            assert!(spec.available);
        } else if native_available.contains(&spec.name) {
            assert_eq!(spec.min_speed, Speed::Native, "{}", spec.name);
            assert!(spec.available);
        } else {
            assert!(native_unavailable.contains(&spec.name), "{}", spec.name);
            assert_eq!(spec.min_speed, Speed::Native, "{}", spec.name);
            assert!(!spec.available, "{}", spec.name);
        }
    }
    assert_eq!(AccelLeaves::for_speed(Speed::Reference), AccelLeaves::NONE);
    assert_eq!(
        AccelLeaves::for_speed(Speed::Semantic),
        AccelLeaves::SEMANTIC
    );
    assert_eq!(AccelLeaves::for_speed(Speed::Relaxed), AccelLeaves::RELAXED);
    assert_eq!(AccelLeaves::for_speed(Speed::Native), AccelLeaves::NATIVE);
    assert_eq!(PerfTier::Default.leaves(), AccelLeaves::NONE);
    assert_eq!(PerfTier::Semantic.leaves(), AccelLeaves::SEMANTIC);
    assert_eq!(PerfTier::Fast.leaves(), AccelLeaves::RELAXED);
    assert!(Accuracy::Timing > Accuracy::Events);
    assert!(Accuracy::Events > Accuracy::State);
    assert!(Speed::Reference < Speed::Semantic);
    assert!(Speed::Semantic < Speed::Relaxed);
    assert!(Speed::Relaxed < Speed::Native);
    assert_eq!(
        AccelLeaves::RELAXED.without(AccelLeaves::WFI_IDLE),
        AccelLeaves::SEMANTIC.union(AccelLeaves::PARALLEL_BATCH)
    );
}

#[test]
fn semantic_and_relaxed_leaves_keep_checkpoint_bytes_identical() {
    let elf = tiny_elf(0x8000_0000, MEM);
    let run = |leaves: AccelLeaves| {
        let mut machine = Machine::new(&elf, &board(1)).expect("load");
        machine.set_accel_leaves(leaves);
        machine.run(50_000);
        machine.save_checkpoint().expect("checkpoint")
    };
    let reference = run(AccelLeaves::NONE);
    // Whole semantic and relaxed sets on a non-idle workload are byte-identical to reference.
    assert_eq!(run(AccelLeaves::SEMANTIC), reference);
    assert_eq!(run(AccelLeaves::RELAXED), reference);
    assert_eq!(run(AccelLeaves::NATIVE), reference);
    // Every individual leaf is accuracy-neutral on its own.
    for leaf in [
        AccelLeaves::RAM_PAGE_CACHE,
        AccelLeaves::IRQ_CACHE,
        AccelLeaves::EFFECTS_FUSION,
        AccelLeaves::DIRECT_MEMORY,
        AccelLeaves::HOST_SIMD,
    ] {
        assert_eq!(
            run(leaf),
            reference,
            "leaf {leaf:?} changed checkpoint bytes"
        );
    }
}

#[test]
fn relaxed_checkpoint_split_resume_matches_uninterrupted_state() {
    let elf = tiny_elf(0x8000_0000, IDLE_GUEST);
    let max_steps = 200_000u64;

    // Reference uninterrupted run.
    let mut reference = Machine::new(&elf, &board(1)).expect("load reference");
    let r_ref = reference.run(max_steps);
    assert_eq!(r_ref.steps, max_steps);
    assert_eq!(reference.state().read_x(isa::Reg::X(5)), 7);
    assert_eq!(reference.state().read_x(isa::Reg::X(6)), 3);

    // Relaxed uninterrupted run fast-forwards the idle loop but keeps architectural state.
    let mut relaxed = Machine::new(&elf, &board(1)).expect("load relaxed");
    relaxed.set_accel_leaves(AccelLeaves::RELAXED);
    let r_relaxed = relaxed.run(max_steps);
    assert_eq!(r_relaxed.steps, max_steps);
    let (pc_ref, regs_ref, _, traps_ref) = regs_snapshot(&reference);
    let (pc_rel, regs_rel, _, traps_rel) = regs_snapshot(&relaxed);
    assert_eq!(pc_ref, pc_rel);
    assert_eq!(regs_ref, regs_rel);
    assert_eq!(traps_ref, traps_rel);

    // Split at step 1000 (step loop never fast-forwards), save, restore, continue.
    let mut early = Machine::new(&elf, &board(1)).expect("load split");
    early.set_accel_leaves(AccelLeaves::RELAXED);
    for _ in 0..1000 {
        assert!(matches!(early.step(), StepOutcome::Retired));
    }
    assert_eq!(early.steps(), 1000);
    let snapshot = early.save_checkpoint().expect("relaxed checkpoint saved");
    let mut resumed = Machine::new(&elf, &board(1)).expect("load resumed");
    resumed.set_accel_leaves(AccelLeaves::RELAXED);
    resumed
        .restore_checkpoint(&snapshot)
        .expect("relaxed checkpoint restored");
    assert_eq!(resumed.steps(), 1000);
    let r_resumed = resumed.run(max_steps);
    assert_eq!(r_resumed.steps, max_steps);
    let (pc_res, regs_res, _, traps_res) = regs_snapshot(&resumed);
    assert_eq!(pc_res, pc_rel);
    assert_eq!(regs_res, regs_rel);
    assert_eq!(traps_res, traps_rel);

    // Cross-tier restore: the relaxed snapshot restores under reference and vice versa.
    let mut ref_restored = Machine::new(&elf, &board(1)).expect("load ref restored");
    ref_restored
        .restore_checkpoint(&snapshot)
        .expect("relaxed checkpoint restores under reference");
    assert_eq!(ref_restored.steps(), 1000);
    let ref_snapshot = {
        let mut m = Machine::new(&elf, &board(1)).expect("load ref split");
        for _ in 0..1000 {
            m.step();
        }
        m.save_checkpoint().expect("reference checkpoint")
    };
    let mut relaxed_restored = Machine::new(&elf, &board(1)).expect("load relaxed restored");
    relaxed_restored.set_accel_leaves(AccelLeaves::RELAXED);
    relaxed_restored
        .restore_checkpoint(&ref_snapshot)
        .expect("reference checkpoint restores under relaxed");
    assert_eq!(relaxed_restored.steps(), 1000);
}

#[test]
fn debugger_step_path_never_fast_forwards_under_relaxed() {
    let elf = tiny_elf(0x8000_0000, IDLE_GUEST);
    let mut reference = Machine::new(&elf, &board(1)).expect("load reference");
    let mut relaxed = Machine::new(&elf, &board(1)).expect("load relaxed");
    relaxed.set_accel_leaves(AccelLeaves::RELAXED);
    for _ in 0..10 {
        assert_eq!(reference.step(), StepOutcome::Retired);
        assert_eq!(relaxed.step(), StepOutcome::Retired);
    }
    assert_eq!(relaxed.steps(), 10, "single-step must not skip dispatches");
    assert_eq!(regs_snapshot(&reference), regs_snapshot(&relaxed));

    let mut smp_ref = SmpMachine::new(&elf, &board(2)).expect("load smp reference");
    let mut smp_rel = SmpMachine::new(&elf, &board(2)).expect("load smp relaxed");
    smp_rel.set_accel_leaves(AccelLeaves::RELAXED);
    for _ in 0..10 {
        assert_eq!(smp_ref.step_hart(0), Some(StepOutcome::Retired));
        assert_eq!(smp_rel.step_hart(0), Some(StepOutcome::Retired));
    }
    assert_eq!(smp_rel.steps(), 10);
    for hartid in 0..2 {
        let a = smp_ref.state(hartid).expect("ref hart");
        let b = smp_rel.state(hartid).expect("relaxed hart");
        assert_eq!(a.pc(), b.pc());
        for r in 0..32 {
            assert_eq!(
                a.read_x(isa::Reg::X(r)),
                b.read_x(isa::Reg::X(r)),
                "hart {hartid} x{r}"
            );
        }
    }
}

#[test]
fn smp_relaxed_checkpoint_roundtrip_and_continuation() {
    let elf = tiny_elf(0x8000_0000, IDLE_GUEST);
    let mut full = SmpMachine::new(&elf, &board(2)).expect("load smp full");
    full.set_accel_leaves(AccelLeaves::RELAXED);
    let r_full = full.run(100_000);
    assert_eq!(r_full.steps, 100_000);

    let mut early = SmpMachine::new(&elf, &board(2)).expect("load smp split");
    early.set_accel_leaves(AccelLeaves::RELAXED);
    for _ in 0..200 {
        assert_eq!(early.step(), StepOutcome::Retired);
    }
    let snapshot = early.save_checkpoint().expect("smp relaxed checkpoint");
    let mut resumed = SmpMachine::new(&elf, &board(2)).expect("load smp resumed");
    resumed.set_accel_leaves(AccelLeaves::RELAXED);
    resumed
        .restore_checkpoint(&snapshot)
        .expect("smp relaxed restore");
    let r_resumed = resumed.run(100_000);
    assert_eq!(r_resumed.steps, r_full.steps);
    for hartid in 0..2 {
        let a = full.state(hartid).expect("full hart");
        let b = resumed.state(hartid).expect("resumed hart");
        assert_eq!(a.pc(), b.pc());
        for r in 0..32 {
            assert_eq!(
                a.read_x(isa::Reg::X(r)),
                b.read_x(isa::Reg::X(r)),
                "hart {hartid} x{r}"
            );
        }
    }
}
