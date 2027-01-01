//! Downloading a torrent's episodes straight to where they belong, by libtorrent.
//!
//! As agreed with the user: only the wanted episodes' videos (and subtitles in the preferred
//! languages that come with them), each written at once to its final place under its final
//! name (with ".part" until it is complete); the torrent's own folders are never made; what
//! libtorrent keeps for itself (the part file of pieces shared with files not wanted, its
//! state) lives in Episodist's own folder. Each video's start and end come first (to play it
//! while it downloads; an MKV's index, OpenSubtitles' hash). Once all is there: no seeding,
//! the torrent is removed with all its own files.
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, bail};
use rlibtorrent::{AddTorrentParams, RemoveFlags, ResumeDataFlags, SessionManager, SettingsPack, TorrentFlags, settings};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where a torrent comes from: its magnet link, or a link to its .torrent file (Prowlarr's).
#[derive(Clone, Debug)]
pub enum Source {
    Magnet(String),
    Url(String),
    /// A .torrent on disk
    File(PathBuf),
    /// A video file itself, downloaded from its address (no torrent)
    Direct(String),
}

impl Source {
    /// The best way to a release: its magnet link, else its .torrent.
    pub fn of(r: &crate::prowlarr::Release) -> Option<Source> {
        // a video's own address (pasted): downloaded as it is
        if r.protocol == "http" {
            return r.download_url.clone().filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(Source::Direct);
        }
        r.magnet_url.clone().filter(|m| m.starts_with("magnet:")).map(Source::Magnet).or_else(|| {
            let u = r.download_url.clone()?;
            // a .torrent given to the window (dropped), kept in the work folder: only from there
            Some(match u.strip_prefix("file:").map(PathBuf::from) {
                Some(p) => {
                    let ours = work_dir().is_some_and(|w| p.parent() == Some(w.as_path()));
                    if !ours {
                        return None;
                    }
                    Source::File(p)
                }
                None => Source::Url(u),
            })
        })
    }
}

/// Where an episode goes: its final path without the extension (the torrent's file says it:
/// "…\\Season 1\\03 - Sabrina" + ".mkv").
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Wanted {
    pub season: u32,
    pub episode: u32,
    pub stem: PathBuf,
}

/// How a download is going (for the window or a terminal).
/// A piece the start of an episode waits for: watched, or given a deadline (when).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    Watched,
    Told(Instant),
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Progress {
    /// Bytes there of the files wanted, and all of them
    pub done: i64,
    pub total: i64,
    /// Bytes a second coming in
    pub rate: i64,
    /// The same on average, of the last 45 s or so (30 samples, as qBittorrent): the time left
    /// told by it, not jumping with the speed
    #[serde(default)]
    pub avg_rate: i64,
    /// Seeds and other peers connected to
    pub seeds: i32,
    pub peers: i32,
    /// Waiting for the torrent's description (a magnet link)
    pub metadata: bool,
    /// Paused (by `Control::pause`)
    pub paused: bool,
    /// The videos that can be played already (their start and end there, under their names)
    pub playable: Vec<PathBuf>,
    /// Whether they are known to play on: their start's growth measured since starting or going
    /// on (not yet: playable before, grey till measured)
    #[serde(default)]
    pub sure: bool,
    /// Each file wanted: where it goes, its bytes there and all of them
    #[serde(default)]
    pub files: Vec<(PathBuf, i64, i64)>,
    /// What libtorrent says the torrent is doing ("checking files", "downloading") and its
    /// error, when it has one
    #[serde(default)]
    pub state: String,
}

/// "3,8 MB/s", "450 kB/s" (in Czech with a comma).
pub fn rate_text(bytes_a_second: i64, czech: bool) -> String {
    let s = if bytes_a_second >= 1_000_000 { format!("{:.1} MB/s", bytes_a_second as f64 / 1e6) } else { format!("{} kB/s", bytes_a_second / 1000) };
    if czech { s.replace('.', ",") } else { s }
}

impl Progress {
    /// Seconds still to go at the average rate (as qBittorrent: what is left over the mean of the
    /// last 30 samples; none when paused or nothing comes).
    pub fn eta(&self) -> Option<i64> {
        let rate = if self.avg_rate > 0 { self.avg_rate } else { self.rate };
        (!self.paused && rate > 0).then(|| (self.total - self.done).max(0) / rate)
    }
}

/// What a running download is told: paused (and resumed), stopped (its parts kept, to go on
/// later) or cancelled (its parts gone).
#[derive(Debug, Default)]
pub struct Control {
    pub pause: std::sync::atomic::AtomicBool,
    pub stop: std::sync::atomic::AtomicBool,
    pub cancel: std::sync::atomic::AtomicBool,
    /// The most it may download (B/s; 0: no limit): another download goes first
    pub limit: std::sync::atomic::AtomicI64,
    /// Its place in the queue of all downloads (lowest first)
    pub rank: std::sync::atomic::AtomicI64,
}

impl Control {
    fn get(f: &std::sync::atomic::AtomicBool) -> bool {
        f.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn set(f: &std::sync::atomic::AtomicBool, v: bool) {
        f.store(v, std::sync::atomic::Ordering::Relaxed);
    }
    fn ends(&self) -> bool {
        Self::get(&self.stop) || Self::get(&self.cancel)
    }
}

/// The release's video has no sound in the language wanted (told by its header, as soon as its
/// start is there): the download was stopped and what came of it removed; another release is
/// to be tried.
#[derive(Debug)]
pub struct NoSound {
    /// The languages its sound tracks say
    pub has: Vec<String>,
    /// What came of it, put aside in the work folder (not deleted: removed once another
    /// release proves right, see `discard`)
    pub kept: Vec<PathBuf>,
}

/// Removes what a release with the wrong sound left aside (another one proved right).
pub fn discard(kept: &[PathBuf]) {
    for p in kept {
        let _ = std::fs::remove_file(p);
    }
}

impl std::fmt::Display for NoSound {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the video has no sound track in the language wanted (it has: {})", self.has.join(", "))
    }
}

impl std::error::Error for NoSound {}

/// The torrent's files were in error (libtorrent: "file too short"…, its part file no longer
/// matching them): the torrent was taken off and its part file removed; downloading it again
/// goes on from the files there, checked anew.
#[derive(Debug)]
pub struct FilesFixed {
    pub error: String,
}

impl std::fmt::Display for FilesFixed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "libtorrent: {}", self.error)
    }
}

impl std::error::Error for FilesFixed {}

/// What was downloaded: the files in place.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub files: Vec<PathBuf>,
}

/// Whether an error passes (the network, a server not answering, one busy for a while): the
/// download is tried again later. Others (no such torrent, none of the episodes in it, not a
/// torrent at all) stay.
pub fn is_transient(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        if let Some(u) = c.downcast_ref::<ureq::Error>() {
            return match u {
                ureq::Error::Transport(_) => true,
                // too many asks, the server or a gateway in trouble: later
                ureq::Error::Status(code, _) => matches!(code, 408 | 429 | 500 | 502 | 503 | 504),
            };
        }
        if let Some(io) = c.downcast_ref::<std::io::Error>() {
            use std::io::ErrorKind::*;
            return matches!(io.kind(), ConnectionRefused | ConnectionReset | ConnectionAborted | NotConnected | TimedOut | Interrupted | NetworkUnreachable | HostUnreachable);
        }
        false
    })
}

/// Episodist's own folder for downloads (libtorrent's part files and state):
/// %LOCALAPPDATA%\episodist\downloads, ~/.cache/episodist/downloads.
pub fn work_dir() -> Option<PathBuf> {
    let cache = crate::tvmaze::DiskCache::default_dir()?;
    // (Windows: the cache is episodist\cache, beside it; elsewhere it is episodist itself)
    Some(if cfg!(windows) { cache.parent()?.join("downloads") } else { cache.join("downloads") })
}

pub const VIDEO: &[&str] = &["mkv", "mp4", "avi", "m4v", "ts", "mov", "wmv"];
const SUBTITLES: &[&str] = &["srt", "ass", "ssa", "sub", "vtt", "idx", "sup"];

/// The torrent's files that are wanted: (file index, its final path). Videos of the episodes
/// wanted (not samples); subtitles of them whose name says one of `languages` (or says none,
/// when only one language is wanted).
/// `alone`: the one episode the release is, by its name (a torrent of one episode often has
/// files that say none: "Getting Settled HQ.mkv"): then the biggest video, and subtitles not
/// saying another episode, are it.
/// `drop_code`: the most wanted language an episode's text subtitles have goes without its code
/// ("01 - Title.srt"), as Episodist names subtitles elsewhere; in pictures always with it.
/// `pictures_beside`: subtitles in pictures beside the episode as any (else into "Subs" beside it,
/// with their code).
fn pick_files(files: &[(String, i64)], show: &str, wanted: &[Wanted], languages: &[String], alone: Option<(u32, u32)>, drop_code: bool, pictures_beside: bool) -> Vec<(i32, PathBuf)> {
    let rules = crate::parse::default_rules();
    let mut out = Vec::new();
    for (i, (path, size)) in files.iter().enumerate() {
        let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
        let ext = ext.to_lowercase();
        let lower = file.to_lowercase();
        if lower.contains("sample") || lower.contains("trailer") {
            continue;
        }
        let is_video = VIDEO.contains(&ext.as_str());
        let is_subtitle = SUBTITLES.contains(&ext.as_str());
        if !is_video && !is_subtitle {
            continue;
        }
        // the episode: by the file's name, else by its folder's ("Show.S01E03.…/video.mkv")
        let episode = rules
            .parse_episode(stem, None, Some(show))
            .or_else(|| {
                let folder = path.rsplit(['/', '\\']).nth(1)?;
                rules.parse_episode(folder, None, Some(show))
            })
            .or_else(|| alone.map(|(s, e)| crate::parse::EpisodeRef { season: Some(s), episodes: vec![e] }));
        let Some(e) = episode else { continue };
        let Some(w) = wanted.iter().find(|w| e.season.is_none_or(|s| s == w.season) && e.episodes.contains(&w.episode)) else { continue };
        if is_video {
            // a sample is far smaller than the episode: the biggest video of an episode wins
            if out.iter().any(|(j, p): &(i32, PathBuf)| p.with_extension("") == w.stem && files[*j as usize].1 >= *size) {
                continue;
            }
            out.retain(|(_, p): &(i32, PathBuf)| p.with_extension("") != w.stem);
            out.push((i as i32, w.stem.with_extension(&ext)));
        } else {
            let (_, tags) = crate::naming::split_subtitle_tags(stem);
            let says: Vec<String> = tags.iter().map(|t| t.to_lowercase()).collect();
            let language = languages.iter().find(|l| says.iter().any(|t| t == *l || same_language(t, l)));
            let name = match (language, languages.len()) {
                (Some(l), _) => format!("{}.{l}.{ext}", w.stem.file_name().unwrap_or_default().to_string_lossy()),
                (None, 1) if says.is_empty() => format!("{}.{}.{ext}", w.stem.file_name().unwrap_or_default().to_string_lossy(), languages[0]),
                _ => continue,
            };
            out.push((i as i32, w.stem.with_file_name(name)));
        }
    }
    // subtitles in pictures (VobSub: .idx with its .sub; PGS: .sup) only where there are no text
    // ones in that language (they stand in for them, and the timing can come from them); a
    // VobSub's two files both
    let picture = |i: i32| {
        let path = &files[i as usize].0;
        let (stem, ext) = path.rsplit_once('.').unwrap_or((path, ""));
        match ext.to_lowercase().as_str() {
            "idx" | "sup" => true,
            "sub" => files.iter().any(|(p, _)| p.eq_ignore_ascii_case(&format!("{stem}.idx"))),
            _ => false,
        }
    };
    let key = |p: &PathBuf| p.with_extension("");
    let text: Vec<PathBuf> = out.iter().filter(|(i, p)| !picture(*i) && !p.extension().is_some_and(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str()))).map(|(_, p)| key(p)).collect();
    out.retain(|(i, p)| !picture(*i) || !text.contains(&key(p)));
    // kept apart (the setting): into "Subs" beside the episode
    if !pictures_beside {
        for (i, p) in out.iter_mut() {
            if picture(*i)
                && let (Some(dir), Some(name)) = (p.parent(), p.file_name())
            {
                *p = dir.join("Subs").join(name);
            }
        }
    }
    let picture = |i: i32| picture(i) && !pictures_beside;
    if drop_code {
        for w in wanted {
            let base = w.stem.file_name().unwrap_or_default().to_string_lossy().into_owned();
            // this episode's text subtitles: their languages (the code in their names)
            let language_of = |p: &PathBuf| -> Option<String> {
                let name = p.file_name()?.to_string_lossy().into_owned();
                let rest = name.strip_prefix(&format!("{base}."))?;
                let (l, _) = rest.split_once('.')?;
                Some(l.to_string())
            };
            let best = languages.iter().find(|l| out.iter().any(|(i, p)| !picture(*i) && language_of(p).as_deref() == Some(l.as_str())));
            if let Some(best) = best.cloned() {
                for (i, p) in out.iter_mut() {
                    if !picture(*i)
                        && language_of(p).as_deref() == Some(best.as_str())
                        && let Some(ext) = p.extension().map(|e| e.to_string_lossy().into_owned())
                    {
                        *p = w.stem.with_file_name(format!("{base}.{ext}"));
                    }
                }
            }
        }
    }
    out
}

/// The magnet links Prowlarr's links led to lately (link → magnet, when): asked once (each costs
/// the source a request), whether to see who shares a torrent or to download it.
static MAGNETS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (Instant, String)>>> = std::sync::LazyLock::new(Default::default);

/// The .torrent of a link (Prowlarr's links may send to a magnet link instead; one it sent to
/// lately not asked again).
fn fetch_torrent(url: &str) -> Result<Source> {
    if let Some((_, m)) = MAGNETS.lock().unwrap().get(url).filter(|(t, _)| t.elapsed() < Duration::from_secs(3600)) {
        return Ok(Source::Magnet(m.clone()));
    }
    let first = url.to_string();
    // (when asked and answered, in the log: whether they go at once or one after another)
    let asked = std::time::SystemTime::now();
    let ms = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() % 100_000);
    let found = fetch_torrent_now(url);
    crate::log(&format!("magnet: asked at {} ms, answered at {} ms ({} ms){}", ms(asked), ms(std::time::SystemTime::now()), asked.elapsed().map_or(0, |d| d.as_millis()), if found.is_err() { ", failed" } else { "" }));
    let found = found?;
    if let Source::Magnet(m) = &found {
        MAGNETS.lock().unwrap().insert(first, (Instant::now(), m.clone()));
    }
    Ok(found)
}

fn fetch_torrent_now(url: &str) -> Result<Source> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(60)).redirects(0).build();
    let mut url = url.to_string();
    for _ in 0..8 {
        // redirects followed here: one may lead to a magnet link, which no HTTP client follows
        let r = match agent.get(&url).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) if (300..400).contains(&code) => r,
            Err(e) => return Err(anyhow::Error::new(e)).context("cannot download the .torrent"),
        };
        if (300..400).contains(&r.status()) {
            let to = r.header("Location").context("a redirect without where to")?.to_string();
            if to.starts_with("magnet:") {
                return Ok(Source::Magnet(to));
            }
            // a relative one: on the same server
            url = if to.starts_with("http") { to } else { format!("{}{to}", url.split('/').take(3).collect::<Vec<_>>().join("/")) };
            continue;
        }
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut r.into_reader().take(32 << 20), &mut bytes)?;
        if !bytes.starts_with(b"d") {
            bail!("the link gave no .torrent");
        }
        return Ok(Source::File(save_temp(&bytes)?));
    }
    bail!("too many redirects for the .torrent")
}

/// The one session every download of this process goes through: one port, one DHT, and
/// libtorrent's queue (five downloading at once; those getting nothing do not count, others
/// start meanwhile; one nobody shares waits as long as it takes).
fn session() -> Result<&'static SessionManager> {
    static SESSION: std::sync::OnceLock<std::result::Result<SessionManager, String>> = std::sync::OnceLock::new();
    let s = SESSION.get_or_init(|| {
        let start = || -> Result<SessionManager> {
            let mut pack = SettingsPack::new();
            pack.set_bool(settings::bools::ENABLE_DHT, true)?;
            pack.set_int(settings::ints::ACTIVE_DOWNLOADS, 5)?;
            // a peer sending nothing for 5 s while asked for blocks: snubbed, its blocks asked of
            // others (libtorrent: at most 60 s, adapting to the peer; a slow peer held a hole that
            // long; Torrest, a player over libtorrent, 2 s; not a peer slow but steady: it keeps
            // the clock going)
            pack.set_int(settings::ints::REQUEST_TIMEOUT, 5)?;
            pack.set_bool(settings::bools::DONT_COUNT_SLOW_TORRENTS, true)?;
            // (what the router says of the port, the port listened on: in the log)
            pack.set_int(settings::ints::ALERT_MASK, (rlibtorrent::AlertCategory::ERROR | rlibtorrent::AlertCategory::PORT_MAPPING | rlibtorrent::AlertCategory::STATUS | rlibtorrent::AlertCategory::PEER | rlibtorrent::AlertCategory::STORAGE).bits() as i64)?;
            let m = SessionManager::start(&pack)?;
            m.add_listener(std::sync::Arc::new(PortLog));
            m.add_listener(std::sync::Arc::new(ResumeSaver));
            m.add_listener(std::sync::Arc::new(DropLog::default()));
            m.add_listener(std::sync::Arc::new(DiskLog::default()));
            Ok(m)
        };
        start().map_err(|e| format!("{e:#}"))
    });
    s.as_ref().map_err(|e| anyhow::anyhow!("{e}"))
}

/// Where a torrent's resume data is kept (by its info hash): which pieces it has, its files'
/// names and levels, so that started again (the agent restarted) it goes on at once, nothing read
/// again from the disk to be checked.
fn resume_file(hash: &str) -> Option<PathBuf> {
    work_dir().map(|w| w.join("resume").join(format!("{hash}.resume")))
}

/// Writes each torrent's resume data as libtorrent gives it (asked for each minute and when
/// stopped).
struct ResumeSaver;

/// libtorrent's file_renamed_alert
const FILE_RENAMED: i32 = 7;

/// Resume data written (or failed) so far: `save_all` waits for each torrent's
static RESUME_ANSWERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Before the agent ends, as qBittorrent does: the session paused (libtorrent writes the blocks
/// it keeps in memory, of pieces not whole yet, to the disk: ended without it, they come again),
/// then each torrent's resume data, waited for (30 s at most since the last came).
pub fn save_all() {
    let Ok(manager) = session() else { return };
    let _ = manager.session().pause();
    let torrents = manager.session().torrents();
    let before = RESUME_ANSWERS.load(std::sync::atomic::Ordering::SeqCst);
    let asked = torrents.iter().filter(|h| h.save_resume_data(ResumeDataFlags::SAVE_INFO_DICT).is_ok()).count();
    let mut seen = before;
    let mut until = Instant::now() + Duration::from_secs(30);
    loop {
        let now = RESUME_ANSWERS.load(std::sync::atomic::Ordering::SeqCst);
        if now >= before + asked || Instant::now() >= until {
            break;
        }
        if now != seen {
            seen = now;
            until = Instant::now() + Duration::from_secs(30);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    crate::log(&format!("download: resume data of {asked} torrents saved before the end ({} answered)", RESUME_ANSWERS.load(std::sync::atomic::Ordering::SeqCst) - before));
}

impl rlibtorrent::AlertListener for ResumeSaver {
    fn alert(&self, a: &rlibtorrent::Alert) {
        // a file renamed (made playable, moved to its place): the resume data at once, with its
        // new name (as qBittorrent does): ended before the next save, libtorrent would look for
        // the old name, reject it all and check every piece again
        if a.type_id == FILE_RENAMED
            && let Some(h) = &a.torrent
        {
            let _ = h.save_resume_data(ResumeDataFlags::SAVE_INFO_DICT);
        }
        // (failed: answered too; type 38 save_resume_data_failed)
        if a.type_id == 38 {
            RESUME_ANSWERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        if let rlibtorrent::AlertKind::SaveResumeData { params } = &a.kind
            && let (Some(to), Ok(bytes)) = (resume_file(&params.info_hash().to_hex()), params.write_resume_data())
        {
            // (whole or not at all: written aside, then put in place)
            let _ = to.parent().map(std::fs::create_dir_all);
            let aside = to.with_extension("resume.new");
            if std::fs::write(&aside, bytes).is_ok() {
                let _ = std::fs::rename(&aside, &to);
            }
            RESUME_ANSWERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// Logs each minute how libtorrent's disk keeps up (pieces that came wait there to be written
/// and hashed, before they count as there): its counters, gauges as they are, the rest by the
/// minute.
#[derive(Default)]
struct DiskLog {
    last: std::sync::Mutex<Option<(Instant, Vec<i64>)>>,
}

impl rlibtorrent::AlertListener for DiskLog {
    fn alert(&self, a: &rlibtorrent::Alert) {
        let rlibtorrent::AlertKind::SessionStats { counters } = &a.kind else { return };
        let mut last = self.last.lock().unwrap();
        if last.as_ref().is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(60)) {
            return;
        }
        let get = |c: &[i64], n: &str| rlibtorrent::stats::find_idx(n).and_then(|i| c.get(i).copied()).unwrap_or(0);
        if let Some((t, before)) = last.as_ref() {
            let secs = t.elapsed().as_secs_f64().max(1.0);
            let by = |n: &str| ((get(counters, n) - get(before, n)) as f64 / secs) as i64;
            crate::log(&format!(
                "download: disk: {} jobs queued ({} blocked, {} running), {} MB waiting to be written, {} blocks not hashed; a second: {} blocks written, {} hashed, {} read back; ms a second writing {}, hashing {}",
                get(counters, "disk.queued_disk_jobs"),
                get(counters, "disk.blocked_disk_jobs"),
                get(counters, "disk.num_running_disk_jobs"),
                get(counters, "disk.queued_write_bytes") / 1_000_000,
                get(counters, "disk.num_unhashed"),
                by("disk.num_blocks_written"),
                by("disk.num_blocks_hashed"),
                by("disk.num_read_back"),
                by("disk.disk_write_time") / 1000,
                by("disk.disk_hash_time") / 1000,
            ));
        }
        *last = Some((Instant::now(), counters.clone()));
    }
}

/// Logs pieces failing their hash (their data thrown away, the peers that sent them banned in
/// the end) and peers banned at once; peers leaving, counted by why, each minute at most (seeds
/// going all at once, the reason to be seen).
#[derive(Default)]
struct DropLog {
    left: std::sync::Mutex<(Option<Instant>, std::collections::BTreeMap<String, u32>)>,
}

impl rlibtorrent::AlertListener for DropLog {
    fn alert(&self, a: &rlibtorrent::Alert) {
        use rlibtorrent::AlertKind;
        match &a.kind {
            AlertKind::HashFailed { piece } => crate::log(&format!("download: piece {piece} failed its hash: its data thrown away")),
            // (its address: many from one range, a swarm poisoned; all over, likely ours)
            AlertKind::PeerBan { peer } => crate::log(&format!("download: a peer banned (sent bad data): {}:{}", peer.address, peer.port)),
            // (resume data not taken: every piece checked again; which file, why)
            _ if a.type_id == 53 => crate::log(&format!("download: resume data rejected: {}", a.message)),
            AlertKind::PeerDisconnected { error, .. } => {
                let mut l = self.left.lock().unwrap();
                *l.1.entry(error.clone()).or_default() += 1;
                let since = *l.0.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_secs(60) {
                    let all: Vec<String> = l.1.iter().map(|(w, n)| format!("{n}× {w}")).collect();
                    crate::log(&format!("download: peers left in the last minute: {}", all.join("; ")));
                    *l = (Some(Instant::now()), Default::default());
                }
            }
            _ => {}
        }
    }
}

/// Logs where the downloads listen and whether the router lets peers in: libtorrent opens the
/// port on it by UPnP or NAT-PMP when it can (else only peers that take connections are reached,
/// few of a swarm).
struct PortLog;

/// Whether peers can reach the downloads (see `reachable`).
struct Net {
    started: Option<Instant>,
    port: u16,
    /// The router opened the port (UPnP, NAT-PMP): Some(true); said it would not: Some(false)
    mapped: Option<bool>,
    /// A peer connected to us: the port is open (by hand, or the router's own way)
    incoming: bool,
}

/// (for the log: the current episode's first piece missing from its start, its priority, the
/// file priorities: told with the swarm's answers)
/// How many sources send to each torrent now (by its handle's id), from libtorrent's peer info.
static SENDING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u32, usize>>> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
/// When the peers were last logged (they are asked each 2 s, logged a minute apart).
static PEERS_LOGGED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
static FIRST_MISSING: std::sync::Mutex<Option<(i32, u8, String)>> = std::sync::Mutex::new(None);

static NET: std::sync::Mutex<Net> = std::sync::Mutex::new(Net { started: None, port: 0, mapped: None, incoming: false });

impl rlibtorrent::AlertListener for PortLog {
    fn alert(&self, a: &rlibtorrent::Alert) {
        use rlibtorrent::AlertKind;
        // (libtorrent's alert type ids: 50 portmap_error, 51 portmap, 66 incoming_connection)
        match a.type_id {
            51 => NET.lock().unwrap().mapped = Some(true),
            50 => {
                let mut n = NET.lock().unwrap();
                if n.mapped != Some(true) {
                    n.mapped = Some(false);
                }
            }
            66 => {
                // (over TCP only: one over uTP may come in through the hole a message of ours
                // left, the port shut)
                if a.message.contains("(uTP)") {
                    return;
                }
                let mut n = NET.lock().unwrap();
                if !n.incoming {
                    n.incoming = true;
                    crate::log(&format!("torrents: {}", a.message));
                }
                return;
            }
            _ => {}
        }
        // why the start has a gap: the pieces in progress, how many peers have the first missing
        if let AlertKind::PieceInfo { pieces } = &a.kind {
            let mut ids: Vec<i32> = pieces.iter().map(|p| p.piece_index).collect();
            ids.sort_unstable();
            let first = FIRST_MISSING.lock().unwrap().clone();
            crate::log(&format!(
                "download: pieces in progress ({}): {:?}{}; first missing {:?}",
                ids.len(),
                ids.iter().take(24).collect::<Vec<_>>(),
                if ids.len() > 24 { " …" } else { "" },
                first,
            ));
            return;
        }
        if let AlertKind::PieceAvailability { availability } = &a.kind {
            let first = FIRST_MISSING.lock().unwrap().clone();
            if let Some((at, ..)) = first {
                let near: Vec<i32> = (at..at + 12).filter_map(|p| availability.get(p as usize).copied()).collect();
                crate::log(&format!("download: peers having the pieces from the first missing on: {near:?}"));
            }
            return;
        }
        // the peers, asked a minute apart: who lets us download (unchoked) and how much comes from
        // those that keep us choked (only the pieces they allow: their "allowed fast" set)
        if let AlertKind::PeerInfoList { peers } = &a.kind {
            // (how many send to us now, each torrent: what a held up piece is told by; asked each
            // 2 s, logged a minute apart)
            if let Some(t) = &a.torrent {
                SENDING.lock().unwrap().insert(t.id(), peers.iter().filter(|p| p.payload_down_speed > 0).count());
            }
            {
                let mut last = PEERS_LOGGED.lock().unwrap();
                if last.is_some_and(|t| t.elapsed() < Duration::from_secs(55)) {
                    return;
                }
                *last = Some(Instant::now());
            }
            // (libtorrent's peer_info flags: 0x8 remote_choked, 0x400 seed)
            let choked: Vec<_> = peers.iter().filter(|p| p.flags & 0x8 != 0).collect();
            let open: Vec<_> = peers.iter().filter(|p| p.flags & 0x8 == 0).collect();
            let speed = |l: &[&rlibtorrent::PeerInfo]| l.iter().map(|p| p.payload_down_speed as f64).sum::<f64>() / 1e6;
            crate::log(&format!(
                "download: peers {} ({} seeds): {} let us download, {:.1} MB/s; {} keep us choked, {:.1} MB/s from them",
                peers.len(),
                peers.iter().filter(|p| p.flags & 0x400 != 0).count(),
                open.len(),
                speed(&open),
                choked.len(),
                speed(&choked),
            ));
            return;
        }
        if let AlertKind::ListenSucceeded { port, .. } = &a.kind {
            NET.lock().unwrap().port = *port;
        }
        let port = a.category.contains(rlibtorrent::AlertCategory::PORT_MAPPING);
        if port || matches!(a.kind, AlertKind::ListenSucceeded { .. } | AlertKind::ListenFailed { .. } | AlertKind::ExternalIp { .. }) {
            crate::log(&format!("torrents: {}", a.message));
        }
    }
}

/// Starts the downloads' session (listening, asking the router to open its port) before any
/// download: whether peers can reach it is known early.
pub fn start_listening() {
    if session().is_ok() {
        let mut n = NET.lock().unwrap();
        n.started.get_or_insert_with(Instant::now);
    }
}

/// Whether peers can reach the downloads, and the port they listen on: Some(true) the router
/// opened the port, or a peer connected; Some(false) a minute on, neither (the router did not
/// open it: unless it is forwarded by hand, only part of a swarm can be reached); None: not
/// known yet.
pub fn reachable() -> (Option<bool>, u16) {
    let n = NET.lock().unwrap();
    let state = if n.mapped == Some(true) || n.incoming {
        Some(true)
    } else if n.started.is_some_and(|t| t.elapsed() >= Duration::from_secs(60)) {
        Some(false)
    } else {
        None
    };
    (state, if n.port == 0 { 6881 } else { n.port })
}

/// The one session the window reads torrents' files through (several at once: one port, one
/// DHT); any free port (the downloading process holds the usual one).
fn look_session() -> Result<&'static SessionManager> {
    static SESSION: std::sync::OnceLock<std::result::Result<SessionManager, String>> = std::sync::OnceLock::new();
    let s = SESSION.get_or_init(|| {
        let start = || -> Result<SessionManager> {
            let mut pack = SettingsPack::new();
            pack.set_bool(settings::bools::ENABLE_DHT, true)?;
            pack.set_str(settings::strings::LISTEN_INTERFACES, "0.0.0.0:0,[::]:0")?;
            // (only metadata: every one of them active at once)
            pack.set_int(settings::ints::ACTIVE_DOWNLOADS, 50)?;
            pack.set_int(settings::ints::ACTIVE_LIMIT, 50)?;
            Ok(SessionManager::start(&pack)?)
        };
        start().map_err(|e| format!("{e:#}"))
    });
    s.as_ref().map_err(|e| anyhow::anyhow!("{e}"))
}

/// The files of a torrent (its path in it, size), from its metadata alone (a magnet link's from
/// others, DHT): what it brings, before anything of it is downloaded. Err: not there within
/// `wait` (or `stop` said so).
pub fn files_of(source: &Source, wait: Duration, stop: &dyn Fn() -> bool) -> Result<Vec<(String, i64)>> {
    files_and_hash_of(source, wait, stop).map(|(files, _)| files)
}

/// A torrent's files (path in it, size) and its own hash (hex), when known.
pub type FilesAndHash = (Vec<(String, i64)>, Option<String>);

/// As `files_of`, with the torrent's own hash (hex; a .torrent's read from it, a magnet link's
/// from the link): the same torrent from two sources is one.
pub fn files_and_hash_of(source: &Source, wait: Duration, stop: &dyn Fn() -> bool) -> Result<FilesAndHash> {
    let dir = work_dir().context("no folder for downloads")?.join("look");
    std::fs::create_dir_all(&dir)?;
    // (a .torrent fetched for this only: removed after)
    let mut fetched = None;
    let source = match source {
        Source::Url(u) => {
            let s = fetch_torrent(u)?;
            if let Source::File(f) = &s {
                fetched = Some(f.clone());
            }
            s
        }
        s => s.clone(),
    };
    let hash = match &source {
        Source::Magnet(m) => m.split(['?', '&']).find_map(|p| p.strip_prefix("xt=urn:btih:")).map(str::to_lowercase),
        Source::File(f) => std::fs::read(f).ok().and_then(|b| torrent_hash(&b)),
        _ => None,
    };
    let manager = look_session()?;
    let mut params = match &source {
        Source::Magnet(m) => AddTorrentParams::from_magnet(m)?,
        Source::File(file) => AddTorrentParams::from_file(file)?,
        Source::Url(u) | Source::Direct(u) => bail!("not a torrent: {u}"),
    };
    params.set_flags(params.flags() | TorrentFlags::DEFAULT_DONT_DOWNLOAD);
    let handle = manager.download(&params, &dir)?;
    let start = Instant::now();
    let found = loop {
        if let Some(i) = handle.torrent_info()? {
            break Some(i);
        }
        if stop() || start.elapsed() > wait {
            break None;
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    let _ = manager.session().remove_torrent(&handle, RemoveFlags::DELETE_PARTFILE);
    if let Some(f) = fetched {
        let _ = std::fs::remove_file(f);
    }
    let info = found.context("the torrent's list of files did not come in time")?;
    Ok((info.files().into_iter().map(|f| (f.path, f.size)).collect(), hash))
}


/// Told a torrent's files (path in it, size).
pub type Listed<'a> = &'a dyn Fn(Vec<(String, i64)>);

/// Who shares a torrent now: as its trackers say (asked at once, a second or two), else, none
/// answering in `slow`, as the peers met through DHT show (the seeds among them). `seen`
/// (seeds, peers, by a tracker, the last word) told whenever known better, the last word once.
/// Nothing downloaded but its list of files. `files`: given its list of files (path, size) too,
/// asked till they come (`slow` at most, or it is known nobody shares it).
pub fn swarm_now(source: &Source, slow: Duration, seen: &dyn Fn(i64, i64, bool, bool), files: Option<Listed>) -> Result<()> {
    let dir = work_dir().context("no folder for downloads")?.join("look");
    std::fs::create_dir_all(&dir)?;
    let mut fetched = None;
    let source = match source {
        Source::Url(u) => {
            let s = fetch_torrent(u)?;
            if let Source::File(f) = &s {
                fetched = Some(f.clone());
            }
            s
        }
        s => s.clone(),
    };
    let manager = look_session()?;
    let mut params = match &source {
        Source::Magnet(m) => AddTorrentParams::from_magnet(m)?,
        Source::File(file) => AddTorrentParams::from_file(file)?,
        Source::Url(u) | Source::Direct(u) => bail!("not a torrent: {u}"),
    };
    params.set_flags(params.flags() | TorrentFlags::DEFAULT_DONT_DOWNLOAD);
    let handle = manager.download(&params, &dir)?;
    let start = Instant::now();
    // (a tracker's answer: a little longer for the others' too, the most of them taken)
    let mut answered: Option<Instant> = None;
    let mut tracker = (-1i64, -1i64);
    let mut met = (0i64, 0i64);
    let mut listed = files.is_none();
    loop {
        if !listed
            && let Ok(Some(info)) = handle.torrent_info()
        {
            listed = true;
            if let Some(f) = files {
                f(info.files().into_iter().map(|f| (f.path, f.size)).collect());
            }
        }
        if let Ok(st) = handle.status() {
            if st.num_complete >= 0 {
                let now = (i64::from(st.num_complete), i64::from(st.num_incomplete.max(0)));
                if now > tracker {
                    tracker = now;
                    seen(tracker.0, tracker.1, true, false);
                }
                answered.get_or_insert_with(Instant::now);
            }
            // (the peers met besides: a tracker that knows nobody may not know the swarm)
            let now = (i64::from(st.num_seeds.max(st.list_seeds)), i64::from(st.list_peers.max(st.num_peers)));
            if now.0 > met.0 || now.1 > met.1 {
                met = (met.0.max(now.0), met.1.max(now.1));
                if tracker.0 <= 0 {
                    seen(met.0, met.1, false, false);
                }
            }
        }
        // (a tracker that knows seeds: enough; one that knows none: the DHT's peers asked too)
        // (a tracker that knows none: DHT's peers fifteen seconds more, no longer: in practice they
        // have never had a seed when the trackers knew none; no tracker answering: all of `slow`)
        let known_none = answered.is_some_and(|t| t.elapsed() >= Duration::from_secs(15)) && tracker.0 <= 0 && met.0 == 0;
        if answered.is_some_and(|t| t.elapsed() >= Duration::from_millis(1500)) && tracker.0 > 0 && listed || known_none || start.elapsed() >= slow {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if tracker.0 > 0 || (tracker.0 == 0 && met.0 == 0) {
        seen(tracker.0, tracker.1.max(met.1), true, true);
    } else {
        seen(met.0, met.1, false, true);
    }
    let _ = manager.session().remove_torrent(&handle, RemoveFlags::DELETE_PARTFILE);
    if let Some(f) = fetched {
        let _ = std::fs::remove_file(f);
    }
    Ok(())
}

/// The subtitles a torrent's files bring in `languages`: each language once, and whether they
/// are pictures only (VobSub, PGS) there.
pub fn subtitles_brought(files: &[(String, i64)], languages: &[String]) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    for (path, _) in files {
        let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let Some((stem, ext)) = file.rsplit_once('.') else { continue };
        let ext = ext.to_lowercase();
        if !SUBTITLES.contains(&ext.as_str()) {
            continue;
        }
        // a VobSub's .sub goes with its .idx (counted by it)
        let lower = path.to_lowercase();
        if ext == "sub" && files.iter().any(|(p, _)| p.to_lowercase() == format!("{}.idx", &lower[..lower.len() - 4])) {
            continue;
        }
        let picture = matches!(ext.as_str(), "idx" | "sup");
        // what its name says: its tags ("….cs.srt"), its words ("2_Czech.srt"), its folder's
        let folder = path.rsplit(['/', '\\']).nth(1).unwrap_or("");
        let (_, tags) = crate::naming::split_subtitle_tags(stem);
        let says: Vec<String> = tags
            .iter()
            .map(|t| t.to_lowercase())
            .chain(stem.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase))
            .chain(folder.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase))
            .collect();
        let Some(l) = languages.iter().find(|l| says.iter().any(|t| t == *l || same_language(t, l) || crate::sync::language_code(t) == Some(l.as_str()))) else { continue };
        match out.iter_mut().find(|(x, _)| x == l) {
            // pictures only while no text ones come
            Some((_, p)) => *p = *p && picture,
            None => out.push((l.clone(), picture)),
        }
    }
    out
}

/// A .torrent's name (its info's "name"), read without the rest of it.
pub fn torrent_name(bytes: &[u8]) -> Option<String> {
    let find = |hay: &[u8], what: &[u8]| hay.windows(what.len()).position(|w| w == what);
    let rest = &bytes[find(bytes, b"4:info")? + 6..];
    let rest = &rest[find(rest, b"4:name")? + 6..];
    let colon = rest.iter().take(12).position(|&b| b == b':')?;
    let len: usize = std::str::from_utf8(&rest[..colon]).ok()?.parse().ok()?;
    Some(String::from_utf8_lossy(rest.get(colon + 1..colon + 1 + len)?).into_owned())
}

/// A .torrent's info hash (hex, as magnet links say it): the torrent itself, whatever its file
/// is called or which trackers it lists.
pub fn torrent_hash(bytes: &[u8]) -> Option<String> {
    let info = rlibtorrent::TorrentInfo::from_bytes(bytes).ok()?;
    let hash = info.info_hash();
    hash.v1().map(|h| h.iter().map(|b| format!("{b:02x}")).collect()).or_else(|| Some(hash.to_hex().to_lowercase()))
}

/// A video downloaded from its address to its place (the first `wanted`), as ".part" until
/// whole; one stopped goes on where it was (when the server can). Told as torrents are.
fn download_direct(url: &str, wanted: &[Wanted], progress: &dyn Fn(&Progress), control: &Control) -> Result<Outcome> {
    use std::io::Write as _;
    let w = wanted.first().context("nothing to download")?;
    let name = url.split(['?', '#']).next().unwrap_or(url);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).filter(|e| VIDEO.contains(&e.as_str())).unwrap_or_else(|| "mkv".into());
    let to = PathBuf::from(format!("{}.{ext}", w.stem.display()));
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = part_of(&to);
    let mut have = std::fs::metadata(&part).map_or(0, |m| m.len());
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(30)).timeout_read(Duration::from_secs(120)).build();
    let mut request = agent.get(url);
    if have > 0 {
        request = request.set("Range", &format!("bytes={have}-"));
    }
    let answer = request.call().with_context(|| format!("cannot download {name}"))?;
    // (the server cannot go on where it was: from the start)
    let resumed = answer.status() == 206;
    if !resumed {
        have = 0;
    }
    let total = answer.header("Content-Length").and_then(|l| l.parse::<i64>().ok()).map_or(0, |l| l + have as i64);
    let mut file = std::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(&part)?;
    let mut reader = answer.into_reader();
    let mut buffer = vec![0u8; 1 << 16];
    let (mut done, mut last, mut since) = (have as i64, have as i64, Instant::now());
    let mut rate = 0i64;
    let tell = |done: i64, rate: i64, paused: bool| {
        progress(&Progress { done, total, rate, paused, files: vec![(to.clone(), done, total)], state: if paused { "Paused".into() } else { "Downloading".into() }, ..Default::default() });
    };
    loop {
        if control.ends() {
            drop(file);
            if Control::get(&control.cancel) {
                let _ = std::fs::remove_file(&part);
            }
            bail!("stopped");
        }
        if Control::get(&control.pause) {
            tell(done, 0, true);
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n])?;
        done += n as i64;
        // another download goes first: no faster than it leaves
        let limit = control.limit.load(std::sync::atomic::Ordering::Relaxed);
        let elapsed = since.elapsed();
        if limit > 0 && (done - last) as f64 > limit as f64 * elapsed.as_secs_f64() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if elapsed >= Duration::from_secs(1) {
            rate = ((done - last) as f64 / elapsed.as_secs_f64()) as i64;
            (last, since) = (done, Instant::now());
            tell(done, rate, false);
        }
    }
    file.flush()?;
    drop(file);
    if total > 0 && done < total {
        bail!("the download ended early ({done} of {total} bytes): it goes on from there next time");
    }
    tell(done, rate, false);
    let to = if to.exists() { crate::fsops::free_name(&to) } else { to };
    std::fs::rename(&part, &to).with_context(|| format!("cannot name {}", to.display()))?;
    Ok(Outcome { files: vec![to] })
}

/// "%20" and the like decoded ("+" stays).
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("x"), 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A magnet link's name ("dn"), decoded.
pub fn magnet_name(link: &str) -> Option<String> {
    let query = link.split_once('?')?.1;
    let raw = query.split('&').find_map(|p| p.strip_prefix("dn="))?;
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("x"), 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned()).filter(|n| !n.trim().is_empty())
}

/// A .torrent given to the window kept in the work folder (the download removes it at its end,
/// never the user's own); its path.
pub fn keep_torrent(bytes: &[u8]) -> Result<PathBuf> {
    if !bytes.starts_with(b"d") {
        bail!("not a .torrent");
    }
    save_temp(bytes)
}

/// Keeps a downloaded .torrent in the work folder; its path.
fn save_temp(bytes: &[u8]) -> Result<PathBuf> {
    let dir = work_dir().context("no folder for downloads")?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{:016x}.torrent", bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))));
    std::fs::write(&path, bytes)?;
    Ok(path)
}

use std::io::Read as _;

/// Downloads `wanted` (episodes of `show`) out of the torrent `source`; `languages`: the
/// subtitle languages kept when the torrent has them; `progress` now and then; `stop`: set to
/// stop (what is there stays, as ".part").
/// `release`: the release's name (an episode it names alone: see `pick_files`). `sound`: the
/// languages ("en", "cs") its videos' sound may have, one at least, checked by their headers as
/// soon as their start is there (`NoSound` when none; tracks that say no language pass; empty:
/// not checked).
#[allow(clippy::too_many_arguments)]
pub fn download(source: &Source, release: &str, show: &str, wanted: &[Wanted], languages: &[String], sound: &[String], progress: &dyn Fn(&Progress), control: &Control) -> Result<Outcome> {
    let work = work_dir().context("no folder for downloads")?;
    std::fs::create_dir_all(&work)?;
    // a video's own address: no torrent at all
    if let Source::Direct(url) = source {
        return download_direct(url, wanted, progress, control);
    }
    let manager = session()?;
    let source = match source {
        Source::Url(u) => fetch_torrent(u)?,
        s => s.clone(),
    };
    let params = match &source {
        Source::Magnet(m) => AddTorrentParams::from_magnet(m)?,
        Source::File(file) => AddTorrentParams::from_file(file)?,
        Source::Url(u) | Source::Direct(u) => bail!("not a torrent: {u}"),
    };
    // its resume data kept (stopped before): from it, going on at once (its pieces known, nothing
    // checked again); else nothing downloaded until the wanted files are chosen; in the session's
    // queue either way
    let hash = params.info_hash().to_hex();
    let resumed = resume_file(&hash).and_then(|f| std::fs::read(f).ok()).and_then(|b| AddTorrentParams::from_resume_data(&b).ok());
    let resumed_from_data = resumed.is_some();
    // how much of each file was there when last saved (with the resume data): shown while
    // libtorrent checks what is there (its count starts at nothing then), never a fall to nothing
    let remembered: Vec<i64> = resume_file(&hash)
        .map(|f| f.with_extension("have"))
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut params = match resumed {
        Some(r) => {
            crate::log(&format!("download: {release}: going on from its resume data"));
            r
        }
        None => params,
    };
    let extra = if resumed_from_data { TorrentFlags::AUTO_MANAGED } else { TorrentFlags::DEFAULT_DONT_DOWNLOAD | TorrentFlags::AUTO_MANAGED };
    params.set_flags(params.flags() | extra);
    let handle = manager.download(&params, &work)?;

    let info = loop {
        if control.ends() {
            let _ = manager.session().remove_torrent(&handle, RemoveFlags::DELETE_PARTFILE);
            bail!("stopped");
        }
        if let Some(i) = handle.torrent_info()? {
            break i;
        }
        // (who it meets meanwhile told too: none at all says more than waiting)
        let (seeds, peers) = handle.status().map_or((0, 0), |s| (s.num_seeds, (s.num_peers - s.num_seeds).max(0)));
        progress(&Progress { metadata: true, seeds, peers, ..Default::default() });
        std::thread::sleep(Duration::from_millis(300));
    };
    // (the torrent's own name: a magnet often has none)
    crate::log(&format!("download: {release}: the torrent is {:?}, {} files", info.name(), info.files().len()));
    let files: Vec<(String, i64)> = info.files().into_iter().map(|f| (f.path, f.size)).collect();
    let named = crate::release::read(release);
    let alone = match (named.season, named.episodes.as_slice()) {
        (Some(s), [e]) => Some((s, *e)),
        _ => None,
    };
    // (the language code left out as the settings say)
    let drop_code = crate::config::Config::default_path()
        .and_then(|p| crate::config::Config::load(&p).ok())
        .is_some_and(|c| c.naming.subtitle_language == crate::naming::SubtitleLanguage::Remove);
    let pictures_beside = crate::config::Config::default_path().and_then(|p| crate::config::Config::load(&p).ok()).is_some_and(|c| c.subtitles.pictures_beside);
    let mut picked = pick_files(&files, show, wanted, languages, alone, drop_code, pictures_beside);
    // in the episodes' order (as wanted: lowest season and episode first)
    let order = |to: &PathBuf| wanted.iter().position(|w| to.with_extension("") == w.stem || to.file_stem().is_some_and(|s| w.stem.file_name() == Some(s))).unwrap_or(usize::MAX);
    picked.sort_by_key(|(_, to)| order(to));
    if !picked.iter().any(|(i, _)| VIDEO.iter().any(|v| files[*i as usize].0.to_lowercase().ends_with(&format!(".{v}")))) {
        let _ = manager.session().remove_torrent(&handle, RemoveFlags::DELETE_PARTFILE);
        bail!("the torrent has none of the episodes wanted");
    }
    // each one at its place ("….mkv.part"; a video playable already before, under its name),
    // the folders made; then only they are downloaded
    let mut playable: Vec<PathBuf> = Vec::new();
    // of them, those that play now (their rest coming in time, or whole)
    let mut plays_now: Vec<PathBuf> = Vec::new();
    for (i, to) in &picked {
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // (named already before: a video that played while it came, subtitles whole)
        let early = !part_of(to).exists() && to.exists() && playable_kept(to);
        if early {
            playable.push(to.clone());
            // (it played before: it plays now too, till a check finds a gap)
            if is_video(to) {
                plays_now.push(to.clone());
            }
        }
        handle.rename_file(*i, &if early { to.clone() } else { part_of(to) }.to_string_lossy())?;
    }
    std::thread::sleep(Duration::from_millis(500));
    // what is there already (a download stopped before) is checked and kept: it goes on from there
    if !resumed_from_data && (picked.iter().any(|(_, to)| part_of(to).exists()) || !playable.is_empty()) {
        handle.force_recheck()?;
    }
    // three levels, moving on as episodes are done: the lowest episode not done yet highest (in
    // order, from its start: it plays while it comes), the next one middle, the rest low (their
    // starts and ends first all the same: see the deadlines below); subtitles highest (small)
    let videos: Vec<i32> = picked.iter().filter(|(_, to)| is_video(to) || to.extension().is_some_and(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str()))).map(|(i, _)| *i).collect();
    let levels = |done: &[bool]| -> Vec<u8> {
        let mut p = vec![0u8; files.len()];
        for (i, _) in &picked {
            p[*i as usize] = 7;
        }
        let mut left = videos.iter().filter(|i| !done.get(**i as usize).copied().unwrap_or(false));
        let current = left.next();
        let next = left.next();
        for i in &videos {
            // (never the top level, 7, for a video: libtorrent takes pieces of the top level first
            // and in any order, even when told to go in order; only its ends get it, below)
            p[*i as usize] = if Some(i) == current { 6 } else if Some(i) == next { 4 } else { 1 };
        }
        p
    };
    let mut priorities = levels(&vec![false; files.len()]);
    handle.prioritize_files(&priorities)?;
    // (in order: the current episode from its start)
    if let Err(e) = handle.set_flags(TorrentFlags::SEQUENTIAL_DOWNLOAD) {
        crate::log(&format!("download: in order not set: {e:#}"));
    }
    // each video's start and end first
    let piece = info.piece_length() as i64;
    let entries = info.files();
    // by priority, not deadlines (deadlines take libtorrent off downloading in order: the rest
    // then came in any order): a video's ends a level above its body (the file's level). The
    // files' levels are applied later by libtorrent (after the disk thread), setting every piece
    // to its file's level again: so set again each minute too
    let ends_first = |levels: &[u8]| {
        // (a piece two files share: the higher of their levels, set once)
        let mut want: std::collections::BTreeMap<i32, u8> = std::collections::BTreeMap::new();
        for (i, _) in &picked {
            let f = &entries[*i as usize];
            if f.size <= 0 {
                continue;
            }
            let first = (f.offset / piece) as i32;
            let last = ((f.offset + f.size - 1) / piece) as i32;
            let level = levels.get(*i as usize).copied().unwrap_or(0);
            if level == 0 || level >= 7 {
                continue;
            }
            // (the current and the next episode's ends at the top: in order over both, libtorrent
            // takes the top level first, the rest by place; the next one's end would come last)
            let top = if level >= 4 { 7 } else { level + 1 };
            for p in (first..(first + 8).min(last + 1)).chain(last.saturating_sub(3).max(first)..=last) {
                let w = want.entry(p).or_insert(0);
                *w = (*w).max(top);
            }
        }
        for (p, level) in want {
            let _ = handle.set_piece_priority(p, level);
        }
    };
    ends_first(&priorities);
    // in order again, a moment on (once the files' levels are applied) and each minute: this
    // libtorrent picks in order only between two cursors, which skip the pieces not wanted; a
    // torrent added with nothing wanted (as here) has them closed, and wanting pieces later does
    // not open them again, so it then picks in any order. Turning in order off sets the cursors
    // again (from the first piece wanted and not there), so: off, then on
    //
    // In order only the current episode (the one at level 6): libtorrent picks every piece of its
    // range in index order, the levels 1–6 not looked at (src/piece_picker.cpp, pick_pieces), so
    // with the whole torrent in range, the current episode's pieces all asked of someone (slow
    // peers among them), the fast peers went on to later episodes. Out of the range pieces are
    // picked by level: the next episode first.
    let resequence = |levels: &[u8]| {
        let _ = handle.unset_flags(TorrentFlags::SEQUENTIAL_DOWNLOAD);
        // The next episode too, right after it (when its place in the torrent is after it): the
        // current one whole first, then the next from its start; finished watching the one, the
        // other plays from its start as far as it came (in any order it would have gaps all over)
        let current = picked.iter().map(|(i, _)| *i).find(|i| videos.contains(i) && levels.get(*i as usize) == Some(&6));
        let next = picked.iter().map(|(i, _)| *i).find(|i| videos.contains(i) && levels.get(*i as usize) == Some(&4));
        let set = match current {
            Some(i) => {
                let f = &entries[i as usize];
                let last = match next.map(|n| &entries[n as usize]) {
                    Some(n) if n.offset > f.offset => n.offset + n.size - 1,
                    _ => f.offset + f.size - 1,
                };
                handle.set_sequential_range((f.offset / piece) as i32, (last / piece) as i32)
            }
            None => handle.set_flags(TorrentFlags::SEQUENTIAL_DOWNLOAD),
        };
        if let Err(e) = set {
            crate::log(&format!("download: in order not set: {e:#}"));
        }
    };
    let mut reseq = Some(Instant::now() + Duration::from_secs(3));
    // the pieces the current and next episodes' starts wait for: piece → (since when, what was
    // done for it so far, the bytes come by then)
    let mut stuck: std::collections::HashMap<i32, (Instant, Hold, i64)> = std::collections::HashMap::new();
    let mut checked_stuck = Instant::now();

    let total: i64 = picked.iter().map(|(i, _)| files[*i as usize].1).sum();
    let mut last = Instant::now() - Duration::from_secs(10);
    // the last bytes not coming for a while: the pieces a wanted file shares with one not wanted
    // may not come at all (web seeds do not send them); that neighbour is then let in too, into
    // the work folder (removed at the end)
    let (mut best, mut since, mut widened) = (0i64, Instant::now(), false);
    // the videos whose sound is checked: (file, its first piece), until told
    let mut unchecked: Vec<(i32, i32)> = match sound.is_empty() {
        false => picked
            .iter()
            .filter(|(_, to)| to.extension().is_some_and(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str())))
            .map(|(i, _)| (*i, (entries[*i as usize].offset / piece) as i32))
            .collect(),
        true => Vec::new(),
    };
    let mut paused = false;
    let mut limited = 0i64;
    let mut ranked = -1i64;
    // the files sharing pieces with those wanted, let in when the last bytes do not come
    let mut neighbours: Vec<usize> = Vec::new();
    // how much had come when (the last half minute): how fast it comes
    let mut came: std::collections::VecDeque<(Instant, i64)> = std::collections::VecDeque::new();
    // the videos' lengths (minutes), read from their headers once there
    let mut lengths: std::collections::HashMap<i32, f64> = std::collections::HashMap::new();
    // (how it goes logged a minute apart)
    let mut logged = Instant::now();
    let mut speeds: std::collections::VecDeque<(Instant, i64)> = std::collections::VecDeque::new();
    let mut logged_why = Instant::now();
    // how far the current episode was whole from its start, when (the last minute)
    let mut grew: std::collections::VecDeque<(Instant, i64)> = std::collections::VecDeque::new();
    let mut resume_saved = Instant::now();
    loop {
        // (its resume data each minute when something changed (qBittorrent: each hour, Deluge:
        // 190 s), the blocks kept in memory written first, as Elementum does: in order, many
        // pieces are not whole yet, ended by a fault they would come again)
        if resume_saved.elapsed() >= Duration::from_secs(60) {
            resume_saved = Instant::now();
            let _ = handle.save_resume_data(ResumeDataFlags::SAVE_INFO_DICT | ResumeDataFlags::ONLY_IF_MODIFIED | ResumeDataFlags::FLUSH_DISK_CACHE);
            let checking = handle.status().is_ok_and(|s| format!("{:?}", s.state).starts_with("Checking"));
            if !checking
                && let (Some(f), Ok(have)) = (resume_file(&hash), handle.file_progress(false))
                && let Ok(t) = serde_json::to_string(&have)
            {
                let _ = std::fs::write(f.with_extension("have"), t);
            }
        }
        if control.ends() {
            // (stopped: its resume data once more, a moment for it to be written)
            if !Control::get(&control.cancel) {
                let _ = handle.save_resume_data(ResumeDataFlags::SAVE_INFO_DICT | ResumeDataFlags::FLUSH_DISK_CACHE);
                std::thread::sleep(Duration::from_millis(1500));
            }
            let _ = manager.session().remove_torrent(&handle, RemoveFlags::DELETE_PARTFILE);
            // cancelled: what came goes too, its resume data with it (stopped: kept, the next time
            // goes on from it)
            if Control::get(&control.cancel) {
                if let Some(f) = resume_file(&hash) {
                    let _ = std::fs::remove_file(f.with_extension("have"));
                    let _ = std::fs::remove_file(f);
                }
                let mut gone: Vec<PathBuf> = Vec::new();
                for (_, to) in &picked {
                    gone.push(part_of(to));
                    // (named already to be played: not whole, goes too, and the subtitles found
                    // for it: "….srt", "….cs.srt")
                    if playable.contains(to) {
                        gone.push(to.clone());
                        forget_playable(to);
                        if let (Some(dir), Some(stem)) = (to.parent(), to.file_stem().map(|s| s.to_string_lossy().into_owned())) {
                            for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                                let name = f.file_name().to_string_lossy().into_owned();
                                if name.starts_with(&format!("{stem}.")) && SUBTITLES.iter().any(|x| name.to_lowercase().ends_with(&format!(".{x}"))) {
                                    gone.push(f.path());
                                }
                            }
                        }
                    }
                }
                // (libtorrent lets go of its files a while after: tried again for some seconds)
                for _ in 0..20 {
                    gone.retain(|p| p.exists() && std::fs::remove_file(p).is_err());
                    if gone.is_empty() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                for p in &gone {
                    crate::log(&format!("download: cancelled, cannot remove {} (in use?)", p.display()));
                }
            }
            bail!("stopped");
        }
        let limit = control.limit.load(std::sync::atomic::Ordering::Relaxed);
        if limit != limited {
            limited = limit;
            let _ = handle.set_download_limit(limit.clamp(0, i64::from(i32::MAX)) as i32);
        }
        // its place in the queue (the episodes' order over all downloads)
        let rank = control.rank.load(std::sync::atomic::Ordering::Relaxed);
        if rank != ranked && rank >= 0 {
            ranked = rank;
            let _ = handle.set_queue_position(rank.min(i64::from(i32::MAX)) as i32);
        }
        let pause = Control::get(&control.pause);
        if pause != paused {
            paused = pause;
            // (paused by hand: out of the queue's hands, else it would start it again)
            if paused {
                let _ = handle.unset_flags(TorrentFlags::AUTO_MANAGED);
                handle.pause()?
            } else {
                let _ = handle.set_flags(TorrentFlags::AUTO_MANAGED);
                handle.resume()?
            }
            // (no stall while paused)
            since = Instant::now();
            // (the speeds measured anew: the time paused counted in, the start seemed to grow
            // slowly a minute after going on, not playable)
            came.clear();
            grew.clear();
        }
        let have = handle.file_progress(false)?;
        let done: i64 = picked.iter().map(|(i, _)| have.get(*i as usize).copied().unwrap_or(0)).sum();
        let now = Instant::now();
        came.push_back((now, done));
        while came.front().is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(30)) {
            came.pop_front();
        }
        // bytes a second, of late (paused: none)
        let rate = match came.front() {
            // (from a second on: the first seconds measured too, a held up piece told then)
            Some((t, d)) if !paused && now.duration_since(*t) >= Duration::from_secs(1) => (done - d) as f64 / now.duration_since(*t).as_secs_f64(),
            _ => 0.0,
        };
        // how fast the current episode's whole start grows, of late: what playing it needs (the
        // pieces may come in any order: the swarm's seeds choose what they give)
        let whole_start = picked.iter().find(|(i, to)| is_video(to) && have.get(*i as usize).copied().unwrap_or(0) < files[*i as usize].1).map(|(i, _)| {
            let f = &entries[*i as usize];
            let (first, last) = ((f.offset / piece) as i32, ((f.offset + f.size - 1) / piece) as i32);
            let mut at = first;
            while at <= last && handle.have_piece(at).unwrap_or(false) {
                at += 1;
            }
            ((at as i64) * piece - f.offset).clamp(0, f.size)
        });
        // (paused: not measured; it grew nothing then, and 20 s on that was taken as too slow: an
        // episode playable lost its icon while paused, and after going on until measured again)
        if let Some(w) = whole_start
            && !paused
        {
            grew.push_back((now, w));
        }
        while grew.front().is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(60)) {
            grew.pop_front();
        }
        let start_rate = match (grew.front(), grew.back()) {
            (Some((t0, w0)), Some((t1, w1))) if !paused && t1.duration_since(*t0) >= Duration::from_secs(5) => (w1 - w0) as f64 / t1.duration_since(*t0).as_secs_f64(),
            _ => 0.0,
        };
        // not playable yet: why, each 5 s (a minute apart it came whole, at 30 MB/s)
        if !paused && logged_why.elapsed() >= Duration::from_secs(5)
            && let Some((i, to)) = picked.iter().find(|(i, to)| is_video(to) && !plays_now.contains(to) && have.get(*i as usize).copied().unwrap_or(0) < files[*i as usize].1)
        {
            logged_why = Instant::now();
            let f = &entries[*i as usize];
            let (first, last) = ((f.offset / piece) as i32, ((f.offset + f.size - 1) / piece) as i32);
            let ends: Vec<i32> = (first..(first + 8).min(last + 1)).chain(last.saturating_sub(3).max(first)..=last).filter(|p| !handle.have_piece(*p).unwrap_or(false)).collect();
            let mut at = first;
            while at <= last && handle.have_piece(at).unwrap_or(false) {
                at += 1;
            }
            // (ends missing: up again, libtorrent may have set them back to the file's level; else
            // only a minute on, the end came a minute late)
            if !ends.is_empty() {
                ends_first(&priorities);
            }
            crate::log(&format!(
                "download: not playable yet{}: ends missing {ends:?} (levels {:?}), whole from its start {} MB (gap at piece {at}), it grows {:.1} MB/s, all {:.1} MB/s, {} of {} MB come",
                if to.exists() { " (named)" } else { "" },
                ends.iter().map(|p| handle.piece_priority(*p).unwrap_or(255)).collect::<Vec<_>>(),
                (((at as i64) * piece - f.offset).clamp(0, f.size)) >> 20,
                start_rate / 1e6,
                rate / 1e6,
                have.get(*i as usize).copied().unwrap_or(0) >> 20,
                f.size >> 20
            ));
        }
        // how it goes, a minute apart (in the log): what is there from the start without a gap
        // against all that came, and who sends it (to tell why gaps stay)
        if logged.elapsed() >= Duration::from_secs(60) {
            logged = Instant::now();
            if let Some((i, to)) = picked.iter().find(|(i, to)| is_video(to) && have.get(*i as usize).copied().unwrap_or(0) < files[*i as usize].1) {
                let f = &entries[*i as usize];
                let (first, last) = ((f.offset / piece) as i32, ((f.offset + f.size - 1) / piece) as i32);
                let mut at = first;
                while at <= last && handle.have_piece(at).unwrap_or(false) {
                    at += 1;
                }
                let ahead = ((at as i64) * piece - f.offset).clamp(0, f.size);
                let st = handle.status().ok();
                // (who sends what: logged when libtorrent answers)
                let _ = handle.post_peer_info();
                // (why a gap stays at the start: logged when libtorrent answers)
                *FIRST_MISSING.lock().unwrap() = Some((
                    at,
                    handle.piece_priority(at).unwrap_or(255),
                    format!(
                        "files {:?}, its middle piece {}",
                        handle.file_priorities().unwrap_or_default().iter().take(12).collect::<Vec<_>>(),
                        handle.piece_priority((first + last) / 2).unwrap_or(255)
                    ),
                ));
                // (its ends a level up again: libtorrent set them back to the file's level)
                ends_first(&priorities);
                // (why it is not playable yet: its ends, how long it plays, how fast its start grows)
                let ends: Vec<(i32, u8)> = (first..(first + 8).min(last + 1))
                    .chain(last.saturating_sub(3).max(first)..=last)
                    .filter(|p| !handle.have_piece(*p).unwrap_or(false))
                    .map(|p| (p, handle.piece_priority(p).unwrap_or(255)))
                    .collect();
                // (held up a minute: asked of the fastest peers too)
                for (p, _) in &ends {
                    let _ = handle.set_piece_deadline(*p, 0, false);
                }
                crate::log(&format!(
                    "download: playable? ends missing {ends:?}, plays {:?} min, start grows {:.1} MB/s (all {:.1}), {} MB to come; {}",
                    lengths.get(i).copied(),
                    start_rate / 1e6,
                    rate / 1e6,
                    (f.size - ahead) >> 20,
                    if plays_now.contains(to) { "playable" } else if playable.contains(to) { "named, not playable now" } else if unchecked.iter().any(|(j, _)| j == i) { "sound not checked yet" } else { "not yet" }
                ));
                let _ = handle.post_download_queue();
                let _ = handle.post_piece_availability();
                // (in order, from the first piece not there: its cursors set again)
                let in_order = st.as_ref().is_some_and(|s| s.flags.contains(TorrentFlags::SEQUENTIAL_DOWNLOAD));
                resequence(&priorities);
                crate::log(&format!(
                    "download: {}: {} MB whole from its start, {} of {} MB come; {} seeds, {} peers, {:.1} MB/s, pieces {} kB; sent to others {} MB, {:.1} MB/s; in order: {}",
                    to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    ahead >> 20,
                    have.get(*i as usize).copied().unwrap_or(0) >> 20,
                    f.size >> 20,
                    st.as_ref().map_or(0, |s| s.num_seeds),
                    st.as_ref().map_or(0, |s| s.num_peers),
                    rate / 1e6,
                    piece >> 10,
                    st.as_ref().map_or(0, |s| s.all_time_upload) >> 20,
                    st.as_ref().map_or(0, |s| s.upload_payload_rate) as f64 / 1e6,
                    if in_order { "yes" } else { "no (set again)" },
                ));
                // (each file: MB in whole pieces checked, and MB come to the byte; far apart, the
                // disk lags behind or libtorrent's count by pieces does)
                let by_piece = handle.file_progress(true).unwrap_or_default();
                crate::log(&format!(
                    "download: files, MB checked/come: {}",
                    picked
                        .iter()
                        .map(|(j, _)| format!("{}/{}", by_piece.get(*j as usize).copied().unwrap_or(0) >> 20, have.get(*j as usize).copied().unwrap_or(0) >> 20))
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
            }
        }
        // a video whose start and end are there (and its sound told, when asked), and whose
        // rest comes before playing from its start would get to it: under its name already, so
        // it can be played (a player or DMS reads what is there; what is not there yet would
        // play as broken, so it must not be got to). Whether it plays now told as it goes (its
        // rest coming slower, it may not any more: told so, its name kept)
        // (playable once: stays so till it is known not to be, its start's growth measured (20 s)
        // and nothing being checked: started anew, or libtorrent checking what is there, it
        // stays as it was)
        let measured = !handle.status().is_ok_and(|s| format!("{:?}", s.state).starts_with("Checking"))
            && matches!((grew.front(), grew.back()), (Some((t0, _)), Some((t1, _))) if t1.duration_since(*t0) >= Duration::from_secs(20));
        for (i, to) in &picked {
            if !is_video(to) || unchecked.iter().any(|(j, _)| j == i) {
                continue;
            }
            let f = &entries[*i as usize];
            if f.size <= 0 {
                continue;
            }
            // (whole: plays)
            if have.get(*i as usize).is_some_and(|b| *b >= f.size) {
                if playable.contains(to) && !plays_now.contains(to) {
                    plays_now.push(to.clone());
                }
                continue;
            }
            let (first, last) = ((f.offset / piece) as i32, ((f.offset + f.size - 1) / piece) as i32);
            let ends = (first..(first + 8).min(last + 1)).chain(last.saturating_sub(3).max(first)..=last);
            if !ends.into_iter().all(|p| handle.have_piece(p).unwrap_or(false)) {
                if measured {
                    plays_now.retain(|p| p != to);
                }
                continue;
            }
            // what is there from its start on, without a gap
            let mut at = first;
            while at <= last && handle.have_piece(at).unwrap_or(false) {
                at += 1;
            }
            let ahead = ((at as i64) * piece - f.offset).clamp(0, f.size);
            // how long it plays (its header, under either name; not told: as a usual episode)
            if !lengths.contains_key(i) && let Some(m) = crate::sync::video_minutes(&part_of(to)).or_else(|| crate::sync::video_minutes(to)) {
                lengths.insert(*i, m);
            }
            let seconds = lengths.get(i).copied().unwrap_or(45.0) * 60.0;
            // the rest comes in 80 % of the time it plays (a margin for a slower while), as fast
            // as its whole start has grown of late (not as all comes: in any order, it may leave
            // the gap just ahead of the player); playing already, it stops only when the rest
            // would not come even in the whole time (no flickering on a slower minute)
            let left = (f.size - ahead) as f64;
            let speed = start_rate.min(rate);
            let in_time = left <= 0.8 * speed * seconds;
            let still = plays_now.contains(to) && left <= speed * seconds;
            if in_time || still {
                if !plays_now.contains(to) {
                    plays_now.push(to.clone());
                }
            } else if measured {
                plays_now.retain(|p| p != to);
            }
            if in_time && !playable.contains(to) && !to.exists() && handle.rename_file(*i, &to.to_string_lossy()).is_ok() {
                remember_playable(to);
                playable.push(to.clone());
            }
        }
        // subtitles whole: under their names at once (no need to wait for the videos: they serve
        // to check the timing of those downloaded meanwhile)
        for (i, to) in &picked {
            if playable.contains(to) || is_video(to) || to.exists() {
                continue;
            }
            let size = files[*i as usize].1;
            if size > 0 && have.get(*i as usize).is_some_and(|b| *b >= size) && handle.rename_file(*i, &to.to_string_lossy()).is_ok() {
                remember_playable(to);
                playable.push(to.clone());
            }
        }
        // its start there (its first 4 MB): what its header says of the sound
        let mut told = Vec::new();
        for &(i, first) in &unchecked {
            let pieces = ((4i64 << 20) / piece).max(1) as i32;
            if !(first..first + pieces).all(|p| handle.have_piece(p).unwrap_or(false)) {
                continue;
            }
            let path = part_of(&picked.iter().find(|(j, _)| *j == i).map(|(_, t)| t.clone()).unwrap_or_default());
            told.push(i);
            let Some(tracks) = crate::sync::audio_languages(&path) else { continue };
            let known: Vec<String> = tracks.iter().flatten().cloned().collect();
            // (kept: looked for again, its sound known, not guessed from its name)
            if !known.is_empty() {
                crate::facts::remember_sound(release, Some(&hash), files.iter().map(|f| f.1).sum(), &known);
            }
            // none saying a language: cannot be told, kept
            if !known.is_empty() && !known.iter().any(|l| sound.contains(l)) && tracks.iter().all(Option::is_some) {
                let _ = manager.session().remove_torrent(&handle, RemoveFlags::DELETE_PARTFILE);
                std::thread::sleep(Duration::from_millis(500));
                // put aside (out of the library), not deleted yet
                let aside = work.join("set-aside");
                let _ = std::fs::create_dir_all(&aside);
                let mut kept = Vec::new();
                for (_, to) in &picked {
                    let part = part_of(to);
                    let there = aside.join(part.file_name().unwrap_or_default());
                    if std::fs::rename(&part, &there).is_ok() || copy_then_remove(&part, &there) {
                        kept.push(there);
                    }
                }
                return Err(NoSound { has: known, kept }.into());
            }
        }
        unchecked.retain(|(i, _)| !told.contains(i));
        if done > best {
            (best, since) = (done, Instant::now());
        } else if !widened && since.elapsed() >= Duration::from_secs(60) && total - done <= 2 * piece * picked.len() as i64 {
            widened = true;
            for (i, _) in &picked {
                let f = &entries[*i as usize];
                let (first, last) = (f.offset / piece, (f.offset + f.size - 1) / piece);
                for (j, g) in entries.iter().enumerate() {
                    let (gf, gl) = (g.offset / piece, (g.offset + g.size.max(1) - 1) / piece);
                    if priorities[j] == 0 && g.size > 0 && (gf <= first && first <= gl || gf <= last && last <= gl) {
                        neighbours.push(j);
                    }
                }
            }
            for &j in &neighbours {
                priorities[j] = priorities[j].max(1);
            }
            handle.prioritize_files(&priorities)?;
            ends_first(&priorities);
            reseq = Some(Instant::now() + Duration::from_secs(3));
        }
        // an episode done: the highest level to the next one (and the middle one on)
        if let Ok(have) = handle.file_progress(true) {
            let finished: Vec<bool> = have.iter().enumerate().map(|(i, b)| files.get(i).is_some_and(|f| f.1 > 0 && *b >= f.1)).collect();
            let mut now = levels(&finished);
            for &j in &neighbours {
                now[j] = now[j].max(1);
            }
            if now != priorities {
                priorities = now;
                handle.prioritize_files(&priorities)?;
                ends_first(&priorities);
                reseq = Some(Instant::now() + Duration::from_secs(3));
            }
        }
        if reseq.is_some_and(|at| Instant::now() >= at) {
            reseq = None;
            resequence(&priorities);
            // (the files' levels applied by now, the ends set back to them: up again)
            ends_first(&priorities);
        }
        // the piece the current and the next episodes' starts wait for, held up by a slow peer
        // (in order, the rest goes on past it, the start stays: not playable, the next episode not
        // begun), more and more: asked of the fastest peers too once the rest came 100 MB past it
        // or after half a minute; still not there 10 s on, the top level (every peer asked for it);
        // 20 s on, asked anew (a slow peer's requests for it dropped)
        if checked_stuck.elapsed() >= Duration::from_secs(2) {
            checked_stuck = Instant::now();
            // (who sends now, for the next look: answered as an alert)
            let _ = handle.post_peer_info();
            let come = handle.status().map_or(0, |s| s.total_wanted_done);
            let watched: Vec<i32> = picked.iter().map(|(i, _)| *i).filter(|i| videos.contains(i) && matches!(priorities.get(*i as usize), Some(&6) | Some(&4))).collect();
            let mut waiting: Vec<i32> = Vec::new();
            for i in watched {
                let f = &entries[i as usize];
                let (first, last) = ((f.offset / piece) as i32, ((f.offset + f.size - 1) / piece) as i32);
                let mut at = first;
                while at <= last && handle.have_piece(at).unwrap_or(false) {
                    at += 1;
                }
                if at <= last {
                    waiting.push(at);
                }
            }
            // (pieces there now, or no longer waited for: back to as they were)
            stuck.retain(|p, (since, hold, then)| {
                let keep = waiting.contains(p);
                // (how long a piece waited for, and how much came past it meanwhile: what is
                // usual, to tell a held up one)
                if !keep && handle.have_piece(*p).unwrap_or(false) && since.elapsed() >= Duration::from_secs(1) {
                    crate::log(&format!("download: piece {p} came, waited for {:.0} s, {} MB came past it", since.elapsed().as_secs_f64(), (come - *then) / 1_000_000));
                }
                // (the next two keep theirs: they come next anyway)
                if !keep && *hold != Hold::Watched {
                    let _ = handle.reset_piece_deadline(*p);
                }
                keep
            });
            for p in waiting {
                let entry = stuck.entry(p).or_insert((Instant::now(), Hold::Watched, come));
                let (since, hold, then) = *entry;
                let held = since.elapsed();
                // as Elementum (a player over libtorrent) does: in order, a slow peer's block is
                // taken over by an idle one only when every piece wanted is going already, so the
                // piece stays until that peer times out; a deadline lifts it (and asks the fastest
                // peers). Only once held up (not from the start: the first deadline cancels every
                // request going, and a deadline limits how much is asked of a peer): not there in
                // 10 s; it and the next two, 100 ms apart (their order kept); still held 20 s on,
                // asked anew
                let deadlines = |p: i32| {
                    for (k, q) in (p..p + 3).enumerate() {
                        if q < info.num_pieces() && !handle.have_piece(q).unwrap_or(true) {
                            let _ = handle.set_piece_deadline(q, k as i32 * 100, false);
                        }
                    }
                };
                // held up: waited 3 times as long as a piece takes from one peer (its size at the
                // speed a peer sends on average: whatever the torrent, its pieces, its peers), at
                // least 2 s, with at least a piece's worth come past it meanwhile (faster peers
                // there: none, a slow swarm is not hurried); 10 s at most
                // (the sources sending to us now, not all connected: most send nothing)
                let sending = SENDING.lock().unwrap().get(&handle.id()).copied().unwrap_or(0).max(1);
                let per_peer = rate / sending as f64;
                let limit = if per_peer > 0.0 { Duration::from_secs_f64((3.0 * piece as f64 / per_peer).clamp(2.0, 10.0)) } else { Duration::from_secs(10) };
                let next = match hold {
                    Hold::Watched if held >= Duration::from_secs(10) || (held >= limit && come - then >= piece) => {
                        crate::log(&format!("download: piece {p} held up ({} s, limit {:.1} s from {sending} sending, {} MB came past it): deadlines for it and the next two", held.as_secs(), limit.as_secs_f64(), (come - then) / 1_000_000));
                        deadlines(p);
                        Some(Hold::Told(Instant::now()))
                    }
                    Hold::Told(at) if at.elapsed() >= Duration::from_secs(20) => {
                        crate::log(&format!("download: piece {p} still held up ({} s): asked anew", held.as_secs()));
                        for q in p..p + 3 {
                            let _ = handle.reset_piece_deadline(q);
                        }
                        deadlines(p);
                        Some(Hold::Told(Instant::now()))
                    }
                    _ => None,
                };
                if let Some(h) = next {
                    entry.1 = h;
                }
            }
        }
        if last.elapsed() >= Duration::from_millis(1000) {
            last = Instant::now();
            let s = handle.status()?;
            // the torrent failing (a file shorter than its data said…): taken off, its part file
            // (the pieces of files not wanted) removed; the caller tries it again (once)
            if !s.error.is_empty() {
                // (its part file goes: only pieces of files not wanted, they come again)
                let _ = manager.session().remove_torrent(&handle, RemoveFlags::DELETE_PARTFILE);
                std::thread::sleep(Duration::from_millis(500));
                return Err(FilesFixed { error: s.error.clone() }.into());
            }
            // (while checked: what was there last time, at least; what the check finds after)
            let checking = format!("{:?}", s.state).starts_with("Checking");
            let shown = |i: i32| {
                let now = have.get(i as usize).copied().unwrap_or(0);
                if checking { now.max(remembered.get(i as usize).copied().unwrap_or(0)) } else { now }
            };
            progress(&Progress {
                state: format!("{:?}", s.state),
                done: picked.iter().map(|(i, _)| shown(*i)).sum(),
                total,
                rate: if paused { 0 } else { i64::from(s.download_payload_rate) },
                avg_rate: {
                    // (a sample each 1.5 s, the last 30: qBittorrent's; cleared when paused, as
                    // it does when stopped)
                    if paused {
                        speeds.clear();
                    } else if speeds.back().is_none_or(|(t, _): &(Instant, i64)| t.elapsed() >= Duration::from_millis(1500)) {
                        speeds.push_back((Instant::now(), i64::from(s.download_payload_rate)));
                        if speeds.len() > 30 {
                            speeds.pop_front();
                        }
                    }
                    if speeds.is_empty() { 0 } else { speeds.iter().map(|(_, r)| r).sum::<i64>() / speeds.len() as i64 }
                },
                seeds: s.num_seeds,
                peers: (s.num_peers - s.num_seeds).max(0),
                metadata: false,
                paused,
                playable: plays_now.iter().chain(playable.iter().filter(|p| !is_video(p))).cloned().collect(),
                sure: !paused && matches!((grew.front(), grew.back()), (Some((t0, _)), Some((t1, _))) if t1.duration_since(*t0) >= Duration::from_secs(5)),
                // (to the byte, as `done` is: by whole pieces it fell gigabytes behind it)
                files: picked.iter().map(|(i, to)| (to.clone(), shown(*i), files[*i as usize].1)).collect(),
            });
        }
        if done >= total {
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    // all there: no seeding; the torrent and its own files go, the episodes get their names (its
    // resume data too)
    manager.session().remove_torrent(&handle, RemoveFlags::DELETE_PARTFILE)?;
    if let Some(f) = resume_file(&hash) {
        let _ = std::fs::remove_file(f.with_extension("have"));
        let _ = std::fs::remove_file(f);
    }
    std::thread::sleep(Duration::from_millis(1000));
    // what came into the work folder (neighbours let in above) goes: only the torrent's own
    // paths there, never the episodes (they were moved out to their places)
    if widened {
        for f in &entries {
            let p = work.join(&f.path);
            if p.starts_with(&work) && p.is_file() && !picked.iter().any(|(_, to)| part_of(to) == p) {
                let _ = std::fs::remove_file(&p);
            }
        }
        if let Some(root) = entries.first().and_then(|f| f.path.split(['/', '\\']).next()).filter(|r| !r.is_empty()) {
            let dir = work.join(root);
            if dir != work && dir.starts_with(&work) {
                let _ = remove_empty_dirs(&dir);
            }
        }
    }
    let mut out = Outcome::default();
    for (_, to) in picked {
        // named already (playable while downloading): whole now
        if playable.contains(&to) {
            forget_playable(&to);
            out.files.push(to);
            continue;
        }
        let part = part_of(&to);
        let to = if to.exists() { crate::fsops::free_name(&to) } else { to };
        std::fs::rename(&part, &to).with_context(|| format!("cannot name {}", to.display()))?;
        out.files.push(to);
    }
    if let Source::File(file) = &source {
        let _ = std::fs::remove_file(file);
    }
    Ok(out)
}

fn is_video(p: &Path) -> bool {
    p.extension().is_some_and(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// Videos named already while still downloading (to be played): kept in the work folder's
/// list, so a download going on later knows the file under that name is not whole.
fn playable_file() -> Option<PathBuf> {
    work_dir().map(|w| w.join("playable.json"))
}

fn playable_list() -> Vec<String> {
    playable_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_playable(list: &[String]) {
    if let Some(f) = playable_file() {
        let _ = std::fs::write(f, serde_json::to_string(list).unwrap_or_default());
    }
}

fn remember_playable(p: &Path) {
    let mut l = playable_list();
    let k = p.to_string_lossy().into_owned();
    if !l.contains(&k) {
        l.push(k);
        save_playable(&l);
    }
}

fn forget_playable(p: &Path) {
    let mut l = playable_list();
    let k = p.to_string_lossy().into_owned();
    l.retain(|x| *x != k);
    save_playable(&l);
}

/// Whether `p` is a video named early by a download not finished (see `remember_playable`).
pub fn playable_kept(p: &Path) -> bool {
    playable_list().iter().any(|x| Path::new(x) == p)
}

/// Moves a file to another drive (rename cannot): copied, then removed.
fn copy_then_remove(from: &Path, to: &Path) -> bool {
    std::fs::copy(from, to).is_ok() && std::fs::remove_file(from).is_ok()
}

/// Removes `dir` and the folders in it when they are empty (files are left, and so their folders).
fn remove_empty_dirs(dir: &Path) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)?.flatten() {
        if e.path().is_dir() {
            let _ = remove_empty_dirs(&e.path());
        }
    }
    std::fs::remove_dir(dir)
}

/// "…\\03 - Sabrina.mkv" → "…\\03 - Sabrina.mkv.part" (players and DMS leave it alone).
fn part_of(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// Whether a subtitle file's tag ("cze", "czech") is the language `code` ("cs").
fn same_language(tag: &str, code: &str) -> bool {
    let names: &[&str] = match code {
        "cs" => &["cs", "cz", "cze", "ces", "czech", "cesky"],
        "sk" => &["sk", "slo", "slk", "slovak"],
        "en" => &["en", "eng", "english"],
        _ => &[],
    };
    names.contains(&tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_a_season_pack() {
        let files: Vec<(String, i64)> = [
            ("Show.S01.1080p.WEB-DL-NTb/Show.S01E01.1080p.WEB-DL-NTb.mkv", 1_500_000_000),
            ("Show.S01.1080p.WEB-DL-NTb/Show.S01E02.1080p.WEB-DL-NTb.mkv", 1_400_000_000),
            ("Show.S01.1080p.WEB-DL-NTb/Sample/show.s01e01.sample.mkv", 30_000_000),
            ("Show.S01.1080p.WEB-DL-NTb/Show.S01E02.1080p.WEB-DL-NTb.cs.srt", 40_000),
            ("Show.S01.1080p.WEB-DL-NTb/Show.S01E02.1080p.WEB-DL-NTb.de.srt", 40_000),
            ("Show.S01.1080p.WEB-DL-NTb/NTb.nfo", 2_000),
        ]
        .iter()
        .map(|(p, s)| (p.to_string(), *s))
        .collect();
        let wanted = vec![Wanted { season: 1, episode: 2, stem: PathBuf::from("/lib/Show/Season 1/02 - Two") }];
        let got = pick_files(&files, "Show", &wanted, &["cs".to_string()], None, false, false);
        assert_eq!(got, vec![(1, PathBuf::from("/lib/Show/Season 1/02 - Two.mkv")), (3, PathBuf::from("/lib/Show/Season 1/02 - Two.cs.srt"))]);
        // the code left out (as set): the text subtitles without it
        let got = pick_files(&files, "Show", &wanted, &["cs".to_string()], None, true, false);
        assert_eq!(got, vec![(1, PathBuf::from("/lib/Show/Season 1/02 - Two.mkv")), (3, PathBuf::from("/lib/Show/Season 1/02 - Two.srt"))]);
    }

    #[test]
    fn picture_subtitles_only_without_text_ones() {
        let f = |v: &[(&str, i64)]| -> Vec<(String, i64)> { v.iter().map(|(p, s)| (p.to_string(), *s)).collect() };
        let wanted = vec![Wanted { season: 4, episode: 1, stem: PathBuf::from("/lib/01 - One") }];
        // VobSub alone: its .idx and .sub both
        let vobsub = f(&[("P/Show.S04E01.1080p.BluRay.x264-DEPTH.mkv", 3_500_000_000), ("P/Subs/Show.S04E01.cze.idx", 90_000), ("P/Subs/Show.S04E01.cze.sub", 2_700_000)]);
        // (in pictures: with the code all the same)
        let got = pick_files(&vobsub, "Show", &wanted, &["cs".to_string()], None, true, false);
        assert_eq!(got, vec![(0, PathBuf::from("/lib/01 - One.mkv")), (1, PathBuf::from("/lib/Subs/01 - One.cs.idx")), (2, PathBuf::from("/lib/Subs/01 - One.cs.sub"))]);
        // kept beside (the setting): as any, the code left out as set
        let got = pick_files(&vobsub, "Show", &wanted, &["cs".to_string()], None, true, true);
        assert_eq!(got, vec![(0, PathBuf::from("/lib/01 - One.mkv")), (1, PathBuf::from("/lib/01 - One.idx")), (2, PathBuf::from("/lib/01 - One.sub"))]);
        // text ones there too: those only
        let both = f(&[("P/Show.S04E01.1080p.BluRay.x264-DEPTH.mkv", 3_500_000_000), ("P/Subs/Show.S04E01.cze.idx", 90_000), ("P/Subs/Show.S04E01.cze.sub", 2_700_000), ("P/Subs/Show.S04E01.cze.srt", 40_000)]);
        let got = pick_files(&both, "Show", &wanted, &["cs".to_string()], None, false, false);
        assert_eq!(got, vec![(0, PathBuf::from("/lib/01 - One.mkv")), (3, PathBuf::from("/lib/01 - One.cs.srt"))]);
    }

    #[test]
    fn files_saying_no_episode() {
        let files: Vec<(String, i64)> = [
            ("item/The Beverly Hillbillies - Getting Settled HQ.mkv", 1_076_863_101),
            ("item/The Beverly Hillbillies - Getting Settled HQ.mp4", 162_654_711),
            ("item/item.thumbs/The Beverly Hillbillies - Getting Settled HQ_000001.jpg", 99_196),
        ]
        .iter()
        .map(|(p, s)| (p.to_string(), *s))
        .collect();
        let wanted = vec![Wanted { season: 1, episode: 2, stem: PathBuf::from("/lib/02 - Getting Settled") }];
        let got = pick_files(&files, "The Beverly Hillbillies", &wanted, &[], Some((1, 2)), false, false);
        assert_eq!(got, vec![(0, PathBuf::from("/lib/02 - Getting Settled.mkv"))]);
    }
}

#[cfg(test)]
mod given_tests {
    use super::*;

    #[test]
    fn names_of_given_torrents() {
        assert_eq!(magnet_name("magnet:?xt=urn:btih:abc&dn=Orphan.Black.S04.1080p+WEB%2DDL-NTb&tr=x").as_deref(), Some("Orphan.Black.S04.1080p WEB-DL-NTb"));
        assert_eq!(magnet_name("magnet:?xt=urn:btih:abc"), None);
        assert_eq!(magnet_name("magnet:?dn=a%2"), Some("a%2".into()));
        let t = b"d8:announce3:abc4:infod5:filesld6:lengthi1e4:pathl5:a.mkveee4:name17:Show.S01.1080p-XY12:piece lengthi1eee";
        assert_eq!(torrent_name(t).as_deref(), Some("Show.S01.1080p-XY"));
        let f = |p: &str| (p.to_string(), 1i64);
        let langs = vec!["cs".to_string(), "en".to_string()];
        let files = [f("Show.S04/Show.S04E01.mkv"), f("Show.S04/Subs/Show.S04E01.cs.idx"), f("Show.S04/Subs/Show.S04E01.cs.sub"), f("Show.S04/Subs/S04E01/3_English.srt")];
        assert_eq!(subtitles_brought(&files, &langs), vec![("cs".to_string(), true), ("en".to_string(), false)]);
        assert!(subtitles_brought(&[f("Show.S04E01.mkv")], &langs).is_empty());
    }
}
