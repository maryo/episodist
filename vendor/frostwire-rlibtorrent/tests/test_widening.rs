//! The second wave of API: torrent builder options, status bitfields, piece/file priorities, params,
//! file mapping, settings clearing, save-state flags, piece availability.

mod common;

use common::{bytes, loopback_session, loopback_settings, wait_for_alert, TempDir};
use rlibtorrent::{
    settings, AddTorrentParams, AlertKind, CreateFlags, CreateTorrent, SaveStateFlags, Session,
    SettingsPack, Sha1Hash, StatusFlags, TorrentInfo,
};
use std::time::Duration;

fn dir_with(files: &[(&str, usize)]) -> (TempDir, std::path::PathBuf) {
    let d = TempDir::new("wide");
    let root = d.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    for (i, (name, len)) in files.iter().enumerate() {
        std::fs::write(root.join(name), bytes(*len, i as u64 + 1)).unwrap();
    }
    (d, root)
}

#[test]
fn test_builder_options_end_up_in_the_torrent() {
    let (_d, root) = dir_with(&[("a.bin", 40_000)]);
    let b = CreateTorrent::new()
        .piece_size(16 * 1024)
        .flags(CreateFlags::V1_ONLY)
        .tracker("http://t1.invalid/a")
        .tracker_in_tier("http://t2.invalid/a", 5)
        .web_seed("http://seed.invalid/")
        .node("router.invalid", 6881)
        .collection("my collection")
        .similar_torrent(Sha1Hash([9; 20]))
        .comment("c")
        .creator("me")
        .creation_date(1_700_000_000)
        .private(false);
    assert_eq!(b.get_piece_size(), 16 * 1024);
    assert_eq!(b.trackers().len(), 2);
    assert_eq!(b.web_seeds().len(), 1);
    assert_eq!(b.nodes(), &[("router.invalid".to_string(), 6881)]);
    assert_eq!(b.collections(), &["my collection".to_string()]);
    assert_eq!(b.similar_torrents().len(), 1);
    assert_eq!(
        (b.get_comment(), b.get_creator(), b.is_private()),
        (Some("c"), Some("me"), false)
    );
    let mut seen = Vec::new();
    let bytes = b
        .build_with_progress(&root, |p, n| seen.push((p, n)))
        .unwrap();
    assert_eq!(seen.len(), 3);
    assert!(seen.iter().all(|(_, n)| *n == 3));
    let info = TorrentInfo::from_bytes(&bytes).unwrap();
    assert_eq!(info.creation_date(), 1_700_000_000);
    assert_eq!(info.num_files(), 1, "v1 only: no pad files");
    assert!(info.info_hash().v2().is_none());
    assert_eq!(info.nodes(), vec![("router.invalid".to_string(), 6881)]);
    assert_eq!(info.trackers().len(), 2);
    assert_eq!(info.make_magnet_uri().matches("tr=").count(), 2);
    assert_eq!(
        TorrentInfo::from_bytes(&info.to_torrent_bytes())
            .unwrap()
            .info_hash(),
        info.info_hash()
    );
}

#[test]
fn test_v2_only_and_private_torrents() {
    let (_d, root) = dir_with(&[("a.bin", 40_000)]);
    let info = TorrentInfo::from_bytes(
        &CreateTorrent::new()
            .flags(CreateFlags::V2_ONLY)
            .private(true)
            .build(&root)
            .unwrap(),
    )
    .unwrap();
    assert!(info.info_hash().v1().is_none() && info.info_hash().v2().is_some());
    assert!(info.is_private());
}

#[test]
fn test_file_and_block_mapping_and_piece_sizes() {
    let (_d, root) = dir_with(&[("a.bin", 20_000), ("b.bin", 20_000)]);
    let t = CreateTorrent::new()
        .flags(CreateFlags::V1_ONLY)
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let info = TorrentInfo::from_bytes(&t).unwrap();
    let slices = info.map_block(1, 0, 16 * 1024);
    assert_eq!(
        slices.iter().map(|s| i64::from(s.2)).sum::<i64>(),
        16 * 1024
    );
    let (piece, start, len) = info.map_file(1, 0, 100).unwrap();
    assert_eq!((piece, start, len), (1, 20_000 - 16 * 1024, 100));
    assert!(info.map_file(9, 0, 1).is_err());
    assert_eq!(info.piece_size_for_req(0), 16 * 1024);
}

#[test]
fn test_status_bitfields_priorities_and_availability_on_a_seed() {
    let (d, root) = dir_with(&[("a.bin", 50_000), ("b.bin", 50_000)]);
    let t = CreateTorrent::new()
        .flags(CreateFlags::V1_ONLY)
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let s = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(d.path().to_str().unwrap()).unwrap();
    let h = s.add_torrent(&p).unwrap();
    let (ok, _) = wait_for_alert(&s, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);

    let st = h
        .status_with(StatusFlags::QUERY_PIECES | StatusFlags::QUERY_VERIFIED_PIECES)
        .unwrap();
    assert_eq!(st.pieces.len(), 7);
    assert!(st.pieces.iter().all(|b| *b));
    assert!(h.status_with(StatusFlags::NONE).unwrap().pieces.is_empty());
    assert_eq!(st.storage_mode, 1, "sparse is the default");

    assert_eq!(h.file_priority(0).unwrap(), 4);
    assert_eq!(h.piece_priorities().unwrap().len(), 7);
    h.prioritize_pieces(&[4; 7]).unwrap();
    h.set_queue_position(0).unwrap();
    assert!(h.in_session());
    assert!(h.url_seeds().unwrap().is_empty());
    h.add_url_seed("http://seed.invalid/x").unwrap();
    assert_eq!(
        h.url_seeds().unwrap(),
        vec!["http://seed.invalid/x".to_string()]
    );

    h.post_piece_availability().unwrap();
    let (got, alerts) = wait_for_alert(&s, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::PieceAvailability { .. })
    });
    assert!(got);
    if let AlertKind::PieceAvailability { availability } = &alerts.last().unwrap().kind {
        assert!(
            availability.is_empty() || availability.len() == 7,
            "empty when no peer is connected"
        );
    }
    h.post_download_queue().unwrap();
}

#[test]
fn test_params_extras_round_trip() {
    let mut p = AddTorrentParams::new();
    p.add_dht_node("router.invalid", 6881).unwrap();
    p.set_tracker_id("tid")
        .unwrap()
        .set_storage_mode(1)
        .set_piece_priorities(&[1, 2, 3]);
    assert_eq!(p.dht_nodes(), vec![("router.invalid".to_string(), 6881)]);
    assert_eq!(p.tracker_id(), "tid");
    assert_eq!(p.storage_mode(), 1);
    assert!(p.version() > 0);
}

#[test]
fn test_settings_clear_and_save_state_flags() {
    let mut pack = SettingsPack::new();
    assert!(pack.has(settings::ints::UPLOAD_RATE_LIMIT).unwrap());
    pack.clear_setting(settings::ints::UPLOAD_RATE_LIMIT)
        .unwrap();
    assert!(!pack.has(settings::ints::UPLOAD_RATE_LIMIT).unwrap());
    assert!(pack.clear_setting("nope").is_err());
    pack.clear();
    assert!(!pack.has(settings::bools::ENABLE_DHT).unwrap());
    assert!(settings::DEFAULT_WEBTORRENT_STUN_SERVER.contains("stun"));

    let s = Session::new(&loopback_settings()).unwrap();
    let full = s.save_state().unwrap();
    let only_settings = s.save_state_with(SaveStateFlags::SAVE_SETTINGS).unwrap();
    assert!(!only_settings.is_empty() && only_settings.len() <= full.len());
}

/// `save_state_entry` decodes the same state `save_state` returns as bytes, and the entry has the settings.
#[test]
fn test_save_state_entry_matches_the_saved_bytes() {
    let s = common::loopback_session();
    let entry = s.save_state_entry().unwrap();
    assert_eq!(entry.encode(), s.save_state().unwrap());
    assert!(entry.get("settings").is_some());
}
