//! The Cheats tab: the games that have cheat files on the PS5, a game's cheats with their
//! switches, and the search in the community's lists.
use super::{choice, danger, key, App, Ask, Then};
use crate::cheats::{self, Event, Found, Mod, Status, Title};

/// How often the PS5 is asked again while the tab shows.
const EVERY_MS: u64 = 4000;

#[derive(Default)]
pub struct Cheats {
    /// `None`: not answered yet.
    pub titles: Option<Result<Vec<Title>, String>>,
    pub status: Status,
    pub cur: usize,
    /// A game's cheats, over the list.
    pub open: Option<Game>,
    /// A search, over either.
    pub find: Option<Find>,
    asked: u64,
}

pub struct Game {
    pub id: String,
    pub name: String,
    pub mods: Option<Result<Vec<Mod>, String>>,
    pub cur: usize,
    /// The cheat whose switch the PS5 is being asked to move.
    pub switching: Option<i32>,
}

pub struct Find {
    pub query: String,
    pub found: Option<Result<Vec<Found>, String>>,
    pub cur: usize,
    /// The file being fetched and put on the PS5.
    pub adding: Option<String>,
}

fn step(cur: &mut usize, len: usize, k: u32, page: usize) -> bool {
    if len == 0 {
        return false;
    }
    let last = len - 1;
    *cur = match k {
        key::UP => if *cur == 0 { last } else { *cur - 1 },
        key::DOWN => if *cur >= last { 0 } else { *cur + 1 },
        key::ZL => cur.saturating_sub(page),
        key::ZR => (*cur + page).min(last),
        _ => return false,
    };
    true
}

impl App {
    pub(super) fn cheats_show(&mut self) {
        self.cheats.asked = self.ms.max(1);
        self.client.cheats();
    }

    /// The PS5 is asked again every few seconds while its answer is on the screen: a game
    /// starting or a cheat landing shows by itself.
    pub(super) fn cheats_tick(&mut self) {
        let c = &mut self.cheats;
        if self.dialog.is_some() || !self.up || c.find.is_some() || !matches!(c.titles, Some(Ok(_))) || self.ms < c.asked + EVERY_MS {
            return;
        }
        c.asked = self.ms;
        self.client.cheats();
    }

    pub(super) fn cheats_key(&mut self, k: u32) {
        let page = crate::view::CHEAT_ROWS - 1;
        if let Some(f) = &mut self.cheats.find {
            let found = f.found.as_ref().and_then(|r| r.as_ref().ok());
            match k {
                key::B => self.cheats.find = None,
                key::X | key::MINUS => self.run(Then::CheatFind),
                key::A if f.adding.is_some() => {}
                key::A => match found.and_then(|v| v.get(f.cur)).cloned() {
                    Some(x) => {
                        f.adding = Some(x.file.clone());
                        self.client.cheat_add(x);
                    }
                    // A search that failed is tried again.
                    None if matches!(f.found, Some(Err(_))) => {
                        f.found = None;
                        self.client.cheat_search(f.query.clone());
                    }
                    None => {}
                },
                _ => {
                    // Only what the list shows can be reached.
                    step(&mut f.cur, found.map_or(0, Vec::len).min(cheats::FOUND_MAX), k, page);
                }
            }
            return;
        }
        if let Some(g) = &mut self.cheats.open {
            let mods = g.mods.as_ref().and_then(|r| r.as_ref().ok());
            match k {
                key::B => self.cheats.open = None,
                key::MINUS => {
                    g.mods = None;
                    self.client.cheat_mods(g.id.clone());
                }
                key::X => {
                    let c = vec![choice("Find more cheats for this game", Then::CheatFind), danger("Remove this game's cheat files", Then::CheatAskRemove)];
                    let name = g.name.clone();
                    self.menu(name, c);
                }
                key::A if g.switching.is_some() => {}
                key::A => match mods.and_then(|v| v.get(g.cur)) {
                    Some(m) if m.version_locked && !m.on => {
                        let note = m.note();
                        self.tell("This cheat is for another version", format!("{note}. The PS5 does not switch it on, because it would write to the wrong places in the game."));
                    }
                    Some(m) => {
                        g.switching = Some(m.index);
                        self.client.cheat_switch(g.id.clone(), m.index, !m.on);
                    }
                    None if matches!(g.mods, Some(Err(_))) => {
                        g.mods = None;
                        self.client.cheat_mods(g.id.clone());
                    }
                    None => {}
                },
                _ => {
                    step(&mut g.cur, mods.map_or(0, Vec::len), k, page);
                }
            }
            return;
        }
        let c = &mut self.cheats;
        let titles = c.titles.as_ref().and_then(|r| r.as_ref().ok());
        match k {
            key::MINUS => {
                c.titles = None;
                self.cheats_show();
            }
            key::X => self.run(Then::CheatFind),
            key::Y if matches!(c.titles, Some(Ok(_))) => {
                let on = !c.status.enabled;
                self.client.cheat_engine(on);
            }
            key::A => match titles.and_then(|v| v.get(c.cur)) {
                Some(t) => {
                    c.open = Some(Game { id: t.title_id.clone(), name: cheats::shown(t).to_string(), mods: None, cur: 0, switching: None });
                    self.client.cheat_mods(t.title_id.clone());
                }
                None if matches!(c.titles, Some(Err(_))) => {
                    c.titles = None;
                    self.cheats_show();
                }
                None => self.run(Then::CheatFind),
            },
            _ => {
                step(&mut c.cur, titles.map_or(0, Vec::len), k, page);
            }
        }
    }

    /// The keyboard for a search: it starts with the game that is open or running.
    pub(super) fn cheats_ask(&mut self) {
        let c = &self.cheats;
        let start = match (&c.find, &c.open) {
            (Some(f), _) => f.query.clone(),
            (None, Some(g)) => g.id.clone(),
            (None, None) if c.status.game_running => c.status.game_title_id.clone(),
            _ => String::new(),
        };
        self.type_in(Ask::CheatQuery, "A game's name, or its ID like CUSA01234", start, 0, 40);
    }

    pub(super) fn cheats_search(&mut self, query: String) {
        self.cheats.find = Some(Find { query: query.clone(), found: None, cur: 0, adding: None });
        self.client.cheat_search(query);
    }

    pub(super) fn cheats_ask_remove(&mut self) {
        let Some(g) = &self.cheats.open else { return };
        let (id, name) = (g.id.clone(), g.name.clone());
        self.question(format!("Remove the cheat files of {name}?"), "Its cheat files are deleted from the PS5, and which of them were switched on is forgotten. The game and its saves are not touched.", vec![danger("Remove", Then::CheatRemove(id)), choice("Cancel", Then::Nothing)]);
    }

    pub(super) fn cheats_event(&mut self, e: Event) {
        let c = &mut self.cheats;
        match e {
            Event::Listed(Ok((titles, status))) => {
                // The cursor stays on its game when the list changes around it.
                let at = c.titles.as_ref().and_then(|r| r.as_ref().ok()).and_then(|v| v.get(c.cur)).map(|t| t.title_id.clone());
                c.cur = at.and_then(|id| titles.iter().position(|t| t.title_id == id)).unwrap_or(c.cur).min(titles.len().saturating_sub(1));
                (c.titles, c.status) = (Some(Ok(titles)), status);
                // What happened to each cheat in the running game is asked for with it.
                let st = &c.status;
                if let Some(g) = c.open.as_ref().filter(|g| g.switching.is_none() && g.mods.is_some() && c.find.is_none() && st.game_running && st.game_title_id.eq_ignore_ascii_case(&g.id)) {
                    self.client.cheat_mods(g.id.clone());
                }
            }
            Event::Listed(Err(e)) => c.titles = Some(Err(e)),
            Event::Mods { title, mods } => {
                if let Some(g) = c.open.as_mut().filter(|g| g.id == title) {
                    g.cur = g.cur.min(mods.as_ref().map_or(0, |v| v.len().saturating_sub(1)));
                    (g.mods, g.switching) = (Some(mods), None);
                }
            }
            Event::Switched { title, done, .. } => {
                self.client.cheat_mods(title);
                self.client.cheats();
                if let Err(e) = done {
                    self.tell("The cheat was not switched", e);
                }
            }
            Event::Engine(Ok(on)) => {
                c.status.enabled = on;
                self.say(if on { "The cheat engine is on." } else { "The cheat engine is off." }, false);
            }
            Event::Engine(Err(e)) => self.tell("The cheat engine", e),
            Event::Found { query, found } => {
                if let Some(f) = c.find.as_mut().filter(|f| f.query == query) {
                    f.found = Some(found);
                }
            }
            Event::Added { file, done } => {
                if let Some(f) = &mut c.find {
                    f.adding = None;
                }
                match done {
                    Ok(()) => {
                        // What was open is listed anew: its cheats may have changed places.
                        if let Some(g) = &mut c.open {
                            g.mods = None;
                            self.client.cheat_mods(g.id.clone());
                        }
                        self.client.cheats();
                        self.say(format!("{file} is on the PS5."), false);
                    }
                    Err(e) => self.tell("The cheat file was not added", e),
                }
            }
            Event::Removed { title, done } => match done {
                Ok(()) => {
                    if c.open.as_ref().is_some_and(|g| g.id == title) {
                        c.open = None;
                    }
                    self.client.cheats();
                    self.say("The cheat files are removed.", false);
                }
                Err(e) => self.tell("The cheat files were not removed", e),
            },
        }
    }
}
