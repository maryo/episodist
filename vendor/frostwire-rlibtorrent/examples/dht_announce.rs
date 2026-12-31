//! Announcing to the DHT and finding peers (jlibtorrent `SessionManager.dhtAnnounce`, `dhtGetPeers`).
//!
//! The mainline DHT (BEP 5) is a distributed index from an *info hash* to the addresses of peers that have
//! that torrent. `Session::dht_announce(hash, port, flags)` tells the nodes closest to the hash that this
//! machine serves it on `port`; `SessionManager::dht_get_peers` asks those nodes who else announced. Normally
//! libtorrent does this for every torrent by itself; calling it directly is useful for tools and tests.
//!
//! The announce flags are `DHT_ANNOUNCE_SEED` (say we are a seed), `DHT_ANNOUNCE_IMPLIED_PORT` (use the UDP
//! source port of the announce as the port) and `DHT_ANNOUNCE_SSL_TORRENT`.
//!
//! By default the example uses a private two-node DHT over loopback and needs no network. With `--public` it
//! joins the real DHT (do not run that in CI):
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example dht_announce
//! cargo run -p frostwire-rlibtorrent --example dht_announce -- --public 0123456789abcdef0123456789abcdef01234567
//! ```

mod common;

use common::dht_node_from_args;
use rlibtorrent::{Sha1Hash, DHT_ANNOUNCE_SEED};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // An optional 40 digit info hash on the command line, otherwise a made up one.
    let hash: Sha1Hash = match std::env::args().skip(1).find(|a| a.len() == 40) {
        Some(hex) => hex.parse()?,
        None => Sha1Hash([0x5a; 20]),
    };
    let node = dht_node_from_args()?;
    println!("announcing {hash} on port 4242 as a seed");
    node.manager
        .session()
        .dht_announce(&hash.0, 4242, DHT_ANNOUNCE_SEED)?;
    // The announce is a lookup followed by a store on the closest nodes; give it a moment.
    std::thread::sleep(Duration::from_secs(if node.public { 10 } else { 2 }));

    let peers = node.manager.dht_get_peers(&hash, Duration::from_secs(60))?;
    println!("the DHT knows {} peer(s) for {hash}:", peers.len());
    for (ip, port) in &peers {
        println!("  {ip}:{port}");
    }
    if !node.public {
        assert!(
            peers.iter().any(|(_, port)| *port == 4242),
            "our own announce should be found"
        );
    }
    Ok(())
}
