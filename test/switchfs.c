/* The Switch's file rules, on Linux (LD_PRELOAD, for paths under $SWITCHFS_ROOT): what passes here
 * has no hidden need for POSIX behaviour the console lacks. A broken rule fails the call with EIO,
 * as Horizon's "target locked" does, and is printed.
 *   - a file being written cannot be opened again; a file open at all cannot be opened for writing
 *   - an open file cannot be renamed, replaced or deleted, nor can a folder that holds one
 *   - a folder cannot be opened as a file; there is no flock; FAT's forbidden characters are refused
 *   - a write that starts past the end of the file is refused */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>

#define MAXFD 4096
static struct { int used, wr; dev_t dev; ino_t ino; } T[MAXFD];
static char P[MAXFD][512];
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static const char *root(void) { static const char *r; if (!r && !(r = getenv("SWITCHFS_ROOT"))) r = "/nonexistent"; return r; }
static int ours(const char *p) { size_t n = strlen(root()); return p && !strncmp(p, root(), n) && (p[n] == '/' || !p[n]); }
static int bad(const char *what, const char *p) {
    fprintf(stderr, "switchfs: %s: %s\n", what, p);
    const char *log = getenv("SWITCHFS_LOG");
    if (log) { FILE *f = fopen(log, "a"); if (f) { fprintf(f, "%s: %s\n", what, p); fclose(f); } }
    errno = EIO; return -1;
}
#define REAL(ret, name, ...) static ret (*r)(__VA_ARGS__); if (!r) r = (ret (*)(__VA_ARGS__))dlsym(RTLD_NEXT, name)

static int check_open(const char *p, int fl) {
    struct stat s; int i, wr = (fl & O_ACCMODE) != O_RDONLY, rc = 0;
    const char *b = strrchr(p, '/');
    if (b && strpbrk(b + 1, ":*?\"<>|\\")) return bad("a name FAT cannot hold", p);
    if (stat(p, &s)) return 0;
    if (S_ISDIR(s.st_mode)) return bad("a folder opened as a file", p);
    pthread_mutex_lock(&mu);
    for (i = 0; i < MAXFD; i++)
        if (T[i].used && T[i].dev == s.st_dev && T[i].ino == s.st_ino && (wr || T[i].wr)) { rc = 1; break; }
    pthread_mutex_unlock(&mu);
    return rc ? bad(wr ? "opened for writing while open" : "opened while being written", p) : 0;
}
static void note(int fd, const char *p, int fl) {
    struct stat s;
    if (fd < 0 || fd >= MAXFD || fstat(fd, &s)) return;
    pthread_mutex_lock(&mu);
    T[fd].used = 1; T[fd].wr = (fl & O_ACCMODE) != O_RDONLY; T[fd].dev = s.st_dev; T[fd].ino = s.st_ino;
    snprintf(P[fd], sizeof P[fd], "%s", p);
    pthread_mutex_unlock(&mu);
}
static int do_open(int (*r)(const char *, int, ...), const char *p, int fl, mode_t m) {
    int fd;
    if (!ours(p)) return r(p, fl, m);
    if (check_open(p, fl)) return -1;
    fd = r(p, fl, m);
    note(fd, p, fl);
    return fd;
}
#define OPEN(name) int name(const char *p, int fl, ...) { \
    mode_t m = 0; va_list a; static int (*r)(const char *, int, ...); if (!r) r = dlsym(RTLD_NEXT, #name); \
    if (fl & O_CREAT) { va_start(a, fl); m = va_arg(a, mode_t); va_end(a); } return do_open(r, p, fl, m); }
OPEN(open)
OPEN(open64)
int close(int fd) {
    REAL(int, "close", int);
    if (fd >= 0 && fd < MAXFD) { pthread_mutex_lock(&mu); T[fd].used = 0; pthread_mutex_unlock(&mu); }
    return r(fd);
}
static int do_fcntl(int (*r)(int, int, ...), int fd, int cmd, long arg) {
    int n = r(fd, cmd, arg);
    if ((cmd == F_DUPFD || cmd == F_DUPFD_CLOEXEC) && n >= 0 && n < MAXFD && fd < MAXFD) {
        pthread_mutex_lock(&mu); T[n] = T[fd]; memcpy(P[n], P[fd], sizeof P[n]); pthread_mutex_unlock(&mu);
    }
    return n;
}
#define FCNTL(name) int name(int fd, int cmd, ...) { va_list a; long v; static int (*r)(int, int, ...); \
    if (!r) r = dlsym(RTLD_NEXT, #name); va_start(a, cmd); v = va_arg(a, long); va_end(a); return do_fcntl(r, fd, cmd, v); }
FCNTL(fcntl)
FCNTL(fcntl64)
static int held(const char *p) {
    size_t n = strlen(p); int i, h = 0;
    pthread_mutex_lock(&mu);
    for (i = 0; i < MAXFD; i++) if (T[i].used && !strncmp(P[i], p, n) && (!P[i][n] || P[i][n] == '/')) { h = 1; break; }
    pthread_mutex_unlock(&mu);
    return h;
}
int unlink(const char *p) { REAL(int, "unlink", const char *); return ours(p) && held(p) ? bad("deleted while open", p) : r(p); }
int unlinkat(int d, const char *p, int fl) { /* remove_dir_all: relative to an open folder */
    char l[64], full[PATH_MAX]; ssize_t n; REAL(int, "unlinkat", int, const char *, int);
    snprintf(l, sizeof l, "/proc/self/fd/%d", d);
    if (p[0] != '/' && (n = readlink(l, full, sizeof full - 300)) > 0) {
        full[n] = 0; strcat(full, "/"); strncat(full, p, 255);
        if (ours(full) && held(full)) return bad("deleted while open", full);
    }
    return r(d, p, fl);
}
int rename(const char *a, const char *b) { /* as the app's own rename: a file there is replaced */
    struct stat s; REAL(int, "rename", const char *, const char *);
    if (ours(a)) {
        if (held(a)) return bad("renamed while open", a);
        if (held(b)) return bad("replaced while open", b);
        if (!stat(b, &s) && S_ISDIR(s.st_mode)) { errno = EEXIST; return -1; }
        const char *n = strrchr(b, '/');
        if (n && strpbrk(n + 1, ":*?\"<>|\\")) return bad("a name FAT cannot hold", b);
    }
    return r(a, b);
}
int flock(int fd, int op) { (void)fd; (void)op; errno = ENOSYS; return -1; }
static int past(int fd, off_t off) {
    struct stat s;
    if (fd < 0 || fd >= MAXFD || !T[fd].used || fstat(fd, &s) || off <= s.st_size) return 0;
    return bad("a write past the end", P[fd]);
}
ssize_t pwrite64(int fd, const void *b, size_t n, off64_t o) { REAL(ssize_t, "pwrite64", int, const void *, size_t, off64_t); return past(fd, o) ? -1 : r(fd, b, n, o); }
ssize_t pwrite(int fd, const void *b, size_t n, off_t o) { REAL(ssize_t, "pwrite", int, const void *, size_t, off_t); return past(fd, o) ? -1 : r(fd, b, n, o); }
