//! The stand-in console's answers for saves, captures and cheats: the same JSON the real helper
//! writes (ps5upload `payload/src/runtime.c` and `cheats.c`), read off folders under the test
//! root laid out as on a PS5 (`user/home/<user>/savedata_prospero/<game>`, `user/av_contents/…`,
//! `data/ps5upload/cheats/json/…`).
//!
//! What a test sets from outside, each a file in the state folder:
//!   `game`: the title id of the game that is "running"; absent: none.
//!   `page`: how many entries a paged list gives at a time (default 1000).
//!   `gone`: the title ids of games that were deleted from the console, with spaces between:
//!           its own list of games (`app.db_query`) no longer has them.
use std::collections::{BTreeSet, HashMap};
use std::os::raw::c_int;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

static ROOT: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
static ENGINE: AtomicBool = AtomicBool::new(false);
/// Which cheats of each game are switched on, by their place across its files.
static ON: Mutex<Option<HashMap<String, BTreeSet<i64>>>> = Mutex::new(None);

pub fn set(root: &Path, state: &Path) {
    let _ = ROOT.set((root.into(), state.into()));
}

fn root() -> &'static Path {
    &ROOT.get().expect("set").0
}

fn state(name: &str) -> Option<String> {
    std::fs::read_to_string(ROOT.get()?.1.join(name)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn dirs(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn mtime(p: &Path) -> i64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

fn files_under(p: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    for e in dirs(p) {
        if e.is_dir() && depth > 1 {
            files_under(&e, depth - 1, out);
        } else if e.is_file() {
            out.push(e);
        }
    }
}

/// What a test asks to be done to the console's files before the next list of saves: lines of
/// `write <path under the root> <text>` in the state file `do`, taken once.
fn hooks() {
    let Some((_, st)) = ROOT.get() else { return };
    let Ok(text) = std::fs::read_to_string(st.join("do")) else { return };
    let _ = std::fs::remove_file(st.join("do"));
    for line in text.lines() {
        let mut p = line.splitn(3, ' ');
        if let (Some("write"), Some(path), Some(what)) = (p.next(), p.next(), p.next()) {
            if !path.contains("..") {
                let _ = std::fs::write(root().join(path), what);
            }
        }
    }
}

fn saves() -> Value {
    hooks();
    let mut all = Vec::new();
    for home in dirs(&root().join("user/home")) {
        let Ok(uid) = u32::from_str_radix(&name(&home), 16) else { continue };
        for (sub, kind) in [("savedata_prospero", "ps5"), ("savedata", "ps4")] {
            for save in dirs(&home.join(sub)).into_iter().filter(|p| p.is_dir()) {
                // Two levels, as the helper counts: the files and those of sce_sys.
                let mut files = Vec::new();
                files_under(&save, 2, &mut files);
                let size: u64 = files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).sum();
                let newest = files.iter().map(|f| mtime(f)).max().unwrap_or(0).max(mtime(&save));
                // The helper writes the user's number signed.
                all.push(json!({"title_id": name(&save), "user_id": uid as i32, "path": save.to_string_lossy(), "size": size, "mtime": newest, "kind": kind}));
            }
        }
    }
    json!({ "saves": all })
}

fn captures(kind: &str, ends: &[&str]) -> Value {
    let stem = |p: &Path| {
        let mut n = name(p);
        while let Some((head, ext)) = n.rsplit_once('.') {
            if !["jxr", "jpg", "jpeg"].contains(&ext) {
                break;
            }
            n = head.to_string();
        }
        n
    };
    let (mut all, mut seen) = (Vec::new(), BTreeSet::new());
    let trees: &[&str] = if kind == "photo" { &["user/av_contents/photo", "user/av_contents/thumbnails/photo"] } else { &["user/av_contents/video"] };
    for (i, tree) in trees.iter().enumerate() {
        let mut files = Vec::new();
        files_under(&root().join(tree), 5, &mut files);
        for f in files {
            let n = name(&f);
            if !n.rsplit_once('.').is_some_and(|(_, e)| ends.contains(&e)) || (i == 1 && seen.contains(&stem(&f))) {
                continue;
            }
            seen.insert(stem(&f));
            all.push(json!({"path": f.to_string_lossy(), "size": std::fs::metadata(&f).map_or(0, |m| m.len()), "mtime": mtime(&f)}));
        }
    }
    json!({ "items": all })
}

/// As the real helper answers: every folder of /user/app, and a name only for a game it was
/// shown the folder of. One the console installed itself has its ID for a name.
fn apps() -> Value {
    let named = [("PPSA01234", "PPSA01234", ""), ("PPSA05678", "PPSA05678", ""), ("PPSA09999", "Tin Sparrow", "/data/homebrew/PPSA09999"), ("CUSA00900", "CUSA00900", ""), ("NPXS40028", "NPXS40028", "")];
    json!({ "apps": named.iter().map(|(id, n, src)| json!({"title_id": id, "title_name": n, "src": src, "image_backed": false})).collect::<Vec<_>>() })
}

/// The console's own list of what is on its home screen (`app.db_query`): the window asked
/// for, with `next` and `more` in the answer itself, as the helper writes them.
fn appdb(ask: &Value) -> Value {
    let gone = state("gone").unwrap_or_default();
    let all: Vec<Value> = [("CUSA00900", "Harbor Lights"), ("NPXS40028", ""), ("PPSA01234", "Star Courier"), ("PPSA05678", "Moon Garden")]
        .iter()
        .filter(|(id, _)| !gone.split(' ').any(|g| g == *id))
        .map(|(id, n)| json!({"title_id": id, "app_id": 0, "name": n}))
        .collect();
    let size = state("page").and_then(|s| s.parse().ok()).unwrap_or(1000usize);
    let offset = ask["offset"].as_u64().unwrap_or(0) as usize;
    let window: Vec<Value> = all.iter().skip(offset).take(size).cloned().collect();
    let next = offset + window.len();
    json!({"apps": window, "source": "sqlite", "offset": offset, "next": next, "more": next < all.len(), "truncated": false, "total": all.len()})
}

/// A paged answer: the window of its one array that was asked for, and whether more follows.
fn page(mut whole: Value, ask: &Value) -> (Value, c_int) {
    let size = state("page").and_then(|s| s.parse().ok()).unwrap_or(1000usize);
    let offset = ask["offset"].as_u64().unwrap_or(0) as usize;
    let limit = ask["limit"].as_u64().map_or(size, |l| (l as usize).min(size));
    let key = whole.as_object().and_then(|o| o.iter().find(|(_, v)| v.is_array()).map(|(k, _)| k.clone())).unwrap_or_default();
    let all = whole[&key].take();
    let all = all.as_array().cloned().unwrap_or_default();
    let window: Vec<Value> = all.iter().skip(offset).take(limit).cloned().collect();
    let more = offset + window.len() < all.len();
    whole[&key] = Value::Array(window);
    (whole, more.into())
}

// ---- cheats

const KINDS: [&str; 3] = ["json", "shn", "mc4"];

fn cheat_dir() -> PathBuf {
    root().join("data/ps5upload/cheats")
}

/// The cheat files of each game, in the order the helper reads them.
fn cheat_files() -> Vec<(String, PathBuf, &'static str)> {
    let mut v = Vec::new();
    for kind in KINDS {
        for f in dirs(&cheat_dir().join(kind)) {
            let n = name(&f);
            if n.len() >= 9 && n.is_char_boundary(9) && n.ends_with(&format!(".{kind}")) {
                v.push((n[..9].to_ascii_uppercase(), f, kind));
            }
        }
    }
    v
}

/// (game's name, its cheats' names and types) of a JSON cheat file; the other formats are listed
/// without being read.
fn read_cheats(f: &Path) -> (String, Vec<(String, String)>) {
    let v: Value = std::fs::read(f).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let mods = v["mods"].as_array().into_iter().flatten().map(|m| (m["name"].as_str().unwrap_or("").to_string(), m["type"].as_str().unwrap_or("checkbox").to_string())).collect();
    (v["name"].as_str().unwrap_or("").to_string(), mods)
}

fn running() -> Option<String> {
    state("game")
}

fn on_of(title: &str) -> BTreeSet<i64> {
    ON.lock().unwrap().get_or_insert_with(Default::default).get(title).cloned().unwrap_or_default()
}

fn cheats_list() -> Value {
    let game = running();
    let mut titles: Vec<Value> = Vec::new();
    let mut by: HashMap<String, usize> = HashMap::new();
    for (title, f, kind) in cheat_files() {
        let (game_name, _) = read_cheats(&f);
        let version = name(&f).split('_').nth(1).filter(|v| v.contains('.')).map(|v| v.trim_end_matches(&format!(".{kind}")).to_string()).unwrap_or_default();
        let at = *by.entry(title.clone()).or_insert_with(|| {
            titles.push(json!({"title_id": title, "name": game_name, "version": version, "formats": [], "enabled": on_of(&title).len(), "running": game.as_deref() == Some(title.as_str())}));
            titles.len() - 1
        });
        let formats = titles[at]["formats"].as_array_mut().unwrap();
        if !formats.iter().any(|x| x == kind) {
            formats.push(kind.into());
        }
    }
    json!({"titles": titles, "game_running": game.is_some(), "game_title_id": game.unwrap_or_default(), "truncated": false})
}

fn cheats_get(title: &str) -> Value {
    let files: Vec<_> = cheat_files().into_iter().filter(|(t, ..)| t.eq_ignore_ascii_case(title)).collect();
    if files.is_empty() {
        return json!({"mods": [], "error": "no cheat files found"});
    }
    let (on, live) = (on_of(&title.to_ascii_uppercase()), running().is_some_and(|g| g.eq_ignore_ascii_case(title)));
    let mut mods = Vec::new();
    for (_, f, _) in files {
        for (name, kind) in read_cheats(&f).1 {
            let i = mods.len() as i64;
            let mut m = json!({"index": i, "name": name, "desc": "", "type": kind, "on": on.contains(&i)});
            if on.contains(&i) && live {
                m["applied"] = "applied".into();
            }
            if name.contains("old version") {
                m["version_locked"] = true.into();
                m["made_for"] = "01.00".into();
                m["game_version"] = "01.04".into();
            }
            mods.push(m);
        }
    }
    json!({"title_id": title, "mods": mods})
}

fn cheats_toggle(ask: &Value) -> Value {
    let title = ask["title_id"].as_str().unwrap_or("").to_ascii_uppercase();
    let Some(index) = ask["index"].as_i64() else { return json!({"ok": false, "err": "bad_index"}) };
    let mods = cheats_get(&title);
    let Some(m) = mods["mods"].as_array().and_then(|v| v.get(index as usize)) else { return json!({"ok": false, "err": "mod index out of range"}) };
    // A cheat the "game" does not take, to see a refusal.
    if m["name"].as_str().is_some_and(|n| n.contains("broken")) {
        return json!({"ok": false, "err": "location 1: bad offset \"zz\""});
    }
    let on = ask["on"].as_bool().unwrap_or(true);
    let mut all = ON.lock().unwrap();
    let set = all.get_or_insert_with(Default::default).entry(title.clone()).or_default();
    if on {
        set.insert(index);
    } else {
        set.remove(&index);
    }
    json!({"ok": true, "title_id": title, "index": index, "on": on})
}

fn cheats_delete(title: &str) -> Value {
    let mut n = 0;
    for (t, f, _) in cheat_files() {
        if t.eq_ignore_ascii_case(title) && std::fs::remove_file(f).is_ok() {
            n += 1;
        }
    }
    ON.lock().unwrap().get_or_insert_with(Default::default).remove(&title.to_ascii_uppercase());
    json!({ "ok": n > 0 })
}

/// One call. Returns the answer's length, or -1; `more` is set for a paged list.
///
/// # Safety
/// `body` holds `n` bytes, `out` has room for `cap`, `more` is a valid pointer.
#[no_mangle]
pub unsafe extern "C" fn fake_more(method: u32, body: *const u8, n: usize, out: *mut u8, cap: usize, more: *mut c_int) -> c_int {
    let ask: Value = serde_json::from_slice(unsafe { std::slice::from_raw_parts(body, n) }).unwrap_or(Value::Null);
    let text = |k: &str| ask[k].as_str().unwrap_or("").to_string();
    let paged = |v: Value| {
        let (v, m) = page(v, &ask);
        unsafe { *more = m };
        v
    };
    let answer = match method {
        51 => paged(apps()),
        56 => appdb(&ask),
        64 => paged(saves()),
        65 => paged(captures("photo", &["jxr", "jpg", "jpeg"])),
        66 => paged(captures("video", &["webm", "mp4", "mov"])),
        94 => json!({"foreground": 0x1000_0001u32, "err_fg": 0, "err_list": 0, "users": [{"id": 0x1000_0001u32, "name": "Player One", "foreground": true, "err_name": 0}]}),
        104 => cheats_list(),
        105 if text("title_id").is_empty() => json!({"mods": [], "error": "title_id_required"}),
        105 => cheats_get(&text("title_id")),
        106 => cheats_toggle(&ask),
        107 => cheats_delete(&text("title_id")),
        108 => json!({"ok": true}),
        109 => json!({"enabled": ENGINE.load(Ordering::Relaxed), "patches_last": 0, "patches_total": 0, "game_running": running().is_some(), "game_title_id": running().unwrap_or_default(), "game_pid": if running().is_some() { 77 } else { 0 }, "held": false}),
        110 => {
            let on = ask["enabled"].as_bool().unwrap_or(false);
            ENGINE.store(on, Ordering::Relaxed);
            json!({"ok": true, "enabled": on})
        }
        _ => return -1,
    };
    let s = answer.to_string();
    if s.len() > cap {
        return -1;
    }
    unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), out, s.len()) };
    s.len() as c_int
}
