//! The vertical slice: two sessions in one process, one seeding a generated torrent, one downloading it
//! over loopback (no internet): torrent file and magnet link, alerts, status, pause/resume/remove,
//! resume data, stop.

mod common;

use common::{bytes, loopback_session, wait_for_alert, wait_until_invalid, TempDir};
use rlibtorrent::{
    AddTorrentParams, AlertKind, CreateTorrent, RemoveFlags, ResumeDataFlags, TorrentInfo,
    TorrentState,
};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(60);

/// Writes a payload directory and its .torrent; returns (seed dir, torrent bytes, payload).
fn make_torrent(root: &TempDir) -> (std::path::PathBuf, Vec<u8>, Vec<u8>) {
    let content = root.path().join("seed").join("payload");
    std::fs::create_dir_all(&content).unwrap();
    let data = bytes(300_000, 42);
    std::fs::write(content.join("data.bin"), &data).unwrap();
    let torrent = CreateTorrent::new()
        .piece_size(16 * 1024)
        .build(&content)
        .unwrap();
    (root.path().join("seed"), torrent, data)
}

/// Waits until `path` holds `data`. libtorrent can post torrent_finished before its disk thread has written the
/// last blocks (piece hashes are checked from the write buffer), so the file may lag a moment; on Windows CI it
/// still read as zeros. `flush_cache` asks for the write; this waits for it to land.
fn assert_file_eventually(
    handle: &rlibtorrent::TorrentHandle,
    path: &std::path::Path,
    data: &[u8],
) {
    handle.flush_cache().unwrap();
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let now = std::fs::read(path).unwrap_or_default();
        if now == data {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{path:?} never matched the payload ({} of {} bytes, first difference at {:?})",
            now.len(),
            data.len(),
            now.iter().zip(data).position(|(a, b)| a != b)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn seeder(
    seed_dir: &std::path::Path,
    torrent: &[u8],
) -> (rlibtorrent::Session, rlibtorrent::TorrentHandle) {
    let session = loopback_session();
    let mut p = AddTorrentParams::from_bytes(torrent).unwrap();
    p.set_save_path(seed_dir.to_str().unwrap()).unwrap();
    let handle = session.add_torrent(&p).unwrap();
    let (ok, _) = wait_for_alert(&session, TIMEOUT, |a| {
        matches!(
            a.kind,
            AlertKind::StateChanged {
                state: TorrentState::Seeding,
                ..
            }
        ) || matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok, "seeder never finished checking");
    assert!(handle.status().unwrap().is_seeding);
    (session, handle)
}

#[test]
fn test_download_from_a_torrent_file_over_loopback() {
    let root = TempDir::new("slice-file");
    let (seed_dir, torrent, data) = make_torrent(&root);
    let (seed_session, seed_handle) = seeder(&seed_dir, &torrent);

    let leech = loopback_session();
    let dl_dir = root.path().join("dl");
    std::fs::create_dir_all(&dl_dir).unwrap();
    let mut p = AddTorrentParams::from_bytes(&torrent).unwrap();
    p.set_save_path(dl_dir.to_str().unwrap()).unwrap();
    let handle = leech.add_torrent(&p).unwrap();
    handle
        .connect_peer("127.0.0.1", seed_session.listen_port(), 0, 0)
        .unwrap();

    let (done, alerts) = wait_for_alert(&leech, TIMEOUT, |a| {
        matches!(a.kind, AlertKind::TorrentFinished)
    });
    assert!(
        done,
        "download did not finish; alerts: {:#?}",
        alerts.iter().map(|a| &a.message).collect::<Vec<_>>()
    );
    assert!(alerts
        .iter()
        .any(|a| matches!(a.kind, AlertKind::PieceFinished { .. })));
    assert_file_eventually(&handle, &dl_dir.join("payload").join("data.bin"), &data);

    let st = handle.status().unwrap();
    assert!(st.is_finished);
    assert_eq!(st.total_done, 300_000);
    assert_eq!(st.progress_ppm, 1_000_000);
    assert_eq!(st.name, "payload");
    assert!(seed_handle.status().unwrap().total_payload_upload > 0);
}

#[test]
fn test_download_from_a_magnet_link_fetches_metadata_then_downloads() {
    let root = TempDir::new("slice-magnet");
    let (seed_dir, torrent, data) = make_torrent(&root);
    let info = TorrentInfo::from_bytes(&torrent).unwrap();
    let (seed_session, _seed_handle) = seeder(&seed_dir, &torrent);

    let leech = loopback_session();
    let dl_dir = root.path().join("dl");
    std::fs::create_dir_all(&dl_dir).unwrap();
    let magnet = format!("magnet:?xt=urn:btih:{}", info.info_hash().to_hex());
    let mut p = AddTorrentParams::from_magnet(&magnet).unwrap();
    p.set_save_path(dl_dir.to_str().unwrap()).unwrap();
    let handle = leech.add_torrent(&p).unwrap();
    assert!(!handle.status().unwrap().has_metadata);
    handle
        .connect_peer("127.0.0.1", seed_session.listen_port(), 0, 0)
        .unwrap();

    let (got_meta, _) = wait_for_alert(&leech, TIMEOUT, |a| {
        matches!(a.kind, AlertKind::MetadataReceived)
    });
    assert!(got_meta, "no metadata from the seeder");
    let fetched = handle
        .torrent_info()
        .unwrap()
        .expect("metadata after MetadataReceived");
    assert_eq!(fetched.name(), "payload");
    assert_eq!(fetched.num_pieces(), info.num_pieces());

    let (done, _) = wait_for_alert(&leech, TIMEOUT, |a| {
        matches!(a.kind, AlertKind::TorrentFinished)
    });
    assert!(done, "magnet download did not finish");
    assert_file_eventually(&handle, &dl_dir.join("payload").join("data.bin"), &data);
}

#[test]
fn test_pause_resume_remove_and_resume_data_round_trip() {
    let root = TempDir::new("slice-resume");
    let (seed_dir, torrent, _data) = make_torrent(&root);
    let (session, handle) = seeder(&seed_dir, &torrent);

    // Pause and resume are reflected in the status flags and posted as alerts.
    handle.pause().unwrap();
    let (paused, _) = wait_for_alert(&session, TIMEOUT, |a| {
        matches!(a.kind, AlertKind::TorrentPaused)
    });
    assert!(paused);
    assert!(handle
        .flags()
        .unwrap()
        .contains(rlibtorrent::TorrentFlags::PAUSED));
    handle.resume().unwrap();
    let (resumed, _) = wait_for_alert(&session, TIMEOUT, |a| {
        matches!(a.kind, AlertKind::TorrentResumed)
    });
    assert!(resumed);

    // Save resume data, then remove the torrent.
    handle
        .save_resume_data(ResumeDataFlags::SAVE_INFO_DICT)
        .unwrap();
    let mut resume = None;
    let (got, _) = wait_for_alert(&session, TIMEOUT, |a| {
        if let AlertKind::SaveResumeData { params } = &a.kind {
            resume = Some(params.write_resume_data().unwrap());
            true
        } else {
            false
        }
    });
    assert!(got, "no save_resume_data alert");
    let resume = resume.unwrap();
    assert!(!resume.is_empty());

    session.remove_torrent(&handle, RemoveFlags::NONE).unwrap();
    let (removed, _) = wait_for_alert(&session, TIMEOUT, |a| {
        matches!(a.kind, AlertKind::TorrentRemoved { .. })
    });
    assert!(removed);
    wait_until_invalid(&handle);
    assert!(matches!(
        handle.status(),
        Err(rlibtorrent::Error::InvalidHandle)
    ));
    assert!(session.torrents().is_empty());

    // Load the resume data back: the torrent returns as a seed without re-downloading.
    let mut p = AddTorrentParams::from_resume_data(&resume).unwrap();
    p.set_save_path(seed_dir.to_str().unwrap()).unwrap();
    let back = session.add_torrent(&p).unwrap();
    let (seeding, _) = wait_for_alert(&session, TIMEOUT, |a| {
        matches!(
            a.kind,
            AlertKind::StateChanged {
                state: TorrentState::Seeding,
                ..
            }
        ) || matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(seeding);
    assert!(back.status().unwrap().is_seeding);
    assert_eq!(session.torrents().len(), 1);
    // Session stops when dropped; the test ends without hanging.
}
