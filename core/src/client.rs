//! One PS5 at a time: connecting, pairing, and its files. Everything here runs on the async
//! runtime and answers with an [`Event`]; the drawing thread never waits.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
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
    PairFailed(String),
    Play(crate::play::PlayEvent),
    Release(Result<crate::update::Release, String>),
    /// Bytes of the new version downloaded, and `None` once it is being installed.
    UpdateProgress(Option<u64>),
    /// `false`: stopped.
    Updated(Result<bool, String>),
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
}

pub struct Client {
    rt: tokio::runtime::Runtime,
    pub inner: Arc<Inner>,
}

enum Opened {
    Ready,
    Asked(Event),
}

fn mgmt(body: &[u8]) -> Vec<u8> {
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

    pub fn addr(&self, host: &str) -> String {
        format!("{host}:{}", self.cfg.helper_port)
    }

    pub fn target(&self) -> Option<Console> {
        self.target.lock().unwrap().clone()
    }

    async fn dial(&self, c: &Console) -> Result<Session, Ava1Error> {
        let key = ava1::hex::decode(&c.key).and_then(|k| k.try_into().ok());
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
        let c = Console { host: host.into(), name: s.peer_name().into(), key: ava1::hex::encode(&s.peer_key()) };
        let about = info.map_or(String::new(), |i| match i.firmware {
            Some(f) if !f.is_empty() => format!("Helper {}, firmware {f}", i.version),
            _ => format!("Helper {}", i.version),
        });
        *self.target.lock().unwrap() = Some(c.clone());
        *self.session.lock().await = Some(Arc::new(s));
        self.save_console(c.clone());
        self.send(Event::Linked { host: c.host, name: c.name, about });
        self.queue.wake();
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
    async fn delete(&self, path: &str) -> Result<(), Fail> {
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
    pub fn save_console(&self, c: Console) {
        let mut v = self.consoles();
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
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .max_blocking_threads(32)
            .thread_stack_size(1 << 20)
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
        });
        rt.spawn(crate::transfer::run(inner.clone()));
        rt.spawn(watch(inner.clone()));
        Ok((Client { rt, inner }, rx))
    }

    fn go<F: std::future::Future<Output = ()> + Send + 'static>(&self, f: impl FnOnce(Arc<Inner>) -> F) {
        self.rt.spawn(f(self.inner.clone()));
    }

    pub fn connect(&self, c: Console) {
        self.go(|i| async move {
            if let Some(e) = i.try_open(&c).await {
                i.send(e);
            }
        });
    }

    /// The six digits the console shows.
    pub fn pair(&self, code: u32) {
        self.go(|i| async move {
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

    pub fn find(&self) {
        self.go(|i| async move { i.send(Event::Found(crate::discover::find(i.cfg.helper_port).await)) });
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

    /// A console got another address from the router.
    pub fn moved(&self, from: &str, to: &str) {
        let mut v = self.inner.consoles();
        if v.iter().all(|c| c.host != to) {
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
        self.go(|i| async move {
            let mut found = false;
            for p in paths {
                found |= if remote { i.stat(&p).await.is_ok_and(|s| s.is_some()) } else { std::path::Path::new(&p).exists() };
            }
            i.send(Event::Exists { tag, found });
        });
    }

    pub fn remove(&self, t: &Arc<crate::transfer::Transfer>) {
        self.inner.queue.remove(t, &self.inner, self.rt.handle());
    }

    /// Lets running work write its last records; used when the app closes.
    pub fn close(self) {
        self.inner.queue.pause_all();
        let i = self.inner.clone();
        self.rt.block_on(async move {
            for _ in 0..40 {
                if !i.queue.running() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            *i.session.lock().await = None;
        });
        // Every thread must be gone before the homebrew loader takes the memory back; the longest
        // wait is a connection attempt that is running out its time.
        self.rt.shutdown_timeout(Duration::from_secs(12));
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
