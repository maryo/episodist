//! The downloading process's icon in the tray: there while something downloads (how far in its
//! tooltip), a note when an episode is downloaded. A double click, or its menu, brings Episodist's
//! window up (one open: to the front; else a new one); pausing and cancelling are in the window.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::agent::Shared;
use crate::gui::tr;
use episodist::queue::Status;
use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const WM_TRAY: u32 = WM_APP + 1;
const OPEN: usize = 1;
const QUIT: usize = 2;

struct Tray {
    shared: Arc<Mutex<Shared>>,
    hwnd: HWND,
    shown: bool,
    /// When the last download ended (the icon stays a little, with its note)
    idle_since: Option<Instant>,
    taskbar_created: u32,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

fn wide(s: &str, into: &mut [u16]) {
    let v: Vec<u16> = s.encode_utf16().take(into.len() - 1).collect();
    into[..v.len()].copy_from_slice(&v);
    into[v.len()] = 0;
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

pub(crate) fn run(shared: Arc<Mutex<Shared>>) {
    crate::gui::set_language(&episodist::config::Config::default_path().and_then(|p| episodist::config::Config::load(&p).ok()).map(|c| c.language).unwrap_or_default());
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = w!("EpisodistDownloads");
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        // a window never shown: the tray's messages come to it
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("Episodist"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(module.into()), None) else { return };
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        TRAY.set(Some(Tray { shared, hwnd, shown: false, idle_since: None, taskbar_created }));
        SetTimer(Some(hwnd), 1, 1000, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The icon's tooltip: how the downloads go.
fn tip(s: &Shared) -> String {
    let states = s.states();
    let running: Vec<_> = states.iter().filter(|j| j.status.is_running()).collect();
    let n: usize = running.iter().map(|j| j.keys.len()).sum();
    let (done, total, rate) = running.iter().fold((0i64, 0i64, 0i64), |(a, b, r), j| match &j.status {
        Status::Going(g) => (a + g.done, b + g.total, r + g.rate),
        _ => (a, b, r),
    });
    let what = match n {
        1 => tr("díl", "episode"),
        2..=4 => tr("díly", "episodes"),
        _ => tr("dílů", "episodes"),
    };
    // on lines: what, how far, how long
    let paused = running.iter().all(|j| j.paused) && !running.is_empty();
    let mut t = format!("Episodist\n{} {n} {what}", if paused { tr("Pozastaveno:", "Paused:") } else { tr("Stahuje se", "Downloading") });
    if total > 0 {
        t += &format!(": {:.0} %", (done as f64 * 100.0 / total as f64).floor());
        if !paused {
            // how fast, all together (0 when nothing comes)
            t += &format!("\n{} {}", tr("Rychlost", "Speed"), episodist::download::rate_text(rate, crate::gui::czech()));
        }
        if rate > 0 && !paused {
            let s = (total - done).max(0) / rate;
            t += &if s >= 3600 { format!("\n{} {} h {} min", tr("Zbývá", "Left:"), s / 3600, s % 3600 / 60) } else { format!("\n{} {} min", tr("Zbývá", "Left:"), s / 60 + 1) };
        }
    }
    t
}

unsafe fn show(t: &mut Tray, on: bool) {
    let mut d = data(t.hwnd);
    if on {
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        // the program's icon (its resource 1)
        d.hIcon = unsafe { GetModuleHandleW(None).ok().and_then(|m| LoadIconW(Some(m.into()), PCWSTR(1 as _)).ok()).unwrap_or_default() };
        wide("Episodist", &mut d.szTip);
        let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &d) };
    } else {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
    }
    t.shown = on;
}

unsafe fn tick(t: &mut Tray) {
    let (running, text, finished, failed) = {
        let mut s = t.shared.lock().unwrap();
        let running = s.states().iter().any(|j| j.status.is_running());
        (running, tip(&s), std::mem::take(&mut s.finished), std::mem::take(&mut s.failed))
    };
    // (new episodes of the library: told as a download done is, the icon shown for it a while)
    let news = std::mem::take(&mut *crate::news::TOLD.lock().unwrap());
    if !news.is_empty() && !t.shown {
        unsafe { show(t, true) };
        t.idle_since = Some(Instant::now());
    }
    if running {
        t.idle_since = None;
        if !t.shown {
            unsafe { show(t, true) };
        }
    } else if t.shown {
        // a little longer, for the note of the last one
        let since = *t.idle_since.get_or_insert_with(Instant::now);
        if since.elapsed().as_secs() >= 15 && finished.is_empty() && failed.is_empty() && news.is_empty() {
            unsafe { show(t, false) };
        }
    }
    if !t.shown {
        return;
    }
    let mut d = data(t.hwnd);
    d.uFlags = NIF_TIP;
    wide(&if running { text } else if !news.is_empty() { "Episodist".to_string() } else { tr("Episodist: staženo", "Episodist: downloaded").to_string() }, &mut d.szTip);
    // (a failure said first: it needs the user)
    if !failed.is_empty() {
        d.uFlags |= NIF_INFO;
        d.dwInfoFlags = NIIF_ERROR;
        wide(tr("Stažení se nepodařilo", "The download failed"), &mut d.szInfoTitle);
        wide(&failed.join("\n"), &mut d.szInfo);
    } else if !finished.is_empty() {
        d.uFlags |= NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        wide(tr("Staženo", "Downloaded"), &mut d.szInfoTitle);
        wide(&finished.join("\n"), &mut d.szInfo);
    } else if !news.is_empty() {
        d.uFlags |= NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        wide(tr("Nové díly", "New episodes"), &mut d.szInfoTitle);
        wide(&news.join("\n"), &mut d.szInfo);
    }
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
}

/// Episodist's window to the front (restored when minimized); none open: a new one.
fn open_window() {
    unsafe extern "system" fn find(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
        unsafe {
            let mut title = [0u16; 64];
            let n = GetWindowTextW(hwnd, &mut title) as usize;
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if IsWindowVisible(hwnd).as_bool() && pid != std::process::id() && String::from_utf16_lossy(&title[..n]) == "Episodist" {
                *(found.0 as *mut HWND) = hwnd;
                return false.into();
            }
        }
        true.into()
    }
    let mut found = HWND::default();
    unsafe {
        let _ = EnumWindows(Some(find), LPARAM(&mut found as *mut HWND as isize));
        if !found.is_invalid() {
            if IsIconic(found).as_bool() {
                let _ = ShowWindow(found, SW_RESTORE);
            }
            let _ = SetForegroundWindow(found);
            return;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

unsafe fn menu(hwnd: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let w: Vec<u16> = tr("Otevřít Episodist", "Open Episodist").encode_utf16().chain(std::iter::once(0)).collect();
        let _ = AppendMenuW(m, MF_STRING | MF_DEFAULT, OPEN, PCWSTR(w.as_ptr()));
        let q: Vec<u16> = tr("Ukončit stahování na pozadí", "Quit background downloads").encode_utf16().chain(std::iter::once(0)).collect();
        let _ = AppendMenuW(m, MF_STRING, QUIT, PCWSTR(q.as_ptr()));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // (the menu closes when clicked elsewhere only when its window is in front)
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, Some(0), hwnd, None).0 as usize;
        let _ = DestroyMenu(m);
        if chosen == OPEN {
            open_window();
        }
        // (the icon gone first: the state is saved for a few seconds)
        if chosen == QUIT {
            let d = data(hwnd);
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            crate::agent::quit();
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // the menu: its own loop of messages comes back here meanwhile (the timer), so the tray's
    // state is not held while it is open
    // Windows ending (shut down, signed out): the torrents' state saved before it ends us
    if msg == WM_QUERYENDSESSION {
        return LRESULT(1);
    }
    if msg == WM_ENDSESSION {
        if wparam.0 != 0 {
            episodist::log("agent: Windows ends");
            episodist::download::save_all();
        }
        return LRESULT(0);
    }
    if msg == WM_TRAY && lparam.0 as u32 & 0xffff == WM_LBUTTONDBLCLK {
        open_window();
        return LRESULT(0);
    }
    if msg == WM_TRAY && lparam.0 as u32 & 0xffff == WM_RBUTTONUP {
        if let Some(hwnd) = TRAY.with(|cell| cell.borrow().as_ref().map(|t| t.hwnd)) {
            unsafe { menu(hwnd) };
        }
        return LRESULT(0);
    }
    let handled = TRAY.with(|cell| {
        // (busy: a message within another's handling; let it be)
        let Ok(mut b) = cell.try_borrow_mut() else { return false };
        let Some(t) = b.as_mut() else { return false };
        match msg {
            WM_TIMER => unsafe { tick(t) },
            // Explorer started again: the icon back
            m if m == t.taskbar_created && t.shown => unsafe { show(t, true) },
            _ => return false,
        }
        true
    });
    if handled { LRESULT(0) } else { unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) } }
}
