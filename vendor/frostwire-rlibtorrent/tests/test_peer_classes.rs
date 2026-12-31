//! Peer classes: bandwidth groups with shared limits, attached by address range or connection kind.

mod common;

use common::{bytes, loopback_session, wait_for_alert, TempDir};
use rlibtorrent::{
    AddTorrentParams, AlertKind, CreateFlags, CreateTorrent, PeerClassInfo, PeerClassSocket,
};
use std::time::{Duration, Instant};

#[test]
fn test_peer_class_settings_round_trip() {
    let s = loopback_session();
    let id = s.create_peer_class("slow lane").unwrap();
    let mut info = s.peer_class(id).unwrap();
    assert_eq!(info.label, "slow lane");
    info.upload_limit = 12_345;
    info.download_limit = 23_456;
    info.upload_priority = 5;
    info.connection_limit_factor = 150;
    info.ignore_unchoke_slots = true;
    s.set_peer_class(id, &info).unwrap();
    let back: PeerClassInfo = s.peer_class(id).unwrap();
    assert_eq!(back, info);
    s.peer_class_type_add(PeerClassSocket::Utp, id).unwrap();
    s.peer_class_type_remove(PeerClassSocket::Utp, id).unwrap();
    s.peer_class_filter_add("10.0.0.0", "10.255.255.255", 1 << id)
        .unwrap();
    assert!(s.peer_class_filter_add("nonsense", "10.0.0.1", 1).is_err());
    s.peer_class_filter_clear().unwrap();
    s.delete_peer_class(id).unwrap();
}

#[test]
fn test_a_download_limit_on_a_peer_class_slows_a_loopback_transfer() {
    let d = TempDir::new("pclass");
    let root = d.path().join("seed").join("payload");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("f.bin"), bytes(120_000, 4)).unwrap();
    let t = CreateTorrent::new()
        .flags(CreateFlags::V1_ONLY)
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let seeder = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(d.path().join("seed").to_str().unwrap())
        .unwrap();
    seeder.add_torrent(&p).unwrap();
    let (ok, _) = wait_for_alert(&seeder, Duration::from_secs(20), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);

    let leech = loopback_session();
    let class = leech.create_peer_class("throttled").unwrap();
    let mut info = leech.peer_class(class).unwrap();
    info.download_limit = 20_000;
    leech.set_peer_class(class, &info).unwrap();
    leech
        .peer_class_filter_add("127.0.0.0", "127.255.255.255", 1 << class)
        .unwrap();
    let mut lp = AddTorrentParams::from_bytes(&t).unwrap();
    lp.set_save_path(d.path().join("dl").to_str().unwrap())
        .unwrap();
    let h = leech.add_torrent(&lp).unwrap();
    let start = Instant::now();
    h.connect_peer("127.0.0.1", seeder.listen_port(), 0, 0)
        .unwrap();
    let (done, _) = wait_for_alert(&leech, Duration::from_secs(60), |a| {
        matches!(a.kind, AlertKind::TorrentFinished)
    });
    assert!(done);
    let secs = start.elapsed().as_secs_f64();
    assert!(
        secs > 2.5,
        "120 kB at 20 kB/s should take several seconds, took {secs:.1}s"
    );
}
