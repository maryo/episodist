//! Helpers shared by the examples: a scratch directory, loopback sessions, a deterministic payload and a
//! two-node DHT on 127.0.0.1. Nothing here talks to the internet.
#![allow(dead_code)]

use rlibtorrent::{
    settings, AddTorrentParams, AlertCategory, CreateFlags, CreateTorrent, Session, SessionManager,
    SettingsPack, TorrentHandle,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A directory under the system temp dir that is removed when it goes out of scope.
pub struct Scratch(PathBuf);

impl Scratch {
    /// Creates `<tmp>/rlibtorrent-example-<label>-<pid>`.
    pub fn new(label: &str) -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!(
            "rlibtorrent-example-{label}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Scratch(dir))
    }

    /// The directory.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Settings for a session that only listens on 127.0.0.1 (random port): no DHT, LSD, UPnP or NAT-PMP, and
/// every alert category on so examples can watch everything.
pub fn loopback_settings() -> SettingsPack {
    fn build() -> rlibtorrent::Result<SettingsPack> {
        let mut p = SettingsPack::new();
        p.set_str(settings::strings::LISTEN_INTERFACES, "127.0.0.1:0")?;
        for name in [
            settings::bools::ENABLE_DHT,
            settings::bools::ENABLE_LSD,
            settings::bools::ENABLE_UPNP,
            settings::bools::ENABLE_NATPMP,
        ] {
            p.set_bool(name, false)?;
        }
        p.set_bool(settings::bools::ALLOW_MULTIPLE_CONNECTIONS_PER_IP, true)?;
        p.set_int(
            settings::ints::ALERT_MASK,
            i64::from(AlertCategory::ALL.bits()),
        )?;
        Ok(p)
    }
    build().expect("loopback settings are valid")
}

/// A loopback session whose listen port is known.
pub fn loopback_session() -> rlibtorrent::Result<Session> {
    let session = Session::new(&loopback_settings())?;
    wait_for_port(&session)?;
    Ok(session)
}

/// Blocks until the session listens (its port is not 0 any more).
pub fn wait_for_port(session: &Session) -> rlibtorrent::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while session.listen_port() == 0 {
        if Instant::now() > deadline {
            return Err(rlibtorrent::Error::Libtorrent(
                "the session did not start listening".into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Deterministic pseudo-random bytes, so a payload is the same on every run.
pub fn payload(len: usize, seed: u64) -> Vec<u8> {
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

/// Writes `<dir>/<name>` with `len` deterministic bytes and returns its path.
pub fn write_payload(dir: &Path, name: &str, len: usize) -> std::io::Result<PathBuf> {
    let path = dir.join(name);
    std::fs::write(&path, payload(len, 7))?;
    Ok(path)
}

/// Polls `done` every 100 ms until it returns true or `timeout` passes; true when it succeeded.
pub fn wait_until(timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    done()
}

/// Settings for a DHT node that lives on loopback only: no bootstrap nodes and the safety checks that
/// refuse 127.0.0.1 turned off. Real programs keep those checks on.
pub fn loopback_dht_settings() -> SettingsPack {
    fn build() -> rlibtorrent::Result<SettingsPack> {
        let mut p = loopback_settings();
        p.set_bool(settings::bools::ENABLE_DHT, true)?;
        p.set_str(settings::strings::DHT_BOOTSTRAP_NODES, "")?;
        for name in [
            settings::bools::DHT_RESTRICT_ROUTING_IPS,
            settings::bools::DHT_RESTRICT_SEARCH_IPS,
            settings::bools::DHT_IGNORE_DARK_INTERNET,
        ] {
            p.set_bool(name, false)?;
        }
        Ok(p)
    }
    build().expect("loopback DHT settings are valid")
}

/// Two managers whose DHT nodes know each other over loopback. Returns after the nodes had a moment to
/// exchange their first messages.
pub fn dht_pair() -> rlibtorrent::Result<(SessionManager, SessionManager)> {
    let a = SessionManager::start(&loopback_dht_settings())?;
    let b = SessionManager::start(&loopback_dht_settings())?;
    wait_for_port(a.session())?;
    wait_for_port(b.session())?;
    a.session()
        .add_dht_node("127.0.0.1", b.session().listen_port())?;
    b.session()
        .add_dht_node("127.0.0.1", a.session().listen_port())?;
    std::thread::sleep(Duration::from_secs(2));
    Ok((a, b))
}

/// A mebibyte-scale human readable size.
pub fn human(bytes: i64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    format!("{v:.1} {}", UNITS[unit])
}

/// A session that seeds one generated file over loopback, for examples that need a peer to talk to.
pub struct Seed {
    /// The seeding session; connect to `session.listen_port()` on 127.0.0.1.
    pub session: Session,
    /// The seeding torrent.
    pub handle: TorrentHandle,
    /// The bencoded `.torrent` file of the seeded content.
    pub torrent: Vec<u8>,
}

/// Creates `<scratch>/seed/<name>` with `size` bytes, builds its torrent (`flags` pick v1, v2 or hybrid) and
/// starts a loopback session that seeds it. Returns once the seed has finished checking its files.
pub fn start_seed(
    scratch: &Scratch,
    name: &str,
    size: usize,
    flags: CreateFlags,
) -> Result<Seed, Box<dyn std::error::Error>> {
    let dir = scratch.path().join("seed");
    std::fs::create_dir_all(&dir)?;
    let file = write_payload(&dir, name, size)?;
    let torrent = CreateTorrent::new()
        .piece_size(16 * 1024)
        .flags(flags)
        .build(&file)?;
    let session = loopback_session()?;
    let mut params = AddTorrentParams::from_bytes(&torrent)?;
    params.set_save_path(&dir.to_string_lossy())?;
    let handle = session.add_torrent(&params)?;
    if !wait_until(Duration::from_secs(30), || {
        handle.status().is_ok_and(|s| s.is_seeding)
    }) {
        return Err("the seed did not finish checking its files".into());
    }
    Ok(Seed {
        session,
        handle,
        torrent,
    })
}

/// Prints one progress line per second until the torrent finishes or `timeout` passes; true when it finished.
pub fn watch_until_finished(handle: &TorrentHandle, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match handle.status() {
            Ok(s) => {
                println!(
                    "  {:?} {:5.1}%  {} done, down {}/s, {} peers",
                    s.state,
                    s.progress * 100.0,
                    human(s.total_done),
                    human(i64::from(s.download_rate)),
                    s.num_peers
                );
                if s.is_finished {
                    return true;
                }
            }
            Err(e) => {
                println!("  status failed: {e}");
                return false;
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// The directory the save/resume examples share: `<tmp>/rlibtorrent-example-session`. It is not removed, so
/// the second example can read what the first one wrote.
pub fn session_dir() -> PathBuf {
    std::env::temp_dir().join("rlibtorrent-example-session")
}

/// Lower case hex of some bytes.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Where a DHT example runs: on the real mainline DHT (`--public`) or on a private two-node network over
/// loopback, which needs no internet and is the default.
pub struct DhtNode {
    /// The node the example talks through.
    pub manager: SessionManager,
    /// The second node of the private loopback network (kept alive while the example runs), `None` on the
    /// public DHT.
    pub peer: Option<SessionManager>,
    /// True when the real DHT is used.
    pub public: bool,
}

/// Starts a DHT node as selected on the command line: `--public` joins the real DHT through libtorrent's
/// default bootstrap nodes and waits for the routing table to fill; otherwise a private loopback pair is
/// used.
pub fn dht_node_from_args() -> rlibtorrent::Result<DhtNode> {
    if std::env::args().any(|a| a == "--public") {
        let mut pack = SettingsPack::new();
        pack.set_bool(settings::bools::ENABLE_DHT, true)?;
        let manager = SessionManager::start(&pack)?;
        println!("joining the public DHT (this can take a minute)...");
        if !wait_until(Duration::from_secs(120), || manager.stats().dht_nodes >= 8) {
            return Err(rlibtorrent::Error::Libtorrent(
                "the DHT routing table stayed nearly empty: is the internet reachable?".into(),
            ));
        }
        println!("routing table has {} nodes", manager.stats().dht_nodes);
        Ok(DhtNode {
            manager,
            peer: None,
            public: true,
        })
    } else {
        println!("using a private two-node DHT over loopback (pass --public for the real DHT)");
        let (manager, peer) = dht_pair()?;
        Ok(DhtNode {
            manager,
            peer: Some(peer),
            public: false,
        })
    }
}
