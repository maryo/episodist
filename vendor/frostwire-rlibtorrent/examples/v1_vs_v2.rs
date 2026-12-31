//! v1, v2 and hybrid torrents: what an info hash is and how the three kinds differ
//! (jlibtorrent `InfoHash`, `Sha1Hash`, `Sha256Hash`).
//!
//! * A **v1** torrent is identified by the 20 byte SHA-1 of its info dictionary. Its pieces are hashed with
//!   SHA-1, one hash per piece.
//! * A **v2** torrent (BEP 52) is identified by the 32 byte SHA-256 of its info dictionary. Files are hashed
//!   in a Merkle tree with 16 KiB leaves, so identical files share a hash across torrents.
//! * A **hybrid** torrent carries both sets of hashes and therefore has two info hashes: the same swarm can
//!   be found by the v1 hash (old clients) and the v2 hash (new clients). Its magnet link lists both
//!   (`urn:btih:` and `urn:btmh:`).
//!
//! The example builds one of each from the same file, parses them back with `TorrentInfo`, and prints the
//! `InfoHash` of each with its truncated v1 form (the first 20 bytes of the v2 hash, which is what the DHT
//! and trackers use for a v2-only torrent). No network is needed.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example v1_vs_v2
//! ```

mod common;

use common::{write_payload, Scratch};
use rlibtorrent::{CreateFlags, CreateTorrent, InfoHash, Sha1Hash, Sha256Hash, TorrentInfo};

fn show(label: &str, hash: &InfoHash) {
    println!("{label}");
    println!("  hybrid?       {}", hash.is_hybrid());
    match hash.v1() {
        Some(h) => println!("  v1 (SHA-1)    {}", Sha1Hash(*h)),
        None => println!("  v1 (SHA-1)    none"),
    }
    match hash.v2() {
        Some(h) => {
            let full = Sha256Hash(*h);
            let mut truncated = [0u8; 20];
            truncated.copy_from_slice(&h[..20]);
            println!("  v2 (SHA-256)  {full}");
            println!(
                "  v2 truncated  {} (what the DHT and trackers see)",
                Sha1Hash(truncated)
            );
        }
        None => println!("  v2 (SHA-256)  none"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new("v1v2")?;
    let file = write_payload(scratch.path(), "movie.bin", 200_000)?;
    let build = |flags: CreateFlags| {
        CreateTorrent::new()
            .piece_size(32 * 1024)
            .flags(flags)
            .build(&file)
    };

    let v1 = TorrentInfo::from_bytes(&build(CreateFlags::V1_ONLY)?)?;
    let v2 = TorrentInfo::from_bytes(&build(CreateFlags::V2_ONLY)?)?;
    let hybrid = TorrentInfo::from_bytes(&build(CreateFlags::NONE)?)?;

    show("v1-only torrent", &v1.info_hash());
    show("v2-only torrent", &v2.info_hash());
    show("hybrid torrent", &hybrid.info_hash());

    println!();
    println!("magnet link of the hybrid torrent (both hashes):");
    println!("  {}", hybrid.make_magnet_uri());
    println!("magnet link of the v1 torrent:");
    println!("  {}", v1.make_magnet_uri());

    // The same file hashes differently in each format, but a hybrid torrent's two hashes name one swarm.
    assert!(!v1.info_hash().is_hybrid() && !v2.info_hash().is_hybrid());
    assert!(hybrid.info_hash().is_hybrid());
    assert_ne!(v1.info_hash().v1(), hybrid.info_hash().v1());

    // Parsing a v2 hash back from text:
    let parsed: Sha256Hash = hybrid
        .info_hash()
        .v2()
        .map(|h| Sha256Hash(*h))
        .ok_or("no v2 hash")?
        .to_hex()
        .parse()?;
    println!("round trip through hex: {parsed}");
    Ok(())
}
