//! The Saves tab.
use super::{bar, list_rows, spinner, when, Row, Theme, FOOT, HEAD};
use crate::app::{key, App, Hit};
use crate::gfx::{icons, rect, Canvas, Rect, H, W};
use crate::saves::Work;
use crate::sys::size_text;

pub fn saves(app: &App, c: &mut Canvas, t: &Theme, hits: &mut Vec<(Rect, Hit)>, hints: &mut Vec<(u32, &'static str)>) {
    let s = &app.saves;
    let mut top = HEAD + 6.0;
    let mid = (W as f32 / 2.0, (HEAD + H as f32 - FOOT) / 2.0);
    if let Some((work, save)) = &s.busy {
        let r = rect(28.0, top, W as f32 - 56.0, 64.0);
        c.round(r, 14.0, t.surface);
        spinner(c, r.x + 34.0, r.mid_y(), t.accent, app.ms);
        let what = if *work == Work::Backup { "Backing up" } else { "Restoring" };
        let text = c.fonts.fit(&format!("{what} {}: {}", save.shown(), s.step), 20.0, r.w - 340.0);
        c.label(r.x + 66.0, r.mid_y(), 20.0, t.text, &text);
        if let Some((done, all)) = app.transfers().iter().find(|x| x.active()).map(|x| x.bytes()).filter(|b| b.1 > 0) {
            bar(c, t, rect(r.right() - 250.0, r.mid_y() - 4.0, 150.0, 8.0), done as f32 / all as f32, t.solid);
            c.label_right(r.right() - 24.0, r.mid_y(), 18.0, t.muted, &format!("{}%", done * 100 / all));
        }
        top += 74.0;
    }
    let list = match &s.list {
        None => return c.label_mid(mid.0, mid.1, 20.0, t.muted, "Asking the PS5 for its saves"),
        Some(Err(e)) => {
            for (i, l) in c.fonts.wrap(e, 20.0, 900.0).iter().enumerate() {
                c.label_mid(mid.0, mid.1 + i as f32 * 28.0 - 30.0, 20.0, t.text, l);
            }
            hints.push((key::A, "Try again"));
            return;
        }
        Some(Ok(v)) if v.is_empty() => {
            c.label_mid(mid.0, mid.1 - 16.0, 24.0, t.text, "No saves on this PS5");
            c.label_mid(mid.0, mid.1 + 22.0, 20.0, t.muted, "A game's save shows here once the game has saved.");
            hints.push((key::MINUS, "Refresh"));
            return;
        }
        Some(Ok(v)) => v,
    };
    let rows: Vec<Row> = list
        .iter()
        .map(|x| {
            let kept = s.of(x);
            let who = crate::lang::raw(&x.who);
            let about = [x.title_id.as_str(), if x.ps4 { "PS4 game" } else { "PS5 game" }, &*who].iter().filter(|p| !p.is_empty() && **p != x.shown()).copied().collect::<Vec<_>>().join("  ·  ");
            let backed = match kept.first() {
                None => "No backup".to_string(),
                Some(b) if kept.len() == 1 => format!("1 backup, {}", b.when()),
                Some(b) => format!("{} backups, newest {}", kept.len(), b.when()),
            };
            Row { icon: icons::FILE, name: crate::lang::raw(x.shown()).into_owned(), about, right: format!("{}   {}", size_text(x.size), when(x.mtime)), under: backed, good: !kept.is_empty(), spin: false }
        })
        .collect();
    let shown = if s.busy.is_some() { super::SAVE_ROWS - 1 } else { super::SAVE_ROWS };
    list_rows(app, c, t, hits, top, &rows, s.cur, shown);
    hints.push((key::MINUS, "Refresh"));
    hints.push((key::X, "Back up"));
    hints.push((key::A, "Options"));
}
