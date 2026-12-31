//! Searching for torrents through Prowlarr (an indexer manager: the user sets up there which
//! sites it searches; Episodist ships none). Its own search API asks all its indexers at once.
//! Found on this computer by itself (Prowlarr's config.xml: port, url base, API key), else at
//! the address and key set in Settings.
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::time::Duration;

/// A Prowlarr to ask: its address ("http://localhost:9696") and API key.
#[derive(Clone, Debug, PartialEq)]
pub struct Prowlarr {
    pub url: String,
    pub key: String,
    /// Found by itself on this computer (else set by hand)
    pub found: bool,
}

/// One result: what Prowlarr's search API says of a release.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub seeders: Option<i64>,
    #[serde(default)]
    pub leechers: Option<i64>,
    #[serde(default)]
    pub magnet_url: Option<String>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub info_hash: Option<String>,
    #[serde(default)]
    pub indexer: String,
    #[serde(default)]
    pub publish_date: Option<String>,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub info_url: Option<String>,
    /// The show the source says the release is of, by its IDs (0 or none: not said)
    #[serde(default)]
    pub imdb_id: Option<i64>,
    #[serde(default)]
    pub tvdb_id: Option<i64>,
    #[serde(default)]
    pub tv_maze_id: Option<i64>,
    /// How many files the torrent has (0 or none: not said)
    #[serde(default)]
    pub files: Option<i64>,
    /// Who shares it now, as its torrent was asked (see `swarm`; None: not asked). `seeders`
    /// then what was learned, not the source's number.
    #[serde(default)]
    pub checked: Option<crate::swarm::Swarm>,
    /// The seeders the source said (kept when `seeders` is what was learned, or not known)
    #[serde(default)]
    pub said: Option<i64>,
    /// The source said it is the wanted show (by its ID): it is, whatever its name
    #[serde(default)]
    pub of_show: bool,
    /// The episodes its torrent holds, its files' names read (season, episode; see `swarm`;
    /// None: not read)
    #[serde(default)]
    pub holds: Option<Vec<(u32, u32)>>,
}

/// What to look for: a show's episode (or a whole season: `episode` None), by its name and,
/// for indexers that search by them, its IDs.
pub struct Wanted<'a> {
    pub show: &'a str,
    pub imdb: Option<&'a str>,
    pub tvdb: Option<u64>,
    pub tvmaze: Option<u64>,
    pub season: u32,
    pub episode: Option<u32>,
}

/// Where Prowlarr keeps its settings on this computer.
fn config_file() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(PathBuf::from(std::env::var_os("ProgramData")?).join("Prowlarr").join("config.xml"))
    } else {
        Some(PathBuf::from(std::env::var_os("HOME")?).join(".config").join("Prowlarr").join("config.xml"))
    }
}

/// The text of `<tag>…</tag>` in Prowlarr's config.xml (a flat list of settings).
fn xml_value(xml: &str, tag: &str) -> Option<String> {
    let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    Some(xml[start..end].trim().to_string())
}

/// A Prowlarr from its settings file (`config.xml`): http://localhost, its port and url base.
pub fn from_config(xml: &str) -> Option<Prowlarr> {
    let key = xml_value(xml, "ApiKey").filter(|k| !k.is_empty())?;
    let port = xml_value(xml, "Port").and_then(|p| p.parse::<u16>().ok()).unwrap_or(9696);
    let base = xml_value(xml, "UrlBase").unwrap_or_default();
    let base = base.trim_matches('/');
    let url = if base.is_empty() { format!("http://localhost:{port}") } else { format!("http://localhost:{port}/{base}") };
    Some(Prowlarr { url, key, found: true })
}

/// The Prowlarr to use: the one set (`url` and `key`), else one found on this computer.
pub fn find(url: Option<&str>, key: Option<&str>) -> Option<Prowlarr> {
    if let (Some(u), Some(k)) = (url.filter(|u| !u.trim().is_empty()), key.filter(|k| !k.trim().is_empty())) {
        return Some(Prowlarr { url: u.trim().trim_end_matches('/').to_string(), key: k.trim().to_string(), found: false });
    }
    let xml = std::fs::read_to_string(config_file()?).ok()?;
    let mut p = from_config(&xml)?;
    // the address set, the key found (a Prowlarr elsewhere is set with both)
    if let Some(u) = url.filter(|u| !u.trim().is_empty()) {
        p.url = u.trim().trim_end_matches('/').to_string();
    }
    Some(p)
}

/// One of Prowlarr's indexers (the sources it searches).
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Indexer {
    pub id: i64,
    pub enable: bool,
    #[serde(default)]
    pub capabilities: Capabilities,
}

/// What an indexer can search shows by ("q", "season", "ep", "imdbId"…).
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    #[serde(default)]
    pub tv_search_params: Vec<String>,
}

/// The queries for Prowlarr's search API and the indexers to ask each of. The numbers go as
/// Prowlarr reads them ("{ImdbId:tt…}{Season:01}{Episode:03}"). An indexer is asked by the first
/// ID it knows, without the name (it would only narrow the search: shows have other names
/// elsewhere); one that knows none by the name (Prowlarr skips it when an ID is asked).
pub fn queries(w: &Wanted, indexers: &[Indexer]) -> Vec<(String, Vec<i64>)> {
    let mut numbers = format!("{{Season:{:02}}}", w.season);
    if let Some(e) = w.episode {
        numbers.push_str(&format!("{{Episode:{e:02}}}"));
    }
    let ids = [
        ("imdbId", w.imdb.filter(|i| i.starts_with("tt")).map(|i| format!("{{ImdbId:{i}}}"))),
        ("tvdbId", w.tvdb.map(|t| format!("{{TvdbId:{t}}}"))),
        ("tvMazeId", w.tvmaze.map(|t| format!("{{TvMazeId:{t}}}"))),
    ];
    let mut out: Vec<(String, Vec<i64>)> = Vec::new();
    for i in indexers.iter().filter(|i| i.enable) {
        let knows = |param: &str| i.capabilities.tv_search_params.iter().any(|p| p.eq_ignore_ascii_case(param));
        let by = ids.iter().filter(|(param, _)| knows(param)).find_map(|(_, id)| id.as_deref()).unwrap_or(w.show);
        let query = format!("{by}{numbers}");
        match out.iter_mut().find(|(q, _)| *q == query) {
            Some((_, asked)) => asked.push(i.id),
            None => out.push((query, vec![i.id])),
        }
    }
    out
}

impl Prowlarr {
    fn agent() -> ureq::Agent {
        // indexers are asked by Prowlarr one after another at worst: it may take a while
        ureq::AgentBuilder::new().timeout(Duration::from_secs(180)).build()
    }

    /// Whether it answers with this key.
    pub fn check(&self) -> Result<()> {
        match Self::agent().get(&format!("{}/api/v1/system/status", self.url)).set("X-Api-Key", &self.key).call() {
            Ok(_) => Ok(()),
            Err(ureq::Error::Status(401, _)) => bail!("Prowlarr refused the API key"),
            Err(ureq::Error::Status(code, _)) => bail!("Prowlarr answered {code}"),
            Err(e) => Err(anyhow::Error::new(e)).with_context(|| format!("Prowlarr does not answer at {}", self.url)),
        }
    }

    /// Its indexers that are on.
    pub fn indexers(&self) -> Result<Vec<Indexer>> {
        let mut list: Vec<Indexer> = match Self::agent().get(&format!("{}/api/v1/indexer", self.url)).set("X-Api-Key", &self.key).call() {
            Ok(r) => r.into_json()?,
            Err(ureq::Error::Status(401, _)) => bail!("Prowlarr refused the API key"),
            Err(ureq::Error::Status(code, _)) => bail!("Prowlarr answered {code}"),
            Err(e) => return Err(anyhow::Error::new(e)).with_context(|| format!("Prowlarr does not answer at {}", self.url)),
        };
        list.retain(|i| i.enable);
        Ok(list)
    }

    /// Searches all of Prowlarr's indexers: `kind` "tvsearch" (with `query`'s IDs and numbers)
    /// or "search" (text). Torrents only (Usenet results left out), most seeders first.
    pub fn search(&self, query: &str, kind: &str) -> Result<Vec<Release>> {
        self.search_in(query, kind, &[], None, 5)
    }

    /// Page after page while they come full, `pages` at most (a source that sorts by seeders: a
    /// page that ends with no seeders ends the search, what comes after is of no use); with `show`, so does a page with no release of it
    /// (a text search finds other shows too). `indexers`: only these asked (none: all).
    fn search_in(&self, query: &str, kind: &str, indexers: &[i64], show: Option<&str>, pages: usize) -> Result<Vec<Release>> {
        let show = show.map(crate::naming::norm);
        let of_show = |r: &Release| show.as_ref().is_none_or(|s| crate::naming::norm(&r.title).starts_with(s.as_str()));
        const PAGE: usize = 100;
        let mut list: Vec<Release> = Vec::new();
        for page in 0..pages {
            let got = self.search_page(query, kind, indexers, page * PAGE, PAGE)?;
            let full = got.len() >= PAGE;
            let dead = got.last().is_some_and(|r| r.seeders.is_some_and(|s| s <= 0)) || !got.iter().any(&of_show);
            let before = list.len();
            for r in got {
                if !list.iter().any(|x| x.title == r.title && x.size == r.size) {
                    list.push(r);
                }
            }
            // (a source that ignores the offset gives the same page again: nothing new, so stop)
            if !full || dead || list.len() == before {
                break;
            }
        }
        list.retain(|x| x.protocol.is_empty() || x.protocol == "torrent");
        list.sort_by_key(|x| std::cmp::Reverse(x.seeders.unwrap_or(-1)));
        Ok(list)
    }

    fn search_page(&self, query: &str, kind: &str, indexers: &[i64], offset: usize, limit: usize) -> Result<Vec<Release>> {
        let mut r = Self::agent()
            .get(&format!("{}/api/v1/search", self.url))
            .set("X-Api-Key", &self.key)
            .query("query", query)
            .query("type", kind)
            // TV (5000 and its subcategories)
            .query("categories", "5000")
            .query("limit", &limit.to_string())
            .query("offset", &offset.to_string());
        for i in indexers {
            r = r.query("indexerIds", &i.to_string());
        }
        let r = match r.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(401, _)) => bail!("Prowlarr refused the API key"),
            Err(ureq::Error::Status(code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                bail!("Prowlarr answered {code}: {}", text.chars().take(200).collect::<String>())
            }
            Err(e) => return Err(anyhow::Error::new(e)).with_context(|| format!("Prowlarr does not answer at {}", self.url)),
        };
        r.into_json().context("cannot read Prowlarr's answer")
    }

    /// An episode (or a whole season): by the show's ID and the numbers (by its name where the ID
    /// is not known), else by the season's text. Each release once.
    pub fn find_episode(&self, w: &Wanted) -> Result<Vec<Release>> {
        let mut found = Vec::new();
        let add = |list: Vec<Release>, found: &mut Vec<Release>| {
            for r in list {
                let same = |x: &Release| match (&x.info_hash, &r.info_hash) {
                    (Some(a), Some(b)) if !a.trim().is_empty() && !b.trim().is_empty() => a.eq_ignore_ascii_case(b) && x.size == r.size,
                    _ => x.title == r.title,
                };
                if !found.iter().any(same) {
                    found.push(r);
                }
            }
        };
        let mut ids = 0;
        for (q, indexers) in queries(w, &self.indexers()?) {
            let list = self.search_in(&q, "tvsearch", &indexers, None, 5)?;
            ids += list.len();
            add(list, &mut found);
        }
        // by text ("Show S01") only when the IDs found nothing (no ID, or a source that does not
        // search by them); an episode out of it as Episodist reads names ("S01 E03", "1x03"…)
        if ids == 0 {
            let season = self.search_in(&format!("{} S{:02}", w.show, w.season), "search", &[], Some(w.show), 5)?;
            match w.episode {
                None => add(season, &mut found),
                Some(episode) => add(of_episode(season, w.show, w.season, episode), &mut found),
            }
        }
        // what the source pairs with the show's ID is the show, whatever its name
        let imdb = w.imdb.and_then(|i| i.trim_start_matches("tt").parse::<i64>().ok());
        let tvdb = w.tvdb.map(|t| t as i64);
        let tvmaze = w.tvmaze.map(|t| t as i64);
        let same = |ours: Option<i64>, theirs: Option<i64>| ours.is_some_and(|o| theirs == Some(o) && o > 0);
        for r in &mut found {
            r.of_show = same(imdb, r.imdb_id) || same(tvdb, r.tvdb_id) || same(tvmaze, r.tv_maze_id);
        }
        found.sort_by_key(|x| std::cmp::Reverse(x.seeders.unwrap_or(-1)));
        Ok(found)
    }
}

/// The releases of `list` that are the episode, as Episodist reads their names.
fn of_episode(mut list: Vec<Release>, show: &str, season: u32, episode: u32) -> Vec<Release> {
    let rules = crate::parse::default_rules();
    list.retain(|r| {
        rules
            .parse_episode(&r.title, Some(season), Some(show))
            .is_some_and(|e| e.season.unwrap_or(season) == season && e.episodes.contains(&episode))
    });
    list
}

impl Prowlarr {
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_file() {
        let xml = "<Config>\n  <BindAddress>*</BindAddress>\n  <Port>9797</Port>\n  <UrlBase>/prowlarr</UrlBase>\n  <ApiKey>abc123</ApiKey>\n</Config>";
        assert_eq!(from_config(xml), Some(Prowlarr { url: "http://localhost:9797/prowlarr".into(), key: "abc123".into(), found: true }));
        let plain = "<Config><Port>9696</Port><UrlBase></UrlBase><ApiKey>k</ApiKey></Config>";
        assert_eq!(from_config(plain).unwrap().url, "http://localhost:9696");
        assert_eq!(from_config("<Config><Port>9696</Port></Config>"), None);
    }

    #[test]
    fn episode_out_of_a_season() {
        let release = |t: &str| Release { title: t.into(), size: 0, seeders: None, leechers: None, magnet_url: None, download_url: None, info_hash: None, indexer: String::new(), publish_date: None, protocol: String::new(), info_url: None, ..Default::default() };
        let list = vec![
            release("The Beverly Hillbillies - The Clampetts Meet Mrs. Drysdale S01 E04"),
            release("The Beverly Hillbillies - Getting Settled S01 E02"),
            release("The Beverly Hillbillies 1x02 Getting Settled"),
            release("The Beverly Hillbillies - Season 1 (Complete)"),
        ];
        let got: Vec<String> = of_episode(list, "The Beverly Hillbillies", 1, 2).into_iter().map(|r| r.title).collect();
        assert_eq!(got, vec!["The Beverly Hillbillies - Getting Settled S01 E02", "The Beverly Hillbillies 1x02 Getting Settled"]);
    }

    #[test]
    fn query_by_what_an_indexer_knows() {
        // (as Prowlarr's API says them)
        let indexers: Vec<Indexer> = serde_json::from_str(
            r#"[{"id":1,"enable":true,"capabilities":{"tvSearchParams":["q","season","ep","imdbId"]}},
                {"id":2,"enable":true,"capabilities":{"tvSearchParams":["q","season","ep"]}},
                {"id":3,"enable":true,"capabilities":{"tvSearchParams":["q","tvdbId","imdbId"]}},
                {"id":4,"enable":true,"capabilities":{"tvSearchParams":["q","tvdbId"]}},
                {"id":5,"enable":false,"capabilities":{"tvSearchParams":["q"]}},
                {"id":6,"enable":true}]"#,
        )
        .unwrap();
        let asked = |w: &Wanted| queries(w, &indexers).into_iter().map(|(q, i)| format!("{q} {i:?}")).collect::<Vec<_>>();
        let w = Wanted { show: "Gomorra: La Serie", imdb: Some("tt2049116"), tvdb: Some(281109), tvmaze: Some(1), season: 5, episode: None };
        assert_eq!(asked(&w), ["{ImdbId:tt2049116}{Season:05} [1, 3]", "Gomorra: La Serie{Season:05} [2, 6]", "{TvdbId:281109}{Season:05} [4]"]);
        let episode = Wanted { imdb: None, episode: Some(3), ..w };
        assert_eq!(asked(&episode), ["Gomorra: La Serie{Season:05}{Episode:03} [1, 2, 6]", "{TvdbId:281109}{Season:05}{Episode:03} [3, 4]"]);
    }
}
