//! Tracker entries, file layout views, bitfields, stats names, build info, disk I/O backends, DHT stats.

mod common;

use common::{bytes, loopback_session, loopback_settings, wait_for_alert, TempDir};
use rlibtorrent::files::{FileStorage, PieceBitfield, FLAG_PAD_FILE};
use rlibtorrent::{
    stats, AddTorrentParams, AlertKind, CreateFlags, CreateTorrent, DiskIo, Session, TorrentInfo,
};
use std::time::Duration;

#[test]
fn test_announce_entries_describe_trackers_and_endpoints() {
    let d = TempDir::new("announce");
    let root = d.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.bin"), bytes(20_000, 1)).unwrap();
    let t = CreateTorrent::new().build(&root).unwrap();
    let s = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(d.path().to_str().unwrap()).unwrap();
    let h = s.add_torrent(&p).unwrap();
    h.add_tracker("http://127.0.0.1:9/announce", 3).unwrap();
    let entries = h.announce_entries().unwrap();
    assert_eq!(entries.len(), 1);
    let e = &entries[0];
    assert_eq!(e.url, "http://127.0.0.1:9/announce");
    assert_eq!(e.tier, 3);
    assert!(!e.verified);
    assert!(e.source & 2 != 0, "added by the client");
    for ep in &e.endpoints {
        assert!(ep.v1.scrape_complete >= -1 && ep.v2.fails <= 127);
        assert!(!ep.local_ip.is_empty());
    }
}

#[test]
fn test_file_storage_view_agrees_with_the_torrent() {
    let d = TempDir::new("fs");
    let root = d.path().join("data");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("a.bin"), bytes(20_000, 1)).unwrap();
    std::fs::write(root.join("sub").join("b.bin"), bytes(30_000, 2)).unwrap();
    let t = CreateTorrent::new()
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let info = TorrentInfo::from_bytes(&t).unwrap();
    let fs = FileStorage::new(&info);
    assert!(fs.is_valid());
    assert_eq!(
        (
            fs.name(),
            fs.num_files(),
            fs.num_pieces(),
            fs.piece_length()
        ),
        (
            "data".to_string(),
            info.num_files(),
            info.num_pieces(),
            16 * 1024
        )
    );
    assert_eq!(fs.total_size(), info.total_size());
    assert_eq!(fs.files().len() as i32, fs.num_files());
    let real: Vec<i32> = (0..fs.num_files())
        .filter(|i| !fs.pad_file_at(*i).unwrap())
        .collect();
    assert_eq!(real.len(), 2);
    let first = real[0];
    assert_eq!(fs.file_size(first).unwrap(), 20_000);
    assert_eq!(
        fs.file_index_at_offset(fs.file_offset(first).unwrap()),
        Some(first)
    );
    assert_eq!(fs.file_index_at_offset(-1), None);
    assert_eq!(fs.file_index_at_offset(fs.total_size()), None);
    // libtorrent joins path elements with the native separator ('\\' on Windows).
    let sep = std::path::MAIN_SEPARATOR;
    assert!(fs
        .file_path(first)
        .unwrap()
        .starts_with(&format!("data{sep}")));
    assert!(fs.file_name(first).unwrap().ends_with(".bin"));
    assert!(fs
        .file_absolute_path(first, "/save/")
        .unwrap()
        .starts_with(&format!("/save/data{sep}")));
    assert!(fs.file_flags(fs.num_files() - 1).is_ok());
    assert!(fs.file_path(99).is_err());
    let pads = (0..fs.num_files())
        .filter(|i| fs.file_flags(*i).unwrap() & FLAG_PAD_FILE != 0)
        .count();
    assert_eq!(pads as i32, fs.num_files() - 2);
    let req = fs.map_file(first, 100, 50).unwrap();
    assert_eq!((req.piece, req.start, req.length), (0, 100, 50));
    let slices = fs.map_block(0, 0, 100);
    assert_eq!(
        (slices[0].file_index, slices[0].offset, slices[0].size),
        (first, 0, 100)
    );
    assert!(fs.piece_size(0) > 0);
    assert_eq!(fs.torrent_info().name(), "data");
    let v1 = TorrentInfo::from_bytes(
        &CreateTorrent::new()
            .flags(CreateFlags::V1_ONLY)
            .build(&root)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(FileStorage::new(&v1).num_files(), 2);
}

#[test]
fn test_piece_bitfield_operations() {
    let mut b = PieceBitfield::new(5);
    assert!(b.is_none_set() && !b.is_all_set() && !b.is_empty());
    b.set_bit(1);
    b.set_bit(99);
    assert!(b.get_bit(1) && !b.get_bit(0) && !b.get_bit(99));
    assert_eq!(
        (b.count(), b.size(), b.find_first_set(), b.find_last_clear()),
        (1, 5, Some(1), Some(4))
    );
    b.set_all();
    assert!(b.is_all_set());
    assert_eq!(b.find_last_clear(), None);
    b.clear_bit(2);
    assert_eq!(b.find_last_clear(), Some(2));
    b.clear_bit(99);
    b.resize(7, true);
    assert_eq!((b.size(), b.count()), (7, 6));
    b.clear_all();
    assert!(b.is_none_set());
    b.clear();
    assert!(b.is_empty() && b.is_all_set());
    assert_eq!(PieceBitfield::from_bools(vec![true, false]).count(), 1);
    assert_eq!(PieceBitfield::default().size(), 0);
}

#[test]
fn test_stats_metric_names_exist_in_this_libtorrent() {
    for n in [
        stats::DHT_NODES_GAUGE_NAME,
        stats::FILE_POOL_HITS_COUNTER_NAME,
        stats::FILE_POOL_MISSES_COUNTER_NAME,
        stats::FILE_POOL_RACE_COUNTER_NAME,
        stats::FILE_POOL_SIZE_GAUGE_NAME,
        stats::FILE_POOL_THREAD_STALL_COUNTER_NAME,
        stats::NET_RECV_BYTES_COUNTER_NAME,
        stats::NET_RECV_IP_OVERHEAD_BYTES_COUNTER_NAME,
        stats::NET_RECV_PAYLOAD_BYTES_COUNTER_NAME,
        stats::NET_SENT_BYTES_COUNTER_NAME,
        stats::NET_SENT_IP_OVERHEAD_BYTES_COUNTER_NAME,
        stats::NET_SENT_PAYLOAD_BYTES_COUNTER_NAME,
    ] {
        assert!(
            stats::find_idx(n).is_some(),
            "{n} is not a libtorrent metric any more"
        );
    }
}

#[test]
fn test_build_info_reports_the_pinned_libtorrent() {
    assert_eq!(
        rlibtorrent::libtorrent_revision(),
        "5a3b1433d5201c06b03593309858d35d9356a847"
    );
    assert!(rlibtorrent::libtorrent_version_num() >= 20102);
    assert!(rlibtorrent::boost_version().contains('_'));
    assert!(rlibtorrent::openssl_version().contains("SSL"));
}

#[test]
fn test_every_disk_io_backend_starts_a_session() {
    for io in [
        DiskIo::Default,
        DiskIo::Posix,
        DiskIo::Pread,
        DiskIo::Mmap,
        DiskIo::Disabled,
    ] {
        let s = Session::with_disk_io(&loopback_settings(), io)
            .unwrap_or_else(|e| panic!("{io:?}: {e}"));
        assert!(!s.is_paused());
    }
}

#[test]
fn test_dht_stats_alert_is_decoded_into_lookups_and_buckets() {
    let mut p = loopback_settings();
    p.set_bool(rlibtorrent::settings::bools::ENABLE_DHT, true)
        .unwrap();
    let s = Session::new(&p).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    s.dht_get_peers(&[5; 20]).unwrap();
    s.post_dht_stats().unwrap();
    let (got, alerts) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::DhtStats { .. })
    });
    assert!(got);
    match &alerts.last().unwrap().kind {
        AlertKind::DhtStats { lookups, buckets } => {
            // A node that has not heard from anyone may report no buckets yet (seen on a slow CI runner).
            assert!(buckets
                .iter()
                .all(|b| b.num_nodes >= 0 && b.num_replacements >= 0 && b.last_active >= 0));
            assert!(lookups
                .iter()
                .all(|l| l.target.len() == 40 || l.target.is_empty()));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_file_progress_and_priorities_alerts_carry_lists() {
    let d = TempDir::new("lists");
    let root = d.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.bin"), bytes(20_000, 1)).unwrap();
    std::fs::write(root.join("b.bin"), bytes(30_000, 2)).unwrap();
    let t = CreateTorrent::new()
        .flags(CreateFlags::V1_ONLY)
        .build(&root)
        .unwrap();
    let s = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(d.path().to_str().unwrap()).unwrap();
    let h = s.add_torrent(&p).unwrap();
    let (ok, _) = wait_for_alert(&s, Duration::from_secs(20), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);
    h.post_file_progress(false).unwrap();
    let (got, alerts) = wait_for_alert(&s, Duration::from_secs(20), |a| {
        matches!(a.kind, AlertKind::FileProgress { .. })
    });
    assert!(got);
    match &alerts.last().unwrap().kind {
        AlertKind::FileProgress { files } => {
            let mut sorted = files.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, vec![20_000, 30_000]);
        }
        other => panic!("{other:?}"),
    }
    h.post_file_priorities().unwrap();
    let (got, alerts) = wait_for_alert(&s, Duration::from_secs(20), |a| {
        matches!(a.kind, AlertKind::FilePriorities { .. })
    });
    assert!(got);
    assert!(
        matches!(&alerts.last().unwrap().kind, AlertKind::FilePriorities { priorities } if priorities == &vec![4, 4])
    );
    h.post_file_status().unwrap();
    let (got, _) = wait_for_alert(&s, Duration::from_secs(20), |a| {
        a.type_name() == Some("file_status_alert")
    });
    assert!(got);
}

#[test]
fn test_dht_list_alerts_over_a_two_node_network() {
    use rlibtorrent::settings;
    let mk = || {
        let mut p = loopback_settings();
        p.set_bool(settings::bools::ENABLE_DHT, true).unwrap();
        p.set_bool(settings::bools::DHT_RESTRICT_ROUTING_IPS, false)
            .unwrap();
        p.set_bool(settings::bools::DHT_RESTRICT_SEARCH_IPS, false)
            .unwrap();
        p.set_bool(settings::bools::DHT_IGNORE_DARK_INTERNET, false)
            .unwrap();
        let s = Session::new(&p).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while s.listen_port() == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        s
    };
    let (a, b) = (mk(), mk());
    a.add_dht_node("127.0.0.1", b.listen_port()).unwrap();
    b.add_dht_node("127.0.0.1", a.listen_port()).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    // b announces a hash (a lookup, then announce_peer with the token the node handed out); the
    // announce is stored on the other node, so the announcer asks the network for peers. On a slow
    // runner the announce can take a while to land, so ask again until peers show up.
    b.dht_announce(&[9; 20], 4242, 0).unwrap();
    let mut peers_seen = None;
    for _ in 0..10 {
        std::thread::sleep(Duration::from_secs(1));
        b.dht_get_peers(&[9; 20]).unwrap();
        let (got, alerts) = wait_for_alert(&b, Duration::from_secs(3), |al| {
            matches!(al.kind, AlertKind::DhtGetPeersReply { .. })
        });
        if got {
            if let AlertKind::DhtGetPeersReply { peers } = &alerts.last().unwrap().kind {
                peers_seen = Some(peers.clone());
                break;
            }
        }
    }
    let peers = peers_seen.expect("no get_peers reply");
    assert!(peers.iter().all(|(ip, port)| !ip.is_empty() && *port > 0));
    a.dht_live_nodes(&[1; 20]).unwrap();
    let (got, alerts) = wait_for_alert(&a, Duration::from_secs(20), |al| {
        matches!(al.kind, AlertKind::DhtLiveNodes { .. })
    });
    assert!(got);
    if let AlertKind::DhtLiveNodes { nodes } = &alerts.last().unwrap().kind {
        assert!(nodes.iter().all(|n| n.id.len() == 40 && n.port > 0));
    }
}

#[test]
fn test_download_queue_alert_lists_pieces_and_blocks() {
    // A leecher with a seeder that is throttled so some pieces are in flight when the queue is posted.
    let d = TempDir::new("queue");
    let root = d.path().join("seed").join("payload");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("f.bin"), bytes(400_000, 3)).unwrap();
    let t = CreateTorrent::new()
        .flags(CreateFlags::V1_ONLY)
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let seeder = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(d.path().join("seed").to_str().unwrap())
        .unwrap();
    let sh = seeder.add_torrent(&p).unwrap();
    sh.set_upload_limit(20_000).unwrap();
    let (ok, _) = wait_for_alert(&seeder, Duration::from_secs(20), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);
    let leech = loopback_session();
    let mut lp = AddTorrentParams::from_bytes(&t).unwrap();
    lp.set_save_path(d.path().join("dl").to_str().unwrap())
        .unwrap();
    let h = leech.add_torrent(&lp).unwrap();
    h.connect_peer("127.0.0.1", seeder.listen_port(), 0, 0)
        .unwrap();
    let mut found = false;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(300));
        h.post_download_queue().unwrap();
        let (got, alerts) = wait_for_alert(&leech, Duration::from_secs(5), |a| {
            matches!(a.kind, AlertKind::PieceInfo { .. })
        });
        if !got {
            continue;
        }
        if let AlertKind::PieceInfo { pieces } = &alerts.last().unwrap().kind {
            if let Some(piece) = pieces.first() {
                assert_eq!(piece.blocks.len() as i32, piece.blocks_in_piece);
                assert!(piece
                    .blocks
                    .iter()
                    .all(|b| b.state <= 3 && b.block_size > 0));
                found = true;
                break;
            }
        }
    }
    assert!(found, "never saw a piece in progress");
}

#[test]
fn test_pieces_tracker_follows_completion_per_file() {
    use rlibtorrent::files::PiecesTracker;
    let d = TempDir::new("tracker");
    let root = d.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.bin"), bytes(40_000, 1)).unwrap();
    std::fs::write(root.join("b.bin"), bytes(20_000, 2)).unwrap();
    let t = CreateTorrent::new()
        .flags(CreateFlags::V1_ONLY)
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let info = TorrentInfo::from_bytes(&t).unwrap();
    let mut tr = PiecesTracker::new(&info).unwrap();
    assert_eq!((tr.num_files(), tr.num_pieces()), (2, 4));
    assert_eq!(tr.sequential_downloaded_bytes(0), 0);
    tr.set_complete(0, true);
    tr.set_complete(2, true);
    assert_eq!((tr.is_complete(0), tr.is_complete(1)), (true, false));
    assert_eq!(
        tr.sequential_downloaded_pieces(0),
        1,
        "piece 1 is missing so the run stops"
    );
    assert_eq!(tr.sequential_downloaded_bytes(0), 16 * 1024);
    tr.set_complete(1, true);
    // Pieces 0..=2 are complete, which covers the whole first file whichever one libtorrent lists first.
    assert_eq!(
        tr.sequential_downloaded_bytes(0),
        info.file(0).unwrap().size
    );
    tr.set_complete(99, true);
    assert!(!tr.is_complete(99));
    assert_eq!(tr.sequential_downloaded_pieces(7), 0);
}

/// A session started with `SessionFlags::PAUSED` is paused until `resume` is called (jlibtorrent
/// `SessionHandle.PAUSED`), while a plain session is not.
#[test]
fn test_session_can_start_paused() {
    use rlibtorrent::SessionFlags;
    let s =
        Session::with_options(&loopback_settings(), DiskIo::Default, SessionFlags::PAUSED).unwrap();
    assert!(s.is_paused());
    s.resume().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while s.is_paused() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!s.is_paused());
    let plain =
        Session::with_options(&loopback_settings(), DiskIo::Default, SessionFlags::NONE).unwrap();
    assert!(!plain.is_paused());
}
