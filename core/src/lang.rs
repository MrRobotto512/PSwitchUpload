//! The app's text in another language.
//!
//! The app is written in English, and stays so inside: what it remembers, compares and logs is
//! English. Text is put into the chosen language where it is drawn (`gfx`) and where it is
//! handed to the Switch's keyboard. So English works exactly as without this file, and a text
//! the table does not know is shown in English, not lost.
//!
//! The table (`lang_es.txt`) is pairs of English and the other language. `{}` in the English
//! stands for anything (a name, a number, another sentence); `{0}`, `{1}` in the other language
//! say where each goes, and `{0!}` that it is to be put into the language too. A text that is
//! not in the table whole is tried in its parts: between ` · `, line by line, and sentence by
//! sentence.
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    English,
    Spanish,
}

impl Lang {
    /// Its own name for itself.
    pub fn name(self) -> &'static str {
        match self {
            Lang::English => "English",
            Lang::Spanish => "Español",
        }
    }
}

static NOW: AtomicU8 = AtomicU8::new(0);
/// Where the choice is kept, in the app's folder on the SD card.
const KEPT: &str = "language";
/// Marks a text as not the app's own (a file's name, a game's, what the person typed) or as
/// already in the language: it is drawn as it is. The mark itself is never drawn.
pub const RAW: char = '\u{2060}';

pub fn get() -> Lang {
    if NOW.load(Ordering::Relaxed) == 1 { Lang::Spanish } else { Lang::English }
}

pub fn set(l: Lang) {
    NOW.store(u8::from(l == Lang::Spanish), Ordering::Relaxed);
    *SEEN.lock().unwrap() = None;
}

/// The language chosen earlier; English when none was.
pub fn load(dir: &Path) -> Lang {
    match std::fs::read_to_string(dir.join(KEPT)).unwrap_or_default().trim() {
        "es" => Lang::Spanish,
        _ => Lang::English,
    }
}

pub fn save(dir: &Path, l: Lang) {
    let _ = std::fs::write(dir.join(KEPT), if l == Lang::Spanish { "es" } else { "en" });
}

/// `s` where the same English word needs another one in the language by what it is said of
/// (`ctx("PS5", "On")` is the table's `PS5|On`); without such an entry, `s` as everywhere.
pub fn ctx<'a>(of: &str, s: &'a str) -> Cow<'a, str> {
    if get() == Lang::English {
        return Cow::Borrowed(s);
    }
    match spanish().whole.get(format!("{of}|{s}").as_str()) {
        Some(t) => Cow::Owned(format!("{RAW}{t}")),
        None => Cow::Borrowed(s),
    }
}

/// `s` as a text that is not the app's own: it is drawn as it is.
pub fn raw(s: &str) -> Cow<'_, str> {
    if get() == Lang::English || s.starts_with(RAW) { Cow::Borrowed(s) } else { Cow::Owned(format!("{RAW}{s}")) }
}

/// What was asked for before, and what came of it (`None`: it stays as it is).
static SEEN: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
/// With [`note_misses`]: every text and part of one that the table did not know.
static MISSES: Mutex<Option<BTreeSet<String>>> = Mutex::new(None);

/// From now on what the table does not know is collected, for [`misses`].
pub fn note_misses() {
    *MISSES.lock().unwrap() = Some(BTreeSet::new());
}

pub fn misses() -> Vec<String> {
    MISSES.lock().unwrap().iter().flatten().cloned().collect()
}

fn missed(s: &str) {
    if let Some(m) = MISSES.lock().unwrap().as_mut() {
        // What holds no word is nothing to put into a language.
        if s.chars().filter(|c| c.is_alphabetic()).count() >= 2 {
            m.insert(s.to_string());
        }
    }
}

/// `s` in the chosen language.
pub fn tr(s: &str) -> Cow<'_, str> {
    if get() == Lang::English || s.is_empty() || s.starts_with(RAW) {
        return Cow::Borrowed(s);
    }
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_default();
    if let Some(known) = seen.get(s) {
        return known.as_ref().map_or(Cow::Borrowed(s), |t| Cow::Owned(t.clone()));
    }
    // Texts that change all the time (a clock, a speed) would fill it without end.
    if seen.len() > 4000 {
        seen.clear();
    }
    let got = spanish().put(s);
    seen.insert(s.to_string(), got.clone());
    got.map_or(Cow::Borrowed(s), Cow::Owned)
}

/// One pair of the table with `{}` in it: the English cut at each `{}`.
struct Form {
    parts: Vec<&'static str>,
    to: &'static str,
    /// For each `{}`: whether whole sentences may stand there (`{0!}` in the other language).
    open: Vec<bool>,
}

/// Whether a sentence ends inside `s` and another begins.
fn has_sentences(s: &str) -> bool {
    [". ", "? ", "! "].iter().any(|end| s.contains(end))
}

impl Form {
    /// What stands at each `{}` when `s` is this form.
    fn held<'a>(&self, s: &'a str) -> Option<Vec<&'a str>> {
        let (first, last) = (self.parts[0], self.parts[self.parts.len() - 1]);
        if s.len() < first.len() + last.len() || !s.starts_with(first) || !s.ends_with(last) {
            return None;
        }
        let mut rest = &s[first.len()..s.len() - last.len()];
        let mut held = Vec::new();
        for mid in &self.parts[1..self.parts.len() - 1] {
            let at = rest.find(mid)?;
            held.push(&rest[..at]);
            rest = &rest[at + mid.len()..];
        }
        held.push(rest);
        // A name or a number is at a `{}`, not the rest of the text: one sentence's form does
        // not take the sentences after it along.
        held.iter().zip(&self.open).all(|(h, open)| !h.is_empty() && !h.contains(RAW) && (*open || !has_sentences(h))).then_some(held)
    }
}

pub struct Table {
    whole: HashMap<&'static str, &'static str>,
    forms: Vec<Form>,
}

impl Table {
    pub fn new(pairs: &[(&'static str, &'static str)]) -> Self {
        let mut t = Table { whole: HashMap::new(), forms: Vec::new() };
        for (en, to) in pairs {
            if en.contains("{}") {
                let open = (0..en.matches("{}").count()).map(|n| to.contains(&format!("{{{n}!}}"))).collect();
                t.forms.push(Form { parts: en.split("{}").collect(), to, open });
            } else {
                t.whole.insert(en, to);
            }
        }
        // The form that says the most is tried first.
        t.forms.sort_by_key(|f| std::cmp::Reverse(f.parts.iter().map(|p| p.len()).sum::<usize>()));
        t
    }

    /// `s` as one entry of the table.
    fn entry(&self, s: &str, depth: u8) -> Option<String> {
        let (form, held) = self.forms.iter().find_map(|f| Some((f, f.held(s)?)))?;
        let mut out = String::new();
        let mut rest = form.to;
        while let Some(at) = rest.find('{') {
            out.push_str(&rest[..at]);
            let end = at + rest[at..].find('}')?;
            let (n, too) = match rest[at + 1..end].strip_suffix('!') {
                Some(n) => (n, true),
                None => (&rest[at + 1..end], false),
            };
            let h = held.get(n.parse::<usize>().ok()?)?;
            match (too && depth < 4).then(|| self.put_at(h, depth + 1)).flatten() {
                Some(t) => out.push_str(&t),
                None => out.push_str(h),
            }
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        Some(out)
    }

    /// `s` in the language; `None` when nothing of it is in the table.
    pub fn put(&self, s: &str) -> Option<String> {
        let got = self.put_at(s, 0);
        if got.is_none() {
            missed(s);
        }
        got
    }

    fn put_at(&self, s: &str, depth: u8) -> Option<String> {
        let core = s.trim_matches(' ');
        if core.is_empty() {
            return None;
        }
        if core.len() != s.len() {
            let at = s.find(core).unwrap_or(0);
            return self.put_at(core, depth).map(|t| format!("{}{t}{}", &s[..at], &s[at + core.len()..]));
        }
        // Not the app's own words: a name inside a line of several things.
        if s.starts_with(RAW) {
            return None;
        }
        if let Some(to) = self.whole.get(s) {
            return Some(to.to_string());
        }
        // Several things said in one line, or one under the other.
        for sep in ["  ·  ", " · ", "   ", "\n"] {
            if s.contains(sep) && depth < 4 {
                return self.each(s.split(sep).collect(), sep, depth);
            }
        }
        if let Some(t) = self.entry(s, depth) {
            return Some(t);
        }
        if depth >= 4 {
            return None;
        }
        // Sentence by sentence; where several of them are one entry, those together.
        let cut = sentences(s);
        if cut.len() < 2 {
            return None;
        }
        let at = |i: usize| cut[..i].iter().map(|c| c.len()).sum::<usize>();
        let (mut out, mut any, mut i) = (String::new(), false, 0);
        while i < cut.len() {
            let run = (i + 1..=cut.len()).rev().filter(|j| !(i == 0 && *j == cut.len())).find_map(|j| {
                let text = s[at(i)..at(j)].trim_end_matches(' ');
                let put = self.whole.get(text).map(|t| t.to_string()).or_else(|| self.entry(text, depth + 1))?;
                Some((j, put, &s[at(i) + text.len()..at(j)]))
            });
            match run {
                Some((j, put, space)) => {
                    out.push_str(&put);
                    out.push_str(space);
                    (any, i) = (true, j);
                }
                None => {
                    missed(cut[i].trim());
                    out.push_str(cut[i]);
                    i += 1;
                }
            }
        }
        any.then_some(out)
    }

    fn each(&self, parts: Vec<&str>, sep: &str, depth: u8) -> Option<String> {
        let put: Vec<Option<String>> = parts.iter().map(|p| self.put_at(p, depth + 1)).collect();
        if put.iter().all(Option::is_none) {
            return None;
        }
        for (p, t) in parts.iter().zip(&put) {
            if t.is_none() && !p.starts_with(RAW) {
                missed(p.trim());
            }
        }
        Some(parts.iter().zip(put).map(|(p, t)| t.unwrap_or_else(|| p.to_string())).collect::<Vec<_>>().join(sep))
    }
}

/// `s` cut after each sentence: the space after its full stop, question or exclamation mark
/// goes with it.
fn sentences(s: &str) -> Vec<&str> {
    let (b, mut out, mut from) = (s.as_bytes(), Vec::new(), 0);
    for i in 1..b.len().saturating_sub(1) {
        if matches!(b[i - 1], b'.' | b'?' | b'!') && b[i] == b' ' && b[i + 1] != b' ' {
            out.push(&s[from..=i]);
            from = i + 1;
        }
    }
    out.push(&s[from..]);
    out
}

/// The pairs of a table's file: two lines each, with an empty line between pairs; a line that
/// starts with `#` is a note.
fn pairs(text: &'static str) -> Vec<(&'static str, &'static str)> {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.starts_with('#')).collect();
    lines.split(|l| l.is_empty()).filter(|p| p.len() == 2).map(|p| (p[0], p[1])).collect()
}

const ES: &str = include_str!("lang_es.txt");

fn spanish() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| Table::new(&pairs(ES)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Table {
        Table::new(&[
            ("Close", "Cerrar"),
            ("Delete {}?", "¿Eliminar {0}?"),
            ("{} free of {}", "{0} libres de {1}"),
            ("{} of {} files, {} of {}", "{0} de {1} archivos, {2} de {3}"),
            ("Could not connect: {}", "No se pudo conectar: {0!}"),
            ("The PS5 is busy.", "La PS5 está ocupada."),
            ("Try again in a moment.", "Inténtalo de nuevo en un momento."),
            ("PS4 game", "Juego de PS4"),
            ("{} is on the {}.", "{0} está en la {1}."),
            ("{} is on the PS5.", "{0} está en la PS5."),
        ])
    }

    #[test]
    fn a_text_is_put_into_the_language_whole_or_by_its_form() {
        let t = table();
        assert_eq!(t.put("Close").as_deref(), Some("Cerrar"));
        assert_eq!(t.put("Delete notes.txt?").as_deref(), Some("¿Eliminar notes.txt?"));
        assert_eq!(t.put("12 GB free of 1 TB").as_deref(), Some("12 GB libres de 1 TB"));
        assert_eq!(t.put("3 of 40 files, 1.2 GB of 4.0 GB").as_deref(), Some("3 de 40 archivos, 1.2 GB de 4.0 GB"));
        // What stands at a `{}` is put into the language only where the table asks for it.
        assert_eq!(t.put("Could not connect: The PS5 is busy.").as_deref(), Some("No se pudo conectar: La PS5 está ocupada."));
        assert_eq!(t.put("Delete Close?").as_deref(), Some("¿Eliminar Close?"));
        // The form that says more wins.
        assert_eq!(t.put("a.bin is on the PS5.").as_deref(), Some("a.bin está en la PS5."));
        // Nothing of it is known: it stays, and so does a form with nothing at its `{}`.
        assert_eq!(t.put("Open"), None);
        assert_eq!(t.put("Delete ?"), None);
        assert_eq!(t.put(""), None);
        // A form holds a name, not the sentences that follow: those are put one by one.
        assert_eq!(t.put("a.bin is on the PS5. The PS5 is busy.").as_deref(), Some("a.bin está en la PS5. La PS5 está ocupada."));
        assert_eq!(t.put("Could not connect: The PS5 is busy. Try again in a moment.").as_deref(), Some("No se pudo conectar: La PS5 está ocupada. Inténtalo de nuevo en un momento."));
    }

    #[test]
    fn a_text_that_is_not_in_the_table_whole_is_put_by_its_parts() {
        let t = table();
        assert_eq!(t.put("The PS5 is busy. Try again in a moment.").as_deref(), Some("La PS5 está ocupada. Inténtalo de nuevo en un momento."));
        assert_eq!(t.put("The PS5 is busy. Error 7.").as_deref(), Some("La PS5 está ocupada. Error 7."));
        // Two sentences that are one entry stay together inside a longer text.
        let t2 = Table::new(&[("One. Two.", "Uno. Dos."), ("Three {}.", "Tres {0}.")]);
        assert_eq!(t2.put("Three x. One. Two. Four.").as_deref(), Some("Tres x. Uno. Dos. Four."));
        assert_eq!(t2.put("Zero. One. Two.").as_deref(), Some("Zero. Uno. Dos."));
        assert_eq!(t2.put("Zero. Four."), None);
        assert_eq!(t.put("PS4 game · Player One").as_deref(), Some("Juego de PS4 · Player One"));
        // What is marked as not the app's own stays, also when it reads like an entry.
        assert_eq!(t.put(&format!("PS4 game  ·  {RAW}Close")).as_deref(), Some(format!("Juego de PS4  ·  {RAW}Close").as_str()));
        assert_eq!(t.put(&format!("{RAW}Close")), None);
        assert_eq!(t.put("Close\nThe PS5 is busy.").as_deref(), Some("Cerrar\nLa PS5 está ocupada."));
        assert_eq!(t.put("   PS4 game").as_deref(), Some("   Juego de PS4"));
        assert_eq!(sentences("One. Two? Three! Four"), ["One. ", "Two? ", "Three! ", "Four"]);
        assert_eq!(sentences("At 192.168.1.20. Done."), ["At 192.168.1.20. ", "Done."]);
    }

    /// The table itself: every pair can be read, says each `{}` once, and no text comes out of
    /// it that it would change a second time.
    #[test]
    fn the_spanish_table_is_sound() {
        let t = spanish();
        let all = pairs(ES);
        // Every entry is two lines, no more and no fewer.
        let lines: Vec<&str> = ES.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.starts_with('#')).collect();
        for p in lines.split(|l| l.is_empty()).filter(|p| !p.is_empty()) {
            assert_eq!(p.len(), 2, "{p:?}");
        }
        assert!(all.len() > 400);
        let mut seen = std::collections::HashSet::new();
        for (en, es) in &all {
            assert!(seen.insert(en), "twice in the table: {en}");
            assert!(!en.is_empty() && !es.is_empty(), "{en}");
            assert!(!en.contains("{}{}"), "two `{{}}` with nothing between them: {en}");
            let holes = en.matches("{}").count();
            for n in 0..holes {
                assert!(es.contains(&format!("{{{n}}}")) || es.contains(&format!("{{{n}!}}")), "`{{{n}}}` is missing in: {es}");
            }
            assert!(!es.contains(&format!("{{{holes}}}")) && !es.contains(&format!("{{{holes}!}}")) && !es.contains("{}"), "{es}");
            // A text is looked up without the spaces around it.
            assert!(en.trim() == *en && es.trim() == *es, "spaces around: {en}");
        }
        for (en, es) in all.iter().filter(|p| !p.0.contains("{}")) {
            assert_eq!(t.put(en).as_deref(), Some(*es), "{en}");
        }
    }

    #[test]
    fn the_choice_is_kept() {
        let dir = std::env::temp_dir().join(format!("ps5nx-lang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir), Lang::English);
        save(&dir, Lang::Spanish);
        assert_eq!(load(&dir), Lang::Spanish);
        save(&dir, Lang::English);
        assert_eq!(load(&dir), Lang::English);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
