//! Away from home: this app's own Tailscale device, and which way each PS5 is reached.
//!
//! The home network always comes first. A PS5 that does not answer at its own address, and whose
//! Tailscale address the app learned at home (from the helper there), is dialled at a port on
//! 127.0.0.1 that this device carries to it (`tailnet`). ps5upload's router does the same
//! (`engine/crates/ps5upload-core/src/route.rs`); the PS5's side is its helper's own Tailscale
//! device, which serves Remote Play and the helper's port and nothing else.
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::tailnet::{Config, Event, Node, PathKind, Proto, Status};

/// Tailscale's own server; `PS5NX_TAILNET_CONTROL` names another one for the tests.
pub const CONTROL: &str = "https://controlplane.tailscale.com";
/// How long a start that needs Tailscale waits for this device to be on it: the app was just
/// opened, or the Switch just woke.
const UP_WAIT: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Phase {
    /// Not wanted.
    #[default]
    Off,
    Starting,
    /// The link to open, on any device, to add this Switch to the person's network.
    NeedsLogin(String),
    /// Signed in; the network's owner has to approve new devices.
    WaitApproval,
    Running,
    /// No network right now.
    Paused,
    /// Its sign-in ran out, or the device was removed from the network.
    SignedOut,
}

/// What the screen shows. Read from a copy the keeper refreshes: the screen never waits.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Summary {
    pub phase: Phase,
    pub ip: Option<Ipv4Addr>,
    pub name: String,
    /// Unix seconds; 0: never.
    pub key_expiry: i64,
    /// The last thing that went wrong, and the last warning, in the device's own words.
    pub error: String,
    pub warn: String,
    /// The saved PS5s this Switch knows a Tailscale address of.
    pub reachable: usize,
    /// Whether a sign-in is kept on this Switch.
    pub signed: bool,
    /// How each of those PS5s is reached through Tailscale now: its home address, whether that
    /// is device to device, how long a packet takes then, and whether the network says the PS5
    /// is on it right now.
    pub paths: Vec<(String, bool, Option<f64>, bool)>,
    /// The devices of the network that may be PS5s (by their name) and are online now.
    pub maybe: Vec<(String, Ipv4Addr)>,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    on: bool,
}

/// The device: this app's own, or in the tests a stand-in that needs no Tailscale server.
enum Dev {
    Real(Node),
    #[cfg(not(target_os = "horizon"))]
    Fake(fake::Fake),
}

impl Dev {
    fn status(&self) -> Status {
        match self {
            Dev::Real(n) => n.status(),
            #[cfg(not(target_os = "horizon"))]
            Dev::Fake(f) => f.status(),
        }
    }
    fn map(&self, udp: bool, ip: Ipv4Addr, port: u16) -> Result<u16, String> {
        match self {
            Dev::Real(n) => n.map(if udp { Proto::Udp } else { Proto::Tcp }, ip, port, 0).map_err(|e| e.to_string()),
            #[cfg(not(target_os = "horizon"))]
            Dev::Fake(f) => f.map(udp, ip, port),
        }
    }
    fn unmap_all(&self) {
        match self {
            Dev::Real(n) => n.unmap_all(),
            #[cfg(not(target_os = "horizon"))]
            Dev::Fake(_) => {}
        }
    }
}

#[derive(Default)]
struct St {
    node: Option<Arc<Dev>>,
    on: bool,
    /// Hosts reached through Tailscale now.
    away: HashSet<String>,
    /// The ones the person sends there to try it, although they answer at home.
    forced: HashSet<String>,
    /// A PS5's home address to its Tailscale address.
    tails: HashMap<String, Ipv4Addr>,
    shown: Summary,
    error: String,
    warn: String,
    keeper: bool,
}

struct Away {
    dir: PathBuf,
    name: String,
    st: Mutex<St>,
}

static IT: OnceLock<Away> = OnceLock::new();
/// The app is closing: no device is started any more, and the keeper ends.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// The keeper's thread is running.
static KEEPING: AtomicBool = AtomicBool::new(false);
/// A device that stays paused this long is started anew: the network may be back without its
/// own look at it having told.
const PAUSED_TOO_LONG: Duration = Duration::from_secs(30);

fn it() -> Option<&'static Away> {
    IT.get()
}

impl Away {
    fn st(&self) -> MutexGuard<'_, St> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn keys(&self) -> PathBuf {
        self.dir.join("tailnet")
    }
    fn saved(&self) -> PathBuf {
        self.dir.join("tailnet.json")
    }
}

fn log(s: &str) {
    crate::sys::log(&format!("tailscale: {s}"));
}

/// A device name Tailscale takes: letters, digits and hyphens.
fn device_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-');
    let out = if out.is_empty() { "switch" } else { out };
    format!("{}-ps5u", &out[..out.len().min(40)])
}

/// Called once, when the app starts. `tails`: what the saved PS5s told about themselves at home.
pub fn init(dir: &Path, name: &str, tails: impl IntoIterator<Item = (String, Ipv4Addr)>) {
    CLOSING.store(false, Ordering::SeqCst);
    let a = IT.get_or_init(|| Away { dir: dir.to_path_buf(), name: device_name(name), st: Mutex::default() });
    let on = crate::client::read_json::<Saved>(&a.saved()).is_some_and(|s| s.on);
    {
        let mut st = a.st();
        st.tails.extend(tails);
        st.on = on;
        st.shown.reachable = st.tails.len();
        st.shown.signed = crate::tailnet::has_keys(&a.keys());
    }
    if on {
        if let Err(e) = start(a) {
            log(&format!("not started: {e}"));
        }
    }
}

/// The UDP port this device's Tailscale uses, new at each start. Not 41641, which every stock
/// Tailscale client asks for: behind one router only one device can have that port towards a
/// given peer, and the other one's direct path to that peer then never comes about (seen at a
/// workplace with a PC on the same Tailscale network: every stream went through a relay).
fn own_port() -> u16 {
    let mut b = [0u8; 2];
    match getrandom::fill(&mut b) {
        Ok(()) => 20000 + u16::from_be_bytes(b) % 40000,
        // 0: the core's own choice.
        Err(_) => 0,
    }
}

fn start(a: &'static Away) -> Result<(), String> {
    if CLOSING.load(Ordering::SeqCst) {
        return Err("the app is closing".into());
    }
    std::fs::create_dir_all(a.keys()).map_err(|e| format!("its folder could not be made ({e})"))?;
    #[cfg(not(target_os = "horizon"))]
    if let Some(f) = fake::Fake::from_env(&a.keys()) {
        return started(a, Dev::Fake(f));
    }
    let control = std::env::var("PS5NX_TAILNET_CONTROL").unwrap_or_else(|_| CONTROL.into());
    let cfg = Config {
        state_dir: a.keys(),
        control_url: control,
        auth_key: std::env::var("PS5NX_TAILNET_AUTHKEY").unwrap_or_default(),
        hostname: a.name.clone(),
        os: crate::tailnet::os_name().into(),
        verbose: if crate::sys::debug() { 2 } else { 1 },
        udp_port: own_port(),
        ..Default::default()
    };
    let node = Node::start(&cfg, |e| match e {
        // Never the link itself: whoever opens it signs this Switch in.
        Event::LoginUrl(_) => log("a sign-in link is ready"),
        Event::State(s) => log(&format!("now {s}")),
        // With the Switch's own word on its connection: whether it was the Wi-Fi that went.
        Event::Log(l) if l.starts_with("network down") || l.starts_with("network up") => log(&format!("{l}; {}", crate::sys::link())),
        Event::Log(l) | Event::Path(l) => log(&l),
        Event::Error(e) => {
            log(&format!("error: {e}"));
            if let Some(a) = it() {
                a.st().error = e;
            }
        }
        Event::Warning(w) => {
            log(&format!("warning: {w}"));
            if let Some(a) = it() {
                a.st().warn = w;
            }
        }
        Event::NetmapChanged => {}
    })
    .map_err(|e| e.to_string())?;
    // A Switch that changes networks has its new one at once, like a phone.
    node.set_resume_after(Duration::from_secs(1));
    started(a, Dev::Real(node))
}

fn started(a: &'static Away, node: Dev) -> Result<(), String> {
    if CLOSING.load(Ordering::SeqCst) {
        drop(node);
        return Err("the app is closing".into());
    }
    let old = {
        let mut st = a.st();
        st.error.clear();
        st.warn.clear();
        st.shown.phase = Phase::Starting;
        let keeper = std::mem::replace(&mut st.keeper, true);
        if !keeper {
            KEEPING.store(true, Ordering::SeqCst);
            let made = std::thread::Builder::new().name("away".into()).stack_size(256 << 10).spawn(move || {
                keep(a);
                a.st().keeper = false;
                KEEPING.store(false, Ordering::SeqCst);
            });
            if made.is_err() {
                KEEPING.store(false, Ordering::SeqCst);
                st.keeper = false;
            }
        }
        st.node.replace(Arc::new(node))
    };
    // Outside the lock: ending a device waits for its threads, which may be reporting something.
    drop(old);
    Ok(())
}

/// Ends the device (its keys stay) and forgets every way through it.
fn end(a: &Away) {
    let old = {
        let mut st = a.st();
        st.away.clear();
        st.forced.clear();
        st.shown = Summary { reachable: st.tails.len(), signed: st.shown.signed, ..Default::default() };
        st.node.take()
    };
    if let Some(n) = old {
        n.unmap_all();
        drop(n);
    }
}

fn look(a: &Away, node: &Dev) -> Summary {
    let s = node.status();
    let phase = match s.state.as_str() {
        "running" => Phase::Running,
        "needs-login" if !s.login_url.is_empty() => Phase::NeedsLogin(s.login_url.clone()),
        "wait-approval" => Phase::WaitApproval,
        "paused" => Phase::Paused,
        "signed-out" => Phase::SignedOut,
        _ => Phase::Starting,
    };
    let st = a.st();
    let paths = st.tails.iter().map(|(host, ip)| {
        let p = s.peers.iter().find(|p| p.ip == Some(*ip));
        (host.clone(), p.is_some_and(|p| p.path == PathKind::Direct), p.and_then(|p| p.latency_ms), p.is_some_and(|p| p.online))
    }).collect();
    let signed = st.shown.signed || phase == Phase::Running;
    // A PS5 is called "PS5" there, or after its own name with "-ps5u", as this Switch is.
    let maybe = s.peers.iter().filter(|p| p.online).filter_map(|p| {
        let name = p.name.split('.').next().unwrap_or("").to_ascii_lowercase();
        (name.starts_with("ps5") || name.ends_with("-ps5u")).then_some((name, p.ip?))
    }).collect();
    Summary { phase, ip: s.ip, name: s.name, key_expiry: s.key_expiry, error: st.error.clone(), warn: st.warn.clone(), reachable: st.tails.len(), signed, paths, maybe }
}

/// Keeps the screen's copy fresh, and starts the device again after the Switch slept: sleep ends
/// every socket, the ones on 127.0.0.1 too. A stay in the HOME Menu also stops the app for a
/// while but ends no socket: whether they died is what the network side's own wake-up socket
/// tells, which had to be replaced then (`client::mended`).
fn keep(a: &'static Away) {
    let mut last = Instant::now();
    let mut mended = crate::client::mended();
    let mut paused: Option<Instant> = None;
    loop {
        // In short steps: the app closing is not kept waiting.
        for _ in 0..10 {
            if CLOSING.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut stood = last.elapsed();
        if stood > Duration::from_secs(4) {
            // The network side notices within a moment of waking.
            std::thread::sleep(Duration::from_millis(400));
            if crate::client::mended() == mended {
                log(&format!("the app stood still for {} ms, and its sockets lived through it", stood.as_millis()));
                stood = Duration::ZERO;
            }
        }
        mended = crate::client::mended();
        last = Instant::now();
        let (node, on) = {
            let st = a.st();
            (st.node.clone(), st.on)
        };
        let Some(node) = node else { continue };
        if stood > Duration::from_secs(4) && on {
            log(&format!("the app stood still for {} ms and its sockets are gone (the Switch slept): starting again", stood.as_millis()));
            drop(node);
            end(a);
            if let Err(e) = start(a) {
                log(&format!("not started again: {e}"));
            }
            last = Instant::now();
            continue;
        }
        let now = look(a, &node);
        drop(node);
        if now.phase != Phase::Paused {
            paused = None;
        } else if paused.get_or_insert_with(Instant::now).elapsed() >= PAUSED_TOO_LONG && on {
            log("paused for long: starting again");
            end(a);
            if let Err(e) = start(a) {
                log(&format!("not started again: {e}"));
            }
            paused = None;
            last = Instant::now();
            continue;
        }
        a.st().shown = now;
    }
}

pub fn summary() -> Summary {
    it().map(|a| a.st().shown.clone()).unwrap_or_default()
}

fn save(a: &Away, on: bool) {
    if let Err(e) = crate::client::write_json(&a.saved(), &Saved { on }) {
        log(&format!("the choice could not be saved: {e}"));
    }
}

/// Turns Tailscale on: with a kept sign-in it connects, without one a link to sign in follows.
pub fn turn_on() -> Result<(), String> {
    let a = it().ok_or("The app has not started yet.")?;
    a.st().on = true;
    save(a, true);
    if a.st().node.is_some() {
        return Ok(());
    }
    start(a).map_err(|e| format!("Tailscale did not start: {e}."))
}

/// The app is closing: ends the device and the keeper, and waits for their threads for at most
/// `limit`. `false`: some are still running. They use the network and this app's memory, so
/// the app must not hand either back while they do (a Switch that crashed on closing the app,
/// 0.4.0 to 0.4.2: the device was never ended, and went on after the network was closed).
pub fn shutdown(limit: Duration) -> bool {
    let Some(a) = it() else { return true };
    CLOSING.store(true, Ordering::SeqCst);
    let until = Instant::now() + limit;
    let gone = |what: &dyn Fn() -> bool| {
        while !what() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        what()
    };
    // The keeper first: it may be starting a device this moment.
    if !gone(&|| !KEEPING.load(Ordering::SeqCst)) {
        log("closing: the keeper did not end in time");
        return false;
    }
    // Ending a device waits for its threads, and those may wait for a network that is gone.
    let Ok(ending) = std::thread::Builder::new().name("away-end".into()).stack_size(256 << 10).spawn(move || {
        let old = a.st().node.take();
        end(a);
        let Some(mut node) = old else { return false };
        node.unmap_all();
        // Its threads end where the last holder lets go of it: here, once a call that is
        // running on another thread has returned.
        loop {
            match Arc::try_unwrap(node) {
                Ok(dev) => break drop(dev),
                Err(held) => node = held,
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }) else {
        return false;
    };
    if !gone(&|| ending.is_finished()) {
        log("closing: the device did not end in time");
        return false;
    }
    if ending.join().unwrap_or(false) {
        log("ended, for the app to close");
    }
    true
}

/// Leaves the network until it is turned on again; the sign-in is kept.
pub fn turn_off() {
    let Some(a) = it() else { return };
    a.st().on = false;
    save(a, false);
    end(a);
}

/// Turns it off and forgets the sign-in: the next start asks for a new one. The device stays in
/// the list of the person's network until they remove it there, or it runs out.
pub fn sign_out() {
    let Some(a) = it() else { return };
    turn_off();
    a.st().shown.signed = false;
    if let Ok(dir) = std::fs::read_dir(a.keys()) {
        for f in dir.flatten() {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// What the PS5 at `host` said its Tailscale address is; `None`: it has none now.
pub fn learn(host: &str, ip: Option<Ipv4Addr>) {
    let Some(a) = it() else { return };
    let mut st = a.st();
    match ip {
        Some(ip) => st.tails.insert(host.into(), ip),
        None => st.tails.remove(host),
    };
    st.shown.reachable = st.tails.len();
}

/// A port on this Switch that reaches `ip:port` on the network, whatever is there: for asking a
/// device whether it is one of the saved PS5s.
pub fn through(ip: Ipv4Addr, port: u16, udp: bool) -> Option<SocketAddr> {
    let node = it()?.st().node.clone()?;
    node.map(udp, ip, port).ok().map(|p| SocketAddr::from(([127, 0, 0, 1], p)))
}

/// This Switch's own Tailscale address, once it is on the network.
pub fn own_ip() -> Option<Ipv4Addr> {
    let s = summary();
    s.ip.filter(|_| s.phase == Phase::Running)
}

/// The person starts something with `host`: its home address is tried first again, unless they
/// are trying Tailscale out.
pub fn home(host: &str) {
    if let Some(a) = it() {
        let mut st = a.st();
        if !st.forced.contains(host) && st.away.remove(host) {
            log(&format!("{host}: its home address is tried first again"));
        }
    }
}

/// "Try it now": sends `host` through Tailscale although it answers at home, until this is
/// undone or the app is closed. Waits for this Switch to be on the network: not for the screen.
pub fn force(host: &str, on: bool) -> Result<(), String> {
    let a = it().ok_or("The app has not started yet.")?;
    if !on {
        let mut st = a.st();
        if st.forced.remove(host) {
            st.away.remove(host);
            log(&format!("{host}: back on the home network"));
        }
        return Ok(());
    }
    let ip = a.st().tails.get(host).copied().ok_or("This PS5 has not told this Switch its Tailscale address yet.")?;
    up(a).map_err(|state| format!("This Switch is not on Tailscale ({state})."))?;
    let mut st = a.st();
    st.forced.insert(host.into());
    st.away.insert(host.into());
    log(&format!("{host}: reached through Tailscale from now, at {ip}, because the person is trying it"));
    Ok(())
}

pub fn is_forced(host: &str) -> bool {
    it().is_some_and(|a| a.st().forced.contains(host))
}

/// Waits for this device to be on the network, when it is still getting there. `Err`: the state
/// it is in instead.
fn up(a: &Away) -> Result<(), String> {
    let until = Instant::now() + UP_WAIT;
    loop {
        // Asked for each time: the device is another one after a sleep.
        let Some(node) = a.st().node.clone() else { return Err("off".into()) };
        let state = node.status().state;
        drop(node);
        match state.as_str() {
            "running" => return Ok(()),
            "needs-login" | "signed-out" | "wait-approval" | "stopped" => return Err(state),
            _ if Instant::now() >= until => return Err(state),
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

pub fn is_away(host: &str) -> bool {
    it().is_some_and(|a| a.st().away.contains(host))
}

/// Whether `host` could be reached through Tailscale if home is silent.
pub fn has_way(host: &str) -> bool {
    it().is_some_and(|a| {
        let st = a.st();
        st.node.is_some() && st.tails.contains_key(host)
    })
}

/// The same from what the screen's copy holds: asks nothing, so the screen may call it.
pub fn words_shown(host: &str, s: &Summary) -> Option<String> {
    if !is_away(host) {
        return None;
    }
    Some(match s.paths.iter().find(|p| p.0 == host) {
        Some((_, true, Some(ms), _)) => format!("through Tailscale (direct, {ms:.0} ms)"),
        Some((_, true, None, _)) => "through Tailscale (direct)".into(),
        Some((_, false, ..)) => "through Tailscale (relayed)".into(),
        None => "through Tailscale".into(),
    })
}

/// How `host` is reached now, in words for the person; `None`: at home. Asks the device: not
/// for the screen.
pub fn words(host: &str) -> Option<String> {
    match route::via(host) {
        route::Via::Lan => None,
        route::Via::TailnetDirect { latency_ms: Some(ms) } => Some(format!("through Tailscale (direct, {ms:.0} ms)")),
        route::Via::TailnetDirect { latency_ms: None } => Some("through Tailscale (direct)".into()),
        route::Via::TailnetRelayed => Some("through Tailscale (relayed)".into()),
    }
}

/// What the code copied from ps5upload asks its router.
pub mod route {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    pub enum Via {
        /// Its own address (the home network).
        Lan,
        /// Tailscale, device to device.
        TailnetDirect { latency_ms: Option<f64> },
        /// Tailscale through one of its relay servers: slower.
        TailnetRelayed,
    }
    impl Via {
        pub fn is_tailnet(&self) -> bool {
            *self != Via::Lan
        }
    }

    /// `Some(local)` to dial in place of `host:port`; `None`: the console itself.
    pub fn dial(host: &str, port: u16, udp: bool) -> Option<SocketAddr> {
        let a = it()?;
        let (node, ip) = {
            let st = a.st();
            if !st.away.contains(host) {
                return None;
            }
            (st.node.clone()?, *st.tails.get(host)?)
        };
        match node.map(udp, ip, port) {
            Ok(p) => Some(SocketAddr::from(([127, 0, 0, 1], p))),
            Err(e) => {
                log(&format!("no way to {ip}:{port} could be opened: {e}"));
                None
            }
        }
    }

    pub fn via(host: &str) -> Via {
        let Some(a) = it() else { return Via::Lan };
        let (node, ip) = {
            let st = a.st();
            if !st.away.contains(host) {
                return Via::Lan;
            }
            match (st.node.clone(), st.tails.get(host)) {
                (Some(n), Some(ip)) => (n, *ip),
                _ => return Via::Lan,
            }
        };
        match node.status().peers.iter().find(|p| p.ip == Some(ip)) {
            Some(p) if p.path == PathKind::Direct => Via::TailnetDirect { latency_ms: p.latency_ms },
            _ => Via::TailnetRelayed,
        }
    }

    /// Which way a connection to `host` that dialled `dialed` went, for a log line.
    pub fn way(host: &str, dialed: &str) -> &'static str {
        let to = dialed.parse::<SocketAddr>().ok();
        if to.is_none() || to.map(|t| t.ip()) == host.parse().ok() {
            return "the home network";
        }
        match via(host) {
            Via::TailnetDirect { .. } => "Tailscale (direct)",
            Via::TailnetRelayed => "Tailscale (relayed)",
            Via::Lan => "Tailscale",
        }
    }

    /// How long to wait for `host` to answer something that takes `home` at most at home.
    pub fn wait_for(host: &str, home: Duration, tailnet: Duration) -> Duration {
        if is_away(&crate::events::console_host(host)) {
            home.max(tailnet)
        } else {
            home
        }
    }

    /// `host` did not answer at its home address for `what`. True when it is reached through
    /// Tailscale from now on, so the caller dials again. Waits for this device to be on the
    /// network when it is still getting there: call it from code that may wait.
    pub fn home_failed(host: &str, what: &str) -> bool {
        let Some(a) = it() else { return false };
        let ip = {
            let st = a.st();
            if st.away.contains(host) || st.node.is_none() {
                return false;
            }
            let Some(ip) = st.tails.get(host) else { return false };
            *ip
        };
        if let Err(state) = up(a) {
            log(&format!("{host} did not answer at home ({what}), and this Switch is not on Tailscale ({state})"));
            return false;
        }
        a.st().away.insert(host.into());
        log(&format!("{host} did not answer at home ({what}): from now through Tailscale, at {ip}"));
        true
    }
}

/// A device for the tests: `PS5NX_AWAY_FAKE=100.64.0.5=127.0.0.1` stands for a Tailscale network
/// on which the PS5 with the first address is the machine at the second. It asks for a sign-in
/// the first time, and carries TCP and UDP like the real one, through ports on 127.0.0.1.
#[cfg(not(target_os = "horizon"))]
mod fake {
    use super::*;
    use std::io::Write;
    use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};

    pub struct Fake {
        tail: Ipv4Addr,
        real: Ipv4Addr,
        keys: PathBuf,
        began: Instant,
        maps: Mutex<HashMap<(bool, u16), u16>>,
    }

    impl Fake {
        pub fn from_env(keys: &Path) -> Option<Fake> {
            let v = std::env::var("PS5NX_AWAY_FAKE").ok()?;
            let (tail, real) = v.split_once('=')?;
            Some(Fake { tail: tail.parse().ok()?, real: real.parse().ok()?, keys: keys.join("tailnet-state.json"), began: Instant::now(), maps: Mutex::default() })
        }

        pub fn status(&self) -> Status {
            let signed = self.keys.exists();
            let asking = !signed && self.began.elapsed() < Duration::from_millis(1500);
            if !signed && !asking {
                let _ = std::fs::File::create(&self.keys).and_then(|mut f| f.write_all(b"{}"));
            }
            Status {
                state: if asking { "needs-login" } else { "running" }.into(),
                ip: (!asking).then_some(Ipv4Addr::new(100, 64, 0, 9)),
                name: "nintendo-switch-ps5u".into(),
                home_derp: 1,
                home_latency_ms: Some(20.0),
                derp_connected: !asking,
                udp_port: 41641,
                endpoints: Vec::new(),
                key_expiry: 0,
                login_url: if asking { "https://login.tailscale.com/a/1a2b3c4d5e6f".into() } else { String::new() },
                peers: vec![crate::tailnet::PeerStatus {
                    name: "ps5-test-ps5u".into(),
                    ip: Some(self.tail),
                    online: true,
                    handshake: true,
                    path: PathKind::Direct,
                    direct: Some("198.51.100.7:41641".into()),
                    derp_region: 0,
                    latency_ms: Some(12.0),
                    last_rx_ms: Some(5),
                }],
            }
        }

        pub fn map(&self, udp: bool, ip: Ipv4Addr, port: u16) -> Result<u16, String> {
            if ip != self.tail {
                return Err(format!("{ip} is not on this network"));
            }
            let mut maps = self.maps.lock().unwrap();
            if let Some(p) = maps.get(&(udp, port)) {
                return Ok(*p);
            }
            let to = SocketAddr::from((self.real, port));
            let local = if udp { carry_udp(to) } else { carry_tcp(to) }.map_err(|e| e.to_string())?;
            maps.insert((udp, port), local);
            Ok(local)
        }
    }

    fn carry_tcp(to: SocketAddr) -> std::io::Result<u16> {
        let l = TcpListener::bind("127.0.0.1:0")?;
        let port = l.local_addr()?.port();
        std::thread::spawn(move || {
            for a in l.incoming().flatten() {
                let Ok(b) = TcpStream::connect(to) else { continue };
                for (mut from, mut into) in [(a.try_clone(), b.try_clone()), (b.try_clone(), a.try_clone())].into_iter().filter_map(|(x, y)| Some((x.ok()?, y.ok()?))) {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut into);
                        let _ = into.shutdown(Shutdown::Write);
                    });
                }
            }
        });
        Ok(port)
    }

    fn carry_udp(to: SocketAddr) -> std::io::Result<u16> {
        let near = UdpSocket::bind("127.0.0.1:0")?;
        let far = UdpSocket::bind("0.0.0.0:0")?;
        far.connect(to)?;
        let port = near.local_addr()?.port();
        let asker = Arc::new(Mutex::new(None));
        let (n2, f2, a2) = (near.try_clone()?, far.try_clone()?, asker.clone());
        std::thread::spawn(move || {
            let mut b = [0u8; 2048];
            while let Ok((n, from)) = near.recv_from(&mut b) {
                *asker.lock().unwrap() = Some(from);
                let _ = far.send(&b[..n]);
            }
        });
        std::thread::spawn(move || {
            let mut b = [0u8; 2048];
            loop {
                // A refused datagram comes back as an error on a connected socket: not the end.
                let Ok(n) = f2.recv(&mut b) else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                if let Some(to) = *a2.lock().unwrap() {
                    let _ = n2.send_to(&b[..n], to);
                }
            }
        });
        Ok(port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_name_is_what_tailscale_takes() {
        assert_eq!(device_name("Sam's Switch"), "sam-s-switch-ps5u");
        assert_eq!(device_name("  "), "switch-ps5u");
        assert_eq!(device_name("Nintendo Switch"), "nintendo-switch-ps5u");
        assert!(device_name(&"x".repeat(90)).len() <= 45);
    }

    #[test]
    fn nothing_is_routed_before_the_app_started_its_device() {
        assert_eq!(route::dial("192.0.2.77", 9295, false), None);
        assert_eq!(route::via("192.0.2.77"), route::Via::Lan);
        assert!(!route::home_failed("192.0.2.77", "a test"));
        assert_eq!(route::wait_for("192.0.2.77:9295", Duration::from_secs(2), Duration::from_secs(8)), Duration::from_secs(2));
        assert_eq!(route::way("192.0.2.77", "192.0.2.77:9295"), "the home network");
    }
}
