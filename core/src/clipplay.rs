//! Plays a clip the PS5 recorded, where it lies on the PS5: its file is read in pieces through
//! the helper (`clip`), and the pictures and the sound go to the Switch's decoders at the pace
//! their times ask for.
//!
//! One thread for each clip. Only one clip at a time: the decoders are the ones Remote Play uses.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::client::Inner;
use crate::clip::{AudioCodec, Clip, Info, Packet, Source, VideoCodec};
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

/// How far the sound may be handed over ahead of being heard: in buffers of the Switch, which
/// keeps 8 of a clip's 20 ms each, and in time.
const SOUND_AHEAD: u32 = 6;
const SOUND_LEAD_US: i64 = 120_000;
/// How far ahead of the clock the clip is read, so that a slow read holds nothing up.
const READ_AHEAD_US: i64 = 400_000;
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
    if v.deep() {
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
    // The clock: this moment is that time of the clip. The sound is heard by it and the pictures
    // are shown by it; when the speakers run dry it starts again from where the sound is.
    let mut origin: Option<(Instant, i64)> = None;
    // What was read ahead of the clock and waits for its time.
    let (mut pictures, mut sounds): (VecDeque<Packet>, VecDeque<Packet>) = Default::default();
    let (mut newest, mut eof, mut ended) = (i64::MIN, false, false);
    // Sound packets handed over since the clock was set.
    let mut given = 0u32;
    let mut fails = 0u32;
    'play: loop {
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
            pictures.clear();
            sounds.clear();
            (origin, ended, eof, newest) = (None, false, false, i64::MIN);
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
        let clock = origin.map(|(t0, p0)| p0 + t0.elapsed().as_micros() as i64);
        let mut did = false;

        // Read ahead, so that a read that takes its time holds nothing up.
        for _ in 0..16 {
            if eof || clock.is_some_and(|c| newest >= c + READ_AHEAD_US) || (clock.is_none() && !(pictures.is_empty() && sounds.is_empty())) {
                break;
            }
            match clip.next()? {
                Some(p) => {
                    newest = newest.max(p.pts_us);
                    if p.video {
                        pictures.push_back(p);
                    } else if d.sound {
                        sounds.push_back(p);
                    }
                }
                None => eof = true,
            }
            did = true;
        }
        let Some(clock) = clock else {
            // From the sound that comes next, or the picture when there is no sound.
            if let Some(p) = sounds.front().or(pictures.front()) {
                origin = Some((Instant::now(), p.pts_us));
                given = 0;
            } else if eof {
                ended = true;
                *s.state.lock().unwrap() = State::Ended;
            }
            continue;
        };

        // Sound: a little ahead of being heard, never more than the Switch keeps.
        while sounds.front().is_some_and(|p| p.pts_us <= clock + SOUND_LEAD_US) && m.audio_queued() < SOUND_AHEAD {
            let p = sounds.pop_front().unwrap();
            // The speakers ran dry while something took too long, and this sound is late:
            // nothing is left out for it, everything goes on from here. (Only ever back: a
            // clock that was set forward by this could run away with the clip.)
            let dry = given > 0 && p.pts_us < clock - 10_000 && m.audio_queued() == 0;
            m.audio(Some(&p.data));
            given += 1;
            did = true;
            if dry {
                origin = Some((Instant::now(), p.pts_us));
                given = 1;
                continue 'play;
            }
        }

        if pictures.front().is_some_and(|p| p.pts_us <= clock) {
            let p = pictures.pop_front().unwrap();
            did = true;
            s.at.store((p.pts_us.max(0) / 1000) as u64, Relaxed);
            if clock - p.pts_us > LATE.as_micros() as i64 {
                // The decoder does not catch up: the clock starts again from here.
                origin = Some((Instant::now(), p.pts_us));
                given = 0;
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
        }

        if eof && pictures.is_empty() && sounds.is_empty() {
            // The last pictures are still on their way to the screen, the last sound to the ears.
            let began = Instant::now();
            while (m.audio_queued() > 0 || began.elapsed() < Duration::from_millis(120)) && began.elapsed() < Duration::from_millis(400) && !s.stop.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
            }
            s.at.store(s.len.load(Relaxed).max(s.at.load(Relaxed)), Relaxed);
            *s.state.lock().unwrap() = State::Ended;
            ended = true;
        } else if !did {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standin::Bench;
    use std::sync::atomic::Ordering::SeqCst;

    struct File(Vec<u8>);

    impl Source for File {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>, String> {
            let from = (at as usize).min(self.0.len());
            Ok(self.0[from..(from + len).min(self.0.len())].to_vec())
        }
    }

    /// Plays a clip of test/captures to its end on a stand-in machine: how it ended, what it
    /// told the person, and how long it took.
    fn play(name: &str, bench: &Arc<Bench>) -> (Result<(), String>, String, Duration) {
        let data = std::fs::read(format!("{}/../test/captures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let s = Arc::new(Shared { stop: false.into(), paused: false.into(), jump: Mutex::new(None), at: 0.into(), len: 0.into(), pictures: 0.into(), state: Mutex::new(State::Opening), note: Mutex::default() });
        let (shared, machine) = (s.clone(), bench.clone());
        let began = Instant::now();
        let t = std::thread::spawn(move || run(&shared, &*machine, Box::new(File(data))));
        while *s.state.lock().unwrap() != State::Ended && !t.is_finished() && began.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let took = began.elapsed();
        s.stop.store(true, Relaxed);
        let note = s.note.lock().unwrap().clone();
        (t.join().unwrap(), note, took)
    }

    #[test]
    fn clips_play_to_their_end_with_every_picture_and_all_the_sound() {
        // WebM with VP9 and Opus, then MP4 with H.264 and AAC, as the PS5 saves them.
        for (name, seen) in [("clip1.webm", (120, 4)), ("clip2.mp4", (120, 8))] {
            let bench = Bench::new(0, 0);
            let (end, note, took) = play(name, &bench);
            assert_eq!((end, note.as_str()), (Ok(()), ""), "{name}");
            let got = *bench.clip_seen.lock().unwrap();
            assert_eq!((got.0, got.1), seen, "{name}");
            assert!(got.2 > 150, "{name}: {got:?}");
            // At the clip's own pace: four seconds of it.
            assert!(took > Duration::from_millis(3600) && took < Duration::from_millis(5500), "{name}: {took:?}");
            assert!(bench.damaged.lock().unwrap().is_empty(), "{name}");
        }
    }

    #[test]
    fn a_decoder_that_is_slow_does_not_run_the_sound_dry_for_good() {
        let bench = Bench::new(0, 0);
        // Longer for a picture than the clip gives it: everything goes slower, nothing is lost.
        bench.slow_ms.store(50, SeqCst);
        let (end, _, took) = play("clip1.webm", &bench);
        assert_eq!(end, Ok(()));
        let got = *bench.clip_seen.lock().unwrap();
        assert_eq!((got.0, got.1, got.2), (120, 4, 201));
        assert!(took > Duration::from_millis(5500), "{took:?}");
    }

    #[test]
    fn a_clip_in_hdr_says_why_it_does_not_play() {
        let bench = Bench::new(0, 0);
        let (end, _, _) = play("clip3-hdr.webm", &bench);
        assert_eq!(end, Err(HDR.to_string()));
        assert_eq!(bench.clip_seen.lock().unwrap().0, 0);
    }
}
