//! One PS5 at a time: connecting, pairing, and its files. Everything here runs on the async
//! runtime and answers with an [`Event`]; the drawing thread never waits.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ava1::keys::Identity;
use ava1::peers::PeerStore;
use ava1::session::{connect_expecting, Session, Timing};
use ava1::wire::Message;
use ava1::Ava1Error;
use serde::{Deserialize, Serialize};

use crate::discover::Found;
use crate::gen;
use crate::transfer::Queue;

pub struct Config {
    /// Where the app keeps its keys, consoles and unfinished transfers.
    pub dir: PathBuf,
    /// The helper sent to the PS5.
    pub elf: PathBuf,
    /// What the PS5 calls this device.
    pub name: String,
    pub helper_port: u16,
    pub loader_port: u16,
    /// Where the newest release of this app is described.
    pub releases: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    pub mtime: u64,
}

/// Folders first, then by name without regard to case.
pub fn sort(v: &mut [Entry]) {
    v.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase(), e.name.clone()));
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Console {
    pub host: String,
    #[serde(default)]
    pub name: String,
    /// The key it answered with when it was paired, in hex: another device at its address is
    /// refused.
    #[serde(default)]
    pub key: String,
    /// The person's own name for it; empty: the PS5's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Its address on the person's Tailscale network, as its helper told at home; empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tail: String,
}

/// What the PS5's own Tailscale device says about itself (the helper's method 198).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ps5Tail {
    pub enabled: bool,
    /// "running", "needs-login", "connecting", ...
    pub state: String,
    pub ip: Option<std::net::Ipv4Addr>,
    pub name: String,
    /// While it waits for the person to sign it in.
    pub login_url: String,
    pub error: String,
    pub warning: String,
    /// Whether every device on the network may reach it, or only the listed ones.
    pub allow_all: bool,
    pub allowed: Vec<std::net::Ipv4Addr>,
}

impl Ps5Tail {
    fn parse(text: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        Some(Ps5Tail {
            enabled: v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(false),
            state: s("state"),
            ip: s("ip").parse().ok(),
            name: s("name"),
            login_url: s("login_url"),
            error: s("error"),
            warning: s("warning"),
            allow_all: s("allow_mode") == "all",
            allowed: s("allow").split(',').filter_map(|i| i.trim().parse().ok()).collect(),
        })
    }
}

/// Whether a saved PS5 answers at its address right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    On,
    /// In rest mode, with its network features on.
    Rest,
    /// Nothing answered: off, away, or not saying.
    Silent,
}

/// What the app asks of the PS5's Tailscale device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailOp {
    Status,
    /// Join the person's network: a link to sign it in follows, unless it is signed in already.
    Enable,
    /// Leave it; its sign-in is kept.
    Disable,
}

impl Console {
    /// The name to show.
    pub fn shown(&self) -> &str {
        match (self.label.is_empty(), self.name.is_empty()) {
            (false, _) => &self.label,
            (true, false) => &self.name,
            (true, true) => "the PS5",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Volume {
    pub path: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub writable: bool,
    pub is_placeholder: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Hardware {
    pub model: String,
    pub cpu_temp: Option<i32>,
    pub soc_temp: Option<i32>,
    pub fan: Option<i32>,
    pub cpu_use: Option<i32>,
}

/// Remote Play in the PS5's own settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    /// On, but not for the PS5's user (firmware 10.00 and later).
    NotForUser,
}

impl Switch {
    fn of(r: &crate::remoteplay::RemotePlayReadiness) -> Result<Self, String> {
        if !r.registry_ok() {
            return Err(format!("The PS5's settings could not be read (error {}).", r.registry_err));
        }
        crate::sys::log(&format!("Remote Play on the PS5: firmware {:08x}, on {}, has users' permissions {}, user's {}, slot {} ({})", r.fw_magic, r.service_enabled, r.has_per_user, r.user_enabled, r.user_slot, r.account_via));
        Ok(match crate::rp_regist::RemotePlayOff::of(r) {
            None => Switch::On,
            Some(off) if off.service_off => Switch::Off,
            Some(_) => Switch::NotForUser,
        })
    }
}

/// Why the app looks at the switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// To show it.
    Show,
    /// The person chose it in the settings.
    Asked,
    /// Remote Play did not start.
    Failed,
}

#[derive(Debug, Clone)]
pub enum Event {
    Linked { host: String, name: String, about: String },
    /// The console shows a six-digit code.
    NeedCode { host: String, name: String },
    CodeWrong(String),
    /// It says it knows this device, but this device has never paired with it.
    Unknown { host: String, name: String },
    /// Nothing answers on the helper's port.
    NoHelper { host: String },
    /// The helper answers but takes no new device now.
    PairingClosed { host: String },
    OtherConsole { host: String },
    LinkFailed { host: String, text: String },
    Lost,
    Back,
    Launch(String),
    LaunchFailed(String),
    Found(Vec<Found>),
    Remote { path: String, list: Result<Vec<Entry>, String> },
    Local { path: String, list: Result<Vec<Entry>, String> },
    Volumes(Result<Vec<Volume>, String>),
    Hardware(Result<Hardware, String>),
    /// A file operation: which side, and how it ended.
    Op { remote: bool, result: Result<(), String> },
    OpProgress { files: u32, total: u32 },
    /// Whether the destination of a transfer about to start is there already.
    Exists { tag: u64, found: bool },
    TransferEnded { name: String, up: bool, dest: String, error: Option<String> },
    /// Paired for Remote Play.
    Paired(crate::play::Keys),
    /// Remote Play is switched off on the console: for everyone, or only for its user.
    PlayOff { host: String, everyone: bool },
    /// Whether Remote Play is on in the PS5's settings, and why the app wanted to know.
    PlaySwitch { host: String, why: Why, state: Result<Switch, String> },
    /// It was asked to switch it on; `start`: to play right after.
    PlayTurnedOn { host: String, start: bool, done: Result<(), String> },
    PairFailed(String),
    /// Which start it belongs to, and what happened.
    Play(u64, crate::play::PlayEvent),
    /// The same for a place as Player 2 to 4.
    Seat(u64, crate::guest::SeatEvent),
    Release(Result<crate::update::Release, String>),
    /// What the PS5's own Tailscale device says. `asked`: the person is looking at it.
    Tail { host: String, asked: bool, state: Result<Ps5Tail, String> },
    /// This Switch's own Tailscale was turned on or off.
    TailSet(Result<(), String>),
    /// Whether the saved PS5 at `host` answers, for the first screen.
    Presence { host: String, state: Presence },
    /// Saved PS5s whose Tailscale address is known from now, with it. `asked`: the person asked
    /// to look for them.
    TailFound { asked: bool, found: Vec<(String, std::net::Ipv4Addr)> },
    /// "Try it now" was set (`on`) or undone for the PS5 at `host`.
    TailTried { host: String, on: bool, done: Result<(), String> },
    /// Bytes of the new version downloaded, and `None` once it is being installed.
    UpdateProgress(Option<u64>),
    /// `false`: stopped.
    Updated(Result<bool, String>),
    Cheats(crate::cheats::Event),
    Saves(crate::saves::Event),
    Shots(crate::shots::Event),
}

/// Why a call to the console failed.
#[derive(Debug, Clone)]
pub struct Fail {
    pub status: u16,
    pub cause: String,
}

impl Fail {
    pub fn link(e: impl std::fmt::Display) -> Self {
        Fail { status: 0, cause: e.to_string() }
    }
    /// For the person holding the Switch.
    pub fn text(&self) -> String {
        explain(self.status, &self.cause)
    }
}

pub fn explain(status: u16, cause: &str) -> String {
    let tail = if cause.is_empty() { String::new() } else { format!(" ({cause})") };
    match status {
        0 => format!("The connection to the PS5 dropped{tail}."),
        gen::ERR_NOT_PAIRED => "This Switch is not paired with the PS5.".into(),
        gen::ERR_PATH => format!("The PS5 does not allow that here{tail}."),
        gen::ERR_NO_SPACE => format!("There is not enough free space on the PS5{tail}."),
        gen::ERR_EXISTS => "Something with that name is already there.".into(),
        gen::ERR_CROSS_DEVICE => "That would move it to another drive. Use a transfer instead.".into(),
        gen::ERR_BUSY => format!("The PS5 is busy{tail}. Try again in a moment."),
        gen::ERR_CANCELLED => "Cancelled.".into(),
        gen::ERR_IO => format!("The PS5 could not read or write the drive{tail}."),
        gen::ERR_VERIFY => format!("The file arrived damaged and was not kept{tail}."),
        gen::ERR_UNKNOWN_METHOD => "The helper on the PS5 is too old for this. Send the helper again.".into(),
        _ => format!("The PS5 reported a problem{tail} [{status}]."),
    }
}

pub struct Inner {
    pub cfg: Config,
    pub me: Arc<Identity>,
    pub peers: Arc<Mutex<PeerStore>>,
    pub tx: Sender<Event>,
    pub queue: Queue,
    target: Mutex<Option<Console>>,
    session: tokio::sync::Mutex<Option<Arc<Session>>>,
    /// A session waiting for its code, or for a yes.
    pending: tokio::sync::Mutex<Option<(String, Session)>>,
    pub launching: AtomicBool,
    pub op_cancel: AtomicBool,
    pub alive: Alive,
    /// Work for the network side, handed over without waiting: see [`Inner::later`].
    relay: Sender<Option<Job>>,
    /// The search that is running stops when this is set.
    finding: Mutex<Arc<AtomicBool>>,
    threads: Arc<std::sync::atomic::AtomicUsize>,
    /// Places as Player 2 to 4 that are being served (`guest`): closing lets them say goodbye.
    pub(crate) seats: std::sync::atomic::AtomicUsize,
}

type Job = Box<dyn FnOnce(&Arc<Inner>, &tokio::runtime::Handle) + Send>;

/// Who answered last, and when: the screen's loop and the network's. A watcher that uses no
/// network writes into the log when one of them stops, which is all there is to go by on a Switch
/// that froze.
#[derive(Default)]
pub struct Alive {
    began: std::sync::OnceLock<std::time::Instant>,
    /// Milliseconds since the start; 0: not to be watched now (the keyboard, the game).
    pub screen: AtomicU64,
    pub network: AtomicU64,
    /// The longest silence of each so far.
    pub worst_screen: AtomicU64,
    pub worst_network: AtomicU64,
    /// What was started last.
    pub doing: Mutex<String>,
    over: AtomicBool,
}

#[cfg(any(ps5nx_loop, target_os = "horizon"))]
extern "C" {
    fn ps5nx_wakers_mended() -> u64;
    fn ps5nx_polls_refused() -> u64;
}

/// How often the network side's wake-up socket was replaced (tools/mio_waker.rs): the Switch's
/// sleep ends every socket, and that one with them.
pub fn mended() -> u64 {
    #[cfg(any(ps5nx_loop, target_os = "horizon"))]
    return unsafe { ps5nx_wakers_mended() };
    #[cfg(not(any(ps5nx_loop, target_os = "horizon")))]
    0
}

/// How many of the network side's polls the system refused (it may, just after a sleep).
pub fn refused() -> u64 {
    #[cfg(any(ps5nx_loop, target_os = "horizon"))]
    return unsafe { ps5nx_polls_refused() };
    #[cfg(not(any(ps5nx_loop, target_os = "horizon")))]
    0
}

impl Alive {
    pub fn now(&self) -> u64 {
        self.began.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
    }
    pub fn did(&self, what: &str) {
        *self.doing.lock().unwrap() = what.to_string();
    }
    fn watch(i: Arc<Inner>) {
        const SILENT: u64 = 1500;
        let mut told = [false; 2];
        let mut last = i.alive.now();
        let (mut new_wakers, mut polls) = (0, 0);
        while !i.alive.over.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(250));
            let now = i.alive.now();
            let n = refused();
            if n != polls {
                polls = n;
                crate::sys::log(&format!("the system refused the network side's polls ({n} so far)"));
            }
            let n = mended();
            if n != new_wakers {
                new_wakers = n;
                crate::sys::log(&format!("the network side's wake-up socket was dead and is replaced ({n} so far)"));
            }
            // This thread too stood still: the Switch slept, or the HOME Menu held the app. Nobody
            // failed to answer, and the connections from before a sleep are gone.
            let held = now.saturating_sub(std::mem::replace(&mut last, now));
            if held > 3000 {
                crate::sys::log(&format!("the app stood still for {held} ms (the Switch slept, or the HOME Menu held it); {}", crate::sys::link()));
                for at in [&i.alive.screen, &i.alive.network] {
                    if at.load(Ordering::Relaxed) != 0 {
                        at.store(now, Ordering::Relaxed);
                    }
                }
                continue;
            }
            for (n, (at, worst, who)) in [(&i.alive.screen, &i.alive.worst_screen, "screen"), (&i.alive.network, &i.alive.worst_network, "network side")].into_iter().enumerate() {
                let at = at.load(Ordering::Relaxed);
                let gap = if at == 0 { 0 } else { now.saturating_sub(at) };
                worst.fetch_max(gap, Ordering::Relaxed);
                if gap >= SILENT && !told[n] {
                    told[n] = true;
                    crate::sys::log(&format!("stall: the {who} has not answered for {gap} ms; last started: {}", i.alive.doing.lock().unwrap()));
                } else if gap < SILENT && told[n] {
                    told[n] = false;
                    crate::sys::log(&format!("stall: the {who} answers again; the longest silence was {} ms", worst.load(Ordering::Relaxed)));
                }
            }
        }
    }
}

pub struct Client {
    pub(crate) rt: tokio::runtime::Runtime,
    pub inner: Arc<Inner>,
}

enum Opened {
    Ready,
    Asked(Event),
}

pub(crate) fn mgmt(body: &[u8]) -> Vec<u8> {
    gen::MgmtText { body: body.to_vec(), more: None }.to_bytes().unwrap_or_default()
}

/// The lines of a "key=value" answer.
pub fn kv<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    body.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v.trim())
}

impl Inner {
    pub fn send(&self, e: Event) {
        let _ = self.tx.send(e);
    }

    /// Runs `f` on the relay's thread, soon. The screen's thread starts all network work this
    /// way: starting it there would be a call into the system's network service (the one that
    /// wakes the network side), and when that service is not answering, the buttons would not
    /// answer either.
    pub fn later(&self, f: impl FnOnce(&Arc<Inner>, &tokio::runtime::Handle) + Send + 'static) {
        let _ = self.relay.send(Some(Box::new(f)));
    }

    fn relay(i: Arc<Inner>, rt: tokio::runtime::Handle, jobs: Receiver<Option<Job>>) {
        while let Ok(Some(job)) = jobs.recv() {
            let t = std::time::Instant::now();
            job(&i, &rt);
            if t.elapsed() > Duration::from_millis(300) {
                crate::sys::log(&format!("stall: handing work to the network side took {} ms; last started: {}", t.elapsed().as_millis(), i.alive.doing.lock().unwrap()));
            }
        }
    }

    /// Where the helper of the PS5 at `host` is dialled: its own address, or away from home a
    /// port on this Switch that Tailscale carries there (`away`).
    pub fn addr(&self, host: &str) -> String {
        match crate::route::dial(host, self.cfg.helper_port, false) {
            Some(a) => a.to_string(),
            None => format!("{host}:{}", self.cfg.helper_port),
        }
    }

    pub fn target(&self) -> Option<Console> {
        self.target.lock().unwrap().clone()
    }

    pub(crate) async fn dial(&self, c: &Console) -> Result<Session, Ava1Error> {
        let key = ava1::hex::decode(&c.key).and_then(|k| k.try_into().ok());
        // Home first. Away from home nothing answers there, and waiting out a whole connection
        // attempt for that would take long: a short knock tells. A refusal is an answer (the PS5
        // is there, its helper is not running), so only silence sends it through Tailscale.
        if crate::away::has_way(&c.host) && !crate::away::is_away(&c.host) {
            let home = format!("{}:{}", c.host, self.cfg.helper_port);
            let knock = tokio::time::timeout(Duration::from_millis(1500), tokio::net::TcpStream::connect(&home)).await;
            let silent = match knock {
                Ok(Ok(_)) => false,
                Ok(Err(e)) => e.kind() != std::io::ErrorKind::ConnectionRefused,
                Err(_) => true,
            };
            if silent {
                let host = c.host.clone();
                let _ = tokio::task::spawn_blocking(move || crate::route::home_failed(&host, "helper")).await;
            }
        }
        connect_expecting(&self.addr(&c.host), key, self.me.clone(), self.peers.clone(), &self.cfg.name, Timing::default()).await
    }

    /// The shared session, made again when it dropped. Never asks for a code.
    pub async fn session(&self) -> Result<Arc<Session>, Fail> {
        let mut s = self.session.lock().await;
        if let Some(s) = s.as_ref().filter(|s| !s.is_closed()) {
            return Ok(s.clone());
        }
        let c = self.target().ok_or_else(|| Fail::link("not connected"))?;
        let new = self.dial(&c).await.map_err(Fail::link)?;
        if new.pairing_pending() {
            return Err(Fail { status: gen::ERR_NOT_PAIRED, cause: String::new() });
        }
        let new = Arc::new(new);
        *s = Some(new.clone());
        Ok(new)
    }

    /// Drops `old`, so the next call dials again; a newer session stays.
    pub async fn forget(&self, old: &Arc<Session>) {
        let mut s = self.session.lock().await;
        if s.as_ref().is_some_and(|s| Arc::ptr_eq(s, old)) {
            *s = None;
        }
    }

    async fn adopt(&self, host: &str, s: Session) {
        let info = tokio::time::timeout(Duration::from_secs(5), s.node_info()).await.ok().and_then(Result::ok);
        let c = Console { host: host.into(), name: s.peer_name().into(), key: ava1::hex::encode(&s.peer_key()), ..Default::default() };
        let mut about = info.map_or(String::new(), |i| match i.firmware {
            Some(f) if !f.is_empty() => format!("Helper {}, firmware {f}", i.version),
            _ => format!("Helper {}", i.version),
        });
        if let Some(way) = crate::away::words(host) {
            crate::sys::log(&format!("connected to {host} {way}"));
            about = if about.is_empty() { format!("Reached {way}") } else { format!("{about}, reached {way}") };
        }
        *self.target.lock().unwrap() = Some(c.clone());
        *self.session.lock().await = Some(Arc::new(s));
        self.save_console(c.clone());
        self.send(Event::Linked { host: c.host.clone(), name: c.name, about });
        self.queue.ring();
        // At home, what the PS5 says about its own Tailscale is kept for when the Switch is away.
        if !crate::away::is_away(&c.host) && crate::away::summary().phase != crate::away::Phase::Off {
            let state = self.tail(&c.host, TailOp::Status).await.map_err(|f| f.text());
            self.send(Event::Tail { host: c.host, asked: false, state });
        }
    }

    /// Keeps the Tailscale address of the saved PS5 at `host`, or forgets it.
    fn tail_keep(&self, host: &str, ip: Option<std::net::Ipv4Addr>) {
        crate::away::learn(host, ip);
        let text = ip.map_or(String::new(), |i| i.to_string());
        let mut v = self.consoles();
        if v.iter().any(|c| c.host == host && c.tail != text) {
            v.iter_mut().filter(|c| c.host == host).for_each(|c| c.tail = text.clone());
            self.write_consoles(&v);
            crate::sys::log(&if text.is_empty() { format!("{host} is not on Tailscale any more") } else { format!("{host} is on Tailscale at {text}: kept for when this Switch is away") });
        }
    }

    /// Away from home the Switch cannot ask a PS5 for its Tailscale address. It looks for its
    /// saved PS5s among the devices of the network instead: a device is one of them when its
    /// helper answers with the key that PS5 was paired with. Nothing else can pass for it.
    async fn tail_search(&self) -> Vec<(String, std::net::Ipv4Addr)> {
        let maybe = crate::away::summary().maybe;
        let saved = self.consoles();
        let mut found: Vec<(String, std::net::Ipv4Addr)> = Vec::new();
        for c in saved.iter().filter(|c| c.tail.is_empty()) {
            let Some(key) = ava1::hex::decode(&c.key).and_then(|k| k.try_into().ok()) else { continue };
            for (name, ip) in &maybe {
                if found.iter().any(|f| f.1 == *ip) || saved.iter().any(|x| x.tail == ip.to_string()) {
                    continue;
                }
                let Some(at) = crate::away::through(*ip, self.cfg.helper_port, false) else { continue };
                let t = Timing { handshake: Duration::from_secs(8), ..Default::default() };
                let asked = tokio::time::timeout(Duration::from_secs(12), connect_expecting(&at.to_string(), Some(key), self.me.clone(), self.peers.clone(), &self.cfg.name, t)).await;
                match asked {
                    Ok(Ok(s)) if !s.pairing_pending() => {
                        crate::sys::log(&format!("tailscale: {name} at {ip} is the saved PS5 {}", c.host));
                        found.push((c.host.clone(), *ip));
                        break;
                    }
                    Ok(Ok(_)) => crate::sys::log(&format!("tailscale: {name} at {ip} does not know this Switch: not taken for {}", c.host)),
                    Ok(Err(e)) => crate::sys::log(&format!("tailscale: {name} at {ip} is not {}: {e}", c.host)),
                    Err(_) => crate::sys::log(&format!("tailscale: {name} at {ip} did not answer when asked whether it is {}", c.host)),
                }
            }
        }
        for (host, ip) in &found {
            self.tail_keep(host, Some(*ip));
        }
        found
    }

    async fn tail_call(&self, body: serde_json::Value) -> Result<Ps5Tail, Fail> {
        let t = self.text(gen::METHOD_TAILNET, &mgmt(body.to_string().as_bytes())).await?;
        Ps5Tail::parse(&t).ok_or_else(|| Fail::link("the PS5's answer about Tailscale could not be read"))
    }

    /// Asks the PS5's Tailscale device, keeps its address for when the Switch is away, and puts
    /// this Switch on its list of devices that may reach it. Only at home: through Tailscale the
    /// app changes nothing about the way it came.
    pub async fn tail(&self, host: &str, op: TailOp) -> Result<Ps5Tail, Fail> {
        use serde_json::json;
        let away = crate::away::is_away(host);
        let mut t = match op {
            TailOp::Status => self.tail_call(json!({"op": "status"})).await?,
            _ if away => return Err(Fail::link("that needs your home network: this PS5 is reached through Tailscale right now")),
            TailOp::Disable => self.tail_call(json!({"op": "disable"})).await?,
            TailOp::Enable => {
                // The PS5 has nothing to look names up with: it is told where the server is.
                let control = std::env::var("PS5NX_TAILNET_CONTROL").ok();
                let url = control.as_deref().unwrap_or(crate::away::CONTROL);
                let name = url.split("://").last().unwrap_or(url).split('/').next().unwrap_or("").to_string();
                let name = if name.contains(':') { name } else { format!("{name}:443") };
                let found = tokio::time::timeout(Duration::from_secs(8), tokio::net::lookup_host(name.clone())).await;
                let at = found.ok().and_then(Result::ok).and_then(|mut a| a.find(|a| a.is_ipv4())).map(|a| a.ip().to_string());
                let Some(at) = at else { return Err(Fail::link(format!("this Switch could not look up Tailscale's server ({name}); is it on the internet?"))) };
                let mut b = json!({"op": "enable", "control_addr": at});
                if let Some(u) = control {
                    b["control_url"] = json!(u);
                }
                self.tail_call(b).await?
            }
        };
        if away {
            return Ok(t);
        }
        // An address that is not there yet (it is still connecting) does not undo the one kept.
        let ip = t.ip.filter(|_| t.enabled);
        if ip.is_some() || !t.enabled {
            self.tail_keep(host, ip);
        }
        if let Some(me) = crate::away::own_ip().filter(|me| t.enabled && !t.allow_all && !t.allowed.contains(me)) {
            match self.tail_call(json!({"op": "allow_add", "ip": me.to_string()})).await {
                Ok(now) => {
                    crate::sys::log(&format!("{host}: this Switch ({me}) is now on the list of devices that may reach it through Tailscale"));
                    t = now;
                }
                Err(f) => crate::sys::log(&format!("{host}: this Switch could not be put on its Tailscale list: {}", f.text())),
            }
        }
        Ok(t)
    }

    async fn open(&self, c: &Console) -> Opened {
        let host = c.host.clone();
        *self.pending.lock().await = None;
        match self.dial(c).await {
            Ok(s) if !s.pairing_pending() => {
                self.adopt(&host, s).await;
                Opened::Ready
            }
            Ok(s) => {
                let name = s.peer_name().to_string();
                let ask = if s.needs_user_pairing() {
                    Event::NeedCode { host: host.clone(), name }
                } else {
                    Event::Unknown { host: host.clone(), name }
                };
                *self.pending.lock().await = Some((host, s));
                Opened::Asked(ask)
            }
            Err(Ava1Error::Refused { code, .. }) if code == gen::ERR_PAIRING_CLOSED => Opened::Asked(Event::PairingClosed { host }),
            Err(Ava1Error::WrongPeer) => Opened::Asked(Event::OtherConsole { host }),
            // Refused at once, or no answer: no helper there (or no console).
            Err(Ava1Error::Io(_)) | Err(Ava1Error::Timeout) => Opened::Asked(Event::NoHelper { host }),
            Err(e) => Opened::Asked(Event::LinkFailed { host, text: e.to_string() }),
        }
    }

    /// Connects; `None` when that worked, else what to say or ask.
    pub async fn try_open(&self, c: &Console) -> Option<Event> {
        match self.open(c).await {
            Opened::Ready => None,
            Opened::Asked(e) => Some(e),
        }
    }

    pub async fn rpc(&self, method: u16, body: &[u8]) -> Result<Vec<u8>, Fail> {
        let s = self.session().await?;
        match s.rpc(method, body).await {
            Ok(r) if r.status == gen::STATUS_OK => Ok(r.body),
            Ok(r) => Err(Fail { status: r.status, cause: String::from_utf8_lossy(&r.body).into_owned() }),
            Err(e) => {
                self.forget(&s).await;
                Err(Fail::link(e))
            }
        }
    }

    async fn text(&self, method: u16, body: &[u8]) -> Result<String, Fail> {
        let r = self.rpc(method, body).await?;
        let t = gen::MgmtText::decode(&r).map_err(Fail::link)?;
        Ok(String::from_utf8_lossy(&t.body).into_owned())
    }

    /// A question in JSON to one of the helper's text methods, and its answer. A refusal that
    /// carries an answer of its own (`{"ok":false,..}`) comes as the `Fail`'s cause.
    pub async fn ask(&self, method: u16, q: &serde_json::Value) -> Result<String, Fail> {
        let body = if q.is_null() { Vec::new() } else { q.to_string().into_bytes() };
        self.text(method, &mgmt(&body)).await
    }

    /// A list the PS5 gives in pages (`app.list`, `saves.list`, `shots.list`, `videos.list`):
    /// every entry of the answer's one array, as ps5upload's own client joins them.
    pub async fn paged(&self, method: u16, q: &serde_json::Value) -> Result<Vec<serde_json::Value>, Fail> {
        let odd = || Fail::link("the PS5's list was not understood");
        let mut all = Vec::new();
        for _ in 0..4096 {
            let mut q = if q.is_object() { q.clone() } else { serde_json::json!({}) };
            q["offset"] = all.len().into();
            let r = self.rpc(method, &mgmt(q.to_string().as_bytes())).await?;
            let t = gen::MgmtText::decode(&r).map_err(Fail::link)?;
            let page: serde_json::Value = serde_json::from_slice(&t.body).map_err(|_| odd())?;
            let Some(serde_json::Value::Object(mut o)) = Some(page) else { return Err(odd()) };
            let key = o.iter().find(|(_, v)| v.is_array()).map(|(k, _)| k.clone()).ok_or_else(odd)?;
            let Some(serde_json::Value::Array(mut a)) = o.remove(&key) else { return Err(odd()) };
            let n = a.len();
            all.append(&mut a);
            if t.more.unwrap_or(0) == 0 {
                return Ok(all);
            }
            if n == 0 {
                break;
            }
        }
        Err(odd())
    }

    /// Up to `len` bytes of a file on the PS5 from `at`, and whether that was its end.
    pub async fn read(&self, path: &str, at: u64, len: u32) -> Result<(Vec<u8>, bool), Fail> {
        let mut out: Vec<u8> = Vec::new();
        loop {
            let left = len as usize - out.len();
            let q = gen::FsRead { path: path.into(), offset: at + out.len() as u64, len: (left as u32).min(gen::FS_READ_MAX), flags: 0 };
            let r = gen::FsReadResult::decode(&self.rpc(gen::METHOD_FS_READ, &q.to_bytes().map_err(Fail::link)?).await?).map_err(Fail::link)?;
            let got = r.data.len().min(left);
            out.extend_from_slice(&r.data[..got]);
            if r.eof != 0 || got == 0 || out.len() >= len as usize {
                return Ok((out, r.eof != 0 || got == 0));
            }
        }
    }

    /// A whole file of at most `most` bytes.
    pub async fn read_all(&self, path: &str, most: u64) -> Result<Vec<u8>, Fail> {
        let mut out = Vec::new();
        loop {
            let (mut piece, end) = self.read(path, out.len() as u64, 1 << 20).await?;
            out.append(&mut piece);
            if end {
                return Ok(out);
            }
            if out.len() as u64 > most {
                return Err(Fail { status: gen::ERR_INTERNAL, cause: format!("{path} is larger than expected") });
            }
        }
    }

    /// Writes a small file on the PS5 whole: it is there complete or not at all (the helper
    /// writes beside it and renames).
    pub async fn write(&self, path: &str, data: &[u8]) -> Result<(), Fail> {
        let chunk = gen::FSW_CHUNK_MAX as usize;
        let total = data.len().div_ceil(chunk).max(1);
        for i in 0..total {
            let lo = i * chunk;
            let mut flags = gen::FSW_OVERWRITE;
            if total > 1 {
                flags |= gen::FSW_AT_OFFSET | if i + 1 == total { gen::FSW_COMMIT } else { 0 };
            }
            let q = gen::FsWrite { path: path.into(), offset: lo as u64, flags, data: data[lo..(lo + chunk).min(data.len())].to_vec(), mode: None };
            self.rpc(gen::METHOD_FS_WRITE, &q.to_bytes().map_err(Fail::link)?).await?;
        }
        Ok(())
    }

    /// Makes a folder; one that is there already is fine.
    pub async fn mkdir(&self, path: &str) -> Result<(), Fail> {
        let q = gen::FsMkdir { path: path.into(), mode: 0o777, parents: 1 }.to_bytes().map_err(Fail::link)?;
        self.rpc(gen::METHOD_FS_MKDIR, &q).await.map(drop)
    }

    pub async fn list(&self, path: &str) -> Result<Vec<Entry>, Fail> {
        let mut v = Vec::new();
        let mut offset = 0u32;
        loop {
            let q = gen::FsList { path: path.into(), offset, limit: 256 }.to_bytes().map_err(Fail::link)?;
            let r = gen::FsListResult::decode(&self.rpc(gen::METHOD_FS_LIST, &q).await?).map_err(Fail::link)?;
            offset += r.entries.len() as u32;
            let last = r.more == 0 || r.entries.is_empty();
            for e in r.entries {
                let mut dir = e.kind == gen::ENTRY_DIR;
                if e.kind == gen::ENTRY_LINK || e.kind == gen::ENTRY_UNKNOWN {
                    let full = join(path, &e.name);
                    dir = self.stat(&full).await.is_ok_and(|s| s.is_some_and(|s| s.kind == gen::ENTRY_DIR));
                }
                v.push(Entry { name: e.name, dir, size: e.size, mtime: e.mtime.unwrap_or(0) });
            }
            if last {
                break;
            }
        }
        sort(&mut v);
        Ok(v)
    }

    /// `None` when nothing is there.
    pub async fn stat(&self, path: &str) -> Result<Option<gen::FsStat>, Fail> {
        let q = gen::FsPath { path: path.into() }.to_bytes().map_err(Fail::link)?;
        match self.rpc(gen::METHOD_FS_STAT, &q).await {
            Ok(b) => Ok(Some(gen::FsStat::decode(&b).map_err(Fail::link)?)),
            Err(f) if f.status == 0 || f.status == gen::ERR_PATH => Err(f),
            Err(_) => Ok(None),
        }
    }

    pub async fn free_space(&self, path: &str) -> Result<gen::FsFreeSpace, Fail> {
        let q = gen::FsPath { path: path.into() }.to_bytes().map_err(Fail::link)?;
        gen::FsFreeSpace::decode(&self.rpc(gen::METHOD_FS_FREESPACE, &q).await?).map_err(Fail::link)
    }

    async fn volumes(&self) -> Result<Vec<Volume>, Fail> {
        #[derive(Deserialize)]
        struct All {
            volumes: Vec<Volume>,
        }
        let t = self.text(gen::METHOD_FS_VOLUMES, b"").await?;
        let mut v = serde_json::from_str::<All>(&t).map_err(Fail::link)?.volumes;
        v.retain(|v| !v.is_placeholder && !v.path.is_empty());
        Ok(v)
    }

    async fn hardware(&self) -> Result<Hardware, Fail> {
        let t = self.text(gen::METHOD_HW_TEMPS, &mgmt(b"ufsi")).await?;
        let model = self.text(gen::METHOD_HW_INFO, b"").await.ok();
        let n = |k: &str, lo: i32, hi: i32| kv(&t, k).and_then(|v| v.parse().ok()).filter(|v| (lo..=hi).contains(v));
        Ok(Hardware {
            model: model
                .map(|m| format!("{} {}", kv(&m, "model").unwrap_or("PlayStation 5"), kv(&m, "hw_model").unwrap_or("")))
                .unwrap_or_default()
                .trim()
                .to_string(),
            cpu_temp: n("cpu_temp", 1, 125),
            soc_temp: n("soc_temp", 1, 125),
            fan: n("fan_duty_pct", 0, 100),
            cpu_use: n("cpu_usage_pct", 0, 100),
        })
    }

    /// Deletes a file or a folder on the PS5, which does it as a job of its own.
    pub(crate) async fn delete(&self, path: &str) -> Result<(), Fail> {
        self.op_cancel.store(false, Ordering::Relaxed);
        let job_id: [u8; 16] = ava1::keys::random_bytes().map_err(Fail::link)?;
        let args = serde_json::json!({ "path": path }).to_string().into_bytes();
        let run = gen::JobRun { job_id, op: gen::JOB_OP_DELETE, args }.to_bytes().map_err(Fail::link)?;
        let by_id = gen::JobRef { job_id }.to_bytes().map_err(Fail::link)?;
        // The same id again never starts it twice, so a dropped link is simply asked again.
        let (mut started, mut drops, mut wait) = (false, 0, 30);
        loop {
            if self.op_cancel.swap(false, Ordering::Relaxed) {
                let _ = self.rpc(gen::METHOD_JOB_CANCEL, &by_id).await;
            }
            let (m, b) = if started { (gen::METHOD_JOB_STATUS, &by_id) } else { (gen::METHOD_JOB_RUN, &run) };
            match self.rpc(m, b).await {
                Ok(r) => {
                    started = true;
                    drops = 0;
                    let st = gen::Status::decode(&r).map_err(Fail::link)?;
                    self.send(Event::OpProgress { files: st.files_done, total: st.files_total });
                    match st.state {
                        Some(0) | None => {}
                        Some(1) => return Ok(()),
                        Some(_) => {
                            return Err(Fail { status: st.code.unwrap_or(gen::ERR_INTERNAL), cause: st.current.unwrap_or_default() })
                        }
                    }
                }
                Err(f) if f.status == 0 && drops < 20 => drops += 1,
                Err(f) => return Err(f),
            }
            tokio::time::sleep(Duration::from_millis(wait)).await;
            wait = (wait * 2).min(500);
        }
    }

    fn consoles_file(&self) -> PathBuf {
        self.cfg.dir.join("consoles.json")
    }

    pub fn consoles(&self) -> Vec<Console> {
        read_json(&self.consoles_file()).unwrap_or_default()
    }

    /// Puts `c` first in the list.
    pub fn save_console(&self, mut c: Console) {
        let mut v = self.consoles();
        // The person's name for it stays, unless another PS5 has taken the address.
        if let Some(old) = v.iter().find(|x| x.host == c.host && c.label.is_empty() && (x.key == c.key || x.key.is_empty() || c.key.is_empty())) {
            c.label = old.label.clone();
        }
        // Its Tailscale address stays with the PS5 it belongs to.
        if let Some(old) = v.iter().find(|x| x.host == c.host && c.tail.is_empty() && x.key == c.key && !c.key.is_empty()) {
            c.tail = old.tail.clone();
        }
        v.retain(|x| x.host != c.host);
        v.insert(0, c);
        self.write_consoles(&v);
    }

    fn write_consoles(&self, v: &[Console]) {
        if let Err(e) = write_json(&self.consoles_file(), &v) {
            crate::sys::log(&format!("saving the consoles: {e}"));
        }
    }
}

/// Replacing a file on the Switch is a delete and a rename: after a crash between the two, the
/// new copy is the one that is left.
pub fn read_json<T: serde::de::DeserializeOwned>(p: &std::path::Path) -> Option<T> {
    [p.to_path_buf(), p.with_extension("new")].iter().find_map(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok())
}

/// Writes `v` beside `p` first, so a crash never leaves half a file.
pub fn write_json(p: &std::path::Path, v: &impl Serialize) -> std::io::Result<()> {
    // One at a time: the Switch does not let two threads write the same file.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = p.with_extension("new");
    std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(&tmp, p)
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

impl Client {
    pub fn new(cfg: Config) -> std::io::Result<(Self, Receiver<Event>)> {
        std::fs::create_dir_all(&cfg.dir)?;
        let _ = ava1::recv::NEW_FILE_HOOK.set(crate::sys::new_file);
        let me = Arc::new(Identity::load_or_create(&cfg.dir.join("identity"))?);
        let peers = PeerStore::load_or_unreadable(&cfg.dir.join("peers"))
            .with_launch_tokens(ava1::launch::LaunchTokens::at(&cfg.dir.join("launch_tokens")));
        let (tx, rx) = channel();
        let (relay, jobs) = channel();
        // How many of the network side's threads are running: closing has to know whether all ended.
        let threads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (up, down) = (threads.clone(), threads.clone());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .max_blocking_threads(32)
            .thread_stack_size(1 << 20)
            .on_thread_start(move || {
                up.fetch_add(1, Ordering::SeqCst);
            })
            .on_thread_stop(move || {
                down.fetch_sub(1, Ordering::SeqCst);
            })
            .enable_all()
            .build()?;
        let inner = Arc::new(Inner {
            queue: Queue::load(cfg.dir.join("transfers.json")),
            cfg,
            me,
            peers: Arc::new(Mutex::new(peers)),
            tx,
            target: Mutex::default(),
            session: Default::default(),
            pending: Default::default(),
            launching: AtomicBool::new(false),
            op_cancel: AtomicBool::new(false),
            alive: Alive::default(),
            relay,
            finding: Default::default(),
            threads,
            seats: Default::default(),
        });
        crate::away::init(&inner.cfg.dir, &inner.cfg.name, inner.consoles().into_iter().filter_map(|c| Some((c.host, c.tail.parse().ok()?))));
        let ring = inner.clone();
        inner.queue.ring_through(move || ring.later(|i, _| i.queue.ring()));
        let (related, handle) = (inner.clone(), rt.handle().clone());
        std::thread::Builder::new().name("relay".into()).stack_size(256 << 10).spawn(move || Inner::relay(related, handle, jobs))?;
        rt.spawn(crate::transfer::run(inner.clone()));
        rt.spawn(watch(inner.clone()));
        let beat = inner.clone();
        rt.spawn(async move {
            loop {
                beat.alive.network.store(beat.alive.now(), Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        let watched = inner.clone();
        let _ = std::thread::Builder::new().name("alive".into()).stack_size(64 << 10).spawn(move || Alive::watch(watched));
        Ok((Client { rt, inner }, rx))
    }

    pub(crate) fn go<F: std::future::Future<Output = ()> + Send + 'static>(&self, f: impl FnOnce(Arc<Inner>) -> F + Send + 'static) {
        self.inner.later(move |i, rt| drop(rt.spawn(f(i.clone()))));
    }

    pub fn connect(&self, c: Console) {
        crate::away::home(&c.host);
        self.go(|i| async move {
            if let Some(e) = i.try_open(&c).await {
                i.send(e);
            }
        });
    }

    /// A place as Player 2, 3 or 4 on the PS5 at `c`, through its helper: kept until the seat is
    /// dropped. What happens to it comes as `Event::Seat(no, ..)`.
    pub fn seat(&self, c: Console, rumble: bool, machine: Arc<dyn crate::play::Machine>, no: u64) -> crate::guest::Seat {
        let tx = self.inner.tx.clone();
        let (seat, shared) = crate::guest::Seat::new(rumble, machine, move |e| drop(tx.send(Event::Seat(no, e))));
        self.go(move |i| crate::guest::run(i, shared, c));
        seat
    }

    /// The six digits the console shows.
    pub fn pair(&self, code: u32) {
        self.go(move |i| async move {
            let Some((host, mut s)) = i.pending.lock().await.take() else {
                return i.send(Event::CodeWrong("The code ran out. Connect again for a new one.".into()));
            };
            match s.confirm_pairing(code).await {
                Ok(()) => i.adopt(&host, s).await,
                Err(e) => i.send(Event::CodeWrong(match e {
                    Ava1Error::Refused { code, .. } if code == gen::ERR_PAIRING_CODE => "That code is not right. The PS5 will show a new one.".into(),
                    e => format!("Pairing failed: {e}"),
                })),
            }
        });
    }

    /// The person says the console that already knows this device is theirs.
    pub fn trust(&self) {
        self.go(|i| async move {
            if let Some((host, mut s)) = i.pending.lock().await.take() {
                match s.confirm_trusted() {
                    Ok(()) => i.adopt(&host, s).await,
                    Err(e) => i.send(Event::LinkFailed { host, text: e.to_string() }),
                }
            }
        });
    }

    pub fn drop_pending(&self) {
        self.go(|i| async move { *i.pending.lock().await = None });
    }

    pub fn disconnect(&self) {
        *self.inner.target.lock().unwrap() = None;
        self.go(|i| async move { *i.session.lock().await = None });
    }

    pub fn forget_console(&self, host: &str) {
        let mut v = self.inner.consoles();
        for c in v.iter().filter(|c| c.host == host) {
            if let Some(k) = ava1::hex::decode(&c.key).and_then(|k| <[u8; 32]>::try_from(k).ok()) {
                let _ = self.inner.peers.lock().unwrap().remove(&k);
            }
        }
        v.retain(|c| c.host != host);
        self.inner.write_consoles(&v);
    }

    /// Sends the helper to the console, then connects to it.
    pub fn launch(&self, c: Console) {
        // Only at home: Tailscale carries no payload to the PS5's loader.
        let _ = crate::away::force(&c.host, false);
        crate::away::home(&c.host);
        if self.inner.launching.swap(true, Ordering::SeqCst) {
            return;
        }
        self.go(|i| async move {
            let r = crate::launch::launch(&i, &c).await;
            i.launching.store(false, Ordering::SeqCst);
            match r {
                Ok(None) => {}
                Ok(Some(e)) => i.send(e),
                Err(e) => i.send(Event::LaunchFailed(e)),
            }
        });
    }

    /// Looks for PS5s on a thread of its own; the last search, if one is still running, stops.
    pub fn find(&self) {
        let stop = Arc::new(AtomicBool::new(false));
        std::mem::replace(&mut *self.inner.finding.lock().unwrap(), stop.clone()).store(true, Ordering::Relaxed);
        let i = self.inner.clone();
        let made = std::thread::Builder::new().name("search".into()).stack_size(256 << 10).spawn(move || {
            let found = crate::discover::find(i.cfg.helper_port, &stop);
            if !stop.load(Ordering::Relaxed) {
                i.send(Event::Found(found));
            }
        });
        if let Err(e) = made {
            crate::sys::log(&format!("search: no thread for it ({e})"));
            self.inner.send(Event::Found(Vec::new()));
        }
    }

    pub fn stop_finding(&self) {
        self.inner.finding.lock().unwrap().store(true, Ordering::Relaxed);
    }

    /// Asks GitHub for the newest release. A stopped question is not answered.
    pub fn newest(&self, stop: Arc<AtomicBool>) {
        let i = self.inner.clone();
        self.rt.spawn_blocking(move || {
            let r = crate::update::latest(&i.cfg.releases, crate::sys::is_nsp());
            if !stop.load(Ordering::Relaxed) {
                i.send(Event::Release(r));
            }
        });
    }

    pub fn update(&self, r: crate::update::Release, stop: Arc<AtomicBool>) {
        let i = self.inner.clone();
        self.rt.spawn_blocking(move || {
            let nsp = crate::sys::is_nsp();
            let to = i.cfg.dir.join("new-version");
            let told = std::cell::Cell::new(0);
            let step = |n: u64| {
                if n >= told.get() + 300_000 || n == r.file.size {
                    told.set(n);
                    i.send(Event::UpdateProgress(Some(n)));
                }
            };
            let done = crate::update::fetch(&r.file, &to, &step, &stop).and_then(|whole| {
                // From here on there is no stopping it.
                if !whole || stop.swap(true, Ordering::Relaxed) {
                    let _ = std::fs::remove_file(&to);
                    return Ok(false);
                }
                i.send(Event::UpdateProgress(None));
                crate::update::install(&to, nsp).map(|()| true)
            });
            i.send(Event::Updated(done));
        });
    }

    /// This Switch's own Tailscale: on, off, or off with its sign-in forgotten. Not on the
    /// screen's thread: it opens sockets and writes files.
    pub fn tail_set(&self, on: bool, forget: bool) {
        self.inner.later(move |i, _| {
            let r = match (on, forget) {
                (true, _) => crate::away::turn_on(),
                (false, true) => Ok(crate::away::sign_out()),
                (false, false) => Ok(crate::away::turn_off()),
            };
            i.send(Event::TailSet(r));
        });
    }

    /// Asks each of these PS5s whether it is on, with the question any PS5 answers (the one a
    /// search uses): no helper needed, and nothing is changed or woken.
    pub fn presence(&self, hosts: Vec<String>) {
        self.inner.later(move |i, rt| {
            for host in hosts {
                let i = i.clone();
                rt.spawn_blocking(move || {
                    let state = match crate::ddp::state_now(&host, Duration::from_millis(1200)) {
                        Some(crate::ddp::CODE_STANDBY) => Presence::Rest,
                        Some(_) => Presence::On,
                        None => Presence::Silent,
                    };
                    i.send(Event::Presence { host, state });
                });
            }
        });
    }

    /// Looks for the saved PS5s on the Tailscale network. `asked`: the person asked for it.
    pub fn tail_search(&self, asked: bool) {
        self.go(move |i| async move {
            let found = i.tail_search().await;
            i.send(Event::TailFound { asked, found });
        });
    }

    /// The person typed the Tailscale address of the saved PS5 at `host`; `None`: forget it.
    pub fn tail_typed(&self, host: String, ip: Option<std::net::Ipv4Addr>) {
        self.inner.later(move |i, _| {
            i.tail_keep(&host, ip);
            i.send(Event::TailFound { asked: false, found: ip.map(|ip| (host, ip)).into_iter().collect() });
        });
    }

    /// Sends the PS5 at `host` through Tailscale although it answers at home, or stops that.
    pub fn tail_try(&self, host: String, on: bool) {
        self.inner.later(move |i, _| {
            let done = crate::away::force(&host, on);
            i.send(Event::TailTried { host, on, done });
        });
    }

    /// Asks the connected PS5's Tailscale device, or changes it. `asked`: the person looks at it.
    pub fn ps5_tail(&self, host: String, op: TailOp, asked: bool) {
        self.go(move |i| async move {
            let state = i.tail(&host, op).await.map_err(|f| f.text());
            i.send(Event::Tail { host, asked, state });
        });
    }

    /// Gets this Switch its Remote Play keys, through the helper. `turn_on`: the person agreed to
    /// switch Remote Play on.
    pub fn pair_play(&self, host: String, turn_on: bool) {
        let (rt, i) = (self.rt.handle().clone(), self.inner.clone());
        self.rt.spawn_blocking(move || {
            let r = crate::mgmt::through(rt, i.clone(), || crate::rp_regist::pair_with_console(&i.addr(&host), &host, turn_on));
            i.send(match r {
                Ok(p) => Event::Paired(crate::play::Keys::new(&host, p)),
                Err(e) => match e.downcast_ref::<crate::rp_regist::RemotePlayOff>() {
                    Some(off) => Event::PlayOff { host, everyone: off.service_off },
                    None => Event::PairFailed(crate::play::sentence(&format!("{e:#}"))),
                },
            });
        });
    }

    /// Reads whether Remote Play is on, through the helper. Changes nothing.
    pub fn play_switch(&self, host: String, why: Why) {
        let (rt, i) = (self.rt.handle().clone(), self.inner.clone());
        self.rt.spawn_blocking(move || {
            let r = crate::mgmt::through(rt, i.clone(), || crate::remoteplay::remoteplay_readiness(&i.addr(&host)));
            let state = r.map_err(|e| crate::play::sentence(&format!("{e:#}"))).and_then(|r| Switch::of(&r));
            i.send(Event::PlaySwitch { host, why, state });
        });
    }

    /// Switches Remote Play on in the PS5's settings, for the system and for its user.
    pub fn turn_on_play(&self, host: String, start: bool) {
        let (rt, i) = (self.rt.handle().clone(), self.inner.clone());
        self.rt.spawn_blocking(move || {
            use crate::remoteplay::{remoteplay_enable, remoteplay_readiness};
            let r = crate::mgmt::through(rt, i.clone(), || {
                let addr = i.addr(&host);
                let mut now = remoteplay_readiness(&addr)?;
                if !now.service_on() {
                    now = remoteplay_enable(&addr, "service")?;
                }
                if now.needs_per_user() && !now.user_on() {
                    now = remoteplay_enable(&addr, "user")?;
                }
                anyhow::Ok(now)
            });
            // The console is read again after each change: this is its own answer.
            let done = r.map_err(|e| crate::play::sentence(&format!("{e:#}"))).and_then(|r| Switch::of(&r)).and_then(|s| match s {
                Switch::On => Ok(()),
                Switch::Off => Err("The PS5 left it off. Turn it on there: Settings, System, Remote Play.".into()),
                Switch::NotForUser => Err("The PS5 still reports no permission for its user. Look there under Settings, System, Remote Play. If Remote Play starts anyway, ignore this.".into()),
            });
            i.send(Event::PlayTurnedOn { host, start, done });
        });
    }

    /// A console got another address from the router.
    /// The person's own name for a saved PS5; empty: the PS5's again.
    pub fn name_console(&self, host: &str, label: &str) {
        let mut v = self.inner.consoles();
        v.iter_mut().filter(|c| c.host == host).for_each(|c| c.label = label.into());
        self.inner.write_consoles(&v);
        if let Some(c) = self.inner.target.lock().unwrap().as_mut().filter(|c| c.host == host) {
            c.label = label.into();
        }
    }

    pub fn moved(&self, from: &str, to: &str) {
        let mut v = self.inner.consoles();
        if v.iter().all(|c| c.host != to) {
            // Its Tailscale address moves along: that one stays the same.
            if let Some(ip) = v.iter().find(|c| c.host == from).and_then(|c| c.tail.parse().ok()) {
                crate::away::learn(from, None);
                crate::away::learn(to, Some(ip));
            }
            v.iter_mut().filter(|c| c.host == from).for_each(|c| c.host = to.into());
            self.inner.write_consoles(&v);
        }
    }

    pub fn list_remote(&self, path: String) {
        self.go(|i| async move {
            let list = i.list(&path).await.map_err(|f| f.text());
            i.send(Event::Remote { path, list });
        });
    }

    pub fn list_local(&self, path: String) {
        let i = self.inner.clone();
        self.rt.spawn_blocking(move || {
            let list = crate::local::list(&path).map_err(|e| format!("The SD card: {e}"));
            i.send(Event::Local { path, list });
        });
    }

    pub fn volumes(&self) {
        self.go(|i| async move { i.send(Event::Volumes(i.volumes().await.map_err(|f| f.text()))) });
    }

    pub fn hardware(&self) {
        self.go(|i| async move { i.send(Event::Hardware(i.hardware().await.map_err(|f| f.text()))) });
    }

    fn remote_op<F: std::future::Future<Output = Result<(), Fail>> + Send + 'static>(&self, f: impl FnOnce(Arc<Inner>) -> F + Send + 'static) {
        self.go(|i| async move {
            let result = f(i.clone()).await.map_err(|f| f.text());
            i.send(Event::Op { remote: true, result });
        });
    }

    fn local_op(&self, f: impl FnOnce() -> std::io::Result<()> + Send + 'static) {
        let i = self.inner.clone();
        self.rt.spawn_blocking(move || {
            let result = f().map_err(|e| format!("The SD card: {e}"));
            i.send(Event::Op { remote: false, result });
        });
    }

    pub fn mkdir(&self, remote: bool, path: String) {
        if remote {
            self.remote_op(|i| async move {
                // The PS5 calls it a success when the folder is there already.
                if i.stat(&path).await?.is_some() {
                    return Err(Fail { status: gen::ERR_EXISTS, cause: String::new() });
                }
                let q = gen::FsMkdir { path, mode: 0o777, parents: 0 }.to_bytes().map_err(Fail::link)?;
                i.rpc(gen::METHOD_FS_MKDIR, &q).await.map(drop)
            });
        } else {
            self.local_op(move || std::fs::create_dir(path));
        }
    }

    pub fn rename(&self, remote: bool, from: String, to: String) {
        if remote {
            self.remote_op(|i| async move {
                let q = gen::FsRename { from, to, overwrite: 0 }.to_bytes().map_err(Fail::link)?;
                i.rpc(gen::METHOD_FS_RENAME, &q).await.map(drop)
            });
        } else {
            self.local_op(move || crate::local::rename(&from, &to));
        }
    }

    pub fn delete(&self, remote: bool, paths: Vec<String>) {
        if remote {
            self.remote_op(|i| async move {
                for p in paths {
                    i.delete(&p).await?;
                }
                Ok(())
            });
        } else {
            self.local_op(move || paths.iter().try_for_each(|p| crate::local::remove(p)));
        }
    }

    /// Whether any of `paths` is there already.
    pub fn exists(&self, tag: u64, remote: bool, paths: Vec<String>) {
        self.go(move |i| async move {
            let mut found = false;
            for p in paths {
                found |= if remote { i.stat(&p).await.is_ok_and(|s| s.is_some()) } else { std::path::Path::new(&p).exists() };
            }
            i.send(Event::Exists { tag, found });
        });
    }

    pub fn remove(&self, t: &Arc<crate::transfer::Transfer>) {
        let t = t.clone();
        self.inner.later(move |i, rt| i.queue.remove(&t, i, rt));
    }

    /// Lets running work write its last records; used when the app closes. `false`: the network
    /// side did not stop in time, and some of its threads are still there.
    pub fn close(self) -> bool {
        let Client { rt, inner } = self;
        inner.alive.did("closing the app");
        inner.alive.screen.store(0, Ordering::Relaxed);
        inner.queue.pause_all();
        inner.finding.lock().unwrap().store(true, Ordering::Relaxed);
        let _ = inner.relay.send(None);
        // On a thread of its own, and waited for only so long: a network that does not answer
        // must not keep the Switch from closing the app.
        let (done, wait) = channel();
        let i = inner.clone();
        let closer = std::thread::Builder::new().name("closing".into()).stack_size(256 << 10).spawn(move || {
            // The Tailscale device has threads of its own: ended first, while the network is
            // still there for them.
            let away_gone = crate::away::shutdown(Duration::from_secs(4));
            rt.block_on(async {
                for _ in 0..40 {
                    // A seat that was left tells the PS5, which then takes the controller away
                    // at once.
                    if !i.queue.running() && i.seats.load(Ordering::Relaxed) == 0 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                let _ = tokio::time::timeout(Duration::from_secs(1), async { *i.session.lock().await = None }).await;
            });
            // Every thread must be gone before the homebrew loader takes the memory back; the
            // longest wait is a connection attempt that is running out its time.
            rt.shutdown_timeout(Duration::from_secs(6));
            // That returns when the time is up, too: whether they are gone is counted.
            for _ in 0..100 {
                if i.threads.load(Ordering::SeqCst) == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = done.send(away_gone && i.threads.load(Ordering::SeqCst) == 0);
        });
        let clean = closer.is_ok() && wait.recv_timeout(Duration::from_secs(10)) == Ok(true);
        inner.alive.over.store(true, Ordering::Relaxed);
        if !clean {
            crate::sys::log("closing: the network side did not stop in time");
        }
        clean
    }
}

/// Notices a dropped link and brings it back.
async fn watch(i: Arc<Inner>) {
    let mut down = false;
    let mut wait = 2;
    loop {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        if i.target().is_none() || i.launching.load(Ordering::SeqCst) {
            down = false;
            continue;
        }
        let up = i.session.lock().await.as_ref().is_some_and(|s| !s.is_closed());
        if up {
            if down {
                i.send(Event::Back);
            }
            (down, wait) = (false, 2);
            continue;
        }
        if !down {
            i.send(Event::Lost);
        }
        down = true;
        wait = match i.session().await {
            Ok(_) => 1,
            Err(_) => (wait + 2).min(10),
        };
    }
}
