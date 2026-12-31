//! IntSeries, TorrentStats fed by real state updates, and the small enums.

mod common;

use common::{bytes, loopback_session, wait_for_alert, TempDir};
use rlibtorrent::enums::{
    MoveFlags, Operation, PortmapTransport, Priority, SocketType, StorageMode,
};
use rlibtorrent::series::{IntSeries, SeriesMetric, TorrentStats};
use rlibtorrent::{AddTorrentParams, AlertKind, CreateFlags, CreateTorrent, Sha1Hash, StatusFlags};
use std::time::Duration;

#[test]
fn test_int_series_keeps_the_newest_samples_in_order() {
    let mut s = IntSeries::new(4);
    assert_eq!(
        (s.size(), s.last(), s.get(0), s.capacity()),
        (0, 0, None, 4)
    );
    for v in 1..=3 {
        s.add(v);
    }
    assert_eq!(s.to_vec(), vec![1, 2, 3]);
    for v in 4..=9 {
        s.add(v);
    }
    assert_eq!(s.to_vec(), vec![6, 7, 8, 9]);
    assert_eq!(
        (s.size(), s.last(), s.get(0), s.get(3), s.get(4)),
        (4, 9, Some(6), Some(9), None)
    );
    assert_eq!(IntSeries::new(0).capacity(), 1);
}

#[test]
fn test_torrent_stats_follow_state_updates_of_its_own_torrent_only() {
    let d = TempDir::new("series");
    let root = d.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.bin"), bytes(40_000, 1)).unwrap();
    let t = CreateTorrent::new()
        .flags(CreateFlags::V1_ONLY)
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let s = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(d.path().to_str().unwrap()).unwrap();
    let h = s.add_torrent(&p).unwrap();
    let hash = Sha1Hash(*h.info_hash().unwrap().v1().unwrap());
    let mut mine = TorrentStats::new(hash, 5);
    let mut other = TorrentStats::new(Sha1Hash([7; 20]), 5);
    assert_eq!(mine.state(), rlibtorrent::TorrentState::CheckingFiles);
    assert!(!mine.is_seeding() && mine.total_done() == 0);
    let (checked, _) = wait_for_alert(&s, Duration::from_secs(20), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(checked);
    for _ in 0..3 {
        s.post_torrent_updates(StatusFlags::ALL).unwrap();
        let (ok, alerts) = wait_for_alert(&s, Duration::from_secs(20), |a| {
            matches!(a.kind, AlertKind::StateUpdate { .. })
        });
        assert!(ok);
        // Only changed torrents are reported; ask for this one explicitly so every round has a sample.
        h.post_status(StatusFlags::ALL).unwrap();
        let (ok2, more) = wait_for_alert(&s, Duration::from_secs(20), |a| {
            matches!(a.kind, AlertKind::StateUpdate { .. })
        });
        assert!(ok2);
        let alerts: Vec<_> = alerts.into_iter().chain(more).collect();
        for a in alerts {
            if let AlertKind::StateUpdate { statuses } = a.kind {
                for st in &statuses {
                    mine.update(st);
                    other.update(st);
                }
            }
        }
    }
    assert!(mine.series(SeriesMetric::Time).size() >= 1);
    assert!(mine.last(SeriesMetric::Time) > 1_600_000_000_000);
    assert_eq!(
        mine.series(SeriesMetric::DownloadRate).size(),
        mine.series(SeriesMetric::Time).size()
    );
    assert_eq!(mine.last(SeriesMetric::UploadRate), 0);
    assert!(mine.is_seeding() && mine.is_finished());
    assert_eq!(
        (
            mine.total_done(),
            mine.total_wanted(),
            mine.total_wanted_done()
        ),
        (40_000, 40_000, 40_000)
    );
    assert_eq!(mine.progress_ppm(), 1_000_000);
    assert_eq!(mine.num_pieces(), 3);
    assert!(!mine.is_paused() && !mine.is_sequential_download());
    assert_eq!(mine.state(), rlibtorrent::TorrentState::Seeding);
    assert!(mine.progress() > 0.99);
    let _ = (
        mine.total_download(),
        mine.total_upload(),
        mine.total_payload_download(),
        mine.total_payload_upload(),
        mine.all_time_upload(),
        mine.all_time_download(),
        mine.download_rate(),
        mine.upload_rate(),
        mine.download_payload_rate(),
        mine.upload_payload_rate(),
        mine.num_seeds(),
        mine.num_peers(),
        mine.list_seeds(),
        mine.list_peers(),
        mine.num_connections(),
        mine.need_save_resume(),
    );
    assert_eq!(
        other.series(SeriesMetric::Time).size(),
        0,
        "a status for another torrent is ignored"
    );
    assert_eq!(mine.max_samples(), 5);
}

#[test]
fn test_priority_round_trip_and_array() {
    for v in 0..=7u8 {
        assert_eq!(Priority::from_raw(v).to_raw(), v);
    }
    assert_eq!(Priority::from_raw(200), Priority::Top);
    assert_eq!(Priority::Normal.array(3), vec![4, 4, 4]);
    assert!(Priority::Low < Priority::Top);
}

#[test]
fn test_small_enums_map_libtorrent_numbers() {
    assert_eq!(StorageMode::from_raw(1), Some(StorageMode::Sparse));
    assert_eq!(StorageMode::from_raw(0).map(StorageMode::to_raw), Some(0));
    assert_eq!(StorageMode::from_raw(9), None);
    assert_eq!(MoveFlags::DontReplace.to_raw(), 2);
    assert_eq!(SocketType::from_raw(3), Some(SocketType::Utp));
    assert_eq!(SocketType::from_raw(99), None);
    assert_eq!(PortmapTransport::from_raw(1), Some(PortmapTransport::Upnp));
    assert_eq!(PortmapTransport::from_raw(5), None);
    assert_eq!(Operation::from_raw(1000), Operation::Unknown);
    assert_eq!(Operation::from_raw(46).native_name(), "file_truncate");
    assert_eq!(format!("{}", Operation::SockBind), "sock_bind");
}

#[test]
fn test_status_storage_mode_maps_through_the_enum() {
    let s = loopback_session();
    let mut p =
        AddTorrentParams::from_magnet(&format!("magnet:?xt=urn:btih:{}", "12".repeat(20))).unwrap();
    p.set_save_path("/tmp").unwrap();
    let h = s.add_torrent(&p).unwrap();
    assert_eq!(
        StorageMode::from_raw(h.status().unwrap().storage_mode),
        Some(StorageMode::Sparse)
    );
}

#[test]
fn test_close_reason_maps_numbers_and_names() {
    use rlibtorrent::enums::CloseReason;
    assert_eq!(CloseReason::from_raw(0), CloseReason::None);
    assert_eq!(CloseReason::from_raw(1).native_name(), "duplicate_peer_id");
    assert_eq!(CloseReason::from_raw(288).native_name(), "pex_too_frequent");
    assert_eq!(CloseReason::from_raw(5000), CloseReason::Unknown);
    assert_eq!(CloseReason::Unknown.native_name(), "unknown");
}

#[test]
fn test_force_reannounce_accepts_the_reannounce_flags() {
    let s = loopback_session();
    let mut p =
        AddTorrentParams::from_magnet(&format!("magnet:?xt=urn:btih:{}", "34".repeat(20))).unwrap();
    p.set_save_path("/tmp").unwrap();
    let h = s.add_torrent(&p).unwrap();
    h.force_reannounce_with(
        0,
        -1,
        rlibtorrent::REANNOUNCE_IGNORE_MIN_INTERVAL | rlibtorrent::REANNOUNCE_HIGH_PRIORITY,
    )
    .unwrap();
}

#[test]
fn test_every_operation_and_close_reason_number_round_trips_to_a_name() {
    use rlibtorrent::enums::CloseReason;
    let mut ops = std::collections::HashSet::new();
    for n in 0..60 {
        let op = Operation::from_raw(n);
        if op != Operation::Unknown || n == 0 {
            assert!(
                ops.insert(op.native_name()),
                "duplicate name for operation {n}"
            );
        }
    }
    assert_eq!(
        ops.len(),
        47,
        "libtorrent defines 47 operations at this revision"
    );
    let known: Vec<_> = (0..300)
        .map(CloseReason::from_raw)
        .filter(|r| *r != CloseReason::Unknown)
        .collect();
    assert_eq!(
        known.len(),
        50,
        "close_reason.hpp defines 50 reasons at this revision"
    );
    let names: std::collections::HashSet<_> = known.iter().map(|r| r.native_name()).collect();
    assert_eq!(names.len(), 50);
    for s in 0..10 {
        assert!(SocketType::from_raw(s).is_some());
    }
    for p in 0..=7u8 {
        assert_eq!(Priority::from_raw(p) as u8, p);
    }
}
