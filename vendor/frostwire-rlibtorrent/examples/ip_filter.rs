//! Blocking addresses and ports (jlibtorrent `IpFilter`, `SessionHandle.ipFilter`, `port_filter`).
//!
//! An `IpFilter` holds address ranges with a verdict (allowed or blocked). Installed on a session with
//! `Session::set_ip_filter`, it stops libtorrent from connecting to blocked peers and from accepting
//! connections from them: the usual way to apply a blocklist. Port filters (`port_filter_add_rule`) do the
//! same for remote ports; the default in a client is to block ports below 1024 except 80 and 443, so a torrent
//! cannot be used to probe services on the machine.
//!
//! The example builds a filter, queries it, installs it on a session, and shows that a download from a seed
//! on 127.0.0.1 stops making progress while 127.0.0.1 is blocked, and continues when the block is lifted. It
//! needs no network.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example ip_filter
//! ```

mod common;

use common::{loopback_session, start_seed, wait_until, Scratch};
use rlibtorrent::{AddTorrentParams, CreateFlags, IpFilter};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. The filter as a value.
    let mut filter = IpFilter::new();
    filter.block("10.0.0.0", "10.255.255.255")?; // a private network
    filter.block("2001:db8::", "2001:db8::ffff")?; // an IPv6 range
    filter.add_rule("10.1.0.0", "10.1.255.255", false)?; // except one subnet: later rules win
    for ip in ["10.2.3.4", "10.1.2.3", "8.8.8.8", "2001:db8::1"] {
        println!("{ip:<14} blocked: {}", filter.is_blocked(ip)?);
    }

    // 2. The filter on a session: a downloader that may not talk to the seed on loopback.
    let scratch = Scratch::new("ip-filter")?;
    let seed = start_seed(&scratch, "data.bin", 200_000, CreateFlags::NONE)?;
    let session = loopback_session()?;
    let mut blocked = IpFilter::new();
    blocked.block("127.0.0.0", "127.255.255.255")?;
    session.set_ip_filter(&blocked)?;
    println!(
        "session filter blocks 127.0.0.1: {}",
        session.ip_filter()?.is_blocked("127.0.0.1")?
    );

    let mut params = AddTorrentParams::from_bytes(&seed.torrent)?;
    params.set_save_path(&scratch.path().join("downloads").to_string_lossy())?;
    let handle = session.add_torrent(&params)?;
    handle.connect_peer("127.0.0.1", seed.session.listen_port(), 0, 0)?;
    let got_data = wait_until(Duration::from_secs(4), || {
        handle.status().is_ok_and(|s| s.total_done > 0)
    });
    println!("after 4 seconds with the filter: any data? {got_data}");

    // 3. Lift the block (an empty filter allows everything) and connect again.
    session.set_ip_filter(&IpFilter::new())?;
    handle.connect_peer("127.0.0.1", seed.session.listen_port(), 0, 0)?;
    let finished = wait_until(Duration::from_secs(60), || {
        handle.status().is_ok_and(|s| s.is_finished)
    });
    println!("after lifting the block: finished? {finished}");
    assert!(!got_data && finished);
    Ok(())
}
