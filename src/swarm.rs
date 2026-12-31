//! Who shares a release now: its torrent asked (its trackers, else the peers DHT finds), not
//! what the source once said. Kept a while for each release; asked in the background.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::prowlarr::Release;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// What is known of a release's torrent now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Swarm {
    /// Being asked
    Asking,
    /// As its trackers say: seeds, peers
    Tracker { seeds: i64, peers: i64 },
    /// No tracker answering: the seeds and peers met through DHT (at least so many); `done`:
    /// asked as long as it is asked
    Met { seeds: i64, peers: i64, done: bool },
    /// It could not be asked (its torrent not to be had)
    Failed,
}

impl Swarm {
    /// Its seeds, as far as known (None: not known yet, or nobody answered and no one was met).
    pub fn seeds(&self) -> Option<i64> {
        match *self {
            Swarm::Tracker { seeds, .. } => Some(seeds),
            Swarm::Met { seeds, .. } if seeds > 0 => Some(seeds),
            Swarm::Met { seeds, done: true, .. } => Some(seeds),
            _ => None,
        }
    }

    /// Its peers (all, seeds too), as far as known.
    pub fn peers(&self) -> Option<i64> {
        match *self {
            Swarm::Tracker { seeds, peers } => Some(seeds + peers),
            Swarm::Met { peers, .. } => Some(peers),
            _ => None,
        }
    }
}

/// How long what was learned holds.
const KEPT: Duration = Duration::from_secs(30 * 60);
/// How long a torrent is asked at most (its trackers answer within seconds; DHT's peers take
/// longer to meet).
const SLOW: Duration = Duration::from_secs(30);
/// How many of an option's torrents asked at once (after its first).
const PER_OPTION: usize = 4;

static KNOWN: LazyLock<Mutex<HashMap<String, (Instant, Swarm)>>> = LazyLock::new(Default::default);
/// The episodes a release's torrent holds, its files' names read (season, episode); being read
/// (None), or read.
static INSIDE: LazyLock<Mutex<HashMap<String, (Instant, Held)>>> = LazyLock::new(Default::default);
/// The episodes a torrent holds (season, episode); None: being read.
type Held = Option<Vec<(u32, u32)>>;
/// Each time something is learned (counted), and a wake-up for those waiting for it.
static LEARNED: Mutex<u64> = Mutex::new(0);
static LEARNT: std::sync::Condvar = std::sync::Condvar::new();

static HOOK: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Told each time something is learned (the process's own wake-up for those listening).
pub fn on_learned(hook: fn()) {
    let _ = HOOK.set(hook);
}

fn learned() {
    *LEARNED.lock().unwrap() += 1;
    LEARNT.notify_all();
    if let Some(h) = HOOK.get() {
        h();
    }
}

/// How many times something was learned so far: to wait for more (`wait_for_more`).
pub fn learned_count() -> u64 {
    *LEARNED.lock().unwrap()
}

/// Waits until something is learned after `seen` (`learned_count`), `wait` at most; what is
/// counted then.
pub fn wait_for_more(seen: u64, wait: Duration) -> u64 {
    let now = LEARNED.lock().unwrap();
    let (now, _) = LEARNT.wait_timeout_while(now, wait, |c| *c == seen).unwrap();
    *now
}

/// Whether any release of these is still being asked.
pub fn asking(found: &[Release]) -> bool {
    found.iter().any(|r| matches!(known(r), Some(Swarm::Asking) | Some(Swarm::Met { done: false, .. })))
}

fn key(r: &Release) -> String {
    format!("{}\u{1}{}", r.title, r.size)
}

/// What is known of a release now (None: not asked, or long ago).
pub fn known(r: &Release) -> Option<Swarm> {
    KNOWN.lock().unwrap().get(&key(r)).filter(|(t, _)| t.elapsed() < KEPT).map(|(_, s)| *s)
}

/// The episodes a release's torrent holds (season, episode), its files' names read (None: not
/// read, or not yet; empty: its files' names say none).
pub fn holds(r: &Release) -> Option<Vec<(u32, u32)>> {
    INSIDE.lock().unwrap().get(&key(r)).filter(|(t, _)| t.elapsed() < KEPT).and_then(|(_, h)| h.clone())
}

/// Whether a release's files are being read now.
fn reading(r: &Release) -> bool {
    INSIDE.lock().unwrap().get(&key(r)).is_some_and(|(_, h)| h.is_none())
}

/// The episodes files' names say (season, episode): videos only, a file's name read, else its
/// folders' too ("Season 3/E01.mkv").
pub fn episodes_in(files: &[(String, i64)]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (path, _) in files {
        let lower = path.to_lowercase();
        if !crate::download::VIDEO.iter().any(|v| lower.ends_with(&format!(".{v}"))) || lower.contains("sample") {
            continue;
        }
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let mut info = crate::release::read(name);
        if info.season.is_none() || info.episodes.is_empty() {
            info = crate::release::read(&path.replace(['/', '\\'], " "));
        }
        if let Some(season) = info.season {
            out.extend(info.episodes.iter().map(|e| (season, *e)));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// How many seeders a source may say for its number to be believed though old: so many are
/// likely not all gone.
const MANY: i64 = 50;
/// How many days a source's number is believed for (a torrent that young has likely kept its
/// seeders).
const FRESH_DAYS: i64 = 30;

/// How old a release is (days), as its source says.
fn age_days(r: &Release) -> Option<i64> {
    let d = r.publish_date.as_deref()?.get(..10)?;
    let days = |s: &str| -> Option<i64> {
        let mut p = s.split('-').map(|x| x.parse::<i64>().ok());
        let (y, m, d) = (p.next()??, p.next()??, p.next()??);
        // (days since 1970-01-01: Howard Hinnant's algorithm)
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some(era * 146_097 + doe - 719_468)
    };
    Some(days(&crate::plan::days_ago(0))? - days(d)?)
}

/// Whether the source's number of seeders may be believed, its torrent not asked: young, or so
/// many (an old torrent its few seeders likely left), or none.
fn believed(r: &Release) -> bool {
    // (none said: believed too, the torrent not worth asking; one that has some since is rare)
    r.said.or(r.seeders).is_some_and(|s| s >= MANY || s <= 0) || age_days(r).is_some_and(|a| a <= FRESH_DAYS)
}

/// The releases as their torrents are now: their seeders what was learned of them; not asked
/// (or not answered), the source's when it may be believed (young, or many), else None (not
/// known: an old torrent's few may be gone for years). `checked` said of each.
pub fn apply(found: &[Release]) -> Vec<Release> {
    found
        .iter()
        .map(|r| {
            let mut r = r.clone();
            if r.protocol == "http" {
                return r;
            }
            let s = known(&r);
            r.checked = s;
            r.said = r.said.or(r.seeders);
            r.holds = holds(&r);
            r.seeders = match s.and_then(|s| s.seeds()) {
                Some(n) => Some(n),
                None if believed(&r) => r.seeders,
                None => None,
            };
            r
        })
        .collect()
}

/// What a release's seeders are said by: its torrent asked, its source (believed), being asked,
/// or nothing known.
pub fn said_by(r: &Release) -> &'static str {
    match r.checked {
        Some(s) if s.seeds().is_some() => "checked",
        Some(Swarm::Asking) | Some(Swarm::Met { done: false, .. }) if r.seeders.is_none() => "asking",
        _ if r.seeders.is_some() => "source",
        _ => "unknown",
    }
}

/// Marks a release as being asked: false when it was asked lately (or is being asked now).
fn claim(r: &Release) -> bool {
    let mut known = KNOWN.lock().unwrap();
    let k = key(r);
    if known.get(&k).is_some_and(|(t, s)| t.elapsed() < KEPT && *s != Swarm::Failed) {
        return false;
    }
    known.insert(k, (Instant::now(), Swarm::Asking));
    true
}

/// Asks one release's torrent who shares it (claimed), what is learned kept as it comes;
/// `list`: its files read too (the episodes they are).
fn ask_one(r: &Release, list: bool) {
    let k = key(r);
    let set = |s: Swarm| {
        let changed = KNOWN.lock().unwrap().insert(k.clone(), (Instant::now(), s)).map(|(_, old)| old) != Some(s);
        if changed {
            learned();
        }
    };
    let Some(source) = crate::download::Source::of(r) else {
        set(Swarm::Failed);
        return;
    };
    if list {
        INSIDE.lock().unwrap().insert(k.clone(), (Instant::now(), None));
    }
    let listed = |files: Vec<(String, i64)>| {
        let episodes = episodes_in(&files);
        crate::log(&format!("swarm: {}: {} files, episodes {episodes:?}", r.title, files.len()));
        INSIDE.lock().unwrap().insert(k.clone(), (Instant::now(), Some(episodes)));
        learned();
    };
    let asked = crate::download::swarm_now(
        &source,
        SLOW,
        &|seeds, peers, tracker, done| {
            set(if tracker { Swarm::Tracker { seeds, peers } } else { Swarm::Met { seeds, peers, done } });
        },
        if list { Some(&listed) } else { None },
    );
    // (its files not come: not known, asked again another time)
    if list && reading(r) {
        INSIDE.lock().unwrap().remove(&k);
        learned();
    }
    match asked {
        Ok(()) => crate::log(&format!("swarm: {}: {:?}", r.title, known(r))),
        Err(e) => {
            crate::log(&format!("swarm: {}: {e:#}", r.title));
            set(Swarm::Failed);
        }
    }
}

/// Whether a release's asking has ended (an answer known, or it failed).
fn answered(r: &Release) -> bool {
    !matches!(known(r), Some(Swarm::Asking) | Some(Swarm::Met { done: false, .. }) | None)
}

/// Asks who shares the options' releases (each option its releases in the episodes' order), in
/// the background: of each only those whose source's number may not be believed (old, few); the
/// options' first ones all at once (their trackers answer in seconds), then of those that can be
/// had the rest, a few at once; one with none ends its option (it cannot be had whole: nothing
/// more asked of it). Waits `wait` at most for most of them. `inside`: releases whose files are
/// read too (a pack with fewer files than its episodes: which ones it holds), asked whatever
/// their source says.
pub fn ask_options(options: Vec<Vec<Release>>, inside: Vec<Release>, wait: Duration) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let options: Vec<Vec<Release>> = options
        .into_iter()
        .map(|releases| {
            let mut todo: Vec<Release> = Vec::new();
            for r in releases {
                let read = inside.iter().any(|x| key(x) == key(&r)) && holds(&r).is_none();
                if r.protocol != "http" && (!believed(&r) || read) && !todo.iter().any(|x| key(x) == key(&r)) {
                    todo.push(r);
                }
            }
            todo
        })
        .collect();
    let firsts: Vec<Release> = options.iter().filter_map(|o| o.first().cloned()).collect();
    let all: Vec<Release> = options.iter().flatten().cloned().collect();
    let inside: std::collections::HashSet<String> = inside.iter().map(key).collect();
    let inside = std::sync::Arc::new(inside);
    // every option side by side (its first alone: a dozen trackers asked at once, answering in
    // seconds); the rest of those that can be had then
    std::thread::spawn(move || {
        for todo in options {
            if todo.is_empty() {
                continue;
            }
            let inside = inside.clone();
            std::thread::spawn(move || {
                let dead = AtomicBool::new(false);
                let ask = |r: &Release, dead: &AtomicBool| {
                    if claim(r) || inside.contains(&key(r)) && holds(r).is_none() && !reading(r) {
                        ask_one(r, inside.contains(&key(r)));
                    } else {
                        // (asked by another option or search now: its answer waited for)
                        let start = Instant::now();
                        while !answered(r) && start.elapsed() < SLOW + Duration::from_secs(5) {
                            std::thread::sleep(Duration::from_millis(500));
                        }
                    }
                    if known(r).and_then(|s| s.seeds()).is_some_and(|n| n <= 0) {
                        dead.store(true, Ordering::Relaxed);
                    }
                };
                ask(&todo[0], &dead);
                if known(&todo[0]).and_then(|s| s.seeds()).is_some_and(|n| n > 0) {
                    // the rest, a few at once, until one has none
                    let rest = Mutex::new(std::collections::VecDeque::from(todo[1..].to_vec()));
                    std::thread::scope(|scope| {
                        for _ in 0..PER_OPTION {
                            scope.spawn(|| {
                                while !dead.load(Ordering::Relaxed) {
                                    let Some(r) = rest.lock().unwrap().pop_front() else { break };
                                    ask(&r, &dead);
                                }
                            });
                        }
                    });
                }
            });
        }
    });
    // most of them waited for (`wait` at most: the ones no tracker answers go on in the
    // background): each option's first, and the rest begun after them
    let start = Instant::now();
    let mut quiet_since: Option<Instant> = None;
    while start.elapsed() < wait {
        let busy = !firsts.iter().all(answered) || all.iter().any(|r| matches!(known(r), Some(Swarm::Asking) | Some(Swarm::Met { done: false, .. })) || reading(r));
        // (none asked for a moment: the next ones begin then, or all is done)
        match (busy, quiet_since) {
            (true, _) => quiet_since = None,
            (false, None) => quiet_since = Some(Instant::now()),
            (false, Some(t)) if t.elapsed() >= Duration::from_millis(700) => break,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn episodes_of_files_names() {
        let files: Vec<(String, i64)> = [
            "Rust Valley Restorers S03E01 In Rust We Trust.mkv",
            "Rust Valley Restorers S04E10 No Reserve.mkv",
            "Show/Season 2/Show - 2x05 - Name.mp4",
            "Show/Sample/show.s02e05.sample.mkv",
            "Show/Show.S02E05.en.srt",
            "Show/Show.S02E06-E07.mkv",
        ]
        .iter()
        .map(|p| (p.to_string(), 1))
        .collect();
        assert_eq!(super::episodes_in(&files), vec![(2, 5), (2, 6), (2, 7), (3, 1), (4, 10)]);
    }
}
