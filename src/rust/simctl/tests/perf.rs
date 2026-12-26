//! Simulator cost KPIs: Real Time Factor (vs simulated time), MIPS and step factor (vs retired
//! instruction count), plus SMP scaling of instruction count / wall time / step count against
//! hart count. This is the first cut of the E7 wall-time cost profile (design question Q5).
//!
//! These rows measure the cost of the *functional* interpreter on the host. They are not timing
//! model results, hardware predictions or QEMU cycle comparisons (docs/performance/kpis.md, no perf claim).
//! The measurement loop is host wall-clock; the simulated-time axis is the deterministic platform
//! clock (one 10 MHz tick per dispatch by default), never the host clock.
//!
//! The ignored tests print compact `PERF_ROW` lines for the tables in docs/performance/kpis.md. Reproduce
//! from `src/rust`: `source ../../scripts/env.sh && cargo test -p simctl --test perf --release
//! -- --ignored --nocapture`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use fabric::{
    BackendBinding, BackendError, BackendPlan, BackendSpec, Device, RouteSelector, VirtioBackend,
    VirtioDeviceInfo, VirtioQueue,
};
use machine::boot::{
    BootImage, BootMachine, BootStop, LINUX_BOOTARGS, LINUX_FORBIDDEN, RUN_INIT_MARKER,
    prepare_boot,
};
use machine::{BoardSpec, HostBinding, HostPlan, Machine, MemRegion, SmpMachine};
use testkit::Toolchain;

/// Nanoseconds per platform tick at the 10 MHz timebase. Mirrors
/// `fabric::virt::NS_PER_TICK`; inlined because simctl does not link the fabric crate.
const NS_PER_TICK: u64 = 100;

/// `addi t0, t0, 1 ; jal x0, -4` — a two-instruction loop that only ever retires, so the
/// measured step factor is exactly 1 and the row isolates pure dispatch cost.
const SPIN: &[u32] = &[0x0012_8293, 0xffdf_f06f];

/// `li a0, 0x8000_0100 ; loop: addi t0,t0,1 ; sw t0,0(a0) ; lw t0,0(a0) ; jal x0,-12` —
/// a RAM load/store mix, closer to the instruction mix of a Linux boot than the spin loop.
const MEM: &[u32] = &[
    0x0010_0513, // addi a0, x0, 1
    0x01f5_1513, // slli a0, a0, 31
    0x1005_0513, // addi a0, a0, 0x100
    0x0012_8293, // addi t0, t0, 1
    0x0055_2023, // sw t0, 0(a0)
    0x0005_2283, // lw t0, 0(a0)
    0xff5f_f06f, // jal x0, -12
];

/// `wfi ; jal x0, -4` — tight idle loop whose body has no architectural side effects.
/// Only L3 fast-forward recognizes it; L1/L2 execute both instructions every iteration.
const WFI_IDLE: &[u32] = &[0x1050_0073, 0xffdf_f06f];

/// Workloads as (name, code); both run forever and never write test-exit, so a run stops only
/// on the dispatch budget and every dispatch is accounted as retire or trap.
const WORKLOADS: &[(&str, &[u32])] = &[("spin", SPIN), ("mem_loop", MEM)];

/// L3 fast-tier pinned workloads: the two interpreter workloads plus the idle WFI loop.
const FAST_WORKLOADS: &[(&str, &[u32])] =
    &[("spin", SPIN), ("mem_loop", MEM), ("wfi_idle", WFI_IDLE)];

/// Hart counts to scale over; 1 is the single-hart baseline and 8 is `MAX_HARTS`.
const HART_COUNTS: &[u32] = &[1, 2, 4, 8];

/// Dispatches each hart gets in a scaling run, so an `harts`-hart machine runs
/// `harts * PER_HART_DISPATCHES` dispatches and the per-hart work stays constant.
const PER_HART_DISPATCHES: u64 = 500_000;

/// Minimal 64-bit little-endian RISC-V ELF with one PT_LOAD segment holding `code` at `entry`,
/// matching the loader fixture used by the machine unit tests.
fn tiny_elf(entry: u64, code: &[u32]) -> Vec<u8> {
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut b = vec![0u8; (code_off as usize) + bytes.len()];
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
    b[ph + 32..ph + 40].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    b[ph + 40..ph + 48].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[(code_off as usize)..].copy_from_slice(&bytes);
    b
}

/// One measured run: dispatch/trap counters from the machine plus host wall time.
///
/// Retired instructions are exactly `steps - traps`: a hart step either retires one
/// instruction or traps, and the machine accounts for every dispatch. Simulated time is the
/// platform clock the guest sees (`steps * ticks_per_step * NS_PER_TICK`), so RTF compares
/// host cost against guest-visible progress rather than against a host clock guess.
#[derive(Debug, Clone, Copy)]
struct Kpi {
    workload: &'static str,
    harts: u32,
    steps: u64,
    traps: u64,
    ticks_per_step: u64,
    wall_ns: u64,
}

impl Kpi {
    /// Retired instructions: every non-trap dispatch retires exactly one.
    fn insts(&self) -> u64 {
        self.steps - self.traps
    }

    /// Guest-visible simulated time in nanoseconds.
    fn sim_ns(&self) -> u64 {
        self.steps * self.ticks_per_step * NS_PER_TICK
    }

    /// Real Time Factor: host wall time per unit of simulated time. RTF > 1 means the
    /// simulator is slower than the machine it models.
    fn rtf(&self) -> f64 {
        self.wall_ns as f64 / self.sim_ns() as f64
    }

    /// Retired million instructions per host second (aggregate over all harts).
    fn mips(&self) -> f64 {
        self.insts() as f64 / (self.wall_ns as f64 / 1e9) / 1e6
    }

    /// Dispatches consumed per retired instruction (>= 1); the excess is traps and other
    /// non-retiring dispatches.
    fn step_factor(&self) -> f64 {
        self.steps as f64 / self.insts() as f64
    }

    fn ns_per_dispatch(&self) -> f64 {
        self.wall_ns as f64 / self.steps as f64
    }

    fn row(&self) -> String {
        self.row_as("PERF_ROW")
    }

    fn row_as(&self, prefix: &str) -> String {
        format!(
            "{prefix} kind={} harts={} steps={} traps={} insts={} sim_ms={:.3} wall_ms={:.3} \
             ns_per_step={:.1} rtf={:.3} mips={:.4} mips_per_hart={:.4} step_factor={:.6}",
            self.workload,
            self.harts,
            self.steps,
            self.traps,
            self.insts(),
            self.sim_ns() as f64 / 1e6,
            self.wall_ns as f64 / 1e6,
            self.ns_per_dispatch(),
            self.rtf(),
            self.mips(),
            self.mips() / f64::from(self.harts),
            self.step_factor(),
        )
    }
}

fn board(harts: u32) -> BoardSpec {
    BoardSpec::virt().with_harts(harts)
}

/// Dispatches on a throwaway machine before each measurement test, so reported rows are
/// steady-state interpreter cost rather than process warm-up (the first measured run of a
/// process is ~10% slower: sparse-RAM page materialisation and allocator growth).
const WARM_UP_DISPATCHES: u64 = 200_000;

fn warm_up() {
    measure_up("warmup", SPIN, WARM_UP_DISPATCHES);
}

/// Run a single-hart workload for `dispatches` dispatches, timing only the run loop.
fn measure_up(workload: &'static str, code: &[u32], dispatches: u64) -> Kpi {
    measure_up_tier(workload, code, dispatches, machine::PerfTier::Default)
}

fn measure_up_tier(
    workload: &'static str,
    code: &[u32],
    dispatches: u64,
    tier: machine::PerfTier,
) -> Kpi {
    let elf = tiny_elf(0x8000_0000, code);
    let mut m = Machine::new(&elf, &board(1)).expect("load spin guest");
    m.set_perf_tier(tier);
    let ticks = m.memory().clock_ticks();
    let start = Instant::now();
    let r = m.run(dispatches);
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!((r.exit, r.steps), (None, dispatches));
    Kpi {
        workload,
        harts: 1,
        steps: r.steps,
        traps: r.traps,
        ticks_per_step: ticks,
        wall_ns,
    }
}

/// Run an `harts`-hart machine long enough that each hart is dispatched `per_hart` times,
/// timing only the dispatch loop.
fn measure_smp(workload: &'static str, code: &[u32], harts: u32, per_hart: u64) -> Kpi {
    measure_smp_tier(workload, code, harts, per_hart, machine::PerfTier::Default)
}

fn measure_smp_tier(
    workload: &'static str,
    code: &[u32],
    harts: u32,
    per_hart: u64,
    tier: machine::PerfTier,
) -> Kpi {
    let elf = tiny_elf(0x8000_0000, code);
    let mut m = SmpMachine::new(&elf, &board(harts)).expect("load smp guest");
    m.set_perf_tier(tier);
    let ticks = m.memory().clock_ticks();
    let dispatches = u64::from(harts) * per_hart;
    let start = Instant::now();
    let r = m.run(dispatches);
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!((r.exit, r.steps), (None, dispatches));
    Kpi {
        workload,
        harts,
        steps: r.steps,
        traps: r.traps,
        ticks_per_step: ticks,
        wall_ns,
    }
}

/// Derived KPI row from recorded counters of an already-evidenced run (Linux boot gates in
/// docs/adr/0005 and docs/adr/0006), so the table in docs/performance/kpis.md stays reproducible without
/// re-running a minutes-long cold boot.
fn derived(workload: &'static str, harts: u32, steps: u64, traps: u64, wall_ms: u64) -> Kpi {
    Kpi {
        workload,
        harts,
        steps,
        traps,
        ticks_per_step: 1,
        wall_ns: wall_ms * 1_000_000,
    }
}

#[test]
fn kpi_formulas_match_hand_values() {
    // 1000 dispatches, 4 traps, 1 tick per dispatch, 100 ms of host wall time.
    let k = derived("hand", 1, 1_000, 4, 100);
    assert_eq!((k.insts(), k.sim_ns()), (996, 100_000));
    assert!((k.rtf() - 1_000.0).abs() < 1e-9, "rtf {}", k.rtf());
    assert!((k.mips() - 0.009_96).abs() < 1e-9, "mips {}", k.mips());
    assert!((k.step_factor() - 1_000.0 / 996.0).abs() < 1e-9);
    assert!((k.ns_per_dispatch() - 100_000.0).abs() < 1e-9);
    // Two harts halve the per-hart MIPS but not the aggregate.
    let two = derived("hand", 2, 2_000, 8, 200);
    assert!((two.mips() - 0.009_96).abs() < 1e-9, "mips {}", two.mips());
    assert!((two.mips() / 2.0 - 0.004_98).abs() < 1e-9);
}

#[test]
fn linux_gate_rows_are_derived_from_recorded_counters() {
    // UP minimal-init gate (ADR 0005) and SMP minimal-init gate (ADR 0006): 1 tick per dispatch.
    // Wall times are the cached-walk (TLB) arm of the controlled A/B for ADR 0013: same
    // host, same assets, same release profile and same two-gates-in-parallel shape as the
    // uncached arm below. Steps/traps and every byte of both serial logs are identical
    // between the arms, so the wall time is the only thing the TLB changes.
    let up = derived("linux_up", 1, 158_463_660, 33_578, 119_149);
    let smp = derived("linux_smp", 2, 440_314_451, 149_817, 318_963);
    for row in [up, smp] {
        assert_eq!(row.insts(), row.steps - row.traps);
        assert!(row.step_factor() > 1.0 && row.step_factor() < 1.01);
        assert!(row.rtf() > 1.0, "{} rtf {}", row.workload, row.rtf());
        println!("{}", row.row());
    }
    // Uncached-walker arm of the same A/B (evidence under evidence/log/tlb/). Recorded here
    // so the speedup is a checked fact rather than prose: 3.17x UP, 2.90x SMP.
    let up_uncached = derived("linux_up_uncached", 1, 158_463_660, 33_578, 378_134);
    let smp_uncached = derived("linux_smp_uncached", 2, 440_314_451, 149_817, 923_480);
    for (uncached, cached) in [(up_uncached, up), (smp_uncached, smp)] {
        assert_eq!(uncached.steps, cached.steps);
        assert_eq!(uncached.traps, cached.traps);
        let speedup = uncached.wall_ns as f64 / cached.wall_ns as f64;
        assert!(
            (2.8..3.3).contains(&speedup),
            "{} speedup {speedup}",
            cached.workload
        );
        println!("{}", uncached.row());
        println!(
            "PERF_SCALE workload={} harts={} tlb_speedup={speedup:.3}",
            cached.workload, cached.harts
        );
    }
}

#[test]
fn dispatch_and_trap_accounting_is_exact_up_and_smp() {
    // Only the default test that touches the interpreter: cheap, deterministic, no wall time.
    // The spin loop never traps and never exits, so steps are all retired instructions.
    for harts in [1u32, 4] {
        let per_hart = 8u64;
        let elf = tiny_elf(0x8000_0000, SPIN);
        let mut m = SmpMachine::new(&elf, &board(harts)).expect("load smp guest");
        let r = m.run(u64::from(harts) * per_hart);
        assert_eq!(r.exit, None);
        assert_eq!(r.steps, u64::from(harts) * per_hart);
        assert_eq!(r.traps, 0);
        let k = Kpi {
            workload: "spin",
            harts,
            steps: r.steps,
            traps: r.traps,
            ticks_per_step: m.memory().clock_ticks(),
            wall_ns: 1,
        };
        assert_eq!(
            k.insts(),
            k.steps,
            "retire-only run retires one instruction per dispatch"
        );
        assert!((k.step_factor() - 1.0).abs() < 1e-12);
        // Round-robin from hart 0 with a total dispatch count divisible by `harts` gives every
        // hart exactly `per_hart` dispatches: half of them are the incrementing addi.
        for hartid in 0..harts {
            let state = m.state(hartid).expect("hart exists");
            assert_eq!(state.read_x(isa::Reg::X(5)), per_hart / 2);
            assert_eq!(state.pc(), 0x8000_0000);
        }
    }
}

/// Single-hart cost profile of the functional interpreter (RTF / MIPS / step factor).
#[test]
#[ignore = "wall-time measurement; prints PERF_ROW for docs/performance/kpis.md"]
fn simulator_cost_kpis() {
    warm_up();
    for (name, code) in WORKLOADS {
        for _ in 0..2 {
            println!("{}", measure_up(name, code, 2_000_000).row());
        }
    }
}

/// L2 semantic tier single-hart cost rows for the same pinned workloads.
#[test]
#[ignore = "wall-time measurement; prints PERF_ROW for docs/performance/kpis.md"]
fn semantic_tier_kpis() {
    warm_up();
    for (name, code) in WORKLOADS {
        for _ in 0..2 {
            println!(
                "{}",
                measure_up_tier(name, code, 2_000_000, machine::PerfTier::Semantic).row()
            );
        }
    }
}

#[test]
fn semantic_tier_matches_default_observations_and_checkpoint() {
    for (_, code) in WORKLOADS {
        let elf = tiny_elf(0x8000_0000, code);
        let mut l1 = Machine::new(&elf, &board(1)).expect("load l1");
        let mut l2 = Machine::new(&elf, &board(1)).expect("load l2");
        l2.set_perf_tier(machine::PerfTier::Semantic);
        let mut trace1 = ir::event::EventTrace::new();
        let mut trace2 = ir::event::EventTrace::new();
        let r1 = l1.run_observed(50_000, &mut trace1);
        let r2 = l2.run_observed(50_000, &mut trace2);
        assert_eq!(r1.exit, r2.exit);
        assert_eq!(r1.steps, r2.steps);
        assert_eq!(r1.traps, r2.traps);
        assert_eq!(l1.state().pc(), l2.state().pc());
        for reg in 0..32 {
            let r = isa::Reg::X(reg);
            assert_eq!(l1.state().read_x(r), l2.state().read_x(r));
        }
        assert_eq!(trace1, trace2);
        assert_eq!(
            l1.save_checkpoint().expect("l1 checkpoint"),
            l2.save_checkpoint().expect("l2 checkpoint")
        );
    }
}

/// L3 fast-tier throughput rows: pinned single-hart, multi-hart and boot-path idle workloads.
/// These rows make no deterministic observation claim (ADR 0027).
#[test]
#[ignore = "wall-time measurement; prints PERF_ROW/PERF_BOOT for docs/performance/kpis.md"]
fn l3_fast_tier_kpis() {
    warm_up();
    for (name, code) in FAST_WORKLOADS {
        for _ in 0..2 {
            println!(
                "{}",
                measure_up_tier(name, code, 2_000_000, machine::PerfTier::Fast).row()
            );
        }
    }
    for (name, code) in FAST_WORKLOADS {
        for _ in 0..2 {
            println!(
                "{}",
                measure_smp_tier(name, code, 4, 500_000, machine::PerfTier::Fast).row()
            );
        }
    }
    for _ in 0..2 {
        println!("{}", measure_boot_idle_fast().row_as("PERF_BOOT"));
    }
}

/// PERF-05 A1 direct-memory adapter: pinned shared-RAM rows under the L2 tier contract.
#[test]
#[ignore = "wall-time measurement; prints direct-memory PERF_ROW rows"]
fn direct_memory_kpis() {
    warm_up();
    for (name, code) in SHARED_WORKLOADS {
        for _ in 0..2 {
            println!(
                "{}",
                measure_shared_tier(name, code, 2_000_000, machine::PerfTier::Semantic).row()
            );
        }
    }
}

const SHARED_WORKLOADS: &[(&str, &[u32])] = &[("shared_spin", SPIN), ("shared_mem_loop", MEM)];

/// Paired default-tier shared-RAM baselines for A1 direct-memory rows.
#[test]
#[ignore = "wall-time measurement; prints direct-memory default PERF_ROW rows"]
fn direct_memory_baseline_kpis() {
    warm_up();
    for (name, code) in SHARED_WORKLOADS {
        for _ in 0..2 {
            println!(
                "{}",
                measure_shared_tier(name, code, 2_000_000, machine::PerfTier::Default).row()
            );
        }
    }
}

#[derive(Debug)]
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

fn shared_machine(code: &[u32], tier: machine::PerfTier) -> Machine {
    let elf = tiny_elf(0x8000_0000, code);
    let mut board = BoardSpec::virt_full();
    board.ram = vec![MemRegion::new(0x8000_0000, 0x10_0000)];
    let selector = RouteSelector::NodePath("/soc/virtio_mmio@10001000".to_string());
    let plan = BackendPlan {
        bindings: vec![BackendBinding {
            selector: selector.clone(),
            spec: BackendSpec::VhostUser {
                socket: "/run/simir-perf.sock".into(),
            },
        }],
        routes: Vec::new(),
    };
    let hosts = HostPlan {
        bindings: vec![HostBinding {
            selector,
            backend: Box::new(StubBackend),
        }],
    };
    let mut m = Machine::with_hosts(&elf, &board, &plan, hosts, None).expect("shared machine");
    m.set_perf_tier(tier);
    m
}

fn measure_shared_tier(
    workload: &'static str,
    code: &[u32],
    dispatches: u64,
    tier: machine::PerfTier,
) -> Kpi {
    let mut m = shared_machine(code, tier);
    let ticks = m.memory().clock_ticks();
    let start = Instant::now();
    let r = m.run(dispatches);
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!((r.exit, r.steps), (None, dispatches));
    Kpi {
        workload,
        harts: 1,
        steps: r.steps,
        traps: r.traps,
        ticks_per_step: ticks,
        wall_ns,
    }
}

/// Paired idle baselines for L3 evidence: default and semantic execute the WFI loop normally.
#[test]
#[ignore = "wall-time measurement; prints L3 idle baseline PERF_ROW/PERF_BOOT rows"]
fn l3_idle_baseline_kpis() {
    warm_up();
    for tier in [machine::PerfTier::Default, machine::PerfTier::Semantic] {
        for _ in 0..2 {
            println!(
                "{}",
                measure_up_tier("wfi_idle", WFI_IDLE, 2_000_000, tier).row()
            );
            println!(
                "{}",
                measure_smp_tier("wfi_idle", WFI_IDLE, 4, 500_000, tier).row()
            );
            println!("{}", measure_boot_idle(tier).row_as("PERF_BOOT"));
        }
    }
}

fn measure_boot_idle_fast() -> Kpi {
    measure_boot_idle(machine::PerfTier::Fast)
}

fn measure_boot_idle(tier: machine::PerfTier) -> Kpi {
    let board = BoardSpec::virt();
    let mut fw = vec![0u8; 0x1000];
    let code: Vec<u8> = WFI_IDLE.iter().flat_map(|w| w.to_le_bytes()).collect();
    fw[..code.len()].copy_from_slice(&code);
    let kernel = vec![0u8; 0x1000];
    let initrd = vec![0u8; 0x1000];
    let (layout, dtb) =
        prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).expect("prepare idle boot");
    let image = BootImage {
        firmware: &fw,
        kernel: &kernel,
        initrd: &initrd,
        dtb: &dtb,
    };
    let mut m = BootMachine::new(&board, layout, &image).expect("idle boot machine");
    m.set_perf_tier(tier);
    let ticks = m.memory().clock_ticks();
    let start = Instant::now();
    let r = m.run(2_000_000, None, &[]);
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!(r.stop, BootStop::MaxSteps);
    assert_eq!((r.steps, r.traps), (2_000_000, 0));
    Kpi {
        workload: "boot_idle",
        harts: 1,
        steps: r.steps,
        traps: r.traps,
        ticks_per_step: ticks,
        wall_ns,
    }
}

#[test]
fn fast_tier_wfi_idle_fast_forwards_and_preserves_guest_state() {
    let elf = tiny_elf(0x8000_0000, WFI_IDLE);
    let mut default = Machine::new(&elf, &board(1)).expect("load default");
    let mut fast = Machine::new(&elf, &board(1)).expect("load fast");
    fast.set_perf_tier(machine::PerfTier::Fast);
    let r1 = default.run(100_000);
    let r2 = fast.run(100_000);
    assert_eq!((r1.exit, r1.steps, r1.traps), (r2.exit, r2.steps, r2.traps));
    assert_eq!(default.state().pc(), fast.state().pc());
    for reg in 0..32 {
        let r = isa::Reg::X(reg);
        assert_eq!(default.state().read_x(r), fast.state().read_x(r));
    }
    // Checkpoint APIs reject the relaxed tier; default remains checkpointable.
    assert!(default.save_checkpoint().is_ok());
    let err = fast
        .save_checkpoint()
        .expect_err("fast checkpoint rejected");
    assert!(err.to_string().contains("L3 fast tier"), "{err}");
    let bytes = default.save_checkpoint().expect("default checkpoint");
    let err = fast
        .restore_checkpoint(&bytes)
        .expect_err("fast restore rejected");
    assert!(err.to_string().contains("L3 fast tier"), "{err}");

    // Non-idle workloads keep bit-identical state under the fast tier.
    for (_, code) in WORKLOADS {
        let elf = tiny_elf(0x8000_0000, code);
        let mut d = Machine::new(&elf, &board(1)).expect("load default");
        let mut f = Machine::new(&elf, &board(1)).expect("load fast");
        f.set_perf_tier(machine::PerfTier::Fast);
        let rd = d.run(50_000);
        let rf = f.run(50_000);
        assert_eq!((rd.exit, rd.steps, rd.traps), (rf.exit, rf.steps, rf.traps));
        assert_eq!(d.state().pc(), f.state().pc());
        for reg in 0..32 {
            let r = isa::Reg::X(reg);
            assert_eq!(d.state().read_x(r), f.state().read_x(r));
        }
    }
}

#[test]
fn fast_tier_smp_idle_fast_forwards_and_preserves_hart_state() {
    let elf = tiny_elf(0x8000_0000, WFI_IDLE);
    let mut default = SmpMachine::new(&elf, &board(2)).expect("load default smp");
    let mut fast = SmpMachine::new(&elf, &board(2)).expect("load fast smp");
    fast.set_perf_tier(machine::PerfTier::Fast);
    let rd = default.run(100_000);
    let rf = fast.run(100_000);
    assert_eq!((rd.exit, rd.steps, rd.traps), (rf.exit, rf.steps, rf.traps));
    for hartid in 0..2 {
        let d = default.state(hartid).expect("default hart");
        let f = fast.state(hartid).expect("fast hart");
        assert_eq!(d.pc(), f.pc());
        for reg in 0..32 {
            let r = isa::Reg::X(reg);
            assert_eq!(d.read_x(r), f.read_x(r));
        }
    }
}

/// Instruction count, wall time, step count and MIPS against hart count at fixed per-hart work.
#[test]
#[ignore = "wall-time measurement; prints PERF_ROW for docs/performance/kpis.md"]
fn smp_hart_count_scaling() {
    warm_up();
    for (name, code) in WORKLOADS {
        let mut prev: Option<Kpi> = None;
        for &harts in HART_COUNTS {
            let k = measure_smp(name, code, harts, PER_HART_DISPATCHES);
            if let Some(base) = prev {
                println!(
                    "PERF_SCALE workload={name} harts={}->{} insts_ratio={:.3} \
                     steps_ratio={:.3} wall_ratio={:.3} mips_ratio={:.3} rtf_ratio={:.3}",
                    base.harts,
                    k.harts,
                    k.insts() as f64 / base.insts() as f64,
                    k.steps as f64 / base.steps as f64,
                    k.wall_ns as f64 / base.wall_ns as f64,
                    k.mips() / base.mips(),
                    k.rtf() / base.rtf(),
                );
            }
            println!("{}", k.row());
            prev = Some(k);
        }
    }
}

// ---------------------------------------------------------------------------
// Full Linux boot scaling (phased: firmware, SMP bring-up, kernel, init)
// ---------------------------------------------------------------------------

const LINUX_PHASED_MAX_STEPS: u64 = 8_000_000_000;
const LINUX_PHASED_DEADLINE: Duration = Duration::from_secs(6 * 3600);
const BOOT_CHUNK_STEPS: u64 = 10_000_000;
/// OpenSBI prints this right before jumping to the kernel (same marker as linux_boot.rs).
const MARK_FIRMWARE_DONE: &str = "Domain0 Next Address        : 0x0000000080200000";
/// Printed by tests/linux/init.c once userspace init has run.
const MARK_INIT_OK: &str = "SIMIR_LINUX_INIT_OK";

/// Flags copied from linux_boot.rs so the perf harness builds the same initramfs without
/// touching the gate's cached digest (the gate hashes its own test executable).
const MINIMAL_CC_ARGS: &[&str] = &[
    "--target=riscv64-unknown-elf",
    "-march=rv64gc",
    "-mabi=lp64",
    "-mcmodel=medany",
    "-O2",
    "-nostdlib",
    "-ffreestanding",
    "-fno-pic",
    "-fno-stack-protector",
    "-c",
];
const MINIMAL_LD_ARGS: &[&str] = &[
    "-m",
    "elf64lriscv",
    "--no-relax",
    "-Ttext=0x10000",
    "-e",
    "_start",
    "-o",
];

fn run_tool(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("spawn {what}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "{what} failed ({}): {}{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

fn append_newc(out: &mut Vec<u8>, name: &str, mode: u32, data: &[u8]) {
    let mut hdr = String::from("070701");
    for v in [
        1u32,
        mode,
        0,
        0,
        1,
        0,
        data.len() as u32,
        0,
        0,
        0,
        0,
        (name.len() + 1) as u32,
        0,
    ] {
        hdr.push_str(&format!("{v:08x}"));
    }
    out.extend_from_slice(hdr.as_bytes());
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// Build the minimal newc initramfs (tests/linux/init.c) into memory under a per-test temp dir,
/// so parallel hart-count measurements never share artifacts.
fn minimal_initramfs(tc: &Toolchain, harts: u32) -> Result<Vec<u8>, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .map_err(|e| format!("repo root: {e}"))?;
    let src = root.join("tests/linux/init.c");
    let dir =
        std::env::temp_dir().join(format!("simir-perf-initrd-{}-{harts}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let obj = dir.join("init.o");
    let elf = dir.join("init.elf");
    let mut cc = Command::new(&tc.cc);
    cc.args(MINIMAL_CC_ARGS);
    cc.arg(&src).arg("-o").arg(&obj);
    run_tool(&mut cc, "compile Linux init")?;
    let mut ld = Command::new(&tc.lld);
    ld.args(MINIMAL_LD_ARGS);
    ld.arg(&elf).arg(&obj);
    run_tool(&mut ld, "link Linux init")?;
    let elf_bytes = fs::read(&elf).map_err(|e| format!("read {}: {e}", elf.display()))?;
    let _ = fs::remove_dir_all(&dir);
    let mut bytes = Vec::new();
    append_newc(&mut bytes, "init", 0o100755, &elf_bytes);
    append_newc(&mut bytes, "TRAILER!!!", 0, &[]);
    Ok(bytes)
}

fn output_tail(output: &str, lines: usize) -> String {
    output
        .lines()
        .rev()
        .take(lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
}

/// Full Linux boot from reset to `SIMIR_LINUX_INIT_OK`, split into phases by exact serial
/// markers: firmware (OpenSBI -> kernel jump), SMP bring-up (harts > 1), kernel (up to
/// `Run /init as init process`) and init. Each phase prints a `PERF_BOOT` row (delta counters
/// and delta wall time) plus a `total` row. Chunked with progress lines so a long cold boot
/// stays observable; the run panics on forbidden markers, early exit or budget/deadline.
fn measure_linux_boot_phased(harts: u32) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root");
    let tc = Toolchain::from_env(&root).expect("toolchain");
    let env_path = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("{name} is not set (source scripts/env.sh)"))
    };
    let fw = fs::read(env_path("SIM_LINUX_FW")).expect("read firmware");
    let kernel = fs::read(env_path("SIM_LINUX_KERNEL")).expect("read kernel");
    let initrd = minimal_initramfs(&tc, harts).expect("build minimal initramfs");
    let board = BoardSpec::virt_1g().with_harts(harts);
    let (layout, dtb) =
        prepare_boot(&board, &fw, &kernel, &initrd, LINUX_BOOTARGS).expect("prepare Linux boot");
    let image = BootImage {
        firmware: &fw,
        kernel: &kernel,
        initrd: &initrd,
        dtb: &dtb,
    };
    let mut m = BootMachine::new(&board, layout, &image).expect("boot machine");
    let ticks = m.memory().clock_ticks();
    let smp_mark = format!("smp: Brought up 1 node, {harts} CPUs");
    let mut phases: Vec<(&str, &str)> = vec![("firmware", MARK_FIRMWARE_DONE)];
    if harts > 1 {
        phases.push(("smp_up", smp_mark.as_str()));
    }
    phases.push(("kernel", RUN_INIT_MARKER));
    phases.push(("init", MARK_INIT_OK));

    let start = Instant::now();
    let mut budget = 0u64;
    let mut prev_steps = 0u64;
    let mut prev_traps = 0u64;
    let mut prev_wall = 0u64;
    for (phase, marker) in phases {
        let mut done: Option<(u64, u64)> = None;
        while budget < LINUX_PHASED_MAX_STEPS && start.elapsed() < LINUX_PHASED_DEADLINE {
            budget = (budget + BOOT_CHUNK_STEPS).min(LINUX_PHASED_MAX_STEPS);
            let r = m.run(budget, Some(marker), LINUX_FORBIDDEN);
            println!(
                "PERF_BOOT_PROGRESS harts={harts} phase={phase} steps={} traps={} wall_s={:.1}",
                r.steps,
                r.traps,
                start.elapsed().as_secs_f64()
            );
            if !matches!(r.stop, BootStop::MaxSteps) {
                match &r.stop {
                    BootStop::Marker(hit) if hit == marker => done = Some((r.steps, r.traps)),
                    other => panic!(
                        "phased Linux boot failed: harts={harts} phase={phase} stop={other:?}\n--- output tail ---\n{}",
                        output_tail(&m.output(), 12)
                    ),
                }
                break;
            }
        }
        let Some((steps, traps)) = done else {
            panic!(
                "phased Linux boot ran out of budget/deadline: harts={harts} phase={phase} steps={} wall_s={:.1}\n--- output tail ---\n{}",
                m.steps(),
                start.elapsed().as_secs_f64(),
                output_tail(&m.output(), 12)
            )
        };
        let now_ns = start.elapsed().as_nanos() as u64;
        println!(
            "PERF_MARKER harts={harts} phase={phase} steps={steps} traps={traps} marker={marker}"
        );
        let k = Kpi {
            workload: phase,
            harts,
            steps: steps - prev_steps,
            traps: traps - prev_traps,
            ticks_per_step: ticks,
            wall_ns: now_ns - prev_wall,
        };
        println!("{}", k.row_as("PERF_BOOT"));
        prev_steps = steps;
        prev_traps = traps;
        prev_wall = now_ns;
    }
    let total = Kpi {
        workload: "total",
        harts,
        steps: prev_steps,
        traps: prev_traps,
        ticks_per_step: ticks,
        wall_ns: prev_wall,
    };
    println!("{}", total.row_as("PERF_BOOT"));
}

/// L2 IR/dialect fusion observed-path rows: default recomputes IR effects per commit;
/// semantic reuses the derived fusion cache while emitting the same events.
struct NullSink;

impl ir::EventSink for NullSink {
    fn on_event(&mut self, _event: ir::Event) {}
}

fn measure_observed_tier(
    workload: &'static str,
    code: &[u32],
    dispatches: u64,
    tier: machine::PerfTier,
) -> Kpi {
    let elf = tiny_elf(0x8000_0000, code);
    let mut m = Machine::new(&elf, &board(1)).expect("load observed guest");
    m.set_perf_tier(tier);
    let ticks = m.memory().clock_ticks();
    let mut sink = NullSink;
    let start = Instant::now();
    let r = m.run_observed(dispatches, &mut sink);
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!((r.exit, r.steps), (None, dispatches));
    Kpi {
        workload,
        harts: 1,
        steps: r.steps,
        traps: r.traps,
        ticks_per_step: ticks,
        wall_ns,
    }
}

#[test]
#[ignore = "wall-time measurement; prints observed-path PERF_ROW rows"]
fn semantic_fusion_kpis() {
    warm_up();
    for (name, code) in WORKLOADS {
        let (l1, l2) = if *name == "spin" {
            ("observed_spin_l1", "observed_spin_l2")
        } else {
            ("observed_mem_loop_l1", "observed_mem_loop_l2")
        };
        for (workload, tier) in [
            (l1, machine::PerfTier::Default),
            (l2, machine::PerfTier::Semantic),
        ] {
            for _ in 0..2 {
                println!(
                    "{}",
                    measure_observed_tier(workload, code, 500_000, tier).row()
                );
            }
        }
    }
}

/// Boot console scan gate rows: slice access vs length-only gate over an idle UART.
#[test]
#[ignore = "wall-time measurement; prints BootMachine scan PERF_ROW rows"]
fn boot_scan_gate_kpis() {
    let memory = machine::Memory::new(&BoardSpec::virt()).expect("virt memory");
    const ITERATIONS: u64 = 2_000_000;
    for (workload, use_len) in [("boot_scan_slice", false), ("boot_scan_len", true)] {
        for _ in 0..2 {
            let start = Instant::now();
            let mut sum = 0usize;
            for _ in 0..ITERATIONS {
                let len = if use_len {
                    memory.uart_output_len()
                } else {
                    memory.uart_output().len()
                };
                sum = sum.wrapping_add(std::hint::black_box(len));
            }
            std::hint::black_box(sum);
            let wall_ns = start.elapsed().as_nanos() as u64;
            println!(
                "{}",
                Kpi {
                    workload,
                    harts: 1,
                    steps: ITERATIONS,
                    traps: 0,
                    ticks_per_step: 1,
                    wall_ns,
                }
                .row()
            );
        }
    }
}

/// L2 direct-memory bulk rows: byte-wise canonical fallback vs shared-RAM slice copy.
fn measure_shared_bulk(tier: machine::PerfTier) -> Kpi {
    let mut m = shared_machine(SPIN, tier);
    let ticks = m.memory().clock_ticks();
    let input = vec![0xa5u8; 64 * 1024];
    let mut output = vec![0u8; 64 * 1024];
    const ITERATIONS: u64 = 256;
    let start = Instant::now();
    for index in 0..ITERATIONS {
        let addr = 0x8000_0000 + (index % 8) * 64 * 1024;
        let mut direct = m.memory_mut().direct_memory();
        direct.write_bytes(addr, &input).expect("bulk write");
        direct.read_bytes(addr, &mut output).expect("bulk read");
        assert_eq!(output[0], 0xa5);
    }
    let wall_ns = start.elapsed().as_nanos() as u64;
    Kpi {
        workload: "shared_bulk",
        harts: 1,
        steps: ITERATIONS,
        traps: 0,
        ticks_per_step: ticks,
        wall_ns,
    }
}

#[test]
#[ignore = "wall-time measurement; prints direct-memory bulk PERF_ROW rows"]
fn direct_bulk_kpis() {
    for tier in [machine::PerfTier::Default, machine::PerfTier::Semantic] {
        for _ in 0..2 {
            println!("{}", measure_shared_bulk(tier).row());
        }
    }
}

/// L3 host multi-threading leaf rows: independent-machine batch with 1 vs 4 host threads.
#[test]
#[ignore = "wall-time measurement; prints parallel-batch PERF_ROW rows"]
fn parallel_batch_kpis() {
    warm_up();
    let jobs: Vec<machine::ParallelJob> = (0..4)
        .map(|index| machine::ParallelJob {
            board: BoardSpec::virt(),
            elf: tiny_elf(0x8000_0000, if index % 2 == 0 { SPIN } else { MEM }),
            max_steps: 500_000,
        })
        .collect();
    for (workload, threads) in [("parallel_batch_1", 1usize), ("parallel_batch_4", 4)] {
        for _ in 0..2 {
            let start = Instant::now();
            let results =
                machine::run_parallel(&jobs, machine::PerfTier::Fast, threads).expect("parallel");
            let wall_ns = start.elapsed().as_nanos() as u64;
            let steps: u64 = results.iter().map(|result| result.steps).sum();
            let traps: u64 = results.iter().map(|result| result.traps).sum();
            println!(
                "{}",
                Kpi {
                    workload,
                    harts: 4,
                    steps,
                    traps,
                    ticks_per_step: 1,
                    wall_ns,
                }
                .row()
            );
        }
    }
}

/// Checkpoint L1 rows: save/restore a 16 MiB sparse-RAM machine (SHA-256 + copy path).
#[test]
#[ignore = "wall-time measurement; prints checkpoint PERF_ROW rows"]
fn checkpoint_kpis() {
    let elf = tiny_elf(0x8000_0000, SPIN);
    let board = BoardSpec::virt();
    for workload in ["checkpoint_save_16m", "checkpoint_restore_16m"] {
        for _ in 0..2 {
            let mut m = Machine::new(&elf, &board).expect("load checkpoint guest");
            m.memory_mut()
                .zero_range(0x8000_0000, 16 * 1024 * 1024)
                .expect("allocate sparse pages");
            let checkpoint = m.save_checkpoint().expect("checkpoint save");
            let mut target = Machine::new(&elf, &board).expect("load restore target");
            let start = Instant::now();
            if workload == "checkpoint_save_16m" {
                let bytes = m.save_checkpoint().expect("timed save");
                assert_eq!(bytes.len(), checkpoint.len());
            } else {
                target
                    .restore_checkpoint(&checkpoint)
                    .expect("timed restore");
            }
            let wall_ns = start.elapsed().as_nanos() as u64;
            println!(
                "{}",
                Kpi {
                    workload,
                    harts: 1,
                    steps: 1,
                    traps: 0,
                    ticks_per_step: 1,
                    wall_ns,
                }
                .row()
            );
        }
    }
}

/// ACC-03 host-SIMD rows: selected RVV integer ops and accel vector/matrix kernels with the
/// scalar L1 path vs the L2 semantic backend (runtime feature probe + scalar fallback).
const RVV_SIMD_LOOP: &[u32] = &[
    0x6000_0293, // li t0, 0x600 (mstatus.VS Initial)
    0x3002_a073, // csrs mstatus, t0
    0xcd02_7057, // vsetivli zero, 4, e32, m1, ta, ma
    0x0211_01d7, // vadd.vv v3, v1, v2
    0x9611_2257, // vmul.vv v4, v1, v2
    0xb620_a2d7, // vmacc.vv v5, v1, v2
    0xff5f_f06f, // jal zero, -12
];

fn measure_rvv_simd(workload: &'static str, tier: machine::PerfTier, dispatches: u64) -> Kpi {
    let elf = tiny_elf(0x8000_0000, RVV_SIMD_LOOP);
    let profile =
        isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x();
    let mut m = Machine::with_profile(&elf, profile, &board(1)).expect("load rvv simd guest");
    m.set_perf_tier(tier);
    let ticks = m.memory().clock_ticks();
    let start = Instant::now();
    let r = m.run(dispatches);
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!((r.exit, r.steps, r.traps), (None, dispatches, 0));
    Kpi {
        workload,
        harts: 1,
        steps: r.steps,
        traps: r.traps,
        ticks_per_step: ticks,
        wall_ns,
    }
}

fn accel_service_step(device: &mut accel::NpuDevice, shared: &mut [u8], base: u64) {
    device.step_quantum();
    if let Some(request) = device.take_dma() {
        let start = (request.addr - base) as usize;
        let len = request.bytes.len();
        let data = if request.write {
            shared[start..start + len].copy_from_slice(&request.bytes);
            request.bytes.clone()
        } else {
            shared[start..start + len].to_vec()
        };
        device.complete_dma(request, data).expect("complete dma");
    }
    device.drain_events(None);
}

fn measure_accel_vec_mac(workload: &'static str, simd: bool, commands: u64) -> (Kpi, u64) {
    const BASE: u64 = 0x8000_0000;
    let mut device = accel::NpuDevice::new(0x102000, 0x1000, 4096).expect("accel device");
    device.set_simd_enabled(simd);
    let mut shared = vec![0u8; 0x4000];
    for lane in 0..8usize {
        shared[0x1000 + lane * 4..0x1000 + lane * 4 + 4]
            .copy_from_slice(&(lane as u32 + 1).to_le_bytes());
        shared[0x2000 + lane * 4..0x2000 + lane * 4 + 4]
            .copy_from_slice(&(lane as u32 + 9).to_le_bytes());
    }
    device
        .push_command(accel::Command::DmaIn {
            shared: BASE + 0x1000,
            tcm: accel::TcmId::Itcm,
            tcm_offset: 0,
            len: 32,
        })
        .expect("dma in a");
    device
        .push_command(accel::Command::DmaIn {
            shared: BASE + 0x2000,
            tcm: accel::TcmId::Itcm,
            tcm_offset: 32,
            len: 32,
        })
        .expect("dma in b");
    for _ in 0..2 {
        accel_service_step(&mut device, &mut shared, BASE);
    }
    let command = accel::Command::VecMac {
        a_tcm_offset: 0,
        b_tcm_offset: 32,
        out_tcm_offset: 0,
        op: accel::AluOp::Mac,
        lanes: 8,
    };
    let start = Instant::now();
    let mut issued = 0u64;
    while issued < commands {
        let batch = (commands - issued).min(accel::QUEUE_DEPTH as u64);
        for _ in 0..batch {
            device.push_command(command.clone()).expect("vec mac");
        }
        for _ in 0..batch {
            device.step_quantum();
            device.drain_events(None);
        }
        issued += batch;
    }
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!(device.error(), None);
    let out = device
        .dtcm()
        .read_accel(0, 32)
        .expect("read vec mac output");
    assert_eq!(out.len(), 32);
    let checksum = accel::fnv1a64(&out);
    (
        Kpi {
            workload,
            harts: 1,
            steps: commands,
            traps: 0,
            ticks_per_step: 1,
            wall_ns,
        },
        checksum,
    )
}

fn measure_accel_matmul_i8(workload: &'static str, simd: bool, reps: u64) -> (Kpi, u64) {
    const BASE: u64 = 0x8000_0000;
    const N: u32 = 32;
    const BYTES: usize = (N * N) as usize;
    let mut device = accel::NpuDevice::new(0x102000, 0x1000, 4096).expect("accel device");
    device.set_simd_enabled(simd);
    let mut shared = vec![0u8; 0x8000];
    for i in 0..BYTES {
        shared[0x1000 + i] = (i as i8).wrapping_mul(3) as u8;
        shared[0x2000 + i] = (i as i8).wrapping_mul(5).wrapping_add(1) as u8;
    }
    for tile in 0..3u32 {
        device
            .write(accel::REG_MATRIX_TILE, 4, u64::from(tile))
            .unwrap();
        device.write(accel::REG_MATRIX_MTYPE, 4, 0).unwrap();
        device
            .write(accel::REG_MATRIX_ROWS, 4, u64::from(N))
            .unwrap();
        device
            .write(accel::REG_MATRIX_COLS, 4, u64::from(N))
            .unwrap();
    }
    // Load A (DTCM 0..1024) and B (DTCM 1024..2048) in 256-byte DMA chunks.
    for (chunk, (shared_base, tcm_base)) in [(BASE + 0x1000, 0u32), (BASE + 0x2000, 1024u32)]
        .into_iter()
        .enumerate()
    {
        for part in 0..4u32 {
            let offset = part * 256;
            device
                .push_command(accel::Command::DmaIn {
                    shared: shared_base + u64::from(offset),
                    tcm: accel::TcmId::Dtcm,
                    tcm_offset: tcm_base + offset,
                    len: 256,
                })
                .unwrap_or_else(|e| panic!("dma chunk {chunk}/{part}: {e}"));
        }
    }
    for _ in 0..8 {
        accel_service_step(&mut device, &mut shared, BASE);
    }
    device
        .push_command(accel::Command::MatLoad {
            tile: 0,
            dtcm_offset: 0,
            stride: N,
        })
        .unwrap();
    device
        .push_command(accel::Command::MatLoad {
            tile: 1,
            dtcm_offset: 1024,
            stride: N,
        })
        .unwrap();
    for _ in 0..2 {
        device.step_quantum();
        device.drain_events(None);
    }
    assert_eq!(device.error(), None);
    let command = accel::Command::MatMul {
        a: 0,
        b: 1,
        c: 2,
        flags: 0,
    };
    let start = Instant::now();
    let mut issued = 0u64;
    while issued < reps {
        let batch = (reps - issued).min(accel::QUEUE_DEPTH as u64);
        for _ in 0..batch {
            device.push_command(command.clone()).expect("matmul");
        }
        for _ in 0..batch {
            device.step_quantum();
            device.drain_events(None);
        }
        issued += batch;
    }
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!(device.error(), None);
    let tile = device.tile(2).expect("tile 2");
    assert_eq!(tile.bytes().len(), BYTES);
    let checksum = accel::fnv1a64(tile.bytes());
    (
        Kpi {
            workload,
            harts: 1,
            steps: reps,
            traps: 0,
            ticks_per_step: 1,
            wall_ns,
        },
        checksum,
    )
}

fn measure_simt_run(workload: &'static str, kernel: simt::Kernel, commands: u64) -> (Kpi, u64) {
    const BASE: u64 = 0x8000_0000;
    let mut device = simt::SimtDevice::new(0x103000, 0x1000, 4096).expect("simt device");
    let mut shared = vec![0u8; 0x4000];
    for lane in 0..8usize {
        let x = simt::WORKLOAD_X[lane].to_le_bytes();
        let y = simt::WORKLOAD_Y[lane].to_le_bytes();
        shared[0x1000 + lane * 4..0x1000 + lane * 4 + 4].copy_from_slice(&x);
        shared[0x2000 + lane * 4..0x2000 + lane * 4 + 4].copy_from_slice(&y);
    }
    for (shared_addr, offset) in [(BASE + 0x1000, 0u32), (BASE + 0x2000, 32u32)] {
        device
            .push_command(simt::Command::DmaIn {
                shared: shared_addr,
                shared_offset: offset,
                len: 32,
            })
            .expect("simt dma in");
    }
    for _ in 0..2 {
        device.step_quantum();
        device.drain_events(None);
        if let Some(request) = device.take_dma() {
            let start = (request.addr - BASE) as usize;
            let data = shared[start..start + request.bytes.len()].to_vec();
            device
                .complete_dma(request, data)
                .expect("simt dma complete");
        }
    }
    let command = simt::Command::Run {
        kernel: kernel.tag(),
        x_offset: 0,
        y_offset: 32,
        out_offset: 64,
    };
    let start = Instant::now();
    let mut issued = 0u64;
    while issued < commands {
        let batch = (commands - issued).min(simt::QUEUE_DEPTH as u64);
        for _ in 0..batch {
            device.push_command(command.clone()).expect("simt run");
        }
        for _ in 0..batch {
            device.step_quantum();
            device.drain_events(None);
        }
        issued += batch;
    }
    let wall_ns = start.elapsed().as_nanos() as u64;
    assert_eq!(device.error(), None);
    let bytes = device
        .shared()
        .read_accel(64, u64::from(kernel.out_bytes()))
        .expect("simt output");
    (
        Kpi {
            workload,
            harts: 1,
            steps: commands,
            traps: 0,
            ticks_per_step: 1,
            wall_ns,
        },
        simt::fnv1a64(&bytes),
    )
}

#[test]
#[ignore = "wall-time measurement; prints ACC-04 SIMT PERF_ROW rows"]
fn simt_kpis() {
    warm_up();
    for (workload, kernel) in [
        ("simt_vec_mac", simt::Kernel::VecMac),
        ("simt_dot_reduce", simt::Kernel::DotReduce),
    ] {
        for _ in 0..2 {
            let (row, checksum) = measure_simt_run(workload, kernel, 500_000);
            let expected = match kernel {
                simt::Kernel::VecMac => {
                    let bytes: Vec<u8> = simt::WORKLOAD_MAC_OUT
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect();
                    simt::fnv1a64(&bytes)
                }
                simt::Kernel::DotReduce => simt::fnv1a64(&simt::WORKLOAD_DOT.to_le_bytes()),
            };
            assert_eq!(checksum, expected, "{workload} golden checksum");
            println!("{}", row.row());
        }
    }
}

#[test]
#[ignore = "wall-time measurement; prints ACC-03 host-SIMD PERF_ROW rows"]
fn host_simd_kpis() {
    warm_up();
    for (workload, tier) in [
        ("rvv_simd_loop_l1", machine::PerfTier::Default),
        ("rvv_simd_loop_l2", machine::PerfTier::Semantic),
    ] {
        for _ in 0..2 {
            println!("{}", measure_rvv_simd(workload, tier, 2_000_000).row());
        }
    }
    let mut vec_checksums = Vec::new();
    for (workload, simd) in [("accel_vec_mac_l1", false), ("accel_vec_mac_l2", true)] {
        for _ in 0..2 {
            let (row, checksum) = measure_accel_vec_mac(workload, simd, 500_000);
            println!("{}", row.row());
            vec_checksums.push(checksum);
        }
    }
    assert!(
        vec_checksums.windows(2).all(|pair| pair[0] == pair[1]),
        "vec mac SIMD output must match scalar"
    );
    let mut matmul_checksums = Vec::new();
    for (workload, simd) in [
        ("accel_matmul_i8_32_l1", false),
        ("accel_matmul_i8_32_l2", true),
    ] {
        for _ in 0..2 {
            let (row, checksum) = measure_accel_matmul_i8(workload, simd, 2_000);
            println!("{}", row.row());
            matmul_checksums.push(checksum);
        }
    }
    assert!(
        matmul_checksums.windows(2).all(|pair| pair[0] == pair[1]),
        "INT8 matmul SIMD output must match scalar"
    );
}

/// Full Linux boot on 1 hart: firmware, kernel, init phase rows (cold; minutes).
#[test]
#[ignore = "cold Linux boot measurement (minutes-hours); prints PERF_BOOT rows for docs/performance/boot.md"]
fn linux_boot_phased_harts_1() {
    measure_linux_boot_phased(1);
}

/// Full Linux boot on 2 harts: firmware, smp_up, kernel, init phase rows (cold; minutes).
#[test]
#[ignore = "cold Linux boot measurement (minutes-hours); prints PERF_BOOT rows for docs/performance/boot.md"]
fn linux_boot_phased_harts_2() {
    measure_linux_boot_phased(2);
}

/// Full Linux boot on 4 harts: firmware, smp_up, kernel, init phase rows (cold; minutes).
#[test]
#[ignore = "cold Linux boot measurement (minutes-hours); prints PERF_BOOT rows for docs/performance/boot.md"]
fn linux_boot_phased_harts_4() {
    measure_linux_boot_phased(4);
}

/// Full Linux boot on 8 harts: firmware, smp_up, kernel, init phase rows (cold; minutes).
#[test]
#[ignore = "cold Linux boot measurement (minutes-hours); prints PERF_BOOT rows for docs/performance/boot.md"]
fn linux_boot_phased_harts_8() {
    measure_linux_boot_phased(8);
}
