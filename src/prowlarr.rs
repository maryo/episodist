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
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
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
    /// The qualities wanted ("1080p"): asked for by name when a season's search comes back full
    /// (a source that gives 50 at most leaves out the rest)
    pub qualities: &'a [String],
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

/// The queries for Prowlarr's search API: the name, then an ID and the numbers as Prowlarr reads
/// them out of it ("Supacell{ImdbId:tt…}{Season:01}{Episode:03}"): by the IMDb ID when there is
/// one, else by TVDB's, else TVmaze's (one ID a query: an indexer that does not know one of the
/// IDs asked finds nothing at all, even by another it knows); the name alone when none is known.
pub fn queries(w: &Wanted) -> Vec<String> {
    let mut numbers = format!("{{Season:{:02}}}", w.season);
    if let Some(e) = w.episode {
        numbers.push_str(&format!("{{Episode:{e:02}}}"));
    }
    let id = match (w.imdb.filter(|i| i.starts_with("tt")), w.tvdb, w.tvmaze) {
        (Some(i), _, _) => format!("{{ImdbId:{i}}}"),
        (None, Some(t), _) => format!("{{TvdbId:{t}}}"),
        (None, None, Some(t)) => format!("{{TvMazeId:{t}}}"),
        _ => String::new(),
    };
    vec![format!("{}{id}{numbers}", w.show)]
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

    /// How many of its indexers (the sources it searches) are on.
    pub fn indexers(&self) -> Result<usize> {
        #[derive(serde::Deserialize)]
        struct Indexer {
            enable: bool,
        }
        let list: Vec<Indexer> = match Self::agent().get(&format!("{}/api/v1/indexer", self.url)).set("X-Api-Key", &self.key).call() {
            Ok(r) => r.into_json()?,
            Err(ureq::Error::Status(401, _)) => bail!("Prowlarr refused the API key"),
            Err(ureq::Error::Status(code, _)) => bail!("Prowlarr answered {code}"),
            Err(e) => return Err(anyhow::Error::new(e)).with_context(|| format!("Prowlarr does not answer at {}", self.url)),
        };
        Ok(list.iter().filter(|i| i.enable).count())
    }

    /// Searches all of Prowlarr's indexers: `kind` "tvsearch" (with `query`'s IDs and numbers)
    /// or "search" (text). Torrents only (Usenet results left out), most seeders first.
    pub fn search(&self, query: &str, kind: &str) -> Result<Vec<Release>> {
        Ok(self.search_cut(query, kind, None)?.0)
    }

    /// Page after page while they come full, a few at most, and whether the pages ran out before
    /// the releases did (a source that sorts by seeders: a page that ends with no seeders ends the
    /// search, what comes after is of no use); with `show`, so does a page with no release of it
    /// (a text search finds other shows too)
    fn search_cut(&self, query: &str, kind: &str, show: Option<&str>) -> Result<(Vec<Release>, bool)> {
        let show = show.map(crate::naming::norm);
        let of_show = |r: &Release| show.as_ref().is_none_or(|s| crate::naming::norm(&r.title).starts_with(s.as_str()));
        const PAGE: usize = 100;
        const PAGES: usize = 5;
        let mut list: Vec<Release> = Vec::new();
        let mut cut = false;
        for page in 0..PAGES {
            let got = self.search_page(query, kind, page * PAGE, PAGE)?;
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
            cut = page + 1 == PAGES;
        }
        list.retain(|x| x.protocol.is_empty() || x.protocol == "torrent");
        list.sort_by_key(|x| std::cmp::Reverse(x.seeders.unwrap_or(-1)));
        Ok((list, cut))
    }

    fn search_page(&self, query: &str, kind: &str, offset: usize, limit: usize) -> Result<Vec<Release>> {
        let r = Self::agent()
            .get(&format!("{}/api/v1/search", self.url))
            .set("X-Api-Key", &self.key)
            .query("query", query)
            .query("type", kind)
            // TV (5000 and its subcategories)
            .query("categories", "5000")
            .query("limit", &limit.to_string())
            .query("offset", &offset.to_string())
            .call();
        let r = match r {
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

    /// An episode (or a whole season): by name with IDs and numbers, and by text as well
    /// ("Show S01E03", "Show S01"), both always (an indexer that half ignores the numbers finds
    /// one release by them and many by text); for an episode also the whole season's text search,
    /// of which the releases that are the episode, as Episodist reads names (sites write
    /// "S01 E03", "1x03", "Season 1 Episode 3"…). Each release once.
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
        for q in queries(w) {
            add(self.search(&q, "tvsearch")?, &mut found);
        }
        match w.episode {
            None => {
                // both ways sites write a season ("Show S04", "Show Season 4"): a source may answer
                // only one of them
                let short = format!("{} S{:02}", w.show, w.season);
                let long = format!("{} Season {}", w.show, w.season);
                for name in [&short, &long] {
                    let (text, cut) = self.search_cut(name, "search", Some(w.show))?;
                    // more than the pages hold, or as many as a source that does not page gives
                    // at most (50): what is left out is asked for more closely, by quality
                    // ("Show S04 1080p")
                    let full = cut || text.len() == 50;
                    add(text, &mut found);
                    if full {
                        for q in w.qualities.iter().filter(|q| q.as_str() != "?") {
                            add(self.search_cut(&format!("{name} {q}"), "search", Some(w.show))?.0, &mut found);
                        }
                    }
                }
            }
            Some(episode) => {
                add(self.search_cut(&format!("{} S{:02}E{episode:02}", w.show, w.season), "search", Some(w.show))?.0, &mut found);
                let season = self.search_cut(&format!("{} S{:02}", w.show, w.season), "search", Some(w.show))?.0;
                add(of_episode(season, w.show, w.season, episode), &mut found);
            }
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
        let release = |t: &str| Release { title: t.into(), size: 0, seeders: None, leechers: None, magnet_url: None, download_url: None, info_hash: None, indexer: String::new(), publish_date: None, protocol: String::new(), info_url: None };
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
    fn query_with_ids() {
        let w = Wanted { show: "Supacell", imdb: Some("tt14966898"), tvdb: Some(372151), tvmaze: Some(60521), season: 1, episode: Some(3), qualities: &[] };
        assert_eq!(queries(&w), ["Supacell{ImdbId:tt14966898}{Season:01}{Episode:03}"]);
        let no_imdb = Wanted { imdb: None, ..w };
        assert_eq!(queries(&no_imdb), ["Supacell{TvdbId:372151}{Season:01}{Episode:03}"]);
        let season = Wanted { show: "Supacell", imdb: None, tvdb: None, tvmaze: None, season: 2, episode: None, qualities: &[] };
        assert_eq!(queries(&season), ["Supacell{Season:02}"]);
    }
}
