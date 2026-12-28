//! Episodist's entry in the Explorer context menu (Windows 11, the menu's first level).
//!
//! Explorer loads this DLL (registered by the app's package, see `package/AppxManifest.xml`)
//! and asks it, for the files and folders selected, whether to show "Episodist"; clicked,
//! it starts `episodist.exe` (next to this DLL) with them.
//!
//! The DLL runs inside Explorer: it must never panic (the release build aborts on a panic) and
//! must answer quickly.
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(windows)]
#![allow(non_snake_case)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOTIMPL, E_POINTER, HINSTANCE, S_FALSE, S_OK};
use windows::Win32::System::Com::{IBindCtx, IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::UI::Shell::{
    ECF_DEFAULT, ECS_ENABLED, ECS_HIDDEN, IEnumExplorerCommand, IExplorerCommand, IExplorerCommand_Impl, IShellItemArray,
    SHStrDupW, SIGDN_FILESYSPATH,
};
use windows_core::{BOOL, GUID, HRESULT, IUnknown, Interface, PWSTR, Ref, implement};

/// The command's class, as named in AppxManifest.xml.
pub const CLSID_RENAME: GUID = GUID::from_u128(0x6544e0d8_140a_49e0_83d6_b8243ac84c54);

const VIDEO: &[&str] = &["mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "mpg", "mpeg", "flv", "ogm"];
const SUBTITLES: &[&str] = &["srt", "ass", "ssa", "sub", "idx", "vtt", "sup", "smi"];

/// A line in %LOCALAPPDATA%\episodist\episodist.log (the menu has nowhere else to say it).
fn log(line: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("episodist")) else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("episodist.log")) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(f, "{now} menu {line}");
    }
}

/// This DLL, to find episodist.exe next to it.
static MODULE: AtomicIsize = AtomicIsize::new(0);

#[unsafe(no_mangle)]
extern "system" fn DllMain(instance: HINSTANCE, reason: u32, _: *mut core::ffi::c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(instance.0 as isize, Ordering::Relaxed);
    }
    true.into()
}

/// The folder of this DLL (with the icon, and the program's place in episodist.path).
fn dll_dir() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let module = windows::Win32::Foundation::HMODULE(MODULE.load(Ordering::Relaxed) as *mut _);
    let n = unsafe { GetModuleFileNameW(Some(module), &mut buf) } as usize;
    if n == 0 {
        return None;
    }
    let dll = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    Some(dll.parent()?.to_path_buf())
}

/// The program: where it was when the menu was added (episodist.path next to this DLL).
fn exe_path() -> Option<PathBuf> {
    let dir = dll_dir()?;
    std::fs::read_to_string(dir.join("episodist.path")).ok().map(|s| PathBuf::from(s.trim()))
}

/// A message box (the program is not where the menu was added from).
fn message_box(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(window: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    // MB_ICONWARNING
    unsafe { MessageBoxW(0, wide(text).as_ptr(), wide("Episodist").as_ptr(), 0x30) };
}

fn has_ext(p: &Path, list: &[&str]) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| list.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn is_media(p: &Path) -> bool {
    has_ext(p, VIDEO) || has_ext(p, SUBTITLES) || torrent_with_videos(p)
}

/// A .torrent with videos among its files (read from the file itself: the names in its list,
/// "….mkv" followed by what a list of them goes on with). A big one (over 4 MB) is not read.
fn torrent_with_videos(p: &Path) -> bool {
    if !has_ext(p, &["torrent"]) || std::fs::metadata(p).map_or(true, |m| m.len() > 4 << 20) {
        return false;
    }
    let Ok(bytes) = std::fs::read(p) else { return false };
    let lower: Vec<u8> = bytes.iter().map(u8::to_ascii_lowercase).collect();
    VIDEO.iter().any(|ext| {
        let needle = format!(".{ext}");
        lower.windows(needle.len() + 1).any(|w| &w[..needle.len()] == needle.as_bytes() && matches!(w[needle.len()], b'e' | b'l' | b'd' | b'0'..=b'9'))
    })
}

/// A folder with videos or subtitles (or torrents of videos) in it, or in its folders (two
/// levels, as the app looks).
/// Gives up after a few hundred entries: Explorer waits for the answer.
fn folder_has_media(dir: &Path) -> bool {
    let mut budget = 400usize;
    fn look(dir: &Path, depth: usize, budget: &mut usize) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else { return false };
        for e in entries.flatten() {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            let p = e.path();
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            if !is_dir && is_media(&p) {
                return true;
            }
            if is_dir && depth < 2 && look(&p, depth + 1, budget) {
                return true;
            }
        }
        false
    }
    look(dir, 0, &mut budget)
}

fn paths(items: &Ref<IShellItemArray>) -> Vec<PathBuf> {
    let Some(items) = items.as_ref() else { return Vec::new() };
    let mut out = Vec::new();
    let count = unsafe { items.GetCount() }.unwrap_or(0);
    for i in 0..count {
        let Ok(item) = (unsafe { items.GetItemAt(i) }) else { continue };
        let Ok(name) = (unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }) else { continue };
        if let Ok(s) = unsafe { name.to_string() } {
            out.push(PathBuf::from(s));
        }
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as *const _)) };
    }
    out
}

fn dup(text: &str) -> windows_core::Result<PWSTR> {
    unsafe { SHStrDupW(&windows_core::HSTRING::from(text)) }
}

#[implement(IExplorerCommand)]
struct RenameEpisodes;

impl IExplorerCommand_Impl for RenameEpisodes_Impl {
    fn GetTitle(&self, _: Ref<IShellItemArray>) -> windows_core::Result<PWSTR> {
        // one entry: what to do (rename, subtitles) is chosen in the window
        dup("Episodist")
    }

    fn GetIcon(&self, _: Ref<IShellItemArray>) -> windows_core::Result<PWSTR> {
        // episodist.ico next to this DLL
        match dll_dir().map(|d| d.join("episodist.ico")) {
            Some(ico) => dup(&ico.display().to_string()),
            None => Err(E_NOTIMPL.into()),
        }
    }

    fn GetToolTip(&self, _: Ref<IShellItemArray>) -> windows_core::Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> windows_core::Result<GUID> {
        Ok(CLSID_RENAME)
    }

    /// Shown for videos, subtitles and folders that have some; hidden for anything else.
    fn GetState(&self, items: Ref<IShellItemArray>, _ok_to_be_slow: BOOL) -> windows_core::Result<u32> {
        let paths = paths(&items);
        let any = paths.iter().any(|p| if p.is_dir() { folder_has_media(p) } else { is_media(p) });
        Ok(if any { ECS_ENABLED.0 as u32 } else { ECS_HIDDEN.0 as u32 })
    }

    /// episodist.exe with all the files and folders selected, in one window.
    fn Invoke(&self, items: Ref<IShellItemArray>, _: Ref<IBindCtx>) -> windows_core::Result<()> {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        let Some(exe) = exe_path().filter(|p| p.is_file()) else {
            // moved or deleted since the menu was added: say so (nothing else is tried)
            let at = exe_path().map_or_else(String::new, |p| p.display().to_string());
            log(&format!("invoke: episodist.exe not found at {at}"));
            message_box(&format!(
                "Episodist není na {at}.\n\nSpusť episodist.exe z místa, kde ho máš, a v Nastavení znovu klikni na Přidat.\n\n\
                 Episodist is not at {at}.\n\nStart episodist.exe where you keep it and click Add again in Settings."
            ));
            return Err(E_POINTER.into());
        };
        let paths = paths(&items);
        let started = std::process::Command::new(&exe).args(&paths).creation_flags(DETACHED_PROCESS).spawn();
        log(&format!("invoke: {} with {} path(s): {}", exe.display(), paths.len(), match &started {
            Ok(child) => format!("started, process {}", child.id()),
            Err(e) => format!("failed: {e}"),
        }));
        started.map(|_| ()).map_err(|_| windows_core::Error::from(E_POINTER))
    }

    fn GetFlags(&self) -> windows_core::Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> windows_core::Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        object: *mut *mut core::ffi::c_void,
    ) -> windows_core::Result<()> {
        if object.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *object = std::ptr::null_mut() };
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let command: IExplorerCommand = RenameEpisodes.into();
        unsafe { command.query(iid, object).ok() }
    }

    fn LockServer(&self, _: BOOL) -> windows_core::Result<()> {
        Ok(())
    }
}

#[unsafe(no_mangle)]
extern "system" fn DllGetClassObject(clsid: *const GUID, iid: *const GUID, object: *mut *mut core::ffi::c_void) -> HRESULT {
    if clsid.is_null() || iid.is_null() || object.is_null() {
        return E_POINTER;
    }
    unsafe { *object = std::ptr::null_mut() };
    if unsafe { *clsid } != CLSID_RENAME {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    unsafe { factory.query(iid, object) }
}

#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    // the objects are cheap; Explorer may keep the DLL as long as it likes
    let _ = (S_OK, S_FALSE);
    S_FALSE
}
