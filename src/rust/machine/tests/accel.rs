// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! ACC-01/ACC-02 accelerator-domain integration: board/CLI geometry, shared-RAM DMA
//! through the two-phase pump, deterministic event trace/replay, CPU trace invariance,
//! TCM faults, matrix register surface and versioned checkpoint split/restore with
//! cross-board rejection.

use accel::{
    ACCEL_DMA_ID, AluOp, Command, MAX_LANES, QUEUE_DEPTH, REG_ABI_VERSION, REG_COMPLETED,
    REG_CYCLES, REG_ERR_CODE, REG_FENCES, REG_ISSUED, REG_MAX_LANES, REG_Q_ARG0, REG_Q_ARG1,
    REG_Q_ARG2, REG_Q_ARG3, REG_Q_ARG4, REG_Q_DEPTH, REG_Q_KIND, REG_Q_PUSH, REG_STATUS,
    REG_TCM_SIZE, WORKLOAD_A, WORKLOAD_B, WORKLOAD_EXPECTED_CHECKSUM, WORKLOAD_NAME, WORKLOAD_OUT,
    fnv1a64, golden_workload, workload_commands,
};
use hart::Bus;
use ir::event::DomainKind;
use machine::board::{VIRT_ACCEL_BASE, VIRT_ACCEL_SIZE};
use machine::{BoardError, BoardSpec, Machine, Memory, StepOutcome};

const A_ADDR: u64 = 0x8000_1000;
const B_ADDR: u64 = 0x8000_2000;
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
    let mut a = Vec::new();
    let mut b = Vec::new();
    for lane in 0..8 {
        a.extend_from_slice(&WORKLOAD_A[lane].to_le_bytes());
        b.extend_from_slice(&WORKLOAD_B[lane].to_le_bytes());
    }
    memory.load_bytes(A_ADDR, &a).unwrap();
    memory.load_bytes(B_ADDR, &b).unwrap();
}

fn write_reg(memory: &mut Memory, reg: u64, value: u32) {
    memory
        .write(VIRT_ACCEL_BASE + reg, 4, u64::from(value))
        .unwrap();
}

fn read_reg(memory: &mut Memory, reg: u64) -> u32 {
    memory.read(VIRT_ACCEL_BASE + reg, 4).unwrap() as u32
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
            tcm,
            tcm_offset,
            len,
        } => {
            set!(REG_Q_KIND, 1);
            set!(REG_Q_ARG0, *shared as u32);
            set!(REG_Q_ARG1, (*shared >> 32) as u32);
            set!(REG_Q_ARG2, *tcm_offset);
            set!(REG_Q_ARG3, *len);
            set!(REG_Q_ARG4, tcm.index() as u32);
        }
        Command::DmaOut {
            shared,
            tcm,
            tcm_offset,
            len,
        } => {
            set!(REG_Q_KIND, 2);
            set!(REG_Q_ARG0, *shared as u32);
            set!(REG_Q_ARG1, (*shared >> 32) as u32);
            set!(REG_Q_ARG2, *tcm_offset);
            set!(REG_Q_ARG3, *len);
            set!(REG_Q_ARG4, tcm.index() as u32);
        }
        Command::VecMac {
            a_tcm_offset,
            b_tcm_offset,
            out_tcm_offset,
            op,
            lanes,
        } => {
            set!(REG_Q_KIND, 3);
            set!(REG_Q_ARG0, *a_tcm_offset);
            set!(REG_Q_ARG1, *b_tcm_offset);
            set!(REG_Q_ARG2, *out_tcm_offset);
            set!(REG_Q_ARG3, op.tag());
            set!(REG_Q_ARG4, *lanes);
        }
        Command::MatLoad {
            tile,
            dtcm_offset,
            stride,
        } => {
            set!(REG_Q_KIND, accel::KIND_MAT_LOAD);
            set!(REG_Q_ARG0, *tile);
            set!(REG_Q_ARG1, *dtcm_offset);
            set!(REG_Q_ARG2, *stride);
            set!(REG_Q_ARG3, 0);
            set!(REG_Q_ARG4, 0);
        }
        Command::MatStore {
            tile,
            dtcm_offset,
            stride,
        } => {
            set!(REG_Q_KIND, accel::KIND_MAT_STORE);
            set!(REG_Q_ARG0, *tile);
            set!(REG_Q_ARG1, *dtcm_offset);
            set!(REG_Q_ARG2, *stride);
            set!(REG_Q_ARG3, 0);
            set!(REG_Q_ARG4, 0);
        }
        Command::MatMul { a, b, c, flags } => {
            set!(REG_Q_KIND, accel::KIND_MAT_MUL);
            set!(REG_Q_ARG0, *a);
            set!(REG_Q_ARG1, *b);
            set!(REG_Q_ARG2, *c);
            set!(REG_Q_ARG3, *flags);
            set!(REG_Q_ARG4, 0);
        }
        Command::MatTranspose { src, dst } => {
            set!(REG_Q_KIND, accel::KIND_MAT_TRANSPOSE);
            set!(REG_Q_ARG0, *src);
            set!(REG_Q_ARG1, *dst);
            set!(REG_Q_ARG2, 0);
            set!(REG_Q_ARG3, 0);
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
    for command in workload_commands(A_ADDR, B_ADDR, OUT_ADDR) {
        push_command(memory, &command);
    }
}

fn read_output(memory: &Memory) -> [u32; 8] {
    let mut bytes = [0u8; 32];
    memory.ram_read(OUT_ADDR, &mut bytes).unwrap();
    let mut out = [0u32; 8];
    for lane in 0..8 {
        out[lane] = u32::from_le_bytes(bytes[lane * 4..lane * 4 + 4].try_into().unwrap());
    }
    out
}

#[test]
fn board_and_memory_surface_bind_accel_geometry_and_mmio() {
    let board = BoardSpec::virt_accel();
    board.validate().unwrap();
    assert_eq!(board.name, "virt-accel");
    let accel = board
        .accel
        .expect("virt-accel carries accelerator geometry");
    assert_eq!(accel.base, VIRT_ACCEL_BASE);
    assert_eq!(accel.size, VIRT_ACCEL_SIZE);
    assert_eq!(accel.tcm_bytes, accel::DEFAULT_TCM_BYTES);
    assert_eq!(BoardSpec::by_name("virt-accel").unwrap(), board);
    assert_eq!(board.default_profile, BoardSpec::virt().default_profile);

    // Overlap and bad geometry fail closed at board validation.
    let mut bad = BoardSpec::virt_accel();
    bad.accel = Some(machine::board::AccelBoardSpec {
        base: board.ram[0].base,
        size: 0x1000,
        tcm_bytes: 0x1000,
    });
    assert!(matches!(
        bad.validate(),
        Err(BoardError::DeviceOverlapRam { .. })
    ));
    let mut bad = BoardSpec::virt_accel();
    bad.accel = Some(machine::board::AccelBoardSpec {
        base: VIRT_ACCEL_BASE,
        size: 0x1000,
        tcm_bytes: 3,
    });
    assert!(matches!(
        bad.validate(),
        Err(BoardError::InvalidDeviceGeometry { .. })
    ));

    let mut memory = Memory::new(&board).unwrap();
    assert_eq!(
        read_reg(&mut memory, REG_ABI_VERSION),
        accel::ACCEL_ABI_VERSION
    );
    assert_eq!(read_reg(&mut memory, REG_TCM_SIZE), 4096);
    assert_eq!(read_reg(&mut memory, REG_MAX_LANES), MAX_LANES);
    assert_eq!(read_reg(&mut memory, REG_Q_DEPTH), 0);
    assert_eq!(
        read_reg(&mut memory, accel::REG_MATRIX_TILES),
        accel::MATRIX_TILES as u32
    );
    assert_eq!(
        read_reg(&mut memory, accel::REG_MATRIX_MAX_DIM),
        accel::MAX_MATRIX_DIM
    );
    assert_eq!(
        read_reg(&mut memory, accel::REG_MATRIX_ABI_VERSION),
        accel::MATRIX_ABI_VERSION
    );
    assert_eq!(read_reg(&mut memory, accel::REG_MATRIX_CONFIGURED), 0);
    // Wrong width/offset fail closed as BadAccess.
    assert!(memory.read(VIRT_ACCEL_BASE, 8).is_err());
    assert!(memory.read(VIRT_ACCEL_BASE + 3, 4).is_err());
    assert!(memory.write(VIRT_ACCEL_BASE + 0x100, 4, 1).is_err());
    // The frozen virt board has no accelerator window at this address.
    let mut plain = Memory::new(&BoardSpec::virt()).unwrap();
    assert!(plain.read(VIRT_ACCEL_BASE, 4).is_err());
    assert!(plain.write(VIRT_ACCEL_BASE, 4, 1).is_err());
    assert_eq!(QUEUE_DEPTH, 8);
    assert_eq!(ACCEL_DMA_ID, 0);
}

#[test]
fn workload_runs_through_mmio_dma_and_matches_golden_checksum() {
    let board = BoardSpec::virt_accel();
    let mut memory = Memory::new(&board).unwrap();
    load_inputs(&mut memory);
    queue_workload(&mut memory);
    assert_eq!(read_reg(&mut memory, REG_ISSUED), 5);
    assert_eq!(read_reg(&mut memory, REG_Q_DEPTH), 5);
    assert_eq!(read_reg(&mut memory, REG_COMPLETED), 0);
    // No command executes until the scheduler ticks the accelerator quantum.
    assert_eq!(read_output(&memory), [0; 8]);
    for _ in 0..5 {
        memory.tick();
    }
    assert_eq!(read_reg(&mut memory, REG_ISSUED), 5);
    assert_eq!(read_reg(&mut memory, REG_COMPLETED), 5);
    assert_eq!(read_reg(&mut memory, REG_FENCES), 1);
    assert_eq!(read_reg(&mut memory, REG_Q_DEPTH), 0);
    assert_eq!(read_reg(&mut memory, REG_ERR_CODE), 0);
    let status = read_reg(&mut memory, REG_STATUS);
    assert_eq!(status & accel::STATUS_DONE, accel::STATUS_DONE);
    assert_eq!(status & accel::STATUS_BUSY, 0);
    assert_eq!(status & accel::STATUS_ERROR, 0);
    assert_eq!(read_output(&memory), WORKLOAD_OUT);
    let mut out_bytes = [0u8; 32];
    memory.ram_read(OUT_ADDR, &mut out_bytes).unwrap();
    assert_eq!(fnv1a64(&out_bytes), WORKLOAD_EXPECTED_CHECKSUM);
    let (_, golden) = golden_workload(&WORKLOAD_A, &WORKLOAD_B);
    assert_eq!(golden, WORKLOAD_EXPECTED_CHECKSUM);
    assert_eq!(WORKLOAD_NAME, "npu_mac8");

    // Status W1C clears DONE; reset clears timeline and TCM state.
    write_reg(&mut memory, REG_STATUS, accel::STATUS_DONE);
    assert_eq!(read_reg(&mut memory, REG_STATUS) & accel::STATUS_DONE, 0);
    write_reg(&mut memory, REG_Q_KIND, 3);
    write_reg(&mut memory, REG_Q_ARG3, AluOp::Mac.tag());
    write_reg(&mut memory, REG_Q_ARG4, 8);
    // An out-of-range TCM offset fails closed and latches ERROR.
    write_reg(&mut memory, REG_Q_ARG2, 0xfff0);
    write_reg(&mut memory, REG_Q_PUSH, 1);
    assert_eq!(
        read_reg(&mut memory, REG_ERR_CODE),
        accel::AccelError::TcmOutOfRange.code()
    );
    assert_eq!(
        read_reg(&mut memory, REG_STATUS) & accel::STATUS_ERROR,
        accel::STATUS_ERROR
    );
    write_reg(&mut memory, accel::REG_CTRL, accel::CTRL_RESET);
    assert_eq!(read_reg(&mut memory, REG_ERR_CODE), 0);
    assert_eq!(read_reg(&mut memory, REG_CYCLES), 0);
}

#[test]
fn shared_trace_events_replay_identically_and_keep_cpu_events_unchanged() {
    let elf = spin_elf();
    let run = |observed: bool| {
        let board = BoardSpec::virt_accel();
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

    let accel_events: Vec<_> = events_a
        .iter()
        .filter(|event| event.domain().kind == DomainKind::Accelerator)
        .collect();
    assert_eq!(accel_events.len(), 8, "5 commits + 2 loads + 1 store");
    assert!(accel_events
        .iter()
        .any(|event| matches!(event, ir::event::Event::Access(a) if a.kind == ir::event::AccessKind::Load)));
    assert!(accel_events
        .iter()
        .any(|event| matches!(event, ir::event::Event::Access(a) if a.kind == ir::event::AccessKind::Store)));
    assert_eq!(
        accel_events
            .iter()
            .filter(|event| matches!(event, ir::event::Event::Commit(_)))
            .count(),
        5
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
fn semantic_tier_accel_kernels_match_default_events_and_checkpoint() {
    let elf = spin_elf();
    let run = |tier: machine::PerfTier| {
        let board = BoardSpec::virt_accel();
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
    let board = BoardSpec::virt_accel();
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
    assert_eq!(read_reg(split.memory_mut(), REG_Q_DEPTH), 3);
    let mid = split.save_checkpoint().unwrap();

    let mut resumed = Machine::new(&elf, &board).unwrap();
    resumed.restore_checkpoint(&mid).unwrap();
    assert_eq!(read_reg(resumed.memory_mut(), REG_COMPLETED), 2);
    assert_eq!(read_reg(resumed.memory_mut(), REG_Q_DEPTH), 3);
    assert_eq!(read_reg(resumed.memory_mut(), REG_FENCES), 0);
    for _ in 0..6 {
        assert_eq!(resumed.step(), StepOutcome::Retired);
    }
    assert_eq!(read_output(resumed.memory()), WORKLOAD_OUT);
    assert_eq!(read_reg(resumed.memory_mut(), REG_COMPLETED), 5);
    assert_eq!(resumed.save_checkpoint().unwrap(), final_bytes);

    // Cross-board restore fails closed in both directions.
    let mut plain = Machine::new(&elf, &BoardSpec::virt()).unwrap();
    assert!(plain.restore_checkpoint(&mid).is_err());
    let plain_bytes = plain.save_checkpoint().unwrap();
    let mut target = Machine::new(&elf, &board).unwrap();
    assert!(target.restore_checkpoint(&plain_bytes).is_err());
    // Failed restores leave the target untouched.
    assert_eq!(read_reg(target.memory_mut(), REG_ISSUED), 0);
    assert_eq!(read_output(target.memory()), [0; 8]);

    // Cross-profile restore fails closed even on the same board: the profile section binds
    // the checkpoint to the booted ISA profile.
    let sstc = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
    let mut other_profile = Machine::with_profile(&elf, sstc, &board).unwrap();
    assert!(other_profile.restore_checkpoint(&mid).is_err());
    assert_eq!(read_reg(other_profile.memory_mut(), REG_ISSUED), 0);
}
