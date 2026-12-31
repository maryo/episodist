//! Immutable DHT items, BEP 44 (jlibtorrent `SessionManager.dhtPutItem(Entry)`, `dhtGetItem(Sha1Hash, int)`).
//!
//! The DHT can store small bencoded values (up to 1000 bytes). An *immutable* item is addressed by the SHA-1
//! of its own bencoding, the `target`: whoever knows the target can fetch the value and check it hashes to the
//! target, and nobody can change it. `dht_put_item` stores a value and returns the target;
//! `dht_get_item` looks a target up. A value nobody stores simply comes back as `None`.
//!
//! By default the example uses a private two-node DHT over loopback and needs no network. With `--public` it
//! stores the value on the real DHT (do not run that in CI):
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example dht_immutable_item
//! cargo run -p frostwire-rlibtorrent --example dht_immutable_item -- --public
//! ```

mod common;

use common::dht_node_from_args;
use rlibtorrent::{Entry, Sha1Hash};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let node = dht_node_from_args()?;
    let timeout = Duration::from_secs(if node.public { 90 } else { 20 });

    // Any bencoded value works; a dictionary is typical.
    let value = Entry::dict()
        .with("greeting", Entry::string("hello from rlibtorrent"))
        .with("answer", Entry::Int(42));
    println!("storing {} bytes: {value}", value.encode().len());

    let (target, stored) = node.manager.dht_put_item(&value, timeout)?;
    println!("target {target} stored on {stored} node(s)");

    match node.manager.dht_get_item(&target, timeout)? {
        Some(found) => {
            println!("fetched it back: {found}");
            assert_eq!(found, value);
        }
        None => println!("the DHT did not return the item"),
    }

    // A target nobody stored:
    let nothing = node.manager.dht_get_item(&Sha1Hash([0x11; 20]), timeout)?;
    println!("an unknown target gives {nothing:?}");
    Ok(())
}
