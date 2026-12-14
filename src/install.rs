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
    // Written to the user's programs: the menu entry points at that folder for good (not at
    // Downloads, a network share or WSL).
    let from = here()?;
    let dir = install_dir()?;
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    if from != dir {
        let exe = std::env::current_exe().context("cannot find episodist.exe")?;
        let to = dir.join("episodist.exe");
        // the one there may be running (from the context menu): a running program can be renamed,
        // not overwritten; the old one is deleted when the program next starts
        if std::fs::copy(&exe, &to).is_err() {
            let old = dir.join("episodist.old.exe");
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&to, &old).with_context(|| format!("cannot replace {}", to.display()))?;
            std::fs::copy(&exe, &to).with_context(|| format!("cannot copy episodist.exe to {}", dir.display()))?;
        }
        println!("Copied to {}", dir.display());
    }
    write_out(&dir.join("episodist_shell.dll"), SHELL_DLL)?;
    write_out(&dir.join("episodist.ico"), ICON)?;
    // the package and its certificate: only while it is registered
    let (msix, cer) = (dir.join("episodist.msix"), dir.join("episodist.cer"));
    write_out(&msix, MSIX)?;
    write_out(&cer, CER)?;
    let registered = register(&dir, &msix, &cer);
    let _ = std::fs::remove_file(&msix);
    let _ = std::fs::remove_file(&cer);
    registered?;
    println!("Done: right-click videos, subtitles or folders with them: \"Episodist\".");
    println!("The program is {}", dir.join("episodist.exe").display());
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

pub fn uninstall() -> Result<()> {
    if !cfg!(windows) {
        bail!("the context menu is for Windows 11 (Explorer)");
    }
    powershell("Get-AppxPackage -Name Episodist | Remove-AppxPackage").context("removing the package")?;
    println!("The context menu entry is gone.");
    if let Ok(dir) = install_dir() {
        println!("The program stays in {} (delete the folder to remove it).", dir.display());
    }
    // the certificate stays trusted (harmless; removing it would need an administrator again)
    Ok(())
}
