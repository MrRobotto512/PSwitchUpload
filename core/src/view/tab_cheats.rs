//! The Cheats tab.
use super::{list_rows, spinner, Row, Theme, FOOT, HEAD};
use crate::app::{key, App, Hit};
use crate::cheats::shown;
use crate::gfx::{icons, rect, Canvas, Rect, H, W};

/// The card above a list: what it is a list of.
fn head(c: &mut Canvas, t: &Theme, title: &str, right: &str, col: crate::gfx::Rgb) -> f32 {
    let r = rect(28.0, HEAD + 6.0, W as f32 - 56.0, 64.0);
    c.round(r, 14.0, t.surface);
    let rw = if right.is_empty() { 0.0 } else { c.label_right(r.right() - 24.0, r.mid_y(), 19.0, col, right) + 24.0 };
    let title = c.fonts.fit(title, 22.0, r.w - 48.0 - rw);
    c.label(r.x + 24.0, r.mid_y(), 22.0, t.text, &title);
    r.bottom() + 10.0
}

fn middle(c: &mut Canvas, t: &Theme, top: f32, lines: &[&str]) {
    let (x, y) = (W as f32 / 2.0, (top + H as f32 - FOOT) / 2.0 - 20.0);
    for (i, l) in lines.iter().enumerate() {
        for (j, w) in c.fonts.wrap(l, if i == 0 { 24.0 } else { 20.0 }, 940.0).iter().enumerate() {
            c.label_mid(x, y + (i + j) as f32 * 34.0, if i == 0 { 24.0 } else { 20.0 }, if i == 0 { t.text } else { t.muted }, w);
        }
    }
}

pub fn cheats(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, hints: &mut Vec<(u32, &'static str)>) {
    let s = &app.cheats;
    let st = &s.status;
    let running = |id: &str| st.game_running && st.game_title_id.eq_ignore_ascii_case(id);
    if let Some(f) = &s.find {
        let n = f.found.as_ref().and_then(|r| r.as_ref().ok()).map_or(String::new(), |v| match v.len() {
            0 => String::new(),
            1 => "1 cheat file".into(),
            n if n > crate::cheats::FOUND_MAX => format!("{n} cheat files, the first {} shown", crate::cheats::FOUND_MAX),
            n => format!("{n} cheat files"),
        });
        let top = head(c, t, &format!("Cheats for “{}” in the community's lists", f.query), &n, t.muted);
        hints.push((key::B, "Back"));
        hints.push((key::X, "Search again"));
        match &f.found {
            None => {
                spinner(c, W as f32 / 2.0, (top + H as f32 - FOOT) / 2.0 - 60.0, t.accent, app.ms);
                middle(c, t, top, &["Looking in the lists on GitHub"]);
            }
            Some(Err(e)) => {
                middle(c, t, top, &["The lists could not be read", e]);
                hints.push((key::A, "Try again"));
            }
            Some(Ok(v)) if v.is_empty() => middle(c, t, top, &["Nothing found", "Try part of the game's name, or its ID as the PS5 shows it (like CUSA01234 or PPSA01234)."]),
            Some(Ok(v)) => {
                let rows: Vec<Row> = v
                    .iter()
                    .take(crate::cheats::FOUND_MAX)
                    .map(|x| Row {
                        icon: icons::DOWN,
                        name: crate::lang::raw(if x.game.is_empty() { &x.file } else { &x.game }).into_owned(),
                        about: format!("{}  ·  {}", x.file, x.list),
                        right: if x.version.is_empty() { String::new() } else { format!("for version {}", x.version) },
                        under: x.title_id.clone(),
                        good: false,
                        spin: f.adding.as_deref() == Some(x.file.as_str()),
                    })
                    .collect();
                list_rows(app, c, t, hits, top, &rows, f.cur.min(rows.len() - 1), super::CHEAT_ROWS);
                hints.push((key::A, "Add to the PS5"));
            }
        }
        return;
    }
    if let Some(g) = &s.open {
        let (word, col) = if running(&g.id) { ("Running on the PS5", t.good) } else { ("Not running: switches are kept for its next start", t.muted) };
        let top = head(c, t, &format!("{}   {}", g.name, if g.name == g.id { "" } else { &g.id }), word, col);
        hints.push((key::B, "Back"));
        hints.push((key::X, "Options"));
        match &g.mods {
            None => middle(c, t, top, &["Asking the PS5 for this game's cheats"]),
            Some(Err(e)) => {
                middle(c, t, top, &["The cheats could not be read", e]);
                hints.push((key::A, "Try again"));
            }
            Some(Ok(v)) if v.is_empty() => middle(c, t, top, &["This game's cheat files hold no cheats"]),
            Some(Ok(v)) => {
                let rows: Vec<Row> = v
                    .iter()
                    .map(|m| {
                        let note = m.note();
                        Row {
                            icon: if m.on { icons::CHECK } else { icons::PLUS },
                            name: crate::lang::raw(&m.name).into_owned(),
                            about: if note.is_empty() { crate::lang::raw(&m.desc).into_owned() } else { note },
                            right: if m.on { "On".into() } else { "Off".into() },
                            under: String::new(),
                            good: m.on,
                            spin: g.switching == Some(m.index),
                        }
                    })
                    .collect();
                list_rows(app, c, t, hits, top, &rows, g.cur, super::CHEAT_ROWS);
                hints.push((key::A, if v.get(g.cur).is_some_and(|m| m.on) { "Switch off" } else { "Switch on" }));
            }
        }
        return;
    }
    let titles = match &s.titles {
        None => return middle(c, t, HEAD, &["Asking the PS5 about its cheats"]),
        Some(Err(e)) => {
            middle(c, t, HEAD, &["Cheats could not be read", e]);
            hints.push((key::A, "Try again"));
            return;
        }
        Some(Ok(v)) => v,
    };
    let game = titles.iter().find(|x| running(&x.title_id)).map_or(st.game_title_id.as_str(), shown);
    let (word, col) = match (st.enabled, st.held, st.game_running) {
        (false, ..) => ("Off: cheats are not applied when a game starts".to_string(), t.warn),
        (true, true, _) => (format!("Paused for {game}: it closed twice right after its cheats"), t.warn),
        (true, false, true) => (format!("On  ·  {game} is running"), t.good),
        (true, false, false) => ("On  ·  no game is running".to_string(), t.good),
    };
    let top = head(c, t, "Cheat engine on the PS5", &word, col);
    hints.push((key::Y, if st.enabled { "Engine off" } else { "Engine on" }));
    hints.push((key::X, "Find cheats"));
    if titles.is_empty() {
        middle(c, t, top, &["No cheat files on the PS5 yet", "Press X to look for a game's cheats in the community's lists. Cheats change a game while it runs: use them offline, and back up the save first."]);
        return;
    }
    let rows: Vec<Row> = titles
        .iter()
        .map(|x| {
            let mut about = vec![x.title_id.clone()];
            if !x.version.is_empty() {
                about.push(format!("made for version {}", x.version));
            }
            let on = match x.enabled {
                0 => "None on".to_string(),
                n => format!("{n} on"),
            };
            Row { icon: icons::PLAY, name: crate::lang::raw(shown(x)).into_owned(), about: about.join("  ·  "), right: on, under: if x.running { "running".into() } else { String::new() }, good: x.enabled > 0, spin: false }
        })
        .collect();
    list_rows(app, c, t, hits, top, &rows, s.cur, super::CHEAT_ROWS);
    hints.push((key::A, "Open"));
}
