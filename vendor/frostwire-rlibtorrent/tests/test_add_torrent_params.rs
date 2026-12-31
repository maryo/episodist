//! AddTorrentParams: sources, builders, resume data.

mod common;

use common::{bytes, TempDir};
use rlibtorrent::{AddTorrentParams, CreateTorrent, Error, InfoHash, TorrentFlags, TorrentInfo};

fn torrent(dir: &TempDir) -> Vec<u8> {
    let f = dir.path().join("one.bin");
    std::fs::write(&f, bytes(40_000, 9)).unwrap();
    CreateTorrent::new()
        .piece_size(16 * 1024)
        .build(&f)
        .unwrap()
}

#[test]
fn test_params_from_bytes_carry_metadata_and_hash() {
    let dir = TempDir::new("atp");
    let t = torrent(&dir);
    let p = AddTorrentParams::from_bytes(&t).unwrap();
    let info = p.torrent_info().expect("metadata");
    assert_eq!(info.name(), "one.bin");
    assert_eq!(p.info_hash(), info.info_hash());
}

#[test]
fn test_builders_round_trip() {
    let mut p = AddTorrentParams::new();
    p.set_save_path("/tmp/x").unwrap().set_name("n").unwrap();
    p.add_tracker("http://t.invalid/a", 1)
        .unwrap()
        .add_url_seed("http://s.invalid/")
        .unwrap();
    p.add_peer("127.0.0.1", 6881).unwrap();
    p.set_limits(10, 20, 30, 40).set_file_priorities(&[0, 4]);
    p.set_flags(TorrentFlags::PAUSED);
    assert_eq!(p.save_path(), "/tmp/x");
    assert_eq!(p.name(), "n");
    assert_eq!(p.trackers(), vec![("http://t.invalid/a".to_string(), 1)]);
    assert_eq!(p.url_seeds(), vec!["http://s.invalid/".to_string()]);
    assert_eq!(p.flags(), TorrentFlags::PAUSED);
    assert_eq!((p.total_downloaded(), p.total_uploaded()), (0, 0));
    let c = p.clone();
    assert_eq!(c.save_path(), "/tmp/x");
    assert!(format!("{c:?}").contains("/tmp/x"));
}

#[test]
fn test_invalid_inputs_are_errors() {
    let mut p = AddTorrentParams::new();
    assert!(matches!(
        p.add_peer("not-an-ip", 1),
        Err(Error::InvalidArgument(_))
    ));
    assert!(p.set_save_path("a\0b").is_err());
    assert!(AddTorrentParams::from_magnet("http://not-a-magnet").is_err());
    assert!(AddTorrentParams::from_bytes(b"junk").is_err());
    assert!(AddTorrentParams::from_resume_data(b"junk").is_err());
    assert!(AddTorrentParams::from_file("/definitely/not/here.torrent").is_err());
}

#[test]
fn test_magnet_and_info_hash_sources_have_no_metadata() {
    let hex = "ab".repeat(20);
    let m = AddTorrentParams::from_magnet(&format!("magnet:?xt=urn:btih:{hex}&dn=x")).unwrap();
    assert!(m.torrent_info().is_none());
    assert_eq!(m.info_hash().to_hex(), hex);
    let h = AddTorrentParams::from_info_hash(InfoHash::from_v1([5; 20]));
    assert_eq!(h.info_hash().to_hex(), "05".repeat(20));
}

#[test]
fn test_resume_data_round_trips_through_bytes() {
    let dir = TempDir::new("atp-resume");
    let t = torrent(&dir);
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path("/tmp/resume").unwrap();
    let bytes = p.write_resume_data().unwrap();
    let back = AddTorrentParams::from_resume_data(&bytes).unwrap();
    assert_eq!(back.save_path(), "/tmp/resume");
    assert_eq!(back.info_hash(), p.info_hash());
    let mut with_info = AddTorrentParams::new();
    with_info.set_torrent_info(&TorrentInfo::from_bytes(&t).unwrap());
    assert!(with_info.torrent_info().is_some());
}

/// Banned peers are stored as endpoints, come back in order, and a hostname is refused.
#[test]
fn test_banned_peers_round_trip_and_reject_hostnames() {
    let mut p = rlibtorrent::AddTorrentParams::new();
    p.add_banned_peer("192.0.2.1", 1000)
        .unwrap()
        .add_banned_peer("::1", 2000)
        .unwrap();
    assert_eq!(
        p.banned_peers(),
        vec![("192.0.2.1".to_string(), 1000), ("::1".to_string(), 2000)]
    );
    assert!(matches!(
        p.add_banned_peer("example.invalid", 1),
        Err(rlibtorrent::Error::InvalidArgument(_))
    ));
    assert_eq!(p.banned_peers().len(), 2);
    assert!(rlibtorrent::AddTorrentParams::new()
        .banned_peers()
        .is_empty());
}

/// The verified-leaf-hashes bitfields of v2 resume data are exposed per file (`'1'` is verified).
#[test]
fn test_verified_leaf_hashes_come_from_v2_resume_data() {
    use rlibtorrent::Entry;
    let tree = Entry::dict()
        .with("hashes", Entry::Bytes(vec![0x11; 32]))
        .with("verified", Entry::string("101"))
        .with("mask", Entry::string("111"));
    let resume = Entry::dict()
        .with("file-format", Entry::string("libtorrent resume file"))
        .with("file-version", Entry::Int(1))
        .with("info-hash2", Entry::Bytes(vec![0x22; 32]))
        .with("trees", Entry::List(vec![tree]))
        .encode();
    let p = rlibtorrent::AddTorrentParams::from_resume_data(&resume).unwrap();
    assert_eq!(p.verified_leaf_hashes(), vec![vec![true, false, true]]);
    assert!(rlibtorrent::AddTorrentParams::new()
        .verified_leaf_hashes()
        .is_empty());
}
