//! Saving a session: its state and the resume data of its torrents (jlibtorrent `SessionManager.saveState`,
//! `TorrentHandle.saveResumeData`, `AddTorrentParams.writeResumeData`).
//!
//! Two different things are saved, and an application normally saves both before it exits:
//!
//! * the **session state** (`Session::save_state`): the settings, the DHT routing table, the IP filter and so
//!   on, as one bencoded blob. `Session::from_state` restores it.
//! * the **resume data** of each torrent: where its files are, which pieces it has, trackers, priorities and
//!   flags. libtorrent produces it asynchronously: `TorrentHandle::save_resume_data` makes a
//!   `SaveResumeData` alert carrying `AddTorrentParams`, and `write_resume_data` turns those into bytes.
//!
//! This example seeds a generated file, changes a setting and a torrent limit so there is something to
//! restore, and writes `session.state` and `<info hash>.resume` into `<tmp>/rlibtorrent-example-session` (or the
//! directory given as the first argument). Run `resume_session` next to load them again. No network is used.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example save_session
//! cargo run -p frostwire-rlibtorrent --example resume_session
//! ```

mod common;

use common::{loopback_settings, session_dir, wait_until, write_payload};
use rlibtorrent::{
    settings, AddTorrentParams, AlertKind, CreateTorrent, ResumeDataFlags, Session, SettingsPack,
};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args()
        .nth(1)
        .map(Into::into)
        .unwrap_or_else(session_dir);
    let content = dir.join("content");
    std::fs::create_dir_all(&content)?;

    // Something to seed: a file and its torrent.
    let file = write_payload(&content, "keepsake.bin", 250_000)?;
    let torrent = CreateTorrent::new().piece_size(16 * 1024).build(&file)?;

    // A session with a distinctive setting, so that restoring it can be seen.
    let mut pack: SettingsPack = loopback_settings();
    pack.set_int(settings::ints::UPLOAD_RATE_LIMIT, 123_456)?;
    let session = Session::new(&pack)?;

    let mut params = AddTorrentParams::from_bytes(&torrent)?;
    params.set_save_path(&content.to_string_lossy())?;
    let handle = session.add_torrent(&params)?;
    handle.set_download_limit(55_000)?;
    if !wait_until(Duration::from_secs(30), || {
        handle.status().is_ok_and(|s| s.is_seeding)
    }) {
        return Err("the torrent did not finish checking".into());
    }

    // 1. Resume data of every torrent: ask, then collect the alerts.
    session.pop_alerts();
    handle.save_resume_data(ResumeDataFlags::SAVE_INFO_DICT)?;
    let mut saved = 0;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while saved < session.torrents().len() && std::time::Instant::now() < deadline {
        session.wait_for_alert(Duration::from_millis(200));
        for alert in session.pop_alerts() {
            if let (AlertKind::SaveResumeData { params }, Some(torrent)) =
                (&alert.kind, &alert.torrent)
            {
                let name = format!("{}.resume", torrent.info_hash()?.to_hex());
                std::fs::write(dir.join(&name), params.write_resume_data()?)?;
                println!("wrote {name}");
                saved += 1;
            }
        }
    }
    if saved == 0 {
        return Err("no resume data arrived".into());
    }

    // 2. The session state.
    let state = session.save_state()?;
    std::fs::write(dir.join("session.state"), &state)?;
    println!("wrote session.state ({} bytes)", state.len());
    println!("saved into {}", dir.display());
    Ok(())
}
