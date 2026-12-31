//! Parity tests covering core value types, bencode/UTF-8 boundaries, tracker tiers, torrent
//! creation (including hybrid sibling names), settings pack round-trips, and peer fingerprints.

mod common;

use common::{bytes, loopback_settings, TempDir};
use rlibtorrent::series::IntSeries;
use rlibtorrent::{
    settings, AddTorrentParams, AlertCategory, CreateFlags, CreateTorrent, Entry, Session,
    SessionManager, SettingsPack, TorrentInfo,
};
use std::collections::BTreeMap;

/// Every named `AlertCategory` bitflag is non-zero, unique, and contained in `AlertCategory::ALL`.
#[test]
fn test_every_alert_category_is_in_all() {
    let cats = [
        AlertCategory::ERROR,
        AlertCategory::PEER,
        AlertCategory::PORT_MAPPING,
        AlertCategory::STORAGE,
        AlertCategory::TRACKER,
        AlertCategory::CONNECT,
        AlertCategory::STATUS,
        AlertCategory::IP_BLOCK,
        AlertCategory::PERFORMANCE_WARNING,
        AlertCategory::DHT,
        AlertCategory::STATS,
        AlertCategory::SESSION_LOG,
        AlertCategory::TORRENT_LOG,
        AlertCategory::PEER_LOG,
        AlertCategory::INCOMING_REQUEST,
        AlertCategory::DHT_LOG,
        AlertCategory::DHT_OPERATION,
        AlertCategory::PORT_MAPPING_LOG,
        AlertCategory::PICKER_LOG,
        AlertCategory::FILE_PROGRESS,
        AlertCategory::PIECE_PROGRESS,
        AlertCategory::UPLOAD,
        AlertCategory::BLOCK_PROGRESS,
    ];
    let mut union = 0u32;
    for c in cats {
        assert_ne!(c.bits(), 0);
        assert_eq!(c.bits() & AlertCategory::ALL.bits(), c.bits());
        assert_eq!(union & c.bits(), 0, "duplicate category bit: {c:?}");
        union |= c.bits();
    }
}

/// `IntSeries` bounds: empty `last()` is 0, capacity 1 clamps to 1, wrap-around at index 0 returns
/// the newest element, and `Debug` formatting succeeds.
#[test]
fn test_int_series_bounds_empty_wrap_and_formatting() {
    let empty = IntSeries::new(4);
    assert_eq!(empty.size(), 0);
    assert_eq!(empty.capacity(), 4);
    assert_eq!(empty.last(), 0);
    assert_eq!(empty.get(0), None);
    assert!(format!("{empty:?}").contains("IntSeries"));

    let mut single = IntSeries::new(1);
    assert_eq!(single.last(), 0);
    single.add(10);
    assert_eq!(single.last(), 10);
    single.add(20);
    assert_eq!(single.size(), 1);
    assert_eq!(single.last(), 20);
    assert_eq!(single.to_vec(), vec![20]);

    // Fill capacity 3 and add one more so newest wraps to ring index 0.
    let mut ring = IntSeries::new(3);
    ring.add(1);
    ring.add(2);
    ring.add(3);
    assert_eq!(ring.last(), 3);
    ring.add(4);
    assert_eq!(ring.size(), 3);
    assert_eq!(ring.last(), 4);
    assert_eq!(ring.to_vec(), vec![2, 3, 4]);
    assert!(format!("{ring:?}").contains("IntSeries"));
}

/// Bencoded entries can be read from disk files and preserve arbitrary non-UTF-8 binary keys and values.
#[test]
fn test_entry_from_file_and_binary_keys() {
    let dir = TempDir::new("entry-file");
    let raw_key = vec![0x80u8, 0xff, 0x00, 0xfe];
    let raw_val = vec![0xdeu8, 0xad, 0xbe, 0xef, 0x00, 0x81];
    let mut map = BTreeMap::new();
    map.insert(raw_key.clone(), Entry::Bytes(raw_val.clone()));
    map.insert(b"count".to_vec(), Entry::Int(42));
    let original = Entry::Dict(map);

    let path = dir.path().join("sample.bencode");
    std::fs::write(&path, original.encode()).unwrap();

    let loaded = Entry::decode(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(loaded, original);
    let dict = loaded.as_dict().expect("dict");
    assert_eq!(
        dict.get(&raw_key).and_then(Entry::as_bytes),
        Some(raw_val.as_slice())
    );
    assert_eq!(loaded.get("count").and_then(Entry::as_int), Some(42));
}

/// Non-BMP UTF-8 (emoji) crosses the C ABI into libtorrent and back intact, and invalid UTF-8 bytes
/// in bencoded torrent strings decode cleanly via lossy conversion without panicking.
#[test]
fn test_utf8_emoji_and_invalid_utf8_boundaries() {
    let dir = TempDir::new("utf8-boundary");
    let emoji_name = "music_\u{1F3B5}_\u{1F680}.bin";
    let emoji_comment = "FrostWire \u{1F525} UTF-8 test";
    let file = dir.path().join(emoji_name);
    std::fs::write(&file, bytes(4096, 11)).unwrap();

    let raw = CreateTorrent::new()
        .piece_size(16384)
        .comment(emoji_comment)
        .creator("rlibtorrent \u{1F980}")
        .build(&file)
        .unwrap();
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    assert_eq!(info.name(), emoji_name);
    assert_eq!(info.comment(), emoji_comment);
    assert_eq!(info.creator(), "rlibtorrent \u{1F980}");

    // Patch comment in the bencoded dict with invalid UTF-8 bytes (0xff 0xfe): libtorrent/Rust
    // must decode cleanly without panicking and produce valid UTF-8 (sanitized or replacement).
    let mut top = Entry::decode(&raw).unwrap();
    let bad_bytes = vec![b'o', b'k', 0xff, 0xfe, b'!'];
    if let Entry::Dict(ref mut d) = top {
        d.insert(b"comment".to_vec(), Entry::Bytes(bad_bytes.clone()));
    }
    let bad_entry = Entry::decode(&top.encode()).unwrap();
    assert_eq!(
        bad_entry.get("comment").and_then(Entry::as_bytes),
        Some(bad_bytes.as_slice())
    );
    assert!(bad_entry.get("comment").and_then(Entry::as_str).is_none());

    let bad_utf8_info = TorrentInfo::from_bytes(&top.encode()).unwrap();
    let comment = bad_utf8_info.comment();
    assert!(comment.starts_with("ok"));
    assert!(comment.ends_with('!'));
}

/// Trackers with tiers can be authored, inspected, modified on `AddTorrentParams`, and re-encoded.
#[test]
fn test_torrent_info_trackers_tiers_clear_and_bencode() {
    let dir = TempDir::new("trackers");
    let file = dir.path().join("track.bin");
    std::fs::write(&file, bytes(8192, 22)).unwrap();

    let raw = CreateTorrent::new()
        .piece_size(16384)
        .tracker_in_tier("http://t0.example.test/announce", 0)
        .tracker_in_tier("http://t1.example.test/announce", 1)
        .build(&file)
        .unwrap();
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    let trackers = info.trackers();
    assert_eq!(trackers.len(), 2);
    assert_eq!(trackers[0].url, "http://t0.example.test/announce");
    assert_eq!(trackers[0].tier, 0);
    assert_eq!(trackers[1].url, "http://t1.example.test/announce");
    assert_eq!(trackers[1].tier, 1);

    let mut params = AddTorrentParams::from_bytes(&raw).unwrap();
    params
        .add_tracker("http://t2.example.test/announce", 2)
        .unwrap();
    let p_trackers = params.trackers();
    assert!(p_trackers
        .iter()
        .any(|(u, t)| u == "http://t2.example.test/announce" && *t == 2));

    // Re-encoding with edited announce-list preserves the info-hash while changing trackers.
    let mut entry = Entry::decode(&info.to_torrent_bytes()).unwrap();
    if let Entry::Dict(ref mut d) = entry {
        d.remove(&b"announce".to_vec());
        d.remove(&b"announce-list".to_vec());
        d.insert(
            b"announce".to_vec(),
            Entry::string("http://replaced.example.test/announce"),
        );
    }
    let updated = TorrentInfo::from_bytes(&entry.encode()).unwrap();
    assert_eq!(updated.info_hash(), info.info_hash());
    assert_eq!(updated.trackers().len(), 1);
    assert_eq!(
        updated.trackers()[0].url,
        "http://replaced.example.test/announce"
    );
}

/// `piece_size_for_req` works accurately on a v2-only torrent (including the shorter final piece).
#[test]
fn test_v2_only_torrent_piece_size_for_req() {
    let dir = TempDir::new("v2-req");
    let file = dir.path().join("v2.bin");
    std::fs::write(&file, bytes(40_000, 33)).unwrap();

    let raw = CreateTorrent::new()
        .piece_size(16384)
        .flags(CreateFlags::V2_ONLY)
        .build(&file)
        .unwrap();
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    assert!(info.info_hash().v2().is_some());
    assert!(info.info_hash().v1().is_none());
    assert_eq!(info.num_pieces(), 3);
    assert_eq!(info.piece_size_for_req(0), 16384);
    assert_eq!(info.piece_size_for_req(1), 16384);
    assert_eq!(info.piece_size_for_req(2), 40_000 - 32768);
}

/// Creating a hybrid torrent from a directory containing both `Stems/a.mp3` and `Stems.zip`
/// produces a valid hybrid torrent that decodes cleanly (frostwire#1550 / libtorrent#9183).
#[test]
fn test_hybrid_torrent_file_named_like_sibling_folder() {
    let dir = TempDir::new("hybrid-sibling");
    let album = dir.path().join("album");
    let stems = album.join("Stems");
    std::fs::create_dir_all(&stems).unwrap();
    std::fs::write(stems.join("a.mp3"), [1u8, 2, 3]).unwrap();
    std::fs::write(album.join("Stems.zip"), [4u8, 5, 6]).unwrap();

    let raw = CreateTorrent::new()
        .piece_size(16384)
        .build(&album)
        .unwrap();
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    assert!(info.info_hash().v1().is_some());
    assert!(info.info_hash().v2().is_some());
    assert!(info.num_files() >= 2);
}

/// `CreateTorrent::build_with_progress` reports every hashed piece in order, and an empty directory
/// is rejected cleanly.
#[test]
fn test_create_torrent_progress_callback_and_empty_dir_rejected() {
    let dir = TempDir::new("create-progress");
    let empty = dir.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(CreateTorrent::new().build(&empty).is_err());

    let file = dir.path().join("data.bin");
    std::fs::write(&file, bytes(16384 * 3 + 100, 44)).unwrap();
    let mut seen = Vec::new();
    let raw = CreateTorrent::new()
        .piece_size(16384)
        .build_with_progress(&file, |piece, total| {
            assert_eq!(total, 4);
            seen.push(piece);
        })
        .unwrap();
    let info = TorrentInfo::from_bytes(&raw).unwrap();
    assert_eq!(info.num_pieces(), 4);
    assert_eq!(seen.len(), 4);
    assert_eq!(seen, vec![0, 1, 2, 3]);
}

/// `SettingsPack` round-trips `disk_disable_copy_on_write`, `natpmp_gateway`,
/// `allow_multiple_connections_per_pid`, and `natpmp_lease_duration` across toggles and boundaries.
#[test]
fn test_settings_pack_cow_natpmp_and_multi_pid_round_trip() {
    let mut pack = SettingsPack::new();

    pack.set_bool(settings::bools::DISK_DISABLE_COPY_ON_WRITE, true)
        .unwrap();
    assert!(pack
        .get_bool(settings::bools::DISK_DISABLE_COPY_ON_WRITE)
        .unwrap());
    pack.set_bool(settings::bools::DISK_DISABLE_COPY_ON_WRITE, false)
        .unwrap();
    assert!(!pack
        .get_bool(settings::bools::DISK_DISABLE_COPY_ON_WRITE)
        .unwrap());

    pack.set_bool(settings::bools::ALLOW_MULTIPLE_CONNECTIONS_PER_PID, true)
        .unwrap();
    assert!(pack
        .get_bool(settings::bools::ALLOW_MULTIPLE_CONNECTIONS_PER_PID)
        .unwrap());

    for gw in ["", "192.168.1.1", "10.0.0.1"] {
        pack.set_str(settings::strings::NATPMP_GATEWAY, gw).unwrap();
        assert_eq!(pack.get_str(settings::strings::NATPMP_GATEWAY).unwrap(), gw);
    }

    for lease in [0, 3600, 7200] {
        pack.set_int(settings::ints::NATPMP_LEASE_DURATION, lease)
            .unwrap();
        assert_eq!(
            pack.get_int(settings::ints::NATPMP_LEASE_DURATION).unwrap(),
            lease
        );
    }
}

/// `SessionManager::peer_fingerprint` formats the FrostWire prefix with libtorrent's version digits,
/// and `peer_fingerprint` settings survive both full and sparse `SettingsPack` session starts.
#[test]
fn test_peer_fingerprint_helper_and_session_settings() {
    let fp = SessionManager::peer_fingerprint("FW");
    assert_eq!(fp.len(), 8);
    assert!(fp.starts_with("-FW") && fp.ends_with('-'));

    let mut full = loopback_settings();
    full.set_str(settings::strings::PEER_FINGERPRINT, &fp)
        .unwrap();
    assert_eq!(
        full.get_str(settings::strings::PEER_FINGERPRINT).unwrap(),
        fp
    );
    let s1 = Session::new(&full).unwrap();
    assert_eq!(
        s1.settings()
            .unwrap()
            .get_str(settings::strings::PEER_FINGERPRINT)
            .unwrap(),
        fp
    );

    let mut sparse = SettingsPack::new();
    sparse.clear();
    sparse
        .set_str(settings::strings::LISTEN_INTERFACES, "127.0.0.1:0")
        .unwrap();
    sparse
        .set_str(settings::strings::PEER_FINGERPRINT, "-MY1234-")
        .unwrap();
    let s2 = Session::new(&sparse).unwrap();
    assert_eq!(
        s2.settings()
            .unwrap()
            .get_str(settings::strings::PEER_FINGERPRINT)
            .unwrap(),
        "-MY1234-"
    );
}

/// `Session::from_state` rejects malformed/garbage bytes cleanly without panicking.
#[test]
fn test_session_from_state_rejects_garbage() {
    assert!(Session::from_state(b"not a bencoded session state", None).is_err());
    assert!(Session::from_state(b"", None).is_err());
}
