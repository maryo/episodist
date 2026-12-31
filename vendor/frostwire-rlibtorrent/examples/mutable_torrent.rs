//! Mutable torrents, BEP 46: a torrent pointer that can be updated (jlibtorrent `Ed25519`,
//! `SessionManager.dhtPutItem` and `dhtGetItem` for mutable items, `AddTorrentParams.parseMagnetUri`).
//!
//! A magnet link names one fixed torrent. BEP 46 adds a level of indirection: the publisher stores a small
//! **mutable DHT item** (BEP 44) under their public key (and an optional salt, the "feed name"), whose value
//! is `{"ih": <20 byte info hash>}`. Followers who know only the public key and the salt look the item up to
//! find *the current torrent*, and look again later to notice when the publisher has replaced it with a new
//! one, for example a new release of a data set. Only the key holder can update the pointer, and a higher
//! sequence number always wins.
//!
//! The example runs the whole story over a private loopback DHT of three nodes, with no network:
//!
//! 1. the publisher seeds `release-1`, publishes the pointer with sequence number 1;
//! 2. a follower resolves the pointer, builds a magnet link from the info hash it found, and downloads it;
//! 3. the publisher seeds `release-2` and updates the pointer (sequence number 2);
//! 4. the follower resolves the pointer again, sees a new info hash and downloads the new release.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example mutable_torrent
//! ```

mod common;

use common::{hex, loopback_dht_settings, wait_for_port, wait_until, write_payload, Scratch};
use rlibtorrent::ed25519::{create_keypair, create_seed};
use rlibtorrent::{AddTorrentParams, CreateFlags, CreateTorrent, Entry, SessionManager};
use std::path::Path;
use std::time::Duration;

const FEED: &[u8] = b"datasets/weather";
const TIMEOUT: Duration = Duration::from_secs(20);

/// Creates `<dir>/<name>`, builds its torrent and seeds it in `publisher`; returns the 20 byte info hash.
fn publish_release(
    publisher: &SessionManager,
    dir: &Path,
    name: &str,
    size: usize,
) -> Result<[u8; 20], Box<dyn std::error::Error>> {
    let file = write_payload(dir, name, size)?;
    let torrent = CreateTorrent::new()
        .piece_size(16 * 1024)
        .flags(CreateFlags::V1_ONLY)
        .build(&file)?;
    let mut params = AddTorrentParams::from_bytes(&torrent)?;
    params.set_save_path(&dir.to_string_lossy())?;
    let handle = publisher.session().add_torrent(&params)?;
    wait_until(Duration::from_secs(30), || {
        handle.status().is_ok_and(|s| s.is_seeding)
    });
    Ok(*handle.info_hash()?.v1().ok_or("no v1 hash")?)
}

/// Resolves the pointer: the info hash the publisher currently advertises, with its sequence number.
fn resolve(
    follower: &SessionManager,
    public: &[u8; 32],
) -> Result<([u8; 20], i64), Box<dyn std::error::Error>> {
    let item = follower
        .dht_get_mutable_item(public, FEED, TIMEOUT)?
        .ok_or("no pointer found")?;
    let ih = item
        .item
        .get("ih")
        .and_then(Entry::as_bytes)
        .ok_or("the item has no ih key")?;
    Ok((ih.try_into().map_err(|_| "ih is not 20 bytes")?, item.seq))
}

/// Downloads a torrent given only its info hash (a magnet link), from the publisher.
fn download(
    follower: &SessionManager,
    ih: &[u8; 20],
    from_port: u16,
    dir: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let uri = format!("magnet:?xt=urn:btih:{}", hex(ih));
    let handle = follower.download(&AddTorrentParams::from_magnet(&uri)?, dir)?;
    handle.connect_peer("127.0.0.1", from_port, 0, 0)?;
    if wait_until(Duration::from_secs(60), || {
        handle.status().is_ok_and(|s| s.is_finished)
    }) {
        println!("  downloaded {}", handle.status()?.name);
        Ok(())
    } else {
        Err("the download did not finish".into())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new("mutable-torrent")?;
    let publisher_dir = scratch.path().join("publisher");
    let follower_dir = scratch.path().join("follower");
    std::fs::create_dir_all(&publisher_dir)?;
    std::fs::create_dir_all(&follower_dir)?;

    // Three DHT nodes on loopback: publisher, a relay that stores items, and the follower.
    let nodes: Vec<SessionManager> = (0..3)
        .map(|_| SessionManager::start(&loopback_dht_settings()))
        .collect::<Result<_, _>>()?;
    nodes.iter().try_for_each(|n| wait_for_port(n.session()))?;
    for a in &nodes {
        for b in &nodes {
            if !std::ptr::eq(a, b) {
                a.session()
                    .add_dht_node("127.0.0.1", b.session().listen_port())?;
            }
        }
    }
    std::thread::sleep(Duration::from_secs(2));
    let (publisher, follower) = (&nodes[0], &nodes[2]);
    let publisher_port = publisher.session().listen_port();

    let (public, secret) = create_keypair(&create_seed());
    println!(
        "feed key {} salt {:?}",
        hex(&public),
        String::from_utf8_lossy(FEED)
    );

    for (release, size) in [(1, 200_000), (2, 260_000)] {
        println!("publisher: seeding release-{release} and publishing the pointer (seq {release})");
        let ih = publish_release(
            publisher,
            &publisher_dir,
            &format!("release-{release}.bin"),
            size,
        )?;
        let pointer = Entry::dict().with("ih", Entry::Bytes(ih.to_vec()));
        publisher.dht_put_mutable_item(
            &public,
            &secret,
            FEED,
            i64::from(release),
            &pointer,
            TIMEOUT,
        )?;

        println!("follower: resolving the pointer");
        let (found, seq) = resolve(follower, &public)?;
        println!("  seq {seq} points at {}", hex(&found));
        assert_eq!((found, seq), (ih, i64::from(release)));
        download(follower, &found, publisher_port, &follower_dir)?;
    }
    println!(
        "the follower now has: {:?}",
        std::fs::read_dir(&follower_dir)?
            .flatten()
            .map(|e| e.file_name())
            .collect::<Vec<_>>()
    );
    Ok(())
}
