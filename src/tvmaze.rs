//! Minimal TVmaze API client (https://www.tvmaze.com/api) – no API key needed.
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::path::PathBuf;
use std::time::Duration;

const API: &str = "https://api.tvmaze.com";

#[derive(Debug, Clone, Deserialize)]
pub struct SearchResult {
    pub show: Show,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Channel {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Show {
    pub id: u64,
    pub name: String,
    pub premiered: Option<String>,
    pub network: Option<Channel>,
    #[serde(rename = "webChannel")]
    pub web_channel: Option<Channel>,
    /// HTML description
    #[serde(default)]
    pub summary: Option<String>,
    /// Poster
    #[serde(default)]
    pub image: Option<Poster>,
    /// "Drama", "Thriller"…
    #[serde(default)]
    pub genres: Vec<String>,
    /// The language it was made in ("English"): its original sound
    #[serde(default)]
    pub language: Option<String>,
    /// Its ids elsewhere (IMDb: subtitles sites look shows up by it)
    #[serde(default)]
    pub externals: Externals,
    /// How long its episodes run on average (minutes; when its episodes do not say)
    #[serde(default, rename = "averageRuntime")]
    pub average_runtime: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Externals {
    /// "tt1234567"
    #[serde(default)]
    pub imdb: Option<String>,
    /// TheTVDB's id
    #[serde(default)]
    pub thetvdb: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Poster {
    /// about 210 × 295
    pub medium: Option<String>,
}

impl Show {
    pub fn year(&self) -> Option<i32> {
        self.premiered.as_deref()?.get(..4)?.parse().ok()
    }

    pub fn channel(&self) -> Option<&str> {
        self.web_channel
            .as_ref()
            .or(self.network.as_ref())
            .map(|c| c.name.as_str())
    }

    /// "Nocturne (2026, Apple TV)"
    /// The description as plain text.
    pub fn summary_text(&self) -> String {
        let html = self.summary.as_deref().unwrap_or_default();
        let mut out = String::new();
        let mut in_tag = false;
        for c in html.chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                c if !in_tag => out.push(c),
                _ => {}
            }
        }
        out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").trim().to_string()
    }

    pub fn label(&self) -> String {
        let extra: Vec<String> = self
            .year()
            .map(|y| y.to_string())
            .into_iter()
            .chain(self.channel().map(str::to_string))
            .collect();
        if extra.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, extra.join(", "))
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Episode {
    pub season: u32,
    /// None for specials
    pub number: Option<u32>,
    pub name: String,
    pub airdate: Option<String>,
    /// When it airs, to the second (UTC: "2026-01-02T01:00:00+00:00"); None: its date only
    #[serde(default)]
    pub airstamp: Option<String>,
    /// Minutes (None: not known)
    #[serde(default)]
    pub runtime: Option<u32>,
}

impl Episode {
    /// Aired by now: at its very moment (TVmaze's airstamp: a show of Japan aired at 1:00 there is
    /// there at 17:00 the day before here, one of New York in the evening only the next night),
    /// else by its date.
    pub fn aired(&self) -> bool {
        match self.airstamp.as_deref().and_then(unix_of) {
            Some(t) => t <= now_secs() as i64,
            None => self.airdate.as_deref().is_some_and(|d| !d.is_empty() && d <= crate::plan::days_ago(0).as_str()),
        }
    }

    /// When it airs (Unix seconds), not aired yet and known to the second
    pub fn airs_at(&self) -> Option<i64> {
        self.airstamp.as_deref().and_then(unix_of).filter(|t| *t > now_secs() as i64)
    }
}

/// Unix seconds of "YYYY-MM-DDTHH:MM:SS" with an offset ("+01:00", "Z"; none: UTC).
fn unix_of(s: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse().ok() };
    let (y, m, d, hh, mm, ss) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19).unwrap_or(0));
    // days since 1970-01-01 of a civil date (Howard Hinnant's algorithm)
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let rest = s.get(19..).unwrap_or("");
    let offset = match rest.chars().next() {
        Some(c @ ('+' | '-')) => {
            let h: i64 = rest.get(1..3)?.parse().ok()?;
            let mi: i64 = rest.get(4..6).and_then(|x| x.parse().ok()).unwrap_or(0);
            (h * 3600 + mi * 60) * if c == '-' { -1 } else { 1 }
        }
        _ => 0,
    };
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss - offset)
}

pub struct Client {
    agent: ureq::Agent,
    /// Responses already fetched in this run: re-planning (another format, another show) is instant.
    cache: std::sync::Mutex<std::collections::HashMap<String, serde_json::Value>>,
    /// Responses kept on disk between runs (None: no cache folder)
    disk: Option<DiskCache>,
    /// Ask TVmaze again instead of using the disk cache (the answers are stored anew)
    refresh: bool,
    /// Shows to ask again about (their details and episodes), the rest from the disk cache
    refresh_shows: Vec<u64>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .user_agent(concat!("episodist/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build();
        Self { agent, cache: Default::default(), disk: None, refresh: false, refresh_shows: Vec::new() }
    }

    /// Keeps the answers on disk in `dir` between runs; expired ones are removed now.
    pub fn with_disk_cache(mut self, dir: PathBuf) -> Self {
        let disk = DiskCache { dir };
        disk.clean();
        self.disk = Some(disk);
        self
    }

    /// Ask TVmaze again, not the disk cache.
    pub fn refresh(mut self, refresh: bool) -> Self {
        self.refresh = refresh;
        self
    }

    /// Ask TVmaze again about these shows (one show's ⟳), not the disk cache.
    pub fn refresh_shows(mut self, ids: Vec<u64>) -> Self {
        self.refresh_shows = ids;
        self
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let url = format!("{API}{path}");
        if let Some(v) = self.cache.lock().unwrap().get(&url).cloned() {
            return serde_json::from_value(v).with_context(|| format!("invalid response from {url}"));
        }
        let disk = self.disk.as_ref();
        let fresh = self.refresh
            || self.refresh_shows.iter().any(|id| {
                let p = format!("/shows/{id}");
                path == p || path.starts_with(&format!("{p}/"))
            });
        let v: serde_json::Value = match disk.filter(|_| !fresh).and_then(|d| d.get(&url)) {
            Some(v) => v,
            None => {
                let v = self.fetch(&url)?;
                if let Some(d) = disk {
                    d.put(&url, &v, ttl(path, &v));
                }
                v
            }
        };
        self.cache.lock().unwrap().insert(url.clone(), v.clone());
        serde_json::from_value(v).with_context(|| format!("invalid response from {url}"))
    }

    fn fetch(&self, url: &str) -> Result<serde_json::Value> {
        let mut attempt = 0;
        loop {
            match self.agent.get(url).call() {
                Ok(resp) => return resp.into_json().with_context(|| format!("invalid response from {url}")),
                // TVmaze allows ~20 requests / 10 s; wait and retry when limited.
                Err(ureq::Error::Status(429, _)) if attempt < 6 => {
                    attempt += 1;
                    std::thread::sleep(Duration::from_secs(2 * attempt));
                }
                Err(e) => return Err(anyhow!("TVmaze request failed ({url}): {e}")),
            }
        }
    }

    pub fn search(&self, query: &str) -> Result<Vec<Show>> {
        let results: Vec<SearchResult> = self.get(&format!("/search/shows?q={}", encode(query)))?;
        Ok(results.into_iter().map(|r| r.show).collect())
    }

    /// Shows by a name being typed: TVmaze matches whole words, so the last one still being
    /// typed ("Tulsa K") finds nothing; the words before it are searched too, keeping the names
    /// that go on as typed, and those first.
    pub fn search_typed(&self, typed: &str) -> Result<Vec<Show>> {
        let typed = typed.trim();
        let mut found = self.search(typed)?;
        if let Some((before, _)) = typed.rsplit_once(char::is_whitespace)
            && !before.trim().is_empty()
        {
            let want = crate::naming::norm(typed);
            for s in self.search(before.trim()).unwrap_or_default() {
                if crate::naming::norm(&s.name).contains(&want) && !found.iter().any(|f| f.id == s.id) {
                    found.push(s);
                }
            }
            found.sort_by_key(|s| !crate::naming::norm(&s.name).contains(&want));
        }
        Ok(found)
    }

    pub fn show(&self, id: u64) -> Result<Show> {
        self.get(&format!("/shows/{id}"))
    }

    pub fn episodes(&self, id: u64) -> Result<Vec<Episode>> {
        self.get(&format!("/shows/{id}/episodes"))
    }

    /// Its other names (in other countries, "Problem trzech ciał"; none known: empty).
    pub fn akas(&self, id: u64) -> Vec<String> {
        #[derive(Deserialize)]
        struct Aka {
            name: String,
        }
        let akas: Vec<Aka> = self.get(&format!("/shows/{id}/akas")).unwrap_or_default();
        let mut names: Vec<String> = Vec::new();
        for a in akas {
            if !a.name.trim().is_empty() && !names.contains(&a.name) {
                names.push(a.name);
            }
        }
        names
    }
}

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// How long an answer stays good. Episode lists: an hour while an episode is about to air or has
/// no real title yet (it may come any moment), a week for a show that ended long ago, a day
/// otherwise. Searches and shows: a day.
fn ttl(path: &str, v: &serde_json::Value) -> u64 {
    if !path.ends_with("/episodes") {
        return DAY;
    }
    let Some(episodes) = v.as_array() else { return DAY };
    let soon = crate::plan::days_ago(-14); // two weeks ahead
    let recent = crate::plan::days_ago(14);
    let long_ago = crate::plan::days_ago(365);
    let mut last = String::new();
    for e in episodes {
        let date = e["airdate"].as_str().unwrap_or_default();
        let name = e["name"].as_str().unwrap_or_default();
        if date.is_empty() || (date >= recent.as_str() && date <= soon.as_str()) || crate::naming::is_placeholder(name) && date >= recent.as_str() {
            return HOUR;
        }
        if date > last.as_str() {
            last = date.to_string();
        }
    }
    if last < long_ago { 7 * DAY } else { DAY }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// One file per request: {"url", "expires", "body"}.
pub(crate) struct DiskCache {
    dir: PathBuf,
}

impl DiskCache {
    /// Where the cache lives: %LOCALAPPDATA%\episodist\cache, ~/.cache/episodist.
    pub(crate) fn default_dir() -> Option<PathBuf> {
        let base = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        };
        base.map(|b| if cfg!(windows) { b.join("episodist").join("cache") } else { b.join("episodist") })
    }

    fn file(&self, url: &str) -> PathBuf {
        // FNV-1a, enough to tell requests apart (the url is checked on reading)
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in url.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
        self.dir.join(format!("{h:016x}.json"))
    }

    fn get(&self, url: &str) -> Option<serde_json::Value> {
        let text = std::fs::read_to_string(self.file(url)).ok()?;
        let mut entry: serde_json::Value = serde_json::from_str(&text).ok()?;
        (entry["url"] == url && entry["expires"].as_u64()? > now_secs()).then(|| entry["body"].take())
    }

    fn put(&self, url: &str, body: &serde_json::Value, ttl: u64) {
        let entry = serde_json::json!({ "url": url, "expires": now_secs() + ttl, "body": body });
        // a cache that cannot be written is no cache, not an error
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.file(url), entry.to_string());
    }

    /// Removes the expired answers.
    fn clean(&self) {
        let Ok(dir) = std::fs::read_dir(&self.dir) else { return };
        let now = now_secs();
        for f in dir.flatten() {
            let path = f.path();
            let expired = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|e| e["expires"].as_u64())
                .is_none_or(|e| e <= now);
            // (only its own answers, named by their hash: not what else is kept beside them,
            // as the files' first names)
            let own = path.file_stem().and_then(|n| n.to_str()).is_some_and(|n| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()));
            if expired && own && path.extension().is_some_and(|x| x == "json") {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Bytes kept in the cache folder (TVmaze answers, subtitle times of videos, timing checks).
pub fn cache_size() -> u64 {
    fn size(dir: &std::path::Path) -> u64 {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| match e.metadata() {
                Ok(m) if m.is_dir() => size(&e.path()),
                Ok(m) => m.len(),
                Err(_) => 0,
            })
            .sum()
    }
    DiskCache::default_dir().map_or(0, |d| size(&d))
}

/// Removes everything kept in the cache folder (it fills again as needed).
pub fn clear_cache() -> std::io::Result<()> {
    crate::origins::forget();
    match DiskCache::default_dir() {
        Some(d) if d.exists() => std::fs::remove_dir_all(d),
        _ => Ok(()),
    }
}

/// A client with the answers of earlier runs kept on disk (when there is a place for them).
pub fn new_client(refresh: bool) -> Client {
    let client = Client::new().refresh(refresh);
    match DiskCache::default_dir() {
        Some(dir) => client.with_disk_cache(dir),
        None => client,
    }
}

/// Percent-encoding for a query parameter.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{DAY, HOUR, ttl};
    use crate::plan::days_ago;

    fn eps(list: &[(&str, &str)]) -> serde_json::Value {
        list.iter().map(|(d, n)| serde_json::json!({"airdate": d, "name": n})).collect()
    }

    #[test]
    fn cache_lifetime() {
        let old = days_ago(800);
        let p = "/shows/1/episodes";
        // ended long ago: a week
        assert_eq!(ttl(p, &eps(&[(&old, "Pilot")])), 7 * DAY);
        // aired last month: a day
        assert_eq!(ttl(p, &eps(&[(&days_ago(40), "Pilot")])), DAY);
        // airs in a week, or aired yesterday: an hour
        assert_eq!(ttl(p, &eps(&[(&old, "Pilot"), (&days_ago(-7), "Reunion")])), HOUR);
        assert_eq!(ttl(p, &eps(&[(&days_ago(1), "Reunion")])), HOUR);
        // no title yet, airs in two months: an hour
        assert_eq!(ttl(p, &eps(&[(&days_ago(-60), "Episode 10")])), HOUR);
        // an old placeholder that will stay so (Odcinek 3): not a reason to ask again
        assert_eq!(ttl(p, &eps(&[(&old, "Odcinek 3")])), 7 * DAY);
        // searches: a day
        assert_eq!(ttl("/search/shows?q=x", &serde_json::json!([])), DAY);
    }

    #[test]
    fn encoding() {
        assert_eq!(super::encode("Doctor Who & Co"), "Doctor%20Who%20%26%20Co");
        assert_eq!(super::encode("Série"), "S%C3%A9rie");
    }
}

#[cfg(test)]
mod air_tests {
    use super::unix_of;

    #[test]
    fn airstamps() {
        assert_eq!(unix_of("1970-01-01T00:00:00+00:00"), Some(0));
        assert_eq!(unix_of("2026-01-02T01:00:00+00:00"), Some(1_767_315_600));
        // Tokyo at 1:00 is 16:00 UTC the day before; New York at 21:00 is 2:00 UTC the next day
        assert_eq!(unix_of("2026-01-02T01:00:00+09:00"), unix_of("2026-01-01T16:00:00Z"));
        assert_eq!(unix_of("2026-01-01T21:00:00-05:00"), unix_of("2026-01-02T02:00:00+00:00"));
        assert_eq!(unix_of("2024-02-29T12:00:00"), Some(1_709_208_000));
        assert_eq!(unix_of("bad"), None);
    }
}
