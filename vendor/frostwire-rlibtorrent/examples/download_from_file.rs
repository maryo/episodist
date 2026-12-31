//! Downloading a torrent from a `.torrent` file (jlibtorrent `SessionManager.download(TorrentInfo, File)`).
//!
//! `AddTorrentParams::from_file` reads the metadata, `set_save_path` says where the files go, and
//! `SessionManager::download` adds the torrent. The session then finds peers through its trackers and DHT;
//! this example prints a progress line every half second until the torrent is finished.
//!
//! **With arguments it uses the real network** (do not run it in CI):
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example download_from_file -- some.torrent ./downloads
//! ```
//!
//! **Without arguments it is a self-contained demo over loopback**: it creates a file, seeds it from a
//! second session in the same process, and downloads it from that seed. No network is needed:
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example download_from_file
//! ```

mod common;

use common::{loopback_settings, start_seed, watch_until_finished, Scratch};
use rlibtorrent::{settings, AddTorrentParams, CreateFlags, SessionManager, SettingsPack};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scratch = Scratch::new("download-file")?;

    // Either the user's torrent on the real network, or a loopback demo with its own seed.
    let (pack, params, save_dir, seed): (SettingsPack, AddTorrentParams, std::path::PathBuf, _) =
        match args.as_slice() {
            [torrent, dir, ..] => {
                let mut pack = SettingsPack::new();
                pack.set_bool(settings::bools::ENABLE_DHT, true)?;
                (
                    pack,
                    AddTorrentParams::from_file(torrent)?,
                    dir.into(),
                    None,
                )
            }
            _ => {
                println!("no arguments: seeding a generated file over loopback");
                let seed = start_seed(&scratch, "movie.bin", 400_000, CreateFlags::NONE)?;
                std::fs::write(scratch.path().join("movie.torrent"), &seed.torrent)?;
                let params = AddTorrentParams::from_file(scratch.path().join("movie.torrent"))?;
                (
                    loopback_settings(),
                    params,
                    scratch.path().join("downloads"),
                    Some(seed),
                )
            }
        };
    std::fs::create_dir_all(&save_dir)?;

    let manager = SessionManager::start(&pack)?;
    let handle = manager.download(&params, &save_dir)?;
    if let Some(seed) = &seed {
        // A real torrent finds peers by itself; the demo points the download at its seed.
        handle.connect_peer("127.0.0.1", seed.session.listen_port(), 0, 0)?;
    }

    let timeout = if seed.is_some() {
        Duration::from_secs(60)
    } else {
        Duration::from_secs(24 * 3600)
    };
    if watch_until_finished(&handle, timeout) {
        println!("finished: files are in {}", save_dir.display());
        if seed.is_some() {
            println!("(the demo directory is removed when the program exits)");
        }
        Ok(())
    } else {
        Err("the download did not finish".into())
    }
}
