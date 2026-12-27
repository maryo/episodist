//! Downloading in the background from logging in: a task in Windows' Task Scheduler that starts
//! `episodist agent` when the user logs in (only for them, without admin rights), and again a
//! minute after it fell (up to three times). It ends with the user's session.
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, bail};
use std::os::windows::process::CommandExt;
use std::process::Command;

const NAME: &str = "Episodist - stahování na pozadí";
const NO_WINDOW: u32 = 0x0800_0000;

fn schtasks() -> Command {
    let mut c = Command::new("schtasks");
    c.creation_flags(NO_WINDOW);
    c
}

/// Whether the task is there.
pub fn enabled() -> bool {
    schtasks().args(["/Query", "/TN", NAME]).output().is_ok_and(|o| o.status.success())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Adds the task (this program, as it is now, started for this user at their logon).
pub fn enable() -> Result<()> {
    let exe = std::env::current_exe().context("cannot tell where the program is")?;
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").context("no user name")?);
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Episodist: downloads the queue in the background after logging in.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure>
    <StartWhenAvailable>true</StartWhenAvailable>
    <Enabled>true</Enabled>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>agent</Arguments></Exec></Actions>
</Task>"#,
        user = xml_escape(&user),
        exe = xml_escape(&exe.to_string_lossy()),
    );
    // (Task Scheduler reads the file in UTF-16, as it says)
    let file = std::env::temp_dir().join(format!("episodist-task-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&file, bytes)?;
    let out = schtasks().args(["/Create", "/F", "/TN", NAME, "/XML"]).arg(&file).output();
    let _ = std::fs::remove_file(&file);
    let out = out.context("cannot run schtasks")?;
    if !out.status.success() {
        bail!("Task Scheduler: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Removes the task (a process running goes on until the user logs out).
pub fn disable() -> Result<()> {
    let out = schtasks().args(["/Delete", "/F", "/TN", NAME]).output().context("cannot run schtasks")?;
    if !out.status.success() && enabled() {
        bail!("Task Scheduler: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}
