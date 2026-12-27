#!/usr/bin/env python3
"""Asks the Switch SDK's compiler for the real values of C constants, sizes and offsets.

Nothing is run on a Switch: each value is compiled into an initialised variable and read back
from the assembly, so it is what the SDK's headers say and not what somebody typed in."""
import re, subprocess, tempfile, os

GCC = "/opt/devkitpro/devkitA64/bin/aarch64-none-elf-gcc"
FLAGS = ["-D__SWITCH__", "-D_GNU_SOURCE", "-march=armv8-a+crc+crypto", "-mtune=cortex-a57",
         "-I/opt/devkitpro/libnx/include", "-w"]
HEAD = """
#include <stdint.h>
#include <stddef.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>
#include <limits.h>
#include <locale.h>
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <dirent.h>
#include <sys/types.h>
#include <sys/time.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/file.h>
#include <sys/socket.h>
#include <sys/ioctl.h>
#include <sys/uio.h>
#include <sys/select.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <sys/utsname.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <arpa/inet.h>
#include <netdb.h>
#include <poll.h>
"""

def _head():
    """The headers above that this SDK has."""
    keep = []
    for line in HEAD.strip().splitlines():
        p = subprocess.run([GCC, *FLAGS, "-E", "-x", "c", "-", "-o", "/dev/null"],
                           input="#include <stddef.h>\n#include <sys/types.h>\n" + line + "\n",
                           text=True, capture_output=True)
        if p.returncode == 0:
            keep.append(line)
    return "\n".join(keep) + "\n"

_cached = None

def head():
    global _cached
    if _cached is None:
        _cached = _head()
    return _cached

def _compile(body):
    with tempfile.TemporaryDirectory() as d:
        c = os.path.join(d, "p.c")
        open(c, "w").write(head() + body)
        p = subprocess.run([GCC, *FLAGS, "-S", "-O1", "-fno-data-sections", c, "-o", "-"],
                           text=True, capture_output=True)
        return p.returncode, p.stdout, p.stderr

def values(exprs):
    """{key: C expression} -> {key: int}. Expressions the SDK does not define are left out."""
    keys = list(exprs)
    live = set(keys)
    while True:
        body, where = "", {}
        base = head().count("\n")
        for i, k in enumerate(keys):
            if k in live:
                where[base + body.count("\n") + 1] = k
                body += f"const long long probe_{i} = (long long)({exprs[k]});\n"
        rc, asm, err = _compile(body)
        if rc == 0:
            break
        bad = {where[int(m)] for m in re.findall(r"p\.c:(\d+):\d+: error", err) if int(m) in where}
        if not bad:
            raise SystemExit("sdkprobe: " + err[:3000])
        live -= bad
    out = {}
    for m in re.finditer(r"probe_(\d+):\n\s+\.(xword|zero)\s+(-?\d+)", asm):
        out[keys[int(m[1])]] = 0 if m[2] == "zero" else int(m[3])
    missing = live - set(out)
    if missing:
        raise SystemExit(f"sdkprobe: no value read for {sorted(missing)[:5]}")
    return out

if __name__ == "__main__":
    T = ["char", "wchar_t", "long", "size_t", "time_t", "off_t", "dev_t", "ino_t", "mode_t", "nlink_t", "uid_t",
         "gid_t", "blksize_t", "blkcnt_t", "clockid_t", "pthread_t", "pthread_key_t", "pthread_attr_t",
         "pthread_mutex_t", "pthread_mutexattr_t", "pthread_cond_t", "pthread_condattr_t", "pthread_rwlock_t",
         "pthread_rwlockattr_t", "sem_t", "suseconds_t", "useconds_t", "nfds_t", "socklen_t", "sa_family_t",
         "in_port_t", "in_addr_t", "sigset_t", "clock_t", "id_t", "rlim_t", "fsblkcnt_t", "fsfilcnt_t",
         "struct stat", "struct timespec", "struct timeval", "struct dirent", "struct pollfd", "struct sockaddr",
         "struct sockaddr_in", "struct sockaddr_in6", "struct sockaddr_storage", "struct addrinfo",
         "struct linger", "struct iovec", "struct msghdr", "struct statvfs", "struct in_addr", "struct ip_mreq",
         "fd_set", "struct sched_param", "struct sigaction", "struct hostent", "struct ipv6_mreq", "struct sockaddr_un"]
    F = {"struct stat": "st_dev st_ino st_mode st_nlink st_uid st_gid st_rdev st_size st_atim st_mtim st_ctim st_blksize st_blocks",
         "struct dirent": "d_ino d_type d_name", "struct pollfd": "fd events revents",
         "struct sockaddr": "sa_len sa_family sa_data", "struct sockaddr_in": "sin_len sin_family sin_port sin_addr sin_zero",
         "struct sockaddr_in6": "sin6_len sin6_family sin6_port sin6_flowinfo sin6_addr sin6_scope_id",
         "struct sockaddr_storage": "ss_len ss_family", "struct linger": "l_onoff l_linger",
         "struct addrinfo": "ai_flags ai_family ai_socktype ai_protocol ai_addrlen ai_canonname ai_addr ai_next",
         "struct msghdr": "msg_name msg_namelen msg_iov msg_iovlen msg_control msg_controllen msg_flags",
         "struct statvfs": "f_bsize f_frsize f_blocks f_bfree f_bavail f_files f_ffree f_favail f_fsid f_flag f_namemax",
         "struct timeval": "tv_sec tv_usec", "struct timespec": "tv_sec tv_nsec"}
    q = {f"sizeof {t}": f"sizeof({t})" for t in T} | {f"align {t}": f"_Alignof({t})" for t in T}
    for t in ["char", "wchar_t", "time_t", "off_t", "dev_t", "ino_t", "mode_t", "nlink_t", "blksize_t", "blkcnt_t",
              "clockid_t", "suseconds_t", "nfds_t", "socklen_t"]:
        q[f"signed {t}"] = f"(({t})-1) < 0"
    for s, fs in F.items():
        for f in fs.split():
            q[f"off {s}.{f}"] = f"offsetof({s}, {f})"
            q[f"size {s}.{f}"] = f"sizeof((({s}*)0)->{f})"
    for k, v in values(q).items():
        print(f"{k} = {v}")
    print("missing:", sorted(set(q) - set(values(q))))
