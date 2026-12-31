//! Shared helpers for the integration tests: temp dirs, loopback sessions, alert pumping.
#![allow(dead_code)]

use rlibtorrent::{settings, Alert, AlertCategory, Session, SettingsPack};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A directory under the system temp dir, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rlt-test-{}-{label}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Settings for a session that only talks over loopback: no DHT, LSD, UPnP, NAT-PMP or trackers.
pub fn loopback_settings() -> SettingsPack {
    let mut p = SettingsPack::new();
    p.set_str(settings::strings::LISTEN_INTERFACES, "127.0.0.1:0")
        .unwrap();
    for name in [
        settings::bools::ENABLE_DHT,
        settings::bools::ENABLE_LSD,
        settings::bools::ENABLE_UPNP,
        settings::bools::ENABLE_NATPMP,
    ] {
        p.set_bool(name, false).unwrap();
    }
    p.set_bool(settings::bools::ALLOW_MULTIPLE_CONNECTIONS_PER_IP, true)
        .unwrap();
    p.set_int(
        settings::ints::ALERT_MASK,
        i64::from(AlertCategory::ALL.bits()),
    )
    .unwrap();
    p
}

/// A loopback session whose listen port is known (waits for the listen alert is not needed: the port is
/// polled).
pub fn loopback_session() -> Session {
    let s = Session::new(&loopback_settings()).expect("session");
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.listen_port() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_ne!(s.listen_port(), 0, "session did not start listening");
    s
}

/// Pops alerts until `pred` accepts one or the timeout passes; returns every alert seen (the match last).
pub fn wait_for_alert(
    s: &Session,
    timeout: Duration,
    mut pred: impl FnMut(&Alert) -> bool,
) -> (bool, Vec<Alert>) {
    let deadline = Instant::now() + timeout;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        s.wait_for_alert(Duration::from_millis(100));
        for a in s.pop_alerts() {
            let hit = pred(&a);
            seen.push(a);
            if hit {
                return (true, seen);
            }
        }
    }
    (false, seen)
}

/// Deterministic pseudo-random bytes (no rand dependency).
pub fn bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Waits until a removed torrent's handle reports invalid. libtorrent posts `TorrentRemoved` before it
/// has released the torrent object, so the handle turns invalid a moment after the alert.
pub fn wait_until_invalid(h: &rlibtorrent::TorrentHandle) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.is_valid() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !h.is_valid(),
        "the handle stayed valid after the torrent was removed"
    );
}
