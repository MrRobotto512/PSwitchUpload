//! Updating the app from its releases on GitHub. Everything comes over HTTPS with the server's
//! certificate checked, and is used only when its SHA-256 is the one GitHub names for it.
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};

pub const LATEST: &str = "https://api.github.com/repos/MrRobotto512/PSwitchUpload/releases/latest";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const TOO_BIG: u64 = 300_000_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub url: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

/// A version of the app, as the file this Switch needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub file: Asset,
}

/// One of the files in an NSP: its content id, and where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub id: [u8; 16],
    pub at: u64,
    pub size: u64,
    pub meta: bool,
}

fn number(v: &str) -> Option<[u32; 3]> {
    let mut n = v.trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let v = [n.next()??, n.next()??, n.next()??];
    n.next().is_none().then_some(v)
}

pub fn newer(a: &str, b: &str) -> bool {
    number(a) > number(b)
}

fn hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.is_ascii() {
        return None;
    }
    let mut out = [0; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

// ---- HTTP

trait Wire: Read + Write {}
impl<T: Read + Write> Wire for T {}

struct Url<'a> {
    tls: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
}

fn parse(url: &str) -> Result<Url<'_>, String> {
    let bad = || format!("GitHub answered with an address that is not its own ({}).", url.chars().take(80).collect::<String>());
    let (tls, rest) = match url.split_once("://") {
        Some(("https", r)) => (true, r),
        // The test build talks to a server of its own on this computer.
        Some(("http", r)) if cfg!(not(target_os = "horizon")) && r.starts_with("127.0.0.1:") => (false, r),
        _ => return Err(bad()),
    };
    let (host, path) = rest.find('/').map_or((rest, "/"), |i| rest.split_at(i));
    if !tls {
        let (host, port) = host.split_once(':').ok_or_else(bad)?;
        return Ok(Url { tls, host, port: port.parse().map_err(|_| bad())?, path });
    }
    let ours = ["github.com", "githubusercontent.com"].iter().any(|d| host == *d || host.strip_suffix(d).is_some_and(|h| h.ends_with('.')));
    if !ours || path.bytes().any(|b| b <= b' ' || b >= 127) {
        return Err(bad());
    }
    Ok(Url { tls, host, port: 443, path })
}

const NO_NET: &str = "GitHub could not be reached. Check the Switch's internet connection.";

fn plain(e: &std::io::Error) -> String {
    crate::sys::log(&format!("update: {e}"));
    if let Some(rustls::Error::InvalidCertificate(c)) = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
        use rustls::CertificateError as C;
        return match c {
            C::Expired | C::NotValidYet | C::ExpiredContext { .. } | C::NotValidYetContext { .. } => {
                "The secure connection to GitHub was refused because of the date. Check the date and time in the Switch's settings.".into()
            }
            _ => "The connection to GitHub is not secure: something else answered in its place. Nothing was changed.".into(),
        };
    }
    NO_NET.into()
}

// ring, as in the rest of the app: it is the one that runs on the Switch.
#[allow(deprecated)]
fn connect(u: &Url) -> Result<Box<dyn Wire>, String> {
    let mut last = std::io::Error::other("no address");
    let all = (u.host, u.port).to_socket_addrs().map_err(|e| plain(&e))?;
    for a in all.filter(|a| a.is_ipv4()).take(4) {
        let s = match TcpStream::connect_timeout(&a, Duration::from_secs(8)) {
            Ok(s) => s,
            Err(e) => {
                last = e;
                continue;
            }
        };
        s.set_read_timeout(Some(Duration::from_secs(20))).and_then(|()| s.set_write_timeout(Some(Duration::from_secs(20)))).map_err(|e| plain(&e))?;
        if !u.tls {
            return Ok(Box::new(s));
        }
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(u.host.to_string()).map_err(|e| e.to_string())?;
        let c = rustls::ClientConnection::new(Arc::new(cfg), name).map_err(|e| e.to_string())?;
        return Ok(Box::new(rustls::StreamOwned::new(c, s)));
    }
    Err(plain(&last))
}

/// What `get` says when GitHub has nothing at the address.
pub(crate) const NOT_THERE: &str = "There is no release on GitHub.";

/// Fetches `url` and hands its body to `each` in pieces; `each` says whether to go on.
pub(crate) fn get(url: &str, each: &mut dyn FnMut(&[u8]) -> Result<bool, String>) -> Result<(), String> {
    let mut url = url.to_string();
    for _ in 0..6 {
        let u = parse(&url)?;
        let mut s = connect(&u)?;
        let ask = format!("GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: PSwitchUpload\r\nAccept: application/vnd.github+json, */*\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n", u.path, u.host);
        s.write_all(ask.as_bytes()).and_then(|()| s.flush()).map_err(|e| plain(&e))?;
        let mut buf = vec![0; 64 * 1024];
        let mut have = Vec::new();
        let end = loop {
            if let Some(i) = have.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            let n = s.read(&mut buf).map_err(|e| plain(&e))?;
            if n == 0 || have.len() > 64 * 1024 {
                return Err(NO_NET.into());
            }
            have.extend_from_slice(&buf[..n]);
        };
        let head = String::from_utf8_lossy(&have[..end]).into_owned();
        have.drain(..end + 4);
        let field = |k: &str| head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(a, _)| a.eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string());
        match head.split(' ').nth(1).unwrap_or("") {
            "200" => {}
            "301" | "302" | "303" | "307" | "308" => {
                url = field("location").ok_or("GitHub's answer was not understood.")?;
                continue;
            }
            "403" | "429" => return Err("GitHub is taking no more questions from this network for now. Try again in an hour.".into()),
            "404" => return Err(NOT_THERE.into()),
            c => return Err(format!("GitHub answered with error {c}. Try again later.")),
        }
        let cut = || "The connection to GitHub was lost. Try again.".to_string();
        if field("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
            loop {
                let mut more = |have: &mut Vec<u8>| -> Result<(), String> {
                    let n = s.read(&mut buf).map_err(|e| plain(&e))?;
                    have.extend_from_slice(&buf[..n]);
                    if n == 0 { Err(cut()) } else { Ok(()) }
                };
                let i = loop {
                    match have.windows(2).position(|w| w == b"\r\n") {
                        Some(i) => break i,
                        None => more(&mut have)?,
                    }
                };
                let line = String::from_utf8_lossy(&have[..i]).into_owned();
                let n = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16).ok().filter(|n| *n < 1 << 28).ok_or_else(cut)?;
                have.drain(..i + 2);
                if n == 0 {
                    return Ok(());
                }
                while have.len() < n + 2 {
                    more(&mut have)?;
                }
                if !each(&have[..n])? {
                    return Ok(());
                }
                have.drain(..n + 2);
            }
        }
        let mut left: u64 = field("content-length").and_then(|v| v.parse().ok()).ok_or("GitHub's answer was not understood.")?;
        let mut piece = have;
        loop {
            piece.truncate(usize::try_from(left).unwrap_or(usize::MAX));
            left -= piece.len() as u64;
            if !piece.is_empty() && !each(&piece)? || left == 0 {
                return Ok(());
            }
            let n = s.read(&mut buf).map_err(|e| plain(&e))?;
            if n == 0 {
                return Err(cut());
            }
            piece.clear();
            piece.extend_from_slice(&buf[..n]);
        }
    }
    Err("GitHub's answer was not understood.".into())
}

// ---- releases

/// The newest release. `nsp`: this app is a title of the HOME Menu, not a file of hbmenu's.
pub fn latest(url: &str, nsp: bool) -> Result<Release, String> {
    let mut body = Vec::new();
    get(url, &mut |b| {
        body.extend_from_slice(b);
        if body.len() > 4 << 20 { Err("GitHub's answer was not understood.".into()) } else { Ok(true) }
    })?;
    read(&body, nsp).ok_or_else(|| "The newest release has no file for this app.".into())
}

fn read(body: &[u8], nsp: bool) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let version = v["tag_name"].as_str()?.trim_start_matches('v').to_string();
    number(&version)?;
    let name = if nsp { "PS5Upload.nsp" } else { "ps5upload.nro" };
    let a = v["assets"].as_array()?.iter().find(|a| a["name"] == name)?;
    let size = a["size"].as_u64().filter(|n| (1..TOO_BIG).contains(n))?;
    let sha256 = hex(a["digest"].as_str()?.strip_prefix("sha256:")?)?;
    Some(Release { version, file: Asset { url: a["browser_download_url"].as_str()?.into(), size, sha256 } })
}

/// Downloads to `to`, and leaves nothing there unless it is the right file. `false`: stopped.
pub fn fetch(a: &Asset, to: &Path, step: &dyn Fn(u64), stop: &AtomicBool) -> Result<bool, String> {
    let card = |e: std::io::Error| format!("The SD card could not be written: {e}.");
    let _ = std::fs::remove_file(to);
    let mut f = std::fs::File::create(to).map_err(card)?;
    let (mut hash, mut n) = (Sha256::new(), 0u64);
    let r = get(&a.url, &mut |b| {
        n += b.len() as u64;
        if n > a.size {
            return Err("The download is not the file GitHub names. Nothing was changed.".into());
        }
        hash.update(b);
        f.write_all(b).map_err(card)?;
        step(n);
        Ok(!stop.load(Relaxed))
    });
    let r = r.and_then(|()| {
        if stop.load(Relaxed) {
            return Ok(false);
        }
        f.sync_all().map_err(card)?;
        if n != a.size || hash.finalize()[..] != a.sha256 {
            return Err("The download was damaged on the way. Nothing was changed; try again.".into());
        }
        Ok(true)
    });
    drop(f);
    if r != Ok(true) {
        let _ = std::fs::remove_file(to);
    }
    r
}

/// The files in an NSP, each checked against its name, which is the start of its SHA-256.
pub fn parts(nsp: &Path) -> Result<Vec<Part>, String> {
    let bad = |what: &str| format!("The new version's file is damaged ({what}). Nothing was changed.");
    let mut f = std::fs::File::open(nsp).map_err(|e| bad(&e.to_string()))?;
    let mut buf = vec![0; 1 << 20];
    let mut head = [0u8; 16];
    f.read_exact(&mut head).map_err(|_| bad("head"))?;
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let (n, names) = (word(&head, 4), word(&head, 8));
    if &head[..4] != b"PFS0" || !(3..=16).contains(&n) || names > 4096 {
        return Err(bad("kind"));
    }
    let mut table = vec![0; n * 24 + names];
    f.read_exact(&mut table).map_err(|_| bad("table"))?;
    let data = (16 + table.len()) as u64;
    let mut out = Vec::new();
    let mut at = 0u64;
    for e in table[..n * 24].chunks(24) {
        let long = |i: usize| u64::from_le_bytes(e[i..i + 8].try_into().unwrap());
        let (off, size) = (long(0), long(8));
        let name = table.get(n * 24 + word(e, 16)..).unwrap_or(&[]).split(|b| *b == 0).next().unwrap_or(&[]);
        let name = std::str::from_utf8(name).map_err(|_| bad("name"))?;
        let id: [u8; 16] = name.strip_suffix(".nca").map(|s| s.strip_suffix(".cnmt").unwrap_or(s)).and_then(hex).ok_or_else(|| bad("name"))?;
        // Ours are one after the other.
        if off != at || size == 0 || size > TOO_BIG {
            return Err(bad("order"));
        }
        let mut hash = Sha256::new();
        let mut left = size;
        while left > 0 {
            let n = buf.len().min(left as usize);
            f.read_exact(&mut buf[..n]).map_err(|_| bad("contents"))?;
            hash.update(&buf[..n]);
            left -= n as u64;
        }
        if hash.finalize()[..16] != id {
            return Err(bad("contents"));
        }
        out.push(Part { id, at: data + off, size, meta: name.ends_with(".cnmt.nca") });
        at += size;
    }
    if out.iter().filter(|p| p.meta).count() != 1 {
        return Err(bad("parts"));
    }
    Ok(out)
}

/// Puts the downloaded file in this app's place. What runs now goes on until it is closed.
pub fn install(file: &Path, nsp: bool) -> Result<(), String> {
    if nsp {
        let p = parts(file)?;
        let r = crate::sys::install_nsp(file, &p);
        let _ = std::fs::remove_file(file);
        return r;
    }
    let mut head = [0u8; 0x20];
    std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut head)).map_err(|e| e.to_string())?;
    if &head[0x10..0x14] != b"NRO0" {
        return Err("The new version's file is damaged. Nothing was changed.".into());
    }
    crate::sys::replace_nro(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standin::{releases, small_nsp};

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.2.10", "0.2.9") && newer("v1.0.0", "0.9.9"));
        assert!(!newer("0.2.0", "0.2.0") && !newer("0.1.9", "0.2.0") && !newer("junk", "0.2.0") && !newer("0.2.0-rc1", "0.1.0"));
    }

    #[test]
    fn only_github_is_asked() {
        assert!(parse("https://api.github.com/x").is_ok() && parse("https://release-assets.githubusercontent.com/a?b=c").is_ok());
        for u in ["http://github.com/x", "https://github.com.evil.example/x", "https://evilgithub.com/x", "https://github.com@evil.example/", "ftp://github.com/", "http://10.0.0.1:80/x", "https://github.com:8443/x"] {
            assert!(parse(u).is_err(), "{u}");
        }
    }

    #[test]
    fn a_release_is_fetched_checked_and_taken_apart() {
        let dir = std::env::temp_dir().join(format!("ps5nx-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (to, go) = (dir.join("new.nsp"), AtomicBool::new(false));
        let nsp = small_nsp(300_000);
        for how in ["", "chunked"] {
            let r = latest(&releases("0.9.0", nsp.clone(), how), true).unwrap();
            assert_eq!((r.version.as_str(), r.file.size), ("0.9.0", nsp.len() as u64));
            let seen = std::cell::Cell::new(0);
            assert_eq!(fetch(&r.file, &to, &|n| seen.set(n), &go), Ok(true));
            assert_eq!((seen.get(), std::fs::read(&to).unwrap() == nsp), (nsp.len() as u64, true));
        }
        let p = parts(&to).unwrap();
        assert_eq!((p.len(), p.iter().map(|p| p.meta).collect::<Vec<_>>()), (3, vec![false, false, true]));
        assert_eq!(p[2].at + p[2].size, nsp.len() as u64);

        for how in ["damaged", "short", "long"] {
            let r = latest(&releases("0.9.0", nsp.clone(), how), true).unwrap();
            assert!(fetch(&r.file, &to, &|_| {}, &go).is_err(), "{how}");
            assert!(!to.exists(), "{how}");
        }
        let r = latest(&releases("0.9.0", nsp.clone(), ""), true).unwrap();
        assert_eq!(fetch(&r.file, &to, &|_| {}, &AtomicBool::new(true)), Ok(false));
        assert!(!to.exists());

        // Every byte of the contents counts, and so does every cut.
        for at in [0, 5, 20, 100, nsp.len() / 2, nsp.len() - 1] {
            let mut b = nsp.clone();
            b[at] ^= 0x41;
            std::fs::write(&to, &b).unwrap();
            assert!(parts(&to).is_err(), "byte {at}");
            std::fs::write(&to, &nsp[..at]).unwrap();
            assert!(parts(&to).is_err(), "cut at {at}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// With PS5NX_NET=1: GitHub itself. With PS5NX_NSP=file: a real NSP.
    #[test]
    fn github_and_a_real_nsp() {
        if let Some(f) = std::env::var_os("PS5NX_NSP") {
            println!("{:?}", parts(Path::new(&f)).unwrap());
        }
        if std::env::var_os("PS5NX_NET").is_some() {
            for nsp in [true, false] {
                let r = latest(LATEST, nsp).unwrap();
                let to = std::env::temp_dir().join(format!("ps5nx-net-{nsp}"));
                assert_eq!(fetch(&r.file, &to, &|_| {}, &AtomicBool::new(false)), Ok(true));
                if nsp {
                    assert_eq!(parts(&to).unwrap().len(), 3);
                }
                println!("{r:?}");
                std::fs::remove_file(to).unwrap();
            }
        }
    }
}
