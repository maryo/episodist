//! What was renamed, to undo it: the last renamings kept on disk
//! (Windows: %LOCALAPPDATA%\episodist\history.json, Linux: ~/.local/state/episodist/history.json).
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How many renamings are kept.
const KEEP: usize = 20;

/// One click on "Rename": every file, from → to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Batch {
    /// Seconds since 1970
    pub time: u64,
    pub renames: Vec<(PathBuf, PathBuf)>,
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

/// Keeps a renaming (nothing when no file was renamed).
pub fn record(path: &Path, renames: Vec<(PathBuf, PathBuf)>) -> Result<()> {
    if renames.is_empty() {
        return Ok(());
    }
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut batches = load(path);
    batches.push(Batch { time, renames });
    let extra = batches.len().saturating_sub(KEEP);
    batches.drain(..extra);
    save(path, &batches)
}

/// The last renaming, if any.
pub fn last(path: &Path) -> Option<Batch> {
    load(path).pop()
}

/// Gives the files of the last renaming their names back and forgets it. A file renamed or
/// removed since, or whose old name is taken by now, is left as it is (and reported).
pub fn undo_last(path: &Path, owner: isize) -> Result<(usize, Vec<String>)> {
    let mut batches = load(path);
    let Some(batch) = batches.pop() else { return Ok((0, Vec::new())) };
    let mut errors = Vec::new();
    // backwards: a file renamed twice in one go (a → b, b → c) comes back in the right order
    let mut ops = Vec::new();
    for (from, to) in batch.renames.iter().rev() {
        if !to.exists() {
            errors.push(format!("{}: not there any more", to.display()));
        } else if from.exists() {
            errors.push(format!("{}: the old name is taken", from.display()));
        } else {
            ops.push(crate::fsops::Op::Move { from: to.clone(), to: from.clone(), replace: false });
        }
    }
    // back into their folders (made again if they were removed), as the system moves files
    let mut done = 0;
    for (op, result) in ops.iter().zip(crate::fsops::perform(&ops, owner)) {
        let crate::fsops::Op::Move { from: to, to: from, .. } = op else { continue };
        match result {
            Ok(()) => {
                done += 1;
                // a folder of the library left empty by this (season, then show) goes away
                if to.parent() != from.parent()
                    && let Some(season) = to.parent()
                    && crate::fsops::remove_if_empty(season)
                    && let Some(show) = season.parent()
                {
                    crate::fsops::remove_if_empty(show);
                }
            }
            Err(e) => errors.push(format!("{}: {e}", to.display())),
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
        record(&history, vec![(a.clone(), b.clone()), (dir.join("x.mkv"), c.clone())]).unwrap();
        assert_eq!(last(&history).unwrap().renames.len(), 2);
        let (done, errors) = undo_last(&history, 0).unwrap();
        assert_eq!(done, 1);
        assert_eq!(errors.len(), 1);
        assert!(a.exists() && !b.exists());
        assert!(last(&history).is_none());
        // nothing more to undo
        assert_eq!(undo_last(&history, 0).unwrap().0, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_the_last_ones() {
        let dir = std::env::temp_dir().join(format!("episodist-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let history = dir.join("history.json");
        for i in 0..KEEP + 5 {
            record(&history, vec![(PathBuf::from(format!("{i}")), PathBuf::from("x"))]).unwrap();
        }
        let batches = load(&history);
        assert_eq!(batches.len(), KEEP);
        assert_eq!(batches[0].renames[0].0, PathBuf::from("5"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
