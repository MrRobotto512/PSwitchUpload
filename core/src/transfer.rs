//! The transfer queue: one at a time, each surviving dropped connections, a pause, and the app
//! being closed. The rules follow ps5upload's engine (upload.rs, download.rs).
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ava1::journal;
use ava1::manifest::{self, Manifest};
use ava1::recv::{download_open, download_run, LocalSink, RecvOptions};
use ava1::send::{send_job, Progress, SendError, SendOptions};
use ava1::source::{LocalSource, Source};
use ava1::wire::Message;
use serde::{Deserialize, Serialize};

use crate::client::{explain, read_json, write_json, Event, Inner};
use crate::gen;

/// No byte safely stored for this long: the transfer stops, to be resumed by hand.
const STALL: Duration = Duration::from_secs(600);
/// How often a busy console is asked again.
const BUSY_TRIES: u32 = 12;
/// What a download may have on the way at once. The desktop app uses 64 MB; the Switch has less
/// memory when started from the album.
const CREDIT: u64 = 24 << 20;
const READERS: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    /// To the PS5.
    pub up: bool,
    pub host: String,
    pub name: String,
    pub from: String,
    pub to: String,
    /// A folder.
    pub dir: bool,
    /// Leave files that are there with the same size.
    #[serde(default)]
    pub skip: bool,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub done_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Waiting,
    /// Working out what there is to send.
    Starting,
    Running,
    Reconnecting,
    Paused,
    Done,
    Failed(String),
}

pub struct Transfer {
    pub job: Mutex<Job>,
    pub state: Mutex<State>,
    pub progress: Arc<Progress>,
    cancel: Arc<AtomicBool>,
    drop_it: AtomicBool,
    /// (safely there, sent by then) when this attempt began: what was sent since then counts as
    /// there while it is on its way.
    base: Mutex<(u64, u64)>,
}

impl Transfer {
    fn new(job: Job, state: State) -> Arc<Self> {
        let t = Self {
            state: Mutex::new(state),
            progress: Arc::default(),
            cancel: Arc::default(),
            drop_it: AtomicBool::new(false),
            base: Mutex::default(),
            job: Mutex::new(job),
        };
        Arc::new(t)
    }
    pub fn job(&self) -> Job {
        self.job.lock().unwrap().clone()
    }
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
    fn set(&self, s: State) {
        *self.state.lock().unwrap() = s;
    }
    /// (bytes there, bytes in all).
    pub fn bytes(&self) -> (u64, u64) {
        let j = self.job.lock().unwrap();
        let p = &self.progress;
        let all = p.bytes_total.load(Relaxed).max(j.bytes);
        if self.state() == State::Done {
            return (all, all);
        }
        let (there, sent) = *self.base.lock().unwrap();
        let mut live = p.bytes_durable.load(Relaxed).max(there + p.bytes_sent.load(Relaxed).saturating_sub(sent));
        if live == 0 {
            live = j.done_bytes; // not running yet: what the last run of the app left
        }
        (live.min(all), all)
    }
    pub fn files(&self) -> (u64, u64) {
        (self.progress.files_durable.load(Relaxed), self.progress.files_total.load(Relaxed))
    }
    pub fn active(&self) -> bool {
        matches!(self.state(), State::Starting | State::Running | State::Reconnecting)
    }
}

pub struct Queue {
    file: PathBuf,
    all: Mutex<Vec<Arc<Transfer>>>,
    bell: tokio::sync::Notify,
    /// How `wake` reaches the bell from the screen's thread (see `client::Inner::later`).
    through: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    running: AtomicBool,
}

fn hex(id: &[u8; 16]) -> String {
    ava1::hex::encode(id)
}

impl Queue {
    pub fn load(file: PathBuf) -> Self {
        let jobs: Vec<Job> = read_json(&file).unwrap_or_default();
        // What the last run left unfinished waits for a yes: the console may be off now.
        let all = jobs.into_iter().map(|j| Transfer::new(j, State::Paused)).collect();
        Queue { file, all: Mutex::new(all), bell: Default::default(), through: Default::default(), running: AtomicBool::new(false) }
    }

    fn save(&self) {
        let jobs: Vec<Job> = self.all().iter().filter(|t| t.state() != State::Done).map(|t| {
            let done = t.bytes().0;
            let mut j = t.job();
            j.done_bytes = done;
            j
        }).collect();
        if let Err(e) = write_json(&self.file, &jobs) {
            crate::sys::log(&format!("saving the transfers: {e}"));
        }
    }

    pub fn all(&self) -> Vec<Arc<Transfer>> {
        self.all.lock().unwrap().clone()
    }

    pub fn wake(&self) {
        match self.through.get() {
            Some(f) => f(),
            None => self.ring(),
        }
    }

    pub fn ring(&self) {
        self.bell.notify_one();
    }

    pub fn ring_through(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.through.set(Box::new(f));
    }

    pub fn running(&self) -> bool {
        self.running.load(Relaxed)
    }

    pub fn add(&self, mut job: Job) {
        match ava1::keys::random_bytes::<16>() {
            Ok(id) => job.id = hex(&id),
            Err(e) => return crate::sys::log(&format!("no random numbers: {e}")),
        }
        self.all.lock().unwrap().push(Transfer::new(job, State::Waiting));
        self.save();
        self.wake();
    }

    pub fn pause(&self, t: &Transfer) {
        if t.active() {
            t.cancel.store(true, Relaxed);
        } else if t.state() == State::Waiting {
            t.set(State::Paused);
        }
    }

    pub fn pause_all(&self) {
        self.all().iter().for_each(|t| self.pause(t));
    }

    pub fn resume(&self, t: &Transfer) {
        if matches!(t.state(), State::Paused | State::Failed(_)) {
            t.cancel.store(false, Relaxed);
            t.set(State::Waiting);
            self.wake();
        }
    }

    /// Takes it off the list; what it had written so far is deleted.
    pub fn remove(&self, t: &Arc<Transfer>, i: &Arc<Inner>, rt: &tokio::runtime::Handle) {
        t.drop_it.store(true, Relaxed);
        t.cancel.store(true, Relaxed);
        let clean = !t.active() && t.state() != State::Done;
        self.all.lock().unwrap().retain(|x| !Arc::ptr_eq(x, t));
        self.save();
        if clean {
            let (t, i) = (t.clone(), i.clone());
            rt.spawn(async move { discard(&i, &t.job()).await });
        }
    }

    pub fn clear_done(&self) {
        self.all.lock().unwrap().retain(|t| t.state() != State::Done);
        self.save();
    }
}

fn job_id(j: &Job) -> Option<[u8; 16]> {
    ava1::hex::decode(&j.id)?.try_into().ok()
}
fn send_dir(i: &Inner, j: &Job) -> PathBuf {
    i.cfg.dir.join("send").join(&j.id)
}
fn jobs_dir(i: &Inner) -> PathBuf {
    i.cfg.dir.join("jobs")
}

/// Deletes the unfinished parts of `j`, on whichever side they are.
async fn discard(i: &Arc<Inner>, j: &Job) {
    let Some(id) = job_id(j) else { return };
    if j.up {
        let _ = std::fs::remove_dir_all(send_dir(i, j));
        if i.target().is_some_and(|t| t.host == j.host) {
            if let Ok(q) = (gen::JobRef { job_id: id }).to_bytes() {
                // Busy while the console is still letting go of it.
                for _ in 0..10 {
                    match i.rpc(gen::METHOD_JOB_DISCARD, &q).await {
                        Err(f) if f.status == gen::ERR_BUSY => tokio::time::sleep(Duration::from_millis(500)).await,
                        _ => break,
                    }
                }
            }
        }
        return;
    }
    let (dir, part) = (journal::job_dir(&jobs_dir(i), &id), PathBuf::from(format!("{}.ava-part", j.to)));
    let _ = tokio::task::spawn_blocking(move || {
        // Merged into a folder that was there: its unfinished files are beside the finished ones.
        if let Ok(m) = journal::read_manifest(&dir) {
            let root = part.with_extension("");
            for e in m.entries.iter().filter(|e| e.kind == gen::ENTRY_FILE) {
                let _ = std::fs::remove_file(root.join(format!("{}.ava-part", e.path)));
            }
        }
        if part.is_dir() {
            let _ = std::fs::remove_dir_all(&part);
        } else {
            let _ = std::fs::remove_file(&part);
        }
        let _ = std::fs::remove_dir_all(dir);
    })
    .await;
}

pub async fn run(i: Arc<Inner>) {
    loop {
        let here = i.target().map(|t| t.host);
        let next = i.queue.all().into_iter().find(|t| t.state() == State::Waiting && here.as_ref() == Some(&t.job().host));
        let Some(t) = next else {
            i.queue.bell.notified().await;
            continue;
        };
        i.queue.running.store(true, Relaxed);
        let end = one(&i, &t).await;
        let j = t.job();
        let ended = |error| Event::TransferEnded { name: j.name.clone(), up: j.up, dest: j.to.clone(), error };
        if t.drop_it.load(Relaxed) {
            discard(&i, &j).await;
        } else {
            match end {
                Ok(()) => {
                    t.set(State::Done);
                    i.send(ended(None));
                }
                Err(None) => t.set(State::Paused),
                Err(Some(e)) => {
                    crate::sys::log(&format!("transfer of {} failed: {e}", j.from));
                    t.set(State::Failed(e.clone()));
                    i.send(ended(Some(e)));
                }
            }
        }
        i.queue.save();
        i.queue.running.store(false, Relaxed);
    }
}

/// `Err(None)`: paused.
type End = Result<(), Option<String>>;

fn say(e: impl std::fmt::Display) -> Option<String> {
    Some(e.to_string())
}

async fn one(i: &Arc<Inner>, t: &Arc<Transfer>) -> End {
    let j = t.job();
    let id = job_id(&j).ok_or_else(|| say("The saved transfer is damaged."))?;
    t.set(State::Starting);
    let sending = if j.up { Some(scan(&j).await?) } else { None };
    if let Some((m, _)) = &sending {
        t.job.lock().unwrap().bytes = m.bytes();
        i.queue.save();
    }
    let mut backoff = Duration::from_millis(250);
    let (mut last, mut at) = (0, Instant::now());
    let mut busy = 0;
    let mut checked = false;
    loop {
        if t.cancel.load(Relaxed) {
            return Err(None);
        }
        let durable = t.progress.bytes_durable.load(Relaxed);
        if durable > last {
            (last, at, busy, backoff) = (durable, Instant::now(), 0, Duration::from_millis(250));
        } else if at.elapsed() > STALL {
            return Err(say("The PS5 has not answered for ten minutes. Resume when it is back."));
        }
        let s = match i.session().await {
            Ok(s) => s,
            Err(f) if f.status == gen::ERR_NOT_PAIRED => return Err(Some(f.text())),
            Err(_) => {
                t.set(State::Reconnecting);
                pause(&mut backoff).await;
                continue;
            }
        };
        let mut link = s.job(id);
        *t.base.lock().unwrap() = (t.progress.bytes_durable.load(Relaxed), t.progress.bytes_sent.load(Relaxed));
        t.set(State::Running);
        let r = match &sending {
            Some((m, src)) => send(i, t, &j, &mut link, m.clone(), src.clone()).await,
            None => receive(i, t, &j, &mut link, &mut checked).await,
        };
        drop(link);
        match r {
            Ok(()) => return Ok(()),
            Err(SendError::Cancelled) => return Err(None),
            Err(SendError::Disconnected(why)) => {
                crate::sys::log(&format!("the link dropped: {why}"));
                i.forget(&s).await;
                t.set(State::Reconnecting);
                pause(&mut backoff).await;
            }
            Err(SendError::Refused { status: gen::ERR_BUSY, .. }) | Err(SendError::OpenTimeout(_)) if busy < BUSY_TRIES => {
                busy += 1;
                t.set(State::Reconnecting);
                pause(&mut backoff).await;
            }
            Err(e) => return Err(Some(why(&j, e))),
        }
    }
}

async fn pause(d: &mut Duration) {
    tokio::time::sleep(*d).await;
    *d = (*d * 2).min(Duration::from_secs(5));
}

fn why(j: &Job, e: SendError) -> String {
    match e {
        SendError::Refused { status, message } if status != 0 => explain(status, &message),
        SendError::Source(e) if j.up => format!("Reading from the SD card failed: {e}"),
        SendError::Source(e) => format!("Writing to the SD card failed: {e}"),
        SendError::NoRoom(t) => t,
        e => e.to_string(),
    }
}

type Sending = (Arc<Manifest>, Arc<dyn Source>);

async fn scan(j: &Job) -> Result<Sending, Option<String>> {
    let (from, dir) = (PathBuf::from(&j.from), j.dir);
    tokio::task::spawn_blocking(move || {
        let src = LocalSource::new(if dir { from.clone() } else { from.parent().unwrap_or(Path::new("/")).to_path_buf() });
        let m = if dir {
            manifest::walk(&src, &|_: &str| false)
        } else {
            manifest::single(&src, &from.file_name().unwrap_or_default().to_string_lossy())
        };
        m.map(|m| (Arc::new(m), Arc::new(src) as Arc<dyn Source>))
    })
    .await
    .map_err(say)?
    .map_err(|e| Some(format!("Reading from the SD card failed: {e}")))
}

fn no_room(where_: &str, need: u64, free: u64) -> String {
    use crate::sys::size_text;
    format!("Not enough space on {where_}: {} more is needed and {} is free.", size_text(need), size_text(free))
}

async fn send(i: &Arc<Inner>, t: &Transfer, j: &Job, link: &mut ava1::router::JobLink, m: Arc<Manifest>, src: Arc<dyn Source>) -> Result<(), SendError> {
    let room = i.free_space(&j.to).await.ok().map(|f| f.usable);
    let mut o = SendOptions::upload(&j.to);
    if !j.dir {
        o.flags |= gen::JF_SINGLE_FILE;
    }
    if j.skip {
        o.policy = gen::POLICY_SKIP_EXISTING;
    }
    o.readers = READERS;
    o.persist = Some(send_dir(i, j));
    o.progress = t.progress.clone();
    o.cancel = t.cancel.clone();
    o.space_gate = room.map(|free| -> ava1::send::SpaceGate {
        Arc::new(move |f| if f.to_allocate() > free { Err(no_room("the PS5", f.to_allocate(), free)) } else { Ok(()) })
    });
    let r = send_job(link, m, src, o).await?;
    if r.status != gen::STATUS_OK {
        return Err(SendError::Refused { status: r.status, message: r.message.unwrap_or_default() });
    }
    let _ = std::fs::remove_dir_all(send_dir(i, j));
    Ok(())
}

async fn receive(i: &Arc<Inner>, t: &Transfer, j: &Job, link: &mut ava1::router::JobLink, checked: &mut bool) -> Result<(), SendError> {
    let flags = if j.dir { 0 } else { gen::JF_SINGLE_FILE };
    let cancelled = async {
        while !t.cancel.load(Relaxed) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let opened = tokio::select! {
        m = download_open(link, &j.from, flags, CREDIT) => Some(m?),
        _ = cancelled => None,
    };
    let stop = gen::JobCancel { job_id: link.job_id, reason: gen::ERR_CANCELLED };
    let Some(m) = opened else {
        let _ = link.control.send(&stop).await;
        return Err(SendError::Cancelled);
    };
    let dir = journal::job_dir(&jobs_dir(i), &link.job_id);
    t.job.lock().unwrap().bytes = m.bytes();
    let refuse = if std::mem::replace(checked, true) { None } else { tokio::task::block_in_place(|| unfit(&m, j, &dir)) };
    if let Some(e) = refuse {
        let _ = link.control.send(&stop).await;
        return Err(e);
    }
    let sink = Arc::new(LocalSink::new(PathBuf::from(&j.to), !j.dir).with_log(false, Default::default()));
    let o = RecvOptions {
        credit: CREDIT,
        flags,
        jobs_dir: jobs_dir(i),
        ordered: false,
        progress: t.progress.clone(),
        cancel: t.cancel.clone(),
        progress_deadline: None,
    };
    download_run(link, m, None, sink, o).await?;
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

/// What the SD card cannot take, said before anything is written.
fn unfit(m: &Manifest, j: &Job, dir: &Path) -> Option<SendError> {
    // A crash between the two steps of replacing the journal leaves its new copy whole.
    let (journal, new) = (dir.join("journal"), dir.join("journal.tmp"));
    if new.exists() && !journal.exists() {
        let _ = std::fs::rename(&new, &journal);
    }
    if j.dir {
        if let Some(e) = m.entries.iter().find(|e| e.path.split('/').any(crate::sys::bad_name)) {
            return Some(SendError::NoRoom(format!("The SD card cannot hold a file named “{}”.", e.path)));
        }
    }
    // Files begun earlier have all their room already.
    let has = |p: PathBuf, size: u64| std::fs::metadata(p).is_ok_and(|x| x.len() == size);
    let begun = |e: &&ava1::manifest::Entry| {
        if !j.dir {
            return has(PathBuf::from(format!("{}.ava-part", j.to)), e.size);
        }
        has(PathBuf::from(format!("{}.ava-part/{}", j.to, e.path)), e.size)
            || has(PathBuf::from(format!("{}/{}.ava-part", j.to, e.path)), e.size)
            || has(PathBuf::from(format!("{}/{}", j.to, e.path)), e.size)
    };
    let have: u64 = if journal.exists() { m.entries.iter().filter(begun).map(|e| e.size).sum() } else { 0 };
    let need = m.bytes().saturating_sub(have);
    match crate::sys::space() {
        Some((free, _)) if need > free => Some(SendError::NoRoom(no_room("the SD card", need, free))),
        _ => None,
    }
}
