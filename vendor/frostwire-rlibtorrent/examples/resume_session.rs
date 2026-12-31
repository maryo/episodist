//! Resuming a session from saved state and resume data (jlibtorrent `SessionParams`, `SessionManager.start`,
//! `AddTorrentParams.readResumeData`).
//!
//! `save_session` wrote `session.state` and one `<info hash>.resume` file per torrent. This example loads
//! them back:
//!
//! 1. `Session::from_state` starts a session with the saved settings. (The second argument, a `SettingsPack`,
//!    *replaces* the saved settings instead; to change only some of them, restore first and then call
//!    `Session::apply_settings` with a pack that holds just those, as done below);
//! 2. `AddTorrentParams::from_resume_data` turns each resume file back into parameters. They carry the save
//!    path, the piece bitfield, trackers and per-torrent limits, so the torrent comes back where it was and
//!    does not download again. Only the files' location can differ, and `set_save_path` overrides it.
//!
//! If nothing has been saved yet the example runs `save_session`'s work first. It needs no network.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example save_session
//! cargo run -p frostwire-rlibtorrent --example resume_session
//! ```

mod common;

use common::{session_dir, wait_until};
use rlibtorrent::{settings, AddTorrentParams, Session, SettingsPack};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args()
        .nth(1)
        .map(Into::into)
        .unwrap_or_else(session_dir);
    let state_file = dir.join("session.state");
    if !state_file.exists() {
        return Err(format!(
            "nothing saved in {}: run the save_session example first",
            dir.display()
        )
        .into());
    }

    let session = Session::from_state(&std::fs::read(&state_file)?, None)?;
    // Change only what must differ this run: a pack with one value touches nothing else. Here the listen
    // interface is set again, which a program usually chooses on every start.
    let mut changes = SettingsPack::new();
    changes.clear();
    changes.set_str(settings::strings::LISTEN_INTERFACES, "127.0.0.1:0")?;
    session.apply_settings(&changes)?;
    let restored = session.settings()?;
    println!(
        "restored upload rate limit: {} (listen interfaces: {})",
        restored.get_int(settings::ints::UPLOAD_RATE_LIMIT)?,
        restored.get_str(settings::strings::LISTEN_INTERFACES)?
    );

    // Every torrent that had resume data.
    let mut handles = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "resume") {
            let mut params = AddTorrentParams::from_resume_data(&std::fs::read(&path)?)?;
            // The files may have moved since: the save path can be set again here.
            params.set_save_path(&dir.join("content").to_string_lossy())?;
            handles.push(session.add_torrent(&params)?);
            println!(
                "resumed {}",
                path.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            );
        }
    }
    if handles.is_empty() {
        return Err("no .resume files found".into());
    }

    for handle in &handles {
        wait_until(Duration::from_secs(30), || {
            handle.status().is_ok_and(|s| s.is_seeding)
        });
        let status = handle.status()?;
        println!(
            "{:?}: {:.0}% done, {} download limit {}",
            status.state,
            status.progress * 100.0,
            if status.is_seeding {
                "seeding,"
            } else {
                "not seeding,"
            },
            handle.download_limit()?
        );
    }
    Ok(())
}
