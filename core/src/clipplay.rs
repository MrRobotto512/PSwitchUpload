//! Plays a clip the PS5 recorded, where it lies on the PS5: its file is read in pieces through
//! the helper (`clip`), and the pictures and the sound go to the Switch's decoders at the pace
//! their times ask for.
//!
//! One thread for each clip. Only one clip at a time: the decoders are the ones Remote Play uses.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::client::Inner;
use crate::clip::{AudioCodec, Clip, Info, Source, VideoCodec};
use crate::play::Machine;

/// Held by whoever has the decoders.
static DECODERS: Mutex<()> = Mutex::new(());

/// A clip is playing, or the last one is still letting go of the decoders.
pub fn busy() -> bool {
    matches!(DECODERS.try_lock(), Err(std::sync::TryLockError::WouldBlock))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Reading the file's start; no picture yet.
    Opening,
    Playing,
    Ended,
    Failed(String),
}

enum Jump {
    By(i64),
    To(u64),
}

struct Shared {
    stop: AtomicBool,
    paused: AtomicBool,
    jump: Mutex<Option<Jump>>,
    /// Where it is, and how long the clip is, in ms.
    at: AtomicU64,
    len: AtomicU64,
    pictures: AtomicU64,
    state: Mutex<State>,
    /// Something the person should know while it plays: no sound, for one.
    note: Mutex<String>,
}

pub struct Player {
    s: Arc<Shared>,
}

/// How far the sound may be handed over ahead of being heard, in buffers of the Switch.
const SOUND_AHEAD: u32 = 5;
/// A picture this late is not caught up with: the clock starts again from it.
const LATE: Duration = Duration::from_millis(150);
const HDR: &str = "This clip is in HDR (10 bits a colour), which the Switch's video decoder cannot play. X copies it to the SD card to watch elsewhere. Clips the PS5 saves as MP4, or with HDR off, play here.";

struct Remote {
    i: Arc<Inner>,
    rt: tokio::runtime::Handle,
    path: String,
    size: u64,
    s: Arc<Shared>,
}

impl Source for Remote {
    fn size(&self) -> u64 {
        self.size
    }
    fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        let mut tries = 0;
        loop {
            if self.s.stop.load(Relaxed) {
                return Err(String::new());
            }
            match self.rt.block_on(self.i.read(&self.path, at, len.min(u32::MAX as usize) as u32)) {
                Ok((data, _)) => return Ok(data),
                // The link dropped: it is found again by the next call.
                Err(f) if f.status == 0 && tries < 3 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(400));
                }
                Err(f) => return Err(f.text()),
            }
        }
    }
}

impl Player {
    pub fn start(i: Arc<Inner>, rt: tokio::runtime::Handle, machine: Arc<dyn Machine>, path: String, size: u64) -> Player {
        let s = Arc::new(Shared { stop: false.into(), paused: false.into(), jump: Mutex::new(None), at: 0.into(), len: 0.into(), pictures: 0.into(), state: Mutex::new(State::Opening), note: Mutex::default() });
        let shared = s.clone();
        let made = std::thread::Builder::new().name("clip".into()).stack_size(1 << 20).spawn(move || {
            // The clip before this one may still be closing.
            let _mine = DECODERS.lock().unwrap_or_else(|e| e.into_inner());
            let src = Remote { i, rt, path: path.clone(), size, s: shared.clone() };
            let end = run(&shared, &*machine, Box::new(src));
            machine.video_close();
            machine.audio_close();
            if let Err(e) = end {
                if !e.is_empty() && !shared.stop.load(Relaxed) {
                    crate::sys::log(&format!("clip {path}: {e}"));
                    *shared.state.lock().unwrap() = State::Failed(e);
                }
            }
        });
        if let Err(e) = made {
            *s.state.lock().unwrap() = State::Failed(format!("The clip could not be started: {e}."));
        }
        Player { s }
    }

    pub fn state(&self) -> State {
        self.s.state.lock().unwrap().clone()
    }
    /// (where it is, how long it is) in ms.
    pub fn at(&self) -> (u64, u64) {
        (self.s.at.load(Relaxed), self.s.len.load(Relaxed))
    }
    /// A picture of it has reached the screen.
    pub fn showing(&self) -> bool {
        self.s.pictures.load(Relaxed) > 0
    }
    pub fn paused(&self) -> bool {
        self.s.paused.load(Relaxed)
    }
    pub fn note(&self) -> String {
        self.s.note.lock().unwrap().clone()
    }
    pub fn toggle(&self) {
        self.s.paused.fetch_xor(true, Relaxed);
    }
    pub fn jump(&self, by_ms: i64) {
        let mut j = self.s.jump.lock().unwrap();
        // Presses add up while the last one is still on its way.
        let by = match *j {
            Some(Jump::By(before)) => before + by_ms,
            _ => by_ms,
        };
        *j = Some(Jump::By(by));
    }
    /// From the start again, playing.
    pub fn again(&self) {
        *self.s.jump.lock().unwrap() = Some(Jump::To(0));
        self.s.paused.store(false, Relaxed);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.s.stop.store(true, Relaxed);
    }
}

/// Why the Switch cannot show this clip's pictures, if it cannot.
fn unfit(info: &Info) -> Option<String> {
    let v = &info.video;
    if v.bits > 8 || v.colour.hdr() || (v.codec == VideoCodec::Vp9 && v.profile >= 2) {
        return Some(HDR.into());
    }
    let (w, h) = (v.width + v.crop[0] + v.crop[2], v.height + v.crop[1] + v.crop[3]);
    if w == 0 || h == 0 || w > 4096 || h > 2304 {
        return Some(format!("This clip's pictures are {w} x {h}, which the Switch's video decoder does not take."));
    }
    None
}

struct Decoders<'a> {
    m: &'a dyn Machine,
    info: Info,
    sound: bool,
}

impl Decoders<'_> {
    fn open(&mut self) -> Result<(), String> {
        let v = &self.info.video;
        let (w, h) = (v.width + v.crop[0] + v.crop[2], v.height + v.crop[1] + v.crop[3]);
        if !self.m.clip_open(v.codec == VideoCodec::Vp9, w, h) {
            return Err("The Switch's video decoder did not open for this clip.".into());
        }
        self.m.clip_crop(v.crop[2], v.crop[3]);
        self.sound = match &self.info.audio {
            // Opus comes out at 48 kHz whatever went in; its packets here are 20 ms.
            Some(a) if a.codec == AudioCodec::Opus && a.channels <= 2 => self.m.audio_open(48_000, 2, 960),
            Some(a) if a.codec == AudioCodec::Aac => self.m.clip_sound(a.rate, a.channels, &a.config),
            _ => false,
        };
        Ok(())
    }
    /// Lets go of what was decoded so far: after a jump nothing of it is wanted.
    fn again(&mut self) -> Result<(), String> {
        self.m.video_close();
        self.m.audio_close();
        self.open()
    }
}

fn run(s: &Shared, m: &dyn Machine, src: Box<dyn Source>) -> Result<(), String> {
    let mut clip = Clip::open(src)?;
    let info = clip.info().clone();
    s.len.store(info.duration_ms, Relaxed);
    if let Some(why) = unfit(&info) {
        return Err(why);
    }
    m.urgent();
    let mut d = Decoders { m, info, sound: false };
    d.open()?;
    let quiet = match (&d.info.audio, d.sound, clip.sound_note()) {
        (_, _, Some(n)) => n.to_string(),
        (Some(a), false, _) if a.channels > 2 => "This clip's sound has more than two channels and is not played.".into(),
        (Some(_), false, _) => "This clip's sound could not be opened.".into(),
        _ => String::new(),
    };
    *s.note.lock().unwrap() = quiet;
    // The clock: this moment is that time of the clip.
    let mut origin: Option<(Instant, i64)> = None;
    let (mut fails, mut ended) = (0u32, false);
    loop {
        if s.stop.load(Relaxed) {
            return Ok(());
        }
        if let Some(j) = s.jump.lock().unwrap().take() {
            let (now, len) = (s.at.load(Relaxed) as i64, s.len.load(Relaxed) as i64);
            let to = match j {
                Jump::By(by) => (now + by).clamp(0, (len - 500).max(0)),
                Jump::To(to) => to as i64,
            };
            let at = clip.seek(to as u64)?;
            d.again()?;
            s.at.store(at, Relaxed);
            (origin, ended) = (None, false);
            let mut st = s.state.lock().unwrap();
            if *st == State::Ended {
                *st = State::Playing;
            }
        }
        if ended || s.paused.load(Relaxed) {
            origin = None;
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        let Some(p) = clip.next()? else {
            // The last pictures are still on their way to the screen.
            std::thread::sleep(Duration::from_millis(120));
            s.at.store(s.len.load(Relaxed).max(s.at.load(Relaxed)), Relaxed);
            *s.state.lock().unwrap() = State::Ended;
            ended = true;
            continue;
        };
        if !p.video {
            if d.sound {
                // Not far ahead of what is heard: the pictures follow the same clock.
                let began = Instant::now();
                while m.audio_queued() >= SOUND_AHEAD && began.elapsed() < Duration::from_millis(250) && !s.stop.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(3));
                }
                m.audio(Some(&p.data));
            }
            continue;
        }
        let (t0, p0) = *origin.get_or_insert((Instant::now(), p.pts_us));
        let due = t0 + Duration::from_micros((p.pts_us - p0).max(0) as u64);
        loop {
            let now = Instant::now();
            if now >= due || s.stop.load(Relaxed) || s.paused.load(Relaxed) || s.jump.lock().unwrap().is_some() {
                break;
            }
            std::thread::sleep((due - now).min(Duration::from_millis(4)));
        }
        if Instant::now() > due + LATE {
            origin = None;
        }
        match m.video(&p.data) {
            Ok(n) => {
                fails = 0;
                if s.pictures.fetch_add(u64::from(n), Relaxed) + u64::from(n) > 0 {
                    let mut st = s.state.lock().unwrap();
                    if *st == State::Opening {
                        *st = State::Playing;
                    }
                }
            }
            Err(e) => {
                fails += 1;
                if fails > 30 {
                    return Err(format!("The Switch's video decoder could not read this clip ({e})."));
                }
            }
        }
        s.at.store((p.pts_us.max(0) / 1000) as u64, Relaxed);
    }
}
