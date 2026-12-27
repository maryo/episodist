//! Trial for Episodist's downloading, with libtorrent: a torrent's biggest file is downloaded
//! from its start on, with its last 8 MB first (an MKV's index, OpenSubtitles' hash), so that a
//! player (DMS) can play it while it downloads. Pieces get deadlines, as libtorrent does for
//! streaming: the end at once, the start in a window of 16 MB ahead of the first missing piece;
//! a piece late at one peer is asked of others too. Each piece gets its deadline once, when it
//! comes into the window (set again, it would move away). Prints how much of the start is there
//! without gaps.
//!
//! `sequential` instead: libtorrent's sequential download, the first and last pieces first (as
//! qBittorrent's "Download in sequential order" with "first and last pieces first").
//!
//! Usage: torrent-pilot <magnet or .torrent file> <folder> [deadline|sequential] [seconds]
//! (seconds: stop after so long, to measure on a big file without downloading it all)
// SPDX-License-Identifier: GPL-3.0-or-later

use rlibtorrent::{AddTorrentParams, SessionManager, SettingsPack, TorrentFlags, settings};
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(uri), Some(folder)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: torrent-pilot <magnet> <folder> [deadline|sequential]");
        std::process::exit(2);
    };
    let sequential = args.get(3).is_some_and(|m| m == "sequential");
    std::fs::create_dir_all(folder)?;
    let mut pack = SettingsPack::new();
    pack.set_bool(settings::bools::ENABLE_DHT, true)?;
    // a request lost on the way (a firewall, a peer that stopped answering) is asked of another
    // peer after 5 s, not 60 / 20 (libtorrent's defaults): a player waits for it
    // sending without a limit can fill the line and slow down what comes in (PILOT_UPLOAD: kB/s)
    if let Some(kb) = std::env::var("PILOT_UPLOAD").ok().and_then(|v| v.parse::<i64>().ok()) {
        pack.set_int(settings::ints::UPLOAD_RATE_LIMIT, kb * 1000)?;
    }
    if std::env::var_os("PILOT_DEFAULT_TIMEOUTS").is_none() {
        pack.set_int(settings::ints::REQUEST_TIMEOUT, 5)?;
        pack.set_int(settings::ints::PIECE_TIMEOUT, 5)?;
    }
    let manager = SessionManager::start(&pack)?;
    let params = if uri.starts_with("magnet:") { AddTorrentParams::from_magnet(uri)? } else { AddTorrentParams::from_file(uri)? };
    let stop_after = args.get(4).and_then(|s| s.parse::<u64>().ok()).map(Duration::from_secs);
    let handle = manager.download(&params, std::path::Path::new(folder))?;
    println!("metadata…");
    let started = Instant::now();
    let info = loop {
        if let Some(i) = handle.torrent_info()? {
            break i;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let file = info.files().into_iter().max_by_key(|f| f.size).ok_or("no files")?;
    let piece = info.piece_length() as i64;
    let first = (file.offset / piece) as i32;
    let last = ((file.offset + file.size - 1) / piece) as i32;
    println!("{} ({:.0} MB), pieces {first}–{last} of {} kB, metadata after {:.1} s", file.path, file.size as f64 / 1e6, piece / 1024, started.elapsed().as_secs_f64());

    // the end first: its last 8 MB due at once
    let tail_first = (((file.offset + file.size).saturating_sub(8 << 20)) / piece).max(first as i64) as i32;
    if sequential {
        handle.set_flags(TorrentFlags::SEQUENTIAL_DOWNLOAD)?;
        // first and last pieces first: top priority
        for p in (first..(first + 4).min(last + 1)).chain(tail_first..=last) {
            handle.set_piece_priority(p, 7)?;
        }
    } else {
        for (i, p) in (tail_first..=last).enumerate() {
            handle.set_piece_deadline(p, 100 * i as i32, false)?;
        }
    }
    let ahead = ((16i64 << 20) / piece).max(4) as i32;
    let mut tail_done = false;
    let mut last_report = Instant::now();
    let mut stalled_since: Option<(i32, Instant)> = None;
    let mut longest_stall = Duration::ZERO;
    // the pieces given a deadline already
    let mut due = std::collections::HashSet::new();
    loop {
        // the first piece of the file not there yet: the start is whole up to it
        let mut next = first;
        while next <= last && handle.have_piece(next)? {
            next += 1;
        }
        if next > last || stop_after.is_some_and(|d| started.elapsed() >= d) {
            break;
        }
        // the start: the window ahead of it due one after another, as a player would want them
        for (i, p) in (next..(next + ahead).min(last + 1)).enumerate() {
            if !sequential && due.insert(p) && !handle.have_piece(p)? {
                handle.set_piece_deadline(p, 200 + 300 * i as i32, false)?;
            }
        }
        match stalled_since {
            Some((p, since)) if p == next => longest_stall = longest_stall.max(since.elapsed()),
            _ => stalled_since = Some((next, Instant::now())),
        }
        if !tail_done && (tail_first..=last).all(|p| handle.have_piece(p).unwrap_or(false)) {
            tail_done = true;
            println!("end of the file there after {:.1} s", started.elapsed().as_secs_f64());
        }
        if last_report.elapsed() >= Duration::from_secs(2) {
            last_report = Instant::now();
            let s = handle.status()?;
            let whole = ((next as i64) * piece - file.offset).clamp(0, file.size);
            println!(
                "{:>6.1} s  start without gaps: {:>7.1} MB ({:>5.1} %)  all: {:>5.1} %  {:.1} MB/s down, {:.2} MB/s up  {} peers",
                started.elapsed().as_secs_f64(),
                whole as f64 / 1e6,
                whole as f64 * 100.0 / file.size as f64,
                s.progress * 100.0,
                s.download_payload_rate as f64 / 1e6,
                s.upload_rate as f64 / 1e6,
                s.num_peers,
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if stop_after.is_some_and(|d| started.elapsed() >= d) {
        println!("stopped after {:.0} s; the start waited at most {:.1} s for one piece", started.elapsed().as_secs_f64(), longest_stall.as_secs_f64());
        return Ok(());
    }
    println!("whole file there after {:.1} s; the start waited at most {:.1} s for one piece", started.elapsed().as_secs_f64(), longest_stall.as_secs_f64());
    Ok(())
}
