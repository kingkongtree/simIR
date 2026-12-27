---
kind: doc
audience: user maintainer
updated: 2026-12-27
---
# Standardized Linux boot baselines

Source: `evidence/log/perf/option-boot.json`; build `simir 0.2.0 profile=rv64imafdc_zicsr_zifencei_zba_zbb_zbs artifact=93c1422ea8d19682d27dbb52f71a467e52859b3e374e04d1ed47dcfb404ab83d source=f034134cf0ea869d754e12871faaf8ab51b668938f6a3267fb05736adad842a6`;
host `ubuntu`; reps >= 3.

| Dimension | Workload | Config | Reps | Wall mean (s) | Stdev (s) | Steps | Traps | Checksum |
|---|---|---|---:|---:|---:|---:|---:|---|
| most_accurate | base | reference+timing | 3 | 173.803 | 0.214 | 185529942 | 98687 | - |
| sweet_spot | base | semantic+timing | 3 | 176.796 | 0.677 | 185529942 | 98687 | - |
| most_aggressive | base | relaxed+state | 3 | 177.998 | 1.603 | 185529942 | 98687 | - |
| most_complex | kvm-guest | reference+timing | 3 | 192.351 | 0.354 | 176043788 | 5865 | - |

Pass criteria per dimension: stop marker and all workload markers present;
steps/traps/checksum exactly equal to the recorded values; at least 3 reps;
same-host R3 regression budget <= 1.10x the recorded wall mean.
