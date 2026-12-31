//! Parity tests covering error/storage/listen alerts, fastresume rejection and `only_if_modified`,
//! alert-queue overflow, unreachable proxy/I2P alerts, loopback HTTP tracker & web-seed alerts,
//! and misbehaving BitTorrent peer protocol alerts.

mod common;

use common::{bytes, loopback_session, loopback_settings, wait_for_alert, TempDir};
use rlibtorrent::enums::ProxyType;
use rlibtorrent::{
    settings, AddTorrentParams, AlertKind, CreateFlags, CreateTorrent, Entry, RemoveFlags,
    ResumeDataFlags, Session, SessionManager, StatusFlags, TorrentFlags, TorrentInfo,
};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn make_v1_torrent(dir: &TempDir, folder: &str, file: &str, data: &[u8]) -> (Vec<u8>, TorrentInfo) {
    let root = dir.path().join(folder);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(file), data).unwrap();
    let raw = CreateTorrent::new()
        .piece_size(16384)
        .flags(CreateFlags::V1_ONLY)
        .build(&root)
        .unwrap();
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    (raw, info)
}

/// Binding to an unassignable interface address posts `listen_failed_alert`, and moving storage
/// onto a path occupied by a regular file posts `storage_moved_failed_alert`.
#[test]
fn test_listen_failed_and_storage_move_failed_alerts() {
    // 1. Unassignable IPv4 address (TEST-NET-2 198.51.100.1) triggers listen_failed_alert.
    let mut cfg = loopback_settings();
    cfg.set_str(settings::strings::LISTEN_INTERFACES, "198.51.100.1:0")
        .unwrap();
    let s = Session::new(&cfg).unwrap();
    let (failed, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
        a.type_name() == Some("listen_failed_alert")
    });
    assert!(failed, "expected listen_failed_alert for unassignable IP");

    // 2. Renaming file 1 onto file 0 triggers file_rename_failed_alert, and moving storage into
    // a path blocked by a regular file triggers storage_moved_failed_alert.
    let dir = TempDir::new("move-fail");
    let root = dir.path().join("pkg");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.bin"), bytes(16384, 201)).unwrap();
    std::fs::write(root.join("b.bin"), bytes(16384, 202)).unwrap();
    let raw = CreateTorrent::new()
        .piece_size(16384)
        .flags(CreateFlags::V1_ONLY)
        .build(&root)
        .unwrap();
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    let first_file = info.files()[0].path.clone();

    let s2 = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&raw).unwrap();
    p.set_save_path(&dir.path().to_string_lossy()).unwrap();
    let h = s2.add_torrent(&p).unwrap();
    let (checked, _) = wait_for_alert(&s2, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(checked);

    h.rename_file(1, &first_file).unwrap();
    let (rename_failed, _) = wait_for_alert(&s2, Duration::from_secs(10), |a| {
        a.type_name() == Some("file_rename_failed_alert")
    });
    assert!(rename_failed, "expected file_rename_failed_alert");

    let blocker = dir.path().join("not-a-directory");
    std::fs::write(&blocker, b"file").unwrap();
    let bad_target = blocker.join("nested");
    h.move_storage(&bad_target.to_string_lossy(), 0).unwrap();
    let (move_failed, _) = wait_for_alert(&s2, Duration::from_secs(10), |a| {
        a.type_name() == Some("storage_moved_failed_alert")
    });
    assert!(move_failed, "expected storage_moved_failed_alert");
}

/// Loading resume data whose files are missing from the target save path posts
/// `fastresume_rejected_alert`, and saving resume data twice with `ONLY_IF_MODIFIED` posts
/// `save_resume_data_failed_alert`.
#[test]
fn test_fastresume_rejected_and_only_if_modified() {
    let dir = TempDir::new("fastresume-rej");
    let (raw, _) = make_v1_torrent(&dir, "more", "m.bin", &bytes(32768, 202));

    let resume_bytes = {
        let s = loopback_session();
        let mut p = AddTorrentParams::from_bytes(&raw).unwrap();
        p.set_save_path(&dir.path().to_string_lossy()).unwrap();
        let h = s.add_torrent(&p).unwrap();
        let (checked, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
            matches!(a.kind, AlertKind::TorrentChecked)
        });
        assert!(checked);

        // Pause the torrent (and disable auto-managed) so libtorrent's 1-second active-time tick
        // cannot mark counters dirty between the two save_resume_data calls.
        h.unset_flags(TorrentFlags::AUTO_MANAGED).unwrap();
        h.pause().unwrap();
        let (paused, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
            a.type_name() == Some("torrent_paused_alert")
        });
        assert!(paused);

        // First save succeeds; immediate second save with ONLY_IF_MODIFIED posts SaveResumeDataFailed.
        h.save_resume_data(ResumeDataFlags::SAVE_INFO_DICT).unwrap();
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
            .expect("saved resume data");

        h.save_resume_data(ResumeDataFlags::ONLY_IF_MODIFIED)
            .unwrap();
        let (not_mod, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
            a.type_name() == Some("save_resume_data_failed_alert")
        });
        assert!(not_mod, "expected save_resume_data_failed_alert");

        saved_params.write_resume_data().unwrap()
    };

    // Restore into an empty directory where `more/m.bin` is missing -> fastresume_rejected_alert.
    let elsewhere = TempDir::new("fastresume-elsewhere");
    let s2 = loopback_session();
    let mut p2 = AddTorrentParams::from_resume_data(&resume_bytes).unwrap();
    p2.set_save_path(&elsewhere.path().to_string_lossy())
        .unwrap();
    let _h2 = s2.add_torrent(&p2).unwrap();
    let (rejected, _) = wait_for_alert(&s2, Duration::from_secs(10), |a| {
        a.type_name() == Some("fastresume_rejected_alert")
    });
    assert!(rejected, "expected fastresume_rejected_alert");
}

/// Flooding a session configured with a tiny `alert_queue_size` triggers `alerts_dropped_alert`.
#[test]
fn test_alerts_dropped_when_queue_is_tiny() {
    let dir = TempDir::new("alerts-drop");
    let (raw, _) = make_v1_torrent(&dir, "drop", "d.bin", &bytes(16384, 203));

    let mut cfg = loopback_settings();
    cfg.set_int(settings::ints::ALERT_QUEUE_SIZE, 5).unwrap();
    let s = Session::new(&cfg).unwrap();
    let mut p = AddTorrentParams::from_bytes(&raw).unwrap();
    p.set_save_path(&dir.path().to_string_lossy()).unwrap();
    let h = s.add_torrent(&p).unwrap();

    // Post far more alerts than the 5-slot queue without draining, then drain and look for drops.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_dropped = false;
    while !saw_dropped && Instant::now() < deadline {
        for _ in 0..40 {
            let _ = s.post_session_stats();
            let _ = s.post_torrent_updates(StatusFlags::NONE);
            let _ = h.post_file_progress(true);
            let _ = h.post_piece_availability();
        }
        std::thread::sleep(Duration::from_millis(50));
        for a in s.pop_alerts() {
            if a.type_name() == Some("alerts_dropped_alert") {
                saw_dropped = true;
            }
        }
    }
    assert!(saw_dropped, "expected alerts_dropped_alert");
}

/// Pointing a session at a closed loopback port for SOCKS5 proxy or I2P SAM bridge produces
/// `socks5_alert` and `i2p_alert` respectively.
#[test]
fn test_unreachable_proxy_and_i2p_router_error_alerts() {
    // Grab an unused ephemeral port by binding and immediately dropping a listener.
    let closed_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };

    // Unreachable SOCKS5 proxy -> socks5_alert.
    {
        let mut cfg = loopback_settings();
        cfg.set_int(
            settings::ints::PROXY_TYPE,
            i64::from(ProxyType::Socks5.value()),
        )
        .unwrap();
        cfg.set_str(settings::strings::PROXY_HOSTNAME, "127.0.0.1")
            .unwrap();
        cfg.set_int(settings::ints::PROXY_PORT, i64::from(closed_port))
            .unwrap();
        let s = Session::new(&cfg).unwrap();
        let (seen, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
            a.type_name() == Some("socks5_alert")
        });
        assert!(seen, "expected socks5_alert");
    }

    // Unreachable I2P SAM bridge -> i2p_alert.
    {
        let mut cfg = loopback_settings();
        cfg.set_str(settings::strings::I2P_HOSTNAME, "127.0.0.1")
            .unwrap();
        cfg.set_int(settings::ints::I2P_PORT, i64::from(closed_port))
            .unwrap();
        let s = Session::new(&cfg).unwrap();
        let (seen, _) = wait_for_alert(&s, Duration::from_secs(10), |a| {
            a.type_name() == Some("i2p_alert")
        });
        assert!(seen, "expected i2p_alert");
    }
}

/// Placing a non-empty directory where a torrent's file must be written stops the torrent with a
/// file/torrent error, and deleting files via `RemoveFlags::DELETE_FILES` reports
/// `torrent_delete_failed_alert`.
#[test]
fn test_file_delete_error_and_unwritable_path_reported() {
    let seed_dir = TempDir::new("del-err-seed");
    let (raw, _) = make_v1_torrent(&seed_dir, "more", "m.bin", &bytes(32768, 204));

    let leech_dir = TempDir::new("del-err-leech");
    let as_file = leech_dir.path().join("more").join("m.bin");
    std::fs::create_dir_all(&as_file).unwrap();
    std::fs::write(as_file.join("inner.txt"), b"blocks deletion").unwrap();

    let seeder = loopback_session();
    let mut sp = AddTorrentParams::from_bytes(&raw).unwrap();
    sp.set_save_path(&seed_dir.path().to_string_lossy())
        .unwrap();
    let _sh = seeder.add_torrent(&sp).unwrap();
    let (ok, _) = wait_for_alert(&seeder, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);

    let leecher = loopback_session();
    let mut lp = AddTorrentParams::from_bytes(&raw).unwrap();
    lp.set_save_path(&leech_dir.path().to_string_lossy())
        .unwrap();
    let lh = leecher.add_torrent(&lp).unwrap();
    lh.connect_peer("127.0.0.1", seeder.listen_port(), 0, 0)
        .unwrap();

    let (saw_err, _) = wait_for_alert(&leecher, Duration::from_secs(15), |a| {
        matches!(
            a.type_name(),
            Some("torrent_error_alert" | "file_error_alert")
        )
    });
    assert!(saw_err, "expected torrent_error_alert or file_error_alert");

    leecher
        .remove_torrent(&lh, RemoveFlags::DELETE_FILES)
        .unwrap();
    let (del_failed, _) = wait_for_alert(&leecher, Duration::from_secs(10), |a| {
        a.type_name() == Some("torrent_delete_failed_alert")
    });
    assert!(del_failed, "expected torrent_delete_failed_alert");
}

/// A minimal loopback HTTP tracker returns a bencoded announce reply with `warning message`,
/// `tracker id`, and `external ip` (and answers `/scrape`), producing `tracker_reply_alert`,
/// `tracker_warning_alert`, `trackerid_alert`, `scrape_reply_alert`, and `ExternalIp` /
/// `SessionManager::external_address` / `magnet_peers`.
#[test]
fn test_loopback_http_tracker_reply_warning_trackerid_scrape_and_external_ip() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);

    let dir = TempDir::new("http-tracker");
    let file = dir.path().join("trk.bin");
    std::fs::write(&file, bytes(16384, 205)).unwrap();
    let announce_url = format!("http://127.0.0.1:{port}/announce");
    let raw = CreateTorrent::new()
        .piece_size(16384)
        .flags(CreateFlags::V1_ONLY)
        .tracker(&announce_url)
        .build(&file)
        .unwrap();
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    let ih_v1 = info.info_hash().v1().expect("v1 hash").to_vec();

    let srv = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut req = [0u8; 2048];
                    let n = stream.read(&mut req).unwrap_or(0);
                    let head = String::from_utf8_lossy(&req[..n]);
                    let body = if head.starts_with("GET /scrape") {
                        let mut files_map = std::collections::BTreeMap::new();
                        files_map.insert(
                            ih_v1.clone(),
                            Entry::dict()
                                .with("complete", Entry::Int(7))
                                .with("incomplete", Entry::Int(3))
                                .with("downloaded", Entry::Int(11)),
                        );
                        Entry::dict().with("files", Entry::Dict(files_map)).encode()
                    } else {
                        Entry::dict()
                            .with("interval", Entry::Int(60))
                            .with("complete", Entry::Int(7))
                            .with("incomplete", Entry::Int(3))
                            .with("tracker id", Entry::string("trk-id-42"))
                            .with("warning message", Entry::string("test warning"))
                            .with("external ip", Entry::Bytes(vec![203, 0, 113, 9]))
                            .with("peers", Entry::Bytes(Vec::new()))
                            .encode()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&body);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });

    let mut cfg = loopback_settings();
    // Loopback `/scrape` URLs do not contain "announce", which libtorrent's SSRF mitigation blocks.
    cfg.set_bool(settings::bools::SSRF_MITIGATION, false)
        .unwrap();
    cfg.set_bool(settings::bools::ENABLE_INCOMING_UTP, false)
        .unwrap();
    cfg.set_bool(settings::bools::ENABLE_OUTGOING_UTP, false)
        .unwrap();
    let m = SessionManager::start(&cfg).unwrap();

    let seen = Arc::new(std::sync::Mutex::new(
        std::collections::BTreeSet::<String>::new(),
    ));
    struct Collector(Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>);
    impl rlibtorrent::AlertListener for Collector {
        fn alert(&self, alert: &rlibtorrent::Alert) {
            if let Some(name) = alert.type_name() {
                self.0.lock().unwrap().insert(name.to_string());
            }
        }
    }
    m.add_listener(Arc::new(Collector(Arc::clone(&seen))));

    let params = AddTorrentParams::from_bytes(&raw).unwrap();
    let h = m.download(&params, dir.path()).unwrap();
    h.force_reannounce(0, -1).unwrap();

    // Wait for the announce to resolve tracker endpoints before scraping so libtorrent does not
    // drop scrape_tracker(-1) when listen endpoints are not yet open.
    let announce_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < announce_deadline {
        let got = seen.lock().unwrap();
        if got.contains("tracker_reply_alert")
            && got.contains("tracker_warning_alert")
            && got.contains("trackerid_alert")
            && m.session().listen_port() != 0
            && m.external_address().as_deref() == Some("203.0.113.9")
            && !m.magnet_peers().is_empty()
        {
            break;
        }
        drop(got);
        std::thread::sleep(Duration::from_millis(50));
    }

    h.scrape_tracker(-1).unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let got = seen.lock().unwrap();
        if got.contains("scrape_reply_alert") {
            break;
        }
        drop(got);
        std::thread::sleep(Duration::from_millis(50));
    }

    stop.store(true, Ordering::Relaxed);
    let _ = srv.join();

    let got = seen.lock().unwrap();
    assert!(got.contains("tracker_reply_alert"), "seen: {got:?}");
    assert!(got.contains("tracker_warning_alert"), "seen: {got:?}");
    assert!(got.contains("trackerid_alert"), "seen: {got:?}");
    assert!(got.contains("scrape_reply_alert"), "seen: {got:?}");
    assert_eq!(m.external_address().as_deref(), Some("203.0.113.9"));
    assert!(m.magnet_peers().contains("203.0.113.9"));
}

/// A refusing tracker posts `tracker_error_alert` and a failing HTTP web seed posts `url_seed_alert`.
#[test]
fn test_refusing_tracker_and_failing_web_seed_alerts() {
    let closed_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };

    // 1. Failing tracker -> tracker_error_alert.
    let dir = TempDir::new("trk-err");
    let file = dir.path().join("err.bin");
    std::fs::write(&file, bytes(16384, 206)).unwrap();
    let raw = CreateTorrent::new()
        .piece_size(16384)
        .flags(CreateFlags::V1_ONLY)
        .tracker(&format!("http://127.0.0.1:{closed_port}/announce"))
        .build(&file)
        .unwrap();

    // 2. Failing web seed on a separate download directory (incomplete so libtorrent fetches it).
    let ws_dir = TempDir::new("ws-err");
    let ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ws_port = ws_listener.local_addr().unwrap().port();
    ws_listener.set_nonblocking(true).unwrap();
    let ws_stop = Arc::new(AtomicBool::new(false));
    let ws_stop_srv = Arc::clone(&ws_stop);
    let ws_srv = std::thread::spawn(move || {
        while !ws_stop_srv.load(Ordering::Relaxed) {
            match ws_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut buf = [0u8; 1024];
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });

    let mut cfg = loopback_settings();
    cfg.set_bool(settings::bools::SSRF_MITIGATION, false)
        .unwrap();
    let s = Session::new(&cfg).unwrap();
    let mut p = AddTorrentParams::from_bytes(&raw).unwrap();
    p.set_save_path(&ws_dir.path().to_string_lossy()).unwrap();
    p.add_url_seed(&format!("http://127.0.0.1:{ws_port}/err.bin"))
        .unwrap();
    let h = s.add_torrent(&p).unwrap();
    h.force_reannounce(0, -1).unwrap();

    let mut saw_tracker_err = false;
    let mut saw_scrape_fail = false;
    let mut saw_url_seed = false;
    let mut scraped = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    while (!saw_tracker_err || !saw_scrape_fail || !saw_url_seed) && Instant::now() < deadline {
        if !scraped && s.listen_port() != 0 && saw_tracker_err {
            let _ = h.scrape_tracker(-1);
            scraped = true;
        }
        s.wait_for_alert(Duration::from_millis(100));
        for a in s.pop_alerts() {
            match a.type_name() {
                Some("tracker_error_alert") => saw_tracker_err = true,
                Some("scrape_failed_alert") => saw_scrape_fail = true,
                Some("url_seed_alert") => saw_url_seed = true,
                _ => {}
            }
        }
    }
    ws_stop.store(true, Ordering::Relaxed);
    let _ = ws_srv.join();
    assert!(saw_tracker_err, "expected tracker_error_alert");
    assert!(saw_scrape_fail, "expected scrape_failed_alert");
    assert!(saw_url_seed, "expected url_seed_alert");
}

// --- Minimal raw BitTorrent wire peer helpers for MisbehavingPeerAlertsTest ---

struct RawPeer(TcpStream);

impl RawPeer {
    const UNCHOKE: u8 = 1;
    const INTERESTED: u8 = 2;
    const BITFIELD: u8 = 5;
    const REQUEST: u8 = 6;
    const PIECE: u8 = 7;

    fn wrap(s: TcpStream) -> Self {
        let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
        RawPeer(s)
    }

    fn send_handshake(&mut self, info_hash: &[u8; 20]) -> std::io::Result<()> {
        let mut hs = [0u8; 68];
        hs[0] = 19;
        hs[1..20].copy_from_slice(b"BitTorrent protocol");
        hs[28..48].copy_from_slice(info_hash);
        hs[48..68].copy_from_slice(b"-RAWPEER000000000001");
        self.0.write_all(&hs)
    }

    fn read_handshake(&mut self) -> std::io::Result<[u8; 20]> {
        let mut hs = [0u8; 68];
        self.0.read_exact(&mut hs)?;
        let mut ih = [0u8; 20];
        ih.copy_from_slice(&hs[28..48]);
        Ok(ih)
    }

    fn send_msg(&mut self, id: u8, payload: &[u8]) -> std::io::Result<()> {
        let len = (1 + payload.len()) as u32;
        self.0.write_all(&len.to_be_bytes())?;
        self.0.write_all(&[id])?;
        self.0.write_all(payload)
    }

    fn send_request(&mut self, piece: u32, begin: u32, length: u32) -> std::io::Result<()> {
        let mut buf = [0u8; 12];
        buf[0..4].copy_from_slice(&piece.to_be_bytes());
        buf[4..8].copy_from_slice(&begin.to_be_bytes());
        buf[8..12].copy_from_slice(&length.to_be_bytes());
        self.send_msg(Self::REQUEST, &buf)
    }

    fn send_piece(&mut self, piece: u32, begin: u32, data: &[u8]) -> std::io::Result<()> {
        let len = (9 + data.len()) as u32;
        self.0.write_all(&len.to_be_bytes())?;
        self.0.write_all(&[Self::PIECE])?;
        self.0.write_all(&piece.to_be_bytes())?;
        self.0.write_all(&begin.to_be_bytes())?;
        self.0.write_all(data)
    }

    fn read_msg(&mut self) -> std::io::Result<Option<(u8, Vec<u8>)>> {
        loop {
            let mut len_buf = [0u8; 4];
            if self.0.read_exact(&mut len_buf).is_err() {
                return Ok(None);
            }
            let len = u32::from_be_bytes(len_buf) as usize;
            if len == 0 {
                continue; // keep-alive
            }
            let mut body = vec![0u8; len];
            self.0.read_exact(&mut body)?;
            return Ok(Some((body[0], body[1..].to_vec())));
        }
    }

    fn read_until(&mut self, wanted: u8) -> std::io::Result<Option<Vec<u8>>> {
        while let Some((id, payload)) = self.read_msg()? {
            if id == wanted {
                return Ok(Some(payload));
            }
        }
        Ok(None)
    }
}

/// A raw peer requesting an out-of-range piece and sending an absurd frame length triggers
/// `invalid_request_alert` and `peer_error_alert`.
#[test]
fn test_misbehaving_peer_invalid_request_and_protocol_error() {
    let dir = TempDir::new("bad-peer-req");
    let (raw, info) = make_v1_torrent(&dir, "bad", "b.bin", &bytes(16384 * 3, 210));
    let ih = *info.info_hash().v1().unwrap();

    let seeder = loopback_session();
    let mut sp = AddTorrentParams::from_bytes(&raw).unwrap();
    sp.set_save_path(&dir.path().to_string_lossy()).unwrap();
    let _sh = seeder.add_torrent(&sp).unwrap();
    let (checked, _) = wait_for_alert(&seeder, Duration::from_secs(10), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(checked);

    let mut peer = RawPeer::wrap(
        TcpStream::connect(("127.0.0.1", seeder.listen_port())).expect("connect seeder"),
    );
    peer.send_handshake(&ih).unwrap();
    assert_eq!(peer.read_handshake().unwrap(), ih);
    peer.send_msg(RawPeer::INTERESTED, &[]).unwrap();
    assert!(peer.read_until(RawPeer::UNCHOKE).unwrap().is_some());

    peer.send_request(9999, 0, 16384).unwrap();
    let (saw_invalid, _) = wait_for_alert(&seeder, Duration::from_secs(10), |a| {
        a.type_name() == Some("invalid_request_alert")
    });
    assert!(saw_invalid, "expected invalid_request_alert");

    let _ = peer.0.write_all(&0x7fff_ff00u32.to_be_bytes());
    let (saw_err, _) = wait_for_alert(&seeder, Duration::from_secs(10), |a| {
        a.type_name() == Some("peer_error_alert")
    });
    assert!(saw_err, "expected peer_error_alert");
}

fn accept_with_stop(
    listener: &TcpListener,
    stop: &AtomicBool,
    timeout: Duration,
) -> Option<TcpStream> {
    let _ = listener.set_nonblocking(true);
    let deadline = Instant::now() + timeout;
    while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
        match listener.accept() {
            Ok((sock, _)) => {
                let _ = sock.set_nonblocking(false);
                return Some(sock);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => return None,
        }
    }
    None
}

/// A raw peer sending an unsolicited piece followed by corrupt zero blocks triggers
/// `unwanted_block_alert`, `hash_failed_alert`, and `peer_ban_alert`.
#[test]
fn test_misbehaving_peer_garbage_unwanted_block_and_ban() {
    let dir = TempDir::new("bad-peer-garbage");
    let (_, info) = make_v1_torrent(&dir, "bad", "b.bin", &bytes(16384 * 3, 211));
    let raw = info.to_torrent_bytes();
    let ih = *info.info_hash().v1().unwrap();

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let stop_srv = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop_srv);

    let peer_thread = std::thread::spawn(move || {
        if let Some(sock) = accept_with_stop(&server, &stop_flag, Duration::from_secs(20)) {
            let mut peer = RawPeer::wrap(sock);
            if peer.read_handshake().is_ok() && peer.send_handshake(&ih).is_ok() {
                let _ = peer.send_piece(0, 0, &vec![0u8; 16384]);
                let _ = peer.send_msg(RawPeer::BITFIELD, &[0xe0]);
                let _ = peer.send_msg(RawPeer::UNCHOKE, &[]);
                while !stop_flag.load(Ordering::Relaxed) {
                    match peer.read_msg() {
                        Ok(Some((RawPeer::REQUEST, payload))) if payload.len() == 12 => {
                            let piece = u32::from_be_bytes(payload[0..4].try_into().unwrap());
                            let begin = u32::from_be_bytes(payload[4..8].try_into().unwrap());
                            let len =
                                u32::from_be_bytes(payload[8..12].try_into().unwrap()) as usize;
                            if peer.send_piece(piece, begin, &vec![0u8; len]).is_err() {
                                break;
                            }
                        }
                        Ok(Some(_)) => {}
                        _ => break,
                    }
                }
            }
        }
    });

    let leech_dir = TempDir::new("bad-peer-leech");
    let leecher = loopback_session();
    let mut lp = AddTorrentParams::from_bytes(&raw).unwrap();
    lp.set_save_path(&leech_dir.path().to_string_lossy())
        .unwrap();
    let lh = leecher.add_torrent(&lp).unwrap();
    lh.connect_peer("127.0.0.1", port, 0, 0).unwrap();

    let mut saw_unwanted = false;
    let mut saw_hash_fail = false;
    let mut saw_ban = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while (!saw_unwanted || !saw_hash_fail || !saw_ban) && Instant::now() < deadline {
        leecher.wait_for_alert(Duration::from_millis(100));
        for a in leecher.pop_alerts() {
            match a.type_name() {
                Some("unwanted_block_alert") => saw_unwanted = true,
                Some("hash_failed_alert") => saw_hash_fail = true,
                Some("peer_ban_alert") => saw_ban = true,
                _ => {}
            }
        }
    }
    stop_srv.store(true, Ordering::Relaxed);
    drop(leecher);
    let _ = peer_thread.join();

    assert!(saw_unwanted, "expected unwanted_block_alert");
    assert!(saw_hash_fail, "expected hash_failed_alert");
    assert!(saw_ban, "expected peer_ban_alert");
}

/// A silent raw peer that ignores block requests triggers `peer_snubbed_alert` and
/// `block_timeout_alert`, then triggers `peer_unsnubbed_alert` once it serves valid data.
#[test]
fn test_misbehaving_peer_silent_snubbed_and_block_timeout() {
    let dir = TempDir::new("bad-peer-silent");
    let content = bytes(16384 * 3, 212);
    let (_, info) = make_v1_torrent(&dir, "bad", "b.bin", &content);
    let raw = info.to_torrent_bytes();
    let ih = *info.info_hash().v1().unwrap();

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let release = Arc::new(AtomicBool::new(false));
    let release_srv = Arc::clone(&release);
    let stop_srv = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop_srv);

    let peer_thread = std::thread::spawn(move || {
        if let Some(sock) = accept_with_stop(&server, &stop_flag, Duration::from_secs(20)) {
            let mut peer = RawPeer::wrap(sock);
            if peer.read_handshake().is_ok() && peer.send_handshake(&ih).is_ok() {
                let _ = peer.send_msg(RawPeer::BITFIELD, &[0xe0]);
                let _ = peer.send_msg(RawPeer::UNCHOKE, &[]);
                if let Ok(Some(first_req)) = peer.read_until(RawPeer::REQUEST) {
                    // Stay silent until the leecher snubs us and times out the block.
                    while !release_srv.load(Ordering::Relaxed) && !stop_flag.load(Ordering::Relaxed)
                    {
                        std::thread::sleep(Duration::from_millis(30));
                    }
                    // Serve the first requested block + subsequent blocks so we become unsnubbed.
                    let serve = |p: &mut RawPeer, payload: &[u8]| -> bool {
                        if payload.len() != 12 {
                            return false;
                        }
                        let piece = u32::from_be_bytes(payload[0..4].try_into().unwrap());
                        let begin = u32::from_be_bytes(payload[4..8].try_into().unwrap());
                        let len = u32::from_be_bytes(payload[8..12].try_into().unwrap()) as usize;
                        let start = (piece as usize) * 16384 + (begin as usize);
                        let end = (start + len).min(content.len());
                        p.send_piece(piece, begin, &content[start..end]).is_ok()
                    };
                    if serve(&mut peer, &first_req) {
                        while !stop_flag.load(Ordering::Relaxed) {
                            match peer.read_msg() {
                                Ok(Some((RawPeer::REQUEST, pl))) => {
                                    if !serve(&mut peer, &pl) {
                                        break;
                                    }
                                }
                                Ok(Some(_)) => {}
                                _ => break,
                            }
                        }
                    }
                }
            }
        }
    });

    let leech_dir = TempDir::new("bad-peer-silent-leech");
    let mut cfg = loopback_settings();
    cfg.set_int(settings::ints::REQUEST_TIMEOUT, 2).unwrap();
    cfg.set_int(settings::ints::PEER_TIMEOUT, 120).unwrap();
    let leecher = Session::new(&cfg).unwrap();
    let mut lp = AddTorrentParams::from_bytes(&raw).unwrap();
    lp.set_save_path(&leech_dir.path().to_string_lossy())
        .unwrap();
    let lh = leecher.add_torrent(&lp).unwrap();
    lh.connect_peer("127.0.0.1", port, 0, 0).unwrap();

    let mut saw_snub = false;
    let mut saw_timeout = false;
    let mut saw_unsnub = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while (!saw_snub || !saw_timeout || !saw_unsnub) && Instant::now() < deadline {
        leecher.wait_for_alert(Duration::from_millis(100));
        for a in leecher.pop_alerts() {
            match a.type_name() {
                Some("peer_snubbed_alert") => saw_snub = true,
                Some("block_timeout_alert") => saw_timeout = true,
                Some("peer_unsnubbed_alert") => saw_unsnub = true,
                _ => {}
            }
        }
        if saw_snub && saw_timeout {
            release.store(true, Ordering::Relaxed);
        }
    }
    stop_srv.store(true, Ordering::Relaxed);
    drop(leecher);
    let _ = peer_thread.join();

    assert!(saw_snub, "expected peer_snubbed_alert");
    assert!(saw_timeout, "expected block_timeout_alert");
    assert!(saw_unsnub, "expected peer_unsnubbed_alert");
}
