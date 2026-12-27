// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! ACC-04 GPU SIMT domain integration: board/CLI geometry, shared-RAM DMA through the
//! two-phase pump, deterministic event trace/replay, CPU trace invariance, shared-memory
//! faults, register surface and versioned checkpoint split/restore with cross-board and
//! cross-profile rejection.

use hart::Bus;
use ir::event::DomainKind;
use machine::board::{VIRT_SIMT_BASE, VIRT_SIMT_SIZE};
use machine::{BoardError, BoardSpec, Machine, Memory, StepOutcome};
use simt::{
    Command, KERNEL_COUNT, QUEUE_DEPTH, REG_ABI_VERSION, REG_COMPLETED, REG_CYCLES, REG_ERR_CODE,
    REG_FENCES, REG_ISSUED, REG_KERNELS, REG_LANES, REG_Q_ARG0, REG_Q_ARG1, REG_Q_ARG2, REG_Q_ARG3,
    REG_Q_ARG4, REG_Q_DEPTH, REG_Q_KIND, REG_Q_PUSH, REG_SHARED_SIZE, REG_STATUS, REG_WARPS,
    SIMT_DMA_ID, WARP_LANES, WARPS, WORKLOAD_EXPECTED_CHECKSUM, WORKLOAD_NAME, WORKLOAD_OUT,
    WORKLOAD_X, WORKLOAD_Y, fnv1a64, golden_workload, workload_commands,
};

const X_ADDR: u64 = 0x8000_1000;
const Y_ADDR: u64 = 0x8000_2000;
const OUT_ADDR: u64 = 0x8000_3000;

fn tiny_elf(entry: u64, code: &[u8]) -> Vec<u8> {
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut b = vec![0u8; (code_off as usize) + code.len()];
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
    b[ph + 32..ph + 40].copy_from_slice(&(code.len() as u64).to_le_bytes());
    b[ph + 40..ph + 48].copy_from_slice(&(code.len() as u64).to_le_bytes());
    b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[(code_off as usize)..].copy_from_slice(code);
    b
}

fn spin_elf() -> Vec<u8> {
    tiny_elf(0x8000_0000, &0x0000_006fu32.to_le_bytes())
}

fn load_inputs(memory: &mut Memory) {
    let mut x = Vec::new();
    let mut y = Vec::new();
    for lane in 0..8 {
        x.extend_from_slice(&WORKLOAD_X[lane].to_le_bytes());
        y.extend_from_slice(&WORKLOAD_Y[lane].to_le_bytes());
    }
    memory.load_bytes(X_ADDR, &x).unwrap();
    memory.load_bytes(Y_ADDR, &y).unwrap();
}

fn write_reg(memory: &mut Memory, reg: u64, value: u32) {
    memory
        .write(VIRT_SIMT_BASE + reg, 4, u64::from(value))
        .unwrap();
}

fn read_reg(memory: &mut Memory, reg: u64) -> u32 {
    memory.read(VIRT_SIMT_BASE + reg, 4).unwrap() as u32
}

fn push_command(memory: &mut Memory, command: &Command) {
    macro_rules! set {
        ($arg:expr, $value:expr) => {
            write_reg(memory, $arg, $value)
        };
    }
    match command {
        Command::DmaIn {
            shared,
            shared_offset,
            len,
        } => {
            set!(REG_Q_KIND, 1);
            set!(REG_Q_ARG0, *shared as u32);
            set!(REG_Q_ARG1, (*shared >> 32) as u32);
            set!(REG_Q_ARG2, *shared_offset);
            set!(REG_Q_ARG3, *len);
            set!(REG_Q_ARG4, 0);
        }
        Command::DmaOut {
            shared_offset,
            shared,
            len,
        } => {
            set!(REG_Q_KIND, 2);
            set!(REG_Q_ARG0, *shared as u32);
            set!(REG_Q_ARG1, (*shared >> 32) as u32);
            set!(REG_Q_ARG2, *shared_offset);
            set!(REG_Q_ARG3, *len);
            set!(REG_Q_ARG4, 0);
        }
        Command::Run {
            kernel,
            x_offset,
            y_offset,
            out_offset,
        } => {
            set!(REG_Q_KIND, 3);
            set!(REG_Q_ARG0, *kernel);
            set!(REG_Q_ARG1, *x_offset);
            set!(REG_Q_ARG2, *y_offset);
            set!(REG_Q_ARG3, *out_offset);
            set!(REG_Q_ARG4, 0);
        }
        Command::Fence { target } => {
            set!(REG_Q_KIND, 4);
            set!(REG_Q_ARG0, *target as u32);
            set!(REG_Q_ARG1, (*target >> 32) as u32);
            set!(REG_Q_ARG2, 0);
            set!(REG_Q_ARG3, 0);
            set!(REG_Q_ARG4, 0);
        }
    }
    write_reg(memory, REG_Q_PUSH, 1);
}

fn queue_workload(memory: &mut Memory) {
    for command in workload_commands(X_ADDR, Y_ADDR, OUT_ADDR) {
        push_command(memory, &command);
    }
}

fn read_output(memory: &Memory) -> [u32; 9] {
    let mut bytes = [0u8; 36];
    memory.ram_read(OUT_ADDR, &mut bytes).unwrap();
    let mut out = [0u32; 9];
    for (index, value) in out.iter_mut().enumerate() {
        *value = u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap());
    }
    out
}

#[test]
fn board_and_memory_surface_bind_simt_geometry_and_mmio() {
    let board = BoardSpec::virt_simt();
    board.validate().unwrap();
    assert_eq!(board.name, "virt-simt");
    let simt = board.simt.expect("virt-simt carries SIMT geometry");
    assert_eq!(simt.base, VIRT_SIMT_BASE);
    assert_eq!(simt.size, VIRT_SIMT_SIZE);
    assert_eq!(simt.shared_bytes, simt::DEFAULT_SHARED_BYTES);
    assert_eq!(BoardSpec::by_name("virt-simt").unwrap(), board);
    assert_eq!(board.default_profile, BoardSpec::virt().default_profile);
    assert!(board.accel.is_none());

    // Overlap and bad geometry fail closed at board validation.
    let mut bad = BoardSpec::virt_simt();
    bad.simt = Some(machine::board::SimtBoardSpec {
        base: board.ram[0].base,
        size: 0x1000,
        shared_bytes: 0x1000,
    });
    assert!(matches!(
        bad.validate(),
        Err(BoardError::DeviceOverlapRam { .. })
    ));
    let mut bad = BoardSpec::virt_simt();
    bad.simt = Some(machine::board::SimtBoardSpec {
        base: VIRT_SIMT_BASE,
        size: 0x1000,
        shared_bytes: 3,
    });
    assert!(matches!(
        bad.validate(),
        Err(BoardError::InvalidDeviceGeometry { .. })
    ));
    let mut bad = BoardSpec::virt_simt();
    bad.accel = Some(machine::board::AccelBoardSpec {
        base: VIRT_SIMT_BASE,
        size: 0x1000,
        tcm_bytes: 0x1000,
    });
    assert!(matches!(
        bad.validate(),
        Err(BoardError::InvalidDeviceGeometry { .. })
    ));

    let mut memory = Memory::new(&board).unwrap();
    assert_eq!(
        read_reg(&mut memory, REG_ABI_VERSION),
        simt::SIMT_ABI_VERSION
    );
    assert_eq!(read_reg(&mut memory, REG_SHARED_SIZE), 4096);
    assert_eq!(read_reg(&mut memory, REG_WARPS), WARPS);
    assert_eq!(read_reg(&mut memory, REG_LANES), WARP_LANES as u32);
    assert_eq!(read_reg(&mut memory, REG_KERNELS), KERNEL_COUNT);
    assert_eq!(read_reg(&mut memory, REG_Q_DEPTH), 0);
    // Wrong width/offset fail closed as BadAccess.
    assert!(memory.read(VIRT_SIMT_BASE, 8).is_err());
    assert!(memory.read(VIRT_SIMT_BASE + 3, 4).is_err());
    assert!(memory.write(VIRT_SIMT_BASE + 0x100, 4, 1).is_err());
    // The frozen virt and virt-accel boards have no SIMT window at this address.
    for plain_board in [BoardSpec::virt(), BoardSpec::virt_accel()] {
        let mut plain = Memory::new(&plain_board).unwrap();
        assert!(plain.read(VIRT_SIMT_BASE, 4).is_err());
        assert!(plain.write(VIRT_SIMT_BASE, 4, 1).is_err());
    }
    assert_eq!(QUEUE_DEPTH, 8);
    assert_eq!(SIMT_DMA_ID, 1);
}

#[test]
fn workload_runs_through_mmio_dma_and_matches_golden_checksum() {
    let board = BoardSpec::virt_simt();
    let mut memory = Memory::new(&board).unwrap();
    load_inputs(&mut memory);
    queue_workload(&mut memory);
    assert_eq!(read_reg(&mut memory, REG_ISSUED), 6);
    assert_eq!(read_reg(&mut memory, REG_Q_DEPTH), 6);
    assert_eq!(read_reg(&mut memory, REG_COMPLETED), 0);
    // No command executes until the scheduler ticks the SIMT quantum.
    assert_eq!(read_output(&memory), [0; 9]);
    for _ in 0..6 {
        memory.tick();
    }
    assert_eq!(read_reg(&mut memory, REG_ISSUED), 6);
    assert_eq!(read_reg(&mut memory, REG_COMPLETED), 6);
    assert_eq!(read_reg(&mut memory, REG_FENCES), 1);
    assert_eq!(read_reg(&mut memory, REG_Q_DEPTH), 0);
    assert_eq!(read_reg(&mut memory, REG_ERR_CODE), 0);
    let status = read_reg(&mut memory, REG_STATUS);
    assert_eq!(status & simt::STATUS_DONE, simt::STATUS_DONE);
    assert_eq!(status & simt::STATUS_BUSY, 0);
    assert_eq!(status & simt::STATUS_ERROR, 0);
    assert_eq!(read_output(&memory), WORKLOAD_OUT);
    let mut out_bytes = [0u8; 36];
    memory.ram_read(OUT_ADDR, &mut out_bytes).unwrap();
    assert_eq!(fnv1a64(&out_bytes), WORKLOAD_EXPECTED_CHECKSUM);
    let (_, golden) = golden_workload(&WORKLOAD_X, &WORKLOAD_Y);
    assert_eq!(golden, WORKLOAD_EXPECTED_CHECKSUM);
    assert_eq!(WORKLOAD_NAME, "simt_warp8");

    // Status W1C clears DONE; reset clears timeline and shared memory.
    write_reg(&mut memory, REG_STATUS, simt::STATUS_DONE);
    assert_eq!(read_reg(&mut memory, REG_STATUS) & simt::STATUS_DONE, 0);
    write_reg(&mut memory, REG_Q_KIND, 3);
    write_reg(&mut memory, REG_Q_ARG0, 1);
    write_reg(&mut memory, REG_Q_ARG1, 0);
    write_reg(&mut memory, REG_Q_ARG2, 32);
    // An out-of-range output window fails closed and latches ERROR.
    write_reg(&mut memory, REG_Q_ARG3, 0xfff0);
    write_reg(&mut memory, REG_Q_PUSH, 1);
    assert_eq!(
        read_reg(&mut memory, REG_ERR_CODE),
        simt::SimtError::SharedOutOfRange.code()
    );
    assert_eq!(
        read_reg(&mut memory, REG_STATUS) & simt::STATUS_ERROR,
        simt::STATUS_ERROR
    );
    write_reg(&mut memory, simt::REG_CTRL, simt::CTRL_RESET);
    assert_eq!(read_reg(&mut memory, REG_ERR_CODE), 0);
    assert_eq!(read_reg(&mut memory, REG_CYCLES), 0);
}

#[test]
fn shared_trace_events_replay_identically_and_keep_cpu_events_unchanged() {
    let elf = spin_elf();
    let run = |observed: bool| {
        let board = BoardSpec::virt_simt();
        let mut machine = Machine::new(&elf, &board).unwrap();
        load_inputs(machine.memory_mut());
        queue_workload(machine.memory_mut());
        let mut trace = ir::EventTrace::new();
        if observed {
            let result = machine.run_observed(8, &mut trace);
            assert_eq!(result.steps, 8);
        } else {
            let result = machine.run(8);
            assert_eq!(result.steps, 8);
        }
        let output = read_output(machine.memory());
        let events = trace.into_events();
        (output, events, machine.save_checkpoint().unwrap())
    };
    let (out_a, events_a, state_a) = run(true);
    let (out_b, events_b, state_b) = run(true);
    assert_eq!(out_a, WORKLOAD_OUT);
    assert_eq!(out_b, WORKLOAD_OUT);
    assert_eq!(events_a, events_b);
    assert_eq!(state_a, state_b);

    let simt_events: Vec<_> = events_a
        .iter()
        .filter(|event| event.domain().kind == DomainKind::Accelerator)
        .collect();
    // 6 commits + 2 DMA loads + 1 DMA store + 2 runs x (2 loads + 1 store).
    assert_eq!(simt_events.len(), 15);
    assert!(
        simt_events
            .iter()
            .all(|event| event.domain() == ir::DomainTag::accelerator(SIMT_DMA_ID))
    );
    assert!(simt_events
        .iter()
        .any(|event| matches!(event, ir::event::Event::Access(a) if a.kind == ir::event::AccessKind::Load && !a.attrs.device)));
    assert!(simt_events
        .iter()
        .any(|event| matches!(event, ir::event::Event::Access(a) if a.kind == ir::event::AccessKind::Store && !a.attrs.device)));
    assert!(simt_events
        .iter()
        .any(|event| matches!(event, ir::event::Event::Access(a) if a.kind == ir::event::AccessKind::Store && a.attrs.device)));
    assert_eq!(
        simt_events
            .iter()
            .filter(|event| matches!(event, ir::event::Event::Commit(_)))
            .count(),
        6
    );

    // CPU-only trace on the frozen virt board is identical to the Hart-domain subset.
    let mut plain = Machine::new(&elf, &BoardSpec::virt()).unwrap();
    let mut hart_trace = ir::EventTrace::new();
    plain.run_observed(8, &mut hart_trace);
    let mixed_hart: Vec<_> = events_a
        .iter()
        .filter(|event| event.domain().kind == DomainKind::Hart)
        .cloned()
        .collect();
    assert_eq!(mixed_hart, hart_trace.into_events());
}

#[test]
fn semantic_tier_simt_matches_default_events_and_checkpoint() {
    let elf = spin_elf();
    let run = |tier: machine::PerfTier| {
        let board = BoardSpec::virt_simt();
        let mut machine = Machine::new(&elf, &board).unwrap();
        machine.set_perf_tier(tier);
        load_inputs(machine.memory_mut());
        queue_workload(machine.memory_mut());
        let mut trace = ir::EventTrace::new();
        let result = machine.run_observed(8, &mut trace);
        assert_eq!(result.steps, 8);
        (
            read_output(machine.memory()),
            trace.into_events(),
            machine.save_checkpoint().unwrap(),
        )
    };
    let (out_default, events_default, ckpt_default) = run(machine::PerfTier::Default);
    let (out_semantic, events_semantic, ckpt_semantic) = run(machine::PerfTier::Semantic);
    assert_eq!(out_default, WORKLOAD_OUT);
    assert_eq!(out_semantic, out_default);
    assert_eq!(events_semantic, events_default);
    assert_eq!(ckpt_semantic, ckpt_default);
}

#[test]
fn checkpoint_split_resume_matches_uninterrupted_and_rejects_cross_board() {
    let elf = spin_elf();
    let board = BoardSpec::virt_simt();
    let setup = |machine: &mut Machine| {
        load_inputs(machine.memory_mut());
        queue_workload(machine.memory_mut());
    };
    let mut full = Machine::new(&elf, &board).unwrap();
    setup(&mut full);
    for _ in 0..8 {
        assert_eq!(full.step(), StepOutcome::Retired);
    }
    let final_bytes = full.save_checkpoint().unwrap();
    assert_eq!(read_output(full.memory()), WORKLOAD_OUT);

    let mut split = Machine::new(&elf, &board).unwrap();
    setup(&mut split);
    for _ in 0..2 {
        assert_eq!(split.step(), StepOutcome::Retired);
    }
    assert_eq!(read_reg(split.memory_mut(), REG_COMPLETED), 2);
    assert_eq!(read_reg(split.memory_mut(), REG_Q_DEPTH), 4);
    let mid = split.save_checkpoint().unwrap();

    let mut resumed = Machine::new(&elf, &board).unwrap();
    resumed.restore_checkpoint(&mid).unwrap();
    assert_eq!(read_reg(resumed.memory_mut(), REG_COMPLETED), 2);
    assert_eq!(read_reg(resumed.memory_mut(), REG_Q_DEPTH), 4);
    assert_eq!(read_reg(resumed.memory_mut(), REG_FENCES), 0);
    for _ in 0..6 {
        assert_eq!(resumed.step(), StepOutcome::Retired);
    }
    assert_eq!(read_output(resumed.memory()), WORKLOAD_OUT);
    assert_eq!(read_reg(resumed.memory_mut(), REG_COMPLETED), 6);
    assert_eq!(resumed.save_checkpoint().unwrap(), final_bytes);

    // Cross-board restore fails closed in both directions, including against the
    // accelerator board whose mailbox is adjacent in the same gap.
    for other_board in [BoardSpec::virt(), BoardSpec::virt_accel()] {
        let mut plain = Machine::new(&elf, &other_board).unwrap();
        assert!(plain.restore_checkpoint(&mid).is_err());
        let plain_bytes = plain.save_checkpoint().unwrap();
        let mut target = Machine::new(&elf, &board).unwrap();
        assert!(target.restore_checkpoint(&plain_bytes).is_err());
        // Failed restores leave the target untouched.
        assert_eq!(read_reg(target.memory_mut(), REG_ISSUED), 0);
        assert_eq!(read_output(target.memory()), [0; 9]);
    }

    // Cross-profile restore fails closed even on the same board.
    let sstc = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
    let mut other_profile = Machine::with_profile(&elf, sstc, &board).unwrap();
    assert!(other_profile.restore_checkpoint(&mid).is_err());
    assert_eq!(read_reg(other_profile.memory_mut(), REG_ISSUED), 0);
}
