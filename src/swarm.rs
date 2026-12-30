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
/// How many torrents asked at once at most (the rest wait).
const AT_ONCE: usize = 12;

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
    r.seeders.is_some_and(|s| s >= MANY || s <= 0) || age_days(r).is_some_and(|a| a <= FRESH_DAYS)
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

/// Asks the torrents of `releases` who shares them (those asked lately not again), `AT_ONCE`
/// at a time, in the background; waits `wait` at most for the first answers.
pub fn ask(releases: Vec<Release>, wait: Duration) {
    let todo: Vec<Release> = {
        let mut known = KNOWN.lock().unwrap();
        let mut todo = Vec::new();
        for r in releases {
            if r.protocol == "http" {
                continue;
            }
            let k = key(&r);
            if known.get(&k).is_some_and(|(t, s)| t.elapsed() < KEPT && *s != Swarm::Failed) || todo.iter().any(|x: &Release| key(x) == k) {
                continue;
            }
            known.insert(k, (Instant::now(), Swarm::Asking));
            todo.push(r);
        }
        todo
    };
    if todo.is_empty() {
        return;
    }
    let keys: Vec<String> = todo.iter().map(key).collect();
    let queue = std::sync::Arc::new(Mutex::new(std::collections::VecDeque::from(todo)));
    let mut threads = Vec::new();
    let n = queue.lock().unwrap().len().min(AT_ONCE);
    for _ in 0..n {
        let queue = queue.clone();
        threads.push(std::thread::spawn(move || {
            loop {
                // (in their order: the best first)
                let Some(r) = queue.lock().unwrap().pop_front() else { break };
                let k = key(&r);
                let set = |s: Swarm| {
                    let changed = KNOWN.lock().unwrap().insert(k.clone(), (Instant::now(), s)).map(|(_, old)| old) != Some(s);
                    if changed {
                        learned();
                    }
                };
                let Some(source) = crate::download::Source::of(&r) else {
                    set(Swarm::Failed);
                    continue;
                };
                let asked = crate::download::swarm_now(&source, SLOW, &|seeds, peers, tracker, done| {
                    set(if tracker { Swarm::Tracker { seeds, peers } } else { Swarm::Met { seeds, peers, done } });
                });
                match asked {
                    Ok(()) => crate::log(&format!("swarm: {}: {:?}", r.title, known(&r))),
                    Err(e) => {
                        crate::log(&format!("swarm: {}: {e:#}", r.title));
                        set(Swarm::Failed);
                    }
                }
            }
        }));
    }
    // the first answers waited for (trackers answer in seconds), the rest come in the background
    let start = Instant::now();
    while start.elapsed() < wait && threads.iter().any(|t| !t.is_finished()) {
        let all_answered = {
            let known = KNOWN.lock().unwrap();
            keys.iter().all(|k| !matches!(known.get(k), Some((_, Swarm::Asking))))
        };
        if all_answered {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}
