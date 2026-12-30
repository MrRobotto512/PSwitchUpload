//! Save data: the PS5's saves listed by its helper, copied whole to the SD card, and put back.
//!
//! A backup is the save's folder as it is on the PS5 (`/user/home/<user>/savedata_prospero/<game>`
//! for a PS5 game, `…/savedata/<game>` for a PS4 one), copied by the transfer queue like any
//! other folder. Putting one back follows ps5upload's engine (`save_backup.rs`): the save that is
//! there now is backed up first, then its folder is emptied and the backup copied into it.
//!
//! On the SD card: `<app folder>/saves/<PS5>/<user>/<game>/<when>/<game>/…`, with a `backup.json`
//! beside the copy once it is whole.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::client::{join, Client, Inner};
use crate::gen;
use crate::transfer::{Job, State, Transfer};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Save {
    pub title_id: String,
    /// The PS5's number for the user, as in the folder's name (hex there).
    pub user: u32,
    pub path: String,
    pub size: u64,
    /// When the game last wrote it.
    pub mtime: u64,
    pub ps4: bool,
    /// The game's name when it is installed; else empty.
    #[serde(default)]
    pub name: String,
    /// The user's name; empty when the PS5 did not say.
    #[serde(default)]
    pub who: String,
}

impl Save {
    pub fn shown(&self) -> &str {
        if self.name.is_empty() { &self.title_id } else { &self.name }
    }
    fn key(&self) -> Key {
        (self.user, self.title_id.clone())
    }
}

pub type Key = (u32, String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    /// `2026-12-29_163455`, with `_before` when it was made by a restore.
    pub stamp: String,
    /// The folder that holds the copy and its `backup.json`.
    pub dir: PathBuf,
    pub size: u64,
    /// When the game had last written the save that was copied.
    pub saved: u64,
    /// Made automatically before another backup was put back.
    pub before: bool,
}

impl Backup {
    /// `2026-12-29 16:34`.
    pub fn when(&self) -> String {
        let s = self.stamp.as_bytes();
        if s.len() >= 17 && s[10] == b'_' && self.stamp.is_char_boundary(15) {
            format!("{} {}:{}", &self.stamp[..10], &self.stamp[11..13], &self.stamp[13..15])
        } else {
            self.stamp.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Backup,
    Restore,
}

#[derive(Debug, Clone)]
pub enum Event {
    Listed(Result<Vec<Save>, String>),
    Backups(HashMap<Key, Vec<Backup>>),
    /// Where a backup or a restore is, in words.
    Step(String),
    Done { work: Work, save: Save, result: Result<(), String> },
    Deleted(Result<(), String>),
}

/// What is written beside a finished copy.
#[derive(Serialize, Deserialize)]
struct Record {
    save: Save,
    size: u64,
    #[serde(default)]
    before: bool,
}

const RECORD: &str = "backup.json";

/// `YYYY-MM-DD_HHMMSS` of a time in seconds.
pub fn stamp(secs: u64) -> String {
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Days to a date (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{:02}_{:02}{:02}{:02}", doy - (153 * mp + 2) / 5 + 1, rest / 3600, rest % 3600 / 60, rest % 60)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A game's ID as the PS5 writes them: four letters and five digits (`CUSA01234`, `PPSA01234`).
/// The PS5 keeps folders of its own beside the games' (`sce_backup`): those are no saves.
fn plain(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 9 && b[..4].iter().all(u8::is_ascii_alphabetic) && b[4..].iter().all(u8::is_ascii_digit)
}

/// The saves in the PS5's answer; entries that are not a save folder of a user are left out.
fn read(entries: &[serde_json::Value]) -> Vec<Save> {
    let mut v: Vec<Save> = entries
        .iter()
        .filter_map(|e| {
            let title_id = e["title_id"].as_str()?.to_string();
            let path = e["path"].as_str()?.to_string();
            // Written signed by the helper; all 32 bits are the user's number.
            let user = e["user_id"].as_i64()? as u32;
            let ps4 = e["kind"] == "ps4";
            let under = path.contains("/user/home/") && path.ends_with(&format!("/{}/{title_id}", if ps4 { "savedata" } else { "savedata_prospero" })) && !path.contains("/../");
            (plain(&title_id) && under && user != 0).then(|| Save {
                title_id,
                user,
                path,
                size: e["size"].as_u64().unwrap_or(0),
                mtime: e["mtime"].as_u64().unwrap_or(0),
                ps4: e["kind"] == "ps4",
                ..Default::default()
            })
        })
        .collect();
    v.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| a.path.cmp(&b.path)));
    v
}

impl Inner {
    /// The folder of this PS5's backups on the SD card.
    fn saves_dir(&self) -> PathBuf {
        let c = self.target().unwrap_or_default();
        let id: String = if c.key.len() >= 12 && c.key.is_ascii() { c.key[..12].into() } else { c.host.chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect() };
        self.cfg.dir.join("saves").join(format!("PS5-{id}"))
    }

    pub async fn saves(&self) -> Result<Vec<Save>, String> {
        let mut v = read(&self.paged(gen::METHOD_SAVES_LIST, &json!({})).await.map_err(|f| f.text())?);
        // Names are a help, not a need: an old helper or a refusal leaves the ids.
        if let Ok(apps) = self.paged(gen::METHOD_APP_LIST, &json!({})).await {
            let names: HashMap<&str, &str> = apps.iter().filter_map(|a| Some((a["title_id"].as_str()?, a["title_name"].as_str()?))).filter(|(id, n)| !n.is_empty() && n != id).collect();
            for s in &mut v {
                if let Some(n) = names.get(s.title_id.as_str()) {
                    s.name = n.to_string();
                }
            }
        }
        if let Ok(t) = self.ask(gen::METHOD_USER_LIST, &serde_json::Value::Null).await {
            if let Ok(u) = serde_json::from_str::<serde_json::Value>(&t) {
                let users: HashMap<u32, String> = u["users"].as_array().into_iter().flatten().filter_map(|x| Some((x["id"].as_u64()? as u32, x["name"].as_str()?.to_string()))).collect();
                for s in &mut v {
                    s.who = users.get(&s.user).cloned().unwrap_or_default();
                }
            }
        }
        Ok(v)
    }
}

fn dir_size(p: &Path, depth: u32) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() && depth < 12 => dir_size(&e.path(), depth + 1),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

/// Every finished backup under `root` (one PS5's folder), newest first for each save.
pub fn backups(root: &Path) -> HashMap<Key, Vec<Backup>> {
    let mut all: HashMap<Key, Vec<Backup>> = HashMap::new();
    let dirs = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).map(|e| e.path()).collect::<Vec<_>>();
    for user in dirs(root) {
        for title in dirs(&user) {
            for b in dirs(&title) {
                let Some(r) = crate::client::read_json::<Record>(&b.join(RECORD)) else { continue };
                let stamp = b.file_name().unwrap_or_default().to_string_lossy().into_owned();
                // The record says whose it is; the folders it sits in have to agree.
                if !b.join(&r.save.title_id).is_dir() || title.file_name().is_none_or(|n| n.to_string_lossy() != r.save.title_id) {
                    continue;
                }
                all.entry(r.save.key()).or_default().push(Backup { stamp, dir: b, size: r.size, saved: r.save.mtime, before: r.before });
            }
        }
    }
    for v in all.values_mut() {
        v.sort_by(|a, b| b.stamp.cmp(&a.stamp));
    }
    all
}

fn said(i: &Inner, e: Event) {
    i.send(crate::client::Event::Saves(e));
}

/// Waits for a queued transfer to end. `Err`: why it did not finish.
async fn finish(i: &Arc<Inner>, t: &Arc<Transfer>) -> Result<(), String> {
    let host = t.job().host;
    loop {
        match t.state() {
            State::Done => return Ok(()),
            State::Failed(e) => return Err(e),
            State::Paused => return Err("It was stopped.".into()),
            _ if !i.queue.all().iter().any(|x| Arc::ptr_eq(x, t)) => return Err("It was cancelled.".into()),
            _ if i.target().is_none_or(|c| c.host != host) => return Err("The PS5 was disconnected.".into()),
            _ => tokio::time::sleep(Duration::from_millis(150)).await,
        }
    }
}

fn queue(i: &Arc<Inner>, job: Job) -> Result<Arc<Transfer>, String> {
    let to = job.to.clone();
    i.queue.add(job);
    i.queue.all().into_iter().rev().find(|t| t.job().to == to && t.state() != State::Done).ok_or_else(|| "The copy could not be started.".into())
}

fn drop_transfer(i: &Arc<Inner>, t: &Arc<Transfer>) {
    i.queue.remove(t, i, &tokio::runtime::Handle::current());
}

/// Copies the save's folder to the SD card. Returns the backup's folder.
async fn backup(i: &Arc<Inner>, s: &Save, before: bool) -> Result<PathBuf, String> {
    let host = i.target().map(|c| c.host).ok_or("No PS5 is connected.")?;
    let name = format!("{}{}", stamp(crate::sys::local(now())), if before { "_before" } else { "" });
    let dir = i.saves_dir().join(format!("{:08x}", s.user)).join(&s.title_id).join(name);
    let card = |e: std::io::Error| format!("The SD card could not be written: {e}.");
    if dir.exists() {
        // Two in the same second: the first is not to be mixed with the second.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        return Box::pin(backup(i, s, before)).await;
    }
    std::fs::create_dir_all(&dir).map_err(card)?;
    let to = dir.join(&s.title_id).to_string_lossy().into_owned();
    let job = Job { id: String::new(), up: false, host, name: format!("Save of {}", s.shown()), from: s.path.clone(), to, dir: true, skip: false, bytes: s.size, done_bytes: 0 };
    let t = queue(i, job)?;
    if let Err(e) = finish(i, &t).await {
        drop_transfer(i, &t);
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    let copy = dir.join(&s.title_id);
    let size = tokio::task::block_in_place(|| dir_size(&copy, 0));
    if !copy.is_dir() || size == 0 {
        let _ = std::fs::remove_dir_all(&dir);
        return Err("The PS5 gave nothing for this save.".into());
    }
    crate::client::write_json(&dir.join(RECORD), &Record { save: s.clone(), size, before }).map_err(card)?;
    Ok(dir)
}

/// Puts `from` (a backup's folder) back as the save `s`.
async fn restore(i: &Arc<Inner>, s: &Save, from: &Path) -> Result<(), String> {
    let copy = from.join(&s.title_id);
    let r: Record = crate::client::read_json(&from.join(RECORD)).ok_or("That backup is not complete on the SD card.")?;
    if r.save.key() != s.key() || r.save.ps4 != s.ps4 || !copy.is_dir() {
        return Err("That backup belongs to another save.".into());
    }
    // A game that is running has its save open and writes over whatever is put there.
    if let Ok(st) = i.cheat_status().await {
        if st.game_running && st.game_title_id.eq_ignore_ascii_case(&s.title_id) {
            return Err(format!("{} is running on the PS5. Close the game first, then restore.", s.shown()));
        }
    }
    let host = i.target().map(|c| c.host).ok_or("No PS5 is connected.")?;
    said(i, Event::Step("Backing up the save that is on the PS5 now".into()));
    backup(i, s, true).await.map_err(|e| format!("The save on the PS5 could not be backed up first, so nothing was changed. {e}"))?;
    said(i, Event::Step("Clearing the save's folder on the PS5".into()));
    let half = |e: String| format!("The restore stopped half way: {e} The save that was on the PS5 is in the backup marked “before restore”.");
    for e in i.list(&s.path).await.map_err(|f| half(f.text()))? {
        i.delete(&join(&s.path, &e.name)).await.map_err(|f| half(f.text()))?;
    }
    said(i, Event::Step("Copying the backup to the PS5".into()));
    let job = Job { id: String::new(), up: true, host, name: format!("Restore of {}", s.shown()), from: copy.to_string_lossy().into_owned(), to: s.path.clone(), dir: true, skip: false, bytes: r.size, done_bytes: 0 };
    let t = queue(i, job).map_err(half)?;
    // Left on the list when it fails: resuming it there finishes the restore.
    finish(i, &t).await.map_err(|e| half(format!("{e} You can resume it under Transfers.")))
}

impl Client {
    pub fn saves(&self) {
        self.go(|i| async move { said(&i, Event::Listed(i.saves().await)) });
        self.backups();
    }

    /// Looks at the SD card again.
    pub fn backups(&self) {
        let i = self.inner.clone();
        self.rt.spawn_blocking(move || said(&i, Event::Backups(backups(&i.saves_dir()))));
    }

    pub fn save_backup(&self, s: Save) {
        self.go(|i| async move {
            let result = backup(&i, &s, false).await.map(drop);
            said(&i, Event::Backups(tokio::task::block_in_place(|| backups(&i.saves_dir()))));
            said(&i, Event::Done { work: Work::Backup, save: s, result });
        });
    }

    pub fn save_restore(&self, s: Save, from: PathBuf) {
        self.go(move |i| async move {
            let result = restore(&i, &s, &from).await;
            said(&i, Event::Backups(tokio::task::block_in_place(|| backups(&i.saves_dir()))));
            said(&i, Event::Done { work: Work::Restore, save: s, result });
        });
    }

    pub fn backup_delete(&self, b: Backup) {
        let i = self.inner.clone();
        self.rt.spawn_blocking(move || {
            // Only a folder that is a backup of this app's making, under its own folder.
            let ours = b.dir.starts_with(i.cfg.dir.join("saves")) && b.dir.join(RECORD).is_file();
            let r = if ours { std::fs::remove_dir_all(&b.dir).map_err(|e| format!("The SD card: {e}")) } else { Err("That is not a backup.".to_string()) };
            said(&i, Event::Backups(backups(&i.saves_dir())));
            said(&i, Event::Deleted(r));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_becomes_a_name_that_sorts() {
        assert_eq!(stamp(0), "1970-01-01_000000");
        assert_eq!(stamp(1_798_562_095), "2026-12-29_163455");
        assert_eq!(stamp(951_782_400), "2000-02-29_000000");
        assert!(stamp(1_798_562_095) < stamp(1_798_562_096));
        let b = Backup { stamp: "2026-12-29_163455_before".into(), dir: PathBuf::new(), size: 0, saved: 0, before: true };
        assert_eq!(b.when(), "2026-12-29 16:34");
    }

    #[test]
    fn only_save_folders_of_users_are_listed() {
        let v = read(&serde_json::from_str::<Vec<serde_json::Value>>(
            r#"[{"title_id":"PPSA01325","user_id":395971800,"path":"/user/home/179a0cd8/savedata_prospero/PPSA01325","size":100,"mtime":50,"kind":"ps5"},
                {"title_id":"CUSA00900","user_id":-1879048191,"path":"/user/home/90000001/savedata/CUSA00900","size":7,"mtime":90,"kind":"ps4"},
                {"title_id":"../x","user_id":1,"path":"/user/home/1/savedata/../x","size":1,"mtime":1,"kind":"ps4"},
                {"title_id":"CUSA00001","user_id":1,"path":"/data/CUSA00001","size":1,"mtime":1,"kind":"ps4"},
                {"title_id":"CUSA00002","user_id":0,"path":"/user/home/0/savedata/CUSA00002","size":1,"mtime":1,"kind":"ps4"},
                {"title_id":"sce_backup","user_id":7,"path":"/user/home/7/savedata/sce_backup","size":0,"mtime":1,"kind":"ps4"},
                {"title_id":"CUSA00003","user_id":7,"path":"/user/home/7/savedata_prospero/CUSA00003","size":1,"mtime":1,"kind":"ps4"},
                {"path":"/user/home/1/savedata/CUSA3"}]"#,
        ).unwrap());
        assert_eq!(v.len(), 2);
        // Newest first, and a user number above i32::MAX comes back whole.
        assert_eq!((v[0].title_id.as_str(), v[0].user, v[0].ps4), ("CUSA00900", 0x9000_0001, true));
        assert_eq!((v[1].title_id.as_str(), v[1].user, v[1].ps4), ("PPSA01325", 0x179a_0cd8, false));
    }

    #[test]
    fn only_whole_backups_are_found() {
        let root = std::env::temp_dir().join(format!("ps5nx-saves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let s = Save { title_id: "PPSA01325".into(), user: 0x179a_0cd8, path: "/user/home/179a0cd8/savedata_prospero/PPSA01325".into(), size: 5, mtime: 77, ..Default::default() };
        let make = |stamp: &str, whole: bool, before: bool| {
            let d = root.join("179a0cd8").join("PPSA01325").join(stamp);
            std::fs::create_dir_all(d.join("PPSA01325").join("sce_sys")).unwrap();
            std::fs::write(d.join("PPSA01325").join("sdimg_x"), b"12345").unwrap();
            std::fs::write(d.join("PPSA01325").join("sce_sys").join("param.sfo"), b"123").unwrap();
            if whole {
                crate::client::write_json(&d.join(RECORD), &Record { save: s.clone(), size: 8, before }).unwrap();
            }
        };
        make("2026-12-28_101010", true, false);
        make("2026-12-29_101010_before", true, true);
        make("2026-12-29_111111", false, false);
        // A record that names another game than the folder it is in.
        let odd = root.join("179a0cd8").join("CUSA00001").join("2026-12-29_121212");
        std::fs::create_dir_all(odd.join("PPSA01325")).unwrap();
        crate::client::write_json(&odd.join(RECORD), &Record { save: s.clone(), size: 8, before: false }).unwrap();
        let all = backups(&root);
        let v = &all[&s.key()];
        assert_eq!(all.len(), 1);
        assert_eq!(v.iter().map(|b| (b.stamp.as_str(), b.before, b.size, b.saved)).collect::<Vec<_>>(), [("2026-12-29_101010_before", true, 8, 77), ("2026-12-28_101010", false, 8, 77)]);
        assert_eq!(dir_size(&v[0].dir.join("PPSA01325"), 0), 8);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(backups(&root).is_empty());
    }
}
