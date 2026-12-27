// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! ABI conformance tests for the versioned C embedding surface (PERF-05 A3).

use std::ptr;

use ffi::{
    SIMIR_ABI_VERSION, SIMIR_ERR_ARG, SIMIR_ERR_BOARD, SIMIR_ERR_BUFFER, SIMIR_ERR_CHECKPOINT,
    SIMIR_ERR_LOAD, SIMIR_ERR_NULL, SIMIR_OK, SimirMachine, SimirRunResult, simir_abi_version,
    simir_machine_checkpoint_restore, simir_machine_checkpoint_save, simir_machine_free,
    simir_machine_new, simir_machine_run,
};

fn exit_guest_elf() -> Vec<u8> {
    let code: [u32; 5] = [
        0x0010_02b7, // lui t0, 0x100
        0x0000_5337, // lui t1, 0x5
        0x5553_0313, // addi t1, t1, 0x555 -> t1 = 0x5555
        0x0062_a023, // sw t1, 0(t0)
        0x0000_006f, // jal x0, 0
    ];
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let entry = 0x8000_0000u64;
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

#[test]
fn c_abi_version_and_machine_checkpoint_roundtrip() {
    assert_eq!(simir_abi_version(), SIMIR_ABI_VERSION);
    assert_eq!(simir_abi_version(), 1);

    let elf = exit_guest_elf();
    let mut machine: *mut SimirMachine = ptr::null_mut();
    let rc = unsafe {
        simir_machine_new(
            b"virt".as_ptr(),
            4,
            elf.as_ptr(),
            elf.len(),
            1,
            &mut machine,
        )
    };
    assert_eq!(rc, SIMIR_OK);
    assert!(!machine.is_null());

    let mut result = SimirRunResult {
        exit_code: -1,
        steps: 0,
        traps: 0,
    };
    assert_eq!(
        unsafe { simir_machine_run(machine, 100, &mut result) },
        SIMIR_OK
    );
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.traps, 0);
    assert!(result.steps >= 4);

    let mut required = 0usize;
    assert_eq!(
        unsafe { simir_machine_checkpoint_save(machine, ptr::null_mut(), 0, &mut required) },
        SIMIR_ERR_BUFFER
    );
    assert!(required > 0);
    let mut buffer = vec![0u8; required];
    assert_eq!(
        unsafe {
            simir_machine_checkpoint_save(machine, buffer.as_mut_ptr(), buffer.len(), &mut required)
        },
        SIMIR_OK
    );
    assert_eq!(required, buffer.len());

    let mut restored: *mut SimirMachine = ptr::null_mut();
    assert_eq!(
        unsafe {
            simir_machine_new(
                b"virt".as_ptr(),
                4,
                elf.as_ptr(),
                elf.len(),
                1,
                &mut restored,
            )
        },
        SIMIR_OK
    );
    assert_eq!(
        unsafe { simir_machine_checkpoint_restore(restored, buffer.as_ptr(), buffer.len()) },
        SIMIR_OK
    );
    let mut restored_result = result;
    assert_eq!(
        unsafe { simir_machine_run(restored, 0, &mut restored_result) },
        SIMIR_OK
    );
    assert_eq!(restored_result.steps, result.steps);
    assert_eq!(restored_result.traps, result.traps);
    // A corrupted checkpoint fails closed without aborting across the ABI.
    assert_eq!(
        unsafe { simir_machine_checkpoint_restore(restored, buffer.as_ptr(), buffer.len() - 1) },
        SIMIR_ERR_CHECKPOINT
    );

    unsafe { simir_machine_free(machine) };
    unsafe { simir_machine_free(restored) };
    unsafe { simir_machine_free(ptr::null_mut()) };
}

#[test]
fn c_abi_rejects_null_and_invalid_inputs() {
    let elf = exit_guest_elf();
    let mut machine: *mut SimirMachine = ptr::null_mut();
    assert_eq!(
        unsafe { simir_machine_new(ptr::null(), 0, elf.as_ptr(), elf.len(), 1, &mut machine) },
        SIMIR_ERR_NULL
    );
    assert_eq!(
        unsafe {
            simir_machine_new(
                b"unknown".as_ptr(),
                7,
                elf.as_ptr(),
                elf.len(),
                1,
                &mut machine,
            )
        },
        SIMIR_ERR_BOARD
    );
    assert_eq!(
        unsafe {
            simir_machine_new(
                b"virt".as_ptr(),
                4,
                b"not an elf".as_ptr(),
                10,
                1,
                &mut machine,
            )
        },
        SIMIR_ERR_LOAD
    );
    assert_eq!(
        unsafe {
            simir_machine_new(
                b"virt".as_ptr(),
                4,
                elf.as_ptr(),
                elf.len(),
                0,
                &mut machine,
            )
        },
        SIMIR_ERR_ARG
    );
    let mut result = SimirRunResult {
        exit_code: -1,
        steps: 0,
        traps: 0,
    };
    assert_eq!(
        unsafe { simir_machine_run(ptr::null_mut(), 1, &mut result) },
        SIMIR_ERR_NULL
    );
    let mut len = 0usize;
    assert_eq!(
        unsafe { simir_machine_checkpoint_save(ptr::null_mut(), ptr::null_mut(), 0, &mut len) },
        SIMIR_ERR_NULL
    );
    assert_eq!(
        unsafe { simir_machine_checkpoint_restore(ptr::null_mut(), ptr::null(), 0) },
        SIMIR_ERR_NULL
    );
}
