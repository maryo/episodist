//! File and piece priorities (jlibtorrent `TorrentHandle.prioritizeFiles`, `filePriorities`,
//! `piecePriority`, `Priority`).
//!
//! Every file and every piece has a priority from 0 (`Priority::Ignore`: do not download) to 7
//! (`Priority::Top`). The default is 4 (`Priority::Normal`). libtorrent picks pieces of higher priority first
//! and skips priority 0 completely, so priorities are how a client lets users choose files in a multi-file
//! torrent or streams a file in order.
//!
//! The example seeds a three file torrent over loopback, then downloads it in stages: first only the first
//! file (the other two ignored), then the second as well, with the first pieces of the third pushed to the top
//! priority, then everything. It prints the priorities and the wanted size at each stage. No network needed.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example priorities
//! ```

mod common;

use common::{human, loopback_session, payload, wait_for_port, wait_until, Scratch};
use rlibtorrent::enums::Priority;
use rlibtorrent::{AddTorrentParams, CreateFlags, CreateTorrent, Session, TorrentHandle};
use std::time::Duration;

fn show(label: &str, handle: &TorrentHandle) -> rlibtorrent::Result<()> {
    let status = handle.status()?;
    println!(
        "{label}: file priorities {:?}, wanted {} of {}, done {}",
        handle.file_priorities()?,
        human(status.total_wanted),
        human(status.total),
        human(status.total_wanted_done)
    );
    Ok(())
}

/// Sets the file priorities and waits until libtorrent applied them: the change is asynchronous, so reading
/// the priorities straight after `prioritize_files` can still show the old ones (a `FilePrio` alert also
/// announces it).
fn prioritize_and_wait(
    handle: &TorrentHandle,
    priorities: &[u8],
) -> Result<(), Box<dyn std::error::Error>> {
    handle.prioritize_files(priorities)?;
    if wait_until(Duration::from_secs(10), || {
        handle.file_priorities().is_ok_and(|p| p == priorities)
    }) {
        Ok(())
    } else {
        Err("the file priorities were not applied".into())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new("priorities")?;

    // A torrent of three files of about 200 KiB each.
    let root = scratch.path().join("seed").join("pack");
    std::fs::create_dir_all(&root)?;
    for (i, name) in ["one.bin", "two.bin", "three.bin"].iter().enumerate() {
        std::fs::write(root.join(name), payload(200_000, i as u64 + 1))?;
    }
    // v1 only: a hybrid torrent inserts pad files between the real ones, which are files with priorities too.
    let torrent = CreateTorrent::new()
        .piece_size(16 * 1024)
        .flags(CreateFlags::V1_ONLY)
        .build(&root)?;

    let seed = loopback_session()?;
    let mut params = AddTorrentParams::from_bytes(&torrent)?;
    params.set_save_path(&scratch.path().join("seed").to_string_lossy())?;
    let seed_handle = seed.add_torrent(&params)?;
    wait_until(Duration::from_secs(30), || {
        seed_handle.status().is_ok_and(|s| s.is_seeding)
    });

    // The downloader starts with only the first file wanted: priorities can already be given in the params.
    let leech: Session = Session::new(&common::loopback_settings())?;
    wait_for_port(&leech)?;
    let mut params = AddTorrentParams::from_bytes(&torrent)?;
    params.set_save_path(&scratch.path().join("downloads").to_string_lossy())?;
    params.set_file_priorities(&[
        Priority::Normal.value(),
        Priority::Ignore.value(),
        Priority::Ignore.value(),
    ]);
    let handle = leech.add_torrent(&params)?;
    handle.connect_peer("127.0.0.1", seed.listen_port(), 0, 0)?;

    wait_until(Duration::from_secs(30), || {
        handle
            .status()
            .is_ok_and(|s| s.total_wanted_done == s.total_wanted && s.total_wanted > 0)
    });
    show("stage 1, only file one", &handle)?;

    // Stage 2: want the second file too, and the first pieces of the third file with top priority.
    let info = handle.torrent_info()?.ok_or("no metadata")?;
    let third = info
        .files()
        .into_iter()
        .find(|f| f.path.ends_with("three.bin"))
        .ok_or("no third file")?;
    let first_piece_of_third = (third.offset / i64::from(info.piece_length())) as i32;
    // Changing a file priority resets the piece priorities, so the piece is raised after the files.
    prioritize_and_wait(
        &handle,
        &[
            Priority::Normal.value(),
            Priority::Normal.value(),
            Priority::Low.value(),
        ],
    )?;
    handle.set_piece_priority(first_piece_of_third, Priority::Top.value())?;
    println!(
        "piece {first_piece_of_third} (start of the third file) now has priority {}",
        handle.piece_priority(first_piece_of_third)?
    );
    wait_until(Duration::from_secs(30), || {
        handle.have_piece(first_piece_of_third).unwrap_or(false)
    });
    show("stage 2, first two files, top of the third", &handle)?;

    // Stage 3: everything, at normal priority.
    prioritize_and_wait(&handle, &Priority::Normal.array(3))?;
    wait_until(Duration::from_secs(60), || {
        handle.status().is_ok_and(|s| s.is_finished)
    });
    show("stage 3, everything", &handle)?;
    println!("finished: {}", handle.status()?.is_finished);
    Ok(())
}
