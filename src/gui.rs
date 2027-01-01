//! Windows GUI (WinUI 3 through windows-reactor): the rename dialog.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use episodist::config::Config;
use episodist::naming::{PRESETS, SubtitleLanguage, Vars, has_language_code, norm, render, validate};
use episodist::parse::{Rules, ShowHint};
use episodist::plan::{Action, Clash, Group, GroupPlan, MediaKind, OnConflict, Options, Outcome, apply_ops, collect, operations, plan_group};
use episodist::missing::{SeasonOption, SeasonSearch, option_releases, search_prefs, search_seasons, season_groups, season_option, season_options};
use episodist::tvmaze::{Client, Show};
use windows_reactor::*;

// ------------------------------------------------------------------ language

/// This thread's visible window: ours.
fn own_window() -> windows::Win32::Foundation::HWND {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};
    unsafe extern "system" fn first_visible(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            unsafe { *(found.0 as *mut HWND) = hwnd };
            return false.into();
        }
        true.into()
    }
    let mut owner = HWND::default();
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(first_visible), LPARAM(&mut owner as *mut HWND as isize));
    }
    owner
}

/// The smallest window (outer size, at 100 %) where everything still fits.
const MIN_WINDOW: (i32, i32) = (580, 440);

/// Windows asks the window how small it may get; the answer is `MIN_WINDOW` (scaled for the
/// display). WinUI's own minimum is not applied when the window is dragged smaller.
fn keep_minimum_size() {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{MINMAXINFO, WM_GETMINMAXINFO};
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
        let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        if msg == WM_GETMINMAXINFO {
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize.x = MIN_WINDOW.0 * dpi / 96;
            info.ptMinTrackSize.y = MIN_WINDOW.1 * dpi / 96;
        }
        result
    }
    let hwnd = own_window();
    if !hwnd.is_invalid() {
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(proc), 1, 0);
        }
        set_window_icon(hwnd);
    }
}

/// The window's own icons, the program's (its resource 1): Alt+Tab shows the window's, which a
/// WinUI window doesn't set (the taskbar and Explorer take the program's).
fn set_window_icon(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON,
        SM_CYSMICON, SendMessageW, WM_SETICON,
    };
    use windows::core::PCWSTR;
    unsafe {
        let Ok(module) = GetModuleHandleW(PCWSTR::null()) else { return };
        for (which, cx, cy) in [(ICON_BIG, SM_CXICON, SM_CYICON), (ICON_SMALL, SM_CXSMICON, SM_CYSMICON)] {
            let icon = LoadImageW(Some(module.into()), PCWSTR(1 as *const u16), IMAGE_ICON, GetSystemMetrics(cx), GetSystemMetrics(cy), LR_DEFAULTCOLOR);
            if let Ok(icon) = icon {
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
    }
}

/// The system's dialog to pick folders (several at once); none when cancelled.
fn pick_folders(title: &str, start: Option<&Path>, many: bool) -> Vec<PathBuf> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::{FOS_ALLOWMULTISELECT, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    use windows::core::HSTRING;
    // over our window
    let owner = own_window();
    let run = || -> windows::core::Result<Vec<PathBuf>> {
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let multi = if many { FOS_ALLOWMULTISELECT } else { Default::default() };
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | multi)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            dialog.SetOkButtonLabel(&HSTRING::from(if many { tr("Přidat", "Add") } else { tr("Vybrat", "Choose") }))?;
            // open where the last folder added is (its parent: the shows next to it)
            if let Some(start) = start {
                use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName};
                if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None) {
                    let _ = dialog.SetFolder(&item);
                }
            }
            // cancelled: an error, and nothing picked
            if dialog.Show(Some(owner)).is_err() {
                return Ok(Vec::new());
            }
            let items = dialog.GetResults()?;
            let mut out = Vec::new();
            for i in 0..items.GetCount()? {
                let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                out.push(PathBuf::from(name.to_string().unwrap_or_default()));
                CoTaskMemFree(Some(name.0 as *const _));
            }
            Ok(out)
        }
    };
    run().unwrap_or_default()
}

/// Folders of the library: (label, structure).
const STRUCTURES: &[(&str, &str)] = &[
    ("Nocturne\\Season 1", "{show}\\Season {season}"),
    ("Nocturne (2026)\\Season 01", "{show} ({year})\\Season {season:2}"),
    ("Nocturne\\S01", "{show}\\S{season:2}"),
    ("Nocturne\\Série 1", "{show}\\Série {season}"),
    ("Nocturne", "{show}"),
];

/// No episode or subtitle file left in `dir` (two levels, as when collecting).
fn dir_has_no_media(dir: &Path) -> bool {
    fn any(dir: &Path, depth: usize) -> bool {
        std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
            let p = e.path();
            if p.is_dir() { depth < 2 && any(&p, depth + 1) } else { episodist::plan::media_kind(&p).is_some() }
        })
    }
    !any(dir, 0)
}

/// Where a section's files end up: the library folder they move to, or their own folder.
fn target_dir(plan: &GroupPlan) -> PathBuf {
    plan.items
        .iter()
        .find_map(|i| match &i.action {
            Action::Rename(dst) if dst.parent() != i.src.parent() => dst.parent().map(Path::to_path_buf),
            _ => None,
        })
        .unwrap_or_else(|| plan.dir.clone())
}

/// A torrent given to the window, not found by it.
#[derive(Clone, Debug)]
pub enum Given {
    File(PathBuf),
    /// A magnet link, or an address of a .torrent
    Magnet(String),
}

/// A link in a text to download from: a magnet link, an address of a .torrent
/// ("http…/x.torrent"), or of a video itself ("http…/Show.S01E02.mkv").
fn torrent_link(text: &str) -> Option<String> {
    let t = text.trim();
    let web = (t.starts_with("https://") || t.starts_with("http://")) && !t.contains(char::is_whitespace);
    let path = t.split(['?', '#']).next().unwrap_or(t).to_lowercase();
    let file = web && (path.ends_with(".torrent") || is_video(Path::new(&path)));
    (t.starts_with("magnet:") || file).then(|| t.to_string())
}

/// Whether a link is to a video itself (not to a torrent).
fn video_link(link: &str) -> bool {
    !link.starts_with("magnet:") && is_video(Path::new(&link.split(['?', '#']).next().unwrap_or(link).to_lowercase()))
}

/// A torrent given to the window: its release, its name; its files being read (a magnet link's
/// come from others), or why they cannot be. Its files are then planned as a folder's are
/// (under "torrent:<id>"), and downloaded instead of renamed.
#[derive(Clone, Debug)]
struct TorrentSource {
    release: episodist::prowlarr::Release,
    reading: bool,
    error: Option<String>,
    /// Set when it leaves the window: reading its files stops
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// Its show, when known (found for it): planned as that one
    show: Option<u64>,
    /// Chosen to download (in "Download a show", or found missing): its episodes checked and
    /// sent as soon as its files are planned
    auto: Option<AutoDownload>,
    /// What to know about it (its episodes wait for a decision)
    notice: Option<String>,
    /// Its own hash, once its files are read (the same torrent twice: once)
    hash: Option<String>,
}

/// What a release chosen to download takes: its episodes, the subtitles wanted for them, the
/// releases to try instead (its sound not the one wanted).
#[derive(Clone, Debug)]
struct AutoDownload {
    keys: Vec<(u64, u32, u32)>,
    subtitles: Vec<(u32, u32, String)>,
    alternatives: Vec<episodist::prowlarr::Release>,
}

/// A given torrent's name, its release (a .torrent kept in the work folder: the download removes
/// it at its end, never the user's own) and its id (a magnet link's hash; a .torrent's content).
fn given_release(given: &Given) -> Result<(String, episodist::prowlarr::Release), String> {
    let release = |title: String, magnet: Option<String>, file: Option<String>| episodist::prowlarr::Release {
        title,
        size: 0,
        seeders: None,
        leechers: None,
        magnet_url: magnet,
        download_url: file,
        info_hash: None,
        indexer: String::new(),
        publish_date: None,
        protocol: "torrent".into(),
        info_url: None,
        ..Default::default()
    };
    match given {
        Given::File(p) => {
            let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
            let name = episodist::download::torrent_name(&bytes).or_else(|| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default();
            let kept = episodist::download::keep_torrent(&bytes).map_err(|_| format!("{} {}", file_name(p), tr("není soubor .torrent.", "is not a .torrent file.")))?;
            // (its info hash: the same torrent as a magnet link of it, whatever its file is called)
            let id = episodist::download::torrent_hash(&bytes).unwrap_or_else(|| kept.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
            Ok((id, release(name, None, Some(format!("file:{}", kept.display())))))
        }
        // a video's own address: downloaded as it is (named by its file)
        Given::Magnet(m) if video_link(m.trim()) => {
            let url = m.trim();
            let id = format!("{:016x}", url.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)));
            let name = episodist::download::percent_decode(url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().unwrap_or(url));
            let mut r = release(name, None, Some(url.to_string()));
            r.protocol = "http".into();
            Ok((id, r))
        }
        Given::Magnet(m) if !m.trim().starts_with("magnet:") => {
            // an address of a .torrent: fetched when its files are read (named by its file)
            let url = m.trim();
            let id = format!("{:016x}", url.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)));
            let name = url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().unwrap_or(url).trim_end_matches(".torrent").to_string();
            Ok((id, release(name, None, Some(url.to_string()))))
        }
        Given::Magnet(m) => {
            let m = m.trim();
            let id = m.split(['?', '&']).find_map(|p| p.strip_prefix("xt=urn:btih:")).map(str::to_lowercase).ok_or_else(|| tr("Tohle není platný magnet odkaz.", "This is not a valid magnet link.").to_string())?;
            let name = episodist::download::magnet_name(m).unwrap_or_else(|| id.clone());
            Ok((id, release(name, Some(m.to_string()), None)))
        }
    }
}

/// The system's dialog to pick a .torrent; None when cancelled.
fn pick_torrent() -> Option<PathBuf> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    use windows::core::{HSTRING, PCWSTR};
    let owner = own_window();
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (name, spec) = (HSTRING::from("Torrent (*.torrent)"), HSTRING::from("*.torrent"));
        let _ = dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(spec.as_ptr()) }]);
        let _ = dialog.SetTitle(&HSTRING::from(tr("Soubor .torrent", "A .torrent file")));
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let out = PathBuf::from(path.to_string().unwrap_or_default());
        CoTaskMemFree(Some(path.0 as *const _));
        Some(out)
    }
}

/// After planning: a torrent's episode had already (its name in the library) not checked; the
/// same episode from several files (folders, torrents): the first keeps the name (a file on the
/// disk before a torrent's), the others get theirs numbered ("(2)"), said in a note; a torrent's
/// such one not checked (it can be: both downloaded, to compare).
fn torrent_rows(plans: &mut [GroupPlan]) {
    let mut seen: HashSet<(u64, u32, Vec<u32>)> = HashSet::new();
    // (files on the disk first: they keep the name)
    let mut order: Vec<(usize, usize)> = plans.iter().enumerate().flat_map(|(g, p)| (0..p.items.len()).map(move |i| (g, i))).collect();
    order.sort_by_key(|&(g, i)| episodist::plan::is_virtual(&plans[g].items[i].src));
    for (g, i) in order {
        let show = plans[g].show.as_ref().map(|s| s.id);
        let item = &mut plans[g].items[i];
        let virtual_ = episodist::plan::is_virtual(&item.src);
        if virtual_ && matches!(item.clash, Clash::Same(_)) {
            item.checked = false;
            item.note = Some(tr("Tento díl už máte.", "You have this episode already.").to_string());
        } else if let (Some(show), Some(e), Action::Rename(_), true) = (show, &item.episode, &item.action, is_video(&item.src)) {
            if !seen.insert((show, e.season, e.episodes.clone())) {
                // (a torrent's: downloaded only when checked; a file moved elsewhere for it, too:
                // renamed where it is, it is checked, so every file is named right)
                let moved = matches!(&item.action, Action::Rename(d) if d.parent() != item.src.parent());
                item.note = Some(match (virtual_, moved) {
                    (true, _) => tr("Stejný díl je i v jiném torrentu nebo složce: tento dostane číslo v názvu. Zaškrtněte ho, chcete-li oba.", "The same episode is in another torrent or folder too: this one gets a number in its name. Check it to have both."),
                    (false, true) => tr("Stejný díl je i v jiné složce: tento dostane číslo v názvu. Přesouval by se, proto není zaškrtnutý.", "The same episode is in another folder too: this one gets a number in its name. It would be moved, so it is not checked."),
                    (false, false) => tr("Stejný díl je i v jiné složce: tento dostane číslo v názvu.", "The same episode is in another folder too: this one gets a number in its name."),
                }
                .to_string());
                if virtual_ || moved {
                    item.checked = false;
                }
            }
        }
        if !item.checked {
            for c in &mut item.companions {
                c.checked = false;
            }
        }
    }
}

/// The .torrent files in a folder and its folders (two levels, as videos are looked for).
fn torrents_in(dir: &Path) -> Vec<PathBuf> {
    fn look(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < 2 {
                    look(&p, depth + 1, out);
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("torrent")) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    look(dir, 0, &mut out);
    out.sort();
    out
}

/// The files and folders on the clipboard (copied in Explorer); none: none there.
fn clipboard_files() -> Vec<PathBuf> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(owner: isize) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> isize;
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn DragQueryFileW(drop: isize, file: u32, name: *mut u16, size: u32) -> u32;
    }
    const CF_HDROP: u32 = 15;
    let mut out = Vec::new();
    unsafe {
        // (held by another program a moment, as a browser right after copying: tried again)
        if !(0..10).any(|k| {
            if k > 0 {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            OpenClipboard(0) != 0
        }) {
            return out;
        }
        let h = GetClipboardData(CF_HDROP);
        if h != 0 {
            let n = DragQueryFileW(h, u32::MAX, std::ptr::null_mut(), 0);
            for i in 0..n {
                let len = DragQueryFileW(h, i, std::ptr::null_mut(), 0);
                let mut buf = vec![0u16; len as usize + 1];
                DragQueryFileW(h, i, buf.as_mut_ptr(), len + 1);
                out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])));
            }
        }
        CloseClipboard();
    }
    out
}

/// The clipboard's text (None: none, or it cannot be read now).
fn clipboard_text() -> Option<String> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(owner: isize) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> isize;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalLock(h: isize) -> *const u16;
        fn GlobalUnlock(h: isize) -> i32;
    }
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        // (held by another program a moment, as a browser right after copying: tried again)
        if !(0..10).any(|k| {
            if k > 0 {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            OpenClipboard(0) != 0
        }) {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        let text = if h == 0 {
            None
        } else {
            let p = GlobalLock(h);
            if p.is_null() {
                None
            } else {
                let mut n = 0;
                while n < (1 << 20) && *p.add(n) != 0 {
                    n += 1;
                }
                let t = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                GlobalUnlock(h);
                Some(t)
            }
        };
        CloseClipboard();
        text
    }
}

/// Videos that play while they still download (under their name already): left as they are,
/// with their subtitles, until whole (the download names and finishes them itself).
fn still_downloading(plans: &mut [GroupPlan]) {
    for i in plans.iter_mut().flat_map(|p| p.items.iter_mut()) {
        if is_video(&i.src) && episodist::download::playable_kept(&i.src) {
            i.action = Action::Skip(tr("Ještě se stahuje: zůstane, jak je, dokud nebude celý.", "Still downloading: left as it is until whole.").to_string());
            i.checked = false;
            for c in &mut i.companions {
                c.checked = false;
            }
        }
    }
}

/// Files of one show that end up in one folder share one section, wherever they come from (a
/// release folder in Downloads and the season folder in the library both go to "Season 1"). The
/// files go to the section of that folder itself, or to the first; the other sections are left
/// empty (not shown), so the sections keep their numbers.
fn merge_by_target(mut plans: Vec<GroupPlan>) -> Vec<GroupPlan> {
    let mut by_target: Vec<(u64, PathBuf, Vec<usize>)> = Vec::new();
    for (g, p) in plans.iter().enumerate() {
        let (Some(show), None) = (&p.show, &p.error) else { continue };
        let target = target_dir(p);
        // ("Season 4\Subs", where subtitles in pictures go: with its season)
        let target = match target.file_name() {
            Some(n) if n.to_string_lossy().eq_ignore_ascii_case("subs") => target.parent().map_or(target.clone(), Path::to_path_buf),
            _ => target,
        };
        match by_target.iter_mut().find(|(id, t, _)| *id == show.id && *t == target) {
            Some((_, _, gs)) => gs.push(g),
            None => by_target.push((show.id, target, vec![g])),
        }
    }
    for (_, target, gs) in by_target.into_iter().filter(|(_, _, gs)| gs.len() > 1) {
        let into = gs.iter().copied().find(|&g| plans[g].dir == target).unwrap_or(gs[0]);
        for g in gs.into_iter().filter(|&g| g != into) {
            let items = std::mem::take(&mut plans[g].items);
            plans[into].items.extend(items);
        }
    }
    plans
}

/// A section whose files went to another one (`merge_by_target`).
fn merged_away(p: &GroupPlan) -> bool {
    p.items.is_empty() && p.error.is_none() && p.show.is_some() && p.reason != DOWNLOADING
}

/// A section of a season folder being downloaded into that has no episodes yet (only parts):
/// its plan's reason (it shows its downloads' rows).
const DOWNLOADING: &str = "downloading";

/// How important a note about a file is (the icon shows the first).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Warning,
    Retime,
    Info,
    Fine,
}

/// A file in the way: a warning; the same file there: just so you know.
fn clash_note(clash: &Clash) -> Option<(Level, String)> {
    clash_text(clash).map(|t| (if clash.is_conflict() { Level::Warning } else { Level::Info }, t))
}

/// What the subtitles' timing check found.
fn timing_note(t: Option<&Timing>) -> Option<(Level, String)> {
    Some(match t? {
        Timing::Checking => return None,
        Timing::Fine => (Level::Fine, tr("Časování sedí.", "The timing fits.").into()),
        Timing::Off { note, .. } => (Level::Retime, format!("{} {note}", tr("Časování se srovná:", "The timing gets fixed:"))),
        Timing::Unsure { note, .. } => (Level::Warning, note.clone()),
        Timing::Missing(why) => (Level::Info, why.clone()),
    })
}

/// Why a file's new name is as it is, when it ran into another file.
fn clash_text(clash: &Clash) -> Option<String> {
    Some(match clash {
        Clash::None => return None,
        Clash::KeptBoth(p) => format!(
            "„{}“ {}",
            file_name(p),
            tr("už existuje. Ponechají se oba, tento soubor dostane číslo.", "is there already. Both are kept; this file gets a number.")
        ),
        Clash::Replaces(p) => format!(
            "{} „{}“, {}",
            tr("Nahradí", "Replaces"),
            file_name(p),
            tr("ten se přesune do Koše.", "which goes to the Recycle Bin.")
        ),
        Clash::Same(p) => format!(
            "{} („{}“). {}",
            tr("Stejný soubor už v cíli je", "The same file is there already"),
            file_name(p),
            tr("Po zaškrtnutí se tato kopie přesune do Koše.", "Checked, this copy goes to the Recycle Bin.")
        ),
    })
}

/// Breaks a text into lines of at most about `width` characters (a tooltip cuts a long line off).
/// Tooltips that wrap: a tooltip is at most about 320 px wide, and Reactor's own does not wrap,
/// so a longer text (a long file name) was cut off.
trait WrappedTip: TooltipExt {
    fn tip(self, value: impl AsRef<str>) -> View {
        self.tooltip_with(Tooltip::rich(TextBlock::new().text(value.as_ref()).text_wrapping(TextWrapping::Wrap)))
    }
}

impl<T: TooltipExt> WrappedTip for T {}

fn wrap(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut len = 0;
    for word in text.split_whitespace() {
        let n = word.chars().count();
        if len > 0 && len + 1 + n > width {
            out.push('\n');
            len = 0;
        } else if len > 0 {
            out.push(' ');
            len += 1;
        }
        out.push_str(word);
        len += n;
    }
    out
}

/// An icon as text in the icon font: unlike an icon element it shows its tooltip.
/// A site's login in Settings: as typed, logging in, who is logged in, why not.
#[derive(Default)]
struct Login {
    user: String,
    password: String,
    busy: bool,
    logged_in: Option<String>,
    error: Option<String>,
}

/// Subtitle languages offered: code, Czech and English name.
/// The subtitle languages that can be wanted (OpenSubtitles has them; titulky.com Czech and
/// Slovak).
const SUBTITLE_LANGUAGES: &[(&str, &str, &str)] = &[("cs", "Čeština", "Czech"), ("sk", "Slovenština", "Slovak"), ("en", "Angličtina", "English"), ("ar", "Arabština", "Arabic"), ("bg", "Bulharština", "Bulgarian"), ("ca", "Katalánština", "Catalan"), ("da", "Dánština", "Danish"), ("de", "Němčina", "German"), ("el", "Řečtina", "Greek"), ("es", "Španělština", "Spanish"), ("et", "Estonština", "Estonian"), ("fa", "Perština", "Persian"), ("fi", "Finština", "Finnish"), ("fr", "Francouzština", "French"), ("he", "Hebrejština", "Hebrew"), ("hi", "Hindština", "Hindi"), ("hr", "Chorvatština", "Croatian"), ("hu", "Maďarština", "Hungarian"), ("id", "Indonéština", "Indonesian"), ("is", "Islandština", "Icelandic"), ("it", "Italština", "Italian"), ("ja", "Japonština", "Japanese"), ("ko", "Korejština", "Korean"), ("lt", "Litevština", "Lithuanian"), ("lv", "Lotyština", "Latvian"), ("nl", "Nizozemština", "Dutch"), ("no", "Norština", "Norwegian"), ("pl", "Polština", "Polish"), ("pt", "Portugalština", "Portuguese"), ("ro", "Rumunština", "Romanian"), ("ru", "Ruština", "Russian"), ("sl", "Slovinština", "Slovenian"), ("sr", "Srbština", "Serbian"), ("sv", "Švédština", "Swedish"), ("th", "Thajština", "Thai"), ("tr", "Turečtina", "Turkish"), ("uk", "Ukrajinština", "Ukrainian"), ("vi", "Vietnamština", "Vietnamese"), ("zh", "Čínština", "Chinese")];

/// Up to this many episodes lacking subtitles are looked for at once; more (a whole library)
/// only when asked.
const AUTO_FETCH: usize = 30;

/// Settings' tabs: general; the library; subtitles.
const SETTINGS_TABS: &[(&str, &str)] = &[("Obecné", "General"), ("Knihovna", "Library"), ("Titulky", "Subtitles"), ("Torrenty", "Torrents"), ("Telefon", "Phone")];

/// The qualities a release may be, best first (Settings' checkboxes).
const QUALITIES: &[&str] = &["2160p", "1080p", "720p", "480p"];

/// The codec orders offered in Settings: (name, order).
/// The orders of sources offered in Settings ("A / B": one place, the codec then decides).
const SOURCE_ORDERS: &[(&str, &str, &[&str])] = &[
    ("WEB-DL / BluRay, WEB, WEBRip", "WEB-DL / BluRay, WEB, WEBRip", &["WEB-DL / BluRay", "WEB", "WEBRip"]),
    ("BluRay, WEB-DL, WEB, WEBRip", "BluRay, WEB-DL, WEB, WEBRip", &["BluRay", "WEB-DL", "WEB", "WEBRip"]),
    ("WEB-DL / BluRay, WEB, WEBRip, HDTV", "WEB-DL / BluRay, WEB, WEBRip, HDTV", &["WEB-DL / BluRay", "WEB", "WEBRip", "HDTV"]),
    ("Jakýkoli (rozhoduje kodek a seedy)", "Any (the codec and seeders decide)", &["WEB-DL / BluRay / WEB / WEBRip / HDTV / DVD"]),
];

const CODEC_ORDERS: &[(&str, &str, &[&str])] = &[
    ("H.265 nejdřív (menší soubory)", "H.265 first (smaller files)", &["H.265", "H.264", "AV1"]),
    ("H.264 nejdřív (každá televize)", "H.264 first (every TV)", &["H.264", "H.265 8bit", "H.265 10bit", "AV1"]),
    ("AV1 nejdřív (nejmenší, nové televize)", "AV1 first (smallest, newer TVs)", &["AV1", "H.265", "H.264"]),
];

/// The dynamic ranges' orders offered in Settings: (Czech, English, order).
const RANGE_ORDERS: &[(&str, &str, &[&str])] = &[
    ("SDR nejdřív (přehraje vše)", "SDR first (plays anywhere)", &["SDR", "HDR10", "Dolby Vision"]),
    ("HDR10 nejdřív (HDR televize)", "HDR10 first (HDR TVs)", &["HDR10", "SDR", "Dolby Vision"]),
    ("Dolby Vision nejdřív (televize s Dolby Vision)", "Dolby Vision first (Dolby Vision TVs)", &["Dolby Vision", "HDR10", "SDR"]),
    ("Bez Dolby Vision (jen SDR a HDR10)", "No Dolby Vision (SDR and HDR10 only)", &["SDR", "HDR10"]),
];

/// The buttons in Settings are all this wide (the widest of them).
const SETTINGS_BUTTON: f64 = 120.0;

/// The footer's buttons, all as high (a drop-down with an icon comes out higher)
/// The downloads' table: show, season, episodes, progress, speed, state, three buttons
const DOWNLOAD_COLUMNS: [GridLength; 9] = [GridLength::STAR, GridLength::Pixel(44.0), GridLength::Pixel(40.0), GridLength::Pixel(170.0), GridLength::Pixel(140.0), GridLength::Pixel(120.0), GridLength::Pixel(28.0), GridLength::Pixel(28.0), GridLength::Pixel(28.0)];

const BUTTON_HEIGHT: f64 = 32.0;

/// An icon with a tooltip: in a see-through box (the icon alone does not catch the mouse).
/// A download waiting to be tried again (the network, a server): a clock, when and why in its
/// tooltip.
fn retry_icon(why: &str, in_secs: u64) -> View {
    let when = if in_secs >= 60 { format!("{} min", in_secs.div_ceil(60)) } else { format!("{in_secs} s") };
    let tip = format!("{} {when}\n{}", tr("Čeká na spojení, zkusí se znovu za", "Waiting for a connection, tried again in"), note_text(why));
    Border::new().background(Color::transparent()).content(glyph_text("\u{E916}", 13.0, ThemeBrush::PrimaryText.into()).opacity(0.6)).tip(tip).into()
}

/// "42 %" of a download (⏸ before it when paused), with its speed, time left and peers in the
/// tooltip.
/// The progress of one episode of a download (its own bytes: `stem`, where it goes, without its
/// extension); the whole download's when not told.
fn episode_progress(g: &episodist::download::Progress, stem: Option<&Path>) -> episodist::download::Progress {
    let mut one = g.clone();
    if let Some(stem) = stem
        && let Some((_, done, total)) = g.files.iter().find(|(p, _, _)| p.with_extension("") == stem)
    {
        one.done = *done;
        one.total = *total;
        // (playable: this episode, not the torrent's others)
        one.playable.retain(|p| p.with_extension("") == stem);
    }
    one
}

/// The time left, short: "1 h 5 min", "12 min", "40 s".
fn left_text(secs: u64) -> String {
    match secs {
        s if s >= 3600 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        s if s >= 60 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

fn progress_text(g: &episodist::download::Progress) -> View {
    let percent = format!("{:.0} %", (g.done as f64 * 100.0 / g.total.max(1) as f64).floor());
    let left = match g.eta() {
        _ if g.paused => tr("pozastaveno", "paused").to_string(),
        Some(s) if s >= 3600 => format!("{} {} h {} min", tr("zbývá", "left"), s / 3600, s % 3600 / 60),
        Some(s) if s >= 60 => format!("{} {} min", tr("zbývá", "left"), s / 60),
        Some(s) => format!("{} {s} s", tr("zbývá", "left")),
        None => format!("{} ∞", tr("zbývá", "left")),
    };
    let playable = if g.playable.is_empty() { String::new() } else { format!("\n{}", tr("Lze přehrát: zbytek se stáhne dřív, než ho přehrávání dožene.", "Can be played: the rest comes before playing gets to it.")) };
    let tip = format!(
        "{:.1} / {:.1} MB\n{:.1} MB/s, {left}\n{} {}, {} {}{playable}",
        g.done as f64 / 1e6,
        g.total as f64 / 1e6,
        g.rate as f64 / 1e6,
        g.seeds,
        tr("seedů", "seeds"),
        g.peers,
        tr("peerů", "peers"),
    );
    let text = TextBlock::new().text(percent).font_size(12.0).opacity(if g.paused { 0.6 } else { 1.0 }).vertical_alignment(VerticalAlignment::Center);
    let mut parts: Vec<View> = Vec::new();
    // can be played already (its start and end there): ▶
    if !g.playable.is_empty() {
        parts.push(glyph_text("\u{E768}", 10.0, Color::rgb(0x2E, 0x9E, 0x44).into()).vertical_alignment(VerticalAlignment::Center).into());
    }
    if g.paused {
        parts.push(glyph_text("\u{E769}", 10.0, ThemeBrush::PrimaryText.into()).opacity(0.6).vertical_alignment(VerticalAlignment::Center).into());
    }
    parts.push(text.into());
    Border::new().background(Color::transparent()).content(StackPanel::new().orientation(Orientation::Horizontal).spacing(3.0).children(parts)).tip(tip).into()
}

/// Seasons as said: "1. série", "1. a 2. série", "1., 2. a 3. série"; "season 1", "seasons 1
/// and 2" ("Season 1" at the start of a line).
/// "3 dílů" after "ze" / "of 3 episodes": how many, in the genitive (2 dílů, 1 dílu).
fn episodes_of(n: usize) -> String {
    match (czech(), n) {
        (true, 1) => "1 dílu".into(),
        (true, n) => format!("{n} dílů"),
        (false, 1) => "1 episode".into(),
        (false, n) => format!("{n} episodes"),
    }
}

/// Named as the library's season folders are, when there is a library and it has them
/// (`structure`: "{show}\\Season {season}" → "Season 1", "Season 1, Season 2"; "S{season:2}"
/// → "S01").
fn seasons_label(seasons: &[u32], first: bool, structure: Option<&str>) -> String {
    if let Some(folder) = structure.and_then(|s| s.split(['\\', '/']).find(|p| p.contains("{season")))
        && !folder.contains("{show")
        && !seasons.is_empty()
    {
        return seasons
            .iter()
            .map(|n| folder.replace("{season:2}", &format!("{n:02}")).replace("{season}", &n.to_string()))
            .collect::<Vec<_>>()
            .join(", ");
    }
    let joined = |items: Vec<String>, and: &str| match items.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} {and} {last}", rest.join(", ")),
    };
    if czech() {
        format!("{} série", joined(seasons.iter().map(|s| format!("{s}.")).collect(), "a"))
    } else {
        let word = match (seasons.len(), first) {
            (1, true) => "Season",
            (1, false) => "season",
            (_, true) => "Seasons",
            _ => "seasons",
        };
        format!("{word} {}", joined(seasons.iter().map(u32::to_string).collect(), "and"))
    }
}

/// A release (or a choice) as text with a small ▾, as high as a row: a click opens `menu`.
fn chooser(text: &str, menu: Menu) -> View {
    Button::new()
        .style(ButtonStyle::Subtle)
        // its text exactly where a plain one would be (as on the rows of found subtitles): the
        // margin takes back the padding and the button's 1 px border; only the hover's
        // background reaches out
        .padding(Thickness::new(3.0, 0.0, 4.0, 0.0))
        .margin(Thickness::new(-4.0, 0.0, 0.0, 0.0))
        .min_height(0.0)
        .height(24.0)
        .horizontal_alignment(HorizontalAlignment::Left)
        .content(
            Grid::new()
                .columns([GridLength::STAR, GridLength::Auto])
                .column_spacing(6.0)
                .children((
                    TextBlock::new().text(text.to_string()).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center),
                    FontIcon::new().grid_column(1).glyph("\u{E70D}").font_size(10.0).opacity(0.7).vertical_alignment(VerticalAlignment::Center),
                )),
        )
        .menu(menu)
}


/// "3,5 GB", "850 MB".
fn size_text(bytes: i64) -> String {
    let s = if bytes >= 1_000_000_000 { format!("{:.1} GB", bytes as f64 / 1e9) } else { format!("{} MB", bytes / 1_000_000) };
    if czech() { s.replace('.', ",") } else { s }
}

/// "17 seedů", "min. 4 seedy" (the fewest of several releases).
/// A release's seeders, size an episode and picture: "60 seedů, 1,7 GB/díl, ★★★☆☆".
fn release_facts(c: &episodist::release::Candidate, runtime: Option<u32>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(n) = c.release.seeders {
        parts.push(seeders_text(n, false));
    }
    let picture = c.picture_ratio(runtime).map(|r| episodist::release::Picture::of(r).capped(c.info.quality));
    if c.per_episode > 0 {
        size_facts(c.per_episode, picture, &mut parts);
    }
    if picture.is_some()
        && let Some(h) = c.half_stars(runtime)
    {
        parts.push(picture_text(h));
    }
    parts.join(", ")
}

/// How good a picture likely is, as said beside what a release is, its stars in halves (2 to 10):
/// "★★★★⯪" (five the most; the half star from Segoe UI Symbol, as the others).
fn picture_text(half_stars: u8) -> String {
    let whole = (half_stars / 2) as usize;
    let half = half_stars % 2 == 1;
    format!("{}{}{}", "★".repeat(whole), if half { "⯪" } else { "" }, "☆".repeat(5 - whole - usize::from(half)))
}

/// Whether Windows draws a mammoth (🦣, Emoji 13): Windows 11 (build 22000) on, not 10.
fn mammoth_drawn() -> bool {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    static DRAWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DRAWN.get_or_init(|| {
        let mut buf = [0u16; 16];
        let mut len = (buf.len() * 2) as u32;
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                windows_core::w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
                windows_core::w!("CurrentBuildNumber"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        let build: u32 = String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]).parse().unwrap_or(0);
        read.is_ok() && build >= 22000
    })
}

/// "4,6 GB/díl", "8,3 GB/díl 🦣" (a mammoth; an elephant where Windows has none) when bigger
/// than its picture needs.
fn size_facts(per_episode: i64, picture: Option<episodist::release::Picture>, parts: &mut Vec<String>) {
    let mut t = format!("{}/{}", size_text(per_episode), tr("díl", "episode"));
    if picture == Some(episodist::release::Picture::NeedlesslyBig) {
        // (kept on the size's line)
        t.push_str(if mammoth_drawn() { "\u{A0}🦣" } else { "\u{A0}🐘" });
    }
    parts.push(t);
}

/// What a season's search does now, in words (`otherwise`: before it began).
fn phase_text(phase: Option<&str>, otherwise: &str) -> String {
    match phase {
        Some("searching") => tr("Hledám vydání…", "Looking for releases…").to_string(),
        Some("checking") => tr("Ověřuji dostupnost…", "Checking who shares them…").to_string(),
        _ => otherwise.to_string(),
    }
}

/// Runs `search`, the window redrawn whenever a season's search goes on to another step (what it
/// does said: see `phase_text`).
fn redraw_on_phases(show: u64, seasons: &[u32], redraw: &(dyn Fn() + Sync), search: &dyn Fn()) {
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut last: Vec<Option<&str>> = Vec::new();
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let now: Vec<Option<&str>> = seasons.iter().map(|&s| episodist::missing::phase(show, s)).collect();
                if now != last {
                    last = now;
                    redraw();
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        });
        search();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}

/// While releases found are asked who shares them: `redraw` at each answer (the window shows
/// what is learned), and once when done.
fn redraw_while_asked(found: &[episodist::prowlarr::Release], redraw: &dyn Fn()) {
    let mut seen = episodist::swarm::learned_count();
    let start = std::time::Instant::now();
    while episodist::swarm::asking(found) && start.elapsed() < std::time::Duration::from_secs(60) {
        let now = episodist::swarm::wait_for_more(seen, std::time::Duration::from_secs(5));
        if now != seen {
            seen = now;
            redraw();
        }
    }
    redraw();
}

fn seeders_text(n: i64, several: bool) -> String {
    let word = match (czech(), n) {
        (true, 1) => "seed",
        (true, 2..=4) => "seedy",
        (true, _) => "seedů",
        (false, 1) => "seeder",
        (false, _) => "seeders",
    };
    // (none: none, "≥ 0" says nothing)
    if several && n > 0 { format!("≥ {n} {word}") } else { format!("{n} {word}") }
}

/// A doubt in words.
fn doubt_text(d: &episodist::release::Doubt) -> String {
    use episodist::release::Doubt;
    match d {
        Doubt::FewSeeders { seeders, .. } if *seeders < 0 => tr("Neznámý počet seedů", "Seeders unknown").to_string(),
        Doubt::FewSeeders { seeders, .. } => format!("{} ({seeders})", tr("Málo seedů", "Few seeders")),
        Doubt::Codec { codec, .. } => format!("{} {codec}", tr("Nepreferovaný kodek", "Codec not preferred:")),
        Doubt::Source { source, .. } => format!("{} {source}", tr("Nepreferovaný zdroj", "Source not preferred:")),
        Doubt::Sound { .. } => tr("Nepreferovaný jazyk zvuku", "Sound language not preferred").to_string(),
        Doubt::Quality { quality, .. } if quality == "?" => tr("Neuvedená kvalita", "Quality not said").to_string(),
        Doubt::Quality { quality, .. } => format!("{} {quality}", tr("Nepreferovaná kvalita", "Quality not preferred:")),
        Doubt::PoorPicture { .. } => tr("Slabý obraz", "Poor picture").to_string(),
    }
}

/// A show's folder from its season's ("…\Orphan Black\Season 4" → "…\Orphan Black"); a folder
/// not named as a season is the show's own.
fn show_folder(dir: &Path) -> PathBuf {
    let name = dir.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let seasonal = ["season", "série", "serie", "řada", "rada", "staffel", "saison", "temporada", "s0", "s1", "specials"].iter().any(|w| name.starts_with(w));
    match dir.parent() {
        Some(p) if seasonal => p.to_path_buf(),
        _ => dir.to_path_buf(),
    }
}

/// A view with a right button menu (when there is one).
fn with_menu(menu: Option<Menu>, view: impl Into<View>) -> View {
    let view = view.into();
    match menu {
        Some(m) => view.menu(m),
        None => view,
    }
}

/// What a subtitle file's name has after its video's name: ".en.srt", ".srt" (None: named
/// otherwise).
/// "123" → (123, None); "123/2" → (123, Some(2)): a show's or season's key of timing sources.
fn key_parts(key: &str) -> Option<(u64, Option<u32>)> {
    let (show, season) = key.split_once('/').map_or((key, None), |(a, b)| (a, Some(b)));
    Some((show.parse().ok()?, season.and_then(|s| s.parse().ok())))
}

/// The ending of `sub` (see `subtitle_suffix`) when it can be a timing source: text subtitles
/// whose times can be read, or a VobSub's .idx with its .sub (not the .sub itself, nor pictures
/// it cannot read).
fn source_ending(sub: &Path, video: &Path) -> Option<String> {
    if episodist::plan::is_picture_subtitle(sub) && !episodist::sync::is_whole_vobsub(sub) {
        return None;
    }
    // a text .sub: when its times can be read (MicroDVD's frame rate known)
    if sub.extension().is_some_and(|e| e.eq_ignore_ascii_case("sub")) && !episodist::plan::is_picture_subtitle(sub) && !episodist::sync::readable_text_sub(sub, video) {
        return None;
    }
    subtitle_suffix(sub, video)
}

fn subtitle_suffix(sub: &Path, video: &Path) -> Option<String> {
    let stem = video.file_stem()?.to_string_lossy().to_lowercase();
    let name = file_name(sub);
    name.to_lowercase().starts_with(&stem).then(|| name[stem.len()..].to_string()).filter(|s| s.starts_with('.'))
}

fn tip_icon(glyph: &str, size: f64, color: Brush, tip: String) -> View {
    Border::new()
        .background(Color::transparent())
        .vertical_alignment(VerticalAlignment::Center)
        .content(glyph_text(glyph, size, color))
        .tip(tip)
}

/// A current name, with an icon in front for subtitles to download (files have none: the
/// download icon stands right after the checkbox, its text a step further right).
fn kind_name(icon: Option<(&str, Brush, f64)>, text: TextBlock) -> Grid {
    let has_icon = icon.is_some();
    let icon: View = match icon {
        Some((glyph, color, opacity)) => glyph_text(glyph, 13.0, color).opacity(opacity).vertical_alignment(VerticalAlignment::Center).into(),
        None => Border::new().into(),
    };
    let room = if has_icon { 20.0 } else { 0.0 };
    Grid::new()
        .columns([GridLength::Pixel(room), GridLength::STAR])
        .vertical_alignment(VerticalAlignment::Center)
        .children((icon, text.grid_column(1)))
}

/// A subtitle's language after its name: its code ("CS") in a small grey box, the same
/// width for every code.
fn language_badge(code: &str) -> View {
    // like the sites' icons: a grey square, the code white in it
    Border::new()
        .background(Color::rgb(0x8a, 0x8a, 0x8a))
        .corner_radius(CornerRadius::new(3.0, 3.0, 3.0, 3.0))
        // 15 wide (two capitals are 11, the same room either side), 16 high (they are 6)
        .width(15.0)
        .height(16.0)
        .vertical_alignment(VerticalAlignment::Center)
        .content(
            TextBlock::new()
                .text(code.to_uppercase())
                .font_size(9.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .foreground(Color::rgb(0xff, 0xff, 0xff))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                // the capitals in the middle of the square (measured on screen: the line's
                // middle is lower than theirs)
                .margin(Thickness::new(0.0, -1.0, 0.0, 1.0)),
        )
        .into()
}

/// A small ring: something about the file is still being found out (`why` in its tooltip).
fn ring(why: &str) -> View {
    ProgressRing::new().is_active(true).width(14.0).height(14.0).vertical_alignment(VerticalAlignment::Center).tip(why)
}

/// A copy of a file already in its place (the very same content there), left as it is: done.
fn copy_done(item: &episodist::plan::Item) -> bool {
    matches!(item.clash, Clash::Same(_)) && !item.checked && matches!(&item.action, Action::Rename(dst) if *dst != item.src)
}

/// The site's own small icon, by its name: 16 px, grey, drawn on its pixel grid after the
/// sites' own (titulky.com's favicon; OpenSubtitles' logo from
/// opensubtitles/vlsub-opensubtitles-com, GPL-3.0). SVG, so it stays sharp when scaled.
fn site_icon(site: &str) -> &'static [u8] {
    match site {
        "titulky.com" => include_bytes!("../assets/titulky.svg"),
        _ => include_bytes!("../assets/opensubtitles.svg"),
    }
}

/// The technical part of what subtitles were made for, as {release} gives it
/// ("The.Testaments.S01E04.1080p.WEB.h264-ETHEL" → "1080p.WEB.h264-ETHEL",
/// "Circle.of.Life.720p.ATVP.WEB-DL" → "720p.ATVP.WEB-DL").
fn short_release(release: &str) -> String {
    let rest = episodist::naming::release_part(release, "");
    // from its first technical word on (an episode's title may come before it)
    let mut at = None;
    let mut start = 0;
    for (i, c) in rest.char_indices().chain(std::iter::once((rest.len(), '.'))) {
        if !c.is_alphanumeric() {
            if i > start && episodist::naming::RELEASE_WORDS.contains(&rest[start..i].to_lowercase().as_str()) {
                at = Some(start);
                break;
            }
            start = i + c.len_utf8();
        }
    }
    match at {
        Some(at) => rest[at..].to_string(),
        None if rest == "?" => String::new(),
        None => rest.to_string(),
    }
}

impl RenameWindow {
    /// ⤓ by a show's name (when that is on): a menu to find its missing episodes (the seasons
    /// open), or to download other seasons (the "Download a show" dialog with it picked).
    fn find_button(&self, sections: &[usize], column: i32, context: &ViewContext<RenameWindow>) -> View {
        let show = sections.iter().find_map(|&g| self.plans.get(g)?.show.clone());
        let (true, Some(show)) = (self.torrents_on(), show) else {
            return Border::new().grid_column(column).into();
        };
        let mut items = Vec::new();
        // (every episode aired there already: nothing to find)
        if !self.nothing_missing(sections) {
            items.push(MenuItem::item("find", tr("Najít chybějící díly", "Find missing episodes")));
        }
        items.push(MenuItem::item("more", tr("Stáhnout další řady…", "Download other seasons…")));
        let sections = sections.to_vec();
        let menu = Menu::new(
            items,
            context.callback(move |key: Key| if key == Key::from("more") { Msg::NewShowFor(Box::new(show.clone())) } else { Msg::FindMissing(sections.clone()) }),
        );
        Button::new()
            .grid_column(column)
            .horizontal_alignment(HorizontalAlignment::Left)
            .style(ButtonStyle::Subtle)
            .padding(Thickness::new(6.0, 4.0, 6.0, 4.0))
            .content(FontIcon::new().glyph("\u{E896}").font_size(12.0))
            .opacity(0.6)
            .is_enabled(!self.loading)
            .tip(tr("Stáhnout chybějící díly nebo další řady (Prowlarr)", "Download missing episodes or other seasons (Prowlarr)"))
            .menu(menu)
    }
}


/// ⟳ by a show's name: its episodes and missing subtitles asked for again.
fn look_again_button(g: usize, column: i32, enabled: bool, context: &ViewContext<RenameWindow>) -> View {
    Button::new()
        .grid_column(column)
        .horizontal_alignment(HorizontalAlignment::Left)
        .style(ButtonStyle::Subtle)
        .padding(Thickness::new(6.0, 4.0, 6.0, 4.0))
        .content(FontIcon::new().glyph("\u{E72C}").font_size(12.0))
        .opacity(0.6)
        .is_enabled(enabled)
        .on_click(context.callback(move |()| Msg::LookAgain(g)))
        .tip(tr(
            "Hledat znovu: díly z TVmaze a chybějící titulky (seznam titulků mladší než 10 minut se použije)",
            "Look again: the episodes on TVmaze and missing subtitles (subtitle lists younger than 10 minutes are used)",
        ))
}

fn glyph_text(glyph: &str, size: f64, color: Brush) -> TextBlock {
    TextBlock::new().text(glyph).font_family("Segoe Fluent Icons, Segoe MDL2 Assets").font_size(size).foreground(color)
}

/// What makes folders seasons of one show: the same TVmaze show (or the same name, not found).
fn show_key(plan: &GroupPlan) -> String {
    match &plan.show {
        Some(s) => format!("tvmaze:{}", s.id),
        None => format!("name:{}", norm(&plan.hint.name)),
    }
}

/// The show of a section: name, year and channel, genres, and its folder.
fn show_tip(plan: &GroupPlan) -> String {
    let mut lines = Vec::new();
    if let Some(show) = &plan.show {
        lines.push(show.label());
        if !show.genres.is_empty() {
            lines.push(show.genres.join(", "));
        }
    }
    // the folder, a part of the path a line (a tooltip cuts long lines off)
    let path = plan.dir.display().to_string();
    let mut folder = String::new();
    for part in path.split_inclusive(['\\', '/']) {
        if !folder.is_empty() && folder.rsplit('\n').next().map_or(0, |l| l.chars().count()) + part.chars().count() > 40 {
            folder.push('\n');
        }
        folder.push_str(part);
    }
    lines.push(String::new());
    lines.push(folder);
    lines.join("\n")
}



/// The window's language: Czech or not (English); changed in Settings right away.
static CZECH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "cs", "en", anything else: as Windows is set (Czech or English).
pub(crate) fn set_language(language: &str) {
    let czech = match language {
        "cs" => true,
        "en" => false,
        _ => {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetUserDefaultUILanguage() -> u16;
            }
            // LANG_CZECH = 0x05; everything else gets English
            (unsafe { GetUserDefaultUILanguage() } & 0x3ff) == 0x05
        }
    };
    CZECH.store(czech, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn czech() -> bool {
    CZECH.load(std::sync::atomic::Ordering::Relaxed)
}

/// The core's notes and errors (English) in the window's language.
fn note_text(text: &str) -> String {
    if !czech() {
        return text.to_string();
    }
    // several problems ("…; …"), each maybe of a site ("titulky.com: …") or a file ("C:\x.srt: …")
    if text.contains("; ") || text.contains('\n') {
        return text.split('\n').map(|line| line.split("; ").map(note_text).collect::<Vec<_>>().join("; ")).collect::<Vec<_>>().join("\n");
    }
    for site in ["titulky.com: ", "OpenSubtitles: "] {
        if let Some(rest) = text.strip_prefix(site) {
            return format!("{site}{}", note_text(rest));
        }
    }
    static RULES: OnceLock<Vec<(regex::Regex, &'static str)>> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        [
            (r"^no episode number in the file name$", "v názvu není číslo dílu"),
            (r"^folder says season (\d+), the file says season (\d+)$", "podle složky je to série $1, podle souboru série $2"),
            (r"^unknown season \(no S01E05 in the name, no season folder\)$", "není poznat série (v názvu chybí S01E05 a není ve složce série)"),
            (r#"^the name contains the title of (S\d+E\d+) \("(.*)"\) – check the numbering$"#, "název obsahuje název dílu $1 („$2“) – zkontroluj číslování"),
            (r#"^(S\d+E\d+) has no title yet \("(.*)"\)$"#, "$1 zatím nemá název („$2“)"),
            (r"^(S\d+E\d+) is not on TVmaze$", "$1 na TVmaze není"),
            (r"^the template produced an empty name$", "ze šablony vyšel prázdný název"),
            (r"^Prowlarr does not answer: .*$", "Prowlarr neodpovídá"),
            (r"^Prowlarr does not answer at https?://([^/: ]+(?::\d+)?)\S*: .*$", "Prowlarr neběží ($1). Spusťte ho, nebo zkontrolujte adresu v Nastavení → Torrenty."),
            (r"^Prowlarr was not found\. .*$", "Prowlarr nenalezen. Nainstalujte ho (prowlarr.com) a přidejte v něm zdroje, nebo zadejte jeho adresu v Nastavení → Torrenty."),
            (r"^Prowlarr has no sources .*$", "V Prowlarru nejsou zapnuté žádné zdroje (Indexers). Přidejte je v rozhraní Prowlarru."),
            (r"^the source does not answer: .*$", "zdroj neodpovídá"),
            (r"^the path would be too long for Windows \(move the library higher up\)$", "cesta by byla na Windows příliš dlouhá (přesuň knihovnu výš)"),
            (r"^template: (.*)$", "šablona: $1"),
            (r"^paired with the only episode without subtitles$", "spárováno s jediným dílem bez titulků"),
            (r#"^another file would also be named "(.*)"$"#, "jiný soubor by se jmenoval také „$1“"),
            (r#"^"(.*)" already exists$"#, "„$1“ už existuje"),
            (r"^cannot tell the show name \(use --show\)$", "není poznat název seriálu"),
            (r#"^no show called "(.*)" on TVmaze$"#, "na TVmaze není seriál „$1“"),
            (r"^TVmaze request failed \((.*)\): (.*)$", "TVmaze neodpověděl ($2)"),
            // the subtitles sites
            (r"^wrong name or password$", "špatné jméno nebo heslo"),
            (r"^the app's key was refused$", "klíč aplikace byl odmítnut"),
            (r"^login answered (\d+)$", "přihlášení skončilo chybou $1"),
            (r"^login failed \((.*)\)$", "přihlášení se nepovedlo ($1)"),
            (r"^login failed$", "přihlášení se nepovedlo"),
            (r"^cannot connect.*$", "nelze se připojit"),
            (r"^cannot read the login answer.*$", "nelze přečíst odpověď na přihlášení"),
            (r"^no token in the login answer$", "v odpovědi na přihlášení chybí token"),
            (r"^a bad IMDb id.*$", "chybné IMDb ID"),
            (r"^too many requests, try again in a moment$", "příliš mnoho požadavků, zkuste to za chvíli"),
            (r"^too many requests, try again in a minute$", "příliš mnoho požadavků, zkuste to za minutu"),
            (r"^the search answered (\d+)$", "hledání skončilo chybou $1"),
            (r"^no downloads left today \(again in (.*)\)$", "dnes už nezbývají žádná stažení (znovu za $1)"),
            (r"^no downloads left today$", "dnes už nezbývají žádná stažení"),
            (r"^log in to download$", "ke stažení je potřeba se přihlásit"),
            (r"^download answered (\d+)$", "stažení skončilo chybou $1"),
            (r"^no link in the download answer$", "v odpovědi chybí odkaz ke stažení"),
            (r"^cannot download.*$", "nelze stáhnout"),
            (r"^the download was empty \(the daily limit\?\)$", "stažený soubor je prázdný (denní limit?)"),
            (r"^the download was empty$", "stažený soubor je prázdný"),
            (r"^download cut off.*$", "stahování se přerušilo"),
            (r"^the account is not VIP \(Premium needs VIP\)$", "účet nemá VIP (Premium ho vyžaduje)"),
            (r"^not logged in to a VIP account$", "nejsi přihlášený k účtu s VIP"),
            (r"^not logged in$", "nejsi přihlášený"),
            (r"^VIP has run out$", "vypršelo VIP"),
            (r"^too many redirects$", "příliš mnoho přesměrování"),
            (r"^(\S+) answered (\d+)$", "stránka odpověděla chybou $2"),
            (r"^titulky.com is not set up$", "titulky.com nejsou nastavené"),
            (r"^OpenSubtitles is not set up$", "OpenSubtitles nejsou nastavené"),
            (r"^no subtitles in the download \(the daily limit\?\)$", "ve staženém souboru nejsou titulky (denní limit?)"),
            (r"^no subtitles in the download$", "ve staženém souboru nejsou titulky"),
            (r"^cannot read the page.*$", "nelze přečíst stránku"),
            (r"^cannot read the search answer.*$", "nelze přečíst výsledky hledání"),
            (r"^cannot read the download answer.*$", "nelze přečíst odpověď na stažení"),
            (r"^the video is too small to hash$", "video je moc malé na otisk"),
            (r"^the subtitles came as RAR, which is not supported yet$", "titulky přišly v archivu RAR, ten zatím neumím"),
            (r"^cannot read the ZIP.*$", "nelze přečíst ZIP"),
            (r"^subtitles in that language are there already$", "titulky v tomto jazyce už existují"),
            (r"^cannot keep the login in the Credential Manager.*$", "přihlášení nelze uložit do Správce pověření"),
            // timing
            (r"^cannot read the times of \.(\w+) subtitles$", "u titulků .$1 nelze přečíst časy"),
            (r"^no subtitle lines found$", "v titulcích nejsou žádné repliky"),
            (r"^cannot read the video as MKV.*$", "video nelze přečíst jako MKV"),
            // renaming and undo
            (r"^(.+): the old timing is not in the Recycle Bin any more$", "$1: původní časování už v Koši není"),
            (r"^(.+): not in the Recycle Bin any more$", "$1: už není v Koši"),
            (r"^(.+): not there any more$", "$1: už tu není"),
            (r"^(.+): the old name is taken$", "$1: původní název je obsazený"),
            (r"^(.+): not done$", "$1: neprovedeno"),
            (r"^(.+): (.+) already exists$", "$1: $2 už existuje"),
            (r"^no free name$", "není volný název"),
            (r"^cannot read (.+)$", "nelze přečíst $1"),
        ]
        .into_iter()
        .map(|(re, cs)| (regex::Regex::new(re).unwrap(), cs))
        .collect()
    });
    // with the date it airs, Czech style: 25. 12. 2026
    static AIRS: OnceLock<regex::Regex> = OnceLock::new();
    let airs = AIRS.get_or_init(|| {
        regex::Regex::new(r#"^(S\d+E\d+) has no title yet \("(.*)", airs (\d{4})-(\d{2})-(\d{2})\)$"#).unwrap()
    });
    if let Some(c) = airs.captures(text) {
        let n = |i: usize| c[i].parse::<u32>().unwrap_or(0);
        return format!("{} zatím nemá název („{}“, vyjde {}. {}. {})", &c[1], &c[2], n(5), n(4), n(3));
    }
    for (re, cs) in rules {
        if re.is_match(text) {
            return re.replace(text, *cs).into_owned();
        }
    }
    text.to_string()
}

/// Czech or English text, by the Windows display language.
pub(crate) fn tr(cs: &'static str, en: &'static str) -> &'static str {
    if czech() { cs } else { en }
}

/// As Windows is set; for testing the look: EPISODIST_THEME=dark|light.
fn theme() -> WindowTheme {
    match std::env::var("EPISODIST_THEME").as_deref() {
        Ok("dark") => WindowTheme::Dark,
        Ok("light") => WindowTheme::Light,
        _ => WindowTheme::System,
    }
}

// ------------------------------------------------------------------ entry point

#[derive(Clone)]
pub struct Input {
    paths: Vec<PathBuf>,
    config_path: PathBuf,
}

impl PartialEq for Input {
    fn eq(&self, other: &Self) -> bool {
        self.paths == other.paths && self.config_path == other.config_path
    }
}

pub fn run(paths: Vec<PathBuf>, config_path: PathBuf) -> anyhow::Result<()> {
    hide_console();
    watch_window_gone();
    set_language(&Config::load(&config_path).map(|c| c.language).unwrap_or_default());
    let policy = WindowPolicy::new().client_size(780.0, 480.0).minimum_client_size(560.0, 380.0);
    App::run_component_with_policy::<RenameWindow>(Input { paths, config_path }, policy)
        .map_err(|e| anyhow::anyhow!("cannot open the window: {e}"))
}

/// Seen a few times: the window closed, yet the window's loop did not end, and the process stayed
/// without a window (holding the program's file). Once the process has had a window with a title
/// bar and has none for 5 seconds, it is ended (and that said in the log).
fn watch_window_gone() {
    std::thread::spawn(|| {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn EnumWindows(f: unsafe extern "system" fn(isize, isize) -> i32, data: isize) -> i32;
            fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
            fn IsWindowVisible(hwnd: isize) -> i32;
            fn GetWindowLongW(hwnd: isize, index: i32) -> i32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcessId() -> u32;
            fn GetCurrentProcess() -> isize;
            fn TerminateProcess(process: isize, code: u32) -> i32;
        }
        unsafe extern "system" fn count(hwnd: isize, data: isize) -> i32 {
            const GWL_STYLE: i32 = -16;
            const WS_CAPTION: i32 = 0x00C0_0000;
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == GetCurrentProcessId() && IsWindowVisible(hwnd) != 0 && GetWindowLongW(hwnd, GWL_STYLE) & WS_CAPTION == WS_CAPTION {
                    *(data as *mut u32) += 1;
                }
            }
            1
        }
        let windows = || {
            let mut n = 0u32;
            unsafe { EnumWindows(count, &mut n as *mut u32 as isize) };
            n
        };
        let mut had = false;
        let mut gone = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if windows() > 0 {
                had = true;
                gone = 0;
            } else if had {
                gone += 1;
                if gone >= 5 {
                    crate::log("window: gone 5 s ago, its loop did not end: the process ended now");
                    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
                }
            }
        }
    });
}

/// Started from Explorer or by a double click, the console window would stay open behind ours.
fn hide_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut pids = [0u32; 4];
    // Only this process on the console = nobody started us from a terminal.
    if unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) } == 1 {
        unsafe { FreeConsole() };
    }
}

// ------------------------------------------------------------------ planning (background)

/// Everything the background planning needs; shared with the UI thread.
use episodist::queue::Job;

/// How an episode's download goes (as the downloading process tells it).
type Downloading = episodist::queue::Status;

/// Starts the downloading process when it does not run (without a window; it goes on when the
/// windows close), and waits a little for it to answer.
fn ensure_agent() -> bool {
    if episodist::queue::running() {
        return true;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW | DETACHED_PROCESS
    if std::process::Command::new(exe).arg("agent").creation_flags(0x0800_0000 | 0x0000_0008).spawn().is_err() {
        return false;
    }
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if episodist::queue::running() {
            return true;
        }
    }
    false
}

/// The "Download a show" dialog: the show looked for by name, its seasons (aired episodes),
/// those checked, what was found for each.
#[derive(Default)]
struct NewShow {
    text: String,
    focus: bool,
    found: Vec<episodist::tvmaze::Show>,
    show: Option<episodist::tvmaze::Show>,
    /// Season, its aired episodes (number, title)
    seasons: Vec<(u32, Vec<(u32, String)>)>,
    chosen: HashSet<u32>,
    /// The episodes had already (in the window, or in the library's season folders), by season
    have: HashMap<u32, Vec<u32>>,
    /// The release chosen by hand for a season (group, quality)
    pick: HashMap<u32, (String, String)>,
    hunts: HashMap<u32, SeasonSearch>,
    busy: bool,
    error: Option<String>,
    /// Subtitle languages checked or unchecked by hand (else: checked when some are found)
    subs_set: HashMap<String, bool>,
    /// Per season, which episodes have subtitles in each language (None: being looked for)
    subs_found: HashMap<u32, Option<HashMap<String, std::collections::BTreeSet<u32>>>>,
    /// Changes of the text so far: a search waits for a pause in typing (the latest change only)
    typed: u64,
    /// TVmaze being asked for the name typed
    looking: bool,
    /// What the releases chosen bring (their files read from the torrent), by release name
    brought: HashMap<String, Brought>,
    /// The release group a season's episodes in the library came from (their first names)
    groups: HashMap<u32, String>,
}

/// The subtitles a chosen release's torrent brings: its files being read, read (language, in
/// pictures only), or not known (it did not say in time).
#[derive(Clone, Debug)]
enum Brought {
    Looking,
    Found(Vec<(String, bool)>),
    Unknown,
}

struct Engine {
    client: Client,
    rules: Rules,
    groups: Vec<Group>,
}

struct Settings {
    template: String,
    windows_compatible: bool,
    subtitle_language: SubtitleLanguage,
    languages: Vec<String>,
    keep_generic_titles: bool,
    ignore_minor_differences: bool,
    /// Show ids by normalized show name: chosen in this window, then remembered in config.json
    ids: HashMap<String, u64>,
    /// The library's folders (files moved there when moving is on)
    library: Option<episodist::plan::Library>,
    on_conflict: OnConflict,
    /// OpenSubtitles' key as set (see `opensubtitles::app_key`)
    opensubtitles_key: String,
    /// Torrents found for a show (their root): planned as that show
    torrent_shows: Vec<(PathBuf, u64)>,
}

struct Ambiguous {
    group: usize,
    hint: ShowHint,
    candidates: Vec<Show>,
}

struct Planned {
    plans: Vec<GroupPlan>,
    ambiguous: Vec<Ambiguous>,
}

/// Plans every group; `progress(done, total, name)` before each one.
fn plan_all(engine: &Engine, s: &Settings, progress: &dyn Fn(usize, usize, &str)) -> Result<Planned, String> {
    let remembered = |name: &str| s.ids.get(&norm(name)).copied();
    let found: Mutex<Vec<(PathBuf, ShowHint, Vec<Show>)>> = Mutex::new(Vec::new());
    let mut choose = |dir: &Path, hint: &ShowHint, candidates: &[Show]| {
        found.lock().unwrap().push((dir.to_path_buf(), hint.clone(), candidates.to_vec()));
        None
    };
    // which show a file is, by its content (OpenSubtitles), when its name leaves several
    let opensubtitles = episodist::opensubtitles::app_key(&s.opensubtitles_key).map(|k| episodist::opensubtitles::OpenSubtitles::new(&k));
    let identify = |p: &Path| opensubtitles.as_ref().and_then(|o| o.show_of_file(p).ok().flatten());
    let mut opts = Options {
        rules: &engine.rules,
        keep_names: false,
        template: s.template.clone(),
        windows_compatible: s.windows_compatible,
        subtitle_language: s.subtitle_language,
        languages: s.languages.clone(),
        allow_placeholder: false,
        keep_generic_titles: s.keep_generic_titles,
        ignore_minor_differences: s.ignore_minor_differences,
        show_name: None,
        show_id: None,
        library: s.library.clone(),
        on_conflict: s.on_conflict,
        taken: Default::default(),
        remembered: &remembered,
        choose: &mut choose,
        identify: &identify,
    };
    let mut plans = Vec::new();
    let total = engine.groups.len();
    for (i, g) in engine.groups.iter().enumerate() {
        progress(i, total, &g.hint.name);
        // (a torrent found for a show: that show, not looked for by its name)
        opts.show_id = s.torrent_shows.iter().find(|(r, _)| g.dir.starts_with(r)).map(|(_, id)| *id);
        // A failure (TVmaze down, still too many requests after waiting) stays with its folder;
        // the other shows are planned all the same.
        let plan = plan_group(&engine.client, g, &mut opts).unwrap_or_else(|e| GroupPlan {
            dir: g.dir.clone(),
            hint: g.hint.clone(),
            show: None,
            reason: String::new(),
            chosen_by_user: false,
            items: Vec::new(),
            error: Some(format!("{e:#}")),
        });
        plans.push(plan);
    }
    drop(opts);
    let ambiguous = found
        .into_inner()
        .unwrap()
        .into_iter()
        .filter_map(|(dir, hint, candidates)| {
            // (one folder can hold several shows: the folder and the name)
            let group = engine.groups.iter().position(|g| g.dir == dir && norm(&g.hint.name) == norm(&hint.name))?;
            Some(Ambiguous { group, hint, candidates })
        })
        .collect();
    Ok(Planned { plans, ambiguous })
}

// ------------------------------------------------------------------ the window

/// Values that cross from the background thread to the UI thread.
type Slot<T> = Arc<Mutex<Option<T>>>;

/// Subtitles looked for on the sites for a video, in one language.
#[derive(Clone)]
enum Fetch {
    Searching,
    /// Found: what for (release), how it fits (a note, and its importance), the file, the file
    /// with fixed timing (when it needs fixing), its type ("srt")
    Found { site: &'static str, release: String, level: Level, note: String, bytes: Arc<Vec<u8>>, fixed: Option<Arc<Vec<u8>>>, ext: String, made_for: bool },
    /// None to be had (why)
    Missing(String),
    /// The video has them inside (enough by the settings): nothing to do
    Inside,
}

/// A video's episode to find subtitles for: the video, the show's IMDb id, season, episode.
struct Wanted {
    video: PathBuf,
    imdb: String,
    season: u32,
    episode: u32,
    language: &'static str,
    /// How old the sites' kept lists may be: the season's, the episode's
    kept: (std::time::Duration, std::time::Duration),
}

/// Looks for subtitles on the sites set up (titulky.com, OpenSubtitles), one result at a time.
fn fetch_subtitles(
    wanted: Vec<Wanted>,
    sources: Sources,
    inside: episodist::config::Inside,
    opensubtitles_key: &str,
    tolerance: i64,
    stop: &std::sync::atomic::AtomicBool,
    tell: &dyn Fn(PathBuf, &'static str, Fetch),
) {
    use episodist::sync::Fit;
    let sites = episodist::subtitles::set_up(opensubtitles_key);
    let mut memo = episodist::subtitles::Memo::default();
    let languages: Vec<&str> = {
        let mut l: Vec<&str> = wanted.iter().map(|w| w.language).collect();
        l.sort();
        l.dedup();
        l
    };
    let seconds = |ms: i64| {
        let s = format!("{:+.1} s", ms as f64 / 1000.0);
        if czech() { s.replace('.', ",") } else { s }
    };
    for w in &wanted {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        // inside the video already (read once, then kept)
        if let Ok(e) = episodist::sync::embedded(&w.video)
            && episodist::subtitles::inside_has(&e, w.language, inside)
        {
            tell(w.video.clone(), w.language, Fetch::Inside);
            continue;
        }
        // a language no site set up has
        let titulky = sites.titulky.is_some() && matches!(w.language, "cs" | "sk");
        if !titulky && sites.opensubtitles.is_none() {
            let why = if matches!(w.language, "cs" | "sk") {
                tr("Pro stahování se přihlaste k titulky.com (Nastavení → Titulky).", "To download, log in to titulky.com in Settings.")
            } else {
                tr("Tento jazyk nabízí jen OpenSubtitles, které nejsou nastavené.", "Only OpenSubtitles have this language, and they are not set up.")
            };
            tell(w.video.clone(), w.language, Fetch::Missing(why.into()));
            continue;
        }
        let reference = episodist::sync::reference_for(&w.video, sources.get(&w.video).map(String::as_str)).ok().flatten();
        let found = sites.find(&mut memo, &w.video, &w.imdb, w.season, w.episode, w.language, &languages, reference.as_ref(), tolerance, w.kept);
        let fetch = match found.best {
            Some(t) => {
                let release = if t.entry.release.is_empty() { "?".to_string() } else { t.entry.release.clone() };
                let made = if t.entry.hash_match { tr(", nahrané přesně k tomuto souboru", ", made for exactly this file") } else { "" };
                let from = format!("{} {}, {} „{release}“{made}.", tr("Z", "From"), t.entry.source.site(), tr("pro", "for"));
                let (level, note) = match &t.fit {
                    Some(Fit::Fine) => (Level::Fine, format!("{from} {}", tr("Časování sedí.", "The timing fits."))),
                    Some(Fit::Off { .. }) => (Level::Retime, format!("{from} {} {} {}", tr("Časování se srovná:", "The timing gets fixed:"), tr("posun", "shift"), seconds(t.shift))),
                    _ => (Level::Info, format!("{from} {}", tr("Časování nelze ověřit (video nemá vlastní celé titulky).", "The timing cannot be checked (the video has no whole subtitles of its own)."))),
                };
                let ext = t.file.name.rsplit_once('.').map_or("srt", |(_, e)| e).to_lowercase();
                Fetch::Found {
                    site: t.entry.source.site(),
                    release,
                    level,
                    note,
                    bytes: Arc::new(t.file.bytes),
                    fixed: t.fixed.map(Arc::new),
                    ext,
                    // uploaded for exactly this file: they fit it (a reference for the others)
                    made_for: t.entry.hash_match,
                }
            }
            None => Fetch::Missing(match (found.problem, found.offered) {
                (Some(p), _) => note_text(&p),
                (None, 0) => tr("Pro tento díl nejsou k dispozici.", "There are none for this episode.").into(),
                (None, n) => format!("{n} {}", tr("nabízených verzí, žádná na video nesedí.", "offered, none fits the video.")),
            }),
        };
        tell(w.video.clone(), w.language, fetch);
    }
}

/// How a subtitle file's timing fits its video.
#[derive(Clone)]
enum Timing {
    Checking,
    Fine,
    /// To be fixed: what is wrong ("+1,2 s"), the fixed file
    Off { note: String, fixed: Arc<Vec<u8>> },
    /// Fixed, but not to be trusted: left unchecked
    Unsure { note: String, fixed: Arc<Vec<u8>> },
    /// Cannot be checked (why)
    Missing(String),
}

/// How far an episode is with its subtitles (for the mark in front of a video).
enum Status {
    /// Has them in every language wanted (or none are wanted)
    Done,
    /// Still being found out (looked for, or the video read): why
    Busy(&'static str),
    /// Some to save, or to be looked for when asked
    Open,
    /// None to be had: why
    Missing(String),
}

/// The videos' own subtitles once read (reading a video takes a while), by size and time.
type References = Arc<Mutex<HashMap<(u64, Option<std::time::SystemTime>), Option<episodist::sync::Reference>>>>;

/// Checks `subs` (subtitle, its video) against the videos; tells the window each result.
/// Checks `subs` (subtitle, its video) against the videos, several videos at a time (reading
/// one is quick, but a season is many); tells the window each result.
fn check_timing(
    subs: Vec<(PathBuf, PathBuf)>,
    tolerance: i64,
    sources: &Sources,
    references: &References,
    stop: &std::sync::atomic::AtomicBool,
    tell: &(dyn Fn(PathBuf, Timing) + Sync),
) {
    // a video's subtitles together (the video is read once), the videos shared out
    let mut by_video: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for (sub, video) in subs {
        match by_video.iter_mut().find(|(v, _)| *v == video) {
            Some((_, list)) => list.push(sub),
            None => by_video.push((video, vec![sub])),
        }
    }
    let queue = Mutex::new(by_video.into_iter());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().unwrap().next();
                    let Some((video, subs)) = next else { return };
                    for sub in subs {
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            return;
                        }
                        let timing = check_one(&sub, &video, tolerance, sources.get(&video).map(String::as_str), references);
                        tell(sub, timing);
                    }
                }
            });
        }
    });
}

type SavedDuringMove = (Vec<PathBuf>, Vec<(PathBuf, PathBuf)>, Vec<(PathBuf, PathBuf, bool, bool)>, Vec<String>);

/// How one subtitle file fits its video.
/// Per video, the ending of the subtitle files its timing comes from (chosen for its show or
/// season; see `Config::timing.sources`).
type Sources = HashMap<PathBuf, String>;

fn check_one(sub: &Path, video: &Path, tolerance: i64, ending: Option<&str>, references: &References) -> Timing {
    use episodist::sync::{Fit, Subtitles, align, is_reference, known_to_fit, reference_for, remember_fit};
    let seconds = |ms: i64| {
        let s = format!("{:+.1} s", ms as f64 / 1000.0);
        if czech() { s.replace('.', ",") } else { s }
    };
    // found to fit before (and neither file changed), or the reference itself: no need to look
    let is_source = ending.is_some_and(|e| subtitle_suffix(sub, video).is_some_and(|s| s.eq_ignore_ascii_case(e)));
    if is_source || is_reference(sub, video) || known_to_fit(sub, video, tolerance) {
        return Timing::Fine;
    }
    let key = std::fs::metadata(video).map(|m| (m.len(), m.modified().ok())).unwrap_or((0, None));
    let known = references.lock().unwrap().get(&key).cloned();
    let reference = match known {
        Some(r) => r,
        None => {
            let r = reference_for(video, ending).ok().flatten();
            references.lock().unwrap().insert(key, r.clone());
            r
        }
    };
    let Some(reference) = reference else {
        return Timing::Missing(tr("Není s čím časování porovnat: video nemá vlastní celé titulky. Titulky, které sedí, lze pravým tlačítkem označit jako vzor.", "Nothing to compare the timing with: the video has no whole subtitles of its own. Subtitles that fit can be marked as the reference with the right button.").into());
    };
    let subs = match Subtitles::read_for(sub, Some(video)) {
        Ok(s) => s,
        Err(e) => return Timing::Missing(format!("{}: {}", tr("Časování nelze ověřit", "The timing cannot be checked"), note_text(&format!("{e:#}")))),
    };
    if !reference.covers(&subs) {
        return Timing::Missing(tr("Titulky ve videu jsou jen částečné (např. jen nápisy), časování s nimi nelze porovnat.", "The video's own subtitles are partial (e.g. signs only): the timing cannot be compared with them.").into());
    }
    let result = align(&subs, &reference, tolerance);
    match &result.fit {
        Fit::Fine => {
            remember_fit(sub, video, tolerance);
            Timing::Fine
        }
        Fit::Off { shift, parts, speed } => {
            let mut note = format!("{} {}", tr("Posun", "Shift"), seconds(*shift));
            if *parts > 1 {
                note += &format!(", {parts} {}", tr("úseky s vlastním posunem", "parts with their own shift"));
            }
            if let Some(k) = speed {
                let k = format!("{k:.3}");
                note += &format!(", {} × {}", tr("jiná snímková frekvence", "another frame rate"), if czech() { k.replace('.', ",") } else { k });
            }
            Timing::Off { note, fixed: Arc::new(result.fixed(&subs)) }
        }
        Fit::Unsure => Timing::Unsure {
            note: tr("Nejisté: titulky na video moc nesedí ani po srovnání (jiná verze, jiný díl?).", "Not sure: the subtitles hardly fit the video even when aligned (another version, another episode?).").into(),
            fixed: Arc::new(result.fixed(&subs)),
        },
    }
}

fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().unwrap().take()
}

enum Msg {
    /// The downloads' history: opened (asked of the downloading process), its answer, one taken out, closed
    HistoryOpen,
    HistoryLoaded(Vec<episodist::queue::Finished>),
    HistoryRemove(u64),
    HistoryClosed,
    Planned(Slot<Result<Planned, String>>),
    Check(usize, usize, bool),
    CheckSubtitle(usize, usize, usize, bool),
    /// Subtitles in other languages moved with their videos (Settings)
    MoveOthers(bool),
    /// Subtitles in pictures beside the episode as any (else into "Subs")
    PicturesBeside(bool),
    /// The box to add a subtitle language: in it (its list open) or left; its text
    LangFocus(bool),
    LangText(String),
    /// Settings, Torrents: Prowlarr's address, its key; a quality allowed or not; the sound
    /// wanted; a codec order (of `CODEC_ORDERS`); groups preferred or (true) left out
    /// The "Download a show" dialog: open, closed; its box's text and focus; shows found for
    /// it; one picked (by its label); its episodes; a season checked; look; what was found for a
    /// season; download
    NewShowOpen,
    /// The dialog with this show picked already (from its header)
    NewShowFor(Box<episodist::tvmaze::Show>),
    NewShowClose,
    NewShowText(String),
    NewShowFocus(bool),
    NewShowFound(Slot<Vec<episodist::tvmaze::Show>>),
    NewShowPick(String),
    /// A show's episodes (its TVmaze id: a late answer for a show picked before is dropped)
    NewShowEpisodes(u64, Slot<Result<Vec<episodist::tvmaze::Episode>, String>>),
    NewShowSeason(u32, bool),
    /// Another release chosen for a season (group, quality)
    NewShowPickRelease(u32, String, String),
    /// What the dialog's show has already looked up (the window, the library)
    NewShowHave,
    NewShowHunted(u64, Slot<(u32, SeasonSearch)>),
    NewShowDownload,
    /// Settings: downloads start after logging in, or not
    Autostart(bool),
    /// Settings: the torrent features on or off; what Prowlarr is like (found, its sources)
    TorrentsOn(bool),
    ProwlarrState(String),
    /// A web page opened in the browser
    OpenLink(&'static str),
    /// A page a source gave (a release's): opened when it is a web page
    OpenUrl(String),
    /// A folder opened in Explorer, with a file in it selected
    OpenFolder(PathBuf, Option<PathBuf>),
    ProwlarrUrl(String),
    ProwlarrKey(String),
    Quality(&'static str, bool),
    Sound(Vec<String>),
    Codecs(usize),
    Ranges(usize),
    /// A source order (of `SOURCE_ORDERS`)
    Sources(usize),
    /// The timing source chosen: subtitles (next to their videos) no longer the source, those
    /// that are now
    TimingSource(Vec<(PathBuf, PathBuf)>, Vec<(PathBuf, PathBuf)>),
    /// The timing of these subtitles (next to these videos) asked for by hand: checked now;
    /// `again`: also when checked before (one file asked for), else only those not yet (a show
    /// or season: changing the timing source has them checked again anyway)
    CheckTiming(Vec<(PathBuf, PathBuf)>, bool),
    /// A show's ("123") or season's ("123/2") timing source chosen: the ending of its subtitle
    /// files (None: inside the videos); the files marked one by one there lose their marks
    SourceRule(String, Option<String>, Vec<(PathBuf, PathBuf)>),
    /// everything (None) or one show's section
    CheckAll(Option<Vec<usize>>, bool),
    Format(Option<usize>),
    LanguageCode(bool),
    Rename,
    SaveSubtitles,
    /// A show's ⟳: its episodes and missing subtitles asked for again
    LookAgain(usize),
    // "Other show…" / "Change…": a box to pick the show instead of its name; and leaving it
    OtherOpen(usize),
    ChangeCancel,
    // own format
    CustomText(String),
    /// own format: typed (and used when it is right), back to the list
    CustomApply(String),
    CustomDone,
    CustomCancel,
    // a key pressed in the window: VK code, Ctrl held
    Key(u32, bool),
    // the context menu entry: whether it is there; add it / take it out; done (or why not)
    MenuState(bool),
    MenuAdd,
    MenuRemove,
    MenuDone(Slot<Result<bool, String>>),
    // "no" to the offer to add it
    MenuOfferNo,
    // move the files into the library (remembered)
    MoveFiles(bool),
    // the library's folder: pick it; its folders (index of a preset)
    LibraryPick,
    // no library any more (files stay where they are)
    LibraryClear,
    Structure(Option<usize>),
    // renamed and moved (the system shows its dialog when it takes a while): what was done, the
    // subtitles with fixed timing (file, old one in the Recycle Bin) and their problems
    Renamed(Slot<(Outcome, Vec<(PathBuf, PathBuf)>, Vec<PathBuf>)>),
    /// Subtitles saved while files were being moved: created, timings fixed (where, the old
    /// file in the bin), marks to give (see `pending_marks`), problems
    SavedDuringMove(Slot<SavedDuringMove>),
    // check the subtitles' timing (remembered); one result; the tolerance in ms (Settings)
    TimingCheck(bool),
    // the check is over (done or stopped); stop it; check the subtitles that stay as they are too
    TimingDone,
    TimingStop,
    TimingAll,
    Timed(Slot<(PathBuf, Timing)>),
    Tolerance(f64),
    // undone: how many, the problems (or why not at all)
    Undone(Slot<Result<(usize, Vec<String>), String>>),
    // a different file has the new name: keep both (0) or replace it (1); remembered
    OnConflict(Option<usize>),
    // settings: open, closed, the language (0 as Windows, 1 Czech, 2 English), generic titles left out
    SettingsOpen,
    // empty the cache (Settings)
    CacheClear,
    // rename the episodes, or only see to their subtitles (remembered)
    // Settings: a tab picked (by its name); whether subtitles inside the video are enough
    SettingsTab(String),
    Inside(Option<usize>),
    // download missing subtitles (remembered); one result; all looked for; one found on or off
    FetchToggle(bool),
    Fetched(Slot<(PathBuf, &'static str, Fetch)>),
    /// Look for these sections' missing episodes (TVmaze, then Prowlarr)
    FindMissing(Vec<usize>),
    /// What was found for a season (show id, season)
    Hunted(Slot<((u64, u32), SeasonSearch)>),
    /// A missing episode (show, season, episode) checked or not
    HuntCheck((u64, u32, u32), bool),
    /// The dialog's "with subtitles" checked or not
    NewShowSubtitles(String, bool),
    /// A season's subtitles found (which episodes have them in each language)
    NewShowSubsFound(u64, Slot<(u32, HashMap<String, std::collections::BTreeSet<u32>>)>),
    /// What a release's torrent brings (by its name)
    NewShowBrought(String, Slot<Brought>),
    /// A pause in typing after the text's change so many (searched when it is still the latest)
    NewShowPause(u64),
    /// A missing episode's subtitles (in a language) checked or not
    HuntSubtitles((u64, u32, u32), String, bool),
    /// Another release chosen for a missing episode (its title): for that one alone
    HuntPick((u64, u32, u32), String),
    /// A group chosen for a season: its release of each missing episode (those it has)
    HuntPickAll(Vec<((u64, u32, u32), String)>),
    /// Download the missing episodes checked
    Download,
    /// Pause (true) or go on with these episodes' downloads
    DownloadPause(Vec<(u64, u32, u32)>, bool),
    /// Watching the library for new episodes, on or off
    WatchNew(bool),
    /// These downloads' seasons to go first (the line theirs first)
    DownloadFirst(Vec<(u64, u32, u32)>),
    /// Cancel these episodes' downloads (what came of them goes)
    DownloadCancel(Vec<(u64, u32, u32)>),
    /// Failed downloads of these episodes tried again
    DownloadRetry(Vec<(u64, u32, u32)>),
    /// What the downloading process says of its jobs (None: it does not run)
    AgentState(Slot<Option<Vec<episodist::queue::JobState>>>),
    /// Sending to the downloading process failed (why)
    AgentFailed(String),
    Network(Option<bool>, u16, String),
    RouterPage(Option<String>),
    NetworkWarningOff(bool),
    /// A .torrent dropped, a magnet link dropped or pasted: downloaded into the library
    TorrentGiven(Given),
    /// A given torrent's files (by its id), or why they cannot be read
    TorrentFiles(PathBuf, Slot<Result<(Vec<(String, i64)>, Option<String>), String>>),
    /// A given torrent taken away (still being read, or failed)
    TorrentForget(PathBuf),
    /// The phone app: on or off; pair one (a code to show, or why not); forget one; the firewall
    /// told, allowed
    RemoteOn(bool),
    RemotePair,
    RemotePaired(Slot<Result<String, String>>),
    RemoteForget(String),
    FirewallOpen(Option<bool>),
    FirewallAllow,
    /// A show's episodes aired so far (by season)
    Aired(u64, Slot<HashMap<u32, Vec<u32>>>),
    /// Files and folders pasted (copied in Explorer): as if dropped
    PasteFiles(Vec<PathBuf>),
    /// ⤓'s menu: a .torrent to pick; the clipboard's magnet link
    TorrentPick,
    TorrentPaste,
    /// A show's downloads opened in the window (its id); its show and folders, found
    DownloadsOpen(u64),
    DownloadsOpened(Slot<(episodist::tvmaze::Show, Vec<PathBuf>)>),
    FetchDone,
    CheckFetch(PathBuf, &'static str, bool),
    FetchStop,
    FetchAll,
    // the videos' insides read (subtitles in them): counted again
    /// The subtitle tracks read from the videos' headers (to tell whether subtitles are inside)
    HeaderTracks(Slot<Vec<(PathBuf, Vec<episodist::sync::Track>)>>),
    /// The subtitle languages read from the videos' headers (subtitles not looked for)
    Headers(Slot<Vec<(PathBuf, Vec<String>)>>),
    // Settings: a subtitle language on or off; the titulky.com login: name, password, log in,
    // logged in (as whom, or why not), log out
    SubtitleLanguage(&'static str, bool),
    // a site's login ("titulky.com", "opensubtitles.com")
    LoginUser(&'static str, String),
    LoginPassword(&'static str, String),
    Login(&'static str),
    LoggedIn(&'static str, Slot<Result<String, String>>),
    Logout(&'static str),
    // OpenSubtitles' key for this app (when not built in)
    OpenSubtitlesKey(String),
    SettingsClosed,
    Language(Option<usize>),
    GenericTitles(bool),
    // files or folders dropped on the window
    Dropped(DroppedData),
    // ask TVmaze again
    Refresh,
    // pick folders with the system's dialog
    Browse,
    // the window got wider or narrower
    Size(f64, f64),
    // empty the list
    Clear,
    // give the files of the last renaming their names back
    Undo,
    // planning: folders done, of all, the show now
    Progress(usize, usize, String),
    // show or hide the files of a section that are named right
    Toggle(usize),
    // fold or unfold a show with several seasons
    ToggleShow(String),
    // the list of shows to pick, above the table: one box each, the candidates shown on
    // entering it, typing searches TVmaze
    PickFocus(usize),
    /// The pick box lost the focus, or the window was clicked outside it: its list closes
    PickBlur(usize),
    PickBlurNow(usize),
    PickDismiss,
    PickLeave,
    /// Nothing to do (an event that does not matter)
    Nothing,
    PickText(usize, String),
    PickSearch(usize, String),
    PickResults(usize, String, Slot<Result<Vec<Show>, String>>),
    PickChosen(usize, String),
}

struct RenameWindow {
    engine: Option<Arc<Engine>>,
    /// The files and folders in the window: from the command line, then dropped on it
    paths: Vec<PathBuf>,
    /// Unchecked by hand before files were dropped, to stay unchecked after the new plan
    unchecked: Vec<PathBuf>,
    /// Subtitles in other languages checked by hand (else left unchecked, see Settings)
    others_on: HashSet<PathBuf>,
    /// Whether downloads start after logging in (the Task Scheduler's task; read when Settings open)
    autostart: bool,
    /// Prowlarr on this computer (found by itself): the torrent features are on by default then
    prowlarr_here: bool,
    /// What Prowlarr is like (Settings): found or not, how many sources it has
    prowlarr_state: Option<String>,
    /// The router's settings page, when it answers (found when Settings open)
    router_page: Option<String>,
    /// The phones: the code shown to pair one, the phones paired, whether the firewall lets them in
    pairing: Option<String>,
    devices: Vec<episodist::remote::Device>,
    firewall_open: Option<bool>,
    /// The torrents given (by their root "torrent:<id>"), planned as folders
    torrents: HashMap<PathBuf, TorrentSource>,
    /// The episodes aired so far by show and season (TVmaze; an empty map: being asked)
    aired: HashMap<u64, HashMap<u32, Vec<u32>>>,
    /// The "Download a show" dialog (when open)
    new_show: Option<NewShow>,
    /// Settings' boxes of groups preferred and left out, as typed
    /// The box to add a subtitle language (Settings): focused, its text
    lang_focus: bool,
    lang_text: String,
    /// Files given by name that are no video or subtitles: listed, not renamed
    ignored: Vec<episodist::plan::Ignored>,
    /// Next load asks TVmaze again instead of the answers kept from earlier runs
    refresh: bool,
    /// F5: the sites are asked again for the episodes nothing was found for (lists older than an hour)
    look_again: bool,
    /// A show's ⟳ (IMDb ids): asked again for its episodes (lists older than 10 minutes)
    look_again_shows: std::collections::HashSet<String>,
    /// A show's ⟳ (TVmaze ids): its episodes asked for again too
    refresh_shows: Vec<u64>,
    /// Sections whose files already named right are shown
    open: HashMap<usize, bool>,
    /// Where the renamings are kept for undo
    history: Option<PathBuf>,
    /// Files in the last renaming (to offer undoing it), 0: nothing to undo
    last_renamed: usize,
    /// "Renamed 124 files." / "124 files have their names back."
    notice: Option<String>,
    /// The box of the list of shows to pick that has the focus, what is typed in it, and what
    /// TVmaze found for that
    pick_focus: Option<usize>,
    pick_text: String,
    pick_found: Vec<Show>,
    /// Waiting a moment after typing before asking TVmaze
    pick_timer: Option<ComponentTimer>,
    /// The search on TVmaze for what is typed in it (its own: the planning's task goes on)
    pick_task: Option<ComponentTask>,
    /// The name format's box: the focus goes there when a click elsewhere closes a show's list
    /// (so the next click in the pick box opens it again)
    format_ref: ElementRef<ComboBox>,
    /// The sections shown first: the shows that needed picking when the folders were read (they
    /// stay on top once picked, until the folders are read again: nothing jumps)
    on_top: Vec<usize>,
    /// The folders were read anew: the next plan says which shows go on top
    fresh: bool,
    /// Waiting a moment after typing an own format before using it
    custom_timer: Option<ComponentTimer>,
    /// The format before typing an own one (Esc goes back to it)
    custom_before: String,
    /// Whether the context menu entry is there (None: not known yet)
    menu: Option<bool>,
    /// Adding or taking out the context menu entry
    menu_busy: bool,
    /// Whether peers can reach the downloads (see queue::network): asked when the window hears
    /// from the downloader, a while apart
    network: Option<(Option<bool>, u16, String)>,
    network_asked: Option<std::time::Instant>,

    /// The settings dialog is open
    settings: bool,
    /// The downloads' history shown (its dialog open): what the downloading process keeps
    downloads_history: Option<Vec<episodist::queue::Finished>>,
    /// Bytes in the cache folder (counted when Settings open)
    cache_size: u64,
    /// Settings' tab shown
    settings_tab: usize,
    /// The titulky.com login: as typed; logging in; who is logged in (kept), why not
    /// The sites' logins in Settings, by site
    logins: HashMap<&'static str, Login>,
    /// Subtitles looked for on titulky.com, by video and language; those unchecked by hand
    fetched: HashMap<(PathBuf, &'static str), Fetch>,
    fetch_unchecked: std::collections::HashSet<(PathBuf, &'static str)>,
    fetch_task: Option<ComponentTask>,
    /// The seasons whose missing episodes are looked for (by show id and season)
    hunts: HashMap<(u64, u32), SeasonSearch>,
    hunt_tasks: Vec<ComponentTask>,
    /// Missing episodes (show, season, episode) checked to be downloaded
    hunt_on: HashSet<(u64, u32, u32)>,
    /// Subtitles of missing episodes unchecked (episode, language): the others come with them
    hunt_subs_off: HashSet<((u64, u32, u32), String)>,
    /// The release chosen by hand for a missing episode (its title)
    hunt_pick: HashMap<(u64, u32, u32), String>,
    /// How downloads go (by episode)
    downloads: HashMap<(u64, u32, u32), Downloading>,
    /// Asks the downloading process how its jobs go, every second
    agent_watch: Option<ComponentTask>,
    /// Shows' names by id, of the downloads (for their bars)
    job_shows: HashMap<u64, String>,
    /// Episodes whose downloads are paused
    download_paused: HashSet<(u64, u32, u32)>,
    /// The seasons downloading (show's id, season) in the agent's order: who goes first
    download_order: Vec<(u64, u32)>,
    /// Season folders opened from a downloads' bar, and their show (their section is there
    /// before any episode is)
    download_dirs: HashMap<PathBuf, episodist::tvmaze::Show>,
    /// What each episode being downloaded is: the release taken, where it goes (without the
    /// extension)
    download_info: HashMap<(u64, u32, u32), (String, PathBuf)>,
    /// The file in its torrent each episode sent to download is (shown on its row, rather than
    /// the release's name)
    download_names: HashMap<(u64, u32, u32), String>,
    /// Episodes being downloaded seen in this window (their end reads the folders again)
    downloading_here: HashSet<(u64, u32, u32)>,
    fetch_stop: Arc<std::sync::atomic::AtomicBool>,
    fetch_total: usize,
    /// Also for the episodes that stay as they are (asked for); how many of those lack subtitles
    fetch_all: bool,
    fetch_others: usize,
    /// Reading what subtitles the videos have inside (to count the episodes lacking them)
    inspect_task: Option<ComponentTask>,
    /// Videos read for that (one that cannot be read has none inside: not read again)
    inspected: std::collections::HashSet<PathBuf>,
    /// The subtitle tracks the videos' headers say they have
    header_tracks: HashMap<PathBuf, Vec<episodist::sync::Track>>,
    /// With subtitles not looked for: the languages the videos' headers say their subtitles are in
    header_languages: HashMap<PathBuf, Vec<String>>,
    header_task: Option<ComponentTask>,
    /// Files renamed or moved in this window: where they are now (results of searches and
    /// checks started before arrive under the old names)
    moved_to: HashMap<PathBuf, PathBuf>,
    /// Renaming / moving (or undoing) in the background
    moving: bool,
    /// Renaming, moving or undoing in the background (its own: planning must not drop it)
    move_task: Option<ComponentTask>,
    /// The files being moved now (to tell what is on its way where)
    moving_ops: Vec<(PathBuf, PathBuf)>,
    /// Subtitles saved while files are being moved (their own slot)
    save_task: Option<ComponentTask>,
    /// Subtitles being moved whose timing is to be fixed once they are in their place
    retime_after_move: bool,
    /// Marks to give subtitles saved during a move once the videos are in place: the
    /// subtitles, their video there, fitting it, the timing source for it
    pending_marks: Vec<(PathBuf, PathBuf, bool, bool)>,
    /// The renaming being undone (its files are shown where they come back)
    undoing: Option<episodist::history::Batch>,
    /// Asking Windows whether the menu entry is there, or adding / taking it out
    menu_task: Option<ComponentTask>,
    /// Planning: folders done, of all, the show now
    progress: Option<(usize, usize, String)>,
    config: Config,
    config_path: PathBuf,
    plans: Vec<GroupPlan>,
    chosen: HashMap<String, Show>,
    template: String,
    formats: Vec<String>,
    remove_language: bool,
    loading: bool,
    error: Option<String>,
    /// A note that is no error (a folder with nothing to rename)
    info: Option<String>,
    /// The show whose name is replaced by a box to pick another one ("Change…")
    changing: Option<usize>,
    /// The window's width: narrow, the buttons show only their icons
    width: f64,
    /// … and height (Settings scroll within it)
    height: f64,
    /// The window keeps a smallest size (set up once it exists)
    minimum_set: bool,
    /// Shows with several seasons folded by hand
    show_open: HashMap<String, bool>,
    pending: Vec<Ambiguous>,
    custom: Option<String>,
    task: Option<ComponentTask>,
    /// Subtitles' timing, by file, and the tolerance it was checked with
    timing: HashMap<PathBuf, Timing>,
    checked_with: i64,
    timing_task: Option<ComponentTask>,
    references: References,
    /// The check now: how many subtitles in all, since when, asked to stop
    timing_total: usize,
    timing_started: Option<std::time::Instant>,
    timing_stop: Arc<std::sync::atomic::AtomicBool>,
    /// Also the subtitles that stay as they are (asked for with "Check the others too")
    timing_all: bool,
    /// Subtitles whose timing was asked for by hand (the right button): checked also with the
    /// automatic check off
    timing_asked: HashSet<PathBuf>,
}

impl RenameWindow {
    fn settings(&self) -> Settings {
        let mut ids: HashMap<String, u64> =
            self.config.shows.iter().map(|(k, v)| (k.clone(), v.id)).collect();
        ids.extend(self.chosen.iter().map(|(k, v)| (k.clone(), v.id)));
        Settings {
            template: self.template.clone(),
            windows_compatible: self.config.naming.windows_compatible,
            subtitle_language: if self.remove_language { SubtitleLanguage::Remove } else { SubtitleLanguage::Keep },
            languages: self.subtitle_languages(),
            keep_generic_titles: self.config.naming.keep_generic_titles,
            ignore_minor_differences: self.config.naming.ignore_minor_differences,
            ids,
            library: self.config.library.root.clone().map(|root| episodist::plan::Library {
                root,
                structure: self.config.library.structure.clone(),
                move_files: self.config.library.move_files,
            }),
            on_conflict: self.config.naming.on_conflict,
            opensubtitles_key: self.config.subtitles.opensubtitles_key.clone(),
            torrent_shows: self.torrents.iter().filter_map(|(r, t)| Some((r.clone(), t.show?))).collect(),
        }
    }

    /// Plan again in the background (TVmaze answers are cached, so this is quick after the first time).
    /// "Loading 37 / 84: Severance" with a bar.
    fn progress_view(&self) -> Vec<View> {
        let (bar, text) = match &self.progress {
            Some((done, total, name)) if *total > 1 => (
                ProgressBar::new().maximum(*total as f64).value(*done as f64),
                format!("{} {} / {total}: {name}", tr("Načítání z TVmaze", "Loading from TVmaze"), done + 1),
            ),
            Some((_, _, name)) => {
                (ProgressBar::new().is_indeterminate(true), format!("{} {name}…", tr("Načítání z TVmaze", "Loading from TVmaze")))
            }
            None => (ProgressBar::new().is_indeterminate(true), tr("Načítání z TVmaze…", "Loading from TVmaze…").to_string()),
        };
        vec![
            bar.into(),
            TextBlock::new()
                .text(text)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .horizontal_alignment(HorizontalAlignment::Center)
                .into(),
        ]
    }

    /// The files unchecked by hand, to keep them so through a new plan.
    fn unchecked_now(&self) -> Vec<PathBuf> {
        // only rows with something to do and their checkbox cleared: one named right (a green
        // tick, nothing to check) is checked when it has something to do after all (it is to be
        // moved into the library)
        self.plans
            .iter()
            .flat_map(|p| &p.items)
            .flat_map(|i| {
                let changes = matches!(&i.action, Action::Rename(dst) if *dst != i.src);
                let video = (changes && !i.checked).then(|| i.src.clone());
                let subs = i.companions.iter().filter(|c| !c.checked && c.from != c.to).map(|c| c.from.clone());
                video.into_iter().chain(subs)
            })
            .collect()
    }

    /// Finds the episodes in `paths` (grouped by folder and show) and plans them.
    fn load(&mut self, context: &ComponentContext<Self>) {
        // while files are being moved: read when it is done (it reads the folders anew then)
        if self.moving {
            return;
        }
        self.fresh = true;
        self.error = None;
        // nothing given yet: the window waits for folders
        if self.paths.is_empty() {
            self.engine = None;
            self.plans.clear();
            return;
        }
        self.open.clear();
        let rules = Rules::new(&self.config.advanced.episode_patterns, &self.config.folders.season_patterns);
        match rules.map_err(|e| e.to_string()).and_then(|r| {
            collect(&self.paths, &r).map(|(g, ignored)| (r, g, ignored)).map_err(|e| format!("{e:#}"))
        }) {
            Ok((_, groups, ignored)) if groups.is_empty() && ignored.is_empty() => {
                self.engine = None;
                self.plans.clear();
                // folders being downloaded into, no episode there yet: their sections, no note
                self.add_download_sections();
                if !self.plans.is_empty() {
                    self.error = None;
                    self.info = None;
                    return;
                }
                // (not an error: a folder of something else; said as a note)
                self.error = None;
                self.info = Some(match self.paths.as_slice() {
                    [one] => {
                        let name = one.file_name().map_or_else(|| one.display().to_string(), |n| n.to_string_lossy().into_owned());
                        if czech() { format!("Ve složce „{name}“ nejsou žádné díly ani titulky.") } else { format!("There are no episodes or subtitles in “{name}”.") }
                    }
                    more => {
                        if czech() { format!("V otevřených složkách ({}) nejsou žádné díly ani titulky.", more.len()) } else { format!("There are no episodes or subtitles in the {} folders opened.", more.len()) }
                    }
                });
            }
            Ok((rules, groups, ignored)) => {
                self.info = None;
                self.ignored = ignored;
                let client = episodist::tvmaze::new_client(std::mem::take(&mut self.refresh)).refresh_shows(std::mem::take(&mut self.refresh_shows));
                self.engine = Some(Arc::new(Engine { client, rules, groups }));
                self.replan(context);
            }
            Err(e) => self.error = Some(note_text(&e)),
        }
    }

    fn replan(&mut self, context: &ComponentContext<Self>) {
        // while files are being moved: planned again when it is done (it reads the folders anew)
        if self.moving {
            return;
        }
        let Some(engine) = self.engine.clone() else { return };
        let settings = self.settings();
        self.loading = true;
        self.progress = None;
        let report = context.completion();
        self.task = Some(context.spawn_background(move |_| {
            // tell the window how far it is, but not for every folder of a show already fetched
            let last = Mutex::new(String::new());
            let progress = |done: usize, total: usize, name: &str| {
                let mut last = last.lock().unwrap();
                if *last != name || done % 10 == 0 {
                    *last = name.to_string();
                    let _ = report.clone().complete(Msg::Progress(done, total, name.to_string()));
                }
            };
            let plans = plan_all(&engine, &settings, &progress);
            // the subtitles' languages, those not in their names read here (not in the window)
            if let Ok(plans) = &plans {
                for c in plans.plans.iter().flat_map(|p| &p.items).flat_map(|i| &i.companions) {
                    let _ = episodist::subtitles::subtitle_language(&c.from);
                }
            }
            Msg::Planned(Arc::new(Mutex::new(Some(plans))))
        }));
    }

    fn all_formats(config: &Config) -> Vec<String> {
        let mut v: Vec<String> = PRESETS.iter().map(|(_, t)| t.to_string()).collect();
        for t in &config.naming.custom_templates {
            if !v.contains(t) {
                v.push(t.clone());
            }
        }
        if !v.contains(&config.naming.template) {
            v.push(config.naming.template.clone());
        }
        v
    }

    /// The new name, and the folder in front of it when the file moves: the folder within the
    /// library ("Nocturne\\Season 1\\"), or the whole folder outside it.
    fn new_label(&self, from: &Path, to: &Path) -> (String, String) {
        let name = file_name(to);
        // the same folder, or one above (subtitles from "Subs\\" going next to their video,
        // shown under it): the name alone (the whole path in the tooltip)
        let into_library = |t: &Path| self.config.library.root.as_deref().is_some_and(|r| t.starts_with(r));
        if from.parent() == to.parent() || to.parent().is_some_and(|t| !into_library(t) && from.parent().is_some_and(|f| f.starts_with(t))) {
            return (String::new(), name);
        }
        let dir = to.parent().unwrap_or(Path::new(""));
        let folder = match self.config.library.root.as_deref().and_then(|root| dir.strip_prefix(root).ok()) {
            Some(inside) => inside.display().to_string(),
            None => dir.display().to_string(),
        };
        (format!("{folder}\\"), name)
    }

    /// How a format looks on the first episode of the list.
    fn example(&self, template: &str) -> String {
        let (show, year, ep) = self
            .plans
            .iter()
            .find_map(|p| {
                let ep = p
                    .items
                    .iter()
                    .filter(|i| matches!(i.action, Action::Rename(_)))
                    .chain(&p.items)
                    .filter_map(|i| i.episode.clone())
                    // an episode with a title shows the format best; of those the first (not the
                    // one the files happened to come in first: Explorer gives the clicked one first)
                    .min_by_key(|e| (e.title.is_empty(), e.season, e.episodes.first().copied().unwrap_or(0)))?;
                let show = p.show.as_ref()?;
                Some((show.name.clone(), show.year(), ep))
            })
            .unwrap_or_else(|| {
                let ep = episodist::plan::EpisodeInfo {
                    season: 1,
                    episodes: vec![5],
                    title: "Solitude".into(),
                    airdate: None,
                };
                ("Nocturne".into(), Some(2026), ep)
            });
        let vars = Vars {
            show: &show,
            year,
            season: ep.season,
            episodes: &ep.episodes,
            title: &ep.title,
            airdate: ep.airdate.as_deref(),
            release: "1080p.WEB.H264-CAKES",
        };
        render(template, &vars, self.config.naming.windows_compatible).unwrap_or_else(|e| e)
    }

    fn has_language_codes(&self) -> bool {
        let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let in_groups = self.engine.as_ref().is_some_and(|e| {
            e.groups
                .iter()
                .flat_map(|g| &g.files)
                .any(|(p, k)| *k == MediaKind::Subtitle && has_language_code(&stem(p)))
        });
        let companions = self
            .plans
            .iter()
            .flat_map(|p| &p.items)
            .flat_map(|i| &i.companions)
            .any(|c| has_language_code(&stem(&c.from)));
        in_groups || companions
    }

    /// State of the "all" checkbox: everything, nothing, or some (None) of the rows that rename something.
    /// Checked state of everything (`group` None) or of one show's section.
    /// Checked state of everything (None) or of some folders.
    fn all_checked(&self, groups: Option<&[usize]>) -> Option<bool> {
        let mut states = Vec::new();
        // the subtitles found to save too
        for g in (0..self.plans.len()).filter(|g| groups.is_none_or(|x| x.contains(g))) {
            states.extend(self.found_in(g).iter().map(|k| !self.fetch_unchecked.contains(k)));
        }
        let plans = self.plans.iter().enumerate().filter(|(g, _)| groups.is_none_or(|x| x.contains(g)));
        // "all" leaves out the episodes that have no title yet: those are checked one by one
        for item in plans.flat_map(|(_, p)| &p.items).filter(|i| !i.waiting && !copy_done(i)) {
            if let Action::Rename(dst) = &item.action {
                if *dst != item.src {
                    states.push(item.checked);
                }
                states.extend(item.companions.iter().filter(|c| c.from != c.to).map(|c| c.checked));
            }
        }
        if states.iter().all(|s| *s) && !states.is_empty() {
            Some(true)
        } else if states.iter().all(|s| !*s) {
            Some(false)
        } else {
            None
        }
    }

    fn counts(&self) -> (usize, usize, usize) {
        let items = || self.plans.iter().flat_map(|p| &p.items).filter(|i| !episodist::plan::is_virtual(&i.src));
        let renamed = |i: &&episodist::plan::Item| matches!(&i.action, Action::Rename(d) if *d != i.src);
        let rename = items().filter(|i| i.checked && renamed(i)).count()
            + items()
                .filter(|i| matches!(i.action, Action::Rename(_)))
                .flat_map(|i| &i.companions)
                .filter(|c| c.checked && c.from != c.to)
                .count();
        let ok = items().filter(|i| matches!(i.action, Action::Unchanged)).count();
        let skipped = items().filter(|i| matches!(i.action, Action::Skip(_))).count()
            + items().filter(|i| !i.checked && matches!(i.action, Action::Rename(_))).count()
            + self.ignored.len();
        (rename, ok, skipped)
    }

    /// Checks the timing of the subtitles next to the videos in the background (each video is read
    /// once, then kept); results come one by one.
    fn start_timing(&mut self, context: &ComponentContext<Self>) {
        if !self.config.timing.check && self.timing_asked.is_empty() {
            self.timing_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            self.timing.clear();
            self.timing_all = false;
            return;
        }
        let mut todo = Vec::new();
        for item in self.plans.iter().flat_map(|p| &p.items) {
            if !matches!(item.action, Action::Rename(_) | Action::Unchanged) || !is_video(&item.src) || copy_done(item) || episodist::plan::is_virtual(&item.src) {
                continue;
            }
            // the subtitles being renamed or moved; the others only when asked for, unless known
            // to fit already (that is quick to tell)
            for c in &item.companions {
                if self.timing.contains_key(&c.from) {
                    continue;
                }
                let asked = self.timing_asked.contains(&c.from);
                // the automatic check off: only those asked for by hand
                if !self.config.timing.check && !asked {
                    continue;
                }
                if asked || self.timing_all || c.from != c.to {
                    todo.push((c.from.clone(), item.src.clone()));
                } else if episodist::sync::known_to_fit(&c.from, &item.src, self.config.timing.tolerance_ms) {
                    self.timing.insert(c.from.clone(), Timing::Fine);
                }
            }
        }
        if todo.is_empty() {
            return;
        }
        if self.timing_task.is_some() {
            // one check at a time: the new ones are added when it is done
            return;
        }
        // a video's subtitles one after another (the video is read once)
        todo.sort_by(|a, b| a.1.cmp(&b.1));
        for (sub, _) in &todo {
            self.timing.insert(sub.clone(), Timing::Checking);
        }
        let tolerance = self.config.timing.tolerance_ms;
        self.checked_with = tolerance;
        self.timing_total = todo.len();
        self.timing_started = Some(std::time::Instant::now());
        self.timing_stop = Arc::default();
        let stop = self.timing_stop.clone();
        let references = self.references.clone();
        let sources = self.sources();
        let report = context.completion();
        self.timing_task = Some(context.spawn_background(move |_| {
            let tell = |sub: PathBuf, t: Timing| {
                let _ = report.clone().complete(Msg::Timed(Arc::new(Mutex::new(Some((sub, t))))));
            };
            check_timing(todo, tolerance, &sources, &references, &stop, &tell);
            Msg::TimingDone
        }));
    }

    /// Looks on titulky.com for subtitles the episodes lack (in the languages wanted), in the
    /// background; results come one by one.
    fn start_fetch(&mut self, context: &ComponentContext<Self>) {
        if !self.config.subtitles.download {
            self.fetch_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            self.fetched.clear();
            self.fetch_all = false;
            self.fetch_others = 0;
            return;
        }
        if self.fetch_task.is_some() {
            return;
        }
        let languages: Vec<&'static str> =
            self.subtitle_languages().iter().filter_map(|l| SUBTITLE_LANGUAGES.iter().map(|(c, _, _)| *c).find(|c| c == l)).collect();
        let mut wanted = Vec::new();
        let mut unknown: Vec<PathBuf> = Vec::new();
        let mut headers: Vec<PathBuf> = Vec::new();
        let mut inside = Vec::new();
        for plan in &self.plans {
            let Some(imdb) = plan.show.as_ref().and_then(|s| s.externals.imdb.clone()) else { continue };
            for item in &plan.items {
                if !matches!(item.action, Action::Rename(_) | Action::Unchanged) || !is_video(&item.src) || copy_done(item) || episodist::plan::is_virtual(&item.src) {
                    continue;
                }
                let Some(ep) = &item.episode else { continue };
                for &language in &languages {
                    let key = (item.src.clone(), language);
                    if self.fetched.contains_key(&key) || episodist::subtitles::has_subtitles(&item.src, language) {
                        continue;
                    }
                    // inside the video? Its header says it (quick, read first in the background);
                    // a track that says no language is told only by its text: then the whole video
                    // is read (slow, once; remembered)
                    let full = episodist::sync::embedded_known(&item.src);
                    let tracks = full.as_ref().map(|e| e.tracks.clone()).or_else(|| self.header_tracks.get(&item.src).cloned());
                    match tracks {
                        Some(tracks) if episodist::subtitles::inside_has(&episodist::sync::Embedded { reference: None, tracks: tracks.clone() }, language, self.config.subtitles.inside) => {
                            // kept, so the window knows without reading again
                            inside.push(key);
                            continue;
                        }
                        Some(tracks)
                            if full.is_none()
                                && self.config.subtitles.inside != episodist::config::Inside::Never
                                && !self.inspected.contains(&item.src)
                                && tracks.iter().any(|t| t.text && !t.forced && t.language.is_none()) =>
                        {
                            unknown.push(item.src.clone());
                            continue;
                        }
                        Some(_) => {}
                        None => {
                            headers.push(item.src.clone());
                            continue;
                        }
                    }
                    let kept = episodist::subtitles::lists_kept(ep.airdate.as_deref());
                    wanted.push(Wanted { video: item.src.clone(), imdb: imdb.clone(), season: ep.season, episode: ep.episodes[0], language, kept: (kept, kept) });
                }
            }
        }
        for key in inside {
            self.fetched.insert(key, Fetch::Inside);
        }
        // videos whose header is not read yet: read (quick), then counted again
        headers.sort();
        headers.dedup();
        if !headers.is_empty() {
            if self.inspect_task.is_some() {
                return;
            }
            self.inspect_task = Some(context.spawn_background(move |_| {
                let queue = Mutex::new(headers.into_iter());
                let found = Mutex::new(Vec::new());
                std::thread::scope(|scope| {
                    for _ in 0..4 {
                        scope.spawn(|| {
                            loop {
                                let next = queue.lock().unwrap().next();
                                let Some(video) = next else { return };
                                let tracks = episodist::sync::header_tracks(&video);
                                found.lock().unwrap().push((video, tracks));
                            }
                        });
                    }
                });
                Msg::HeaderTracks(Arc::new(Mutex::new(Some(found.into_inner().unwrap()))))
            }));
            return;
        }
        // videos with a track that says no language: read whole, then counted again; nothing
        // is looked for before all are known (else a big library would start on its first few)
        unknown.sort();
        unknown.dedup();
        if !unknown.is_empty() {
            if self.inspect_task.is_some() {
                return;
            }
            self.inspected.extend(unknown.iter().cloned());
            // their language from a few lines at the start (the whole video only for timing)
            self.inspect_task = Some(context.spawn_background(move |_| {
                let queue = Mutex::new(unknown.into_iter());
                let found = Mutex::new(Vec::new());
                std::thread::scope(|scope| {
                    for _ in 0..4 {
                        scope.spawn(|| {
                            loop {
                                let next = queue.lock().unwrap().next();
                                let Some(video) = next else { return };
                                let tracks = episodist::sync::quick_tracks(&video);
                                found.lock().unwrap().push((video, tracks));
                            }
                        });
                    }
                });
                Msg::HeaderTracks(Arc::new(Mutex::new(Some(found.into_inner().unwrap()))))
            }));
            return;
        }
        // many episodes (a whole library): looked for only when asked ("Find")
        self.fetch_others = 0;
        if wanted.len() > AUTO_FETCH && !self.fetch_all {
            self.fetch_others = wanted.len();
            return;
        }
        if wanted.is_empty() {
            return;
        }
        for w in &wanted {
            self.fetched.insert((w.video.clone(), w.language), Fetch::Searching);
        }
        self.fetch_total = wanted.len();
        self.fetch_stop = Arc::default();
        let stop = self.fetch_stop.clone();
        let tolerance = self.config.timing.tolerance_ms;
        let opensubtitles_key = self.config.subtitles.opensubtitles_key.clone();
        let inside = self.config.subtitles.inside;
        // a season's list (titulky.com): as fresh as its newest episode needs; asked again by hand:
        // fresher still
        let shows = std::mem::take(&mut self.look_again_shows);
        let all = std::mem::take(&mut self.look_again);
        let mut season_kept: HashMap<(String, u32), std::time::Duration> = HashMap::new();
        for w in &wanted {
            let k = season_kept.entry((w.imdb.clone(), w.season)).or_insert(w.kept.1);
            *k = (*k).min(w.kept.1);
        }
        for w in &mut wanted {
            let by_hand = if shows.contains(&w.imdb) {
                Some(episodist::subtitles::LOOK_AGAIN_SHOW)
            } else {
                all.then_some(episodist::subtitles::LOOK_AGAIN_ALL)
            };
            let season = season_kept[&(w.imdb.clone(), w.season)];
            w.kept = match by_hand {
                Some(h) => (season.min(h), w.kept.1.min(h)),
                None => (season, w.kept.1),
            };
        }
        let sources = self.sources();
        let report = context.completion();
        self.fetch_task = Some(context.spawn_background(move |_| {
            let tell = |video: PathBuf, language: &'static str, f: Fetch| {
                let _ = report.clone().complete(Msg::Fetched(Arc::new(Mutex::new(Some((video, language, f))))));
            };
            fetch_subtitles(wanted, sources, inside, &opensubtitles_key, tolerance, &stop, &tell);
            Msg::FetchDone
        }));
    }

    /// Where found subtitles go: next to the video (as it is named now) ("05 - Title.cs.srt"; without the
    /// language code when codes are removed and only one language is wanted).
    fn fetch_target(&self, item: &episodist::plan::Item, language: &str, ext: &str) -> Option<PathBuf> {
        // saved next to the video as it is now; renaming it later takes them along
        let video = item.src.clone();
        let stem = video.file_stem()?.to_string_lossy().into_owned();
        // without a code: the most wanted language this episode will have (its subtitles there,
        // and those found to be saved now)
        let mut present: Vec<String> = item.companions.iter().filter_map(|c| episodist::subtitles::subtitle_language(&c.from)).collect();
        for (code, _, _) in SUBTITLE_LANGUAGES {
            let key = (item.src.clone(), *code);
            if matches!(self.fetched.get(&key), Some(Fetch::Found { .. })) && !self.fetch_unchecked.contains(&key) {
                present.push(code.to_string());
            }
        }
        let best = episodist::subtitles::best_language(&present, &self.subtitle_languages());
        let name = if self.remove_language && best.as_deref() == Some(language) {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}.{language}.{ext}")
        };
        Some(video.with_file_name(name))
    }

    /// The name found subtitles end up with: next to the video's new name when it is checked to
    /// be renamed (saved next to it as it is now, they are renamed along with it).
    fn fetch_shown(&self, item: &episodist::plan::Item, language: &str, ext: &str) -> Option<PathBuf> {
        let now = self.fetch_target(item, language, ext)?;
        match &item.action {
            Action::Rename(dst) if item.checked && *dst != item.src => {
                let (old, new) = (item.src.file_stem()?.to_string_lossy().into_owned(), dst.file_stem()?.to_string_lossy().into_owned());
                let rest = file_name(&now).strip_prefix(&old)?.to_string();
                Some(dst.with_file_name(format!("{new}{rest}")))
            }
            _ => Some(now),
        }
    }

    /// Found subtitles to save (checked): where, and the file (with fixed timing when that is on).
    fn fetch_writes(&self) -> Vec<(PathBuf, Arc<Vec<u8>>, Option<PathBuf>, Option<PathBuf>, &'static str)> {
        self.fetch_writes_moving(&HashMap::new())
    }

    /// As `fetch_writes`; videos being moved (`moving`: where they go) get theirs next to where
    /// they go, by their new names.
    fn fetch_writes_moving(&self, moving: &HashMap<PathBuf, PathBuf>) -> Vec<(PathBuf, Arc<Vec<u8>>, Option<PathBuf>, Option<PathBuf>, &'static str)> {
        if !self.config.subtitles.download {
            return Vec::new();
        }
        let mut out = Vec::new();
        for item in self.plans.iter().flat_map(|p| &p.items).filter(|i| !copy_done(i)) {
            for (code, _, _) in SUBTITLE_LANGUAGES {
                let key = (item.src.clone(), *code);
                let going = moving.get(&item.src);
                if let Some(Fetch::Found { bytes, fixed, ext, level, made_for, .. }) = self.fetched.get(&key)
                    && !self.fetch_unchecked.contains(&key)
                    && let Some(to) = if going.is_some() { self.fetch_shown(item, code, ext) } else { self.fetch_target(item, code, ext) }
                {
                    let video = going.cloned().unwrap_or_else(|| item.src.clone());
                    let (file, fits) = match fixed {
                        Some(f) if self.config.timing.check => (f.clone(), true),
                        _ => (bytes.clone(), *level == Level::Fine),
                    };
                    // fitting: the video it fits, to remember that; made for it as they are: a reference
                    let reference = (*made_for && fixed.is_none()).then(|| video.clone());
                    out.push((to, file, fits.then(|| video.clone()), reference, *code));
                }
            }
        }
        out
    }

    /// The ending of the subtitle files `item`'s timing comes from, as chosen for its season or
    /// else its show (None: the subtitles inside the video).
    fn source_of(&self, plan: &GroupPlan, item: &episodist::plan::Item) -> Option<String> {
        let show = plan.show.as_ref()?.id;
        let sources = &self.config.timing.sources;
        item.episode
            .as_ref()
            .and_then(|e| sources.get(&format!("{show}/{}", e.season)))
            .or_else(|| sources.get(&show.to_string()))
            .cloned()
    }

    /// Per video, the ending of the subtitle files its timing comes from (see `source_of`).
    fn sources(&self) -> Sources {
        let mut out = Sources::new();
        for p in &self.plans {
            for i in &p.items {
                if let Some(e) = self.source_of(p, i) {
                    out.insert(i.src.clone(), e);
                }
            }
        }
        out
    }

    /// Whether `sub` is where `item`'s timing comes from: marked so, or ending as chosen.
    fn is_source(&self, plan: &GroupPlan, item: &episodist::plan::Item, sub: &Path) -> bool {
        episodist::sync::is_reference(sub, &item.src)
            || self.source_of(plan, item).is_some_and(|e| subtitle_suffix(sub, &item.src).is_some_and(|s| s.eq_ignore_ascii_case(&e)))
    }

    /// The right button's menu of a show or season: the source of its episodes' timing, the
    /// subtitles inside the videos or the subtitle files next to them with one ending (".en.srt").
    /// The one in use ticked. None: no subtitle files there.
    /// `season`: the menu of one season (else of the whole show). Kept with the show (its TVmaze
    /// id), so subtitles added later count too.
    fn source_menu(&self, sections: &[usize], season: bool, folder: PathBuf, context: &ViewContext<Self>) -> Option<Menu> {
        let first = self.plans.get(*sections.first()?)?;
        // (no show known: the folder only)
        let only_folder = |folder: PathBuf| Some(Menu::new(vec![MenuItem::item("explorer", tr("Otevřít v Průzkumníku", "Open in Explorer"))], context.callback(move |_: Key| Msg::OpenFolder(folder.clone(), None))));
        let Some(show) = first.show.as_ref().map(|s| s.id) else { return only_folder(folder) };
        // the season's, when all its episodes are of one
        let mut seasons: Vec<u32> = sections.iter().flat_map(|&g| &self.plans[g].items).filter_map(|i| i.episode.as_ref().map(|e| e.season)).collect();
        seasons.sort_unstable();
        seasons.dedup();
        let key = match (season, seasons.as_slice()) {
            (true, [s]) => format!("{show}/{s}"),
            (true, _) => return only_folder(folder),
            (false, _) => show.to_string(),
        };
        // the endings of the subtitle files next to the videos; files marked one by one; those
        // whose timing can be checked (something to compare them with, not the source itself)
        let mut endings: Vec<String> = Vec::new();
        let mut marked: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut to_check: Vec<(PathBuf, PathBuf)> = Vec::new();
        for &g in sections {
            let plan = &self.plans[g];
            for i in plan.items.iter().filter(|i| is_video(&i.src)) {
                let can = self.has_source(plan, i);
                for c in &i.companions {
                    if can && !self.is_source(plan, i, &c.from) {
                        to_check.push((c.from.clone(), i.src.clone()));
                    }
                    if let Some(e) = source_ending(&c.from, &i.src)
                        && !endings.iter().any(|x| x.eq_ignore_ascii_case(&e))
                    {
                        endings.push(e);
                    }
                    // all of them: their marks go, and what was found of their timing too
                    marked.push((c.from.clone(), i.src.clone()));
                }
                // subtitles of the same episode in rows of their own (from a subfolder): their
                // endings by the video's name too
                let episode = i.episode.as_ref().map(|e| (e.season, e.episodes.clone()));
                for s in plan.items.iter().filter(|s| !is_video(&s.src) && episode.is_some() && s.episode.as_ref().map(|e| (e.season, e.episodes.clone())) == episode) {
                    if let Some(e) = source_ending(&s.src, &i.src)
                        && !endings.iter().any(|x| x.eq_ignore_ascii_case(&e))
                    {
                        endings.push(e);
                    }
                }
            }
        }
        // the one in use (also when no file has it here now)
        let current = self.config.timing.sources.get(&key).cloned();
        if let Some(c) = &current
            && !endings.iter().any(|x| x.eq_ignore_ascii_case(c))
        {
            endings.push(c.clone());
        }
        let sections_owned = sections.to_vec();
        // with a language code first (".cs.srt"), then without (".srt")
        endings.sort_by_key(|s| (s.matches('.').count() == 1, s.to_lowercase()));
        let tick = |label: String, on: bool| if on { format!("✓  {label}") } else { label };
        let mut items = vec![MenuItem::item(0usize, tick(tr("Titulky ve videu", "Subtitles inside the video").to_string(), current.is_none()))];
        for (n, e) in endings.iter().enumerate() {
            let label = if e.to_lowercase().ends_with(".idx") {
                // a VobSub: its index and pictures, one choice
                let lang = e[..e.len() - 4].trim_start_matches('.');
                if lang.is_empty() { "VobSub (.idx + .sub)".to_string() } else { format!("VobSub .{lang} (.idx + .sub)") }
            } else if e.matches('.').count() == 1 {
                format!("{} {e} ({})", tr("Titulky s příponou", "Subtitles ending in"), tr("bez kódu jazyka", "no language code"))
            } else {
                format!("{} {e}", tr("Titulky s příponou", "Subtitles ending in"))
            };
            let on = current.as_ref().is_some_and(|c| c.eq_ignore_ascii_case(e));
            items.push(MenuItem::item(n + 1, tick(label, on)));
        }
        let title = if season { tr("Zdroj časování série", "Timing source of the season") } else { tr("Zdroj časování", "Timing source") };
        let mut menu = vec![MenuItem::item("explorer", tr("Otevřít v Průzkumníku", "Open in Explorer"))];
        if self.torrents_on() && !self.nothing_missing(sections) {
            menu.push(MenuItem::item("find", tr("Najít chybějící díly", "Find missing episodes")));
        }
        // the seasons' downloads running or waiting
        let going: Vec<(u64, u32, u32)> = self.downloads.iter().filter(|(k, d)| k.0 == show && seasons.contains(&k.1) && d.is_running()).map(|(k, _)| *k).collect();
        let all_paused = !going.is_empty() && going.iter().all(|k| self.download_paused(*k));
        if !going.is_empty() {
            menu.push(if all_paused {
                MenuItem::item("resume", tr("Pokračovat ve stahování", "Go on downloading"))
            } else {
                MenuItem::item("pause", tr("Pozastavit stahování", "Pause the downloads"))
            });
            menu.push(MenuItem::item("first", tr("Stahovat jako první", "Download first")));
            menu.push(MenuItem::item("cancel", tr("Zrušit stahování", "Cancel the downloads")));
        }
        if !to_check.is_empty() {
            menu.push(MenuItem::item("check", tr("Ověřit časování", "Check the timing")));
        }
        if !endings.is_empty() {
            menu.push(MenuItem::submenu("source", title, items));
        }
        Some(Menu::new(menu, context.callback(move |k: Key| {
            if k == Key::from("explorer") {
                return Msg::OpenFolder(folder.clone(), None);
            }
            if k == Key::from("check") {
                return Msg::CheckTiming(to_check.clone(), false);
            }
            if k == Key::from("pause") || k == Key::from("resume") {
                return Msg::DownloadPause(going.clone(), k == Key::from("pause"));
            }
            if k == Key::from("cancel") {
                return Msg::DownloadCancel(going.clone());
            }
            if k == Key::from("first") {
                return Msg::DownloadFirst(going.clone());
            }
            if k == Key::from("find") {
                return Msg::FindMissing(sections_owned.clone());
            }
            let chosen = (1..=endings.len()).find(|n| k == Key::from(*n)).map(|n| endings[n - 1].clone());
            Msg::SourceRule(key.clone(), chosen, marked.clone())
        })))
    }

    /// ⤓ the release (group) the season's missing episodes are taken from, with ▾ choosing
    /// another for them all: in the season's header, when there is a choice for several.
    fn season_release(&self, show: u64, season: u32, context: &ViewContext<RenameWindow>) -> Option<View> {
        let hunt = self.hunts.get(&(show, season))?;
        let SeasonSearch::Done { missing, found, show: show_name, language, .. } = hunt else { return None };
        let numbers: Vec<u32> = missing.iter().map(|m| m.episode).collect();
        let ranked = episodist::release::ranked(&episodist::swarm::apply(found), show_name, language.as_deref(), season, &numbers, &search_prefs(&self.config.torrents.prefs, hunt));
        let groups = season_groups(&ranked, &numbers);
        let open: Vec<u32> = numbers.iter().copied().filter(|e| !self.downloads.contains_key(&(show, season, *e))).collect();
        if open.len() < 2 || groups.len() < 2 {
            return None;
        }
        // the group most episodes are taken from now
        let now_groups: Vec<Option<String>> = open
            .iter()
            .map(|&e| self.hunt_taken(hunt, (show, season, e)).and_then(|(r, _)| episodist::release::read(&r.title).group))
            .collect();
        let current = groups.iter().map(|(g, ..)| g.clone()).max_by_key(|g| now_groups.iter().filter(|x| x.as_deref() == Some(g.as_str())).count());
        let label = |(g, desc, n): &(String, String, usize)| format!("{g} ({desc}), {n} {} {}", tr("ze", "of"), episodes_of(numbers.len()));
        let shown = groups.iter().find(|x| Some(&x.0) == current.as_ref()).map(|(g, desc, _)| format!("{g} ({desc})")).unwrap_or_default();
        let items: Vec<MenuItem> = groups.iter().enumerate().map(|(i, x)| MenuItem::item(i, if Some(&x.0) == current.as_ref() { format!("✓  {}", label(x)) } else { label(x) })).collect();
        let picks: Vec<Vec<((u64, u32, u32), String)>> = groups
            .iter()
            .map(|(g, ..)| {
                open.iter()
                    .filter_map(|&e| {
                        let c = ranked.iter().find(|c| c.info.episodes.contains(&e) && c.info.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(g)))?;
                        Some(((show, season, e), c.release.title.clone()))
                    })
                    .collect()
            })
            .collect();
        let menu = Menu::new(items, context.callback(move |key: Key| match (0..picks.len()).find(|i| key == Key::from(*i)) {
            Some(i) => Msg::HuntPickAll(picks[i].clone()),
            None => Msg::Nothing,
        }));
        Some(
            Grid::new()
                .columns([GridLength::Auto, GridLength::Auto])
                .column_spacing(6.0)
                .margin(Thickness::new(16.0, 0.0, 0.0, 0.0))
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    glyph_text("\u{E896}", 12.0, Color::rgb(0x2E, 0x9E, 0x44).into()).vertical_alignment(VerticalAlignment::Center),
                    Border::new().grid_column(1).content(chooser(&shown, menu)),
                ))
                .tip(tr("Vydání chybějících dílů řady (u jednotlivých dílů lze zvolit jiné)", "The release of the season's missing episodes (each episode can take another)"))
                .into(),
        )
    }

    /// Whether an episode's download is paused (also one waiting for its turn).
    fn download_paused(&self, k: (u64, u32, u32)) -> bool {
        self.download_paused.contains(&k)
    }

    /// The release taken for a missing episode (chosen by hand, else by the preferences), and
    /// its doubts (none when chosen by hand: the user decided).
    fn hunt_taken(&self, hunt: &SeasonSearch, k: (u64, u32, u32)) -> Option<(episodist::prowlarr::Release, Vec<episodist::release::Doubt>)> {
        use episodist::release::Choice;
        let SeasonSearch::Done { found, choice, language, .. } = hunt else { return None };
        if let Some(t) = self.hunt_pick.get(&k) {
            return found.iter().find(|r| &r.title == t).map(|r| (r.clone(), Vec::new()));
        }
        let c = match choice {
            Choice::Picked { pack: Some(c), .. } => c.clone(),
            Choice::Picked { episodes, .. } => episodes.iter().find(|(n, _)| *n == k.2)?.1.clone(),
            Choice::Incomplete { .. } => return None,
        };
        let doubts = episodist::release::doubts_of(&c, &self.config.torrents.prefs, language.as_deref());
        Some((c.release, doubts))
    }

    /// The missing episodes checked to be downloaded, with their releases.
    fn downloads_wanted(&self) -> Vec<((u64, u32, u32), episodist::prowlarr::Release)> {
        let mut out: Vec<((u64, u32, u32), episodist::prowlarr::Release)> = self
            .hunt_on
            .iter()
            .filter(|k| !self.downloads.contains_key(k))
            .filter_map(|&k| Some((k, self.hunt_taken(self.hunts.get(&(k.0, k.1))?, k)?.0)))
            .collect();
        out.sort_by_key(|(k, _)| *k);
        out
    }

    /// Downloads the missing episodes checked, one release after another, in the background:
    /// each to its place by the format (the season's folder, in the library when files go there).
    fn start_downloads(&mut self, context: &ComponentContext<Self>) {
        let wanted = self.downloads_wanted();
        if wanted.is_empty() {
            return;
        }
        // by show: each release with its episodes (the same way as a torrent dropped: its files
        // planned, then its chosen episodes downloaded)
        let languages = self.subtitle_languages();
        let mut by_show: Vec<(Show, Vec<(episodist::prowlarr::Release, AutoDownload)>)> = Vec::new();
        for (k, release) in wanted {
            let Some(show) = self.plans.iter().filter_map(|p| p.show.as_ref()).find(|s| s.id == k.0).cloned() else { continue };
            let subtitles: Vec<(u32, u32, String)> = if self.config.subtitles.download && show.externals.imdb.is_some() {
                languages.iter().filter(|l| !self.hunt_subs_off.contains(&(k, (*l).clone()))).map(|l| (k.1, k.2, l.clone())).collect()
            } else {
                Vec::new()
            };
            // (no releases to try instead: the one chosen only, see the agent's run_job)
            let alternatives: Vec<episodist::prowlarr::Release> = Vec::new();
            let entry = match by_show.iter_mut().find(|(s, _)| s.id == show.id) {
                Some(e) => e,
                None => {
                    by_show.push((show, Vec::new()));
                    by_show.last_mut().unwrap()
                }
            };
            match entry.1.iter_mut().find(|(r, _)| r.title == release.title) {
                Some((_, a)) => {
                    a.keys.push(k);
                    a.subtitles.extend(subtitles);
                }
                None => entry.1.push((release, AutoDownload { keys: vec![k], subtitles, alternatives })),
            }
            // (sent: not again)
            self.hunt_on.remove(&k);
        }
        for (show, chosen) in by_show {
            self.download_releases(&show, chosen, context);
        }
    }

    /// The release group a season's videos here are of (most of them), by the names they were
    /// released as (kept when Episodist renamed them).
    fn season_group(&self, show: u64, season: u32) -> Option<String> {
        let mut names = Vec::new();
        for p in self.plans.iter().filter(|p| p.show.as_ref().is_some_and(|s| s.id == show)) {
            for i in p.items.iter().filter(|i| is_video(&i.src) && i.episode.as_ref().is_some_and(|e| e.season == season)) {
                names.push(episodist::origins::original(&i.src).unwrap_or_else(|| file_name(&i.src)));
            }
        }
        episodist::missing::library_release(&names)
    }

    /// The episodes (by season) these sections have of their show.
    /// Whether the sections' seasons have every episode aired so far (TVmaze, once known): no
    /// missing ones to find. Not known yet: false.
    fn nothing_missing(&self, sections: &[usize]) -> bool {
        let Some(show) = sections.iter().find_map(|&g| self.plans.get(g)?.show.as_ref().map(|s| s.id)) else { return false };
        let Some(aired) = self.aired.get(&show) else { return false };
        let mut seasons: Vec<u32> = sections.iter().filter_map(|&g| self.plans.get(g)).flat_map(|p| self.plan_seasons(p)).collect();
        seasons.sort_unstable();
        seasons.dedup();
        let present = self.present_episodes(show);
        !seasons.is_empty() && seasons.iter().all(|s| aired.get(s).is_none_or(|eps| eps.iter().all(|e| present.get(s).is_some_and(|p| p.contains(e)))))
    }

    /// The episodes aired so far of the shows in the window (TVmaze, kept), for those not known yet.
    fn look_aired(&mut self, context: &ComponentContext<Self>) {
        let Some(engine) = self.engine.clone() else { return };
        let mut shows: Vec<u64> = self.plans.iter().filter_map(|p| p.show.as_ref().map(|s| s.id)).filter(|id| !self.aired.contains_key(id)).collect();
        shows.sort_unstable();
        shows.dedup();
        for id in shows {
            self.aired.insert(id, HashMap::new());
            let engine = engine.clone();
            let report = context.completion();
            std::thread::spawn(move || {
                let mut aired: HashMap<u32, Vec<u32>> = HashMap::new();
                let Ok(episodes) = engine.client.episodes(id) else { return };
                for e in episodes.iter().filter(|e| e.season > 0 && e.aired()) {
                    if let Some(n) = e.number {
                        aired.entry(e.season).or_default().push(n);
                    }
                }
                let _ = report.complete(Msg::Aired(id, Arc::new(Mutex::new(Some(aired)))));
            });
        }
    }

    fn present_episodes(&self, show: u64) -> HashMap<u32, Vec<u32>> {
        let mut out: HashMap<u32, Vec<u32>> = HashMap::new();
        // (those on the downloads' queue, going or failed, as had: not sent twice)
        for (k, d) in &self.downloads {
            if k.0 == show && (d.is_running() || matches!(d, Downloading::Failed(_))) {
                out.entry(k.1).or_default().push(k.2);
            }
        }
        for p in self.plans.iter().filter(|p| p.show.as_ref().is_some_and(|s| s.id == show)) {
            // (one playing while it still downloads: not had yet)
            for e in p.items.iter().filter(|i| is_video(&i.src) && !episodist::download::playable_kept(&i.src)).filter_map(|i| i.episode.as_ref()) {
                out.entry(e.season).or_default().extend(e.episodes.iter().copied());
            }
        }
        out
    }

    /// Looks for the missing episodes of the sections' seasons, in the background: the aired
    /// ones TVmaze lists that are not here, then Prowlarr's releases of each season, and what to
    /// take of them (by the preferences).
    fn find_missing(&mut self, sections: &[usize], context: &ComponentContext<Self>) {
        let Some(engine) = self.engine.clone() else { return };
        let Some(show) = sections.iter().find_map(|&g| self.plans.get(g)?.show.clone()) else { return };
        let mut seasons: Vec<u32> = sections.iter().flat_map(|&g| &self.plans[g].items).filter_map(|i| i.episode.as_ref().map(|e| e.season)).collect();
        seasons.sort_unstable();
        seasons.dedup();
        let present = self.present_episodes(show.id);
        // the group the season has: taken for its other episodes too, when it has them
        let groups: HashMap<u32, String> = seasons.iter().filter_map(|&s| Some((s, self.season_group(show.id, s)?))).collect();
        let prowlarr = episodist::prowlarr::find(self.config.torrents.prowlarr_url.as_deref(), self.config.torrents.prowlarr_key.as_deref());
        let prefs = self.config.torrents.prefs.clone();
        for &s in &seasons {
            self.hunts.insert((show.id, s), SeasonSearch::Searching);
        }
        let report = context.completion();
        self.hunt_tasks.push(context.spawn_background(move |_| {
            let found: Mutex<Vec<episodist::prowlarr::Release>> = Mutex::new(Vec::new());
            let tell = |season: u32, h: SeasonSearch| {
                if let SeasonSearch::Done { found: f, .. } = &h {
                    found.lock().unwrap().extend(f.iter().cloned());
                }
                let _ = report.clone().complete(Msg::Hunted(Arc::new(Mutex::new(Some(((show.id, season), h))))));
            };
            redraw_on_phases(show.id, &seasons, &|| {
                let _ = report.clone().complete(Msg::Nothing);
            }, &|| search_seasons(&engine.client, &show, &seasons, &present, &groups, prowlarr.as_ref(), &prefs, &tell));
            redraw_while_asked(&found.into_inner().unwrap(), &|| {
                let _ = report.clone().complete(Msg::Nothing);
            });
            Msg::Nothing
        }));
    }

    /// The subtitle languages wanted (none chosen yet: the language of Windows).
    fn subtitle_languages(&self) -> Vec<String> {
        if self.config.subtitles.languages.is_empty() {
            vec![if czech() { "cs" } else { "en" }.to_string()]
        } else {
            self.config.subtitles.languages.clone()
        }
    }

    /// Settings: who is logged in to `site` (and Log out), or the name and password to log in.
    fn site_login(&self, site: &'static str, name_hint: &'static str, context: &ViewContext<Self>) -> Grid {
        let empty = Login::default();
        let l = self.logins.get(site).unwrap_or(&empty);
        let grid = Grid::new().columns([GridLength::STAR, GridLength::Auto]).column_spacing(12.0).row_spacing(6.0);
        if let Some(user) = &l.logged_in {
            return grid.children((
                TextBlock::new().text(user.clone()).vertical_alignment(VerticalAlignment::Center),
                Button::new()
                    .grid_column(1)
                    .min_width(SETTINGS_BUTTON)
                    .content(tr("Odhlásit", "Log out"))
                    .on_click(context.callback(move |()| Msg::Logout(site))),
            ));
        }
        let mut parts: Vec<View> = vec![
            TextBox::new()
                .placeholder_text(name_hint)
                .text(l.user.clone())
                .on_text_changed(context.callback(move |t: std::rc::Rc<str>| Msg::LoginUser(site, t.to_string())))
                .into(),
            PasswordBox::new()
                .grid_row(1)
                .placeholder_text(tr("Heslo", "Password"))
                .on_password_changed(context.callback(move |t: std::rc::Rc<str>| Msg::LoginPassword(site, t.to_string())))
                .into(),
            if l.busy {
                ProgressRing::new().grid_column(1).is_active(true).width(20.0).height(20.0).into()
            } else {
                Button::new()
                    .grid_column(1)
                    .min_width(SETTINGS_BUTTON)
                    .content(tr("Přihlásit", "Log in"))
                    .on_click(context.callback(move |()| Msg::Login(site)))
                    .into()
            },
        ];
        if let Some(e) = &l.error {
            parts.push(
                TextBlock::new()
                    .grid_row(2)
                    .grid_column_span(2)
                    .text(e.clone())
                    .foreground(ThemeBrush::SystemCritical)
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            );
        }
        grid.rows([GridLength::Auto, GridLength::Auto, GridLength::Auto]).children(parts)
    }

    /// Whether `sub`'s timing is checked: all are with the automatic check on, else those asked
    /// for by hand.
    fn timing_on(&self, sub: &Path) -> bool {
        self.config.timing.check || self.timing_asked.contains(sub)
    }

    /// Whether `item`'s subtitles have something to be compared with: a timing source chosen
    /// or marked there, or text subtitles of its own (not forced; whole or not is told only when
    /// read).
    /// Finds out what Prowlarr is like (Settings): where, and how many sources it has.
    fn check_prowlarr(&mut self, context: &ComponentContext<Self>) {
        self.prowlarr_here = episodist::prowlarr::find(None, None).is_some();
        let t = self.config.torrents.clone();
        let report = context.completion();
        std::thread::spawn(move || {
            let text = match episodist::prowlarr::find(t.prowlarr_url.as_deref(), t.prowlarr_key.as_deref()) {
                None => tr("Na tomto počítači nenalezen. Jinde zadejte jeho adresu a klíč.", "Not found on this computer; elsewhere give its address and key.").to_string(),
                Some(p) => {
                    let place = if p.found && t.prowlarr_url.as_deref().is_none_or(|u| u.trim().is_empty()) { tr("Na tomto počítači", "On this computer") } else { tr("Zadaný ručně", "Set by hand") };
                    match p.indexers().map(|i| i.len()) {
                        Ok(0) => format!("{place}: {}", tr("nemá zapnuté žádné zdroje (Indexers), přidejte je v rozhraní Prowlarru", "no sources (Indexers) on, add them in its window")),
                        Ok(n) => format!("{place}: {n} {}", if n == 1 { tr("zdroj", "source") } else if (2..=4).contains(&n) { tr("zdroje", "sources") } else { tr("zdrojů", "sources") }),
                        Err(e) => format!("{place}: {}", note_text(&format!("{e:#}"))),
                    }
                }
            };
            let _ = report.complete(Msg::ProwlarrState(text));
        });
    }

    /// Whether finding and downloading episodes is on (Settings; by default when Prowlarr is on
    /// this computer or given by hand).
    fn torrents_on(&self) -> bool {
        // (by default: Prowlarr found here, or one given by hand)
        let given = self.config.torrents.prowlarr_url.as_deref().is_some_and(|u| !u.trim().is_empty());
        self.config.torrents.enabled.unwrap_or(self.prowlarr_here || given)
    }

    /// How the library names its season folders (its structure), when there is a library.
    fn season_folders(&self) -> Option<&str> {
        self.config.library.root.as_ref().map(|_| self.config.library.structure.as_str())
    }

    /// Whether `item` is subtitles in a row of their own (from a subfolder) that are the timing
    /// source of their episode's video.
    fn is_own_source(&self, plan: &GroupPlan, item: &episodist::plan::Item) -> bool {
        if is_video(&item.src) {
            return false;
        }
        // a VobSub's .sub: as its .idx
        let idx;
        let sub: &Path = if item.src.extension().is_some_and(|e| e.eq_ignore_ascii_case("sub")) && episodist::sync::is_whole_vobsub(&item.src.with_extension("idx")) {
            idx = item.src.with_extension("idx");
            &idx
        } else {
            &item.src
        };
        let episode = item.episode.as_ref().map(|e| (e.season, e.episodes.clone()));
        episode.is_some()
            && plan
                .items
                .iter()
                .filter(|v| is_video(&v.src) && v.episode.as_ref().map(|e| (e.season, e.episodes.clone())) == episode)
                .any(|v| self.is_source(plan, v, sub))
    }

    fn has_source(&self, plan: &GroupPlan, item: &episodist::plan::Item) -> bool {
        item.companions.iter().any(|c| self.is_source(plan, item, &c.from))
            || self.header_tracks.get(&item.src).is_some_and(|t| t.iter().any(|t| t.text && !t.forced))
            // a source read before, left behind when the video was moved
            || episodist::sync::has_kept_source(&item.src)
            // the files chosen as the source, also in a subfolder
            || self.source_of(plan, item).is_some_and(|e| episodist::sync::source_file(&item.src, &e).is_some())
    }

    /// The subtitle's timing is to be fixed (found off, or not sure: shown as a row to check).
    fn retime(&self, c: &episodist::plan::Companion) -> bool {
        self.timing_on(&c.from) && matches!(self.timing.get(&c.from), Some(Timing::Off { .. } | Timing::Unsure { .. }))
    }

    /// The subtitles to get fixed timing (checked, found off): where they are, the fixed file.
    fn retimes(&self) -> Vec<(PathBuf, Arc<Vec<u8>>)> {
        self.plans
            .iter()
            .flat_map(|p| &p.items)
            .filter(|i| matches!(i.action, Action::Rename(_) | Action::Unchanged))
            .flat_map(|i| &i.companions)
            .filter(|c| c.checked && !matches!(c.clash, Clash::Same(_)) && self.timing_on(&c.from))
            .filter_map(|c| match self.timing.get(&c.from) {
                Some(Timing::Off { fixed, .. } | Timing::Unsure { fixed, .. }) => Some((c.from.clone(), fixed.clone())),
                _ => None,
            })
            .collect()
    }

    /// Renames and moves the checked files in the background, with the system's own file
    /// operations: its dialog (progress, time left) shows when it takes a while, as in Explorer.
    /// `rename`: the checked files are renamed and moved (their subtitles along);
    /// `subtitles`: the checked subtitles found are saved, and the checked ones next to the videos
    /// get their timing fixed, all in their places now.
    fn do_run(&mut self, rename: bool, subtitles: bool, context: &ComponentContext<Self>) {
        if self.moving {
            // the subtitles need not wait for the files being moved
            if subtitles && !rename {
                self.save_during_move(context);
            }
            return;
        }
        if self.save_task.is_some() {
            return;
        }
        let ops = if rename { operations(&self.plans) } else { Vec::new() };
        self.moving_ops = ops
            .iter()
            .filter_map(|o| match o {
                episodist::fsops::Op::Move { from, to, .. } => Some((from.clone(), to.clone())),
                _ => None,
            })
            .collect();
        let (retimes, writes) = if subtitles { (self.retimes(), self.fetch_writes()) } else { (Vec::new(), Vec::new()) };
        if ops.is_empty() && retimes.is_empty() && writes.is_empty() {
            return;
        }
        let tolerance = self.config.timing.tolerance_ms;
        let Some(engine) = self.engine.clone() else { return };
        self.moving = true;
        let owner = own_window().0 as isize;
        // a slot of its own: planning meanwhile must not drop it (its result keeps the undo)
        self.move_task = Some(context.spawn_background(move |_| {
            let mut out = apply_ops(&ops, &engine.rules, owner);
            // the subtitles' fixed timing (the old files to the Recycle Bin)
            let mut retimed = Vec::new();
            for (at, fixed) in retimes {
                if !at.exists() {
                    continue;
                }
                match episodist::sync::replace_with(&at, &fixed, owner) {
                    Ok(bin) => retimed.push((at, bin)),
                    Err(e) => out.errors.push(format!("{}: {e}", at.display())),
                }
            }
            // the downloaded subtitles, next to the videos
            let mut created = Vec::new();
            for (to, file, fits, reference, language) in writes {
                if let Some(dir) = to.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                // subtitles in a language wanted less there under the name without a code: they
                // get their code (these are the episode's best now)
                if to.is_file() {
                    let _ = episodist::subtitles::give_code(&to, language);
                }
                let to = episodist::fsops::free_name(&to);
                match std::fs::write(&to, file.as_slice()) {
                    Ok(()) => {
                        // checked against the video already: not checked again
                        if let Some(video) = fits {
                            episodist::sync::remember_fit(&to, &video, tolerance);
                        }
                        if let Some(video) = reference {
                            episodist::sync::set_reference(&to, &video, true);
                        }
                        created.push(to);
                    }
                    Err(e) => out.errors.push(format!("{}: {e}", to.display())),
                }
            }
            Msg::Renamed(Arc::new(Mutex::new(Some((out, retimed, created)))))
        }));
    }

    /// Saves the found subtitles while files are being moved: next to where their videos go (by
    /// their new names), at once; timings of subtitles not being moved fixed at once, of those
    /// being moved once they are in their place (see `retime_after_move`).
    fn save_during_move(&mut self, context: &ComponentContext<Self>) {
        if self.save_task.is_some() {
            return;
        }
        let moving: HashMap<PathBuf, PathBuf> = self.moving_ops.iter().cloned().collect();
        let (later, now): (Vec<_>, Vec<_>) = self.retimes().into_iter().partition(|(at, _)| moving.contains_key(at));
        if !later.is_empty() {
            self.retime_after_move = true;
        }
        let writes = self.fetch_writes_moving(&moving);
        if now.is_empty() && writes.is_empty() {
            return;
        }
        // saved: not offered again (as after renaming)
        let unchecked = self.fetch_unchecked.clone();
        self.fetched.retain(|k, f| !matches!(f, Fetch::Found { .. }) || unchecked.contains(k));
        let owner = own_window().0 as isize;
        self.save_task = Some(context.spawn_background(move |_| {
            let (mut created, mut retimed, mut marks, mut errors) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for (at, fixed) in now {
                if !at.exists() {
                    continue;
                }
                match episodist::sync::replace_with(&at, &fixed, owner) {
                    Ok(bin) => retimed.push((at, bin)),
                    Err(e) => errors.push(format!("{}: {e}", at.display())),
                }
            }
            for (to, file, fits, reference, language) in writes {
                if let Some(dir) = to.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                // subtitles in a language wanted less there under the name without a code: they
                // get their code (these are the episode's best now)
                if to.is_file() {
                    let _ = episodist::subtitles::give_code(&to, language);
                }
                let to = episodist::fsops::free_name(&to);
                match std::fs::write(&to, file.as_slice()) {
                    Ok(()) => {
                        if let Some(video) = fits.clone().or_else(|| reference.clone()) {
                            marks.push((to.clone(), video, fits.is_some(), reference.is_some()));
                        }
                        created.push(to);
                    }
                    Err(e) => errors.push(format!("{}: {e}", to.display())),
                }
            }
            Msg::SavedDuringMove(Arc::new(Mutex::new(Some((created, retimed, marks, errors)))))
        }));
    }

    /// Gives saved subtitles their marks (fitting their video, its timing source).
    fn give_marks(&self, marks: &[(PathBuf, PathBuf, bool, bool)]) {
        let tolerance = self.config.timing.tolerance_ms;
        for (sub, video, fits, reference) in marks {
            if *fits {
                episodist::sync::remember_fit(sub, video, tolerance);
            }
            if *reference {
                episodist::sync::set_reference(sub, video, true);
            }
        }
    }

    fn after_rename(&mut self, out: Outcome, retimed: Vec<(PathBuf, PathBuf)>, created: Vec<PathBuf>, context: &ComponentContext<Self>) {
        let Outcome { moved: done, trashed, errors, in_bin } = out;
        self.moving_ops.clear();
        // what was found of subtitles' timing stays with them under their new names
        for (from, to) in &done {
            if let Some(t) = self.timing.remove(from) {
                self.timing.insert(to.clone(), t);
            }
            if self.timing_asked.remove(from) {
                self.timing_asked.insert(to.clone());
            }
        }
        // subtitles saved meanwhile: their videos are in place now
        let marks = std::mem::take(&mut self.pending_marks);
        self.give_marks(&marks);
        // a timing source's files renamed to another ending (".en.srt" to ".srt", the code left
        // out): the show's or season's choice follows them, when all of them there were renamed
        // so, alike (one renamed alone: no)
        let mut seen: Vec<(String, Option<String>)> = Vec::new();
        for p in &self.plans {
            let Some(show) = p.show.as_ref().map(|s| s.id) else { continue };
            for i in &p.items {
                let Some(ending) = self.source_of(p, i) else { continue };
                let key = match i.episode.as_ref().map(|e| format!("{show}/{}", e.season)) {
                    Some(k) if self.config.timing.sources.contains_key(&k) => k,
                    _ => show.to_string(),
                };
                let video_to = done.iter().find(|(f, _)| *f == i.src).map_or(i.src.clone(), |(_, t)| t.clone());
                for c in i.companions.iter().filter(|c| subtitle_suffix(&c.from, &i.src).is_some_and(|s| s.eq_ignore_ascii_case(&ending))) {
                    // its ending now (None: as before)
                    let now = done
                        .iter()
                        .find(|(f, _)| *f == c.from)
                        .and_then(|(_, to)| subtitle_suffix(to, &video_to))
                        .filter(|n| !n.eq_ignore_ascii_case(&ending));
                    seen.push((key.clone(), now));
                }
            }
        }
        let mut follow: Vec<(String, String)> = Vec::new();
        for (key, _) in &seen {
            if follow.iter().any(|(k, _)| k == key) {
                continue;
            }
            let mine: Vec<&Option<String>> = seen.iter().filter(|(k, _)| k == key).map(|(_, n)| n).collect();
            if let Some(Some(first)) = mine.first()
                && mine.iter().all(|n| n.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(first)))
            {
                follow.push((key.clone(), first.clone()));
            }
        }
        if !follow.is_empty() {
            for (k, e) in follow {
                self.config.timing.sources.insert(k, e);
            }
            let _ = self.config.save(&self.config_path);
        }
        let done_pairs = done.clone();
        let retimed_pairs = retimed.clone();
        let fixed = retimed.len();
        let downloaded = created.len();
        let count = done.len();
        // Files given by name are known by their new names from now on; files moved into the
        // library are shown there (their folders), and what is gone (an emptied release folder) goes.
        for (from, to) in &done {
            for p in self.paths.iter_mut().filter(|p| *p == from) {
                *p = to.clone();
            }
            if from.parent() != to.parent()
                && let Some(dir) = to.parent()
                && !self.paths.iter().any(|p| p == dir || p.parent() == Some(dir))
            {
                self.paths.push(dir.to_path_buf());
            }
        }
        let moved_from: Vec<&Path> = done.iter().filter(|(f, t)| f.parent() != t.parent()).filter_map(|(f, _)| f.parent()).collect();
        self.paths.retain(|p| p.exists() && !(p.is_dir() && moved_from.contains(&p.as_path()) && dir_has_no_media(p)));
        let mut problems: Vec<String> = errors;
        if let Some(h) = &self.history {
            match episodist::history::record(h, done, in_bin, retimed, created) {
                Ok(()) if count + fixed + downloaded > 0 => self.last_renamed = count + fixed + downloaded,
                Ok(()) => {}
                Err(e) => problems.push(format!("{}: {e:#}", tr("nelze uložit pro vrácení", "cannot keep for undo"))),
            }
        }
        // Remember the format, the checkbox and the shows picked by hand.
        self.config.naming.template = self.template.clone();
        // of own formats only the last one used is kept (the list does not fill up with tries)
        if !PRESETS.iter().any(|(_, p)| *p == self.template) {
            self.config.naming.custom_templates = vec![self.template.clone()];
        }
        self.config.naming.subtitle_language =
            if self.remove_language { SubtitleLanguage::Remove } else { SubtitleLanguage::Keep };
        for p in &self.plans {
            if let Some(show) = &p.show
                && self.chosen.get(&norm(&p.hint.name)).is_some_and(|s| s.id == show.id)
            {
                self.config.remember_show(&p.hint.name, show.id, &show.label());
            }
        }
        if let Err(e) = self.config.save(&self.config_path) {
            problems.push(format!("config.json: {e:#}"));
        }
        // only what happened (nothing renamed: only the subtitles)
        let mut notice = if count > 0 || (fixed == 0 && downloaded == 0) {
            format!("{} {count}.", tr("Přejmenováno souborů:", "Files renamed:"))
        } else {
            String::new()
        };
        if trashed > 0 {
            notice += &format!(" {} {trashed}.", tr("Kopií do Koše:", "Copies to the Recycle Bin:"));
        }
        if fixed > 0 {
            notice += &format!(" {} {fixed}.", tr("Srovnané časování titulků:", "Subtitle timings fixed:"));
        }
        if downloaded > 0 {
            notice += &format!(" {} {downloaded}.", tr("Stažené titulky:", "Subtitles downloaded:"));
        }
        self.notice = Some(notice.trim_start().to_string());
        // what is left (failed, unchecked) shows in the new plan; what was found and checked stays
        // with the files where they are now
        for (from, to) in &done_pairs {
            self.moved_to.insert(from.clone(), to.clone());
            if let Some(t) = self.timing.remove(from) {
                self.timing.insert(to.clone(), t);
            }
        }
        let at = |p: &PathBuf| done_pairs.iter().find(|(f, _)| f == p).map_or_else(|| p.clone(), |(_, t)| t.clone());
        self.fetched = std::mem::take(&mut self.fetched).into_iter().map(|((v, l), f)| ((at(&v), l), f)).collect();
        self.fetch_unchecked = std::mem::take(&mut self.fetch_unchecked).into_iter().map(|(v, l)| (at(&v), l)).collect();
        for (place, _) in &retimed_pairs {
            self.timing.remove(place);
        }
        // saved: those episodes have them now (the ones left unchecked stay offered)
        if downloaded > 0 {
            let unchecked = &self.fetch_unchecked;
            self.fetched.retain(|k, f| !matches!(f, Fetch::Found { .. }) || unchecked.contains(k));
        }
        self.load(context);
        if !problems.is_empty() {
            self.error = Some(note_text(&problems.join("\n")));
        }
    }

    /// Gives the last renamed files their names back, in the background (moving back from the
    /// library may copy across drives: the system's dialog shows then).
    fn do_undo(&mut self, context: &ComponentContext<Self>) {
        let Some(h) = self.history.clone() else { return };
        if self.moving || self.save_task.is_some() {
            return;
        }
        self.moving = true;
        self.undoing = episodist::history::last(&h);
        let owner = own_window().0 as isize;
        let on_conflict = self.config.naming.on_conflict;
        self.move_task = Some(context.spawn_background(move |_| {
            let result = episodist::history::undo_last(&h, owner, on_conflict).map_err(|e| format!("{e:#}"));
            Msg::Undone(Arc::new(Mutex::new(Some(result))))
        }));
    }

    fn after_undo(&mut self, result: Result<(usize, Vec<String>), String>, context: &ComponentContext<Self>) {
        let Some(h) = self.history.clone() else { return };
        let batch = self.undoing.take();
        match result {
            Ok((done, problems)) => {
                if let Some(batch) = batch {
                    for (from, to) in &batch.renames {
                        for p in self.paths.iter_mut().filter(|p| *p == to) {
                            *p = from.clone();
                        }
                        // moved back out of the library: show them where they are again
                        if from.parent() != to.parent()
                            && let Some(dir) = from.parent()
                            && !self.paths.iter().any(|p| p == dir || dir.starts_with(p))
                        {
                            self.paths.push(dir.to_path_buf());
                        }
                    }
                }
                self.timing.clear();
                self.fetched.clear();
                // a library folder emptied by this is gone
                self.paths.retain(|p| p.exists());
                self.last_renamed = episodist::history::last(&h).map_or(0, |b| b.len());
                self.notice = Some(format!("{} {done}.", tr("Vráceno zpět souborů:", "Files given back:")));
                self.load(context);
                if !problems.is_empty() {
                    self.error = Some(note_text(&problems.join("\n")));
                }
            }
            Err(e) => {
                self.error = Some(note_text(&e));
                // what was put off meanwhile (settings changed, folders added)
                self.load(context);
            }
        }
    }

    /// The subtitles of one episode: there, being found out, to save, or none to be had.
    fn video_status(&self, item: &episodist::plan::Item) -> Status {
        // (a copy of one in its place already: nothing looked for)
        if !self.config.subtitles.download || !is_video(&item.src) || copy_done(item) {
            return Status::Done;
        }
        let mut busy = None;
        let mut open = false;
        let mut missing = Vec::new();
        for language in self.subtitle_languages() {
            // next to the video
            // (in no language that can be told: taken for any)
            if item.companions.iter().any(|c| episodist::subtitles::subtitle_language(&c.from).is_none_or(|l| l == language)) {
                continue;
            }
            let code = SUBTITLE_LANGUAGES.iter().map(|(c, _, _)| *c).find(|c| *c == language).unwrap_or("");
            match self.fetched.get(&(item.src.clone(), code)) {
                Some(Fetch::Inside) => {}
                Some(Fetch::Searching) => busy = Some(tr("Hledání titulků…", "Looking for subtitles…")),
                Some(Fetch::Found { .. }) => open = true,
                Some(Fetch::Missing(why)) => missing.push(why.clone()),
                // not looked for: the videos still being read, or many episodes (asked for with "Find")
                None if self.inspect_task.is_some() => busy = Some(tr("Zjišťování titulků ve videu…", "Reading the subtitles inside the video…")),
                None => open = true,
            }
        }
        match (busy, missing.is_empty(), open) {
            (Some(why), _, _) => Status::Busy(why),
            (None, false, _) => {
                missing.dedup();
                Status::Missing(format!("{} {}", tr("Titulky se nenašly:", "No subtitles found:"), missing.join(" ")))
            }
            (None, true, true) => Status::Open,
            (None, true, false) => Status::Done,
        }
    }

    /// The subtitles' icon in the icons' column of a video that has them inside (which ones in
    /// its tooltip).
    /// With subtitles not looked for: the languages the videos' subtitles are in, from their
    /// headers only (quick), in the background, once per video.
    fn read_headers(&mut self, context: &ComponentContext<Self>) {
        if self.header_task.is_some() {
            return;
        }
        // the videos of shows still to be picked always (nothing else reads them yet), the
        // others when subtitles are not looked for
        let mut videos: Vec<PathBuf> = Vec::new();
        if let Some(engine) = &self.engine {
            for a in &self.pending {
                videos.extend(engine.groups.get(a.group).map(|g| g.files.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>()).unwrap_or_default());
            }
        }
        if !self.config.subtitles.download {
            videos.extend(self.plans.iter().flat_map(|p| &p.items).map(|i| i.src.clone()));
        }
        let videos: Vec<PathBuf> = videos.into_iter().filter(|v| is_video(v) && !self.header_languages.contains_key(v) && !episodist::plan::is_virtual(v)).collect();
        if videos.is_empty() {
            return;
        }
        self.header_task = Some(context.spawn_background(move |_| {
            let queue = Mutex::new(videos.into_iter());
            let found = Mutex::new(Vec::new());
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        loop {
                            let next = queue.lock().unwrap().next();
                            let Some(v) = next else { return };
                            let l = episodist::sync::header_languages(&v);
                            found.lock().unwrap().push((v, l));
                        }
                    });
                }
            });
            Msg::Headers(Arc::new(Mutex::new(Some(found.into_inner().unwrap()))))
        }));
    }

    /// The wanted languages the video has subtitles in, in the order of preference, and what
    /// its badges' tooltip says.
    fn inside_badges(&self, item: &episodist::plan::Item) -> (Vec<&'static str>, Option<String>) {
        let inside = if self.config.subtitles.download { self.inside_languages(item) } else { self.header_badge_languages(&item.src) };
        self.badges_of(inside)
    }

    /// The wanted languages a video's header says its subtitles are in.
    fn header_badge_languages(&self, video: &Path) -> Vec<&'static str> {
        let said = self.header_languages.get(video).cloned().unwrap_or_default();
        SUBTITLE_LANGUAGES.iter().map(|(c, _, _)| *c).filter(|c| said.iter().any(|l| l == c)).collect()
    }

    /// Badges for `inside` (the wanted languages a video has subtitles in), in the order of
    /// preference, and their tooltip.
    fn badges_of(&self, inside: Vec<&'static str>) -> (Vec<&'static str>, Option<String>) {
        let mut codes: Vec<&'static str> = Vec::new();
        for l in self.subtitle_languages() {
            if let Some(c) = inside.iter().find(|c| **c == l) {
                codes.push(c);
            }
        }
        if codes.is_empty() {
            return (codes, None);
        }
        let names: Vec<&str> = codes
            .iter()
            .filter_map(|l| SUBTITLE_LANGUAGES.iter().find(|(c, _, _)| c == l))
            .map(|(_, cs, en)| if czech() { *cs } else { *en })
            .collect();
        let tip = format!("{} {}", tr("Titulky ve videu:", "Subtitles in the video:"), names.join(", ").to_lowercase());
        (codes, Some(tip))
    }

    /// The languages wanted whose subtitles the video has inside (none next to it).
    fn inside_languages(&self, item: &episodist::plan::Item) -> Vec<&'static str> {
        SUBTITLE_LANGUAGES
            .iter()
            .map(|(c, _, _)| *c)
            .filter(|c| matches!(self.fetched.get(&(item.src.clone(), *c)), Some(Fetch::Inside)))
            .collect()
    }

    /// The subtitles found to save for the videos of section `g` (their keys).
    fn found_in(&self, g: usize) -> Vec<(PathBuf, &'static str)> {
        let Some(plan) = self.plans.get(g) else { return Vec::new() };
        plan.items
            .iter()
            .filter(|i| !copy_done(i))
            .flat_map(|i| SUBTITLE_LANGUAGES.iter().map(move |(c, _, _)| (i.src.clone(), *c)))
            .filter(|k| matches!(self.fetched.get(k), Some(Fetch::Found { .. })))
            .collect()
    }

    /// Where a file is now (renamed in this window after a search or check started).
    fn now_at(&self, mut p: PathBuf) -> PathBuf {
        for _ in 0..8 {
            match self.moved_to.get(&p) {
                Some(to) => p = to.clone(),
                None => break,
            }
        }
        p
    }

    fn is_pending(&self, g: usize) -> bool {
        self.pending.iter().any(|a| a.group == g)
    }

    /// Whether a section is open: by hand, or by default when there is something to do in it.
    fn is_open(&self, g: usize) -> bool {
        self.open.get(&g).copied().unwrap_or_else(|| {
            let Some(plan) = self.plans.get(g) else { return false };
            // one show opened: all of it in view (several, a library: only what needs doing)
            if self.one_show() {
                return true;
            }
            !self.plans.is_empty()
                && (plan.error.is_some()
                    || !self.found_in(g).is_empty()
                    || plan.items.iter().any(|i| matches!(self.video_status(i), Status::Missing(_)))
                    || plan.items.iter().any(|i| match &i.action {
                        Action::Rename(dst) => (*dst != i.src && !copy_done(i)) || i.companions.iter().any(|c| c.from != c.to || self.retime(c)),
                        Action::Skip(_) => true,
                        Action::Unchanged => i.companions.iter().any(|c| self.retime(c)),
                    }))
        })
    }

    /// Only one show is open (its folder or files were opened, not a folder of several).
    fn one_show(&self) -> bool {
        let mut keys = self.plans.iter().filter(|p| !merged_away(p)).map(show_key);
        let Some(first) = keys.next() else { return false };
        keys.all(|k| k == first)
    }

    /// A show with several seasons is open when there is something to do in it (or by hand).
    fn is_show_open(&self, key: &str) -> bool {
        self.show_open.get(key).copied().unwrap_or_else(|| {
            if self.one_show() {
                return true;
            }
            self.plans.iter().enumerate().any(|(g, p)| {
                show_key(p) == key && !self.is_pending(g) && (p.error.is_some() || self.group_counts(g).0 > 0)
            })
        })
    }

    /// Files to rename in one show's section (videos and subtitles), and files already fine.
    fn group_counts(&self, g: usize) -> (usize, usize) {
        let Some(plan) = self.plans.get(g) else { return (0, 0) };
        let mut renames = 0;
        let mut fine = 0;
        for i in &plan.items {
            match &i.action {
                Action::Rename(dst) => {
                    if *dst == i.src || copy_done(i) { fine += 1 } else { renames += 1 }
                    for c in &i.companions {
                        if c.from == c.to && !self.retime(c) { fine += 1 } else { renames += 1 }
                    }
                }
                Action::Unchanged => {
                    let retimed = i.companions.iter().filter(|c| self.retime(c)).count();
                    fine += 1 + i.companions.len() - retimed;
                    renames += retimed;
                }
                Action::Skip(_) => {}
            }
        }
        (renames + self.found_in(g).len(), fine)
    }

    /// A box to pick a show: like a drop-down with the `candidates` (or what TVmaze found for
    /// the name, after "Change…"), and typing in it searches TVmaze.
    fn show_box(&self, g: usize, candidates: &[Show], context: &ViewContext<Self>) -> View {
        let suggestions: Vec<String> = if self.pick_focus != Some(g) {
            Vec::new()
        } else if !self.pick_found.is_empty() {
            self.pick_found.iter().map(|s| s.label()).collect()
        } else {
            candidates.iter().map(|s| s.label()).collect()
        };
        // (typing in it searches: that need not be said)
        let placeholder = tr("Zvolte seriál", "Choose the show");
        let picker = Border::new()
            // the list opens when the box is clicked or tabbed to, or typed in (not when Windows
            // puts the focus there itself, as it opens the window)
            .on_got_focus(context.callback(move |f: FocusEventInfo| if f.state == ElementFocusState::Programmatic { Msg::Nothing } else { Msg::PickFocus(g) }))
            .on_lost_focus(context.callback(move |_| Msg::PickBlur(g)))
            .content(Grid::new().children((
                AutoSuggestBox::new()
                    .placeholder_text(placeholder)
                    .items_source(suggestions)
                    .is_enabled(!self.loading)
                    .on_text_changed(context.callback(move |t: std::rc::Rc<str>| Msg::PickText(g, t.to_string())))
                    .on_suggestion_chosen(context.callback(move |t: std::rc::Rc<str>| Msg::PickChosen(g, t.to_string()))),
                // ⌄ like a drop-down, only drawn over the box: a click on it goes to the box and
                // opens the list (the box's own button would search instead); while typing the
                // box's ✕ is there instead
                PathIcon::new()
                    .data("M0,0.9 L0.9,0 L5,4.1 L9.1,0 L10,0.9 L5,5.9 Z")
                    .width(10.0)
                    .height(6.0)
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .vertical_alignment(VerticalAlignment::Center)
                    .margin(Thickness::new(0.0, 0.0, 12.0, 0.0))
                    .opacity(if self.pick_focus == Some(g) && !self.pick_text.is_empty() { 0.0 } else { 1.0 })
                    .is_hit_test_visible(false),
            )));
        picker.into()
    }

    /// The box to pick another show, and a way back ("Change…" / "Other show…").
    fn change_row(&self, g: usize, context: &ViewContext<Self>) -> Grid {
        Grid::new().columns([GridLength::Pixel(340.0), GridLength::Auto, GridLength::STAR]).column_spacing(8.0).children((
            self.show_box(g, &self.pick_found, context),
            Button::new()
                .grid_column(1)
                .style(ButtonStyle::Subtle)
                .padding(Thickness::new(6.0, 4.0, 6.0, 4.0))
                .content(FontIcon::new().glyph("\u{E711}").font_size(12.0))
                .on_click(context.callback(|()| Msg::ChangeCancel))
                .tip(tr("Nechat seriál", "Keep the show")),
        ))
    }

    /// Keys: Ctrl+Enter renames, Ctrl+S saves the subtitles, Ctrl+O adds a folder, F5 reloads; in the own format Enter is done
    /// and Esc goes back; while picking another show Esc leaves it. The rest is Tab, arrows,
    /// Space and Enter of the controls themselves.
    fn on_key(&mut self, key: u32, control: bool, context: &ComponentContext<Self>) {
        const ENTER: u32 = 0x0d;
        const ESCAPE: u32 = 0x1b;
        const F5: u32 = 0x74;
        const O: u32 = 0x4f;
        const S: u32 = 0x53;
        const V: u32 = 0x56;
        match (key, control) {
            (V, true) => {
                // files or folders copied: as if dropped
                let files = clipboard_files();
                if !files.is_empty() {
                    self.update(Msg::PasteFiles(files), context);
                } else if let Some(t) = clipboard_text().and_then(|t| torrent_link(&t)) {
                    self.update(Msg::TorrentGiven(Given::Magnet(t.trim().to_string())), context);
                }
            }
            (ENTER, true) if !self.loading && !self.moving => self.do_run(true, false, context),
            (S, true) if !self.loading && self.save_task.is_none() => self.do_run(false, true, context),
            (O, true) if !self.loading && !self.moving => self.update(Msg::Browse, context),
            (F5, _) if !self.paths.is_empty() && !self.moving => self.update(Msg::Refresh, context),
            (ENTER, false) if self.custom.is_some() => self.update(Msg::CustomDone, context),
            (ESCAPE, _) if self.custom.is_some() => self.update(Msg::CustomCancel, context),
            (ESCAPE, _) if self.changing.is_some() => self.changing = None,
            _ => {}
        }
    }

    /// Whether the firewall lets the phones in (in the background).
    fn check_firewall(&mut self, context: &ComponentContext<Self>) {
        self.firewall_open = None;
        let port = self.config.remote.port;
        let report = context.completion();
        std::thread::spawn(move || {
            let _ = report.complete(Msg::FirewallOpen(crate::install::phones_allowed(port)));
        });
    }

    /// Pairing a phone: a button; then the QR code the phone scans and the code it can be
    /// typed with, for ten minutes.
    fn pairing_view(&self, row: i32, context: &ViewContext<Self>) -> View {
        let Some(code) = &self.pairing else {
            return Button::new()
                .grid_row(row)
                .grid_column(1)
                .content(tr("Spárovat telefon…", "Pair a phone…"))
                .on_click(context.callback(|()| Msg::RemotePair))
                .tip(wrap(tr("Ukáže QR kód: naskenujte ho v aplikaci Episodist v telefonu.", "Shows a QR code: scan it in the Episodist app on the phone."), 50))
                .into();
        };
        let link = episodist::remote::pairing_link(self.config.remote.port, code);
        let mut parts: Vec<View> = Vec::new();
        if let Some((modules, side)) = episodist::remote::qr(&link) {
            // the modules as squares (black on white, a white margin around), 4 px each
            let cell = 4.0;
            let quiet = 4;
            let n = side + 2 * quiet;
            let mut cells: Vec<View> = Vec::new();
            for y in 0..side {
                for x in 0..side {
                    if modules[y * side + x] {
                        cells.push(Border::new().grid_row((y + quiet) as i32).grid_column((x + quiet) as i32).background(Color::rgb(0, 0, 0)).into());
                    }
                }
            }
            parts.push(
                Grid::new()
                    .horizontal_alignment(HorizontalAlignment::Left)
                    .background(Color::rgb(255, 255, 255))
                    .columns(vec![GridLength::Pixel(cell); n])
                    .rows(vec![GridLength::Pixel(cell); n])
                    .children(cells)
                    .into(),
            );
        }
        let host = episodist::remote::local_addresses().first().map(|a| a.to_string()).unwrap_or_else(|| "?".into());
        parts.push(
            TextBlock::new()
                .text(format!("{} {code}\n{} {host}:{}\n{}", tr("Kód:", "Code:"), tr("Adresa:", "Address:"), self.config.remote.port, tr("Platí 10 minut.", "Valid for 10 minutes.")))
                .opacity(0.8)
                .into(),
        );
        StackPanel::new().grid_row(row).grid_column(1).grid_column_span(2).spacing(6.0).children(parts).into()
    }

    /// The downloads done of late (the downloading process keeps 30 days), the newest first: the
    /// show, its season and episodes, when, how big; its folder opened, or taken out (the files stay).
    fn history_view(&self, context: &ViewContext<Self>) -> ContentDialog {
        let list = self.downloads_history.as_deref().unwrap_or_default();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let ago = |id: u64| -> String {
            let m = now.saturating_sub(id) / 60_000;
            match m {
                0 => tr("teď", "now").to_string(),
                m if m < 60 => format!("{} {m} min", tr("před", "")).trim().to_string() + if czech() { "" } else { " ago" },
                m if m < 24 * 60 => format!("{} {} h", tr("před", ""), m / 60).trim().to_string() + if czech() { "" } else { " ago" },
                m if m < 48 * 60 => tr("včera", "yesterday").to_string(),
                m => format!("{} {} {}", tr("před", ""), m / (24 * 60), tr("dny", "days ago")).trim().to_string(),
            }
        };
        let rows: Vec<View> = if list.is_empty() {
            vec![TextBlock::new().text(tr("Za posledních 30 dní se nic nestáhlo.", "Nothing downloaded in the last 30 days.")).opacity(0.7).into()]
        } else {
            list.iter()
                .map(|d| -> View {
                    let mut seasons: Vec<u32> = d.keys.iter().map(|k| k.1).collect();
                    seasons.sort_unstable();
                    seasons.dedup();
                    let mut episodes: Vec<u32> = d.keys.iter().map(|k| k.2).collect();
                    episodes.sort_unstable();
                    let what = match (seasons.as_slice(), episodes.as_slice()) {
                        ([s], [e]) => format!("{s}×{e:02}"),
                        ([s], [a, .., b]) => format!("{} {s}, {} {a}–{b}", tr("řada", "season"), tr("díly", "episodes")),
                        _ => d.keys.iter().map(|k| format!("{}×{:02}", k.1, k.2)).collect::<Vec<_>>().join(", "),
                    };
                    let line = format!("{what}, {}, {}", size_text(d.size), ago(d.id));
                    let (folder, id) = (PathBuf::from(&d.folder), d.id);
                    Grid::new()
                        .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto])
                        .column_spacing(6.0)
                        .children(vec![
                            StackPanel::new()
                                .vertical_alignment(VerticalAlignment::Center)
                                .children(vec![
                                    TextBlock::new().text(d.show.clone()).font_weight(FontWeight::SEMI_BOLD).text_trimming(TextTrimming::CharacterEllipsis).into(),
                                    TextBlock::new().text(line).font_size(12.0).opacity(0.7).text_trimming(TextTrimming::CharacterEllipsis).tip(d.release.clone()).into(),
                                ] as Vec<View>)
                                .into(),
                            Button::new()
                                .grid_column(1)
                                .content(FontIcon::new().glyph("\u{E838}").font_size(12.0))
                                .on_click(context.callback(move |()| Msg::OpenFolder(folder.clone(), None)))
                                .tip(tr("Otevřít v Průzkumníku", "Open in Explorer"))
                                .into(),
                            Button::new()
                                .grid_column(2)
                                .content(FontIcon::new().glyph("\u{E711}").font_size(12.0))
                                .on_click(context.callback(move |()| Msg::HistoryRemove(id)))
                                .tip(tr("Odebrat z historie (soubory zůstanou)", "Take out of the history (the files stay)"))
                                .into(),
                        ] as Vec<View>)
                        .into()
                })
                .collect()
        };
        ContentDialog::new()
            .is_open(true)
            .title(tr("Staženo", "Downloaded"))
            .content(Grid::new().width(460.0).rows([GridLength::Auto, GridLength::Auto]).children((
                ScrollViewer::new()
                    .max_height((self.height - 170.0).max(160.0))
                    .margin(Thickness::new(0.0, 0.0, -16.0, 0.0))
                    .content(StackPanel::new().spacing(10.0).margin(Thickness::new(0.0, 0.0, 16.0, 0.0)).children(rows)),
                Button::new()
                    .grid_row(1)
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .min_width(SETTINGS_BUTTON)
                    .margin(Thickness::new(0.0, 16.0, 0.0, 0.0))
                    .content(tr("Zavřít", "Close"))
                    .on_click(context.callback(|()| Msg::HistoryClosed)),
            )))
            .on_closed(context.callback(|_: ContentDialogResult| Msg::HistoryClosed))
    }

    /// Settings: the context menu entry, the language, generic titles.
    fn settings_view(&self, context: &ViewContext<Self>) -> ContentDialog {
        // the lines of the tab shown (by their place in all of them), and where each goes
        let rows: Vec<i32> = match self.settings_tab {
            1 => vec![1, 2],
            2 => vec![4, 10, 11, 12, 5, 6, 7],
            3 if !self.torrents_on() => vec![27],
            3 => vec![27, 20, 26, 35, 21, 22, 28, 23, 29, 24, 25, 34],
            4 if !self.config.remote.enabled => vec![30],
            4 => vec![30, 31, 32, 33],
            _ => vec![0, 3, 8, 9],
        };
        let at = |n: i32| rows.iter().position(|r| *r == n).unwrap_or(0) as i32;
        // the names on the left, right-aligned next to what they name
        let heading = |t: &'static str| {
            TextBlock::new().text(t).font_weight(FontWeight::SEMI_BOLD).horizontal_alignment(HorizontalAlignment::Right)
        };
        let (menu_text, menu_button): (&str, View) = match (self.menu, self.menu_busy) {
            (_, true) => (tr("Probíhá…", "Working…"), ProgressRing::new().is_active(true).width(20.0).height(20.0).into()),
            (Some(true), _) => (
                tr("Přidaná", "Added"),
                Button::new().min_width(SETTINGS_BUTTON).content(tr("Odebrat", "Remove")).on_click(context.callback(|()| Msg::MenuRemove)).into(),
            ),
            (Some(false), _) => (
                tr("Není přidaná", "Not added"),
                Button::new()
                    .min_width(SETTINGS_BUTTON)
                    .style(ButtonStyle::Accent)
                    .content(tr("Přidat", "Add"))
                    .on_click(context.callback(|()| Msg::MenuAdd))
                    .into(),
            ),
            (None, _) => (tr("Zjišťování…", "Finding out…"), Border::new().into()),
        };
        let language = ["auto", "cs", "en"].iter().position(|l| *l == self.config.language).unwrap_or(0);
        ContentDialog::new()
            .is_open(true)
            .title(tr("Nastavení", "Settings"))
            // the sections scroll (a small window is lower than all of them); Close stays under them
            .content(Grid::new().width(460.0).rows([GridLength::Auto, GridLength::Auto]).children((
                // the scroll bar (drawn over what is under it) in the dialog's margin on the right,
                // not over the buttons: the scroll area 16 wider, its content as wide as before
                ScrollViewer::new()
                    .max_height((self.height - 170.0).max(160.0))
                    .margin(Thickness::new(0.0, 0.0, -16.0, 0.0))
                    .content(StackPanel::new().spacing(14.0).margin(Thickness::new(0.0, 0.0, 16.0, 0.0)).children((
                // the tabs, then the tab's lines, one each, its name on the left
                SelectorBar::new().margin(Thickness::new(-12.0, -8.0, 0.0, 0.0)).items(
                    SETTINGS_TABS
                        .iter()
                        .enumerate()
                        .map(|(i, (cs, en))| -> View { SelectorBarItem::new().text(tr(cs, en)).is_selected(i == self.settings_tab).into() })
                        .collect::<Vec<View>>(),
                ).on_selected_text_changed(context.callback(|t: Option<std::rc::Rc<str>>| Msg::SettingsTab(t.map(|t| t.to_string()).unwrap_or_default()))),
                // as high on every tab (the tallest one's), the names as wide: nothing moves when
                // switching tabs
                Grid::new()
                    .min_height(250.0)
                    .vertical_alignment(VerticalAlignment::Top)
                    .columns([GridLength::Pixel(130.0), GridLength::STAR, GridLength::Auto])
                    .rows(vec![GridLength::Auto; rows.len()])
                    .column_spacing(12.0)
                    .row_spacing(10.0)
                    .children(
                        vec![
                        (0, heading(tr("Místní nabídka", "Context menu")).grid_row(at(0)).vertical_alignment(VerticalAlignment::Center).into()),
                        (0, TextBlock::new()
                            .grid_row(at(0))
                            .grid_column(1)
                            .text(menu_text)
                            .vertical_alignment(VerticalAlignment::Center)
                            .tip(wrap(tr(
                                "Položka „Episodist“ v nabídce, která se ukáže po kliknutí pravým tlačítkem na videa, titulky nebo složky s nimi.",
                                "“Episodist” in the menu shown on right-clicking videos, subtitles or folders with them.",
                            ), 50))),
                        (0, Border::new().grid_row(at(0)).grid_column(2).content(menu_button).into()),
                        (1, heading(tr("Knihovna", "Library")).grid_row(at(1)).vertical_alignment(VerticalAlignment::Center).into()),
                        // the path in a box with ✕ inside at its right end (as the own format's ✓)
                        (1, Grid::new().grid_row(at(1)).grid_column(1).children({
                            let set = self.config.library.root.is_some();
                            let mut v: Vec<View> = vec![TextBox::new()
                                .is_read_only(true)
                                .text(self.config.library.root.as_ref().map_or(String::new(), |r| r.display().to_string()))
                                .placeholder_text(tr("Nenastavena", "Not set"))
                                .padding(Thickness::new(10.0, 5.0, if set { 36.0 } else { 10.0 }, 6.0))
                                .tip(wrap(tr(
                                    "Složka se seriály: s volbou „Přesunout do knihovny“ dole v okně se do ní epizody přesunou. Nenastavená: soubory zůstanou, kde jsou.",
                                    "The folder with your shows: with “Move to the library” at the bottom of the window, episodes are moved into it. Not set: files stay where they are.",
                                ), 50))];
                            if set {
                                v.push(
                                    Button::new()
                                        .horizontal_alignment(HorizontalAlignment::Right)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .margin(Thickness::new(0.0, 0.0, 4.0, 0.0))
                                        .style(ButtonStyle::Subtle)
                                        .width(28.0)
                                        .height(24.0)
                                        .padding(Thickness::uniform(0.0))
                                        .content(FontIcon::new().glyph("\u{E711}").font_size(12.0))
                                        .on_click(context.callback(|()| Msg::LibraryClear))
                                        .tip(tr("Zrušit knihovnu (soubory zůstanou, kde jsou)", "No library (files stay where they are)"))
                                        .into(),
                                );
                            }
                            v
                        }).into()),
                        (1, Button::new()
                            .grid_row(at(1))
                            .grid_column(2)
                            .min_width(SETTINGS_BUTTON)
                            .content(tr("Vybrat…", "Choose…"))
                            .on_click(context.callback(|()| Msg::LibraryPick)).into()),
                        (2, heading(tr("Složky", "Folders")).grid_row(at(2)).vertical_alignment(VerticalAlignment::Center).into()),
                        (2, ComboBox::new()
                            .grid_row(at(2))
                            .grid_column(1)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .items_source(STRUCTURES.iter().map(|(label, _)| format!("{label}\\")).collect::<Vec<_>>())
                            .selected_index(STRUCTURES.iter().position(|(_, t)| *t == self.config.library.structure))
                            .is_enabled(self.config.library.root.is_some())
                            .on_selection_changed(context.callback(Msg::Structure))
                            .tip(wrap(tr(
                                "Do jakých složek v knihovně se epizody přesunou (Nocturne je jen příklad). Jde vybrat, až když je knihovna nastavená.",
                                "The folders in the library the episodes are moved into (Nocturne is just an example). It can be picked once the library is set.",
                            ), 50))),
                        (3, heading(tr("Jazyk", "Language")).grid_row(at(3)).vertical_alignment(VerticalAlignment::Center).into()),
                        (3, ComboBox::new()
                            .items_source(vec![
                                tr("Podle Windows", "As Windows is set").to_string(),
                                "Čeština".to_string(),
                                "English".to_string(),
                            ])
                            .selected_index(Some(language))
                            .on_selection_changed(context.callback(Msg::Language)).grid_row(at(3)).grid_column(1).horizontal_alignment(HorizontalAlignment::Stretch).into()),
                        (4, heading(tr("Jazyky titulků", "Subtitles in")).grid_row(at(4)).vertical_alignment(VerticalAlignment::Top).margin(Thickness::new(0.0, 6.0, 0.0, 0.0)).into()),
                        (4, {
                            // the languages wanted, the first the most (its subtitles go without a
                            // code): each with ✕, then one more to add
                            let chosen = self.subtitle_languages();
                            let name = |code: &str| SUBTITLE_LANGUAGES.iter().find(|(c, _, _)| *c == code).map_or(code.to_string(), |(_, cs, en)| tr(cs, en).to_string());
                            let mut parts: Vec<View> = chosen
                                .iter()
                                .map(|l| -> View {
                                    let code: &'static str = SUBTITLE_LANGUAGES.iter().find(|(c, _, _)| c == l).map_or("", |(c, _, _)| *c);
                                    Button::new()
                                        .padding(Thickness::new(10.0, 4.0, 8.0, 4.0))
                                        .content(
                                            StackPanel::new().orientation(Orientation::Horizontal).spacing(8.0).children(vec![
                                                TextBlock::new().text(name(l)).vertical_alignment(VerticalAlignment::Center).into(),
                                                FontIcon::new().glyph("\u{E711}").font_size(10.0).opacity(0.7).vertical_alignment(VerticalAlignment::Center).into(),
                                            ] as Vec<View>),
                                        )
                                        .on_click(context.callback(move |()| Msg::SubtitleLanguage(code, false)))
                                        .tip(tr("Odebrat", "Remove"))
                                        .into()
                                })
                                .collect();
                            // one more to add: typed and picked from those matching (by name or code)
                            let typed = self.lang_text.trim().to_lowercase();
                            let plain = |t: String| t.to_lowercase().replace(['č'], "c~").replace(['ř'], "r~").replace(['š'], "s~").replace(['ž'], "z~").replace("ch", "h~");
                            let mut others: Vec<&'static str> = SUBTITLE_LANGUAGES
                                .iter()
                                .map(|(c, _, _)| *c)
                                .filter(|c| !chosen.iter().any(|l| l == c))
                                .filter(|c| typed.is_empty() || name(c).to_lowercase().contains(&typed) || *c == typed)
                                .collect();
                            others.sort_by_key(|c| plain(name(c)));
                            let suggestions: Vec<String> = if self.lang_focus { others.iter().map(|c| name(c)).collect() } else { Vec::new() };
                            parts.push(
                                Border::new()
                                    .width(160.0)
                                    .on_got_focus(context.callback(|f: FocusEventInfo| if f.state == ElementFocusState::Programmatic { Msg::Nothing } else { Msg::LangFocus(true) }))
                                    .on_lost_focus(context.callback(|_| Msg::LangFocus(false)))
                                    .content(Grid::new().children((
                                        AutoSuggestBox::new()
                                            .placeholder_text(tr("Přidat…", "Add…"))
                                            .text(self.lang_text.clone())
                                            .items_source(suggestions)
                                            .on_text_changed(context.callback(|t: std::rc::Rc<str>| Msg::LangText(t.to_string())))
                                            .on_suggestion_chosen(context.callback(move |t: std::rc::Rc<str>| {
                                                match SUBTITLE_LANGUAGES.iter().find(|(_, cs, en)| *tr(cs, en) == *t) {
                                                    Some((c, _, _)) => Msg::SubtitleLanguage(c, true),
                                                    None => Msg::Nothing,
                                                }
                                            })),
                                        PathIcon::new()
                                            .data("M0,0.9 L0.9,0 L5,4.1 L9.1,0 L10,0.9 L5,5.9 Z")
                                            .width(10.0)
                                            .height(6.0)
                                            .horizontal_alignment(HorizontalAlignment::Right)
                                            .vertical_alignment(VerticalAlignment::Center)
                                            .margin(Thickness::new(0.0, 0.0, 12.0, 0.0))
                                            .opacity(if self.lang_focus && !self.lang_text.is_empty() { 0.0 } else { 1.0 })
                                            .is_hit_test_visible(false),
                                    )))
                                    .into(),
                            );
                            // in lines as wide as there is room (no panel wraps things of their own
                            // widths): each chip's width told from its name, the box last
                            const ROOM: f64 = 320.0;
                            let mut widths: Vec<f64> = chosen.iter().map(|l| name(l).chars().count() as f64 * 6.5 + 40.0).collect();
                            widths.push(160.0);
                            let mut lines: Vec<Vec<View>> = vec![Vec::new()];
                            let mut used = 0.0;
                            for (part, w) in parts.into_iter().zip(widths) {
                                if used > 0.0 && used + 8.0 + w > ROOM {
                                    lines.push(Vec::new());
                                    used = 0.0;
                                }
                                used += if used > 0.0 { 8.0 + w } else { w };
                                lines.last_mut().unwrap().push(part);
                            }
                            StackPanel::new()
                                .grid_row(at(4))
                                .grid_column(1)
                                .grid_column_span(2)
                                .spacing(8.0)
                                .children(lines.into_iter().map(|l| -> View { StackPanel::new().orientation(Orientation::Horizontal).spacing(8.0).children(l).into() }).collect::<Vec<View>>())
                                .tip(wrap(tr(
                                    "Stahují se titulky ve všech těchto jazycích. První má přednost: když jsou kódy jazyka vynechané, dostanou název bez kódu titulky v prvním z nich, které díl má.",
                                    "Subtitles are downloaded in all these languages. The first comes first: with language codes left out, the subtitles in the first of them an episode has go without a code.",
                                ), 50))
                                .into()
                        }),
                        (10, heading(tr("Titulky ve videu", "Subtitles in video")).grid_row(at(10)).vertical_alignment(VerticalAlignment::Center).into()),
                        (10, ComboBox::new()
                            .grid_row(at(10))
                            .grid_column(1)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .items_source(vec![
                                tr("Stačí", "Are enough").to_string(),
                                tr("Stačí jen textové", "Only text ones").to_string(),
                                tr("Stáhnout i tak", "Download anyway").to_string(),
                            ])
                            .selected_index(Some(match self.config.subtitles.inside {
                                episodist::config::Inside::Enough => 0,
                                episodist::config::Inside::TextOnly => 1,
                                episodist::config::Inside::Never => 2,
                            }))
                            .on_selection_changed(context.callback(Msg::Inside))
                            .tip(wrap(tr(
                                "Titulky uvnitř videa (MKV) ve zvoleném jazyce: když stačí, nic se nestahuje. Obrázkové (PGS) se počítají, jen když mají označený jazyk; některé televize je ale neukážou, pak zvol „jen textové“. „Stáhnout i tak“: titulky se stáhnou vedle videa vždy.",
                                "Subtitles inside the video (MKV) in a wanted language: when they are enough, nothing is downloaded. Picture ones (PGS) count only when they say their language; some TVs do not show them, then pick “only text ones”. “Download anyway”: subtitles are downloaded next to the video all the same.",
                            ), 50))),
                        (11, CheckBox::new()
                            .grid_row(at(11))
                            .grid_column(1)
                            .grid_column_span(2)
                            .is_checked(self.config.subtitles.move_others)
                            .content(tr("Přesouvat i titulky v jiných jazycích", "Move subtitles in other languages too"))
                            .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::MoveOthers(v.unwrap_or(false))))
                            .tip(wrap(tr(
                                "Titulky v jazycích, které výše nejsou zaškrtnuté, se s videem nepřesouvají ani nepřejmenovávají, pokud nejsou zaškrtnuté. Jako zdroj časování poslouží i tak; jejich časy si program pamatuje.",
                                "Subtitles in languages not checked above are not moved or renamed with the video unless you check them. They serve as the timing source all the same; their times are kept.",
                            ), 50))
                            .into()),
                        (12, heading(tr("Obrázkové titulky", "Picture subtitles")).grid_row(at(12)).vertical_alignment(VerticalAlignment::Center).into()),
                        (12, ComboBox::new()
                            .grid_row(at(12))
                            .grid_column(1)
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .items_source(vec![
                                tr("Do podsložky Subs", "Into a Subs folder").to_string(),
                                tr("Vedle dílu (přehrávač je umí)", "Beside the episode (the player shows them)").to_string(),
                            ])
                            .selected_index(Some(usize::from(self.config.subtitles.pictures_beside)))
                            .on_selection_changed(context.callback(|i: Option<usize>| match i {
                                Some(i) => Msg::PicturesBeside(i == 1),
                                None => Msg::Nothing,
                            }))
                            .tip(wrap(tr(
                                "Titulky z obrázků (VobSub .idx/.sub, PGS .sup), jak je mají vydání z Blu-ray. Většina televizí je neumí: jdou do podsložky Subs a k dílu se stahují i textové (obrázkové poslouží k srovnání časování). Umí-li je váš přehrávač (Kodi, VLC, Plex…), mohou zůstat vedle dílu jako jakékoli titulky; textové v jejich jazyce se pak nestahují.",
                                "Subtitles made of pictures (VobSub .idx/.sub, PGS .sup), as releases from Blu-ray have them. Most TVs cannot show them: they go into a Subs folder and text ones are downloaded for the episode too (the pictures serve to fix the timing). When your player shows them (Kodi, VLC, Plex…), they can stay beside the episode as any subtitles; no text ones are downloaded for their language then.",
                            ), 50))
                            .into()),
                        (5, heading("titulky.com").grid_row(at(5)).vertical_alignment(VerticalAlignment::Top).margin(Thickness::new(0.0, 6.0, 0.0, 0.0)).into()),
                        (5, self.site_login("titulky.com", tr("Jméno (VIP účet)", "Name (VIP account)"), context).grid_row(at(5)).grid_column(1).grid_column_span(2).into()),
                        (6, heading("OpenSubtitles").grid_row(at(6)).vertical_alignment(VerticalAlignment::Top).margin(Thickness::new(0.0, 6.0, 0.0, 0.0)).into()),
                        (6, {
                            // the app's key (until one is built in), then the login (more downloads a day)
                            let built_in = !episodist::opensubtitles::built_key().is_empty();
                            let mut v: Vec<View> = Vec::new();
                            if !built_in {
                                v.push(
                                    TextBox::new()
                                        .placeholder_text(tr("Klíč aplikace (API key)", "The app's key (API key)"))
                                        .text(self.config.subtitles.opensubtitles_key.clone())
                                        .on_text_changed(context.callback(|t: std::rc::Rc<str>| Msg::OpenSubtitlesKey(t.to_string())))
                                        .into(),
                                );
                            }
                            v.push(self.site_login("opensubtitles.com", tr("Jméno (nepovinné)", "Name (optional)"), context).into());
                            StackPanel::new().grid_row(at(6)).grid_column(1).grid_column_span(2).spacing(6.0).children(v).into()
                        }),
                        (7, heading(tr("Tolerance časování", "Timing tolerance")).grid_row(at(7)).vertical_alignment(VerticalAlignment::Center).into()),
                        (7, Slider::new()
                            .grid_row(at(7))
                            .grid_column(1)
                            .minimum(50.0)
                            .maximum(500.0)
                            .step_frequency(10.0)
                            .value(self.config.timing.tolerance_ms as f64)
                            .vertical_alignment(VerticalAlignment::Center)
                            .on_value_changed(context.callback(Msg::Tolerance)).into()),
                        (7, TextBlock::new()
                            .grid_row(at(7))
                            .grid_column(2)
                            .text(format!("{} ms", self.config.timing.tolerance_ms))
                            .min_width(SETTINGS_BUTTON)
                            .vertical_alignment(VerticalAlignment::Center)
                            .tip(wrap(tr(
                                "Tolerance: titulky sedí, když se žádná replika neliší o víc. Takové zůstanou, jak jsou.",
                                "Tolerance: subtitles fit when no line is off by more. Those are left as they are.",
                            ), 50)).into()),
                        (8, heading(tr("Názvy dílů", "Episode titles")).grid_row(at(8)).vertical_alignment(VerticalAlignment::Center).into()),
                        (8, CheckBox::new()
                            .grid_row(at(8))
                            .grid_column(1)
                            .grid_column_span(2)
                            .is_checked(!self.config.naming.keep_generic_titles)
                            .content(tr("Vynechat obecné názvy („Episode 3“)", "Leave out generic titles (“Episode 3”)"))
                            .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::GenericTitles(v.unwrap_or(false))))
                            .tip(wrap(tr(
                                "Díl s názvem jako „Episode 3“, „3. díl“ nebo „Odcinek 3“ dostane jen číslo; z „Chapter 1: Cubes“ zbude „Cubes“.",
                                "An episode called “Episode 3” or “Odcinek 3” gets only its number; “Chapter 1: Cubes” becomes “Cubes”.",
                            ), 50)).into()),
                        (9, heading(tr("Mezipaměť", "Cache")).grid_row(at(9)).vertical_alignment(VerticalAlignment::Center).into()),
                        (9, TextBlock::new()
                            .grid_row(at(9))
                            .grid_column(1)
                            .text(format!("{} {}", tr("zabírá", "takes"), {
                                let mb = self.cache_size as f64 / 1_048_576.0;
                                let s = if mb < 0.1 && self.cache_size > 0 { "< 0.1 MB".to_string() } else { format!("{mb:.1} MB") };
                                if czech() { s.replace('.', ",") } else { s }
                            }))
                            .vertical_alignment(VerticalAlignment::Center)
                            .tip(wrap(tr(
                                "Odpovědi z TVmaze, časy titulků z videí a výsledky kontrol časování, aby se nemusely zjišťovat znovu.",
                                "TVmaze answers, the videos' subtitle times and timing checks, so they need not be found again.",
                            ), 50)).into()),
                        (9, Button::new()
                            .grid_row(at(9))
                            .grid_column(2)
                            .min_width(SETTINGS_BUTTON)
                            .content(tr("Vymazat", "Empty"))
                            .is_enabled(self.cache_size > 0)
                            .on_click(context.callback(|()| Msg::CacheClear)).into()),
                        (27, heading(tr("Torrenty", "Torrents")).grid_row(at(27)).vertical_alignment(VerticalAlignment::Center).into()),
                        (27, CheckBox::new()
                            .grid_row(at(27))
                            .grid_column(1)
                            .grid_column_span(2)
                            .is_checked(self.torrents_on())
                            .content(tr("Hledat a stahovat chybějící díly i nové seriály", "Find and download missing episodes and new shows"))
                            .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::TorrentsOn(v.unwrap_or(false))))
                            .tip(wrap(tr(
                                "Vyhledává vydání přes Prowlarr (zdroje se nastavují v něm) a stahuje je rovnou do knihovny pod správnými názvy. Vypnuté: v okně nic z toho není.",
                                "Looks for releases through Prowlarr (you set up its sources yourself) and downloads them straight into the library under the right names. Off: none of it is in the window.",
                            ), 50))
                            .into()),
                        (20, heading("Prowlarr").grid_row(at(20)).vertical_alignment(VerticalAlignment::Top).margin(Thickness::new(0.0, 6.0, 0.0, 0.0)).into()),
                        (20, {
                            let t = &self.config.torrents;
                            let found = episodist::prowlarr::find(t.prowlarr_url.as_deref(), t.prowlarr_key.as_deref());
                            let state = self.prowlarr_state.clone().unwrap_or_else(|| tr("Zjišťování…", "Finding out…").to_string());
                            StackPanel::new()
                                .grid_row(at(20))
                                .grid_column(1)
                                .grid_column_span(2)
                                .spacing(6.0)
                                .children(vec![
                                    StackPanel::new()
                                        .orientation(Orientation::Horizontal)
                                        .spacing(8.0)
                                        .margin(Thickness::new(0.0, 6.0, 0.0, 0.0))
                                        .children({
                                            let mut v: Vec<View> = vec![TextBlock::new().text(state).opacity(0.8).text_wrapping(TextWrapping::Wrap).vertical_alignment(VerticalAlignment::Center).into()];
                                            if found.is_none() {
                                                v.push(HyperlinkButton::new().content(tr("Stáhnout Prowlarr", "Download Prowlarr")).on_click(context.callback(|()| Msg::OpenLink("https://prowlarr.com/#downloads-v1-windows"))).into());
                                            }
                                            v
                                        })
                                        .into(),
                                    TextBox::new()
                                        .placeholder_text(tr("Adresa (jinde: http://nas:9696)", "Address (elsewhere: http://nas:9696)"))
                                        .text(t.prowlarr_url.clone().unwrap_or_default())
                                        .on_text_changed(context.callback(|v: std::rc::Rc<str>| Msg::ProwlarrUrl(v.to_string())))
                                        .into(),
                                    TextBox::new()
                                        .placeholder_text(tr("API klíč (Prowlarr → Settings → General)", "API key (Prowlarr → Settings → General)"))
                                        .text(t.prowlarr_key.clone().unwrap_or_default())
                                        .on_text_changed(context.callback(|v: std::rc::Rc<str>| Msg::ProwlarrKey(v.to_string())))
                                        .into(),
                                ] as Vec<View>)
                                .tip(wrap(tr(
                                    "Prowlarr hledá vydání ve zdrojích, které jsou v něm nastavené. Na tomto počítači se najde sám; jinde zadejte jeho adresu a API klíč.",
                                    "Prowlarr looks for releases in the sources you set up in it. On this computer it is found by itself; elsewhere give its address and API key.",
                                ), 50))
                                .into()
                        }),
                        (26, heading(tr("Na pozadí", "Background")).grid_row(at(26)).vertical_alignment(VerticalAlignment::Center).into()),
                        (26, CheckBox::new()
                            .grid_row(at(26))
                            .grid_column(1)
                            .grid_column_span(2)
                            .is_checked(self.autostart)
                            .content(tr("Stahovat po přihlášení i bez otevřeného okna", "Download after logging in, without a window open"))
                            .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::Autostart(v.unwrap_or(false))))
                            .tip(wrap(tr(
                                "Stahování běží na pozadí (ikona v oznamovací oblasti, když se něco stahuje) a po zavření oken pokračuje. Zaškrtnuté: spouští se i po přihlášení, bez otevření Episodistu, takže rozjeté stahování pokračuje a půjde ovládat z telefonu. Končí s odhlášením. (Úloha v Plánovači úloh Windows.)",
                                "Downloads run in the background (an icon in the notification area while something downloads) and go on when the windows close. Checked: they also start after logging in, without opening Episodist, so downloads going on continue and can be controlled from a phone. They end with logging out. (A task in Windows' Task Scheduler.)",
                            ), 50))
                            .into()),
                        (35, CheckBox::new()
                            .grid_row(at(35))
                            .grid_column(1)
                            .grid_column_span(2)
                            .is_checked(self.config.watch.new_episodes)
                            .content(tr("Upozorňovat na nové díly seriálů v knihovně", "Tell of new episodes of the library's shows"))
                            .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::WatchNew(v.unwrap_or(false))))
                            .tip(wrap(tr(
                                "Jednou denně (ve 4:00 UTC, nebo hned po spuštění, když počítač tou dobou neběžel) se knihovna porovná s TVmaze. Nově vyšlé díly, které v ní chybí, se ohlásí v oznamovací oblasti a v telefonu (tiché oznámení). Nic se samo nestahuje.",
                                "Once a day (at 4:00 UTC, or as soon as the computer runs after) the library is compared with TVmaze. Episodes newly aired that it lacks are told in the notification area and on the phone (a quiet notification). Nothing is downloaded by itself.",
                            ), 50))
                            .into()),
                        (21, heading(tr("Kvalita", "Quality")).grid_row(at(21)).vertical_alignment(VerticalAlignment::Center).into()),
                        (21, StackPanel::new()
                            .grid_row(at(21))
                            .grid_column(1)
                            .grid_column_span(2)
                            .orientation(Orientation::Horizontal)
                            .spacing(12.0)
                            .children(
                                QUALITIES
                                    .iter()
                                    .map(|&q| -> View {
                                        CheckBox::new()
                                            .min_width(0.0)
                                            .is_checked(self.config.torrents.prefs.qualities.iter().any(|x| x.eq_ignore_ascii_case(q)))
                                            .content(q)
                                            .on_is_checked_changed(context.callback(move |v: Option<bool>| Msg::Quality(q, v.unwrap_or(false))))
                                            .into()
                                    })
                                    .collect::<Vec<View>>(),
                            )
                            .tip(wrap(tr(
                                "Jen tyhle kvality se stahují; vyšší má přednost. Celá série se stahuje v jedné kvalitě.",
                                "Only these qualities are downloaded; the higher first. A whole season comes in one quality.",
                            ), 50))
                            .into()),
                        (22, heading(tr("Zvuk", "Sound")).grid_row(at(22)).vertical_alignment(VerticalAlignment::Center).into()),
                        (22, {
                            // the original; a dub in one of the subtitle languages (else the original); any
                            let langs: Vec<(String, String)> = self
                                .subtitle_languages()
                                .iter()
                                .filter_map(|l| SUBTITLE_LANGUAGES.iter().find(|(c, _, _)| c == l))
                                .map(|(_, cs, en)| (en.to_lowercase(), tr(cs, en).to_string()))
                                .collect();
                            let mut options: Vec<(Vec<String>, String)> = vec![(vec!["original".into()], tr("Originální", "Original").to_string())];
                            for (code, name) in &langs {
                                options.push((vec![code.clone(), "original".into()], format!("{name}, {}", tr("jinak originální", "else the original"))));
                            }
                            options.push((vec!["any".into()], tr("Jakýkoli", "Any").to_string()));
                            let now = &self.config.torrents.prefs.sounds;
                            let at_now = options.iter().position(|(v, _)| v.iter().map(|x| x.to_lowercase()).eq(now.iter().map(|x| x.to_lowercase())));
                            let values: Vec<Vec<String>> = options.iter().map(|(v, _)| v.clone()).collect();
                            ComboBox::new()
                                .grid_row(at(22))
                                .grid_column(1)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .items_source(options.iter().map(|(_, n)| n.clone()).collect::<Vec<String>>())
                                .selected_index(at_now)
                                .on_selection_changed(context.callback(move |i: Option<usize>| match i.and_then(|i| values.get(i)) {
                                    Some(v) => Msg::Sound(v.clone()),
                                    None => Msg::Nothing,
                                }))
                                .tip(wrap(tr(
                                    "Jaký zvuk musí stažené video mít. Pozná se z hlavičky videa, jakmile je stažený jeho začátek; špatné vydání se zahodí a zkusí se další.",
                                    "The sound a downloaded video must have. Told from the video's header as soon as its start is there; a wrong release is dropped and the next one tried.",
                                ), 50))
                                .into()
                        }),
                        (28, heading(tr("Zdroj", "Source")).grid_row(at(28)).vertical_alignment(VerticalAlignment::Center).into()),
                        (28, {
                            let now = &self.config.torrents.prefs.sources;
                            let same = |o: &[&str]| o.iter().map(|x| x.to_lowercase().replace(' ', "")).eq(now.iter().map(|x| x.to_lowercase().replace(' ', "")));
                            let at_now = SOURCE_ORDERS.iter().position(|(_, _, o)| same(o));
                            let mut names: Vec<String> = SOURCE_ORDERS.iter().map(|(cs, en, _)| tr(cs, en).to_string()).collect();
                            // set otherwise (by hand in config.json): shown as it is
                            if at_now.is_none() {
                                names.push(format!("{}: {}", tr("Vlastní", "Own"), now.join(", ")));
                            }
                            ComboBox::new()
                                .grid_row(at(28))
                                .grid_column(1)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .items_source(names)
                                .selected_index(Some(at_now.unwrap_or(SOURCE_ORDERS.len())))
                                .on_selection_changed(context.callback(|i: Option<usize>| match i.filter(|i| *i < SOURCE_ORDERS.len()) {
                                    Some(i) => Msg::Sources(i),
                                    None => Msg::Nothing,
                                }))
                                .tip(wrap(tr(
                                    "Odkud vydání pochází, v pořadí přednosti (lomítko: stejné místo, rozhodne kodek). WEB-DL: stažené ze streamovací služby beze změny. BluRay: z disku Blu-ray, oficiální kvalita. WEB: obecné označení webového vydání, většinou WEB-DL. WEBRip: zachycené při přehrávání a znovu zakódované, o kousek horší. HDTV: záznam televizního vysílání. Zdroj, který v pořadí není, se nabídne s výstrahou.",
                                    "Where a release comes from, in order of preference (a slash: one place, the codec decides). WEB-DL: downloaded from a streaming service as it is. BluRay: from a Blu-ray disc, the official quality. WEB: a web release in general, mostly WEB-DL. WEBRip: captured while playing and encoded again, a little worse. HDTV: recorded from TV. A source not in the order is offered with a warning.",
                                ), 50))
                                .into()
                        }),
                        (23, heading(tr("Kodek", "Codec")).grid_row(at(23)).vertical_alignment(VerticalAlignment::Center).into()),
                        (23, {
                            let now = &self.config.torrents.prefs.codecs;
                            let at_now = CODEC_ORDERS.iter().position(|(_, _, o)| o.iter().map(|x| x.to_lowercase()).eq(now.iter().map(|x| x.to_lowercase())));
                            let mut names: Vec<String> = CODEC_ORDERS.iter().map(|(cs, en, _)| tr(cs, en).to_string()).collect();
                            // set otherwise (by hand in config.json): shown as it is
                            if at_now.is_none() {
                                names.push(format!("{}: {}", tr("Vlastní", "Own"), now.join(", ")));
                            }
                            ComboBox::new()
                                .grid_row(at(23))
                                .grid_column(1)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .items_source(names)
                                .selected_index(Some(at_now.unwrap_or(CODEC_ORDERS.len())))
                                .on_selection_changed(context.callback(|i: Option<usize>| match i.filter(|i| *i < CODEC_ORDERS.len()) {
                                    Some(i) => Msg::Codecs(i),
                                    None => Msg::Nothing,
                                }))
                                .tip(wrap(tr(
                                    "Kterému kodeku dát přednost. Dostupnost (seedy) rozhoduje dřív; starší televize nemusí přehrát H.265 10bit ani AV1.",
                                    "Which codec comes first. Availability (seeders) counts before it; an older TV may not play H.265 10-bit or AV1.",
                                ), 50))
                                .into()
                        }),
                        (34, heading(tr("Spojení zvenku", "Peers reaching in")).grid_row(at(34)).vertical_alignment(VerticalAlignment::Top).margin(Thickness::new(0.0, 6.0, 0.0, 0.0)).into()),
                        (34, {
                            // whether peers reach the downloads (the router's port), and the warning
                            let state = match &self.network {
                                Some((Some(true), port, _)) => format!("{} {port}.", tr("V pořádku: lidé se k Episodistu dostanou na portu", "Fine: peers reach Episodist on port")),
                                Some((Some(false), port, address)) => {
                                    if czech() {
                                        format!("Router nepustí spojení na port {port}: zapněte na něm UPnP (doporučeno), nebo přesměrujte port {port} (TCP i UDP) na {address}.")
                                    } else {
                                        format!("The router lets no connections in to port {port}: turn UPnP on in it (recommended), or forward port {port} (TCP and UDP) to {address}.")
                                    }
                                }
                                _ => tr("Zjišťování…", "Finding out…").to_string(),
                            };
                            StackPanel::new()
                                .grid_row(at(34))
                                .grid_column(1)
                                .grid_column_span(2)
                                .spacing(6.0)
                                .margin(Thickness::new(0.0, 6.0, 0.0, 0.0))
                                .children((
                                    TextBlock::new().text(state).text_wrapping(TextWrapping::Wrap),
                                    // (only when its page answers)
                                    match self.router_page.clone() {
                                        Some(url) => HyperlinkButton::new()
                                            .content(format!("{} ({})", tr("Otevřít nastavení routeru", "Open the router's settings"), url.trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/')))
                                            .on_click(context.callback(move |()| Msg::OpenUrl(url.clone())))
                                            .into(),
                                        None => View::from(Border::new()),
                                    },
                                    CheckBox::new()
                                        .is_checked(!self.config.network_warning_off)
                                        .content(tr("Upozornit v okně, když router nepouští spojení", "Warn in the window when the router lets no connections in"))
                                        .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::NetworkWarningOff(!v.unwrap_or(true)))),
                                ))
                                .into()
                        }),
                        (29, heading(tr("Dynamický rozsah", "Dynamic range")).grid_row(at(29)).vertical_alignment(VerticalAlignment::Center).into()),
                        (29, {
                            let now = &self.config.torrents.prefs.ranges;
                            let at_now = RANGE_ORDERS.iter().position(|(_, _, o)| o.iter().map(|x| x.to_lowercase()).eq(now.iter().map(|x| x.to_lowercase())));
                            let mut names: Vec<String> = RANGE_ORDERS.iter().map(|(cs, en, _)| tr(cs, en).to_string()).collect();
                            // set otherwise (by hand in config.json): shown as it is
                            if at_now.is_none() {
                                names.push(format!("{}: {}", tr("Vlastní", "Own"), now.join(", ")));
                            }
                            ComboBox::new()
                                .grid_row(at(29))
                                .grid_column(1)
                                .horizontal_alignment(HorizontalAlignment::Stretch)
                                .items_source(names)
                                .selected_index(Some(at_now.unwrap_or(RANGE_ORDERS.len())))
                                .on_selection_changed(context.callback(|i: Option<usize>| match i.filter(|i| *i < RANGE_ORDERS.len()) {
                                    Some(i) => Msg::Ranges(i),
                                    None => Msg::Nothing,
                                }))
                                .tip(wrap(tr(
                                    "Kterému obrazu dát přednost (rozhoduje až po kvalitě obrazu a kodeku). SDR: obyčejný obraz, přehraje ho cokoli. HDR10: větší rozsah jasu a barev, přehraje ho každá HDR televize; jinde se převede. Dolby Vision: formát HDR od Dolby; vydání jen v Dolby Vision ukáže zařízení bez jeho podpory se špatnými barvami, vydání „DV HDR“ má i HDR10. Co v pořadí není, přijde až nakonec.",
                                    "Which picture comes first (after the picture's quality and the codec). SDR: an ordinary picture, anything plays it. HDR10: a wider range of brightness and colour, every HDR TV plays it; elsewhere converted. Dolby Vision: Dolby's HDR format; a release in Dolby Vision alone shows wrong colours where it is not supported, a \"DV HDR\" one has HDR10 too. What the order lacks comes last.",
                                ), 50))
                                .into()
                        }),
                        // the phone app: on, the firewall, pairing (a QR code), the phones paired
                        (30, heading(tr("Ovládání", "Control")).grid_row(at(30)).vertical_alignment(VerticalAlignment::Center).into()),
                        (30, CheckBox::new()
                            .grid_row(at(30))
                            .grid_column(1)
                            .grid_column_span(2)
                            .is_checked(self.config.remote.enabled)
                            .content(tr("Z telefonu v domácí síti", "From a phone on the home network"))
                            .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::RemoteOn(v.unwrap_or(false))))
                            .tip(wrap(tr(
                                "Aplikace Episodist v telefonu ovládá stahování na tomto počítači: vidí, co se stahuje, hledá a stahuje seriály. Jen z místní sítě, nikdy z internetu, a jen spárované telefony.",
                                "The Episodist app on a phone controls the downloads on this computer: it sees what downloads, finds and downloads shows. From the local network only, never the internet, and paired phones only.",
                            ), 50))
                            .into()),
                        (31, heading(tr("Firewall", "Firewall")).grid_row(at(31)).vertical_alignment(VerticalAlignment::Center).into()),
                        (31, TextBlock::new()
                            .grid_row(at(31))
                            .grid_column(1)
                            .vertical_alignment(VerticalAlignment::Center)
                            .text_wrapping(TextWrapping::Wrap)
                            .text(match self.firewall_open {
                                Some(true) => format!("{} {})", tr("Příchozí připojení povolena (port", "Incoming connections allowed (port"), self.config.remote.port),
                                Some(false) => tr("Blokuje příchozí připojení: povolte je", "It blocks incoming connections: allow them").to_string(),
                                None => tr("Zjišťování…", "Finding out…").to_string(),
                            })
                            .into()),
                        (31, if self.firewall_open == Some(false) {
                            Button::new()
                                .grid_row(at(31))
                                .grid_column(2)
                                .min_width(SETTINGS_BUTTON)
                                .content(tr("Povolit", "Allow"))
                                .on_click(context.callback(|()| Msg::FirewallAllow))
                                .tip(wrap(tr("Windows se zeptá na oprávnění správce. Pravidlo pustí jen Episodist na jeho portu; z internetu ho stejně nikdo neovládá.", "Windows asks for an administrator. The rule lets in Episodist alone on its port; nobody controls it from the internet anyway."), 50))
                                .into()
                        } else {
                            Border::new().grid_row(at(31)).grid_column(2).into()
                        }),
                        (32, heading(tr("Spárovat", "Pair")).grid_row(at(32)).vertical_alignment(VerticalAlignment::Top).margin(Thickness::new(0.0, 6.0, 0.0, 0.0)).into()),
                        (32, self.pairing_view(at(32), context)),
                        (33, heading(tr("Spárované", "Paired")).grid_row(at(33)).vertical_alignment(VerticalAlignment::Top).margin(Thickness::new(0.0, 6.0, 0.0, 0.0)).into()),
                        (33, {
                            let rows: Vec<View> = if self.devices.is_empty() {
                                vec![TextBlock::new().text(tr("Žádný telefon", "No phone")).opacity(0.6).margin(Thickness::new(0.0, 6.0, 0.0, 0.0)).into()]
                            } else {
                                self.devices
                                    .iter()
                                    .map(|d| -> View {
                                        let key = d.key.clone();
                                        Grid::new()
                                            .columns([GridLength::STAR, GridLength::Auto])
                                            .children((
                                                TextBlock::new().text(d.name.clone()).vertical_alignment(VerticalAlignment::Center).text_trimming(TextTrimming::CharacterEllipsis),
                                                Button::new()
                                                    .grid_column(1)
                                                    .style(ButtonStyle::Subtle)
                                                    .content(tr("Odebrat", "Remove"))
                                                    .on_click(context.callback(move |()| Msg::RemoteForget(key.clone())))
                                                    .tip(tr("Telefon už nebude moct nic ovládat (spárovat jde znovu)", "The phone controls nothing any more (it can be paired again)")),
                                            ))
                                            .into()
                                    })
                                    .collect()
                            };
                            StackPanel::new().grid_row(at(33)).grid_column(1).grid_column_span(2).spacing(2.0).children(rows).into()
                        }),
                        ]
                        .into_iter()
                        .filter(|(n, _): &(i32, View)| rows.contains(n))
                        .map(|(_, v)| v)
                        .collect::<Vec<View>>(),
                    ),
                ))),
                // its own Close, as wide as the window's Cancel (the dialog's would take half its width)
                Button::new()
                    .grid_row(1)
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .min_width(SETTINGS_BUTTON)
                    .margin(Thickness::new(0.0, 16.0, 0.0, 0.0))
                    .content(tr("Zavřít", "Close"))
                    .on_click(context.callback(|()| Msg::SettingsClosed)),
            )))
            .on_closed(context.callback(|_: ContentDialogResult| Msg::SettingsClosed))
    }

    /// The episodes of `show` had already, by season: in the window, and in the library's season
    /// folders (their videos' names).
    fn episodes_had(&self, show: &episodist::tvmaze::Show, seasons: &[u32]) -> HashMap<u32, Vec<u32>> {
        let mut have = self.present_episodes(show.id);
        let (Some(root), Some(engine)) = (self.config.library.root.clone(), self.any_engine()) else { return have };
        let library = episodist::plan::Library { root, structure: self.config.library.structure.clone(), move_files: true };
        for &season in seasons {
            let Some(dir) = episodist::plan::library_dir(&library, show, season, &engine.rules, self.config.naming.windows_compatible) else { continue };
            let list = have.entry(season).or_default();
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                // (one playing while it still downloads, under its name already: not had yet)
                if !is_video(&p) || episodist::download::playable_kept(&p) {
                    continue;
                }
                let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if let Some(ep) = engine.rules.parse_episode(&stem, Some(season), Some(&show.name))
                    && ep.season.is_none_or(|s| s == season)
                {
                    list.extend(ep.episodes);
                }
            }
            list.sort_unstable();
            list.dedup();
        }
        have
    }

    /// Sections for season folders opened from a downloads' bar that have no episode yet (only
    /// parts): the show's header and its downloads' rows.
    fn add_download_sections(&mut self) {
        for (dir, show) in &self.download_dirs {
            let there = self.plans.iter().any(|p| p.dir == *dir || target_dir(p) == *dir);
            if self.paths.contains(dir) && !there {
                self.plans.push(GroupPlan {
                    dir: dir.clone(),
                    hint: Default::default(),
                    show: Some(show.clone()),
                    reason: DOWNLOADING.to_string(),
                    chosen_by_user: false,
                    items: Vec::new(),
                    error: None,
                });
            }
        }
    }

    /// The seasons a section's episodes are of; a section with none yet (being downloaded
    /// into): those of its downloads.
    fn plan_seasons(&self, plan: &GroupPlan) -> Vec<u32> {
        let mut seasons: Vec<u32> = plan.items.iter().filter_map(|i| i.episode.as_ref().map(|e| e.season)).collect();
        if seasons.is_empty()
            && plan.reason == DOWNLOADING
            && let Some(show) = plan.show.as_ref().map(|s| s.id)
        {
            seasons = self.download_info.iter().filter(|(k, (_, t))| k.0 == show && t.parent() == Some(plan.dir.as_path())).map(|(k, _)| k.1).collect();
        }
        seasons.sort_unstable();
        seasons.dedup();
        seasons
    }

    /// Whether a show's downloads are in the window (a section of its show for each folder they
    /// go to).
    fn downloads_shown(&self, show: u64) -> bool {
        let dirs: HashSet<PathBuf> = self.download_info.iter().filter(|(k, _)| k.0 == show).filter_map(|(_, (_, t))| t.parent().map(Path::to_path_buf)).collect();
        !dirs.is_empty() && dirs.iter().all(|d| self.plans.iter().any(|p| p.show.as_ref().is_some_and(|s| s.id == show) && (p.dir == *d || target_dir(p) == *d)))
    }

    /// Looks for the dialog's show's `seasons` (their episodes not had yet) in the background.
    fn find_new_show(&mut self, seasons: &[u32], context: &ComponentContext<Self>) {
        let engine = self.any_engine();
        let (Some(engine), Some(n)) = (engine, &mut self.new_show) else { return };
        let Some(show) = n.show.clone() else { return };
        let mut seasons = seasons.to_vec();
        seasons.sort_unstable();
        let show_id = show.id;
        for s in &seasons {
            n.hunts.insert(*s, SeasonSearch::Searching);
        }
        // what is had already (the window, the library's season folders): not again
        let present: HashMap<u32, Vec<u32>> = n.have.clone();
        // the group the seasons' episodes came from: taken for the others too, when it has them
        if let Some(root) = self.config.library.root.clone() {
            let library = episodist::plan::Library { root, structure: self.config.library.structure.clone(), move_files: true };
            for &season in &seasons {
                if let Some(g) = episodist::missing::library_group(&library, &show, season, &engine.rules, self.config.naming.windows_compatible) {
                    n.groups.insert(season, g);
                }
            }
        }
        let groups = n.groups.clone();
        let prowlarr = episodist::prowlarr::find(self.config.torrents.prowlarr_url.as_deref(), self.config.torrents.prowlarr_key.as_deref());
        let prefs = self.config.torrents.prefs.clone();
        // the seasons' subtitles too (whether there are any, in each language): searched, nothing
        // downloaded
        if self.config.subtitles.download
            && let Some(imdb) = show.externals.imdb.clone()
        {
            for s in &seasons {
                n.subs_found.insert(*s, None);
            }
            let (key, languages, seasons, report) = (self.config.subtitles.opensubtitles_key.clone(), self.subtitle_languages(), seasons.clone(), context.completion());
            std::thread::spawn(move || {
                let sites = episodist::subtitles::set_up(&key);
                for s in seasons {
                    let found = episodist::subtitles::season_coverage(&sites, &imdb, s, &languages);
                    let _ = report.clone().complete(Msg::NewShowSubsFound(show_id, Arc::new(Mutex::new(Some((s, found))))));
                }
            });
        }
        let report = context.completion();
        std::thread::spawn(move || {
            let found: Mutex<Vec<episodist::prowlarr::Release>> = Mutex::new(Vec::new());
            let tell = |season: u32, h: SeasonSearch| {
                if let SeasonSearch::Done { found: f, .. } = &h {
                    found.lock().unwrap().extend(f.iter().cloned());
                }
                let _ = report.clone().complete(Msg::NewShowHunted(show_id, Arc::new(Mutex::new(Some((season, h))))));
            };
            redraw_on_phases(show.id, &seasons, &|| {
                let _ = report.clone().complete(Msg::Nothing);
            }, &|| search_seasons(&engine.client, &show, &seasons, &present, &groups, prowlarr.as_ref(), &prefs, &tell));
            redraw_while_asked(&found.into_inner().unwrap(), &|| {
                let _ = report.clone().complete(Msg::Nothing);
            });
        });
    }

    /// A subtitle language in the "Download a show" dialog: what was found for the seasons checked
    /// ("k 18 z 20 dílů", "zatím žádné", "hledání…"; None: no season checked), and whether it is
    /// checked (by hand, else when some were found or are still looked for).
    fn new_show_subs(&self, language: &str) -> (Option<String>, bool) {
        let Some(n) = &self.new_show else { return (None, false) };
        let chosen: Vec<u32> = n.seasons.iter().map(|(s, _)| *s).filter(|s| n.chosen.contains(s)).collect();
        let (status, found_any) = if chosen.is_empty() {
            (None, true)
        } else if chosen.iter().any(|s| !matches!(n.subs_found.get(s), Some(Some(_)))) {
            (Some(tr("hledání…", "looking…").to_string()), true)
        } else {
            // of the episodes to get (aired, not had), those with subtitles in the language
            let (mut total, mut with) = (0usize, 0usize);
            for (s, list) in n.seasons.iter().filter(|(s, _)| chosen.contains(s)) {
                let have = n.have.get(s).cloned().unwrap_or_default();
                let found = n.subs_found.get(s).cloned().flatten().and_then(|f| f.get(language).cloned()).unwrap_or_default();
                for (e, _) in list.iter().filter(|(e, _)| !have.contains(e)) {
                    total += 1;
                    if found.contains(e) {
                        with += 1;
                    }
                }
            }
            match with {
                0 => (Some(tr("zatím žádné", "none yet").to_string()), false),
                w if w == total => (Some(tr("pro všechny díly", "for every episode").to_string()), true),
                w => (Some(format!("{} {w} {} {}", tr("pro", "for"), tr("z", "of"), episodes_of(total))), true),
            }
        };
        (status, n.subs_set.get(language).copied().unwrap_or(found_any))
    }

    /// TVmaze and the rules: the window's (when folders are open), else made now (an empty
    /// window, for the "Download a show" dialog).
    fn any_engine(&self) -> Option<Arc<Engine>> {
        if let Some(e) = &self.engine {
            return Some(e.clone());
        }
        let rules = Rules::new(&self.config.advanced.episode_patterns, &self.config.folders.season_patterns).ok()?;
        Some(Arc::new(Engine { client: episodist::tvmaze::new_client(false), rules, groups: Vec::new() }))
    }

    /// The sound's languages a show's video may have (checked by its header); "any": none.
    fn sound_for(&self, show: &episodist::tvmaze::Show) -> Vec<String> {
        let original = show.language.as_deref().and_then(episodist::sync::language_code).map(str::to_string);
        let sounds = &self.config.torrents.prefs.sounds;
        if sounds.iter().any(|x| x.eq_ignore_ascii_case("any")) {
            return Vec::new();
        }
        sounds
            .iter()
            .filter_map(|x| if x.eq_ignore_ascii_case("original") { original.clone() } else { episodist::sync::language_code(x).map(str::to_string) })
            .chain(original.clone())
            .collect()
    }

    /// Sends what the "Download a show" dialog found to the downloading process: each episode
    /// into its season's folder in the library, named by the format.
    fn download_new_show(&mut self, context: &ComponentContext<Self>) {
        let Some(n) = &self.new_show else { return };
        let Some(show) = n.show.clone() else { return };
        if self.config.library.root.is_none() {
            return;
        }
        let imdb = show.externals.imdb.clone().unwrap_or_default();
        let languages: Vec<String> = if self.config.subtitles.download && !imdb.is_empty() {
            self.subtitle_languages().into_iter().filter(|l| self.new_show_subs(l).1).collect()
        } else {
            Vec::new()
        };
        let mut chosen: Vec<(episodist::prowlarr::Release, AutoDownload)> = Vec::new();
        // (the seasons checked only; lowest season and episode first)
        let mut seasons: Vec<(&u32, &SeasonSearch)> = n.hunts.iter().filter(|(s, _)| n.chosen.contains(s)).collect();
        seasons.sort_by_key(|(s, _)| **s);
        for (&season, hunt) in seasons {
            // the release taken for the season (chosen, else what was found best), episode by episode
            let (options, ranked) = season_options(hunt, season, &self.config.torrents.prefs);
            let Some(option) = season_option(hunt, &options, n.pick.get(&season)) else { continue };
            let taken = option_releases(hunt, &ranked, &option);
            let SeasonSearch::Done { missing, .. } = hunt else { continue };
            for m in missing {
                let Some((_, c)) = taken.iter().find(|(e, _)| *e == m.episode) else { continue };
                let k = (show.id, season, m.episode);
                let subtitles: Vec<(u32, u32, String)> = languages.iter().map(|l| (season, m.episode, l.clone())).collect();
                match chosen.iter_mut().find(|(r, _)| r.title == c.release.title) {
                    Some((_, a)) => {
                        a.keys.push(k);
                        a.subtitles.extend(subtitles);
                    }
                    None => chosen.push((c.release.clone(), AutoDownload { keys: vec![k], subtitles, alternatives: Vec::new() })),
                }
            }
        }
        if chosen.is_empty() {
            return;
        }
        self.new_show = None;
        // (as torrents dropped: their files read, planned, their chosen episodes downloaded)
        self.download_releases(&show, chosen, context);
    }

    /// The release taken for a season checked in the "Download a show" dialog (one of them, when
    /// its episodes come from several).
    fn new_show_release(&self, season: u32) -> Option<episodist::prowlarr::Release> {
        let n = self.new_show.as_ref()?;
        let hunt = n.hunts.get(&season)?;
        let (options, ranked) = season_options(hunt, season, &self.config.torrents.prefs);
        let option = season_option(hunt, &options, n.pick.get(&season))?;
        option_releases(hunt, &ranked, &option).into_iter().next().map(|(_, c)| c.release)
    }

    /// The torrents of the releases chosen read (their files: what subtitles they bring), each
    /// once, in the background.
    fn look_brought(&mut self, context: &ComponentContext<Self>) {
        let languages = self.subtitle_languages();
        let Some(n) = &self.new_show else { return };
        let mut seasons: Vec<u32> = n.chosen.iter().copied().collect();
        seasons.sort_unstable();
        let releases: Vec<episodist::prowlarr::Release> = seasons.iter().filter_map(|s| self.new_show_release(*s)).collect();
        for release in releases {
            let Some(n) = &mut self.new_show else { return };
            if n.brought.contains_key(&release.title) {
                continue;
            }
            n.brought.insert(release.title.clone(), Brought::Looking);
            let report = context.completion();
            let languages = languages.clone();
            std::thread::spawn(move || {
                let b = match episodist::download::Source::of(&release).map(|s| episodist::download::files_of(&s, Duration::from_secs(90), &|| false)) {
                    Some(Ok(files)) => Brought::Found(episodist::download::subtitles_brought(&files, &languages)),
                    _ => Brought::Unknown,
                };
                let _ = report.complete(Msg::NewShowBrought(release.title.clone(), Arc::new(Mutex::new(Some(b)))));
            });
        }
    }

    /// A torrent (or a video's address) in the window as a folder is: its files read (a .torrent's
    /// at once, a magnet link's from others, many at once), then planned (as `show` when known);
    /// `auto`: its chosen episodes checked and downloaded as soon as they are planned.
    fn add_source(&mut self, id: &str, release: episodist::prowlarr::Release, show: Option<u64>, auto: Option<AutoDownload>, context: &ComponentContext<Self>) {
        let root = episodist::plan::torrent_root(id);
        if self.torrents.contains_key(&root) {
            return;
        }
        let Some(source) = episodist::download::Source::of(&release) else {
            self.error = Some(format!("{} „{}“", tr("Vydání nemá odkaz ke stažení:", "The release has no link to download:"), release.title));
            return;
        };
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // a video's own address: its one file known at once (its name), nothing to read
        if let episodist::download::Source::Direct(_) = source {
            episodist::plan::set_virtual(&root, std::slice::from_ref(&release.title));
            self.torrents.insert(root.clone(), TorrentSource { release, reading: false, error: None, stop, show, auto, notice: None, hash: None });
            self.paths.push(root);
            self.unchecked = self.unchecked_now();
            self.load(context);
            return;
        }
        self.torrents.insert(root.clone(), TorrentSource { release, reading: true, error: None, stop: stop.clone(), show, auto, notice: None, hash: None });
        // its files (as long as it takes, or until it leaves the window)
        let report = context.completion();
        std::thread::spawn(move || {
            let files = episodist::download::files_and_hash_of(&source, Duration::from_secs(24 * 3600), &|| stop.load(std::sync::atomic::Ordering::Relaxed)).map_err(|e| format!("{e:#}"));
            let _ = report.complete(Msg::TorrentFiles(root, Arc::new(Mutex::new(Some(files)))));
        });
    }

    /// Releases chosen to download (in "Download a show", or found missing): each in the window
    /// as a torrent, its chosen episodes downloaded as soon as its files are planned.
    fn download_releases(&mut self, show: &Show, chosen: Vec<(episodist::prowlarr::Release, AutoDownload)>, context: &ComponentContext<Self>) {
        self.job_shows.insert(show.id, show.name.clone());
        for (release, auto) in chosen {
            // (a source giving one hash, or none, for all its releases: told apart by the rest)
            let id = match release.info_hash.as_deref().filter(|h| !h.trim().is_empty() && h.trim().chars().any(|c| c != '0')) {
                Some(h) => h.to_lowercase(),
                None => format!("{:016x}", format!("{}|{:?}|{:?}", release.title, release.magnet_url, release.download_url).bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))),
            };
            self.add_source(&id, release, Some(show.id), Some(auto), context);
        }
    }

    /// The torrents chosen to download whose files are planned: their chosen episodes checked
    /// (the rest not) and sent; one without any of them: said in its bar.
    fn start_auto(&mut self, context: &ComponentContext<Self>) {
        let ready: Vec<PathBuf> = self
            .torrents
            .iter()
            .filter(|(r, t)| t.auto.as_ref().is_some_and(|a| !a.keys.is_empty()) && !t.reading && t.error.is_none() && self.paths.contains(r) && self.plans.iter().any(|p| p.items.iter().any(|i| i.src.starts_with(r))))
            .map(|(r, _)| r.clone())
            .collect();
        let mut send = Vec::new();
        for root in ready {
            let Some(auto) = self.torrents.get_mut(&root).and_then(|t| t.auto.take()) else { continue };
            // the chosen episodes it has; those needing a decision (had already, in another
            // torrent or folder too, another file where it goes)
            let (mut found, mut doubtful) = (HashSet::new(), false);
            for plan in &mut self.plans {
                let show = plan.show.as_ref().map(|s| s.id);
                for i in plan.items.iter_mut().filter(|i| i.src.starts_with(&root)) {
                    let keys: Vec<(u64, u32, u32)> = match (show, &i.episode) {
                        (Some(s), Some(e)) => e.episodes.iter().map(|n| (s, e.season, *n)).collect(),
                        _ => Vec::new(),
                    };
                    let chosen = matches!(i.action, Action::Rename(_)) && is_video(&i.src) && keys.iter().any(|k| auto.keys.contains(k));
                    let clear = chosen && i.note.is_none() && matches!(i.clash, Clash::None);
                    if chosen {
                        found.extend(keys);
                        doubtful |= !clear;
                    }
                    i.checked = clear;
                    for c in &mut i.companions {
                        c.checked = clear;
                    }
                }
            }
            let missing = auto.keys.iter().filter(|k| !found.contains(k)).count();
            let Some(t) = self.torrents.get_mut(&root) else { continue };
            if found.is_empty() {
                t.error = Some(tr("Torrent neobsahuje díly, které byly vybrány.", "The torrent has none of the episodes chosen.").to_string());
            } else if doubtful || missing > 0 {
                // (nothing sent by itself: the user checks and downloads)
                let mut why = tr("Některé díly potřebují rozhodnutí: zkontrolujte je a stiskněte Stáhnout.", "Some episodes need a decision: check them and press Download.").to_string();
                if missing > 0 {
                    why = format!("{why} {} {missing}.", tr("Vybraných dílů, které torrent nemá:", "Episodes chosen the torrent does not have:"));
                }
                t.notice = Some(why);
                t.auto = Some(AutoDownload { keys: Vec::new(), ..auto });
            } else {
                t.auto = Some(auto);
                send.push(root);
            }
        }
        if !send.is_empty() {
            self.start_torrent_downloads(Some(&send), context);
        }
    }

    /// Files and folders dropped on the window or pasted: listed (a .torrent: opened as a
    /// torrent, its files listed instead).
    fn add_given_paths(&mut self, paths: Vec<PathBuf>, context: &ComponentContext<Self>) {
        let mut added = false;
        for path in paths {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent")) {
                self.update(Msg::TorrentGiven(Given::File(path)), context);
                continue;
            }
            // (a folder's torrents: opened as its folders are)
            if path.is_dir() {
                for t in torrents_in(&path) {
                    self.update(Msg::TorrentGiven(Given::File(t)), context);
                }
            }
            if !self.paths.contains(&path) {
                self.paths.push(path);
                added = true;
            }
        }
        if added {
            self.unchecked = self.unchecked_now();
            self.load(context);
        }
    }

    /// A given torrent taken out of the window (its rows, its files' list).
    fn forget_torrent(&mut self, root: &Path, context: &ComponentContext<Self>) {
        if let Some(t) = self.torrents.remove(root) {
            t.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        episodist::plan::forget_virtual(root);
        if let Some(at) = self.paths.iter().position(|p| p == root) {
            self.paths.remove(at);
            self.unchecked = self.unchecked_now();
            self.load(context);
        }
    }

    /// The episodes of the torrents in the window (their rows checked).
    fn torrent_keys(&self) -> HashSet<(u64, u32, u32)> {
        self.plans
            .iter()
            .filter_map(|p| Some((p.show.as_ref()?.id, p)))
            .flat_map(|(show, p)| p.items.iter().filter(|i| i.checked && is_video(&i.src) && episodist::plan::is_virtual(&i.src)).filter_map(move |i| i.episode.as_ref().map(|e| (show, e))))
            .flat_map(|(show, e)| e.episodes.iter().map(move |n| (show, e.season, *n)))
            .collect()
    }

    /// The torrents' episodes checked: a job for each torrent (its episodes to their places by
    /// the format).
    fn torrent_jobs(&self) -> Vec<(PathBuf, Job, episodist::tvmaze::Show)> {
        let languages = self.subtitle_languages();
        let mut out: Vec<(PathBuf, Job, episodist::tvmaze::Show)> = Vec::new();
        for plan in &self.plans {
            let Some(show) = &plan.show else { continue };
            for i in plan.items.iter().filter(|i| i.checked && is_video(&i.src)) {
                let Some(root) = self.torrents.keys().find(|r| i.src.starts_with(r)) else { continue };
                let (Action::Rename(dst), Some(e)) = (&i.action, &i.episode) else { continue };
                let Some(&episode) = e.episodes.first() else { continue };
                let k = (show.id, e.season, episode);
                if self.downloads.get(&k).is_some_and(|d| d.is_running()) {
                    continue;
                }
                let target = episodist::download::Wanted { season: e.season, episode, stem: dst.with_extension("") };
                match out.iter_mut().find(|(r, ..)| r == root) {
                    Some((_, j, _)) => {
                        j.keys.push(k);
                        j.targets.push(target);
                    }
                    None => {
                        let imdb = show.externals.imdb.clone().unwrap_or_default();
                        let job = Job {
                            release: self.torrents[root].release.clone(),
                            alternatives: Vec::new(),
                            show: show.name.clone(),
                            keys: vec![k],
                            targets: vec![target],
                            sound: self.sound_for(show),
                            languages: languages.clone(),
                            imdb,
                            subtitles: Vec::new(),
                            paused: false,
                            done: false,
                            size: 0,
                        };
                        out.push((root.clone(), job, show.clone()));
                    }
                }
            }
        }
        for (root, j, _) in &mut out {
            match self.torrents.get(root).and_then(|t| t.auto.as_ref()) {
                // (chosen to download: the subtitles chosen with it, its stand-ins)
                Some(auto) => {
                    j.subtitles = auto.subtitles.iter().filter(|(s, e, _)| j.keys.iter().any(|k| k.1 == *s && k.2 == *e)).cloned().collect();
                    j.alternatives = auto.alternatives.clone();
                }
                None if self.config.subtitles.download && !j.imdb.is_empty() => {
                    j.subtitles = j.keys.iter().flat_map(|k| languages.iter().map(move |l| (k.1, k.2, l.clone()))).collect();
                }
                None => {}
            }
        }
        out
    }

    /// The torrents' episodes checked sent to the downloading process; the torrents leave the
    /// window, their episodes' folders open in it (their bars).
    fn start_torrent_downloads(&mut self, roots: Option<&[PathBuf]>, context: &ComponentContext<Self>) {
        let jobs: Vec<_> = self.torrent_jobs().into_iter().filter(|(r, ..)| roots.is_none_or(|x| x.contains(r))).collect();
        if jobs.is_empty() {
            return;
        }
        // each episode's file in its torrent, for its row
        for plan in &self.plans {
            let Some(show) = &plan.show else { continue };
            for i in plan.items.iter().filter(|i| i.checked && is_video(&i.src) && episodist::plan::is_virtual(&i.src)) {
                if let Some(e) = &i.episode
                    && let Some(&episode) = e.episodes.first()
                {
                    self.download_names.insert((show.id, e.season, episode), file_name(&i.src));
                }
            }
        }
        let mut sent = Vec::new();
        for (root, job, show) in jobs {
            self.job_shows.insert(show.id, show.name.clone());
            let mut dirs: Vec<PathBuf> = job.targets.iter().filter_map(|t| t.stem.parent().map(Path::to_path_buf)).collect();
            dirs.sort();
            dirs.dedup();
            self.torrents.remove(&root);
            episodist::plan::forget_virtual(&root);
            self.paths.retain(|p| *p != root);
            self.update(Msg::DownloadsOpened(Arc::new(Mutex::new(Some((show, dirs))))), context);
            sent.push(job);
        }
        let report = context.completion();
        std::thread::spawn(move || {
            let sent = if ensure_agent() { episodist::queue::add(&sent) } else { Err(anyhow::anyhow!("the downloading process cannot be started")) };
            if let Err(e) = sent {
                let _ = report.complete(Msg::AgentFailed(format!("{e:#}")));
            }
        });
    }

    /// The "Download a show" dialog: the show by name, its seasons, what is found, Download.
    fn new_show_view(&self, context: &ViewContext<Self>) -> ContentDialog {
        let empty = NewShow::default();
        let n = self.new_show.as_ref().unwrap_or(&empty);
        let mut parts: Vec<View> = Vec::new();
        // the show: typed, picked from what TVmaze finds
        let suggestions: Vec<String> = if n.focus { n.found.iter().map(|s| s.label()).collect() } else { Vec::new() };
        parts.push(
            Border::new()
                .on_got_focus(context.callback(|f: FocusEventInfo| if f.state == ElementFocusState::Programmatic { Msg::Nothing } else { Msg::NewShowFocus(true) }))
                .on_lost_focus(context.callback(|_| Msg::NewShowFocus(false)))
                .content(
                    // the box; ◌ by it while TVmaze is asked (its place kept, so the box keeps its width)
                    Grid::new().columns([GridLength::STAR, GridLength::Pixel(36.0)]).children((
                        AutoSuggestBox::new()
                            .placeholder_text(tr("Název seriálu", "The show's name"))
                            .text(n.text.clone())
                            .items_source(suggestions)
                            .on_text_changed(context.callback(|t: std::rc::Rc<str>| Msg::NewShowText(t.to_string())))
                            .on_suggestion_chosen(context.callback(|t: std::rc::Rc<str>| Msg::NewShowPick(t.to_string()))),
                        ProgressRing::new()
                            .is_active(n.looking)
                            .opacity(if n.looking { 1.0 } else { 0.0 })
                            .width(18.0)
                            .height(18.0)
                            .horizontal_alignment(HorizontalAlignment::Right)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_column(1),
                    )),
                )
                .into(),
        );
        if self.config.library.root.is_none() {
            parts.push(
                TextBlock::new()
                    .text(tr("Nejdřív nastavte knihovnu (Nastavení → Knihovna), díly se stahují do ní.", "Set the library first (Settings → Library): episodes are downloaded into it."))
                    .text_wrapping(TextWrapping::Wrap)
                    .foreground(ThemeBrush::SystemCritical)
                    .into(),
            );
        }
        if n.busy {
            parts.push(ProgressRing::new().is_active(true).width(20.0).height(20.0).horizontal_alignment(HorizontalAlignment::Left).into());
        }
        if let Some(e) = &n.error {
            parts.push(TextBlock::new().text(note_text(e)).text_wrapping(TextWrapping::Wrap).foreground(ThemeBrush::SystemCritical).into());
        }
        // its seasons (aired episodes), each with what was found for it
        let mut episodes_to_get = 0usize;
        for (season, list) in &n.seasons {
            let season = *season;
            let count = match (czech(), list.len()) {
                (true, 1) => "1 díl".to_string(),
                (true, n @ 2..=4) => format!("{n} díly"),
                (true, n) => format!("{n} dílů"),
                (false, 1) => "1 episode".to_string(),
                (false, n) => format!("{n} episodes"),
            };
            let had = n.have.get(&season).map_or(0, |h| list.iter().filter(|(e, _)| h.contains(e)).count());
            // "Řada 4: máte 4 z 8 dílů", "chybí celá (8 dílů)", "všechny díly máte" (as the phone)
            let name = seasons_label(&[season], true, self.season_folders());
            let label = match had {
                0 => format!("{name}: {} ({count})", tr("chybí celá", "all missing")),
                h if h == list.len() => format!("{name}: {}", tr("všechny díly máte", "all episodes had")),
                h => if czech() { format!("{name}: máte {h} z {} dílů", list.len()) } else { format!("{name}: {h} of {} episodes had", list.len()) },
            };
            parts.push(
                CheckBox::new()
                    .is_checked(n.chosen.contains(&season))
                    .is_enabled(had < list.len())
                    .content(label)
                    .on_is_checked_changed(context.callback(move |v: Option<bool>| Msg::NewShowSeason(season, v.unwrap_or(false))))
                    .into(),
            );
            // what was found: the release taken (a list to choose another), what it has, why
            // not sure (a quality not allowed, few seeders…)
            let note: Option<(String, Level)> = match n.hunts.get(&season) {
                None => None,
                // ◌ and the text
                Some(SeasonSearch::Searching) => {
                    parts.push(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(8.0)
                            .margin(Thickness::new(28.0, -4.0, 0.0, 4.0))
                            .children(vec![
                                ProgressRing::new().is_active(true).width(14.0).height(14.0).vertical_alignment(VerticalAlignment::Center).into(),
                                TextBlock::new().text(phase_text(n.show.as_ref().and_then(|sh| episodist::missing::phase(sh.id, season)), tr("Hledání…", "Looking…"))).opacity(0.8).vertical_alignment(VerticalAlignment::Center).into(),
                            ] as Vec<View>)
                            .into(),
                    );
                    None
                }
                Some(SeasonSearch::Complete) => Some((tr("Nic nechybí.", "Nothing is missing.").to_string(), Level::Info)),
                Some(SeasonSearch::Failed(why)) => Some((note_text(why), Level::Warning)),
                Some(hunt @ SeasonSearch::Done { missing, language, .. }) => {
                    let (options, ranked) = season_options(hunt, season, &self.config.torrents.prefs);
                    match season_option(hunt, &options, n.pick.get(&season)) {
                        None => Some((tr("Nenalezeno", "Not found").to_string(), Level::Warning)),
                        Some(option) => {
                            let taken = option_releases(hunt, &ranked, &option);
                            episodes_to_get += taken.len();
                            // the release: the season's others to choose from
                            // "DEPTH 1080p BluRay H.264 ★★★☆☆, 17 seedů, 1,7 GB/díl" (as the phone)
                            let label = |o: &SeasonOption| {
                                let mut parts: Vec<String> = Vec::new();
                                // the group (none: said so, and what else its name says to tell it apart)
                                parts.push(match o.group.strip_prefix('=') {
                                    // (no group: what it is, and what else its name says)
                                    Some(title) => {
                                        let rest = episodist::missing::option_rest(o).unwrap_or_default();
                                        match (o.desc.is_empty(), rest.is_empty()) {
                                            (false, true) => o.desc.clone(),
                                            (true, true) => title.to_string(),
                                            (true, false) => rest,
                                            (false, false) => format!("{} – {rest}", o.desc),
                                        }
                                    }
                                    None => match &o.community {
                                        Some(c) => format!("{} ({c}) {}", o.group, o.desc).trim().to_string(),
                                        None => format!("{} {}", o.group, o.desc).trim().to_string(),
                                    },
                                });
                                // (how good its picture likely is, by its bit rate: beside what it is)
                                if let Some(h) = o.half_stars {
                                    parts[0] = format!("{} {}", parts[0], picture_text(h));
                                }
                                // (the group the season's episodes came from)
                                if n.groups.get(&season).is_some_and(|g| episodist::missing::same_as_library(o, g)) {
                                    parts.push(tr("stejné jako vaše díly", "same as your episodes").to_string());
                                }
                                // (a pack that may hold only some: as many files as said)
                                if let Some((files, episodes)) = o.short {
                                    let few = |n: i64, two: &str, five: &str| if (2..=4).contains(&n) { two.to_string() } else { five.to_string() };
                                    parts.push(if czech() {
                                        format!("jen {files} {} na {episodes} {} – možná neúplné", few(files, "soubory", "souborů"), few(episodes, "díly", "dílů"))
                                    } else {
                                        format!("only {files} files for {episodes} episodes – may be incomplete")
                                    });
                                }
                                // (what it has said only when it lacks some)
                                else if o.count < missing.len() {
                                    parts.push(if czech() { format!("{} z {} {}", o.count, missing.len(), if missing.len() == 1 { "dílu" } else { "dílů" }) } else { format!("{} of {} episodes", o.count, missing.len()) });
                                }
                                // seeders as learned now; the source's only when it may be believed
                                match (o.seeders, o.seeders_by) {
                                    // (asked who shares them all: as many, the fewest when several;
                                    // else about as many, as the source says or some were found to have)
                                    (Some(n), "checked") => parts.push(seeders_text(n, o.several)),
                                    (Some(n), _) => parts.push(format!("~{}", seeders_text(n, false))),
                                    (None, "asking") => parts.push(tr("ověřuji seedy…", "asking for seeders…").to_string()),
                                    (None, _) => parts.push(match o.said {
                                        // (an old torrent's number: about as many, at best)
                                        Some(n) => format!("~{}", seeders_text(n, false)),
                                        None => tr("seedy neznámé", "seeders not known").to_string(),
                                    }),
                                }
                                if let Some(b) = o.per_episode {
                                    size_facts(b, o.picture, &mut parts);
                                }
                                parts.join(", ")
                            };
                            // (a usual drop-down: in a dialog it need not blend in)
                            let labels: Vec<String> = options.iter().map(label).collect();
                            let at = options.iter().position(|o| *o == option);
                            let picks: Vec<(String, String)> = options.iter().map(|o| (o.group.clone(), o.quality.clone())).collect();
                            // ↗ by the list: the release's page at its source (one release: opened;
                            // several, an episode each: a list of them)
                            let mut pages: Vec<(String, String)> = Vec::new();
                            for (_, c) in &taken {
                                if let Some(u) = c.release.info_url.clone().filter(|u| u.starts_with("http"))
                                    && !pages.iter().any(|(t, _)| *t == c.release.title)
                                {
                                    pages.push((c.release.title.clone(), u));
                                }
                            }
                            let link: View = match pages.len() {
                                0 => Border::new().into(),
                                1 => {
                                    let url = pages[0].1.clone();
                                    Button::new()
                                        .style(ButtonStyle::Subtle)
                                        .padding(Thickness::new(8.0, 6.0, 8.0, 6.0))
                                        .content(FontIcon::new().glyph("\u{E8A7}").font_size(14.0))
                                        .on_click(context.callback(move |()| Msg::OpenUrl(url.clone())))
                                        .tip(format!("{}\n{}", tr("Stránka vydání u zdroje", "The release's page at its source"), pages[0].0))
                                        .into()
                                }
                                _ => {
                                    let items: Vec<MenuItem> = pages.iter().enumerate().map(|(i, (t, _))| MenuItem::item(i, t.clone())).collect();
                                    let urls: Vec<String> = pages.iter().map(|(_, u)| u.clone()).collect();
                                    Button::new()
                                        .style(ButtonStyle::Subtle)
                                        .padding(Thickness::new(8.0, 6.0, 8.0, 6.0))
                                        .content(FontIcon::new().glyph("\u{E8A7}").font_size(14.0))
                                        .tip(tr("Stránky vydání u zdroje", "The releases' pages at their source"))
                                        .menu(Menu::new(items, context.callback(move |key: Key| match (0..urls.len()).find(|i| key == Key::from(*i)) {
                                            Some(i) => Msg::OpenUrl(urls[i].clone()),
                                            None => Msg::Nothing,
                                        })))
                                        .into()
                                }
                            };
                            parts.push(
                                Grid::new()
                                    .columns([GridLength::STAR, GridLength::Pixel(36.0)])
                                    .margin(Thickness::new(28.0, -4.0, 0.0, 0.0))
                                    .children((
                                        // (the one chosen whole in its tooltip: a narrow dialog cuts it)
                                        ComboBox::new()
                                            .horizontal_alignment(HorizontalAlignment::Stretch)
                                            .items_source(labels.clone())
                                            .selected_index(at)
                                            .on_selection_changed(context.callback(move |i: Option<usize>| match i.and_then(|i| picks.get(i)) {
                                                Some((g, q)) => Msg::NewShowPickRelease(season, g.clone(), q.clone()),
                                                None => Msg::Nothing,
                                            }))
                                            .tip(at.and_then(|i| labels.get(i)).cloned().unwrap_or_default()),
                                        Border::new().grid_column(1).horizontal_alignment(HorizontalAlignment::Right).vertical_alignment(VerticalAlignment::Center).content(link),
                                    ))
                                    .into(),
                            );
                            let lacking: Vec<String> = missing.iter().map(|m| m.episode).filter(|e| !taken.iter().any(|(t, _)| t == e)).map(|e| e.to_string()).collect();
                            let mut notes: Vec<String> = Vec::new();
                            if !lacking.is_empty() {
                                notes.push(format!("{} {}", if lacking.len() == 1 { tr("Chybí díl", "Missing episode") } else { tr("Chybí díly", "Missing episodes") }, lacking.join(", ")));
                            }
                            let doubts = taken.first().map(|(_, c)| episodist::release::doubts_of(c, &self.config.torrents.prefs, language.as_deref())).unwrap_or_default();
                            notes.extend(doubts.iter().map(doubt_text));
                            (!notes.is_empty()).then(|| (notes.join(", "), Level::Warning))
                        }
                    }
                }
            };
            if let Some((t, level)) = note {
                let tb = TextBlock::new().text(t).text_wrapping(TextWrapping::Wrap).vertical_alignment(VerticalAlignment::Center);
                parts.push(match level {
                    // ⚠ and the notes, short
                    Level::Warning => Grid::new()
                        .columns([GridLength::Auto, GridLength::STAR])
                        .column_spacing(6.0)
                        .margin(Thickness::new(28.0, -4.0, 0.0, 4.0))
                        .children((
                            glyph_text("\u{E7BA}", 13.0, Color::rgb(0xD2, 0x92, 0x00).into()).vertical_alignment(VerticalAlignment::Center),
                            tb.grid_column(1).foreground(Color::rgb(0xB8, 0x7A, 0x00)),
                        ))
                        .into(),
                    _ => tb.margin(Thickness::new(28.0, -4.0, 0.0, 4.0)).opacity(0.8).into(),
                });
            }
        }
        // subtitles, a line for each language set: whether to fetch them (as each episode plays),
        // what there is for the seasons checked
        let subtitles: View = if self.config.subtitles.download && n.show.as_ref().is_some_and(|s| s.externals.imdb.is_some()) {
            let languages = self.subtitle_languages();
            // the heading on a line of its own, the languages under it (each with its state)
            let heading: View = TextBlock::new().text(tr("Titulky", "Subtitles")).font_weight(FontWeight::SEMI_BOLD).margin(Thickness::new(0.0, 0.0, 0.0, 4.0)).into();
            let mut cells: Vec<View> = Vec::new();
            // what the chosen releases' torrents bring
            let mut chosen: Vec<u32> = n.chosen.iter().copied().collect();
            chosen.sort_unstable();
            let brought: Vec<&Brought> = chosen.iter().filter_map(|s| self.new_show_release(*s)).filter_map(|r| n.brought.get(&r.title)).collect();
            let looking = brought.iter().any(|b| matches!(b, Brought::Looking));
            let found: Vec<&(String, bool)> = brought.iter().filter_map(|b| if let Brought::Found(f) = b { Some(f.iter()) } else { None }).flatten().collect();
            let read_all = !brought.is_empty() && brought.iter().all(|b| matches!(b, Brought::Found(_)));
            for (i, l) in languages.iter().enumerate() {
                let (status, on) = self.new_show_subs(l);
                let in_torrent = found.iter().filter(|(x, _)| x == l).map(|(_, p)| *p).reduce(|a, b| a && b);
                let status = match in_torrent {
                    Some(pictures) => {
                        let t = if pictures { tr("torrent má obrázkové", "the torrent has them in pictures") } else { tr("torrent je má", "the torrent has them") };
                        Some(match status {
                            Some(s) if !s.is_empty() => format!("{s}, {t}"),
                            _ => t.to_string(),
                        })
                    }
                    None => status,
                };
                let name = SUBTITLE_LANGUAGES.iter().find(|(c, _, _)| c == l).map_or(l.clone(), |(_, cs, en)| tr(cs, en).to_string());
                let lang = l.clone();
                let none = status.as_deref() == Some(tr("zatím žádné", "none yet"));
                cells.push(
                    CheckBox::new()
                        .grid_row(i as i32)
                        // (as wide as its name: the state right after it)
                        .min_width(0.0)
                        .is_checked(on)
                        .content(name)
                        .opacity(if none { 0.6 } else { 1.0 })
                        .on_is_checked_changed(context.callback(move |v: Option<bool>| Msg::NewShowSubtitles(lang.clone(), v.unwrap_or(false))))
                        .tip(wrap(
                            &if self.config.subtitles.pictures_beside {
                                // (subtitles in pictures count as any: those a torrent brings will do)
                                tr(
                                    "Stáhnou se, až půjde díl přehrát, pokud je torrent nemá přibalené (i obrázkové, které váš přehrávač umí). Po dostažení se ověří časování.",
                                    "Downloaded as soon as an episode plays, unless the torrent brings them (also in pictures, which your player shows). Their timing is checked once it is whole.",
                                )
                            } else {
                                tr(
                                    "Stáhnou se, až půjde díl přehrát (verze k vydání, jinak nejbližší). Po dostažení se ověří časování.",
                                    "Downloaded as soon as an episode plays (the version for the release, else the nearest). Their timing is checked once it is whole.",
                                )
                            }
                            .to_string(),
                            50,
                        ))
                        .into(),
                );
                cells.push(
                    TextBlock::new()
                        .grid_row(i as i32)
                        .grid_column(1)
                        .text(status.unwrap_or_default())
                        .opacity(0.6)
                        // (on the line of the checkbox's text: it sits 5 px from its top)
                        .vertical_alignment(VerticalAlignment::Top)
                        .margin(Thickness::new(13.0, 5.0, 0.0, 0.0))
                        .into(),
                );
            }
            Border::new()
                .border_thickness(Thickness::new(0.0, 1.0, 0.0, 0.0))
                .border_brush(ThemeBrush::CardStroke)
                .padding(Thickness::new(0.0, 12.0, 0.0, 0.0))
                .margin(Thickness::new(0.0, 12.0, 0.0, 0.0))
                .content(StackPanel::new().children(vec![
                    heading,
                    Grid::new()
                        .columns([GridLength::Auto, GridLength::STAR])
                        .rows(languages.iter().map(|_| GridLength::Auto).collect::<Vec<_>>())
                        .children(cells)
                        .into(),
                    // what the torrent brings: being read; or none of these languages
                    if looking || (read_all && found.is_empty()) {
                        TextBlock::new()
                            .text(if looking {
                                tr("Zjišťuje se, jaké titulky torrent obsahuje…", "Reading which subtitles the torrent has…")
                            } else {
                                tr("Torrent titulky v těchto jazycích nemá.", "The torrent has no subtitles in these languages.")
                            })
                            .opacity(0.6)
                            .font_size(12.0)
                            .margin(Thickness::new(0.0, 4.0, 0.0, 0.0))
                            .into()
                    } else {
                        Border::new().into()
                    },
                ] as Vec<View>))
                .into()
        } else {
            Border::new().into()
        };
        let buttons = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(8.0)
            .horizontal_alignment(HorizontalAlignment::Right)
            .children(vec![
                Button::new()
                    .min_width(SETTINGS_BUTTON)
                    .style(ButtonStyle::Accent)
                    .content(if episodes_to_get > 0 { format!("{} ({episodes_to_get})", tr("Stáhnout", "Download")) } else { tr("Stáhnout", "Download").to_string() })
                    .is_enabled(episodes_to_get > 0 && self.config.library.root.is_some())
                    .on_click(context.callback(|()| Msg::NewShowDownload))
                    .into(),
                Button::new().min_width(SETTINGS_BUTTON).content(tr("Zavřít", "Close")).on_click(context.callback(|()| Msg::NewShowClose)).into(),
            ] as Vec<View>);
        ContentDialog::new()
            .is_open(true)
            .title(tr("Stáhnout seriál", "Download a show"))
            // as wide as the window lets it (the releases' lines are long), 460 at least
            .max_width(1000.0)
            .content(
                Grid::new().width((self.width - 200.0).clamp(460.0, 700.0)).rows([GridLength::Auto, GridLength::Auto, GridLength::Auto]).children((
                    ScrollViewer::new()
                        .max_height((self.height - 260.0).max(160.0))
                        // (room on the right for the scroll bar, drawn over the content)
                        .content(StackPanel::new().spacing(10.0).margin(Thickness::new(0.0, 0.0, 16.0, 0.0)).children(parts)),
                    Border::new().grid_row(1).content(subtitles),
                    buttons.margin(Thickness::new(0.0, 16.0, 0.0, 0.0)).grid_row(2),
                )),
            )
            .on_closed(context.callback(|_: ContentDialogResult| Msg::NewShowClose))
    }

    /// The own format, typed right where the format box is: the box, Use / ✕, the name it makes.
    fn custom_view(&self, text: &str, context: &ViewContext<Self>) -> View {
        let valid = validate(text);
        // what it makes, in the label above the box (the line stays as high as the list's)
        let label = match &valid {
            Ok(()) => format!("{}: {}", tr("Vlastní formát", "Own format"), self.example(text)),
            Err(e) => format!("{}: ⚠ {e}", tr("Vlastní formát", "Own format")),
        };
        let help = tr(
            "Proměnné: {show} {year} {season} {episode} {title} {airdate} {release}\n\
             Čísla s nulami: {episode:2} = 05. Prázdná proměnná vezme s sebou i oddělovač před sebou.",
            "Placeholders: {show} {year} {season} {episode} {title} {airdate} {release}\n\
             Padded numbers: {episode:2} = 05. An empty value takes the separator in front of it along.",
        );
        // the label above, the box with ✓ (done, back to the list) inside at its right end; what
        // is typed is used as soon as it is right
        let small = |glyph: &'static str| FontIcon::new().glyph(glyph).font_size(12.0);
        StackPanel::new()
            .spacing(8.0)
            .children((
                TextBlock::new().text(label).text_trimming(TextTrimming::CharacterEllipsis),
                Grid::new().children((
                    TextBox::new()
                        .text(text)
                        .padding(Thickness::new(10.0, 5.0, 36.0, 6.0))
                        .on_text_changed(context.callback(|t: std::rc::Rc<str>| Msg::CustomText(t.to_string())))
                        .tip(help.lines().map(|l| wrap(l, 44)).collect::<Vec<_>>().join("\n")),
                    Button::new()
                        .horizontal_alignment(HorizontalAlignment::Right)
                        .vertical_alignment(VerticalAlignment::Center)
                        .margin(Thickness::new(0.0, 0.0, 4.0, 0.0))
                        .style(ButtonStyle::Subtle)
                        .width(28.0)
                        .height(24.0)
                        .padding(Thickness::uniform(0.0))
                        .content(small("\u{E73E}").foreground(ThemeBrush::AccentText))
                        .on_click(context.callback(|()| Msg::CustomDone))
                        .tip(tr("Hotovo [Enter]; zpět na původní formát [Esc]", "Done [Enter]; back to the format before [Esc]")),
                )),
            ))
            .into()
    }
}

fn is_video(p: &Path) -> bool {
    episodist::plan::media_kind(p) == Some(MediaKind::Video)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Component for RenameWindow {
    type Input = Input;
    type Message = Msg;

    fn create(input: &Input, context: &ComponentContext<Self>) -> Self {
        let mut config = Config::load(&input.config_path).unwrap_or_default();
        episodist::subtitles::set_pictures_beside(config.subtitles.pictures_beside);
        // the subtitle languages: the language of Windows the first time, then kept as they are
        // (not following a change of the system's language)
        if config.subtitles.languages.is_empty() {
            config.subtitles.languages = vec![if czech() { "cs" } else { "en" }.to_string()];
            let _ = config.save(&input.config_path);
        }
        // torrents handed over (a .torrent, a magnet link: Windows opening them with Episodist):
        // opened as torrents, the rest listed
        let (mut given, paths): (Vec<PathBuf>, Vec<PathBuf>) = input
            .paths
            .iter()
            .cloned()
            .partition(|p| p.to_string_lossy().starts_with("magnet:") || p.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent")));
        // (a folder's torrents: opened as its folders are)
        given.extend(paths.iter().filter(|p| p.is_dir()).flat_map(|p| torrents_in(p)));
        for p in given {
            let report = context.completion();
            let g = if p.to_string_lossy().starts_with("magnet:") { Given::Magnet(p.to_string_lossy().into_owned()) } else { Given::File(p) };
            std::thread::spawn(move || {
                let _ = report.complete(Msg::TorrentGiven(g));
            });
        }
        let mut me = Self {
            engine: None,
            paths,
            unchecked: Vec::new(),
            others_on: HashSet::new(),
            new_show: None,
            torrents: HashMap::new(),
            pairing: None,
            devices: Vec::new(),
            firewall_open: None,
            aired: HashMap::new(),
            autostart: false,
            prowlarr_here: episodist::prowlarr::find(None, None).is_some(),
            prowlarr_state: None,
            router_page: None,
            lang_focus: false,
            lang_text: String::new(),
            ignored: Vec::new(),
            refresh: false,
            look_again: false,
            look_again_shows: Default::default(),
            refresh_shows: Vec::new(),
            open: HashMap::new(),
            progress: None,
            custom_timer: None,
            custom_before: String::new(),
            menu: None,
            menu_busy: false,
            network: None,
            network_asked: None,
            settings: false,
            downloads_history: None,
            cache_size: 0,
            settings_tab: 0,
            logins: HashMap::new(),
            fetched: HashMap::new(),
            fetch_unchecked: Default::default(),
            fetch_task: None,
            hunts: HashMap::new(),
            hunt_tasks: Vec::new(),
            hunt_on: HashSet::new(),
            hunt_subs_off: HashSet::new(),
            hunt_pick: HashMap::new(),
            downloads: HashMap::new(),
            agent_watch: None,
            job_shows: HashMap::new(),
            download_paused: HashSet::new(),
            download_order: Vec::new(),
            download_info: HashMap::new(),
            download_names: HashMap::new(),
            download_dirs: HashMap::new(),
            downloading_here: HashSet::new(),
            fetch_stop: Arc::default(),
            fetch_total: 0,
            fetch_all: false,
            fetch_others: 0,
            inspected: Default::default(),
            header_languages: HashMap::new(),
            header_tracks: HashMap::new(),
            header_task: None,
            moved_to: HashMap::new(),
            inspect_task: None,
            moving: false,
            move_task: None,
            moving_ops: Vec::new(),
            save_task: None,
            retime_after_move: false,
            pending_marks: Vec::new(),
            undoing: None,
            menu_task: None,
            history: episodist::history::default_path(),
            last_renamed: 0,
            notice: None,
            pick_focus: None,
            pick_text: String::new(),
            pick_found: Vec::new(),
            pick_timer: None,
            pick_task: None,
            format_ref: ElementRef::new(),
            on_top: Vec::new(),
            fresh: false,
            template: config.naming.template.clone(),
            formats: Self::all_formats(&config),
            remove_language: config.naming.subtitle_language == SubtitleLanguage::Remove,
            config_path: input.config_path.clone(),
            plans: Vec::new(),
            chosen: HashMap::new(),
            loading: false,
            error: None,
            info: None,
            changing: None,
            width: 780.0,
            height: 540.0,
            minimum_set: false,
            show_open: HashMap::new(),
            pending: Vec::new(),
            custom: None,
            task: None,
            timing: HashMap::new(),
            checked_with: 0,
            timing_task: None,
            references: Arc::default(),
            timing_total: 0,
            timing_started: None,
            timing_stop: Arc::default(),
            timing_all: false,
            timing_asked: HashSet::new(),
            config,
        };
        me.last_renamed = me.history.as_deref().and_then(episodist::history::last).map_or(0, |b| b.len());
        // is the context menu entry there? (asked in the background: PowerShell takes a moment)
        me.menu_task = Some(context.spawn_background(|_| Msg::MenuState(crate::install::is_installed())));
        me.load(context);
        // how the downloads go (the downloading process's jobs, whichever window sent them);
        // jobs on the queue from before and no process running: it is started
        let tick = context.completion();
        me.agent_watch = Some(context.spawn_background(move |_| {
            if !episodist::queue::load().is_empty() {
                ensure_agent();
            }
            loop {
                // listened to while it runs: its states as they change (no asking every second)
                let listened = episodist::queue::listen(&mut |jobs| {
                    let _ = tick.clone().complete(Msg::AgentState(Arc::new(Mutex::new(Some(Some(jobs))))));
                });
                // it does not run (or stopped): said so; jobs on the queue: started again
                let _ = tick.clone().complete(Msg::AgentState(Arc::new(Mutex::new(Some(None)))));
                if !episodist::queue::load().is_empty() {
                    ensure_agent();
                }
                // (not running: looked for again in a moment, it starts when a download is sent)
                std::thread::sleep(std::time::Duration::from_secs(if listened.is_ok() { 1 } else { 2 }));
            }
        }));
        me
    }

    fn update(&mut self, message: Msg, context: &ComponentContext<Self>) {
        match message {
            Msg::Planned(slot) if self.retime_after_move && !self.moving => {
                // the subtitles moved meanwhile are in their place: their timing fixed now
                self.retime_after_move = false;
                self.update(Msg::Planned(slot), context);
                self.do_run(false, true, context);
            }
            Msg::Planned(slot) => {
                self.loading = false;
                match take(&slot) {
                    Some(Ok(mut planned)) => {
                        // what was unchecked by hand before more files were dropped stays so
                        for item in planned.plans.iter_mut().flat_map(|p| &mut p.items) {
                            if self.unchecked.contains(&item.src) {
                                item.checked = false;
                            }
                            for c in &mut item.companions {
                                if self.unchecked.contains(&c.from) {
                                    c.checked = false;
                                }
                            }
                        }
                        // subtitles in languages not wanted stay where they are, unless wanted after
                        // all (Settings, or checked by hand); those whose language cannot be told go
                        if !self.config.subtitles.move_others {
                            let wanted = self.subtitle_languages();
                            let other = |p: &Path| episodist::subtitles::subtitle_language(p).is_some_and(|l| !wanted.contains(&l));
                            for item in planned.plans.iter_mut().flat_map(|p| &mut p.items) {
                                // subtitles of their own (from a folder of them, "Subs\\")
                                if episodist::plan::media_kind(&item.src) == Some(episodist::plan::MediaKind::Subtitle)
                                    && !self.others_on.contains(&item.src)
                                    && matches!(&item.action, Action::Rename(dst) if *dst != item.src)
                                    && other(&item.src)
                                {
                                    item.checked = false;
                                }
                                for c in &mut item.companions {
                                    if c.from != c.to && !self.others_on.contains(&c.from) && other(&c.from) {
                                        c.checked = false;
                                    }
                                }
                            }
                        }
                        self.unchecked.clear();
                        self.plans = merge_by_target(planned.plans);
                        still_downloading(&mut self.plans);
                        torrent_rows(&mut self.plans);
                        // (the same episode found missing: not checked, the torrent's is)
                        for k in self.torrent_keys() {
                            self.hunt_on.remove(&k);
                        }
                        // (torrents chosen to download: theirs sent as soon as they are planned)
                        self.start_auto(context);
                        // (what has aired: whether missing episodes can be found)
                        self.look_aired(context);
                        self.add_download_sections();
                        self.pending = planned.ambiguous;
                        self.read_headers(context);
                        if std::mem::take(&mut self.fresh) {
                            let mut top: Vec<&Ambiguous> = self.pending.iter().collect();
                            top.sort_by_key(|a| a.hint.name.to_lowercase());
                            self.on_top = top.iter().map(|a| a.group).collect();
                        }
                        self.start_timing(context);
                        self.start_fetch(context);
                    }
                    Some(Err(e)) => self.error = Some(note_text(&e)),
                    None => {}
                }
            }
            Msg::Dropped(DroppedData::Text(t)) if torrent_link(&t).is_some() => self.update(Msg::TorrentGiven(Given::Magnet(t.trim().to_string())), context),
            Msg::PasteFiles(files) => self.add_given_paths(files, context),
            Msg::RemoteOn(on) => {
                self.config.remote.enabled = on;
                let _ = self.config.save(&self.config_path);
                self.pairing = None;
                let report = context.completion();
                std::thread::spawn(move || {
                    let done = if ensure_agent() { episodist::queue::remote_changed() } else { Err(anyhow::anyhow!("the downloading process cannot be started")) };
                    if let Err(e) = done {
                        let _ = report.complete(Msg::AgentFailed(format!("{e:#}")));
                    }
                });
                if on {
                    self.check_firewall(context);
                }
            }
            Msg::RemotePair => {
                let report = context.completion();
                std::thread::spawn(move || {
                    let code = if ensure_agent() { episodist::queue::pairing_code().map_err(|e| format!("{e:#}")) } else { Err("the downloading process cannot be started".to_string()) };
                    let _ = report.complete(Msg::RemotePaired(Arc::new(Mutex::new(Some(code)))));
                });
            }
            Msg::RemotePaired(slot) => match take(&slot) {
                Some(Ok(code)) => {
                    self.pairing = Some(code);
                    // (the phones paired: looked at again in a while, a new one shown)
                    let report = context.completion();
                    std::thread::spawn(move || {
                        for _ in 0..120 {
                            std::thread::sleep(Duration::from_secs(5));
                            let _ = report.clone().complete(Msg::RemoteForget(String::new()));
                        }
                    });
                }
                Some(Err(e)) => self.error = Some(e),
                None => {}
            },
            Msg::RemoteForget(key) => {
                if !key.is_empty() {
                    episodist::remote::forget(&key);
                }
                let before = self.devices.len();
                self.devices = episodist::remote::devices();
                // (a phone just paired: the code shown no longer)
                if key.is_empty() && self.devices.len() > before {
                    self.pairing = None;
                }
            }
            Msg::FirewallOpen(open) => self.firewall_open = open,
            Msg::FirewallAllow => {
                let port = self.config.remote.port;
                let report = context.completion();
                std::thread::spawn(move || {
                    let _ = crate::install::allow_phones(port);
                    let _ = report.complete(Msg::FirewallOpen(crate::install::phones_allowed(port)));
                });
            }
            Msg::Aired(id, slot) => {
                if let Some(aired) = take(&slot) {
                    self.aired.insert(id, aired);
                }
            }
            Msg::Dropped(DroppedData::StorageItems(items)) => self.add_given_paths(items.into_iter().map(|i| PathBuf::from(i.path)).collect(), context),
            Msg::Dropped(_) => {}
            Msg::Clear if self.moving => {}
            Msg::Clear => {
                for (root, t) in &self.torrents {
                    t.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    episodist::plan::forget_virtual(root);
                }
                self.torrents.clear();
                // what is being looked for or checked of the files gone stops (downloads go on:
                // they are the downloading process's, and keep their bar; saving subtitles is
                // left to end, not cut off halfway)
                self.fetch_stop.store(true, std::sync::atomic::Ordering::Relaxed);
                self.fetch_all = false;
                self.timing_stop.store(true, std::sync::atomic::Ordering::Relaxed);
                self.timing_all = false;
                self.hunts.clear();
                self.hunt_tasks.clear();
                self.hunt_on.clear();
                self.hunt_pick.clear();
                self.fetched.clear();
                self.paths.clear();
                self.ignored.clear();
                self.plans.clear();
                self.pending.clear();
                self.engine = None;
                self.error = None;
                self.info = None;
                self.notice = None;
                self.changing = None;
                self.open.clear();
                self.show_open.clear();
            }
            Msg::Size(w, h) => {
                if !self.minimum_set {
                    self.minimum_set = true;
                    keep_minimum_size();
                    // started again by Explorer (from the context menu): in front, over Explorer
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(own_window());
                    }
                }
                self.width = w;
                self.height = h;
            }
            Msg::Browse => {
                let start = self.paths.last().and_then(|p| if p.is_dir() { p.parent() } else { p.parent().and_then(Path::parent) });
                let picked = pick_folders(tr("Složky se seriály", "Folders with shows"), start, true);
                // (as dropped: their torrents too)
                self.add_given_paths(picked, context);
            }
            Msg::Undo => self.do_undo(context),
            Msg::Progress(done, total, name) => {
                if self.loading {
                    self.progress = Some((done, total, name));
                }
            }
            Msg::ToggleShow(k) => {
                let open = self.is_show_open(&k);
                self.show_open.insert(k, !open);
            }
            Msg::Toggle(g) => {
                let open = self.is_open(g);
                self.open.insert(g, !open);
            }
            Msg::PickBlur(g) => {
                // a little later: a choice from the list comes first
                if self.pick_focus == Some(g) {
                    self.pick_timer = Some(context.set_local_timeout(Duration::from_millis(200), move || Msg::PickBlurNow(g)));
                }
            }
            Msg::PickBlurNow(g) => {
                if self.pick_focus == Some(g) {
                    self.pick_focus = None;
                }
            }
            Msg::Nothing => {}
            Msg::PickLeave => {
                if self.pick_focus.is_none() {
                    let _ = self.format_ref.request_focus();
                }
            }
            Msg::PickDismiss => {
                if self.pick_focus.is_some() && self.changing.is_none() {
                    self.pick_focus = None;
                    // the box keeps the focus otherwise, and a next click in it would not open
                    // it: the focus goes elsewhere once the list has closed (closing, the box
                    // takes the focus back)
                    self.pick_timer = Some(context.set_local_timeout(Duration::from_millis(80), || Msg::PickLeave));
                }
            }
            Msg::PickFocus(g) => {
                if self.pick_focus != Some(g) {
                    self.pick_focus = Some(g);
                    // after "Change…" the shows found for its name are kept
                    if self.changing != Some(g) {
                        self.pick_text.clear();
                        self.pick_found.clear();
                    }
                }
            }
            Msg::PickText(g, text) => {
                // a show picked from the list writes its name into the box: nothing to look for
                let offered = self.pick_found.iter().chain(self.pending.iter().filter(|a| a.group == g).flat_map(|a| a.candidates.iter()));
                if offered.map(|s| s.label()).any(|l| l == text) {
                    self.pick_timer = None;
                    return;
                }
                self.pick_focus = Some(g);
                self.pick_text = text.clone();
                if text.trim().chars().count() >= 2 {
                    // ask when the typing stops
                    self.pick_timer = Some(context.set_local_timeout(Duration::from_millis(400), move || Msg::PickSearch(g, text)));
                } else {
                    self.pick_found.clear();
                }
            }
            Msg::PickSearch(g, text) => {
                if (self.pick_focus == Some(g) || self.changing == Some(g)) && self.pick_text == text
                    && let Some(engine) = self.engine.clone()
                {
                    self.pick_task = Some(context.spawn_background(move |_| {
                        let r = engine.client.search(&text).map_err(|e| format!("{e:#}"));
                        Msg::PickResults(g, text, Arc::new(Mutex::new(Some(r))))
                    }));
                }
            }
            Msg::PickResults(g, text, slot) => {
                if (self.pick_focus == Some(g) || self.changing == Some(g)) && self.pick_text == text
                    && let Some(Ok(shows)) = take(&slot)
                {
                    self.pick_found = shows;
                }
            }
            Msg::PickChosen(g, label) => {
                let pending = self.pending.iter().find(|a| a.group == g);
                let show = self
                    .pick_found
                    .iter()
                    .chain(pending.map(|a| a.candidates.iter()).into_iter().flatten())
                    .find(|s| s.label() == label)
                    .cloned();
                if let (Some(show), Some(engine)) = (show, &self.engine) {
                    let name = engine.groups[g].hint.name.clone();
                    self.chosen.insert(norm(&name), show);
                    self.pick_focus = None;
                    self.pick_found.clear();
                    self.pick_timer = None;
                    self.pick_task = None;
                    self.changing = None;
                    self.replan(context);
                }
            }
            Msg::LookAgain(g) => {
                if self.loading {
                    return;
                }
                let Some(plan) = self.plans.get(g) else { return };
                let key = show_key(plan);
                if let Some(show) = &plan.show {
                    self.refresh_shows.push(show.id);
                    if let Some(imdb) = &show.externals.imdb {
                        self.look_again_shows.insert(imdb.clone());
                    }
                }
                // this show's episodes nothing was found for: looked for again (found ones stay)
                if self.fetch_task.is_none() {
                    let videos: std::collections::HashSet<PathBuf> =
                        self.plans.iter().filter(|p| show_key(p) == key).flat_map(|p| p.items.iter().map(|i| i.src.clone())).collect();
                    self.fetched.retain(|(v, _), f| !(matches!(f, Fetch::Missing(_)) && videos.contains(v)));
                }
                self.unchecked = self.unchecked_now();
                self.load(context);
            }
            Msg::Refresh => {
                if !self.loading {
                    self.unchecked = self.unchecked_now();
                    self.refresh = true;
                    // nothing found: looked for again (found ones stay, the sites are spared)
                    if self.fetch_task.is_none() {
                        self.fetched.retain(|_, f| !matches!(f, Fetch::Missing(_)));
                        self.look_again = true;
                    }
                    self.load(context);
                }
            }
            Msg::Check(g, i, on) => {
                let Some(plan) = self.plans.get_mut(g) else { return };
                let Some(item) = plan.items.get_mut(i) else { return };
                item.checked = on;
                // (subtitles of their own checked by hand stay so through a new plan)
                if !is_video(&item.src) {
                    if on {
                        self.others_on.insert(item.src.clone());
                    } else {
                        self.others_on.remove(&item.src);
                    }
                }
                // A video takes its subtitles along: the ones named like it and the ones of the same episode.
                if is_video(&item.src) {
                    for c in &mut item.companions {
                        c.checked = on;
                    }
                    let episode = item.episode.as_ref().map(|e| (e.season, e.episodes.clone()));
                    for other in &mut plan.items {
                        let same = other.episode.as_ref().map(|e| (e.season, e.episodes.clone())) == episode;
                        if episode.is_some() && same && !is_video(&other.src) {
                            other.checked = on;
                        }
                    }
                }
            }
            Msg::CheckAll(groups, on) => {
                // A click on a partly checked box: WinUI reports "checked" — select everything.
                for g in (0..self.plans.len()).filter(|g| groups.as_ref().is_none_or(|x| x.contains(g))) {
                    for k in self.found_in(g) {
                        if on {
                            self.fetch_unchecked.remove(&k);
                        } else {
                            self.fetch_unchecked.insert(k);
                        }
                    }
                }
                let plans = self.plans.iter_mut().enumerate().filter(|(g, _)| groups.as_ref().is_none_or(|x| x.contains(g)));
                for item in plans.flat_map(|(_, p)| &mut p.items).filter(|i| !i.waiting) {
                    if matches!(item.action, Action::Rename(_)) {
                        item.checked = on;
                        for c in &mut item.companions {
                            c.checked = on;
                        }
                    }
                }
            }
            Msg::CheckSubtitle(g, i, c, on) => {
                if let Some(c) = self.plans.get_mut(g).and_then(|p| p.items.get_mut(i)).and_then(|it| it.companions.get_mut(c)) {
                    c.checked = on;
                    // (other languages') checked by hand stay so through a new plan
                    if on {
                        self.others_on.insert(c.from.clone());
                    } else {
                        self.others_on.remove(&c.from);
                    }
                }
            }
            Msg::Format(Some(n)) if n == self.formats.len() => {
                self.custom_before = self.template.clone();
                self.custom = Some(self.template.clone());
            }
            Msg::Format(Some(n)) => {
                if let Some(t) = self.formats.get(n)
                    && *t != self.template
                {
                    self.template = t.clone();
                    self.replan(context);
                }
            }
            Msg::Format(None) => {}
            Msg::LanguageCode(on) => {
                if on != self.remove_language {
                    self.remove_language = on;
                    self.replan(context);
                }
            }
            Msg::Rename => self.do_run(true, false, context),
            Msg::SaveSubtitles => self.do_run(false, true, context),
            Msg::OtherOpen(g) => {
                // the box shows what TVmaze finds for the name, to pick another show (the
                // list opens when the box is entered: its choices must arrive then)
                let name = self.plans.get(g).map(|p| p.hint.name.clone()).unwrap_or_default();
                self.changing = Some(g);
                self.pick_focus = None;
                self.pick_found.clear();
                self.pick_text = name.clone();
                self.update(Msg::PickSearch(g, name), context);
            }
            Msg::ChangeCancel => self.changing = None,
            Msg::CustomText(t) => {
                // used as soon as it is right, a moment after the typing stops
                self.custom = Some(t.clone());
                self.custom_timer = Some(context.set_local_timeout(Duration::from_millis(500), move || Msg::CustomApply(t)));
            }
            Msg::CustomApply(t) => {
                if self.custom.as_deref() == Some(t.as_str()) && validate(&t).is_ok() && t != self.template {
                    if !self.formats.contains(&t) {
                        self.formats.push(t.clone());
                    }
                    self.template = t;
                    self.replan(context);
                }
            }
            // back to the list; what was typed stays in use (and in the list)
            Msg::CustomDone => self.custom = None,
            // Esc: back to the list with the format from before
            Msg::CustomCancel => {
                if self.custom.take().is_some() && self.template != self.custom_before {
                    self.template = self.custom_before.clone();
                    self.replan(context);
                }
            }
            Msg::Key(key, control) => self.on_key(key, control, context),
            Msg::MenuState(there) => self.menu = Some(there),
            Msg::MenuAdd | Msg::MenuRemove if !self.menu_busy => {
                let add = matches!(message, Msg::MenuAdd);
                self.menu_busy = true;
                self.menu_task = Some(context.spawn_background(move |_| {
                    let done = if add { crate::install::install() } else { crate::install::uninstall() };
                    Msg::MenuDone(Arc::new(Mutex::new(Some(done.map(|()| add).map_err(|e| format!("{e:#}"))))))
                }));
            }
            Msg::MenuAdd | Msg::MenuRemove => {}
            Msg::MenuDone(slot) => {
                self.menu_busy = false;
                match take(&slot) {
                    Some(Ok(there)) => {
                        self.menu = Some(there);
                        self.notice = Some(
                            if there {
                                tr(
                                    "Hotovo. Episodist je v nabídce pravého tlačítka na složce se seriálem.",
                                    "Done: right-click a folder with a show → Episodist.",
                                )
                            } else {
                                tr("Položka z nabídky odebrána.", "The menu entry is gone.")
                            }
                            .to_string(),
                        );
                    }
                    Some(Err(e)) => self.error = Some(note_text(&e)),
                    None => {}
                }
            }
            Msg::MoveFiles(on) => {
                if on != self.config.library.move_files {
                    self.config.library.move_files = on;
                    let _ = self.config.save(&self.config_path);
                    self.replan(context);
                }
            }
            Msg::LibraryPick => {
                let start = self.config.library.root.clone().or_else(|| self.paths.first().cloned());
                if let Some(root) = pick_folders(tr("Knihovna seriálů", "Library of shows"), start.as_deref(), false)
                    .into_iter()
                    .next()
                {
                    self.config.library.root = Some(root);
                    // picked from the main window's link: that was to move the files there
                    if !self.settings {
                        self.config.library.move_files = true;
                    }
                    let _ = self.config.save(&self.config_path);
                    self.replan(context);
                }
            }
            Msg::LibraryClear => {
                if self.config.library.root.take().is_some() {
                    let _ = self.config.save(&self.config_path);
                    self.replan(context);
                }
            }
            Msg::Structure(Some(i)) => {
                if let Some((_, t)) = STRUCTURES.get(i)
                    && *t != self.config.library.structure
                {
                    self.config.library.structure = t.to_string();
                    let _ = self.config.save(&self.config_path);
                    self.replan(context);
                }
            }
            Msg::Structure(None) => {}
            Msg::SavedDuringMove(slot) => {
                if let Some((created, retimed, marks, errors)) = take(&slot) {
                    self.save_task = None;
                    // their videos may still be on the way: marked once they are there
                    if self.moving {
                        self.pending_marks.extend(marks);
                    } else {
                        self.give_marks(&marks);
                    }
                    let saved = created.len() + retimed.len();
                    if let Some(h) = &self.history
                        && saved > 0
                        && episodist::history::record(h, Vec::new(), Vec::new(), retimed, created).is_ok()
                    {
                        self.last_renamed = saved;
                    }
                    if !errors.is_empty() {
                        self.error = Some(note_text(&errors.join("\n")));
                    }
                }
            }
            Msg::Renamed(slot) => {
                if let Some((out, retimed, created)) = take(&slot) {
                    self.moving = false;
                    self.move_task = None;
                    self.after_rename(out, retimed, created, context);
                }
            }
            Msg::TimingCheck(on) => {
                if on != self.config.timing.check {
                    self.config.timing.check = on;
                    let _ = self.config.save(&self.config_path);
                    self.start_timing(context);
                }
            }
            Msg::TimingDone => {
                self.timing_task = None;
                self.timing_started = None;
                // stopped: what was not checked is as before
                self.timing.retain(|_, t| !matches!(t, Timing::Checking));
                // asked for more meanwhile (another check, files dropped)
                if !self.timing_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    self.start_timing(context);
                }
            }
            Msg::TimingStop => {
                self.timing_stop.store(true, std::sync::atomic::Ordering::Relaxed);
                self.timing_all = false;
            }
            Msg::TimingAll => {
                self.timing_all = true;
                self.start_timing(context);
            }
            Msg::Timed(slot) => {
                if let Some((sub, timing)) = take(&slot) {
                    let sub = self.now_at(sub);
                    // not trusted: not fixed unless checked by hand
                    if matches!(timing, Timing::Unsure { .. } | Timing::Missing(_)) {
                        for c in self.plans.iter_mut().flat_map(|p| &mut p.items).flat_map(|i| &mut i.companions) {
                            if c.from == sub && c.from == c.to {
                                c.checked = false;
                            }
                        }
                    }
                    self.timing.insert(sub, timing);
                }
            }
            // checked again when Settings close (not with every move of the slider)
            Msg::Tolerance(ms) => self.config.timing.tolerance_ms = (ms / 10.0).round() as i64 * 10,
            Msg::Undone(slot) => {
                if let Some(result) = take(&slot) {
                    self.moving = false;
                    self.move_task = None;
                    self.after_undo(result, context);
                }
            }
            Msg::OnConflict(Some(n)) => {
                let on = if n == 1 { OnConflict::Replace } else { OnConflict::KeepBoth };
                if on != self.config.naming.on_conflict {
                    self.config.naming.on_conflict = on;
                    let _ = self.config.save(&self.config_path);
                    self.unchecked = self.unchecked_now();
                    self.replan(context);
                }
            }
            Msg::OnConflict(None) => {}
            Msg::MenuOfferNo => {
                self.config.menu_offer_dismissed = true;
                let _ = self.config.save(&self.config_path);
            }
            Msg::HistoryOpen => {
                self.downloads_history = Some(Vec::new());
                let report = context.completion();
                std::thread::spawn(move || {
                    let _ = report.complete(Msg::HistoryLoaded(episodist::queue::history().unwrap_or_default()));
                });
            }
            Msg::HistoryLoaded(list) => {
                if self.downloads_history.is_some() {
                    self.downloads_history = Some(list);
                }
            }
            Msg::HistoryRemove(id) => {
                // (a season's downloads all of them)
                let ids: Vec<u64> = self.downloads_history.as_ref().and_then(|h| h.iter().find(|d| d.id == id)).map_or(vec![id], |d| if d.ids.is_empty() { vec![id] } else { d.ids.clone() });
                if let Some(h) = &mut self.downloads_history {
                    h.retain(|d| d.id != id);
                }
                std::thread::spawn(move || {
                    let _ = episodist::queue::history_remove(&ids);
                });
            }
            Msg::HistoryClosed => self.downloads_history = None,
            Msg::SettingsOpen => {
                // the router's settings page (its address checked to answer), and whether peers
                // reach the downloads, asked again
                if self.torrents_on() {
                    let report = context.completion();
                    std::thread::spawn(move || {
                        let _ = report.complete(Msg::RouterPage(episodist::remote::router_page()));
                    });
                    self.network_asked = None;
                    if let Ok((r, port, address)) = episodist::queue::network() {
                        self.network = Some((r, port, address));
                    }
                }
                self.cache_size = episodist::tvmaze::cache_size();
                self.autostart = crate::autostart::enabled();
                self.check_prowlarr(context);
                for site in ["titulky.com", "opensubtitles.com"] {
                    let l = self.logins.entry(site).or_default();
                    l.logged_in = episodist::secrets::load(site).ok().flatten().map(|(user, _)| user);
                    l.error = None;
                }
                self.devices = episodist::remote::devices();
                if self.config.remote.enabled {
                    self.check_firewall(context);
                }
                self.settings = true;
            }
            Msg::FetchToggle(on) => {
                if on != self.config.subtitles.download {
                    self.config.subtitles.download = on;
                    let _ = self.config.save(&self.config_path);
                    self.start_fetch(context);
                    self.read_headers(context);
                }
            }
            Msg::FindMissing(sections) => self.find_missing(&sections, context),
            Msg::Hunted(slot) => {
                if let Some(((show, season), hunt)) = take(&slot) {
                    // episodes found without a warning are checked; those with one wait for the user
                    if let SeasonSearch::Done { missing, .. } = &hunt {
                        for m in missing {
                            let k = (show, season, m.episode);
                            self.hunt_pick.remove(&k);
                            if self.hunt_taken(&hunt, k).is_some_and(|(_, doubts)| doubts.is_empty()) && !self.torrent_keys().contains(&k) {
                                self.hunt_on.insert(k);
                            } else {
                                self.hunt_on.remove(&k);
                            }
                        }
                    }
                    self.hunts.insert((show, season), hunt);
                }
            }
            Msg::HuntSubtitles(k, language, on) => {
                if on {
                    self.hunt_subs_off.remove(&(k, language));
                } else {
                    self.hunt_subs_off.insert((k, language));
                }
            }
            Msg::HuntCheck(k, on) => {
                if on {
                    self.hunt_on.insert(k);
                } else {
                    self.hunt_on.remove(&k);
                }
            }
            Msg::HuntPickAll(list) => {
                for (k, title) in list {
                    self.hunt_pick.insert(k, title);
                    self.hunt_on.insert(k);
                }
            }
            Msg::HuntPick(k, title) => {
                // that episode alone (one not there may be taken from another group); checked: the
                // user chose it
                self.hunt_pick.insert(k, title);
                self.hunt_on.insert(k);
            }
            Msg::Download => {
                self.start_downloads(context);
                self.start_torrent_downloads(None, context);
            }
            Msg::DownloadFirst(keys) => {
                std::thread::spawn(move || {
                    let _ = episodist::queue::first(&keys);
                });
            }
            Msg::DownloadPause(keys, on) => {
                // shown at once (the process's next answer says it too)
                for k in &keys {
                    if on {
                        self.download_paused.insert(*k);
                    } else {
                        self.download_paused.remove(k);
                    }
                }
                let report = context.completion();
                std::thread::spawn(move || {
                    if let Err(e) = episodist::queue::pause(&keys, on) {
                        let _ = report.complete(Msg::AgentFailed(format!("{e:#}")));
                    }
                });
            }
            Msg::DownloadCancel(keys) => {
                for k in &keys {
                    self.downloads.insert(*k, Downloading::Cancelled);
                }
                let report = context.completion();
                std::thread::spawn(move || {
                    if let Err(e) = episodist::queue::cancel(&keys) {
                        let _ = report.complete(Msg::AgentFailed(format!("{e:#}")));
                    }
                });
            }
            Msg::DownloadRetry(keys) => {
                for k in &keys {
                    self.downloads.insert(*k, Downloading::Waiting);
                }
                let report = context.completion();
                std::thread::spawn(move || {
                    if let Err(e) = episodist::queue::retry(&keys) {
                        let _ = report.complete(Msg::AgentFailed(format!("{e:#}")));
                    }
                });
            }
            Msg::Network(r, port, address) => {
                self.network = Some((r, port, address));
            }
            Msg::RouterPage(page) => {
                self.router_page = page;
            }
            Msg::NetworkWarningOff(off) => {
                self.config.network_warning_off = off;
                let _ = self.config.save(&self.config_path);
            }
            Msg::AgentFailed(why) => self.error = Some(note_text(&why)),
            Msg::TorrentGiven(given) => {
                let (id, release) = match given_release(&given) {
                    Ok(x) => x,
                    Err(e) => {
                        self.error = Some(e);
                        return;
                    }
                };
                self.add_source(&id, release, None, None, context);
            }
            Msg::TorrentFiles(root, slot) => {
                let Some(files) = take(&slot) else { return };
                let Some(t) = self.torrents.get_mut(&root) else { return };
                t.reading = false;
                match files {
                    Ok((files, hash)) => {
                        // the same torrent in the window already (from another source): this one not
                        if let Some(h) = &hash {
                            if self.torrents.iter().any(|(r, o)| *r != root && o.hash.as_deref() == Some(h.as_str())) {
                                self.forget_torrent(&root, context);
                                return;
                            }
                            if let Some(t) = self.torrents.get_mut(&root) {
                                t.hash = Some(h.clone());
                            }
                        }
                        let names: Vec<String> = files.into_iter().map(|(p, _)| p).collect();
                        // a magnet link without a name: the release called as the torrent is (its
                        // folder, or its one file), not by its hash
                        if let Some(t) = self.torrents.get_mut(&root)
                            && t.release.title.len() == 40
                            && t.release.title.chars().all(|c| c.is_ascii_hexdigit())
                        {
                            let top: Vec<&str> = names.iter().map(|n| n.split(['/', '\\']).next().unwrap_or("")).collect();
                            let name = if names.len() > 1 && top.iter().all(|x| *x == top[0]) && names.iter().any(|n| n.contains(['/', '\\'])) {
                                top[0].to_string()
                            } else {
                                names.first().map(|n| n.rsplit(['/', '\\']).next().unwrap_or(n).to_string()).unwrap_or_default()
                            };
                            if !name.is_empty() {
                                t.release.title = name;
                            }
                        }
                        episodist::plan::set_virtual(&root, &names);
                        if !self.paths.contains(&root) {
                            self.paths.push(root);
                        }
                        // (also while loading: planned anew with it)
                        self.unchecked = self.unchecked_now();
                        self.load(context);
                    }
                    Err(e) => t.error = Some(format!("{} {}", tr("obsah torrentu nelze zjistit:", "cannot read the torrent:"), note_text(&e))),
                }
            }
            Msg::TorrentForget(root) => self.forget_torrent(&root, context),
            Msg::TorrentPick => {
                if let Some(p) = pick_torrent() {
                    self.update(Msg::TorrentGiven(Given::File(p)), context);
                }
            }
            Msg::TorrentPaste => match clipboard_text().and_then(|t| torrent_link(&t)) {
                Some(link) => self.update(Msg::TorrentGiven(Given::Magnet(link)), context),
                None => self.error = Some(tr("Ve schránce není magnet odkaz ani odkaz na soubor .torrent či video: zkopírujte ho a zkuste to znovu.", "There is no magnet link or link to a .torrent or a video on the clipboard: copy one and try again.").to_string()),
            },
            Msg::DownloadsOpen(show) => {
                // the season folders its episodes go to
                let mut dirs: Vec<PathBuf> = self.download_info.iter().filter(|(k, _)| k.0 == show).filter_map(|(_, (_, t))| t.parent().map(Path::to_path_buf)).collect();
                dirs.sort();
                dirs.dedup();
                let Some(engine) = self.any_engine() else { return };
                let report = context.completion();
                std::thread::spawn(move || {
                    if let Ok(s) = engine.client.show(show) {
                        let _ = report.complete(Msg::DownloadsOpened(Arc::new(Mutex::new(Some((s, dirs))))));
                    }
                });
            }
            Msg::DownloadsOpened(slot) => {
                let Some((show, dirs)) = take(&slot) else { return };
                for d in dirs {
                    self.download_dirs.insert(d.clone(), show.clone());
                    if !self.paths.contains(&d) {
                        // (made now when nothing came yet: the folder opens all the same)
                        let _ = std::fs::create_dir_all(&d);
                        self.paths.push(d);
                    }
                }
                self.load(context);
            }
            Msg::AgentState(slot) => {
                let Some(state) = take(&slot) else { return };
                // whether peers reach the downloads: asked a while apart (not known yet: asked
                // again a little later)
                if self.torrents_on() && self.network_asked.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                    self.network_asked = Some(std::time::Instant::now());
                    let report = context.completion();
                    std::thread::spawn(move || {
                        for _ in 0..6 {
                            if let Ok((r, port, address)) = episodist::queue::network() {
                                if r.is_some() {
                                    let _ = report.complete(Msg::Network(r, port, address));
                                    return;
                                }
                            }
                            std::thread::sleep(Duration::from_secs(20));
                        }
                    });
                }
                let jobs = state.unwrap_or_default();
                // the episodes' downloads as the process tells them (the latest job of each)
                let before = std::mem::take(&mut self.downloads);
                self.download_paused.clear();
                self.download_order.clear();
                for j in &jobs {
                    if let Some(k) = j.keys.iter().min_by_key(|k| (k.1, k.2))
                        && !self.download_order.contains(&(k.0, k.1))
                    {
                        self.download_order.push((k.0, k.1));
                    }
                }
                self.download_info.clear();
                for j in &jobs {
                    self.job_shows.insert(j.keys[0].0, j.show.clone());
                    for (n, k) in j.keys.iter().enumerate() {
                        if let Some(t) = j.targets.get(n) {
                            self.download_info.insert(*k, (j.release.clone(), t.clone()));
                        }
                        self.downloads.insert(*k, j.status.clone());
                        if j.paused {
                            self.download_paused.insert(*k);
                        }
                        // the release taken now (another one tried: its sound)
                        if j.status.is_running() && self.hunts.contains_key(&(k.0, k.1)) {
                            self.hunt_pick.insert(*k, j.release.clone());
                        }
                    }
                }
                // a cancel asked for and not yet told: kept so
                for (k, d) in before {
                    if matches!(d, Downloading::Cancelled) && self.downloads.get(&k).is_none_or(|d| d.is_running()) && jobs.iter().any(|j| j.keys.contains(&k)) {
                        self.downloads.insert(k, d);
                    }
                }
                // ended ones of this window: done (the folders read again), cancelled (to be
                // downloaded again, unchecked), failed (shown)
                let mut done = false;
                for (k, d) in self.downloads.clone() {
                    if d.is_running() {
                        self.downloading_here.insert(k);
                        continue;
                    }
                    if !self.downloading_here.remove(&k) {
                        continue;
                    }
                    match d {
                        Downloading::Done => {
                            done = true;
                            self.hunt_on.remove(&k);
                            if let Some(SeasonSearch::Done { missing, .. }) = self.hunts.get_mut(&(k.0, k.1)) {
                                missing.retain(|m| m.episode != k.2);
                            }
                        }
                        Downloading::Cancelled => {
                            self.hunt_on.remove(&k);
                        }
                        _ => {}
                    }
                }
                // ended long ago, or cancelled: as if never downloaded (the row offers it again)
                self.downloads.retain(|_, d| !matches!(d, Downloading::Done | Downloading::Cancelled));
                if done {
                    self.load(context);
                }
            }
            Msg::Fetched(slot) => {
                if let Some((video, language, f)) = take(&slot) {
                    self.fetched.insert((self.now_at(video), language), f);
                }
            }
            Msg::FetchDone => {
                self.fetch_task = None;
                self.fetched.retain(|_, f| !matches!(f, Fetch::Searching));
                if !self.fetch_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    self.start_fetch(context);
                }
            }
            Msg::FetchStop => {
                self.fetch_stop.store(true, std::sync::atomic::Ordering::Relaxed);
                self.fetch_all = false;
            }
            Msg::HeaderTracks(slot) => {
                self.inspect_task = None;
                if let Some(found) = take(&slot) {
                    self.header_tracks.extend(found);
                }
                self.start_fetch(context);
            }
            Msg::Headers(slot) => {
                self.header_task = None;
                if let Some(found) = take(&slot) {
                    self.header_languages.extend(found);
                }
            }
            Msg::FetchAll => {
                self.fetch_all = true;
                self.start_fetch(context);
            }
            Msg::CheckFetch(video, language, on) => {
                if on {
                    self.fetch_unchecked.remove(&(video, language));
                } else {
                    self.fetch_unchecked.insert((video, language));
                }
            }
            Msg::SubtitleLanguage(code, on) => {
                let mut list = self.subtitle_languages();
                list.retain(|l| l != code);
                if on {
                    list.push(code.to_string());
                }
                // in the order chosen (the first comes first)
                self.lang_text.clear();
                self.config.subtitles.languages = list;
                let _ = self.config.save(&self.config_path);
                self.start_fetch(context);
            }
            Msg::LoginUser(site, t) => self.logins.entry(site).or_default().user = t,
            Msg::LoginPassword(site, t) => self.logins.entry(site).or_default().password = t,
            Msg::Login(site) => {
                let key = episodist::opensubtitles::app_key(&self.config.subtitles.opensubtitles_key);
                let l = self.logins.entry(site).or_default();
                if l.busy || l.user.is_empty() || l.password.is_empty() {
                    return;
                }
                l.busy = true;
                l.error = None;
                let (user, password) = (l.user.clone(), std::mem::take(&mut l.password));
                self.menu_task = Some(context.spawn_background(move |_| {
                    // tried first, kept only when it works
                    let tried = match site {
                        "opensubtitles.com" => match key {
                            Some(k) => episodist::opensubtitles::OpenSubtitles::new(&k).login(&user, &password),
                            None => Err(anyhow::anyhow!(tr("Nejdřív zadejte klíč aplikace.", "The app's key is needed first."))),
                        },
                        _ => episodist::titulky::Titulky::new().login(&user, &password),
                    };
                    let done = tried
                        .and_then(|()| episodist::secrets::save(site, &user, &password))
                        .map(|()| user)
                        .map_err(|e| format!("{e:#}"));
                    Msg::LoggedIn(site, Arc::new(Mutex::new(Some(done))))
                }));
            }
            Msg::LoggedIn(site, slot) => {
                if let Some(done) = take(&slot) {
                    let l = self.logins.entry(site).or_default();
                    l.busy = false;
                    match done {
                        Ok(user) => l.logged_in = Some(user),
                        Err(e) => l.error = Some(note_text(&e)),
                    }
                }
            }
            Msg::Logout(site) => {
                let _ = episodist::secrets::delete(site);
                self.logins.entry(site).or_default().logged_in = None;
            }
            Msg::OpenSubtitlesKey(k) => {
                self.config.subtitles.opensubtitles_key = k.trim().to_string();
                let _ = self.config.save(&self.config_path);
            }
            Msg::Inside(Some(i)) => {
                let inside = match i {
                    1 => episodist::config::Inside::TextOnly,
                    2 => episodist::config::Inside::Never,
                    _ => episodist::config::Inside::Enough,
                };
                if inside != self.config.subtitles.inside {
                    self.config.subtitles.inside = inside;
                    let _ = self.config.save(&self.config_path);
                    // looked for again with the new rule
                    self.fetched.clear();
                    self.start_fetch(context);
                }
            }
            Msg::Inside(None) => {}
            Msg::LangFocus(on) => self.lang_focus = on,
            Msg::NewShowOpen => self.new_show = Some(NewShow::default()),
            Msg::NewShowFor(show) => {
                self.new_show = Some(NewShow { text: show.label(), found: vec![*show.clone()], ..Default::default() });
                self.update(Msg::NewShowPick(show.label()), context);
            }
            Msg::NewShowClose => self.new_show = None,
            Msg::NewShowFocus(on) => {
                if let Some(n) = &mut self.new_show {
                    n.focus = on;
                }
            }
            Msg::NewShowText(t) => {
                let Some(n) = &mut self.new_show else { return };
                n.text = t;
                // searched after a pause in typing (300 ms), not after every letter
                n.typed += 1;
                let typed = n.typed;
                let report = context.completion();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    let _ = report.complete(Msg::NewShowPause(typed));
                });
            }
            Msg::NewShowPause(typed) => {
                let Some(n) = &self.new_show else { return };
                if n.typed != typed {
                    return;
                }
                let t = n.text.clone();
                // TVmaze asked for shows of that name (a few letters at least)
                if t.trim().chars().count() >= 2
                    && let Some(engine) = self.any_engine()
                {
                    if let Some(n) = &mut self.new_show {
                        n.looking = true;
                    }
                    let report = context.completion();
                    std::thread::spawn(move || {
                        // (the last word may be still being typed: see search_typed)
                        let found = engine.client.search_typed(&t).unwrap_or_default();
                        let _ = report.complete(Msg::NewShowFound(Arc::new(Mutex::new(Some(found)))));
                    });
                }
            }
            Msg::NewShowFound(slot) => {
                if let (Some(n), Some(found)) = (&mut self.new_show, take(&slot)) {
                    n.found = found;
                    n.looking = false;
                }
            }
            Msg::NewShowPick(label) => {
                let Some(n) = &mut self.new_show else { return };
                let Some(show) = n.found.iter().find(|s| s.label() == label).cloned() else { return };
                n.text = show.label();
                // the same show again: what is chosen stays
                if n.show.as_ref().is_some_and(|s| s.id == show.id) {
                    n.found.clear();
                    return;
                }
                n.show = Some(show.clone());
                // picked: the list of names closes (it opens again when typed in)
                n.found.clear();
                n.seasons.clear();
                n.chosen.clear();
                n.hunts.clear();
                n.pick.clear();
                n.subs_found.clear();
                n.subs_set.clear();
                n.error = None;
                n.busy = true;
                if let Some(engine) = self.any_engine() {
                    let report = context.completion();
                    std::thread::spawn(move || {
                        let e = engine.client.episodes(show.id).map_err(|e| format!("TVmaze: {e:#}"));
                        let _ = report.complete(Msg::NewShowEpisodes(show.id, Arc::new(Mutex::new(Some(e)))));
                    });
                }
            }
            Msg::NewShowEpisodes(id, slot) => {
                let Some(n) = &mut self.new_show else { return };
                // (an answer for a show picked before: dropped)
                if n.show.as_ref().is_none_or(|s| s.id != id) {
                    return;
                }
                n.busy = false;
                match take(&slot) {
                    Some(Ok(episodes)) => {
                        let mut seasons: Vec<(u32, Vec<(u32, String)>)> = Vec::new();
                        for e in episodes.iter().filter(|e| e.aired()) {
                            let Some(number) = e.number else { continue };
                            match seasons.iter_mut().find(|(s, _)| *s == e.season) {
                                Some((_, list)) => list.push((number, e.name.clone())),
                                None => seasons.push((e.season, vec![(number, e.name.clone())])),
                            }
                        }
                        seasons.sort_by_key(|(s, _)| *s);
                        // (season 0: specials, not offered)
                        seasons.retain(|(s, _)| *s > 0);
                        n.seasons = seasons;
                    }
                    Some(Err(e)) => n.error = Some(e),
                    None => {}
                }
                // what is had already (out of the dialog's borrow)
                self.update(Msg::NewShowHave, context);
            }
            Msg::NewShowHave => {
                let Some(n) = &self.new_show else { return };
                let (Some(show), seasons) = (n.show.clone(), n.seasons.iter().map(|(s, _)| *s).collect::<Vec<_>>()) else { return };
                let have = self.episodes_had(&show, &seasons);
                if let Some(n) = &mut self.new_show {
                    n.have = have;
                }
            }
            Msg::NewShowSeason(season, on) => {
                if let Some(n) = &mut self.new_show {
                    if on {
                        n.chosen.insert(season);
                    } else {
                        n.chosen.remove(&season);
                        n.hunts.remove(&season);
                    }
                }
                // checked: looked for at once (that season)
                if on {
                    self.find_new_show(&[season], context);
                }
            }
            Msg::NewShowPickRelease(season, group, quality) => {
                if let Some(n) = &mut self.new_show {
                    n.pick.insert(season, (group, quality));
                }
                // (all its releases asked who shares them: in the list only its weakest was)
                if let Some(n) = &self.new_show
                    && let Some(hunt) = n.hunts.get(&season)
                {
                    let (options, ranked) = season_options(hunt, season, &self.config.torrents.prefs);
                    if let Some(option) = season_option(hunt, &options, n.pick.get(&season)) {
                        let releases: Vec<episodist::prowlarr::Release> = option_releases(hunt, &ranked, &option).into_iter().map(|(_, c)| c.release).collect();
                        episodist::swarm::ask_whole(releases.clone());
                        let report = context.completion();
                        std::thread::spawn(move || {
                            // (begun in the background: a moment for it to be marked asked)
                            std::thread::sleep(Duration::from_millis(200));
                            redraw_while_asked(&releases, &|| {
                                let _ = report.clone().complete(Msg::Nothing);
                            });
                        });
                    }
                }
                self.look_brought(context);
            }
            Msg::NewShowHunted(id, slot) => {
                // (for a show picked before: dropped)
                // (unchecked meanwhile: dropped too)
                if let (Some(n), Some((season, h))) = (&mut self.new_show, take(&slot))
                    && n.show.as_ref().is_some_and(|s| s.id == id)
                    && n.chosen.contains(&season)
                {
                    n.hunts.insert(season, h);
                }
                self.look_brought(context);
            }
            Msg::NewShowBrought(title, slot) => {
                if let (Some(n), Some(b)) = (&mut self.new_show, take(&slot)) {
                    n.brought.insert(title, b);
                }
            }
            Msg::NewShowDownload => self.download_new_show(context),
            Msg::NewShowSubtitles(language, on) => {
                if let Some(n) = &mut self.new_show {
                    n.subs_set.insert(language, on);
                }
            }
            Msg::NewShowSubsFound(id, slot) => {
                if let (Some(n), Some((season, found))) = (&mut self.new_show, take(&slot))
                    && n.show.as_ref().is_some_and(|s| s.id == id)
                {
                    n.subs_found.insert(season, Some(found));
                }
            }
            Msg::TorrentsOn(on) => {
                self.config.torrents.enabled = Some(on);
                let _ = self.config.save(&self.config_path);
                self.check_prowlarr(context);
            }
            Msg::ProwlarrState(s) => self.prowlarr_state = Some(s),
            Msg::OpenLink(url) => {
                let _ = std::process::Command::new("explorer").arg(url).spawn();
            }
            Msg::OpenFolder(folder, file) => {
                use std::os::windows::process::CommandExt as _;
                let mut c = std::process::Command::new("explorer");
                // (Explorer reads "/select,"path"" itself: not quoted as one argument)
                match file.filter(|f| f.exists()) {
                    Some(f) => c.raw_arg(format!("/select,\"{}\"", f.display())),
                    None => c.arg(&folder),
                };
                let _ = c.spawn();
            }
            // (from a source: only a web page, never a file or a program)
            Msg::OpenUrl(url) => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    let _ = std::process::Command::new("explorer").arg(url).spawn();
                }
            }
            Msg::WatchNew(on) => {
                self.config.watch.new_episodes = on;
                let _ = self.config.save(&self.config_path);
            }
            Msg::Autostart(on) => {
                let done = if on { crate::autostart::enable() } else { crate::autostart::disable() };
                match done {
                    Ok(()) => self.autostart = on,
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
                self.autostart = crate::autostart::enabled();
            }
            Msg::ProwlarrUrl(v) => {
                self.config.torrents.prowlarr_url = Some(v).filter(|v| !v.trim().is_empty());
                let _ = self.config.save(&self.config_path);
            }
            Msg::ProwlarrKey(v) => {
                self.config.torrents.prowlarr_key = Some(v).filter(|v| !v.trim().is_empty());
                let _ = self.config.save(&self.config_path);
            }
            Msg::Quality(q, on) => {
                let list = &mut self.config.torrents.prefs.qualities;
                list.retain(|x| !x.eq_ignore_ascii_case(q));
                if on {
                    list.push(q.to_string());
                }
                // best first
                list.sort_by_key(|x| QUALITIES.iter().position(|q| q.eq_ignore_ascii_case(x)).unwrap_or(QUALITIES.len()));
                let _ = self.config.save(&self.config_path);
            }
            Msg::Sound(v) => {
                self.config.torrents.prefs.sounds = v;
                let _ = self.config.save(&self.config_path);
            }
            Msg::Sources(i) => {
                if let Some((_, _, order)) = SOURCE_ORDERS.get(i) {
                    self.config.torrents.prefs.sources = order.iter().map(|x| x.to_string()).collect();
                    let _ = self.config.save(&self.config_path);
                }
            }
            Msg::Ranges(i) => {
                if let Some((_, _, order)) = RANGE_ORDERS.get(i) {
                    self.config.torrents.prefs.ranges = order.iter().map(|x| x.to_string()).collect();
                    let _ = self.config.save(&self.config_path);
                }
            }
            Msg::Codecs(i) => {
                if let Some((_, _, order)) = CODEC_ORDERS.get(i) {
                    self.config.torrents.prefs.codecs = order.iter().map(|x| x.to_string()).collect();
                    let _ = self.config.save(&self.config_path);
                }
            }
            Msg::LangText(t) => self.lang_text = t,
            Msg::PicturesBeside(on) => {
                self.config.subtitles.pictures_beside = on;
                episodist::subtitles::set_pictures_beside(on);
                let _ = self.config.save(&self.config_path);
                self.replan(context);
            }
            Msg::MoveOthers(on) => {
                self.config.subtitles.move_others = on;
                let _ = self.config.save(&self.config_path);
                self.replan(context);
            }
            Msg::SettingsTab(name) => {
                if let Some(i) = SETTINGS_TABS.iter().position(|(cs, en)| tr(cs, en) == name) {
                    self.settings_tab = i;
                }
            }
            Msg::SourceRule(key, ending, marked) => {
                let (show, season) = key_parts(&key).unwrap_or((0, None));
                let sources = &mut self.config.timing.sources;
                // chosen for the whole show: its seasons' own choices go
                if !key.contains('/') {
                    sources.retain(|k, _| k.split('/').next() != Some(key.as_str()));
                }
                match ending {
                    Some(e) => sources.insert(key, e),
                    None => sources.remove(&key),
                };
                let _ = self.config.save(&self.config_path);
                // what was found for its episodes was judged against the old source: judged
                // again (the sites' lists and files are kept: nothing asked anew)
                let videos: HashSet<PathBuf> = self
                    .plans
                    .iter()
                    .filter(|p| p.show.as_ref().is_some_and(|s| s.id == show))
                    .flat_map(|p| &p.items)
                    .filter(|i| season.is_none_or(|n| i.episode.as_ref().is_some_and(|e| e.season == n)))
                    .map(|i| i.src.clone())
                    .collect();
                self.fetched.retain(|(v, _), f| !videos.contains(v) || !matches!(f, Fetch::Found { .. } | Fetch::Missing(_)));
                self.update(Msg::TimingSource(marked, Vec::new()), context);
                self.start_fetch(context);
            }
            Msg::CheckTiming(list, again) => {
                let tolerance = self.config.timing.tolerance_ms;
                for (sub, video) in list {
                    if again {
                        episodist::sync::forget_fit(&sub, &video, tolerance);
                        self.timing.remove(&sub);
                    } else if matches!(self.timing.get(&sub), Some(Timing::Missing(_))) {
                        // could not be checked: tried again
                        self.timing.remove(&sub);
                    }
                    self.timing_asked.insert(sub);
                }
                self.start_timing(context);
            }
            Msg::TimingSource(off, on) => {
                for (sub, video) in &off {
                    episodist::sync::set_reference(sub, video, false);
                }
                for (sub, video) in &on {
                    episodist::sync::set_reference(sub, video, true);
                }
                // checked again, against the new reference (also subtitles not being changed); what
                // was kept as fitting the old one is forgotten
                let videos: HashSet<&PathBuf> = off.iter().chain(&on).map(|(_, v)| v).collect();
                let tolerance = self.config.timing.tolerance_ms;
                for i in self.plans.iter().flat_map(|p| &p.items).filter(|i| videos.contains(&i.src)) {
                    for c in &i.companions {
                        episodist::sync::forget_fit(&c.from, &i.src, tolerance);
                    }
                }
                self.references.lock().unwrap().clear();
                self.timing.clear();
                self.timing_all = true;
                self.start_timing(context);
            }
            Msg::CacheClear => {
                if let Err(e) = episodist::tvmaze::clear_cache() {
                    self.error = Some(format!("{}: {e}", tr("Mezipaměť nelze vymazat", "Cannot empty the cache")));
                }
                // what this window keeps in memory goes too
                self.references.lock().unwrap().clear();
                self.cache_size = episodist::tvmaze::cache_size();
            }
            Msg::SettingsClosed => {
                self.settings = false;
                let _ = self.config.save(&self.config_path);
                if self.config.timing.tolerance_ms != self.checked_with {
                    self.timing.clear();
                    self.start_timing(context);
                }
            }
            Msg::Language(Some(i)) => {
                let language = ["auto", "cs", "en"].get(i).unwrap_or(&"auto").to_string();
                if language != self.config.language {
                    set_language(&language);
                    self.config.language = language;
                    // the timing notes are written in the language: written again (quick, kept)
                    self.timing.clear();
                    self.start_timing(context);
                }
            }
            Msg::Language(None) => {}
            Msg::GenericTitles(leave_out) => {
                if self.config.naming.keep_generic_titles == leave_out {
                    self.config.naming.keep_generic_titles = !leave_out;
                    self.replan(context);
                }
            }
        }
    }

    fn view(&self, _input: &Input, context: &mut ViewContext<Self>) -> View {
        // Header: what the window is for; the shows are in the table
        // no heading: the window's title says Episodist, the buttons stand on the right
        // (a narrow window: their icons only, the names in tooltips)
        // (with "Undo renaming" there is one button more)
        let narrow = self.width < 720.0;
        context.on_window_size(context.callback(|s: WindowSize| Msg::Size(s.width, s.height)));
        let mut header_parts: Vec<View> = Vec::new();
        // A button with an icon and its name; in a narrow window just the icon, the name in a tooltip.
        let tool = |column: i32, glyph: &'static str, label: &'static str, tip: Option<&'static str>, enabled: bool, msg: fn() -> Msg| -> View {
            let button = Button::new()
                .grid_column(column)
                .content(StackPanel::new().orientation(Orientation::Horizontal).spacing(if narrow { 0.0 } else { 8.0 }).children((
                    FontIcon::new().glyph(glyph).font_size(14.0),
                    TextBlock::new().text(if narrow { "" } else { label }),
                )))
                .is_enabled(enabled)
                .on_click(context.callback(move |()| msg()));
            match (narrow, tip) {
                (_, Some(tip)) => button.tip(tip),
                (true, None) => button.tip(label),
                (false, None) => button.into(),
            }
        };
        // Pick folders with the system's dialog (besides dropping them, or the context menu).
        header_parts.push(tool(
            3,
            "\u{E838}",
            tr("Přidat složku…", "Add folder…"),
            Some(tr("Přidat složky se seriály [Ctrl+O]", "Add folders with shows [Ctrl+O]")),
            !self.loading && !self.moving,
            || Msg::Browse,
        ));
        // Downloads, one button: a show found (the button; when Prowlarr is on), a torrent from a
        // file or a link (its arrow)
        {
            // (every way to download: finding a show too, as the button does, when Prowlarr is on)
            let find = self.torrents_on();
            let torrents = || {
                let mut items = Vec::new();
                if find {
                    items.push(MenuItem::item("show", tr("Najít seriál…", "Find a show…")));
                    items.push(MenuItem::separator("sep"));
                }
                items.push(MenuItem::item("file", tr("Otevřít soubor .torrent…", "Open a .torrent file…")));
                items.push(MenuItem::item("link", tr("Vložit odkaz ze schránky (Ctrl+V)", "Paste a link from the clipboard (Ctrl+V)")));
                Menu::new(
                    items,
                    context.callback(|k: Key| {
                        if k == Key::from("show") {
                            Msg::NewShowOpen
                        } else if k == Key::from("file") {
                            Msg::TorrentPick
                        } else {
                            Msg::TorrentPaste
                        }
                    }),
                )
            };
            let label = |text: &'static str| {
                StackPanel::new().orientation(Orientation::Horizontal).spacing(if narrow { 0.0 } else { 8.0 }).children((FontIcon::new().glyph("\u{E896}").font_size(14.0), TextBlock::new().text(if narrow { "" } else { text })))
            };
            if self.torrents_on() {
                header_parts.push(
                    SplitButton::new()
                        .content(label(tr("Stáhnout…", "Download…")))
                        .on_click(context.callback(|()| Msg::NewShowOpen))
                        .is_enabled(!self.moving)
                        .tip(tr("Najít a stáhnout seriál (šipka: torrent ze souboru nebo odkazu; soubor lze i přetáhnout do okna, odkaz vložit Ctrl+V)", "Find and download a show (the arrow: a torrent from a file or a link; a file can be dropped on the window, a link pasted with Ctrl+V)"))
                        .menu(torrents()),
                );
            } else {
                header_parts.push(
                    DropDownButton::new()
                        .content(label(tr("Stáhnout torrent", "Download a torrent")))
                        .is_enabled(!self.moving)
                        .tip(tr("Torrent ze souboru nebo odkazu (soubor lze i přetáhnout do okna, odkaz vložit Ctrl+V)", "A torrent from a file or a link (a file can be dropped on the window, a link pasted with Ctrl+V)"))
                        .menu(torrents()),
                );
            }
        }
        // the rest, used less: ⋯ (load from TVmaze again, empty the window, undo the last renaming)
        {
            let idle = !self.loading && !self.moving;
            let reload = tr("Načíst znovu z TVmaze (F5)", "Load from TVmaze again (F5)");
            let empty = tr("Vyprázdnit okno", "Empty the window");
            let undo = if self.last_renamed > 0 {
                format!("{} ({} {})", tr("Vrátit poslední přejmenování", "Undo the last renaming"), self.last_renamed, tr("souborů", "files"))
            } else {
                tr("Vrátit poslední přejmenování", "Undo the last renaming").to_string()
            };
            let on = |key: &'static str, text: String, enabled: bool| if enabled { MenuItem::item(key, text) } else { MenuItem::disabled(key, text) };
            let items = vec![
                on("reload", reload.to_string(), idle && !self.paths.is_empty() && self.engine.is_some()),
                on("empty", empty.to_string(), idle && !self.paths.is_empty()),
                MenuItem::separator("sep"),
                on("undo", undo, idle && self.save_task.is_none() && self.last_renamed > 0),
            ];
            header_parts.push(
                Button::new()
                    .content(StackPanel::new().orientation(Orientation::Horizontal).children((FontIcon::new().glyph("\u{E712}").font_size(14.0), TextBlock::new().text(""))))
                    .is_enabled(!self.moving)
                    .tip(tr("Další", "More"))
                    .menu(Menu::new(
                        items,
                        context.callback(|k: Key| {
                            if k == Key::from("reload") {
                                Msg::Refresh
                            } else if k == Key::from("empty") {
                                Msg::Clear
                            } else if k == Key::from("undo") {
                                Msg::Undo
                            } else {
                                Msg::Nothing
                            }
                        }),
                    )),
            );
        }
        // The downloads done (their history): only an icon, as Settings
        header_parts.push(
            Button::new()
                .content(StackPanel::new().orientation(Orientation::Horizontal).children((
                    FontIcon::new().glyph("\u{E81C}").font_size(14.0),
                    TextBlock::new().text(""),
                )))
                .on_click(context.callback(|()| Msg::HistoryOpen))
                .tip(tr("Staženo (historie stahování)", "Downloaded (the downloads' history)")),
        );
        // Settings: only an icon (not used often)
        header_parts.push(
            Button::new()
                // an empty line of text next to the icon: as high as the buttons with a name
                .content(StackPanel::new().orientation(Orientation::Horizontal).children((
                    FontIcon::new().glyph("\u{E713}").font_size(14.0),
                    TextBlock::new().text(""),
                )))
                .on_click(context.callback(|()| Msg::SettingsOpen))
                .is_enabled(!self.moving)
                .tip(tr("Nastavení", "Settings")),
        );
        // side by side, 8 px apart (only the buttons there are)
        let header = StackPanel::new().orientation(Orientation::Horizontal).spacing(8.0).children(header_parts);

        // Format
        let mut format_items: Vec<String> = self.formats.iter().map(|t| self.example(t)).collect();
        format_items.push(tr("Vlastní…", "Own…").to_string());
        let format = ComboBox::new()
            .element_ref(&self.format_ref)
            .header(tr("Formát názvu", "Name format"))
            .items_source(format_items)
            .selected_index(self.formats.iter().position(|t| *t == self.template))
            // as wide as there is room for, up to a limit (no need for more in a wide window)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            // (nothing renamed: the format does not matter)
            .is_enabled(!self.loading)
            .on_selection_changed(context.callback(Msg::Format));
        // the format on the left, the buttons on its right, in one line
        let format: View = match &self.custom {
            Some(t) => self.custom_view(t, context),
            None => format.into(),
        };
        let format = Grid::new()
            .grid_row(1)
            // the box takes the room up to 420 px, what is left stays empty before the buttons
            .columns([GridLength::STAR.max(420.0), GridLength::Star(0.001), GridLength::Auto])
            .children((
                format,
                // the same gap as between the buttons
                header.grid_column(2).margin(Thickness::new(8.0, 0.0, 0.0, 0.0)).vertical_alignment(VerticalAlignment::Bottom),
            ));

        // [x] | current name | (i) | new name
        // How wide each name column would like to be (about 7.8 px a character of 14 px text).
        let (mut need_old, mut need_new) = (12usize, 12usize);
        for item in self.plans.iter().flat_map(|p| &p.items) {
            // a video's badges for its subtitles inside: about 3 characters each, at most 3 and "+n"
            let badges = 0;
            match &item.action {
                Action::Rename(dst) => {
                    need_old = need_old.max(file_name(&item.src).chars().count() + badges);
                    need_new = need_new.max(self.new_label(&item.src, dst).0.chars().count() + file_name(dst).chars().count());
                }
                // named right (shown under a folded show too): its name needs the room as well, in
                // both columns (the new one repeats it, grey)
                Action::Unchanged => {
                    need_old = need_old.max(file_name(&item.src).chars().count() + badges);
                    need_new = need_new.max(file_name(&item.src).chars().count());
                }
                Action::Skip(_) => need_old = need_old.max(file_name(&item.src).chars().count()),
            }
            for c in &item.companions {
                // (its language badge after it: about 3 characters)
                let badge = 0;
                need_old = need_old.max(file_name(&c.from).chars().count() + badge);
                need_new = need_new.max(self.new_label(&c.from, &c.to).0.chars().count() + file_name(&c.to).chars().count());
            }
            // subtitles found: their name, the language badge and the site's icon (about 6
            // characters), and where they end up
            for (code, _, _) in SUBTITLE_LANGUAGES {
                if let Some(Fetch::Found { ext, .. }) = self.fetched.get(&(item.src.clone(), *code))
                    && let Some(to) = self.fetch_shown(item, code, ext)
                {
                    let now = self.fetch_target(item, code, ext).map_or(0, |p| file_name(&p).chars().count());
                    need_old = need_old.max(now);
                    need_new = need_new.max(self.new_label(&item.src, &to).0.chars().count() + file_name(&to).chars().count());
                }
            }
        }
        // the files of shows still to be picked (in grey under their line) as well, and their
        // line: the name and the box to pick it (340 px) in this column, not over the new names
        if let Some(engine) = &self.engine {
            for a in &self.pending {
                let line = (a.hint.name.chars().count() as f64 * 7.8 + 12.0 + 340.0 - 20.0) / 7.4;
                need_old = need_old.max(line.ceil() as usize);
                for (path, _) in engine.groups.get(a.group).map(|g| g.files.as_slice()).unwrap_or_default() {
                    need_old = need_old.max(file_name(path).chars().count());
                }
            }
        }
        // never narrower than the column titles (all named right: nothing new to show)
        // (found subtitles have the download icon in front: 20 px)
        // (a status icon after a name: 24 px more)
        let (mut need_old, need_new) = (need_old.max(16) as f64 * 7.4 + 20.0, need_new.max(12) as f64 * 7.8);
        // After the current names, one column of small parts, each the same width in every row so
        // that alike things stand under each other: the languages (as many badges as the most
        // any row has), the site subtitles come from (when any are found), the status (timing,
        // warnings, a ring).
        let mut most_badges = 0usize;
        let mut sources = false;
        for item in self.plans.iter().flat_map(|p| &p.items) {
            most_badges = most_badges.max(self.inside_badges(item).0.len());
            if item.companions.iter().any(|c| episodist::subtitles::subtitle_language(&c.from).is_some()) {
                most_badges = most_badges.max(1);
            }
            for (code, _, _) in SUBTITLE_LANGUAGES {
                if matches!(self.fetched.get(&(item.src.clone(), *code)), Some(Fetch::Found { .. })) {
                    most_badges = most_badges.max(1);
                    sources = true;
                }
            }
        }
        if let Some(engine) = &self.engine {
            for a in &self.pending {
                for (path, _) in engine.groups.get(a.group).map(|g| g.files.as_slice()).unwrap_or_default() {
                    most_badges = most_badges.max(self.header_badge_languages(path).len());
                }
            }
        }
        let badge_width = match most_badges {
            0 => 0.0,
            n if n > 3 => 3.0 * 15.0 + 2.0 * 4.0 + 4.0 + 20.0,
            n => n as f64 * 15.0 + (n - 1) as f64 * 4.0,
        };
        let source_width = if sources { 16.0 } else { 0.0 };
        // room for "42 %" while something is downloaded (icons keep their place on the right)
        let status_width = if self.downloads.values().any(Downloading::is_running) { 48.0 } else { 16.0 };
        let details_width = badge_width + source_width + status_width + 2.0 * 6.0;
        // a show's line (its name, its season, ✎ and ⟳) stays within the first column too
        for p in self.plans.iter().filter(|p| p.show.is_some() && !merged_away(p)) {
            let name = p.show.as_ref().map_or(0, |s| s.label().chars().count());
            need_old = need_old.max(name as f64 * 8.2 + 64.0 + 70.0);
        }
        // first column: ▾ / ▸ to fold a show's section (none with one show)
        // shows with several seasons: one line for the show, its seasons under it (one more fold)
        let mut per_show: HashMap<String, Vec<usize>> = HashMap::new();
        for (g, p) in self.plans.iter().enumerate() {
            if !self.is_pending(g) && !merged_away(p) {
                per_show.entry(show_key(p)).or_default().push(g);
            }
        }
        let mut shown_key: Option<String> = None;
        let fold_width = if self.plans.is_empty() {
            0.0
        } else if per_show.values().any(|v| v.len() > 1) {
            32.0
        } else {
            16.0
        };
        // The two name columns share the table's width half and half. One that needs more takes
        // what the other does not need; only when both together do not fit, the longer one is
        // shortened (ending with "…", the whole name in its tooltip) — or both, when each needs
        // more than half.
        // (the table: the window less its margins, the card's edge, the other columns, the gaps
        // between columns and the scroll bar)
        let room = (self.width - 24.0 - 2.0 - 12.0 - fold_width - 20.0 - details_width - 5.0 * 8.0 - 12.0).max(200.0);
        let half = room / 2.0;
        let old_width = if need_old <= half && need_new <= half {
            half
        } else if need_old + need_new <= room {
            if need_old > half { need_old } else { room - need_new }
        } else if need_old < half {
            need_old
        } else if need_new < half {
            room - need_new
        } else {
            half
        };
        let columns = move || {
            [
                GridLength::Pixel(fold_width),
                GridLength::Pixel(20.0),
                GridLength::Pixel(old_width),
                GridLength::Pixel(details_width),
                GridLength::STAR,
                GridLength::Pixel(0.0),
            ]
        };
        // One grid for all the rows, so the columns line up in every row; the header is a grid of
        // its own with the same columns, above the scrolling part, so it stays in view.
        let mut cells: Vec<View> = Vec::new();
        let mut row: i32 = -1;
        // the shows' lines: as high as the lines of the list of shows to pick, with or without the box
        let mut section_rows: Vec<i32> = Vec::new();
        // A name; the whole of it in a tooltip, as long ones end with "…".
        // `indent`: the files of a season under its show sit a step further right
        let cell = |text: String, r: i32, column: i32, bold: bool, indent: f64| -> View {
            let t = TextBlock::new()
                .text(text.clone())
                .font_weight(if bold { FontWeight::SEMI_BOLD } else { FontWeight::NORMAL })
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center);
            if column == 1 {
                // a current name: its kind's icon in front
                return kind_name(None, t).grid_row(r).grid_column(2).margin(Thickness::new(indent, 0.0, 0.0, 0.0)).tip(text);
            }
            t.grid_row(r).grid_column(column + 1).margin(Thickness::new(indent, 0.0, 0.0, 0.0)).tip(text)
        };
        // the new name; a file that moves has its folder in front of it, in grey
        let target = |from: &Path, to: &Path, r: i32| -> View {
            let (folder, name) = self.new_label(from, to);
            if folder.is_empty() {
                return cell(name, r, 3, true, 0.0);
            }
            Grid::new()
                .grid_row(r)
                .grid_column(4)
                .columns([GridLength::Auto, GridLength::STAR])
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    TextBlock::new().text(folder.clone()).opacity(0.6),
                    TextBlock::new()
                        .grid_column(1)
                        .text(name.clone())
                        .font_weight(FontWeight::SEMI_BOLD)
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .tip(to.display().to_string()),
                ))
                .into()
        };
        // cannot be renamed: a warning sign in the checkbox's place, why in its tooltip
        let warn = |r: i32, indent: f64, why: String| -> View {
            Border::new()
                .grid_row(r)
                .grid_column(1)
                .grid_column_span(2)
                .horizontal_alignment(HorizontalAlignment::Left)
                .margin(Thickness::new(indent + 4.0, 0.0, 0.0, 0.0))
                .vertical_alignment(VerticalAlignment::Center)
                .content(tip_icon("\u{E7BA}", 14.0, Color::rgb(0xD2, 0x92, 0x00).into(), why))
                .into()
        };
        // a name in grey: needs no renaming, or cannot be renamed
        // a new name that is the current one: light grey, not bold
        let same = |text: String, r: i32| -> View {
            TextBlock::new()
                .text(text.clone())
                .opacity(0.45)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center)
                .grid_row(r)
                .grid_column(4)
                .tip(text)
        };
        let dim = |text: String, r: i32, indent: f64| -> View {
            let t = TextBlock::new()
                .text(text.clone())
                .opacity(0.7)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center);
            kind_name(None, t).grid_row(r).grid_column(2).margin(Thickness::new(indent, 0.0, 0.0, 0.0)).tip(text)
        };
        // a current name with a note under it in its tooltip (why it waits, why it cannot be renamed)
        let noted = |text: String, r: i32, indent: f64, grey: bool, why: &str| -> View {
            let t = TextBlock::new()
                .text(text.clone())
                .opacity(if grey { 0.7 } else { 1.0 })
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center);
            let tip = format!("{text}\n\n{}", wrap(why, 44));
            kind_name(None, t).grid_row(r).grid_column(2).margin(Thickness::new(indent, 0.0, 0.0, 0.0)).tip(tip)
        };
        // (i) before the new name, its tooltip says why. Blue: just so you know (no title yet,
        // paired by guess). Amber (!): cannot be renamed.
        // One icon before the new name: the most important of what there is to say about the file,
        // everything in its tooltip. Amber ⚠ (a file in the way, timing not sure), blue ⏱ (timing
        // gets fixed), blue ⓘ (just so you know), green ⏱ (timing fits); a ring while the timing
        // is checked and there is nothing else.
        // (after the file's name, see `with_icon`)
        let mark = |mut notes: Vec<(Level, String)>, checking: bool| -> Option<View> {
            notes.sort_by_key(|(level, _)| *level);
            let Some((top, _)) = notes.first() else {
                return checking.then(|| ring(tr("Kontrola časování…", "Checking the timing…")));
            };
            let (glyph, size, color): (&str, f64, Brush) = match top {
                Level::Warning => ("\u{E7BA}", 16.0, Color::rgb(0xD2, 0x92, 0x00).into()),
                Level::Retime => ("\u{E916}", 14.0, ThemeBrush::AccentText.into()),
                Level::Info => ("\u{E946}", 16.0, ThemeBrush::AccentText.into()),
                Level::Fine => ("\u{E916}", 14.0, Color::rgb(0x2E, 0x9E, 0x44).into()),
            };
            let tip = notes.iter().map(|(_, t)| wrap(t, 44)).collect::<Vec<_>>().join("\n\n");
            Some(Border::new().vertical_alignment(VerticalAlignment::Center).content(tip_icon(glyph, size, color, tip)).into())
        };
        // The timing reference's icon: a pin, where the tick would be.
        let pin = || -> View {
            let tip = wrap(tr("Zdroj časování: ostatní titulky tohoto dílu se porovnávají s nimi.", "The timing source: this episode's other subtitles are compared with these."), 44);
            Border::new().vertical_alignment(VerticalAlignment::Center).content(tip_icon("\u{E718}", 14.0, ThemeBrush::AccentText.into(), tip)).into()
        };
        // The right button's menu of subtitles next to a video: the source of its timing (one per
        // video: the others no longer), or not any more.
        let reference_menu = |sub: &Path, video: &Path, is_reference: bool, can_check: bool| -> Menu {
            let label = if is_reference {
                tr("Nepoužívat jako zdroj časování", "Do not use as the timing source")
            } else {
                tr("Použít jako zdroj časování", "Use as the timing source")
            };
            let others: Vec<(PathBuf, PathBuf)> = self
                .plans
                .iter()
                .flat_map(|p| &p.items)
                .filter(|i| i.src == video)
                .flat_map(|i| i.companions.iter().map(|c| (c.from.clone(), i.src.clone())))
                .collect();
            let one = vec![(sub.to_path_buf(), video.to_path_buf())];
            let (folder, file) = (sub.parent().map(Path::to_path_buf).unwrap_or_default(), sub.to_path_buf());
            let mut items = vec![MenuItem::item("explorer", tr("Otevřít v Průzkumníku", "Open in Explorer"))];
            // (the source itself: nothing to check)
            if can_check && !is_reference {
                items.push(MenuItem::item("check", tr("Ověřit časování", "Check the timing")));
            }
            items.push(MenuItem::item("one", label));
            Menu::new(items, context.callback(move |k: Key| {
                if k == Key::from("explorer") {
                    Msg::OpenFolder(folder.clone(), Some(file.clone()))
                } else if k == Key::from("check") {
                    Msg::CheckTiming(one.clone(), true)
                } else if is_reference {
                    Msg::TimingSource(one.clone(), Vec::new())
                } else {
                    Msg::TimingSource(others.clone(), one.clone())
                }
            }))
        };
        // A row's small parts after its current name (see `details_width`): its languages, the
        // site, its status icon, each in its place.
        let details = |r: i32, languages: &[&str], badge_tip: Option<String>, source: Option<View>, icon: Option<View>| -> View {
            let mut badges: Vec<View> = languages.iter().take(3).map(|l| language_badge(l)).collect();
            if languages.len() > 3 {
                badges.push(TextBlock::new().text(format!("+{}", languages.len() - 3)).font_size(11.0).opacity(0.6).vertical_alignment(VerticalAlignment::Center).into());
            }
            let badges = StackPanel::new().orientation(Orientation::Horizontal).spacing(4.0).children(badges);
            let badges: View = match badge_tip {
                Some(t) if !languages.is_empty() => Border::new().background(Color::transparent()).content(badges).tip(t),
                _ => badges.into(),
            };
            Grid::new()
                .grid_row(r)
                .grid_column(3)
                .columns([GridLength::Pixel(badge_width), GridLength::Pixel(source_width), GridLength::Pixel(status_width)])
                .column_spacing(6.0)
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    Border::new().vertical_alignment(VerticalAlignment::Center).content(badges),
                    Border::new().grid_column(1).vertical_alignment(VerticalAlignment::Center).content(source.unwrap_or_else(|| Border::new().into())),
                    Border::new().grid_column(2).vertical_alignment(VerticalAlignment::Center).horizontal_alignment(HorizontalAlignment::Right).content(icon.unwrap_or_else(|| Border::new().into())),
                ))
                .into()
        };
        let line = |r: i32| -> View {
            Border::new()
                .grid_row(r)
                .grid_column_span(6)
                .margin(Thickness::new(-6.0, 0.0, -6.0, 0.0))
                .border_brush(ThemeBrush::CardStroke)
                .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
                .into()
        };
        // already named right
        let tick = |r: i32| {
            FontIcon::new()
                .grid_row(r)
                .grid_column(1)
                .glyph("\u{E73E}")
                .font_size(14.0)
                .foreground(Color::rgb(0x2E, 0x9E, 0x44))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
        };
        let check = |checked: bool, r: i32, indent: f64, msg: Box<dyn Fn(bool) -> Msg>| -> View {
            CheckBox::new()
                .grid_row(r)
                .grid_column(1)
                .grid_column_span(2)
                .horizontal_alignment(HorizontalAlignment::Left)
                .is_checked(checked)
                .min_width(0.0)
                .width(20.0)
                .min_height(24.0)
                .margin(Thickness::new(indent, 1.0, 0.0, 1.0))
                .vertical_alignment(VerticalAlignment::Center)
                .on_is_checked_changed(context.callback(move |v: Option<bool>| msg(v.unwrap_or(false))))
                .into()
        };
        let header_cell = |text: &'static str, column: i32| -> View {
            TextBlock::new()
                .grid_row(0)
                .grid_column(column + 1)
                .text(text)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        };
        let mut head: Vec<View> = vec![
            CheckBox::new()
                .grid_row(0)
                .grid_column(1)
                .is_checked(self.all_checked(None))
                .width(20.0)
                .min_height(24.0)
                .margin(Thickness::new(0.0, 2.0, 0.0, 2.0))
                .is_enabled(!self.loading && self.counts().0 + self.counts().2 + self.fetch_writes().len() + self.retimes().len() > 0)
                .min_width(0.0)
                .vertical_alignment(VerticalAlignment::Center)
                .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::CheckAll(None, v != Some(false))))
                .into(),
        ];
        head.push(header_cell(tr("Současný název", "Current name"), 1));
        head.push(header_cell(tr("Nový název", "New name"), 3));
        // Set apart from the rows: the window's own (darker) colour and a firmer line under it.
        // the header: no colour, no line; the shows' lines below carry the colour
        let table_header = Border::new()
            .padding(Thickness::new(6.0, 2.0, 6.0, 2.0))
            .content(
                Grid::new()
                    .columns(columns())
                    .column_spacing(8.0)
                    // one show: the empty fold column still has its spacing, take it back
                    .margin(Thickness::new(if fold_width > 0.0 { 0.0 } else { -8.0 }, 0.0, 0.0, 0.0))
                    .children(head),
            );
        // every show has its line in the table, also when there is only one
        // the shows to be picked first (see `on_top`), then the others in their order
        let order: Vec<usize> =
            self.on_top.iter().copied().filter(|&g| g < self.plans.len()).chain((0..self.plans.len()).filter(|g| !self.on_top.contains(g))).collect();
        for g in order {
            let plan = &self.plans[g];
            // the files sit a step right of their show's line (the same under a season)
            let indent = 16.0;
            // a section whose files went to another one has no line
            if merged_away(plan) {
                continue;
            }
            // A show that could not be told apart: its line has the box to pick it (the
            // candidates, or type a name), its files under it in grey; their new names come once
            // it is picked.
            if let Some(a) = self.pending.iter().find(|a| a.group == g) {
                row += 1;
                section_rows.push(row);
                cells.push(
                    Border::new()
                        .grid_row(row)
                        .grid_column_span(6)
                        .margin(Thickness::new(-6.0, 0.0, -6.0, 0.0))
                        .background(ThemeBrush::SolidBackground)
                        .into(),
                );
                cells.push(line(row));
                cells.push(
                    Border::new()
                        .grid_row(row)
                        .grid_column(1)
                        .background(Color::transparent())
                        .vertical_alignment(VerticalAlignment::Center)
                        .content(glyph_text("\u{E946}", 16.0, ThemeBrush::AccentText.into()))
                        .tip(tr("Tomuto názvu odpovídá více seriálů. Zvolte správný.", "Several shows go by this name: pick the right one."))
                        .into(),
                );
                cells.push(
                    Grid::new()
                        .grid_row(row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .columns([GridLength::Auto, GridLength::Pixel(340.0), GridLength::STAR])
                        .column_spacing(12.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            TextBlock::new()
                                .text(a.hint.name.clone())
                                .font_weight(FontWeight::SEMI_BOLD)
                                .vertical_alignment(VerticalAlignment::Center)
                                .tip(plan.dir.display().to_string()),
                            Border::new().grid_column(1).margin(Thickness::new(0.0, 2.0, 0.0, 2.0)).content(self.show_box(g, &a.candidates, context)),
                        ))
                        .into(),
                );
                if let Some(engine) = &self.engine
                    && let Some(group) = engine.groups.get(g)
                {
                    for (path, _) in &group.files {
                        row += 1;
                        cells.push(line(row));
                        // its subtitles inside (from the header): they do not wait for the show
                        let (codes, tip) = self.badges_of(self.header_badge_languages(path));
                        let t = TextBlock::new().text(file_name(path)).opacity(0.7).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center);
                        cells.push(kind_name(None, t).grid_row(row).grid_column(2).margin(Thickness::new(indent, 0.0, 0.0, 0.0)).tip(file_name(path)));
                        cells.push(details(row, &codes, tip, None, None));
                    }
                }
                continue;
            }
            let todo = !self.found_in(g).is_empty()
                || plan.items.iter().any(|i| match &i.action {
                    Action::Rename(dst) => (*dst != i.src && !copy_done(i)) || i.companions.iter().any(|c| c.from != c.to || self.retime(c)),
                    Action::Skip(_) => true,
                    Action::Unchanged => i.companions.iter().any(|c| self.retime(c)),
                });
            // nothing to check: done (a tick) only when every episode has its subtitles too
            let statuses: Vec<Status> =
                plan.items.iter().filter(|i| matches!(i.action, Action::Rename(_) | Action::Unchanged)).map(|i| self.video_status(i)).collect();
            let section_busy = statuses.iter().any(|s| matches!(s, Status::Busy(_)));
            let section_done = statuses.iter().all(|s| matches!(s, Status::Done));
            // a section shows its files when there is something to do, or when opened by hand
            let expanded = self.is_open(g);
            {
                // A show with several seasons: one line for the show, its seasons under it.
                let key = show_key(plan);
                let seasons: Vec<usize> = per_show.get(&key).cloned().unwrap_or_default();
                let nested = seasons.len() > 1;
                if nested && shown_key.as_deref() != Some(key.as_str()) {
                    shown_key = Some(key.clone());
                    let first = seasons[0];
                    let show_open = self.is_show_open(&key);
                    let renames: usize = seasons.iter().map(|&s| self.group_counts(s).0).sum();
                    let todo_any = renames > 0;
                    row += 1;
                    section_rows.push(row);
                    cells.push(
                        Border::new()
                            .grid_row(row)
                            .grid_column_span(6)
                            .margin(Thickness::new(-6.0, 0.0, -6.0, 0.0))
                            .background(ThemeBrush::SolidBackground)
                            .into(),
                    );
                    cells.push(line(row));
                    let k = key.clone();
                    cells.push(
                        Button::new()
                            .grid_row(row)
                            .style(ButtonStyle::Subtle)
                            .padding(Thickness::uniform(0.0))
                            .width(16.0)
                            .height(24.0)
                            .horizontal_alignment(HorizontalAlignment::Left)
                            .content(FontIcon::new().glyph(if show_open { "\u{E70D}" } else { "\u{E76C}" }).font_size(10.0))
                            .on_click(context.callback(move |()| Msg::ToggleShow(k.clone())))
                            .tip(if show_open { tr("Sbalit", "Fold") } else { tr("Rozbalit", "Unfold") }),
                    );
                    if todo_any {
                        let all = seasons.clone();
                        cells.push(
                            CheckBox::new()
                                .grid_row(row)
                                .grid_column(1)
                                .is_checked(self.all_checked(Some(&seasons)))
                                .width(20.0)
                                .min_width(0.0)
                                .min_height(24.0)
                                .is_enabled(!self.loading)
                                .vertical_alignment(VerticalAlignment::Center)
                                .on_is_checked_changed(
                                    context.callback(move |v: Option<bool>| Msg::CheckAll(Some(all.clone()), v != Some(false))),
                                )
                                .into(),
                        );
                    } else if seasons.iter().all(|&s| {
                        self.plans[s]
                            .items
                            .iter()
                            .filter(|i| matches!(i.action, Action::Rename(_) | Action::Unchanged))
                            .all(|i| matches!(self.video_status(i), Status::Done))
                    }) {
                        cells.push(tick(row).into());
                    }
                    let name = plan.show.as_ref().map_or_else(|| plan.hint.name.clone(), |s| s.label());

                    if seasons.contains(&self.changing.unwrap_or(usize::MAX)) {
                        cells.push(
                            self.change_row(first, context)
                                .grid_row(row)
                                .grid_column(2)
                                .grid_column_span(3)
                                .vertical_alignment(VerticalAlignment::Center)
                                .into(),
                        );
                    } else {
                        cells.push(with_menu(
                            self.source_menu(&seasons, false, show_folder(&self.plans[first].dir), context),
                            Border::new()
                                .grid_row(row)
                                .grid_column(2)
                                .grid_column_span(3)
                                .background(Color::transparent())
                                .content(
                                    // the name shortened (…) when there is no room, ✎ and ⟳ always there
                                    Grid::new()
                                        .horizontal_alignment(HorizontalAlignment::Left)
                                        .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto, GridLength::Auto])
                                        .column_spacing(4.0)
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .children((
                                            self.find_button(&seasons, 3, context),
                                            TextBlock::new()
                                                .text(name)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .text_trimming(TextTrimming::CharacterEllipsis)
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .tip(show_tip(plan)),
                                            Button::new()
                                                .grid_column(1)
                                                .style(ButtonStyle::Subtle)
                                                .padding(Thickness::new(6.0, 4.0, 6.0, 4.0))
                                                .content(FontIcon::new().glyph("\u{E70F}").font_size(12.0))
                                                .opacity(0.6)
                                                .is_enabled(!self.loading)
                                                .on_click(context.callback(move |()| Msg::OtherOpen(first)))
                                                .tip(tr("Jiný seriál…", "Other show…")),
                                            look_again_button(first, 2, !self.loading, context),
                                        )),
                                ),
                        ));
                    }
                }
                if nested && !self.is_show_open(&key) {
                    continue;
                }
                row += 1;
                section_rows.push(row);
                // the show's line, set apart a little from its files (a season's line: not)
                if !nested {
                    cells.push(
                        Border::new()
                            .grid_row(row)
                            .grid_column_span(6)
                            .margin(Thickness::new(-6.0, 0.0, -6.0, 0.0))
                            .background(ThemeBrush::SolidBackground)
                            .into(),
                    );
                }
                cells.push(line(row));
                // ▾ / ▸ opens or closes the section, e.g. once looked through
                cells.push(
                    Button::new()
                        .grid_row(row)
                        .style(ButtonStyle::Subtle)
                        .padding(Thickness::uniform(0.0))
                        .width(16.0)
                        .height(24.0)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .margin(Thickness::new(if nested && fold_width > 16.0 { 16.0 } else { 0.0 }, 0.0, 0.0, 0.0))
                        .content(FontIcon::new().glyph(if expanded { "\u{E70D}" } else { "\u{E76C}" }).font_size(10.0))
                        .on_click(context.callback(move |()| Msg::Toggle(g)))
                        .tip(if expanded { tr("Sbalit", "Fold") } else { tr("Rozbalit", "Unfold") }),
                );
                if todo {
                    cells.push(
                        CheckBox::new()
                            .grid_row(row)
                            .grid_column(1)
                            .is_checked(self.all_checked(Some(&[g])))
                            .width(20.0)
                            .min_width(0.0)
                            .min_height(24.0)
                            .is_enabled(!self.loading)
                            .vertical_alignment(VerticalAlignment::Center)
                            .on_is_checked_changed(
                                context.callback(move |v: Option<bool>| Msg::CheckAll(Some(vec![g]), v != Some(false))),
                            )
                            .into(),
                    );
                } else if plan.error.is_none() && section_busy {
                    cells.push(
                        ProgressRing::new()
                            .is_active(true)
                            .width(14.0)
                            .height(14.0)
                            .grid_row(row)
                            .grid_column(1)
                            .horizontal_alignment(HorizontalAlignment::Center)
                            .vertical_alignment(VerticalAlignment::Center)
                            .into(),
                    );
                } else if plan.error.is_none() && section_done {
                    cells.push(tick(row).into());
                }
                // "Nocturne (2026, Apple TV)", the whole folder in the tooltip
                let folder = file_name(&target_dir(plan));
                let name = plan.show.as_ref().map_or_else(|| plan.hint.name.clone(), |s| s.label());

                cells.push(with_menu(
                    self.source_menu(&[g], false, plan.dir.clone(), context),
                    Border::new()
                        .grid_row(row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .background(Color::transparent())
                        .content(Grid::new()
                        // name, ✎ and ⟳ right after; as wide as that, at most all there is (then
                        // the name is shortened with …, ✎ and ⟳ stay)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto, GridLength::Auto, GridLength::Auto, GridLength::Auto])
                        .column_spacing(4.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            // ⤓ the missing episodes' release (one season shown)
                            {
                                let mut seasons: Vec<u32> = self.plan_seasons(plan);
                                seasons.sort_unstable();
                                seasons.dedup();
                                let chooser = match (seasons.as_slice(), plan.show.as_ref()) {
                                    ([s], Some(show)) => self.season_release(show.id, *s, context),
                                    _ => None,
                                };
                                match chooser { Some(v) => Border::new().grid_column(5).content(v), None => Border::new().grid_column(5) }
                            },
                            self.find_button(&[g], 4, context),
                            TextBlock::new()
                                .text(name)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .text_trimming(TextTrimming::CharacterEllipsis)
                                .vertical_alignment(VerticalAlignment::Center)
                                .tip(show_tip(plan)),
                            // its season, when all its episodes are of one (the folder only in the
                            // tooltip: where files go shows in their new names)
                            {
                                let mut seasons: Vec<u32> = self.plan_seasons(plan);
                                seasons.sort_unstable();
                                seasons.dedup();
                                let text = match seasons.as_slice() {
                                    [s] => seasons_label(&[*s], true, self.season_folders()),
                                    _ => String::new(),
                                };
                                TextBlock::new()
                                    .grid_column(1)
                                    .text(text)
                                    .opacity(0.6)
                                    .margin(Thickness::new(4.0, 0.0, 0.0, 0.0))
                                    .vertical_alignment(VerticalAlignment::Center)
                            },
                            Button::new()
                                .grid_column(2)
                                .style(ButtonStyle::Subtle)
                                .padding(Thickness::new(6.0, 4.0, 6.0, 4.0))
                                .content(FontIcon::new().glyph("\u{E70F}").font_size(12.0))
                                .opacity(0.6)
                                .is_enabled(!self.loading)
                                .on_click(context.callback(move |()| Msg::OtherOpen(g)))
                                .tip(tr("Jiný seriál…", "Other show…")),
                            look_again_button(g, 3, !self.loading, context),
                        ))),
                ));
                if nested {
                    // a season under its show: just the folder ("Season 2")
                    cells.pop();
                    cells.push(with_menu(
                        self.source_menu(&[g], true, plan.dir.clone(), context),
                        Border::new()
                            .grid_row(row)
                            .grid_column(2)
                            .grid_column_span(3)
                            .background(Color::transparent())
                            .content({
                                let season = plan.items.iter().find_map(|i| i.episode.as_ref().map(|e| e.season));
                                let chooser = match (season, plan.show.as_ref()) {
                                    (Some(s), Some(show)) => self.season_release(show.id, s, context),
                                    _ => None,
                                };
                                Grid::new()
                                    .horizontal_alignment(HorizontalAlignment::Left)
                                    .columns([GridLength::Auto, GridLength::Auto])
                                    .children((
                                        TextBlock::new().text(folder).vertical_alignment(VerticalAlignment::Center).tip(plan.dir.display().to_string()),
                                        match chooser { Some(v) => Border::new().grid_column(1).content(v), None => Border::new().grid_column(1) },
                                    ))
                            }),
                    ));
                } else if self.changing == Some(g) {
                    // "Change…": the box to pick another show in place of the title (and its counts)
                    cells.pop();
                    cells.push(
                        self.change_row(g, context)
                            .grid_row(row)
                            .grid_column(2)
                            .grid_column_span(3)
                            .vertical_alignment(VerticalAlignment::Center)
                            .into(),
                    );
                }
            }
            if !expanded {
                continue;
            }
            if let Some(err) = &plan.error {
                row += 1;
                cells.push(
                    TextBlock::new()
                        .grid_row(row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .text(format!("⚠ {}", note_text(err)))
                        .foreground(ThemeBrush::SystemCritical)
                        .text_wrapping(TextWrapping::Wrap)
                        .margin(Thickness::new(0.0, 6.0, 0.0, 6.0))
                        .into(),
                );
            }
            // In episode order, not in the order of the (differently named) files; a video first,
            // its subtitles right under it.
            let mut order: Vec<(usize, &episodist::plan::Item)> = plan.items.iter().enumerate().collect();
            order.sort_by_key(|(_, it)| {
                let ep = it.episode.as_ref().map(|e| (e.season, e.episodes.first().copied().unwrap_or(0)));
                (ep.is_none(), ep, !is_video(&it.src), file_name(&it.src))
            });
            // the files already named right: in their place among the others, with a tick
            // the files already named right: a tick in front
            let fine_row = |cells: &mut Vec<View>, row: &mut i32, name: String, languages: Vec<&str>, tip: Option<String>, icon: Option<View>, menu: Option<Menu>| {
                *row += 1;
                cells.push(line(*row));
                cells.push(
                    tick(*row)
                        .grid_column_span(2)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .margin(Thickness::new(indent + 4.0, 0.0, 0.0, 0.0))
                        .into(),
                );
                let t = TextBlock::new()
                    .text(name.clone())
                    .opacity(0.7)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .vertical_alignment(VerticalAlignment::Center);
                let cell = kind_name(None, t).grid_row(*row).grid_column(2).margin(Thickness::new(indent, 0.0, 0.0, 0.0)).tip(name.clone());
                cells.push(match menu {
                    Some(m) => cell.menu(m),
                    None => cell,
                });
                cells.push(details(*row, &languages, tip, None, icon));
                // the new name: the same, light grey
                cells.push(same(name, *row));
            };
            for (i, item) in order {
                let old = file_name(&item.src);
                let (new, note, checkable) = match &item.action {
                    // the video already has its name; only its subtitles may change
                    Action::Rename(dst) if *dst == item.src => (None, None, false),
                    Action::Rename(dst) => (Some(dst.clone()), item.note.clone(), true),
                    Action::Unchanged => (None, None, false),
                    Action::Skip(why) => (Some(PathBuf::new()), Some(why.clone()), false),
                };
                // the very same file is in its place already (a copy of one moved there before):
                // done, a tick; on the right where it is, grey
                if let (Some(dst), Clash::Same(there)) = (&new, &item.clash)
                    && copy_done(item)
                {
                    let (codes, tip) = self.inside_badges(item);
                    fine_row(&mut cells, &mut row, old.clone(), codes, tip, None, None);
                    cells.pop();
                    let (folder, name) = self.new_label(&item.src, dst);
                    let at = format!("{folder}{name}");
                    cells.push(
                        TextBlock::new()
                            .text(at)
                            .opacity(0.45)
                            .text_trimming(TextTrimming::CharacterEllipsis)
                            .vertical_alignment(VerticalAlignment::Center)
                            .grid_row(row)
                            .grid_column(4)
                            .tip(format!("{}\n{}", tr("Tento díl už v cíli je (stejný soubor):", "This episode is there already (the same file):"), there.display()))
                            .into(),
                    );
                    continue;
                }
                match new {
                    Some(new) => {
                        row += 1;
                        cells.push(line(row));
                        let mut icon: Option<View> = None;
                        if checkable {
                            cells.push(check(item.checked, row, indent, Box::new(move |on| Msg::Check(g, i, on))));
                            // ran into another file: amber; just so you know: blue
                            let mut notes: Vec<(Level, String)> = note.iter().map(|n| (Level::Info, note_text(n))).collect();
                            notes.extend(clash_note(&item.clash));
                            // its subtitles: still being found out (a ring), none to be had (⚠)
                            let status = self.video_status(item);
                            if let Status::Missing(why) = &status {
                                notes.push((Level::Warning, note_text(why)));
                            }
                            // subtitles of their own (from a subfolder) that are their video's
                            // timing source: the pin
                            icon = match status {
                                _ if notes.is_empty() && self.is_own_source(plan, item) => Some(pin()),
                                Status::Busy(why) if notes.is_empty() => Some(ring(why)),
                                _ if notes.is_empty() => None,
                                _ => mark(notes, false),
                            };
                        } else {
                            let why = note.as_deref().map(note_text).unwrap_or_default();
                            // (still downloading: the green arrow of downloads, not a warning)
                            if is_video(&item.src) && episodist::download::playable_kept(&item.src) {
                                cells.push(
                                    Border::new()
                                        .grid_row(row)
                                        .grid_column(1)
                                        .grid_column_span(2)
                                        .horizontal_alignment(HorizontalAlignment::Left)
                                        .margin(Thickness::new(indent + 4.0, 0.0, 0.0, 0.0))
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .content(tip_icon("\u{E896}", 14.0, Color::rgb(0x2E, 0x9E, 0x44).into(), why))
                                        .into(),
                                );
                            } else {
                                cells.push(warn(row, indent, why));
                            }
                        }
                        // what cannot be renamed is grey, like what needs no renaming
                        let why = note.as_deref().map(note_text);
                        let in_explorer = {
                            // (a torrent's file: where it goes, as far as it is there (downloaded, or
                            // still coming as ".part"); its folder, else the nearest one there)
                            let (folder, file) = if episodist::plan::is_virtual(&item.src) {
                                let part = PathBuf::from(format!("{}.part", new.display()));
                                let file = if new.exists() { new.clone() } else { part };
                                let folder = new.ancestors().skip(1).find(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_default();
                                (folder, file)
                            } else {
                                (item.src.parent().map(Path::to_path_buf).unwrap_or_default(), item.src.clone())
                            };
                            Menu::new(vec![MenuItem::item("explorer", tr("Otevřít v Průzkumníku", "Open in Explorer"))], context.callback(move |_: Key| Msg::OpenFolder(folder.clone(), Some(file.clone()))))
                        };
                        cells.push(match (&why, checkable) {
                            (Some(w), _) => noted(old, row, indent, !checkable, w),
                            // its subtitles inside: badges after the name
                            (None, true) => cell(old.clone(), row, 1, false, indent),
                            (None, false) => dim(old, row, indent),
                        }.menu(in_explorer));
                        // its languages (subtitles inside) and its status after it
                        let (codes, tip) = self.inside_badges(item);
                        cells.push(details(row, &codes, tip, None, icon.take()));
                        // nothing to put in place of a name that cannot be made
                        if checkable {
                            cells.push(target(&item.src, &new, row));
                        }
                    }
                    None => {
                        // the name is right: a tick; its subtitles in the icons' column (still
                        // being found out: a ring; none to be had: ⚠; found: their own row)
                        let (codes, tip) = self.inside_badges(item);
                        // (subtitles inside the video: badges after its name)
                        let icon = match self.video_status(item) {
                            _ if self.is_own_source(plan, item) => Some(pin()),
                            Status::Busy(why) => Some(ring(why)),
                            Status::Missing(why) => mark(vec![(Level::Warning, note_text(&why))], false),
                            Status::Done | Status::Open => None,
                        };
                        fine_row(&mut cells, &mut row, old, codes, tip, icon, None);
                    }
                }
                for (c, sub) in item.companions.iter().enumerate() {
                    let timing = if self.timing_on(&sub.from) { self.timing.get(&sub.from) } else { None };
                    let retime = matches!(timing, Some(Timing::Off { .. } | Timing::Unsure { .. }));
                    // the timing reference: a pin instead of the tick; the right button marks it
                    // (marked one by one, or ending as chosen for the show or season)
                    let is_reference = self.is_source(plan, item, &sub.from);
                    let can_check = !is_reference && self.has_source(plan, item);
                    let menu = reference_menu(&sub.from, &item.src, episodist::sync::is_reference(&sub.from, &item.src), can_check);
                    if sub.from == sub.to && !retime {
                        let language = episodist::subtitles::subtitle_language(&sub.from);
                        let icon = if is_reference { Some(pin()) } else { mark(timing_note(timing).into_iter().collect(), matches!(timing, Some(Timing::Checking))) };
                        fine_row(&mut cells, &mut row, file_name(&sub.from), language.as_deref().into_iter().collect(), None, icon, Some(menu));
                        continue;
                    }
                    row += 1;
                    cells.push(line(row));
                    cells.push(check(sub.checked, row, indent, Box::new(move |on| Msg::CheckSubtitle(g, i, c, on))));
                    let notes: Vec<(Level, String)> = clash_note(&sub.clash).into_iter().chain(timing_note(timing)).collect();
                    let icon = if is_reference && notes.iter().all(|(l, _)| *l == Level::Fine) {
                        Some(pin())
                    } else {
                        mark(notes, matches!(timing, Some(Timing::Checking)))
                    };
                    let name = file_name(&sub.from);
                    let t = TextBlock::new().text(name.clone()).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center);
                    cells.push(kind_name(None, t).grid_row(row).grid_column(2).margin(Thickness::new(indent, 0.0, 0.0, 0.0)).tip(name).menu(menu));
                    let language = episodist::subtitles::subtitle_language(&sub.from);
                    cells.push(details(row, &language.as_deref().into_iter().collect::<Vec<_>>(), None, None, icon));
                    cells.push(target(&sub.from, &sub.to, row));
                }
                // subtitles looked for on titulky.com: their own rows under the video
                if self.config.subtitles.download {
                    for (code, _, _) in SUBTITLE_LANGUAGES {
                        let key = (item.src.clone(), *code);
                        // inside the video already: no row
                        let Some(f) = self.fetched.get(&key).filter(|f| matches!(f, Fetch::Found { .. })) else { continue };
                        row += 1;
                        cells.push(line(row));
                        match f {
                            Fetch::Found { site, release, level, note, ext, .. } => {
                                let (video, language) = (item.src.clone(), *code);
                                let on = !self.fetch_unchecked.contains(&key);
                                cells.push(check(on, row, indent, Box::new(move |v| Msg::CheckFetch(video.clone(), language, v))));
                                let icon = mark(vec![(*level, note.clone())], false);
                                // not a file yet: ⤓ the name they get next to the video as it is now (the
                                // site and release in the tooltip), the icon right after the checkbox;
                                // on the right the name after renaming, when that differs
                                let now = self.fetch_target(item, code, ext);
                                let text = now.as_deref().map(file_name).unwrap_or_default();
                                // the site, and on its own line the release's technical part (as {release} gives it)
                                let made_for = short_release(release);
                                let tip = match made_for.as_str() {
                                    "" => site.to_string(),
                                    r => format!("{site}\n{r}"),
                                };
                                // after the name: the site's icon, grey
                                let source = Image::new()
                                    .source_svg(EncodedImage::from_static(site_icon(site)))
                                    // drawn on a 16 px grid: one to one, so it stays sharp
                                    .width(16.0)
                                    .height(16.0)
                                    .vertical_alignment(VerticalAlignment::Center);
                                // the name (shortened … when the column is narrow); its language, the
                                // site and its status in the parts' column
                                let name = TextBlock::new().text(text.clone()).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center);
                                let source: View = Border::new().background(Color::transparent()).content(source).tip(tip.clone());
                                cells.push(details(row, &[code], None, Some(source), icon));
                                cells.push(
                                    Grid::new()
                                        .columns([GridLength::Pixel(20.0), GridLength::STAR])
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .children((
                                            glyph_text("\u{E896}", 13.0, Color::rgb(0x2E, 0x9E, 0x44).into()).vertical_alignment(VerticalAlignment::Center),
                                            name.grid_column(1),
                                        ))
                                    .grid_row(row)
                                    .grid_column(2)
                                    .margin(Thickness::new(indent, 0.0, 0.0, 0.0))
                                    .tip(tip)
                                    .into(),
                                );
                                match self.fetch_shown(item, code, ext).filter(|to| Some(to) != now.as_ref()) {
                                    Some(to) => cells.push(target(&item.src, &to, row)),
                                    // kept as it is: the same name, light grey
                                    None => cells.push(same(text.clone(), row)),
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            // the season's missing episodes (looked for by hand): grey rows, with what is taken
            if let Some(show) = plan.show.as_ref().map(|s| s.id) {
                let mut seasons: Vec<u32> = self.plan_seasons(plan);
                seasons.sort_unstable();
                seasons.dedup();
                for season in seasons {
                    // episodes being downloaded without a search here (sent from another window,
                    // or before this one opened): rows of how they go
                    let listed: Vec<u32> = match self.hunts.get(&(show, season)) {
                        Some(SeasonSearch::Done { missing, .. }) => missing.iter().map(|m| m.episode).collect(),
                        _ => Vec::new(),
                    };
                    let mut others: Vec<((u64, u32, u32), &Downloading)> =
                        self.downloads.iter().filter(|(k, d)| k.0 == show && k.1 == season && d.is_running() && !listed.contains(&k.2)).map(|(k, d)| (*k, d)).collect();
                    others.sort_by_key(|(k, _)| *k);
                    for (k, state) in others {
                        let Some((release, goes)) = self.download_info.get(&k).cloned() else { continue };
                        // (its file in the torrent, when known: the release's name may be its hash)
                        let release = self.download_names.get(&k).cloned().unwrap_or(release);
                        row += 1;
                        cells.push(line(row));
                        let left = TextBlock::new().text(release).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center);
                        // where it goes: its file there (named already to be played, or still its .part)
                        let (folder, file) = {
                            let dir = goes.parent().map(Path::to_path_buf).unwrap_or_default();
                            let stem = goes.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let file = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{stem}."))));
                            let folder = dir.ancestors().find(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_default();
                            (folder, file)
                        };
                        let menu = Menu::new(
                            vec![
                                MenuItem::item("explorer", tr("Otevřít v Průzkumníku", "Open in Explorer")),
                                if self.download_paused(k) { MenuItem::item("resume", tr("Pokračovat", "Go on")) } else { MenuItem::item("pause", tr("Pozastavit", "Pause")) },
                                MenuItem::item("cancel", tr("Zrušit stahování", "Cancel the download")),
                            ],
                            context.callback(move |key: Key| {
                                if key == Key::from("explorer") {
                                    Msg::OpenFolder(folder.clone(), file.clone())
                                } else if key == Key::from("cancel") {
                                    Msg::DownloadCancel(vec![k])
                                } else {
                                    Msg::DownloadPause(vec![k], key == Key::from("pause"))
                                }
                            }),
                        );
                        cells.push(with_menu(
                            Some(menu),
                            Grid::new()
                                .background(Color::transparent())
                                .columns([GridLength::Pixel(20.0), GridLength::STAR])
                                .vertical_alignment(VerticalAlignment::Center)
                                .children((glyph_text("\u{E896}", 13.0, Color::rgb(0x2E, 0x9E, 0x44).into()).vertical_alignment(VerticalAlignment::Center), Border::new().grid_column(1).content(left)))
                                .grid_row(row)
                                .grid_column(2)
                                .margin(Thickness::new(indent, 0.0, 0.0, 0.0)),
                        ));
                        let icon = match state {
                            Downloading::Going(g) if !g.metadata => Some(progress_text(&episode_progress(g, self.download_info.get(&k).map(|(_, t)| t.as_path())))),
                            Downloading::Going(_) => Some(ring(tr("Načítání obsahu torrentu…", "Getting the torrent's description…"))),
                            Downloading::Retrying { why, in_secs } => Some(retry_icon(why, *in_secs)),
                            _ if self.download_paused(k) => Some(glyph_text("\u{E769}", 12.0, ThemeBrush::PrimaryText.into()).opacity(0.6).tip(tr("Pozastaveno (čeká na řadu)", "Paused (waiting for its turn)"))),
                            _ => Some(ring(tr("Čeká na řadu", "Waiting for its turn"))),
                        };
                        cells.push(details(row, &[], None, None, icon));
                        // (a stem may have dots: ".mkv" put after it, not instead of a part)
                        cells.push(target(&plan.dir.join("x"), &PathBuf::from(format!("{}.mkv", goes.display())), row));
                    }
                    let Some(hunt) = self.hunts.get(&(show, season)) else { continue };
                    let note_row = |text: String, busy: bool, warning: bool, cells: &mut Vec<View>, row: &mut i32| {
                        *row += 1;
                        cells.push(line(*row));
                        let icon = if busy { Some(ring(&text)) } else { mark(vec![(if warning { Level::Warning } else { Level::Info }, text.clone())], false) };
                        let t = TextBlock::new().text(text).opacity(0.7).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center);
                        cells.push(t.grid_row(*row).grid_column(2).margin(Thickness::new(indent + 24.0, 0.0, 0.0, 0.0)).into());
                        cells.push(details(*row, &[], None, None, icon));
                    };
                    match hunt {
                        SeasonSearch::Searching => note_row(phase_text(episodist::missing::phase(show, season), tr("Hledání chybějících dílů…", "Looking for missing episodes…")).into(), true, false, &mut cells, &mut row),
                        SeasonSearch::Complete => note_row(tr("Žádný odvysílaný díl nechybí.", "No aired episode is missing.").into(), false, false, &mut cells, &mut row),
                        SeasonSearch::Failed(why) => note_row(note_text(why), false, true, &mut cells, &mut row),
                        SeasonSearch::Done { missing, found, show: show_name, language, .. } => {
                            let numbers: Vec<u32> = missing.iter().map(|m| m.episode).collect();
                            // the releases to choose from, best first (with what speaks against each)
                            let hunt_prefs = search_prefs(&self.config.torrents.prefs, hunt);
                            let runtime = hunt_prefs.runtime;
                            let ranked = episodist::release::ranked(&episodist::swarm::apply(found), show_name, language.as_deref(), season, &numbers, &hunt_prefs);
                            for m in missing {
                                let k = (show, season, m.episode);
                                row += 1;
                                cells.push(line(row));
                                let taken = self.hunt_taken(hunt, k);
                                let state = self.downloads.get(&k);
                                // ☐ to be downloaded (not while it is)
                                if taken.is_some() && state.is_none() {
                                    cells.push(check(self.hunt_on.contains(&k), row, indent, Box::new(move |v| Msg::HuntCheck(k, v))));
                                }
                                // on the left ⤓ the release (a list to choose another of the season's)
                                let of_episode: Vec<&episodist::release::Candidate> = ranked.iter().filter(|c| c.info.is_season_pack() || c.info.episodes.contains(&m.episode)).collect();
                                let left: View = match &taken {
                                    // (also with one release: the same on every row to be downloaded)
                                    Some((r, _)) if state.is_none() && !of_episode.is_empty() => {
                                        let labels: Vec<String> = of_episode
                                            .iter()
                                            .map(|c| {
                                                let notes: Vec<String> = episodist::release::doubts_of(c, &self.config.torrents.prefs, language.as_deref()).iter().map(doubt_text).collect();
                                                // its seeders, size and picture (as the release choices elsewhere)
                                                let facts = release_facts(c, runtime);
                                                let mut l = c.release.title.clone();
                                                if !notes.is_empty() {
                                                    l = format!("{l}  ({})", notes.join(", "));
                                                }
                                                if facts.is_empty() { l } else { format!("{l}  –  {facts}") }
                                            })
                                            .collect();
                                        let titles: Vec<String> = of_episode.iter().map(|c| c.release.title.clone()).collect();
                                        let current = r.title.clone();
                                        // the release as text with ▾ (as high as the rows): a click lists the others
                                        let items: Vec<MenuItem> = labels
                                            .iter()
                                            .enumerate()
                                            .map(|(i, l)| MenuItem::item(i, if titles[i] == current { format!("✓  {l}") } else { l.clone() }))
                                            .collect();
                                        chooser(&r.title, Menu::new(items, context.callback(move |key: Key| match (0..titles.len()).find(|i| key == Key::from(*i)) {
                                            Some(i) => Msg::HuntPick(k, titles[i].clone()),
                                            None => Msg::Nothing,
                                        })))
                                    }
                                    Some((r, _)) => TextBlock::new().text(r.title.clone()).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center).into(),
                                    None => TextBlock::new().text(format!("{:02} - {}", m.episode, m.title)).opacity(0.6).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center).into(),
                                };
                                let colour: Brush = if taken.is_some() { Color::rgb(0x2E, 0x9E, 0x44).into() } else { ThemeBrush::AccentText.into() };
                                // running: paused, gone on with or cancelled by the right button
                                let row_menu = state.filter(|d| d.is_running()).map(|_| {
                                    let paused = self.download_paused(k);
                                    Menu::new(
                                        vec![
                                            if paused { MenuItem::item("resume", tr("Pokračovat", "Go on")) } else { MenuItem::item("pause", tr("Pozastavit", "Pause")) },
                                            MenuItem::item("cancel", tr("Zrušit stahování", "Cancel the download")),
                                        ],
                                        context.callback(move |key: Key| {
                                            if key == Key::from("cancel") {
                                                Msg::DownloadCancel(vec![k])
                                            } else {
                                                Msg::DownloadPause(vec![k], key == Key::from("pause"))
                                            }
                                        }),
                                    )
                                });
                                cells.push(with_menu(
                                    row_menu,
                                    Grid::new()
                                        .background(Color::transparent())
                                        .columns([GridLength::Pixel(20.0), GridLength::STAR])
                                        .vertical_alignment(VerticalAlignment::Center)
                                        .children((glyph_text("\u{E896}", 13.0, colour).vertical_alignment(VerticalAlignment::Center), Border::new().grid_column(1).content(left)))
                                        .grid_row(row)
                                        .grid_column(2)
                                        .margin(Thickness::new(indent, 0.0, 0.0, 0.0))
                                        .tip(format!("{} {:02} – {}", tr("Chybí díl", "Missing episode"), m.episode, m.title)),
                                ));
                                // the icon: how sure, or how the download goes
                                let icon = match (state, &taken) {
                                    (Some(Downloading::Retrying { why, in_secs }), _) => Some(retry_icon(why, *in_secs)),
                                    (Some(Downloading::Waiting), _) if self.download_paused(k) => Some(glyph_text("\u{E769}", 12.0, ThemeBrush::PrimaryText.into()).opacity(0.6).tip(tr("Pozastaveno (čeká na řadu)", "Paused (waiting for its turn)"))),
                                    (Some(Downloading::Waiting), _) => Some(ring(tr("Čeká na řadu", "Waiting for its turn"))),
                                    (Some(Downloading::Going(g)), _) if g.metadata => Some(ring(tr("Načítání obsahu torrentu…", "Getting the torrent's description…"))),
                                    (Some(Downloading::Going(g)), _) => Some(progress_text(&episode_progress(g, self.download_info.get(&k).map(|(_, t)| t.as_path())))),
                                    (Some(Downloading::Cancelled), _) => Some(ring(tr("Rušení…", "Cancelling…"))),
                                    (Some(Downloading::Done), _) => mark(vec![(Level::Fine, tr("Staženo", "Downloaded").into())], false),
                                    (Some(Downloading::Failed(why)), _) => mark(vec![(Level::Warning, note_text(why))], false),
                                    (None, Some((_, d))) if d.is_empty() => None,
                                    (None, Some((_, d))) => mark(vec![(Level::Warning, format!("{}\n{}", tr("Vydání neodpovídá nastavení:", "The release does not match the settings:"), d.iter().map(doubt_text).collect::<Vec<_>>().join("\n")))], false),
                                    (None, None) => mark(vec![(Level::Warning, tr("Nenalezeno", "Not found").into())], false),
                                };
                                cells.push(details(row, &[], None, None, icon));
                                // on the right: its name and place by the format (with how far it is)
                                let stem = plan.show.as_ref().and_then(|s| {
                                    let part = episodist::naming::release_part(taken.as_ref().map_or("", |(r, _)| r.title.as_str()), "").to_string();
                                    let title = if episodist::naming::is_placeholder(&m.title) { "" } else { m.title.as_str() };
                                    let vars = episodist::naming::Vars { show: &s.name, year: s.year(), season, episodes: &[m.episode], title, airdate: None, release: &part };
                                    episodist::naming::render(&self.template, &vars, self.config.naming.windows_compatible).ok()
                                });
                                match (&stem, state) {
                                    (Some(stem), _) => cells.push(target(&plan.dir.join("x"), &target_dir(plan).join(format!("{stem}.mkv")), row)),
                                    (None, _) => cells.push(same(String::new(), row)),
                                }
                                // its subtitles, fetched as soon as it plays: a row per language, as
                                // under a video (⤓ the release's name; on the right their name)
                                let imdb = plan.show.as_ref().and_then(|s| s.externals.imdb.clone());
                                if let (Some(stem), Some((r, _)), None, Some(_)) = (&stem, &taken, state, imdb)
                                    && self.config.subtitles.download
                                {
                                    for (i, l) in self.subtitle_languages().into_iter().enumerate() {
                                        row += 1;
                                        cells.push(line(row));
                                        let on = !self.hunt_subs_off.contains(&(k, l.clone()));
                                        let lang = l.clone();
                                        cells.push(check(on, row, indent, Box::new(move |v| Msg::HuntSubtitles(k, lang.clone(), v))));
                                        let code = if i == 0 && self.remove_language { String::new() } else { format!(".{l}") };
                                        let text = format!("{}{code}.srt", r.title);
                                        let name = TextBlock::new().text(text.clone()).text_trimming(TextTrimming::CharacterEllipsis).vertical_alignment(VerticalAlignment::Center);
                                        let tip = tr(
                                            "Stáhnou se, až půjde díl přehrát (verze k tomuto vydání, jinak nejbližší). Po dostažení se ověří časování.",
                                            "Downloaded as soon as the episode plays (the version for this release, else the nearest). Their timing is checked once it is whole.",
                                        );
                                        let icon = glyph_text("\u{E823}", 12.0, ThemeBrush::PrimaryText.into()).opacity(0.6).tip(tip);
                                        cells.push(details(row, &[l.as_str()], None, None, Some(icon)));
                                        cells.push(
                                            Grid::new()
                                                .columns([GridLength::Pixel(20.0), GridLength::STAR])
                                                .vertical_alignment(VerticalAlignment::Center)
                                                .children((
                                                    glyph_text("\u{E896}", 13.0, Color::rgb(0x2E, 0x9E, 0x44).into()).vertical_alignment(VerticalAlignment::Center),
                                                    name.grid_column(1),
                                                ))
                                                .grid_row(row)
                                                .grid_column(2)
                                                .margin(Thickness::new(indent, 0.0, 0.0, 0.0))
                                                .tip(text)
                                                .into(),
                                        );
                                        cells.push(target(&plan.dir.join("x"), &target_dir(plan).join(format!("{stem}{code}.srt")), row));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Files given by name that are no videos or subtitles: shown, so they are not silently gone.
        if !self.ignored.is_empty() {
            if !self.plans.is_empty() {
                row += 1;
                cells.push(line(row));
                cells.push(
                    TextBlock::new()
                        .grid_row(row)
                        .grid_column(2)
                        .grid_column_span(3)
                        .text(tr("Ostatní soubory", "Other files"))
                        .font_weight(FontWeight::SEMI_BOLD)
                        .margin(Thickness::new(0.0, 10.0, 0.0, 4.0))
                        .into(),
                );
            }
            for f in &self.ignored {
                row += 1;
                cells.push(line(row));
                let why = if f.missing {
                    tr("soubor neexistuje", "the file does not exist")
                } else {
                    tr("není to video ani titulky", "not a video or subtitle file")
                };
                cells.push(noted(file_name(&f.path), row, 0.0, true, why));
                cells.push(warn(row, 0.0, why.to_string()));

            }
        }
        let table = Grid::new()
            .columns(columns())
            .rows((0..=row).map(|r| GridLength::Auto.min(if section_rows.contains(&r) { 36.0 } else { 26.0 })).collect::<Vec<_>>())
            .column_spacing(8.0)
            // one show: the empty fold column still has its spacing, take it back
            .margin(Thickness::new(if fold_width > 0.0 { 6.0 } else { -2.0 }, 0.0, 6.0, 0.0))
            .children(cells);
        // (nothing open, yet downloads going or failed: their bars, over an empty table)
        let downloading = self.downloads.values().any(|d| d.is_running() || matches!(d, Downloading::Failed(_)));
        let body: View = if self.paths.is_empty() && !downloading && self.torrents.is_empty() {
            StackPanel::new()
                .grid_row(2)
                .spacing(8.0)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    FontIcon::new().glyph("\u{E8B7}").font_size(32.0).opacity(0.5),
                    TextBlock::new()
                        .text(tr(
                            "Přetáhněte sem složky a soubory se seriály, nebo torrenty,\nnebo je vložte Ctrl+V (i magnet odkaz).",
                            "Drop folders and files with shows here, or torrents,\nor paste them with Ctrl+V (a magnet link too).",
                        ))
                        .text_alignment(TextAlignment::Center)
                        .opacity(0.7),
                ))
                .into()
        } else if self.loading && self.plans.is_empty() {
            StackPanel::new()
                .grid_row(2)
                .spacing(12.0)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .width(360.0)
                .children(self.progress_view())
                .into()
        } else {
            let card = || {
                Border::new()
                    .background(ThemeBrush::CardBackground)
                    .border_brush(ThemeBrush::CardStroke)
                    .border_thickness(Thickness::uniform(1.0))
                    .corner_radius(CornerRadius::uniform(6.0))
            };
            // the column titles stand on the window itself, above the card with the rows
            let table_card = card().grid_row(2).content(
                ScrollViewer::new().horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled).content(table),
            );
            let mut parts: Vec<View> = Vec::new();
            // above the table: what to do with files already there
            let mut bars: Vec<View> = Vec::new();
            let conflicts = self
                .plans
                .iter()
                .flat_map(|p| &p.items)
                .map(|i| usize::from(i.clash.is_conflict()) + i.companions.iter().filter(|c| c.clash.is_conflict()).count())
                .sum::<usize>();
            if conflicts > 0 {
                // 1 soubor už v cíli existuje, 2 soubory … existují, 5 souborů … existuje
                let text = match conflicts {
                    1 => tr("1 soubor už v cíli existuje", "1 file is there already").to_string(),
                    2..=4 => format!("{conflicts} {}", tr("soubory už v cíli existují", "files are there already")),
                    _ => format!("{conflicts} {}", tr("souborů už v cíli existuje", "files are there already")),
                };
                // (its own box: a second background on the card's box breaks the checkboxes' drawing)
                bars.push(
                    Border::new()
                        .background(Color::argb(0x26, 0xD2, 0x92, 0x00))
                        .border_brush(ThemeBrush::CardStroke)
                        .border_thickness(Thickness::uniform(1.0))
                        .corner_radius(CornerRadius::uniform(6.0))
                        .padding(Thickness::new(10.0, 6.0, 8.0, 6.0))
                        .content(
                            Grid::new()
                                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                                .column_spacing(10.0)
                                .children((
                                    glyph_text("\u{E7BA}", 16.0, Color::rgb(0xD2, 0x92, 0x00).into())
                                        .vertical_alignment(VerticalAlignment::Center),
                                    TextBlock::new().grid_column(1).text(text).vertical_alignment(VerticalAlignment::Center),
                                    ComboBox::new()
                                        .grid_column(2)
                                        .min_width(220.0)
                                        .items_source(vec![
                                            tr("Ponechat oba", "Keep both").to_string(),
                                            tr("Nahradit (staré do Koše)", "Replace (old to the Recycle Bin)").to_string(),
                                        ])
                                        .selected_index(Some(match self.config.naming.on_conflict {
                                            OnConflict::KeepBoth => 0,
                                            OnConflict::Replace => 1,
                                        }))
                                        .is_enabled(!self.loading && !self.moving)
                                        .on_selection_changed(context.callback(Msg::OnConflict)),
                                )),
                        )
                        .into(),
                );
            }
            // the subtitles' timing: how far the check is (with the time left), or that the
            // subtitles staying as they are were left out (they can be checked too)
            if self.config.timing.check || !self.timing_asked.is_empty() {
                let checking = self.timing.values().filter(|t| matches!(t, Timing::Checking)).count();
                // (left out: only with the automatic check on)
                let others = if !self.config.timing.check { 0 } else { self
                    .plans
                    .iter()
                    .flat_map(|p| &p.items)
                    .filter(|i| matches!(i.action, Action::Rename(_) | Action::Unchanged) && is_video(&i.src))
                    .flat_map(|i| &i.companions)
                    .filter(|c| !self.timing.contains_key(&c.from))
                    .count() };
                let bar = |content: Vec<View>, button: View| -> View {
                    Border::new()
                        .background(Color::argb(0x26, 0x00, 0x78, 0xD4))
                        .border_brush(ThemeBrush::CardStroke)
                        .border_thickness(Thickness::uniform(1.0))
                        .corner_radius(CornerRadius::uniform(6.0))
                        .padding(Thickness::new(10.0, 6.0, 8.0, 6.0))
                        .content(
                            Grid::new()
                                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                                .column_spacing(10.0)
                                .children((
                                    glyph_text("\u{E916}", 16.0, ThemeBrush::AccentText.into()).vertical_alignment(VerticalAlignment::Center),
                                    StackPanel::new().grid_column(1).spacing(4.0).vertical_alignment(VerticalAlignment::Center).children(content),
                                    Border::new().grid_column(2).content(button),
                                )),
                        )
                        .into()
                };
                if checking > 0 {
                    let total = self.timing_total.max(checking);
                    let done = total - checking;
                    let left = match self.timing_started {
                        Some(t) if done > 0 => {
                            let secs = t.elapsed().as_secs_f64() / done as f64 * checking as f64;
                            match secs as u64 {
                                0..=59 => tr("zbývá méně než minuta", "less than a minute left").to_string(),
                                s if s < 5400 => format!("{} {} min", tr("zbývá asi", "about"), s.div_ceil(60)) + if czech() { "" } else { " left" },
                                s => format!("{} {:.1} h", tr("zbývá asi", "about"), s as f64 / 3600.0).replace('.', if czech() { "," } else { "." }) + if czech() { "" } else { " left" },
                            }
                        }
                        _ => tr("odhad zbývajícího času…", "working out how long it takes").to_string(),
                    };
                    bars.push(bar(
                        vec![
                            TextBlock::new()
                                .text(format!("{} {done} / {total}, {left}", tr("Kontrola časování titulků", "Checking the subtitles' timing")))
                                .into(),
                            ProgressBar::new().maximum(total as f64).value(done as f64).into(),
                        ],
                        Button::new()
                            .content(tr("Zastavit", "Stop"))
                            .on_click(context.callback(|()| Msg::TimingStop))
                            .into(),
                    ));
                } else if others > 0 {
                    let text = tr("Ověřují se jen titulky, které se přejmenují nebo stáhnou.", "Only subtitles being renamed or downloaded are checked.");
                    bars.push(bar(
                        vec![TextBlock::new().text(text).into()],
                        Button::new()
                            // how many, as on the buttons at the bottom ("Přejmenovat (2)")
                            .content(format!("{} ({others})", tr("Ověřit ostatní", "Check the others")))
                            .on_click(context.callback(|()| Msg::TimingAll))
                            .into(),
                    ));
                }
            }
            // how the downloads go: a bar a show (rows of seasons open here show them too, as
            // with subtitles)
            let hidden: Vec<((u64, u32, u32), &Downloading)> = self.downloads.iter().filter(|(_, d)| d.is_running()).map(|(k, d)| (*k, d)).collect();
            // a table, as torrent clients have it: a row a season, in the downloads' order (the
            // agent's: who goes first gets the line first; its right button sets it), its column
            // titles on the window above a card with the rows, as the list of names below
            let mut groups: Vec<(u64, u32)> = self.download_order.iter().copied().filter(|g| hidden.iter().any(|(k, _)| (k.0, k.1) == *g)).collect();
            for (k, _) in &hidden {
                if !groups.contains(&(k.0, k.1)) {
                    groups.push((k.0, k.1));
                }
            }
            let mut rows: Vec<View> = Vec::new();
            let count = groups.len();
            for (at, (show, season)) in groups.into_iter().enumerate() {
                let mine: Vec<&((u64, u32, u32), &Downloading)> = hidden.iter().filter(|(k, _)| k.0 == show && k.1 == season).collect();
                let (done, total) = mine.iter().fold((0i64, 0i64), |(a, b), (_, d)| match d {
                    Downloading::Going(g) => (a + g.done, b + g.total),
                    _ => (a, b),
                });
                // (a torrent's episodes share its progress: each video playable once, its speed once)
                let mut playable_now: Vec<&PathBuf> = mine.iter().filter_map(|(_, d)| if let Downloading::Going(g) = d { Some(g.playable.iter()) } else { None }).flatten().filter(|p| is_video(p)).collect();
                playable_now.sort();
                playable_now.dedup();
                let playable = playable_now.len();
                // (not known yet to play on: after going on or starting anew, till measured)
                let sure = mine.iter().all(|(_, d)| !matches!(d, Downloading::Going(g) if !g.sure && !g.playable.is_empty()));
                let rate = mine.iter().filter_map(|(_, d)| if let Downloading::Going(g) = d { Some(g.rate) } else { None }).max().unwrap_or(0);
                // (the time left by the speed on average, as qBittorrent: not jumping with it)
                let avg_rate = mine.iter().filter_map(|(_, d)| if let Downloading::Going(g) = d { Some(if g.avg_rate > 0 { g.avg_rate } else { g.rate }) } else { None }).max().unwrap_or(0);
                let keys: Vec<(u64, u32, u32)> = mine.iter().map(|(k, _)| *k).collect();
                let paused = keys.iter().all(|k| self.download_paused(*k));
                let n = keys.len();
                let name = self
                    .job_shows
                    .get(&show)
                    .cloned()
                    .or_else(|| self.plans.iter().filter_map(|p| p.show.as_ref()).find(|s| s.id == show).map(|s| s.name.clone()))
                    .unwrap_or_default();
                let offline = mine.iter().all(|(_, d)| matches!(d, Downloading::Retrying { .. }));
                let coming = mine.iter().any(|(_, d)| matches!(d, Downloading::Going(g) if !g.metadata && !g.paused));
                let reading = mine.iter().any(|(_, d)| matches!(d, Downloading::Going(g) if g.metadata));
                let percent = if total > 0 { (done as f64 * 100.0 / total as f64).floor() as i64 } else { 0 };
                // how it goes, in words and its colour: downloading green, paused blue, else as text
                let green: Brush = Color::rgb(0x2E, 0x9E, 0x44).into();
                let (state, state_brush, dim): (String, Brush, bool) = if paused {
                    (tr("pozastaveno", "paused").to_string(), ThemeBrush::AccentText.into(), false)
                } else if offline {
                    (tr("čeká na spojení", "waiting for a connection").to_string(), ThemeBrush::PrimaryText.into(), true)
                } else if reading {
                    (tr("načítá torrent", "reading the torrent").to_string(), ThemeBrush::PrimaryText.into(), true)
                } else if coming {
                    (tr("stahuje", "downloading").to_string(), green.clone(), false)
                } else {
                    (tr("čeká", "waiting").to_string(), ThemeBrush::PrimaryText.into(), true)
                };
                let cell = |text: String, column: i32| -> View {
                    TextBlock::new().grid_column(column).text(text).vertical_alignment(VerticalAlignment::Center).text_trimming(TextTrimming::CharacterEllipsis).into()
                };
                // (a narrow column's number: in its middle, under its title)
                let middle = |text: String, column: i32| -> View {
                    TextBlock::new().grid_column(column).text(text).horizontal_alignment(HorizontalAlignment::Center).vertical_alignment(VerticalAlignment::Center).into()
                };
                let small_button = |column: i32| Button::new().grid_column(column).style(ButtonStyle::Subtle).width(28.0).height(28.0).min_height(0.0).padding(Thickness::uniform(0.0));
                // its folders not in the window: an icon to open them there
                let open_here: View = if self.downloads_shown(show) {
                    Border::new().grid_column(7).into()
                } else {
                    small_button(7)
                        .content(FontIcon::new().glyph("\u{E838}").font_size(12.0))
                        .on_click(context.callback(move |()| Msg::DownloadsOpen(show)))
                        .tip(tr("Ukázat v okně (jeho řady v knihovně)", "Show in the window (its seasons in the library)"))
                        .into()
                };
                let (pause_keys, cancel_keys, menu_keys) = (keys.clone(), keys.clone(), keys);
                // how far: a thin bar and the percent
                let progress: View = Grid::new()
                    .grid_column(3)
                    .columns([GridLength::STAR, GridLength::Pixel(40.0)])
                    .column_spacing(6.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        ProgressBar::new().maximum(total.max(1) as f64).value(done as f64).vertical_alignment(VerticalAlignment::Center),
                        TextBlock::new().grid_column(1).text(if total > 0 { format!("{percent} %") } else { String::new() }).horizontal_alignment(HorizontalAlignment::Right).vertical_alignment(VerticalAlignment::Center),
                    ))
                    .into();
                // the state, and how many episodes play already
                let mut state_cell: Vec<View> = vec![TextBlock::new().text(state).foreground(state_brush).opacity(if dim { 0.6 } else { 1.0 }).vertical_alignment(VerticalAlignment::Center).into()];
                if playable > 0 {
                    state_cell.push(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(3.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children(vec![
                                glyph_text("\u{E768}", 10.0, green.clone()).vertical_alignment(VerticalAlignment::Center).into(),
                                TextBlock::new().text(playable.to_string()).foreground(green.clone()).vertical_alignment(VerticalAlignment::Center).into(),
                            ] as Vec<View>)
                            // (paused, or not known yet to play on: grey; what is there plays)
                            .opacity(if paused || !sure { 0.45 } else { 1.0 })
                            .tip(format!("{} {playable}", tr("Lze přehrát:", "Can be played already:")))
                            .into(),
                    );
                }
                // (its speed, and the time left at it: "3,0 MB/s, 12 min")
                let speed = if coming {
                    let left = (avg_rate > 0 && total > done).then(|| left_text((total - done) as u64 / avg_rate as u64)).map(|t| format!(", {t}")).unwrap_or_default();
                    format!("{}{left}", episodist::download::rate_text(rate, czech()))
                } else {
                    String::new()
                };
                // its right button: first (the line its first), pause or go on, cancel
                let menu = Menu::new(
                    vec![
                        MenuItem::item("first", tr("Stahovat jako první", "Download first")),
                        if paused { MenuItem::item("resume", tr("Pokračovat ve stahování", "Go on downloading")) } else { MenuItem::item("pause", tr("Pozastavit stahování", "Pause the downloads")) },
                        MenuItem::item("cancel", tr("Zrušit stahování", "Cancel the downloads")),
                    ],
                    context.callback(move |k: Key| {
                        if k == Key::from("first") {
                            Msg::DownloadFirst(menu_keys.clone())
                        } else if k == Key::from("cancel") {
                            Msg::DownloadCancel(menu_keys.clone())
                        } else {
                            Msg::DownloadPause(menu_keys.clone(), k == Key::from("pause"))
                        }
                    }),
                );
                rows.push(with_menu(
                    Some(menu),
                    Border::new()
                        // (a line between rows; a background, clear, so the right button is caught over
                        // all of it: the card's rounded corners not covered)
                        .background(Color::argb(0, 0, 0, 0))
                        .border_brush(ThemeBrush::CardStroke)
                        .border_thickness(Thickness::new(0.0, 0.0, 0.0, if at + 1 < count { 1.0 } else { 0.0 }))
                        .padding(Thickness::new(12.0, 4.0, 8.0, 4.0))
                        .content(
                            Grid::new()
                                .columns(DOWNLOAD_COLUMNS)
                                .column_spacing(10.0)
                                .children(vec![
                                    TextBlock::new().text(name).font_weight(FontWeight::SEMI_BOLD).vertical_alignment(VerticalAlignment::Center).text_trimming(TextTrimming::CharacterEllipsis).into(),
                                    middle(season.to_string(), 1),
                                    middle(n.to_string(), 2),
                                    progress,
                                    cell(speed, 4),
                                    StackPanel::new().grid_column(5).orientation(Orientation::Horizontal).spacing(8.0).vertical_alignment(VerticalAlignment::Center).children(state_cell).into(),
                                    small_button(6)
                                        .content(FontIcon::new().glyph(if paused { "\u{E768}" } else { "\u{E769}" }).font_size(12.0))
                                        .on_click(context.callback(move |()| Msg::DownloadPause(pause_keys.clone(), !paused)))
                                        .tip(if paused { tr("Pokračovat ve stahování", "Go on downloading") } else { tr("Pozastavit stahování", "Pause the downloads") })
                                        .into(),
                                    open_here,
                                    small_button(8)
                                        // (a bin: what came is removed)
                                        .content(FontIcon::new().glyph("\u{E74D}").font_size(12.0).foreground(ThemeBrush::SystemCritical))
                                        .on_click(context.callback(move |()| Msg::DownloadCancel(cancel_keys.clone())))
                                        .tip(tr("Zrušit stahování (co se stáhlo, se smaže)", "Cancel the downloads (what came is removed)"))
                                        .into(),
                                ] as Vec<View>),
                        ),
                ));
            }
            if !rows.is_empty() {
                let head = |text: &str, column: i32| -> View { TextBlock::new().grid_column(column).text(text).font_size(12.0).opacity(0.6).text_trimming(TextTrimming::CharacterEllipsis).into() };
                let head_middle = |text: &str, column: i32| -> View { TextBlock::new().grid_column(column).text(text).font_size(12.0).opacity(0.6).horizontal_alignment(HorizontalAlignment::Center).into() };
                bars.push(
                    StackPanel::new()
                        .spacing(2.0)
                        .children(vec![
                            Grid::new()
                                .columns(DOWNLOAD_COLUMNS)
                                .column_spacing(10.0)
                                // (as the rows: their padding and the card's line)
                                .margin(Thickness::new(13.0, 0.0, 9.0, 0.0))
                                .children(vec![
                                    head(tr("Stahování", "Downloads"), 0),
                                    head_middle(tr("Řada", "Season"), 1),
                                    head_middle(tr("Dílů", "Episodes"), 2),
                                    head(tr("Průběh", "Progress"), 3),
                                    head(tr("Rychlost, zbývá", "Speed, left"), 4),
                                    head(tr("Stav", "State"), 5),
                                ] as Vec<View>)
                                .into(),
                            Border::new()
                                .background(ThemeBrush::CardBackground)
                                .border_brush(ThemeBrush::CardStroke)
                                .border_thickness(Thickness::uniform(1.0))
                                .corner_radius(CornerRadius::uniform(6.0))
                                .content(StackPanel::new().children(rows))
                                .into(),
                        ] as Vec<View>)
                        .into(),
                );
            }
            // torrents given whose files are being read (a magnet link's come from others), or
            // cannot be: a bar each, with the bin
            let mut given: Vec<(&PathBuf, &TorrentSource)> = self.torrents.iter().filter(|(_, t)| t.reading || t.error.is_some() || t.notice.is_some()).collect();
            given.sort_by_key(|(r, _)| (*r).clone());
            for (root, t) in given {
                let root = root.clone();
                let text = match (&t.error, &t.notice) {
                    (Some(e), _) => format!("„{}“: {e}", t.release.title),
                    (None, Some(n)) => format!("„{}“: {n}", t.release.title),
                    (None, None) => format!("{} „{}“…", tr("Zjišťuje se obsah torrentu", "Reading the torrent"), t.release.title),
                };
                let icon: View = if t.error.is_some() {
                    glyph_text("\u{EA39}", 14.0, Color::rgb(0xC4, 0x2B, 0x1C).into()).vertical_alignment(VerticalAlignment::Center).into()
                } else if t.notice.is_some() {
                    glyph_text("\u{E946}", 14.0, Color::rgb(0x00, 0x67, 0xC0).into()).vertical_alignment(VerticalAlignment::Center).into()
                } else {
                    ProgressRing::new().is_active(true).width(16.0).height(16.0).vertical_alignment(VerticalAlignment::Center).into()
                };
                bars.push(
                    Border::new()
                        .background(if t.error.is_some() { Color::argb(0x33, 0xC4, 0x2B, 0x1C) } else { Color::argb(0x26, 0x00, 0x78, 0xD4) })
                        .corner_radius(CornerRadius::uniform(6.0))
                        .padding(Thickness::new(12.0, 6.0, 6.0, 6.0))
                        .content(
                            Grid::new()
                                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                                .column_spacing(8.0)
                                .children((
                                    icon,
                                    TextBlock::new().grid_column(1).text(text).text_wrapping(TextWrapping::Wrap).vertical_alignment(VerticalAlignment::Center),
                                    Button::new()
                                        .grid_column(2)
                                        .style(ButtonStyle::Subtle)
                                        .padding(Thickness::new(8.0, 6.0, 8.0, 6.0))
                                        .content(FontIcon::new().glyph("\u{E711}").font_size(12.0))
                                        .on_click(context.callback(move |()| Msg::TorrentForget(root.clone())))
                                        .tip(tr("Odebrat torrent z okna (zjišťování jeho obsahu se zastaví)", "Take the torrent out of the window (reading what it has stops)")),
                                )),
                        )
                        .tip(tr("Seznam souborů magnet odkazu přichází od ostatních (obvykle za pár sekund). Dokud nikdo torrent nesdílí, čeká se.", "A magnet link's file list comes from others (usually in seconds). While nobody shares the torrent, it waits."))
                        .into(),
                );
            }
            // downloads that failed (after Download: no peers, no release of the sound wanted…):
            // a red bar a show, until closed
            let mut failed: Vec<(u64, Vec<(u64, u32, u32)>, String)> = Vec::new();
            for (k, d) in &self.downloads {
                let Downloading::Failed(why) = d else { continue };
                match failed.iter_mut().find(|(s, _, w)| *s == k.0 && w == why) {
                    Some((_, keys, _)) => keys.push(*k),
                    None => failed.push((k.0, vec![*k], why.clone())),
                }
            }
            failed.sort_by_key(|(s, ..)| *s);
            for (show, mut keys, why) in failed {
                keys.sort_unstable();
                let mut seasons: Vec<u32> = keys.iter().map(|k| k.1).collect();
                seasons.dedup();
                let name = self.job_shows.get(&show).cloned().unwrap_or_default();
                let episodes = keys.iter().map(|k| format!("{}", k.2)).collect::<Vec<_>>().join(", ");
                let text = format!(
                    "{name} {}, {} {episodes}: {} {}",
                    seasons_label(&seasons, false, self.season_folders()),
                    if keys.len() == 1 { tr("díl", "episode") } else { tr("díly", "episodes") },
                    tr("stažení se nepodařilo:", "the download failed:"),
                    note_text(&why)
                );
                // red, as an error: what failed and why; Try again, and the bin (cancel: off the queue)
                let (again, gone) = (keys.clone(), keys.clone());
                // (retry: Try again, else the bin)
                let button = |content: View, tip: &str, column: i32, retry: bool, keys: Vec<(u64, u32, u32)>| {
                    Button::new()
                        .grid_column(column)
                        .style(ButtonStyle::Subtle)
                        .padding(Thickness::new(8.0, 6.0, 8.0, 6.0))
                        .content(content)
                        .on_click(context.callback(move |()| if retry { Msg::DownloadRetry(keys.clone()) } else { Msg::DownloadCancel(keys.clone()) }))
                        .tip(tip.to_string())
                };
                bars.push(
                    Border::new()
                        .background(Color::argb(0x33, 0xC4, 0x2B, 0x1C))
                        .corner_radius(CornerRadius::uniform(6.0))
                        .padding(Thickness::new(12.0, 6.0, 6.0, 6.0))
                        .content(
                            Grid::new()
                                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto, GridLength::Auto])
                                .column_spacing(8.0)
                                .children((
                                    glyph_text("\u{EA39}", 14.0, Color::rgb(0xC4, 0x2B, 0x1C).into()).vertical_alignment(VerticalAlignment::Center),
                                    TextBlock::new().grid_column(1).text(text).text_wrapping(TextWrapping::Wrap).vertical_alignment(VerticalAlignment::Center),
                                    button(TextBlock::new().text(tr("Zkusit znovu", "Try again")).into(), tr("Stáhnout znovu (co je staženo, zůstane)", "Download again (what came stays)"), 2, true, again),
                                    button(glyph_text("\u{E74D}", 14.0, Color::rgb(0xC4, 0x2B, 0x1C).into()).into(), tr("Zrušit stahování (co se stáhlo, se smaže)", "Cancel the download (what came is removed)"), 3, false, gone),
                                )),
                        )
                        .into(),
                );
            }
            // many episodes lacking subtitles (a whole library): looked for only when asked
            if self.config.subtitles.download && self.fetch_others > 0 && self.fetch_task.is_none() {
                let what = tr("dílům chybí titulky", "episodes lack subtitles");
                bars.push(
                    Border::new()
                        .background(Color::argb(0x26, 0x00, 0x78, 0xD4))
                        .border_brush(ThemeBrush::CardStroke)
                        .border_thickness(Thickness::uniform(1.0))
                        .corner_radius(CornerRadius::uniform(6.0))
                        .padding(Thickness::new(10.0, 6.0, 8.0, 6.0))
                        .content(
                            Grid::new()
                                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                                .column_spacing(10.0)
                                .children((
                                    glyph_text("\u{E896}", 16.0, ThemeBrush::AccentText.into()).vertical_alignment(VerticalAlignment::Center),
                                    TextBlock::new().grid_column(1).text(format!("{} {what}", self.fetch_others)).vertical_alignment(VerticalAlignment::Center),
                                    Button::new().grid_column(2).content(tr("Najít", "Find")).on_click(context.callback(|()| Msg::FetchAll)),
                                )),
                        )
                        .into(),
                );
            }
            // looking for subtitles on titulky.com
            let searching = self.fetched.values().filter(|f| matches!(f, Fetch::Searching)).count();
            if searching > 0 && self.config.subtitles.download {
                let total = self.fetch_total.max(searching);
                let done = total - searching;
                bars.push(
                    Border::new()
                        .background(Color::argb(0x26, 0x00, 0x78, 0xD4))
                        .border_brush(ThemeBrush::CardStroke)
                        .border_thickness(Thickness::uniform(1.0))
                        .corner_radius(CornerRadius::uniform(6.0))
                        .padding(Thickness::new(10.0, 6.0, 8.0, 6.0))
                        .content(
                            Grid::new()
                                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                                .column_spacing(10.0)
                                .children((
                                    glyph_text("\u{E896}", 16.0, ThemeBrush::AccentText.into()).vertical_alignment(VerticalAlignment::Center),
                                    StackPanel::new().grid_column(1).spacing(4.0).vertical_alignment(VerticalAlignment::Center).children((
                                        TextBlock::new().text(format!("{} {done} / {total}", tr("Hledání titulků", "Looking for subtitles"))),
                                        ProgressBar::new().maximum(total as f64).value(done as f64),
                                    )),
                                    Button::new().grid_column(2).content(tr("Zastavit", "Stop")).on_click(context.callback(|()| Msg::FetchStop)),
                                )),
                        )
                        .into(),
                );
            }
            if !bars.is_empty() {
                parts.push(StackPanel::new().spacing(6.0).children(bars).into());
            }
            parts.push(table_header.grid_row(1).margin(Thickness::new(1.0, 2.0, 1.0, -4.0)).into());
            parts.push(table_card.into());
            Grid::new()
                .grid_row(2)
                .rows([GridLength::Auto, GridLength::Auto, GridLength::STAR])
                .row_spacing(6.0)
                .children(parts)
                .into()
        };

        // Bottom: language codes, summary, buttons
        let (rename, _, _) = self.counts();
        let mut left_parts: Vec<View> = Vec::new();
        // what to do with subtitles, in one button's menu: download the missing ones, fix the
        // timing, leave out the language code
        let has_videos = self.plans.iter().flat_map(|p| &p.items).any(|i| is_video(&i.src));
        let subtitles_menu: Option<View> = has_videos.then(|| {
            let option = |on: bool, cs: &'static str, en: &'static str, tip_cs: &'static str, tip_en: &'static str, msg: fn(bool) -> Msg| -> View {
                CheckBox::new()
                    .is_checked(on)
                    .content(tr(cs, en))
                    .on_is_checked_changed(context.callback(move |v: Option<bool>| msg(v.unwrap_or(false))))
                    .tip(wrap(tr(tip_cs, tip_en), 50))
            };
            let mut items: Vec<View> = vec![
                option(
                    self.config.subtitles.download,
                    "Stáhnout chybějící",
                    "Download the missing ones",
                    "Dílům bez titulků v jazycích z nastavení se najdou titulky na titulky.com a OpenSubtitles; z několika verzí ty, které na video sedí nejlíp.",
                    "Episodes without subtitles in the languages set in Settings get them from titulky.com and OpenSubtitles; of several versions the one that fits the video best.",
                    Msg::FetchToggle,
                ),
                option(
                    self.config.timing.check,
                    "Srovnat časování",
                    "Fix the timing",
                    "Porovná titulky s titulky uvnitř videa (MKV) a opraví posun, úseky s jiným posunem i jinou snímkovou frekvenci. Titulky, které sedí, zůstanou, jak jsou. Původní půjdou do Koše.",
                    "Compares the subtitles with the video's own (MKV) and fixes a shift, parts with another shift and another frame rate. Subtitles that fit are left as they are. The old ones go to the Recycle Bin.",
                    Msg::TimingCheck,
                ),
            ];
            if self.has_language_codes() || self.config.subtitles.download {
                items.push(option(
                    self.remove_language,
                    "Vynechat kód jazyka",
                    "Leave out the language code",
                    "Nové názvy titulků budou bez kódu jazyka: „06 - Název.srt“ místo „06 - Název.cs.srt“.",
                    "New subtitle names leave out the language code: “06 - Title.srt” instead of “06 - Title.cs.srt”.",
                    Msg::LanguageCode,
                ));
            }
            DropDownButton::new()
                .height(BUTTON_HEIGHT)
                .content(StackPanel::new().orientation(Orientation::Horizontal).spacing(8.0).children((
                    FontIcon::new().glyph("\u{E7F0}").font_size(14.0),
                    TextBlock::new().text(tr("Titulky", "Subtitles")),
                )))
                .is_enabled(!self.loading)
                .flyout_with(Flyout::rich(StackPanel::new().spacing(4.0).children(items)).placement(FlyoutPlacement::Top))
        });
        if self.moving {
            // the system's own dialog shows the progress when it takes a while
            left_parts.push(ProgressRing::new().is_active(true).width(16.0).height(16.0).vertical_alignment(VerticalAlignment::Center).into());
            left_parts.push(TextBlock::new().text(tr("Probíhá…", "Working…")).vertical_alignment(VerticalAlignment::Center).into());
        } else if let Some(root) = &self.config.library.root
            && self.plans.iter().flat_map(|p| &p.items).any(|i| i.misplaced)
        {
            left_parts.push(
                CheckBox::new()
                    .is_checked(self.config.library.move_files)
                    .content(tr("Přesunout do knihovny", "Move into the library"))
                    .margin(Thickness::new(0.0, 4.0, 0.0, 0.0))
                    .is_enabled(!self.loading)
                    .on_is_checked_changed(context.callback(|v: Option<bool>| Msg::MoveFiles(v.unwrap_or(false))))
                    .tip(root.display().to_string())
                    .into(),
            );
        } else if self.config.library.root.is_none()
            && !self.plans.is_empty()
            && self.engine.as_ref().is_some_and(|e| e.groups.iter().any(|g| g.hint_source != "folder"))
        {
            // no library yet, and files from Downloads or a release folder: the same checkbox,
            // checking it asks for the library's folder first
            left_parts.push(
                CheckBox::new()
                    .is_checked(false)
                    .content(tr("Přesunout do knihovny", "Move into the library"))
                    .margin(Thickness::new(0.0, 4.0, 0.0, 0.0))
                    .is_enabled(!self.loading)
                    .on_is_checked_changed(context.callback(|v: Option<bool>| if v == Some(true) { Msg::LibraryPick } else { Msg::MoveFiles(false) }))
                    .tip(wrap(tr(
                        "Vybere se složka se seriály (např. E:\\TV Shows) a soubory se do ní přesunou do složek seriálu a série. Změnit to lze v nastavení.",
                        "Pick the folder with your shows (e.g. E:\\TV Shows); files are moved into its show and season folders. It can be changed in Settings.",
                    ), 50))
                    .into(),
            );
        }
        // "Move into the library" there (it is the last one, next to the buttons)
        let checkbox_last = !self.moving && !left_parts.is_empty();
        // in front of "Move into the library": the subtitles' menu
        if let Some(m) = subtitles_menu
            && !self.moving
        {
            left_parts.insert(0, m);
        }
        // the buttons 8 apart; "Move into the library" (a choice, not a button) 16 from both
        // its neighbours (its box has a couple of pixels of its own on the left)
        let left = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(14.0)
            .vertical_alignment(VerticalAlignment::Center)
            .horizontal_alignment(HorizontalAlignment::Right)
            .margin(Thickness::new(0.0, 0.0, if checkbox_last { 8.0 } else { 0.0 }, 0.0))
            .children(left_parts);
        // Two buttons, each doing its own part to the checked rows: the subtitles (found ones
        // saved, timings fixed) and the renaming; either first, or only one of them.
        let (saves, fixes) = (self.fetch_writes().len(), self.retimes().len());
        let subtitles = saves + fixes;
        let count = |what: &str, n: usize| if n > 0 { format!("{what} ({n})") } else { what.to_string() };
        // named by what it does: only timings to fix, "Srovnat časování"; else "Uložit titulky"
        // (both: how many of each in the tooltip). As wide as the longer name, so it does not
        // change its width with it.
        let (save_name, fix_name) = (tr("Uložit titulky", "Save subtitles"), tr("Srovnat časování", "Fix the timing"));
        let subtitles_label = if saves == 0 && fixes > 0 { count(fix_name, fixes) } else { count(save_name, subtitles) };
        let subtitles_width = save_name.chars().count().max(fix_name.chars().count()) as f64 * 7.2 + 64.0;
        let subtitles_tip = if saves > 0 && fixes > 0 {
            format!("{} ({saves}), {} ({fixes}) [Ctrl+S]", tr("Stáhnout", "Download"), tr("srovnat časování", "fix the timing"))
        } else {
            "Ctrl+S".to_string()
        };
        let downloads = self.downloads_wanted().len() + self.torrent_jobs().iter().map(|(_, j, _)| j.keys.len()).sum::<usize>();
        let downloading = self.downloads.values().any(Downloading::is_running);
        let running: Vec<(u64, u32, u32)> = self.downloads.iter().filter(|(_, d)| d.is_running()).map(|(k, _)| *k).collect();
        let all_paused = !running.is_empty() && running.iter().all(|k| self.download_paused(*k));
        // the missing episodes checked (there only when some were looked for)
        let download_button: View = if self.hunts.is_empty() && self.torrents.is_empty() {
            Border::new().grid_column(3).into()
        } else {
            Button::new()
                .grid_column(3)
                .min_width(120.0)
                .style(if rename == 0 && subtitles == 0 && downloads > 0 { ButtonStyle::Accent } else { ButtonStyle::Default })
                // (something checked to download: that first, though others go; pausing them all
                // only when nothing new is checked: each bar above pauses its own anyway)
                .content(match (downloads > 0, downloading, all_paused) {
                    (true, _, _) | (false, false, _) => count(tr("Stáhnout", "Download"), downloads),
                    (false, true, true) => tr("Pokračovat", "Go on").to_string(),
                    (false, true, false) => tr("Pozastavit vše", "Pause all").to_string(),
                })
                .height(BUTTON_HEIGHT)
                .is_enabled(!self.loading && (downloading || downloads > 0))
                .on_click(context.callback(move |()| match (downloads > 0, downloading, all_paused) {
                    (false, true, paused) => Msg::DownloadPause(running.clone(), !paused),
                    _ => Msg::Download,
                }))
                .into()
        };
        let footer = Grid::new()
            .grid_row(4)
            .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto, GridLength::Auto])
            .column_spacing(8.0)
            .children((
                left,
                download_button,
                // as in Windows' dialogs the main one first; the one with something to do is blue
                Button::new()
                    .grid_column(1)
                    .min_width(120.0)
                    .style(if rename > 0 { ButtonStyle::Accent } else { ButtonStyle::Default })
                    .content(count(tr("Přejmenovat", "Rename"), rename))
                    .height(BUTTON_HEIGHT)
                    .is_enabled(!self.loading && !self.moving && rename > 0)
                    .on_click(context.callback(|()| Msg::Rename))
                    .tip("Ctrl+Enter"),
                Button::new()
                    .grid_column(2)
                    .width(subtitles_width)
                    .style(if rename == 0 && subtitles > 0 { ButtonStyle::Accent } else { ButtonStyle::Default })
                    .content(subtitles_label)
                    .height(BUTTON_HEIGHT)
                    // also while files are being moved (the subtitles need not wait)
                    .is_enabled(!self.loading && self.save_task.is_none() && subtitles > 0)
                    .on_click(context.callback(|()| Msg::SaveSubtitles))
                    .tip(subtitles_tip),
            ));

        let error = InfoBar::new()
            .grid_row(3)
            .severity(InfoBarSeverity::Error)
            .title(tr("Chyba", "Error"))
            .message(self.error.clone().unwrap_or_default())
            .is_open(self.error.is_some())
            .is_closable(false);

        let info = InfoBar::new()
            .severity(InfoBarSeverity::Informational)
            .message(self.info.clone().unwrap_or_default())
            .is_open(self.info.is_some() && self.error.is_none())
            .is_closable(false);
        let notice = InfoBar::new()
            .severity(InfoBarSeverity::Success)
            .message(self.notice.clone().unwrap_or_default())
            .is_open(self.notice.is_some() && self.error.is_none())
            .is_closable(false);
        // peers cannot reach the downloads (the router did not open the port): what it means and
        // what to do
        let (unreachable, port, address) = match &self.network {
            Some((Some(false), port, address)) => (true, *port, address.clone()),
            _ => (false, 6881, String::new()),
        };
        // (closed: not shown again; Settings show the state and turn it on again)
        let network = InfoBar::new()
            .severity(InfoBarSeverity::Warning)
            .title(tr("Stahování může být pomalé", "Downloads may be slow"))
            .message(if czech() {
                format!("Router nepustí spojení na port {port}, takže se Episodist spojí jen s částí lidí, kteří díl sdílejí. Zapněte na routeru UPnP (doporučeno), nebo na něm přesměrujte port {port} (TCP i UDP) na {address}.")
            } else {
                format!("The router lets no connections in to port {port}, so Episodist reaches only part of those sharing an episode. Turn UPnP on in the router (recommended), or forward port {port} (TCP and UDP) on it to {address}.")
            })
            .is_open(unreachable && !self.config.network_warning_off && self.torrents_on())
            .is_closable(true)
            .on_closed(context.callback(|()| Msg::NetworkWarningOff(true)));
        let error = StackPanel::new().grid_row(3).children((error, info, notice));
        // The first time (no menu entry yet): offer to add it. "No" is remembered; Settings can
        // add it later.
        let offer: View = if self.menu == Some(false) && !self.config.menu_offer_dismissed {
            Border::new()
                .grid_row(0)
                .background(Color::argb(0x26, 0x00, 0x78, 0xD4))
                .corner_radius(CornerRadius::uniform(6.0))
                .padding(Thickness::new(12.0, 6.0, 8.0, 6.0))
                .content(
                    Grid::new().columns([GridLength::Auto, GridLength::STAR, GridLength::Auto, GridLength::Auto]).column_spacing(10.0).children((
                        FontIcon::new().glyph("\u{E946}").font_size(16.0).foreground(ThemeBrush::AccentText).vertical_alignment(VerticalAlignment::Center),
                        TextBlock::new()
                            .grid_column(1)
                            .text(tr(
                                "Přidat „Episodist“ do nabídky po kliknutí pravým tlačítkem?",
                                "Add “Episodist” to the right-click menu?",
                            ))
                            .text_wrapping(TextWrapping::Wrap)
                            .vertical_alignment(VerticalAlignment::Center),
                        Button::new()
                            .grid_column(2)
                            .style(ButtonStyle::Accent)
                            .content(tr("Přidat", "Add"))
                            .is_enabled(!self.menu_busy)
                            .on_click(context.callback(|()| Msg::MenuAdd)),
                        Button::new()
                            .grid_column(3)
                            .content(tr("Ne", "No"))
                            .is_enabled(!self.menu_busy)
                            .on_click(context.callback(|()| Msg::MenuOfferNo)),
                    )),
                )
                .into()
        } else {
            Border::new().grid_row(0).into()
        };
        // (the bars about the program itself at the top: the menu entry offered, the router's port)
        let top = StackPanel::new().grid_row(0).spacing(8.0).children((offer, network));
        let parts: Vec<View> = vec![top.into(), format.into(), body, error.into(), footer.into()];
        let root = Grid::new()
            .rows([GridLength::Auto, GridLength::Auto, GridLength::STAR, GridLength::Auto, GridLength::Auto])
            .row_spacing(8.0)
            .margin(Thickness::new(12.0, 8.0, 12.0, 10.0))
            .children(parts);
        // Files and folders can be dropped anywhere on the window; they join the list.
        let root = Border::new()
            .background(Color::transparent())
            // a click on an empty spot (controls take theirs themselves): a show's list closes
            .on_pointer_pressed(context.callback(|_| Msg::PickDismiss))
            .drop_policy(
                DragDropPolicy::new()
                    .storage_items(DragDropAction::new(DragDropOperation::Link).caption(tr("Přidat", "Add")))
                    .text(DragDropAction::new(DragDropOperation::Copy).caption(tr("Stáhnout", "Download"))),
            )
            .on_drop(context.callback(Msg::Dropped))
            .on_preview_key_down({
                let sender = context.sender();
                let own_format = self.custom.is_some();
                let changing = self.changing.is_some();
                // (Ctrl+V of a magnet link: no dialog open, nothing typed into)
                let dialog = self.settings || self.new_show.is_some() || own_format || changing;
                RoutedCallback::new(move |k: KeyEventInfo| {
                    // the modifiers of the event are not always filled in: ask Windows
                    let control = k.modifiers.contains(InputModifiers::CONTROL)
                        || unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x11) } < 0;
                    let ours = match (k.key.0, control) {
                        (0x0d, true) | (0x4f, true) | (0x53, true) | (0x74, _) => true,
                        (0x56, true) => {
                            let files = clipboard_files().len();
                            let text = clipboard_text();
                            let link = text.as_deref().is_some_and(|t| torrent_link(t).is_some());
                            // (what came of it, in the log: when nothing seems to happen)
                            episodist::log(&format!(
                                "window: Ctrl+V: {files} file(s), text {}, a link: {link}{}",
                                text.as_ref().map_or("none (the clipboard not read)".to_string(), |t| format!("of {} characters", t.len())),
                                if dialog { ", a dialog open: left to it" } else { "" }
                            ));
                            !dialog && (files > 0 || link)
                        }
                        (0x0d, false) | (0x1b, _) => own_format || (changing && k.key.0 == 0x1b),
                        _ => false,
                    };
                    if ours {
                        let _ = sender.send(Msg::Key(k.key.0, control));
                    }
                    ours
                })
            })
            .content(root);
        let root: View = if self.settings {
            root.content_dialog(self.settings_view(context))
        } else if self.new_show.is_some() {
            root.content_dialog(self.new_show_view(context))
        } else if self.downloads_history.is_some() {
            root.content_dialog(self.history_view(context))
        } else {
            root.into()
        };
        // Mica: the window takes a tint of the desktop, like Notepad or Settings.
        context.window_visuals(WindowVisuals::new().backdrop(SystemBackdrop::Mica).theme(theme()));
        // the title bar with the program's icon (the taskbar takes it from the program itself)
        context.window_title("Episodist");
        let mut title_bar = TitleBar::new().title("Episodist");
        if let Some(png) = crate::install::icon_png(16) {
            title_bar = title_bar.icon(Icon::image_data(EncodedImage::from_static(png)));
        }
        Grid::new().rows([GridLength::Auto, GridLength::STAR]).children((title_bar, Border::new().grid_row(1).content(root))).into()
    }
}
