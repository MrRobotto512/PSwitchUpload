//! What the C side (`shim/main.c`) calls. All from one thread, start first and stop last.
use std::cell::RefCell;
use std::ffi::{c_char, CStr};

use crate::app::{App, Input};
use crate::client::{Client, Config};
use crate::gfx::{Canvas, Fonts, H, W};

#[repr(C)]
pub struct Font {
    data: *const u8,
    len: usize,
}

#[repr(C)]
pub struct KeyboardAsk {
    title: [u8; 128],
    initial: [u8; 512],
    kind: u32,
    max: u32,
}

thread_local! {
    static APP: RefCell<Option<(App, Canvas)>> = const { RefCell::new(None) };
}

fn with<R>(none: R, f: impl FnOnce(&mut App, &mut Canvas) -> R) -> R {
    APP.with_borrow_mut(|a| match a {
        Some((a, c)) => f(a, c),
        None => none,
    })
}

fn put(to: &mut [u8], s: &str) {
    let mut n = s.len().min(to.len() - 1);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    to[..n].copy_from_slice(&s.as_bytes()[..n]);
    to[n] = 0;
}

/// 0, or an error number.
///
/// # Safety
/// `dir` and `elf` are C strings; `fonts` are `n` fonts that stay in memory for good.
#[no_mangle]
pub unsafe extern "C" fn ps5nx_start(dir: *const c_char, elf: *const c_char, fonts: *const Font, n: usize, light: i32) -> i32 {
    std::panic::set_hook(Box::new(|p| crate::sys::log(&format!("crashed: {p}"))));
    let s = |p| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let fonts = unsafe { std::slice::from_raw_parts(fonts, n) };
    let fonts = fonts.iter().map(|f| unsafe { std::slice::from_raw_parts(f.data, f.len) }).collect();
    let cfg = Config { dir: s(dir).into(), elf: s(elf).into(), name: "Nintendo Switch".into(), helper_port: 9120, loader_port: 9021, releases: crate::update::LATEST.into() };
    match Client::new(cfg) {
        Ok((c, rx)) => {
            APP.set(Some((App::new(c, rx, light != 0, machine()), Canvas::new(Fonts::new(fonts)))));
            0
        }
        Err(e) => {
            crate::sys::log(&format!("starting: {e}"));
            e.raw_os_error().unwrap_or(-1)
        }
    }
}

#[cfg(not(target_os = "horizon"))]
fn machine() -> std::sync::Arc<dyn crate::play::Machine> {
    crate::standin::Bench::new(10_000, 60)
}

/// The Switch itself: `shim/video.c`, `shim/audio.c`, `shim/pad.c`.
#[cfg(target_os = "horizon")]
fn machine() -> std::sync::Arc<dyn crate::play::Machine> {
    use crate::play::{Machine, Pad};
    extern "C" {
        fn ps5nx_video_open(codec: i32, w: u32, h: u32, compatible: i32) -> i32;
        fn ps5nx_video_open_soft(w: u32, h: u32, pq: i32) -> i32;
        fn ps5nx_video_crop(right: u32, bottom: u32);
        fn ps5nx_audio_open_aac(rate: u32, channels: u32, config: *const u8, len: usize) -> i32;
        fn ps5nx_video_sharp(level: i32);
        fn ps5nx_video(au: *const u8, len: usize) -> i32;
        fn ps5nx_video_close();
        fn ps5nx_audio_open(rate: u32, channels: u32, frame: u32) -> i32;
        fn ps5nx_audio(packet: *const u8, len: usize);
        fn ps5nx_audio_queued() -> u32;
        fn ps5nx_audio_close();
        fn ps5nx_pad(out: *mut Pad);
        fn ps5nx_rumble(strong: u8, weak: u8);
        fn ps5nx_urgent();
    }
    struct Switch;
    impl Machine for Switch {
        fn video_open(&self, hevc: bool, w: u32, h: u32, compatible: bool) -> bool {
            unsafe { ps5nx_video_open(hevc.into(), w, h, compatible.into()) == 0 }
        }
        fn sharp(&self, level: u8) {
            unsafe { ps5nx_video_sharp(level.into()) }
        }
        fn video(&self, au: &[u8]) -> Result<u32, i32> {
            let r = unsafe { ps5nx_video(au.as_ptr(), au.len()) };
            u32::try_from(r).map_err(|_| r)
        }
        fn video_close(&self) {
            unsafe { ps5nx_video_close() }
        }
        fn audio_open(&self, rate: u32, channels: u32, frame: u32) -> bool {
            unsafe { ps5nx_audio_open(rate, channels, frame) == 0 }
        }
        fn audio(&self, p: Option<&[u8]>) {
            unsafe { ps5nx_audio(p.map_or(std::ptr::null(), <[u8]>::as_ptr), p.map_or(0, <[u8]>::len)) }
        }
        fn audio_queued(&self) -> u32 {
            unsafe { ps5nx_audio_queued() }
        }
        fn audio_close(&self) {
            unsafe { ps5nx_audio_close() }
        }
        fn pad(&self) -> Pad {
            let mut p = Pad::default();
            unsafe { ps5nx_pad(&mut p) };
            p
        }
        fn rumble(&self, strong: u8, weak: u8) {
            unsafe { ps5nx_rumble(strong, weak) }
        }
        fn urgent(&self) {
            unsafe { ps5nx_urgent() }
        }
        fn clip_open(&self, vp9: bool, w: u32, h: u32) -> bool {
            unsafe { ps5nx_video_open(if vp9 { 2 } else { 0 }, w, h, 0) == 0 }
        }
        fn clip_open_soft(&self, w: u32, h: u32, hdr: bool) -> Option<u32> {
            // As many threads as it says: each holds one picture, the last gives one out.
            let threads = unsafe { ps5nx_video_open_soft(w, h, hdr.into()) };
            u32::try_from(threads - 1).ok()
        }
        fn clip_crop(&self, right: u32, bottom: u32) {
            unsafe { ps5nx_video_crop(right, bottom) }
        }
        fn clip_sound(&self, rate: u32, channels: u32, config: &[u8]) -> bool {
            unsafe { ps5nx_audio_open_aac(rate, channels, config.as_ptr(), config.len()) == 0 }
        }
    }
    std::sync::Arc::new(Switch)
}

/// The game's screen could not be opened.
#[no_mangle]
pub extern "C" fn ps5nx_no_screen() {
    with((), |a, _| a.no_screen());
}

/// `x` < 0: no finger on the screen. `docked`: not 0 with the picture on a TV. Returns the flags of `app.rs`.
#[no_mangle]
pub extern "C" fn ps5nx_update(down: u32, x: i32, y: i32, docked: i32, ms: u64) -> u32 {
    let touch = (x >= 0).then_some((x as f32, y as f32));
    with(crate::app::QUIT, |a, _| {
        let f = a.update(Input { down, touch, docked: docked != 0, ms });
        // The system's keyboard holds the loop for as long as it is open.
        let alive = &a.client.inner.alive;
        alive.screen.store(if f & crate::app::KEYBOARD != 0 { 0 } else { alive.now() }, std::sync::atomic::Ordering::Relaxed);
        f
    })
}

/// # Safety
/// `to` holds 720 lines of `stride` bytes, 1280 RGBA pixels each.
#[no_mangle]
pub unsafe extern "C" fn ps5nx_draw(to: *mut u8, stride: u32) {
    with((), |a, c| {
        crate::view::draw(a, c);
        for y in 0..H {
            unsafe { std::ptr::copy_nonoverlapping(c.px[y * W..].as_ptr().cast(), to.add(y * stride as usize), W * 4) };
        }
    });
}

/// 1 when there is something to ask.
#[no_mangle]
pub extern "C" fn ps5nx_keyboard(out: &mut KeyboardAsk) -> i32 {
    with(0, |a, _| match a.keyboard() {
        Some(k) => {
            put(&mut out.title, &k.title);
            put(&mut out.initial, &k.initial);
            (out.kind, out.max) = (k.kind, k.max);
            1
        }
        None => 0,
    })
}

/// # Safety
/// `text` is a C string, or null when the person closed the keyboard.
#[no_mangle]
pub unsafe extern "C" fn ps5nx_typed(text: *const c_char) {
    let t = (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned());
    with((), |a, _| a.typed(t));
}

#[no_mangle]
/// 0: everything of the app's has ended. Else threads of its network side are still running,
/// and the process has to be ended as a whole.
pub extern "C" fn ps5nx_stop() -> i32 {
    crate::sys::log("closing");
    match APP.take() {
        Some((a, _)) => i32::from(!a.close()),
        None => 0,
    }
}
