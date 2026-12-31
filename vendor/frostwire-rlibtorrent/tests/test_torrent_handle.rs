//! TorrentHandle operations on a live seeding torrent, plus Session accessors.

mod common;

use common::{bytes, loopback_session, wait_for_alert, wait_until_invalid, TempDir};
use rlibtorrent::{
    AddTorrentParams, AlertKind, CreateTorrent, Error, InfoHash, RemoveFlags, StatusFlags,
    TorrentFlags, TorrentState, Tracker,
};
use std::time::Duration;

fn setup() -> (
    TempDir,
    rlibtorrent::Session,
    rlibtorrent::TorrentHandle,
    Vec<u8>,
) {
    let dir = TempDir::new("handle");
    let root = dir.path().join("payload");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.bin"), bytes(100_000, 3)).unwrap();
    std::fs::write(root.join("b.bin"), bytes(60_000, 4)).unwrap();
    let t = CreateTorrent::new()
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let session = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(dir.path().to_str().unwrap()).unwrap();
    let h = session.add_torrent(&p).unwrap();
    let (ok, _) = wait_for_alert(&session, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);
    (dir, session, h, t)
}

#[test]
fn test_status_reports_a_complete_seed() {
    let (_d, _s, h, _t) = setup();
    let st = h.status().unwrap();
    assert_eq!(st.state, TorrentState::Seeding);
    assert_eq!(st.total_wanted, 160_000);
    assert_eq!(st.num_pieces, 11);
    assert!(st.has_metadata && st.is_finished);
    let cheap = h.status_with(StatusFlags::NONE).unwrap();
    assert!(cheap.name.is_empty(), "name is only filled when asked for");
    assert_eq!(
        h.status_with(StatusFlags::QUERY_NAME).unwrap().name,
        st.name
    );
    assert!(h.have_piece(0).unwrap());
    assert!(!h.have_piece(999).unwrap());
    assert_eq!(h.info_hash().unwrap(), st.info_hash);
    assert_eq!(h.torrent_info().unwrap().unwrap().num_files(), 4);
}

#[test]
fn test_limits_flags_priorities_and_queue() {
    let (_d, _s, h, _t) = setup();
    h.set_upload_limit(50_000).unwrap();
    h.set_download_limit(60_000).unwrap();
    assert_eq!(h.upload_limit().unwrap(), 50_000);
    assert_eq!(h.download_limit().unwrap(), 60_000);
    h.set_max_connections(7).unwrap();
    h.set_max_uploads(3).unwrap();
    assert_eq!(h.max_connections().unwrap(), 7);
    assert_eq!(h.max_uploads().unwrap(), 3);
    h.set_flags(TorrentFlags::SEQUENTIAL_DOWNLOAD).unwrap();
    assert!(h
        .flags()
        .unwrap()
        .contains(TorrentFlags::SEQUENTIAL_DOWNLOAD));
    h.unset_flags(TorrentFlags::SEQUENTIAL_DOWNLOAD).unwrap();
    assert!(!h
        .flags()
        .unwrap()
        .contains(TorrentFlags::SEQUENTIAL_DOWNLOAD));
    // The hybrid torrent has pad files between the real ones: four entries.
    h.prioritize_files(&[4, 0, 4, 0]).unwrap();
    // A finished torrent keeps every file at normal priority; the call must still succeed.
    assert_eq!(h.file_priorities().unwrap().len(), 4);
    h.set_piece_priority(0, 7).unwrap();
    // Seeds ignore piece priorities; the call must succeed and read back a valid priority.
    assert!(h.piece_priority(0).unwrap() <= 7);
    let pos = h.queue_position().unwrap();
    h.queue_position_top().unwrap();
    h.queue_position_bottom().unwrap();
    h.queue_position_up().unwrap();
    h.queue_position_down().unwrap();
    assert!(pos >= -1);
}

#[test]
fn test_trackers_and_web_seeds() {
    let (_d, _s, h, _t) = setup();
    h.add_tracker("http://tracker.invalid/announce", 0).unwrap();
    assert_eq!(h.trackers().unwrap().len(), 1);
    h.replace_trackers(&[Tracker {
        url: "http://b.invalid/a".into(),
        tier: 2,
    }])
    .unwrap();
    let t = h.trackers().unwrap();
    assert_eq!((t[0].url.as_str(), t[0].tier), ("http://b.invalid/a", 2));
    h.add_url_seed("http://seed.invalid/").unwrap();
    h.remove_url_seed("http://seed.invalid/").unwrap();
}

#[test]
fn test_actions_post_alerts_and_progress_is_complete() {
    let (_d, s, h, _t) = setup();
    h.force_recheck().unwrap();
    let (ok, _) = wait_for_alert(&s, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);
    h.post_status(StatusFlags::ALL).unwrap();
    h.post_peer_info().unwrap();
    let (got, _) = wait_for_alert(&s, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::PeerInfoList { .. })
    });
    assert!(got);
    s.post_torrent_updates(StatusFlags::ALL).unwrap();
    s.post_session_stats().unwrap();
    let (stats, _) = wait_for_alert(
        &s,
        Duration::from_secs(30),
        |a| matches!(&a.kind, AlertKind::SessionStats { counters } if !counters.is_empty()),
    );
    assert!(stats);
    assert_eq!(
        h.file_progress(false).unwrap(),
        vec![100_000, 14_688, 60_000, 5_536]
    );
    h.read_piece(0).unwrap();
    let (rp, alerts) = wait_for_alert(&s, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::ReadPiece { .. })
    });
    assert!(rp);
    if let Some(AlertKind::ReadPiece { data, .. }) = alerts.last().map(|a| &a.kind) {
        assert_eq!(data.len(), 16 * 1024);
    }
    h.force_reannounce(0, -1).unwrap();
    h.force_dht_announce().unwrap();
    h.flush_cache().unwrap();
    h.clear_error().unwrap();
    assert!(h.need_save_resume_data().is_ok());
}

#[test]
fn test_session_lookup_state_and_settings() {
    let (_d, s, h, t) = setup();
    assert_eq!(s.torrents().len(), 1);
    assert_eq!(s.find_torrent(h.info_hash().unwrap()).unwrap(), h);
    assert!(s.find_torrent(InfoHash::from_v1([9; 20])).is_none());
    assert!(!s.is_dht_running());
    s.pause().unwrap();
    assert!(s.is_paused());
    s.resume().unwrap();
    assert!(!s.is_paused());
    assert_eq!(s.ssl_listen_port(), 0);
    let mut pack = s.settings().unwrap();
    pack.set_int(rlibtorrent::settings::ints::UPLOAD_RATE_LIMIT, 12345)
        .unwrap();
    s.apply_settings(&pack).unwrap();
    assert_eq!(
        s.settings()
            .unwrap()
            .get_int(rlibtorrent::settings::ints::UPLOAD_RATE_LIMIT)
            .unwrap(),
        12345
    );
    let state = s.save_state().unwrap();
    let s2 = rlibtorrent::Session::from_state(&state, Some(&common::loopback_settings())).unwrap();
    assert!(s2.torrents().is_empty());
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path("/tmp").unwrap();
    s2.async_add_torrent(&p).unwrap();
    let (added, _) = wait_for_alert(&s2, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::AddTorrent { .. })
    });
    assert!(added);
    assert!(format!("{s:?}").contains("Session"));
}

#[test]
fn test_removed_torrent_handles_fail_cleanly_and_threads_can_share_handles() {
    let (_d, s, h, _t) = setup();
    let h2 = h.clone();
    let worker = std::thread::spawn(move || h2.status().map(|st| st.num_pieces));
    assert_eq!(worker.join().unwrap().unwrap(), 11);
    s.remove_torrent(&h, RemoveFlags::NONE).unwrap();
    let (gone, _) = wait_for_alert(&s, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::TorrentRemoved { .. })
    });
    assert!(gone);
    wait_until_invalid(&h);
    assert!(matches!(h.pause(), Err(Error::InvalidHandle)));
    assert!(matches!(h.trackers(), Err(Error::InvalidHandle)));
    assert!(matches!(h.info_hash(), Err(Error::InvalidHandle)));
    assert!(!format!("{h:?}").is_empty());
}

/// `torrent_file_with_hashes` returns metadata with the same identity as `torrent_info`, rebuilt with the
/// trackers and web seeds the live torrent holds (jlibtorrent `torrentFileWithHashes`).
#[test]
fn test_torrent_file_with_hashes_matches_the_torrent() {
    let (_d, _s, h, _t) = setup();
    h.add_tracker("http://tracker.invalid/announce", 0).unwrap();
    h.add_url_seed("http://seed.invalid/files/").unwrap();
    let plain = h.torrent_info().unwrap().unwrap();
    let with = h.torrent_file_with_hashes().unwrap().unwrap();
    assert_eq!(with.info_hash(), plain.info_hash());
    assert_eq!(with.name(), plain.name());
    assert_eq!(with.trackers().len(), 1);
    assert_eq!(with.web_seeds().len(), 1);
}

/// The peer networks chosen in the params are kept by the torrent (jlibtorrent `peerNetworks()`), appear in
/// its flags, and a `.i2p` tracker marks it as an I2P torrent.
#[test]
fn test_peer_networks_and_i2p_flag_follow_the_params() {
    use rlibtorrent::PeerNetworks;
    let (dir, session, plain, t) = setup();
    assert_eq!(plain.peer_networks(), PeerNetworks::Auto);
    assert!(!plain.is_i2p_torrent());
    assert!(!plain.has_flag(TorrentFlags::PAUSED));
    // A second session so the same payload can be added again with other options.
    drop(session);
    let session = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(dir.path().to_str().unwrap()).unwrap();
    p.set_peer_networks(PeerNetworks::I2pOnly);
    p.add_tracker("http://tracker.example.i2p/announce", 0)
        .unwrap();
    let h = session.add_torrent(&p).unwrap();
    assert_eq!(h.peer_networks(), PeerNetworks::I2pOnly);
    assert!(h.has_flag(TorrentFlags::ALLOW_I2P_PEERS));
    assert!(!h.has_flag(TorrentFlags::ALLOW_CLEARNET_PEERS));
    assert!(h.is_i2p_torrent(), "a .i2p tracker sets the flag on add");
    // The choice is saved with the resume data and applied again when read back.
    h.save_resume_data(rlibtorrent::ResumeDataFlags::NONE)
        .unwrap();
    let (ok, alerts) = wait_for_alert(&session, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::SaveResumeData { .. })
    });
    assert!(ok, "{} alerts, none with resume data", alerts.len());
    let AlertKind::SaveResumeData { params, .. } = &alerts.last().unwrap().kind else {
        unreachable!()
    };
    let again = AddTorrentParams::from_resume_data(&params.write_resume_data().unwrap()).unwrap();
    assert_eq!(again.peer_networks(), PeerNetworks::I2pOnly);
}

/// Handle identity: equal handles share an id and hash, an invalid handle has id 0, and a set of handles
/// deduplicates clones (jlibtorrent `equals`, `hashCode`, `id`).
#[test]
fn test_handle_identity_id_and_hash_agree() {
    let (_d, _s, h, _t) = setup();
    let copy = h.clone();
    assert_eq!(h, copy);
    assert_eq!(h.id(), copy.id());
    assert_ne!(h.id(), 0);
    let set: std::collections::HashSet<_> = [h.clone(), copy].into_iter().collect();
    assert_eq!(set.len(), 1);
    assert_eq!(h.info_hash().unwrap(), h.info_hash().unwrap());
}
