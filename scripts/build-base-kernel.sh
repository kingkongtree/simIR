#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# WORK-01 base kernel builder: LLVM=1 (clang 21 + lld) Linux 7.3 LTS Image, lean base config.
#
# Usage: scripts/build-base-kernel.sh <kernel-src> <build-dir>
#   <kernel-src> must be a clean Linux 7.3 source tree (run `make mrproper` and remove
#   arch/riscv/include/generated first when reusing an in-tree build).
# Assets (env overrides; discovered through scripts/env.sh when unset):
#   SIM_CC       clang (LLVM 21)
#   SIM_LLD      ld.lld (LLVM 21, symlinked into PATH)
# Output: <build-dir>/arch/riscv/boot/Image
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
SRC="${1:?usage: build-base-kernel.sh <kernel-src> <build-dir>}"
BUILD="${2:?usage: build-base-kernel.sh <kernel-src> <build-dir>}"
SRC="$(cd "$SRC" && pwd)"
mkdir -p "$BUILD"
BUILD="$(cd "$BUILD" && pwd)"
CC="${SIM_CC:?SIM_CC (clang 21) not found; set SIM_CC}"
LLD="${SIM_LLD:?SIM_LLD (ld.lld 21) not found; set SIM_LLD}"
[ -x "$CC" ] && [ -x "$LLD" ] || { echo "missing clang/lld ($CC, $LLD)" >&2; exit 1; }
LLVM_BIN="${SIM_LLVM_BIN:?SIM_LLVM_BIN not found; set SIM_LLVM_BIN}"
LLD_DIR="$BUILD/.lld-bin"
mkdir -p "$LLD_DIR"
ln -sf "$LLD" "$LLD_DIR/ld.lld"
export PATH="$LLD_DIR:$LLVM_BIN:$PATH"

MAKE=(make -C "$SRC" O="$BUILD" ARCH=riscv LLVM=1)
"${MAKE[@]}" defconfig >/dev/null
"$SRC/scripts/config" --file "$BUILD/.config" \
    -d NET -d INET -d IPV6 -d UNIX -d PACKET -d PCI -d PCI_HOST_GENERIC -d PCI_MSI \
    -d PCIEPORTBUS -d USB_SUPPORT -d SOUND -d SND -d MEDIA_SUPPORT -d INPUT -d CRYPTO \
    -d CRYPTO_HW -d NFS_FS -d 9P_FS -d NETWORK_FILESYSTEMS -d SCSI -d ATA -d MMC -d MTD \
    -d I2C -d SPI -d GPIO_SYSFS -d HWMON -d THERMAL -d WATCHDOG -d DRM -d FB -d RTC_CLASS \
    -d RTC_DRV_GOLDFISH -d RISCV_PMU -d RISCV_PMU_SBI -d RISCV_PMU_LEGACY -d RISCV_IOMMU \
    -d RISCV_IOMMU_PCI -d HIBERNATION -d SUSPEND -d SWAP -d KALLSYMS -d DEBUG_INFO \
    -d FTRACE -d TRACING -d EVENT_TRACING -d FUNCTION_TRACER -d FUNCTION_GRAPH_TRACER \
    -d DYNAMIC_FTRACE -d KPROBES -d UPROBES -d BPF_SYSCALL -d BPF_JIT -d STACK_TRACER \
    -d FTRACE_SYSCALLS -d DEBUG_KERNEL -d MAGIC_SYSRQ -d RISCV_ISA_V_DEFAULT_ENABLE \
    -d RISCV_ISA_V_PREEMPTIVE -d RISCV_ISA_ZICBOM -d RISCV_ISA_ZICBOZ -d RISCV_ISA_ZICBOP \
    -d RISCV_ISA_ZBC -d RISCV_ISA_ZBKB -d RISCV_ISA_ZAWRS -d RISCV_ISA_XTHEADVECTOR \
    -d RISCV_ISA_VENDOR_EXT -d RISCV_ISA_SUPM -d RISCV_ISA_SVNAPOT -d RISCV_ISA_SVPBMT \
    -d RISCV_ISA_SVRSW60T59B -d RISCV_USER_CFI -d CGROUPS -d NAMESPACES -d USER_NS \
    -d PID_NS -d IPC_NS -d NET_NS -d UTS_NS -d SECCOMP -d SECCOMP_FILTER \
    -d CHECKPOINT_RESTORE -d KCMP -d CROSS_MEMORY_ATTACH -d FHANDLE -d INOTIFY_USER \
    -d FANOTIFY -d DNOTIFY -d EFI_PARTITION -d MSDOS_FS -d MSDOS_PARTITION \
    -d EXT4_FS_POSIX_ACL -d EXT4_FS_SECURITY -d VIRTIO_PCI -d VIRTIO_PCI_LEGACY \
    -d VIRTIO_PCI_LIB -d VIRTIO_PCI_LIB_LEGACY -d VIRTIO_NET -d VIRTIO_CONSOLE \
    -d VIRTIO_INPUT -d VIRTIO_BALLOON -d VIRTIO_DMA_SHARED_BUFFER -d SERIAL_8250_PCI \
    -d SERIAL_8250_DW -d SERIAL_8250_DWLIB -d SERIAL_8250_PNP -d SERIAL_8250_DMA \
    -d SERIAL_8250_EXAR -d SERIAL_8250_MOXA_PCIE -d SERIAL_8250_PERICOM -d SERIAL_SIFIVE \
    -d SERIAL_SIFIVE_CONSOLE -d SERIAL_MCTRL_GPIO -d SIFIVE_CCACHE \
    -d RISCV_NONSTANDARD_CACHE_OPS -d RISCV_PROBE_UNALIGNED_ACCESS \
    -d RISCV_PROBE_VECTOR_UNALIGNED_ACCESS -d RISCV_VECTOR_MISALIGNED -d RISCV_SBI_CPUIDLE \
    -d RISCV_SBI_MPXY_MBOX -d RISCV_RPMI_SYSMSI -d BLOCK_LEGACY_AUTOLOAD \
    -d BLOCK_HOLDER_DEPRECATED -d UNIX98_PTYS -d TMPFS_POSIX_ACL -d TMPFS_XATTR \
    -d PROC_KCORE -d PREEMPT_LAZY -d PREEMPT_VOLUNTARY -d PREEMPT_DYNAMIC -d HZ_250 \
    -d NO_HZ_FULL -d RISCV_ISA_ZABHA -d RISCV_ISA_ZACAS \
    -e PREEMPT_NONE -e HZ_100 -e NO_HZ_IDLE -e SMP -e KVM -e RISCV_ISA_V \
    -e RISCV_ISA_V_DEFAULT_ENABLE -e RISCV_ISA_ZBA -e RISCV_ISA_ZBB -e RISCV_ISA_ZBS \
    --set-val NR_CPUS 8
"${MAKE[@]}" olddefconfig >/dev/null
"${MAKE[@]}" -j"$(nproc)" Image
ls -l "$BUILD/arch/riscv/boot/Image"
