//! Player 2, 3 or 4 on the PS5: a controller that its helper makes there (the `vpad.*` calls
//! ps5upload's Play Rooms use). The Switch's buttons go to that controller; Remote Play's own
//! controller, which is Player 1's, is left alone.
//!
//! The rest of the app knows a [`Seat`] only: controller states go in ([`Feed::push`]), and
//! [`SeatEvent`]s come out. How the states travel is this file's business. Today that is one way,
//! straight to the helper of the PS5 ([`run`]). A Play Room that ps5upload hosts on a computer
//! would be a second way behind the same `Seat`: its states would go to the room's engine, which
//! owns the controllers there, and nothing outside this file would change.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ava1::session::Session;
use ava1::wire::Message;
use ava1::Ava1Error;
use serde_json::{json, Value};

use crate::client::{Console, Inner};
use crate::gen;
use crate::play::Machine;
use crate::rp_stream::pad_pace::PadPacer;
use crate::rp_stream::{button, ControllerState};

/// The players a guest can be: Player 1 is whoever plays at the PS5.
pub const FIRST: u8 = 2;
pub const LAST: u8 = 4;
/// The helper puts a controller at rest 400 ms after its last state or heartbeat.
const HEARTBEAT: Duration = Duration::from_millis(200);
/// Input that cannot get through in this long is not worth waiting for.
const CALL: Duration = Duration::from_secs(2);
/// How often the game's wish for vibration is read.
const OUTPUT_EVERY: Duration = Duration::from_millis(100);
/// States on their way at once: a slow link must not hold back the newest one.
const WINDOW: usize = 4;
/// As many as the pacer keeps.
const MOST_QUEUED: usize = 8;
/// A link that dropped is tried again for this long before the seat is given up.
const COME_BACK: Duration = Duration::from_secs(30);

/// The helper's button bits (libScePad's), by Remote Play's.
const BUTTONS: [(u32, u32); 16] = [
    (button::CROSS, 0x4000),
    (button::CIRCLE, 0x2000),
    (button::SQUARE, 0x8000),
    (button::TRIANGLE, 0x1000),
    (button::DPAD_LEFT, 0x80),
    (button::DPAD_RIGHT, 0x20),
    (button::DPAD_UP, 0x10),
    (button::DPAD_DOWN, 0x40),
    (button::L1, 0x400),
    (button::R1, 0x800),
    (button::L3, 0x2),
    (button::R3, 0x4),
    (button::OPTIONS, 0x8),
    (button::SHARE, 0x1),
    (button::TOUCHPAD, 0x10_0000),
    (button::PS, 0x1_0000),
];
const L2: u32 = 0x100;
const R2: u32 = 0x200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeatEvent {
    /// What it is doing until the controller is there.
    Step(String),
    /// The controller is there (again): which player.
    Seated(u8),
    /// The way to the PS5 dropped; it is being found again.
    Waiting,
    /// Over; with a text when that was not the person's wish.
    Ended(Option<String>),
}

pub struct Shared {
    stop: AtomicBool,
    pacer: Mutex<PadPacer>,
    queued: AtomicUsize,
    wake: tokio::sync::Notify,
    player: AtomicU8,
    rumble: bool,
    machine: Arc<dyn Machine>,
    tell: Box<dyn Fn(SeatEvent) + Send + Sync>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where the buttons go while the Switch is a guest.
#[derive(Clone)]
pub struct Feed(Arc<Shared>);

impl Feed {
    /// One state of the controller, in order. It is paced like Remote Play's: the PS5 sees
    /// every press and every release.
    pub fn push(&self, s: ControllerState) {
        lock(&self.0.pacer).push(s);
        // Only this side adds and only the other takes away: a count that is off by one for a
        // moment costs a short wait at most.
        self.0.queued.store((self.0.queued.load(Relaxed) + 1).min(MOST_QUEUED), Relaxed);
        self.0.wake.notify_one();
    }
}

/// A place as Player 2, 3 or 4, kept until this is dropped.
pub struct Seat(Arc<Shared>);

impl Seat {
    /// The seat and what [`run`] needs to fill it.
    pub fn new(rumble: bool, machine: Arc<dyn Machine>, tell: impl Fn(SeatEvent) + Send + Sync + 'static) -> (Seat, Arc<Shared>) {
        let s = Arc::new(Shared {
            stop: AtomicBool::new(false),
            pacer: Mutex::new(PadPacer::new()),
            queued: AtomicUsize::new(0),
            wake: tokio::sync::Notify::new(),
            player: AtomicU8::new(0),
            rumble,
            machine,
            tell: Box::new(tell),
        });
        (Seat(s.clone()), s)
    }
    pub fn feed(&self) -> Feed {
        Feed(self.0.clone())
    }
    /// Which player, 0 until the controller is there.
    pub fn player(&self) -> u8 {
        self.0.player.load(Relaxed)
    }
    pub fn leave(&self) {
        self.0.stop.store(true, Relaxed);
        self.0.wake.notify_one();
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.leave();
    }
}

// ---- what goes to the helper

/// Remote Play's state as the helper's `vpad.state`.
pub fn body(slot: u8, token: &str, seq: u64, s: &ControllerState) -> Value {
    let mut buttons = BUTTONS.iter().filter(|(rp, _)| s.buttons & rp != 0).fold(0, |n, (_, pad)| n | pad);
    // A DualSense sets these while its triggers are pressed at all; some games read only them.
    if s.l2 > 0 {
        buttons |= L2;
    }
    if s.r2 > 0 {
        buttons |= R2;
    }
    let stick = |v: i16| (i32::from(v) + 32768) >> 8;
    let mut v = json!({
        "slot": slot, "token": token, "seq": seq, "buttons": buttons,
        "lx": stick(s.lx), "ly": stick(s.ly), "rx": stick(s.rx), "ry": stick(s.ry), "l2": s.l2, "r2": s.r2,
    });
    if let Some([x, y]) = s.touch {
        // Remote Play's touchpad is 1920 x 942, the helper's 1920 x 1080.
        v["touch"] = json!([{"id": 0, "x": x.min(1919), "y": (u32::from(y) * 1080 / 942).min(1079)}]);
    }
    if let Some(m) = s.motion {
        // mrad/s and thousandths of g there; rad/s and g here. The axes are the controller's in both.
        v["gyro"] = json!(m.gyro.map(|g| g as f32 / 1000.0));
        v["accel"] = json!(m.accel.map(|a| a as f32 / 1000.0));
    }
    v
}

/// Why a call did not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Trouble {
    /// The way to the helper: dropped, or no answer in time.
    Link(String),
    /// The helper has no such call.
    Old,
    /// The helper's refusal: its word, and the PS5's code when it has one.
    Said(String, Option<i64>),
}

fn refusal(text: &str, status: u16) -> Trouble {
    let text = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        if let Some(err) = v["err"].as_str() {
            return Trouble::Said(err.to_string(), v["code"].as_i64());
        }
    }
    if !text.is_empty() && text.len() <= 64 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Trouble::Said(text.to_string(), None);
    }
    Trouble::Said(format!("status {status}"), None)
}

async fn call(link: &Session, method: u16, body: &Value, within: Duration) -> Result<Value, Trouble> {
    let text = serde_json::to_vec(body).unwrap_or_default();
    match link.rpc_within(method, &crate::client::mgmt(&text), within).await {
        Ok(r) if r.status == gen::STATUS_OK => {
            let t = gen::MgmtText::decode(&r.body).map_err(|e| Trouble::Link(e.to_string()))?;
            let v: Value = serde_json::from_slice(&t.body).map_err(|e| Trouble::Link(format!("an answer that is no JSON ({e})")))?;
            if v["ok"] == json!(false) {
                return Err(refusal(&String::from_utf8_lossy(&t.body), 0));
            }
            Ok(v)
        }
        Ok(r) if r.status == gen::ERR_UNKNOWN_METHOD => Err(Trouble::Old),
        Ok(r) => Err(refusal(&String::from_utf8_lossy(&r.body), r.status)),
        Err(e) => Err(Trouble::Link(e.to_string())),
    }
}

/// What the person reads when the PS5 gives no controller.
fn words(t: &Trouble) -> String {
    match t {
        Trouble::Old => "The helper on the PS5 is too old for a second player. Send the helper again: on the first screen, press X on the PS5 and choose “Send the helper”.".into(),
        Trouble::Link(e) => format!("The PS5's helper stopped answering ({e})."),
        Trouble::Said(err, code) => {
            let code = code.map_or(String::new(), |c| format!(" (code {c})"));
            match err.as_str() {
                "vpad_busy" => "Players 2, 3 and 4 are all taken on this PS5.".into(),
                "vpad_unsupported" => "This PS5's system software gives its helper no way to add a controller.".into(),
                "vpad_no_user" => "Nobody is signed in on the PS5. Sign in a user there, then join again.".into(),
                "vpad_stopping" => "The helper on the PS5 is stopping. Send it again, then join again.".into(),
                "vpad_failed" => format!("The PS5 refused to add a controller{code}."),
                e => format!("The PS5's helper refused the controller ({e}{code})."),
            }
        }
    }
}

/// This Switch's own name for its seat: the same one gets its controller back after a
/// reconnect, and nobody else can take it.
fn token(dir: &Path) -> String {
    let file = dir.join("player-token");
    if let Ok(t) = std::fs::read_to_string(&file) {
        let t = t.trim();
        if t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
            return t.to_ascii_lowercase();
        }
    }
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        // No randomness: the clock still tells two Switches apart.
        b = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos()) | 1).to_le_bytes();
    }
    let t = ava1::hex::encode(&b);
    let _ = std::fs::write(&file, &t);
    t
}

/// The first free place from `want` on (the one held before, after a reconnect).
async fn open(link: &Session, token: &str, want: u8) -> Result<u8, Trouble> {
    let mut order: Vec<u8> = (FIRST..=LAST).collect();
    order.sort_by_key(|s| *s != want);
    for slot in order {
        match call(link, gen::METHOD_VPAD_OPEN, &json!({"slot": slot, "token": token}), CALL * 2).await {
            Ok(v) => {
                crate::sys::log(&format!("player {slot}: the PS5 made the controller ({})", if v["resumed"] == json!(true) { "the one from before" } else { "a new one" }));
                return Ok(slot);
            }
            Err(Trouble::Said(e, _)) if e == "vpad_busy" => continue,
            Err(t) => return Err(t),
        }
    }
    Err(Trouble::Said("vpad_busy".into(), None))
}

/// How a stretch with one connection ended.
enum Over {
    Left,
    Lost(String),
    /// The helper no longer has the controller: asked for again.
    Reopen,
    Refused(String),
}

/// What the calls on their way share with the loop that sent them.
#[derive(Default)]
struct Flying {
    count: AtomicUsize,
    over: Mutex<Option<Over>>,
    taken: AtomicU32,
    refused: AtomicU32,
    output: AtomicBool,
    no_output: AtomicBool,
    motors: Mutex<(u8, u8)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    State,
    Beat,
    Output,
}

fn fire(s: &Arc<Shared>, fly: &Arc<Flying>, link: &Arc<Session>, kind: Kind, method: u16, body: Value) {
    let (s, fly, link) = (s.clone(), fly.clone(), link.clone());
    if kind == Kind::Output {
        fly.output.store(true, Relaxed);
    } else {
        fly.count.fetch_add(1, Relaxed);
    }
    tokio::spawn(async move {
        let r = call(&link, method, &body, CALL).await;
        let end = |o: Over| {
            let mut over = lock(&fly.over);
            if over.is_none() {
                *over = Some(o);
            }
        };
        match (kind, r) {
            (Kind::Output, Ok(v)) => {
                let m = (v["motors"][0].as_u64().unwrap_or(0) as u8, v["motors"][1].as_u64().unwrap_or(0) as u8);
                let mut last = lock(&fly.motors);
                if *last != m {
                    *last = m;
                    s.machine.rumble(m.0, m.1);
                }
            }
            // The game's wishes are a comfort: without them the buttons still work.
            (Kind::Output, Err(Trouble::Link(_))) => {}
            (Kind::Output, Err(_)) => fly.no_output.store(true, Relaxed),
            (Kind::State, Ok(_)) => {
                fly.taken.fetch_add(1, Relaxed);
            }
            (_, Ok(_)) => {}
            (_, Err(Trouble::Link(e))) => end(Over::Lost(e)),
            (_, Err(Trouble::Said(e, _))) if e == "vpad_not_open" || e == "vpad_not_owner" => end(Over::Reopen),
            (Kind::State, Err(Trouble::Said(e, code))) if e == "vpad_failed" => {
                // The controller is there but the PS5 takes nothing from it: a system software
                // whose controllers are laid out differently. Said once it is sure.
                if fly.refused.fetch_add(1, Relaxed) >= 30 && fly.taken.load(Relaxed) == 0 {
                    end(Over::Refused(format!("The PS5 added the controller but takes no buttons from it{}. Its system software may not support a second player this way.", code.map_or(String::new(), |c| format!(" (code {c})")))));
                }
            }
            (_, Err(t)) => crate::sys::log(&format!("player: a call was refused: {t:?}")),
        }
        if kind == Kind::Output {
            fly.output.store(false, Relaxed);
        } else {
            fly.count.fetch_sub(1, Relaxed);
        }
        s.wake.notify_one();
    });
}

async fn serve(s: &Arc<Shared>, link: &Arc<Session>, slot: u8, token: &str) -> Over {
    let fly = Arc::new(Flying::default());
    let mut seq = 0u64;
    let mut sent = Instant::now();
    let mut asked = Instant::now();
    let over = loop {
        if s.stop.load(Relaxed) {
            break Over::Left;
        }
        if let Some(o) = lock(&fly.over).take() {
            break o;
        }
        if link.is_closed() {
            break Over::Lost(link.closed().await);
        }
        let now = Instant::now();
        while fly.count.load(Relaxed) < WINDOW {
            let Some(st) = lock(&s.pacer).next(now) else { break };
            s.queued.store(s.queued.load(Relaxed).saturating_sub(1), Relaxed);
            seq += 1;
            fire(s, &fly, link, Kind::State, gen::METHOD_VPAD_STATE, body(slot, token, seq, &st));
            sent = now;
        }
        if now.duration_since(sent) >= HEARTBEAT && fly.count.load(Relaxed) < WINDOW {
            // "live": whatever is held stays held.
            fire(s, &fly, link, Kind::Beat, gen::METHOD_VPAD_HB, json!({"slot": slot, "token": token, "live": true}));
            sent = now;
        }
        if s.rumble && now.duration_since(asked) >= OUTPUT_EVERY && !fly.output.load(Relaxed) && !fly.no_output.load(Relaxed) {
            fire(s, &fly, link, Kind::Output, gen::METHOD_VPAD_OUTPUT, json!({"slot": slot}));
            asked = now;
        }
        // A state that is waiting out a press comes due within milliseconds; nothing waiting,
        // the next thing to do is the heartbeat or the game's wishes.
        let wait = if s.queued.load(Relaxed) > 0 { Duration::from_millis(4) } else { Duration::from_millis(50) };
        let _ = tokio::time::timeout(wait, s.wake.notified()).await;
    };
    if std::mem::take(&mut *lock(&fly.motors)) != (0, 0) {
        s.machine.rumble(0, 0);
    }
    over
}

/// Counts the seats being served, for the app's closing.
struct Counted(Arc<Inner>);
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.seats.fetch_sub(1, Relaxed);
    }
}

/// Why there is no way to the helper.
enum Start {
    /// Worth another try.
    Down(String),
    /// Not without the person: what to tell them.
    Final(String),
}

const UNKNOWN: &str = "The PS5's helper does not know this Switch yet. Connect to it once: choose the PS5 on the first screen, then “Files, transfers and settings”.";

/// The way to the helper of the PS5 at `c`. The helper keeps one session for each device, and a
/// new one ends the one before: so while the app is connected to this PS5, the seat shares its
/// session (calls on it do not wait for one another), and only otherwise has one of its own.
async fn link(i: &Arc<Inner>, c: &Console) -> Result<Arc<Session>, Start> {
    if i.target().is_some_and(|t| t.host == c.host) {
        return i.session().await.map_err(|f| if f.status == gen::ERR_NOT_PAIRED { Start::Final(UNKNOWN.into()) } else { Start::Down(f.text()) });
    }
    match i.dial(c).await {
        Ok(l) if !l.pairing_pending() => Ok(Arc::new(l)),
        Ok(_) => Err(Start::Final(UNKNOWN.into())),
        Err(Ava1Error::WrongPeer) => Err(Start::Final("Another console answers at this PS5's address. Connect to it again from the first screen.".into())),
        Err(e) => Err(Start::Down(e.to_string())),
    }
}

/// Whether to stop trying to reach the helper, and what to say then: at the start it is told at
/// once; a seat that was held is tried for a while.
fn gone(slot: u8, down: Option<Instant>, e: &str, tries: u32) -> Option<String> {
    if slot == 0 {
        return (tries >= 2).then(|| format!("The helper on the PS5 does not answer ({e}). A second player needs it: on the first screen, press X on the PS5 and choose “Send the helper”."));
    }
    down.is_some_and(|t| t.elapsed() > COME_BACK).then(|| "The way to the PS5's helper dropped and did not come back.".to_string())
}

/// Takes a place on the PS5 at `c` and keeps it until the seat is left.
pub async fn run(i: Arc<Inner>, s: Arc<Shared>, c: Console) {
    i.seats.fetch_add(1, Relaxed);
    let _counted = Counted(i.clone());
    let token = token(&i.cfg.dir);
    let nap = |ms: u64| {
        let s = s.clone();
        async move {
            let _ = tokio::time::timeout(Duration::from_millis(ms), s.wake.notified()).await;
        }
    };
    let mut slot = 0u8;
    // Since when the way to the PS5 has been down, and how often it was tried at the start.
    let mut down: Option<Instant> = None;
    let mut tries = 0;
    let mut reopened = 0;
    let why = loop {
        if s.stop.load(Relaxed) {
            break None;
        }
        if slot == 0 {
            (s.tell)(SeatEvent::Step("Asking the PS5's helper".into()));
        }
        let link = match link(&i, &c).await {
            Ok(l) => l,
            Err(Start::Final(text)) => break Some(text),
            Err(Start::Down(e)) => {
                tries += 1;
                if let Some(text) = gone(slot, down, &e, tries) {
                    break Some(text);
                }
                nap(1000).await;
                continue;
            }
        };
        match open(&link, &token, slot).await {
            Ok(n) => {
                slot = n;
                down = None;
                s.player.store(n, Relaxed);
                (s.tell)(SeatEvent::Seated(n));
            }
            Err(Trouble::Link(e)) => {
                tries += 1;
                if let Some(text) = gone(slot, down, &e, tries) {
                    break Some(text);
                }
                nap(1000).await;
                continue;
            }
            Err(t) => {
                crate::sys::log(&format!("player: no controller: {t:?}"));
                break Some(words(&t));
            }
        }
        let over = serve(&s, &link, slot, &token).await;
        match over {
            Over::Left => {
                // At rest and gone at once, not after the helper's 90 seconds.
                let _ = call(&link, gen::METHOD_VPAD_CLOSE, &json!({"slot": slot, "token": token}), Duration::from_secs(1)).await;
                crate::sys::log(&format!("player {slot}: left"));
                break None;
            }
            Over::Refused(text) => {
                let _ = call(&link, gen::METHOD_VPAD_CLOSE, &json!({"slot": slot, "token": token}), Duration::from_secs(1)).await;
                break Some(text);
            }
            Over::Reopen => {
                reopened += 1;
                crate::sys::log(&format!("player {slot}: the helper no longer has the controller; asking again"));
                if reopened > 5 {
                    break Some("The PS5 keeps taking the controller away.".into());
                }
            }
            Over::Lost(e) => {
                crate::sys::log(&format!("player {slot}: the way to the helper dropped ({e}); connecting again"));
                down.get_or_insert_with(Instant::now);
                (s.tell)(SeatEvent::Waiting);
                nap(500).await;
            }
        }
    };
    s.player.store(0, Relaxed);
    (s.tell)(SeatEvent::Ended(why));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rp_stream::feedback::MotionSample;

    #[test]
    fn a_state_reads_as_the_helper_wants_it() {
        let s = ControllerState { buttons: button::CROSS | button::DPAD_UP | button::PS, l2: 9, lx: -32768, ly: 32767, ..Default::default() };
        let v = body(2, "00112233445566778899aabbccddeeff", 7, &s);
        assert_eq!(v["buttons"], json!(0x4000 | 0x10 | 0x1_0000 | L2));
        assert_eq!((v["lx"].as_i64(), v["ly"].as_i64(), v["rx"].as_i64(), v["ry"].as_i64()), (Some(0), Some(255), Some(128), Some(128)));
        assert_eq!((v["slot"].as_i64(), v["seq"].as_i64(), v["l2"].as_i64(), v["r2"].as_i64()), (Some(2), Some(7), Some(9), Some(0)));
        // At rest nothing says "touch" or "gyro": the helper fills those in.
        assert!(v.get("touch").is_none() && v.get("gyro").is_none());
    }

    #[test]
    fn a_finger_and_a_tilt_go_along() {
        let s = ControllerState { touch: Some([1919, 941]), motion: Some(MotionSample { gyro: [1500, 0, -250], accel: [0, 1000, 0], t: 0 }), ..Default::default() };
        let v = body(3, "t", 1, &s);
        assert_eq!(v["touch"], json!([{"id": 0, "x": 1919, "y": 1078}]));
        assert_eq!(v["gyro"], json!([1.5, 0.0, -0.25]));
        assert_eq!(v["accel"], json!([0.0, 1.0, 0.0]));
    }

    #[test]
    fn refusals_are_read_whichever_way_they_come() {
        assert_eq!(refusal(r#"{"ok":false,"err":"vpad_failed","code":-22}"#, 13), Trouble::Said("vpad_failed".into(), Some(-22)));
        assert_eq!(refusal("vpad_busy", 9), Trouble::Said("vpad_busy".into(), None));
        assert_eq!(refusal("something went wrong, sorry", 5), Trouble::Said("status 5".into(), None));
        assert!(words(&Trouble::Said("vpad_busy".into(), None)).contains("all taken"));
        assert!(words(&Trouble::Old).contains("too old"));
    }
}
