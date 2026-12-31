//! Creating a torrent: v1, v2 and hybrid, from a file or a directory (jlibtorrent `TorrentBuilder`).
//!
//! `CreateTorrent` hashes the content and returns the bencoded `.torrent` file. The `CreateFlags` choose the
//! metadata version:
//!
//! * default: a hybrid torrent that carries both the SHA-1 (v1) and SHA-256 (v2) hashes, so old and new
//!   clients can use it;
//! * `V1_ONLY`: the classic format, identified by one 20 byte info hash;
//! * `V2_ONLY`: the BEP 52 format, identified by one 32 byte info hash.
//!
//! The example writes a small payload to a scratch directory, builds the three variants and prints what each
//! one contains. It needs no network.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example create_torrent
//! cargo run -p frostwire-rlibtorrent --example create_torrent -- ./some/file/or/dir out.torrent
//! ```

mod common;

use common::{human, write_payload, Scratch};
use rlibtorrent::{CreateFlags, CreateTorrent, TorrentInfo};
use std::path::PathBuf;

fn describe(label: &str, bytes: &[u8]) -> rlibtorrent::Result<()> {
    let info = TorrentInfo::from_bytes(bytes)?;
    let hash = info.info_hash();
    println!("{label}");
    println!("  name          {}", info.name());
    println!(
        "  size          {} in {} pieces of {}",
        human(info.total_size()),
        info.num_pieces(),
        human(i64::from(info.piece_length()))
    );
    println!(
        "  info hash v1  {}",
        hash.v1().map_or("none".into(), |h| hex(h))
    );
    println!(
        "  info hash v2  {}",
        hash.v2().map_or("none".into(), |h| hex(h))
    );
    println!(
        "  trackers      {:?}",
        info.trackers()
            .iter()
            .map(|t| t.url.clone())
            .collect::<Vec<_>>()
    );
    println!("  torrent file  {} bytes", bytes.len());
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scratch = Scratch::new("create")?;
    let (source, out): (PathBuf, Option<PathBuf>) = match args.as_slice() {
        [path, out, ..] => (path.into(), Some(out.into())),
        [path] => (path.into(), None),
        [] => (write_payload(scratch.path(), "payload.bin", 300_000)?, None),
    };

    let builder = CreateTorrent::new()
        .piece_size(64 * 1024)
        .tracker("http://tracker.example.invalid/announce")
        .comment("made with rlibtorrent")
        .creator("rlibtorrent example");

    let hybrid = builder.build(&source)?;
    let v1 = builder.clone().flags(CreateFlags::V1_ONLY).build(&source)?;
    let v2 = builder.clone().flags(CreateFlags::V2_ONLY).build(&source)?;

    describe("hybrid (default): v1 and v2 hashes", &hybrid)?;
    describe("v1 only", &v1)?;
    describe("v2 only", &v2)?;

    if let Some(out) = out {
        std::fs::write(&out, &hybrid)?;
        println!("wrote the hybrid torrent to {}", out.display());
    }
    Ok(())
}
