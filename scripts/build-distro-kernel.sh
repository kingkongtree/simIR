#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

# COV-12 distro-consumer kernel builder: LLVM=1 (clang 21 + lld) Linux 7.3 LTS Image.
#
# Starts from the riscv defconfig and promotes the consumer/distro feature set to
# built-in: virtio-mmio blk/net/console + virtio-pci + virtio-fs, networking and 9p,
# ext4/xattr/acl, overlayfs/squashfs/fuse/vfat/iso9660, initramfs, POSIX mqueue, audit,
# seccomp, BPF syscall, cgroups/namespaces, io_uring/AIO, KALLSYMS/IKCONFIG and modules.
# The frozen lean base kernel (scripts/build-base-kernel.sh) is not changed.
#
# Usage: scripts/build-distro-kernel.sh <kernel-src> <build-dir>
#   <kernel-src> must be a clean Linux 7.3 source tree.
# Output: <build-dir>/arch/riscv/boot/Image (and .config)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/env.sh"
SRC="${1:?usage: build-distro-kernel.sh <kernel-src> <build-dir>}"
BUILD="${2:?usage: build-distro-kernel.sh <kernel-src> <build-dir>}"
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
ln -sf "$CC" "$LLD_DIR/clang"
for tool in llvm-ar llvm-nm llvm-objcopy llvm-objdump llvm-ranlib llvm-readelf llvm-size llvm-strip; do
    if [ -x "$LLVM_BIN/$tool" ]; then
        ln -sf "$LLVM_BIN/$tool" "$LLD_DIR/$tool"
    elif [ -x "$LLVM_BIN/$tool-21" ]; then
        ln -sf "$LLVM_BIN/$tool-21" "$LLD_DIR/$tool"
    elif command -v "$tool-21" >/dev/null 2>&1; then
        ln -sf "$(command -v "$tool-21")" "$LLD_DIR/$tool"
    else
        echo "missing LLVM tool: $tool" >&2
        exit 1
    fi
done
export PATH="$LLD_DIR:$LLVM_BIN:$PATH"

MAKE=(make -C "$SRC" O="$BUILD" ARCH=riscv LLVM=1)
"${MAKE[@]}" defconfig >/dev/null
"$SRC/scripts/config" --file "$BUILD/.config" \
    -e SMP --set-val NR_CPUS 8 -e KVM -e RISCV_ISA_V -e RISCV_ISA_V_DEFAULT_ENABLE \
    -e RISCV_ISA_ZBA -e RISCV_ISA_ZBB -e RISCV_ISA_ZBS -e RISCV_IOMMU \
    -e PCI -e PCI_HOST_GENERIC -e PCI_MSI \
    -e SERIAL_8250 -e SERIAL_8250_CONSOLE -e TTY -e PRINTK \
    -e VIRTIO -e VIRTIO_MMIO -e VIRTIO_BLK -e VIRTIO_NET -e VIRTIO_CONSOLE \
    -e VIRTIO_PCI -e VIRTIO_FS \
    -e NET -e INET -e IPV6 -e UNIX -e PACKET -e NETDEVICES -e ETHERNET \
    -e NETFILTER -e BRIDGE -e VLAN_8021Q -e VETH -e TUN -e NET_9P -e NET_9P_VIRTIO \
    -e BLOCK -e EXT4_FS -e JBD2 -e EXT4_FS_POSIX_ACL -e EXT4_FS_SECURITY \
    -e TMPFS -e TMPFS_XATTR -e TMPFS_POSIX_ACL -e DEVTMPFS -e DEVTMPFS_MOUNT \
    -e PROC_FS -e SYSFS -e 9P_FS -e OVERLAY_FS -e SQUASHFS -e FUSE_FS \
    -e VFAT_FS -e MSDOS_FS -e ISO9660_FS -e NLS_CODEPAGE_437 -e NLS_ISO8859_1 \
    -e BLK_DEV_INITRD -e RD_GZIP -e RD_XZ -e RD_ZSTD \
    -e POSIX_MQUEUE -e AUDIT -e SECCOMP -e SECCOMP_FILTER -e BPF_SYSCALL \
    -e CGROUPS -e NAMESPACES -e USER_NS -e PID_NS -e IPC_NS -e NET_NS -e UTS_NS \
    -e IO_URING -e AIO -e FHANDLE -e INOTIFY_USER -e FANOTIFY \
    -e CRYPTO -e CRYPTO_SHA256 -e CRYPTO_AES \
    -e KALLSYMS -e IKCONFIG -e IKCONFIG_PROC \
    -e MODULES -e MODULE_UNLOAD -e BINFMT_ELF -e BINFMT_SCRIPT \
    -e HZ_250 \
    -d FTRACE -d TRACING -d EVENT_TRACING -d FUNCTION_TRACER -d FUNCTION_GRAPH_TRACER \
    -d DYNAMIC_FTRACE -d KPROBES -d UPROBES -d UPROBE_EVENTS -d STACK_TRACER \
    -d FTRACE_SYSCALLS -d BPF_EVENTS -d KALLSYMS_ALL -d TRACEFS_AUTOMOUNT_DEPRECATED
"${MAKE[@]}" olddefconfig >/dev/null
"${MAKE[@]}" -j"$(nproc)" Image
ls -l "$BUILD/arch/riscv/boot/Image"
sha256sum "$BUILD/.config" "$BUILD/arch/riscv/boot/Image"
