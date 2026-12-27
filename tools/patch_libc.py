#!/usr/bin/env python3
"""Makes a copy of the `libc` crate whose Horizon module describes the Switch, not the 3DS.

usage: patch_libc.py <libc-0.2.x source dir> <output dir>

Every constant the SDK also defines gets the SDK's value (sdkprobe.py). The types and structs
are rewritten below, and layout asserts generated from the SDK's headers are appended, so a
mistake here is a compile error and not memory corruption on the console."""
import re, shutil, sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import sdkprobe

src, out = sys.argv[1:3]
shutil.rmtree(out, ignore_errors=True)
shutil.copytree(src, out)
nl = os.path.join(out, "src/unix/newlib/mod.rs")
hz = os.path.join(out, "src/unix/newlib/horizon/mod.rs")
ux = os.path.join(out, "src/unix/mod.rs")

def sub1(text, old, new, what):
    n = text.count(old)
    if n != 1:
        raise SystemExit(f"patch_libc: expected one {what!r}, found {n}")
    return text.replace(old, new)

# --- constants -------------------------------------------------------------------------------
CONST = re.compile(r"^(\s*(?:pub )?const )([A-Z][A-Za-z0-9_]*)(: )([A-Za-z_:0-9]+)( = )([^;]+);", re.M)
KEEP = {"FD_SETSIZE", "ULONG_SIZE", "PTHREAD_STACK_MIN", "NCCS", "RTLD_DEFAULT", "_PATH_BSHELL"}
texts = {p: open(p).read() for p in (nl, hz)}
names = {m[2] for t in texts.values() for m in CONST.finditer(t)} - KEEP
names = {n for n in names if not n.startswith("__") and "INITIALIZER" not in n}
have = sdkprobe.values({n: n for n in names})
changed = []

def fix(m):
    n = m[2]
    if n not in have:
        return m[0]
    ty, v = m[4], have[n]
    if n.startswith("POLL"):
        ty = "c_short"
    unsigned = ty in ("c_ulong", "c_uint", "mode_t", "usize", "size_t", "crate::clockid_t")
    if not unsigned and ty == "c_int" and v > 0x7FFFFFFF:
        v -= 1 << 32
    if unsigned and v < 0:
        v += 1 << (64 if ty in ("c_ulong", "size_t", "usize", "crate::clockid_t") else 32)
    changed.append(n)
    return f"{m[1]}{n}{m[3]}{ty}{m[5]}{v};"

for p in texts:
    texts[p] = CONST.sub(fix, texts[p])

# --- types -----------------------------------------------------------------------------------
t = texts[nl]
t = sub1(t, "pub type blkcnt_t = i32;", "pub type blkcnt_t = i64;", "blkcnt_t")
t = sub1(t, "pub type blksize_t = i32;", "pub type blksize_t = i64;", "blksize_t")
t = sub1(t, 'if #[cfg(any(target_os = "espidf", target_os = "vita"))] {\n        pub type dev_t',
         'if #[cfg(any(target_os = "espidf", target_os = "vita", target_os = "horizon"))] {\n        pub type dev_t', "dev_t")
t = sub1(t, "pub type sa_family_t = u16;", "pub type sa_family_t = u8;", "sa_family_t")
t = sub1(t, "pub type suseconds_t = i32;", "pub type suseconds_t = i64;", "suseconds_t")
t = sub1(t, "pub type useconds_t = u32;", "pub type useconds_t = u64;", "useconds_t")
# The last branch of the pthread sizes is ours (espidf, vita and rtems have their own).
i = t.index("__SIZEOF_PTHREAD_ATTR_T: usize = 56")
j = t.index("}", i)
sizes = t[i:j]
for name, val in {"ATTR_T": 56, "MUTEXATTR_T": 8, "CONDATTR_T": 8}.items():
    sizes = re.sub(rf"(__SIZEOF_PTHREAD_{name}: usize = )\d+", rf"\g<1>{val}", sizes)
t = t[:i] + sizes + t[j:]
t = sub1(t, "    #[repr(align(4))]\n    pub struct pthread_condattr_t", "    #[repr(align(8))]\n    pub struct pthread_condattr_t", "condattr align")
t = sub1(t, "    pub struct pthread_attr_t {", "    #[cfg_attr(target_os = \"horizon\", repr(align(8)))]\n    pub struct pthread_attr_t {", "attr align")
# `stat` is written out in the horizon module.
texts[nl] = t

h = texts[hz]
h = h.replace("//! ARMv6K Nintendo 3DS C Newlib definitions",
              "//! Nintendo Switch (libnx, devkitA64) definitions, made by ps5upload-nx/tools/patch_libc.py")
a = h.index("    pub struct pollfd {")
b = h.index("    pub struct sockaddr_un {")
h = h[:a] + """    pub struct pollfd {
        pub fd: c_int,
        pub events: c_short,
        pub revents: c_short,
    }

    pub struct sockaddr {
        pub sa_len: u8,
        pub sa_family: crate::sa_family_t,
        pub sa_data: [c_char; 14],
    }

    #[repr(align(8))]
    pub struct sockaddr_storage {
        pub ss_len: u8,
        pub ss_family: crate::sa_family_t,
        __ss_padding: Padding<[c_char; 126]>,
    }

    pub struct sockaddr_in {
        pub sin_len: u8,
        pub sin_family: crate::sa_family_t,
        pub sin_port: crate::in_port_t,
        pub sin_addr: crate::in_addr,
        pub sin_zero: [c_char; 8],
    }

    // As the SDK declares it (no sin6_len; the console has no IPv6).
    pub struct sockaddr_in6 {
        pub sin6_family: crate::sa_family_t,
        pub sin6_port: crate::in_port_t,
        pub sin6_flowinfo: u32,
        pub sin6_addr: crate::in6_addr,
        pub sin6_scope_id: u32,
    }

    pub struct msghdr {
        pub msg_name: *mut c_void,
        pub msg_namelen: crate::socklen_t,
        pub msg_iov: *mut crate::iovec,
        pub msg_iovlen: c_int,
        pub msg_control: *mut c_void,
        pub msg_controllen: crate::socklen_t,
        pub msg_flags: c_int,
    }

""" + h[b:]
h = sub1(h, "        pub st_uid: crate::uid_t,\n        pub st_gid: crate::gid_t,", "        pub st_uid: u16,\n        pub st_gid: u16,", "horizon stat ids")

h = sub1(h, "pub const SIGEV_NONE", "/// The SD card's file system has no symbolic links to follow.\npub const O_NOFOLLOW: c_int = 0;\n\npub const SIGEV_NONE", "O_NOFOLLOW")

# --- layout asserts --------------------------------------------------------------------------
STRUCTS = {
    "stat": "st_dev st_ino st_mode st_nlink st_uid st_gid st_rdev st_size st_atim st_mtim st_ctim st_blksize st_blocks",
    "dirent": "d_ino d_type d_name", "pollfd": "fd events revents", "sockaddr": "sa_family sa_data",
    "sockaddr_in": "sin_family sin_port sin_addr", "sockaddr_in6": "sin6_family sin6_port sin6_addr sin6_scope_id",
    "sockaddr_storage": "ss_family", "linger": "l_onoff l_linger",
    "addrinfo": "ai_flags ai_family ai_socktype ai_protocol ai_addrlen ai_canonname ai_addr ai_next",
    "timeval": "tv_sec tv_usec", "timespec": "tv_sec tv_nsec", "iovec": "iov_base iov_len",
    "msghdr": "msg_name msg_namelen msg_iov msg_iovlen msg_control msg_controllen msg_flags",
    "sched_param": "sched_priority", "in_addr": "s_addr",
    "statvfs": "f_bsize f_frsize f_blocks f_bfree f_bavail f_files f_ffree f_favail f_fsid f_flag f_namemax"}
TYPES = "off_t time_t mode_t nlink_t blksize_t blkcnt_t dev_t ino_t clockid_t suseconds_t nfds_t socklen_t sa_family_t " \
        "pthread_t pthread_key_t wchar_t clock_t useconds_t".split()
ATLEAST = "pthread_mutex_t pthread_cond_t pthread_rwlock_t pthread_attr_t pthread_mutexattr_t pthread_condattr_t".split()
q = {}
for s, fs in STRUCTS.items():
    q["S " + s] = f"sizeof(struct {s})"
    q["A " + s] = f"_Alignof(struct {s})"
    for f in fs.split():
        q[f"O {s} {f}"] = f"offsetof(struct {s}, {f})"
        q[f"F {s} {f}"] = f"sizeof(((struct {s}*)0)->{f})"
for ty in TYPES + ATLEAST:
    q["T " + ty] = f"sizeof({ty})"
    q["U " + ty] = f"_Alignof({ty})"
got = sdkprobe.values(q)
if set(q) != set(got):
    raise SystemExit(f"patch_libc: the SDK has no {sorted(set(q) - set(got))}")
lines = ["\n// What the SDK's headers say (tools/sdkprobe.py).\nconst _: () = {",
         "    const fn sz<T, F>(_: fn(&T) -> &F) -> usize { size_of::<F>() }"]
for k, v in got.items():
    w = k.split()
    if w[0] == "S": lines.append(f"    assert!(size_of::<crate::{w[1]}>() == {v});")
    if w[0] == "A": lines.append(f"    assert!(align_of::<crate::{w[1]}>() == {v});")
    if w[0] == "O": lines.append(f"    assert!(core::mem::offset_of!(crate::{w[1]}, {w[2]}) == {v});")
    if w[0] == "F": lines.append(f"    assert!(sz::<crate::{w[1]}, _>(|s| &s.{w[2]}) == {v});")
    if w[0] == "T": lines.append(f"    assert!(size_of::<crate::{w[1]}>() {'>=' if w[1] in ATLEAST else '=='} {v});")
    if w[0] == "U": lines.append(f"    assert!(align_of::<crate::{w[1]}>() >= {v});")
lines.append("};")
texts[hz] = h + "\n".join(lines) + "\n"

for p, text in texts.items():
    open(p, "w").write(text)
print(f"patch_libc: {len(set(changed))} constants set from the SDK, {len(got)} layout asserts; "
      f"not in the SDK: {len(names) - len(have)}")
