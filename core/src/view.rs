//! How the app looks: 1280 x 720, everything reachable with a thumb.
use crate::app::{key, App, Hit, Tab, TABS};
use crate::client::Entry;
use crate::portal::{Portal, Scene};
use crate::gfx::{icons, rect, Canvas, Rect, Rgb, H, W};
use crate::lang::raw;
use crate::sys::size_text;
use crate::transfer::State;

const HEAD: f32 = 76.0;
const FOOT: f32 = 60.0;
pub const ROW_H: f32 = 46.0;
/// Whole rows of a file list on the screen.
pub const ROWS: usize = 11;
const PANE_HEAD: f32 = 62.0;
/// Rows of the Saves list, and of the lists of the Cheats tab under their heading.
pub const SAVE_ROWS: usize = 9;
pub const CHEAT_ROWS: usize = 7;
const LIST_ROW: f32 = 62.0;

mod tab_cheats;
mod tab_saves;
mod tab_shots;

struct Theme {
    base: Rgb,
    surface: Rgb,
    raised: Rgb,
    line: Rgb,
    text: Rgb,
    muted: Rgb,
    accent: Rgb,
    solid: Rgb,
    focus: Rgb,
    good: Rgb,
    warn: Rgb,
    bad: Rgb,
}

// ps5upload's own colours (client/src/index.css).
const DARK: Theme = Theme {
    base: 0x161618, surface: 0x1f1f22, raised: 0x2c2c2f, line: 0x3a3a3e, text: 0xf5f5f7, muted: 0xa1a1a8,
    accent: 0x4da3ff, solid: 0x0a72e8, focus: 0x20364f, good: 0x32d074, warn: 0xffb340, bad: 0xff6961,
};
const LIGHT: Theme = Theme {
    base: 0xf0f0f3, surface: 0xffffff, raised: 0xf5f5f7, line: 0xd9d9de, text: 0x1d1d1f, muted: 0x5f5f66,
    accent: 0x0064d2, solid: 0x0071e3, focus: 0xdcebfc, good: 0x1a7f43, warn: 0x8a5200, bad: 0xc4252f,
};

pub fn draw(app: &mut App, c: &mut Canvas) {
    let t = if app.light { &LIGHT } else { &DARK };
    c.clip(None);
    if app.scene().is_some() {
        return portal(app, c);
    }
    if app.in_game() {
        return over_game(app, c, t);
    }
    if app.at_pad() {
        return at_pad(app, c, t);
    }
    if app.linked.is_some() && app.tab == Tab::Captures && app.shots.view.is_some() {
        let mut hits = Vec::new();
        if app.clip_on_screen() {
            tab_shots::player(app, c, t, &mut hits);
        } else {
            tab_shots::viewer(app, c, t, &mut hits);
        }
        toast(app, c, t);
        if app.dialog.is_some() {
            hits.clear();
            dialog(app, c, t, &mut hits);
        }
        app.hits = hits;
        return;
    }
    c.clear(t.base);
    let mut hits = Vec::new();
    header(app, c, t, &mut hits);
    let mut hints: Vec<(u32, &str)> = Vec::new();
    if app.linked.is_none() {
        home(app, c, t, &mut hits, &mut hints);
    } else {
        match app.tab {
            Tab::Play => play(app, c, t, &mut hits, &mut hints),
            Tab::Files => files(app, c, t, &mut hits, &mut hints),
            Tab::Transfers => transfers(app, c, t, &mut hits, &mut hints),
            Tab::Saves => tab_saves::saves(app, c, t, &mut hits, &mut hints),
            Tab::Cheats => tab_cheats::cheats(app, c, t, &mut hits, &mut hints),
            Tab::Captures => tab_shots::shots(app, c, t, &mut hits, &mut hints),
            Tab::Console => console(app, c, t, &mut hits, &mut hints),
        }
    }
    if app.dialog.is_none() {
        hints.push((key::PLUS, "Close"));
    } else {
        hints.clear();
    }
    footer(c, t, &hints, &mut hits);
    toast(app, c, t);
    if app.dialog.is_some() {
        hits.clear();
        dialog(app, c, t, &mut hits);
    }
    app.hits = hits;
}

fn header(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>) {
    c.icon(icons::LOGO, 256.0, 14.0, 6.0, 64.0, t.text);
    c.icon(icons::LOGO_CUT, 256.0, 14.0, 6.0, 64.0, t.base);
    let mid = HEAD / 2.0;
    // Connected, the tabs need the room the name takes.
    let Some(ps5) = &app.linked else {
        c.label(74.0, mid, 26.0, t.text, "PS5Upload");
        return;
    };
    let mut x = 92.0;
    x += button(c, t, x, mid, key::L) + 8.0;
    let running = app.transfers().iter().find(|x| x.active()).map(|x| x.bytes());
    for tab in TABS {
        let name = match tab {
            Tab::Play => "Play".to_string(),
            Tab::Files => "Files".to_string(),
            Tab::Transfers => match running {
                Some((n, all)) if all > 0 => format!("Transfers  {}%", n * 100 / all),
                _ => "Transfers".into(),
            },
            Tab::Saves => "Saves".into(),
            Tab::Cheats => "Cheats".into(),
            Tab::Captures => "Captures".into(),
            Tab::Console => "Console".into(),
        };
        let w = c.fonts.width(&name, 21.0) + 30.0;
        let r = rect(x, mid - 21.0, w, 42.0);
        if tab == app.tab {
            c.round(r, 21.0, t.raised);
        }
        c.label(x + 15.0, mid, 21.0, if tab == app.tab { t.text } else { t.muted }, &name);
        hits.push((r.grow(6.0), Hit::Tab(tab)));
        x += w + 4.0;
    }
    x += 4.0;
    x += button(c, t, x, mid, key::R);
    let (dot, text) = if app.up { (t.good, raw(ps5.shown()).into_owned()) } else { (t.warn, "Reconnecting".to_string()) };
    let text = c.fonts.fit(&text, 20.0, W as f32 - x - 90.0);
    let w = c.label_right(W as f32 - 28.0, mid, 20.0, t.text, &text);
    c.round(rect(W as f32 - 28.0 - w - 22.0, mid - 5.0, 10.0, 10.0), 5.0, dot);
}

/// A drawn controller button; returns its width.
fn button(c: &mut Canvas, t: &Theme, x: f32, y: f32, k: u32) -> f32 {
    let (name, wide) = match k {
        key::A => ("A", false),
        key::B => ("B", false),
        key::X => ("X", false),
        key::Y => ("Y", false),
        key::L => ("L", true),
        key::R => ("R", true),
        key::PLUS => ("+", false),
        key::MINUS => ("−", false),
        _ => ("?", false),
    };
    let (w, h, rad) = if wide { (38.0, 26.0, 8.0) } else { (28.0, 28.0, 14.0) };
    c.round(rect(x, y - h / 2.0, w, h), rad, t.text);
    c.label_mid(x + w / 2.0, y, 18.0, t.base, name);
    w
}

fn footer(c: &mut Canvas, t: &Theme, hints: &[(u32, &str)], hits: &mut Vec<(Rect, Hit)>) {
    let top = H as f32 - FOOT;
    c.round(rect(28.0, top, W as f32 - 56.0, 1.0), 0.0, t.line);
    let mid = top + FOOT / 2.0;
    let mut x = W as f32 - 36.0;
    for (k, name) in hints.iter().rev() {
        let w = c.fonts.width(name, 19.0);
        c.label(x - w, mid, 19.0, t.text, name);
        button(c, t, x - w - 38.0, mid, *k);
        hits.push((rect(x - w - 50.0, top, w + 62.0, FOOT), Hit::Key(*k)));
        x -= w + 38.0 + 30.0;
    }
}

fn focus(c: &mut Canvas, t: &Theme, r: Rect, rad: f32) {
    c.round(r, rad, t.focus);
    c.ring(r, rad, 3.0, t.accent);
}

fn bar(c: &mut Canvas, t: &Theme, r: Rect, part: f32, col: Rgb) {
    let rad = r.h / 2.0;
    c.round(r, rad, t.line);
    if part > 0.0 {
        c.round(rect(r.x, r.y, (r.w * part.min(1.0)).max(r.h), r.h), rad, col);
    }
}

/// A turning ring of dots.
fn spinner(c: &mut Canvas, x: f32, y: f32, col: Rgb, ms: u64) {
    let at = (ms / 90 % 8) as usize;
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let age = (at + 8 - i) % 8;
        c.shade(rect(x + a.cos() * 12.0 - 3.0, y + a.sin() * 12.0 - 3.0, 6.0, 6.0), 3.0, col, 1.0 - age as f32 * 0.115);
    }
}

/// A row of a list with two lines: a name over what it is, and two short notes at the right.
struct Row {
    icon: &'static str,
    name: String,
    about: String,
    right: String,
    under: String,
    /// The icon and the note at the right in the colour of "on" and "done".
    good: bool,
    /// Something is being done with it.
    spin: bool,
}

/// A card of `shown` rows from `top` down, with the cursor's row on the screen.
#[allow(clippy::too_many_arguments)]
fn list_rows(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, top: f32, rows: &[Row], cur: usize, shown: usize) {
    let shown = shown.min(((H as f32 - FOOT - 12.0 - top - 8.0) / LIST_ROW) as usize).max(1);
    let card = rect(28.0, top, W as f32 - 56.0, shown as f32 * LIST_ROW + 8.0);
    c.round(card, 14.0, t.surface);
    let cur = cur.min(rows.len().saturating_sub(1));
    let first = cur.saturating_sub(shown - 1).min(rows.len().saturating_sub(shown));
    for (n, r) in rows.iter().enumerate().skip(first).take(shown) {
        let b = rect(card.x + 4.0, card.y + 4.0 + (n - first) as f32 * LIST_ROW, card.w - 14.0, LIST_ROW);
        if n == cur && app.dialog.as_ref().is_none_or(|d| d.menu) {
            focus(c, t, b.grow(-1.0), 10.0);
        }
        if r.spin {
            spinner(c, b.x + 30.0, b.mid_y(), t.accent, app.ms);
        } else {
            c.icon(r.icon, 24.0, b.x + 18.0, b.mid_y() - 12.0, 24.0, if r.good { t.good } else { t.accent });
        }
        let two = !r.about.is_empty();
        let (y1, y2) = if two || !r.under.is_empty() { (b.y + 21.0, b.y + 44.0) } else { (b.mid_y(), b.mid_y()) };
        let rw = if r.right.is_empty() { 0.0 } else { c.label_right(b.right() - 20.0, y1, 19.0, if r.good { t.good } else { t.text }, &r.right) + 24.0 };
        let uw = if r.under.is_empty() { 0.0 } else { c.label_right(b.right() - 20.0, y2, 17.0, t.muted, &r.under) + 24.0 };
        let name = c.fonts.fit(&r.name, 21.0, b.w - 80.0 - rw);
        c.label(b.x + 60.0, if two { y1 } else { b.mid_y() }, 21.0, t.text, &name);
        if two {
            let about = c.fonts.fit(&r.about, 17.0, b.w - 80.0 - uw);
            c.label(b.x + 60.0, y2, 17.0, t.muted, &about);
        }
        hits.push((b, Hit::Item(n)));
    }
    if rows.len() > shown {
        let h = (shown as f32 / rows.len() as f32 * (card.h - 16.0)).max(36.0);
        let at = first as f32 / (rows.len() - shown) as f32 * (card.h - 16.0 - h);
        c.round(rect(card.right() - 7.0, card.y + 8.0 + at, 3.0, h), 1.5, t.muted);
    }
}

fn home(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, hints: &mut Vec<(u32, &'static str)>) {
    let found = app.home_found();
    let saved = app.home.len();
    let mut rows: Vec<(&'static str, String, String, bool)> = Vec::new();
    let states: Vec<Option<(Rgb, &'static str)>> = app.home.iter().map(|p| {
        app.presence_words(&p.host).map(|(tone, text)| (match tone {
            crate::app::Tone::Good => t.good,
            crate::app::Tone::Warn => t.warn,
            crate::app::Tone::Quiet => t.muted,
        }, text))
    }).collect();
    for p in &app.home {
        // Under a name of the person's own, the PS5's stays readable.
        let about = if p.label.is_empty() || p.name.is_empty() { p.host.clone() } else { format!("{}, {}", p.host, p.name) };
        rows.push((icons::CONSOLE, raw(p.shown()).into_owned(), raw(&about).into_owned(), true));
    }
    for f in &found {
        let name = if f.name.is_empty() { "PS5".to_string() } else { raw(&f.name).into_owned() };
        let how = if f.helper { "helper running" } else { "found on the network" };
        rows.push((icons::CONSOLE, name, format!("{}, {how}", f.host), true));
    }
    let what = if app.scan.busy { "Looking for PS5s" } else { "Find a PS5 on the network" };
    rows.push((icons::SEARCH, what.into(), if app.scan.busy { "B stops it".into() } else { String::new() }, false));
    rows.push((icons::PLUS, "Enter a PS5's address".into(), String::new(), false));
    rows.push((icons::DOWN, "Check for updates".into(), format!("Version {}", crate::update::VERSION), false));
    rows.push((icons::UP, "Tailscale: play away from home".into(), app.tail_words(), false));
    let (x, w, h, gap) = (190.0, 900.0, 72.0, 10.0);
    c.label(x, HEAD + 44.0, 30.0, t.text, "Choose your PS5");
    let shown = 6;
    let first = app.home_cur.saturating_sub(shown - 1).min(rows.len().saturating_sub(shown));
    for (n, (icon, name, about, strong)) in rows.iter().enumerate().skip(first).take(shown) {
        let r = rect(x, HEAD + 84.0 + (n - first) as f32 * (h + gap), w, h);
        c.round(r, 14.0, t.surface);
        if n == app.home_cur && app.dialog.is_none() {
            focus(c, t, r, 14.0);
        }
        if n == saved + found.len() && app.scan.busy {
            spinner(c, x + 39.0, r.mid_y(), t.accent, app.ms);
        } else {
            c.icon(icon, 24.0, x + 25.0, r.mid_y() - 14.0, 28.0, if *strong { t.text } else { t.accent });
        }
        let mut aw = if about.is_empty() { 0.0 } else { c.label_right(r.right() - 26.0, r.mid_y(), 20.0, t.muted, about) + 24.0 };
        // Whether it is on, with a dot in the same colour, left of its address.
        if let Some((col, text)) = states.get(n).copied().flatten() {
            let sw = c.label_right(r.right() - 26.0 - aw, r.mid_y(), 20.0, col, &crate::lang::ctx("PS5", text));
            c.round(rect(r.right() - 26.0 - aw - sw - 20.0, r.mid_y() - 5.0, 10.0, 10.0), 5.0, col);
            aw += sw + 20.0 + 24.0;
        }
        let name = c.fonts.fit(name, 24.0, w - 110.0 - aw);
        c.label(x + 74.0, r.mid_y(), 24.0, t.text, &name);
        hits.push((r, Hit::Item(n)));
    }
    if rows.len() == 4 {
        for (i, l) in ["The PS5 must be jailbroken, switched on, and on the same network as this Switch.", "Finding it works best with Remote Play turned on in the PS5's settings."].iter().enumerate() {
            c.label(x, HEAD + 448.0 + i as f32 * 30.0, 20.0, t.muted, l);
        }
    }
    hints.push((key::Y, "Language / Idioma"));
    if app.home_cur < saved {
        hints.push((key::X, "Options"));
    }
    hints.push((key::A, "Choose"));
}

fn files(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, hints: &mut Vec<(u32, &'static str)>) {
    let w = (W as f32 - 28.0 * 2.0 - 16.0) / 2.0;
    for side in 0..2 {
        pane(app, side, rect(28.0 + side as f32 * (w + 16.0), HEAD, w, H as f32 - HEAD - FOOT - 12.0), c, t, hits);
    }
    let p = &app.panes[app.active];
    let opens = p.marks.is_empty() && p.rows().get(p.cur).is_none_or(|e| e.dir);
    if !p.at_drives() {
        hints.push((key::Y, "Select"));
        // On a file, A opens the same menu.
        if opens {
            hints.push((key::X, "Actions"));
        }
        if !p.marks.is_empty() {
            hints.push((key::B, "Clear"));
        } else if p.path != "/" {
            hints.push((key::B, "Up"));
        }
    }
    hints.push((key::A, if opens { "Open" } else { "Actions" }));
}

/// The portal between the app and the game. Always dark, like a game's own loading screens.
fn portal(app: &mut App, c: &mut Canvas) {
    let Some(scene) = app.scene() else { return };
    let t = &DARK;
    let mut hits = Vec::new();
    let secs = app.ms as f32 / 1000.0;
    c.portal(scene, secs);
    if scene == Scene::Connecting {
        for (x, y, size, a) in Portal::specks(secs).filter(|s| s.1 < 490.0) {
            c.shade(rect(x - size / 2.0, y - size / 2.0, size, size), size / 2.0, 0xbfe2ff, a);
        }
        if let Some(d) = &app.dialog {
            let text = if d.text.is_empty() { &d.title } else { &d.text };
            for (i, l) in c.fonts.wrap(text, 20.0, 900.0).iter().take(2).enumerate() {
                c.label_mid(W as f32 / 2.0, 566.0 + i as f32 * 28.0, 20.0, t.muted, l);
            }
            for (i, ch) in d.choices.iter().enumerate() {
                let r = rect(W as f32 / 2.0 - 110.0, 630.0, 220.0, 50.0);
                focus(c, t, r, 25.0);
                c.label_mid(W as f32 / 2.0, r.mid_y(), 20.0, t.text, &ch.label);
                hits.push((r, Hit::Option(i)));
            }
        }
    }
    // The name goes before the game comes: it fades into what is behind it.
    let left = match scene {
        Scene::Connecting => 1.0,
        Scene::Opening(p) => 1.0 - p / 0.3,
        Scene::Closing(_) => 0.0,
    };
    if left > 0.0 {
        let mix = |at: u32, dark: f32| ((dark + ((t.text >> at & 255) as f32 - dark) * left) as u32) << at;
        let name = c.fonts.fit(&raw(app.playing_with()), 30.0, 900.0);
        c.label_mid(W as f32 / 2.0, 526.0, 30.0, mix(16, 8.0) | mix(8, 13.0) | mix(0, 32.0), &name);
    }
    app.hits = hits;
}

/// The game shows through everywhere nothing is drawn.
fn over_game(app: &mut App, c: &mut Canvas, t: &Theme) {
    let mut hits = Vec::new();
    c.clear_through();
    if let Some(s) = app.stats() {
        let w = c.fonts.width(s, 17.0) + 24.0;
        c.shade(rect(12.0, 12.0, w, 30.0), 8.0, 0, 0.65);
        c.label(24.0, 27.0, 17.0, 0xffffff, s);
    }
    if let Some(note) = app.seat_note() {
        let w = c.fonts.width(&note, 17.0) + 24.0;
        c.shade(rect(W as f32 - 12.0 - w, 12.0, w, 30.0), 8.0, 0, 0.65);
        c.label(W as f32 - w, 27.0, 17.0, 0xffffff, &note);
    }
    if app.dialog.is_some() {
        dialog(app, c, t, &mut hits);
        choose_back(app, c, t);
    }
    app.hits = hits;
}

/// The two buttons of a dialog while the game has the others: not the same as in the rest of
/// the app.
fn choose_back(app: &App, c: &mut Canvas, t: &Theme) {
    let (yes, no) = app.yes_no();
    let (mid, y) = (W as f32 / 2.0, H as f32 - 34.0);
    c.round(rect(mid - 136.0, y - 21.0, 272.0, 42.0), 21.0, t.surface);
    for (x, k, name) in [(mid - 118.0, yes, "Choose"), (mid + 30.0, no, "Back")] {
        button(c, t, x, y, k);
        c.label(x + 38.0, y, 19.0, t.text, name);
    }
}

/// The Switch is a second player's controller and nothing else: the game is on the TV.
fn at_pad(app: &mut App, c: &mut Canvas, t: &Theme) {
    let mut hits = Vec::new();
    c.clear(t.base);
    let (player, waiting) = app.seat().unwrap_or((0, false));
    let mid = W as f32 / 2.0;
    let card = rect(mid - 360.0, 150.0, 720.0, 380.0);
    c.round(card, 24.0, t.surface);
    c.icon(icons::PLAY, 24.0, mid - 27.0, card.y + 40.0, 54.0, t.accent);
    c.label_mid(mid, card.y + 150.0, 60.0, t.text, &format!("Player {player}"));
    let name = c.fonts.fit(&format!("on {}", app.playing_with()), 24.0, 640.0);
    c.label_mid(mid, card.y + 210.0, 24.0, t.muted, &name);
    let (col, line) = if waiting { (t.warn, "Connecting to the PS5 again") } else { (t.good, "Your buttons go to the PS5. The game is on the TV.") };
    c.label_mid(mid, card.y + 276.0, 22.0, col, line);
    c.label_mid(mid, card.y + 326.0, 20.0, t.muted, "Press − and + together for the menu and to leave");
    if app.dialog.is_some() {
        dialog(app, c, t, &mut hits);
        choose_back(app, c, t);
    }
    app.hits = hits;
}

fn play(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, hints: &mut Vec<(u32, &'static str)>) {
    let on = app.dialog.is_none();
    let host = app.linked.as_ref().map_or("", |c| &c.host);
    let r = rect(28.0, HEAD + 6.0, W as f32 - 56.0, 88.0);
    c.round(r, 14.0, t.solid);
    if on && app.play_cur == 0 {
        c.ring(r.grow(4.0), 18.0, 3.0, t.accent);
    }
    c.icon(icons::PLAY, 24.0, r.x + 26.0, r.mid_y() - 17.0, 34.0, 0xffffff);
    c.label(r.x + 82.0, r.mid_y() - 15.0, 26.0, 0xffffff, "Start Remote Play");
    let sub = if app.saved_play.keys(host).is_some() { "While playing, press − and + together for the menu" } else { "The first start pairs this Switch with the PS5" };
    c.label(r.x + 82.0, r.mid_y() + 18.0, 18.0, 0xffffff, sub);
    hits.push((r, Hit::Item(0)));
    let rows = app.play_rows();
    let h = 33.0;
    let card = rect(r.x, r.bottom() + 12.0, r.w, h * rows.len() as f32 + 8.0);
    c.round(card, 14.0, t.surface);
    for (i, (name, about, value)) in rows.iter().enumerate() {
        let b = rect(card.x + 4.0, card.y + 4.0 + i as f32 * h, card.w - 8.0, h);
        if on && app.play_cur == i + 1 {
            focus(c, t, b.grow(-1.0), 10.0);
        }
        c.label(b.x + 22.0, b.mid_y(), 20.0, t.text, name);
        c.label(b.x + 260.0, b.mid_y(), 18.0, t.muted, about);
        c.label_right(b.right() - 22.0, b.mid_y(), 20.0, t.accent, value);
        hits.push((b, Hit::Item(i + 1)));
    }
    hints.push((key::A, if app.play_cur == 0 { "Start" } else if app.play_cur + 1 >= rows.len() { "Choose" } else { "Change" }));
    hints.push((key::X, "Join as Player 2"));
}

fn when(secs: u64) -> String {
    if secs < 86_400 * 365 {
        return String::new();
    }
    // Days to a date (Howard Hinnant's civil_from_days).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y}-{m:02}-{:02}", doy - (153 * mp + 2) / 5 + 1)
}

fn pane(app: &App, side: usize, r: Rect, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>) {
    let p = &app.panes[side];
    let on = side == app.active;
    c.round(r, 14.0, t.surface);
    hits.push((r, Hit::Pane(side)));
    let x = r.x + 18.0;
    let y = r.y + PANE_HEAD / 2.0;
    let vol = app.volumes.iter().filter(|v| p.path.starts_with(&v.path)).max_by_key(|v| v.path.len());
    let free = match (p.remote, app.free, vol) {
        (false, Some((f, _)), _) => size_text(f) + " free",
        (true, _, Some(v)) if !v.writable => "read only".into(),
        (true, _, Some(v)) => size_text(v.free_bytes) + " free",
        _ => String::new(),
    };
    let fw = c.label_right(r.right() - 18.0, y, 17.0, t.muted, &free);
    let name = if p.remote { "PS5" } else { "Switch" };
    c.label(x, y - 11.0, 20.0, if on { t.accent } else { t.text }, name);
    let path = match (p.remote, p.path.as_str()) {
        (true, "") => "Drives".into(),
        (false, "/") => "SD card".into(),
        (_, s) => raw(s),
    };
    let path = if p.marks.is_empty() { path.into_owned() } else { format!("{} selected", p.marks.len()) };
    let path = c.fonts.fit(&path, 17.0, r.w - 54.0 - fw);
    c.label(x, y + 13.0, 17.0, t.muted, &path);
    let list = rect(r.x + 6.0, r.y + PANE_HEAD, r.w - 12.0, ROWS as f32 * ROW_H);
    let mid = (r.x + r.w / 2.0, list.mid_y());
    match &p.list {
        None => return c.label_mid(mid.0, mid.1, 20.0, t.muted, "Loading"),
        Some(Err(e)) => {
            for (i, l) in c.fonts.wrap(e, 20.0, r.w - 80.0).iter().enumerate() {
                c.label_mid(mid.0, mid.1 + i as f32 * 28.0 - 30.0, 20.0, t.text, l);
            }
            return;
        }
        Some(Ok(v)) if v.is_empty() => return c.label_mid(mid.0, mid.1, 20.0, t.muted, "This folder is empty"),
        _ => {}
    }
    let rows = p.rows();
    c.clip(Some(list));
    let first = p.top.floor() as usize;
    for (i, e) in rows.iter().enumerate().skip(first).take(ROWS + 1) {
        let row = rect(list.x, list.y + (i as f32 - p.top) * ROW_H, list.w, ROW_H);
        if on && i == p.cur && app.dialog.as_ref().is_none_or(|d| d.menu) {
            focus(c, t, row.grow(-1.0), 10.0);
        }
        file_row(app, p.at_drives(), p.marks.contains(&e.name), e, row, c, t);
        let y0 = row.y.max(list.y);
        hits.push((rect(row.x, y0, row.w, row.bottom().min(list.bottom()) - y0), Hit::Row(side, i)));
    }
    c.clip(None);
    if rows.len() > ROWS {
        let h = (ROWS as f32 / rows.len() as f32 * list.h).max(36.0);
        let at = p.top / (rows.len() - ROWS) as f32 * (list.h - h);
        c.round(rect(r.right() - 5.0, list.y + at, 3.0, h), 1.5, t.muted);
    }
}

fn file_row(app: &App, drives: bool, marked: bool, e: &Entry, r: Rect, c: &mut Canvas, t: &Theme) {
    let y = r.mid_y();
    let x = r.x + 14.0;
    if marked {
        c.round(rect(x - 1.0, y - 12.0, 24.0, 24.0), 12.0, t.solid);
        c.icon(icons::CHECK, 24.0, x + 3.0, y - 8.0, 16.0, 0xffffff);
    } else {
        let (i, col) = match (drives, e.dir) {
            (true, _) => (icons::DRIVE, t.accent),
            (_, true) => (icons::FOLDER, t.accent),
            _ => (icons::FILE, t.muted),
        };
        c.icon(i, 24.0, x - 1.0, y - 12.0, 24.0, col);
    }
    let mut right = r.right() - 14.0;
    let about = if drives {
        app.volumes.iter().find(|v| v.path == e.name).map_or(String::new(), |v| format!("{} free of {}", size_text(v.free_bytes), size_text(v.total_bytes)))
    } else if e.dir {
        when(e.mtime)
    } else {
        size_text(e.size)
    };
    right -= c.label_right(right, y, 17.0, t.muted, &about) + 16.0;
    let name = c.fonts.fit(&raw(&e.name), 20.0, right - x - 36.0);
    c.label(x + 36.0, y, 20.0, t.text, &name);
}

fn left_text(secs: f64) -> String {
    match secs as u64 {
        0..=59 => "less than a minute left".into(),
        s @ 60..=3599 => format!("{} min left", s / 60 + 1),
        s => format!("{} h {} min left", s / 3600, s % 3600 / 60),
    }
}

fn transfers(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, hints: &mut Vec<(u32, &'static str)>) {
    let all = app.transfers();
    if all.is_empty() {
        c.label_mid(W as f32 / 2.0, 320.0, 24.0, t.text, "No transfers");
        c.label_mid(W as f32 / 2.0, 360.0, 20.0, t.muted, "In Files, choose something and press X to copy it to the other side.");
        return;
    }
    let (h, gap, shown) = (104.0, 10.0, 5);
    let cur = app.xfer_cur.min(all.len() - 1);
    let first = cur.saturating_sub(shown - 1).min(all.len().saturating_sub(shown));
    for (n, x) in all.iter().enumerate().skip(first).take(shown) {
        let r = rect(28.0, HEAD + 6.0 + (n - first) as f32 * (h + gap), W as f32 - 56.0, h);
        c.round(r, 14.0, t.surface);
        if n == cur && app.dialog.is_none() {
            focus(c, t, r, 14.0);
        }
        let (job, state, (done, bytes), (fd, ft)) = (x.job(), x.state(), x.bytes(), x.files());
        c.icon(if job.up { icons::UP } else { icons::DOWN }, 24.0, r.x + 22.0, r.y + 20.0, 26.0, t.accent);
        let (text, col) = match &state {
            State::Waiting => ("Waiting".to_string(), t.muted),
            State::Starting => ("Reading the files".into(), t.muted),
            State::Running if done == bytes && bytes > 0 => ("Finishing".into(), t.muted),
            State::Running => (app.speed().map_or(if job.up { "Sending" } else { "Copying" }.into(), |v| format!("{}/s, {}", size_text(v as u64), left_text((bytes - done) as f64 / v))), t.text),
            State::Reconnecting => ("Waiting for the PS5".into(), t.warn),
            State::Paused => ("Paused".into(), t.warn),
            State::Done => ("Done".into(), t.good),
            State::Failed(e) => (e.clone(), t.bad),
        };
        let sizes = match state {
            State::Done => size_text(bytes),
            _ if bytes == 0 => String::new(),
            _ => format!("{} of {}", size_text(done), size_text(bytes)),
        };
        let files = if job.dir && ft > 0 && state != State::Done { format!("{fd} of {ft} files, ") } else { String::new() };
        let sw = c.label_right(r.right() - 24.0, r.y + 32.0, 18.0, t.muted, &(files + &sizes));
        let name = c.fonts.fit(&raw(&job.name), 22.0, r.w - 120.0 - sw);
        c.label(r.x + 64.0, r.y + 32.0, 22.0, t.text, &name);
        let part = if bytes == 0 { 0.0 } else { done as f32 / bytes as f32 };
        let col_bar = match state {
            State::Done => t.good,
            State::Failed(_) => t.bad,
            State::Paused | State::Reconnecting => t.warn,
            _ => t.solid,
        };
        bar(c, t, rect(r.x + 64.0, r.y + 53.0, r.w - 88.0, 6.0), if state == State::Done { 1.0 } else { part }, col_bar);
        let to = if job.up { format!("to {}", job.to) } else { format!("to SD card {}", job.to) };
        let text = c.fonts.fit(&text, 18.0, r.w - 130.0);
        let tw = c.fonts.width(&text, 18.0);
        c.label(r.x + 64.0, r.y + 80.0, 18.0, col, &text);
        let room = r.w - 88.0 - tw - 30.0;
        if room > 120.0 {
            let to = c.fonts.fit(&to, 18.0, room);
            c.label_right(r.right() - 24.0, r.y + 80.0, 18.0, t.muted, &to);
        }
        hits.push((r, Hit::Item(n)));
    }
    if all.iter().any(|x| x.state() == State::Done) {
        hints.push((key::Y, "Clear finished"));
    }
    hints.push((key::X, if all[cur].state() == State::Done { "Remove" } else { "Cancel" }));
    match all[cur].state() {
        State::Done => {}
        State::Paused | State::Failed(_) => hints.push((key::A, "Resume")),
        _ => hints.push((key::A, "Pause")),
    }
}

fn console(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, hints: &mut Vec<(u32, &'static str)>) {
    let top = HEAD + 6.0;
    let l = rect(28.0, top, 700.0, H as f32 - top - FOOT - 12.0);
    c.round(l, 14.0, t.surface);
    c.label(l.x + 24.0, l.y + 34.0, 22.0, t.text, "Storage");
    for (i, v) in app.volumes.iter().take(6).enumerate() {
        let y = l.y + 84.0 + i as f32 * 80.0;
        let used = v.total_bytes.saturating_sub(v.free_bytes);
        let part = if v.total_bytes == 0 { 0.0 } else { used as f32 / v.total_bytes as f32 };
        c.icon(icons::DRIVE, 24.0, l.x + 24.0, y - 13.0, 26.0, t.accent);
        let w = c.label_right(l.right() - 24.0, y, 18.0, t.muted, &format!("{} free of {}", size_text(v.free_bytes), size_text(v.total_bytes)));
        let name = c.fonts.fit(&raw(&v.path), 20.0, l.w - 120.0 - w);
        c.label(l.x + 62.0, y, 20.0, t.text, &name);
        bar(c, t, rect(l.x + 62.0, y + 22.0, l.w - 86.0, 8.0), part, if part > 0.92 { t.bad } else { t.solid });
    }
    if app.volumes.len() > 6 {
        c.label(l.x + 62.0, l.bottom() - 18.0, 17.0, t.muted, &format!("and {} more", app.volumes.len() - 6));
    }
    let r = rect(l.right() + 16.0, top, W as f32 - 28.0 - l.right() - 16.0, 286.0);
    c.round(r, 14.0, t.surface);
    c.label(r.x + 24.0, r.y + 34.0, 22.0, t.text, "Temperature and fan");
    let hw = app.hardware.clone().unwrap_or_default();
    let heat = |v: Option<i32>, warm, hot| match v {
        Some(v) if v >= hot => t.bad,
        Some(v) if v >= warm => t.warn,
        _ => t.text,
    };
    let none = || if app.hardware.is_some() || app.sensors_failed { "not available".to_string() } else { "…".into() };
    let show = |v: Option<i32>, unit: &str| v.map_or_else(none, |v| format!("{v}{unit}"));
    for (i, (name, text, col)) in [
        ("Processor", show(hw.cpu_temp, " °C"), heat(hw.cpu_temp, 80, 90)),
        ("Main chip", show(hw.soc_temp, " °C"), heat(hw.soc_temp, 80, 90)),
        ("Fan", show(hw.fan, "%"), t.text),
        ("Processor use", show(hw.cpu_use, "%"), t.text),
    ].into_iter().enumerate() {
        let y = r.y + 86.0 + i as f32 * 50.0;
        c.label(r.x + 24.0, y, 20.0, t.muted, name);
        c.label_right(r.right() - 24.0, y, 24.0, col, &text);
    }
    let host = app.linked.as_ref().map_or("", |c| &c.host);
    let mut y = r.bottom() + 32.0;
    for line in [&*raw(&hw.model), &app.about, &format!("Address {host}")] {
        if !line.is_empty() {
            let line = c.fonts.fit(line, 18.0, r.w - 8.0);
            c.label(r.x + 4.0, y, 18.0, t.muted, &line);
            y += 28.0;
        }
    }
    for (i, name) in ["Tailscale", "Send the helper again", "Disconnect"].iter().enumerate() {
        let b = rect(r.x, l.bottom() - 172.0 + i as f32 * 58.0, r.w, 56.0 - 2.0 * (2 - i) as f32);
        c.round(b, 14.0, t.surface);
        if app.con_cur == i && app.dialog.is_none() {
            focus(c, t, b, 14.0);
        }
        c.label_mid(b.x + b.w / 2.0, b.mid_y(), 21.0, t.text, name);
        hits.push((b, Hit::Item(i)));
    }
    hints.push((key::A, "Choose"));
}

/// In the footer's free left half, where it covers nothing; a long one grows upwards.
fn toast(app: &App, c: &mut Canvas, t: &Theme) {
    let Some((text, bad, _)) = &app.toast else { return };
    let max = if *bad { 900.0 } else { 480.0 };
    let lines = c.fonts.wrap(text, 18.0, max);
    let w = lines.iter().map(|l| c.fonts.width(l, 18.0)).fold(0.0, f32::max) + 40.0;
    let h = lines.len() as f32 * 24.0 + 16.0;
    // Under a long error the buttons' names must stay readable.
    let foot = if w > 540.0 || lines.len() > 2 { H as f32 - FOOT - 8.0 } else { H as f32 - 8.0 };
    let r = rect(28.0, foot - h, w, h);
    c.round(r, 14.0, if *bad { t.bad } else { t.text });
    for (i, l) in lines.iter().enumerate() {
        c.label(r.x + 20.0, r.y + 20.0 + i as f32 * 24.0, 18.0, t.base, l);
    }
}

fn dialog(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>) {
    let Some(d) = &app.dialog else { return };
    c.dim(if app.light { 90 } else { 150 });
    hits.push((rect(0.0, 0.0, W as f32, H as f32), Hit::Outside));
    let w = if d.menu { 520.0 } else { 720.0 };
    let title = c.fonts.wrap(&d.title, 26.0, w - 72.0);
    let title = &title[..title.len().min(3)];
    let text = if d.text.is_empty() { Vec::new() } else { c.fonts.wrap(&d.text, 20.0, w - 72.0) };
    let (bh, gap) = (58.0, 8.0);
    let mut h = 34.0 + title.len() as f32 * 34.0 + 20.0;
    if !text.is_empty() {
        h += text.len() as f32 * 30.0 + 16.0;
    }
    if d.spin {
        h += 50.0;
    }
    // A link to scan: black on white whatever the theme, with the quiet edge readers need.
    let code = if d.qr.is_empty() { None } else { qrcodegen::QrCode::encode_text(&d.qr, qrcodegen::QrCodeEcc::Medium).ok() };
    let dot = code.as_ref().map_or(0.0, |q| (236.0 / (q.size() + 8) as f32).floor().max(2.0));
    let side = code.as_ref().map_or(0.0, |q| dot * (q.size() + 8) as f32);
    if code.is_some() {
        h += side + 18.0;
    }
    h += d.choices.len() as f32 * (bh + gap) + 16.0;
    let r = rect((W as f32 - w) / 2.0, (H as f32 - h) / 2.0, w, h);
    c.round(r, 20.0, t.surface);
    hits.push((r, Hit::Pane(app.active)));
    let mut y = r.y + 44.0;
    for l in title {
        c.label(r.x + 36.0, y, 26.0, t.text, l);
        y += 34.0;
    }
    y += 10.0;
    for l in &text {
        c.label(r.x + 36.0, y, 20.0, t.muted, l);
        y += 30.0;
    }
    if let Some(q) = &code {
        let (qx, qy) = (r.x + (w - side) / 2.0, y - 6.0);
        c.round(rect(qx, qy, side, side), 8.0, 0xffffff);
        for my in 0..q.size() {
            let mut mx = 0;
            while mx < q.size() {
                // One bar for each run of dark dots in a row.
                let from = mx;
                while mx < q.size() && q.get_module(mx, my) {
                    mx += 1;
                }
                if mx > from {
                    c.round(rect(qx + dot * (from + 4) as f32, qy + dot * (my + 4) as f32, dot * (mx - from) as f32, dot), 0.0, 0x000000);
                } else {
                    mx += 1;
                }
            }
        }
        y += side + 18.0;
    }
    if d.spin {
        spinner(c, r.x + w / 2.0, y + 18.0, t.accent, app.ms);
    }
    let first = r.bottom() - 16.0 - d.choices.len() as f32 * (bh + gap);
    for (i, ch) in d.choices.iter().enumerate() {
        let b = rect(r.x + 24.0, first + i as f32 * (bh + gap), w - 48.0, bh);
        c.round(b, 12.0, t.raised);
        if i == d.cur {
            focus(c, t, b, 12.0);
        }
        let col = if ch.danger { t.bad } else { t.text };
        if d.menu {
            c.label(b.x + 24.0, b.mid_y(), 21.0, col, &ch.label);
        } else {
            c.label_mid(b.x + b.w / 2.0, b.mid_y(), 21.0, col, &ch.label);
        }
        hits.push((b, Hit::Option(i)));
    }
}
