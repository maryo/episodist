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
/// How many options asked side by side, and how many to find that can be had.
const SIDE_BY_SIDE: usize = 6;
/// How many of an option's torrents asked at once (after its first).
const PER_OPTION: usize = 4;

static KNOWN: LazyLock<Mutex<HashMap<String, (Instant, Swarm)>>> = LazyLock::new(Default::default);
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

/// Asks one release's torrent who shares it (claimed), what is learned kept as it comes.
fn ask_one(r: &Release) {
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
    let asked = crate::download::swarm_now(&source, SLOW, &|seeds, peers, tracker, done| {
        set(if tracker { Swarm::Tracker { seeds, peers } } else { Swarm::Met { seeds, peers, done } });
    });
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
/// the background, six options side by side: of each only those whose source's number may not be
/// believed (old, few), one after another from its first, a few at once after the first; one
/// with none ends the option (it cannot be had whole: nothing more asked of it). An option found
/// dead: the next one asked in its place, until six are known to be had (or the options end).
/// Waits `wait` at most for the first ones' answers (trackers answer in seconds).
pub fn ask_options(options: Vec<Vec<Release>>, wait: Duration) {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let options: Vec<Vec<Release>> = options
        .into_iter()
        .map(|releases| {
            let mut todo: Vec<Release> = Vec::new();
            for r in releases {
                if r.protocol != "http" && !believed(&r) && !todo.iter().any(|x| key(x) == key(&r)) {
                    todo.push(r);
                }
            }
            todo
        })
        .collect();
    let firsts: Vec<Release> = options.iter().take(SIDE_BY_SIDE).filter_map(|o| o.first().cloned()).collect();
    let all: Vec<Release> = options.iter().flatten().cloned().collect();
    // (how many options known to be had: nothing to ask, or the first with seeders)
    let alive = std::sync::Arc::new(AtomicUsize::new(0));
    let running = std::sync::Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for todo in options {
            if alive.load(Ordering::Relaxed) >= SIDE_BY_SIDE {
                break;
            }
            if todo.is_empty() {
                alive.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            while running.load(Ordering::Relaxed) >= SIDE_BY_SIDE {
                std::thread::sleep(Duration::from_millis(300));
            }
            running.fetch_add(1, Ordering::Relaxed);
            let (alive, running) = (alive.clone(), running.clone());
            std::thread::spawn(move || {
                let dead = std::sync::Arc::new(AtomicBool::new(false));
                let ask = |r: &Release, dead: &AtomicBool| {
                    if claim(r) {
                        ask_one(r);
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
                    alive.fetch_add(1, Ordering::Relaxed);
                    // the rest, a few at once, until one has none
                    let rest = std::sync::Arc::new(Mutex::new(std::collections::VecDeque::from(todo[1..].to_vec())));
                    let workers: Vec<_> = (0..PER_OPTION)
                        .map(|_| {
                            let (rest, dead) = (rest.clone(), dead.clone());
                            std::thread::spawn(move || {
                                while !dead.load(Ordering::Relaxed) {
                                    let Some(r) = rest.lock().unwrap().pop_front() else { break };
                                    ask(&r, &dead);
                                }
                            })
                        })
                        .collect();
                    for w in workers {
                        let _ = w.join();
                    }
                }
                running.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
    // most of them waited for (`wait` at most: the ones no tracker answers go on in the
    // background): each option's first, and the rest begun after them
    let start = Instant::now();
    let mut quiet_since: Option<Instant> = None;
    while start.elapsed() < wait {
        let busy = !firsts.iter().all(answered) || all.iter().any(|r| matches!(known(r), Some(Swarm::Asking) | Some(Swarm::Met { done: false, .. })));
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
