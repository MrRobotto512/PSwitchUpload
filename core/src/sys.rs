//! What differs between the Switch and the Linux test build.
use std::io;
use std::path::Path;

#[cfg(target_os = "horizon")]
mod imp {
    use super::*;
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_void};

    extern "C" {
        fn ps5nx_random(buf: *mut c_void, len: usize);
        fn ps5nx_new_file(path: *const c_char, size: u64) -> c_int;
        fn ps5nx_space(free: *mut u64, total: *mut u64) -> c_int;
        fn ps5nx_ip() -> u32;
        fn ps5nx_link() -> u32;
        fn ps5nx_log(line: *const c_char);
        fn ps5nx_is_nsp() -> bool;
        fn ps5nx_install_nsp(path: *const c_char, parts: *const Part, n: usize, why: *mut c_char, cap: usize) -> c_int;
        fn ps5nx_replace_nro(path: *const c_char) -> c_int;
    }

    #[repr(C)]
    struct Part {
        id: [u8; 16],
        at: u64,
        size: u64,
        meta: u32,
    }

    pub fn is_nsp() -> bool {
        unsafe { ps5nx_is_nsp() }
    }
    fn path(p: &Path) -> Result<CString, String> {
        use std::os::unix::ffi::OsStrExt;
        CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string())
    }
    /// Puts the contents of an NSP in this title's place.
    pub fn install_nsp(p: &Path, parts: &[crate::update::Part]) -> Result<(), String> {
        let v: Vec<Part> = parts.iter().map(|p| Part { id: p.id, at: p.at, size: p.size, meta: p.meta.into() }).collect();
        let (p, mut why) = (path(p)?, [0u8; 300]);
        if unsafe { ps5nx_install_nsp(p.as_ptr(), v.as_ptr(), v.len(), why.as_mut_ptr().cast(), why.len()) } == 0 {
            return Ok(());
        }
        let n = why.iter().position(|b| *b == 0).unwrap_or(0);
        let t = String::from_utf8_lossy(&why[..n]).into_owned();
        log(&format!("update: {t}"));
        Err(t)
    }
    /// Swaps this app's own file for `p` when it closes.
    pub fn replace_nro(p: &Path) -> Result<(), String> {
        match unsafe { ps5nx_replace_nro(path(p)?.as_ptr()) } {
            0 => Ok(()),
            _ => Err("PS5Upload does not know where its own file is. Copy the new version to the SD card yourself.".into()),
        }
    }

    /// The random source of getrandom 0.4 (`--cfg getrandom_backend="custom"`): libnx's
    /// generator, seeded by the kernel.
    #[no_mangle]
    unsafe extern "Rust" fn __getrandom_v03_custom(dest: *mut u8, len: usize) -> Result<(), getrandom::Error> {
        unsafe { ps5nx_random(dest.cast(), len) };
        Ok(())
    }

    pub fn new_file(p: &Path, size: u64) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(p.as_os_str().as_bytes())?;
        match unsafe { ps5nx_new_file(c.as_ptr(), size) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }
    pub fn space() -> Option<(u64, u64)> {
        let (mut f, mut t) = (0, 0);
        (unsafe { ps5nx_space(&mut f, &mut t) } == 0).then_some((f, t))
    }
    pub fn ip() -> Option<std::net::Ipv4Addr> {
        let ip = unsafe { ps5nx_ip() };
        (ip != 0).then(|| std::net::Ipv4Addr::from(ip.to_ne_bytes()))
    }
    /// The Switch's own connection, for the log.
    pub fn link() -> String {
        let v = unsafe { ps5nx_link() };
        if v == 0 {
            return "this Switch has no network connection".into();
        }
        let kind = match (v >> 8) & 0xff {
            1 => "Wi-Fi",
            2 => "a cable",
            _ => "a network",
        };
        let state = if v >> 24 == 4 { "connected" } else { "still connecting" };
        format!("this Switch is on {kind}, signal {} of 3, {state}{}", (v >> 16) & 0xff, ip().map(|a| format!(", at {a}")).unwrap_or_default())
    }
    /// Its Wi-Fi signal, 0 to 3.
    pub fn bars() -> Option<u32> {
        let v = unsafe { ps5nx_link() };
        ((v >> 8) & 0xff == 1).then_some((v >> 16) & 0xff)
    }
    pub fn log(s: &str) {
        if let Ok(c) = CString::new(s) {
            unsafe { ps5nx_log(c.as_ptr()) }
        }
    }
}

#[cfg(not(target_os = "horizon"))]
mod imp {
    use super::*;
    pub fn new_file(_: &Path, _: u64) -> io::Result<()> {
        Ok(())
    }
    pub fn space() -> Option<(u64, u64)> {
        let gb = 1_000_000_000;
        Some((std::env::var("PS5NX_FREE").ok().and_then(|v| v.parse().ok()).unwrap_or(211 * gb), 512 * gb))
    }
    pub fn ip() -> Option<std::net::Ipv4Addr> {
        std::env::var("PS5NX_IP").ok()?.parse().ok()
    }
    /// PS5NX_NRO: be the file of hbmenu's instead of the HOME Menu's title.
    pub fn is_nsp() -> bool {
        std::env::var_os("PS5NX_NRO").is_none()
    }
    pub fn install_nsp(_: &Path, parts: &[crate::update::Part]) -> Result<(), String> {
        log(&format!("installing {} parts", parts.len()));
        std::thread::sleep(std::time::Duration::from_millis(700));
        std::env::var("PS5NX_REFUSE").map_or(Ok(()), Err)
    }
    pub fn replace_nro(p: &Path) -> Result<(), String> {
        log(&format!("replacing with {}", p.display()));
        Ok(())
    }
    pub fn link() -> String {
        std::env::var("PS5NX_LINK").unwrap_or_else(|_| "this side's own connection is not asked here".into())
    }
    pub fn bars() -> Option<u32> {
        None
    }
    pub fn log(s: &str) {
        eprintln!("ps5nx: {s}");
    }
}

pub use imp::{bars, install_nsp, ip, is_nsp, link, log, new_file, replace_nro, space};

/// `secs` moved by the time zone the Switch is set to: written out as a date and time, it reads
/// as the Switch's own clock does. (libnx gives the C library the zone when the app starts.)
pub fn local(secs: u64) -> u64 {
    // The C library's `struct tm` begins with nine ints on both systems; room for what follows.
    #[repr(C)]
    struct Tm {
        v: [i32; 9],
        rest: [u64; 8],
    }
    extern "C" {
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let (t, mut tm) = (secs as i64, Tm { v: [0; 9], rest: [0; 8] });
    if unsafe { localtime_r(&t, &mut tm) }.is_null() {
        return secs;
    }
    let [s, mi, h, d, mo, y, ..] = tm.v.map(i64::from);
    // Days from a date (Howard Hinnant's days_from_civil).
    let (y, m) = (y + 1900 - i64::from(mo < 2), mo + 1);
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let there = days * 86_400 + h * 3600 + mi * 60 + s;
    // A zone is hours from here, not years: anything else is an answer not to be believed.
    if (there - t).abs() <= 15 * 3600 { there as u64 } else { secs }
}

/// Whether to log every step of the Remote Play handshake: always on the Switch, where the log
/// is all there is to go by when it does not work.
pub fn debug() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| cfg!(target_os = "horizon") || std::env::var_os("PS5NX_DEBUG").is_some())
}

/// Names FAT (the SD card) cannot hold.
pub fn bad_name(name: &str) -> bool {
    name.is_empty()
        || name.contains([':', '*', '?', '"', '<', '>', '|', '\\', '/'])
        || name.chars().any(|c| (c as u32) < 32)
        || name.ends_with(['.', ' '])
}

/// "14.2 GB".
pub fn size_text(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut u) = (n as f64, 0);
    while v >= 999.5 && u < 4 {
        v /= 1000.0;
        u += 1;
    }
    match u {
        0 => format!("{n} B"),
        _ if v >= 99.95 => format!("{v:.0} {}", U[u]),
        _ => format!("{v:.1} {}", U[u]),
    }
}
