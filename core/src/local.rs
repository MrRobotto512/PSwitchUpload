//! The Switch's own files.
use crate::client::Entry;
use std::io;
use std::path::Path;

pub fn list(p: &str) -> io::Result<Vec<Entry>> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(p)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        // An entry that cannot be read is listed all the same.
        let m = std::fs::metadata(e.path()).ok();
        let dir = match &m {
            Some(m) => m.is_dir(),
            None => e.file_type().is_ok_and(|t| t.is_dir()),
        };
        let mtime = m
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let size = if dir { 0 } else { m.map_or(0, |m| m.len()) };
        v.push(Entry { name, dir, size, mtime });
    }
    crate::client::sort(&mut v);
    Ok(v)
}

pub fn remove(p: &str) -> io::Result<()> {
    if std::fs::metadata(p)?.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

pub fn rename(from: &str, to: &str) -> io::Result<()> {
    // The SD card ignores case: "Game" to "game" is the same file, not a clash.
    if !from.eq_ignore_ascii_case(to) && Path::new(to).exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "that name is already used here"));
    }
    std::fs::rename(from, to)
}

/// Folders the console or the homebrew setup needs: deleting one deserves a louder question.
pub fn is_system(p: &str) -> bool {
    let first = p.trim_start_matches('/').split('/').next().unwrap_or("").to_ascii_lowercase();
    let depth = p.trim_matches('/').split('/').count();
    depth == 1
        && ["nintendo", "atmosphere", "emummc", "bootloader", "switch", "sept", "config", "backup", "switchroot"]
            .contains(&first.as_str())
}
