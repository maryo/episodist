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

/// What `perform` did.
pub struct Performed {
    /// For each op: done, or why not
    pub results: Vec<Result<(), String>>,
    /// Files put in the Recycle Bin: (where it was, where it is in the bin), to get them back
    pub trashed: Vec<(PathBuf, PathBuf)>,
}

/// Does `ops`, in order. Windows: with the system's own file operations, as Explorer does: its
/// dialog with the progress, speed and time left (shown when it takes a while), the Recycle Bin,
/// and its question when a file is in the way after all. `owner`: the window the dialog belongs to.
pub fn perform(ops: &[Op], owner: isize) -> Performed {
    // folders first (the system moves only into a folder that is there)
    for op in ops {
        if let Op::Move { to, .. } = op
            && let Some(dir) = to.parent()
        {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    #[cfg(windows)]
    let (failed, trashed) = shell::perform(ops, owner);
    #[cfg(not(windows))]
    let (failed, trashed) = {
        let _ = owner;
        portable(ops)
    };
    let results = ops
        .iter()
        .map(|op| {
            let done = match op {
                Op::Move { from, to, .. } => to.exists() && (!from.exists() || same_name(from, to)),
                Op::Trash(p) => !p.exists(),
            };
            if done { Ok(()) } else { Err(failed.clone().unwrap_or_else(|| "not done".into())) }
        })
        .collect();
    Performed { results, trashed }
}

/// `p`, or when a file is there "name (2).ext", "name (3).ext" …
pub fn free_name(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = p.parent().unwrap_or(Path::new("."));
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|c| !c.exists())
        .unwrap()
}

/// Takes files back out of the Recycle Bin: (where it was, where it is in the bin). A file now in
/// its place is kept, the one coming back gets a number. Gives back where each one went.
pub fn restore(items: &[(PathBuf, PathBuf)], owner: isize) -> Vec<Result<PathBuf, String>> {
    let targets: Vec<PathBuf> = items.iter().map(|(orig, _)| free_name(orig)).collect();
    let ops: Vec<Op> = items
        .iter()
        .zip(&targets)
        .map(|((_, bin), to)| Op::Move { from: bin.clone(), to: to.clone(), replace: false })
        .collect();
    let done = perform(&ops, owner);
    items
        .iter()
        .zip(targets)
        .zip(done.results)
        .map(|(((_, bin), to), r)| {
            r.map(|()| {
                forget_trashed(bin);
                to
            })
        })
        .collect()
}

/// The bin's note about a file taken out of it (Windows: "$I…" next to "$R…"; freedesktop:
/// "info/<name>.trashinfo"), so the bin does not list it any more.
fn forget_trashed(bin: &Path) {
    let (Some(dir), Some(name)) = (bin.parent(), bin.file_name().map(|n| n.to_string_lossy().into_owned())) else { return };
    if let Some(rest) = name.strip_prefix("$R") {
        let _ = std::fs::remove_file(dir.join(format!("$I{rest}")));
    } else if dir.file_name().is_some_and(|d| d == "files")
        && let Some(base) = dir.parent()
    {
        let _ = std::fs::remove_file(base.join("info").join(format!("{name}.trashinfo")));
    }
}

fn same_name(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Without the system's help: rename, copy across drives, the freedesktop Trash.
#[cfg(not(windows))]
fn portable(ops: &[Op]) -> (Option<String>, Vec<(PathBuf, PathBuf)>) {
    let mut first = None;
    let mut trashed = Vec::new();
    let to_bin = |p: &Path, trashed: &mut Vec<(PathBuf, PathBuf)>| {
        trash(p).map(|bin| trashed.push((p.to_path_buf(), bin)))
    };
    for op in ops {
        let r = match op {
            Op::Trash(p) => to_bin(p, &mut trashed),
            Op::Move { from, to, replace } => {
                let cleared = if *replace && to.exists() && !same_name(from, to) { to_bin(to, &mut trashed) } else { Ok(()) };
                cleared.and_then(|()| move_file(from, to, &mut |_| {}))
            }
        };
        if let Err(e) = r {
            first.get_or_insert(e.to_string());
        }
    }
    (first, trashed)
}

/// To the Trash in the home folder (freedesktop.org): the file and a note where it came from.
/// Gives back where it is in the Trash.
#[cfg(not(windows))]
pub fn trash(p: &Path) -> std::io::Result<PathBuf> {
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
    let bin = files.join(&target);
    move_file(p, &bin, &mut |_| {})?;
    Ok(bin)
}

#[cfg(windows)]
mod shell {
    use super::Op;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
    use windows::Win32::UI::Shell::{
        FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FileOperation,
        IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, HSTRING, PCWSTR};
    use windows_core::{Ref, implement};

    fn item(p: &std::path::Path) -> windows::core::Result<IShellItem> {
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(p.as_os_str()), None) }
    }

    fn flags(f: &[FILEOPERATION_FLAGS]) -> FILEOPERATION_FLAGS {
        FILEOPERATION_FLAGS(f.iter().fold(0, |a, b| a | b.0))
    }

    type Trashed = Arc<Mutex<Vec<(PathBuf, PathBuf)>>>;

    /// Told by the system where a file went in the Recycle Bin.
    #[implement(IFileOperationProgressSink)]
    struct BinWatch {
        original: PathBuf,
        found: Trashed,
    }

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for BinWatch_Impl {
        fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, hr: HRESULT, created: Ref<IShellItem>) -> windows::core::Result<()> {
            if hr.is_ok()
                && let Some(created) = created.as_ref()
                && let Ok(p) = unsafe { created.GetDisplayName(SIGDN_FILESYSPATH) }
            {
                let path = PathBuf::from(unsafe { p.to_string() }.unwrap_or_default());
                unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
                self.found.lock().unwrap().push((self.original.clone(), path));
            }
            Ok(())
        }
        fn StartOperations(&self) -> windows::core::Result<()> { Ok(()) }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> { Ok(()) }
        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> { Ok(()) }
        fn ResetTimer(&self) -> windows::core::Result<()> { Ok(()) }
        fn PauseTimer(&self) -> windows::core::Result<()> { Ok(()) }
        fn ResumeTimer(&self) -> windows::core::Result<()> { Ok(()) }
    }

    /// Two runs: first what goes to the Recycle Bin (no questions: that was chosen in the
    /// window), then the moves (the system asks if a file is in the way after all). Gives back
    /// why it stopped (if it did) and where the files went in the bin.
    pub fn perform(ops: &[Op], owner: isize) -> (Option<String>, Vec<(PathBuf, PathBuf)>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let found: Trashed = Arc::default();
        let run = |trash: bool| -> windows::core::Result<()> {
            let op: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL)? };
            let mut queued = 0;
            let delete = |p: &std::path::Path| -> windows::core::Result<()> {
                let watch: IFileOperationProgressSink = BinWatch { original: p.to_path_buf(), found: found.clone() }.into();
                unsafe { op.DeleteItem(&item(p)?, &watch) }
            };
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
                            delete(p)?;
                            queued += 1;
                        }
                        (Op::Move { from, to, replace: true }, true) if to.exists() && !super::same_name(from, to) => {
                            delete(to)?;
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
        let failed = run(true).and_then(|()| run(false)).err().map(|e| e.message().to_string());
        let trashed = std::mem::take(&mut *found.lock().unwrap());
        (failed, trashed)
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
