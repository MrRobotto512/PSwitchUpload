//! The Captures tab: the PS5's screenshots and clips as a grid of thumbnails, and one of them
//! over the whole screen.
use std::collections::HashMap;
use std::sync::Arc;

use super::{choice, key, App, Then};
use crate::clipplay::{Player, State as Playing};
use crate::pic::Bitmap;
use crate::shots::{Capture, Event};
use crate::transfer::{Job, State};

pub const COLS: usize = 5;
pub const ROWS: usize = 3;
/// Thumbnails kept: a few screens' worth.
const KEPT: usize = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    All,
    Pictures,
    Clips,
}

pub enum Thumb {
    Asked,
    Have(Arc<Bitmap>),
    /// The PS5 has none that can be shown.
    Missing,
}

/// One capture over the whole screen.
pub struct View {
    /// Its place among the ones the grid shows.
    pub at: usize,
    /// `None`: on its way.
    pub pic: Option<Result<Arc<Bitmap>, String>>,
    /// The line about it and the buttons' names are hidden.
    pub bare: bool,
    /// A clip that is playing.
    pub play: Option<Player>,
    /// What its bar last showed.
    pub bar: Option<(u64, u64, bool, Playing, usize)>,
}

#[derive(Default)]
pub struct Shots {
    /// `None`: not answered yet.
    pub list: Option<Result<Vec<Capture>, String>>,
    /// Clips in HDR that the list leaves out.
    pub hidden: usize,
    pub names: HashMap<String, String>,
    pub kind: Kind,
    pub cur: usize,
    /// The first row of the grid on the screen.
    pub top: usize,
    pub thumbs: HashMap<String, Thumb>,
    pub view: Option<View>,
}

impl Shots {
    /// What the grid shows: the list through the filter.
    pub fn shown(&self) -> Vec<&Capture> {
        let all = self.list.as_ref().and_then(|l| l.as_ref().ok()).map_or(&[][..], Vec::as_slice);
        all.iter().filter(|c| match self.kind {
            Kind::All => true,
            Kind::Pictures => !c.video,
            Kind::Clips => c.video,
        }).collect()
    }

    /// (screenshots, clips) in the whole list.
    pub fn counts(&self) -> (usize, usize) {
        let all = self.list.as_ref().and_then(|l| l.as_ref().ok()).map_or(&[][..], Vec::as_slice);
        let clips = all.iter().filter(|c| c.video).count();
        (all.len() - clips, clips)
    }

    /// The game a capture is of: its name when it is installed, else its ID.
    pub fn game<'a>(&'a self, c: &'a Capture) -> &'a str {
        self.names.get(c.title_id()).map_or(c.title_id(), String::as_str)
    }
}

impl App {
    pub(super) fn shots_show(&mut self) {
        if self.shots.list.is_none() || matches!(self.shots.list, Some(Err(_))) {
            self.shots.list = None;
            self.client.captures();
        } else {
            self.shots_want();
        }
    }

    /// Keeps the cursor's row on the screen and asks for the thumbnails that are missing there.
    fn shots_want(&mut self) {
        let s = &mut self.shots;
        let n = s.shown().len();
        s.cur = s.cur.min(n.saturating_sub(1));
        let row = s.cur / COLS;
        s.top = s.top.clamp(row.saturating_sub(ROWS - 1), row).min((n.div_ceil(COLS)).saturating_sub(ROWS));
        let on_screen: Vec<Capture> = s.shown().into_iter().skip(s.top * COLS).take(COLS * ROWS).cloned().collect();
        if s.thumbs.len() > KEPT {
            let keep: std::collections::HashSet<&str> = on_screen.iter().map(|c| c.path.as_str()).collect();
            s.thumbs.retain(|p, t| keep.contains(p.as_str()) || matches!(t, Thumb::Asked));
        }
        let paths = on_screen.iter().map(|c| c.path.clone()).collect();
        let wanted: Vec<Capture> = on_screen.into_iter().filter(|c| !s.thumbs.contains_key(&c.path)).collect();
        for c in &wanted {
            s.thumbs.insert(c.path.clone(), Thumb::Asked);
        }
        self.client.thumbs(paths, wanted);
    }

    /// Opens the capture under the cursor over the whole screen, or moves the open one on.
    fn shots_open(&mut self, at: usize) {
        let Some(c) = self.shots.shown().get(at).map(|c| (*c).clone()) else { return };
        let bare = self.shots.view.as_ref().is_some_and(|v| v.bare);
        self.shots.cur = at;
        self.shots_want();
        if c.video {
            // A clip shows its thumbnail until it is played.
            self.client.picture_forget();
            self.shots.view = Some(View { at, pic: Some(Err(String::new())), bare, play: None, bar: None });
        } else {
            self.shots.view = Some(View { at, pic: None, bare, play: None, bar: None });
            self.client.picture(c);
        }
    }

    /// Starts the open clip, where it lies on the PS5.
    fn shots_play(&mut self) {
        let Some(c) = self.shots.view.as_ref().and_then(|v| self.shots.shown().get(v.at).map(|c| (*c).clone())) else { return };
        if self.playing.is_some() {
            return self.say("Stop Remote Play first.", false);
        }
        let p = Player::start(self.client.inner.clone(), self.client.rt.handle().clone(), self.machine.clone(), c.path, c.size);
        if let Some(v) = &mut self.shots.view {
            v.play = Some(p);
        }
    }

    /// The clip's pictures are on the screen: the app draws over them, as over a game.
    pub fn clip_on_screen(&self) -> bool {
        self.linked.is_some() && self.tab == super::Tab::Captures && self.shots.view.as_ref().and_then(|v| v.play.as_ref()).is_some_and(|p| p.showing() && !matches!(p.state(), Playing::Failed(_)))
    }

    /// What a playing clip's bar shows is not what it showed last. It is drawn again four times
    /// a second, not with every picture, and not at all while it is hidden: drawing it takes
    /// time the clip's pictures and sound are better served with.
    pub(super) fn clip_bar_moved(&mut self) -> bool {
        let Some(v) = &mut self.shots.view else { return false };
        let Some(p) = &v.play else { return false };
        let (at, len) = p.at();
        let now = (if v.bare { 0 } else { at / 250 + 1 }, len, p.paused(), p.state(), p.note().len());
        let moved = v.bar.as_ref() != Some(&now);
        v.bar = Some(now);
        moved
    }

    /// A clip that could not be played says why, once, and is a still picture again.
    pub(super) fn shots_tick(&mut self) {
        let Some(v) = &mut self.shots.view else { return };
        if let Some(Playing::Failed(why)) = v.play.as_ref().map(Player::state) {
            v.play = None;
            self.tell("This clip does not play here", why);
            self.dirty = true;
        }
    }

    pub(super) fn shots_key(&mut self, k: u32) {
        if let Some(at) = self.shots.view.as_ref().map(|v| v.at) {
            let n = self.shots.shown().len();
            let Some(v) = &mut self.shots.view else { return };
            if let Some(p) = &v.play {
                match k {
                    key::B => v.play = None,
                    key::A if p.state() == Playing::Ended => p.again(),
                    key::A => p.toggle(),
                    key::LEFT => p.jump(-10_000),
                    key::RIGHT => p.jump(10_000),
                    key::L | key::ZL => p.jump(-60_000),
                    key::R | key::ZR => p.jump(60_000),
                    key::Y => v.bare = !v.bare,
                    _ => {}
                }
                return;
            }
            match k {
                key::B => {
                    self.shots.view = None;
                    self.client.picture_forget();
                }
                key::LEFT | key::L if at > 0 => self.shots_open(at - 1),
                key::RIGHT | key::R if at + 1 < n => self.shots_open(at + 1),
                key::Y => v.bare = !v.bare,
                key::X => self.shots_menu(),
                key::A => {
                    if matches!(v.pic, Some(Err(ref e)) if !e.is_empty()) {
                        self.shots_open(at);
                    } else if matches!(v.pic, Some(Err(_))) {
                        self.shots_play();
                    }
                }
                _ => {}
            }
            return;
        }
        let s = &mut self.shots;
        let n = s.shown().len();
        match k {
            key::MINUS => {
                (s.list, s.thumbs) = (None, HashMap::new());
                return self.shots_show();
            }
            key::A if matches!(s.list, Some(Err(_))) => return self.shots_show(),
            key::Y => {
                s.kind = match s.kind {
                    Kind::All => Kind::Pictures,
                    Kind::Pictures => Kind::Clips,
                    Kind::Clips => Kind::All,
                };
                (s.cur, s.top) = (0, 0);
            }
            _ if n == 0 => return,
            key::LEFT => s.cur = s.cur.saturating_sub(1),
            key::RIGHT => s.cur = (s.cur + 1).min(n - 1),
            key::UP => s.cur = if s.cur >= COLS { s.cur - COLS } else { s.cur },
            key::DOWN => s.cur = if s.cur + COLS < n { s.cur + COLS } else if s.cur / COLS < (n - 1) / COLS { n - 1 } else { s.cur },
            key::ZL => s.cur = s.cur.saturating_sub(COLS * ROWS),
            key::ZR => s.cur = (s.cur + COLS * ROWS).min(n - 1),
            key::A => {
                let at = s.cur;
                return self.shots_open(at);
            }
            key::X => return self.shots_menu(),
            _ => return,
        }
        self.shots_want();
    }

    fn shots_menu(&mut self) {
        let s = &self.shots;
        let at = s.view.as_ref().map_or(s.cur, |v| v.at);
        let Some(c) = s.shown().get(at).map(|c| (*c).clone()) else { return };
        let title = format!("{}, {}", s.game(&c), c.when());
        self.menu(title, vec![choice("Copy to the SD card", Then::ShotCopy(c))]);
    }

    /// Copies the capture's file as it is into the app's folder on the SD card.
    pub(super) fn shots_copy(&mut self, c: Capture) {
        let dir = self.client.inner.cfg.dir.join("captures");
        let to = dir.join(c.file()).to_string_lossy().into_owned();
        if crate::sys::bad_name(c.file()) {
            return self.tell("That name does not fit", "The SD card cannot hold a file with this capture's name.");
        }
        if self.transfers().iter().any(|t| t.state() != State::Done && t.job().to == to && !t.job().up) {
            return self.say("It is being copied already: see Transfers.", false);
        }
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return self.tell("The SD card could not be written", e.to_string());
        }
        let host = self.linked.as_ref().map_or(String::new(), |l| l.host.clone());
        self.client.inner.queue.add(Job { id: String::new(), up: false, host, name: c.file().to_string(), from: c.path.clone(), to, dir: false, skip: false, bytes: c.size, done_bytes: 0 });
        self.say(format!("Copying to {} on the SD card: see Transfers.", dir.display()), false);
    }

    pub(super) fn shots_event(&mut self, e: Event) {
        let s = &mut self.shots;
        match e {
            Event::Listed(Ok((list, names, hidden))) => {
                (s.list, s.names, s.hidden) = (Some(Ok(list)), names, hidden);
                self.shots_want();
            }
            Event::Listed(Err(e)) => s.list = Some(Err(e)),
            Event::Thumb { path, late: true, .. } => {
                // Asked for again when it is on the screen again.
                if matches!(s.thumbs.get(&path), Some(Thumb::Asked)) {
                    s.thumbs.remove(&path);
                }
                if self.tab == super::Tab::Captures && self.shots.view.is_none() {
                    self.shots_want();
                }
            }
            Event::Thumb { path, pic, .. } => {
                s.thumbs.insert(path, pic.map_or(Thumb::Missing, Thumb::Have));
            }
            Event::Picture { path, pic } => {
                let open = s.view.as_ref().and_then(|v| s.shown().get(v.at).map(|c| c.path == path)).unwrap_or(false);
                if let Some(v) = s.view.as_mut().filter(|_| open) {
                    v.pic = Some(pic);
                }
            }
        }
    }
}

impl App {
    /// A thumbnail on the screen or the open picture is on its way.
    pub(super) fn shots_loading(&self) -> bool {
        let s = &self.shots;
        match &s.view {
            Some(v) => v.pic.is_none() || v.play.as_ref().is_some_and(|p| !p.showing() && p.state() == Playing::Opening),
            None => s.shown().iter().skip(s.top * COLS).take(COLS * ROWS).any(|c| matches!(s.thumbs.get(&c.path), Some(Thumb::Asked))),
        }
    }
}
