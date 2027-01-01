//! The downloads done, kept 30 days for the history (the window's dialog, the phone's Downloaded
//! part): finished.json in the work folder. Only those done (cancelled ones not), a torrent's
//! episodes one entry; taken out by hand (the files stay).
// SPDX-License-Identifier: GPL-3.0-or-later

use episodist::queue::{Finished, Key};

const KEPT_DAYS: u64 = 30;

fn file() -> Option<std::path::PathBuf> {
    episodist::queue::dir().map(|d| d.join("finished.json"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The downloads done of late by show and season (a season's torrents one entry: its episodes
/// together, their sizes summed, when its last came; its id the newest's, `ids` all of them),
/// the newest first.
pub(crate) fn by_season() -> Vec<serde_json::Value> {
    let mut out: Vec<(Finished, Vec<u64>)> = Vec::new();
    for d in list() {
        let season = |f: &Finished| f.keys.first().map(|k| (k.0, k.1));
        match out.iter_mut().find(|(o, _)| o.show == d.show && season(o) == season(&d) && d.keys.iter().all(|k| Some((k.0, k.1)) == season(o))) {
            Some((o, ids)) => {
                o.keys.extend(d.keys.iter().copied());
                o.keys.sort_unstable();
                o.keys.dedup();
                o.size += d.size;
                ids.push(d.id);
            }
            None => {
                let id = d.id;
                out.push((d, vec![id]));
            }
        }
    }
    out.into_iter()
        .map(|(f, ids)| {
            let mut v = serde_json::to_value(&f).unwrap_or_default();
            v["ids"] = serde_json::json!(ids);
            v
        })
        .collect()
}

/// The downloads done of late, the newest first (those older than 30 days gone).
pub(crate) fn list() -> Vec<Finished> {
    let mut all: Vec<Finished> = file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let now = now_ms();
    all.retain(|d| now.saturating_sub(d.id) < KEPT_DAYS * 86_400_000);
    all.sort_by_key(|d| std::cmp::Reverse(d.id));
    all
}

fn save(all: &[Finished]) {
    let Some(f) = file() else { return };
    let aside = f.with_extension("json.new");
    if std::fs::write(&aside, serde_json::to_string(all).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&aside, &f);
    }
}

/// A download done: kept.
pub(crate) fn add(show: &str, keys: &[Key], release: &str, size: i64, folder: &str) {
    let mut all = list();
    let id = now_ms().max(all.first().map_or(0, |d| d.id + 1));
    all.insert(0, Finished { id, show: show.to_string(), keys: keys.to_vec(), release: release.to_string(), size, folder: folder.to_string(), ids: Vec::new() });
    save(&all);
}

/// One taken out (the files stay).
pub(crate) fn remove(id: u64) {
    let mut all = list();
    all.retain(|d| d.id != id);
    save(&all);
}
