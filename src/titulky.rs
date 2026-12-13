//! titulky.com (Premium, for VIP accounts): Czech and Slovak subtitles. There is no API: the
//! site's pages are read, as Bazarr does (custom_libs/subliminal_patch/providers/titulky.py, GPL).
//! A season's page lists the subtitles of all its episodes, by the show's IMDb id.
// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, anyhow, bail};
use std::io::Read;

const SERVER: &str = "https://premium.titulky.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Language {
    Czech,
    Slovak,
}

impl Language {
    /// "cs", "sk" (for file names)
    pub fn code(self) -> &'static str {
        match self {
            Language::Czech => "cs",
            Language::Slovak => "sk",
        }
    }
}

/// Subtitles of one episode on the site.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub id: String,
    pub episode: u32,
    /// What they were made for, e.g. "Nocturne.S01E05.1080p.WEB.h264-CAKES" (may be empty)
    pub release: String,
    /// Checked by the site's people
    pub approved: bool,
    pub language: Language,
}

/// A subtitle file from a download: its name in the archive, its bytes.
pub struct File {
    pub name: String,
    pub bytes: Vec<u8>,
}

pub struct Titulky {
    agent: ureq::Agent,
    /// Requests in the current burst and when it began: at most 10, then a second's pause
    pace: std::sync::Mutex<(u32, std::time::Instant)>,
    /// Where seasons' lists and downloads are kept (None: no cache)
    cache: Option<std::path::PathBuf>,
    /// To log in with before the first request that needs it (nothing kept: no login needed)
    later: std::sync::Mutex<Option<(String, String)>>,
    /// How old a kept season's list may be (shorter when asked to look again)
    lists_kept: std::time::Duration,
}

/// A season's list is asked for again after this long (new subtitles come).
pub(crate) const SEASON_KEPT: std::time::Duration = std::time::Duration::from_secs(12 * 3600);
/// Downloads are kept this long (they do not change).
pub(crate) const DOWNLOAD_KEPT: std::time::Duration = std::time::Duration::from_secs(60 * 86_400);
/// Requests in one burst, and the pause after it.
const BURST: u32 = 10;
const PAUSE: std::time::Duration = std::time::Duration::from_secs(1);

impl Default for Titulky {
    fn default() -> Self {
        Self::new()
    }
}

/// What the site says in a redirect: ("i" information / "e" error, the message).
fn redirect_message(location: &str) -> (String, String) {
    let query = location.split_once('?').map_or("", |(_, q)| q);
    let mut kind = String::new();
    let mut msg = String::new();
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "msg_type" => kind = decode(v),
            "msg" => msg = decode(v),
            _ => {}
        }
    }
    (kind.to_lowercase(), msg)
}

/// The site also redirects by a script in an ordinary page:
/// `window.location.assign("./reload.php?url=.%2F&msg=…&msg_type=e")`.
fn script_redirect(html: &str) -> Option<String> {
    let at = html.find("window.location.assign(")?;
    let rest = &html[at + "window.location.assign(".len()..];
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let rest = &rest[1..];
    Some(rest[..rest.find(quote)?].to_string())
}

/// "%C3%A9+x" → "é x"
fn decode(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(x) => {
                        out.push(x);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Titulky {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            // the site answers by redirects that say how it went: read them, not followed blindly
            .redirects(0)
            .timeout(std::time::Duration::from_secs(30))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) episodist")
            .build();
        let cache = crate::tvmaze::DiskCache::default_dir().map(|d| d.join("titulky"));
        Titulky { agent, pace: std::sync::Mutex::new((0, std::time::Instant::now())), cache, later: Default::default(), lists_kept: SEASON_KEPT }
    }

    /// Asks again for seasons' lists older than an hour (an hour's lists are still used: the
    /// site is spared repeated asking).
    pub fn look_again(mut self) -> Self {
        self.lists_kept = crate::subtitles::LOOK_AGAIN_AFTER;
        self
    }

    /// Logs in only when the site has to be asked (what is kept needs no login).
    pub fn login_when_needed(&self, user: &str, password: &str) {
        *self.later.lock().unwrap() = Some((user.to_string(), password.to_string()));
    }

    /// Not too many requests at once: after a burst of them, a pause.
    fn wait_turn(&self) {
        let mut pace = self.pace.lock().unwrap();
        let (count, since) = *pace;
        if count >= BURST {
            if let Some(left) = PAUSE.checked_sub(since.elapsed()) {
                std::thread::sleep(left);
            }
            *pace = (0, std::time::Instant::now());
        }
        if pace.0 == 0 {
            pace.1 = std::time::Instant::now();
        }
        pace.0 += 1;
    }

    /// A kept file not older than `kept`.
    fn kept(&self, name: &str, kept: std::time::Duration) -> Option<Vec<u8>> {
        let p = self.cache.as_ref()?.join(name);
        let age = std::fs::metadata(&p).ok()?.modified().ok()?.elapsed().ok()?;
        if age > kept {
            return None;
        }
        std::fs::read(p).ok()
    }

    fn keep(&self, name: &str, bytes: &[u8]) {
        if let Some(dir) = &self.cache {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(name), bytes);
        }
    }

    /// Logs in (the session lasts while this lives). A free account is not enough.
    pub fn login(&self, user: &str, password: &str) -> Result<()> {
        self.wait_turn();
        let r = self
            .agent
            .post(SERVER)
            .set("Referer", SERVER)
            .send_form(&[("LoginName", user), ("LoginPassword", password), ("PermanentLog", "148")]);
        let r = match r {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => bail!("titulky.com: login answered {code}"),
            Err(e) => return Err(anyhow!(e)).context("titulky.com: cannot connect"),
        };
        // a redirect, or a page that redirects by a script; either says how it went
        let location = match r.header("Location") {
            Some(l) => l.to_string(),
            None => script_redirect(&r.into_string().unwrap_or_default()).unwrap_or_default(),
        };
        let (kind, msg) = redirect_message(&location);
        if kind == "i" {
            if msg.to_lowercase().contains("omezené") {
                bail!("titulky.com: the account is not VIP (Premium needs VIP)");
            }
            return Ok(());
        }
        bail!("titulky.com: login failed{}", if msg.is_empty() { String::new() } else { format!(" ({msg})") })
    }

    /// A page, following redirects unless they lead to an error message.
    fn get(&self, url: &str) -> Result<ureq::Response> {
        let pending = self.later.lock().unwrap().take();
        if let Some((user, password)) = pending {
            self.login(&user, &password)?;
        }
        let mut url = url.to_string();
        let mut referer = SERVER.to_string();
        for _ in 0..10 {
            self.wait_turn();
            let r = match self.agent.get(&url).set("Referer", &referer).call() {
                Ok(r) => r,
                Err(ureq::Error::Status(429, _)) => bail!("titulky.com: too many requests, try again in a minute"),
                Err(ureq::Error::Status(code, _)) => bail!("titulky.com: {url} answered {code}"),
                Err(e) => return Err(anyhow!(e)).context("titulky.com: cannot connect"),
            };
            if !(300..400).contains(&r.status()) {
                return Ok(r);
            }
            let location = r.header("Location").unwrap_or_default().to_string();
            let (kind, msg) = redirect_message(&location);
            if kind == "e" {
                let m = msg.to_lowercase();
                if m.contains("přihlašte") {
                    bail!("titulky.com: not logged in");
                }
                if m.contains("omezené") {
                    bail!("titulky.com: VIP has run out");
                }
                bail!("titulky.com: {msg}");
            }
            referer = url.clone();
            url = if location.starts_with("http") {
                location
            } else {
                format!("{SERVER}/{}", location.trim_start_matches("./").trim_start_matches('/'))
            };
        }
        bail!("titulky.com: too many redirects")
    }

    /// The subtitles of a season (all its episodes) of the show with this IMDb id ("tt…").
    pub fn season(&self, imdb: &str, season: u32) -> Result<Vec<Entry>> {
        let id = imdb.trim_start_matches("tt");
        let name = format!("season-{id}-{season}.json");
        if let Some(list) = self.kept(&name, self.lists_kept).and_then(|b| serde_json::from_slice(&b).ok()) {
            return Ok(list);
        }
        let url = format!("{SERVER}/?action=serial&step={season}&id={id}");
        let html = self.get(&url)?.into_string().context("titulky.com: cannot read the page")?;
        // not logged in (or no VIP): a page that sends the browser to a message
        if let Some(to) = script_redirect(&html) {
            let (kind, msg) = redirect_message(&to);
            if kind == "e" {
                let m = msg.to_lowercase();
                if m.contains("přihlašte") {
                    bail!("titulky.com: not logged in to a VIP account");
                }
                bail!("titulky.com: {msg}");
            }
        }
        let list = parse_season(&html);
        self.keep(&name, &serde_json::to_vec(&list).unwrap_or_default());
        Ok(list)
    }

    /// Downloads subtitles: the subtitle files in what came (a ZIP, or one file).
    pub fn download(&self, id: &str) -> Result<Vec<File>> {
        let name = format!("download-{id}");
        if let Some(bytes) = self.kept(&name, DOWNLOAD_KEPT) {
            return unpack(&bytes);
        }
        let r = self.get(&format!("{SERVER}/download.php?id={id}"))?;
        let mut bytes = Vec::new();
        r.into_reader().take(50 << 20).read_to_end(&mut bytes).context("titulky.com: download cut off")?;
        let files = unpack(&bytes)?;
        self.keep(&name, &bytes);
        Ok(files)
    }

}

/// The subtitle files in a download: a ZIP's subtitle files, or the file itself.
pub fn unpack(bytes: &[u8]) -> Result<Vec<File>> {
    if bytes.starts_with(b"Rar!") {
        bail!("the subtitles came as RAR, which is not supported yet");
    }
    if !bytes.starts_with(b"PK") {
        if bytes.is_empty() {
            bail!("the download was empty (the daily limit?)");
        }
        return Ok(vec![File { name: String::new(), bytes: bytes.to_vec() }]);
    }
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("cannot read the ZIP")?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        let name = f.name().to_string();
        let ext = name.rsplit('.').next().unwrap_or_default().to_lowercase();
        if f.is_file() && crate::plan::SUBTITLE_EXT.contains(&ext.as_str()) {
            let mut b = Vec::new();
            f.read_to_end(&mut b)?;
            out.push(File { name: name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string(), bytes: b });
        }
    }
    if out.is_empty() {
        bail!("no subtitles in the download (the daily limit?)");
    }
    Ok(out)
}

/// The rows of a season's page: a row with an episode number ("5.") and the subtitles' rows under
/// it (class pbl1: approved, pbl0: not yet), each with a link to its details ("…id=123").
fn parse_season(html: &str) -> Vec<Entry> {
    use scraper::{Html, Selector};
    let page = Html::parse_document(html);
    let form = Selector::parse("form.cloudForm").unwrap();
    let row = Selector::parse("div.row").unwrap();
    let h5 = Selector::parse("h5").unwrap();
    let a = Selector::parse("a").unwrap();
    let cz = Selector::parse("img[src*='flag-CZ']").unwrap();
    let sk = Selector::parse("img[src*='flag-SK']").unwrap();
    let id_re = regex::Regex::new(r"id=(\d+)").unwrap();
    let mut out = Vec::new();
    let Some(container) = page.select(&form).next() else { return out };
    let mut episode = None;
    for r in container.select(&row) {
        if let Some(n) = r.select(&h5).next() {
            episode = n.text().collect::<String>().trim().trim_end_matches('.').trim().parse::<u32>().ok().or(Some(0));
            continue;
        }
        let classes: Vec<&str> = r.value().classes().collect();
        let approved = classes.contains(&"pbl1");
        if !approved && !classes.contains(&"pbl0") {
            continue;
        }
        let (Some(link), Some(episode)) = (r.select(&a).next(), episode) else { continue };
        let href = link.value().attr("href").unwrap_or_default();
        let Some(id) = id_re.captures(href).map(|c| c[1].to_string()) else { continue };
        let mut release = link.text().collect::<String>().trim().to_string();
        if release == "???" {
            release.clear();
        }
        let language = match (r.select(&cz).next().is_some(), r.select(&sk).next().is_some()) {
            (true, false) => Language::Czech,
            (false, true) => Language::Slovak,
            _ => continue,
        };
        out.push(Entry { id, episode, release, approved, language });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn season_page() {
        // as Bazarr expects the page: a form of rows, episode numbers in h5
        let html = r#"<html><body><form class="cloudForm">
            <div class="row"><h5>1.</h5></div>
            <div class="row pbl1"><span>x</span><a href="./?action=detail&id=401">Nocturne.S01E01.1080p.WEB.H264-CAKES</a><img src="img/flag-CZ.png"></div>
            <div class="row pbl0"><a href="./?action=detail&id=402">???</a><img src="img/flag-SK.png"></div>
            <div class="row"><h5>2.</h5></div>
            <div class="row pbl1"><a href="./?action=detail&id=403">Nocturne.S01E02.2160p</a><img src="img/flag-CZ.png"></div>
        </form></body></html>"#;
        let e = parse_season(html);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0], Entry { id: "401".into(), episode: 1, release: "Nocturne.S01E01.1080p.WEB.H264-CAKES".into(), approved: true, language: Language::Czech });
        assert_eq!((e[1].episode, e[1].release.as_str(), e[1].approved, e[1].language), (1, "", false, Language::Slovak));
        assert_eq!((e[2].id.as_str(), e[2].episode), ("403", 2));
    }

    #[test]
    fn page_that_redirects() {
        let html = r#"<script>window.location.assign("./reload.php?url=.%2F&msg=P%C5%99ihla%C5%A1te%20na%20sv%C5%AFj%20pr%C3%A9miov%C3%BD%20%C3%BA%C4%8Det&msg_type=e")</script>"#;
        let (k, m) = redirect_message(&script_redirect(html).unwrap());
        assert_eq!((k.as_str(), m.as_str()), ("e", "Přihlašte na svůj prémiový účet"));
    }

    #[test]
    fn redirects() {
        let (k, m) = redirect_message("./?msg_type=e&msg=P%C5%99ihla%C5%A1te+se");
        assert_eq!((k.as_str(), m.as_str()), ("e", "Přihlašte se"));
    }

    #[test]
    fn plain_and_zipped() {
        let f = unpack(b"1\n00:00:01,000 --> 00:00:02,000\nx\n").unwrap();
        assert_eq!(f.len(), 1);
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("a/b.srt", zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut z, b"sub").unwrap();
            z.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
            z.finish().unwrap();
        }
        let f = unpack(buf.get_ref()).unwrap();
        assert_eq!((f.len(), f[0].name.as_str(), f[0].bytes.as_slice()), (1, "b.srt", &b"sub"[..]));
        assert!(unpack(b"Rar!\x1a\x07").is_err());
    }
}
