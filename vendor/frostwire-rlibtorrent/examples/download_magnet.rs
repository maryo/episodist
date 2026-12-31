//! Downloading from a magnet link (jlibtorrent `AddTorrentParams.parseMagnetUri`, `SessionManager.download`).
//!
//! A magnet link holds only the info hash (and optionally trackers and a name). `AddTorrentParams::from_magnet`
//! parses it; once the torrent is added libtorrent finds peers through the trackers and the DHT, fetches the
//! metadata from them (BEP 9, a `MetadataReceived` alert) and then downloads the files.
//!
//! **With a magnet link argument it uses the real network** (do not run it in CI):
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example download_magnet -- "magnet:?xt=urn:btih:..." ./downloads
//! ```
//!
//! **Without arguments it is a self-contained demo over loopback**: a second session seeds a generated file,
//! the example builds that torrent's magnet link (info hash only, no metadata) and downloads it, which
//! exercises the metadata exchange too. No network is needed:
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example download_magnet
//! ```

mod common;

use common::{loopback_settings, start_seed, wait_until, watch_until_finished, Scratch};
use rlibtorrent::{settings, AddTorrentParams, CreateFlags, SessionManager, SettingsPack};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scratch = Scratch::new("download-magnet")?;

    let (pack, uri, save_dir, seed) = match args.as_slice() {
        [uri, dir, ..] => {
            let mut pack = SettingsPack::new();
            pack.set_bool(settings::bools::ENABLE_DHT, true)?;
            (pack, uri.clone(), std::path::PathBuf::from(dir), None)
        }
        _ => {
            println!("no arguments: seeding a generated file over loopback");
            let seed = start_seed(&scratch, "album.bin", 300_000, CreateFlags::V1_ONLY)?;
            // Only the info hash goes into the link: the downloader has to fetch the metadata from the seed.
            let uri = format!(
                "magnet:?xt=urn:btih:{}&dn=album",
                seed.handle.info_hash()?.to_hex()
            );
            (
                loopback_settings(),
                uri,
                scratch.path().join("downloads"),
                Some(seed),
            )
        }
    };
    std::fs::create_dir_all(&save_dir)?;
    println!("magnet: {uri}");

    let manager = SessionManager::start(&pack)?;
    let params = AddTorrentParams::from_magnet(&uri)?;
    println!(
        "parsed info hash {} (name {:?})",
        params.info_hash().to_hex(),
        params.name()
    );
    let handle = manager.download(&params, &save_dir)?;
    if let Some(seed) = &seed {
        handle.connect_peer("127.0.0.1", seed.session.listen_port(), 0, 0)?;
    }

    println!("waiting for the metadata...");
    if !wait_until(
        Duration::from_secs(if seed.is_some() { 30 } else { 600 }),
        || handle.status().is_ok_and(|s| s.has_metadata),
    ) {
        return Err("no metadata arrived".into());
    }
    if let Some(info) = handle.torrent_info()? {
        println!(
            "got the metadata: {} ({} files, {} bytes)",
            info.name(),
            info.num_files(),
            info.total_size()
        );
    }
    if watch_until_finished(
        &handle,
        Duration::from_secs(if seed.is_some() { 60 } else { 24 * 3600 }),
    ) {
        println!("finished: files are in {}", save_dir.display());
        Ok(())
    } else {
        Err("the download did not finish".into())
    }
}
