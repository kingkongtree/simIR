# Upstream source register and sync

Source: [docs/ISA.md §7](../ISA.md#7-isa-completeness-and-specification-stages),
[cli-config-testing.md §6](cli-config-testing.md#6-pinned-upstream-assets-and-references), and
[scripts/env.sh](../../scripts/env.sh).

Pinned specification lists, platform lists, and tool or asset versions are registered here.
Every registered source names its official stage or release line and its pinned version. A
change in an official list or upstream release line is reviewed with the sync checklist and
classified into one disposition; release contracts only accept Ratified specifications
([ISA.md §7](../ISA.md#7-isa-completeness-and-specification-stages)).

## Source register

| Source | Kind | Official stage or version | Pin or snapshot | Sync trigger |
|---|---|---|---|---|
| RISC-V ISA manuals (Unprivileged, Privileged, Cryptography) | ISA specification | Ratified specifications, manual snapshot 20260120 | Volumes I and II, Crypto v1.0.1 | Ratified index or manual library update |
| RISC-V Debug Specification | ISA specification | v1.0, ratified 2025-02-21 | `dcsr`/`dpc`/`dscratch` and trigger fields from the specification register XML | New ratified debug revision |
| RISC-V Server Platform | Non-ISA platform specification | v1.0 rule matrix (RVA/SEE/HSOC/HPER/FIRM/SEC, CTI/IIC/IOM/PCIe/RAS/QOS/MNG/SPM) | [PLAT-02 assessment](../audits/2026-12-28-plat02-server-platform-assessment.md) | Server Platform revision |
| RVA23.1/RVB23.1 profiles and Zibi | ISA profile revision | RVA23.1/RVB23.1 optional additions; Zibi candidate | [ADR 0048](../adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md) intake | Profile revision ratification |
| QEMU | Oracle tool | 11.2.0 frozen oracle; 11.1.3 previous oracle | [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) pins, [ADR 0057](../adr/0057-qemu-11-2-oracle-re-pin-and-parity-rebaseline.md) | Oracle source/DTB probes and parity re-baseline |
| Sail RISC-V | Reference model | Release 2026-12-28-63268e3 (commit 63268e3e764eba0fb5b2ae508a1ef15f25d35b33) | prebuilt Linux x86_64 `sail_riscv_sim`, env `SIM_SAIL_BIN`; RVVTS VLEN=128 uses `vlen_exp=7` config | Sail differential run / release refresh |
| Spike | Reference fallback | 1.1.1-dev prebuilt, sha256 f9295c1fb52a2a76ef21456490ff2db1ab822a722259e9934fde28f95d4bd088 | binary env `SIM_SPIKE_BIN`; strict misaligned-access trap noted | Fallback differential / pin refresh |
| RVVTS | Vector compliance generator | source commit f76bff121dce91b6b23e1d37be77a5e44af914c3 | pinned generator and stage2 subset recipe in [DV-02 closure](../audits/2026-12-29-dv02-sail-spike-rvvts-closure.md); prebuilt ELFs via `SIM_RVVTS_DIR` | RVVTS vector compliance refresh |
| IREE | Compiler export and workload pipeline reference | Upstream main pin ff95df24 (2026-12-29) for the offline fixture; env-level 3.14.0rc20261115 (revision 5332c68297a68fafd596277d7686f91009ebf1cb) for COV-14 real runs; Apache-2.0 with LLVM exceptions | [stock-iree-export.json](../../tools/trace/fixtures/stock-iree-export.json), [ADR 0063](../adr/0063-tool04-iree-ame-ecosystem-and-fork.md), [COV-14 closure](../audits/2026-12-30-cov14-stock-iree-workload-pipeline.md); offline metadata and env tools only, not vendored or built | Upstream revision or exporter schema change |
| NEMU AME backend | Functional reference (metadata only) | GitHub master 812c04b (2026-12-30) research pin; executed reference checkout cfa950f (2026-08-18, gitee mirror), Mulan PSL v2 | [ADR 0062](../adr/0062-isa12-c950-mme-ame-feasibility.md), [COV-14 closure](../audits/2026-12-30-cov14-stock-iree-workload-pipeline.md); no code copied or vendored | Upstream AME backend or license change |
| AME (Ztt) v0.6 specification | ISA draft specification | Community draft v0.6 (138 instructions, not ratified), commit 8d27acd (2026-08-16), CC-BY-4.0 | [ADR 0062](../adr/0062-isa12-c950-mme-ame-feasibility.md), [ISA-13 closure](../audits/2026-12-30-isa13-ame-ztt-pilot-closure.md); encoding/semantic facts only, no spec text copied | AME draft revision or ratification |
| XuanTie C950/MME V0.6.0 baseline | Vendor matrix baseline specification | Public preview V0.6.0 (revdate 12/2024), commit 56d280a, Apache-2.0; no separate C950 binary encoding addendum | [ADR 0062](../adr/0062-isa12-c950-mme-ame-feasibility.md), [ISA-13 closure](../audits/2026-12-30-isa13-ame-ztt-pilot-closure.md); bounded to public baseline, no code copied | Vendor baseline or C950 addendum publication |
| iree-ame separate project | ADR 0064 AME bundle exporter bootstrap (sibling git project, not vendored) | IREE base ff95df24 (2026-12-29) and LLVM ame0p6 6de2070 pins; bootstrap commit b2325c5 | [ADR 0063](../adr/0063-tool04-iree-ame-ecosystem-and-fork.md), [TOOL-05 closure](../audits/2026-12-30-tool05-iree-ame-fork-exporter-closure.md); no simIR core dependency, submodule, or runtime link | Quarterly sync or pin bump |
| RuyiSDK QEMU `ame-0.6` / LLVM `ame0p6` forks | Research oracle source probes (not vendored or built) | QEMU 6412f1f, LLVM 6de2070, fork research branches | [ADR 0062](../adr/0062-isa12-c950-mme-ame-feasibility.md), [ISA-13 closure](../audits/2026-12-30-isa13-ame-ztt-pilot-closure.md); source definitions probed, no runtime dependency | Fork branch head or upstream AME merge |
| GEM5 | Reference tool | v26.0.0.0 `RiscvO3CPU` and RVV presets | [gem5-reference.md](../performance/gem5-reference.md) | Reference harness version bump |
| LLVM/clang | Toolchain | LLVM 21.1.8 | [scripts/env.sh](../../scripts/env.sh) | Environment pin change |
| Linux kernel | OS asset | 7.3 LTS (lean base Image and full-config Image) | sha256 pins in [cli-config-testing.md §6](cli-config-testing.md#6-pinned-upstream-assets-and-references) | LTS or upstream release |
| OpenSBI | Firmware asset | v1.9 `fw_dynamic.bin` | sha256 pin in [cli-config-testing.md §6](cli-config-testing.md#6-pinned-upstream-assets-and-references) | Upstream release |
| Zephyr RTOS and SDK | OS and toolchain assets | Zephyr v4.4.3; SDK 1.0.1 | [Zephyr gate closure](../audits/2026-12-28-plat03-zephyr-gate.md) | Upstream release |
| Debian riscv64 rootfs | OS asset | trixie 13.8 | 11 package sha256 pins in [cli-config-testing.md §6](cli-config-testing.md#6-pinned-upstream-assets-and-references) | Point release or archive update |
| Project Gutenberg #11 | Data asset | static public-domain text | 151191-byte sha256 pin in [cli-config-testing.md §6](cli-config-testing.md#6-pinned-upstream-assets-and-references) | Dataset content change |
| RISC-V upstream suite sources (riscv-tests) | DV suite source | upstream riscv-tests checkout: ISA suites rv64ui/um/ua/uf/ud/uc/uzba/uzbb/uzbs | env-located SIM_RISCV_TESTS_SRC checkout, reference-only, not a release pin | Upstream riscv-tests update |
| Platform and OS direction lists | Non-ISA platform list | Zephyr v4.4.3 evaluated; OpenHarmony, AOSP Android, QNX 8, and vendor directions on watch | [platform workload assessment](../audits/2026-12-27-platform-workload-ambition-assessment.md) | Platform review and watchlist trigger |

## Sync checklist

1. Refresh the official list or upstream release note for each source whose trigger fired;
   record the URL and observed version.
2. Compare the observed version and assets against the pinned register rows and the tables
   in [ISA.md §7](../ISA.md#7-isa-completeness-and-specification-stages) and
   [cli-config-testing.md §6](cli-config-testing.md#6-pinned-upstream-assets-and-references).
3. Classify each delta into one disposition below and record it in the operation log and
   the matching closure audit under [docs/audits/](../audits/2026-12-27-r3-r5-reconciliation.md).
4. Apply the disposition, refresh the register row, and re-ingest the knowledge base with
   [scripts/kb.sh](../../scripts/kb.sh); run [scripts/check.sh](../../scripts/check.sh).

## Disposition loop

| Disposition | When the delta is | Recorded in |
|---|---|---|
| No action | Outside the claimed contracts, or no behavioural delta | Operation log row |
| Matrix update | Changes a completeness, stage, or coverage cell | [ISA.md §7](../ISA.md#7-isa-completeness-and-specification-stages), [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items), closure audit |
| ADR proposal | Changes a contract, profile, board, or oracle decision | New record in [docs/adr/](../adr/README.md) |
| Evidence update | Changes a pin, checksum, oracle result, or workload gate | [cli-config-testing.md §6](cli-config-testing.md#6-pinned-upstream-assets-and-references), closure audit, pins in tests |
