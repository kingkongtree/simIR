/* SPDX-FileCopyrightText: 2026 simIR contributors */
/* SPDX-License-Identifier: Apache-2.0 */

/* Minimal Linux userspace KVM host for the simIR KVM host boot gate.
 * Built from source by simctl/tests/kvm_host_boot.rs (never checked in as a
 * binary) and packed into a tiny newc initramfs next to the flat guest payload
 * (/guest.bin). Running as PID 1, it opens /dev/kvm, creates one VM and one
 * VCPU, maps the guest payload at guest physical 0x80000000, points the VCPU
 * at it with KVM_SET_ONE_REG, then runs KVM_RUN until the guest has written
 * its marker bytes through KVM_EXIT_MMIO at the virt UART address. The
 * host forwards each byte to stdout, prints SIMIR_KVM_HOST_DONE and spins
 * (exiting PID 1 would panic the kernel). Any failure prints
 * SIMIR_KVM_HOST_FAIL with the stage and return value and spins. */
typedef unsigned long u64;
typedef long s64;

#define SYS_ioctl       29
#define SYS_mknodat     33
#define SYS_mkdirat     34
#define SYS_openat      56
#define SYS_close       57
#define SYS_read        63
#define SYS_write       64
#define SYS_mmap        222

#define AT_FDCWD        (-100)
#define O_RDONLY        0
#define O_RDWR          2
#define PROT_READ       1
#define PROT_WRITE      2
#define MAP_SHARED      1
#define MAP_PRIVATE     2
#define MAP_ANONYMOUS   0x20
#define S_IFCHR         0020000

/* KVM UAPI: include/uapi/linux/kvm.h, arch/riscv/include/uapi/asm/kvm.h */
#define KVM_GET_API_VERSION         0xAE00UL
#define KVM_CREATE_VM               0xAE01UL
#define KVM_GET_VCPU_MMAP_SIZE      0xAE04UL
#define KVM_CREATE_VCPU             0xAE41UL
#define KVM_SET_USER_MEMORY_REGION  0x4020AE46UL
#define KVM_RUN                     0xAE80UL
#define KVM_SET_ONE_REG             0x4010AEACUL

#define KVM_EXIT_MMIO               6
#define KVM_REG_RISCV               0x8000000000000000UL
#define KVM_REG_SIZE_U64            0x0030000000000000UL
#define KVM_REG_RISCV_CORE          (0x02UL << 24)
#define KVM_REG_RISCV_CORE_PC       (KVM_REG_RISCV | KVM_REG_SIZE_U64 | KVM_REG_RISCV_CORE | 0UL)
#define KVM_REG_RISCV_CORE_A0       (KVM_REG_RISCV | KVM_REG_SIZE_U64 | KVM_REG_RISCV_CORE | 7UL)

#define GUEST_PHYS_BASE             0x80000000UL
#define GUEST_RAM_SIZE              0x10000UL
#define UART0_PHYS                  0x10000000UL
#define ERRNO_EINTR                 4

struct kvm_userspace_memory_region {
    unsigned int slot;
    unsigned int flags;
    u64 guest_phys_addr;
    u64 memory_size;
    u64 userspace_addr;
};

struct kvm_one_reg {
    u64 id;
    u64 addr;
};

/* Prefix of struct kvm_run up to and including the mmio union member
 * (offsets: exit_reason 8, union 32, mmio {phys_addr 32, data 40, len 48,
 * is_write 52}). */
struct kvm_run {
    unsigned char request_interrupt_window;
    unsigned char immediate_exit;
    unsigned char pad0[6];
    unsigned int exit_reason;
    unsigned char ready_for_interrupt_injection;
    unsigned char if_flag;
    unsigned short flags;
    u64 cr8;
    u64 apic_base;
    struct {
        u64 phys_addr;
        unsigned char data[8];
        unsigned int len;
        unsigned char is_write;
    } mmio;
};

static s64 sys6(long n, long a0, long a1, long a2, long a3, long a4, long a5) {
    register long r0 asm("a0") = a0;
    register long r1 asm("a1") = a1;
    register long r2 asm("a2") = a2;
    register long r3 asm("a3") = a3;
    register long r4 asm("a4") = a4;
    register long r5 asm("a5") = a5;
    register long r7 asm("a7") = n;
    asm volatile("ecall"
                 : "+r"(r0)
                 : "r"(r1), "r"(r2), "r"(r3), "r"(r4), "r"(r5), "r"(r7)
                 : "memory");
    return r0;
}

static long sys_write(long fd, const void *buf, u64 len) {
    return (long)sys6(SYS_write, fd, (long)buf, (long)len, 0, 0, 0);
}
static long sys_openat(long dirfd, const char *path, long flags) {
    return (long)sys6(SYS_openat, dirfd, (long)path, flags, 0, 0, 0);
}
static long sys_read(long fd, void *buf, u64 len) {
    return (long)sys6(SYS_read, fd, (long)buf, (long)len, 0, 0, 0);
}
static long sys_close(long fd) {
    return (long)sys6(SYS_close, fd, 0, 0, 0, 0, 0);
}
static long sys_ioctl(long fd, u64 req, void *arg) {
    return (long)sys6(SYS_ioctl, fd, (long)req, (long)arg, 0, 0, 0);
}
static long sys_mmap(u64 len, long prot, long flags, long fd) {
    return (long)sys6(SYS_mmap, 0, (long)len, prot, flags, fd, 0);
}
static long sys_mknodat(const char *path, long mode, long dev) {
    return (long)sys6(SYS_mknodat, AT_FDCWD, (long)path, mode, dev, 0, 0);
}
static long sys_mkdirat(const char *path, long mode) {
    return (long)sys6(SYS_mkdirat, AT_FDCWD, (long)path, mode, 0, 0, 0);
}

static u64 slen(const char *s) {
    u64 n = 0;
    while (s[n])
        n++;
    return n;
}
static void say(const char *s) { sys_write(1, s, slen(s)); }
static void say_dec(long v) {
    char buf[24];
    int i = 0;
    unsigned long x = (unsigned long)(v < 0 ? -v : v);
    if (v < 0)
        buf[i++] = '-';
    char tmp[20];
    int j = 0;
    do {
        tmp[j++] = (char)('0' + (x % 10));
        x /= 10;
    } while (x);
    while (j > 0)
        buf[i++] = tmp[--j];
    sys_write(1, buf, (u64)i);
}

__attribute__((noreturn)) static void spin(void) {
    for (;;)
        asm volatile("" ::: "memory");
}

__attribute__((noreturn)) static void fail(const char *stage, long rc) {
    say("SIMIR_KVM_HOST_FAIL stage=");
    say(stage);
    say(" rc=");
    say_dec(rc);
    say("\n");
    spin();
    __builtin_unreachable();
}

static long set_core_reg(long vcpu, u64 id, u64 value) {
    struct kvm_one_reg reg;
    reg.id = id;
    reg.addr = (u64)&value;
    return sys_ioctl(vcpu, KVM_SET_ONE_REG, &reg);
}

/* Drive one vCPU until `msg` was emitted byte-by-byte through UART0 MMIO, or
 * until an MMIO write to `halt_phys` (SMP hart1 stop) is observed. */
static void run_vcpu(long vcpu, volatile struct kvm_run *run, const char *msg, u64 halt_phys) {
    u64 seen = 0;
    u64 msg_len = 0;
    while (msg[msg_len])
        msg_len++;
    for (int exits = 0; exits < 256; exits++) {
        long rc;
        do {
            rc = sys_ioctl(vcpu, KVM_RUN, 0);
        } while (rc == -ERRNO_EINTR);
        if (rc < 0)
            fail("KVM_RUN", rc);
        unsigned int reason = run->exit_reason;
        if (reason != KVM_EXIT_MMIO)
            fail("unexpected exit_reason", (long)reason);
        if (!run->mmio.is_write)
            fail("unexpected mmio read", (long)run->mmio.phys_addr);
        if (halt_phys && run->mmio.phys_addr == halt_phys)
            return; /* guest halted */
        if (run->mmio.phys_addr != UART0_PHYS || run->mmio.len != 1)
            fail("unexpected mmio", (long)run->mmio.phys_addr);
        unsigned char b = run->mmio.data[0];
        sys_write(1, &b, 1);
        if (b != (unsigned char)msg[seen])
            fail("guest marker mismatch", (long)b);
        seen++;
        if (seen == msg_len)
            return;
    }
    fail("KVM_RUN exit budget exhausted", 256);
}

__attribute__((noreturn)) void _start(void) {
    static const char dev_dir[] = "/dev";
    static const char dev_kvm[] = "/dev/kvm";
    static const char guest_path[] = "/guest.bin";
    static const char done_msg[] = "SIMIR_KVM_HOST_DONE\n";

    /* devtmpfs normally provides /dev/kvm already; tolerate both paths. */
    sys_mkdirat(dev_dir, 0755);
    sys_mknodat(dev_kvm, S_IFCHR | 0600, (10 << 8) | 232);

    long kvm = sys_openat(AT_FDCWD, dev_kvm, O_RDWR);
    if (kvm < 0)
        fail("open /dev/kvm", kvm);

    long api = sys_ioctl(kvm, KVM_GET_API_VERSION, 0);
    if (api != 12)
        fail("KVM_GET_API_VERSION", api);

    long vm = sys_ioctl(kvm, KVM_CREATE_VM, 0);
    if (vm < 0)
        fail("KVM_CREATE_VM", vm);

    long vcpu = sys_ioctl(vm, KVM_CREATE_VCPU, 0);
    if (vcpu < 0)
        fail("KVM_CREATE_VCPU", vcpu);

    long run_size = sys_ioctl(kvm, KVM_GET_VCPU_MMAP_SIZE, 0);
    if (run_size <= 0)
        fail("KVM_GET_VCPU_MMAP_SIZE", run_size);

    long run = sys_mmap((u64)run_size, PROT_READ | PROT_WRITE, MAP_SHARED, vcpu);
    if (run < 0)
        fail("mmap kvm_run", run);
    volatile struct kvm_run *kvm_run = (volatile struct kvm_run *)run;

    long guest = sys_mmap(GUEST_RAM_SIZE, PROT_READ | PROT_WRITE,
                          MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (guest < 0)
        fail("mmap guest RAM", guest);

    long gfd = sys_openat(AT_FDCWD, guest_path, O_RDONLY);
    if (gfd < 0)
        fail("open /guest.bin", gfd);
    u64 gsize = 0;
    while (gsize < GUEST_RAM_SIZE) {
        long n = sys_read(gfd, (void *)(guest + (long)gsize), GUEST_RAM_SIZE - gsize);
        if (n < 0)
            fail("read /guest.bin", n);
        if (n == 0)
            break;
        gsize += (u64)n;
    }
    if (gsize == GUEST_RAM_SIZE) {
        unsigned char extra;
        long n = sys_read(gfd, &extra, 1);
        if (n < 0)
            fail("read /guest.bin", n);
        if (n > 0)
            fail("read /guest.bin oversized", (long)gsize);
    }
    sys_close(gfd);
    if (gsize == 0)
        fail("read /guest.bin empty", 0);

    struct kvm_userspace_memory_region mem;
    mem.slot = 0;
    mem.flags = 0;
    mem.guest_phys_addr = GUEST_PHYS_BASE;
    mem.memory_size = (gsize + 0xfffUL) & ~0xfffUL;
    mem.userspace_addr = (u64)guest;
    long rc = sys_ioctl(vm, KVM_SET_USER_MEMORY_REGION, &mem);
    if (rc < 0)
        fail("KVM_SET_USER_MEMORY_REGION", rc);

    /* Single KVM guest vCPU. The SMP host scenario (`kvm-smp`, harts=2) is
     * exercised through the manifest; a second guest vCPU needs Linux
     * kvm-riscv preemption and is tracked separately (see docs/ISSUES.md
     * ISS-26 note). */
    rc = set_core_reg(vcpu, KVM_REG_RISCV_CORE_PC, GUEST_PHYS_BASE);
    if (rc < 0)
        fail("KVM_SET_ONE_REG pc", rc);
    rc = set_core_reg(vcpu, KVM_REG_RISCV_CORE_A0, 0);
    if (rc < 0)
        fail("KVM_SET_ONE_REG a0", rc);

    static const char entry_msg[] = "SIMIR_KVM_GUEST_ENTRY_OK\n";
    run_vcpu(vcpu, kvm_run, entry_msg, 0);
    say(done_msg);
    spin();
}
