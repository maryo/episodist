//! Using I2P: settings, an I2P-only torrent, and how the router must be reachable (jlibtorrent
//! `SettingsPack` I2P settings, `PeerNetworks`, `TorrentFlags.I2P_TORRENT`, `PeerInfo.i2pAddress`).
//!
//! libtorrent does not contain an I2P router. It talks to one over the **SAM bridge** (Simple Anonymous
//! Messaging), a plain TCP service of the router:
//!
//! * *i2pd*: enable it in `i2pd.conf` (`[sam] enabled = true`, address `127.0.0.1`, port `7656`; it is
//!   enabled by default in current i2pd packages);
//! * *Java I2P*: start the "SAM application bridge" in the router console under Clients (port `7656`).
//!
//! The session needs two settings, `i2p_hostname` (the router's address) and `i2p_port` (the SAM port, 7656),
//! and then opens a SAM session by itself. The tunnels can be tuned with `i2p_inbound_quantity`,
//! `i2p_outbound_quantity` and the matching `*_length` settings (more or longer tunnels trade speed for
//! anonymity). The router must be running *and finished bootstrapping* (it needs a few minutes the first time)
//! or the session reports `I2p` alerts with an error.
//!
//! Which peers a torrent may use is chosen **per torrent** with `PeerNetworks`:
//!
//! * `I2pOnly`: only I2P peers (safe against leaking your IP address through clearnet connections);
//! * `ClearnetOnly`: no I2P at all;
//! * `Mixed`: both;
//! * `Auto` (the default): a torrent that has an `.i2p` tracker is an *I2P torrent* (`I2P_TORRENT` flag, set
//!   automatically) and uses only I2P unless the session setting `allow_i2p_mixed` is on; any other torrent
//!   uses both.
//!
//! The choice is made when the torrent is added and cannot be changed afterwards. It is saved in the torrent's
//! resume data.
//!
//! The example always shows the settings and an I2P-only torrent's flags (no router needed). If a SAM bridge
//! answers on `127.0.0.1:7656` (or the host and port given as arguments) it also starts a session with I2P
//! enabled and reports what the router does for a few seconds. Do not run it in CI.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example i2p
//! cargo run -p frostwire-rlibtorrent --example i2p -- 127.0.0.1 7656
//! ```

mod common;

use common::{human, loopback_settings, start_seed, Scratch};
use rlibtorrent::{
    settings, AddTorrentParams, AlertKind, CreateFlags, PeerNetworks, Session, SettingsPack,
};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// True when something accepts TCP connections at `host:port` (a SAM bridge is expected there).
fn sam_reachable(host: &str, port: u16) -> bool {
    (host, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .is_some_and(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok())
}

/// The I2P related settings for a session that uses the router at `host:port`.
fn i2p_settings(
    mut pack: SettingsPack,
    host: &str,
    port: u16,
) -> rlibtorrent::Result<SettingsPack> {
    pack.set_str(settings::strings::I2P_HOSTNAME, host)?;
    pack.set_int(settings::ints::I2P_PORT, i64::from(port))?;
    // Two tunnels each way, three hops (the default is 3 hops); fewer tunnels start faster.
    pack.set_int(settings::ints::I2P_INBOUND_QUANTITY, 2)?;
    pack.set_int(settings::ints::I2P_OUTBOUND_QUANTITY, 2)?;
    pack.set_int(settings::ints::I2P_INBOUND_LENGTH, 3)?;
    pack.set_int(settings::ints::I2P_OUTBOUND_LENGTH, 3)?;
    // Never let an I2P torrent fall back to clearnet peers on its own.
    pack.set_bool(settings::bools::ALLOW_I2P_MIXED, false)?;
    Ok(pack)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let host = args.first().map_or("127.0.0.1", String::as_str).to_string();
    let port: u16 = args.get(1).map_or(Ok(7656), |p| p.parse())?;

    // 1. The settings: these do not need a router.
    let pack = i2p_settings(SettingsPack::new(), &host, port)?;
    println!(
        "i2p settings: hostname {:?}, port {}, tunnels {} in / {} out, mixed {}",
        pack.get_str(settings::strings::I2P_HOSTNAME)?,
        pack.get_int(settings::ints::I2P_PORT)?,
        pack.get_int(settings::ints::I2P_INBOUND_QUANTITY)?,
        pack.get_int(settings::ints::I2P_OUTBOUND_QUANTITY)?,
        pack.get_bool(settings::bools::ALLOW_I2P_MIXED)?,
    );

    // 2. An I2P-only torrent: the choice is part of the params. A loopback session without a router is
    //    enough to see how the torrent is flagged.
    let scratch = Scratch::new("i2p")?;
    let seed = start_seed(&scratch, "secret.bin", 100_000, CreateFlags::NONE)?;
    let mut params = AddTorrentParams::from_bytes(&seed.torrent)?;
    params.set_save_path(&scratch.path().join("downloads").to_string_lossy())?;
    params.set_peer_networks(PeerNetworks::I2pOnly);
    // A tracker whose host ends in .i2p also flags the torrent as an I2P torrent when it is added.
    params.add_tracker("http://example.b32.i2p/announce", 0)?;
    println!("params ask for {:?}", params.peer_networks());

    let local = Session::new(&loopback_settings())?;
    let handle = local.add_torrent(&params)?;
    println!(
        "torrent flags: networks {:?}, is_i2p_torrent {}, allows i2p {}, allows clearnet {}",
        handle.peer_networks(),
        handle.is_i2p_torrent(),
        handle.has_flag(rlibtorrent::TorrentFlags::ALLOW_I2P_PEERS),
        handle.has_flag(rlibtorrent::TorrentFlags::ALLOW_CLEARNET_PEERS),
    );
    drop(local);

    // 3. A real I2P session, only when a router is there.
    if !sam_reachable(&host, port) {
        println!();
        println!("no SAM bridge answers at {host}:{port}, so no I2P session is started.");
        println!("start i2pd or Java I2P with SAM enabled (see the header of this example) and run again.");
        return Ok(());
    }
    println!();
    println!("SAM bridge found at {host}:{port}: starting a session with I2P enabled");
    let session = Session::new(&i2p_settings(loopback_settings(), &host, port)?)?;
    let handle = session.add_torrent(&params)?;
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        session.wait_for_alert(Duration::from_millis(500));
        for alert in session.pop_alerts() {
            if matches!(alert.kind, AlertKind::Other { .. })
                && alert.message.to_lowercase().contains("i2p")
            {
                println!("  i2p alert: {}", alert.message);
            }
        }
    }
    let status = handle.status()?;
    println!(
        "connected peers: {} (an I2P peer shows as <hash>.b32.i2p, see PeerInfo::i2p_address); downloaded {}",
        status.num_peers,
        human(status.total_download)
    );
    Ok(())
}
