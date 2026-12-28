// What Rust's standard library expects of a Unix and the Switch's C library does not have, and
// where its files behave differently.
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <strings.h>
#include <sys/iosupport.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <switch.h>
#include <unistd.h>

#include "ps5nx.h"

// ---- the log: /switch/ps5upload/log.txt, also where Rust's error output goes

static Mutex g_log_lock;
static int g_log = -1;

void ps5nx_log_open(const char *dir) {
    char now[256], old[256];
    mkdir("/switch", 0777);
    mkdir(dir, 0777);
    snprintf(now, sizeof now, "%s/log.txt", dir);
    snprintf(old, sizeof old, "%s/log-previous.txt", dir);
    rename(now, old);
    g_log = open(now, O_WRONLY | O_CREAT | O_TRUNC, 0666);
    if (g_log >= 0) dup2(g_log, STDERR_FILENO);
}

void ps5nx_log(const char *line) {
    if (g_log < 0) return;
    char buf[1100];
    int n = snprintf(buf, sizeof buf, "[%llu] %s\n", (unsigned long long)(armTicksToNs(armGetSystemTick()) / 1000000), line);
    if (n >= (int)sizeof buf) n = sizeof buf - 1;
    mutexLock(&g_log_lock);
    write(g_log, buf, n);
    fsync(g_log); // still there after a crash
    mutexUnlock(&g_log_lock);
}

void ps5nx_log_close(void) {
    if (g_log >= 0) close(g_log);
    g_log = -1;
}

// A crash leaves where it happened, as offsets into the .elf of this build, then goes on to
// Atmosphère's own error screen. The offsets are from _start, the first instruction of the
// program: the linker's own __start__ is a plain number, 0 wherever the program is loaded, and
// with it the log held whole addresses that only told anything once the load address was guessed.
extern void _start(void);
#define __start__ ((char *)&_start)
void __libnx_exception_handler(ThreadExceptionDump *c) {
    char s[512];
    int n = snprintf(s, sizeof s, "crash %#x at %#llx, from %#llx, address %#llx; calls:", c->error_desc,
                     (unsigned long long)(c->pc.x - (u64)__start__), (unsigned long long)(c->lr.x - (u64)__start__),
                     (unsigned long long)c->far.x);
    u64 fp = c->fp.x;
    for (int i = 0; i < 16 && fp && !(fp & 7) && n < (int)sizeof s - 24; i++) {
        MemoryInfo mi;
        u32 pi;
        if (R_FAILED(svcQueryMemory(&mi, &pi, fp)) || !(mi.perm & Perm_R)) break;
        n += snprintf(s + n, sizeof s - n, " %#llx", (unsigned long long)(((u64 *)fp)[1] - (u64)__start__));
        fp = ((u64 *)fp)[0];
    }
    ps5nx_log(s);
}

// ---- for core/src/sys.rs

void ps5nx_random(void *buf, size_t len) { randomGet(buf, len); }

static int fs_errno(Result rc) {
    switch (R_DESCRIPTION(rc)) {
        case 1: return ENOENT;
        case 2: return EEXIST;
        case 7: return EBUSY;
        default: return R_DESCRIPTION(rc) >= 30 && R_DESCRIPTION(rc) < 50 ? ENOSPC : EIO;
    }
}

int ps5nx_new_file(const char *path, uint64_t size) {
    // FAT32 stops at 4 GB; past that the system can split a file by itself, if told when it is made.
    if (size < 0xFFFFFFFFull) return 0;
    struct stat st;
    if (stat(path, &st) == 0) return 0;
    if (R_SUCCEEDED(fsdevCreateFile(path, size, 0))) return 0; // exFAT
    Result rc = fsdevCreateFile(path, 0, FsCreateOption_BigFile);
    if (R_SUCCEEDED(rc)) return 0;
    errno = fs_errno(rc);
    return -1;
}

int ps5nx_space(uint64_t *free, uint64_t *total) {
    s64 f, t;
    FsFileSystem *fs = fsdevGetDeviceFileSystem("sdmc");
    if (!fs || R_FAILED(fsFsGetFreeSpace(fs, "/", &f)) || R_FAILED(fsFsGetTotalSpace(fs, "/", &t))) return -1;
    *free = (u64)f;
    *total = (u64)t;
    return 0;
}

// The Switch's own connection. 0: none. Else 1 | kind << 8 (1 Wi-Fi, 2 cable) | bars << 16 (0 to 3)
// | state << 24 (4: connected). Asked from the stream's thread when the PS5 goes quiet.
uint32_t ps5nx_link(void) {
    NifmInternetConnectionType kind = 0;
    NifmInternetConnectionStatus state = 0;
    u32 bars = 0;
    if (R_FAILED(nifmGetInternetConnectionStatus(&kind, &bars, &state))) return 0;
    return 1 | (u32)kind << 8 | (bars & 0xff) << 16 | (u32)state << 24;
}

uint32_t ps5nx_ip(void) {
    u32 ip = 0;
    return R_SUCCEEDED(nifmGetCurrentIpAddress(&ip)) ? ip : 0;
}

// ---- files

// Reads and writes at a place move the descriptor's own position, and a duplicate shares it: one
// at a time per open file.
static Mutex g_at[16];
static Mutex *at_lock(int fd) {
    return &g_at[((uintptr_t)__get_handle(fd) >> 4) % 16];
}

ssize_t pread(int fd, void *buf, size_t n, off_t off) {
    Mutex *m = at_lock(fd);
    ssize_t r = -1;
    mutexLock(m);
    if (lseek(fd, off, SEEK_SET) == off) r = read(fd, buf, n);
    mutexUnlock(m);
    return r;
}

ssize_t pwrite(int fd, const void *buf, size_t n, off_t off) {
    Mutex *m = at_lock(fd);
    ssize_t r = -1;
    mutexLock(m);
    if (lseek(fd, off, SEEK_SET) == off) r = write(fd, buf, n);
    mutexUnlock(m);
    return r;
}

// The Switch does not rename over a file that is there.
int __real_rename(const char *from, const char *to);
int __wrap_rename(const char *from, const char *to) {
    struct stat a, b;
    if (strcasecmp(from, to) && stat(from, &a) == 0 && stat(to, &b) == 0 && S_ISREG(a.st_mode) && S_ISREG(b.st_mode)) {
        if (unlink(to)) return -1;
    }
    return __real_rename(from, to);
}

int __real_fcntl(int fd, int cmd, ...);
int __wrap_fcntl(int fd, int cmd, ...) {
    va_list ap;
    va_start(ap, cmd);
    int arg = va_arg(ap, int);
    va_end(ap);
    switch (cmd) {
        case F_DUPFD:
        case F_DUPFD_CLOEXEC: return dup(fd);
        case F_GETFD:
        case F_SETFD: return 0; // there is no exec to survive
        default: return __real_fcntl(fd, cmd, arg);
    }
}

// The error of a finished connection comes in the system's numbers, not in the C library's as
// every other error does: "refused" would read as something else.
int _convert_errno(int system_errno); // libnx
int __real_getsockopt(int fd, int level, int name, void *val, socklen_t *len);
int __wrap_getsockopt(int fd, int level, int name, void *val, socklen_t *len) {
    int r = __real_getsockopt(fd, level, name, val, len);
    if (r == 0 && level == SOL_SOCKET && name == SO_ERROR && *len >= sizeof(int) && *(int *)val) *(int *)val = _convert_errno(*(int *)val);
    return r;
}

// The card has no permissions.
int __wrap_fchmod(int fd, mode_t m) { (void)fd; (void)m; return 0; }
int __wrap_chmod(const char *p, mode_t m) { (void)p; (void)m; return 0; }

// ---- the rest

ssize_t getrandom(void *buf, size_t n, unsigned flags) {
    (void)flags;
    randomGet(buf, n);
    return (ssize_t)n;
}

long sysconf(int name) {
    switch (name) {
        case _SC_PAGESIZE: return 0x1000;
        case _SC_NPROCESSORS_CONF:
        case _SC_NPROCESSORS_ONLN: return 3;
        default: errno = EINVAL; return -1;
    }
}

static int none(void) { errno = ENOSYS; return -1; }
int pipe(int fd[2]) { (void)fd; return none(); }
int mkfifo(const char *p, mode_t m) { (void)p; (void)m; return none(); }
int chroot(const char *p) { (void)p; return none(); }
int chown(const char *p, uid_t u, gid_t g) { (void)p; (void)u; (void)g; return none(); }
int lchown(const char *p, uid_t u, gid_t g) { (void)p; (void)u; (void)g; return none(); }
int fchown(int fd, uid_t u, gid_t g) { (void)fd; (void)u; (void)g; return none(); }
int getgroups(int n, gid_t *g) { (void)n; (void)g; return 0; }
uid_t getuid(void) { return 0; }
uid_t geteuid(void) { return 0; }
gid_t getgid(void) { return 0; }
gid_t getegid(void) { return 0; }
pid_t getppid(void) { return 1; }
