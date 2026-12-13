//! What was renamed, to undo it: the last renamings kept on disk
//! (Windows: %LOCALAPPDATA%\episodist\history.json, Linux: ~/.local/state/episodist/history.json).
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use crate::fsops::{self, Op};
use crate::plan::OnConflict;
use std::path::{Path, PathBuf};

/// How many renamings are kept.
const KEEP: usize = 20;

/// One click on "Rename": every file, from → to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Batch {
    /// Seconds since 1970
    pub time: u64,
    pub renames: Vec<(PathBuf, PathBuf)>,
    /// Put in the Recycle Bin (replaced, or a copy of a file there): (where it was, where it is in the bin)
    #[serde(default)]
    pub trashed: Vec<(PathBuf, PathBuf)>,
    /// Subtitles whose timing was fixed: (the file, where the old one is in the Recycle Bin)
    #[serde(default)]
    pub retimed: Vec<(PathBuf, PathBuf)>,
    /// Files made (downloaded subtitles): undo puts them in the Recycle Bin
    #[serde(default)]
    pub created: Vec<PathBuf>,
}

pub fn default_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state")))
    };
    base.map(|b| b.join("episodist").join("history.json"))
}

/// The renamings kept, oldest first; none when there is no file (or it cannot be read).
pub fn load(path: &Path) -> Vec<Batch> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(path: &Path, batches: &[Batch]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    std::fs::write(path, serde_json::to_string_pretty(batches)?).with_context(|| format!("cannot write {}", path.display()))
}

/// Keeps a renaming (nothing when nothing was done).
pub fn record(
    path: &Path,
    renames: Vec<(PathBuf, PathBuf)>,
    trashed: Vec<(PathBuf, PathBuf)>,
    retimed: Vec<(PathBuf, PathBuf)>,
    created: Vec<PathBuf>,
) -> Result<()> {
    if renames.is_empty() && trashed.is_empty() && retimed.is_empty() && created.is_empty() {
        return Ok(());
    }
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut batches = load(path);
    batches.push(Batch { time, renames, trashed, retimed, created });
    let extra = batches.len().saturating_sub(KEEP);
    batches.drain(..extra);
    save(path, &batches)
}

/// The last renaming, if any.
pub fn last(path: &Path) -> Option<Batch> {
    load(path).pop()
}

impl Batch {
    /// How many files it changed (renamed, subtitles fixed or made)
    pub fn len(&self) -> usize {
        self.renames.len() + self.retimed.len() + self.created.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Gives the files of the last renaming their names back, takes what it put in the Recycle Bin
/// back out, and forgets it. A file renamed or removed since is left as it is (and reported).
/// A different file now at an old name: `on_conflict` (keep both: the file coming back gets a
/// number; replace: that file goes to the Recycle Bin); the same file there: the one coming back
/// is a copy and goes to the Recycle Bin. What comes out of the bin never replaces anything.
pub fn undo_last(path: &Path, owner: isize, on_conflict: OnConflict) -> Result<(usize, Vec<String>)> {
    let mut batches = load(path);
    let Some(batch) = batches.pop() else { return Ok((0, Vec::new())) };
    let mut errors = Vec::new();
    let mut done = 0;
    // downloaded subtitles go (to the Recycle Bin), first
    let made: Vec<Op> = batch.created.iter().filter(|p| p.exists()).map(|p| Op::Trash(p.clone())).collect();
    for r in fsops::perform(&made, owner).results {
        match r {
            Ok(()) => done += 1,
            Err(e) => errors.push(e),
        }
    }
    // subtitles with fixed timing get their old timing back first (then the names)
    let back: Vec<(PathBuf, PathBuf)> = batch.retimed.iter().filter(|(p, bin)| p.exists() && bin.exists()).cloned().collect();
    for (p, bin) in &batch.retimed {
        if !(p.exists() && bin.exists()) {
            errors.push(format!("{}: the old timing is not in the Recycle Bin any more", p.display()));
        }
    }
    let fixed: Vec<Op> = back.iter().map(|(p, _)| Op::Trash(p.clone())).collect();
    let cleared = fsops::perform(&fixed, owner).results;
    let back: Vec<(PathBuf, PathBuf)> = back.into_iter().zip(cleared).filter_map(|(b, r)| r.ok().map(|()| b)).collect();
    for ((p, _), r) in back.iter().zip(fsops::restore(&back, owner)) {
        match r {
            Ok(_) => done += 1,
            Err(e) => errors.push(format!("{}: {e}", p.display())),
        }
    }
    // backwards: a file renamed twice in one go (a → b, b → c) comes back in the right order
    let mut ops = Vec::new();
    for (from, to) in batch.renames.iter().rev() {
        let taken = from.exists() && from.to_string_lossy().to_lowercase() != to.to_string_lossy().to_lowercase();
        if !to.exists() {
            errors.push(format!("{}: not there any more", to.display()));
        } else if !taken {
            ops.push(Op::Move { from: to.clone(), to: from.clone(), replace: false });
        } else if fsops::same_content(to, from) {
            ops.push(Op::Trash(to.clone()));
        } else if on_conflict == OnConflict::Replace {
            ops.push(Op::Move { from: to.clone(), to: from.clone(), replace: true });
        } else {
            ops.push(Op::Move { from: to.clone(), to: fsops::free_name(from), replace: false });
        }
    }
    // back into their folders (made again if they were removed), as the system moves files
    let performed = fsops::perform(&ops, owner);
    let back_moves: Vec<(PathBuf, PathBuf)> = ops
        .iter()
        .zip(&performed.results)
        .filter_map(|(op, r)| match (op, r) {
            (Op::Move { from, to, .. }, Ok(())) => Some((from.clone(), to.clone())),
            _ => None,
        })
        .collect();
    crate::origins::remember(&back_moves);
    for (op, result) in ops.iter().zip(performed.results) {
        let (Op::Move { from: at, .. } | Op::Trash(at)) = op;
        match result {
            Ok(()) => {
                done += 1;
                // a folder of the library left empty by this (season, then show) goes away
                if let Some(season) = at.parent()
                    && fsops::remove_if_empty(season)
                    && let Some(show) = season.parent()
                {
                    fsops::remove_if_empty(show);
                }
            }
            Err(e) => errors.push(format!("{}: {e}", at.display())),
        }
    }
    // then what went to the Recycle Bin comes back (its place is free now)
    let gone: Vec<(PathBuf, PathBuf)> = batch.trashed.iter().filter(|(_, bin)| bin.exists()).cloned().collect();
    for (orig, bin) in &batch.trashed {
        if !bin.exists() {
            errors.push(format!("{}: not in the Recycle Bin any more", orig.display()));
        }
    }
    for ((orig, _), r) in gone.iter().zip(fsops::restore(&gone, owner)) {
        match r {
            Ok(_) => done += 1,
            Err(e) => errors.push(format!("{}: {e}", orig.display())),
        }
    }
    save(path, &batches)?;
    Ok((done, errors))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_and_undo() {
        let dir = std::env::temp_dir().join(format!("episodist-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let history = dir.join("history.json");
        let (a, b, c) = (dir.join("a.mkv"), dir.join("b.mkv"), dir.join("c.mkv"));
        std::fs::write(&b, "").unwrap();
        std::fs::write(&c, "").unwrap();
        // as if a.mkv had become b.mkv, and x.mkv had become c.mkv but was removed since
        std::fs::remove_file(&c).unwrap();
        record(&history, vec![(a.clone(), b.clone()), (dir.join("x.mkv"), c.clone())], vec![], vec![], vec![]).unwrap();
        assert_eq!(last(&history).unwrap().renames.len(), 2);
        let (done, errors) = undo_last(&history, 0, OnConflict::KeepBoth).unwrap();
        assert_eq!(done, 1);
        assert_eq!(errors.len(), 1);
        assert!(a.exists() && !b.exists());
        assert!(last(&history).is_none());
        // nothing more to undo
        assert_eq!(undo_last(&history, 0, OnConflict::KeepBoth).unwrap().0, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_the_last_ones() {
        let dir = std::env::temp_dir().join(format!("episodist-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let history = dir.join("history.json");
        for i in 0..KEEP + 5 {
            record(&history, vec![(PathBuf::from(format!("{i}")), PathBuf::from("x"))], vec![], vec![], vec![]).unwrap();
        }
        let batches = load(&history);
        assert_eq!(batches.len(), KEEP);
        assert_eq!(batches[0].renames[0].0, PathBuf::from("5"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(not(windows))]
    fn undo_brings_back_replaced_files_and_keeps_both_when_taken() {
        let dir = std::env::temp_dir().join(format!("episodist-undo-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        // the Trash of this test only
        unsafe { std::env::set_var("XDG_DATA_HOME", dir.join("share")) };
        let (new, at, history) = (dir.join("new.mkv"), dir.join("lib").join("06.mkv"), dir.join("history.json"));
        std::fs::write(&new, "new").unwrap();
        std::fs::write(&at, "old").unwrap();
        let ops = vec![Op::Move { from: new.clone(), to: at.clone(), replace: true }];
        let done = fsops::perform(&ops, 0);
        assert!(done.results[0].is_ok());
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "new");
        record(&history, vec![(new.clone(), at.clone())], done.trashed, vec![], vec![]).unwrap();
        // meanwhile another file took the old name
        std::fs::write(&new, "other").unwrap();
        let (n, errors) = undo_last(&history, 0, OnConflict::KeepBoth).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(n, 2);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "other");
        assert_eq!(std::fs::read_to_string(dir.join("new (2).mkv")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "old");
        // nothing left in the Trash
        assert_eq!(std::fs::read_dir(dir.join("share").join("Trash").join("info")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
