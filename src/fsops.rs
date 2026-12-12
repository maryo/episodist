//! Moving files: a rename on one drive, a copy (with progress) and delete across drives.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Bytes of the files to move (for a progress bar).
pub fn size(p: &Path) -> u64 {
    std::fs::metadata(p).map_or(0, |m| m.len())
}

fn other_drive(e: &std::io::Error) -> bool {
    // ERROR_NOT_SAME_DEVICE on Windows, EXDEV elsewhere
    e.kind() == std::io::ErrorKind::CrossesDevices || e.raw_os_error() == Some(if cfg!(windows) { 17 } else { 18 })
}

/// Moves `from` to `to`, creating the folders of `to`. `progress` gets the bytes moved so far of
/// this file. A file `to` that is there already is never overwritten.
pub fn move_file(from: &Path, to: &Path, progress: &mut dyn FnMut(u64)) -> std::io::Result<()> {
    let same = from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
    if to.exists() && !same {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("{} already exists", to.display())));
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => {
            progress(size(to));
            Ok(())
        }
        Err(e) if other_drive(&e) => {
            copy(from, to, progress)?;
            std::fs::remove_file(from)
        }
        Err(e) => Err(e),
    }
}

/// Copies into "<to>.part" first, so that a stopped copy never looks like a whole file.
fn copy(from: &Path, to: &Path, progress: &mut dyn FnMut(u64)) -> std::io::Result<()> {
    let part = PathBuf::from(format!("{}.part", to.display()));
    let result = (|| {
        let mut src = File::open(from)?;
        let mut dst = File::create(&part)?;
        let mut buf = vec![0u8; 4 << 20];
        let mut done = 0u64;
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])?;
            done += n as u64;
            progress(done);
        }
        dst.sync_all()?;
        drop(dst);
        if let Ok(t) = std::fs::metadata(from).and_then(|m| m.modified()) {
            let _ = File::options().write(true).open(&part).and_then(|f| f.set_modified(t));
        }
        std::fs::rename(&part, to)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Removes `dir` when it is empty (nothing else is ever removed).
pub fn remove_if_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none()) && std::fs::remove_dir(dir).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_into_new_folders_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("episodist-fsops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.mkv"), dir.join("Show").join("Season 1").join("b.mkv"));
        std::fs::write(&a, "abc").unwrap();
        let mut moved = 0;
        move_file(&a, &b, &mut |n| moved = n).unwrap();
        assert!(!a.exists() && b.exists());
        assert_eq!(moved, 3);
        std::fs::write(&a, "x").unwrap();
        assert!(move_file(&a, &b, &mut |_| {}).is_err());
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "abc");
        assert!(!remove_if_empty(&dir.join("Show")));
        std::fs::remove_file(&b).unwrap();
        assert!(remove_if_empty(&dir.join("Show").join("Season 1")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
