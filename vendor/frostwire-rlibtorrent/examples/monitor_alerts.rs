//! Monitoring torrents with alerts and status snapshots (jlibtorrent `AlertListener`, `TorrentStatus`,
//! `SessionManager.addListener`).
//!
//! libtorrent reports everything that happens as *alerts*. A `SessionManager` owns the one consumer of the
//! alert queue and hands every alert to each registered `AlertListener`, on its own thread, so several
//! components can watch the same session. A listener can say which alert types it wants (`types()`); the
//! default is all of them.
//!
//! This example registers two listeners (one for torrent lifecycle alerts, one for piece progress), starts a
//! download from a seed in the same process and prints what they see. It also reads a `TorrentStatus` and the
//! session statistics. It runs over loopback and needs no network.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example monitor_alerts
//! ```

mod common;

use common::{loopback_settings, start_seed, wait_until, Scratch};
use rlibtorrent::alert::ALERT_TYPES;
use rlibtorrent::{AddTorrentParams, Alert, AlertKind, AlertListener, CreateFlags, SessionManager};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Prints the lifecycle of torrents: added, state changes, metadata, finished.
struct Lifecycle;

impl AlertListener for Lifecycle {
    fn alert(&self, alert: &Alert) {
        match &alert.kind {
            AlertKind::AddTorrent { .. } => println!("[lifecycle] torrent added"),
            AlertKind::StateChanged { state, previous } => {
                println!("[lifecycle] state {previous:?} -> {state:?}");
            }
            AlertKind::MetadataReceived => println!("[lifecycle] metadata received"),
            AlertKind::TorrentFinished => println!("[lifecycle] torrent finished"),
            other => println!("[lifecycle] {other:?}"),
        }
    }

    fn types(&self) -> Option<Vec<i32>> {
        Some(ids(&[
            "add_torrent_alert",
            "state_changed_alert",
            "metadata_received_alert",
            "torrent_finished_alert",
        ]))
    }
}

/// Counts finished pieces.
struct Pieces(AtomicUsize);

impl AlertListener for Pieces {
    fn alert(&self, _alert: &Alert) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn types(&self) -> Option<Vec<i32>> {
        Some(ids(&["piece_finished_alert"]))
    }
}

/// The libtorrent type ids of alert classes, by name.
fn ids(names: &[&str]) -> Vec<i32> {
    ALERT_TYPES
        .iter()
        .filter(|(_, n)| names.contains(n))
        .map(|(i, _)| *i)
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new("monitor")?;
    let seed = start_seed(&scratch, "data.bin", 500_000, CreateFlags::NONE)?;

    let manager = SessionManager::start(&loopback_settings())?;
    let pieces = Arc::new(Pieces(AtomicUsize::new(0)));
    manager.add_listener(Arc::new(Lifecycle));
    manager.add_listener(pieces.clone());

    let dir = scratch.path().join("downloads");
    std::fs::create_dir_all(&dir)?;
    let handle = manager.download(&AddTorrentParams::from_bytes(&seed.torrent)?, &dir)?;
    handle.connect_peer("127.0.0.1", seed.session.listen_port(), 0, 0)?;

    if !wait_until(Duration::from_secs(60), || {
        handle.status().is_ok_and(|s| s.is_finished)
    }) {
        return Err("the download did not finish".into());
    }
    // Alerts travel through the dispatcher thread; give it a moment to deliver the last ones.
    std::thread::sleep(Duration::from_millis(500));

    let status = handle.status()?;
    println!();
    println!("status snapshot");
    println!("  state        {:?}", status.state);
    println!("  progress     {:.0}%", status.progress * 100.0);
    println!(
        "  downloaded   {} bytes (payload {})",
        status.total_download, status.total_payload_download
    );
    println!("  pieces       {}", status.num_pieces);
    println!("  seeds/peers  {}/{}", status.num_seeds, status.num_peers);
    println!(
        "piece alerts seen by the second listener: {}",
        pieces.0.load(Ordering::SeqCst)
    );

    let stats = manager.stats();
    println!(
        "session totals: {} bytes down, {} bytes up",
        stats.total_download, stats.total_upload
    );
    Ok(())
}
