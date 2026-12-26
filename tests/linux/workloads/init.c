/* WORK-01 base rootfs /init (dynamic glibc, clang 21 + lld + cross sysroot).
 * Reads `simir.workload=NAME` from /proc/cmdline and dispatches to the matching
 * workload, or prints SIMIR_BOOT_OK for the bare base boot. Stays alive after the
 * workload because exiting PID 1 panics the kernel; gates stop at the marker. */
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mount.h>
#include <unistd.h>

int run_llama2_int8(void);
int run_isp_conv(void);
int run_crypto(void);

static void read_workload(char *out, size_t cap) {
    out[0] = 0;
    mount("proc", "/proc", "proc", 0, 0);
    int fd = open("/proc/cmdline", O_RDONLY);
    if (fd < 0) return;
    char buf[512];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n <= 0) return;
    buf[n] = 0;
    const char *key = "simir.workload=";
    char *p = strstr(buf, key);
    if (!p) return;
    p += strlen(key);
    size_t i = 0;
    while (p[i] && p[i] != ' ' && p[i] != '\n' && p[i] != '\r' && i + 1 < cap) {
        out[i] = p[i];
        i++;
    }
    out[i] = 0;
}

int main(void) {
    char name[64];
    read_workload(name, sizeof(name));
    if (name[0] == 0 || strcmp(name, "base") == 0) {
        puts("SIMIR_BOOT_OK");
    } else if (strcmp(name, "llama2-int8") == 0) {
        run_llama2_int8();
    } else if (strcmp(name, "isp-conv") == 0) {
        run_isp_conv();
    } else if (strcmp(name, "crypto") == 0) {
        run_crypto();
    } else if (strcmp(name, "kvm-guest") == 0) {
        char *argv[] = {"/workloads/kvm-host", NULL};
        char *envp[] = {NULL};
        execve(argv[0], argv, envp);
        printf("SIMIR_WORKLOAD_FAIL kvm-guest exec\n");
    } else {
        printf("SIMIR_WORKLOAD_FAIL unknown %s\n", name);
    }
    fflush(stdout);
    for (;;) pause();
    return 0;
}
