//! The downloading process (`episodist agent`): one queue for every window, kept on disk and
//! downloaded one job after another; windows (and later a phone) ask it over HTTP on this
//! computer (see `episodist::queue`). An icon in the tray while something downloads.
// SPDX-License-Identifier: GPL-3.0-or-later

use episodist::download::{self, Control};
use episodist::queue::{self, Job, JobState, Key, Status};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A job here: what it is, how it goes, its control; when it ended (kept a while for the
/// windows to see).
struct Entry {
    job: Job,
    state: JobState,
    control: Arc<Control>,
    ended: Option<Instant>,
    /// Failed for a while: tried again then; how many times it failed so in a row
    retry_at: Option<Instant>,
    tries: u32,
}

#[derive(Default)]
pub(crate) struct Shared {
    entries: Vec<Entry>,
    /// Finished since the tray last looked: what to tell ("Supacell 1×02")
    pub(crate) finished: Vec<String>,
    /// Failed since the tray last looked: what and why
    pub(crate) failed: Vec<String>,
    /// Downloads asked for whose torrents are still read (their files to plan): shown at once,
    /// as their torrent's content being found out, till they are queued
    preparing: Vec<JobState>,
    /// The order of the seasons (show's id, season) as set by "go first" (the window's, a
    /// phone's menu): who goes first; empty: the show first queued, its lowest season first
    order: Vec<(u64, u32)>,
}

impl Shared {
    /// The episodes queued (running or failed): not missing, for the library's look.
    pub(crate) fn queued_keys(&self) -> Vec<Key> {
        self.entries.iter().filter(|e| e.state.status.is_running() || matches!(e.state.status, Status::Failed(_))).flat_map(|e| e.job.keys.clone()).collect()
    }

    /// The jobs as told: a show's in the episodes' order (whenever each was sent), the shows in
    /// the order first queued.
    pub(crate) fn states(&self) -> Vec<JobState> {
        let mut all: Vec<JobState> = self.entries.iter().map(|e| e.state.clone()).chain(self.preparing.iter().cloned()).collect();
        let shows: Vec<String> = all.iter().map(|j| j.show.clone()).fold(Vec::new(), |mut v, s| {
            if !v.contains(&s) {
                v.push(s);
            }
            v
        });
        all.sort_by_key(|j| (shows.iter().position(|s| *s == j.show), j.keys.iter().map(|k| (k.1, k.2)).min()));
        // (then as set: stable, so the rest keeps that order)
        all.sort_by_key(|j| self.dragged(&j.keys));
        all
    }

    /// Where a job's season stands in the order set: its place; not in it, right after the
    /// last of its show's seasons there (a season added later), else after them all.
    fn dragged(&self, keys: &[Key]) -> (usize, u8) {
        let Some(k) = keys.iter().min_by_key(|k| (k.1, k.2)) else { return (usize::MAX, 0) };
        if let Some(i) = self.order.iter().position(|g| *g == (k.0, k.1)) {
            return (i, 0);
        }
        match self.order.iter().rposition(|g| g.0 == k.0) {
            Some(i) => (i, 1),
            None => (usize::MAX, 0),
        }
    }

    fn add(&mut self, job: Job) {
        // the same episodes queued again: not twice
        if self.entries.iter().any(|e| e.state.status.is_running() && e.job.keys.iter().any(|k| job.keys.contains(k))) {
            return;
        }
        episodist::log(&format!("download: {} {}: queued ({})", job.show, what(&job.keys), job.release.title));
        let state = JobState {
            keys: job.keys.clone(),
            show: job.show.clone(),
            release: job.release.title.clone(),
            status: Status::Waiting,
            // (paused before the downloader started again: still)
            paused: job.paused,
            targets: job.targets.iter().map(|t| t.stem.clone()).collect(),
            size: 0,
        };
        let control = Arc::new(Control::default());
        Control::set(&control.pause, job.paused);
        self.entries.push(Entry { job, state, control, ended: None, retry_at: None, tries: 0 });
    }

    /// The queue kept: those running and those failed (tried again when the process starts).
    fn save(&self) {
        // (the done ones too while others of their season go: shown with them after a restart)
        queue::save(
            &self
                .entries
                .iter()
                .filter(|e| e.state.status.is_running() || matches!(e.state.status, Status::Failed(_)) || (matches!(e.state.status, Status::Done) && self.season_going(&e.job)))
                .map(|e| {
                    let mut j = e.job.clone();
                    j.done = matches!(e.state.status, Status::Done);
                    j
                })
                .collect::<Vec<_>>(),
        );
    }

    /// Whether others of a job's season (its show's) still go.
    fn season_going(&self, job: &Job) -> bool {
        self.entries.iter().any(|e| e.state.status.is_running() && e.job.show == job.show && e.job.keys.iter().any(|k| job.keys.iter().any(|j| j.0 == k.0 && j.1 == k.1)))
    }

    /// Failed jobs of these episodes tried again.
    pub(crate) fn retry(&mut self, keys: &[Key]) {
        for e in self.entries.iter_mut().filter(|e| matches!(e.state.status, Status::Failed(_)) && e.job.keys.iter().any(|k| keys.contains(k))) {
            e.state.status = Status::Waiting;
            e.ended = None;
            e.retry_at = None;
            e.tries = 0;
            e.control = Arc::new(Control::default());
        }
        self.save();
    }

    fn touching<'a>(&'a mut self, keys: &'a [Key]) -> impl Iterator<Item = &'a mut Entry> + 'a {
        self.entries.iter_mut().filter(move |e| e.state.status.is_running() && e.job.keys.iter().any(|k| keys.contains(k)))
    }

    pub(crate) fn pause(&mut self, keys: &[Key], on: bool) {
        for e in self.touching(keys) {
            Control::set(&e.control.pause, on);
            e.job.paused = on;
            e.state.paused = on;
            if let Status::Going(g) = &mut e.state.status {
                g.paused = on;
            }
        }
        // (kept: paused still after a restart)
        self.save();
    }

    pub(crate) fn cancel(&mut self, keys: &[Key]) {
        // failed ones: off the queue
        for e in self.entries.iter_mut().filter(|e| matches!(e.state.status, Status::Failed(_)) && e.job.keys.iter().any(|k| keys.contains(k))) {
            e.state.status = Status::Cancelled;
            e.ended = Some(Instant::now());
        }
        for e in self.touching(keys) {
            Control::set(&e.control.cancel, true);
            // not begun: gone at once (one going ends when its download notices)
            if matches!(e.state.status, Status::Waiting | Status::Retrying { .. }) {
                e.state.status = Status::Cancelled;
                e.ended = Some(Instant::now());
            }
        }
        self.save();
    }

}

/// Each change of the jobs' states (counted), and a wake-up for the windows listening for them.
static CHANGES: Mutex<u64> = Mutex::new(0);
static CHANGED: std::sync::Condvar = std::sync::Condvar::new();

/// Something about the jobs changed: told to the windows listening.
fn changed() {
    *CHANGES.lock().unwrap() += 1;
    CHANGED.notify_all();
}

/// Tells a window the jobs' states as they change (Server-Sent Events): the state at once, then
/// at each change; and a season's options anew ("event: options") as who shares its releases is
/// learned, while they are asked and once more when done; a ping now and then (a window gone
/// ends this).
fn events(mut out: std::net::TcpStream, shared: &Arc<Mutex<Shared>>) -> std::io::Result<()> {
    write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n")?;
    let mut last = String::new();
    let mut seen = u64::MAX;
    let mut learned = episodist::swarm::learned_count();
    // (the seasons being asked when last told: told once more when done)
    let mut asking: Vec<(u64, u32)> = Vec::new();
    // (what the seasons' searches did when last told)
    let mut phases: Vec<((u64, u32), &'static str)> = Vec::new();
    loop {
        let now = *CHANGES.lock().unwrap();
        if now != seen {
            seen = now;
            let state = serde_json::to_string(&shared.lock().unwrap().states()).unwrap_or_default();
            if state != last {
                write!(out, "data: {state}\n\n")?;
                out.flush()?;
                last = state;
            }
            // a season's search gone on to another step (or done): "event: phase"
            let mut now_phases = episodist::missing::phases();
            now_phases.sort();
            if now_phases != phases {
                for (k, p) in &now_phases {
                    if !phases.contains(&(*k, p)) {
                        write!(out, "event: phase\ndata: {}\n\n", serde_json::json!({ "id": k.0, "season": k.1, "phase": p }))?;
                    }
                }
                for (k, _) in phases.iter().filter(|(k, _)| !now_phases.iter().any(|(n, _)| n == k)) {
                    write!(out, "event: phase\ndata: {}\n\n", serde_json::json!({ "id": k.0, "season": k.1, "phase": null }))?;
                }
                out.flush()?;
                phases = now_phases;
            }
            let count = episodist::swarm::learned_count();
            if count != learned {
                learned = count;
                let now_asking = crate::phone::seasons_asking();
                let queued: Vec<Key> = shared.lock().unwrap().entries.iter().filter(|e| e.state.status.is_running() || matches!(e.state.status, Status::Failed(_))).flat_map(|e| e.job.keys.clone()).collect();
                for &(id, season) in now_asking.iter().chain(asking.iter().filter(|k| !now_asking.contains(k))) {
                    if let Some(Ok(mut v)) = crate::phone::answer("GET", &format!("/api/options?id={id}&season={season}&again=1"), &[], &queued) {
                        v["id"] = serde_json::json!(id);
                        v["season"] = serde_json::json!(season);
                        write!(out, "event: options\ndata: {v}\n\n")?;
                        out.flush()?;
                    }
                }
                asking = now_asking;
            }
        }
        // a change, or a ping after a while (to notice a window gone)
        let changes = CHANGES.lock().unwrap();
        let (changes, waited) = CHANGED.wait_timeout_while(changes, Duration::from_secs(15), |c| *c == seen).unwrap();
        drop(changes);
        if waited.timed_out() {
            write!(out, ": ping\n\n")?;
            out.flush()?;
        }
    }
}

/// Runs the process: None when another one runs already (this one then just ends).
pub(crate) fn run() -> anyhow::Result<()> {
    let dir = queue::dir().ok_or_else(|| anyhow::anyhow!("no folder for downloads"))?;
    std::fs::create_dir_all(&dir)?;
    // one process at a time
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("agent.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    queue::set_port(listener.local_addr()?.port());
    let shared = Arc::new(Mutex::new(Shared::default()));
    {
        let mut s = shared.lock().unwrap();
        s.order = queue::load_order();
        for job in queue::load() {
            let done = job.done;
            s.add(job);
            // (done before the restart: shown done, not downloaded again)
            if done && let Some(e) = s.entries.last_mut() {
                e.state.status = Status::Done;
                e.state.size = e.job.size;
                e.ended = Some(Instant::now());
            }
        }
    }
    // asked by the windows
    {
        let shared = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let _ = serve(stream, &shared, false);
                });
            }
        });
    }
    // asked by the phones paired (from the local network, when that is on)
    remote_listen(&shared);
    // the downloads' port asked of the router at once (whether peers reach us known early)
    std::thread::spawn(episodist::download::start_listening);
    // who shares releases, as learned: told to those listening as a change
    episodist::swarm::on_learned(changed);
    // what a season's search does: told to those listening as a change
    episodist::missing::on_phase(changed);
    // downloading, one job after another
    {
        let shared = shared.clone();
        std::thread::spawn(move || work(&shared));
    }
    // the library's new episodes, each day
    crate::news::start(shared.clone());
    tray(&shared);
    drop(lock);
    Ok(())
}

/// Downloads the queue's jobs, one after another; waits for more.
/// What the subtitles' thread is told: an episode plays (its video, the release), or the
/// download is over (the videos whole).
enum SubsTask {
    Plays(PathBuf, String),
    Whole(Vec<PathBuf>, String),
    /// The torrent's files: those of subtitles in pictures (their episodes' subtitles wait for
    /// them, to be fetched in the version that fits)
    Files(Vec<PathBuf>),
    /// Episodes that waited for their subtitles in pictures in vain (a minute)
    Late(Vec<PathBuf>, String),
}

/// A thread that fetches a job's subtitles (when it wants any): those of an episode as soon as
/// it plays (not checked: the video is not whole), then, the download over, checks them (fixed,
/// or another version) and fetches those still missing (checked). Ends with the job.
fn subtitle_worker(job: &Job) -> Option<std::sync::mpsc::Sender<SubsTask>> {
    if job.subtitles.is_empty() || job.imdb.is_empty() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel::<SubsTask>();
    let job = job.clone();
    std::thread::spawn(move || {
        use episodist::config::Config;
        use episodist::naming::SubtitleLanguage;
        let config = Config::default_path().and_then(|p| Config::load(&p).ok()).unwrap_or_default();
        episodist::subtitles::set_pictures_beside(config.subtitles.pictures_beside);
        let sites = episodist::subtitles::set_up(&config.subtitles.opensubtitles_key);
        let mut memo = episodist::subtitles::Memo::default();
        let wanted = if config.subtitles.languages.is_empty() { vec!["cs".to_string()] } else { config.subtitles.languages.clone() };
        // a video's episode, and its languages wanted
        let episode_of = |video: &PathBuf| {
            let stem = video.with_file_name(video.file_stem()?);
            let t = job.targets.iter().find(|t| t.stem == stem)?;
            let languages: Vec<String> = job.subtitles.iter().filter(|(s, e, _)| *s == t.season && *e == t.episode).map(|(_, _, l)| l.clone()).collect();
            (!languages.is_empty()).then_some((t.season, t.episode, languages))
        };
        let mut saved: Vec<(PathBuf, Vec<(String, PathBuf)>)> = Vec::new();
        // the torrent's subtitles in pictures, whole (by the episode's stem): exact times from
        // the release itself, the timing of those downloaded checked against them at once
        let mut pictures: std::collections::HashMap<PathBuf, PathBuf> = std::collections::HashMap::new();
        // the episodes' videos playing already (by stem)
        let mut videos_seen: std::collections::HashMap<PathBuf, PathBuf> = std::collections::HashMap::new();
        let text_subs = |video: &PathBuf| -> Vec<(String, PathBuf)> {
            episodist::subtitles::subtitle_files(video)
                .into_iter()
                .filter(|p| !episodist::plan::is_picture_subtitle(p) && !p.to_string_lossy().ends_with(".part"))
                .filter(|p| !episodist::sync::known_to_fit(p, video, config.timing.tolerance_ms))
                .map(|p| (episodist::subtitles::subtitle_language(&p).unwrap_or_else(|| wanted[0].clone()), p))
                .collect()
        };
        // episodes whose torrent brings subtitles in pictures (by stem), and their videos waiting
        // for them (fetched then, in the version that fits)
        let mut expected: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        let mut waiting: Vec<(PathBuf, String, Instant)> = Vec::new();
        let stem_of_file = |p: &PathBuf| -> Option<PathBuf> {
            let name = p.file_name()?.to_string_lossy().into_owned();
            job.targets.iter().find(|t| t.stem.file_name().is_some_and(|s| name.starts_with(&format!("{}.", s.to_string_lossy())))).map(|t| t.stem.clone())
        };
        // a minute at most: those not come by then (nobody has them) do without
        const WAIT: Duration = Duration::from_secs(60);
        loop {
            let task = match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(t) => t,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let (late, stay): (Vec<_>, Vec<_>) = waiting.drain(..).partition(|(_, _, since)| since.elapsed() >= WAIT);
                    waiting = stay;
                    let Some(release) = late.first().map(|(_, r, _)| r.clone()) else { continue };
                    // (no longer waited for: fetched now, checked should those come later)
                    for (v, _, _) in &late {
                        expected.remove(&v.with_file_name(v.file_stem().unwrap_or_default()));
                    }
                    SubsTask::Late(late.into_iter().map(|(v, _, _)| v).collect(), release)
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let (videos, release, whole) = match task {
                SubsTask::Plays(v, r) => (vec![v], r, false),
                SubsTask::Whole(v, r) => (v, r, true),
                SubsTask::Late(v, r) => (v, r, false),
                SubsTask::Files(files) => {
                    for f in files {
                        let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                        if matches!(ext.as_str(), "idx" | "sup")
                            && let Some(stem) = stem_of_file(&f)
                        {
                            expected.insert(stem);
                        }
                    }
                    continue;
                }
            };
            // (a video that waited for its subtitles in pictures, now whole: handled with them)
            let mut videos = videos;
            for video in videos.clone() {
                if episodist::plan::is_picture_subtitle(&video)
                    && let Some(stem) = stem_of_file(&video)
                {
                    let (go, stay): (Vec<_>, Vec<_>) = waiting.drain(..).partition(|(v, _, _)| v.with_file_name(v.file_stem().unwrap_or_default()) == stem);
                    waiting = stay;
                    videos.extend(go.into_iter().map(|(v, _, _)| v));
                }
            }
            for video in videos {
                // subtitles in pictures, whole: the reference of their episode (its subtitles
                // checked now, when its video plays already)
                if episodist::plan::is_picture_subtitle(&video) {
                    let name = video.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let Some(t) = job.targets.iter().find(|t| t.stem.file_name().is_some_and(|s| name.starts_with(&format!("{}.", s.to_string_lossy())))) else { continue };
                    pictures.insert(t.stem.clone(), video.clone());
                    if let Some(v) = videos_seen.get(&t.stem).cloned()
                        && let Some((season, episode, languages)) = episode_of(&v)
                        && let Ok(r) = episodist::sync::Reference::from_subtitles_for(&video, Some(&v))
                    {
                        let d = episodist::subtitles::ForDownload { video: &v, imdb: &job.imdb, season, episode, languages: &languages, wanted: &wanted, drop_code: config.naming.subtitle_language == SubtitleLanguage::Remove, inside: config.subtitles.inside, tolerance: config.timing.tolerance_ms };
                        episodist::subtitles::check_downloaded(&sites, &d, &text_subs(&v), Some(&r));
                    }
                    continue;
                }
                let Some((season, episode, languages)) = episode_of(&video) else { continue };
                // what it was released as (the subtitles made for that release first)
                let ext = video.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                episodist::origins::remember(&[(video.with_file_name(format!("{release}.{ext}")), video.clone())]);
                let d = episodist::subtitles::ForDownload {
                    video: &video,
                    imdb: &job.imdb,
                    season,
                    episode,
                    languages: &languages,
                    wanted: &wanted,
                    drop_code: config.naming.subtitle_language == SubtitleLanguage::Remove,
                    inside: config.subtitles.inside,
                    tolerance: config.timing.tolerance_ms,
                };
                if !whole {
                    let stem = video.with_file_name(video.file_stem().unwrap_or_default());
                    videos_seen.insert(stem.clone(), video.clone());
                    // its subtitles in pictures still coming (a few seconds): fetched once they are
                    if expected.contains(&stem) && !pictures.contains_key(&stem) {
                        waiting.push((video.clone(), release.clone(), Instant::now()));
                        continue;
                    }
                    // (libtorrent renames it a moment after it is asked to: waited for)
                    for _ in 0..50 {
                        if video.exists() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    // the times to check against: the torrent's subtitles in pictures there
                    // already, else the video's own text subtitles as its index lists them (an
                    // MKV's end comes first: there while the rest still downloads)
                    let reference = pictures
                        .get(&stem)
                        .and_then(|p| episodist::sync::Reference::from_subtitles_for(p, Some(&video)).ok())
                        .or_else(|| episodist::sync::reference_from_index(&video));
                    if reference.is_none() {
                        episodist::log(&format!(
                            "subtitles: {}: no times to check against yet ({})",
                            video.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                            if !video.exists() { "the video is not there under its name" } else if episodist::sync::cue_times(&video).is_none() { "no index read" } else { "its index lists no subtitle lines with their durations" }
                        ));
                    }
                    if let Some(r) = &reference {
                        episodist::subtitles::check_downloaded(&sites, &d, &text_subs(&video), Some(r));
                    }
                    let s = episodist::subtitles::save_for_download(&sites, &mut memo, &d, reference.as_ref());
                    saved.push((video.clone(), s));
                    continue;
                }
                // whole: those saved while it played checked (and any beside it not known to fit:
                // after a restart, those saved before it are not known here); those still missing
                // fetched, checked
                let mut before: Vec<(String, PathBuf)> = saved.iter().filter(|(v, _)| *v == video).flat_map(|(_, s)| s.clone()).collect();
                for (l, f) in text_subs(&video) {
                    if !before.iter().any(|(_, b)| *b == f) {
                        before.push((l, f));
                    }
                }
                episodist::subtitles::check_downloaded(&sites, &d, &before, None);
                let reference = episodist::sync::reference_for(&video, None).ok().flatten();
                let _ = episodist::subtitles::save_for_download(&sites, &mut memo, &d, reference.as_ref());
            }
        }
    });
    Some(tx)
}

/// The episodes a job has ("4×01, 4×02").
fn what(keys: &[Key]) -> String {
    keys.iter().map(|k| format!("{}×{:02}", k.1, k.2)).collect::<Vec<_>>().join(", ")
}

/// A download going on its own thread.
struct Running {
    keys: Vec<Key>,
    control: Arc<Control>,
    thread: std::thread::JoinHandle<()>,
}

/// The downloads: each job on its own thread as soon as it is ready, all in one session whose
/// queue (libtorrent's) lets five download at once. They go in the episodes' order (the show
/// first queued, its lowest season and episode first): the first goes as fast as it can, the
/// others only get what it leaves of the line, once the line is full (see the loop).
/// The fastest the line was seen (B/s), and when (line.json in the work folder; older than 30 days:
/// none).
fn load_peak() -> (f64, std::time::SystemTime) {
    let v: Option<serde_json::Value> = queue::dir().and_then(|d| std::fs::read_to_string(d.join("line.json")).ok()).and_then(|t| serde_json::from_str(&t).ok());
    let at = v.as_ref().and_then(|v| v["at"].as_u64()).map_or(std::time::UNIX_EPOCH, |s| std::time::UNIX_EPOCH + Duration::from_secs(s));
    let peak = v.and_then(|v| v["peak"].as_f64()).unwrap_or(0.0);
    if at.elapsed().is_ok_and(|a| a > Duration::from_secs(30 * 86_400)) { (0.0, std::time::SystemTime::now()) } else { (peak, at) }
}

fn save_peak(peak: f64) {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if let Some(d) = queue::dir() {
        let _ = std::fs::write(d.join("line.json"), serde_json::json!({ "peak": peak, "at": at }).to_string());
    }
}

fn work(shared: &Arc<Mutex<Shared>>) {
    // the line's speed (B/s) known now (see the loop), and the fastest all of them together went
    // (line.json, 30 days: after a restart as fast as before)
    let (mut saved, mut peak_at) = load_peak();
    let mut peak = saved;
    let mut running: Vec<Running> = Vec::new();
    let mut told = 0i64;
    loop {
        running.retain(|r| !r.thread.is_finished());
        // the running ones in the episodes' order, with their speeds
        let ordered: Vec<(usize, f64)> = {
            let s = shared.lock().unwrap();
            let mut v: Vec<(usize, Order, f64)> = running
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let e = s.entries.iter().find(|e| e.job.keys == r.keys);
                    let rate = match e.map(|e| &e.state.status) {
                        Some(Status::Going(g)) => g.rate.max(0) as f64,
                        _ => 0.0,
                    };
                    (i, e.map_or(((usize::MAX, 0), usize::MAX, u32::MAX, u32::MAX), |e| order_of(&s, &e.job)), rate)
                })
                .collect();
            v.sort_by_key(|x| x.1);
            v.into_iter().map(|(i, _, rate)| (i, rate)).collect()
        };
        let total: f64 = ordered.iter().map(|x| x.1).sum();
        // The line shared only when full. Its speed known now (above). Under 90 % of it, nothing is limited (slow
        // swarms, not the line: limiting only slowed them). Over it, the first one getting
        // anything (those before it, getting nothing, too) goes as fast as it can, unlimited;
        // the others together get what it leaves of the line known and 5 % more: the line
        // faster, all together go over it, it is known the faster (5 % up each time), the limit
        // looser, till it is full; full, the first one keeps what it needs.
        // The line known now: while downloading, half forgotten in 2 minutes (the line slower, or
        // going up and down: the sharing back within minutes), never under what all go now, and
        // up at once when they go faster (5 % over it let through: the line faster, found out in
        // seconds). Nothing going: back to the fastest kept (line.json, 30 days: a new download
        // not held to a speed forgotten meanwhile).
        if running.is_empty() {
            peak = peak.max(saved);
        } else {
            // (0.5 ** (0.5 s / 120 s): each half second)
            peak = (peak * 0.997_116).max(total);
        }
        if total > saved * 1.05 || peak_at.elapsed().is_ok_and(|a| a > Duration::from_secs(30 * 86_400)) {
            save_peak(total);
            (saved, peak_at) = (total, std::time::SystemTime::now());
        }
        let lead = ordered.iter().position(|x| x.1 > 0.0).unwrap_or(0);
        let lead_rate = ordered.get(lead).map_or(0.0, |x| x.1);
        let others = ordered.len().saturating_sub(lead + 1);
        let others_rate: f64 = ordered.iter().skip(lead + 1).map(|x| x.1).sum();
        let full = peak > 0.0 && total >= 0.9 * peak;
        // (0: no limit)
        let others_limit = if full { (((1.05 * peak - lead_rate).max(0.0)) / others.max(1) as f64).max(256_000.0) as i64 } else { 0 };
        if others > 0 && (others_limit / 1_000_000) != told {
            told = others_limit / 1_000_000;
            episodist::log(&format!(
                "download: line at least {:.1} MB/s, all {:.1}, the first {:.1}; the others {} (now {:.1} together)",
                peak / 1e6,
                total / 1e6,
                lead_rate / 1e6,
                if full { format!("{:.1} MB/s each at most", others_limit as f64 / 1e6) } else { "not limited".to_string() },
                others_rate / 1e6
            ));
        }
        for (rank, (i, _)) in ordered.iter().enumerate() {
            let c = &running[*i].control;
            c.rank.store(rank as i64, std::sync::atomic::Ordering::Relaxed);
            c.limit.store(if rank <= lead { 0 } else { others_limit }, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some((job, control)) = next_ready(shared) {
            {
                // (going: not ready any more)
                let mut s = shared.lock().unwrap();
                if let Some(e) = s.entries.iter_mut().find(|e| e.job.keys == job.keys && e.state.status.is_running()) {
                    e.state.status = Status::Going(download::Progress::default());
                }
            }
            changed();
            let keys = job.keys.clone();
            let shared2 = shared.clone();
            let c = control.clone();
            let thread = std::thread::spawn(move || run_job(&shared2, job, c));
            running.push(Running { keys, control, thread });
            continue;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Where a job goes in the episodes' order: its show's place (the first queued first), then its
/// lowest season and episode.
/// A job's place in the downloads' order: as set, then its show's (first queued), season, episode.
type Order = ((usize, u8), usize, u32, u32);

fn order_of(s: &Shared, job: &Job) -> Order {
    let show = s.entries.iter().position(|e| e.job.show == job.show).unwrap_or(usize::MAX);
    let (season, episode) = job.keys.iter().map(|k| (k.1, k.2)).min().unwrap_or((u32::MAX, u32::MAX));
    (s.dragged(&job.keys), show, season, episode)
}

/// The next job to start: of the ready ones, the show first queued, and of its jobs the
/// lowest season and episode. (Ended ones dropped after ten minutes, the countdowns of those
/// waiting to be tried again told.)
fn next_ready(shared: &Arc<Mutex<Shared>>) -> Option<(Job, Arc<Control>)> {
    {
        let mut s = shared.lock().unwrap();
        // (failed ones stay: tried again or cancelled by hand)
        let before = s.entries.len();
        // (cancelled ones: gone at once, as asked)
        // (done ones stay while others of their season go: the season shown whole)
        let keep: Vec<bool> = s.entries.iter().map(|e| matches!(e.state.status, Status::Done) && s.season_going(&e.job)).collect();
        let mut i = 0;
        s.entries.retain(|e| {
            let k = keep[i];
            i += 1;
            k || matches!(e.state.status, Status::Failed(_)) || (!matches!(e.state.status, Status::Cancelled) && e.ended.is_none_or(|t| t.elapsed() < Duration::from_secs(600)))
        });
        if s.entries.len() != before {
            changed();
        }
        let now = Instant::now();
        // (one waiting to be tried again: how long still, said in its state)
        for e in s.entries.iter_mut() {
            if let (Status::Retrying { why, in_secs }, Some(at)) = (&e.state.status, e.retry_at) {
                let left = at.saturating_duration_since(now).as_secs();
                if left != *in_secs {
                    e.state.status = Status::Retrying { why: why.clone(), in_secs: left };
                    changed();
                }
            }
        }
        // of the ready ones: the show first queued, and of its jobs the lowest season and
        // episode (an episode further on waits for those before it, whenever it was sent)
        let ready = |e: &Entry| matches!(e.state.status, Status::Waiting) || matches!(e.state.status, Status::Retrying { .. }) && e.retry_at.is_none_or(|t| t <= now);
        // (as set, when it was)
        s.entries.iter().filter(|e| ready(e)).min_by_key(|e| order_of(&s, &e.job)).map(|e| (e.job.clone(), e.control.clone()))
    }
}

/// Downloads one job (its release, else the others that may stand in for it), telling how it
/// goes in its state.
fn run_job(shared: &Arc<Mutex<Shared>>, job: Job, control: Arc<Control>) {
    let keys = job.keys.clone();
    let set = |status: Status| {
        let mut s = shared.lock().unwrap();
        if let Some(e) = s.entries.iter_mut().find(|e| e.job.keys == keys && e.state.status.is_running()) {
            if !status.is_running() {
                e.ended = Some(Instant::now());
            }
            // (done: how big it was kept, for its season's progress with the others)
            if matches!(status, Status::Done)
                && let Status::Going(g) = &e.state.status
            {
                e.state.size = g.total;
                e.job.size = g.total;
            }
            e.state.status = status;
        }
        drop(s);
        changed();
    };
    let set_release = |title: &str| {
        let mut s = shared.lock().unwrap();
        if let Some(e) = s.entries.iter_mut().find(|e| e.job.keys == keys && e.state.status.is_running()) {
            e.state.release = title.to_string();
        }
        drop(s);
        changed();
    };
    // the subtitles wanted: fetched by a thread of their own as each episode plays
    let subs = subtitle_worker(&job);
    let seen: std::cell::RefCell<std::collections::HashSet<PathBuf>> = Default::default();
    let told_files = std::cell::Cell::new(false);
    // (what its sound proved not to be: the release fails, see below)
    let mut set_aside: Vec<PathBuf> = Vec::new();
    let mut outcome: Option<Result<(String, download::Outcome), String>> = None;
    // (one failing for a while: the job is tried again later, not failed)
    let mut transient = false;
    // (a release whose files were in error, fixed: tried again at once, once)
    let mut fixed = false;
    // (the release chosen only: never another one in its place unasked, not even when its sound
    // is not the one wanted; it fails then, saying so, and another is chosen by hand.
    // `alternatives` of jobs queued before: not tried)
    let releases: Vec<_> = vec![job.release.clone()];
    let mut at = 0;
    while let Some(release) = releases.get(at).cloned() {
        at += 1;
        set_release(&release.title);
        episodist::log(&format!("download: {} {}: {} ({} MB)", job.show, what(&keys), release.title, release.size / 1_000_000));
        let Some(source) = download::Source::of(&release) else {
            outcome = Some(Err("the release has no link".into()));
            continue;
        };
        let progress = |g: &download::Progress| {
            if let Some(tx) = &subs {
                // (once: the torrent's files known)
                if !g.files.is_empty() && !told_files.replace(true) {
                    let _ = tx.send(SubsTask::Files(g.files.iter().map(|(p, _, _)| p.clone()).collect()));
                }
                for p in &g.playable {
                    if seen.borrow_mut().insert(p.clone()) {
                        let _ = tx.send(SubsTask::Plays(p.clone(), release.title.clone()));
                    }
                }
            }
            set(Status::Going(g.clone()));
        };
        let got = download::download(&source, &release.title, &job.show, &job.targets, &job.languages, &job.sound, &progress, &control);
        match got {
            Ok(done) => {
                outcome = Some(Ok((release.title.clone(), done)));
                break;
            }
            Err(e) if e.downcast_ref::<download::FilesFixed>().is_some() && !fixed => {
                fixed = true;
                at -= 1;
                outcome = Some(Err(format!("{e:#}")));
            }
            Err(e) => match e.downcast_ref::<download::NoSound>() {
                Some(n) => {
                    set_aside.extend(n.kept.iter().cloned());
                    outcome = Some(Err(format!("{e:#}")));
                }
                None => {
                    transient = download::is_transient(&e);
                    outcome = Some(Err(format!("{e:#}")));
                    break;
                }
            },
        }
    }
    download::discard(&set_aside);
    if control.cancel.load(std::sync::atomic::Ordering::Relaxed) {
        episodist::log(&format!("download: {} {}: cancelled", job.show, what(&keys)));
        set(Status::Cancelled);
    } else {
        match outcome {
            Some(Ok((title, done))) => {
                // what they were released as (the group for the season's next ones, the
                // subtitles that fit), as for files renamed
                let moves: Vec<(PathBuf, PathBuf)> = done
                    .files
                    .iter()
                    .filter(|f| f.extension().is_some_and(|e| matches!(e.to_string_lossy().to_lowercase().as_str(), "mkv" | "mp4" | "avi" | "m4v" | "ts" | "mov" | "wmv")))
                    .map(|f| {
                        let ext = f.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                        (f.with_file_name(format!("{title}.{ext}")), f.clone())
                    })
                    .collect();
                episodist::origins::remember(&moves);
                if let Some(tx) = &subs {
                    let _ = tx.send(SubsTask::Whole(moves.iter().map(|(_, v)| v.clone()).collect(), title.clone()));
                }
                set(Status::Done);
                episodist::log(&format!("download: {} {}: done ({title})", job.show, what(&keys)));
                // (kept for the history: the season's folder, where its episodes went)
                let folder = job.targets.first().and_then(|t| t.stem.parent()).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                crate::finished::add(&job.show, &keys, &job.release.title, job.release.size, &folder);
                shared.lock().unwrap().finished.push(format!("{} {}", job.show, what(&keys)));
            }
            // a short outage: again in 5, then 10 seconds; then failed, saying who did not answer
            Some(Err(e)) if transient && retry_in(&shared.lock().unwrap(), &keys).is_some() => {
                let mut s = shared.lock().unwrap();
                if let (Some(secs), Some(entry)) = (retry_in(&s, &keys), s.entries.iter_mut().find(|x| x.job.keys == keys && x.state.status.is_running())) {
                    entry.tries += 1;
                    entry.retry_at = Some(Instant::now() + Duration::from_secs(secs));
                    episodist::log(&format!("download: {} {}: again in {secs} s ({e})", job.show, what(&keys)));
                    entry.state.status = Status::Retrying { why: e, in_secs: secs };
                }
            }
            Some(Err(e)) => {
                let e = if transient {
                    // the link goes through Prowlarr (its own address), else to the source
                    let prowlarr = job.release.download_url.as_deref().is_some_and(|u| u.contains("/download?"));
                    format!("{}: {e}", if prowlarr { "Prowlarr does not answer" } else { "the source does not answer" })
                } else {
                    e
                };
                episodist::log(&format!("download: {} {}: failed: {e}", job.show, what(&keys)));
                shared.lock().unwrap().failed.push(format!("{} {}: {e}", job.show, what(&keys)));
                set(Status::Failed(e));
            }
            None => set(Status::Failed("nothing to download".into())),
        }
    }
    shared.lock().unwrap().save();
}

/// When a job failing for a while is tried again (seconds): 5, then 10; None after that.
fn retry_in(s: &Shared, keys: &[Key]) -> Option<u64> {
    let tries = s.entries.iter().find(|x| x.job.keys == keys && x.state.status.is_running())?.tries;
    [5u64, 10].get(tries as usize).copied()
}

/// One HTTP request: GET /state; POST /add (jobs), /pause ({keys, on}), /cancel ({keys}).
/// The listener for the phones: its port and its stop (the settings changed: started anew).
static REMOTE: Mutex<Option<(u16, Arc<std::sync::atomic::AtomicBool>)>> = Mutex::new(None);

/// The announcement on the network (mDNS, DNS-SD "_episodist._tcp"): phones find this computer
/// by it, as printers are found.
static ANNOUNCED: Mutex<Option<mdns_sd::ServiceDaemon>> = Mutex::new(None);

/// Announces the phones' listener on the local networks (none: the announcement taken back).
fn announce(port: Option<u16>) {
    let mut current = ANNOUNCED.lock().unwrap();
    if let Some(d) = current.take() {
        let _ = d.shutdown();
    }
    let Some(port) = port else { return };
    let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "PC".into());
    let host: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
    let made = mdns_sd::ServiceDaemon::new().and_then(|d| {
        let info = mdns_sd::ServiceInfo::new("_episodist._tcp.local.", &name, &format!("{host}.local."), "", port, [("name", name.as_str())].as_slice())?.enable_addr_auto();
        d.register(info)?;
        Ok(d)
    });
    match made {
        Ok(d) => *current = Some(d),
        Err(e) => episodist::log(&format!("phones: cannot announce on the network: {e}")),
    }
}

/// A pairing code shown in a window and until when it holds (a phone sending it is paired).
static PAIRING: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// Listens for the phones as the settings say (on: on the local networks, the port set; off:
/// not at all), replacing the listener there was.
fn remote_listen(shared: &Arc<Mutex<Shared>>) {
    let config = episodist::config::Config::default_path().and_then(|p| episodist::config::Config::load(&p).ok()).unwrap_or_default();
    let mut current = REMOTE.lock().unwrap();
    if let Some((_, stop)) = current.take() {
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if !config.remote.enabled {
        announce(None);
        return;
    }
    let port = config.remote.port;
    // (the listener before it may still hold the port a moment)
    let listener = (0..20).find_map(|_| match std::net::TcpListener::bind(("0.0.0.0", port)) {
        Ok(l) => Some(l),
        Err(_) => {
            std::thread::sleep(Duration::from_millis(100));
            None
        }
    });
    let Some(listener) = listener else {
        episodist::log(&format!("phones: cannot listen on port {port}"));
        return;
    };
    let _ = listener.set_nonblocking(true);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    *current = Some((port, stop.clone()));
    episodist::log(&format!("phones: listening on port {port}"));
    announce(Some(port));
    let shared = shared.clone();
    let allowed_ips = config.remote.allowed_ips.clone();
    std::thread::spawn(move || {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, peer)) => {
                    // (from the local network only, or the addresses set)
                    if !episodist::remote::allowed(peer.ip(), &allowed_ips) {
                        episodist::log(&format!("phones: refused {peer} (not on a local network)"));
                        continue;
                    }
                    let _ = stream.set_nonblocking(false);
                    let shared = shared.clone();
                    std::thread::spawn(move || {
                        let _ = serve(stream, &shared, true);
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    });
}

/// Answers a request: a window's (`remote` false: from this computer), or a phone's (with the
/// key it was paired with; pairing itself only with the code a window shows).
fn serve(stream: std::net::TcpStream, shared: &Arc<Mutex<Shared>>, remote: bool) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let mut length = 0usize;
    let mut key = String::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            } else if k.trim().eq_ignore_ascii_case("authorization") {
                key = v.trim().trim_start_matches("Bearer").trim().to_string();
            }
        }
    }
    let mut body = vec![0u8; length.min(if remote { 1 << 20 } else { 16 << 20 })];
    reader.read_exact(&mut body)?;
    // (the address without its query: what is asked; the whole one: for the phone's questions)
    let full = path.clone();
    let path = path.split('?').next().unwrap_or("").to_string();
    // a phone: pairing with the code a window shows; else only with its key, and not what is the
    // windows' alone
    if remote {
        let mut out = stream;
        let reply = |out: &mut std::net::TcpStream, status: &str, text: String| {
            let _ = write!(out, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            out.flush()
        };
        // found by a phone looking through its network: this is Episodist, on this computer
        if method == "GET" && path == "/hello" {
            let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default();
            return reply(&mut out, "200 OK", serde_json::json!({ "app": "episodist", "name": name }).to_string());
        }
        if method == "POST" && path == "/pair" {
            #[derive(serde::Deserialize)]
            struct P {
                code: String,
                name: String,
            }
            let p: Option<P> = serde_json::from_slice(&body).ok();
            let mut pairing = PAIRING.lock().unwrap();
            let fits = matches!((&p, pairing.as_ref()), (Some(p), Some((code, until))) if p.code.trim() == code && Instant::now() < *until);
            if !fits {
                // (a wrong code: the next try waits, so codes are not guessed)
                std::thread::sleep(Duration::from_secs(2));
                return reply(&mut out, "403 Forbidden", serde_json::json!({ "error": "wrong or old code" }).to_string());
            }
            *pairing = None;
            let name = p.map(|p| p.name).unwrap_or_default();
            let key = episodist::remote::pair(&name);
            episodist::log(&format!("phones: paired {name}"));
            return reply(&mut out, "200 OK", serde_json::json!({ "key": key }).to_string());
        }
        if episodist::remote::device_of(&key).is_none() {
            std::thread::sleep(Duration::from_millis(500));
            return reply(&mut out, "401 Unauthorized", serde_json::json!({ "error": "not paired" }).to_string());
        }
        if path.starts_with("/local/") {
            return reply(&mut out, "403 Forbidden", serde_json::json!({ "error": "not for phones" }).to_string());
        }
        return serve_request(out, shared, &method, &full, &body);
    }
    // a window's own: a pairing code to show; the settings for the phones changed
    if method == "POST" && path == "/local/pairing" {
        let code = episodist::remote::pairing_code();
        *PAIRING.lock().unwrap() = Some((code.clone(), Instant::now() + Duration::from_secs(600)));
        let text = serde_json::json!({ "code": code }).to_string();
        let mut out = stream;
        write!(out, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())?;
        return out.flush();
    }
    // asked to end (an update, the tray's menu): the torrents' state saved first, then it ends;
    // the next start goes on where they were
    if method == "POST" && path == "/local/quit" {
        let mut out = stream;
        write!(out, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}")?;
        out.flush()?;
        quit();
    }
    if method == "POST" && path == "/local/remote" {
        remote_listen(shared);
        let mut out = stream;
        write!(out, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}")?;
        return out.flush();
    }
    serve_request(stream, shared, &method, &full, &body)
}

/// Ends the agent as it should: each torrent's state saved (its blocks in memory written first),
/// so the next start goes on at once, nothing downloaded or checked again.
pub(crate) fn quit() -> ! {
    episodist::log("agent: ending");
    episodist::download::save_all();
    std::process::exit(0)
}

/// What the windows and the phones both ask.
fn serve_request(stream: std::net::TcpStream, shared: &Arc<Mutex<Shared>>, method: &str, full: &str, body: &[u8]) -> std::io::Result<()> {
    let (method, path) = (method.to_string(), full.split('?').next().unwrap_or("").to_string());
    // listened to: the states as they change, for as long as the window stays
    if method == "GET" && path == "/events" {
        return events(stream, shared);
    }
    // whether peers can reach the downloads (the router's port), and where to forward it
    if method == "GET" && path == "/network" {
        let (reachable, port) = episodist::download::reachable();
        let address = episodist::remote::local_addresses().first().map(|a| a.to_string()).unwrap_or_default();
        let text = serde_json::json!({ "reachable": reachable, "port": port, "address": address }).to_string();
        let mut out = stream;
        write!(out, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())?;
        return out.flush();
    }
    // what the phones ask (the windows may too): shows, seasons, releases, downloading them
    if path.starts_with("/api/") {
        let queued: Vec<Key> = shared.lock().unwrap().entries.iter().filter(|e| e.state.status.is_running() || matches!(e.state.status, Status::Failed(_))).flat_map(|e| e.job.keys.clone()).collect();
        let answer = match crate::phone::answer(&method, full, body, &queued) {
            // (a download: its jobs to the queue)
            // (each release's files read and planned as the window would, many at once; then to
            // the queue)
            Some(Ok(v)) if path.starts_with("/api/download") => {
                let jobs: Vec<Job> = serde_json::from_value(v["jobs"].clone()).unwrap_or_default();
                // (shown at once: their torrents' content being found out)
                {
                    let mut s = shared.lock().unwrap();
                    for j in &jobs {
                        s.preparing.push(JobState {
                            keys: j.keys.clone(),
                            show: j.show.clone(),
                            release: j.release.title.clone(),
                            status: Status::Going(episodist::download::Progress { metadata: true, ..Default::default() }),
                            paused: false,
                            targets: j.targets.iter().map(|t| t.stem.clone()).collect(),
                            size: 0,
                        });
                    }
                }
                changed();
                for j in jobs {
                    let shared = shared.clone();
                    std::thread::spawn(move || {
                        let keys = j.keys.clone();
                        // (one episode's torrent: named by TVmaze, its files not waited for; the
                        // download reads them anyway)
                        let j = if j.keys.len() > 1 { crate::phone::plan_from_files(j) } else { j };
                        let mut s = shared.lock().unwrap();
                        s.preparing.retain(|p| p.keys != keys);
                        s.add(j);
                        s.save();
                        drop(s);
                        changed();
                    });
                }
                Ok(serde_json::json!({ "episodes": v["episodes"] }).to_string())
            }
            Some(Ok(v)) => Ok(v.to_string()),
            Some(Err(e)) => Err(e),
            None => Err("not found".into()),
        };
        let (status, text) = match answer {
            Ok(t) => ("200 OK", t),
            Err(e) => ("400 Bad Request", serde_json::json!({ "error": e }).to_string()),
        };
        let mut out = stream;
        write!(out, "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())?;
        return out.flush();
    }
    let answer: Result<String, String> = (|| {
        let mut s = shared.lock().unwrap();
        match (method.as_str(), path.as_str()) {
            ("GET", "/state") => Ok(serde_json::to_string(&s.states()).unwrap_or_default()),
            // the downloads done of late (finished.rs), and one taken out: {"id": …}
            // (by show and season: a season's torrents one entry; taken out, all of them: {"ids": […]})
            ("GET", "/history") => Ok(serde_json::to_string(&crate::finished::by_season()).unwrap_or_default()),
            ("POST", "/history/remove") => {
                let v: serde_json::Value = serde_json::from_slice(body).map_err(|e| e.to_string())?;
                let ids: Vec<u64> = v["ids"].as_array().map(|a| a.iter().filter_map(|i| i.as_u64()).collect()).or_else(|| v["id"].as_u64().map(|i| vec![i])).ok_or("no id")?;
                for id in ids {
                    crate::finished::remove(id);
                }
                Ok("{}".into())
            }
            // these episodes' seasons to go first (a window's or a phone's menu): {"keys": [...]}
            ("POST", "/first") => {
                #[derive(serde::Deserialize)]
                struct F {
                    keys: Vec<Key>,
                }
                let f: F = serde_json::from_slice(body).map_err(|e| e.to_string())?;
                let mut first: Vec<(u64, u32)> = f.keys.iter().map(|k| (k.0, k.1)).collect();
                first.sort_unstable();
                first.dedup();
                // (the order as it is now, these moved to its front)
                let mut order: Vec<(u64, u32)> = Vec::new();
                for j in s.states() {
                    if let Some(k) = j.keys.iter().min_by_key(|k| (k.1, k.2))
                        && !order.contains(&(k.0, k.1))
                    {
                        order.push((k.0, k.1));
                    }
                }
                order.retain(|g| !first.contains(g));
                s.order = first.into_iter().chain(order).collect();
                queue::save_order(&s.order);
                episodist::log(&format!("download: first now: {:?}", s.order.first()));
                drop(s);
                changed();
                Ok("{}".into())
            }
            ("POST", "/add") => {
                let jobs: Vec<Job> = serde_json::from_slice(body).map_err(|e| e.to_string())?;
                for j in jobs {
                    s.add(j);
                }
                s.save();
                Ok("{}".into())
            }
            ("POST", "/retry") => {
                #[derive(serde::Deserialize)]
                struct R {
                    keys: Vec<Key>,
                }
                let r: R = serde_json::from_slice(body).map_err(|e| e.to_string())?;
                episodist::log(&format!("download: {}: tried again (asked)", what(&r.keys)));
                s.retry(&r.keys);
                Ok("{}".into())
            }
            ("POST", "/pause") => {
                #[derive(serde::Deserialize)]
                struct P {
                    keys: Vec<Key>,
                    on: bool,
                }
                let p: P = serde_json::from_slice(body).map_err(|e| e.to_string())?;
                episodist::log(&format!("download: {}: {}", what(&p.keys), if p.on { "paused" } else { "goes on" }));
                s.pause(&p.keys, p.on);
                Ok("{}".into())
            }
            ("POST", "/cancel") => {
                #[derive(serde::Deserialize)]
                struct C {
                    keys: Vec<Key>,
                }
                let c: C = serde_json::from_slice(body).map_err(|e| e.to_string())?;
                episodist::log(&format!("download: {}: cancel asked", what(&c.keys)));
                s.cancel(&c.keys);
                Ok("{}".into())
            }
            _ => Err("not found".into()),
        }
    })();
    changed();
    let (status, text) = match answer {
        Ok(t) => ("200 OK", t),
        Err(e) => ("400 Bad Request", serde_json::json!({ "error": e }).to_string()),
    };
    let mut out = stream;
    write!(out, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())?;
    out.flush()
}

#[cfg(not(windows))]
fn tray(_shared: &Arc<Mutex<Shared>>) {
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

#[cfg(windows)]
fn tray(shared: &Arc<Mutex<Shared>>) {
    crate::agent_tray::run(shared.clone());
}
