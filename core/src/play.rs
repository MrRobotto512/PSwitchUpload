//! Remote Play on the Switch: runs ps5upload's stream engine (`rp_stream`) and stands between it
//! and the Switch's decoder, speakers and controllers (`shim/video.c`, `shim/audio.c`, `shim/pad.c`).
//!
//! Threads: the engine (network and controller), the decoder, the sound. The drawing thread only
//! shows the newest decoded picture.
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::app::key;
use crate::rp_regist::PairResult;
use crate::rp_session::SessionCreds;
use crate::rp_stream::feedback::{MotionSample, TOUCHPAD_H, TOUCHPAD_W};
use crate::rp_stream::refs::{Chain, Verdict};
use crate::rp_stream::{self, button, guard, AudioHeader, Codec, ControllerState, LiveStats, Passcode, Progress, StreamConfig, StreamSink};

// ---- what is kept on the SD card

/// What the PS5 is asked to send. In the dock the Switch has settings of its own for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub p1080: bool,
    pub fps30: bool,
    pub mbps: u32,
    pub hevc: bool,
    /// Smaller than 720p: 1 is 540p, 2 is 360p. Versions before 0.6.0 do not know it and read
    /// 720p.
    pub small: u8,
}

impl Default for Video {
    fn default() -> Self {
        Video { p1080: false, fps30: false, mbps: 10, hevc: false, small: 0 }
    }
}

/// The pictures a PS5 sends, by their lines.
pub const LINES: [u32; 4] = [360, 540, 720, 1080];

impl Video {
    /// For a TV, until the person changes it.
    pub fn docked() -> Self {
        Video { p1080: true, fps30: false, mbps: 20, hevc: true, small: 0 }
    }

    /// Through Tailscale, until the person changes it: a picture that gets through an ordinary
    /// connection away from home whole, which matters more there than its size.
    pub fn away() -> Self {
        Video { p1080: false, fps30: false, mbps: 4, hevc: true, small: 1 }
    }

    pub fn lines(&self) -> u32 {
        match (self.p1080, self.small) {
            (true, _) => 1080,
            (_, 1) => 540,
            (_, 2) => 360,
            _ => 720,
        }
    }

    pub fn set_lines(&mut self, lines: u32) {
        (self.p1080, self.small) = match lines {
            1080 => (true, 0),
            540 => (false, 1),
            360 => (false, 2),
            _ => (false, 0),
        };
    }

    /// As the settings and the game's menu name it: "540p at 4 Mbps".
    pub fn words(&self) -> String {
        format!("{}p at {} Mbps", self.lines(), self.mbps)
    }

    pub fn stream(&self) -> StreamConfig {
        let (width, height) = match self.lines() {
            1080 => (1920, 1080),
            540 => (960, 540),
            360 => (640, 360),
            _ => (1280, 720),
        };
        StreamConfig {
            width,
            height,
            fps: if self.fps30 { 30 } else { 60 },
            bitrate_kbps: self.mbps.clamp(1, 50) * 1000,
            codec: if self.hevc { Codec::H265 } else { Codec::H264 },
            wake: true,
            mic: false,
            dualsense: false,
            keyboard: false,
        }
    }
}

/// Whose picture settings: the Switch in the hands, in the dock, or anywhere when the PS5 is
/// reached through Tailscale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    Handheld,
    Docked,
    Away,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// In the hands, as `Saved` keeps it; beside the others in the file, where version 0.2.0 had it.
    #[serde(flatten)]
    pub video: Video,
    /// A is Cross and B is Circle, instead of each button by its place.
    pub by_label: bool,
    pub rumble: bool,
    pub motion: bool,
    pub stats: bool,
    /// Copies every picture instead of showing the decoder's memory.
    pub compatible: bool,
    /// A picture smaller than the screen is enlarged along its edges, not just stretched.
    pub sharp: bool,
    /// And its edges sharpened beyond that: 1 some, 2 more. Version 0.6.0 does not know it.
    pub sharpen: u8,
    /// After lost data the last whole picture stays until the next whole one, instead of the
    /// smeared ones in between.
    pub hold: bool,
}

pub const RATES: [u32; 10] = [2, 3, 4, 5, 6, 8, 10, 15, 20, 30];

impl Default for Settings {
    fn default() -> Self {
        Settings { video: Video::default(), by_label: false, rumble: true, motion: true, stats: false, compatible: false, sharp: true, sharpen: 0, hold: true }
    }
}

impl Settings {
    /// What the Switch's side is told (`Machine::sharp`).
    pub fn sharp_level(&self) -> u8 {
        if self.sharp { 1 + self.sharpen.min(2) } else { 0 }
    }
    pub fn set_sharp_level(&mut self, level: u8) {
        (self.sharp, self.sharpen) = (level > 0, level.saturating_sub(1).min(2));
    }
    fn stream(&self) -> StreamConfig {
        self.video.stream()
    }
}

/// What the PS5 gave this Switch when it was paired for Remote Play.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    pub host: String,
    pub name: String,
    pub mac: String,
    pub(crate) regist_key: String,
    pub(crate) rp_key: String,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Keys({})", self.host)
    }
}

impl Keys {
    pub fn new(host: &str, p: PairResult) -> Self {
        Keys { host: host.into(), name: p.nickname, mac: p.mac.to_ascii_uppercase(), regist_key: p.regist_key, rp_key: p.rp_key }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub settings: Settings,
    pub docked: Video,
    /// Through Tailscale, in the hands or in the dock.
    pub away: Video,
    pub consoles: Vec<Keys>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { settings: Settings::default(), docked: Video::docked(), away: Video::away(), consoles: Vec::new() }
    }
}

impl Saved {
    pub fn video_for(&self, f: For) -> &Video {
        match f {
            For::Handheld => &self.settings.video,
            For::Docked => &self.docked,
            For::Away => &self.away,
        }
    }
    pub fn video_for_mut(&mut self, f: For) -> &mut Video {
        match f {
            For::Handheld => &mut self.settings.video,
            For::Docked => &mut self.docked,
            For::Away => &mut self.away,
        }
    }
    pub fn video(&self, docked: bool) -> &Video {
        if docked { &self.docked } else { &self.settings.video }
    }
    pub fn video_mut(&mut self, docked: bool) -> &mut Video {
        if docked { &mut self.docked } else { &mut self.settings.video }
    }
    /// The settings for a session that starts now.
    pub fn now(&self, docked: bool) -> Settings {
        Settings { video: self.video(docked).clone(), ..self.settings.clone() }
    }
    fn file(dir: &Path) -> PathBuf {
        dir.join("remoteplay.json")
    }
    pub fn load(dir: &Path) -> Self {
        crate::client::read_json(&Self::file(dir)).unwrap_or_default()
    }
    pub fn save(&self, dir: &Path) {
        if let Err(e) = crate::client::write_json(&Self::file(dir), self) {
            crate::sys::log(&format!("saving the Remote Play settings: {e}"));
        }
    }
    pub fn keys(&self, host: &str) -> Option<&Keys> {
        self.consoles.iter().find(|k| k.host == host)
    }
    pub fn put(&mut self, k: Keys) {
        self.consoles.retain(|o| o.host != k.host && (k.mac.is_empty() || o.mac != k.mac));
        self.consoles.push(k);
    }
    /// The console with network id `mac` answers at `host` now (routers hand out new addresses):
    /// where it was before.
    pub fn moved(&mut self, mac: &str, host: &str) -> Option<String> {
        let i = self.consoles.iter().position(|k| !mac.is_empty() && k.mac.eq_ignore_ascii_case(mac) && k.host != host)?;
        let k = self.consoles.remove(i);
        self.put(Keys { host: host.into(), ..k.clone() });
        Some(k.host)
    }
}

// ---- the Switch's side

/// The controllers and the touchscreen, as `ps5nx_pad_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Pad {
    /// `app::key` bits (the directions are the + pad's only), and the sticks pressed.
    pub buttons: u32,
    /// Right and up positive.
    pub lx: i32,
    pub ly: i32,
    pub rx: i32,
    pub ry: i32,
    /// Fingers on the screen; the first one, in 1280 x 720.
    pub touches: u32,
    pub tx: i32,
    pub ty: i32,
    /// Turns per second and g, in the Switch's axes; `motion` says whether there is a sensor.
    pub motion: u32,
    pub gyro: [f32; 3],
    pub accel: [f32; 3],
}
pub const LSTICK: u32 = 0x4000;
pub const RSTICK: u32 = 0x8000;

/// Where pictures and sound go, and where the buttons come from.
pub trait Machine: Send + Sync {
    /// A decoder for a picture of this size. False: there is none.
    fn video_open(&self, hevc: bool, w: u32, h: u32, compatible: bool) -> bool;
    /// How the next pictures are enlarged when they are smaller than the screen: 0 stretched,
    /// 1 along their edges, 2 sharpened as well, 3 sharpened more.
    fn sharp(&self, _level: u8) {}
    /// One access unit: how many pictures came out, or an error.
    fn video(&self, au: &[u8]) -> Result<u32, i32>;
    fn video_close(&self);
    fn audio_open(&self, rate: u32, channels: u32, frame: u32) -> bool;
    /// Plays one Opus packet, or fills in for a lost one.
    fn audio(&self, packet: Option<&[u8]>);
    /// How many frames are waiting to be heard.
    fn audio_queued(&self) -> u32;
    fn audio_close(&self);
    fn pad(&self) -> Pad;
    fn rumble(&self, strong: u8, weak: u8);
    /// This thread must not wait behind others.
    fn urgent(&self) {}
    /// A decoder for the pictures of a clip the PS5 recorded: VP9, else H.264. False: there is none.
    fn clip_open(&self, _vp9: bool, _w: u32, _h: u32) -> bool {
        false
    }
    /// A decoder that runs on the processor, for a clip's VP9 pictures of 10 bits a colour, which
    /// the Switch's video decoder does not take. It works on several pictures at once: how many
    /// it holds before the first comes out, or None when there is no such decoder. `hdr`: the
    /// pictures are made for an HDR screen (PQ) and are to be brought down to this one.
    fn clip_open_soft(&self, _w: u32, _h: u32, _hdr: bool) -> Option<u32> {
        None
    }
    /// Columns at the right and lines at the bottom of a clip's pictures that are not shown.
    fn clip_crop(&self, _right: u32, _bottom: u32) {}
    /// A clip's AAC sound, with the stream's own description; its packets then go to `audio`.
    fn clip_sound(&self, _rate: u32, _channels: u32, _config: &[u8]) -> bool {
        false
    }
}

// ---- the controller

/// − and + pressed together open the stream's menu, so each alone is held back a moment.
const TOGETHER_MS: u64 = 80;

#[derive(Default, PartialEq)]
enum Pair {
    #[default]
    Up,
    One(u64, u32),
    Through,
    Menu,
}

pub struct Mapper {
    by_label: bool,
    motion: bool,
    pair: Pair,
    /// The finger: where and when it came down, and where it is.
    finger: Option<([i32; 2], u64, [i32; 2])>,
    /// Nothing is passed on until every button is up.
    muted: bool,
    /// Buttons pressed from the menu: which, and until when.
    held: Option<(u32, u64)>,
    last: ControllerState,
    last_ms: u64,
}

impl Mapper {
    pub fn new(s: &Settings) -> Self {
        Mapper { by_label: s.by_label, motion: s.motion, pair: Pair::Up, finger: None, muted: true, held: None, last: ControllerState::default(), last_ms: 0 }
    }

    /// The states to send now, oldest first, and whether the menu was asked for.
    pub fn feed(&mut self, p: &Pad, ms: u64, us: u32, menu_open: bool, press: impl FnOnce() -> Option<(u32, u64)>) -> (Vec<ControllerState>, bool) {
        let mut out = Vec::new();
        let mut ask = false;
        if self.held.is_none() {
            self.held = press().map(|(b, len)| (b, ms + len));
        }
        if self.held.is_some_and(|(_, until)| ms >= until) {
            self.held = None;
        }
        let both = p.buttons & (key::PLUS | key::MINUS);
        if menu_open {
            self.muted = true;
        } else if self.muted && p.buttons == 0 && p.touches == 0 {
            self.muted = false;
        }
        let mut s = ControllerState::default();
        if self.muted {
            (self.pair, self.finger) = (Pair::Up, None);
        } else {
            s = self.sticks_and_buttons(p);
            let bits = |b: u32| if b & key::PLUS != 0 { button::OPTIONS } else { 0 } | if b & key::MINUS != 0 { button::TOUCHPAD } else { 0 };
            let two = both == key::PLUS | key::MINUS;
            match self.pair {
                Pair::Menu if both == 0 => self.pair = Pair::Up,
                Pair::Menu => {}
                _ if two => {
                    self.pair = Pair::Menu;
                    ask = true;
                }
                Pair::Up if both != 0 => self.pair = Pair::One(ms, both),
                Pair::One(_, b) if both == 0 => {
                    // A quick press: down and up again; the pacer makes it long enough.
                    out.push(ControllerState { buttons: s.buttons | bits(b), ..s });
                    self.pair = Pair::Up;
                }
                Pair::One(t, _) if ms >= t + TOGETHER_MS => self.pair = Pair::Through,
                Pair::Through if both == 0 => self.pair = Pair::Up,
                _ => {}
            }
            if self.pair == Pair::Through {
                s.buttons |= bits(both);
            }
            self.touch(p, ms, &mut s, &mut out);
        }
        if let Some((b, _)) = self.held {
            s.buttons |= b;
        }
        if self.motion && p.motion != 0 {
            let g = |v: f32| (v * std::f32::consts::TAU * 1000.0) as i32;
            let a = |v: f32| (v * 1000.0) as i32;
            s.motion = Some(MotionSample { gyro: [g(p.gyro[0]), g(p.gyro[2]), g(-p.gyro[1])], accel: [a(-p.accel[0]), a(-p.accel[2]), a(p.accel[1])], t: us });
        }
        // Movement alone goes out at 200 Hz at most; anything else at once.
        let still = |s: &ControllerState| ControllerState { motion: None, ..*s };
        if !out.is_empty() || still(&s) != still(&self.last) || (s.motion.is_some() && ms >= self.last_ms + 5) {
            for o in &mut out {
                o.motion = s.motion;
            }
            out.push(s);
            (self.last, self.last_ms) = (s, ms);
        }
        (out, ask)
    }

    fn sticks_and_buttons(&self, p: &Pad) -> ControllerState {
        let (a, b, x, y) = if self.by_label {
            (button::CROSS, button::CIRCLE, button::SQUARE, button::TRIANGLE)
        } else {
            (button::CIRCLE, button::CROSS, button::TRIANGLE, button::SQUARE)
        };
        let map = [
            (key::A, a), (key::B, b), (key::X, x), (key::Y, y), (key::L, button::L1), (key::R, button::R1),
            (key::UP, button::DPAD_UP), (key::DOWN, button::DPAD_DOWN), (key::LEFT, button::DPAD_LEFT), (key::RIGHT, button::DPAD_RIGHT),
            (LSTICK, button::L3), (RSTICK, button::R3),
        ];
        let v = |v: i32| v.clamp(-32767, 32767) as i16;
        let trigger = |k: u32| if p.buttons & k != 0 { 255 } else { 0 };
        ControllerState {
            buttons: map.iter().filter(|(k, _)| p.buttons & k != 0).fold(0, |n, (_, to)| n | to),
            l2: trigger(key::ZL),
            r2: trigger(key::ZR),
            lx: v(p.lx),
            ly: v(-p.ly),
            rx: v(p.rx),
            ry: v(-p.ry),
            ..Default::default()
        }
    }

    /// The touchscreen is the touchpad; a short tap clicks it there.
    fn touch(&mut self, p: &Pad, ms: u64, s: &mut ControllerState, out: &mut Vec<ControllerState>) {
        let place = |[x, y]: [i32; 2]| {
            let f = |v: i32, from: i32, to: u16| (v.clamp(0, from - 1) * i32::from(to) / from) as u16;
            [f(x, 1280, TOUCHPAD_W), f(y, 720, TOUCHPAD_H)]
        };
        if p.touches > 0 {
            let at = [p.tx, p.ty];
            let (from, since, _) = self.finger.unwrap_or((at, ms, at));
            self.finger = Some((from, since, at));
            s.touch = Some(place(at));
        } else if let Some((from, since, at)) = self.finger.take() {
            let moved = (from[0] - at[0]).abs().max((from[1] - at[1]).abs());
            if ms < since + 250 && moved < 24 {
                out.push(ControllerState { buttons: s.buttons | button::TOUCHPAD, touch: Some(place(at)), ..*s });
            }
        }
    }
}

// ---- sound

/// Puts sound frames in order and evens out how they arrive.
#[derive(Default)]
pub struct Jitter {
    buf: BTreeMap<i64, Vec<u8>>,
    /// The next frame to be heard, once enough are here.
    next: Option<i64>,
    newest: i64,
    dry: u32,
}

#[derive(Debug, PartialEq)]
pub enum Sound {
    Frame(Vec<u8>),
    Lost,
    Nothing,
}

impl Jitter {
    /// Frames kept before anything is heard.
    const START: usize = 3;
    /// Further behind than this, the oldest are skipped.
    const MOST: i64 = 10;

    pub fn push(&mut self, idx: u16, data: Vec<u8>) {
        let full = if self.buf.is_empty() && self.next.is_none() {
            i64::from(idx) + 0x10000
        } else {
            self.newest + i64::from(idx.wrapping_sub(self.newest as u16) as i16)
        };
        if self.next.is_some_and(|n| full < n) {
            return;
        }
        self.newest = self.newest.max(full);
        if self.buf.is_empty() && self.next.is_none() {
            self.newest = full;
        }
        self.buf.insert(full, data);
    }

    pub fn pull(&mut self) -> Sound {
        let Some(mut next) = self.next else {
            if self.buf.len() < Self::START {
                return Sound::Nothing;
            }
            self.next = self.buf.keys().next().copied();
            self.dry = 0;
            return self.pull();
        };
        if self.newest - next > Self::MOST {
            next = self.newest - Self::START as i64;
            self.buf = self.buf.split_off(&next);
        }
        if let Some(d) = self.buf.remove(&next) {
            (self.next, self.dry) = (Some(next + 1), 0);
            return Sound::Frame(d);
        }
        if !self.buf.is_empty() {
            self.next = Some(next + 1);
            return Sound::Lost;
        }
        // Late rather than lost: fill in for a moment, then start over.
        self.next = Some(next);
        self.dry += 1;
        if self.dry > 3 {
            self.next = None;
            return Sound::Nothing;
        }
        Sound::Lost
    }
}

// ---- one stream

#[derive(Debug, Clone)]
pub enum PlayEvent {
    /// What it is doing until the picture comes.
    Step(String),
    /// The PS5 asks for its user's passcode; `true`: the last one was wrong.
    Passcode(bool),
    /// The PS5 is reached through Tailscale: this session asks for the away settings.
    Away,
    /// The first picture is ready.
    Picture,
    Stats(String),
    /// It is over; with a text when it was not the person's wish.
    Ended(Option<String>),
}

/// Pictures waiting for the decoder: more means it cannot keep up.
const MOST_QUEUED: usize = 5;
/// How long a start through Tailscale waits for the two devices to find each other directly.
const DIRECT_WAIT: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Pictures {
    open: Option<(Vec<u8>, u32, u32)>,
    units: VecDeque<Vec<u8>>,
}

struct Shared {
    set: Settings,
    /// What is asked for instead of `set.video` when the PS5 is reached through Tailscale.
    away: Video,
    /// The stream is H.265: settled when the session knows its way to the PS5.
    hevc: AtomicBool,
    machine: Arc<dyn Machine>,
    tell: Box<dyn Fn(PlayEvent) + Send + Sync>,
    stop: AtomicBool,
    /// The engine is done: the decoder and the sound end.
    over: AtomicBool,
    menu: AtomicBool,
    menu_asked: AtomicBool,
    want_key: AtomicBool,
    video: Mutex<Pictures>,
    video_came: Condvar,
    sound: Mutex<(Jitter, Option<AudioHeader>)>,
    press: Mutex<VecDeque<(u32, u64)>>,
    /// Set: the buttons go to this place as Player 2 to 4, not to Remote Play's controller.
    seat: Mutex<Option<crate::guest::Feed>>,
    passcode: Mutex<Option<Passcode>>,
    /// Pictures decoded, and skipped because the decoder was behind.
    shown: AtomicU64,
    skipped: AtomicU64,
    decode_us: AtomicU32,
    failed: Mutex<Option<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Play {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Play {
    fn shared(set: Settings, away: Video, machine: Arc<dyn Machine>, tell: impl Fn(PlayEvent) + Send + Sync + 'static) -> Arc<Shared> {
        Arc::new(Shared {
            hevc: AtomicBool::new(set.video.hevc),
            set,
            away,
            machine,
            tell: Box::new(tell),
            stop: AtomicBool::new(false),
            over: AtomicBool::new(false),
            menu: AtomicBool::new(false),
            menu_asked: AtomicBool::new(false),
            want_key: AtomicBool::new(false),
            video: Mutex::default(),
            video_came: Condvar::new(),
            sound: Mutex::default(),
            press: Mutex::default(),
            seat: Mutex::default(),
            passcode: Mutex::default(),
            shown: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            decode_us: AtomicU32::new(0),
            failed: Mutex::default(),
        })
    }

    /// `away`: what to ask for instead of `set.video` when the PS5 turns out to be reached
    /// through Tailscale.
    pub fn start(keys: &Keys, set: Settings, away: Video, machine: Arc<dyn Machine>, tell: impl Fn(PlayEvent) + Send + Sync + 'static) -> Result<Play, String> {
        let creds = SessionCreds::from_hex(&keys.regist_key, &keys.rp_key).map_err(|_| "The saved keys for this PS5 are damaged. Connect to it and choose “Pair again” under Play.".to_string())?;
        let shared = Self::shared(set, away, machine, tell);
        let (s, host) = (shared.clone(), keys.host.clone());
        let counted = Counted::new();
        let thread = spawn("rp-stream", move || {
            let _counted = counted;
            run(&s, &host, &creds)
        }).map_err(|e| format!("The Switch could not start another thread ({e})."))?;
        Ok(Play { shared, thread: Some(thread) })
    }

    /// The controller alone, with no picture and no sound: for a guest who looks at the TV.
    /// The buttons go to `seat`; − and + together still ask for the menu.
    pub fn solo(set: Settings, machine: Arc<dyn Machine>, seat: crate::guest::Feed, tell: impl Fn(PlayEvent) + Send + Sync + 'static) -> Result<Play, String> {
        let shared = Self::shared(set, Video::away(), machine, tell);
        *lock(&shared.seat) = Some(seat);
        let s = shared.clone();
        let counted = Counted::new();
        let thread = spawn("pad-only", move || {
            let _counted = counted;
            hands(&s)
        }).map_err(|e| format!("The Switch could not start another thread ({e})."))?;
        Ok(Play { shared, thread: Some(thread) })
    }

    /// From now on the buttons go to this place as Player 2 to 4; `None`: to Remote Play's own
    /// controller again, which is Player 1's.
    pub fn seat(&self, seat: Option<crate::guest::Feed>) {
        *lock(&self.shared.seat) = seat;
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Relaxed);
    }
    /// While the menu is open the PS5 gets no buttons.
    pub fn menu(&self, open: bool) {
        self.shared.menu.store(open, Relaxed);
    }
    pub fn menu_asked(&self) -> bool {
        self.shared.menu_asked.swap(false, Relaxed)
    }
    /// Presses a button for the person.
    pub fn press(&self, b: u32, ms: u64) {
        lock(&self.shared.press).push_back((b, ms));
    }
    /// `None`: they closed the keyboard.
    pub fn passcode(&self, p: Option<String>) {
        *lock(&self.shared.passcode) = Some(match p {
            Some(p) if rp_stream::valid_passcode(&p) => Passcode::Digits(p),
            _ => Passcode::Cancel,
        });
    }
}

/// How many of Remote Play's own threads are running, the ones given up included.
static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Counted;
impl Counted {
    fn new() -> Self {
        RUNNING.fetch_add(1, Relaxed);
        Counted
    }
}
impl Drop for Counted {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Relaxed);
    }
}

/// Whether every thread of Remote Play has ended, waiting up to `wait` for it.
pub fn all_ended(wait: Duration) -> bool {
    let until = Instant::now() + wait;
    while RUNNING.load(Relaxed) > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    RUNNING.load(Relaxed) == 0
}

impl Play {
    /// Stops it without waiting for its thread, which ends by itself.
    pub fn leave(&mut self) {
        self.stop();
        self.thread = None;
    }

    /// Stops it and waits for its threads, but not for long: one that is in the middle of
    /// asking a PS5 that does not answer ends by itself later. `false`: it is still there.
    pub fn end(&mut self) -> bool {
        self.stop();
        let Some(t) = self.thread.take() else { return true };
        let until = Instant::now() + Duration::from_secs(3);
        while !t.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        if !t.is_finished() {
            crate::sys::log("Remote Play: its thread is still busy with the network; not waited for");
            return false;
        }
        let _ = t.join();
        true
    }
}

impl Drop for Play {
    fn drop(&mut self) {
        self.end();
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).stack_size(1 << 20).spawn(f)
}

/// How long to leave the console alone before asking again, and what to say meanwhile.
fn come_back(e: &anyhow::Error) -> Option<(Duration, &'static str)> {
    if let Some(guard::InitClosed { wait, .. }) = e.downcast_ref() {
        return Some((*wait, "The PS5 is not ready for Remote Play yet"));
    }
    match e.downcast_ref()? {
        guard::NotReady::Busy(d) => Some((*d, "The PS5 is still finishing the last session")),
        guard::NotReady::InUse(d) => Some((*d, "Remote Play on the PS5 is in use by another device, or by a session that is still finishing")),
        _ => None,
    }
}

fn explain(e: &anyhow::Error) -> String {
    match e.downcast_ref() {
        Some(guard::NotReady::Unreachable) => {
            return "The PS5 does not answer on the network. Check that it is on or in rest mode, on the same network, and that Remote Play is on in its settings. In rest mode it answers only when staying connected to the internet and turning on from the network are allowed under Settings > System > Power Saving. If its address changed, choose “Find a PS5 on the network” once.".into();
        }
        Some(guard::NotReady::InUse(_)) => return "Remote Play on the PS5 is in use by another device. End it there, or restart the PS5, then try again.".into(),
        _ => {}
    }
    let t = format!("{e:#}");
    for (part, say) in [
        (rp_stream::PASSCODE_CANCELLED, "The PS5 needs its passcode to start Remote Play."),
        (rp_stream::PASSCODE_TOO_MANY, "The passcode was wrong too often."),
        ("80108b", "The PS5 refused this Switch. Connect to the PS5 and choose “Pair again” under Play."),
        ("HTTP 403", "The PS5 refused this Switch. Connect to the PS5 and choose “Pair again” under Play."),
    ] {
        if t.contains(part) {
            return format!("{say}\n({t})");
        }
    }
    sentence(&t)
}

/// An error of the engine's as a sentence.
pub fn sentence(t: &str) -> String {
    let mut c = t.trim().chars();
    let first = c.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    format!("{first}{}.", c.as_str().trim_end_matches('.'))
}

fn run(s: &Arc<Shared>, host: &str, creds: &SessionCreds) {
    s.machine.urgent();
    let (v, a) = (s.clone(), s.clone());
    let helpers = [spawn("rp-video", move || decode(&v)), spawn("rp-audio", move || listen(&a))];
    let mut waits = 0;
    let text = loop {
        (s.tell)(PlayEvent::Step("Asking the PS5".into()));
        let mut sink = Sink { s, host, map: Mapper::new(&s.set), queue: VecDeque::new(), began: Instant::now(), polled: None, size: (0, 0), rumble: (0, 0), guest: false, chain: Chain::default(), started: false, gap: None, rtt_ms: 50.0, small: 0, whole: 0, said: (0, 0), at_once: false };
        let r = rp_stream::run_stream(host, creds, s.set.stream(), Duration::from_secs(48 * 3600), &mut sink);
        s.machine.rumble(0, 0);
        if s.stop.load(Relaxed) {
            break None;
        }
        if let Some(f) = lock(&s.failed).take() {
            break Some(f);
        }
        match r {
            Ok(r) => {
                crate::sys::log(&format!("Remote Play ended by the PS5: {r:?}"));
                break Some(match r.disconnect_reason.as_deref() {
                    Some("Server shutting down") => "The PS5 ended Remote Play: it is going into rest mode, or someone took over at the console or on another device.".into(),
                    Some(r) if !r.is_empty() => format!("The PS5 ended Remote Play ({r})."),
                    _ => "The PS5 ended Remote Play.".into(),
                });
            }
            Err(e) => {
                crate::sys::log(&format!("Remote Play: {e:#}"));
                let Some((wait, why)) = come_back(&e).filter(|_| waits < 4) else { break Some(explain(&e)) };
                waits += 1;
                let end = Instant::now() + wait + Duration::from_millis(300);
                while Instant::now() < end && !s.stop.load(Relaxed) {
                    (s.tell)(PlayEvent::Step(format!("{why}. Trying again in {} s.", (end - Instant::now()).as_secs() + 1)));
                    std::thread::sleep(Duration::from_millis(500).min(end.saturating_duration_since(Instant::now())));
                }
                if s.stop.load(Relaxed) {
                    break None;
                }
            }
        }
    };
    s.over.store(true, Relaxed);
    s.video_came.notify_all();
    for h in helpers.into_iter().flatten() {
        let _ = h.join();
    }
    (s.tell)(PlayEvent::Ended(text));
}

/// The controller with no stream around it: read as often as Remote Play reads it.
fn hands(s: &Arc<Shared>) {
    let mut map = Mapper::new(&s.set);
    let began = Instant::now();
    while !s.stop.load(Relaxed) {
        let t = began.elapsed();
        let (states, ask) = map.feed(&s.machine.pad(), t.as_millis() as u64, t.as_micros() as u32, s.menu.load(Relaxed), || lock(&s.press).pop_front());
        if let Some(seat) = lock(&s.seat).as_ref() {
            states.into_iter().for_each(|st| seat.push(st));
        }
        if ask {
            s.menu.store(true, Relaxed);
            s.menu_asked.store(true, Relaxed);
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    (s.tell)(PlayEvent::Ended(None));
}

struct Sink<'a> {
    s: &'a Arc<Shared>,
    host: &'a str,
    map: Mapper,
    queue: VecDeque<ControllerState>,
    began: Instant,
    polled: Option<Instant>,
    size: (u32, u32),
    rumble: (u8, u8),
    /// The buttons were last sent to a guest's place.
    guest: bool,
    /// Which pictures went to the decoder, and so which later ones are clean.
    chain: Chain,
    started: bool,
    /// Since when no clean picture has come after a loss.
    gap: Option<Instant>,
    rtt_ms: f64,
    /// Losses the PS5 repaired with a small picture, and those a whole one was asked for.
    small: u32,
    whole: u32,
    said: (u32, u32),
    /// The PS5 sent no small repairs: a whole picture is asked for with every loss.
    at_once: bool,
}

/// After this many losses in a row that no small picture repaired, no more are waited for.
const NO_REPAIRS: u32 = 3;

impl Sink<'_> {
    /// How long a small repair may take to come: the way there and back, and the PS5's own time.
    fn repair_wait(&self) -> Duration {
        Duration::from_millis((2.0 * self.rtt_ms + 150.0).clamp(250.0, 700.0) as u64)
    }

    /// Pictures after a loss are held, and the PS5 is left to repair with a small picture.
    fn repairs(&self) -> bool {
        self.s.set.hold && !self.at_once && self.chain.reads()
    }

    /// One picture; `index`: the PS5's number for it.
    fn frame(&mut self, au: &[u8], index: Option<u16>) -> bool {
        let s = self.s;
        let key = is_key(au, s.hevc.load(Relaxed));
        let mut v = lock(&s.video);
        if v.units.len() >= MOST_QUEUED {
            // Too slow for a moment: skip to a whole picture rather than fall behind.
            s.skipped.fetch_add(v.units.len() as u64, Relaxed);
            v.units.clear();
            s.want_key.store(true, Relaxed);
        }
        if s.want_key.load(Relaxed) {
            if !key {
                s.skipped.fetch_add(1, Relaxed);
                return true;
            }
            s.want_key.store(false, Relaxed);
            // What the decoder was given before is not known for certain.
            self.chain.forget();
        } else if let (true, true, Some(i)) = (s.set.hold, self.started, index) {
            match self.chain.judge(au, i, key) {
                // Built on a picture that never came whole: it would be smeared.
                Verdict::Smeared => {
                    s.skipped.fetch_add(1, Relaxed);
                    self.gap.get_or_insert_with(Instant::now);
                    return true;
                }
                Verdict::Repair => self.small += 1,
                Verdict::Whole | Verdict::Next => {}
            }
        }
        if let Some(i) = index {
            self.chain.show(i);
        }
        (self.started, self.gap) = (true, None);
        v.units.push_back(au.to_vec());
        s.video_came.notify_one();
        lock(&s.failed).is_none()
    }
}

impl StreamSink for Sink<'_> {
    fn progress(&mut self, p: Progress) {
        let step = |t: &str| (self.s.tell)(PlayEvent::Step(t.into()));
        match p {
            Progress::Waking => step("Waking the PS5. This takes about 20 seconds."),
            Progress::Nonce => step("Opening the session"),
            Progress::TakionConnected => step("Starting the stream"),
            Progress::StreamInfo(r) => {
                crate::sys::log(&format!("Remote Play: the PS5 streams {r:?}, asked with {:?}", self.s.set));
                self.size = r.first().copied().unwrap_or((1280, 720));
                step("Waiting for the picture");
            }
            Progress::FirstFrame(n) => crate::sys::log(&format!("Remote Play: first frame, {n} bytes")),
            Progress::Stats(l) => {
                self.rtt_ms = l.console_rtt_ms.unwrap_or(self.rtt_ms);
                self.stats(l);
                if self.said != (self.small, self.whole) {
                    self.said = (self.small, self.whole);
                    crate::sys::log(&format!("Remote Play: losses so far: {} repaired by the PS5 with a small picture, {} waited for a whole one", self.small, self.whole));
                }
            }
            Progress::SessionId | Progress::Bang => {}
        }
    }

    fn video(&mut self, au: &[u8], header: bool) -> bool {
        if header {
            self.chain.header(self.s.hevc.load(Relaxed), au);
            if !self.chain.reads() {
                crate::sys::log("Remote Play: the stream's header is not one the app reads: after a loss it asks for a whole picture");
            }
            let mut v = lock(&self.s.video);
            v.units.clear();
            v.open = Some((au.to_vec(), self.size.0, self.size.1));
            self.s.video_came.notify_one();
            return true;
        }
        self.frame(au, None)
    }

    fn video_frame(&mut self, au: &[u8], index: u16) -> bool {
        self.frame(au, Some(index))
    }

    fn keyframe_on_loss(&mut self) -> bool {
        !self.repairs()
    }

    fn lost_from(&mut self, from: u16) -> u16 {
        // The frames since the last one shown were not shown either: built on a lost one.
        match self.chain.last().map(|g| g.wrapping_add(1)) {
            Some(first) if self.s.set.hold && from.wrapping_sub(first) < 0x8000 => first,
            _ => from,
        }
    }

    fn settle(&mut self, cfg: StreamConfig) -> StreamConfig {
        if !crate::away::is_away(self.host) {
            return cfg;
        }
        // Device to device the picture comes whole; through a relay much of it is lost. The two
        // devices usually find each other within a second or two of the first word.
        let until = Instant::now() + DIRECT_WAIT;
        let relayed = || crate::route::via(self.host) == crate::route::Via::TailnetRelayed;
        if relayed() {
            (self.s.tell)(PlayEvent::Step("Looking for a direct link to the PS5".into()));
            while relayed() && Instant::now() < until && !self.s.stop.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let v = &self.s.away;
        self.s.hevc.store(v.hevc, Relaxed);
        crate::sys::log(&format!("Remote Play: {}: the away settings, {v:?}", crate::away::words(self.host).unwrap_or_default()));
        (self.s.tell)(PlayEvent::Away);
        v.stream()
    }

    fn video_lost(&mut self, _from: u16, _to: u16) {
        if !self.s.set.hold {
            return;
        }
        // The pictures after a lost one are built on it: shown, they are smeared. The PS5 was
        // told which are gone and repairs with a small picture built on an older one, which
        // `frame` lets through; where it cannot, the next whole picture is waited for.
        self.gap.get_or_insert_with(Instant::now);
        if !self.repairs() {
            self.s.want_key.store(true, Relaxed);
        }
    }

    fn audio(&mut self, f: &[u8], header: bool) -> bool {
        let mut a = lock(&self.s.sound);
        if header {
            a.1 = AudioHeader::parse(f);
        } else if f.len() > 2 {
            a.0.push(u16::from_be_bytes([f[0], f[1]]), f[2..].to_vec());
        }
        true
    }

    fn input(&mut self) -> Option<ControllerState> {
        let now = Instant::now();
        if self.polled.is_none_or(|t| now - t >= Duration::from_millis(2)) {
            self.polled = Some(now);
            let t = now - self.began;
            let s = self.s;
            let (states, ask) = self.map.feed(&s.machine.pad(), t.as_millis() as u64, t.as_micros() as u32, s.menu.load(Relaxed), || lock(&s.press).pop_front());
            let seat = lock(&s.seat).clone();
            if seat.is_some() != self.guest {
                // Changing over: Player 1's controller is let go of, whatever was held; and
                // the vibration is the other player's from now.
                self.guest = seat.is_some();
                self.queue.clear();
                self.queue.push_back(ControllerState::default());
                if std::mem::take(&mut self.rumble) != (0, 0) {
                    s.machine.rumble(0, 0);
                }
            }
            match seat {
                Some(seat) => states.into_iter().for_each(|st| seat.push(st)),
                None => self.queue.extend(states),
            }
            if ask {
                // Closed to the PS5 from this moment, not only once the menu is drawn.
                s.menu.store(true, Relaxed);
                s.menu_asked.store(true, Relaxed);
            }
        }
        self.queue.pop_front()
    }

    fn rumble(&mut self, l: u8, r: u8) {
        // A guest feels their own controller (`guest`), not Player 1's.
        if self.s.set.rumble && !self.guest && self.rumble != (l, r) {
            self.rumble = (l, r);
            self.s.machine.rumble(l, r);
        }
    }
    fn stopped(&mut self) -> bool {
        self.s.stop.load(Relaxed)
    }
    fn wants_keyframe(&mut self) -> bool {
        // No small repair came in the time one takes: a whole picture, then.
        if self.gap.is_some_and(|t| t.elapsed() > self.repair_wait()) && !self.s.want_key.swap(true, Relaxed) {
            self.whole += 1;
            if self.whole >= NO_REPAIRS && self.small == 0 && !self.at_once {
                self.at_once = true;
                crate::sys::log(&format!("Remote Play: the PS5 repaired none of {NO_REPAIRS} losses with a small picture: a whole one is asked for with every loss from now on"));
            }
        }
        self.s.want_key.load(Relaxed)
    }
    fn passcode_needed(&mut self, retry: bool) {
        *lock(&self.s.passcode) = None;
        (self.s.tell)(PlayEvent::Passcode(retry));
    }
    fn passcode(&mut self) -> Option<Passcode> {
        lock(&self.s.passcode).take()
    }
}

impl Sink<'_> {
    fn stats(&self, l: LiveStats) {
        let (shown, skipped) = (self.s.shown.swap(0, Relaxed), self.s.skipped.swap(0, Relaxed));
        let loss = if l.units == 0 { 0.0 } else { l.units_lost as f64 * 100.0 / l.units as f64 };
        let text = format!(
            "{}x{}  {shown} fps  {:.1} Mbps  loss {loss:.1}%  lost {}  skipped {skipped}  decode {:.1} ms  ping {}",
            self.size.0,
            self.size.1,
            l.video_bytes as f64 * 8.0 / 1e6,
            l.frames_lost,
            f64::from(self.s.decode_us.load(Relaxed)) / 1000.0,
            l.console_rtt_ms.map_or("?".into(), |v| format!("{v:.0} ms")),
        );
        // Every 10 s, and whenever something is wrong.
        let s = self.began.elapsed().as_secs();
        if s % 10 == 0 || l.frames_lost > 0 || skipped > 0 {
            let wifi = crate::sys::bars().map(|b| format!("  wifi {b}/3")).unwrap_or_default();
            let way = crate::away::words(self.host).map(|w| format!("  {w}")).unwrap_or_default();
            crate::sys::log(&format!("Remote Play: {text}{wifi}{way}"));
        }
        // On the screen, in a word: through a relay much of the picture is lost.
        let link = match crate::route::via(self.host) {
            crate::route::Via::Lan => "",
            crate::route::Via::TailnetDirect { .. } => "  direct",
            crate::route::Via::TailnetRelayed => "  relayed",
        };
        (self.s.tell)(PlayEvent::Stats(format!("{text}{link}")));
    }
}

/// Whether an access unit can be decoded without the ones before it.
pub fn is_key(au: &[u8], hevc: bool) -> bool {
    let mut i = 0;
    while i + 3 < au.len() {
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            let n = au[i + 3];
            match hevc {
                false if n & 0x1f == 5 => return true,
                false if n & 0x1f == 1 => return false,
                true if (16..=21).contains(&(n >> 1 & 0x3f)) => return true,
                true if n >> 1 & 0x3f < 16 => return false,
                _ => {}
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

/// The decoder's thread.
fn decode(s: &Shared) {
    s.machine.urgent();
    let mut opened = false;
    let mut header = Vec::new();
    let mut since: Option<Instant> = None;
    let (mut any, mut errors) = (false, 0u32);
    loop {
        let mut v = lock(&s.video);
        while v.open.is_none() && v.units.is_empty() && !s.over.load(Relaxed) {
            v = s.video_came.wait_timeout(v, Duration::from_millis(200)).unwrap_or_else(|e| e.into_inner()).0;
        }
        if s.over.load(Relaxed) {
            break;
        }
        if let Some((h, w, hh)) = v.open.take() {
            drop(v);
            if opened {
                s.machine.video_close();
            }
            s.machine.sharp(s.set.sharp_level());
            opened = s.machine.video_open(s.hevc.load(Relaxed), w, hh, s.set.compatible);
            if !opened {
                *lock(&s.failed) = Some("The Switch could not start its video decoder. Close other programs, or open PS5Upload in title mode (hold R while opening a game), then try again.".into());
            }
            header = h;
            continue;
        }
        let Some(au) = v.units.pop_front() else { continue };
        drop(v);
        if !opened {
            continue;
        }
        // The codec's header goes in front of the first picture.
        let au = if header.is_empty() { au } else { [std::mem::take(&mut header), au].concat() };
        let t = Instant::now();
        since.get_or_insert(t);
        match s.machine.video(&au) {
            Ok(n) => {
                let us = t.elapsed().as_micros() as u32;
                s.decode_us.store((s.decode_us.load(Relaxed) * 7 + us) / 8, Relaxed);
                s.shown.fetch_add(u64::from(n), Relaxed);
                if n > 0 && !any {
                    any = true;
                    (s.tell)(PlayEvent::Picture);
                }
            }
            Err(e) => {
                errors += 1;
                if errors <= 20 || errors % 100 == 0 {
                    crate::sys::log(&format!("Remote Play: the decoder refused a picture of {} bytes ({e}), {errors} so far", au.len()));
                }
                s.want_key.store(true, Relaxed);
            }
        }
        if !any && since.is_some_and(|t| t.elapsed() > Duration::from_secs(8)) {
            *lock(&s.failed) = Some("The picture arrived, but the Switch could not decode it. Try the other video format, or “Compatible picture”, in the settings.".into());
            break;
        }
    }
    if opened {
        s.machine.video_close();
    }
}

/// The sound's thread: keeps a few frames ahead of the speakers.
fn listen(s: &Shared) {
    const AHEAD: u32 = 3;
    s.machine.urgent();
    let mut open: Option<AudioHeader> = None;
    let mut refused = false;
    while !s.over.load(Relaxed) {
        let want = lock(&s.sound).1;
        if want != open && want.is_some() && !refused {
            if open.is_some() {
                s.machine.audio_close();
            }
            open = want.filter(|h| s.machine.audio_open(h.rate, u32::from(h.channels), h.frame_size));
            refused = open.is_none();
            crate::sys::log(&format!("Remote Play: sound {want:?}, {}", if refused { "not played" } else { "open" }));
        }
        if open.is_some() {
            while s.machine.audio_queued() < AHEAD {
                let next = lock(&s.sound).0.pull();
                match next {
                    Sound::Frame(f) => s.machine.audio(Some(&f)),
                    Sound::Lost => s.machine.audio(None),
                    Sound::Nothing => break,
                }
            }
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    if open.is_some() {
        s.machine.audio_close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dock_has_its_own_video_settings() {
        // As version 0.2.0 wrote it: that becomes the handheld set.
        let old = r#"{"settings":{"p1080":true,"fps30":true,"mbps":15,"hevc":false,"by_label":true,"rumble":false,"motion":true,"stats":true,"compatible":false},"consoles":[{"host":"10.0.0.2"}]}"#;
        let mut s: Saved = serde_json::from_str(old).unwrap();
        assert_eq!(*s.video(false), Video { p1080: true, fps30: true, mbps: 15, hevc: false, small: 0 });
        assert_eq!(*s.video(true), Video::docked());
        // Neither did it know of playing away, or of the two that came with it.
        assert_eq!((s.away.clone(), s.settings.sharp, s.settings.hold), (Video::away(), true, true));
        // Sharpening came with 0.6.1; turned off, 0.6.0 still reads a picture that is not enlarged along its edges.
        assert_eq!(s.settings.sharp_level(), 1);
        for level in 0..=3 {
            s.settings.set_sharp_level(level);
            assert_eq!((s.settings.sharp_level(), s.settings.sharp), (level, level > 0));
        }
        s.settings.set_sharp_level(1);
        assert!(s.settings.by_label && !s.settings.rumble && s.settings.stats && s.keys("10.0.0.2").is_some());
        s.video_mut(true).mbps = 30;
        // And 0.2.0 still finds its own in the new file.
        let t = serde_json::to_value(&s).unwrap();
        assert_eq!((&t["settings"]["mbps"], &t["settings"]["p1080"], &t["docked"]["mbps"]), (&15.into(), &true.into(), &30.into()));
        let s: Saved = serde_json::from_value(t).unwrap();
        let (dock, hand) = (s.now(true), s.now(false));
        assert_eq!((dock.stream().width, dock.stream().bitrate_kbps, dock.stream().codec), (1920, 30_000, Codec::H265));
        assert_eq!((hand.stream().bitrate_kbps, hand.stream().fps, hand.by_label, dock.by_label), (15_000, 30, true, true));
        assert_eq!(serde_json::from_str::<Saved>("{}").unwrap().settings, Settings::default());
    }

    #[test]
    fn every_size_of_picture_can_be_asked_for() {
        let mut v = Video::away();
        let asked = |v: &Video| (v.lines(), v.stream().width, v.stream().height, v.stream().bitrate_kbps);
        assert_eq!(asked(&v), (540, 960, 540, 4000));
        for (lines, w) in [(360, 640), (540, 960), (720, 1280), (1080, 1920)] {
            v.set_lines(lines);
            assert_eq!((v.lines(), v.stream().width, v.stream().height), (lines, w, lines));
            // Kept as an older version reads it: 1080p or not, and nothing it does not know.
            assert_eq!((v.p1080, v.small == 0), (lines == 1080, lines >= 720));
            let back: Video = serde_json::from_value(serde_json::to_value(&v).unwrap()).unwrap();
            assert_eq!(back, v);
        }
        assert_eq!(v.words(), "1080p at 4 Mbps");
        let s = Saved::default();
        assert_eq!((s.video_for(For::Handheld).lines(), s.video_for(For::Docked).lines(), s.video_for(For::Away).lines()), (720, 1080, 540));
    }

    fn feed(m: &mut Mapper, buttons: u32, ms: u64) -> (Vec<u32>, bool) {
        let (v, ask) = m.feed(&Pad { buttons, ..Default::default() }, ms, 0, false, || None);
        (v.iter().map(|s| s.buttons).collect(), ask)
    }
    fn mapper(by_label: bool) -> Mapper {
        let mut m = Mapper::new(&Settings { by_label, ..Default::default() });
        feed(&mut m, 0, 0);
        m
    }

    #[test]
    fn buttons_go_by_place_or_by_label() {
        let mut m = mapper(false);
        assert_eq!(feed(&mut m, key::B, 1).0, [button::CROSS]);
        assert_eq!(feed(&mut m, key::A | key::X, 2).0, [button::CIRCLE | button::TRIANGLE]);
        let mut m = mapper(true);
        assert_eq!(feed(&mut m, key::A | key::Y, 1).0, [button::CROSS | button::TRIANGLE]);
        let (s, _) = m.feed(&Pad { buttons: key::ZL, lx: 40000, ly: 32767, ..Default::default() }, 9, 0, false, || None);
        assert_eq!((s[0].l2, s[0].r2, s[0].lx, s[0].ly), (255, 0, 32767, -32767));
    }

    #[test]
    fn plus_and_minus_alone_work_and_together_open_the_menu() {
        let mut m = mapper(false);
        // Held: comes through after a moment, and goes when it does.
        assert_eq!(feed(&mut m, key::PLUS, 10), (vec![], false));
        assert_eq!(feed(&mut m, key::PLUS, 100), (vec![button::OPTIONS], false));
        assert_eq!(feed(&mut m, 0, 200), (vec![0], false));
        // A quick press is not lost.
        assert_eq!(feed(&mut m, key::MINUS, 300), (vec![], false));
        assert_eq!(feed(&mut m, 0, 340), (vec![button::TOUCHPAD, 0], false));
        // Together, a little apart: the PS5 hears nothing of it.
        assert_eq!(feed(&mut m, key::MINUS, 400), (vec![], false));
        assert_eq!(feed(&mut m, key::MINUS | key::PLUS, 430), (vec![], true));
        assert_eq!(feed(&mut m, key::PLUS, 600), (vec![], false));
        assert_eq!(feed(&mut m, 0, 700), (vec![], false));
    }

    #[test]
    fn the_menu_keeps_its_buttons_to_itself() {
        let mut m = mapper(false);
        feed(&mut m, key::A, 1);
        let p = |b| Pad { buttons: b, ..Default::default() };
        let (v, _) = m.feed(&p(key::A), 2, 0, true, || None);
        assert_eq!(v, [ControllerState::default()], "let go when the menu opens");
        assert!(m.feed(&p(key::DOWN), 3, 0, true, || None).0.is_empty());
        // The button that closed it is still down.
        assert!(m.feed(&p(key::B), 4, 0, false, || Some((button::PS, 100))).0.iter().all(|s| s.buttons == button::PS));
        assert_eq!(feed(&mut m, 0, 50).0, [] as [u32; 0]);
        assert_eq!(feed(&mut m, 0, 110).0, [0]);
        assert_eq!(feed(&mut m, key::B, 120).0, [button::CROSS]);
    }

    #[test]
    fn a_tap_on_the_screen_clicks_the_touchpad_there() {
        let mut m = mapper(false);
        let at = |x, y| Pad { touches: 1, tx: x, ty: y, ..Default::default() };
        let v = m.feed(&at(640, 360), 10, 0, false, || None).0;
        assert_eq!((v[0].touch, v[0].buttons), (Some([960, 471]), 0));
        let v = m.feed(&Pad::default(), 100, 0, false, || None).0;
        assert_eq!((v[0].touch, v[0].buttons), (Some([960, 471]), button::TOUCHPAD));
        assert_eq!((v[1].touch, v[1].buttons), (None, 0));
        // A swipe does not.
        m.feed(&at(100, 100), 200, 0, false, || None);
        m.feed(&at(1279, 719), 250, 0, false, || None);
        let v = m.feed(&Pad::default(), 260, 0, false, || None).0;
        assert_eq!((v.len(), v[0].touch, v[0].buttons), (1, None, 0));
    }

    #[test]
    fn a_switch_lying_flat_reads_as_a_level_pad() {
        let mut m = mapper(false);
        let p = Pad { motion: 1, gyro: [0.5, 0.0, 0.25], accel: [0.0, 0.0, -1.0], ..Default::default() };
        let s = m.feed(&p, 50, 7, false, || None).0[0].motion.unwrap();
        assert_eq!((s.accel, s.gyro, s.t), ([0, 1000, 0], [3141, 1570, 0], 7));
    }

    #[test]
    fn sound_comes_out_in_order_and_gaps_are_filled() {
        let mut j = Jitter::default();
        let f = |n: u16| Sound::Frame(vec![n as u8]);
        for n in [0xffff, 0u16.wrapping_sub(2), 1] {
            j.push(n, vec![n as u8]);
        }
        assert_eq!(j.pull(), f(0xfffe));
        assert_eq!(j.pull(), f(0xffff));
        assert_eq!(j.pull(), Sound::Lost);
        assert_eq!(j.pull(), f(1));
        j.push(0, vec![0]); // too late
        // Late: covered for a moment, then it waits for enough again.
        assert_eq!([j.pull(), j.pull(), j.pull(), j.pull()], [Sound::Lost, Sound::Lost, Sound::Lost, Sound::Nothing]);
        j.push(2, vec![2]);
        assert_eq!(j.pull(), Sound::Nothing);
        (3..40).for_each(|n| j.push(n, vec![n as u8]));
        assert_eq!(j.pull(), f(36), "far behind: skips ahead");
        assert_eq!(j.pull(), f(37));
    }

    #[test]
    fn keyframes_are_told_apart() {
        assert!(is_key(&[0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 0, 0, 1, 0x65, 1], false));
        assert!(!is_key(&[0, 0, 0, 1, 0x41, 9, 9], false));
        assert!(is_key(&[0, 0, 0, 1, 0x40, 1, 0, 0, 1, 0x26, 1, 1], true));
        assert!(!is_key(&[0, 0, 1, 0x02, 1, 1], true));
        assert!(!is_key(&[], true));
    }

    #[test]
    fn a_console_with_a_new_address_keeps_its_keys() {
        let k = |host: &str, mac: &str| Keys { host: host.into(), mac: mac.into(), ..Default::default() };
        let mut s = Saved::default();
        s.put(k("10.0.0.2", "AABB"));
        s.put(k("10.0.0.3", "CCDD"));
        assert_eq!(s.moved("aabb", "10.0.0.3").as_deref(), Some("10.0.0.2"));
        assert_eq!(s.consoles.len(), 1);
        assert_eq!(s.keys("10.0.0.3").unwrap().mac, "AABB");
        assert_eq!((s.moved("aabb", "10.0.0.3"), s.moved("", "10.0.0.9")), (None, None));
        assert!(!format!("{:?}", s.consoles[0]).contains("key"));
    }
}
