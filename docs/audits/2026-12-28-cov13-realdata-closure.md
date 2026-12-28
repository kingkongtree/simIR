# COV-13 real-data workload closure (2026-12-28)

Scope: closes `COV-13` (real-data workload realism, synthetic-input boundary) from the
[workload analysis audit](2026-12-27-workload-verification-analysis.md). The gate adds one
manifest workload that consumes a pinned real-data corpus through the deterministic
initramfs path; the frozen ext4 rootfs and every existing synthetic workload pin stay
unchanged. No new ISA/profile/board claim and no ADR are introduced.

## Dataset pin and asset flow

- Dataset: Project Gutenberg eBook #11, *Alice's Adventures in Wonderland* (public domain
  in the United States), plain-text file `https://www.gutenberg.org/files/11/11-0.txt`,
  151191 bytes, sha256
  `a3a27f8edbf7fcd9b8ba8435494440e24952deaa3e2f2d65192d4cb7ca403754`.
- The asset is environment-located at `.stage/vendor/realdata/pg11.txt` and exposed as
  `SIM_REALDATA_DATASET`; [scripts/fetch-realdata-dataset.sh](../../scripts/fetch-realdata-dataset.sh)
  downloads and verifies byte count plus SHA-256 before moving it into place, and
  [scripts/setup-toolchain.sh](../../scripts/setup-toolchain.sh) re-verifies the digest and
  exports the path in `.stage/workload-env.sh`.
- [tools/workloads/initrd.py](../../tools/workloads/initrd.py) has a `realdata` name that
  requires the dataset (via `--dataset` or `SIM_REALDATA_DATASET`), fails closed on a byte
  count or SHA-256 mismatch, and packs it deterministically as `/data/corpus.txt` into the
  newc cpio; other initrd names emit byte-identical archives and unchanged pins. The
  pinned digest is recorded in [cli-config-testing.md §6](../dev/cli-config-testing.md#6-pinned-upstream-assets-and-references).

## Workload and manifest entry

- [tests/linux/workloads/realdata.c](../../tests/linux/workloads/realdata.c) is a
  freestanding raw-syscall `/init` (openat/read/close) that reads `/data/corpus.txt` in
  4 KiB chunks, computes an FNV-1a checksum over the bytes folded with line, word, and
  byte totals, and prints `REALDATA_INPUT bytes=151191 lines=3384 words=27439`,
  `LINUX_REALDATA_OK 0x...`, `SIMIR_WORKLOAD_DONE realdata checksum=0x...`, and
  `SIMIR_BOOT_OK`.
- The `realdata` manifest section uses `board = virt`, `profile = base`, `rootfs = none`,
  `initrd = required`, and `append = console=ttyS0 rdinit=/init simir.workload=realdata`;
  markers pin the 151191-byte input, the `LINUX_REALDATA_OK` line, the workload completion
  line, and `SIMIR_BOOT_OK`.

## Gate evidence

| Workload | Steps | Traps | PC | Checksum | QEMU 11.1.3 |
|---|---:|---:|---|---|---|
| `realdata` | 175713234 | 94293 | 0xffffffff805d37fa | 5114d974e525314d | match |

- Gate run with `SIM_REALDATA_DATASET` set: realdata markers/checksum match the QEMU
  11.1.3 oracle directly (`WORKLOAD_GATE ... checksum=...0x5114d974e525314d qemu=match`).
- The full R2 initrd gate (`simd`, `smp`, `simt`, `crypto-zk`, `realdata`) was rerun after
  the manifest/initrd change and passed with the existing synthetic pins unchanged
  (simd 129978434/5463/0x58e40c46c2b1a7ad, smp 373035597/175991/0xefc2e98f9a8e71e9,
  simt 152425031/5489/0x8b074d42bb9d49d9, crypto-zk 175514413/93715/0x23f359187d8849af).
- Coverage sync: [scripts/collect-dump-evidence.sh](../../scripts/collect-dump-evidence.sh)
  now includes `realdata` in its workload and initrd lists; a sampled dump for `realdata`
  was captured (21198 sampled lines, 7027 decoded samples, seq `0..175700000`) and
  `tools/workloads/coverage.py` regenerated [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items)
  and the ISSUES coverage summary to include the 13th workload: 131 real / 91 formal /
  116 none cells over 13 workloads × 26 features.

## Validation and limits

- `cargo test -p simctl --test workloads_linux --release workloads_r2_initrd -- --ignored
  --nocapture` with `SIM_REALDATA_DATASET`; `scripts/check-docs.sh`; `scripts/check.sh`
  with KB eval 150/150.
- Dataset is not committed and requires network access for first fetch; the fetched file
  is verified against the pinned digest. No new performance baseline capture was generated
  for the real-data workload; the pinned gate row and dump coverage row are the evidence,
  and the frozen synthetic workload pins stay unchanged.
- Decision-only dependency-free TODO triage after this closure is in
  [the decision triage](2026-12-28-decision-todo-triage.md).
