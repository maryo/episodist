//! Criterion benchmarks of the hot paths: alert polling, status snapshots, bencode decoding.
//!
//! Run with `make bench`. The session benches use one loopback session with a seeded torrent.

use criterion::{criterion_group, criterion_main, Criterion};
use rlibtorrent::{
    settings, AddTorrentParams, AlertCategory, CreateTorrent, Entry, Session, SettingsPack,
};
use std::time::Duration;

fn session_with_torrent() -> (Session, rlibtorrent::TorrentHandle, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("rlt-bench-{}", std::process::id()));
    let root = dir.join("payload");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("f.bin"), vec![7u8; 200_000]).unwrap();
    let torrent = CreateTorrent::new()
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();
    let mut pack = SettingsPack::new();
    pack.set_str(settings::strings::LISTEN_INTERFACES, "127.0.0.1:0")
        .unwrap();
    for n in [
        settings::bools::ENABLE_DHT,
        settings::bools::ENABLE_LSD,
        settings::bools::ENABLE_UPNP,
        settings::bools::ENABLE_NATPMP,
    ] {
        pack.set_bool(n, false).unwrap();
    }
    pack.set_int(
        settings::ints::ALERT_MASK,
        i64::from(AlertCategory::ALL.bits()),
    )
    .unwrap();
    let session = Session::new(&pack).unwrap();
    let mut p = AddTorrentParams::from_bytes(&torrent).unwrap();
    p.set_save_path(dir.to_str().unwrap()).unwrap();
    let handle = session.add_torrent(&p).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    (session, handle, dir)
}

fn benches(c: &mut Criterion) {
    let (session, handle, dir) = session_with_torrent();
    c.bench_function("torrent_handle_status", |b| {
        b.iter(|| handle.status().unwrap())
    });
    c.bench_function("torrent_handle_status_cheap", |b| {
        b.iter(|| handle.status_with(rlibtorrent::StatusFlags::NONE).unwrap())
    });
    c.bench_function("session_pop_alerts_empty", |b| {
        b.iter(|| session.pop_alerts())
    });
    c.bench_function("post_updates_and_pop", |b| {
        b.iter(|| {
            handle.post_status(rlibtorrent::StatusFlags::ALL).unwrap();
            session.wait_for_alert(Duration::from_millis(20));
            session.pop_alerts()
        })
    });
    let torrent = Entry::dict()
        .with("announce", Entry::string("http://tracker.invalid/announce"))
        .with(
            "info",
            Entry::dict()
                .with("name", Entry::string("x"))
                .with("pieces", Entry::Bytes(vec![0; 20_000])),
        )
        .encode();
    c.bench_function("entry_decode_torrent_like", |b| {
        b.iter(|| Entry::decode(&torrent).unwrap())
    });
    drop((session, handle));
    let _ = std::fs::remove_dir_all(dir);
}

#[allow(missing_docs)]
mod group {
    use super::*;
    criterion_group!(hot_paths, benches);
}
use group::hot_paths;
criterion_main!(hot_paths);
