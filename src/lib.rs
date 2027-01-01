// episodist – rename TV episodes using TVmaze
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod config;
pub mod detect;
pub mod fsops;
pub mod history;
pub mod naming;
pub mod parse;
pub mod plan;
pub mod tvmaze;
pub mod sync;
pub mod titulky;
pub mod secrets;
pub mod subtitles;
pub mod origins;
pub mod opensubtitles;
pub mod prowlarr;
pub mod release;
pub mod missing;
pub mod download;
pub mod swarm;
pub mod facts;
pub mod queue;
pub mod remote;

/// A line in episodist.log (%LOCALAPPDATA%\episodist; elsewhere ~/.local/state/episodist): what
/// happened when there is no console (downloads, subtitles' timing checked).
pub fn log(line: &str) {
    use std::io::Write;
    let dir = match std::env::var_os("LOCALAPPDATA") {
        Some(d) => std::path::PathBuf::from(d).join("episodist"),
        None => match std::env::var_os("HOME") {
            Some(h) => std::path::PathBuf::from(h).join(".local/state/episodist"),
            None => return,
        },
    };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("episodist.log")) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(f, "{now} episodist.exe {line}");
    }
}
