//! The client against a stand-in PS5 (test/fakeps5: ps5upload's own console code). Run through
//! test/run.sh, which also imposes the Switch's file rules on this process.
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ps5nx_core::client::*;
use ps5nx_core::guest::SeatEvent;
use ps5nx_core::rp_stream::{button, ControllerState};
use ps5nx_core::standin::Bench;
use ps5nx_core::transfer::{Job, State, Transfer};

static PORT: AtomicU16 = AtomicU16::new(21000);

struct Rig {
    dir: PathBuf,
    ps5: Option<Child>,
    port: u16,
    app: Option<(Client, Receiver<Event>)>,
    /// More of the stand-in PS5's settings, for its next start.
    env: Vec<(&'static str, String)>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop();
        self.app = None;
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

impl Rig {
    fn new(tag: &str) -> Self {
        let base = PathBuf::from(std::env::var("SWITCHFS_ROOT").expect("run through test/run.sh"));
        let dir = base.parent().unwrap().join(format!("rig-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ps5/data")).unwrap();
        let _ = std::fs::remove_dir_all(base.join(tag));
        std::fs::create_dir_all(base.join(tag)).unwrap();
        // The app's folder and the "SD card" are inside $SWITCHFS_ROOT.
        std::os::unix::fs::symlink(base.join(tag), dir.join("sd")).unwrap();
        let port = PORT.fetch_add(4, Ordering::SeqCst);
        let mut r = Rig { dir, ps5: None, port, app: None, env: Vec::new() };
        r.open_app();
        r
    }
    fn sd(&self, p: &str) -> PathBuf {
        std::fs::read_link(self.dir.join("sd")).unwrap().join(p)
    }
    fn ps5(&self, p: &str) -> PathBuf {
        self.dir.canonicalize().unwrap().join("ps5").join(p)
    }
    fn open_app(&mut self) {
        let cfg = Config {
            dir: self.sd("switch/ps5upload"),
            elf: std::env::var("PS5NX_ELF").unwrap().into(),
            name: "Switch".into(),
            helper_port: self.port,
            loader_port: self.port + 2,
            releases: String::new(),
        };
        self.app = Some(Client::new(cfg).unwrap());
    }
    fn close_app(&mut self) {
        let (c, _) = self.app.take().unwrap();
        c.close();
    }
    fn fake(&self) -> Command {
        let mut c = Command::new(std::env::var("FAKEPS5").unwrap());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        // What its extra controllers are sent is written down there.
        c.env("FAKEPS5_PAD", self.dir.join("state/pad")).envs(self.env.iter().map(|(k, v)| (k, v)));
        c.env_remove("LD_PRELOAD").arg(self.dir.join("ps5")).arg(self.dir.join("state")).args(["--port", &self.port.to_string(), "--loader-port", &(self.port + 2).to_string()]);
        c
    }
    fn wait_port(&self, p: u16) {
        for _ in 0..200 {
            if std::net::TcpStream::connect(("127.0.0.1", p)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("nothing on {p}");
    }
    fn start(&mut self) {
        self.ps5 = Some(self.fake().arg("--run").spawn().unwrap());
        self.wait_port(self.port);
    }
    fn stop(&mut self) {
        if let Some(mut c) = self.ps5.take() {
            // With the helper its loader started.
            let _ = Command::new("kill").args(["-9", "--", &format!("-{}", c.id())]).status();
            let _ = c.wait();
        }
    }
    fn c(&self) -> &Client {
        &self.app.as_ref().unwrap().0
    }
    fn wait<T>(&self, what: &str, f: impl Fn(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let e = self.app.as_ref().unwrap().1.recv_timeout(left).unwrap_or_else(|_| panic!("no {what}"));
            if let Some(t) = f(&e) {
                return t;
            }
            if !matches!(e, Event::Launch(_) | Event::OpProgress { .. }) {
                eprintln!("  while waiting for {what}: {e:?}");
            }
        }
    }
    fn me(&self) -> Console {
        Console { host: "127.0.0.1".into(), ..Default::default() }
    }
    fn code(&self) -> u32 {
        for _ in 0..200 {
            if let Some(c) = std::fs::read_to_string(self.dir.join("state/code")).ok().and_then(|s| s.trim().parse().ok()) {
                std::fs::remove_file(self.dir.join("state/code")).unwrap();
                return c;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the console shows no code");
    }
    fn linked(&self) {
        self.wait("link", |e| matches!(e, Event::Linked { .. }).then_some(()));
    }
    fn paired(tag: &str) -> Self {
        let mut r = Rig::new(tag);
        r.start();
        r.c().connect(r.me());
        r.wait("code prompt", |e| matches!(e, Event::NeedCode { .. }).then_some(()));
        r.c().pair(r.code());
        r.linked();
        r
    }
    fn list(&self, p: &Path) -> Result<Vec<Entry>, String> {
        self.c().list_remote(p.to_str().unwrap().into());
        self.wait("listing", |e| if let Event::Remote { list, .. } = e { Some(list.clone()) } else { None })
    }
    fn op(&self) -> Result<(), String> {
        self.wait("operation", |e| if let Event::Op { result, .. } = e { Some(result.clone()) } else { None })
    }
    fn add(&self, up: bool, from: &Path, to: &Path) -> Arc<Transfer> {
        let q = &self.c().inner.queue;
        q.add(Job {
            id: String::new(),
            up,
            host: "127.0.0.1".into(),
            name: from.file_name().unwrap().to_string_lossy().into(),
            from: from.to_str().unwrap().into(),
            to: to.to_str().unwrap().into(),
            dir: from.is_dir(),
            skip: false,
            bytes: 0,
            done_bytes: 0,
        });
        q.all().pop().unwrap()
    }
    fn ended(&self) -> Option<String> {
        self.wait("the transfer's end", |e| if let Event::TransferEnded { error, .. } = e { Some(error.clone()) } else { None })
    }
}

fn data(n: usize, seed: u8) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64 ^ u64::from(seed);
    let mut v = Vec::with_capacity(n + 8);
    while v.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.truncate(n);
    v
}

fn tree(d: &Path) {
    for i in 0..300usize {
        let p = d.join(format!("d{}/f{i}.bin", i % 7));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data(i * 97, i as u8)).unwrap();
    }
    std::fs::create_dir_all(d.join("empty folder")).unwrap();
    std::fs::write(d.join("ünï 日本.txt"), b"names").unwrap();
    std::fs::write(d.join("big.pkg"), data(23_456_789, 1)).unwrap();
    std::fs::write(d.join("exact.pkg"), data(8 << 20, 2)).unwrap();
}

fn same(a: &Path, b: &Path) {
    let names = |p: &Path| {
        let mut v: Vec<_> = std::fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name()).collect();
        v.sort();
        v
    };
    assert_eq!(names(a), names(b), "{a:?} {b:?}");
    for n in names(a) {
        let (x, y) = (a.join(&n), b.join(&n));
        if x.is_dir() {
            same(&x, &y);
        } else {
            assert!(std::fs::read(&x).unwrap() == std::fs::read(&y).unwrap(), "{x:?} differs");
        }
    }
}

fn until(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(40), "{what} did not happen");
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[test]
fn pairs_by_code_and_remembers() {
    let mut r = Rig::new("pair");
    r.c().connect(r.me());
    r.wait("no helper", |e| matches!(e, Event::NoHelper { .. }).then_some(()));
    r.start();
    r.c().connect(r.me());
    r.wait("code prompt", |e| matches!(e, Event::NeedCode { name, .. } if name == "PS5-Test").then_some(()));
    r.c().pair((r.code() + 1) % 1_000_000);
    r.wait("refusal", |e| matches!(e, Event::CodeWrong(_)).then_some(()));
    r.c().connect(r.me());
    r.wait("code prompt", |e| matches!(e, Event::NeedCode { .. }).then_some(()));
    r.c().pair(r.code());
    r.linked();
    r.close_app();
    r.open_app();
    let saved = r.c().inner.consoles();
    assert_eq!((saved.len(), saved[0].name.as_str()), (1, "PS5-Test"));
    r.c().connect(saved[0].clone());
    r.linked();
    // Another console at that address is refused.
    r.c().connect(Console { key: "11".repeat(32), ..saved[0].clone() });
    r.wait("refusal", |e| matches!(e, Event::OtherConsole { .. }).then_some(()));
}

#[test]
fn launches_the_helper_without_a_code_and_again() {
    let mut r = Rig::new("launch");
    r.ps5 = Some(r.fake().spawn().unwrap());
    r.wait_port(r.port + 2);
    r.c().launch(r.me());
    r.linked();
    let saved = r.c().inner.consoles().remove(0);
    r.c().launch(saved);
    r.linked();
    assert!(r.list(&r.ps5("data")).is_ok());
    // The loader kills what it still finds running, so end that one properly.
    r.c().disconnect();
}

#[test]
fn browses_and_changes_files() {
    let r = Rig::paired("files");
    let d = r.ps5("data");
    for i in 0..700 {
        std::fs::write(d.join(format!("file {i:04}")), b"x").unwrap();
    }
    std::fs::create_dir(d.join("Zed")).unwrap();
    std::os::unix::fs::symlink(d.join("Zed"), d.join("link")).unwrap();
    let l = r.list(&d).unwrap();
    assert_eq!(l.len(), 702);
    assert!(l[0].dir && l[1].dir && !l[2].dir, "{:?}", &l[..3]);
    assert!(r.list(&d.join("nope")).is_err());
    let p = |s: &str| d.join(s).to_str().unwrap().to_string();
    r.c().mkdir(true, p("new"));
    r.op().unwrap();
    r.c().mkdir(true, p("new"));
    assert!(r.op().is_err());
    r.c().rename(true, p("new"), p("newer"));
    r.op().unwrap();
    r.c().rename(true, p("newer"), p("Zed"));
    assert!(r.op().unwrap_err().contains("already"), "a rename must not replace");
    tree(&d.join("tree"));
    r.c().delete(true, vec![p("tree"), p("file 0001")]);
    r.op().unwrap();
    assert!(!d.join("tree").exists() && !d.join("file 0001").exists() && d.join("file 0002").exists());
    r.c().exists(7, true, vec![p("nope"), p("Zed")]);
    assert!(r.wait("answer", |e| if let Event::Exists { tag: 7, found } = e { Some(*found) } else { None }));
    r.c().volumes();
    let v = r.wait("volumes", |e| if let Event::Volumes(v) = e { Some(v.clone()) } else { None }).unwrap();
    assert_eq!(v.len(), 3);
    r.c().hardware();
    let h = r.wait("sensors", |e| if let Event::Hardware(v) = e { Some(v.clone()) } else { None }).unwrap();
    assert_eq!((h.cpu_temp, h.fan, h.model.as_str()), (Some(58), Some(31), "PlayStation 5 CFI-1200"));
    // And the SD card's side.
    let s = |n: &str| r.sd(n).to_str().unwrap().to_string();
    r.c().mkdir(false, s("a"));
    r.op().unwrap();
    std::fs::write(r.sd("a/f"), b"1").unwrap();
    std::fs::write(r.sd("b"), b"2").unwrap();
    r.c().rename(false, s("b"), s("a"));
    assert!(r.op().is_err());
    r.c().delete(false, vec![s("a")]);
    r.op().unwrap();
    r.c().list_local(s(""));
    let l = r.wait("listing", |e| if let Event::Local { list, .. } = e { Some(list.clone()) } else { None }).unwrap();
    assert_eq!(l.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["switch", "b"]);
}

#[test]
fn sends_and_fetches_folders_and_files() {
    let r = Rig::paired("both");
    let (src, up, down) = (r.sd("My Game"), r.ps5("data/My Game"), r.sd("back/My Game"));
    tree(&src);
    let t = r.add(true, &src, &up);
    assert_eq!(r.ended(), None);
    same(&src, &up);
    assert_eq!(t.bytes().0, t.bytes().1);
    std::fs::create_dir_all(r.sd("back")).unwrap();
    r.add(false, &up, &down);
    assert_eq!(r.ended(), None);
    same(&src, &down);
    // Over what is there: the folder is merged, changed files replaced.
    std::fs::write(up.join("big.pkg"), data(9_000_001, 9)).unwrap();
    std::fs::write(up.join("d1/f1.bin"), b"changed").unwrap();
    std::fs::write(down.join("mine.txt"), b"mine").unwrap();
    r.add(false, &up, &down);
    assert_eq!(r.ended(), None);
    assert_eq!(std::fs::read(down.join("mine.txt")).unwrap(), b"mine");
    std::fs::remove_file(down.join("mine.txt")).unwrap();
    same(&up, &down);
    // One file each way, large and small, new and over an old one.
    for (n, len) in [("one.pkg", 12_345_678), ("tiny.txt", 5), ("none", 0)] {
        std::fs::write(r.sd(n), data(len, 3)).unwrap();
        std::fs::write(r.ps5("data").join(n), b"old").unwrap();
        r.add(true, &r.sd(n), &r.ps5("data").join(n));
        assert_eq!(r.ended(), None);
        for _ in 0..2 {
            r.add(false, &r.ps5("data").join(n), &r.sd("back").join(n));
            assert_eq!(r.ended(), None);
        }
        assert!(std::fs::read(r.sd("back").join(n)).unwrap() == data(len, 3), "{n}");
    }
    let left: Vec<_> = std::fs::read_dir(r.sd("switch/ps5upload/jobs")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn an_upload_survives_a_restart_a_pause_and_the_app_closing() {
    survives("up", true);
}

#[test]
fn a_download_survives_a_restart_a_pause_and_the_app_closing() {
    survives("down", false);
}

fn survives(tag: &str, up: bool) {
    let mut r = Rig::paired(tag);
    let (here, there) = (r.sd("Game"), r.ps5("data/Game"));
    let (from, to) = if up { (here, there) } else { (there, here) };
    std::fs::create_dir_all(from.join("sub")).unwrap();
    for i in 0..3u8 {
        std::fs::write(from.join(format!("sub/part{i}.pkg")), data(160 << 20, i)).unwrap();
    }
    for i in 0..200usize {
        std::fs::write(from.join(format!("s{i}")), data(i * 50, 4)).unwrap();
    }
    let t = r.add(up, &from, &to);
    let past = |t: &Arc<Transfer>, pct: u64| {
        let (n, all) = t.bytes();
        assert_ne!(t.state(), State::Done, "too fast to interrupt at {pct}%");
        all > 0 && n * 100 > all * pct
    };
    until("10%", || past(&t, 10));
    r.stop();
    std::thread::sleep(Duration::from_millis(300));
    r.start();
    until("30%", || past(&t, 30) && t.progress.bytes_durable.load(Ordering::Relaxed) > 0);
    r.c().inner.queue.pause(&t);
    until("the pause", || t.state() == State::Paused);
    let kept = t.progress.bytes_durable.load(Ordering::Relaxed);
    assert!(kept > 0, "nothing kept");
    r.c().inner.queue.resume(&t);
    until("55%", || past(&t, 55));
    r.close_app();
    let kept = t.progress.bytes_durable.load(Ordering::Relaxed);
    drop(t);
    r.open_app();
    let t = r.c().inner.queue.all().pop().expect("the transfer was saved");
    assert_eq!(t.state(), State::Paused);
    assert!(t.bytes().0 > 0, "{:?}", t.bytes());
    r.c().connect(r.c().inner.consoles().remove(0));
    r.linked();
    r.c().inner.queue.resume(&t);
    until("running", || t.state() == State::Running);
    assert_eq!(r.ended(), None);
    same(&from, &to);
    let sent = t.progress.bytes_sent.load(Ordering::Relaxed);
    let all = t.bytes().1;
    eprintln!("{tag}: the last run moved {sent} of {all}");
    assert!(kept > 0 && sent <= all - kept + (8 << 20), "it did not go on from {kept}: {sent} of {all}");
}

#[test]
fn a_cancelled_transfer_leaves_nothing() {
    let r = Rig::paired("cancel");
    let rt = tokio::runtime::Runtime::new().unwrap();
    for up in [true, false] {
        for dir in [true, false] {
            let n = format!("c-{up}-{dir}");
            let (here, there) = (r.sd(&n), r.ps5("data").join(&n));
            let (from, to) = if up { (here, there) } else { (there, here) };
            if dir {
                std::fs::create_dir_all(&from).unwrap();
                std::fs::File::create(from.join("x.pkg")).unwrap().set_len(3 << 30).unwrap();
            } else {
                std::fs::File::create(&from).unwrap().set_len(3 << 30).unwrap();
            }
            let t = r.add(up, &from, &to);
            until("5%", || t.bytes().1 > 0 && t.bytes().0 * 50 > t.bytes().1);
            r.c().inner.queue.remove(&t, &r.c().inner, rt.handle());
            until("idle", || !r.c().inner.queue.running());
            let part = PathBuf::from(format!("{}.ava-part", to.display()));
            until("the clean-up", || !part.exists() && !to.exists());
            assert!(from.exists());
        }
    }
    for d in ["jobs", "send"] {
        let left = std::fs::read_dir(r.sd("switch/ps5upload").join(d)).map_or(0, |d| d.count());
        assert_eq!(left, 0, "{d}");
    }
}

#[test]
fn says_what_the_sd_card_cannot_take() {
    let r = Rig::paired("fat");
    std::fs::create_dir_all(r.ps5("data/odd")).unwrap();
    std::fs::write(r.ps5("data/odd/a:b?.txt"), b"x").unwrap();
    r.add(false, &r.ps5("data/odd"), &r.sd("odd"));
    let e = r.ended().unwrap();
    assert!(e.contains("a:b?.txt"), "{e}");
    assert!(!r.sd("odd").exists() && !r.sd("odd.ava-part").exists());
    // A sparse file larger than the free space the test build reports (211 GB).
    std::fs::File::create(r.ps5("data/huge")).unwrap().set_len(300_000_000_000).unwrap();
    r.add(false, &r.ps5("data/huge"), &r.sd("huge"));
    let e = r.ended().unwrap();
    assert!(e.contains("Not enough space on the SD card"), "{e}");
    assert!(!r.sd("huge.ava-part").exists());
}

// ---- a second player

/// What the stand-in PS5's extra controllers were sent, a line each (test/fakeps5/src/table.c).
fn pad(r: &Rig) -> Vec<String> {
    std::fs::read_to_string(r.dir.join("state/pad")).unwrap_or_default().lines().map(String::from).collect()
}

fn seated(r: &Rig, no: u64) -> u8 {
    r.wait("a place", |e| match e {
        Event::Seat(n, SeatEvent::Seated(p)) if *n == no => Some(*p),
        Event::Seat(_, SeatEvent::Ended(Some(t))) => panic!("no place: {t}"),
        _ => None,
    })
}

fn seat_ended(r: &Rig, no: u64) -> Option<String> {
    r.wait("the place's end", |e| if let Event::Seat(n, SeatEvent::Ended(t)) = e { (*n == no).then(|| t.clone()) } else { None })
}

#[test]
fn a_second_player_gets_a_controller_plays_and_leaves() {
    let r = Rig::paired("seat");
    let bench = Bench::new(10_000, 60);
    let saved = r.c().inner.consoles().remove(0);
    let seat = r.c().seat(saved, true, bench.clone(), 1);
    assert_eq!(seated(&r, 1), 2);
    assert_eq!(seat.player(), 2);
    let feed = seat.feed();
    // Cross with the stick hard left and the right trigger half down.
    feed.push(ControllerState { buttons: button::CROSS, lx: -32768, r2: 128, ..Default::default() });
    // The release comes right behind it, as after a quick tap: the PS5 still sees both.
    feed.push(ControllerState::default());
    until("the press and its release", || {
        let p = pad(&r);
        let down = p.iter().position(|l| l == "pad 1 4200 0 128 128 128 0 128 0");
        down.is_some_and(|d| p[d + 1..].iter().any(|l| l == "pad 1 0 128 128 128 128 0 0 0"))
    });
    // The game shakes a controller as hard as its triggers are pressed: felt on the Switch.
    feed.push(ControllerState { l2: 40, r2: 200, ..Default::default() });
    until("the vibration", || bench.rumbles.lock().unwrap().contains(&(40, 200)));
    // A button that stays down stays down: the PS5's helper lets go of a controller it hears
    // nothing from for 400 ms.
    feed.push(ControllerState { buttons: button::CIRCLE, ..Default::default() });
    until("the held button", || pad(&r).last().is_some_and(|l| l == "pad 1 2000 128 128 128 128 0 0 0"));
    std::thread::sleep(Duration::from_millis(1300));
    assert_eq!(pad(&r).last().unwrap(), "pad 1 2000 128 128 128 128 0 0 0", "it was let go of");
    // Leaving takes the controller away at once.
    drop(seat);
    assert_eq!(seat_ended(&r, 1), None);
    until("the controller's end", || pad(&r).last().is_some_and(|l| l == "delete 1"));
    assert_eq!(bench.rumbles.lock().unwrap().last(), Some(&(0, 0)));
}

#[test]
fn a_second_player_comes_back_after_the_helper_was_gone() {
    let mut r = Rig::paired("seat-back");
    let saved = r.c().inner.consoles().remove(0);
    let seat = r.c().seat(saved, false, Bench::new(10_000, 60), 4);
    assert_eq!(seated(&r, 4), 2);
    r.stop();
    r.wait("the wait", |e| matches!(e, Event::Seat(4, SeatEvent::Waiting)).then_some(()));
    r.start();
    assert_eq!(seated(&r, 4), 2);
    seat.feed().push(ControllerState { buttons: button::DPAD_UP, ..Default::default() });
    until("the press on the new controller", || pad(&r).last().is_some_and(|l| l == "pad 1 10 128 128 128 128 0 0 0"));
}

#[test]
fn a_taken_place_gives_the_next_and_a_full_console_says_so() {
    let mut r = Rig::paired("seat-taken");
    r.stop();
    r.env.push(("FAKEPS5_PAD_TAKEN", "2".into()));
    r.start();
    let saved = r.c().inner.consoles().remove(0);
    let _seat = r.c().seat(saved, false, Bench::new(10_000, 60), 1);
    assert_eq!(seated(&r, 1), 3);
}

#[test]
fn a_console_that_takes_no_buttons_is_named() {
    let mut r = Rig::paired("seat-refused");
    r.stop();
    r.env.push(("FAKEPS5_PAD_REFUSE", "1".into()));
    r.start();
    let saved = r.c().inner.consoles().remove(0);
    let seat = r.c().seat(saved, false, Bench::new(10_000, 60), 1);
    assert_eq!(seated(&r, 1), 2);
    let feed = seat.feed();
    for n in 0..200i16 {
        feed.push(ControllerState { lx: n * 100, ..Default::default() });
        std::thread::sleep(Duration::from_millis(5));
    }
    let said = seat_ended(&r, 1).expect("a reason");
    assert!(said.contains("takes no buttons") && said.contains("code"), "{said}");
}

#[test]
fn no_helper_means_no_second_player() {
    let mut r = Rig::paired("seat-none");
    let saved = r.c().inner.consoles().remove(0);
    r.stop();
    let _seat = r.c().seat(saved, false, Bench::new(10_000, 60), 1);
    let said = seat_ended(&r, 1).expect("a reason");
    assert!(said.contains("does not answer") && said.contains("Send the helper"), "{said}");
}

#[test]
fn a_second_player_needs_no_connection_of_the_apps() {
    // From the first screen the app is connected to no PS5: the seat has a session of its own.
    let r = Rig::paired("seat-alone");
    let saved = r.c().inner.consoles().remove(0);
    r.c().disconnect();
    std::thread::sleep(Duration::from_millis(300));
    let seat = r.c().seat(saved, false, Bench::new(10_000, 60), 1);
    assert_eq!(seated(&r, 1), 2);
    seat.feed().push(ControllerState { buttons: button::DPAD_DOWN, ..Default::default() });
    until("the press", || pad(&r).last().is_some_and(|l| l == "pad 1 40 128 128 128 128 0 0 0"));
    // And keeps it: nothing else of the app's takes the helper's one session away.
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(pad(&r).last().unwrap(), "pad 1 40 128 128 128 128 0 0 0");
    assert_eq!(pad(&r).iter().filter(|l| l.starts_with("add")).count(), 1);
}
