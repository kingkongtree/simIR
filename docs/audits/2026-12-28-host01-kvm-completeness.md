# HOST-01 KVM host completeness closure (2026-12-28)

Scope: closes `HOST-01` (KVM host completeness) from the
[decision triage](2026-12-28-decision-todo-triage.md). It builds on
[ADR 0022](../adr/0022-h-kvm-boot-linux-config-kvm-vs-guest-boot-gate.md) and the
`hypervisor-aia` capability (ADR 0020/0021): the frozen `kvm-guest`/`kvm-smp`
ext4 rootfs gate and every existing workload pin stay unchanged, and two new initrd KVM
host gates add a VS guest OS runtime with SBI and interrupts plus checkpoint/resume
equivalence. No new ISA extension, profile bit, board preset, or ADR is introduced.

## K1 — gate gap matrix and selected scenario

ADR 0022 §5 recorded the marker-level limits of the Linux `CONFIG_KVM=y` host gate. K1
reviews each of those limits against the implemented H/AIA surface and selects the K2
scenario before implementation:

| Gap (ADR 0022 §5) | Before HOST-01 | HOST-01 disposition |
|---|---|---|
| No SBI services in the VS guest | Marker-only flat payload; no SBI call | Covered by `kvm-rtos`: SBI `BASE` `get_spec_version`/`get_impl_id`/`probe_extension` (TIME/IPI/RFENCE/HSM/SRST), `TIME` `set_timer` arm/re-arm/disarm, `IPI` `send_ipi` self-send, `RFENCE` `remote_fence_i`; results printed and folded into a pinned checksum |
| No VS interrupts | No `stvec`, `sie`, or `sstatus.SIE` setup | Covered by `kvm-rtos`: VS trap vector + `sie` `SSIE|STIE` + `sstatus.SIE`; four Sstc-driven VS timer interrupts (`scause` cause 5) handled with re-arm/disarm, one SBI IPI VS software interrupt (cause 1) cleared through `sip.SSIP` |
| No guest OS / runtime | Flat byte emitter then spin | Covered by a freestanding VS guest OS-like runtime (`kvm_rtos_guest.S`): stack, trap vector/prologue, interrupt handlers, SBI call helpers, signed/hex output and fail-closed shutdown; a full Linux guest userspace/OS remains out of scope and is not claimed |
| No guest memory translation | Bare VS-stage, G-stage memslot only | Unchanged: bare VS-stage and one G-stage KVM memslot; Sv39 VS-stage guest page tables remain an explicit limit |
| No KVM-host checkpoint | No `--checkpoint-in/out/at` run on any KVM host gate | Covered by K3 on `kvm-rtos` (1 hart) and `kvm-rtos-smp` (2-hart host): pause inside the VS timer loop, resume, and match uninterrupted stdout, pinned marker/steps/traps, and byte-identical final checkpoints |
| Single-hart host only in the marker gate | `kvm-guest` (harts=1) and `kvm-smp` (harts=2) exist; no checkpoint on either | Host SMP is exercised by `kvm-smp` (frozen) and the new `kvm-rtos-smp` (`harts=2`, 1 vCPU guest); existing pins unchanged |
| Guest second vCPU | Out of scope / known gap | Remains `HOST-03` (Deferred, `HOST-02` predecessor); not claimed here |
| Other KVM exit kinds / console | Only `KVM_EXIT_MMIO` on 8250 | Unchanged: UART MMIO byte forwarding is the only exit kind; no SBI DBCN/console, no WFI/idle path, no HSM start/PMU/STA/FWFT/SUSP or SBI v0.1 legacy calls |

Selected scenario (named at K1, before K2): **`kvm-rtos` — a freestanding VS-mode guest OS
runtime on the Linux 7.3 KVM host that drives SBI BASE/TIME/IPI/RFENCE, receives VS timer
and software interrupts, reports deterministic summary/checksum lines over KVM MMIO
console forwarding, and is checkpointed/resumed mid-runtime; host SMP variant
`kvm-rtos-smp` runs the same guest on a 2-hart host.**

## K2 — guest OS runtime, SBI, and VS interrupts

- [tests/linux/workloads/kvm_rtos_init.c](../../tests/linux/workloads/kvm_rtos_init.c):
  freestanding static Linux `/init` (raw riscv64 syscalls, no libc) packaged into the
  deterministic initramfs next to the guest payload. As PID 1 it opens `/dev/kvm`
  (misc 10:232), checks `KVM_GET_API_VERSION == 12`, creates one VM and one vCPU, maps a
  full 64 KiB guest RAM window at GPA `0x8000_0000` (so the guest `.bss` stack is backed),
  loads the flat payload from `/data/kvm-guest.bin`, sets `PC`/`A0` with
  `KVM_SET_ONE_REG`, and loops `KVM_RUN` (up to 4096 exits). On a multi-CPU host
  (`sched_getaffinity` mask with more than one bit) the host first spins a fixed
  300000-iteration loop (~1.2 M simulated steps) before starting the guest so kernel
  printk threads finish boot logging and never interleave with guest console bytes;
  single-hart hosts return immediately. Every exit must be
  `KVM_EXIT_MMIO`, write, `phys_addr == 0x10000000`, `len == 1`; each byte is forwarded
  to stdout. A 64-byte suffix matcher waits for `SIMIR_KVM_GUEST_RTOS_OK\n`, then prints
  `SIMIR_KVM_HOST_DONE` and spins. A guest `SIMIR_KVM_GUEST_FAIL` substring, unexpected
  exit/KVM error, or exit-budget exhaustion prints `SIMIR_KVM_HOST_FAIL stage=<s> rc=<dec>`
  and requests a kernel poweroff so the gate fails closed instead of hanging.
- [tests/linux/workloads/kvm_rtos_guest.S](../../tests/linux/workloads/kvm_rtos_guest.S):
  `.option norvc`, linked at `0x8000_0000`, with a 4 KiB `.bss` stack. The guest prints
  `SIMIR_KVM_GUEST_ENTRY_OK`, calls SBI BASE (spec `0x03000000`, impl id 3, probe mask
  `0x1f` for TIME/IPI/RFENCE/HSM/SRST), installs the VS trap vector, enables
  `sie = SSIE|STIE` and `sstatus.SIE`, arms the Sstc VS timer through SBI TIME
  (`TICK_DELTA = 400000` ticks (a 1.6 M-step timer loop widening the checkpoint window), `TICK_TARGET = 4`), handles each VS timer interrupt
  (`scause` cause 5) in the trap handler (count, SBI TIME re-arm, final disarm `-1`),
  sends an SBI IPI to itself and handles the VS software interrupt (cause 1, clears
  `sip.SSIP`), issues an SBI RFENCE `remote_fence_i`, and prints
  `SIMIR_KVM_GUEST_SBI_OK` plus
  `SIMIR_KVM_GUEST_TICKS timer=4 ipi=1 rfence=0 checksum=0x8777e048f1c53625`
  (FNV-1a over spec, impl id, probe mask, timer count, IPI count, RFENCE error) and
  `SIMIR_KVM_GUEST_RTOS_OK`. Any unexpected exception or failed SBI call prints
  `SIMIR_KVM_GUEST_FAIL` and requests an SBI SRST shutdown.
- [tools/workloads/initrd.py](../../tools/workloads/initrd.py) `kvm-rtos`: compiles the
  host with the existing Linux freestanding flags and the guest with the
  `riscv64-unknown-elf` bare-metal flags, links the guest at `0x80000000`, converts it
  with `llvm-objcopy -O binary`, and packs `/init` plus `/data/kvm-guest.bin` into the
  deterministic newc cpio. Existing initrd names are untouched.
- [tests/linux/workloads.manifest](../../tests/linux/workloads.manifest): `kvm-rtos`
  (`board = virt-hypervisor-aia-1g`, `harts = 1`, `profile = hypervisor-aia`,
  `rootfs = none`, `initrd = required`, `append = console=ttyS0 rdinit=/init`) and
  `kvm-rtos-smp` (`harts = 2`, same initrd). The frozen ext4 rootfs is not modified.
- QEMU 11.1.3 oracle (`-M virt,aia=aplic-imsic,aia-guests=1`, the hypervisor-aia
  oracle CPU, `-m 1G`, `-smp 1`, same firmware/kernel/initrd/append) prints the same
  markers and checksum as simIR; the oracle uses `-smp 1` for `kvm-rtos-smp` for the 50 s
  TCG budget (host SMP is pinned on the simIR side, tracked by `DV-05` for `kvm-smp`).

## K3 — checkpoint/resume equivalence and host SMP

The HOST-01 initrd gate verifies checkpoint/resume equivalence for both KVM gates. For
each entry the normal run also saves its final checkpoint (`<name>.norm.ckpt`). Then:

1. a paused run uses `--checkpoint-at` at `pinned_steps - 2400000` for `kvm-rtos` and
   `pinned_steps - 4600000` for `kvm-rtos-smp` and saves `<name>.mid-<at>.ckpt`; the
   checkpoint lands inside the VS timer loop, after the guest printed
   `SIMIR_KVM_GUEST_SBI_OK` and before the summary line starts;
2. a resumed run restores `<name>.mid.ckpt`, completes at the host done marker, and saves
   `<name>.res.ckpt`;
3. the gate asserts paused stdout + resumed stdout equals the uninterrupted stdout
   byte-for-byte, the resumed stop marker/steps/traps equal the pinned values, the
   paused/resumed stderr carry the checkpoint saved/restored lines, and the resumed final
   checkpoint is byte-identical to the uninterrupted final checkpoint.

Checkpointed state therefore includes VS mode (`hstatus`/VS banks), `stvec`/`sie`/`sstatus`,
`vstimecmp`/`htimedelta`, the guest stack/timer state, the KVM host Linux state, and the
`hypervisor-aia` board devices (IMSIC guest files included). The paused runs stop in the
guest wait loop (`pc=0x80000170`, traps=6266 for `kvm-rtos`; `pc=0x8000016c`, traps=12257
for `kvm-rtos-smp`), confirming the checkpoint captures live VS timer-loop state rather
than a quiescent boundary.

Pinned results:

| Workload | Harts | Steps | Traps | PC | Checksum | QEMU 11.1.3 | Checkpoint/resume |
|---|---:|---:|---:|---|---|---|---|
| `kvm-rtos` | 1 | 178222679 | 6926 | `0xffffffff805d37fa` | 0x8777e048f1c53625 | match | match at step 175822679, 67601662 B |
| `kvm-rtos-smp` | 2 | 364785579 | 12948 | `0xffffffff805d37fa` | 0x8777e048f1c53625 | match | match at step 360185579, 68375898 B |

Existing `kvm-guest` (176068146 steps / 5869 traps) and `kvm-smp` (361478762 / 12079)
rootfs gate pins and the frozen ext4 rootfs stay unchanged.

## K4 — validation, evidence, and limits

- Gate run: `source scripts/env.sh && source .stage/workload-env.sh && cargo test
  --manifest-path src/rust/Cargo.toml -p simctl --test workloads_linux --release
  workloads_r2_initrd -- --ignored --nocapture` with `SIM_WORKLOAD_ONLY=kvm-rtos,kvm-rtos-smp`
  (full initrd gate includes the five existing entries). Output:
  `WORKLOAD_GATE ... qemu=match` and `WORKLOAD_CHECKPOINT ... match` rows; cached under
  `evidence/log/workloads/<digest>/`.
- `scripts/check-docs.sh`, `scripts/check.sh`, and KB eval (150/150) pass after the
  documentation updates; no new Cargo tests were added and the existing test counts are
  unchanged.
- Only the two new KVM initrd entries were executed in this closure gate run
  (`SIM_WORKLOAD_ONLY=kvm-rtos,kvm-rtos-smp`); the five earlier initrd entries and the
  eight ext4 entries keep unchanged manifest sections, initrd builder outputs and pinned
  rows.
- Honest limits: the VS guest is a minimal freestanding guest OS-like runtime, not a full
  Linux guest userspace; VS-stage translation stays bare (no Sv39 guest page tables);
  guest second vCPU preemption is `HOST-03`; WFI/idle, SBI DBCN/console, HSM
  start/PMU/STA/FWFT/SUSP, SBI v0.1 legacy calls, and VS guest external interrupts are not
  exercised; `kvm-smp`/`kvm-rtos-smp` run one vCPU guest; no performance claim is made.
