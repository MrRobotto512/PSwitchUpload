//! Finding consoles on the home network: the question PS5s answer themselves (awake or resting,
//! when Remote Play is on), and every address's helper port for the ones already running it.
//! The loader's port is never tried: a stray connection there can disturb a console that is
//! still loading its programs.
//!
//! It runs on a thread of its own with plain sockets, and one call into the system's network
//! service at a time: whatever that service does with 250 addresses where nothing answers, the
//! rest of the app does not wait for it.
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub host: String,
    pub name: String,
    pub helper: bool,
    /// Its network id, when it answered itself: the same after its address changes.
    pub mac: String,
}

const ASK: &[u8] = b"SRCH * HTTP/1.1\ndevice-discovery-protocol-version:00030010\n\0";
/// How many addresses are tried at once: the Switch has few sockets to give.
const AT_ONCE: usize = 24;
/// How long an address has to answer.
const KNOCK: Duration = Duration::from_millis(450);
/// The answers to the question may take this long.
const HEAR: Duration = Duration::from_millis(2100);

/// A PS5's name and network id.
fn answer(text: &str) -> Option<(String, String)> {
    let field = |k: &str| text.lines().filter_map(|l| l.split_once(':')).find(|(a, _)| a.trim().eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string());
    field("host-type").filter(|t| t.eq_ignore_ascii_case("PS5"))?;
    Some((field("host-name").unwrap_or_default(), field("host-id").unwrap_or_default()))
}

/// The question to everyone, and who answered.
struct Ask {
    s: UdpSocket,
    to: SocketAddr,
}

impl Ask {
    fn open(bcast: Ipv4Addr) -> Option<Ask> {
        let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        s.set_broadcast(true).ok()?;
        s.set_nonblocking(true).ok()?;
        Some(Ask { s, to: SocketAddr::from((bcast, 9302)) })
    }
    fn ask(&self) {
        let _ = self.s.send_to(ASK, self.to);
    }
    fn hear(&self, found: &mut Vec<Found>) {
        let mut buf = [0u8; 2048];
        while let Ok((n, from)) = self.s.recv_from(&mut buf) {
            let host = from.ip().to_string();
            if let Some((name, mac)) = answer(&String::from_utf8_lossy(&buf[..n])) {
                if !found.iter().any(|f| f.host == host) {
                    found.push(Found { host, name, helper: false, mac });
                }
            }
        }
    }
}

/// What the system's network service took its time with: the log's answer to "why was it slow".
#[derive(Default)]
struct Slow {
    connect: Duration,
    close: Duration,
    refused: usize,
}

fn timed<T>(worst: &mut Duration, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    *worst = (*worst).max(t.elapsed());
    r
}

/// Which of `addrs` take a connection within `wait`. Never waits in a call for longer than a
/// tenth of a second, so `stop` is heard at once; `meanwhile` runs between the waits.
fn knock(addrs: &[SocketAddr], wait: Duration, stop: &AtomicBool, mut meanwhile: impl FnMut(), slow: &mut Slow) -> Vec<SocketAddr> {
    use socket2::{Domain, Protocol, Socket, Type};
    let (mut open, mut waiting) = (Vec::new(), Vec::new());
    for a in addrs {
        let Ok(s) = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)) else {
            slow.refused += 1;
            continue;
        };
        if s.set_nonblocking(true).is_err() {
            slow.refused += 1;
            continue;
        }
        match timed(&mut slow.connect, || s.connect(&(*a).into())) {
            Ok(()) => open.push(*a),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.raw_os_error() == Some(libc::EINPROGRESS) => waiting.push((s, *a)),
            Err(_) => {}
        }
    }
    let end = Instant::now() + wait;
    while !waiting.is_empty() && !stop.load(Relaxed) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut fds: Vec<libc::pollfd> = waiting.iter().map(|(s, _)| libc::pollfd { fd: s.as_raw_fd(), events: libc::POLLOUT, revents: 0 }).collect();
        let ms = left.min(Duration::from_millis(100)).as_millis().max(1) as libc::c_int;
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break;
        }
        if n > 0 {
            let mut still = Vec::new();
            for ((s, a), f) in waiting.into_iter().zip(&fds) {
                if f.revents == 0 {
                    still.push((s, a));
                    continue;
                }
                let failed = f.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0;
                if !failed && matches!(s.take_error(), Ok(None)) && s.peer_addr().is_ok() {
                    open.push(a);
                }
                timed(&mut slow.close, || drop(s));
            }
            waiting = still;
        }
        meanwhile();
    }
    for (s, _) in waiting {
        timed(&mut slow.close, || drop(s));
    }
    open
}

/// Every PS5 on the Switch's network. `stop`: give up now, with what there is.
pub fn find(port: u16, stop: &AtomicBool) -> Vec<Found> {
    let Some(ip) = crate::sys::ip() else { return Vec::new() };
    let [a, b, c, me] = ip.octets();
    let began = Instant::now();
    let ask = Ask::open(Ipv4Addr::new(a, b, c, 255));
    let (mut found, mut up, mut slow) = (Vec::new(), Vec::new(), Slow::default());
    let hosts: Vec<SocketAddr> = (1..255).filter(|d| *d != me).map(|d| SocketAddr::from((Ipv4Addr::new(a, b, c, d), port))).collect();
    for (n, some) in hosts.chunks(AT_ONCE).enumerate() {
        if stop.load(Relaxed) {
            break;
        }
        // One question can be lost on Wi-Fi: asked three times while the addresses are tried.
        if let (Some(q), true) = (&ask, n % 4 == 0) {
            q.ask();
        }
        let hear = || ask.iter().for_each(|q| q.hear(&mut found));
        up.extend(knock(some, KNOCK, stop, hear, &mut slow));
    }
    while let (Some(q), false) = (&ask, stop.load(Relaxed)) {
        q.hear(&mut found);
        if began.elapsed() >= HEAR {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    crate::sys::log(&format!(
        "search: {} addresses in {} ms{}, {} PS5s answered, {} helpers; slowest connect call {} ms, slowest close {} ms, {} sockets not given",
        hosts.len(),
        began.elapsed().as_millis(),
        if stop.load(Relaxed) { " (stopped)" } else { "" },
        found.len(),
        up.len(),
        slow.connect.as_millis(),
        slow.close.as_millis(),
        slow.refused
    ));
    for host in up.iter().map(|a| a.ip().to_string()) {
        match found.iter_mut().find(|f| f.host == host) {
            Some(f) => f.helper = true,
            None => found.push(Found { host, name: String::new(), helper: true, mac: String::new() }),
        }
    }
    found.sort_by_key(|f| (!f.helper, f.host.parse::<Ipv4Addr>().map_or(0, u32::from)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_ps5_counts() {
        let ok = "HTTP/1.1 200 Ok\nhost-id:AA\nhost-type:PS5\nhost-name:Living Room\n";
        assert_eq!(answer(ok), Some(("Living Room".into(), "AA".into())));
        assert_eq!(answer(&ok.replace("PS5", "PS4")), None);
        assert_eq!(answer("junk"), None);
    }

    #[test]
    fn a_knock_finds_who_listens() {
        let there = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let (never, mut slow) = (AtomicBool::new(false), Slow::default());
        let open = knock(&[gone, there.local_addr().unwrap()], Duration::from_secs(2), &never, || {}, &mut slow);
        assert_eq!(open, [there.local_addr().unwrap()]);
        assert_eq!(slow.refused, 0);
    }

    /// An address where nothing answers is waited for no longer than asked, and not at all
    /// after a stop.
    #[test]
    fn a_knock_gives_up_in_time() {
        // Addresses for documentation: no route goes there, or nothing answers.
        let nobody: Vec<SocketAddr> = (1..=8).map(|d| SocketAddr::from(([192, 0, 2, d], 9))).collect();
        let (never, mut slow) = (AtomicBool::new(false), Slow::default());
        let t = Instant::now();
        assert!(knock(&nobody, Duration::from_millis(300), &never, || {}, &mut slow).is_empty());
        assert!(t.elapsed() < Duration::from_millis(900), "{:?}", t.elapsed());
        let (stopped, t) = (AtomicBool::new(true), Instant::now());
        assert!(knock(&nobody, Duration::from_secs(5), &stopped, || {}, &mut slow).is_empty());
        assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
    }
}
