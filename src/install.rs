//! `episodist install` / `uninstall`: the Explorer context menu entry.
//!
//! Next to episodist.exe are episodist.msix (the package: an identity for the menu entry, no
//! files of its own) and episodist.cer (the certificate it is signed with). Installing trusts the
//! certificate for this computer (Cert:\LocalMachine\TrustedPeople: administrator, so Windows asks
//! once) and registers the package for this user with the folder of episodist.exe as its files.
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

const FILES: [&str; 5] = ["episodist.exe", "episodist_shell.dll", "episodist.ico", "episodist.msix", "episodist.cer"];

/// Whether the context menu entry is there (the package is registered for this user).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_installed() -> bool {
    powershell("if (-not (Get-AppxPackage -Name Episodist)) { exit 1 }").is_ok()
}

pub fn install() -> Result<()> {
    if !cfg!(windows) {
        bail!("the context menu is for Windows 11 (Explorer)");
    }
    // Copied to the user's programs first: the menu entry points at that folder for good (not
    // at Downloads, a network share or WSL).
    let from = here()?;
    let dir = install_dir()?;
    if from != dir {
        std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
        for f in FILES {
            let src = from.join(f);
            if !src.exists() {
                bail!("{} is missing next to episodist.exe", src.display());
            }
            std::fs::copy(&src, dir.join(f)).with_context(|| format!("cannot copy {f} to {}", dir.display()))?;
        }
        println!("Copied to {}", dir.display());
    }
    let (msix, cer, dll) = (dir.join("episodist.msix"), dir.join("episodist.cer"), dir.join("episodist_shell.dll"));
    for f in [&msix, &cer, &dll] {
        if !f.exists() {
            bail!("{} is missing next to episodist.exe", f.display());
        }
    }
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
    println!("Done: right-click videos, subtitles or folders with them: \"Rename episodes\".");
    println!("The program is {}", dir.join("episodist.exe").display());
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
