//! Parity tests covering SessionManager listeners, TorrentInfo ownership across removal/stop,
//! magnet fetches, session state persistence, DHT toggling, file removal/move/add_piece, and
//! per-torrent PeerNetworks enforcement over loopback.

mod common;

use common::{
    bytes, loopback_session, loopback_settings, wait_for_alert, wait_until_invalid, TempDir,
};
use rlibtorrent::{
    settings, AddTorrentParams, Alert, AlertKind, AlertListener, CreateFlags, CreateTorrent,
    PeerNetworks, RemoveFlags, ResumeDataFlags, Session, SessionManager, SettingsPack,
    TorrentFlags, TorrentInfo,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn make_single_file_torrent(dir: &TempDir, name: &str, data: &[u8]) -> Vec<u8> {
    let path = dir.path().join(name);
    std::fs::write(&path, data).unwrap();
    CreateTorrent::new()
        .piece_size(16384)
        .flags(CreateFlags::V1_ONLY)
        .build(&path)
        .unwrap()
}

/// `SessionManager` delivers alerts in listener registration order, `remove_listener` removes a
/// registered listener cleanly down to empty, and removing an unknown listener is a safe no-op.
#[test]
fn test_session_manager_listener_order_and_removal() {
    struct TagListener {
        tag: &'static str,
        log: Arc<Mutex<Vec<&'static str>>>,
    }
    impl AlertListener for TagListener {
        fn alert(&self, alert: &Alert) {
            if matches!(alert.kind, AlertKind::SessionStats { .. }) {
                self.log.lock().unwrap().push(self.tag);
            }
        }
    }

    let m = SessionManager::start(&loopback_settings()).unwrap();
    let log: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
    let a: Arc<dyn AlertListener> = Arc::new(TagListener {
        tag: "a",
        log: Arc::clone(&log),
    });
    let b: Arc<dyn AlertListener> = Arc::new(TagListener {
        tag: "b",
        log: Arc::clone(&log),
    });
    let unknown: Arc<dyn AlertListener> = Arc::new(TagListener {
        tag: "unknown",
        log: Arc::clone(&log),
    });

    // Register a, b, and a second copy of a: each SessionStats alert delivers ["a", "b", "a"].
    m.add_listener(Arc::clone(&a));
    m.add_listener(Arc::clone(&b));
    m.add_listener(Arc::clone(&a));
    // Removing an unregistered listener must be a no-op.
    m.remove_listener(&unknown);

    let wait_for_tail = |expected: &[&'static str]| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let _ = m.session().post_session_stats();
            std::thread::sleep(Duration::from_millis(40));
            let entries = log.lock().unwrap();
            if entries.len() >= expected.len()
                && entries[entries.len() - expected.len()..] == *expected
            {
                return;
            }
        }
        panic!(
            "timed out waiting for listener sequence {expected:?}; got {:?}",
            log.lock().unwrap()
        );
    };

    wait_for_tail(&["a", "b", "a"]);

    // Removing "a" once drops only the most recent registration -> ["a", "b"].
    m.remove_listener(&a);
    wait_for_tail(&["a", "b", "a", "b"]);

    // Removing "a" a second time leaves only "b".
    m.remove_listener(&a);
    wait_for_tail(&["b", "b", "b"]);

    // Remove "b" down to zero listeners: session keeps running cleanly.
    m.remove_listener(&b);
    let _ = m.session().post_session_stats();
    std::thread::sleep(Duration::from_millis(80));
    assert!(m.is_alerts_loop_alive());
}

/// `TorrentHandle::torrent_info()` owns its metadata: it stays valid and readable after the torrent
/// is removed, after the `Session` is dropped, and dropping one `TorrentInfo` leaves the live torrent
/// untouched (frostwire#1531).
#[test]
fn test_torrent_file_outlives_removal_session_drop_and_independent_drop() {
    let dir = TempDir::new("tinfo-lifetime");
    let raw = make_single_file_torrent(&dir, "life.bin", &bytes(20_000, 101));

    // 1. Outlives torrent removal + independent drop leaves session torrent intact.
    {
        let s = loopback_session();
        let mut params = AddTorrentParams::from_bytes(&raw).unwrap();
        params.set_save_path(&dir.path().to_string_lossy()).unwrap();
        let h = s.add_torrent(&params).unwrap();

        let first = h.torrent_info().unwrap().expect("metadata");
        let expected_name = first.name();
        let expected_size = first.total_size();
        drop(first);

        let held = h.torrent_info().unwrap().expect("metadata after drop");
        assert_eq!(held.name(), expected_name);

        s.remove_torrent(&h, RemoveFlags::NONE).unwrap();
        wait_until_invalid(&h);

        assert_eq!(held.name(), expected_name);
        assert_eq!(held.total_size(), expected_size);
        assert_eq!(held.num_files(), 1);
    }

    // 2. Outlives Session drop.
    let held_after_stop = {
        let s = loopback_session();
        let mut params = AddTorrentParams::from_bytes(&raw).unwrap();
        params.set_save_path(&dir.path().to_string_lossy()).unwrap();
        let h = s.add_torrent(&params).unwrap();
        h.torrent_info().unwrap().expect("metadata")
    };
    assert_eq!(held_after_stop.name(), "life.bin");
    assert_eq!(held_after_stop.total_size(), 20_000);
}

/// A magnet torrent without metadata returns `Ok(None)` from `torrent_info()`, and
/// `set_ssl_certificate` is accepted on a valid handle.
#[test]
fn test_magnet_without_metadata_has_no_torrent_file_and_ssl_cert_accepted() {
    let dir = TempDir::new("magnet-edge");
    let s = loopback_session();
    let mut params = AddTorrentParams::from_magnet(
        "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
    )
    .unwrap();
    params.set_save_path(&dir.path().to_string_lossy()).unwrap();
    let h = s.add_torrent(&params).unwrap();
    assert!(h.torrent_info().unwrap().is_none());

    // Calling set_ssl_certificate on a non-SSL torrent is accepted without crashing.
    let _ = h.set_ssl_certificate("", "", "", "");
    assert!(h.is_valid());
}

/// `SessionManager::fetch_magnet` times out cleanly on an unknown magnet with no peers and returns
/// the `.torrent` bytes immediately for a torrent already present in the session.
#[test]
fn test_fetch_magnet_unknown_timeout_and_already_added_returns_torrent_file() {
    let dir = TempDir::new("fetch-magnet-edge");
    let m = SessionManager::start(&loopback_settings()).unwrap();

    // Unknown magnet with no peers times out cleanly without crashing.
    let unknown = m.fetch_magnet(
        "magnet:?xt=urn:btih:fedcba9876543210fedcba9876543210fedcba98",
        Duration::from_millis(300),
        &[],
    );
    assert!(unknown.is_err());

    // Already-added torrent returns its torrent bytes via fetch_magnet.
    let raw = make_single_file_torrent(&dir, "already.bin", &bytes(18_000, 102));
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    let magnet = info.make_magnet_uri();
    let params = AddTorrentParams::from_bytes(&raw).unwrap();
    let _h = m.download(&params, dir.path()).unwrap();

    let fetched = m
        .fetch_magnet(&magnet, Duration::from_secs(5), &[])
        .expect("fetch_magnet for already-added torrent");
    let decoded = TorrentInfo::from_bytes(&fetched).unwrap();
    assert_eq!(decoded.info_hash(), info.info_hash());
}

/// Saving session state and restarting from it preserves settings, and `enable_dht` can be toggled
/// on and off on a live session.
#[test]
fn test_session_state_round_trip_keeps_settings_and_dht_toggles() {
    let mut cfg = loopback_settings();
    cfg.set_int(settings::ints::CONNECTIONS_LIMIT, 77).unwrap();
    let saved = {
        let s = Session::new(&cfg).unwrap();
        assert!(!s.is_dht_running());

        // Toggle DHT on then off dynamically.
        let mut on = SettingsPack::new();
        on.clear();
        on.set_bool(settings::bools::ENABLE_DHT, true).unwrap();
        s.apply_settings(&on).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !s.is_dht_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(s.is_dht_running());

        let mut off = SettingsPack::new();
        off.clear();
        off.set_bool(settings::bools::ENABLE_DHT, false).unwrap();
        s.apply_settings(&off).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while s.is_dht_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(!s.is_dht_running());

        s.save_state().unwrap()
    };

    let restored = Session::from_state(&saved, None).unwrap();
    assert_eq!(
        restored
            .settings()
            .unwrap()
            .get_int(settings::ints::CONNECTIONS_LIMIT)
            .unwrap(),
        77
    );
}

/// `Session::remove_torrent` keeps disk files when `RemoveFlags::NONE` is passed and deletes them
/// when `RemoveFlags::DELETE_FILES` is passed.
#[test]
fn test_remove_keeps_or_deletes_files() {
    let dir_keep = TempDir::new("remove-keep");
    let raw_keep = make_single_file_torrent(&dir_keep, "keep.bin", &bytes(16384, 103));
    let keep_file = dir_keep.path().join("keep.bin");

    let s = loopback_session();
    let mut p1 = AddTorrentParams::from_bytes(&raw_keep).unwrap();
    p1.set_save_path(&dir_keep.path().to_string_lossy())
        .unwrap();
    let h1 = s.add_torrent(&p1).unwrap();
    let (ok, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);
    s.remove_torrent(&h1, RemoveFlags::NONE).unwrap();
    wait_until_invalid(&h1);
    assert!(keep_file.exists(), "file must remain without DELETE_FILES");

    let dir_del = TempDir::new("remove-delete");
    let raw_del = make_single_file_torrent(&dir_del, "delete.bin", &bytes(16384, 104));
    let del_file = dir_del.path().join("delete.bin");
    let mut p2 = AddTorrentParams::from_bytes(&raw_del).unwrap();
    p2.set_save_path(&dir_del.path().to_string_lossy()).unwrap();
    let h2 = s.add_torrent(&p2).unwrap();
    let (ok, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);
    s.remove_torrent(&h2, RemoveFlags::DELETE_FILES).unwrap();
    let (deleted, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        a.type_name() == Some("torrent_deleted_alert")
    });
    assert!(deleted);
    assert!(!del_file.exists(), "file must be deleted with DELETE_FILES");
}

/// `TorrentHandle::move_storage` relocates a torrent's file into a new directory and posts
/// `StorageMoved`.
#[test]
fn test_move_storage_relocates_files() {
    let src_dir = TempDir::new("move-src");
    let dst_dir = TempDir::new("move-dst");
    let raw = make_single_file_torrent(&src_dir, "movable.bin", &bytes(16384, 105));

    let s = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&raw).unwrap();
    p.set_save_path(&src_dir.path().to_string_lossy()).unwrap();
    let h = s.add_torrent(&p).unwrap();
    let (checked, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(checked);

    h.move_storage(&dst_dir.path().to_string_lossy(), 0)
        .unwrap();
    let (moved, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::StorageMoved { .. })
    });
    assert!(moved);
    assert!(dst_dir.path().join("movable.bin").exists());
}

/// `TorrentHandle::add_piece` injects piece bytes from outside and completes a single-piece torrent.
#[test]
fn test_add_piece_from_outside_completes_torrent() {
    let src_dir = TempDir::new("add-piece-src");
    let dst_dir = TempDir::new("add-piece-dst");
    let payload = bytes(16384, 106);
    let raw = make_single_file_torrent(&src_dir, "injected.bin", &payload);

    let s = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&raw).unwrap();
    p.set_save_path(&dst_dir.path().to_string_lossy()).unwrap();
    let h = s.add_torrent(&p).unwrap();
    let (checked, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(checked);
    assert!(!h.have_piece(0).unwrap());

    h.add_piece(0, &payload, true).unwrap();
    let (finished, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentFinished)
    });
    assert!(finished);
    assert!(h.have_piece(0).unwrap());
}

/// Live torrent resume data preserves `PeerNetworks`, and `set_flags`/`unset_flags` cannot mutate
/// the peer-network policy after a torrent is added (arvidn/libtorrent#9259).
#[test]
fn test_peer_networks_live_resume_data_and_immutability() {
    let dir = TempDir::new("pn-resume");
    let raw = make_single_file_torrent(&dir, "pn.bin", &bytes(16384, 107));
    let s = loopback_session();

    for choice in [
        PeerNetworks::ClearnetOnly,
        PeerNetworks::I2pOnly,
        PeerNetworks::Mixed,
    ] {
        let mut p = AddTorrentParams::from_bytes(&raw).unwrap();
        p.set_save_path(&dir.path().to_string_lossy()).unwrap();
        p.set_peer_networks(choice);
        let h = s.add_torrent(&p).unwrap();
        assert_eq!(h.peer_networks(), choice);

        // Attempting to flip allow_i2p_peers / allow_clearnet_peers after add must not change policy.
        h.set_flags(TorrentFlags::ALLOW_I2P_PEERS | TorrentFlags::ALLOW_CLEARNET_PEERS)
            .unwrap();
        h.unset_flags(TorrentFlags::ALLOW_I2P_PEERS | TorrentFlags::ALLOW_CLEARNET_PEERS)
            .unwrap();
        assert_eq!(h.peer_networks(), choice);

        h.save_resume_data(ResumeDataFlags::NONE).unwrap();
        let (saved, alerts) = wait_for_alert(&s, Duration::from_secs(10), |a| {
            matches!(a.kind, AlertKind::SaveResumeData { .. })
        });
        assert!(saved);
        let saved_params = alerts
            .into_iter()
            .find_map(|a| match a.kind {
                AlertKind::SaveResumeData { params } => Some(params),
                _ => None,
            })
            .expect("resume data");
        assert_eq!(saved_params.peer_networks(), choice);
        let resume_bytes = saved_params.write_resume_data().unwrap();
        let parsed = AddTorrentParams::from_resume_data(&resume_bytes).unwrap();
        assert_eq!(parsed.peer_networks(), choice);

        s.remove_torrent(&h, RemoveFlags::NONE).unwrap();
        wait_until_invalid(&h);
    }
}

/// Over loopback clearnet: `ClearnetOnly` and `Mixed` torrents download cleanly, whereas `I2pOnly`
/// rejects clearnet peers even when `connect_peer` is called explicitly.
#[test]
fn test_peer_networks_clearnet_mixed_i2p_only_and_connect_peer_policy() {
    let seed_dir = TempDir::new("pn-seed");
    let payload = bytes(32768, 108);
    let raw = make_single_file_torrent(&seed_dir, "pn_xfer.bin", &payload);

    let seeder = loopback_session();
    let mut sp = AddTorrentParams::from_bytes(&raw).unwrap();
    sp.set_save_path(&seed_dir.path().to_string_lossy())
        .unwrap();
    let _sh = seeder.add_torrent(&sp).unwrap();
    let (ok, _) = wait_for_alert(&seeder, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);
    let seed_port = seeder.listen_port();

    for choice in [PeerNetworks::ClearnetOnly, PeerNetworks::Mixed] {
        let leech_dir = TempDir::new("pn-leech-ok");
        let leecher = loopback_session();
        let mut lp = AddTorrentParams::from_bytes(&raw).unwrap();
        lp.set_save_path(&leech_dir.path().to_string_lossy())
            .unwrap();
        lp.set_peer_networks(choice);
        let lh = leecher.add_torrent(&lp).unwrap();
        lh.connect_peer("127.0.0.1", seed_port, 0, 0).unwrap();
        let (done, _) = wait_for_alert(&leecher, Duration::from_secs(15), |a| {
            matches!(a.kind, AlertKind::TorrentFinished)
        });
        assert!(done, "{choice:?} should complete clearnet transfer");
    }

    // I2pOnly must refuse clearnet connections even with connect_peer.
    let i2p_dir = TempDir::new("pn-leech-i2p");
    let leecher = loopback_session();
    let mut lp = AddTorrentParams::from_bytes(&raw).unwrap();
    lp.set_save_path(&i2p_dir.path().to_string_lossy()).unwrap();
    lp.set_peer_networks(PeerNetworks::I2pOnly);
    let lh = leecher.add_torrent(&lp).unwrap();
    let _ = lh.connect_peer("127.0.0.1", seed_port, 0, 0);
    let (done, _) = wait_for_alert(&leecher, Duration::from_secs(2), |a| {
        matches!(a.kind, AlertKind::TorrentFinished)
    });
    assert!(!done, "I2pOnly must never download over clearnet");
}

/// An `.i2p` tracker torrent in `Auto` mode stays I2P-only unless `allow_i2p_mixed` is true, and
/// explicit `PeerNetworks` flags (`ClearnetOnly` / `I2pOnly`) win over both `is_i2p_torrent` and
/// `allow_i2p_mixed`.
#[test]
fn test_peer_networks_i2p_torrent_auto_and_explicit_override() {
    let seed_dir = TempDir::new("pn-i2p-seed");
    let payload = bytes(32768, 109);
    let file = seed_dir.path().join("i2p_auto.bin");
    std::fs::write(&file, &payload).unwrap();
    let raw = CreateTorrent::new()
        .piece_size(16384)
        .flags(CreateFlags::V1_ONLY)
        .tracker("http://example.i2p/announce")
        .build(&file)
        .unwrap();

    let mut seed_cfg = loopback_settings();
    seed_cfg
        .set_bool(settings::bools::ALLOW_I2P_MIXED, true)
        .unwrap();
    let seeder = Session::new(&seed_cfg).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while seeder.listen_port() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut sp = AddTorrentParams::from_bytes(&raw).unwrap();
    sp.set_save_path(&seed_dir.path().to_string_lossy())
        .unwrap();
    sp.set_peer_networks(PeerNetworks::Mixed);
    let sh = seeder.add_torrent(&sp).unwrap();
    assert!(sh.is_i2p_torrent());
    let (ok, _) = wait_for_alert(&seeder, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);
    let seed_port = seeder.listen_port();

    // Auto + allow_i2p_mixed=false -> refuses clearnet peer.
    {
        let dir = TempDir::new("pn-auto-no-mix");
        let mut cfg = loopback_settings();
        cfg.set_bool(settings::bools::ALLOW_I2P_MIXED, false)
            .unwrap();
        let leecher = Session::new(&cfg).unwrap();
        let mut lp = AddTorrentParams::from_bytes(&raw).unwrap();
        lp.set_save_path(&dir.path().to_string_lossy()).unwrap();
        let lh = leecher.add_torrent(&lp).unwrap();
        assert!(lh.is_i2p_torrent());
        assert_eq!(lh.peer_networks(), PeerNetworks::Auto);
        let _ = lh.connect_peer("127.0.0.1", seed_port, 0, 0);
        let (done, _) = wait_for_alert(&leecher, Duration::from_secs(2), |a| {
            matches!(a.kind, AlertKind::TorrentFinished)
        });
        assert!(!done);
    }

    // Explicit ClearnetOnly wins over is_i2p_torrent + allow_i2p_mixed=false!
    {
        let dir = TempDir::new("pn-explicit-clearnet");
        let mut cfg = loopback_settings();
        cfg.set_bool(settings::bools::ALLOW_I2P_MIXED, false)
            .unwrap();
        let leecher = Session::new(&cfg).unwrap();
        let mut lp = AddTorrentParams::from_bytes(&raw).unwrap();
        lp.set_save_path(&dir.path().to_string_lossy()).unwrap();
        lp.set_peer_networks(PeerNetworks::ClearnetOnly);
        let lh = leecher.add_torrent(&lp).unwrap();
        assert_eq!(lh.peer_networks(), PeerNetworks::ClearnetOnly);
        lh.connect_peer("127.0.0.1", seed_port, 0, 0).unwrap();
        let (done, _) = wait_for_alert(&leecher, Duration::from_secs(15), |a| {
            matches!(a.kind, AlertKind::TorrentFinished)
        });
        assert!(done, "explicit ClearnetOnly must override i2p_torrent");
    }
}
