//! Mutable DHT items with ed25519 keys and sequence numbers, BEP 44 (jlibtorrent `Ed25519`,
//! `SessionManager.dhtPutItem(byte[], byte[], Entry, byte[])`, `dhtGetItem(byte[], byte[], int)`).
//!
//! A *mutable* item lives under the SHA-1 of a public key plus an optional *salt*, so one key can publish
//! many named items. Only the holder of the secret key can change it: every update is signed, and carries a
//! **sequence number** that must be higher than the stored one, so old values cannot replace new ones.
//!
//! The example:
//!
//! 1. creates an ed25519 key pair from a random seed (`ed25519::create_seed`, `create_keypair`); keep the seed
//!    to publish updates under the same key later;
//! 2. stores a value with sequence number 1 and reads it back;
//! 3. stores a new value with sequence number 2 and reads that;
//! 4. checks the signature of what it read, the way a reader should, using the BEP 44 signed message
//!    (`4:salt<len>:<salt>3:seqi<seq>e1:v<value>`);
//! 5. shows that a different salt is a different item.
//!
//! By default it uses a private two-node DHT over loopback and needs no network. With `--public` it uses the
//! real DHT (do not run that in CI):
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example dht_mutable_item
//! ```

mod common;

use common::{dht_node_from_args, hex};
use rlibtorrent::ed25519::{create_keypair, create_seed, verify};
use rlibtorrent::{Entry, MutableItem};
use std::time::Duration;

/// The message a BEP 44 signature covers.
fn signed_message(salt: &[u8], seq: i64, value: &Entry) -> Vec<u8> {
    let mut msg = Vec::new();
    if !salt.is_empty() {
        msg.extend(format!("4:salt{}:", salt.len()).bytes());
        msg.extend(salt);
    }
    msg.extend(format!("3:seqi{seq}e1:v").bytes());
    msg.extend(value.encode());
    msg
}

fn check(
    public: &[u8; 32],
    salt: &[u8],
    item: &MutableItem,
) -> Result<(), Box<dyn std::error::Error>> {
    let sig_bytes: Vec<u8> = (0..item.signature.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&item.signature[i..i + 2], 16))
        .collect::<Result<_, _>>()?;
    let signature: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "a signature has 64 bytes")?;
    let ok = verify(
        &signature,
        &signed_message(salt, item.seq, &item.item),
        public,
    );
    println!("  signature of seq {} verifies: {ok}", item.seq);
    assert!(ok);
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let node = dht_node_from_args()?;
    let timeout = Duration::from_secs(if node.public { 90 } else { 20 });

    let seed = create_seed();
    let (public, secret) = create_keypair(&seed);
    let salt = b"rlibtorrent-example";
    println!("public key {}", hex(&public));

    for (seq, text) in [(1, "first value"), (2, "second value")] {
        let value = Entry::string(text);
        let stored = node
            .manager
            .dht_put_mutable_item(&public, &secret, salt, seq, &value, timeout)?;
        println!("put seq {seq} ({text:?}) on {stored} node(s)");
        let item = node
            .manager
            .dht_get_mutable_item(&public, salt, timeout)?
            .ok_or("the DHT lost the item")?;
        println!("  got seq {} = {}", item.seq, item.item);
        assert_eq!((item.seq, &item.item), (seq, &value));
        check(&public, salt, &item)?;
    }

    // The same key with another salt is another item; a stale sequence number cannot overwrite a newer one.
    let other = node
        .manager
        .dht_get_mutable_item(&public, b"another salt", timeout)?;
    println!("same key, other salt: {other:?}");
    Ok(())
}
