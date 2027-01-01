//! The Captures tab: a grid of thumbnails, and one capture over the whole screen.
use super::{button, focus, spinner, Theme, FOOT, HEAD};
use crate::app::{key, App, Hit, Kind, Thumb, SHOT_COLS as COLS, SHOT_ROWS as ROWS};
use crate::gfx::{icons, rect, Canvas, Rect, H, W};
use crate::shots::THUMB;
use crate::sys::size_text;

const GAP: f32 = 11.0;
const CAPTION: f32 = 30.0;
const ROW_GAP: f32 = 8.0;

/// A picture in the middle of a box.
fn centred(c: &mut Canvas, b: &crate::pic::Bitmap, r: Rect) {
    c.picture((r.x + (r.w - b.w as f32) / 2.0).round() as i32, (r.y + (r.h - b.h as f32) / 2.0).round() as i32, b.w, b.h, &b.rgb);
}

pub fn shots(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, hints: &mut Vec<(u32, &'static str)>) {
    let s = &app.shots;
    let mid = (W as f32 / 2.0, (HEAD + H as f32 - FOOT) / 2.0);
    match &s.list {
        None => return c.label_mid(mid.0, mid.1, 20.0, t.muted, "Asking the PS5 for its screenshots and clips"),
        Some(Err(e)) => {
            for (i, l) in c.fonts.wrap(e, 20.0, 900.0).iter().enumerate() {
                c.label_mid(mid.0, mid.1 + i as f32 * 28.0 - 30.0, 20.0, t.text, l);
            }
            hints.push((key::A, "Try again"));
            return;
        }
        Some(Ok(_)) => {}
    }
    let (pictures, clips) = s.counts();
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let top = HEAD + 6.0;
    let mut all = format!("{} and {} on the PS5, newest first", count(pictures, "screenshot"), count(clips, "clip"));
    if s.hidden > 0 {
        // Said, so that nobody looks for them: the Switch cannot play those.
        all += &format!(". {} in HDR {} not shown.", count(s.hidden, "clip"), if s.hidden == 1 { "is" } else { "are" });
    }
    c.label(32.0, top + 14.0, 20.0, t.text, &all);
    let (showing, next) = match s.kind {
        Kind::All => ("Showing all", "Screenshots only"),
        Kind::Pictures => ("Showing screenshots", "Clips only"),
        Kind::Clips => ("Showing clips", "Show all"),
    };
    c.label_right(W as f32 - 32.0, top + 14.0, 18.0, t.muted, showing);
    hints.push((key::MINUS, "Refresh"));
    hints.push((key::Y, next));
    let shown = s.shown();
    if shown.is_empty() {
        c.label_mid(mid.0, mid.1 - 4.0, 24.0, t.text, if pictures + clips == 0 { "No screenshots or clips on this PS5" } else { "None of this kind" });
        if pictures + clips == 0 {
            c.label_mid(mid.0, mid.1 + 34.0, 20.0, t.muted, "Press the Create button on the PS5's controller during a game to take one.");
        }
        return;
    }
    let (tw, th) = (THUMB.0 as f32, THUMB.1 as f32);
    let grid = top + 34.0;
    for (n, cap) in shown.iter().enumerate().skip(s.top * COLS).take(COLS * ROWS) {
        let (col, row) = (n % COLS, n / COLS - s.top);
        let r = rect(28.0 + col as f32 * (tw + GAP), grid + row as f32 * (th + CAPTION + ROW_GAP), tw, th);
        if n == s.cur && app.dialog.as_ref().is_none_or(|d| d.menu) {
            focus(c, t, rect(r.x, r.y, r.w, r.h + CAPTION).grow(4.0), 8.0);
        }
        c.round(r, 0.0, t.raised);
        match s.thumbs.get(&cap.path) {
            Some(Thumb::Have(b)) => centred(c, b, r),
            Some(Thumb::Missing) => c.icon(if cap.video { icons::PLAY } else { icons::FILE }, 24.0, r.mid_x() - 20.0, r.mid_y() - 20.0, 40.0, t.muted),
            _ => spinner(c, r.mid_x(), r.mid_y(), t.muted, app.ms),
        }
        if cap.video {
            // A clip is told from a screenshot by its mark, whatever its picture.
            c.shade(rect(r.x + 8.0, r.bottom() - 36.0, 28.0, 28.0), 14.0, 0x000000, 0.7);
            c.icon(icons::PLAY, 24.0, r.x + 16.0, r.bottom() - 29.0, 14.0, 0xffffff);
        }
        let y = r.bottom() + CAPTION / 2.0;
        let when = cap.when();
        let ww = c.label_right(r.right() - 2.0, y, 15.0, t.muted, when.get(5..).unwrap_or(&when));
        let name = c.fonts.fit(&crate::lang::raw(s.game(cap)), 17.0, tw - ww - 12.0);
        c.label(r.x + 2.0, y, 17.0, t.text, &name);
        hits.push((rect(r.x, r.y, r.w, r.h + CAPTION), Hit::Item(n)));
    }
    let lines = shown.len().div_ceil(COLS);
    if lines > ROWS {
        let all = ROWS as f32 * (th + CAPTION + ROW_GAP) - ROW_GAP;
        let h = (ROWS as f32 / lines as f32 * all).max(36.0);
        c.round(rect(W as f32 - 14.0, grid + s.top as f32 / (lines - ROWS) as f32 * (all - h), 3.0, h), 1.5, t.muted);
    }
    hints.push((key::X, "Options"));
    hints.push((key::A, if shown.get(s.cur).is_some_and(|c| c.video) { "Open clip" } else { "View" }));
}

/// One capture over the whole screen: always on black, like a picture on a TV.
pub fn viewer(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>) {
    let s = &app.shots;
    c.clear(0x000000);
    let Some(v) = &s.view else { return };
    let shown = s.shown();
    let Some(cap) = shown.get(v.at) else { return };
    let whole = rect(0.0, 0.0, W as f32, H as f32);
    let mid = (W as f32 / 2.0, H as f32 / 2.0);
    match &v.pic {
        Some(Ok(b)) => centred(c, b, whole),
        None => {
            if let Some(Thumb::Have(b)) = s.thumbs.get(&cap.path) {
                centred(c, b, rect(0.0, 0.0, W as f32, H as f32 - 120.0));
            }
            spinner(c, mid.0, mid.1 + 60.0, 0xffffff, app.ms);
            c.label_mid(mid.0, mid.1 + 104.0, 20.0, 0xb8b8c0, &format!("Loading the screenshot ({})", size_text(cap.size)));
        }
        // A clip: its thumbnail, until it plays.
        Some(Err(e)) if e.is_empty() => {
            if let Some(Thumb::Have(b)) = s.thumbs.get(&cap.path) {
                centred(c, b, rect(0.0, 0.0, W as f32, H as f32 - 120.0));
            }
            if v.play.is_some() {
                spinner(c, mid.0, mid.1 + 60.0, 0xffffff, app.ms);
                c.label_mid(mid.0, mid.1 + 104.0, 20.0, 0xb8b8c0, "Opening the clip");
            } else {
                c.icon(icons::PLAY, 24.0, mid.0 - 22.0, mid.1 + 38.0, 44.0, 0xffffff);
                c.label_mid(mid.0, mid.1 + 112.0, 20.0, 0xb8b8c0, &format!("A video clip ({}). A plays it from the PS5.", size_text(cap.size)));
            }
        }
        Some(Err(e)) => {
            for (i, l) in c.fonts.wrap(e, 20.0, 900.0).iter().enumerate() {
                c.label_mid(mid.0, mid.1 + i as f32 * 28.0 - 14.0, 20.0, 0xffffff, l);
            }
        }
    }
    hits.push((rect(0.0, 0.0, W as f32 / 3.0, H as f32), Hit::Key(key::LEFT)));
    hits.push((rect(W as f32 * 2.0 / 3.0, 0.0, W as f32 / 3.0, H as f32), Hit::Key(key::RIGHT)));
    if v.bare {
        return;
    }
    let bar = rect(0.0, H as f32 - 54.0, W as f32, 54.0);
    c.shade(bar, 0.0, 0x000000, 0.66);
    let about = format!("{}   {}   {}   {} of {}", s.game(cap), cap.when(), size_text(cap.size), v.at + 1, shown.len());
    let mut x = W as f32 - 28.0;
    let a = match &v.pic {
        Some(Err(e)) if !e.is_empty() => Some("Try again"),
        Some(Err(_)) if v.play.is_none() => Some("Play"),
        _ => None,
    };
    for (k, name) in [(key::A, a.unwrap_or("")), (key::B, "Back"), (key::Y, "Hide this"), (key::X, "Options")].iter().rev().filter(|h| !h.1.is_empty()) {
        x = hint(c, t, hits, bar, x, *k, name);
    }
    let about = c.fonts.fit(&about, 18.0, x - 40.0);
    c.label(28.0, bar.mid_y(), 18.0, 0xffffff, &about);
}

/// A button and its name in the bar at the bottom, ending at `x`; returns where the next ends.
fn hint(c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, bar: Rect, x: f32, k: u32, name: &str) -> f32 {
    let w = c.fonts.width(name, 18.0);
    c.label(x - w, bar.mid_y(), 18.0, 0xffffff, name);
    button(c, t, x - w - 36.0, bar.mid_y(), k);
    hits.push((rect(x - w - 44.0, bar.y, w + 52.0, bar.h), Hit::Key(k)));
    x - w - 36.0 - 26.0
}

fn clock(ms: u64) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

/// A clip that is playing: its pictures show through everywhere nothing is drawn.
pub fn player(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>) {
    c.clear_through();
    let Some((v, p)) = app.shots.view.as_ref().and_then(|v| Some((v, v.play.as_ref()?))) else { return };
    if v.bare {
        return;
    }
    let note = p.note();
    if !note.is_empty() {
        let w = c.fonts.width(&note, 17.0) + 24.0;
        c.shade(rect(12.0, 12.0, w, 30.0), 8.0, 0, 0.65);
        c.label(24.0, 27.0, 17.0, 0xffffff, &note);
    }
    let bar = rect(0.0, H as f32 - 54.0, W as f32, 54.0);
    c.shade(bar, 0.0, 0x000000, 0.66);
    let ended = p.state() == crate::clipplay::State::Ended;
    let mut x = W as f32 - 28.0;
    for (k, name) in [(key::A, if ended { "Play again" } else if p.paused() { "Play" } else { "Pause" }), (key::B, "Back"), (key::Y, "Hide this")].iter().rev() {
        x = hint(c, t, hits, bar, x, *k, name);
    }
    let (at, len) = p.at();
    let times = if len > 0 { format!("{} / {}", clock(at.min(len)), clock(len)) } else { clock(at) };
    let tw = c.label(28.0, bar.mid_y(), 18.0, 0xffffff, &times) + 20.0;
    let track = rect(tw, bar.mid_y() - 3.0, (x - tw - 20.0).max(40.0), 6.0);
    c.round(track, 3.0, 0x5a5a60);
    if len > 0 {
        c.round(rect(track.x, track.y, (track.w * (at.min(len) as f32 / len as f32)).max(6.0), 6.0), 3.0, 0xffffff);
    }
    // Left and right of the picture skip, as the stick does.
    hits.push((rect(0.0, 0.0, W as f32 / 3.0, bar.y), Hit::Key(key::LEFT)));
    hits.push((rect(W as f32 * 2.0 / 3.0, 0.0, W as f32 / 3.0, bar.y), Hit::Key(key::RIGHT)));
}
