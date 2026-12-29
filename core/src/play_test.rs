//! Whole Remote Play sessions against the stand-in PS5.
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::app::key;
use crate::play::{Video, Keys, Pad, Play, PlayEvent, Settings};
use crate::rp_regist::register;
use crate::rp_stream::proto::kind;
use crate::standin::{Bench, Console, Options, ACCOUNT, PIN};

fn keys(ip: &str) -> Keys {
    let r = register(ip, ACCOUNT, PIN).expect("registers");
    assert_eq!((r.nickname.as_str(), r.mac.as_str()), ("Living Room", "f5e4d3c2b1a0"));
    Keys::new(ip, crate::rp_regist::PairResult { regist_key: format!("{:0<32}", r.regist_key), rp_key: r.rp_key, mac: r.mac, nickname: r.nickname, ..Default::default() })
}

struct Run {
    ps5: Console,
    bench: Arc<Bench>,
    play: Option<Play>,
    rx: Receiver<PlayEvent>,
}

fn go(ip: &str, o: Options, set: Settings) -> Run {
    let ps5 = Console::start(ip, o);
    let bench = Bench::new(set.video.mbps * 1000, if set.video.fps30 { 30 } else { 60 });
    let (tx, rx) = channel();
    let play = Play::start(&keys(ip), set, Video::away(), bench.clone(), move |e| drop(tx.send(e))).unwrap();
    Run { ps5, bench, play: Some(play), rx }
}

impl Run {
    fn until<T>(&self, secs: u64, f: impl Fn(&PlayEvent) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            match self.rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(e) => {
                    if let Some(t) = f(&e) {
                        return t;
                    }
                    assert!(!matches!(e, PlayEvent::Ended(_)), "{e:?}, {:?}", self.ps5.seen.errors.lock().unwrap());
                }
                Err(e) => panic!("{e}, {:?}", self.ps5.seen.errors.lock().unwrap()),
            }
        }
    }
    fn picture(&self, secs: u64) {
        self.until(secs, |e| matches!(e, PlayEvent::Picture).then_some(()));
    }
    fn wait(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
    fn hold(&self, buttons: u32, ms: u64) {
        *self.bench.pad.lock().unwrap() = Pad { buttons, ..Default::default() };
        self.wait(ms);
    }
    fn stop(&mut self) {
        let t = Instant::now();
        self.play = None;
        assert!(t.elapsed() < Duration::from_secs(2), "stopping took {:?}", t.elapsed());
        self.until(1, |e| matches!(e, PlayEvent::Ended(None)).then_some(()));
        self.wait(50);
        assert!(self.ps5.seen.messages.lock().unwrap().contains(&kind::DISCONNECT), "it said goodbye");
        self.healthy();
    }
    fn healthy(&self) {
        assert_eq!(*self.ps5.seen.errors.lock().unwrap(), [] as [String; 0]);
        assert_eq!(*self.bench.damaged.lock().unwrap(), [] as [String; 0]);
    }
    fn pressed(&self, code: &[u8]) -> bool {
        self.ps5.seen.feedback.lock().unwrap().iter().any(|(k, b)| *k == 1 && b.windows(code.len()).any(|w| w == code))
    }
}

#[test]
fn a_session_shows_every_picture_plays_the_sound_and_passes_the_buttons() {
    let mut r = go("127.0.0.31", Options::default(), Settings::default());
    r.picture(8);
    r.hold(0, 100);
    r.hold(key::B, 100);
    r.hold(key::ZR, 100);
    r.hold(key::PLUS, 200);
    r.hold(0, 100);
    r.play.as_ref().unwrap().press(crate::rp_stream::button::PS, 100);
    r.wait(1500);
    r.stop();
    let p = r.bench.pictures.lock().unwrap().clone();
    assert!(p.len() > 90, "{} pictures", p.len());
    assert!(p.iter().enumerate().all(|(i, (n, k))| *n as usize == i && *k == (i == 0)), "every picture, in order: {p:?}");
    assert_eq!(*r.bench.opened.lock().unwrap(), [(false, 1280, 720, false)]);
    assert_eq!(*r.bench.audio.lock().unwrap(), Some((48000, 2, 480)));
    let s = r.bench.sounds.lock().unwrap().clone();
    let lost = s.iter().filter(|s| s.is_none()).count();
    assert!(s.len() > 150 && lost <= 4, "{} sounds, {lost} filled in", s.len());
    let played: Vec<u16> = s.into_iter().flatten().collect();
    assert!(played.windows(2).all(|w| w[1] > w[0]), "in order");
    // Cross, R2, OPTIONS and PS, down and up.
    for c in [&[0x80, 0x88, 0xff][..], &[0x80, 0x88, 0], &[0x80, 0x87, 0xff], &[0x80, 0xac], &[0x80, 0x8c], &[0x80, 0xae], &[0x80, 0x8e]] {
        assert!(r.pressed(c), "{c:x?} in {:x?}", r.ps5.seen.feedback.lock().unwrap());
    }
    assert!(r.bench.rumbles.lock().unwrap().iter().any(|r| r.1 == 9));
    assert_eq!(r.bench.rumbles.lock().unwrap().last(), Some(&(0, 0)));
    assert_eq!(r.ps5.seen.streaming_type.load(SeqCst), 1);
    assert!(r.ps5.seen.launch.lock().unwrap().contains("\"videoCodec\":\"avc\""));
}

#[test]
fn lost_packets_are_rebuilt_and_a_keyframe_repairs_the_rest() {
    // As before version 0.6.0: the pictures between a loss and the next whole one are shown too.
    let mut r = go("127.0.0.32", Options { loss: 5, ..Default::default() }, Settings { video: Video { p1080: true, hevc: false, mbps: 15, ..Default::default() }, hold: false, ..Default::default() });
    r.picture(8);
    r.wait(4000);
    r.stop();
    let (p, sent) = (r.bench.pictures.lock().unwrap().clone(), r.ps5.seen.frames.load(SeqCst));
    assert!(p.len() as u64 > sent * 8 / 10, "{} of {sent}", p.len());
    assert!(r.ps5.seen.messages.lock().unwrap().contains(&kind::IDRREQUEST));
    assert!(p.iter().filter(|(_, k)| *k).count() > 1, "a new keyframe came");
    assert!(p.windows(2).all(|w| w[1].0 > w[0].0), "in order");
}

/// What the decoder was given, checked: after a picture that never came, the next one is a whole
/// one or a repair built on a picture that was given. Returns how many gaps and repairs.
fn nothing_built_on_a_gap(r: &Run) -> (usize, usize) {
    let (p, repairs) = (r.bench.pictures.lock().unwrap().clone(), r.bench.repairs.lock().unwrap().clone());
    let mut gaps = 0;
    for (i, w) in p.windows(2).enumerate() {
        let on = repairs.iter().find(|(n, _)| *n == w[1].0).map(|(_, on)| *on);
        if w[1].0 == w[0].0 + 1 && on.is_none() {
            continue;
        }
        gaps += 1;
        // Among the sixteen the app remembers, and so the decoder still has.
        let had = |on: u32| p[..=i].iter().rev().take(16).any(|(n, _)| *n == on);
        assert!(w[1].1 || on.is_some_and(had), "picture {} after {} is built on one the decoder never had: {:?}", w[1].0, w[0].0, &p[i.saturating_sub(4)..=i + 1]);
    }
    (gaps, repairs.len())
}

/// The PS5 is told which frames were lost and repairs with a small picture built on an older
/// one: the picture moves again without a whole new one.
#[test]
fn a_lost_picture_is_repaired_with_a_small_one() {
    let mut r = go("127.0.0.44", Options { loss: 9, ..Default::default() }, Settings { video: Video { p1080: true, hevc: false, mbps: 15, ..Default::default() }, ..Default::default() });
    r.picture(8);
    r.wait(4000);
    r.stop();
    let (p, sent) = (r.bench.pictures.lock().unwrap().clone(), r.ps5.seen.frames.load(SeqCst));
    let (gaps, repairs) = nothing_built_on_a_gap(&r);
    eprintln!("repairs: {gaps} gaps, {repairs} repairs, {} of {sent} pictures", p.len());
    assert!(gaps > 0, "the test lost nothing: {} of {sent}", p.len());
    assert!(repairs * 2 > gaps, "{repairs} repairs for {gaps} gaps");
    assert!(p.len() as u64 > sent * 6 / 10, "{} of {sent}", p.len());
    // Whole pictures were asked for now and then at most: when a repair was lost too.
    let m = r.ps5.seen.messages.lock().unwrap().clone();
    let (told, asked) = (m.iter().filter(|k| **k == kind::CORRUPTFRAME).count(), m.iter().filter(|k| **k == kind::IDRREQUEST).count());
    assert!(told > 0 && asked * 2 < told, "{told} tellings, {asked} askings");
    // Each telling starts right after the last picture the decoder was given.
    let lost = r.ps5.seen.lost.lock().unwrap().clone();
    assert!(lost.iter().all(|(a, b)| b.wrapping_sub(*a) < 0x8000), "{lost:?}");
    assert!(lost.iter().filter(|(a, _)| p.iter().any(|(n, _)| *n as u16 == a.wrapping_sub(1))).count() * 10 >= lost.len() * 9, "{lost:?}");
    assert!(r.bench.sharp.load(SeqCst) > 0);
}

/// A console that only helps with a whole picture: after three losses nothing is waited for.
#[test]
fn a_console_that_does_not_repair_is_asked_for_whole_pictures() {
    let mut r = go("127.0.0.45", Options { loss: 9, no_repairs: true, ..Default::default() }, Settings { video: Video { p1080: true, hevc: false, mbps: 15, ..Default::default() }, ..Default::default() });
    r.picture(8);
    r.wait(6000);
    r.stop();
    let (p, sent) = (r.bench.pictures.lock().unwrap().clone(), r.ps5.seen.frames.load(SeqCst));
    let (gaps, repairs) = nothing_built_on_a_gap(&r);
    let asked = r.ps5.seen.messages.lock().unwrap().iter().filter(|k| **k == kind::IDRREQUEST).count();
    eprintln!("no repairs: {gaps} gaps, {} of {sent} pictures, {asked} askings", p.len());
    assert!(gaps > 3 && repairs == 0, "{gaps} gaps, {repairs} repairs");
    assert!(p.len() as u64 > sent / 4, "{} of {sent}", p.len());
    assert!(asked >= gaps / 2, "{asked} askings for {gaps} gaps");
}

#[test]
fn a_resting_ps5_is_woken_and_its_passcode_asked_for() {
    let mut r = go("127.0.0.33", Options { asleep: true, passcode: Some("1234".into()), ..Default::default() }, Settings { video: Video { hevc: true, fps30: true, ..Default::default() }, ..Default::default() });
    r.until(5, |e| matches!(e, PlayEvent::Step(t) if t.starts_with("Waking")).then_some(()));
    assert!(!r.until(20, |e| if let PlayEvent::Passcode(again) = e { Some(*again) } else { None }));
    r.play.as_ref().unwrap().passcode(Some("9999".into()));
    assert!(r.until(5, |e| if let PlayEvent::Passcode(again) = e { Some(*again) } else { None }));
    r.play.as_ref().unwrap().passcode(Some("1234".into()));
    r.picture(8);
    r.wait(500);
    r.stop();
    assert_eq!(r.ps5.seen.wrong_passcodes.load(SeqCst), 1);
    assert_eq!(r.ps5.seen.streaming_type.load(SeqCst), 2);
    let l = r.ps5.seen.launch.lock().unwrap().clone();
    assert!(l.contains("\"videoCodec\":\"hevc\"") && l.contains("\"maxFps\":30"), "{l}");
}

#[test]
fn a_slow_decoder_skips_to_a_keyframe_instead_of_falling_behind() {
    let mut r = go("127.0.0.34", Options::default(), Settings::default());
    r.picture(8);
    r.bench.slow_ms.store(40, SeqCst);
    r.wait(1500);
    r.bench.slow_ms.store(0, SeqCst);
    r.wait(700);
    let (last, sent) = (r.bench.pictures.lock().unwrap().last().unwrap().0, r.ps5.seen.frames.load(SeqCst) as u32);
    assert!(sent - last < 8, "{last} shown, {sent} sent");
    r.stop();
    let p = r.bench.pictures.lock().unwrap().clone();
    assert!(p.windows(2).all(|w| w[1].0 == w[0].0 + 1 || w[1].1), "after a gap always a keyframe: {p:?}");
}

#[test]
fn both_buttons_open_the_menu_and_the_ps5_hears_nothing() {
    let mut r = go("127.0.0.35", Options::default(), Settings::default());
    r.picture(8);
    r.hold(0, 50);
    let p = r.play.as_ref().unwrap();
    assert!(!p.menu_asked());
    r.hold(key::PLUS | key::MINUS, 100);
    assert!(p.menu_asked());
    p.menu(true);
    r.hold(key::A, 100);
    r.hold(0, 50);
    p.menu(false);
    r.hold(0, 50);
    r.hold(key::X, 100);
    r.stop();
    assert!(r.pressed(&[0x80, 0x8b, 0xff]), "Triangle after the menu");
    assert!(!r.pressed(&[0x80, 0x89, 0xff]) && !r.pressed(&[0x80, 0xac]) && !r.pressed(&[0x80, 0xb1]));
}

#[test]
fn a_console_that_is_busy_is_asked_again_and_a_wait_can_be_given_up() {
    let mut r = go("127.0.0.36", Options { in_use: 1, ..Default::default() }, Settings::default());
    let t = r.until(8, |e| if let PlayEvent::Step(t) = e { t.contains("Trying again").then(|| t.clone()) } else { None });
    assert!(t.contains("not ready") && t.contains("15 s") || t.contains("16 s"), "{t}");
    r.picture(25);
    r.stop();
    // Right after it: the PS5 needs a moment, which can be cancelled at once.
    let (tx, rx) = channel();
    r.play = Some(Play::start(&keys("127.0.0.36"), Settings::default(), Video::away(), r.bench.clone(), move |e| drop(tx.send(e))).unwrap());
    r.rx = rx;
    r.until(3, |e| matches!(e, PlayEvent::Step(t) if t.contains("still finishing")).then_some(()));
    let t = Instant::now();
    r.play = None;
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_end_is_explained() {
    let r = go("127.0.0.37", Options { quit_after: Some(30), ..Default::default() }, Settings::default());
    r.picture(8);
    let t = r.until(5, |e| if let PlayEvent::Ended(t) = e { Some(t.clone()) } else { None }).unwrap();
    assert!(t.contains("rest mode"), "{t}");
    r.healthy();
    // Nobody there at all.
    let (tx, rx) = channel();
    let _p = Play::start(&Keys { host: "127.0.0.38".into(), ..keys("127.0.0.37") }, Settings::default(), Video::away(), r.bench.clone(), move |e| drop(tx.send(e))).unwrap();
    let end = rx.iter().find_map(|e| if let PlayEvent::Ended(t) = e { t } else { None }).unwrap();
    assert!(end.contains("does not answer"), "{end}");
}

#[test]
fn a_decoder_that_shows_nothing_is_said() {
    let r = go("127.0.0.39", Options::default(), Settings::default());
    r.bench.blind.store(true, SeqCst);
    let t = r.until(20, |e| if let PlayEvent::Ended(t) = e { Some(t.clone()) } else { None }).unwrap();
    assert!(t.contains("could not decode"), "{t}");
}
