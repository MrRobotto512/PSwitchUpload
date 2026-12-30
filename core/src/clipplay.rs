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

static HARD: AtomicBool = AtomicBool::new(false);

/// A clip's pictures are being decoded on the processor: the Switch should run as fast as it can.
pub fn hard() -> bool {
    HARD.load(Relaxed)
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
/// Pictures decoded on the processor that are this late are given up: the next ones are left out
/// up to a picture that needs none before it, so that the sound is not left behind.
const GIVE_UP: Duration = Duration::from_millis(300);
/// Such a picture is taken up again when it is no later than this.
const TAKE_UP: Duration = Duration::from_millis(60);
const HDR: &str = "This clip is in HDR (10 bits a colour). The Switch's video decoder cannot play that, and the decoder that runs on the processor did not open. X copies it to the SD card to watch elsewhere.";
const SLOW: &str = "This clip is in HDR, which the Switch has to decode on its processor. It cannot keep up here: pictures are left out.";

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
            HARD.store(false, Relaxed);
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
    // VP9 of 10 bits is decoded on the processor; nothing here reads more, or H.264 of 10.
    if v.bits > 10 || (v.codec != VideoCodec::Vp9 && (v.bits > 8 || v.colour.hdr())) {
        return Some(format!("This clip's pictures have {} bits a colour, which nothing on the Switch plays. X copies it to the SD card to watch elsewhere.", v.bits));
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
    /// The pictures are decoded on the processor, not by the Switch's video decoder.
    soft: bool,
    /// How many pictures that decoder holds before the first comes out.
    held: u32,
}

/// VP9 with more than 8 bits a colour: the Switch's video decoder does not take it.
fn deep(info: &Info) -> bool {
    let v = &info.video;
    v.codec == VideoCodec::Vp9 && (v.bits > 8 || v.profile >= 2)
}

impl Decoders<'_> {
    fn open(&mut self) -> Result<(), String> {
        let v = &self.info.video;
        let (w, h) = (v.width + v.crop[0] + v.crop[2], v.height + v.crop[1] + v.crop[3]);
        if deep(&self.info) {
            // 16: PQ, what the PS5 records in.
            self.held = self.m.clip_open_soft(w, h, v.colour.transfer == 16).ok_or(HDR)?;
            self.soft = true;
            HARD.store(true, Relaxed);
        } else if !self.m.clip_open(v.codec == VideoCodec::Vp9, w, h) {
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
    /// Pictures a second; the PS5's 60 when the file does not say.
    fn fps(&self) -> f32 {
        let f = self.info.video.fps;
        if f > 1.0 {
            f
        } else {
            60.0
        }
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
    let mut d = Decoders { m, info, sound: false, soft: false, held: 0 };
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
    // Decoding on the processor: pictures are being left out up to one that stands alone; and
    // what the log is told of how it went.
    let mut leaving = false;
    let mut pace = Pace::default();
    'play: loop {
        if s.stop.load(Relaxed) {
            pace.tell(true);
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
            (origin, ended, leaving, eof, newest) = (None, false, false, false, i64::MIN);
            let mut st = s.state.lock().unwrap();
            if *st == State::Ended {
                *st = State::Playing;
            }
        }
        if ended || s.paused.load(Relaxed) {
            pace.tell(false);
            origin = None;
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        // The pictures the decoder on the processor still holds come out that much later: they
        // go in that much earlier.
        let early = if d.soft { (d.held as f32 * 1_000_000.0 / d.fps()) as i64 } else { 0 };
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

        if let Some(p) = pictures.front().filter(|p| leaving || p.pts_us <= clock + early) {
            let late = Duration::from_micros((clock + early - p.pts_us).max(0) as u64);
            let p = pictures.pop_front().unwrap();
            did = true;
            s.at.store((p.pts_us.max(0) / 1000) as u64, Relaxed);
            if d.soft {
                if leaving && p.key && late <= TAKE_UP {
                    leaving = false;
                } else if !leaving && !p.key && late > GIVE_UP {
                    leaving = true;
                    pace.jumps += 1;
                    let mut note = s.note.lock().unwrap();
                    if note.is_empty() {
                        *note = SLOW.into();
                    }
                }
                if leaving {
                    pace.left += 1;
                    continue;
                }
                if p.pts_us > clock + early {
                    // Taken up again ahead of its time: it waits for it.
                    pictures.push_front(p);
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                pace.worst = pace.worst.max(late);
            } else if late > LATE {
                // The Switch's own decoder does not catch up: the clock starts again from here.
                origin = Some((Instant::now(), p.pts_us));
                given = 0;
            }
            let began = Instant::now();
            let out = m.video(&p.data);
            if d.soft {
                pace.took(began.elapsed());
            }
            match out {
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
            pace.tell(true);
        } else if !did {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// How decoding on the processor went, for the log: the only way to know what a Switch manages.
#[derive(Default)]
struct Pace {
    began: Option<Instant>,
    pictures: u32,
    /// Spent handing pictures to the decoder, which holds on when it has no thread free.
    inside: Duration,
    worst: Duration,
    left: u32,
    jumps: u32,
}

impl Pace {
    fn took(&mut self, d: Duration) {
        self.began.get_or_insert_with(Instant::now);
        self.pictures += 1;
        self.inside += d;
        if self.pictures >= 600 {
            self.tell(false);
        }
    }
    fn tell(&mut self, end: bool) {
        if let (Some(b), true) = (self.began, self.pictures > 0) {
            let secs = b.elapsed().as_secs_f32().max(0.001);
            crate::sys::log(&format!(
                "clip on the processor{}: {} pictures in {secs:.1} s ({:.1} a second), {:.1} ms each waiting for the decoder, {} ms late at worst, {} left out in {} jumps",
                if end { ", to its end" } else { "" },
                self.pictures,
                self.pictures as f32 / secs,
                self.inside.as_secs_f32() * 1000.0 / self.pictures as f32,
                self.worst.as_millis(),
                self.left,
                self.jumps
            ));
        }
        *self = Pace::default();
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
    fn a_clip_in_hdr_is_decoded_on_the_processor() {
        let bench = Bench::new(0, 0);
        let (end, note, took) = play("clip3-hdr.webm", &bench);
        assert_eq!(end, Ok(()));
        // Its size as the decoder gives it, and that it is for an HDR screen.
        assert_eq!(*bench.clip_soft.lock().unwrap(), Some((640, 368, true)));
        assert_eq!(*bench.clip_seen.lock().unwrap(), (90, 6, 151));
        assert_eq!(note, "");
        assert!(took > Duration::from_millis(2700) && took < Duration::from_millis(4500), "{took:?}");
        assert!(bench.damaged.lock().unwrap().is_empty());
    }

    #[test]
    fn a_switch_too_slow_for_it_leaves_pictures_out_and_keeps_the_sound_in_time() {
        let bench = Bench::new(0, 0);
        // Twice as long for a picture as the clip gives it.
        bench.slow_ms.store(66, SeqCst);
        let (end, note, took) = play("clip3-hdr.webm", &bench);
        assert_eq!(end, Ok(()));
        let seen = *bench.clip_seen.lock().unwrap();
        assert!(seen.0 > 20 && seen.0 < 70, "{seen:?}");
        // What it took up again with were pictures that need none before them.
        assert!(seen.1 >= 3, "{seen:?}");
        assert_eq!(seen.2, 151);
        assert_eq!(note, SLOW);
        // Not the six seconds that every picture would have taken.
        assert!(took < Duration::from_millis(4500), "{took:?}");
    }

    #[test]
    fn without_that_decoder_it_says_so() {
        let bench = Bench::new(0, 0);
        bench.no_soft.store(true, SeqCst);
        let (end, _, _) = play("clip3-hdr.webm", &bench);
        assert_eq!(end, Err(HDR.to_string()));
        // One that the Switch's own decoder takes is not sent that way.
        let bench = Bench::new(0, 0);
        let (end, note, _) = play("clip1.webm", &bench);
        assert_eq!((end, note.as_str()), (Ok(()), ""));
        assert_eq!(*bench.clip_soft.lock().unwrap(), None);
        assert_eq!(bench.clip_seen.lock().unwrap().0, 120);
    }
}
