//! The names of the PS5's games by their IDs.
//!
//! The helper's list of games (`app.list`) names only those it was shown a folder for: a game
//! the console installed itself comes back with its ID as its name. So the names are gathered
//! from where the PS5 keeps them:
//!   - its own list of what is on the home screen (`app.db_query`), one question for all;
//!   - for a game with captures that this does not name (one that was deleted since), a
//!     screenshot of it: the PS5 writes the game's name into each one it takes;
//!   - and the game's own description, `/user/appmeta/<id>/param.json`.
//!
//! What was found for the games with captures is kept on the SD card, so a game is looked up
//! once, and keeps its name after it is deleted from the console.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::client::Inner;
use crate::gen;
use crate::shots::Capture;

/// Where the names found are kept, in the app's folder on the SD card.
const KEPT: &str = "game-names.json";
/// How much of a screenshot's start is read: the name stands in its first kilobyte.
const START: u32 = 4096;
/// The most a game's description may be.
const PARAM_MAX: u64 = 1 << 20;
/// For how long names are looked up at most each time the captures are listed.
const LOOK_FOR: Duration = Duration::from_secs(6);

/// A name worth showing for the game `id`: not empty, and not the ID again.
fn good(id: &str, name: &str) -> Option<String> {
    let n = name.trim();
    (!n.is_empty() && n != id && !n.chars().any(char::is_control)).then(|| n.chars().take(120).collect())
}

/// Four capital letters and five digits, as `PPSA01234`: nothing else is made part of a path.
fn plain(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 9 && b[..4].iter().all(u8::is_ascii_uppercase) && b[4..].iter().all(u8::is_ascii_digit)
}

/// The game's name as the PS5 wrote it into a screenshot it took, from the start of the file
/// (a JPEG or a JPEG XR): the text after the label `XXXALBM`.
pub fn in_screenshot(start: &[u8]) -> Option<String> {
    const LABEL: &[u8] = b"XXXALBM\0";
    let at = start.windows(LABEL.len()).position(|w| w == LABEL)? + LABEL.len();
    let rest = &start[at..];
    // It ends with a zero; one cut off by the end of what was read is not taken.
    let end = rest.iter().position(|&b| b == 0)?;
    good("", std::str::from_utf8(&rest[..end]).ok()?)
}

/// The game's name in its `param.json`: in the console's default language where it says one,
/// else in English, else the first there is.
pub fn in_param(json: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(json).ok()?;
    let name = |v: &Value| v["titleName"].as_str().and_then(|n| good("", n));
    let by = &v["localizedParameters"];
    let first = || by.as_object().into_iter().flat_map(|o| o.values()).find_map(name);
    by["defaultLanguage"].as_str().and_then(|l| name(&by[l])).or_else(|| name(&by["en-US"])).or_else(first).or_else(|| name(&v))
}

fn kept(file: &std::path::Path) -> HashMap<String, String> {
    std::fs::read(file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}

impl Inner {
    /// The names of the games on the PS5 by their IDs, as far as it says them.
    async fn listed_names(&self) -> HashMap<String, String> {
        let mut names = HashMap::new();
        // The home screen's own list. It comes in pages, each saying where the next begins.
        let mut at = 0u64;
        for _ in 0..256 {
            let Ok(text) = self.ask(gen::METHOD_APP_DB_QUERY, &json!({ "offset": at })).await else { break };
            let Ok(page) = serde_json::from_str::<Value>(&text) else { break };
            let apps = page["apps"].as_array().map_or(&[][..], Vec::as_slice);
            for a in apps {
                if let Some((id, n)) = a["title_id"].as_str().and_then(|id| Some((id, good(id, a["name"].as_str()?)?))) {
                    names.insert(id.to_string(), n);
                }
            }
            let next = page["next"].as_u64().unwrap_or(at + apps.len() as u64);
            if page["more"].as_bool() != Some(true) || next <= at {
                break;
            }
            at = next;
        }
        // A game the helper was shown the folder of: the name its own files give.
        for a in self.paged(gen::METHOD_APP_LIST, &json!({})).await.unwrap_or_default() {
            if let Some((id, n)) = a["title_id"].as_str().and_then(|id| Some((id, good(id, a["title_name"].as_str()?)?))) {
                names.insert(id.to_string(), n);
            }
        }
        names
    }

    /// The names of the games on the PS5, and of those whose name was found for a capture
    /// earlier; empty when nothing says any.
    pub(crate) async fn game_names(&self) -> HashMap<String, String> {
        let mut names = kept(&self.cfg.dir.join(KEPT));
        names.extend(self.listed_names().await);
        names
    }

    /// The names of the games the captures `v` are of.
    pub(crate) async fn capture_names(&self, v: &[Capture]) -> HashMap<String, String> {
        let file = self.cfg.dir.join(KEPT);
        let before = kept(&file);
        let listed = self.listed_names().await;
        let mut names = before.clone();
        let began = Instant::now();
        let mut ids: Vec<&str> = Vec::new();
        for c in v {
            if !ids.contains(&c.title_id()) {
                ids.push(c.title_id());
            }
        }
        'ids: for id in ids {
            if let Some(n) = listed.get(id) {
                names.insert(id.to_string(), n.clone());
                continue;
            }
            // On a slow link the rest waits for the next time the list is asked for.
            if names.contains_key(id) || began.elapsed() > LOOK_FOR {
                continue;
            }
            // The newest screenshots of it; a thumbnail whose screenshot is gone holds no name.
            let shots = v.iter().filter(|c| !c.video && c.title_id() == id && !c.path.contains("/thumbnails/"));
            let mut found = None;
            for c in shots.take(2) {
                match self.read(&c.path, 0, START).await {
                    Ok((start, _)) => found = in_screenshot(&start),
                    // The link is gone: nothing more is learnt now.
                    Err(f) if f.status == 0 => break 'ids,
                    Err(_) => {}
                }
                if found.is_some() {
                    break;
                }
            }
            // The game's description stands beside the captures: `/user/appmeta/<id>`.
            let user = v.iter().find(|c| c.title_id() == id).and_then(|c| c.path.split_once("/av_contents/")).map(|p| p.0);
            if let (None, true, Some(user)) = (&found, plain(id), user) {
                match self.read_all(&format!("{user}/appmeta/{id}/param.json"), PARAM_MAX).await {
                    Ok(d) => found = in_param(&d),
                    Err(f) if f.status == 0 => break 'ids,
                    Err(_) => {}
                }
            }
            if let Some(n) = found {
                names.insert(id.to_string(), n);
            }
        }
        if names != before {
            if let Ok(d) = serde_json::to_vec(&names) {
                let _ = std::fs::write(&file, d);
            }
        }
        // Games without captures have their names too: the Saves tab shows them.
        names.extend(listed);
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The block a PS5 writes into a screenshot, as measured on real ones: text frames, each
    /// `TXXX`, its length, two flag bytes, `3` for UTF-8, a label, a zero, the text, a zero.
    fn block(id: &str, name: &str) -> Vec<u8> {
        let mut b = b"2026:12:03 18:45:00\0SONY PS\0\0\0\0\0SCE\x01\0\0\0\0\0\xc0\0\x06".to_vec();
        for (label, text) in [("XXXPEFV", "1.0"), ("XXXGPNM", id), ("XXXALBM", name), ("XXXSAFC", "1")] {
            b.extend_from_slice(b"TXXX");
            b.extend_from_slice(&((label.len() + text.len() + 3) as u32).to_be_bytes());
            b.extend_from_slice(&[0, 0, 3]);
            b.extend_from_slice(label.as_bytes());
            b.push(0);
            b.extend_from_slice(text.as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn a_screenshot_says_which_game_it_is_of() {
        let mut jpeg = b"\xff\xd8\xff\xe1\x22\xbaExif\0\0MM\0*\0\0\0\x08".to_vec();
        jpeg.extend_from_slice(&[7; 440]);
        jpeg.extend_from_slice(&block("PPSA01234", "Star Courier"));
        jpeg.extend_from_slice(&[9; 3000]);
        assert_eq!(in_screenshot(&jpeg).as_deref(), Some("Star Courier"));
        // A JPEG XR holds the same block, and a name may be in any script.
        let mut jxr = b"II\xbc\x01".to_vec();
        jxr.extend_from_slice(&[0; 500]);
        jxr.extend_from_slice(&block("CUSA00900", "Harbor Lights\u{2122} 港の灯"));
        assert_eq!(in_screenshot(&jxr).as_deref(), Some("Harbor Lights\u{2122} 港の灯"));
        // None: no block, an empty name, one cut off by the end of what was read, one that is no text.
        assert_eq!(in_screenshot(&[7; 4096]), None);
        assert_eq!(in_screenshot(&block("PPSA01234", "")), None);
        let whole = block("PPSA01234", "Star Courier");
        let cut = whole.windows(4).position(|w| w == b"Cour").unwrap();
        assert_eq!(in_screenshot(&whole[..cut]), None);
        assert_eq!(in_screenshot(b"XXXALBM\0\xff\xfe\0"), None);
        assert_eq!(in_screenshot(b""), None);
    }

    /// With `PS5NX_REAL_STARTS` set to a folder: every `*.shot` there is the start of a
    /// screenshot from a real PS5, and each names its game.
    #[test]
    fn the_start_of_a_real_screenshot_names_its_game() {
        let Ok(dir) = std::env::var("PS5NX_REAL_STARTS") else { return };
        let mut seen = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "shot")) {
            let start = std::fs::read(e.path()).unwrap();
            assert!(in_screenshot(&start[..start.len().min(START as usize)]).is_some(), "{:?}", e.path());
            seen += 1;
        }
        assert!(seen > 0);
    }

    #[test]
    fn a_games_description_says_its_name() {
        let p = r#"{"titleId":"PPSA05678","localizedParameters":{"defaultLanguage":"ja-JP","en-US":{"titleName":"Moon Garden"},"ja-JP":{"titleName":"月の庭"}}}"#;
        assert_eq!(in_param(p.as_bytes()).as_deref(), Some("月の庭"));
        let p = br#"{"localizedParameters":{"defaultLanguage":"de-DE","en-US":{"titleName":" Moon Garden "},"fr-FR":{"titleName":"Jardin"}}}"#;
        assert_eq!(in_param(p).as_deref(), Some("Moon Garden"));
        assert_eq!(in_param(br#"{"localizedParameters":{"fr-FR":{"titleName":"Jardin"}}}"#).as_deref(), Some("Jardin"));
        assert_eq!(in_param(br#"{"titleName":"Old Style"}"#).as_deref(), Some("Old Style"));
        assert_eq!(in_param(br#"{"localizedParameters":{"en-US":{"titleName":""}},"titleId":"PPSA05678"}"#), None);
        assert_eq!(in_param(b"not json"), None);
    }

    #[test]
    fn a_name_is_shown_only_when_it_says_more_than_the_id() {
        assert_eq!(good("PPSA01234", " Star Courier ").as_deref(), Some("Star Courier"));
        assert_eq!(good("PPSA01234", "PPSA01234"), None);
        assert_eq!(good("PPSA01234", "  "), None);
        assert_eq!(good("PPSA01234", "Star\nCourier"), None);
        assert_eq!(good("", &"x".repeat(500)).map(|n| n.len()), Some(120));
        assert!(plain("CUSA00900") && !plain("../..") && !plain("ppsa01234") && !plain("PPSA0123") && !plain("PPSA0123/"));
    }
}
