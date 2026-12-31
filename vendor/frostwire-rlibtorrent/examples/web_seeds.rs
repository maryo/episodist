//! Web seeds: downloading from an HTTP server, BEP 19 and BEP 17 (jlibtorrent `TorrentBuilder.addUrlSeed`,
//! `TorrentHandle.addUrlSeed`, `urlSeeds`, `AddTorrentParams.urlSeeds`).
//!
//! A *web seed* is an ordinary HTTP server that has the torrent's files. libtorrent requests pieces from it
//! with `Range` requests, in parallel with the BitTorrent peers, and verifies every piece against the
//! torrent's hashes, so a faulty or malicious server cannot corrupt a download. Web seeds can come from three
//! places:
//!
//! * the `.torrent` file (`CreateTorrent::web_seed`, stored under the `url-list` key);
//! * the parameters when adding (`AddTorrentParams::add_url_seed`);
//! * the running torrent (`TorrentHandle::add_url_seed`, `remove_url_seed`, `url_seeds`).
//!
//! For a single-file torrent the URL is the file's own URL; for a multi-file torrent it is a directory URL
//! that ends in `/`, and the file paths of the torrent are appended to it.
//!
//! The example starts a tiny HTTP server on 127.0.0.1 inside the process (about thirty lines, it understands
//! `Range`), creates a torrent that names it as a web seed, and downloads the file with **no BitTorrent peer at
//! all**: every byte comes over HTTP. It needs no network.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example web_seeds
//! ```

mod common;

use common::{loopback_settings, wait_until, watch_until_finished, write_payload, Scratch};
use rlibtorrent::{settings, AddTorrentParams, CreateFlags, CreateTorrent, Session};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

/// Answers GET requests for the one file, honouring `Range: bytes=a-b`, until the client disconnects.
fn serve(mut stream: TcpStream, file: &[u8]) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let mut range = None;
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(()); // the client closed the connection
        }
        // Headers end at the empty line; keep the Range one.
        loop {
            let mut header = String::new();
            reader.read_line(&mut header)?;
            if header.trim().is_empty() {
                break;
            }
            if let Some(v) = header.to_lowercase().strip_prefix("range: bytes=") {
                let (a, b) = v.trim().split_once('-').unwrap_or(("0", ""));
                let start: usize = a.parse().unwrap_or(0);
                let end: usize = b.parse().unwrap_or(file.len() - 1);
                range = Some((start, end.min(file.len() - 1)));
            }
        }
        let (start, end) = range.unwrap_or((0, file.len() - 1));
        let body = &file[start..=end];
        let head = if range.is_some() {
            format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\n\r\n",
                file.len(),
                body.len()
            )
        } else {
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len())
        };
        stream.write_all(head.as_bytes())?;
        stream.write_all(body)?;
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new("webseed")?;
    let source: PathBuf = write_payload(scratch.path(), "bigfile.bin", 300_000)?;
    let content = std::fs::read(&source)?;

    // The web server.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!(
        "http://127.0.0.1:{}/bigfile.bin",
        listener.local_addr()?.port()
    );
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let content = content.clone();
            std::thread::spawn(move || {
                let _ = serve(stream, &content);
            });
        }
    });
    println!("web server at {url}");

    // 1. A torrent that carries the web seed (v1 only keeps the example simple: no pad files in the layout).
    let torrent = CreateTorrent::new()
        .piece_size(16 * 1024)
        .flags(CreateFlags::V1_ONLY)
        .web_seed(&url)
        .build(&source)?;
    let info = rlibtorrent::TorrentInfo::from_bytes(&torrent)?;
    println!("the .torrent lists web seeds: {:?}", info.web_seeds());

    // 2. Download it. libtorrent refuses web seeds on loopback addresses unless ssrf_mitigation is off; real
    //    servers are not on loopback, so a program normally leaves it on.
    let mut pack = loopback_settings();
    pack.set_bool(settings::bools::SSRF_MITIGATION, false)?;
    let session = Session::new(&pack)?;
    let mut params = AddTorrentParams::from_bytes(&torrent)?;
    let downloads = scratch.path().join("downloads");
    std::fs::create_dir_all(&downloads)?;
    params.set_save_path(&downloads.to_string_lossy())?;
    let handle = session.add_torrent(&params)?;
    println!("web seeds of the torrent: {:?}", handle.url_seeds()?);

    if !watch_until_finished(&handle, Duration::from_secs(60)) {
        return Err("the web seed download did not finish".into());
    }
    assert_eq!(
        std::fs::read(downloads.join("bigfile.bin"))?,
        std::fs::read(&source)?
    );
    println!("the downloaded file matches, with no BitTorrent peer involved");

    // 3. Web seeds can also be added and removed while a torrent runs.
    handle.add_url_seed("http://mirror.example.invalid/bigfile.bin")?;
    wait_until(Duration::from_secs(5), || {
        handle.url_seeds().is_ok_and(|s| s.len() == 2)
    });
    println!("after add_url_seed: {:?}", handle.url_seeds()?);
    handle.remove_url_seed("http://mirror.example.invalid/bigfile.bin")?;
    wait_until(Duration::from_secs(5), || {
        handle.url_seeds().is_ok_and(|s| s.len() == 1)
    });
    println!("after remove_url_seed: {:?}", handle.url_seeds()?);
    Ok(())
}
