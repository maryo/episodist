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

/// One thing to do with a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Rename or move; `replace`: a file already at `to` goes to the Recycle Bin first
    Move { from: PathBuf, to: PathBuf, replace: bool },
    /// To the Recycle Bin (a copy of a file that is in the library already)
    Trash(PathBuf),
}

/// `a` and `b` have the same content. Same size, then: small files whole, big ones (videos)
/// by samples spread over the file, which is as good for media and does not read gigabytes.
/// Answers are kept for the run (the plan is made again with each change of the format).
pub fn same_content(a: &Path, b: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Key = (PathBuf, PathBuf, u64, Option<std::time::SystemTime>, Option<std::time::SystemTime>);
    static KNOWN: OnceLock<Mutex<HashMap<Key, bool>>> = OnceLock::new();
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
    if ma.len() != mb.len() || !ma.is_file() || !mb.is_file() {
        return false;
    }
    // small files (subtitles) are quick to compare again; big ones are kept
    if ma.len() <= WHOLE {
        return compare(a, b, ma.len()).unwrap_or(false);
    }
    let key = (a.to_path_buf(), b.to_path_buf(), ma.len(), ma.modified().ok(), mb.modified().ok());
    let known = KNOWN.get_or_init(Default::default);
    if let Some(&same) = known.lock().unwrap().get(&key) {
        return same;
    }
    let same = compare(a, b, ma.len()).unwrap_or(false);
    known.lock().unwrap().insert(key, same);
    same
}

/// Files up to this size are compared whole.
const WHOLE: u64 = 64 << 20;

fn compare(a: &Path, b: &Path, len: u64) -> std::io::Result<bool> {
    use std::io::{Seek, SeekFrom};
    const CHUNK: u64 = 1 << 20;
    const SAMPLES: u64 = 16;
    let (mut fa, mut fb) = (File::open(a)?, File::open(b)?);
    let parts: Vec<(u64, u64)> = if len <= WHOLE {
        (0..len.div_ceil(CHUNK)).map(|i| (i * CHUNK, CHUNK.min(len - i * CHUNK))).collect()
    } else {
        (0..SAMPLES).map(|i| ((len - CHUNK) / (SAMPLES - 1) * i, CHUNK)).collect()
    };
    let (mut ba, mut bb) = (vec![0u8; CHUNK as usize], vec![0u8; CHUNK as usize]);
    for (at, n) in parts {
        let n = n as usize;
        fa.seek(SeekFrom::Start(at))?;
        fb.seek(SeekFrom::Start(at))?;
        fa.read_exact(&mut ba[..n])?;
        fb.read_exact(&mut bb[..n])?;
        if ba[..n] != bb[..n] {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Does `ops`, in order. Windows: with the system's own file operations, as Explorer does: its
/// dialog with the progress, speed and time left (shown when it takes a while), the Recycle Bin,
/// and its question when a file is in the way after all. `owner`: the window the dialog belongs to.
/// Gives back, for each op, whether it was done (or why not).
pub fn perform(ops: &[Op], owner: isize) -> Vec<Result<(), String>> {
    // folders first (the system moves only into a folder that is there)
    for op in ops {
        if let Op::Move { to, .. } = op
            && let Some(dir) = to.parent()
        {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    #[cfg(windows)]
    let failed = shell::perform(ops, owner).err();
    #[cfg(not(windows))]
    let failed: Option<String> = {
        let _ = owner;
        portable(ops)
    };
    ops.iter()
        .map(|op| {
            let done = match op {
                Op::Move { from, to, .. } => to.exists() && (!from.exists() || same_name(from, to)),
                Op::Trash(p) => !p.exists(),
            };
            if done {
                Ok(())
            } else {
                Err(failed.clone().unwrap_or_else(|| "not done".into()))
            }
        })
        .collect()
}

fn same_name(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Without the system's help: rename, copy across drives, the freedesktop Trash.
#[cfg(not(windows))]
fn portable(ops: &[Op]) -> Option<String> {
    let mut first = None;
    for op in ops {
        let r = match op {
            Op::Trash(p) => trash(p),
            Op::Move { from, to, replace } => {
                let cleared = if *replace && to.exists() && !same_name(from, to) { trash(to) } else { Ok(()) };
                cleared.and_then(|()| move_file(from, to, &mut |_| {}))
            }
        };
        if let Err(e) = r {
            first.get_or_insert(e.to_string());
        }
    }
    first
}

/// To the Trash in the home folder (freedesktop.org): the file and a note where it came from.
#[cfg(not(windows))]
pub fn trash(p: &Path) -> std::io::Result<()> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .ok_or_else(|| std::io::Error::other("no home folder"))?
        .join("Trash");
    let (files, info) = (base.join("files"), base.join("info"));
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut n = 1;
    let mut target = name.clone();
    while files.join(&target).exists() || info.join(format!("{target}.trashinfo")).exists() {
        n += 1;
        target = format!("{name}.{n}");
    }
    let abs = std::path::absolute(p)?;
    let when = crate::plan::days_ago(0);
    std::fs::write(
        info.join(format!("{target}.trashinfo")),
        format!("[Trash Info]\nPath={}\nDeletionDate={when}T00:00:00\n", abs.display()),
    )?;
    // the Trash is on the home drive: a file elsewhere is copied there
    move_file(p, &files.join(&target), &mut |_| {})
}

#[cfg(windows)]
mod shell {
    use super::Op;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
    use windows::Win32::UI::Shell::{
        FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FileOperation,
        IFileOperation, IShellItem, SHCreateItemFromParsingName,
    };
    use windows::core::{HSTRING, PCWSTR};

    fn item(p: &std::path::Path) -> windows::core::Result<IShellItem> {
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(p.as_os_str()), None) }
    }

    fn flags(f: &[FILEOPERATION_FLAGS]) -> FILEOPERATION_FLAGS {
        FILEOPERATION_FLAGS(f.iter().fold(0, |a, b| a | b.0))
    }

    /// Two runs: first what goes to the Recycle Bin (no questions: that was chosen in the
    /// window), then the moves (the system asks if a file is in the way after all).
    pub fn perform(ops: &[Op], owner: isize) -> Result<(), String> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let run = |trash: bool| -> windows::core::Result<()> {
            let op: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL)? };
            let mut queued = 0;
            unsafe {
                if trash {
                    // no question for the Recycle Bin (chosen in the window), but a warning when a
                    // file cannot go there (a network drive) and would be deleted for good
                    op.SetOperationFlags(flags(&[FOF_ALLOWUNDO, FOFX_RECYCLEONDELETE, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING]))?;
                } else {
                    op.SetOperationFlags(flags(&[FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR]))?;
                }
                if owner != 0 {
                    op.SetOwnerWindow(HWND(owner as *mut _))?;
                }
                for o in ops {
                    match (o, trash) {
                        (Op::Trash(p), true) => {
                            op.DeleteItem(&item(p)?, None)?;
                            queued += 1;
                        }
                        (Op::Move { from, to, replace: true }, true) if to.exists() && !super::same_name(from, to) => {
                            op.DeleteItem(&item(to)?, None)?;
                            queued += 1;
                        }
                        (Op::Move { from, to, .. }, false) => {
                            let (Some(dir), Some(name)) = (to.parent(), to.file_name()) else { continue };
                            let name = HSTRING::from(name);
                            op.MoveItem(&item(from)?, &item(dir)?, PCWSTR(name.as_ptr()), None)?;
                            queued += 1;
                        }
                        _ => {}
                    }
                }
                if queued > 0 {
                    op.PerformOperations()?;
                }
            }
            Ok(())
        };
        run(true).and_then(|()| run(false)).map_err(|e| e.message().to_string())
    }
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
