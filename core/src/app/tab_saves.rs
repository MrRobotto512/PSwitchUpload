//! The Saves tab: the PS5's saves, and their backups on the SD card.
use std::collections::HashMap;

use super::{choice, danger, key, App, Then};
use crate::saves::{Backup, Event, Key, Save, Work};
use crate::sys::size_text;

/// How many backups a menu offers: the newest ones.
const OFFERED: usize = 6;

#[derive(Default)]
pub struct Saves {
    /// `None`: not answered yet.
    pub list: Option<Result<Vec<Save>, String>>,
    pub backups: HashMap<Key, Vec<Backup>>,
    pub cur: usize,
    /// A backup or a restore that is running, and where it is.
    pub busy: Option<(Work, Save)>,
    pub step: String,
}

impl Saves {
    pub fn of(&self, s: &Save) -> &[Backup] {
        self.backups.get(&(s.user, s.title_id.clone())).map_or(&[], Vec::as_slice)
    }
    fn at(&self) -> Option<Save> {
        self.list.as_ref()?.as_ref().ok()?.get(self.cur).cloned()
    }
}

fn label(b: &Backup) -> String {
    format!("{}   {}{}", b.when(), size_text(b.size), if b.before { "   before a restore" } else { "" })
}

impl App {
    pub(super) fn saves_show(&mut self) {
        self.client.saves();
    }

    pub(super) fn saves_key(&mut self, k: u32) {
        let s = &mut self.saves;
        let len = s.list.as_ref().and_then(|r| r.as_ref().ok()).map_or(0, Vec::len);
        let (last, page) = (len.saturating_sub(1), crate::view::SAVE_ROWS - 1);
        match k {
            key::UP if len > 0 => s.cur = if s.cur == 0 { last } else { s.cur - 1 },
            key::DOWN if len > 0 => s.cur = if s.cur >= last { 0 } else { s.cur + 1 },
            key::ZL => s.cur = s.cur.saturating_sub(page),
            key::ZR => s.cur = (s.cur + page).min(last),
            key::MINUS => {
                s.list = None;
                self.saves_show();
            }
            key::A | key::X if matches!(s.list, Some(Err(_))) => {
                s.list = None;
                self.saves_show();
            }
            key::A | key::X if s.busy.is_some() => self.say("Wait until the running backup or restore has finished.", false),
            key::X => {
                if let Some(save) = s.at() {
                    self.run(Then::SaveBackup(save));
                }
            }
            key::A => {
                let Some(save) = s.at() else { return };
                let mut c = vec![choice("Back up to the SD card", Then::SaveBackup(save.clone()))];
                if !s.of(&save).is_empty() {
                    c.push(choice("Restore a backup", Then::SaveRestoreMenu(save.clone())));
                    c.push(choice("Delete a backup", Then::SaveDeleteMenu(save.clone())));
                }
                let name = save.shown().to_string();
                self.menu(name, c);
            }
            _ => {}
        }
    }

    pub(super) fn saves_run(&mut self, t: Then) {
        let restore = matches!(t, Then::SaveRestoreMenu(_));
        match t {
            Then::SaveBackup(s) => {
                // Twice the save and a little: FAT keeps whole clusters.
                if crate::sys::space().is_some_and(|(free, _)| free < s.size + (8 << 20)) {
                    return self.tell("The SD card is full", format!("This save needs {} on the SD card.", size_text(s.size)));
                }
                self.saves.step = "Copying the save to the SD card".into();
                self.saves.busy = Some((Work::Backup, s.clone()));
                self.client.save_backup(s);
            }
            Then::SaveRestoreMenu(s) | Then::SaveDeleteMenu(s) => {
                let c = self.saves.of(&s).iter().take(OFFERED).map(|b| choice(&label(b), if restore { Then::SaveAskRestore(s.clone(), b.clone()) } else { Then::SaveAskDelete(b.clone()) })).collect();
                self.menu(format!("{} of {}", if restore { "Restore a backup" } else { "Delete a backup" }, s.shown()), c);
            }
            Then::SaveAskRestore(s, b) => {
                let text = format!("The backup from {} replaces the save that is on the PS5 now. That one is backed up first, so you can go back. Close the game on the PS5 before you restore. A backup works on the PS5 and for the user it was made from.", b.when());
                self.question(format!("Restore the save of {}?", s.shown()), text, vec![danger("Restore", Then::SaveRestore(s, b)), choice("Cancel", Then::Nothing)]);
            }
            Then::SaveRestore(s, b) => {
                if crate::sys::space().is_some_and(|(free, _)| free < s.size + (8 << 20)) {
                    return self.tell("The SD card is full", format!("The save on the PS5 is backed up before a restore, and that needs {} on the SD card.", size_text(s.size)));
                }
                self.saves.step = "Starting".into();
                self.saves.busy = Some((Work::Restore, s.clone()));
                self.client.save_restore(s, b.dir);
            }
            Then::SaveAskDelete(b) => {
                let text = format!("The backup from {} ({}) is deleted from the SD card. The save on the PS5 is not touched.", b.when(), size_text(b.size));
                self.question("Delete this backup?", text, vec![danger("Delete", Then::SaveDelete(b)), choice("Cancel", Then::Nothing)]);
            }
            Then::SaveDelete(b) => self.client.backup_delete(b),
            _ => {}
        }
    }

    pub(super) fn saves_event(&mut self, e: Event) {
        let s = &mut self.saves;
        match e {
            Event::Listed(Ok(list)) => {
                // The cursor stays on its save when the list changes around it.
                let at = s.at().map(|x| x.path);
                s.cur = at.and_then(|p| list.iter().position(|x| x.path == p)).unwrap_or(s.cur).min(list.len().saturating_sub(1));
                s.list = Some(Ok(list));
            }
            Event::Listed(Err(e)) => s.list = Some(Err(e)),
            Event::Backups(b) => s.backups = b,
            Event::Step(t) => s.step = t,
            Event::Done { work, save, result } => {
                s.busy = None;
                self.free = crate::sys::space();
                self.client.saves();
                match (work, result) {
                    (Work::Backup, Ok(())) => self.say(format!("The save of {} is backed up on the SD card.", save.shown()), false),
                    (Work::Restore, Ok(())) => self.tell("The save is restored", format!("{} has its save from the backup again. Start the game on the PS5 to use it.", save.shown())),
                    (Work::Backup, Err(e)) => self.tell("The backup was not made", e),
                    (Work::Restore, Err(e)) => self.tell("The restore did not finish", e),
                }
            }
            Event::Deleted(r) => {
                self.free = crate::sys::space();
                match r {
                    Ok(()) => self.say("The backup is deleted.", false),
                    Err(e) => self.tell("The backup was not deleted", e),
                }
            }
        }
    }
}
