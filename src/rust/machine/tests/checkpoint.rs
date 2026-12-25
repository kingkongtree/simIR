//! Checkpoint round-trip, fail-closed restore and continuation equivalence (ADR 0011).
//!
//! These tests drive the public machine API only: an ELF-loaded guest runs, a checkpoint
//! is saved mid-run, restored into a fresh machine, and then both runs continue to the
//! same end state. Every rejection path must leave the target machine untouched.

use hart::Bus;
use isa::{Profile, Reg};
use machine::board::{
    QEMU_VIRT_ACLINT_BASE, QEMU_VIRT_PLIC_BASE, QEMU_VIRT_RAM_BASE, QEMU_VIRT_UART_BASE,
};
use machine::{BoardSpec, CheckpointError, Machine, SmpMachine, StepOutcome};

/// Minimal 64-bit little-endian RISC-V ELF with one PT_LOAD segment at `entry`.
fn tiny_elf(entry: u64, code: &[u8]) -> Vec<u8> {
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut b = vec![0u8; (code_off as usize) + code.len()];
    b[0..4].copy_from_slice(b"\x7fELF");
    b[4] = 2; // ELFCLASS64
    b[5] = 1; // little-endian
    b[6] = 1; // EV_CURRENT
    b[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    b[18..20].copy_from_slice(&243u16.to_le_bytes()); // EM_RISCV
    b[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version
    b[24..32].copy_from_slice(&entry.to_le_bytes());
    b[32..40].copy_from_slice(&phoff.to_le_bytes());
    b[52..54].copy_from_slice(&64u16.to_le_bytes());
    b[54..56].copy_from_slice(&phentsize.to_le_bytes());
    b[56..58].copy_from_slice(&1u16.to_le_bytes());
    let ph = phoff as usize;
    b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    b[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes()); // PF_R|PF_X
    b[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
    b[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
    b[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
    b[ph + 32..ph + 40].copy_from_slice(&(code.len() as u64).to_le_bytes());
    b[ph + 40..ph + 48].copy_from_slice(&(code.len() as u64).to_le_bytes());
    b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[(code_off as usize)..].copy_from_slice(code);
    b
}

/// Guest exercising LR/SC and then writing FINISHER_PASS to the test-exit device:
///
/// ```text
/// lr.w   a1, (a0)         # reserve RAM[a0]; a1 = old value (0)
/// addi   a2, a2, 1
/// sc.w   a3, a2, (a0)     # store 1; a3 = 0 on success
/// addi   a4, a4, 7
/// lui    t0, 0x100        # test-exit base 0x0010_0000
/// lui    t1, 0x5
/// addi   t1, t1, 0x555    # FINISHER_PASS
/// sw     t1, 0(t0)
/// jal    x0, 0            # spin (exit is observed at the sw)
/// ```
fn lr_sc_exit_guest() -> Vec<u8> {
    let code = [
        0x1005_25afu32, // lr.w a1, (a0)
        0x0016_0613,    // addi a2, a2, 1
        0x18c5_26af,    // sc.w a3, a2, (a0)
        0x0077_0713,    // addi a4, a4, 7
        0x0010_02b7,    // lui t0, 0x100
        0x0000_5337,    // lui t1, 0x5
        0x5553_0313,    // addi t1, t1, 0x555
        0x0062_a023,    // sw t1, 0(t0)
        0x0000_006f,    // jal x0, 0
    ];
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    tiny_elf(0x8000_0000, &bytes)
}

fn lr_sc_machine(elf: &[u8]) -> Machine {
    let board = BoardSpec::qemu_virt();
    let mut machine = Machine::new(elf, &board).expect("load lr/sc guest");
    machine
        .hart_mut()
        .write_register(Reg::X(10), board.ram[0].base + 0x1000);
    machine
}

fn run_to_exit(machine: &mut Machine) -> u32 {
    for _ in 0..64 {
        if let StepOutcome::Exited(code) = machine.step() {
            return code;
        }
    }
    panic!("guest did not exit");
}

#[test]
fn checkpoint_roundtrip_and_continuation_are_byte_identical() {
    let elf = lr_sc_exit_guest();
    let board = BoardSpec::qemu_virt();

    // Reference run: uninterrupted execution to guest exit.
    let mut full = lr_sc_machine(&elf);
    assert_eq!(run_to_exit(&mut full), 0);
    let final_full = full.save_checkpoint().expect("save final state");
    assert_eq!(full.steps(), 8);

    // Snapshot after the LR.W: architectural and bus reservations are both live.
    let mut early = lr_sc_machine(&elf);
    assert_eq!(early.step(), StepOutcome::Retired);
    assert!(early.state().reservation().is_some());
    assert!(early.memory().reservation_valid(0));
    let snapshot = early.save_checkpoint().expect("save early state");
    let info = machine::verify_checkpoint(&snapshot).expect("verify container");
    assert_eq!(Some(info.image_sha256), early.image_sha256());
    assert_eq!(info.sections.len(), 9);

    // Restoring into a fresh machine reproduces the snapshot byte-for-byte.
    let mut restored = lr_sc_machine(&elf);
    restored.restore_checkpoint(&snapshot).expect("restore");
    assert_eq!(restored.steps(), 1);
    assert_eq!(restored.traps(), 0);
    assert_eq!(restored.state().reservation(), early.state().reservation());
    assert!(restored.memory().reservation_valid(0));
    assert_eq!(restored.save_checkpoint().unwrap(), snapshot);

    // Continuing from the restored state reaches the same end state as the intact run.
    assert_eq!(run_to_exit(&mut restored), 0);
    assert_eq!(restored.steps(), full.steps());
    assert_eq!(restored.traps(), full.traps());
    assert_eq!(restored.save_checkpoint().unwrap(), final_full);
    for hart in [&full, &restored] {
        assert_eq!(hart.state().read_x(Reg::X(12)), 1);
        assert_eq!(hart.state().read_x(Reg::X(13)), 0, "SC must succeed");
        assert_eq!(hart.state().read_x(Reg::X(14)), 7);
        assert!(hart.state().reservation().is_none());
    }
    let sc_base = board.ram[0].base + 0x1000;
    assert_eq!(restored.memory_mut().read(sc_base, 4).unwrap(), 1);
}

#[test]
fn checkpoint_preserves_ram_devices_plic_and_counters() {
    // nop ; jal x0, 0 (spin forever without trapping)
    let code = [0x0000_0013u32, 0x0000_006fu32];
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let elf = tiny_elf(0x8000_0000, &bytes);
    let board = BoardSpec::qemu_virt_full();
    let mut machine = Machine::new(&elf, &board).expect("load full board");

    // Build rich state: UART output buffer, PLIC priority/enable/level/claim, RTC/ACLINT
    // clock, RAM contents and multiple step attempts.
    machine
        .memory_mut()
        .write(QEMU_VIRT_UART_BASE, 1, u64::from(b'h'))
        .unwrap();
    machine
        .memory_mut()
        .write(QEMU_VIRT_UART_BASE, 1, u64::from(b'i'))
        .unwrap();
    machine
        .memory_mut()
        .write(QEMU_VIRT_PLIC_BASE + 4 * 10, 4, 3)
        .unwrap();
    machine
        .memory_mut()
        .write(QEMU_VIRT_PLIC_BASE + 0x2080, 4, 1 << 10)
        .unwrap();
    machine
        .memory_mut()
        .write(QEMU_VIRT_UART_BASE + 1, 1, 0x02)
        .unwrap();
    assert!(machine.memory().irq_lines(0).seip);
    assert_eq!(
        machine
            .memory_mut()
            .read(QEMU_VIRT_PLIC_BASE + 0x201004, 4)
            .unwrap(),
        10
    );
    assert!(!machine.memory().irq_lines(0).seip);
    machine
        .memory_mut()
        .load_bytes(QEMU_VIRT_RAM_BASE + 0x2000, b"checkpoint-ram")
        .unwrap();
    assert_eq!(machine.step(), StepOutcome::Retired);
    assert_eq!(machine.step(), StepOutcome::Retired);
    let stats = machine.memory().kernel_stats();
    let snapshot = machine.save_checkpoint().expect("save rich state");
    machine::verify_checkpoint(&snapshot).expect("verify rich state");

    // Mutate the running machine across every checkpointed domain.
    machine
        .memory_mut()
        .write(QEMU_VIRT_UART_BASE, 1, u64::from(b'!'))
        .unwrap();
    machine
        .memory_mut()
        .write(QEMU_VIRT_UART_BASE + 1, 1, 0)
        .unwrap();
    machine
        .memory_mut()
        .write(QEMU_VIRT_PLIC_BASE + 0x201004, 4, 10)
        .unwrap();
    machine
        .memory_mut()
        .write(QEMU_VIRT_PLIC_BASE + 4 * 10, 4, 1)
        .unwrap();
    machine
        .memory_mut()
        .load_bytes(QEMU_VIRT_RAM_BASE + 0x2000, b"mutated")
        .unwrap();
    machine
        .memory_mut()
        .write(QEMU_VIRT_ACLINT_BASE + 0x4000, 8, 99)
        .unwrap();
    assert_eq!(machine.step(), StepOutcome::Retired);
    assert_eq!(machine.steps(), 3);
    assert_eq!(machine.memory().uart_output(), b"hi!");
    assert!(!machine.memory().irq_lines(0).seip);

    // Restore rewinds every domain to the snapshot.
    machine
        .restore_checkpoint(&snapshot)
        .expect("restore rich state");
    assert_eq!(machine.steps(), 2);
    assert_eq!(machine.save_checkpoint().unwrap(), snapshot);
    assert_eq!(machine.memory().uart_output(), b"hi");
    assert!(
        !machine.memory().irq_lines(0).seip,
        "restored claimed source stays masked"
    );
    assert_eq!(machine.memory().kernel_stats(), stats);
    let mut ram = [0u8; 14];
    machine
        .memory_mut()
        .ram_read(QEMU_VIRT_RAM_BASE + 0x2000, &mut ram)
        .unwrap();
    assert_eq!(&ram, b"checkpoint-ram");
    // Completing the restored claim re-forwards the still-high UART level.
    machine
        .memory_mut()
        .write(QEMU_VIRT_PLIC_BASE + 0x201004, 4, 10)
        .unwrap();
    assert!(machine.memory().irq_lines(0).seip);
}

#[test]
fn restore_rolls_back_and_failures_are_transactional() {
    let elf = lr_sc_exit_guest();
    let board = BoardSpec::qemu_virt();
    let mut machine = lr_sc_machine(&elf);
    assert_eq!(machine.step(), StepOutcome::Retired); // lr.w
    let snapshot = machine.save_checkpoint().unwrap();
    for _ in 0..4 {
        assert_eq!(machine.step(), StepOutcome::Retired);
    }
    assert_eq!(machine.steps(), 5);
    assert_eq!(machine.state().read_x(Reg::X(12)), 1);
    let advanced = machine.save_checkpoint().unwrap();
    assert_ne!(advanced, snapshot);

    // A restore rewinds registers, counters, reservations and RAM.
    machine.restore_checkpoint(&snapshot).unwrap();
    assert_eq!(machine.steps(), 1);
    assert_eq!(machine.state().read_x(Reg::X(12)), 0);
    let Some((_, pa, width, _)) = machine.state().reservation() else {
        panic!("LR reservation must survive the restore");
    };
    assert_eq!(pa, board.ram[0].base + 0x1000);
    assert_eq!(width, 4);
    assert!(machine.memory().reservation_valid(0));
    assert_eq!(machine.save_checkpoint().unwrap(), snapshot);

    // Failed restores never modify the live machine.
    machine.restore_checkpoint(&advanced).unwrap();
    let before = machine.save_checkpoint().unwrap();
    let mut bad_checksum = advanced.clone();
    *bad_checksum.last_mut().unwrap() ^= 0xff;
    assert_eq!(
        machine.restore_checkpoint(&bad_checksum),
        Err(CheckpointError::PayloadChecksum)
    );
    assert_eq!(
        machine.restore_checkpoint(&advanced[..60]),
        Err(CheckpointError::Truncated)
    );

    let bare = BoardSpec::bare();
    let mut other_board = Machine::new(&elf, &bare).unwrap();
    assert_eq!(
        other_board.restore_checkpoint(&before),
        Err(CheckpointError::BoardMismatch)
    );
    let other_elf = tiny_elf(0x8000_0000, &[0x13, 0, 0, 0, 0x6f, 0, 0, 0]);
    assert_ne!(other_elf, elf);
    let mut other_image = lr_sc_machine(&other_elf);
    assert!(matches!(
        other_image.restore_checkpoint(&before),
        Err(CheckpointError::ImageMismatch { .. })
    ));
    let mut other_profile =
        Machine::with_profile(&elf, Profile::rv64im_zicsr_zifencei(), &board).unwrap();
    assert!(matches!(
        other_profile.restore_checkpoint(&before),
        Err(CheckpointError::ProfileMismatch { .. })
    ));

    // A one-hart SMP machine shares the board but has a different scheduler kind.
    let mut smp = SmpMachine::new(&elf, &board).unwrap();
    assert!(matches!(
        smp.restore_checkpoint(&before),
        Err(CheckpointError::SchedulerKind {
            expected: "smp",
            found: "single-hart"
        })
    ));
    let smp_snapshot = smp.save_checkpoint().unwrap();
    let mut single = Machine::new(&elf, &board).unwrap();
    assert!(matches!(
        single.restore_checkpoint(&smp_snapshot),
        Err(CheckpointError::SchedulerKind {
            expected: "single-hart",
            found: "smp"
        })
    ));
    assert_eq!(machine.save_checkpoint().unwrap(), before);
}

#[test]
fn smp_checkpoint_preserves_round_robin_cursor_and_continuation() {
    // addi x5, x5, 1 ; jal x0, -4 : each hart increments its own x5 every 2nd dispatch.
    let code = [0x0012_8293u32, 0xffdf_f06f];
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let elf = tiny_elf(0x8000_0000, &bytes);
    let board = BoardSpec::qemu_virt().with_harts(2);

    let mut full = SmpMachine::new(&elf, &board).expect("load 2-hart machine");
    assert_eq!(full.run(13).exit, None);
    let full_snapshot = full.save_checkpoint().unwrap();

    let mut split = SmpMachine::new(&elf, &board).unwrap();
    for _ in 0..3 {
        assert_eq!(split.step(), StepOutcome::Retired);
    }
    assert_eq!(split.next_hart(), 1);
    let snapshot = split.save_checkpoint().unwrap();
    assert_eq!(
        split.save_checkpoint().unwrap(),
        snapshot,
        "save is deterministic"
    );

    let mut restored = SmpMachine::new(&elf, &board).unwrap();
    restored.restore_checkpoint(&snapshot).unwrap();
    assert_eq!(restored.next_hart(), 1);
    assert_eq!(restored.steps(), 3);
    assert_eq!(restored.save_checkpoint().unwrap(), snapshot);
    for hartid in 0..2u32 {
        assert_eq!(restored.state(hartid), split.state(hartid));
    }

    let result = restored.run(13);
    assert_eq!(result.exit, None);
    assert_eq!(result.steps, 13);
    assert_eq!(restored.save_checkpoint().unwrap(), full_snapshot);
    for hartid in 0..2u32 {
        assert_eq!(restored.state(hartid), full.state(hartid));
    }
}

#[test]
fn x1_profile_checkpoint_preserves_stimecmp_stip_pmu_and_time() {
    use isa::csr;
    let x1 = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
    // nop ; jal x0, 0 (spin without trapping)
    let code = [0x0000_0013u32, 0x0000_006fu32];
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let elf = tiny_elf(0x8000_0000, &bytes);
    let mut board = BoardSpec::qemu_virt();
    board.default_profile = x1;
    let mut machine = Machine::new(&elf, &board).expect("load x1 board");
    machine
        .hart_mut()
        .debug_csr_write(csr::MENVCFG, !0)
        .unwrap();
    machine
        .hart_mut()
        .debug_csr_write(csr::MHPMCOUNTER3, 0xabc)
        .unwrap();
    machine
        .hart_mut()
        .debug_csr_write(csr::MHPMEVENT3, 0x5)
        .unwrap();
    assert_eq!(machine.step(), StepOutcome::Retired);
    assert_eq!(machine.step(), StepOutcome::Retired);
    let sampled_time = machine.state().csr_read(csr::TIME).unwrap();
    assert!(sampled_time > 0, "ACLINT mtime advances during steps");
    // Arm stimecmp at the current time so STIP is pending (level derived).
    machine
        .hart_mut()
        .debug_csr_write(csr::STIMECMP, sampled_time)
        .unwrap();
    assert_ne!(machine.state().csr_read(csr::MIP).unwrap() & (1 << 5), 0);
    let snapshot = machine.save_checkpoint().expect("save x1 state");
    let info = machine::verify_checkpoint(&snapshot).expect("verify x1 checkpoint");
    assert_eq!(info.state_abi, 2);

    // Mutate every x1-profile field plus the time counter, then restore.
    machine
        .hart_mut()
        .debug_csr_write(csr::STIMECMP, 0xffff_ffff_ffff_ffff)
        .unwrap();
    machine
        .hart_mut()
        .debug_csr_write(csr::MHPMCOUNTER3, 0)
        .unwrap();
    machine
        .hart_mut()
        .debug_csr_write(csr::MHPMEVENT3, 0)
        .unwrap();
    machine.hart_mut().debug_csr_write(csr::MENVCFG, 0).unwrap();
    assert_eq!(machine.step(), StepOutcome::Retired);
    let mut restored = Machine::new(&elf, &board).unwrap();
    restored.restore_checkpoint(&snapshot).expect("restore x1");
    assert_eq!(restored.save_checkpoint().unwrap(), snapshot);
    let state = restored.state();
    assert_eq!(state.csr_read(csr::STIMECMP).unwrap(), sampled_time);
    assert_eq!(state.csr_read(csr::TIME).unwrap(), sampled_time);
    assert_eq!(state.csr_read(csr::MENVCFG).unwrap(), 0x8000_0000_0000_00f1);
    assert_ne!(state.csr_read(csr::MIP).unwrap() & (1 << 5), 0);
    assert_eq!(state.csr_read(csr::MHPMCOUNTER3).unwrap(), 0xabc);
    assert_eq!(state.csr_read(csr::HPMCOUNTER3).unwrap(), 0xabc);
    assert_eq!(state.csr_read(csr::MHPMEVENT3).unwrap(), 0x5);
    // A frozen-profile hart on the same board must refuse the x1 checkpoint profile.
    let frozen_profile = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
    let mut frozen = Machine::with_profile(&elf, frozen_profile, &board).unwrap();
    assert!(matches!(
        frozen.restore_checkpoint(&snapshot),
        Err(CheckpointError::ProfileMismatch { .. })
    ));
}
