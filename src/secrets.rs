//! Logins to subtitles sites, kept by the system: Windows' Credential Manager (never in a file of
//! ours).
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::Result;

/// The name it is kept under, e.g. "episodist:titulky.com".
fn target(site: &str) -> String {
    format!("episodist:{site}")
}

#[cfg(windows)]
mod imp {
    use anyhow::{Context, Result};
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    pub fn save(target: &str, user: &str, password: &str) -> Result<()> {
        let mut target: Vec<u16> = target.encode_utf16().chain([0]).collect();
        let mut user: Vec<u16> = user.encode_utf16().chain([0]).collect();
        let mut blob: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            UserName: PWSTR(user.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        unsafe { CredWriteW(&cred, 0) }.context("cannot keep the login in the Credential Manager")
    }

    pub fn load(target: &str) -> Result<Option<(String, String)>> {
        let mut found: *mut CREDENTIALW = std::ptr::null_mut();
        if unsafe { CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut found) }.is_err() {
            return Ok(None);
        }
        let c = unsafe { &*found };
        let user = unsafe { c.UserName.to_string() }.unwrap_or_default();
        let blob = unsafe { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) };
        let units: Vec<u16> = blob.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        let password = String::from_utf16_lossy(&units);
        unsafe { CredFree(found as *const _) };
        Ok(Some((user, password)))
    }

    pub fn delete(target: &str) -> Result<()> {
        let _ = unsafe { CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, None) };
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use anyhow::{Result, bail};
    pub fn save(_: &str, _: &str, _: &str) -> Result<()> {
        bail!("keeping logins is not supported on this system yet")
    }
    pub fn load(_: &str) -> Result<Option<(String, String)>> {
        Ok(None)
    }
    pub fn delete(_: &str) -> Result<()> {
        Ok(())
    }
}

/// Keeps the login to `site` ("titulky.com").
pub fn save(site: &str, user: &str, password: &str) -> Result<()> {
    imp::save(&target(site), user, password)
}

/// The login kept for `site`: (user, password).
pub fn load(site: &str) -> Result<Option<(String, String)>> {
    imp::load(&target(site))
}

/// Forgets the login to `site`.
pub fn delete(site: &str) -> Result<()> {
    imp::delete(&target(site))
}
