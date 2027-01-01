//! New episodes of the library's shows (of a show's newest season aired, or a season new to the
//! library; older ones' are not news): each day (at 4:00 UTC, 6:00 of a Czech summer, or as
//! soon as the agent runs after it; by UTC, as the phones ask by it, wherever either is) the
//! library looked at as the phones' Missing tab does, the episodes aired it lacks that were not
//! there the day before told: on the tray, and to the phones that ask (`GET /api/news?since=`,
//! from 4:30 UTC, half an hour after; told quietly, no sound: nobody woken). The first look only learns what is missing
//! already (not told: all of that would be). Kept in news.json in the work folder.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// An episode told new.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct News {
    pub id: u64,
    pub show: String,
    pub season: u32,
    pub episode: u32,
    /// When it was told (Unix seconds)
    pub at: u64,
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct State {
    /// When the library was last looked at (Unix seconds; 0: never)
    last: u64,
    /// The episodes missing known so far (told, or there at the first look)
    known: BTreeSet<(u64, u32, u32)>,
    /// Those told, the last 30 days
    news: Vec<News>,
}

/// The hour the library is looked at (UTC)
const HOUR_UTC: u64 = 4;
const KEPT_DAYS: u64 = 30;

fn file() -> Option<std::path::PathBuf> {
    episodist::queue::dir().map(|d| d.join("news.json"))
}

fn load() -> State {
    file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(s: &State) {
    let Some(f) = file() else { return };
    let aside = f.with_extension("json.new");
    if std::fs::write(&aside, serde_json::to_string(s).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&aside, &f);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// For a phone: when the library was last looked at (Unix seconds; a phone asks again later that
/// day when it was not looked at yet), the episodes told new since `since`.
pub(crate) fn since(since: u64) -> serde_json::Value {
    let s = load();
    serde_json::json!({ "looked": s.last, "news": s.news.into_iter().filter(|n| n.at > since).collect::<Vec<_>>() })
}

/// Looks at the library each day, tells the new episodes (`tell`: the tray's note of them).
pub(crate) fn watch(queued: impl Fn() -> Vec<(u64, u32, u32)>, tell: impl Fn(Vec<String>)) {
    // (a little after the start: the rest of it first)
    std::thread::sleep(Duration::from_secs(120));
    loop {
        let c = crate::phone::config();
        let state = load();
        // (the first look at once; then once a day, from 4:00 UTC: 20 hours since the last at
        // least, as the agent may have run later that day)
        let due = state.last == 0 || (now().saturating_sub(state.last) >= 20 * 3600 && (now() / 3600) % 24 >= HOUR_UTC);
        if c.watch.new_episodes && due {
            look(&c, state, &queued(), &tell);
        }
        std::thread::sleep(Duration::from_secs(600));
    }
}

fn look(c: &episodist::config::Config, mut state: State, queued: &[(u64, u32, u32)], tell: &impl Fn(Vec<String>)) {
    let missing = crate::phone::library_missing(c, queued);
    let mut now_missing: Vec<(u64, u32, u32, String)> = Vec::new();
    for m in &missing {
        let (id, show) = (m["show"]["id"].as_u64().unwrap_or(0), m["show"]["name"].as_str().unwrap_or("").to_string());
        let latest = m["latest"].as_u64().unwrap_or(0) as u32;
        for s in m["missing"].as_array().into_iter().flatten() {
            let season = s["season"].as_u64().unwrap_or(0) as u32;
            // (only the show's newest season aired, or a season new to the library: an older
            // one's episode missing anew is one removed, or TVmaze's correction, not news)
            if season != latest && !s["new"].as_bool().unwrap_or(false) {
                continue;
            }
            for e in s["episodes"].as_array().into_iter().flatten() {
                now_missing.push((id, season, e.as_u64().unwrap_or(0) as u32, show.clone()));
            }
        }
    }
    let first = state.last == 0;
    let at = now();
    let mut told: Vec<News> = Vec::new();
    for (id, season, episode, show) in &now_missing {
        if state.known.insert((*id, *season, *episode)) && !first {
            told.push(News { id: *id, show: show.clone(), season: *season, episode: *episode, at });
        }
    }
    episodist::log(&format!("news: the library looked at, {} episodes missing, {} new{}", now_missing.len(), told.len(), if first { " (the first look: none told)" } else { "" }));
    state.news.extend(told.iter().cloned());
    state.news.retain(|n| at.saturating_sub(n.at) < KEPT_DAYS * 86_400);
    state.last = at;
    save(&state);
    if !told.is_empty() {
        tell(lines(&told));
    }
}

/// The new ones a line a show: "Silo 2×05, 2×06".
pub(crate) fn lines(told: &[News]) -> Vec<String> {
    let mut out: Vec<(u64, String, Vec<String>)> = Vec::new();
    for n in told {
        let e = format!("{}×{:02}", n.season, n.episode);
        match out.iter_mut().find(|(id, _, _)| *id == n.id) {
            Some((_, _, es)) => es.push(e),
            None => out.push((n.id, n.show.clone(), vec![e])),
        }
    }
    out.into_iter().map(|(_, show, es)| format!("{show} {}", es.join(", "))).collect()
}

/// For the tray: the notes of new episodes told, taken.
pub(crate) static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Starts watching (the agent's thread).
pub(crate) fn start(shared: Arc<Mutex<crate::agent::Shared>>) {
    std::thread::spawn(move || {
        watch(
            || shared.lock().unwrap().queued_keys(),
            |lines| TOLD.lock().unwrap().extend(lines),
        )
    });
}
