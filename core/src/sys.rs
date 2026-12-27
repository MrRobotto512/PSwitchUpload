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
        fn ps5nx_log(line: *const c_char);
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
    pub fn log(s: &str) {
        eprintln!("ps5nx: {s}");
    }
}

pub use imp::{ip, log, new_file, space};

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
