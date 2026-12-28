//! `episodist install` / `uninstall`: the Explorer context menu entry.
//!
//! Inside episodist.exe are the menu entry's DLL and icon, episodist.msix (the package: an
//! identity for the menu entry, no files of its own) and episodist.cer (the certificate it is
//! signed with). Installing writes the program, the DLL and the icon to the user's programs,
//! trusts the certificate for this computer (Cert:\LocalMachine\TrustedPeople: administrator, so
//! Windows asks once) and registers the package for this user with that folder as its files; the
//! package and certificate are written out only for that and removed after.
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::process::Command;

fn here() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("cannot find episodist.exe")?;
    Ok(exe.parent().context("cannot find episodist.exe's folder")?.to_path_buf())
}

/// A PowerShell command; its error output becomes the error.
fn powershell(script: &str) -> Result<()> {
    let mut command = Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]);
    // from the window: no console window flashing up
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let out = command.output().context("cannot run PowerShell")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// PowerShell's single-quoted string.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Where Episodist is installed for this user: %LOCALAPPDATA%\Programs\Episodist.
fn install_dir() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(base).join("Programs").join("Episodist"))
}

/// Deletes the program replaced while it was running (episodist.old.exe next to this one), once
/// it no longer runs.
pub fn remove_replaced() {
    if let Ok(dir) = here() {
        let _ = std::fs::remove_file(dir.join("episodist.old.exe"));
    }
}

/// The files inside episodist.exe that it writes out (the DLL is empty in a build without it).
const SHELL_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/episodist_shell.dll"));
pub(crate) const ICON: &[u8] = include_bytes!("../package/episodist.ico");

/// One size of the icon (its images are PNG), when it has that size.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn icon_png(size: u8) -> Option<&'static [u8]> {
    let count = u16::from_le_bytes([ICON[4], ICON[5]]) as usize;
    (0..count).find_map(|i| {
        let at = 6 + 16 * i;
        let field = |o: usize| u32::from_le_bytes([ICON[at + o], ICON[at + o + 1], ICON[at + o + 2], ICON[at + o + 3]]) as usize;
        (ICON[at] == size).then(|| &ICON[field(12)..field(12) + field(8)])
    })
}
const MSIX: &[u8] = include_bytes!("../package/episodist.msix");
const CER: &[u8] = include_bytes!("../package/episodist.cer");

/// Writes `bytes` to `path` unless it holds them already (Explorer keeps the DLL open while the
/// menu is there: the same one is left as it is).
fn write_out(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(());
    }
    std::fs::write(path, bytes).with_context(|| format!("cannot write {}", path.display()))
}

/// Whether the context menu entry is there (the package is registered for this user).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_installed() -> bool {
    powershell("if (-not (Get-AppxPackage -Name Episodist)) { exit 1 }").is_ok()
}

pub fn install() -> Result<()> {
    if !cfg!(windows) {
        bail!("the context menu is for Windows 11 (Explorer)");
    }
    if SHELL_DLL.is_empty() {
        bail!("this build has no context menu in it (built without build/build.sh windows)");
    }
    // The menu's own files go to the user's programs (Windows needs them on a local disk); the
    // menu starts this program where it is (episodist.path), so a newer one put in its place is
    // used at once.
    let dir = install_dir()?;
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let exe = std::env::current_exe().context("cannot find episodist.exe")?;
    write_out(&dir.join("episodist_shell.dll"), SHELL_DLL)?;
    write_out(&dir.join("episodist.ico"), ICON)?;
    write_out(&dir.join("episodist.path"), exe.display().to_string().as_bytes())?;
    // a copy of the program put there by an earlier version: not used any more
    if exe.parent() != Some(dir.as_path()) {
        let _ = std::fs::remove_file(dir.join("episodist.exe"));
        let _ = std::fs::remove_file(dir.join("episodist.old.exe"));
    }
    // the package and its certificate: only while it is registered
    let (msix, cer) = (dir.join("episodist.msix"), dir.join("episodist.cer"));
    write_out(&msix, MSIX)?;
    write_out(&cer, CER)?;
    let registered = register(&dir, &msix, &cer);
    let _ = std::fs::remove_file(&msix);
    let _ = std::fs::remove_file(&cer);
    registered?;
    // offered for .torrent files and magnet links too (not made their default)
    if let Err(e) = offer_for_torrents(&exe) {
        println!("Could not offer Episodist for torrents: {e:#}");
    }
    println!("Done: right-click videos, subtitles, torrents or folders with them: \"Episodist\".");
    println!("The program is {}", exe.display());
    Ok(())
}

/// Trusts the certificate and registers the package with `dir` as its files.
fn register(dir: &std::path::Path, msix: &std::path::Path, cer: &std::path::Path) -> Result<()> {
    // Trusting the certificate needs an administrator: only this step runs elevated (Windows
    // asks), the package is then registered for the user running this.
    println!("Trusting the package's certificate (Windows asks for permission)…");
    let import = format!(
        "Import-Certificate -FilePath {} -CertStoreLocation Cert:\\LocalMachine\\TrustedPeople | Out-Null",
        quote(&cer.display().to_string())
    );
    powershell(&format!(
        "$p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList \
         '-NoProfile','-Command',{}; if ($p.ExitCode) {{ throw 'the certificate was not trusted' }}",
        quote(&import)
    ))
    .context("trusting the certificate")?;
    println!("Registering the context menu…");
    powershell(&format!(
        "Add-AppxPackage -Path {} -ExternalLocation {} -ForceUpdateFromAnyVersion",
        quote(&msix.display().to_string()),
        quote(&dir.display().to_string())
    ))
    .context("registering the package")?;
    Ok(())
}

/// Episodist among the programs that open a .torrent ("Open with") and magnet links (the choice
/// Windows or a browser offers): only offered, never made the default (another torrent program
/// stays it). This user's, no administrator needed.
pub fn offer_for_torrents(exe: &std::path::Path) -> Result<()> {
    let command = format!("\"{}\" \"%1\"", exe.display());
    let icon = format!("{},0", exe.display());
    let set = |key: &str, name: Option<&str>, value: &str| -> Result<()> {
        let mut c = Command::new("reg");
        c.args(["add", &format!("HKCU\\{key}"), "/f", "/t", "REG_SZ", "/d", value]);
        match name {
            Some(n) => c.args(["/v", n]),
            None => c.arg("/ve"),
        };
        hide_window(&mut c);
        let out = c.output().context("cannot run reg")?;
        if !out.status.success() {
            bail!("cannot write {key}: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    };
    let classes = "Software\\Classes";
    // a .torrent: its own kind, offered in "Open with"
    set(&format!("{classes}\\Episodist.Torrent"), None, "Torrent")?;
    set(&format!("{classes}\\Episodist.Torrent\\DefaultIcon"), None, &icon)?;
    set(&format!("{classes}\\Episodist.Torrent\\shell\\open\\command"), None, &command)?;
    set(&format!("{classes}\\.torrent\\OpenWithProgids"), Some("Episodist.Torrent"), "")?;
    // a magnet link: a handler Windows can offer (the default one is left as it is)
    set(&format!("{classes}\\Episodist.Magnet"), None, "URL:Magnet link")?;
    set(&format!("{classes}\\Episodist.Magnet"), Some("URL Protocol"), "")?;
    set(&format!("{classes}\\Episodist.Magnet\\DefaultIcon"), None, &icon)?;
    set(&format!("{classes}\\Episodist.Magnet\\shell\\open\\command"), None, &command)?;
    // what it can open, for Windows' lists of programs
    set("Software\\Episodist\\Capabilities", Some("ApplicationName"), "Episodist")?;
    set("Software\\Episodist\\Capabilities", Some("ApplicationDescription"), "TV episodes: renaming, subtitles, downloads")?;
    set("Software\\Episodist\\Capabilities\\FileAssociations", Some(".torrent"), "Episodist.Torrent")?;
    set("Software\\Episodist\\Capabilities\\URLAssociations", Some("magnet"), "Episodist.Magnet")?;
    set("Software\\RegisteredApplications", Some("Episodist"), "Software\\Episodist\\Capabilities")?;
    Ok(())
}

/// Episodist no longer offered for .torrent files and magnet links.
pub fn stop_offering_for_torrents() {
    for (key, value) in [
        ("Software\\Classes\\Episodist.Torrent", None),
        ("Software\\Classes\\Episodist.Magnet", None),
        ("Software\\Episodist", None),
        ("Software\\Classes\\.torrent\\OpenWithProgids", Some("Episodist.Torrent")),
        ("Software\\RegisteredApplications", Some("Episodist")),
    ] {
        let mut c = Command::new("reg");
        c.args(["delete", &format!("HKCU\\{key}"), "/f"]);
        if let Some(v) = value {
            c.args(["/v", v]);
        }
        hide_window(&mut c);
        let _ = c.output();
    }
}

/// A command run without a console window flashing up (from the window).
fn hide_window(c: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = c;
}

/// The firewall rule letting the phones reach the downloading process.
#[cfg_attr(not(windows), allow(dead_code))]
const PHONES_RULE: &str = "Episodist (phones)";

/// Whether the firewall lets the phones in (its rule there and on); None: cannot tell.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn phones_allowed(port: u16) -> Option<bool> {
    let script = format!(
        "$r = Get-NetFirewallRule -DisplayName '{PHONES_RULE}' -ErrorAction SilentlyContinue | Where-Object {{ $_.Enabled -eq 'True' }}; \
         if (-not $r) {{ 'no'; exit }}; $f = $r | Get-NetFirewallPortFilter; \
         if (($f | Where-Object {{ $_.Protocol -eq 'TCP' -and $_.LocalPort -eq '{port}' }}) -and ($f | Where-Object {{ $_.Protocol -eq 'UDP' -and $_.LocalPort -eq '5353' }})) {{ 'yes' }} else {{ 'no' }}"
    );
    let mut c = Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    hide_window(&mut c);
    let out = c.output().ok()?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// Lets the phones in: rules for this program on its port (and mDNS's, 5353: phones find it by
/// its announcement), on private and public networks
/// (Windows 11 makes home networks public); asks for an administrator. Only local networks are
/// answered anyway (the downloading process sees to that).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn allow_phones(port: u16) -> Result<()> {
    let exe = std::env::current_exe().context("cannot find episodist.exe")?;
    let inner = format!(
        "Remove-NetFirewallRule -DisplayName '{PHONES_RULE}' -ErrorAction SilentlyContinue; New-NetFirewallRule -DisplayName '{PHONES_RULE}' -Direction Inbound -Action Allow -Protocol TCP -LocalPort {port} -Program '{exe}' -Profile Private,Public | Out-Null; New-NetFirewallRule -DisplayName '{PHONES_RULE}' -Direction Inbound -Action Allow -Protocol UDP -LocalPort 5353 -Program '{exe}' -Profile Private,Public | Out-Null",
        exe = exe.display().to_string().replace('\'', "''")
    );
    let script = format!("Start-Process powershell.exe -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList '-NoProfile','-Command',\"{}\"", inner.replace('"', "\\\""));
    powershell(&script)
}

pub fn uninstall() -> Result<()> {
    if !cfg!(windows) {
        bail!("the context menu is for Windows 11 (Explorer)");
    }
    powershell("Get-AppxPackage -Name Episodist | Remove-AppxPackage").context("removing the package")?;
    stop_offering_for_torrents();
    println!("The context menu entry is gone.");
    // its files too (the DLL may still be open in Explorer for a while: then it stays)
    if let Ok(dir) = install_dir() {
        for f in ["episodist.path", "episodist.ico", "episodist_shell.dll", "episodist.exe", "episodist.old.exe"] {
            let _ = std::fs::remove_file(dir.join(f));
        }
        let _ = std::fs::remove_dir(&dir);
    }
    // the certificate stays trusted (harmless; removing it would need an administrator again)
    Ok(())
}
