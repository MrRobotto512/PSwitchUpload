//! Cheats: the PS5 helper's own cheat engine (ps5upload's `payload/src/cheats.c`), asked from
//! here. The helper keeps the cheat files, knows the running game and writes into it; this side
//! lists, switches, and fetches cheat files from the community's lists on GitHub.
//!
//! The answers' fields are ps5upload's (`engine/crates/ps5upload-core/src/cheats.rs`).
use serde::Deserialize;
use serde_json::json;

use crate::client::{Client, Fail, Inner};
use crate::gen;

/// A game that has cheat files on the PS5.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Title {
    pub title_id: String,
    pub name: String,
    /// The game version its cheat file is made for; empty when its name does not say.
    pub version: String,
    pub formats: Vec<String>,
    /// How many of its cheats are switched on.
    pub enabled: i32,
    pub running: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Titles {
    titles: Vec<Title>,
    truncated: bool,
}

/// One cheat of a game.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Mod {
    pub index: i32,
    pub name: String,
    pub desc: String,
    pub r#type: String,
    pub on: bool,
    /// Made for another version of the game than the installed one.
    pub other_version: bool,
    /// Its file allows only one game version, and that is not the installed one: the PS5
    /// refuses to switch it on.
    pub version_locked: bool,
    pub made_for: Option<String>,
    pub game_version: Option<String>,
    /// In the running game: "applied", "waiting", "failed" or "changed".
    pub applied: Option<String>,
    pub applied_reason: Option<String>,
    /// It reached the game late: a cheat the game reads only when it starts may need a restart.
    pub applied_late: bool,
}

impl Mod {
    /// What happened to it in the running game, for the person; empty: nothing to say.
    pub fn note(&self) -> String {
        if self.version_locked {
            let made = self.made_for.as_deref().filter(|v| !v.is_empty()).map_or(String::new(), |v| format!(" {v}"));
            let has = self.game_version.as_deref().filter(|v| !v.is_empty()).map_or(String::new(), |v| format!(", yours is {v}"));
            return format!("Made for version{made}{has}");
        }
        let why = self.applied_reason.as_deref().filter(|r| !r.is_empty()).map_or(String::new(), |r| format!(": {r}"));
        match self.applied.as_deref() {
            Some("applied") if self.applied_late => "Applied late: restart the game if it does nothing".into(),
            Some("applied") => "Applied".into(),
            Some("waiting") => format!("Waiting for the game{why}"),
            Some("failed") => format!("Could not be applied{why}"),
            Some("changed") => format!("The game changed it{why}"),
            _ if self.other_version => "Made for another version of the game".into(),
            _ => String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Mods {
    mods: Vec<Mod>,
    error: Option<String>,
    truncated: bool,
}

/// What the cheat engine is doing.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Status {
    pub enabled: bool,
    pub game_running: bool,
    pub game_title_id: String,
    /// The helper paused the running game's cheats: it closed twice right after they were applied.
    pub held: bool,
}

/// A cheat file in one of the community's lists.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub file: String,
    pub game: String,
    pub title_id: String,
    pub version: String,
    /// Where it is: the address of the folder that holds `json/`, `shn/` and `mc4/`.
    base: &'static str,
    pub list: &'static str,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// The games with cheat files, and the engine's state.
    Listed(Result<(Vec<Title>, Status), String>),
    Mods { title: String, mods: Result<Vec<Mod>, String> },
    /// A cheat was switched; `done` carries the PS5's reason when it refused.
    Switched { title: String, index: i32, on: bool, done: Result<(), String> },
    Engine(Result<bool, String>),
    Found { query: String, found: Result<Vec<Found>, String> },
    Added { file: String, done: Result<(), String> },
    Removed { title: String, done: Result<(), String> },
}

/// The reason inside a refusal: `{"ok":false,"err":".."}` travels as the failure's cause.
fn reason(f: Fail) -> String {
    let said = serde_json::from_str::<serde_json::Value>(&f.cause).ok().and_then(|v| v.get("err").or(v.get("error")).and_then(|e| e.as_str()).map(str::to_string));
    match said.as_deref() {
        Some("bad_index") | Some("body_required") => "The PS5 did not understand which cheat was meant.".into(),
        Some(s) if !s.is_empty() => format!("The PS5 said: {s}"),
        _ => f.text(),
    }
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|_| "The PS5's answer about cheats was not understood. Send the helper again.".to_string())
}

impl Inner {
    pub async fn cheat_status(&self) -> Result<Status, String> {
        parse(&self.ask(gen::METHOD_CHEATS_STATUS, &serde_json::Value::Null).await.map_err(reason)?)
    }

    pub async fn cheat_titles(&self) -> Result<Vec<Title>, String> {
        let t: Titles = parse(&self.ask(gen::METHOD_CHEATS_LIST, &serde_json::Value::Null).await.map_err(reason)?)?;
        if t.truncated {
            crate::sys::log("cheats: the PS5 has more games with cheat files than one answer holds");
        }
        let mut v = t.titles;
        v.sort_by_cached_key(|t| (!t.running, shown(t).to_lowercase(), t.title_id.clone()));
        Ok(v)
    }

    pub async fn cheat_mods(&self, title: &str) -> Result<Vec<Mod>, String> {
        let m: Mods = parse(&self.ask(gen::METHOD_CHEATS_GET, &json!({ "title_id": title })).await.map_err(reason)?)?;
        match m.error {
            Some(e) if m.mods.is_empty() && !e.is_empty() => Err(if e.contains("no cheat files") { "This game has no cheat files on the PS5 any more.".into() } else { format!("The PS5 said: {e}") }),
            _ => Ok(m.mods),
        }
    }

    pub async fn cheat_switch(&self, title: &str, index: i32, on: bool) -> Result<(), String> {
        let t = self.ask(gen::METHOD_CHEATS_TOGGLE, &json!({ "title_id": title, "index": index, "on": on })).await.map_err(reason)?;
        let v: serde_json::Value = parse(&t)?;
        if v["ok"] == true { Ok(()) } else { Err(v["err"].as_str().map_or("The PS5 refused.".into(), |e| format!("The PS5 said: {e}"))) }
    }

    pub async fn cheat_engine(&self, on: bool) -> Result<bool, String> {
        let t = self.ask(gen::METHOD_CHEATS_ENGINE_SET, &json!({ "enabled": on })).await.map_err(reason)?;
        Ok(parse::<serde_json::Value>(&t)?["enabled"] == true)
    }

    /// Puts a cheat file where the helper looks for it. The helper remembers a game's switches by
    /// their place across all of its files, so they are forgotten first, as ps5upload does: a new
    /// file would move them onto other cheats.
    pub async fn cheat_add(&self, file: &str, data: &[u8]) -> Result<(), String> {
        let kind = ["shn", "mc4"].into_iter().find(|k| file.to_ascii_lowercase().ends_with(&format!(".{k}"))).unwrap_or("json");
        let root = ps5_root();
        let dir = format!("{root}/data/ps5upload/cheats/{kind}");
        let (title, _) = name_parts(file);
        if !title.is_empty() {
            let state = format!("{root}/data/ps5upload/cheats/state/{title}.json");
            if self.stat(&state).await.map_err(|f| f.text())?.is_some() {
                self.delete(&state).await.map_err(|f| f.text())?;
            }
        }
        self.mkdir(&dir).await.map_err(|f| f.text())?;
        self.write(&format!("{dir}/{file}"), data).await.map_err(|f| f.text())?;
        // The engine reads its folders again by itself; asking makes it now.
        let _ = self.ask(gen::METHOD_CHEATS_RELOAD, &serde_json::Value::Null).await;
        Ok(())
    }

    pub async fn cheat_remove(&self, title: &str) -> Result<(), String> {
        // A refusal here carries no reason of its own.
        let t = self.ask(gen::METHOD_CHEATS_DELETE, &json!({ "title_id": title })).await.map_err(|f| if f.status == 0 { f.text() } else { NOT_REMOVED.into() })?;
        if parse::<serde_json::Value>(&t)?["ok"] == true { Ok(()) } else { Err(NOT_REMOVED.into()) }
    }
}

/// Where the PS5's folders begin: at `/` on a PS5. The stand-in console of the tests keeps them
/// in a folder of the computer.
fn ps5_root() -> String {
    #[cfg(not(target_os = "horizon"))]
    if let Ok(r) = std::env::var("PS5NX_PS5_ROOT") {
        return r;
    }
    String::new()
}

const NOT_REMOVED: &str = "The PS5 could not remove this game's cheat files.";

/// The name to show for a game.
pub fn shown(t: &Title) -> &str {
    if t.name.trim().is_empty() { &t.title_id } else { t.name.trim() }
}

// ---- the community's lists

/// Where cheat files are published: ps5upload's own sources that have a list to read.
const LISTS: [(&str, &str); 2] = [
    ("etaHEN/PS5_Cheats", "https://raw.githubusercontent.com/etaHEN/PS5_Cheats/main/"),
    ("GoldHEN/GoldHEN_Cheat_Repository", "https://raw.githubusercontent.com/GoldHEN/GoldHEN_Cheat_Repository/main/"),
];
const KINDS: [&str; 3] = ["json", "shn", "mc4"];
/// The most one list or one cheat file may be.
const LIST_MAX: usize = 8 << 20;
const FILE_MAX: usize = 4 << 20;
/// The most results shown: the person narrows the search instead of scrolling for ever.
pub const FOUND_MAX: usize = 200;

/// `CUSA09193_01.05_2.json` is title `CUSA09193`, version `01.05`.
pub fn name_parts(file: &str) -> (String, String) {
    let stem = file.rsplit_once('.').map_or(file, |(head, _)| head);
    let mut parts = stem.split('_');
    let id = parts.next().unwrap_or("").as_bytes();
    if !(id.len() == 9 && id[..4].iter().all(u8::is_ascii_alphabetic) && id[4..].iter().all(u8::is_ascii_digit)) {
        return (String::new(), String::new());
    }
    let version = parts.next().filter(|v| v.contains('.') && v.chars().all(|c| c.is_ascii_digit() || c == '.')).unwrap_or("");
    (String::from_utf8_lossy(id).to_ascii_uppercase(), version.to_string())
}

/// A file name the app will ask GitHub for and write on the PS5: plain, with a known ending.
fn file_ok(name: &str) -> bool {
    let plain = !name.is_empty() && name.len() <= 96 && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    plain && !name.contains("..") && KINDS.iter().any(|k| name.to_ascii_lowercase().ends_with(&format!(".{k}")))
}

/// The lines of a list, `file=game`, that match `query` (in the file's or the game's name).
fn matching(text: &str, query: &str, base: &'static str, list: &'static str, out: &mut Vec<Found>, seen: &mut std::collections::HashSet<String>) {
    let q = query.trim().to_lowercase();
    for line in text.lines() {
        let line = line.trim();
        let Some((file, game)) = line.split_once('=') else { continue };
        let (file, game) = (file.trim(), game.trim());
        if line.starts_with('#') || !file_ok(file) {
            continue;
        }
        if !(q.is_empty() || file.to_lowercase().contains(&q) || game.to_lowercase().contains(&q)) || !seen.insert(file.to_lowercase()) {
            continue;
        }
        let (title_id, version) = name_parts(file);
        out.push(Found { file: file.into(), game: game.into(), title_id, version, base, list });
    }
}

fn fetch(url: &str, most: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    crate::update::get(url, &mut |b| {
        body.extend_from_slice(b);
        if body.len() > most { Err("GitHub sent more than a cheat file can be.".into()) } else { Ok(true) }
    })?;
    Ok(body)
}

/// The test build can read its lists from a server on this computer instead.
#[cfg(not(target_os = "horizon"))]
static TEST_LISTS: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
#[cfg(not(target_os = "horizon"))]
pub fn test_lists(base: String) {
    let _ = TEST_LISTS.set(Box::leak(base.into_boxed_str()));
}

/// Looks through the community's lists; blocking. An error only when none could be read.
pub fn search(query: &str) -> Result<Vec<Found>, String> {
    #[cfg(not(target_os = "horizon"))]
    if let Some(base) = TEST_LISTS.get() {
        return search_in(query, &[("a list for tests", base)]);
    }
    search_in(query, &LISTS)
}

fn search_in(query: &str, lists: &[(&'static str, &'static str)]) -> Result<Vec<Found>, String> {
    let (mut out, mut seen, mut read, mut failed) = (Vec::new(), Default::default(), 0, None);
    for (name, base) in lists {
        for kind in KINDS {
            match fetch(&format!("{base}{kind}.txt"), LIST_MAX) {
                Ok(b) => {
                    read += 1;
                    matching(&String::from_utf8_lossy(&b), query, base, name, &mut out, &mut seen);
                }
                Err(e) => {
                    crate::sys::log(&format!("cheats: {name}/{kind}.txt: {e}"));
                    failed = Some(e);
                }
            }
        }
    }
    match failed {
        Some(e) if read == 0 => Err(e),
        _ => {
            out.sort_by_cached_key(|f| (f.game.to_lowercase(), f.file.clone()));
            Ok(out)
        }
    }
}

/// The file itself; blocking.
pub fn download(f: &Found) -> Result<Vec<u8>, String> {
    if !file_ok(&f.file) {
        return Err("That file's name is not one a cheat file has.".into());
    }
    let kind = KINDS.into_iter().find(|k| f.file.to_ascii_lowercase().ends_with(&format!(".{k}"))).unwrap_or("json");
    let data = fetch(&format!("{}{kind}/{}", f.base, f.file), FILE_MAX).map_err(|e| if e == crate::update::NOT_THERE { "That cheat file is not in its list any more.".into() } else { e })?;
    // A JSON cheat file that is not JSON would be listed by the PS5 and never work.
    if kind == "json" && serde_json::from_slice::<serde_json::Value>(&data).is_err() {
        return Err("The file from GitHub is damaged. Nothing was put on the PS5.".into());
    }
    Ok(data)
}

fn send(i: &Inner, e: Event) {
    i.send(crate::client::Event::Cheats(e));
}

impl Client {
    pub fn cheats(&self) {
        self.go(|i| async move {
            let both = async { Ok((i.cheat_titles().await?, i.cheat_status().await?)) };
            send(&i, Event::Listed(both.await));
        });
    }

    pub fn cheat_mods(&self, title: String) {
        self.go(|i| async move {
            let mods = i.cheat_mods(&title).await;
            send(&i, Event::Mods { title, mods });
        });
    }

    pub fn cheat_switch(&self, title: String, index: i32, on: bool) {
        self.go(move |i| async move {
            let done = i.cheat_switch(&title, index, on).await;
            send(&i, Event::Switched { title, index, on, done });
        });
    }

    pub fn cheat_engine(&self, on: bool) {
        self.go(move |i| async move { send(&i, Event::Engine(i.cheat_engine(on).await)) });
    }

    pub fn cheat_search(&self, query: String) {
        let i = self.inner.clone();
        self.rt.spawn_blocking(move || {
            let found = search(&query);
            send(&i, Event::Found { query, found });
        });
    }

    pub fn cheat_add(&self, f: Found) {
        let i = self.inner.clone();
        let rt = self.rt.handle().clone();
        self.rt.spawn_blocking(move || {
            let done = download(&f).and_then(|data| rt.block_on(i.cheat_add(&f.file, &data)));
            send(&i, Event::Added { file: f.file, done });
        });
    }

    pub fn cheat_remove(&self, title: String) {
        self.go(|i| async move {
            let done = i.cheat_remove(&title).await;
            send(&i, Event::Removed { title, done });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_gives_the_game_and_its_version() {
        assert_eq!(name_parts("CUSA09193_01.05_2.json"), ("CUSA09193".into(), "01.05".into()));
        assert_eq!(name_parts("ppsa01325_01.000.shn"), ("PPSA01325".into(), "01.000".into()));
        assert_eq!(name_parts("CUSA09193.json"), ("CUSA09193".into(), String::new()));
        assert_eq!(name_parts("readme.txt"), (String::new(), String::new()));
        // Nine bytes that are not nine characters.
        assert_eq!(name_parts("ÄÄÄÄ1.json"), (String::new(), String::new()));
    }

    #[test]
    fn only_plain_cheat_file_names_are_taken_from_a_list() {
        let text = "# a list\nCUSA00001_01.00.json=First Game\n../../etc/passwd.json=Bad\nCUSA00002_01.00.exe=Bad\n\nCUSA00003_02.10.shn=Third: The Game\nno equals sign\n/abs.json=Bad\nCUSA00004 01.00.json=Bad\n";
        let (mut out, mut seen) = (Vec::new(), Default::default());
        matching(text, "", "https://x/", "L", &mut out, &mut seen);
        assert_eq!(out.iter().map(|f| f.file.as_str()).collect::<Vec<_>>(), ["CUSA00001_01.00.json", "CUSA00003_02.10.shn"]);
        assert_eq!((out[1].title_id.as_str(), out[1].version.as_str(), out[1].game.as_str()), ("CUSA00003", "02.10", "Third: The Game"));
        // The same file in a second list is one result.
        matching(text, "", "https://y/", "M", &mut out, &mut seen);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn a_search_matches_the_game_or_the_file() {
        let text = "CUSA00001_01.00.json=First Game\nCUSA00003_02.10.shn=Third: The Game\n";
        for (q, n) in [("third", 1), ("cusa0000", 2), ("  FIRST ", 1), ("nothing", 0)] {
            let (mut out, mut seen) = (Vec::new(), Default::default());
            matching(text, q, "https://x/", "L", &mut out, &mut seen);
            assert_eq!(out.len(), n, "{q}");
        }
    }

    #[test]
    fn what_the_ps5_says_about_a_cheat_is_read() {
        let m: Mods = parse(r#"{"title_id":"CUSA1","mods":[{"index":0,"name":"Infinite health","desc":"","type":"checkbox","on":true,"applied":"waiting","applied_reason":"not loaded yet"},{"index":1,"name":"Gold","desc":"x","type":"checkbox","on":false,"version_locked":true,"made_for":"01.05","game_version":"01.07"}]}"#).unwrap();
        assert_eq!(m.mods.len(), 2);
        assert_eq!(m.mods[0].note(), "Waiting for the game: not loaded yet");
        assert_eq!(m.mods[1].note(), "Made for version 01.05, yours is 01.07");
        let s: Status = parse(r#"{"enabled":true,"patches_last":0,"patches_total":0,"game_running":true,"game_title_id":"CUSA1","game_pid":77,"held":false}"#).unwrap();
        assert!(s.enabled && s.game_running && s.game_title_id == "CUSA1");
        assert!(parse::<Status>("not json").is_err());
    }

    #[test]
    fn lists_are_searched_and_files_fetched_as_from_github() {
        // Two lists are there and one is not: that is no error. The file a list names but does
        // not have, and the one that is no cheat file, are.
        let base: &'static str = Box::leak(crate::standin::cheat_lists().into_boxed_str());
        let lists = [("a list", base)];
        let all = search_in("", &lists).unwrap();
        assert_eq!(all.iter().map(|f| f.file.as_str()).collect::<Vec<_>>(), ["CUSA00901_01.00.json", "CUSA00900_01.10.json", "CUSA00900_01.10.shn", "PPSA05678_01.02.json", "PPSA01234_01.00.json"]);
        let found = search_in("moon", &lists).unwrap();
        assert_eq!(found.len(), 1);
        let data = download(&found[0]).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&data).unwrap()["mods"].as_array().unwrap().len(), 2);
        assert_eq!(download(&all[2]).unwrap_err(), "That cheat file is not in its list any more.");
        assert!(download(&all[0]).unwrap_err().contains("damaged"));
        // Nothing answers at all: an error, not an empty result that reads as "no cheats".
        assert!(search_in("moon", &[("nowhere", "http://127.0.0.1:9/")]).is_err());
    }

    #[test]
    fn a_refusal_says_the_ps5s_reason() {
        assert_eq!(reason(Fail { status: gen::ERR_INTERNAL, cause: r#"{"ok":false,"err":"location 2: bad offset \"zz\""}"#.into() }), "The PS5 said: location 2: bad offset \"zz\"");
        assert!(reason(Fail { status: 0, cause: "timed out".into() }).contains("dropped"));
    }
}
