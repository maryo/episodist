//! OpenSubtitles.com: subtitles in many languages, found by the show's IMDb id, season and episode,
//! and by the video's hash (subtitles uploaded for exactly that file). Its REST API needs the
//! app's key; logging in is optional (more downloads a day). As Bazarr uses it
//! (custom_libs/subliminal_patch/providers/opensubtitlescom.py, GPL).
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, anyhow, bail};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Subtitles offered for an episode.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Offer {
    pub file_id: u64,
    /// "cs", "en", "pt-BR"
    pub language: String,
    pub release: String,
    /// Uploaded for exactly this video file (its hash)
    pub hash_match: bool,
    pub hearing_impaired: bool,
    pub downloads: u64,
    /// When they were uploaded, as a number that grows with time (20160415; 0: not said)
    pub uploaded: i64,
}

pub struct OpenSubtitles {
    agent: ureq::Agent,
    key: String,
    /// The server to ask (VIP accounts get another one at login)
    host: std::sync::Mutex<String>,
    token: std::sync::Mutex<Option<String>>,
    /// To log in with before the first download (searching needs no login)
    later: std::sync::Mutex<Option<(String, String)>>,
    cache: Option<std::path::PathBuf>,
    /// Requests in the current burst and when it began (the API allows a few a second)
    pace: std::sync::Mutex<(u32, std::time::Instant)>,
}

const USER_AGENT: &str = concat!("Episodist v", env!("CARGO_PKG_VERSION"));
pub(crate) const DOWNLOAD_KEPT: std::time::Duration = std::time::Duration::from_secs(60 * 86_400);

/// The app's key for the API: built in (set when building, mixed with "episodist" so that it is
/// not readable text in the program), else from config.json.
pub fn app_key(configured: &str) -> Option<String> {
    let built = built_key();
    let key = if built.is_empty() { configured.trim().to_string() } else { built };
    (!key.is_empty()).then_some(key)
}

/// The built-in key, unmixed ("" when none).
pub fn built_key() -> String {
    let hex = option_env!("EPISODIST_OPENSUBTITLES_KEY").unwrap_or_default();
    let mask = b"episodist";
    let bytes: Vec<u8> = (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok())
        .enumerate()
        .map(|(i, b)| b ^ mask[i % mask.len()])
        .collect();
    String::from_utf8(bytes).unwrap_or_default()
}

impl OpenSubtitles {
    pub fn new(key: &str) -> Self {
        let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(30)).user_agent(USER_AGENT).build();
        OpenSubtitles {
            agent,
            key: key.to_string(),
            host: std::sync::Mutex::new("api.opensubtitles.com".into()),
            token: Default::default(),
            later: Default::default(),
            cache: crate::tvmaze::DiskCache::default_dir().map(|d| d.join("opensubtitles")),
            pace: std::sync::Mutex::new((0, std::time::Instant::now())),
        }
    }


    /// At most 5 requests a second.
    fn wait_turn(&self) {
        let mut pace = self.pace.lock().unwrap();
        if pace.0 >= 5 {
            if let Some(left) = std::time::Duration::from_secs(1).checked_sub(pace.1.elapsed()) {
                std::thread::sleep(left);
            }
            *pace = (0, std::time::Instant::now());
        }
        if pace.0 == 0 {
            pace.1 = std::time::Instant::now();
        }
        pace.0 += 1;
    }

    fn url(&self, path: &str) -> String {
        format!("https://{}/api/v1/{path}", self.host.lock().unwrap())
    }

    fn kept(&self, name: &str, kept: std::time::Duration) -> Option<Vec<u8>> {
        let p = self.cache.as_ref()?.join(name);
        let age = std::fs::metadata(&p).ok()?.modified().ok()?.elapsed().ok()?;
        (age <= kept).then(|| std::fs::read(p).ok()).flatten()
    }

    fn keep(&self, name: &str, bytes: &[u8]) {
        if let Some(dir) = &self.cache {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(name), bytes);
        }
    }

    /// Logs in (more downloads a day than without).
    pub fn login(&self, user: &str, password: &str) -> Result<()> {
        self.wait_turn();
        let r = self
            .agent
            .post(&self.url("login"))
            .set("Api-Key", &self.key)
            .set("Accept", "application/json")
            .send_json(serde_json::json!({ "username": user, "password": password }));
        let v: serde_json::Value = match r {
            Ok(r) => r.into_json().context("OpenSubtitles: cannot read the login answer")?,
            Err(ureq::Error::Status(401, _)) => bail!("OpenSubtitles: wrong name or password"),
            Err(ureq::Error::Status(403, _)) => bail!("OpenSubtitles: the app's key was refused"),
            Err(ureq::Error::Status(code, _)) => bail!("OpenSubtitles: login answered {code}"),
            Err(e) => return Err(anyhow!(e)).context("OpenSubtitles: cannot connect"),
        };
        let token = v["token"].as_str().ok_or_else(|| anyhow!("OpenSubtitles: no token in the login answer"))?;
        *self.token.lock().unwrap() = Some(token.to_string());
        if let Some(host) = v["base_url"].as_str().filter(|h| !h.is_empty()) {
            *self.host.lock().unwrap() = host.trim_start_matches("https://").trim_end_matches('/').to_string();
        }
        Ok(())
    }

    /// Logs in only before the first download (searching needs none).
    pub fn login_when_needed(&self, user: &str, password: &str) {
        *self.later.lock().unwrap() = Some((user.to_string(), password.to_string()));
    }

    /// Subtitles for an episode of the show with this IMDb id ("tt…"), in `languages` ("cs", "en"),
    /// and with the video's hash those made for exactly that file marked.
    /// Subtitles for an episode; a kept answer not older than `kept` is used.
    pub fn search(&self, imdb: &str, season: u32, episode: u32, languages: &[&str], hash: Option<&str>, kept: std::time::Duration) -> Result<Vec<Offer>> {
        let id: u64 = imdb.trim_start_matches("tt").parse().context("OpenSubtitles: a bad IMDb id")?;
        // (Portuguese and Chinese come in two kinds there)
        let mut langs: Vec<String> = languages
            .iter()
            .flat_map(|l| match l.to_lowercase().as_str() {
                "pt" => vec!["pt-br".to_string(), "pt-pt".to_string()],
                "zh" => vec!["zh-cn".to_string(), "zh-tw".to_string()],
                l => vec![l.to_string()],
            })
            .collect();
        langs.sort();
        // in alphabetical order (else the server redirects)
        let mut params: Vec<(&str, String)> = vec![
            ("ai_translated", "exclude".into()),
            ("episode_number", episode.to_string()),
            ("languages", langs.join(",")),
            ("parent_imdb_id", id.to_string()),
            ("season_number", season.to_string()),
        ];
        if let Some(h) = hash {
            params.push(("moviehash", h.to_string()));
        }
        params.sort();
        let query: String = params.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        let name = format!("search-{:016x}.json", fnv(&query));
        let body = match self.kept(&name, kept) {
            Some(b) => b,
            None => {
                self.wait_turn();
                let r = self.agent.get(&format!("{}?{query}", self.url("subtitles"))).set("Api-Key", &self.key).set("Accept", "application/json").call();
                let r = match r {
                    Ok(r) => r,
                    Err(ureq::Error::Status(403, _)) => bail!("OpenSubtitles: the app's key was refused"),
                    Err(ureq::Error::Status(429, _)) => bail!("OpenSubtitles: too many requests, try again in a moment"),
                    Err(ureq::Error::Status(code, _)) => bail!("OpenSubtitles: the search answered {code}"),
                    Err(e) => return Err(anyhow!(e)).context("OpenSubtitles: cannot connect"),
                };
                let mut b = Vec::new();
                r.into_reader().take(20 << 20).read_to_end(&mut b)?;
                self.keep(&name, &b);
                b
            }
        };
        parse_search(&body)
    }

    /// Which episodes of a season have subtitles in `languages` (as (language, episode)): searched
    /// by season, a few pages of answers at most; nothing downloaded (not counted in the day's
    /// downloads). A kept answer not older than `kept` is used.
    pub fn season_episodes(&self, imdb: &str, season: u32, languages: &[&str], kept: std::time::Duration) -> Result<Vec<(String, u32)>> {
        let id: u64 = imdb.trim_start_matches("tt").parse().context("OpenSubtitles: a bad IMDb id")?;
        let mut langs: Vec<String> = languages.iter().map(|l| l.to_lowercase()).collect();
        langs.sort();
        let mut out: Vec<(String, u32)> = Vec::new();
        for page in 1..=5 {
            // (in alphabetical order, else the server redirects)
            let query = format!("ai_translated=exclude&languages={}&page={page}&parent_imdb_id={id}&season_number={season}", langs.join(","));
            let name = format!("season-{:016x}.json", fnv(&query));
            let body = match self.kept(&name, kept) {
                Some(b) => b,
                None => {
                    self.wait_turn();
                    let r = self.agent.get(&format!("{}?{query}", self.url("subtitles"))).set("Api-Key", &self.key).set("Accept", "application/json").call();
                    let r = match r {
                        Ok(r) => r,
                        Err(ureq::Error::Status(429, _)) => bail!("OpenSubtitles: too many requests, try again in a moment"),
                        Err(ureq::Error::Status(code, _)) => bail!("OpenSubtitles: the search answered {code}"),
                        Err(e) => return Err(anyhow!(e)).context("OpenSubtitles: cannot connect"),
                    };
                    let mut b = Vec::new();
                    r.into_reader().take(20 << 20).read_to_end(&mut b)?;
                    self.keep(&name, &b);
                    b
                }
            };
            let v: serde_json::Value = serde_json::from_slice(&body).context("OpenSubtitles: cannot read the search answer")?;
            for item in v["data"].as_array().into_iter().flatten() {
                let a = &item["attributes"];
                if a["machine_translated"].as_bool() == Some(true) || a["ai_translated"].as_bool() == Some(true) {
                    continue;
                }
                let language = a["language"].as_str().unwrap_or_default().split('-').next().unwrap_or_default().to_lowercase();
                if let Some(e) = a["feature_details"]["episode_number"].as_u64() {
                    out.push((language, e as u32));
                }
            }
            if v["total_pages"].as_u64().is_none_or(|t| t <= page) {
                break;
            }
        }
        Ok(out)
    }

    /// The IMDb id ("tt2384811") of the show a video file belongs to, as known from subtitles
    /// uploaded for exactly this file (its hash); None: none were. One search (kept a month),
    /// no download.
    pub fn show_of_file(&self, video: &Path) -> Result<Option<String>> {
        let h = hash(video)?;
        let query = format!("moviehash={h}");
        let name = format!("file-{:016x}.json", fnv(&query));
        let body = match self.kept(&name, std::time::Duration::from_secs(30 * 86_400)) {
            Some(b) => b,
            None => {
                self.wait_turn();
                let r = self.agent.get(&format!("{}?{query}", self.url("subtitles"))).set("Api-Key", &self.key).set("Accept", "application/json").call();
                let r = match r {
                    Ok(r) => r,
                    Err(ureq::Error::Status(code, _)) => bail!("OpenSubtitles: the search answered {code}"),
                    Err(e) => return Err(anyhow!(e)).context("OpenSubtitles: cannot connect"),
                };
                let mut b = Vec::new();
                r.into_reader().take(20 << 20).read_to_end(&mut b)?;
                self.keep(&name, &b);
                b
            }
        };
        Ok(parse_show_of_file(&body))
    }

    /// Downloads subtitles (as SRT). Without logging in the API allows a few a day.
    pub fn download(&self, file_id: u64) -> Result<Vec<u8>> {
        let name = format!("download-{file_id}");
        if let Some(b) = self.kept(&name, DOWNLOAD_KEPT) {
            return Ok(b);
        }
        let pending = self.later.lock().unwrap().take();
        if let Some((user, password)) = pending {
            self.login(&user, &password)?;
        }
        self.wait_turn();
        let mut req = self.agent.post(&self.url("download")).set("Api-Key", &self.key).set("Accept", "application/json");
        if let Some(t) = self.token.lock().unwrap().clone() {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let v: serde_json::Value = match req.send_json(serde_json::json!({ "file_id": file_id, "sub_format": "srt" })) {
            Ok(r) => r.into_json().context("OpenSubtitles: cannot read the download answer")?,
            Err(ureq::Error::Status(406, r)) => {
                let v: serde_json::Value = r.into_json().unwrap_or_default();
                let reset = v["reset_time"].as_str().unwrap_or_default().to_string();
                bail!("OpenSubtitles: no downloads left today{}", if reset.is_empty() { String::new() } else { format!(" (again in {reset})") });
            }
            Err(ureq::Error::Status(401, _)) => bail!("OpenSubtitles: log in to download"),
            Err(ureq::Error::Status(code, _)) => bail!("OpenSubtitles: download answered {code}"),
            Err(e) => return Err(anyhow!(e)).context("OpenSubtitles: cannot connect"),
        };
        let link = v["link"].as_str().ok_or_else(|| anyhow!("OpenSubtitles: no link in the download answer"))?;
        self.wait_turn();
        let mut b = Vec::new();
        self.agent.get(link).call().map_err(|e| anyhow!(e)).context("OpenSubtitles: cannot download")?.into_reader().take(20 << 20).read_to_end(&mut b)?;
        if b.is_empty() {
            bail!("OpenSubtitles: the download was empty");
        }
        self.keep(&name, &b);
        Ok(b)
    }
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// The search's answer: data[].attributes with language, release, files[0].file_id …; machine
/// or AI translations left out.
/// The show's IMDb id from a search by hash: of the subtitles made for exactly that file (the
/// episode's show, else the item itself), when they all say the same.
fn parse_show_of_file(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let mut ids: Vec<u64> = v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| &i["attributes"])
        .filter(|a| a["moviehash_match"].as_bool() == Some(true))
        .filter_map(|a| a["feature_details"]["parent_imdb_id"].as_u64().or(a["feature_details"]["imdb_id"].as_u64()))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    match ids.as_slice() {
        [one] => Some(format!("tt{one:07}")),
        _ => None,
    }
}

fn parse_search(body: &[u8]) -> Result<Vec<Offer>> {
    let v: serde_json::Value = serde_json::from_slice(body).context("OpenSubtitles: cannot read the search answer")?;
    let mut out = Vec::new();
    for item in v["data"].as_array().into_iter().flatten() {
        let a = &item["attributes"];
        if a["machine_translated"].as_bool() == Some(true) || a["ai_translated"].as_bool() == Some(true) {
            continue;
        }
        let Some(file_id) = a["files"].get(0).and_then(|f| f["file_id"].as_u64()) else { continue };
        out.push(Offer {
            file_id,
            // "pt-BR" → "pt" (as wanted)
            language: a["language"].as_str().unwrap_or_default().split('-').next().unwrap_or_default().to_lowercase(),
            release: a["release"].as_str().unwrap_or_default().to_string(),
            hash_match: a["moviehash_match"].as_bool().unwrap_or(false),
            hearing_impaired: a["hearing_impaired"].as_bool().unwrap_or(false),
            downloads: a["download_count"].as_u64().unwrap_or(0),
            // "2016-04-15T12:34:56Z" → 20160415
            uploaded: a["upload_date"].as_str().unwrap_or_default().chars().take(10).filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0),
        });
    }
    Ok(out)
}

/// The OpenSubtitles hash of a video: its size plus the sum of its first and last 64 KB as
/// 64-bit little-endian numbers (wrapping), 16 hex digits.
pub fn hash(path: &Path) -> Result<String> {
    const CHUNK: u64 = 64 * 1024;
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    if size < CHUNK * 2 {
        bail!("the video is too small to hash");
    }
    let mut sum = size;
    let mut buf = vec![0u8; CHUNK as usize];
    for at in [0, size - CHUNK] {
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut buf)?;
        for w in buf.as_chunks::<8>().0 {
            sum = sum.wrapping_add(u64::from_le_bytes(*w));
        }
    }
    Ok(format!("{sum:016x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_like_opensubtitles() {
        // 128 KB + 8 of zeros but for a few bytes: size + those bytes as LE numbers
        let dir = std::env::temp_dir().join(format!("episodist-oshash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("v.mkv");
        let mut b = vec![0u8; 131_080];
        b[0] = 1; // first chunk: +1
        let n = b.len();
        b[n - 8] = 2; // last chunk's last word: +2
        std::fs::write(&p, &b).unwrap();
        assert_eq!(hash(&p).unwrap(), format!("{:016x}", 131_080u64 + 1 + 2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_answer() {
        let body = br#"{"data":[
            {"attributes":{"language":"cs","release":"Nocturne.S01E05.1080p.WEB.H264-CAKES","moviehash_match":true,"hearing_impaired":false,"download_count":12,"files":[{"file_id":111}]}},
            {"attributes":{"language":"en","release":"x","machine_translated":true,"files":[{"file_id":222}]}},
            {"attributes":{"language":"en","release":"y","files":[]}}
        ]}"#;
        let o = parse_search(body).unwrap();
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].file_id, o[0].language.as_str(), o[0].hash_match), (111, "cs", true));
    }
}
