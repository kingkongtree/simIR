// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Internal checkpoint fail-closed tests: section tampering, I-061 reservations,
//! non-checkpointable memory and debug RAM access (ADR 0011).
//!
//! Integration round-trips live in `machine/tests/checkpoint.rs`. These tests assemble
//! containers from canonical sections with `checkpoint::build_checkpoint` so every
//! corruption case is checked to leave the live machine untouched.

use devices::DeviceStateError;
use fabric::{
    BackendBinding, BackendError, BackendPlan, BackendSpec, RouteSelector, VirtioBackend,
    VirtioDeviceInfo, VirtioQueue,
};
use hart::{Bus, BusError};
use isa::{Profile, Reg};

use crate::board::BoardSpec;
use crate::boot::{BootImage, BootMachine, LINUX_BOOTARGS, prepare_boot};
use crate::checkpoint::{self, CheckpointError};
use crate::host::{HostBinding, HostPlan};
use crate::identity;
use crate::machine::{Machine, StepOutcome};
use crate::memory::{FrontendPlan, Memory, TestExitFrontend};

const TB: u64 = crate::board::VIRT_TEST_EXIT_BASE;
const UART: u64 = devices::virt::UART_BASE;
const UART_IRQ: usize = devices::virt::UART_IRQ as usize;
/// virt device order: test-exit, rtc, aclint, plic, uart.
const PLIC_DEVICE: usize = 3;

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

/// lr.w a1,(a0); addi a2,a2,1; sc.w a3,a2,(a0); addi a4,a4,7; write FINISHER_PASS.
fn lr_sc_guest() -> Vec<u8> {
    let code = [
        0x1005_25afu32,
        0x0016_0613,
        0x18c5_26af,
        0x0077_0713,
        0x0010_02b7,
        0x0000_5337,
        0x5553_0313,
        0x0062_a023,
        0x0000_006f,
    ];
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    tiny_elf(0x8000_0000, &bytes)
}

fn lr_sc_machine(elf: &[u8], board: &BoardSpec) -> Machine {
    let mut machine = Machine::new(elf, board).expect("load lr/sc guest");
    machine
        .hart_mut()
        .write_register(Reg::X(10), board.ram[0].base + 0x1000);
    machine
}

struct Fixture {
    elf: Vec<u8>,
    board: BoardSpec,
    image: [u8; 32],
    sections: [Vec<u8>; 9],
    /// Harts section of a fresh machine with identical board/image and no reservation.
    no_reservation_harts: Vec<u8>,
}

fn fixture() -> Fixture {
    let elf = lr_sc_guest();
    let board = BoardSpec::virt();
    let mut machine = lr_sc_machine(&elf, &board);
    // UART output + THRI interrupt (PLIC source 10 high), and a second RAM page.
    machine
        .memory_mut()
        .write(UART, 1, u64::from(b'k'))
        .unwrap();
    machine.memory_mut().write(UART + 1, 1, 0x02).unwrap();
    machine
        .memory_mut()
        .load_bytes(board.ram[0].base + 0x8000, b"second-page")
        .unwrap();
    assert_eq!(machine.step(), StepOutcome::Retired); // lr.w: live reservation
    let image = machine.image_sha256().unwrap();
    let snapshot = machine.save_checkpoint().unwrap();
    let s = checkpoint::sections_for_restore(&snapshot, checkpoint::RestoreIdentity::Elf(image))
        .unwrap();
    let sections = [
        s.board.to_vec(),
        checkpoint::encode_boot_elf(),
        s.devices.to_vec(),
        s.harts.to_vec(),
        s.memory.to_vec(),
        checkpoint::encode_meta(),
        s.profile.to_vec(),
        s.ram.to_vec(),
        s.scheduler.to_vec(),
    ];
    let fresh = lr_sc_machine(&elf, &board);
    let fresh_bytes = fresh.save_checkpoint().unwrap();
    let no_reservation_harts =
        checkpoint::sections_for_restore(&fresh_bytes, checkpoint::RestoreIdentity::Elf(image))
            .unwrap()
            .harts
            .to_vec();
    Fixture {
        elf,
        board,
        image,
        sections,
        no_reservation_harts,
    }
}

fn rebuild(sections: &[Vec<u8>; 9], image: [u8; 32]) -> Vec<u8> {
    checkpoint::build_checkpoint(sections.clone(), identity::artifact_id(), image).unwrap()
}

fn tampered(fix: &Fixture, index: usize, mutate: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut sections = fix.sections.clone();
    mutate(&mut sections[index]);
    rebuild(&sections, fix.image)
}

fn restore_err(machine: &mut Machine, bytes: &[u8]) -> CheckpointError {
    let before = machine.save_checkpoint().expect("save before");
    let error = machine
        .restore_checkpoint(bytes)
        .expect_err("restore must fail");
    assert_eq!(
        machine.save_checkpoint().expect("save after"),
        before,
        "a failed restore must not mutate the machine"
    );
    error
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

/// Offset of device `index` payload in the devices section (count + len-prefixed entries).
fn device_payload_offset(section: &[u8], index: usize) -> usize {
    let count = get_u32(section, 0) as usize;
    assert!(index < count, "device index {index} out of range");
    let mut pos = 4usize;
    for current in 0..=index {
        let len = get_u32(section, pos) as usize;
        if current == index {
            return pos + 4;
        }
        pos += 4 + len;
    }
    unreachable!("index checked against device count")
}

/// Offset of `level[0]` inside a NativeDevice Plic payload (native tag + Plic codec).
fn plic_level_word_offset() -> usize {
    let sources = devices::plic::NUM_SOURCES as usize;
    let slots = sources + 1;
    let words = slots.div_ceil(32);
    // tag + harts u8 + ndev u32 + priority slots + two contexts of (enable words + threshold).
    1 + 1 + 4 + slots * 4 + 2 * (words * 4 + 4)
}

const HARTS_FCSR: usize = 8 + 8 + 31 * 8 + 32 * 8; // count+len + pc + x[1..] + f
const HARTS_MODE: usize = HARTS_FCSR + 4;
const MEMORY_RESERVATION_TAG: usize = 8 + 4 + 24;
const MEMORY_RESERVATION_PA: usize = MEMORY_RESERVATION_TAG + 1;
const MEMORY_RESERVATION_WIDTH: usize = MEMORY_RESERVATION_PA + 8;

#[test]
fn corrupt_sections_fail_closed_without_mutating_machine() {
    let fix = fixture();
    let mut target = lr_sc_machine(&fix.elf, &fix.board);

    // Container identity: artifact id, image digest and meta version.
    let wrong_artifact =
        checkpoint::build_checkpoint(fix.sections.clone(), [0u8; 32], fix.image).unwrap();
    assert!(matches!(
        restore_err(&mut target, &wrong_artifact),
        CheckpointError::ArtifactMismatch { .. }
    ));
    let wrong_image =
        checkpoint::build_checkpoint(fix.sections.clone(), identity::artifact_id(), [0xcd; 32])
            .unwrap();
    assert!(matches!(
        restore_err(&mut target, &wrong_image),
        CheckpointError::ImageMismatch { .. }
    ));
    let bad_meta = tampered(&fix, 5, |section| {
        section.clear();
        section.extend_from_slice(&5u32.to_le_bytes());
        section.extend_from_slice(b"0.0.0");
    });
    assert!(matches!(
        restore_err(&mut target, &bad_meta),
        CheckpointError::Corrupt(_)
    ));

    // Boot section: an ELF machine rejects a boot identity section (and vice versa is
    // covered by the boot machine tests).
    let boot_section = tampered(&fix, 1, |section| {
        *section = checkpoint::encode_boot_identity(&[0x5a; crate::boot::BOOT_DESCRIPTOR_LEN]);
    });
    assert_eq!(
        restore_err(&mut target, &boot_section),
        CheckpointError::BootMismatch {
            expected: "ELF image".into(),
            found: "boot identity".into(),
        }
    );
    let malformed_boot = tampered(&fix, 1, |section| {
        section.push(0);
    });
    assert!(matches!(
        restore_err(&mut target, &malformed_boot),
        CheckpointError::Corrupt(_)
    ));

    // Board and profile sections.
    let bad_board = tampered(&fix, 0, |section| section.push(0));
    assert_eq!(
        restore_err(&mut target, &bad_board),
        CheckpointError::BoardMismatch
    );
    let other_bits = Profile::rv64im_zicsr_zifencei().bits();
    let bad_profile = tampered(&fix, 6, |section| {
        *section = other_bits.to_le_bytes().to_vec();
    });
    assert_eq!(
        restore_err(&mut target, &bad_profile),
        CheckpointError::ProfileMismatch {
            expected: fix.sections[6]
                .as_slice()
                .try_into()
                .map(u32::from_le_bytes)
                .unwrap(),
            found: other_bits,
        }
    );
    let short_profile = tampered(&fix, 6, |section| {
        section.pop();
    });
    assert!(matches!(
        restore_err(&mut target, &short_profile),
        CheckpointError::Corrupt(_)
    ));

    // Harts section: count, state fields and trailing bytes.
    let bad_hart_count = tampered(&fix, 3, |section| put_u32(section, 0, 2));
    assert_eq!(
        restore_err(&mut target, &bad_hart_count),
        CheckpointError::HartCountMismatch {
            expected: 1,
            found: 2
        }
    );
    let bad_fcsr = tampered(&fix, 3, |section| put_u32(section, HARTS_FCSR, 0x100));
    assert_eq!(
        restore_err(&mut target, &bad_fcsr),
        CheckpointError::HartState {
            hart: 0,
            error: hart::StateError::InvalidFcsr(0x100)
        }
    );
    let bad_mode = tampered(&fix, 3, |section| section[HARTS_MODE] = 255);
    assert_eq!(
        restore_err(&mut target, &bad_mode),
        CheckpointError::HartState {
            hart: 0,
            error: hart::StateError::InvalidMode(255)
        }
    );
    let trailing_harts = tampered(&fix, 3, |section| section.push(0));
    assert!(matches!(
        restore_err(&mut target, &trailing_harts),
        CheckpointError::Corrupt(_)
    ));

    // Memory section: hart count, reservation tags/width and trailing bytes.
    let bad_memory_harts = tampered(&fix, 4, |section| put_u32(section, 8, 2));
    assert_eq!(
        restore_err(&mut target, &bad_memory_harts),
        CheckpointError::HartCountMismatch {
            expected: 1,
            found: 2
        }
    );
    let bad_reservation_tag = tampered(&fix, 4, |section| {
        section[MEMORY_RESERVATION_TAG] = 2;
    });
    assert!(matches!(
        restore_err(&mut target, &bad_reservation_tag),
        CheckpointError::Corrupt(_)
    ));
    let bad_reservation_width = tampered(&fix, 4, |section| {
        put_u32(section, MEMORY_RESERVATION_WIDTH, 3);
    });
    assert!(matches!(
        restore_err(&mut target, &bad_reservation_width),
        CheckpointError::Corrupt(_)
    ));
    let trailing_memory = tampered(&fix, 4, |section| section.push(0));
    assert!(matches!(
        restore_err(&mut target, &trailing_memory),
        CheckpointError::Corrupt(_)
    ));

    // Devices section: count, truncation/trailing bytes, kind tag and PLIC cross-checks.
    let bad_device_count = tampered(&fix, 2, |section| put_u32(section, 0, 0));
    assert!(matches!(
        restore_err(&mut target, &bad_device_count),
        CheckpointError::Corrupt(_)
    ));
    let trailing_devices = tampered(&fix, 2, |section| section.push(0));
    assert!(matches!(
        restore_err(&mut target, &trailing_devices),
        CheckpointError::Corrupt(_)
    ));
    let bad_device_tag = tampered(&fix, 2, |section| {
        let offset = device_payload_offset(section, 0);
        section[offset] = 0xff;
    });
    assert_eq!(
        restore_err(&mut target, &bad_device_tag),
        CheckpointError::DeviceState {
            index: 0,
            error: DeviceStateError::BadTag {
                field: "device.kind",
                value: 0xff
            }
        }
    );
    let wrong_device_kind = tampered(&fix, 2, |section| {
        let offset = device_payload_offset(section, 0);
        section[offset] = 1;
    });
    assert_eq!(
        restore_err(&mut target, &wrong_device_kind),
        CheckpointError::DeviceState {
            index: 0,
            error: DeviceStateError::ShapeMismatch("device kind")
        }
    );
    let nonzero_priority0 = tampered(&fix, 2, |section| {
        let offset = device_payload_offset(section, PLIC_DEVICE) + 1 + 1 + 4;
        put_u32(section, offset, 1);
    });
    assert_eq!(
        restore_err(&mut target, &nonzero_priority0),
        CheckpointError::DeviceState {
            index: PLIC_DEVICE,
            error: DeviceStateError::Invalid("plic priority[0]")
        }
    );
    let plic_level_low = tampered(&fix, 2, |section| {
        let offset = device_payload_offset(section, PLIC_DEVICE) + plic_level_word_offset();
        let word = get_u32(section, offset);
        assert_ne!(word & (1 << UART_IRQ), 0, "fixture UART IRQ must be high");
        put_u32(section, offset, word & !(1 << UART_IRQ));
    });
    assert!(matches!(
        restore_err(&mut target, &plic_level_low),
        CheckpointError::Corrupt(_)
    ));
    let unwired_level_high = tampered(&fix, 2, |section| {
        let offset = device_payload_offset(section, PLIC_DEVICE) + plic_level_word_offset();
        let word = get_u32(section, offset);
        put_u32(section, offset, word | (1 << 20));
    });
    assert!(matches!(
        restore_err(&mut target, &unwired_level_high),
        CheckpointError::Corrupt(_)
    ));

    // RAM section: page count, alignment, mapping and ordering.
    let page_entry = 8 + fabric::RAM_PAGE_USIZE;
    let ram_base = fix.board.ram[0].base;
    let bad_ram_count = tampered(&fix, 7, |section| put_u32(section, 0, 3));
    assert!(matches!(
        restore_err(&mut target, &bad_ram_count),
        CheckpointError::Corrupt(_)
    ));
    let truncated_ram = tampered(&fix, 7, |section| {
        section.pop();
    });
    assert!(matches!(
        restore_err(&mut target, &truncated_ram),
        CheckpointError::Corrupt(_)
    ));
    let misaligned_page = tampered(&fix, 7, |section| put_u64(section, 4, ram_base + 1));
    assert_eq!(
        restore_err(&mut target, &misaligned_page),
        CheckpointError::Ram(fabric::RamError::MisalignedPage(ram_base + 1))
    );
    let unmapped_page = tampered(&fix, 7, |section| put_u64(section, 4, 0x9000_0000));
    assert_eq!(
        restore_err(&mut target, &unmapped_page),
        CheckpointError::Ram(fabric::RamError::Unmapped(0x9000_0000))
    );
    let out_of_order = tampered(&fix, 7, |section| {
        assert!(get_u64(section, 4) < get_u64(section, 4 + page_entry));
        put_u64(section, 4 + page_entry, ram_base);
    });
    assert_eq!(
        restore_err(&mut target, &out_of_order),
        CheckpointError::Ram(fabric::RamError::PageOutOfOrder(ram_base))
    );

    // Scheduler section: kind, cursor and length.
    let unknown_kind = tampered(&fix, 8, |section| section[0] = 2);
    assert!(matches!(
        restore_err(&mut target, &unknown_kind),
        CheckpointError::Corrupt(_)
    ));
    let smp_kind = tampered(&fix, 8, |section| section[0] = checkpoint::SCHEDULER_SMP);
    assert_eq!(
        restore_err(&mut target, &smp_kind),
        CheckpointError::SchedulerKind {
            expected: "single-hart",
            found: "smp"
        }
    );
    let next_out_of_range = tampered(&fix, 8, |section| put_u32(section, 17, 1));
    assert_eq!(
        restore_err(&mut target, &next_out_of_range),
        CheckpointError::NextHartOutOfRange { next: 1, harts: 1 }
    );
    let short_scheduler = tampered(&fix, 8, |section| {
        section.pop();
    });
    assert!(matches!(
        restore_err(&mut target, &short_scheduler),
        CheckpointError::Corrupt(_)
    ));
}

#[test]
fn i061_reservation_states_are_cross_checked_and_legal_asymmetry_restores() {
    let fix = fixture();
    let ram_base = fix.board.ram[0].base;
    let live_pa = get_u64(&fix.sections[4], MEMORY_RESERVATION_PA);
    assert_eq!(live_pa, ram_base + 0x1000);

    // Bus reservation disagrees with the hart's architectural reservation.
    let wrong_pa = tampered(&fix, 4, |section| {
        put_u64(section, MEMORY_RESERVATION_PA, live_pa ^ 0x1000);
    });
    let mut target = lr_sc_machine(&fix.elf, &fix.board);
    assert_eq!(
        restore_err(&mut target, &wrong_pa),
        CheckpointError::ReservationMismatch { hart: 0 }
    );

    // Bus reservation present with no CPU-side reservation is illegal.
    let mut sections = fix.sections.clone();
    sections[3] = fix.no_reservation_harts.clone();
    let bus_only = rebuild(&sections, fix.image);
    assert_eq!(
        restore_err(&mut target, &bus_only),
        CheckpointError::ReservationMismatch { hart: 0 }
    );

    // CPU-side reservation with a cleared bus table is legal (I-061: a remote write
    // clears only the bus table). The restored SC must then fail.
    let mut sections = fix.sections.clone();
    let memory = &fix.sections[4];
    assert_eq!(memory.len(), MEMORY_RESERVATION_WIDTH + 4);
    let mut stripped = memory[..MEMORY_RESERVATION_TAG].to_vec();
    stripped.push(0);
    sections[4] = stripped;
    let cpu_only = rebuild(&sections, fix.image);

    let mut restored = lr_sc_machine(&fix.elf, &fix.board);
    restored
        .restore_checkpoint(&cpu_only)
        .expect("legal I-061 asymmetry");
    assert!(restored.state().reservation().is_some());
    assert!(!restored.memory().reservation_valid(0));
    let mut exited = None;
    for _ in 0..32 {
        if let StepOutcome::Exited(code) = restored.step() {
            exited = Some(code);
            break;
        }
    }
    assert_eq!(exited, Some(0));
    assert_eq!(
        restored.state().read_x(Reg::X(13)),
        1,
        "SC must fail when only the CPU-side reservation remains"
    );
    assert_eq!(
        restored.memory_mut().read(ram_base + 0x1000, 4).unwrap(),
        0,
        "failed SC must not store"
    );
}

/// Inert host backend for constructing a shared, non-checkpointable machine.
struct StubBackend;

impl VirtioBackend for StubBackend {
    fn info(&self) -> VirtioDeviceInfo {
        VirtioDeviceInfo {
            device_id: 2,
            features: 1 << 32,
            config: 1u64.to_le_bytes().to_vec(),
            queue_max: 128,
        }
    }
    fn features(&self) -> u64 {
        1 << 32
    }
    fn set_features(&mut self, _features: u64) -> Result<(), BackendError> {
        Ok(())
    }
    fn read_config(&self, _offset: u64, _output: &mut [u8]) -> Result<(), BackendError> {
        Ok(())
    }
    fn write_config(&mut self, _offset: u64, _input: &[u8]) -> Result<(), BackendError> {
        Ok(())
    }
    fn configure_queue(&mut self, _index: u16, _queue: VirtioQueue) -> Result<(), BackendError> {
        Ok(())
    }
    fn kick(&mut self, _index: u16) -> Result<(), BackendError> {
        Ok(())
    }
    fn poll(&mut self) -> Result<bool, BackendError> {
        Ok(false)
    }
    fn reset(&mut self) {}
}

fn host_plan_parts() -> (BackendPlan, impl Fn() -> HostPlan) {
    let selector = RouteSelector::NodePath("/soc/virtio_mmio@10001000".to_string());
    let plan = BackendPlan {
        bindings: vec![BackendBinding {
            selector: selector.clone(),
            spec: BackendSpec::VhostUser {
                socket: "/run/simir.sock".into(),
            },
        }],
        routes: Vec::new(),
    };
    let hosts = move || HostPlan {
        bindings: vec![HostBinding {
            selector: selector.clone(),
            backend: Box::new(StubBackend),
        }],
    };
    (plan, hosts)
}

#[test]
fn non_checkpointable_sources_fail_closed() {
    // IR-lowered device frontends cannot be serialized.
    let board = BoardSpec::virt();
    let ir = Memory::with_frontends(
        &board,
        &BackendPlan::default(),
        &FrontendPlan {
            test_exit: TestExitFrontend::Ir(devices::test_exit_ir()),
        },
    )
    .unwrap();
    assert_eq!(
        ir.check_checkpointable(),
        Err(CheckpointError::Unsupported(
            "IR frontend devices are not checkpointable"
        ))
    );
    assert!(matches!(
        ir.encode_devices_section(),
        Err(CheckpointError::Unsupported(_))
    ));

    // Host-backed (and therefore shared-RAM) machines fail closed through the Machine API.
    let elf = tiny_elf(0x8000_0000, &0x0000_0013u32.to_le_bytes());
    let board = BoardSpec::virt_full();
    let (plan, hosts) = host_plan_parts();
    let machine = Machine::with_hosts(&elf, &board, &plan, hosts(), None).expect("bind host");
    assert!(machine.memory().ram_is_shared());
    assert_eq!(
        machine.save_checkpoint(),
        Err(CheckpointError::Unsupported(
            "host-backed devices are not checkpointable"
        ))
    );

    // A single-hart machine over a multi-hart board cannot emit an incoherent checkpoint.
    let board = BoardSpec::virt().with_harts(2);
    let single = Machine::new(&elf, &board).expect("load single-hart view");
    assert_eq!(
        single.save_checkpoint(),
        Err(CheckpointError::HartCountMismatch {
            expected: 2,
            found: 1
        })
    );
}

#[test]
fn boot_machines_checkpoint_with_bound_boot_identity() {
    let board = BoardSpec::virt();
    let fw = vec![0u8; 0x1000];
    let kernel = vec![0u8; 0x1000];
    let initrd = vec![0u8; 0x1000];
    let (layout, dtb) = prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
    let image = BootImage {
        firmware: &fw,
        kernel: &kernel,
        initrd: &initrd,
        dtb: &dtb,
    };
    let boot_identity = crate::boot::BootIdentity::from_image(&image);
    let mut boot = BootMachine::new(&board, layout, &image).expect("boot machine");
    let elf = tiny_elf(0x8000_0000, &0x0000_0013u32.to_le_bytes());
    let mut elf_machine = Machine::new(&elf, &board).unwrap();
    let elf_ckpt = elf_machine.save_checkpoint().unwrap();

    // Boot machines are checkpointable and bind the boot asset identity.
    let machine = boot.machine_mut().expect("single-hart boot machine");
    assert_eq!(machine.image_sha256(), None);
    boot.step();
    let saved = boot.save_checkpoint().expect("save boot checkpoint");
    let info = crate::verify_checkpoint(&saved).unwrap();
    assert_eq!(info.image_sha256, boot_identity.digest());
    let boot_section = info
        .sections
        .iter()
        .find(|section| section.key == "boot")
        .expect("boot section");
    assert_eq!(
        boot_section.len,
        1 + crate::boot::BOOT_DESCRIPTOR_LEN as u32
    );

    // ELF and boot checkpoints cannot cross-restore; a different asset identity fails
    // closed and leaves the machine untouched.
    let before = boot.save_checkpoint().unwrap();
    assert_eq!(
        boot.restore_checkpoint(&elf_ckpt),
        Err(CheckpointError::BootMismatch {
            expected: "boot identity".into(),
            found: "ELF image".into(),
        })
    );
    assert_eq!(boot.save_checkpoint().unwrap(), before);
    assert_eq!(
        elf_machine.restore_checkpoint(&saved),
        Err(CheckpointError::BootMismatch {
            expected: "ELF image".into(),
            found: "boot identity".into(),
        })
    );

    let mut other_kernel = kernel.clone();
    other_kernel[0] = 1;
    let (other_layout, other_dtb) =
        prepare_boot(&board, &fw, &other_kernel, &initrd, LINUX_BOOTARGS).unwrap();
    let other_image = BootImage {
        firmware: &fw,
        kernel: &other_kernel,
        initrd: &initrd,
        dtb: &other_dtb,
    };
    let mut other = BootMachine::new(&board, other_layout, &other_image).unwrap();
    let other_before = other.save_checkpoint().unwrap();
    assert!(matches!(
        other.restore_checkpoint(&saved),
        Err(CheckpointError::BootMismatch { .. })
    ));
    assert_eq!(
        other.save_checkpoint().unwrap(),
        other_before,
        "failed restore must not mutate the other boot machine"
    );

    // A boot checkpoint restores into an identically loaded machine and reproduces state.
    let (layout, dtb) = prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
    let image = BootImage {
        firmware: &fw,
        kernel: &kernel,
        initrd: &initrd,
        dtb: &dtb,
    };
    let mut restored = BootMachine::new(&board, layout, &image).unwrap();
    restored
        .restore_checkpoint(&saved)
        .expect("restore boot ckpt");
    assert_eq!(restored.steps(), 1);
    assert_eq!(restored.save_checkpoint().unwrap(), saved);
    restored
        .restore_checkpoint(&saved)
        .expect("reusable snapshot");

    // The serial scan/emit cursors reset: restored output is not re-emitted and only new
    // bytes are returned by the next run.
    let before_output = restored.output();
    let steps = restored.steps();
    let result = restored.run(steps, None, &[]);
    assert_eq!(result.output, "");
    assert_eq!(restored.output(), before_output);

    // SMP boot machines bind the same identity and fail closed on mismatched assets.
    let smp_board = board.with_harts(2);
    let (layout, dtb) = prepare_boot(&smp_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
    let image = BootImage {
        firmware: &fw,
        kernel: &kernel,
        initrd: &initrd,
        dtb: &dtb,
    };
    // The SMP DTB differs from the UP DTB, so the boot identity binds that difference too.
    let smp_identity = crate::boot::BootIdentity::from_image(&image);
    assert_ne!(smp_identity.digest(), boot_identity.digest());
    let smp_boot = BootMachine::new(&smp_board, layout, &image).expect("smp boot machine");
    assert_eq!(
        smp_boot
            .smp()
            .expect("smp boot machine uses SmpMachine")
            .image_sha256(),
        None
    );
    let smp_saved = smp_boot.save_checkpoint().unwrap();
    assert_eq!(
        crate::verify_checkpoint(&smp_saved).unwrap().image_sha256,
        smp_identity.digest()
    );
    let (smp_layout, smp_dtb) =
        prepare_boot(&smp_board, &fw, &other_kernel, &initrd, LINUX_BOOTARGS).unwrap();
    let smp_other_image = BootImage {
        firmware: &fw,
        kernel: &other_kernel,
        initrd: &initrd,
        dtb: &smp_dtb,
    };
    let mut smp_other = BootMachine::new(&smp_board, smp_layout, &smp_other_image).unwrap();
    assert!(matches!(
        smp_other.restore_checkpoint(&smp_saved),
        Err(CheckpointError::BootMismatch { .. })
    ));
    let (smp_layout, smp_dtb) =
        prepare_boot(&smp_board, &fw, &kernel, &initrd, LINUX_BOOTARGS).unwrap();
    let smp_image = BootImage {
        firmware: &fw,
        kernel: &kernel,
        initrd: &initrd,
        dtb: &smp_dtb,
    };
    let mut smp_restored = BootMachine::new(&smp_board, smp_layout, &smp_image).unwrap();
    smp_restored.restore_checkpoint(&smp_saved).unwrap();
    assert_eq!(smp_restored.save_checkpoint().unwrap(), smp_saved);
}

#[test]
fn debug_ram_access_is_ram_only_and_invalidates_reservations() {
    let board = BoardSpec::virt();
    let mut memory = Memory::new(&board).unwrap();
    let base = board.ram[0].base;

    let pattern = [1u8, 2, 3, 4, 5, 6];
    memory.ram_write(base + 0xffe, &pattern).unwrap(); // crosses a page boundary
    let mut out = [0u8; 6];
    memory.ram_read(base + 0xffe, &mut out).unwrap();
    assert_eq!(out, pattern);

    // Empty accesses are no-ops even on non-RAM addresses.
    memory.ram_read(TB, &mut []).unwrap();
    memory.ram_write(TB, &[]).unwrap();
    // Device windows and unmapped holes fail closed; a range crossing the RAM end fails
    // without partial writes.
    let mut sample = [0u8; 4];
    assert_eq!(
        memory.ram_read(TB, &mut sample),
        Err(BusError::Unmapped(TB))
    );
    assert_eq!(memory.ram_write(TB, &[1]), Err(BusError::Unmapped(TB)));
    let end = base + board.ram[0].size - 2;
    assert_eq!(
        memory.ram_read(end, &mut sample),
        Err(BusError::Unmapped(end))
    );
    assert_eq!(
        memory.ram_write(end, &[1, 2, 3, 4]),
        Err(BusError::Unmapped(end))
    );
    let mut tail = [0u8; 2];
    memory.ram_read(end, &mut tail).unwrap();
    assert_eq!(
        tail,
        [0, 0],
        "failed cross-end write must not partially store"
    );

    // Debug writes invalidate overlapping LR reservations exactly like guest stores.
    memory.set_reservation(0, base + 0x2000, 8);
    memory.ram_write(base + 0x2008, &[9]).unwrap();
    assert!(memory.reservation_valid(0));
    memory.ram_write(base + 0x2007, &[9]).unwrap();
    assert!(!memory.reservation_valid(0));
}

#[test]
fn debug_read_spans_ram_and_safe_mmio_without_side_effects() {
    let board = BoardSpec::virt();
    let mut memory = Memory::new(&board).unwrap();
    let base = board.ram[0].base;
    memory
        .ram_write(base + 0xffc, &[0xaa, 0xbb, 0xcc, 0xdd])
        .unwrap();
    let mut out = [0u8; 4];
    memory.debug_read(base + 0xffc, &mut out).unwrap(); // crosses a page boundary
    assert_eq!(out, [0xaa, 0xbb, 0xcc, 0xdd]);
    let mut tail = [0u8; 8];
    memory.debug_read(base + 0x1000, &mut tail).unwrap();
    assert_eq!(tail, [0; 8]);

    // Safe MMIO windows return live register values via peek.
    let aclint = crate::board::VIRT_ACLINT_BASE;
    Bus::write(&mut memory, aclint + 0xbff8, 8, 42).unwrap();
    let mut mtime = [0u8; 8];
    memory.debug_read(aclint + 0xbff8, &mut mtime).unwrap();
    assert_eq!(u64::from_le_bytes(mtime), 42);

    let plic = crate::board::VIRT_PLIC_BASE;
    let mut claim = [0u8; 4];
    memory.debug_read(plic + 0x200004, &mut claim).unwrap();
    assert_eq!(u32::from_le_bytes(claim), 0);

    // UART LSR (offset 5) peeks as THRE|TEMT|DR == 0x61 while RX is pending; RBR peek
    // does not consume the queued input.
    memory.push_uart_input(b"z");
    let mut rbr = [0u8; 1];
    memory.debug_read(UART, &mut rbr).unwrap();
    assert_eq!(rbr, [0]);
    let mut lsr = [0u8; 1];
    memory.debug_read(UART + 5, &mut lsr).unwrap();
    assert_eq!(lsr, [0x61]);
    assert_eq!(memory.uart_output(), b"");

    // test-exit stays fail-closed, holes report Unmapped, empty reads are no-ops.
    let mut sample = [0u8; 4];
    assert!(matches!(
        memory.debug_read(TB, &mut sample),
        Err(BusError::BadAccess { .. })
    ));
    assert_eq!(
        memory.debug_read(0x9000_0000, &mut sample),
        Err(BusError::Unmapped(0x9000_0000))
    );
    memory.debug_read(TB, &mut []).unwrap();
}
