//! The app: what is on the screen, and what every button and tap does. Drawing is in `view.rs`.
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use crate::away::Phase;
use crate::client::{join, Client, Console, Entry, Event, Hardware, Presence, Ps5Tail, Switch, TailOp, Volume, Why};
use crate::discover::Found;
use crate::gfx::Rect;
use crate::guest::{Seat, SeatEvent};
use crate::play::{For, Machine, Play, PlayEvent, Saved, Video, LINES, RATES};
use crate::portal::{Scene, CLOSE, OPEN, SWIRL};
use crate::rp_stream::button;
use crate::update::{newer, Release, VERSION};
use crate::sys::size_text;
use crate::transfer::{Job, State, Transfer};

mod tab_cheats;
mod tab_saves;
mod tab_shots;
pub use tab_cheats::{Cheats, Find, Game};
pub use tab_saves::Saves;
pub use tab_shots::{Kind, Shots, Thumb, View, COLS as SHOT_COLS, ROWS as SHOT_ROWS};

pub mod key {
    pub const A: u32 = 1;
    pub const B: u32 = 2;
    pub const X: u32 = 4;
    pub const Y: u32 = 8;
    pub const L: u32 = 0x10;
    pub const R: u32 = 0x20;
    pub const ZL: u32 = 0x40;
    pub const ZR: u32 = 0x80;
    pub const UP: u32 = 0x100;
    pub const DOWN: u32 = 0x200;
    pub const LEFT: u32 = 0x400;
    pub const RIGHT: u32 = 0x800;
    pub const PLUS: u32 = 0x1000;
    pub const MINUS: u32 = 0x2000;
}

/// Titles of dialogs that an answer from the PS5 may replace.
const ASKING: &str = "Asking the PS5";
const ENDED: &str = "Remote Play ended";

/// What the C side gives each frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Input {
    /// Newly pressed; held directions repeat.
    pub down: u32,
    pub touch: Option<(f32, f32)>,
    /// In the dock, with the picture on a TV.
    pub docked: bool,
    pub ms: u64,
}

pub const DRAW: u32 = 1;
pub const QUIT: u32 = 2;
pub const KEYBOARD: u32 = 4;
/// Work is going on: the Switch must not fall asleep.
pub const BUSY: u32 = 8;
/// The game is on the screen; the app draws over it, and only when OVERLAY is set too.
pub const PLAY: u32 = 16;
pub const OVERLAY: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Play,
    Files,
    Transfers,
    Saves,
    Cheats,
    Captures,
    Console,
}
pub const TABS: [Tab; 7] = [Tab::Play, Tab::Files, Tab::Transfers, Tab::Saves, Tab::Cheats, Tab::Captures, Tab::Console];

/// What a touched part of the screen stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    Key(u32),
    Tab(Tab),
    Pane(usize),
    Row(usize, usize),
    Item(usize),
    Option(usize),
    Outside,
}

#[derive(Debug, Clone)]
pub enum Then {
    Nothing,
    Connect(Console),
    Launch(Console),
    Trust,
    EnterCode,
    GiveUp,
    AskAddress,
    Forget(String),
    /// Asks for the person's own name for the PS5 at this address.
    NamePs5(String),
    OwnName(String),
    Copy(Vec<Job>),
    Mkdir,
    Rename,
    AskDelete,
    Delete(bool, Vec<String>),
    MarkAll,
    Refresh,
    StopDelete,
    Toggle(Arc<Transfer>),
    AskRemove(Arc<Transfer>),
    Remove(Arc<Transfer>),
    ClearDone,
    Disconnect,
    Quit,
    Send,
    /// Remote Play with the console at this address.
    Play(String),
    PairPlay(String, bool),
    EnterPasscode,
    NoPasscode,
    PressFor(u32, u64),
    /// Asks how to join the game on the PS5 at this address as a second player.
    AskJoin(String),
    /// Joins it: with the PS5's picture on this Switch, or as a controller only.
    Join(String, bool),
    /// During Remote Play: the buttons become a second player's, or Player 1's again.
    Seat(bool),
    Stats,
    /// Remote Play once more, with the settings for where the Switch is now.
    Reconnect,
    /// Switches it on in the PS5's settings, and starts when that was the reason.
    TurnOnPlay(String, bool),
    StopPlay,
    CheckUpdate,
    /// The language the app's text is shown in from now on.
    Lang(crate::lang::Lang),
    Update(Release),
    StopUpdate,
    /// This Switch's own Tailscale: what it is doing.
    Tail,
    TailOn,
    TailOff,
    AskTailForget,
    TailForget,
    /// A new sign-in after the old one ran out.
    TailAgain,
    /// The connected PS5's own Tailscale.
    Ps5Tail,
    Ps5TailOn,
    Ps5TailOff,
    /// Reach the connected PS5 through Tailscale from home, to see it work; or stop that.
    TailTry(bool),
    /// Look for the saved PS5s among the devices of the Tailscale network.
    TailSearch,
    /// Asks for the Tailscale address of the saved PS5 at this address.
    AskTail(String),
    /// Asks which game to look for in the community's cheat lists.
    CheatFind,
    CheatAskRemove,
    /// Removes the cheat files of the game with this ID from the PS5.
    CheatRemove(String),
    SaveBackup(crate::saves::Save),
    SaveRestoreMenu(crate::saves::Save),
    SaveDeleteMenu(crate::saves::Save),
    SaveAskRestore(crate::saves::Save, crate::saves::Backup),
    SaveRestore(crate::saves::Save, crate::saves::Backup),
    SaveAskDelete(crate::saves::Backup),
    SaveDelete(crate::saves::Backup),
    /// Copies a screenshot or a clip to the SD card.
    ShotCopy(crate::shots::Capture),
}

/// How a saved PS5's state reads on the first screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warn,
    Quiet,
}

/// A dialog that follows what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    Tail,
    Ps5Tail,
}

impl std::fmt::Debug for Transfer {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Transfer({})", self.job().name)
    }
}

pub struct Choice {
    pub label: String,
    pub then: Then,
    pub danger: bool,
}

fn choice(label: &str, then: Then) -> Choice {
    Choice { label: label.into(), then, danger: false }
}
fn danger(label: &str, then: Then) -> Choice {
    Choice { label: label.into(), then, danger: true }
}

pub struct Dialog {
    pub title: String,
    pub text: String,
    pub choices: Vec<Choice>,
    pub cur: usize,
    /// A list of actions rather than a question.
    pub menu: bool,
    pub spin: bool,
    /// What B does.
    back: Then,
    /// A link drawn as a picture to scan; empty: none.
    pub qr: String,
    live: Option<Live>,
}

#[derive(Debug, Clone)]
enum Ask {
    Address,
    Code,
    Mkdir(usize),
    Rename(usize, String),
    Passcode,
    /// The person's name for the PS5 at this address.
    Name(String),
    /// The Tailscale address of the saved PS5 at this address.
    Tail(String),
    /// What to look for in the community's cheat lists.
    CheatQuery,
}

/// How long a PS5's own name may be: it has to fit its row.
const NAME_MAX: u32 = 24;

pub struct Keyboard {
    pub title: String,
    pub initial: String,
    /// 0 text, 1 a code, 2 an address.
    pub kind: u32,
    pub max: u32,
}

pub struct Pane {
    pub remote: bool,
    /// Empty on the PS5's side: its list of drives.
    pub path: String,
    pub list: Option<Result<Vec<Entry>, String>>,
    pub cur: usize,
    pub top: f32,
    pub marks: HashSet<String>,
    want: Option<String>,
}

impl Pane {
    fn new(remote: bool) -> Self {
        let path = if remote { "" } else { "/" };
        Pane { remote, path: path.into(), list: None, cur: 0, top: 0.0, marks: HashSet::new(), want: None }
    }
    pub fn rows(&self) -> &[Entry] {
        match &self.list {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }
    pub fn at_drives(&self) -> bool {
        self.remote && self.path.is_empty()
    }
    fn full(&self, name: &str) -> String {
        if self.at_drives() { name.into() } else { join(&self.path, name) }
    }
    /// The marked entries, or the one under the cursor.
    fn picked(&self) -> Vec<Entry> {
        if self.marks.is_empty() {
            self.rows().get(self.cur).cloned().into_iter().collect()
        } else {
            self.rows().iter().filter(|e| self.marks.contains(&e.name)).cloned().collect()
        }
    }
}

/// A Remote Play session, from the first question to the PS5 on.
struct Playing {
    play: Play,
    host: String,
    /// What the PS5 was asked for.
    video: Video,
    /// The PS5 is reached through Tailscale: `video` is the away settings.
    away: bool,
    /// Whether the person was asked about the other settings since the dock last changed.
    asked: bool,
    /// Starts again as soon as it has ended.
    again: bool,
    /// The game is on the screen.
    picture: bool,
    stats: String,
    /// What the PS5 is called.
    name: String,
    /// How long the portal has been opening, and closing, in ms.
    open: f32,
    came: u64,
    /// When it was started.
    began: u64,
    pictures: u32,
    shut: Option<f32>,
    /// It ended while the portal was still closing.
    ended: Option<Option<String>>,
    /// The buttons are a second player's.
    seat: Option<Seated>,
    /// No picture and no sound: a controller only, for a guest who looks at the TV.
    solo: bool,
}

/// A place as Player 2, 3 or 4 on the PS5 (`guest`).
struct Seated {
    seat: Seat,
    no: u64,
    /// 0 until the PS5 has made the controller.
    player: u8,
    /// The person has not been told yet which player they are.
    greet: bool,
    /// The way to the PS5's helper dropped and is being found again.
    waiting: bool,
    /// It is over: the buttons go nowhere until the person chooses. With what to tell them,
    /// until they have been told.
    over: bool,
    said: Option<String>,
}

pub struct Scan {
    pub found: Vec<Found>,
    pub busy: bool,
    pub ran: bool,
}

#[derive(Default)]
struct Rate {
    id: String,
    bytes: u64,
    ms: u64,
    per_s: f64,
}

struct Press {
    from: (f32, f32),
    at: (f32, f32),
    ms: u64,
    moved: bool,
    used: bool,
}

pub struct App {
    pub client: Client,
    /// Counts the starts of Remote Play.
    play_no: u64,
    /// Counts the places taken as a second player.
    seat_no: u64,
    /// A place that goes on into the next session, over a reconnect.
    carry: Option<Seated>,
    rx: Receiver<Event>,
    pub light: bool,
    pub ms: u64,
    dirty: bool,
    quit: bool,
    pub linked: Option<Console>,
    pub about: String,
    pub up: bool,
    trying: Option<Console>,
    pub tab: Tab,
    pub panes: [Pane; 2],
    pub active: usize,
    pub volumes: Vec<Volume>,
    pub hardware: Option<Hardware>,
    pub sensors_failed: bool,
    asked_hw: u64,
    pub home: Vec<Console>,
    pub home_cur: usize,
    pub scan: Scan,
    pub xfer_cur: usize,
    pub con_cur: usize,
    pub dialog: Option<Dialog>,
    ask: Option<(Ask, Keyboard)>,
    typing: Option<Ask>,
    pub toast: Option<(String, bool, u64)>,
    pub free: Option<(u64, u64)>,
    pub hits: Vec<(Rect, Hit)>,
    press: Option<Press>,
    check: Option<(u64, Vec<Job>)>,
    tag: u64,
    rate: Rate,
    ticked: u64,
    machine: Arc<dyn Machine>,
    pub saved_play: Saved,
    pub play_cur: usize,
    playing: Option<Playing>,
    pub docked: bool,
    docked_at: u64,
    /// Whose settings the Play tab shows.
    /// Whose picture settings the Play tab shows.
    pub play_for: For,
    /// Remote Play in the settings of the PS5 the app is connected to, once known.
    pub play_switch: Option<Switch>,
    overlaid: bool,
    /// Asking for or fetching a new version, with the way to stop it.
    updating: Option<Arc<AtomicBool>>,
    /// The new version is being put in place, and which one it is.
    installing: bool,
    new_version: Option<Release>,
    /// This Switch's own Tailscale, as last looked at.
    pub tail: crate::away::Summary,
    /// The connected PS5's, once it has said.
    ps5_tail: Option<Ps5Tail>,
    /// The person waits for the PS5's answer about it.
    tail_wait: bool,
    tail_asked: u64,
    /// Whether each saved PS5 answered when it was last asked, for the first screen.
    presence: std::collections::HashMap<String, Presence>,
    presence_asked: u64,
    pub cheats: Cheats,
    pub saves: Saves,
    pub shots: Shots,
}

impl App {
    pub fn new(client: Client, rx: Receiver<Event>, light: bool, machine: Arc<dyn Machine>) -> Self {
        let saved_play = Saved::load(&client.inner.cfg.dir);
        crate::lang::set(crate::lang::load(&client.inner.cfg.dir));
        let home = client.inner.consoles();
        client.list_local("/".into());
        App {
            client,
            rx,
            light,
            ms: 0,
            dirty: true,
            quit: false,
            linked: None,
            about: String::new(),
            up: false,
            trying: None,
            tab: Tab::Play,
            panes: [Pane::new(false), Pane::new(true)],
            active: 1,
            volumes: Vec::new(),
            hardware: None,
            sensors_failed: false,
            asked_hw: 0,
            play_no: 0,
            seat_no: 0,
            carry: None,
            home,
            home_cur: 0,
            scan: Scan { found: Vec::new(), busy: false, ran: false },
            xfer_cur: 0,
            con_cur: 0,
            dialog: None,
            ask: None,
            typing: None,
            toast: None,
            free: crate::sys::space(),
            hits: Vec::new(),
            press: None,
            check: None,
            tag: 0,
            rate: Rate::default(),
            ticked: 0,
            machine,
            saved_play,
            play_cur: 0,
            playing: None,
            docked: false,
            docked_at: 0,
            play_for: For::Handheld,
            play_switch: None,
            overlaid: false,
            updating: None,
            installing: false,
            new_version: None,
            tail: crate::away::summary(),
            ps5_tail: None,
            tail_wait: false,
            tail_asked: 0,
            presence: Default::default(),
            presence_asked: 0,
            cheats: Cheats::default(),
            saves: Saves::default(),
            shots: Shots::default(),
        }
    }

    /// One frame's worth of thinking; the answer says what the C side must do.
    pub fn update(&mut self, i: Input) -> u32 {
        // Opening a screen takes a moment the portal is not to skip. Otherwise it keeps the
        // clock's time, whatever the pictures per second: its length is not left to chance.
        let step = i.ms.saturating_sub(self.ms).min(50) as f32;
        self.ms = i.ms;
        if i.docked != self.docked {
            (self.docked, self.docked_at, self.play_for) = (i.docked, i.ms, if i.docked { For::Docked } else { For::Handheld });
            if let Some(p) = &mut self.playing {
                if std::mem::take(&mut p.asked) && self.dialog.as_ref().is_some_and(|d| d.choices.iter().any(|c| matches!(c.then, Then::Reconnect))) {
                    self.dialog = None;
                }
            }
            self.dirty = true;
        }
        while let Ok(e) = self.rx.try_recv() {
            self.event(e);
            self.dirty = true;
        }
        if self.playing.as_ref().is_some_and(|p| p.play.menu_asked()) && (self.in_game() || self.at_pad()) && self.dialog.is_none() {
            self.game_menu();
        }
        self.ask_dock();
        self.seat_news();
        // While the game has the buttons, they are not for the app.
        if (self.in_game() || self.at_pad()) && self.dialog.is_none() {
            self.press = None;
        } else {
            for k in 0..32 {
                if i.down >> k & 1 == 1 {
                    let (yes, no) = self.yes_no();
                    let k = 1 << k;
                    self.key(if k == yes { key::A } else if k == no { key::B } else { k });
                    self.dirty = true;
                }
            }
            self.touched(i.touch);
        }
        self.tick();
        if let Some(p) = self.playing.as_mut().filter(|p| p.picture) {
            match &mut p.shut {
                Some(s) => *s += step,
                // Still turning: see SWIRL.
                None if p.open < OPEN && self.ms.saturating_sub(p.began) < SWIRL => {}
                None => {
                    // How smooth it was, for the log.
                    if p.open < OPEN && p.open + step >= OPEN {
                        crate::sys::log(&format!("the portal: the PS5's picture came {} ms after the start, opening took {} ms and {} pictures", p.came.saturating_sub(p.began), self.ms.saturating_sub(p.came.max(p.began + SWIRL)), p.pictures));
                    }
                    p.pictures += 1;
                    p.open += step;
                }
            }
            if p.ended.is_some() && p.shut.is_none_or(|s| s >= CLOSE) {
                let why = p.ended.take().flatten();
                self.over(why);
            }
        }
        let scene = self.scene().is_some();
        self.dirty |= scene;
        let mut out = 0;
        if let Some(p) = &self.playing {
            out |= BUSY;
            p.play.menu(self.dialog.is_some());
        }
        if self.clip_on_screen() {
            // A clip's pictures are shown as a game's are, with the app's own drawing on top.
            out |= PLAY | OVERLAY | BUSY;
        } else if self.in_game() {
            out |= PLAY;
            let over = scene || self.dialog.is_some() || self.stats().is_some();
            // Nothing over the game: nothing to draw, only to take away.
            self.dirty = self.dirty && over || over != self.overlaid;
            self.overlaid = over;
            if over {
                out |= OVERLAY;
            }
        } else {
            self.overlaid = false;
        }
        if std::mem::take(&mut self.dirty) {
            out |= DRAW;
        }
        if self.quit {
            out |= QUIT;
        }
        if self.ask.is_some() {
            out |= KEYBOARD;
        }
        if self.updating.is_some() || self.client.inner.queue.running() || self.client.inner.launching.load(Ordering::Relaxed) {
            out |= BUSY;
        }
        out
    }

    /// Nothing is loading or being asked: used by the test driver.
    pub fn idle(&self) -> bool {
        let mut loading = self.linked.is_some() && self.panes.iter().any(|p| p.list.is_none());
        if self.linked.is_some() {
            let c = &self.cheats;
            loading |= match self.tab {
                Tab::Saves => self.saves.list.is_none() || self.saves.busy.is_some(),
                Tab::Cheats => c.titles.is_none() || c.open.as_ref().is_some_and(|g| g.mods.is_none() || g.switching.is_some()) || c.find.as_ref().is_some_and(|f| f.found.is_none() || f.adding.is_some()),
                Tab::Captures => self.shots.list.is_none() || self.shots_loading(),
                _ => false,
            };
        }
        !loading && !self.scan.busy && self.check.is_none() && !self.dialog.as_ref().is_some_and(|d| d.spin)
    }

    /// `false`: something of the network's is still running, and the app must not be left the
    /// gentle way.
    pub fn close(mut self) -> bool {
        let played = self.playing.take().is_none_or(|mut p| p.play.end());
        self.client.close() && played && crate::play::all_ended(std::time::Duration::from_secs(2))
    }

    /// The game is on the screen.
    pub fn in_game(&self) -> bool {
        self.playing.as_ref().is_some_and(|p| p.picture)
    }

    /// The portal, while it is on the screen.
    pub fn scene(&self) -> Option<Scene> {
        let p = self.playing.as_ref()?;
        if !p.picture {
            return self.dialog.as_ref().is_some_and(|d| d.spin).then_some(Scene::Connecting);
        }
        match p.shut {
            Some(s) => Some(Scene::Closing((s / CLOSE).min(1.0))),
            None if p.open < OPEN && self.dialog.is_none() => {
                let turning = p.open == 0.0 && self.ms.saturating_sub(p.began) < SWIRL;
                Some(if turning { Scene::Connecting } else { Scene::Opening(p.open / OPEN) })
            }
            None => None,
        }
    }

    /// The buttons that choose and go back. Over the game they are where the game has Cross and
    /// Circle.
    pub fn yes_no(&self) -> (u32, u32) {
        if (self.in_game() || self.at_pad()) && !self.saved_play.settings.by_label { (key::B, key::A) } else { (key::A, key::B) }
    }

    /// The Switch is a controller only: a second player's, with the game on the TV.
    pub fn at_pad(&self) -> bool {
        self.playing.as_ref().is_some_and(|p| p.solo && p.seat.as_ref().is_some_and(|s| s.player != 0))
    }

    /// The place as a second player: which one (0: the PS5 has not made the controller yet),
    /// and whether the way to the PS5 is being found again.
    pub fn seat(&self) -> Option<(u8, bool)> {
        let s = self.playing.as_ref()?.seat.as_ref().filter(|s| !s.over)?;
        Some((s.player, s.waiting))
    }

    /// A line over the game while the second player's controller is not there.
    pub fn seat_note(&self) -> Option<String> {
        match self.seat()? {
            (0, _) => Some("Joining as a second player".into()),
            (n, true) => Some(format!("Player {n}: connecting again")),
            _ => None,
        }
    }

    pub fn playing_with(&self) -> &str {
        self.playing.as_ref().map_or("", |p| &p.name)
    }

    /// The line over the game, when it is wanted.
    pub fn stats(&self) -> Option<&str> {
        let p = self.playing.as_ref().filter(|p| self.saved_play.settings.stats && !p.stats.is_empty())?;
        Some(&p.stats)
    }

    /// The game's screen could not be opened.
    pub fn no_screen(&mut self) {
        self.playing = None;
        // A clip asked for that screen just as a game does.
        if let Some(v) = &mut self.shots.view {
            v.play = None;
        }
        self.dialog = None;
        self.dirty = true;
        self.tell("No picture", "The Switch could not open its screen for video. Close PS5Upload and start it again in title mode: hold R while opening a game.");
    }

    pub fn transfers(&self) -> Vec<Arc<Transfer>> {
        self.client.inner.queue.all()
    }

    fn tick(&mut self) {
        if let Some((_, _, until)) = self.toast {
            if self.ms >= until {
                self.toast = None;
                self.dirty = true;
            }
        }
        let c = &self.cheats;
        let working = self.linked.is_some()
            && match self.tab {
                Tab::Saves => self.saves.busy.is_some(),
                Tab::Cheats => c.find.as_ref().is_some_and(|f| f.found.is_none() || f.adding.is_some()) || c.open.as_ref().is_some_and(|g| g.switching.is_some()),
                Tab::Captures => self.shots_loading(),
                _ => false,
            };
        let spinning = self.dialog.as_ref().is_some_and(|d| d.spin) || self.scan.busy || working;
        let every = if spinning { 50 } else { 250 };
        if self.ms < self.ticked + every {
            return;
        }
        self.ticked = self.ms;
        let running = self.transfers().into_iter().find(|t| t.active());
        if let Some(t) = &running {
            self.measure(t);
        } else {
            self.rate = Rate::default();
        }
        self.dirty |= running.is_some() || spinning;
        // The first screen says which saved PS5s are on: asked again every few seconds while it
        // is the screen that shows.
        if self.linked.is_none() && self.playing.is_none() && !self.home.is_empty() && (self.presence_asked == 0 || self.ms >= self.presence_asked + 8000) {
            self.presence_asked = self.ms.max(1);
            self.client.presence(self.home.iter().map(|c| c.host.clone()).collect());
        }
        let now = crate::away::summary();
        if now != self.tail {
            let came_up = now.phase == Phase::Running && self.tail.phase != Phase::Running;
            // A saved PS5 whose Tailscale address the Switch never learned at home is looked for
            // among the devices that may be one, whenever those change.
            let look = now.phase == Phase::Running && !now.maybe.is_empty() && (came_up || now.maybe != self.tail.maybe) && self.home.iter().any(|c| c.tail.is_empty() && !c.key.is_empty());
            self.tail = now;
            if look {
                self.client.tail_search(false);
            }
            self.dirty = true;
            match self.dialog.as_ref().and_then(|d| d.live) {
                Some(Live::Tail) => self.tail_panel(),
                Some(Live::Ps5Tail) => self.ps5_tail_panel(),
                None => {}
            }
            // The PS5 keeps a list of the devices that may reach it: this Switch has an address
            // to put on it only now.
            if let Some(c) = self.linked.as_ref().filter(|_| came_up) {
                self.client.ps5_tail(c.host.clone(), TailOp::Status, false);
            }
        }
        // While the PS5 is on its way onto Tailscale, its panel asks again.
        let settled = self.ps5_tail.as_ref().is_none_or(|t| !t.enabled || t.state == "running");
        if self.dialog.as_ref().is_some_and(|d| d.live == Some(Live::Ps5Tail)) && !settled && self.ms >= self.tail_asked + 2000 {
            self.tail_asked = self.ms;
            if let Some(c) = &self.linked {
                self.client.ps5_tail(c.host.clone(), TailOp::Status, true);
            }
        }
        if self.linked.is_some() && self.up && self.tab == Tab::Console && self.ms >= self.asked_hw + 5000 {
            self.asked_hw = self.ms;
            self.client.hardware();
        }
        if self.linked.is_some() && self.tab == Tab::Cheats {
            self.cheats_tick();
        }
        if self.linked.is_some() && self.tab == Tab::Captures {
            self.shots_tick();
            // A playing clip's bar moves on.
            self.dirty |= self.clip_on_screen() && self.clip_bar_moved();
        }

    }

    fn measure(&mut self, t: &Transfer) {
        let (id, now) = (t.job().id, t.bytes().0);
        if self.rate.id != id || t.state() != State::Running || now < self.rate.bytes {
            self.rate = Rate { id, bytes: now, ms: self.ms, per_s: 0.0 };
            return;
        }
        let dt = (self.ms - self.rate.ms) as f64 / 1000.0;
        if dt >= 0.9 {
            let v = (now - self.rate.bytes) as f64 / dt;
            self.rate.per_s = if self.rate.per_s == 0.0 { v } else { self.rate.per_s * 0.7 + v * 0.3 };
            (self.rate.bytes, self.rate.ms) = (now, self.ms);
        }
    }

    /// Bytes per second of the running transfer, once known.
    pub fn speed(&self) -> Option<f64> {
        (self.rate.per_s > 1.0).then_some(self.rate.per_s)
    }

    fn say(&mut self, text: impl Into<String>, bad: bool) {
        self.toast = Some((text.into(), bad, self.ms + if bad { 7000 } else { 3500 }));
    }

    fn busy(&mut self, title: &str, text: &str, back: Then) {
        let choices = if matches!(back, Then::Nothing) { Vec::new() } else { vec![choice("Cancel", back.clone())] };
        self.client.inner.alive.did(title);
        self.dialog = Some(Dialog { title: title.into(), text: text.into(), choices, cur: 0, menu: false, spin: true, back, qr: String::new(), live: None });
    }

    /// The last choice is the safe one, and what B does. Dangerous questions start on it.
    fn question(&mut self, title: impl Into<String>, text: impl Into<String>, choices: Vec<Choice>) {
        let back = choices.last().map_or(Then::Nothing, |c| c.then.clone());
        let cur = if choices.first().is_some_and(|c| c.danger) { choices.len() - 1 } else { 0 };
        self.dialog = Some(Dialog { title: title.into(), text: text.into(), choices, cur, menu: false, spin: false, back, qr: String::new(), live: None });
    }

    fn menu(&mut self, title: impl Into<String>, choices: Vec<Choice>) {
        self.dialog = Some(Dialog { title: title.into(), text: String::new(), choices, cur: 0, menu: true, spin: false, back: Then::Nothing, qr: String::new(), live: None });
    }

    fn tell(&mut self, title: &str, text: impl Into<String>) {
        self.question(title, text, vec![choice("OK", Then::Nothing)]);
    }

    /// A dialog that is rebuilt while it is open keeps its place.
    fn live(&mut self, live: Live, title: &str, text: String, choices: Vec<Choice>, qr: String, spin: bool) {
        // It changes under the person's thumb: unless the first choice is the next step of
        // setting up, it starts on the last one, which only closes it.
        let start = if matches!(choices[0].then, Then::TailOn | Then::TailAgain | Then::Ps5TailOn) { 0 } else { choices.len() - 1 };
        let cur = self.dialog.as_ref().filter(|d| d.live == Some(live) && d.choices.len() == choices.len()).map_or(start, |d| d.cur);
        self.dialog = Some(Dialog { title: title.into(), text, choices, cur, menu: false, spin, back: Then::Nothing, qr, live: Some(live) });
        self.dirty = true;
    }

    /// Whether the saved PS5 at `host` is on, as its row on the first screen says it; `None`
    /// until it has been asked.
    pub fn presence_words(&self, host: &str) -> Option<(Tone, &'static str)> {
        let through = self.tail.phase == Phase::Running;
        let on_tailscale = self.tail.paths.iter().find(|p| p.0 == host).map(|p| p.3);
        Some(match self.presence.get(host)? {
            Presence::On if crate::away::is_away(host) => (Tone::Good, "On, through Tailscale"),
            Presence::On => (Tone::Good, "On"),
            Presence::Rest => (Tone::Warn, "Rest mode"),
            // Silent at its own address: away from home, the Tailscale network knows more.
            Presence::Silent => match on_tailscale.filter(|_| through) {
                Some(true) => (Tone::Good, "On, through Tailscale"),
                Some(false) => (Tone::Quiet, "Off or in rest mode"),
                None => (Tone::Quiet, "No answer"),
            },
        })
    }

    /// What the row on the first screen says.
    pub fn tail_words(&self) -> String {
        match &self.tail.phase {
            Phase::Off => "Off".into(),
            Phase::Starting => "Connecting".into(),
            Phase::NeedsLogin(_) => "Waiting for you to sign in".into(),
            Phase::WaitApproval => "Waiting for approval".into(),
            Phase::Running => self.tail.ip.map_or("On".into(), |ip| format!("On, {ip}")),
            Phase::Paused => "No network".into(),
            Phase::SignedOut => "Signed out".into(),
        }
    }

    /// This Switch's own Tailscale: what it is doing, and what can be done about it.
    fn tail_panel(&mut self) {
        let s = self.tail.clone();
        let (mut choices, mut qr, mut spin) = (Vec::new(), String::new(), false);
        let mut text = match &s.phase {
            Phase::Off => {
                choices.push(choice(if s.signed { "Turn on" } else { "Sign in to Tailscale" }, Then::TailOn));
                "Play your PS5 from anywhere through your own Tailscale network, with no ports opened on your router. This Switch joins it as a device of its own. The PS5 joins it too: connect to it at home and choose Tailscale in its Console tab.".to_string()
            }
            Phase::Starting => {
                spin = true;
                choices.push(choice("Turn off", Then::TailOff));
                "Connecting to Tailscale.".into()
            }
            Phase::NeedsLogin(url) => {
                qr = url.clone();
                choices.push(choice("Cancel the sign-in", Then::TailOff));
                format!("Scan this with your phone, or open {url} on any device, and sign in to your Tailscale account. Nothing is typed on the Switch, and this screen goes on by itself.")
            }
            Phase::WaitApproval => {
                choices.push(choice("Turn off", Then::TailOff));
                "Signed in. Your Tailscale network has its owner approve new devices: approve this Switch on Tailscale's admin page, under Machines.".into()
            }
            Phase::Running => {
                if self.home.iter().any(|c| c.tail.is_empty() && !c.key.is_empty()) {
                    choices.push(choice("Look for my PS5s", Then::TailSearch));
                }
                choices.push(choice("Turn off", Then::TailOff));
                choices.push(danger("Sign out", Then::AskTailForget));
                let me = match s.ip {
                    Some(ip) => format!("This Switch is on your Tailscale network as {}, at {ip}.", s.name),
                    None => "This Switch is on your Tailscale network.".into(),
                };
                let reach = match s.reachable {
                    0 => "No saved PS5 is known on Tailscale yet. At home, connect to your PS5 and choose Tailscale in its Console tab; away from home, choose “Look for my PS5s”.".to_string(),
                    1 => "1 saved PS5 can be reached away from home. Keep it switched on: in rest mode it leaves Tailscale.".into(),
                    n => format!("{n} saved PS5s can be reached away from home. Keep them switched on: in rest mode they leave Tailscale."),
                };
                format!("{me} {reach}")
            }
            Phase::Paused => {
                choices.push(choice("Turn off", Then::TailOff));
                "There is no network right now. Tailscale connects again by itself.".into()
            }
            Phase::SignedOut => {
                choices.push(choice("Sign in again", Then::TailAgain));
                choices.push(choice("Turn off", Then::TailOff));
                "The sign-in of this Switch ran out, or it was removed from your Tailscale network.".into()
            }
        };
        if !s.warn.is_empty() && s.phase == Phase::Running {
            text = format!("{text} Tailscale says: {}.", s.warn.trim_end_matches('.'));
        }
        if !s.error.is_empty() && s.phase != Phase::Running && s.phase != Phase::Off {
            text = format!("{text} The last problem: {}.", s.error.trim_end_matches('.'));
        }
        choices.push(choice("Close", Then::Nothing));
        self.live(Live::Tail, "Tailscale", text, choices, qr, spin);
    }

    /// The connected PS5's own Tailscale device, which its helper runs.
    fn ps5_tail_panel(&mut self) {
        let Some(t) = self.ps5_tail.clone() else { return };
        let (mut choices, mut qr, mut spin) = (Vec::new(), String::new(), false);
        let mine = self.tail.ip.filter(|_| self.tail.phase == Phase::Running);
        let host = self.linked.as_ref().map_or(String::new(), |c| c.host.clone());
        // Through Tailscale the app changes nothing about the way it came.
        let (away, tried) = (crate::away::is_away(&host), crate::away::is_forced(&host));
        let mut text = match (t.enabled, t.state.as_str()) {
            (true, "running") if away => {
                if tried {
                    choices.push(choice("Back to the home network", Then::TailTry(false)));
                }
                let how = crate::away::words_shown(&host, &self.tail).unwrap_or("through Tailscale".into());
                format!("This PS5 is reached {how} right now{}. Remote Play, files and transfers work this way; sending the helper needs your home network.", if tried { ", because you are trying it" } else { "" })
            }
            (false, _) => {
                choices.push(choice("Put this PS5 on Tailscale", Then::Ps5TailOn));
                "This PS5 is not on Tailscale. On your Tailscale network this Switch reaches it from anywhere. The PS5 serves only Remote Play and PS5Upload there, and only to the devices on its own list.".to_string()
            }
            (true, "needs-login") if !t.login_url.is_empty() => {
                qr = t.login_url.clone();
                choices.push(choice("Cancel", Then::Ps5TailOff));
                format!("Scan this with your phone, or open {} on any device, and sign in to your Tailscale account to add the PS5. This screen goes on by itself.", t.login_url)
            }
            (true, "running") => {
                let ready = mine.is_some_and(|me| t.allow_all || t.allowed.contains(&me));
                if ready {
                    choices.push(choice("Try it now, from home", Then::TailTry(true)));
                }
                choices.push(choice("Take it off Tailscale", Then::Ps5TailOff));
                let it = match t.ip {
                    Some(ip) => format!("This PS5 is on your Tailscale network as {}, at {ip}.", t.name),
                    None => "This PS5 is on your Tailscale network.".into(),
                };
                let me = match mine {
                    Some(me) if t.allow_all || t.allowed.contains(&me) => "This Switch may reach it from anywhere. Keep the PS5 switched on: in rest mode it leaves Tailscale.",
                    Some(_) => "This Switch is not on its list of devices yet. Close this and open it again in a moment.",
                    None => "This Switch is not on Tailscale itself yet: choose “This Switch” below.",
                };
                format!("{it} {me}")
            }
            (true, "wait-approval") => {
                choices.push(choice("Take it off Tailscale", Then::Ps5TailOff));
                "The PS5 is signed in. Your Tailscale network has its owner approve new devices: approve the PS5 on Tailscale's admin page, under Machines.".into()
            }
            (true, state) => {
                spin = true;
                choices.push(choice("Take it off Tailscale", Then::Ps5TailOff));
                format!("The PS5 is connecting to Tailscale ({state}).")
            }
        };
        if !t.error.is_empty() && t.state != "running" && t.enabled {
            text = format!("{text} The last problem: {}.", t.error.trim_end_matches('.'));
        }
        choices.push(choice(&format!("This Switch: {}", self.tail_words()), Then::Tail));
        choices.push(choice("Close", Then::Nothing));
        self.live(Live::Ps5Tail, "Tailscale on the PS5", text, choices, qr, spin);
    }

    fn look_at_switch(&self, why: Why) {
        if let Some(c) = &self.linked {
            self.client.play_switch(c.host.clone(), why);
        }
    }

    /// It is a setting of the PS5, so only when the person says so.
    fn ask_turn_on(&mut self, yes: Then) {
        let (title, text, yes) = if self.play_switch == Some(Switch::NotForUser) {
            ("Allow the PS5's user?", "Remote Play itself is on. The PS5 also has a permission for each user, and it reports none for the one who is signed in. PS5Upload can give it.", choice("Allow", yes))
        } else {
            ("Turn on Remote Play?", "Remote Play is switched off in the PS5's settings. PS5Upload can switch it on there.", choice("Turn it on", yes))
        };
        self.question(title, text, vec![yes, choice("Cancel", Then::Nothing)]);
    }

    // ---- what the client reports

    fn event(&mut self, e: Event) {
        // An answer to something given up on.
        let wanted = self.trying.is_some();
        match e {
            Event::Presence { host, state } => {
                if self.presence.insert(host, state) != Some(state) {
                    self.dirty = true;
                }
            }
            Event::TailFound { asked, found } => {
                self.home = self.client.inner.consoles();
                self.tail_wait = false;
                let names: Vec<String> = found.iter().filter_map(|(h, _)| self.home.iter().find(|c| c.host == *h)).map(|c| c.shown().to_string()).collect();
                if asked {
                    self.dialog = None;
                }
                match names.len() {
                    0 if asked => self.tell("No saved PS5 answered on Tailscale", "A PS5 is found when it is switched on, its own Tailscale is on, and this Switch is on its list of devices: all three are set from its Console tab at home, or in PS5Upload on a computer there. You can also type its Tailscale address: X on the saved PS5, then Tailscale address."),
                    0 => {}
                    _ => self.say(format!("Found on Tailscale: {}. It can be reached away from home now.", names.join(", ")), false),
                }
            }
            Event::TailTried { host, on, done } => match done {
                // Connected again, the other way.
                Ok(()) => {
                    if let Some(c) = self.home.iter().find(|c| c.host == host).cloned() {
                        self.client.disconnect();
                        self.linked = None;
                        self.run(Then::Connect(c));
                    }
                }
                Err(e) => self.tell(if on { "Tailscale could not be tried" } else { "Tailscale" }, e),
            },
            Event::TailSet(r) => {
                if let Err(e) = r {
                    self.tell("Tailscale did not start", e);
                }
            }
            Event::Tail { host, asked, state } => {
                if self.linked.as_ref().is_none_or(|c| c.host != host) {
                    return;
                }
                let looking = std::mem::take(&mut self.tail_wait) || self.dialog.as_ref().is_some_and(|d| d.live == Some(Live::Ps5Tail));
                match state {
                    Ok(t) => {
                        self.ps5_tail = Some(t);
                        self.home = self.client.inner.consoles();
                        if asked && looking {
                            self.ps5_tail_panel();
                        }
                    }
                    Err(e) if asked && looking => self.tell("Tailscale on the PS5", e),
                    Err(e) => crate::sys::log(&format!("tailscale: {host} did not say: {e}")),
                }
            }
            Event::Linked { host, name, about } => {
                if !wanted {
                    return self.client.disconnect();
                }
                self.trying = None;
                self.dialog = None;
                self.home = self.client.inner.consoles();
                self.home_cur = 0;
                let label = self.home.iter().find(|c| c.host == host).map_or(String::new(), |c| c.label.clone());
                self.linked = Some(Console { host: host.clone(), name, label, ..Default::default() });
                self.ps5_tail = None;
                (self.about, self.up, self.tab, self.active) = (about, true, Tab::Play, 1);
                self.panes[1] = Pane::new(true);
                self.hardware = None;
                self.sensors_failed = false;
                self.asked_hw = 0;
                self.client.volumes();
                self.play_switch = None;
                (self.cheats, self.saves, self.shots) = Default::default();
                self.look_at_switch(Why::Show);
                let left = self.transfers().iter().filter(|t| t.state() == State::Paused && t.job().host == host).count();
                match left {
                    0 => {}
                    1 => self.say("1 unfinished transfer can go on: see Transfers.", false),
                    n => self.say(format!("{n} unfinished transfers can go on: see Transfers."), false),
                }
            }
            Event::NeedCode { name, .. } if wanted => self.question(
                format!("Pair with {}", named(&name)),
                "The PS5 is showing a six-digit code. You have one minute to enter it. This is needed only once.",
                vec![choice("Enter the code", Then::EnterCode), choice("Cancel", Then::GiveUp)],
            ),
            Event::Unknown { name, .. } if wanted => self.question(
                format!("Is {} yours?", named(&name)),
                "This PS5 says it knows this Switch, but this app has never paired with it. Go on only if it is your PS5.",
                vec![choice("It is mine", Then::Trust), choice("Cancel", Then::GiveUp)],
            ),
            Event::CodeWrong(t) => {
                if let Some(c) = self.trying.clone() {
                    self.question("Not paired", t, vec![choice("Try again", Then::Connect(c)), choice("Cancel", Then::GiveUp)]);
                }
            }
            Event::NoHelper { host } => {
                if let Some(c) = self.trying.clone() {
                    self.question(
                        "The helper is not running",
                        format!("Nothing answered at {host}. If the PS5 is on and jailbroken, with an ELF loader running, the helper can be sent now. It pairs with this Switch by itself."),
                        vec![choice("Send the helper", Then::Launch(c)), choice("Cancel", Then::GiveUp)],
                    );
                }
            }
            Event::PairingClosed { .. } => {
                if let Some(c) = self.trying.clone() {
                    self.question(
                        "The PS5 takes no new devices now",
                        "The helper is running, but its time for pairing is over. Sending the helper again pairs this Switch by itself. It stops what other devices are doing on the PS5.",
                        vec![choice("Send the helper", Then::Launch(c)), choice("Cancel", Then::GiveUp)],
                    );
                }
            }
            Event::OtherConsole { host } => {
                if let Some(c) = self.trying.clone() {
                    let new = Console { key: String::new(), ..c };
                    self.question(
                        "This is not the same PS5",
                        format!("The device at {host} is not the one you paired with. That is normal after the helper's data was deleted, or when your router gave the address to another PS5. Pair with it as a new one?"),
                        vec![choice("Pair as new", Then::Connect(new)), choice("Cancel", Then::GiveUp)],
                    );
                }
            }
            Event::LinkFailed { text, .. } if wanted => {
                self.trying = None;
                self.tell("Could not connect", text);
            }
            Event::Launch(t) if wanted => self.busy("Starting the helper on the PS5", &t, Then::Nothing),
            Event::LaunchFailed(t) => {
                self.trying = None;
                self.linked = None;
                self.tell("The helper did not start", t);
            }
            Event::NeedCode { .. } | Event::Unknown { .. } | Event::LinkFailed { .. } | Event::Launch(_) => {}
            Event::Paired(k) => {
                let host = k.host.clone();
                self.play_switch = Some(Switch::On);
                self.saved_play.put(k);
                self.save_play();
                self.run(Then::Play(host));
            }
            Event::PlayOff { host, everyone } => {
                self.play_switch = Some(if everyone { Switch::Off } else { Switch::NotForUser });
                self.ask_turn_on(Then::PairPlay(host, true));
            }
            Event::PlaySwitch { host, why, state } => {
                if self.linked.as_ref().is_none_or(|c| c.host != host) {
                    return;
                }
                self.play_switch = state.as_ref().ok().copied();
                let showing = |t: &str| self.dialog.as_ref().is_some_and(|d| d.title == t);
                match (why, state) {
                    (Why::Asked, _) if !showing(ASKING) => {}
                    (Why::Asked, Err(t)) => self.tell("Could not ask the PS5", t),
                    (Why::Asked, Ok(Switch::On)) => self.tell("Remote Play is on", "The PS5 says it is on, also for its user. If the PS5 still refuses this Switch, choose Pair again."),
                    (Why::Asked, Ok(_)) => self.ask_turn_on(Then::TurnOnPlay(host, false)),
                    // The reason why nothing started.
                    (Why::Failed, Ok(Switch::Off | Switch::NotForUser)) if showing(ENDED) => self.ask_turn_on(Then::TurnOnPlay(host, true)),
                    _ => {}
                }
            }
            Event::PlayTurnedOn { host, start, done } => {
                if self.linked.as_ref().is_none_or(|c| c.host != host) {
                    return;
                }
                self.dialog = None;
                match done {
                    Err(t) => {
                        self.look_at_switch(Why::Show);
                        self.tell("Remote Play is not on", t);
                    }
                    Ok(()) => {
                        self.play_switch = Some(Switch::On);
                        if start {
                            self.run(Then::Play(host));
                        } else {
                            self.say("Remote Play is on.", false);
                        }
                    }
                }
            }
            Event::PairFailed(t) => self.tell("Remote Play did not pair", t),
            // One that was given up may still report: it is not the one on the screen.
            Event::Play(no, e) if no == self.play_no => self.played(e),
            Event::Play(..) => {}
            Event::Seat(no, e) => self.seated(no, e),
            Event::Release(r) => self.released(r),
            Event::UpdateProgress(n) => {
                if let (Some(d), Some(r), true) = (&mut self.dialog, &self.new_version, self.updating.is_some()) {
                    match n {
                        Some(n) => d.text = format!("{} of {}", size_text(n), size_text(r.file.size)),
                        None => {
                            self.installing = true;
                            d.text = "Installing. Leave the Switch on.".into();
                            d.choices.clear();
                            d.back = Then::Nothing;
                        }
                    }
                }
            }
            Event::Updated(r) => {
                let (new, was) = (self.new_version.take(), self.updating.take());
                let was_installing = std::mem::take(&mut self.installing);
                match (r, was, new) {
                    (Ok(true), _, Some(new)) => {
                        let (how, button) = if crate::sys::is_nsp() { ("Close PS5Upload now, then open it again.", "Close PS5Upload") } else { ("PS5Upload starts again to use it.", "Start again") };
                        self.question(format!("Version {} is installed", new.version), how, vec![choice(button, Then::Quit)]);
                    }
                    (Err(t), Some(s), _) if !s.load(Ordering::Relaxed) || was_installing => self.tell("The update did not work", t),
                    _ => self.dialog = None,
                }
            }
            Event::Cheats(e) => self.cheats_event(e),
            Event::Saves(e) => self.saves_event(e),
            Event::Shots(e) => self.shots_event(e),
            Event::Lost => self.up = false,
            Event::Back => {
                self.up = true;
                self.refresh(1);
            }
            // A search that was stopped has nothing to say.
            Event::Found(_) if !self.scan.busy => {}
            Event::Found(v) => {
                for f in &v {
                    if let Some(from) = self.saved_play.moved(&f.mac, &f.host) {
                        self.client.moved(&from, &f.host);
                        self.home = self.client.inner.consoles();
                        self.save_play();
                    }
                }
                self.scan = Scan { found: v, busy: false, ran: true };
                if self.scan.found.is_empty() && crate::sys::ip().is_none() {
                    self.say("The Switch is not connected to a network.", true);
                } else if self.scan.found.is_empty() {
                    self.say("No PS5 answered. Its address is under Settings > Network on the PS5.", true);
                } else if self.linked.is_none() && self.dialog.is_none() {
                    self.home_cur = self.home.len();
                }
            }
            Event::Local { path, list } => self.listed(0, path, list),
            Event::Remote { path, list } => self.listed(1, path, list),
            Event::Volumes(r) => {
                let list = r.map(|v| {
                    self.volumes = v;
                    self.volumes.iter().map(|v| Entry { name: v.path.clone(), dir: true, size: 0, mtime: 0 }).collect()
                });
                if self.panes[1].at_drives() {
                    self.listed(1, String::new(), list);
                }
            }
            Event::Hardware(r) => match r {
                Ok(h) => (self.hardware, self.sensors_failed) = (Some(h), false),
                Err(_) => self.sensors_failed = true,
            },
            Event::OpProgress { files, total } => {
                if let Some(d) = self.dialog.as_mut().filter(|d| d.spin) {
                    d.text = match total {
                        0 => "Counting the files".into(),
                        n => format!("{files} of {n} files"),
                    };
                }
            }
            Event::Op { remote, result } => {
                self.dialog = None;
                let side = usize::from(remote);
                self.panes[side].marks.clear();
                self.refresh(side);
                if let Err(e) = result {
                    self.tell("That did not work", e);
                }
            }
            Event::Exists { tag, found } => {
                let Some((_, jobs)) = self.check.take_if(|(t, _)| *t == tag) else { return };
                if !found {
                    return self.run(Then::Copy(jobs));
                }
                let where_ = if jobs[0].up { "on the PS5" } else { "on the SD card" };
                let text = "Files with the same name are replaced. Other files in a folder that is there stay.".to_string();
                let mut c = vec![choice("Replace", Then::Copy(jobs.clone()))];
                if jobs[0].up {
                    let skip = jobs.into_iter().map(|j| Job { skip: true, ..j }).collect();
                    c.push(choice("Only what is missing", Then::Copy(skip)));
                }
                c.push(choice("Cancel", Then::Nothing));
                self.question(format!("Already {where_}"), text, c);
            }
            Event::TransferEnded { name, up, dest, error } => {
                match error {
                    None if up => self.say(format!("{name} is on the PS5."), false),
                    None => self.say(format!("{name} is on the SD card."), false),
                    Some(e) => self.say(format!("{name}: {e}"), true),
                }
                let side = usize::from(up);
                if parent(&dest) == self.panes[side].path {
                    self.refresh(side);
                }
                self.free = crate::sys::space();
            }
        }
    }

    fn listed(&mut self, side: usize, path: String, list: Result<Vec<Entry>, String>) {
        let p = &mut self.panes[side];
        if p.path != path {
            return;
        }
        let was = p.want.take();
        p.list = Some(list);
        let here = was.and_then(|w| p.rows().iter().position(|e| e.name == w));
        p.cur = here.unwrap_or(p.cur).min(p.rows().len().saturating_sub(1));
        let names: HashSet<String> = p.rows().iter().map(|e| e.name.clone()).collect();
        p.marks.retain(|m| names.contains(m));
        if side == 0 {
            self.free = crate::sys::space();
        }
        self.follow(side);
    }

    fn refresh(&mut self, side: usize) {
        let p = &mut self.panes[side];
        p.want = p.rows().get(p.cur).map(|e| e.name.clone()).or(p.want.take());
        let path = p.path.clone();
        self.load(side, path);
    }

    fn load(&self, side: usize, path: String) {
        match (side, path.is_empty()) {
            (0, _) => self.client.list_local(path),
            (_, true) => self.client.volumes(),
            _ => self.client.list_remote(path),
        }
    }

    fn enter(&mut self, side: usize, path: String, want: Option<String>) {
        let p = &mut self.panes[side];
        *p = Pane { path: path.clone(), want, ..Pane::new(p.remote) };
        self.load(side, path);
    }

    fn go_up(&mut self, side: usize) {
        let p = &self.panes[side];
        if p.at_drives() || p.path == "/" {
            return;
        }
        if p.remote && self.volumes.iter().any(|v| v.path == p.path) {
            let from = p.path.clone();
            return self.enter(side, String::new(), Some(from));
        }
        let (up, name) = (parent(&p.path), p.path.rsplit('/').next().unwrap_or("").to_string());
        self.enter(side, up, Some(name));
    }

    /// Keeps the cursor on the screen.
    fn follow(&mut self, side: usize) {
        let p = &mut self.panes[side];
        let shown = crate::view::ROWS as f32;
        let cur = p.cur as f32;
        p.top = p.top.clamp((cur - shown + 1.0).max(0.0), cur).min((p.rows().len() as f32 - shown).max(0.0));
    }

    // ---- buttons and touch

    fn key(&mut self, k: u32) {
        if self.dialog.is_some() {
            return self.dialog_key(k);
        }
        if k == key::PLUS {
            let n = self.transfers().iter().filter(|t| t.active()).count();
            if n == 0 {
                self.quit = true;
            } else {
                self.question("Close PS5Upload?", "The transfer pauses. You can resume it next time.", vec![choice("Close", Then::Quit), choice("Stay", Then::Nothing)]);
            }
            return;
        }
        if self.linked.is_none() {
            return self.home_key(k);
        }
        // A capture over the whole screen has every button, L and R too.
        if self.tab == Tab::Captures && self.shots.view.is_some() {
            return self.shots_key(k);
        }
        let at = TABS.iter().position(|t| *t == self.tab).unwrap_or(0);
        match k {
            key::L => self.show(TABS[(at + TABS.len() - 1) % TABS.len()]),
            key::R => self.show(TABS[(at + 1) % TABS.len()]),
            _ => match self.tab {
                Tab::Play => self.play_key(k),
                Tab::Files => self.files_key(k),
                Tab::Transfers => self.transfers_key(k),
                Tab::Saves => self.saves_key(k),
                Tab::Cheats => self.cheats_key(k),
                Tab::Captures => self.shots_key(k),
                Tab::Console => self.console_key(k),
            },
        }
    }

    fn show(&mut self, t: Tab) {
        self.tab = t;
        if t == Tab::Play {
            self.look_at_switch(Why::Show);
        }
        if t == Tab::Console {
            self.asked_hw = 0;
            self.client.volumes();
        }
        if t == Tab::Saves {
            self.saves_show();
        }
        if t == Tab::Cheats {
            self.cheats_show();
        }
        if t == Tab::Captures {
            self.shots_show();
        }
    }

    fn dialog_key(&mut self, k: u32) {
        let Some(d) = &mut self.dialog else { return };
        let n = d.choices.len();
        match k {
            key::UP | key::LEFT if n > 0 => d.cur = (d.cur + n - 1) % n,
            key::DOWN | key::RIGHT if n > 0 => d.cur = (d.cur + 1) % n,
            key::A if n > 0 => {
                let then = d.choices[d.cur].then.clone();
                self.dialog = None;
                self.run(then);
            }
            key::B if n > 0 => {
                let then = d.back.clone();
                self.dialog = None;
                self.run(then);
            }
            _ => {}
        }
    }

    /// Saved consoles, then found ones, then the two ways to add one.
    pub fn home_found(&self) -> Vec<Found> {
        self.scan.found.iter().filter(|f| !self.home.iter().any(|c| c.host == f.host)).cloned().collect()
    }

    fn home_key(&mut self, k: u32) {
        let found = self.home_found();
        let (saved, all) = (self.home.len(), self.home.len() + found.len() + 4);
        match k {
            key::UP => self.home_cur = (self.home_cur + all - 1) % all,
            key::DOWN => self.home_cur = (self.home_cur + 1) % all,
            key::A => {
                let i = self.home_cur;
                if i < saved {
                    let c = self.home[i].clone();
                    if self.saved_play.keys(&c.host).is_none() {
                        return self.run(Then::Connect(c));
                    }
                    self.menu(c.shown().to_string(), vec![choice("Remote Play", Then::Play(c.host.clone())), choice("Join as Player 2", Then::AskJoin(c.host.clone())), choice("Files, transfers and settings", Then::Connect(c))]);
                } else if let Some(f) = found.get(i - saved) {
                    self.run(Then::Connect(Console { host: f.host.clone(), name: f.name.clone(), ..Default::default() }));
                } else if i == all - 1 {
                    self.run(Then::Tail);
                } else if i == all - 2 {
                    self.run(Then::CheckUpdate);
                } else if i == all - 4 {
                    if !self.scan.busy {
                        self.scan = Scan { found: Vec::new(), busy: true, ran: false };
                        self.home_cur = saved;
                        self.client.inner.alive.did("Looking for PS5s");
                        self.client.find();
                    }
                } else {
                    self.run(Then::AskAddress);
                }
            }
            key::B if self.scan.busy => {
                self.client.stop_finding();
                self.scan.busy = false;
            }
            key::Y => {
                use crate::lang::Lang;
                self.menu("Language / Idioma", vec![choice(Lang::English.name(), Then::Lang(Lang::English)), choice(Lang::Spanish.name(), Then::Lang(Lang::Spanish))]);
                if let Some(d) = &mut self.dialog {
                    d.cur = usize::from(crate::lang::get() == Lang::Spanish);
                }
            }
            key::X => {
                if let Some(c) = self.home.get(self.home_cur).cloned() {
                    let title = c.shown().to_string();
                    let mut v = vec![
                        choice("Connect", Then::Connect(c.clone())),
                        choice("Send the helper", Then::Launch(c.clone())),
                        choice("Rename", Then::NamePs5(c.host.clone())),
                        choice(&if c.tail.is_empty() { "Tailscale address".to_string() } else { format!("Tailscale address: {}", c.tail) }, Then::AskTail(c.host.clone())),
                        danger("Forget this PS5", Then::Forget(c.host.clone())),
                    ];
                    if !c.label.is_empty() {
                        v.insert(3, choice("Use the PS5's own name", Then::OwnName(c.host.clone())));
                    }
                    // Before "Forget": what was there keeps its place.
                    v.insert(v.len() - 1, choice("Join as Player 2", Then::AskJoin(c.host.clone())));
                    if self.saved_play.keys(&c.host).is_some() {
                        v.insert(0, choice("Remote Play", Then::Play(c.host)));
                    }
                    self.menu(title, v);
                }
            }
            _ => {}
        }
    }

    // ---- Remote Play

    fn save_play(&self) {
        self.saved_play.save(&self.client.inner.cfg.dir);
    }

    /// What the running session asked the PS5 for.
    pub fn asked(&self) -> Option<&Video> {
        self.playing.as_ref().filter(|p| !p.solo).map(|p| &p.video)
    }

    /// The settings: name, what it is for, and what it is now.
    pub fn play_rows(&self) -> [(&'static str, &'static str, String); 14] {
        let s = &self.saved_play.settings;
        let v = self.saved_play.video_for(self.play_for);
        let on = |v: bool| if v { "On" } else { "Off" }.to_string();
        let (whose, now) = match self.play_for {
            For::Handheld => ("Handheld", !self.docked),
            For::Docked => ("Docked", self.docked),
            For::Away => ("Away from home", false),
        };
        let about = if self.play_for == For::Away { "The next four rows, whenever the PS5 is reached through Tailscale" } else { "The next four rows. In the dock the app changes over by itself" };
        [
            ("Settings for", about, format!("{whose}{}", if now { " (now)" } else { "" })),
            ("Picture", "Larger is sharper and needs a better connection", format!("{}p", v.lines())),
            ("Frames per second", "30 is easier on a weak connection", if v.fps30 { "30" } else { "60" }.into()),
            ("Quality", "Lower it when the picture stutters", format!("{} Mbps", v.mbps)),
            ("Video format", "H.265 looks better at the same rate", if v.hevc { "H.265" } else { "H.264" }.into()),
            ("A, B, X and Y", "By place: B is Cross. By name: A is Cross", if s.by_label { "By name" } else { "By place" }.into()),
            ("Vibration", "", on(s.rumble)),
            ("Motion", "Aim by tilting, in games that can", on(s.motion)),
            ("Statistics", "Speed and losses in a corner of the game", on(s.stats)),
            ("Compatible picture", "For a black or broken picture; a little slower", on(s.compatible)),
            ("Sharper picture", "A picture smaller than the screen is enlarged along its edges", ["Off", "On", "On, sharpened", "On, sharpened more"][usize::from(s.sharp_level())].into()),
            ("Hide broken pictures", "After lost data the last whole picture stays for a moment", on(s.hold)),
            ("Remote Play", "The switch in the PS5's own settings. Turn it on from here", match self.play_switch {
                Some(Switch::On) => "On",
                Some(Switch::Off) => "Off",
                Some(Switch::NotForUser) => "Not for this user",
                None => "",
            }.into()),
            ("Pair again", "When the PS5 refuses this Switch", String::new()),
        ]
    }

    fn play_key(&mut self, k: u32) {
        let n = self.play_rows().len() + 1;
        match k {
            key::UP => self.play_cur = (self.play_cur + n - 1) % n,
            key::DOWN => self.play_cur = (self.play_cur + 1) % n,
            key::A if self.play_cur == 0 => self.run(Then::Play(self.saved().host)),
            key::A if self.play_cur == n - 2 => {
                self.busy(ASKING, "", Then::Nothing);
                self.look_at_switch(Why::Asked);
            }
            key::A if self.play_cur == n - 1 => self.run(Then::PairPlay(self.saved().host, false)),
            key::X => self.run(Then::AskJoin(self.saved().host)),
            key::A | key::RIGHT => self.set_play(true),
            key::LEFT => self.set_play(false),
            _ => {}
        }
    }

    fn set_play(&mut self, up: bool) {
        if self.play_cur == 1 {
            let all = [For::Handheld, For::Docked, For::Away];
            let at = all.iter().position(|f| *f == self.play_for).unwrap_or(0);
            self.play_for = all[(at + if up { 1 } else { all.len() - 1 }) % all.len()];
            return;
        }
        let v = self.saved_play.video_for_mut(self.play_for);
        match self.play_cur {
            2 => {
                let at = LINES.iter().position(|l| *l == v.lines()).unwrap_or(2);
                v.set_lines(LINES[(at + if up { 1 } else { LINES.len() - 1 }) % LINES.len()]);
            }
            3 => v.fps30 ^= true,
            4 => {
                let at = RATES.iter().position(|r| *r == v.mbps).unwrap_or(6);
                v.mbps = RATES[(at + if up { 1 } else { RATES.len() - 1 }) % RATES.len()];
            }
            5 => v.hevc ^= true,
            _ => {}
        }
        let s = &mut self.saved_play.settings;
        match self.play_cur {
            2..=5 => {}
            6 => s.by_label ^= true,
            7 => s.rumble ^= true,
            8 => s.motion ^= true,
            9 => s.stats ^= true,
            10 => s.compatible ^= true,
            11 => s.set_sharp_level((s.sharp_level() + if up { 1 } else { 3 }) % 4),
            12 => s.hold ^= true,
            _ => return,
        }
        self.save_play();
    }

    /// The settings that go with the dock are not the ones the game came with.
    fn other_video(&self) -> bool {
        self.playing.as_ref().is_some_and(|p| p.picture && p.shut.is_none() && p.video != *self.saved_play.video_for(self.for_now(p.away)))
    }

    /// Whose picture settings a session uses that is reached through Tailscale (`away`) or not.
    fn for_now(&self, away: bool) -> For {
        match (away, self.docked) {
            (true, _) => For::Away,
            (_, true) => For::Docked,
            _ => For::Handheld,
        }
    }

    /// The Switch went into the dock or out of it during a game. The size of the picture is
    /// settled when a session starts, so other settings need a new one.
    fn ask_dock(&mut self) {
        // The controllers are moving to other hands or rails: a moment first.
        if self.dialog.is_some() || self.docked_at == 0 || self.ms < self.docked_at + 1500 || !self.other_video() {
            return;
        }
        let Some(p) = self.playing.as_mut().filter(|p| !p.asked && p.open >= OPEN) else { return };
        p.asked = true;
        let v = self.saved_play.video(self.docked);
        let text = format!("The settings for {} are {}. Changing to them takes a short reconnect; the game on the PS5 goes on.", if self.docked { "the dock" } else { "handheld" }, v.words());
        self.question(if self.docked { "The Switch is docked" } else { "The Switch is out of the dock" }, text, vec![choice("Reconnect", Then::Reconnect), choice("Keep playing", Then::Nothing)]);
        // Whoever is pressing buttons in the game keeps playing.
        if let Some(d) = &mut self.dialog {
            d.cur = 1;
        }
        self.dirty = true;
    }

    fn game_menu(&mut self) {
        if let Some(p) = &mut self.playing {
            p.open = OPEN;
        }
        // No key of the app's brought it, and the statistics may be on the screen already.
        self.dirty = true;
        let stats = if self.saved_play.settings.stats { "Hide the statistics" } else { "Show the statistics" };
        let (solo, seat) = self.playing.as_ref().map_or((false, None), |p| (p.solo, p.seat.as_ref().map(|s| (s.player, s.over))));
        let buttons = [choice("PS button", Then::PressFor(button::PS, 120)), choice("Hold the PS button", Then::PressFor(button::PS, 1500)), choice("Create button", Then::PressFor(button::SHARE, 120))];
        let title = match seat {
            Some((n, false)) if n != 0 => format!("Player {n}"),
            _ => "Remote Play".into(),
        };
        if solo {
            let mut v = vec![choice("Back to the game", Then::Nothing)];
            v.extend(buttons);
            v.push(danger("Leave the game", Then::StopPlay));
            return self.menu(title, v);
        }
        let mut v = vec![choice("Back to the game", Then::Nothing)];
        v.extend(buttons);
        v.push(choice(stats, Then::Stats));
        if self.other_video() {
            let away = self.playing.as_ref().is_some_and(|p| p.away);
            v.push(choice(if away { "Reconnect with the changed settings" } else if self.docked { "Reconnect with the docked settings" } else { "Reconnect with the handheld settings" }, Then::Reconnect));
        }
        // Whose controller the buttons are. Below what was always there, which keeps its place.
        match seat {
            None => v.push(choice("Join as Player 2", Then::Seat(true))),
            Some((_, false)) => v.push(choice("Play as Player 1 again", Then::Seat(false))),
            Some((_, true)) => v.extend([choice("Join as Player 2 again", Then::Seat(true)), choice("Play as Player 1", Then::Seat(false))]),
        }
        v.push(danger("Stop Remote Play", Then::StopPlay));
        self.menu(title, v);
    }

    // ---- a second player

    /// The saved PS5 at `host`, when its helper knows this Switch: a second player goes
    /// through the helper.
    fn helper_of(&self, host: &str) -> Option<Console> {
        self.client.inner.consoles().into_iter().find(|c| c.host == host && !c.key.is_empty())
    }

    /// Takes a place as a second player for the session that is running.
    fn take_seat(&mut self) {
        let Some(host) = self.playing.as_ref().map(|p| p.host.clone()) else { return };
        let Some(c) = self.helper_of(&host) else {
            return self.tell("Connect to this PS5 first", "A second player goes through the PS5's helper, which does not know this Switch yet. Choose the PS5 on the first screen, then “Files, transfers and settings”.");
        };
        self.seat_no += 1;
        let seat = self.client.seat(c, self.saved_play.settings.rumble, self.machine.clone(), self.seat_no);
        if let Some(p) = &mut self.playing {
            p.play.seat(Some(seat.feed()));
            p.seat = Some(Seated { seat, no: self.seat_no, player: 0, greet: true, waiting: false, over: false, said: None });
        }
    }

    /// The Switch as a controller only.
    fn start_solo(&mut self, host: String) {
        if self.playing.is_some() {
            return;
        }
        let Some(c) = self.helper_of(&host) else { return };
        crate::away::home(&host);
        let name = self.home.iter().find(|c| c.host == host).map_or("the PS5", |c| c.shown()).to_string();
        let set = self.saved_play.now(self.docked);
        let video = set.video.clone();
        (self.seat_no, self.play_no) = (self.seat_no + 1, self.play_no + 1);
        let seat = self.client.seat(c, set.rumble, self.machine.clone(), self.seat_no);
        let (tx, no) = (self.client.inner.tx.clone(), self.play_no);
        match Play::solo(set, self.machine.clone(), seat.feed(), move |e| drop(tx.send(Event::Play(no, e)))) {
            Ok(play) => {
                let seat = Seated { seat, no: self.seat_no, player: 0, greet: true, waiting: false, over: false, said: None };
                self.playing = Some(Playing { play, host, video, away: false, asked: false, again: false, picture: false, stats: String::new(), name, open: 0.0, came: 0, began: self.ms, pictures: 0, shut: None, ended: None, seat: Some(seat), solo: true });
                self.busy("Joining as a second player", "", Then::StopPlay);
            }
            Err(t) => self.tell("Could not join", t),
        }
    }

    /// The buttons become a second player's (`on`), or Player 1's again.
    fn set_seat(&mut self, on: bool) {
        let Some(p) = self.playing.as_mut().filter(|p| !p.solo) else { return };
        // Leaving tells the PS5, which takes the controller away.
        p.seat = None;
        p.play.seat(None);
        if on {
            self.take_seat();
        }
    }

    fn seated(&mut self, no: u64, e: SeatEvent) {
        let Some(p) = &mut self.playing else { return };
        let solo = p.solo;
        let Some(st) = p.seat.as_mut().filter(|s| s.no == no) else { return };
        match e {
            SeatEvent::Step(t) if solo && st.player == 0 => self.busy("Joining as a second player", &t, Then::StopPlay),
            SeatEvent::Step(_) => {}
            SeatEvent::Seated(n) => {
                let first = st.player == 0;
                (st.player, st.waiting) = (n, false);
                if first && solo {
                    self.dialog = None;
                }
            }
            SeatEvent::Waiting => st.waiting = true,
            SeatEvent::Ended(None) => {}
            SeatEvent::Ended(Some(text)) if solo => {
                // Nothing is left of it without the controller.
                if let Some(mut p) = self.playing.take() {
                    p.play.leave();
                }
                self.play_no += 1;
                self.dialog = None;
                self.tell("The second player's place is gone", text);
            }
            SeatEvent::Ended(Some(text)) => (st.over, st.waiting, st.said) = (true, false, Some(text)),
        }
    }

    /// What a second player has to be told, once nothing else is on the screen.
    fn seat_news(&mut self) {
        if self.dialog.is_some() {
            return;
        }
        let Some(p) = &mut self.playing else { return };
        // Over the game only once it can be seen.
        if !(p.solo || p.picture && p.open >= OPEN && p.shut.is_none()) {
            return;
        }
        let solo = p.solo;
        let Some(st) = &mut p.seat else { return };
        if let Some(text) = st.said.take() {
            let title = if st.player == 0 { "No place as a second player".to_string() } else { format!("Player {} lost the controller", st.player) };
            self.question(title, text, vec![choice("Try again", Then::Seat(true)), choice("Play as Player 1", Then::Seat(false)), danger("Stop Remote Play", Then::StopPlay), choice("Not now", Then::Nothing)]);
        } else if st.player != 0 && std::mem::take(&mut st.greet) {
            let n = st.player;
            let text = format!("Your buttons are a second controller on the PS5 now. Player 1 is whoever plays there. The PS5 asks who is using a new controller once its PS button is pressed: press it, then pick a user on the {}.", if solo { "TV. For this menu later, press − and + together" } else { "picture" });
            self.question(format!("You are Player {n}"), text, vec![choice("Press the PS button", Then::PressFor(button::PS, 120)), choice("Not now", Then::Nothing)]);
        } else {
            return;
        }
        self.dirty = true;
    }

    fn played(&mut self, e: PlayEvent) {
        let Some(p) = &mut self.playing else { return };
        match e {
            PlayEvent::Step(t) if !p.picture => self.busy("Starting Remote Play", &t, Then::StopPlay),
            PlayEvent::Step(_) => {}
            PlayEvent::Passcode(again) => {
                let text = if again { "That passcode was not right." } else { "The PS5's user has a passcode of four digits." };
                self.question("Passcode", text, vec![choice("Enter the passcode", Then::EnterPasscode), choice("Cancel", Then::NoPasscode)]);
            }
            PlayEvent::Away => {
                p.away = true;
                p.video = self.saved_play.away.clone();
            }
            PlayEvent::Picture => {
                p.came = self.ms;
                p.picture = true;
                self.dialog = None;
            }
            PlayEvent::Stats(t) => p.stats = t,
            PlayEvent::Ended(why) if p.shut.is_some_and(|s| s < CLOSE) => p.ended = Some(why),
            PlayEvent::Ended(why) => self.over(why),
        }
    }

    fn over(&mut self, why: Option<String>) {
        let was = self.playing.take();
        self.dialog = None;
        self.dirty = true;
        let failed = why.is_some() && was.as_ref().is_some_and(|p| !p.picture && self.linked.as_ref().is_some_and(|c| c.host == p.host));
        self.look_at_switch(if failed { Why::Failed } else { Why::Show });
        if let (Some(mut p), None) = (was.filter(|p| p.again), &why) {
            let host = p.host.clone();
            // A second player stays one: the same controller on the PS5.
            self.carry = p.seat.take();
            // Ends its threads: the decoder is free for the next one.
            drop(p);
            return self.run(Then::Play(host));
        }
        if let Some(t) = why {
            self.tell(ENDED, t);
        }
    }

    // ---- new versions of this app

    fn released(&mut self, r: Result<Release, String>) {
        if self.updating.take().is_none() {
            return;
        }
        let r = match r {
            Ok(r) => r,
            Err(t) => return self.tell("Could not look for a new version", t),
        };
        let v = r.version.clone();
        if newer(&v, VERSION) {
            let text = format!("You have {VERSION}. The download is {}. Your PS5s, pairing and settings stay.", size_text(r.file.size));
            return self.question(format!("Version {v} is available"), text, vec![choice("Update now", Then::Update(r)), choice("Not now", Then::Nothing)]);
        }
        let (title, text, again) = if v == VERSION {
            ("You have the newest version".to_string(), format!("Version {v}."), "Install it again".to_string())
        } else {
            (format!("Version {VERSION} is newer than the released one"), format!("The newest release on GitHub is {v}."), format!("Go back to {v}"))
        };
        self.question(title, text, vec![choice(&again, Then::Update(r)), choice("OK", Then::Nothing)]);
        if let Some(d) = &mut self.dialog {
            d.cur = 1;
        }
    }

    fn files_key(&mut self, k: u32) {
        let side = self.active;
        let p = &mut self.panes[side];
        let last = p.rows().len().saturating_sub(1);
        let page = crate::view::ROWS - 1;
        match k {
            key::UP => p.cur = if p.cur == 0 { last } else { p.cur - 1 },
            key::DOWN => p.cur = if p.cur >= last { 0 } else { p.cur + 1 },
            key::ZL => p.cur = p.cur.saturating_sub(page),
            key::ZR => p.cur = (p.cur + page).min(last),
            key::LEFT => self.active = 0,
            key::RIGHT => self.active = 1,
            key::B => {
                if !p.marks.is_empty() {
                    p.marks.clear();
                } else {
                    self.go_up(side);
                }
                return;
            }
            key::Y => {
                if !p.at_drives() {
                    if let Some(n) = p.rows().get(p.cur).map(|e| e.name.clone()) {
                        if !p.marks.remove(&n) {
                            p.marks.insert(n);
                        }
                        p.cur = (p.cur + 1).min(last);
                    }
                }
            }
            key::MINUS => {
                p.list = None;
                return self.refresh(side);
            }
            key::A => {
                if let Some(Err(_)) = p.list {
                    p.list = None;
                    return self.refresh(side);
                }
                match p.rows().get(p.cur) {
                    Some(e) if e.dir && p.marks.is_empty() => {
                        let to = p.full(&e.name);
                        self.enter(side, to, None);
                    }
                    Some(_) => self.files_menu(),
                    None => {}
                }
                return;
            }
            key::X => return self.files_menu(),
            _ => return,
        }
        self.follow(self.active);
    }

    fn files_menu(&mut self) {
        let p = &self.panes[self.active];
        if p.at_drives() || p.list.is_none() {
            return;
        }
        let picked = p.picked();
        let mut c = Vec::new();
        let title = match picked.len() {
            0 => "This folder".to_string(),
            1 => picked[0].name.clone(),
            n => format!("{n} selected"),
        };
        if !picked.is_empty() {
            c.push(choice(if p.remote { "Copy to the Switch" } else { "Send to the PS5" }, Then::Send));
            if picked.len() == 1 {
                c.push(choice("Rename", Then::Rename));
            }
        }
        c.push(choice("New folder", Then::Mkdir));
        if !p.rows().is_empty() {
            c.push(choice("Select all", Then::MarkAll));
        }
        c.push(choice("Refresh", Then::Refresh));
        if !picked.is_empty() {
            c.push(danger("Delete", Then::AskDelete));
        }
        self.menu(title, c);
    }

    fn transfers_key(&mut self, k: u32) {
        let all = self.transfers();
        let n = all.len();
        self.xfer_cur = self.xfer_cur.min(n.saturating_sub(1));
        let Some(t) = all.get(self.xfer_cur).cloned() else { return };
        match k {
            key::UP => self.xfer_cur = (self.xfer_cur + n - 1) % n,
            key::DOWN => self.xfer_cur = (self.xfer_cur + 1) % n,
            key::A => self.run(Then::Toggle(t)),
            key::X => self.run(Then::AskRemove(t)),
            key::Y => self.run(Then::ClearDone),
            _ => {}
        }
    }

    fn console_key(&mut self, k: u32) {
        match k {
            key::UP | key::LEFT => self.con_cur = (self.con_cur + 2) % 3,
            key::DOWN | key::RIGHT => self.con_cur = (self.con_cur + 1) % 3,
            key::A if self.con_cur == 0 => self.run(Then::Ps5Tail),
            key::A if self.con_cur == 1 => {
                let c = self.saved();
                let working = self.client.inner.queue.running();
                let text = if working { "The running transfer pauses, and goes on by itself afterwards." } else { "This restarts the helper on the PS5. It takes about half a minute." };
                self.question("Send the helper again?", text, vec![choice("Send", Then::Launch(c)), choice("Cancel", Then::Nothing)]);
            }
            key::A => self.run(Then::Disconnect),
            key::MINUS => self.show(Tab::Console),
            _ => {}
        }
    }

    /// The connected console as it is saved, with its key.
    fn saved(&self) -> Console {
        let host = self.linked.as_ref().map_or("", |c| &c.host);
        self.home.iter().find(|c| c.host == host).cloned().unwrap_or(Console { host: host.into(), ..Default::default() })
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| r.has(x, y)).map(|(_, h)| *h)
    }

    fn touched(&mut self, now: Option<(f32, f32)>) {
        match (now, self.press.take()) {
            (Some(at), None) => self.press = Some(Press { from: at, at, ms: self.ms, moved: false, used: false }),
            (Some(at), Some(mut p)) => {
                p.moved |= (at.0 - p.from.0).hypot(at.1 - p.from.1) > 14.0;
                let dy = at.1 - p.at.1;
                if p.moved && !p.used && self.dialog.is_none() && self.linked.is_some() && self.tab == Tab::Files {
                    if let Some(Hit::Row(s, _) | Hit::Pane(s)) = self.hit(p.from.0, p.from.1) {
                        let max = (self.panes[s].rows().len() as f32 - crate::view::ROWS as f32).max(0.0);
                        self.panes[s].top = (self.panes[s].top - dy / crate::view::ROW_H).clamp(0.0, max);
                        self.dirty |= dy != 0.0;
                    }
                }
                if !p.moved && !p.used && self.ms >= p.ms + 550 && self.dialog.is_none() {
                    if let Some(h @ (Hit::Row(..) | Hit::Item(_))) = self.hit(p.from.0, p.from.1) {
                        p.used = true;
                        self.point(h);
                        self.key(key::X);
                        self.dirty = true;
                    }
                }
                p.at = at;
                self.press = Some(p);
            }
            (None, Some(p)) if !p.moved && !p.used => {
                if let Some(h) = self.hit(p.from.0, p.from.1) {
                    self.tap(h);
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    /// Moves the cursor to what is touched.
    fn point(&mut self, h: Hit) {
        match h {
            Hit::Row(s, i) => {
                self.active = s;
                self.panes[s].cur = i;
            }
            Hit::Pane(s) => self.active = s,
            Hit::Item(i) => match (self.linked.is_some(), self.tab) {
                (false, _) => self.home_cur = i,
                (_, Tab::Play) => self.play_cur = i,
                (_, Tab::Transfers) => self.xfer_cur = i,
                (_, Tab::Saves) => self.saves.cur = i,
                (_, Tab::Captures) => self.shots.cur = i,
                (_, Tab::Cheats) => {
                    let c = &mut self.cheats;
                    match (&mut c.find, &mut c.open) {
                        (Some(f), _) => f.cur = i,
                        (None, Some(g)) => g.cur = i,
                        _ => c.cur = i,
                    }
                }
                _ => self.con_cur = i,
            },
            Hit::Option(i) => {
                if let Some(d) = &mut self.dialog {
                    d.cur = i;
                }
            }
            _ => {}
        }
    }

    fn tap(&mut self, h: Hit) {
        self.point(h);
        match h {
            Hit::Key(k) => self.key(k),
            Hit::Tab(t) => self.show(t),
            // While choosing, a tap marks; otherwise it opens.
            Hit::Row(s, _) if !self.panes[s].marks.is_empty() => {
                let (cur, top) = (self.panes[s].cur, self.panes[s].top);
                self.key(key::Y);
                (self.panes[s].cur, self.panes[s].top) = (cur, top);
            }
            Hit::Row(..) | Hit::Item(_) | Hit::Option(_) => self.key(key::A),
            Hit::Outside => {
                if self.dialog.as_ref().is_some_and(|d| d.menu) {
                    self.key(key::B);
                }
            }
            Hit::Pane(_) => {}
        }
    }

    // ---- what the choices do

    fn run(&mut self, t: Then) {
        match t.clone() {
            Then::Nothing => {}
            Then::Connect(c) => {
                self.busy("Connecting", &format!("Asking {}", c.host), Then::GiveUp);
                self.trying = Some(c.clone());
                self.client.connect(c);
            }
            Then::Launch(c) => {
                self.busy("Starting the helper on the PS5", "Looking for the PS5's program loader", Then::Nothing);
                self.trying = Some(c.clone());
                self.client.launch(c);
            }
            Then::Trust => {
                self.busy("Connecting", "", Then::GiveUp);
                self.client.trust();
            }
            Then::EnterCode => self.type_in(Ask::Code, "Enter the code on the PS5's screen", String::new(), 1, 6),
            Then::GiveUp => {
                self.trying = None;
                self.client.drop_pending();
            }
            Then::AskAddress => {
                let near = crate::sys::ip().map_or(String::new(), |ip| {
                    let [a, b, c, _] = ip.octets();
                    format!("{a}.{b}.{c}.")
                });
                self.type_in(Ask::Address, "The PS5's address (Settings > Network)", near, 2, 15);
            }
            Then::NamePs5(host) => {
                let now = self.home.iter().find(|c| c.host == host).map_or(String::new(), |c| if c.label.is_empty() { c.name.clone() } else { c.label.clone() });
                self.type_in(Ask::Name(host), "Your name for this PS5", now, 0, NAME_MAX);
            }
            Then::OwnName(host) => self.name_ps5(&host, ""),
            Then::Forget(host) => {
                self.client.forget_console(&host);
                self.saved_play.consoles.retain(|k| k.host != host);
                self.save_play();
                self.home = self.client.inner.consoles();
                self.home_cur = 0;
            }
            Then::Send => self.copy(),
            Then::Copy(jobs) => {
                let (n, up) = (jobs.len(), jobs[0].up);
                self.panes[self.active].marks.clear();
                let name = jobs[0].name.clone();
                jobs.into_iter().for_each(|j| self.client.inner.queue.add(j));
                let what = if n == 1 { name } else { format!("{n} items") };
                self.say(if up { format!("Sending {what}") } else { format!("Copying {what}") }, false);
            }
            Then::Mkdir => self.type_in(Ask::Mkdir(self.active), "Name of the new folder", String::new(), 0, 200),
            Then::Rename => {
                let p = &self.panes[self.active];
                if let Some(e) = p.picked().first() {
                    self.type_in(Ask::Rename(self.active, e.name.clone()), "New name", e.name.clone(), 0, 200);
                }
            }
            Then::AskDelete => self.ask_delete(),
            Then::Delete(remote, paths) => {
                self.busy("Deleting", "", if remote { Then::StopDelete } else { Then::Nothing });
                self.client.delete(remote, paths);
            }
            Then::StopDelete => {
                self.client.inner.op_cancel.store(true, Ordering::Relaxed);
                self.busy("Stopping", "", Then::Nothing);
            }
            Then::MarkAll => {
                let p = &mut self.panes[self.active];
                p.marks = p.rows().iter().map(|e| e.name.clone()).collect();
            }
            Then::Refresh => self.refresh(self.active),
            Then::Toggle(t) => {
                let q = &self.client.inner.queue;
                match t.state() {
                    State::Paused | State::Failed(_) => {
                        if self.linked.as_ref().is_some_and(|c| c.host == t.job().host) {
                            q.resume(&t);
                        } else {
                            self.say(format!("This transfer is with the PS5 at {}.", t.job().host), true);
                        }
                    }
                    _ => q.pause(&t),
                }
            }
            Then::AskRemove(t) => {
                if t.state() == State::Done {
                    return self.run(Then::Remove(t));
                }
                let where_ = if t.job().up { "on the PS5" } else { "on the SD card" };
                self.question(format!("Cancel {}?", t.job().name), format!("What was copied so far {where_} is deleted."), vec![danger("Cancel the transfer", Then::Remove(t)), choice("Keep it", Then::Nothing)]);
            }
            Then::Remove(t) => self.client.remove(&t),
            Then::ClearDone => {
                self.client.inner.queue.clear_done();
                self.xfer_cur = 0;
            }
            Then::Disconnect => {
                self.shots.view = None;
                self.client.inner.queue.pause_all();
                self.client.disconnect();
                self.linked = None;
                self.home = self.client.inner.consoles();
                self.home_cur = 0;
            }
            Then::Quit => self.quit = true,
            Then::Lang(l) => {
                crate::lang::set(l);
                crate::lang::save(&self.client.inner.cfg.dir, l);
            }
            Then::CheckUpdate => {
                let stop = Arc::new(AtomicBool::new(false));
                self.updating = Some(stop.clone());
                self.busy("Looking for a new version", "", Then::StopUpdate);
                self.client.newest(stop);
            }
            Then::Update(r) => {
                if self.client.inner.queue.running() {
                    return self.tell("A transfer is running", "Wait until it is done, or pause it. Then update.");
                }
                let stop = Arc::new(AtomicBool::new(false));
                self.updating = Some(stop.clone());
                self.busy(&format!("Getting version {}", r.version), "", Then::StopUpdate);
                self.new_version = Some(r.clone());
                self.client.update(r, stop);
            }
            Then::StopUpdate => {
                if self.installing {
                    return;
                }
                if let Some(s) = &self.updating {
                    s.store(true, Ordering::Relaxed);
                }
                if self.new_version.is_some() {
                    // The file on the card is still being written: until that ends, no new start.
                    self.busy("Stopping", "", Then::Nothing);
                } else {
                    self.updating = None;
                }
            }
            Then::Play(host) => {
                let carry = self.carry.take();
                if self.playing.is_some() {
                    return;
                }
                // A clip that was just closed may still hold the video decoder for a moment.
                if crate::clipplay::busy() {
                    return self.say("A clip is still closing. Try again in a moment.", false);
                }
                let Some(k) = self.saved_play.keys(&host).cloned() else { return self.run(Then::PairPlay(host, false)) };
                // Known to be off: asked at once, not after the PS5 has refused. The permission
                // of the PS5's user does not stop a start: the helper also says "no" when the PS5
                // does not tell it.
                if self.play_switch == Some(Switch::Off) && self.linked.as_ref().is_some_and(|c| c.host == host) {
                    return self.ask_turn_on(Then::TurnOnPlay(host, true));
                }
                // Each start tries the PS5's home address first again.
                crate::away::home(&host);
                self.busy("Starting Remote Play", "", Then::StopPlay);
                let name = self.home.iter().find(|c| c.host == host).map_or("the PS5", |c| c.shown()).to_string();
                let tx = self.client.inner.tx.clone();
                let set = self.saved_play.now(self.docked);
                let video = set.video.clone();
                self.play_no += 1;
                let no = self.play_no;
                match Play::start(&k, set, self.saved_play.away.clone(), self.machine.clone(), move |e| drop(tx.send(Event::Play(no, e)))) {
                    Ok(play) => {
                        let seat = carry.filter(|s| !s.over);
                        play.seat(seat.as_ref().map(|s| s.seat.feed()));
                        self.playing = Some(Playing { play, host, video, away: false, asked: false, again: false, picture: false, stats: String::new(), name, open: 0.0, came: 0, began: self.ms, pictures: 0, shut: None, ended: None, seat, solo: false });
                    }
                    Err(t) => self.tell("Remote Play did not start", t),
                }
            }
            Then::AskJoin(host) => {
                if self.helper_of(&host).is_none() {
                    return self.tell("Connect to this PS5 first", "A second player goes through the PS5's helper, which does not know this Switch yet. Choose the PS5 on the first screen, then “Files, transfers and settings”.");
                }
                let mut v = vec![choice("Controller only: I look at the TV", Then::Join(host.clone(), false)), choice("Cancel", Then::Nothing)];
                if self.saved_play.keys(&host).is_some() {
                    v.insert(0, choice("With the picture on this Switch", Then::Join(host, true)));
                }
                self.question("Join as Player 2", "Someone else plays as Player 1 with a controller at the PS5, and your buttons become a second controller there. The PS5's helper has to be running.", v);
            }
            Then::Join(host, true) => {
                self.run(Then::Play(host));
                // Not a button reaches Player 1's controller: the place is asked for at once.
                if self.playing.as_ref().is_some_and(|p| p.seat.is_none() && !p.solo) {
                    self.take_seat();
                }
            }
            Then::Join(host, false) => self.start_solo(host),
            Then::Seat(on) => self.set_seat(on),
            Then::Tail => self.tail_panel(),
            Then::TailOn => {
                self.tail.phase = Phase::Starting;
                self.client.tail_set(true, false);
                self.tail_panel();
            }
            Then::TailOff => self.client.tail_set(false, false),
            Then::AskTailForget => self.question(
                "Sign this Switch out of Tailscale?",
                "It forgets its sign-in and cannot reach your PS5 away from home until you sign it in again. It stays in the list of your Tailscale network until you remove it there.",
                vec![danger("Sign out", Then::TailForget), choice("Cancel", Then::Tail)],
            ),
            Then::TailForget => self.client.tail_set(false, true),
            Then::TailAgain => {
                self.client.tail_set(false, true);
                self.run(Then::TailOn);
            }
            Then::TailTry(on) => {
                let Some(host) = self.linked.as_ref().map(|c| c.host.clone()) else { return };
                self.busy(if on { "Connecting through Tailscale" } else { "Back to the home network" }, "", Then::Nothing);
                self.client.tail_try(host, on);
            }
            Then::TailSearch => {
                self.busy("Looking for your PS5s on Tailscale", "", Then::Nothing);
                self.client.tail_search(true);
            }
            Then::CheatFind => self.cheats_ask(),
            Then::CheatAskRemove => self.cheats_ask_remove(),
            Then::CheatRemove(id) => self.client.cheat_remove(id),
            Then::ShotCopy(c) => self.shots_copy(c),
            t @ (Then::SaveBackup(_) | Then::SaveRestoreMenu(_) | Then::SaveDeleteMenu(_) | Then::SaveAskRestore(..) | Then::SaveRestore(..) | Then::SaveAskDelete(_) | Then::SaveDelete(_)) => self.saves_run(t),
            Then::AskTail(host) => {
                let now = self.home.iter().find(|c| c.host == host).map_or(String::new(), |c| c.tail.clone());
                self.type_in(Ask::Tail(host), "This PS5's Tailscale address (100.x.x.x); empty: none", if now.is_empty() { "100.".into() } else { now }, 2, 15);
            }
            Then::Ps5Tail => {
                let Some(host) = self.linked.as_ref().map(|c| c.host.clone()) else { return };
                self.tail_wait = true;
                self.busy(ASKING, "", Then::Nothing);
                self.client.ps5_tail(host, TailOp::Status, true);
            }
            Then::Ps5TailOn | Then::Ps5TailOff => {
                let Some(host) = self.linked.as_ref().map(|c| c.host.clone()) else { return };
                let on = matches!(t, Then::Ps5TailOn);
                self.tail_wait = true;
                self.tail_asked = self.ms;
                self.busy(if on { "Putting the PS5 on Tailscale" } else { "Taking the PS5 off Tailscale" }, "", Then::Nothing);
                self.client.ps5_tail(host, if on { TailOp::Enable } else { TailOp::Disable }, true);
            }
            Then::TurnOnPlay(host, start) => {
                self.busy("Turning on Remote Play", "", Then::Nothing);
                self.client.turn_on_play(host, start);
            }
            Then::PairPlay(host, turn_on) => {
                if self.linked.is_none() {
                    return self.tell("Not paired for Remote Play", "Connect to the PS5 first. Pairing goes through its helper.");
                }
                self.busy("Pairing for Remote Play", "This is needed only once.", Then::Nothing);
                self.client.pair_play(host, turn_on);
            }
            Then::EnterPasscode => self.type_in(Ask::Passcode, "The passcode of the PS5's user", String::new(), 1, 4),
            Then::NoPasscode => self.passcode(None),
            Then::PressFor(b, ms) => {
                if let Some(p) = &self.playing {
                    p.play.press(b, ms);
                }
            }
            Then::Stats => {
                self.saved_play.settings.stats ^= true;
                self.save_play();
            }
            Then::Reconnect => {
                if let Some(p) = &mut self.playing {
                    p.play.stop();
                    p.again = true;
                    self.busy("Reconnecting", "", Then::StopPlay);
                }
            }
            Then::StopPlay => {
                if let Some(p) = &mut self.playing {
                    p.play.stop();
                    p.again = false;
                    if !p.picture {
                        // Still asking the PS5, which may never answer: not waited for. It ends
                        // by itself, and what it still reports is no longer listened to.
                        p.play.leave();
                        self.play_no += 1;
                        return self.over(None);
                    }
                    p.shut = Some(0.0);
                    self.busy("Stopping Remote Play", "", Then::Nothing);
                }
            }
        }
    }

    fn passcode(&mut self, p: Option<String>) {
        if let Some(play) = &self.playing {
            play.play.passcode(p);
            self.busy("Starting Remote Play", "", Then::StopPlay);
        }
    }

    fn copy(&mut self) {
        let (from, to) = (&self.panes[self.active], &self.panes[1 - self.active]);
        if to.at_drives() {
            return self.tell("Where to?", "First open the folder on the PS5 that it should go into, on the right.");
        }
        if to.remote && self.volumes.iter().any(|v| !v.writable && under(&to.path, &v.path)) {
            return self.tell("Read only", "That drive on the PS5 cannot be written to.");
        }
        let host = self.linked.as_ref().map_or(String::new(), |c| c.host.clone());
        let jobs: Vec<Job> = from.picked().into_iter().map(|e| Job {
            id: String::new(),
            up: to.remote,
            host: host.clone(),
            from: from.full(&e.name),
            to: to.full(&e.name),
            name: e.name,
            dir: e.dir,
            skip: false,
            bytes: e.size,
            done_bytes: 0,
        }).collect();
        if jobs.is_empty() {
            return;
        }
        if !to.remote {
            if let Some(j) = jobs.iter().find(|j| crate::sys::bad_name(&j.name)) {
                let t = format!("The SD card cannot hold the name “{}”. Rename it first.", j.name);
                return self.tell("That name does not fit", t);
            }
        }
        let clash = |j: &Job| self.transfers().iter().any(|t| t.state() != State::Done && t.job().to == j.to && t.job().up == j.up);
        if jobs.iter().any(clash) {
            return self.tell("Already on the list", "Something is being copied to that place already. See Transfers.");
        }
        self.tag += 1;
        self.client.exists(self.tag, to.remote, jobs.iter().map(|j| j.to.clone()).collect());
        self.check = Some((self.tag, jobs));
    }

    fn ask_delete(&mut self) {
        let p = &self.panes[self.active];
        let picked = p.picked();
        let paths: Vec<String> = picked.iter().map(|e| p.full(&e.name)).collect();
        let Some(first) = picked.first() else { return };
        let title = if picked.len() == 1 { format!("Delete {}?", first.name) } else { format!("Delete {} items?", picked.len()) };
        let mut text = match (picked.len(), first.dir) {
            (1, true) => "The folder and everything in it".to_string(),
            (1, false) => format!("The file ({})", size_text(first.size)),
            _ => "All of them, with everything inside,".into(),
        };
        text += if p.remote { " will be gone from the PS5 for good." } else { " will be gone from the SD card for good." };
        if !p.remote && paths.iter().any(|p| crate::local::is_system(p)) {
            text += "\nWarning: your Switch's games, saves or homebrew setup may need this. Without it the Switch may no longer start as it does now.";
        }
        self.question(title, text, vec![danger("Delete", Then::Delete(p.remote, paths)), choice("Cancel", Then::Nothing)]);
    }

    /// The person's own name for a saved PS5, everywhere it shows; empty: the PS5's again.
    fn name_ps5(&mut self, host: &str, label: &str) {
        self.client.name_console(host, label);
        self.home = self.client.inner.consoles();
        if let Some(c) = self.linked.as_mut().filter(|c| c.host == host) {
            c.label = label.into();
        }
        self.dirty = true;
    }

    // ---- the keyboard

    fn type_in(&mut self, a: Ask, title: &str, initial: String, kind: u32, max: u32) {
        self.ask = Some((a, Keyboard { title: title.into(), initial, kind, max }));
    }

    /// What to show; the answer comes back through [`App::typed`].
    pub fn keyboard(&mut self) -> Option<Keyboard> {
        let (a, k) = self.ask.take()?;
        self.typing = Some(a);
        Some(k)
    }

    pub fn typed(&mut self, text: Option<String>) {
        self.dirty = true;
        let (Some(a), text) = (self.typing.take(), text.map(|t| t.trim().to_string())) else { return };
        let Some(text) = text.filter(|t| !t.is_empty()) else {
            match a {
                Ask::Code => self.run(Then::GiveUp),
                Ask::Passcode => self.passcode(None),
                _ => {}
            }
            return;
        };
        match a {
            Ask::Passcode if text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit()) => self.passcode(Some(text)),
            Ask::Passcode => self.question("The passcode has four digits", "", vec![choice("Enter the passcode", Then::EnterPasscode), choice("Cancel", Then::NoPasscode)]),
            Ask::Code => match text.parse::<u32>() {
                Ok(n) if text.len() == 6 => {
                    self.busy("Pairing", "", Then::GiveUp);
                    self.client.pair(n);
                }
                _ => {
                    self.question("The code has six digits", "Look at the PS5's screen for it.", vec![choice("Enter the code", Then::EnterCode), choice("Cancel", Then::GiveUp)]);
                }
            },
            Ask::Tail(host) => match text.trim().trim_end_matches('.') {
                "" | "100" => self.client.tail_typed(host, None),
                t => match t.parse::<std::net::Ipv4Addr>() {
                    Ok(ip) if ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64 => self.client.tail_typed(host, Some(ip)),
                    _ => self.question("That is no Tailscale address", format!("“{t}” is not one: they start with 100 and look like 100.101.102.103. The PS5's own is shown in its Console tab under Tailscale, and in the list of your devices at Tailscale."), vec![choice("Type it again", Then::AskTail(host)), choice("Cancel", Then::Nothing)]),
                },
            },
            Ask::CheatQuery => {
                let q: String = text.chars().filter(|c| !c.is_control()).take(40).collect();
                self.cheats_search(q);
            }
            Ask::Name(host) => {
                let name: String = text.chars().filter(|c| !c.is_control()).take(NAME_MAX as usize).collect();
                self.name_ps5(&host, name.trim());
            }
            Ask::Address => match text.parse::<std::net::Ipv4Addr>() {
                Ok(ip) => {
                    let host = ip.to_string();
                    let c = self.home.iter().find(|c| c.host == host).cloned().unwrap_or(Console { host, ..Default::default() });
                    self.run(Then::Connect(c));
                }
                Err(_) => self.question("That is no address", format!("“{text}” does not look like 192.168.1.20. The PS5 shows its address under Settings > Network > View Connection Status."), vec![choice("Type it again", Then::AskAddress), choice("Cancel", Then::Nothing)]),
            },
            Ask::Mkdir(s) | Ask::Rename(s, _) if text.contains('/') || text == "." || text == ".." || (s == 0 && crate::sys::bad_name(&text)) => {
                self.tell("That name does not work", "A name cannot hold / and, on the SD card, none of \\ : * ? \" < > | and no dot at the end.");
            }
            Ask::Mkdir(s) => {
                self.panes[s].want = Some(text.clone());
                let path = self.panes[s].full(&text);
                self.panes[s].list = None;
                self.busy("Making the folder", "", Then::Nothing);
                self.client.mkdir(s == 1, path);
            }
            Ask::Rename(_, old) if old == text => {}
            Ask::Rename(s, old) => {
                let p = &mut self.panes[s];
                let (from, to) = (p.full(&old), p.full(&text));
                p.want = Some(text);
                p.list = None;
                self.busy("Renaming", "", Then::Nothing);
                self.client.rename(s == 1, from, to);
            }
        }
    }
}

pub fn named(name: &str) -> &str {
    if name.is_empty() { "the PS5" } else { name }
}

fn parent(p: &str) -> String {
    match p.trim_end_matches('/').rsplit_once('/') {
        Some(("", _)) | None => "/".into(),
        Some((d, _)) => d.into(),
    }
}

fn under(p: &str, dir: &str) -> bool {
    p.strip_prefix(dir).is_some_and(|r| r.is_empty() || r.starts_with('/'))
}
