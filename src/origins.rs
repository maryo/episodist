//! The names files had before Episodist renamed them ("nocturne.2026.s01e06.1080p.web.h264-cakes.mkv"
//! for "06 - Only Connect.mkv"): what they were released as tells which subtitles fit, and
//! {release} can be put in names. Kept with the cache (losing it only loses that hint).
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static KNOWN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn file() -> Option<PathBuf> {
    crate::tvmaze::DiskCache::default_dir().map(|d| d.join("origins.json"))
}

fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

fn with<T>(f: impl FnOnce(&mut HashMap<String, String>) -> T) -> T {
    let mut known = KNOWN.lock().unwrap();
    let map = known.get_or_insert_with(|| {
        file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    });
    f(map)
}

/// The name `path` had first (before any renaming by Episodist), if it was renamed: kept, or
/// else told by the renamings in the history (back through each, to the first).
pub fn original(path: &Path) -> Option<String> {
    with(|m| m.get(&key(path)).cloned()).or_else(|| from_history(path))
}

fn from_history(path: &Path) -> Option<String> {
    let batches = crate::history::load(&crate::history::default_path()?);
    let mut at = key(path);
    let mut first: Option<PathBuf> = None;
    for b in batches.iter().rev() {
        if let Some((from, _)) = b.renames.iter().find(|(_, to)| key(to) == at) {
            at = key(from);
            first = Some(from.clone());
        }
    }
    first.and_then(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// Keeps the first names of files renamed (from, to); a file renamed again keeps its first name.
pub fn remember(moves: &[(PathBuf, PathBuf)]) {
    if moves.is_empty() {
        return;
    }
    let text = with(|m| {
        for (from, to) in moves {
            let first = m.remove(&key(from)).unwrap_or_else(|| from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            // back to its first name (undo): nothing to remember
            if to.file_name().map(|n| n.to_string_lossy().into_owned()).as_deref() != Some(first.as_str()) {
                m.insert(key(to), first);
            }
        }
        serde_json::to_string(m).unwrap_or_default()
    });
    if let Some(f) = file() {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(f, text);
    }
}

/// Forgets what was kept (the cache emptied).
pub fn forget() {
    *KNOWN.lock().unwrap() = None;
}
