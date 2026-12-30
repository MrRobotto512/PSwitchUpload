//! Captures: the screenshots and video clips the PS5 keeps, listed by its helper, with their
//! thumbnails and the pictures themselves read through it.
//!
//! On the PS5 (as ps5upload measured, `client/src/lib/captureThumb.ts`):
//!   /user/av_contents/photo/<app>/<game>/<n>/X.jxr   thumbnail .../thumbnails/photo/.../X.jxr.jxr
//!   /user/av_contents/photo/<app>/<game>/<n>/X.jpg   thumbnail .../thumbnails/photo/.../X.jpg.jpeg
//!   /user/av_contents/video/<app>/<game>/<n>/X.webm  thumbnail .../thumbnails/video/.../X.webm.jpeg
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::json;

use crate::client::{Client, Inner};
use crate::gen;
use crate::pic::Bitmap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub path: String,
    pub size: u64,
    pub mtime: u64,
    pub video: bool,
}

/// The size thumbnails are made for the grid.
pub const THUMB: (u32, u32) = (236, 133);
/// The most a thumbnail's file and a screenshot's file may be.
const THUMB_MAX: u64 = 8 << 20;
const PICTURE_MAX: u64 = 96 << 20;

impl Capture {
    pub fn file(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// The game's ID: the folder two above the file.
    pub fn title_id(&self) -> &str {
        self.path.rsplit('/').nth(2).unwrap_or("")
    }

    /// `2026-11-11 16:51`: the PS5 names a capture after the moment it was taken.
    pub fn when(&self) -> String {
        let n = self.file().as_bytes();
        if n.len() >= 15 && n[8] == b'_' && n[..8].iter().chain(&n[9..15]).all(u8::is_ascii_digit) {
            let s = |a: usize, b: usize| std::str::from_utf8(&n[a..b]).unwrap_or("");
            return format!("{}-{}-{} {}:{}", s(0, 4), s(4, 6), s(6, 8), s(9, 11), s(11, 13));
        }
        let t = crate::saves::stamp(crate::sys::local(self.mtime));
        format!("{} {}:{}", &t[..10], &t[11..13], &t[13..15])
    }

    /// Where the PS5 keeps its thumbnail; `None` for a capture outside the PS5's own folders.
    pub fn thumb(&self) -> Option<String> {
        let kind = if self.video { "video" } else { "photo" };
        let marker = format!("/av_contents/{kind}/");
        if !self.path.contains(&marker) {
            return None;
        }
        let jpeg = self.video || [".jpg", ".jpeg", ".png"].iter().any(|e| self.path.to_ascii_lowercase().ends_with(e));
        Some(format!("{}{}", self.path.replacen(&marker, &format!("/av_contents/thumbnails/{kind}/"), 1), if jpeg { ".jpeg" } else { ".jxr" }))
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    /// The captures, newest first, the names of the games that are installed, and how many
    /// clips in HDR were left out.
    Listed(Result<(Vec<Capture>, HashMap<String, String>, usize), String>),
    /// `None`: it has none that can be shown. `late`: not fetched, the screen had moved on.
    Thumb { path: String, pic: Option<Arc<Bitmap>>, late: bool },
    Picture { path: String, pic: Result<Arc<Bitmap>, String> },
}

fn read(entries: &[serde_json::Value], video: bool) -> Vec<Capture> {
    let folder = if video { "/av_contents/video/" } else { "/av_contents/" };
    entries
        .iter()
        .filter_map(|e| {
            let path = e["path"].as_str()?.to_string();
            (path.contains(folder) && !path.contains("/../")).then(|| Capture { path, size: e["size"].as_u64().unwrap_or(0), mtime: e["mtime"].as_u64().unwrap_or(0), video })
        })
        .collect()
}

impl Inner {
    /// The names of the installed games by their IDs; empty when the PS5 does not say.
    pub(crate) async fn game_names(&self) -> HashMap<String, String> {
        let apps = self.paged(gen::METHOD_APP_LIST, &json!({})).await.unwrap_or_default();
        apps.iter().filter_map(|a| Some((a["title_id"].as_str()?, a["title_name"].as_str()?))).filter(|(id, n)| !n.is_empty() && n != id).map(|(id, n)| (id.to_string(), n.to_string())).collect()
    }

    /// The captures, and how many clips in HDR were left out of them.
    pub async fn captures(&self) -> Result<(Vec<Capture>, usize), String> {
        let mut v = read(&self.paged(gen::METHOD_SHOTS_LIST, &json!({})).await.map_err(|f| f.text())?, false);
        v.append(&mut read(&self.paged(gen::METHOD_VIDEOS_LIST, &json!({})).await.map_err(|f| f.text())?, true));
        // Newest first: by the moment in the name where there is one, else by the file's time.
        v.sort_by_cached_key(|c| (std::cmp::Reverse(c.when()), std::cmp::Reverse(c.mtime), c.path.clone()));
        let hidden = self.hide_hdr(&mut v).await;
        Ok((v, hidden))
    }

    /// Takes the clips in HDR out of the list: the Switch cannot play them. Whether a WebM clip
    /// is one stands in the first bytes of its file (the PS5 records HDR only as WebM). What was
    /// found is kept on the SD card, so each clip is looked into once. A clip that could not be
    /// looked into stays in the list; it says why it does not play when it is opened.
    async fn hide_hdr(&self, v: &mut Vec<Capture>) -> usize {
        let file = self.cfg.dir.join(SEEN);
        let mut seen: HashMap<String, bool> = std::fs::read(&file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        let (known, began) = (seen.len(), std::time::Instant::now());
        for c in v.iter().filter(|c| c.video && c.path.to_ascii_lowercase().ends_with(".webm")) {
            // On a slow link the rest waits for the next time the list is asked for.
            if seen.contains_key(&c.path) || began.elapsed() > LOOK_FOR {
                continue;
            }
            match self.read(&c.path, 0, START).await {
                Ok((start, _)) => {
                    if let Some(hdr) = crate::clip::deep_start(&start) {
                        seen.insert(c.path.clone(), hdr);
                    }
                }
                // The link is gone: nothing more is learnt now.
                Err(f) if f.status == 0 => break,
                Err(_) => {}
            }
        }
        if seen.len() > SEEN_MAX {
            // Clips that are no longer on the PS5 are forgotten.
            let now: std::collections::HashSet<&str> = v.iter().map(|c| c.path.as_str()).collect();
            seen.retain(|p, _| now.contains(p.as_str()));
        }
        if seen.len() != known {
            if let Ok(d) = serde_json::to_vec(&seen) {
                let _ = std::fs::write(&file, d);
            }
        }
        let all = v.len();
        v.retain(|c| !(c.video && seen.get(&c.path).copied().unwrap_or(false)));
        all - v.len()
    }

    /// A capture's thumbnail at the grid's size. A screenshot that is a JPEG stands in for a
    /// thumbnail the PS5 does not have.
    async fn thumb(&self, c: &Capture) -> Option<Bitmap> {
        let mut data = None;
        if let Some(t) = c.thumb() {
            data = self.read_all(&t, THUMB_MAX).await.ok().filter(|d| !d.is_empty());
        }
        let jpeg = [".jpg", ".jpeg"].iter().any(|e| c.path.to_ascii_lowercase().ends_with(e));
        if data.is_none() && !c.video && c.size <= THUMB_MAX && jpeg {
            data = self.read_all(&c.path, THUMB_MAX).await.ok();
        }
        let data = data?;
        tokio::task::spawn_blocking(move || crate::pic::decode(&data, THUMB.0, THUMB.1)).await.ok()?.ok()
    }
}

/// Where it is kept which clips are in HDR, in the app's folder on the SD card.
const SEEN: &str = "captures-hdr.json";
const SEEN_MAX: usize = 4000;
/// How much of a clip's start is read to tell, and for how long clips are looked into at most
/// each time the list is asked for.
const START: u32 = 4096;
const LOOK_FOR: std::time::Duration = std::time::Duration::from_secs(8);

/// The captures the grid shows now: a thumbnail asked for earlier is fetched only while its
/// capture is still among them.
static ON_SCREEN: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
/// Counts the pictures asked for: one for an earlier screen is not shown.
static VIEW: AtomicU64 = AtomicU64::new(0);
/// Thumbnails are fetched three at a time: more would hold up everything else the app asks.
static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

fn said(i: &Inner, e: Event) {
    i.send(crate::client::Event::Shots(e));
}

impl Client {
    pub fn captures(&self) {
        self.go(|i| async move {
            let list = i.captures().await;
            let names = if list.is_ok() { i.game_names().await } else { HashMap::new() };
            said(&i, Event::Listed(list.map(|(l, hidden)| (l, names, hidden))));
        });
    }

    /// Fetches the thumbnails of `wanted`. `on_screen`: every capture the grid shows now; one
    /// asked for before that is no longer among them, and not begun, is dropped.
    pub fn thumbs(&self, on_screen: Vec<String>, wanted: Vec<Capture>) {
        *ON_SCREEN.lock().unwrap() = Some(on_screen.into_iter().collect());
        for c in wanted {
            self.go(move |i| async move {
                let Ok(_one) = GATE.acquire().await else { return };
                if !ON_SCREEN.lock().unwrap().as_ref().is_some_and(|s| s.contains(&c.path)) {
                    return said(&i, Event::Thumb { path: c.path, pic: None, late: true });
                }
                let pic = i.thumb(&c).await.map(Arc::new);
                said(&i, Event::Thumb { path: c.path, pic, late: false });
            });
        }
    }

    /// A screenshot, made to fit the screen.
    pub fn picture(&self, c: Capture) {
        let turn = VIEW.fetch_add(1, Ordering::SeqCst) + 1;
        self.go(move |i| async move {
            let pic = async {
                let data = i.read_all(&c.path, PICTURE_MAX).await.map_err(|f| f.text())?;
                if VIEW.load(Ordering::SeqCst) != turn {
                    return Err(String::new());
                }
                let made = tokio::task::spawn_blocking(move || crate::pic::decode(&data, crate::gfx::W as u32, crate::gfx::H as u32)).await;
                made.map_err(|_| "The picture could not be shown.".to_string())?.map(Arc::new)
            };
            let pic = pic.await;
            if VIEW.load(Ordering::SeqCst) == turn {
                said(&i, Event::Picture { path: c.path, pic });
            }
        });
    }

    /// Nothing asked for a viewer before now is wanted any more.
    pub fn picture_forget(&self) {
        VIEW.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(path: &str, video: bool) -> Capture {
        Capture { path: path.into(), size: 1, mtime: 1_798_562_095, video }
    }

    #[test]
    fn a_capture_knows_its_game_its_moment_and_its_thumbnail() {
        let c = cap("/user/av_contents/photo/NPXS1/PPSA01234/16a/20261203_184500_00000101.jxr", false);
        assert_eq!((c.file(), c.title_id(), c.when().as_str()), ("20261203_184500_00000101.jxr", "PPSA01234", "2026-12-03 18:45"));
        assert_eq!(c.thumb().as_deref(), Some("/user/av_contents/thumbnails/photo/NPXS1/PPSA01234/16a/20261203_184500_00000101.jxr.jxr"));
        let c = cap("/user/av_contents/photo/NPXS1/PPSA01234/08d/20261204_091500_00000102.jpg", false);
        assert_eq!(c.thumb().as_deref(), Some("/user/av_contents/thumbnails/photo/NPXS1/PPSA01234/08d/20261204_091500_00000102.jpg.jpeg"));
        let c = cap("/x/user/av_contents/video/NPXS1/CUSA00900/0b1/20261205_203000_00000103.webm", true);
        assert_eq!(c.thumb().as_deref(), Some("/x/user/av_contents/thumbnails/video/NPXS1/CUSA00900/0b1/20261205_203000_00000103.webm.jpeg"));
        // A name that is no moment: the file's own time. And a file somewhere else has no thumbnail.
        let c = cap("/data/clip.mp4", true);
        assert_eq!(c.when().len(), 16);
        assert_eq!(c.thumb(), None);
    }

    #[test]
    fn only_files_of_the_capture_folders_are_listed() {
        let v: Vec<serde_json::Value> = serde_json::from_str(r#"[{"path":"/user/av_contents/photo/a/b/c/1.jxr","size":5,"mtime":9},{"path":"/etc/passwd","size":1,"mtime":1},{"path":"/user/av_contents/photo/../../x.jpg"},{"size":3}]"#).unwrap();
        assert_eq!(read(&v, false), [Capture { path: "/user/av_contents/photo/a/b/c/1.jxr".into(), size: 5, mtime: 9, video: false }]);
        assert!(read(&v, true).is_empty());
    }
}
