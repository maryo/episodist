//! Finding subtitles for an episode and picking the ones that fit the video best: by the release
//! they were made for (its name against the video's), then, with the video's own subtitles to
//! compare with, by how well their timing fits.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::sync::{Fit, Reference, Subtitles, align};
use crate::titulky::{Entry, File, Language};
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

/// Words of a name: "Nocturne.S01E05.1080p.WEB.h264-CAKES" → nocturne s01e05 1080p web h264 cakes
fn words(name: &str) -> Vec<String> {
    name.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// How much the release a subtitle was made for is like the video's: the release group counts
/// most, then resolution and source, then anything else they share.
pub fn release_score(release: &str, video: &str) -> i32 {
    let (r, v) = (words(release), words(video));
    if r.is_empty() {
        return 0;
    }
    // the group, read as releases' names are ("…h264-CAKES", a known one, "x264 KILLERS eztv mkv")
    let group = |name: &str| crate::release::read(name).group.map(|g| g.to_lowercase());
    let mut score = 0;
    if let (Some(a), Some(b)) = (group(release), group(video))
        && a == b
    {
        score += 10;
    }
    for w in &r {
        if v.contains(w) {
            score += if crate::naming::RELEASE_WORDS.contains(&w.as_str()) { 2 } else { 1 };
        }
    }
    score
}

/// One downloaded candidate and how it fits.
pub struct Tried {
    pub entry: Candidate,
    pub file: File,
    /// How it fits the video (None: nothing to compare with)
    pub fit: Option<Fit>,
    /// Share of its time over the video's own subtitles after aligning (0..1)
    pub overlap: f64,
    /// The shift most of its lines need (ms)
    pub shift: i64,
    /// With its timing fixed (when it needs fixing)
    pub fixed: Option<Vec<u8>>,
}

/// What came of looking for subtitles for a video.
pub struct Found {
    /// The best ones (None: nothing usable)
    pub best: Option<Tried>,
    /// How many the site has for the episode
    pub offered: usize,
}

/// Where subtitles come from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// titulky.com: its id
    Titulky(String),
    /// OpenSubtitles.com: its file id
    OpenSubtitles(u64),
}

impl Source {
    pub fn site(&self) -> &'static str {
        match self {
            Source::Titulky(_) => "titulky.com",
            Source::OpenSubtitles(_) => "OpenSubtitles",
        }
    }
}

/// Subtitles offered for an episode, from either site.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub source: Source,
    /// What they were made for (may be empty)
    pub release: String,
    /// Checked by the site's people (titulky.com)
    pub approved: bool,
    /// Uploaded for exactly this video file (OpenSubtitles knows by the file's hash)
    pub hash_match: bool,
    /// Downloaded by others (OpenSubtitles)
    pub downloads: u64,
    /// How new they are, as a number that grows with time (titulky.com: their number;
    /// OpenSubtitles: their upload date): newer ones often fix what older got wrong
    pub newer: i64,
}

/// titulky.com's subtitles of the episode in `language`.
pub fn from_titulky(entries: &[Entry], episode: u32, language: Language) -> Vec<Candidate> {
    entries
        .iter()
        .filter(|e| e.episode == episode && e.language == language)
        .map(|e| Candidate { source: Source::Titulky(e.id.clone()), release: e.release.clone(), approved: e.approved, hash_match: false, downloads: 0, newer: e.id.parse().unwrap_or(0) })
        .collect()
}

/// OpenSubtitles' subtitles in `language` ("cs", "en"); those for the hard of hearing after the rest.
pub fn from_opensubtitles(offers: &[crate::opensubtitles::Offer], language: &str) -> Vec<Candidate> {
    offers
        .iter()
        .filter(|o| o.language.eq_ignore_ascii_case(language))
        .map(|o| Candidate {
            source: Source::OpenSubtitles(o.file_id),
            release: o.release.clone(),
            approved: !o.hearing_impaired,
            hash_match: o.hash_match,
            downloads: o.downloads,
            newer: o.uploaded,
        })
        .collect()
}

/// Best first: made for exactly this file, then the release most like the video's, then
/// approved, then newer (fixing older ones), then downloaded most.
pub fn rank(list: &mut [Candidate], video_name: &str) {
    list.sort_by_key(|c| std::cmp::Reverse((c.hash_match, release_score(&c.release, video_name), c.approved, c.newer, c.downloads)));
}

/// The episode's titulky.com subtitles in `language`, best first (kept for the command line).
pub fn candidates(entries: &[Entry], episode: u32, language: Language, video_name: &str) -> Vec<Candidate> {
    let mut list = from_titulky(entries, episode, language);
    rank(&mut list, video_name);
    list
}

/// Subtitles made for `release` first (the one that fitted another episode of the season: a
/// season is mostly one release); made for exactly this file stays first.
pub fn prefer(list: &mut [Candidate], release: &str) {
    if !release.is_empty() {
        list.sort_by_key(|c| (!c.hash_match, !c.release.eq_ignore_ascii_case(release)));
    }
}

/// The name a video was released under: its first name (before Episodist renamed it) or its own.
pub fn released_as(video: &Path) -> String {
    crate::origins::original(video).unwrap_or_else(|| video.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

/// Downloads up to `tries` of the candidates and picks the one that fits best: with something to
/// compare with, the best fitting (fitting as it is before needing a fix, then the overlap after
/// aligning; "not sure" never wins); without, the first (best by release).
pub fn pick(
    download: &dyn Fn(&Candidate) -> Result<File>,
    list: &[Candidate],
    reference: Option<&Reference>,
    tolerance: i64,
    tries: usize,
) -> Result<Option<Tried>> {
    let mut tried: Vec<Tried> = Vec::new();
    let mut failed = None;
    for entry in list.iter().take(tries) {
        let file = match download(entry) {
            Ok(f) => f,
            // one site failing (its daily limit) need not stop the others
            Err(e) => {
                failed.get_or_insert(e);
                continue;
            }
        };
        let (fit, overlap, shift, fixed) = match reference {
            Some(r) => match subtitles_of(&file) {
                // (a reference of far fewer lines tells nothing: not checked)
                Some(subs) if r.covers(&subs) => {
                    let s = align(&subs, r, tolerance);
                    let fixed = matches!(s.fit, Fit::Off { .. }).then(|| s.fixed(&subs));
                    (Some(s.fit.clone()), s.after, s.shift, fixed)
                }
                _ => (None, 0.0, 0, None),
            },
            None => (None, 0.0, 0, None),
        };
        let fine = matches!(fit, Some(Fit::Fine));
        let unchecked = fit.is_none();
        tried.push(Tried { entry: entry.clone(), file, fit, overlap, shift, fixed });
        // fits as it is, or cannot be checked: no need to download more
        if fine || unchecked {
            break;
        }
    }
    if tried.is_empty()
        && let Some(e) = failed
    {
        return Err(e);
    }
    // fitting first; of those to fix, the one needing the least: no frame rate change, fewest
    // parts, smallest shift (the share over the video's subtitles only then: a version shifted
    // in two parts can cover a little more and yet be the worse one)
    let overlap = |t: &Tried| (t.overlap * 1000.0) as i64;
    let rank = |t: &Tried| match &t.fit {
        Some(Fit::Fine) => (2, 0, 0, 0, overlap(t)),
        Some(Fit::Off { shift, parts, speed }) => (1, i64::from(speed.is_none()), -(*parts as i64), -shift.abs(), overlap(t)),
        Some(Fit::Unsure) => (-1, 0, 0, 0, 0),
        None => (0, 0, 0, 0, 0),
    };
    tried.sort_by_key(|t| std::cmp::Reverse(rank(t)));
    Ok(tried.into_iter().find(|t| !matches!(t.fit, Some(Fit::Unsure))))
}

/// How long the sites' lists and searches are used before asking again, by how long ago the
/// episode aired: new ones get subtitles soon, old ones hardly ever (unknown: 12 hours).
pub fn lists_kept(airdate: Option<&str>) -> std::time::Duration {
    let hours = |h: u64| std::time::Duration::from_secs(h * 3600);
    match airdate.filter(|d| d.len() == 10) {
        Some(d) if d >= crate::plan::days_ago(7).as_str() => std::time::Duration::from_secs(30 * 60),
        Some(d) if d >= crate::plan::days_ago(60).as_str() => hours(12),
        Some(_) => hours(7 * 24),
        None => hours(12),
    }
}

/// Looking again by hand: lists and searches younger than this are still used (the sites are
/// spared impatient clicking). One show's ⟳, and the whole window (F5).
pub const LOOK_AGAIN_SHOW: std::time::Duration = std::time::Duration::from_secs(10 * 60);
pub const LOOK_AGAIN_ALL: std::time::Duration = std::time::Duration::from_secs(3600);

/// Removes the sites' kept files that are no longer used: lists and searches older than the
/// longest they are kept, downloads older than theirs. Once a run (asks no site).
pub fn clean_cache() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(base) = crate::tvmaze::DiskCache::default_dir() else { return };
        for (dir, list_prefix, list_kept) in [
            ("titulky", "season-", lists_kept(Some("0000-00-00"))),
            ("opensubtitles", "search-", lists_kept(Some("0000-00-00"))),
        ] {
            let download_kept = crate::titulky::DOWNLOAD_KEPT.max(crate::opensubtitles::DOWNLOAD_KEPT);
            let Ok(entries) = std::fs::read_dir(base.join(dir)) else { continue };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let kept = if name.starts_with(list_prefix) { list_kept } else { download_kept };
                let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age > kept);
                if old && e.path().is_file() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    });
}

/// The sites set up: titulky.com with its login kept, OpenSubtitles with the app's key (and its
/// login, if kept). Logging in waits for the first request that needs it.
pub fn set_up(opensubtitles_key: &str) -> Sites {
    clean_cache();
    let titulky = crate::secrets::load("titulky.com").ok().flatten().map(|(user, password)| {
        let site = crate::titulky::Titulky::new();
        site.login_when_needed(&user, &password);
        site
    });
    let opensubtitles = crate::opensubtitles::app_key(opensubtitles_key).map(|key| {
        let site = crate::opensubtitles::OpenSubtitles::new(&key);
        if let Some((user, password)) = crate::secrets::load("opensubtitles.com").ok().flatten() {
            site.login_when_needed(&user, &password);
        }
        site
    });
    Sites { titulky, opensubtitles }
}

/// The sites to look on (those set up: logged in to titulky.com, OpenSubtitles' key).
#[derive(Default)]
pub struct Sites {
    pub titulky: Option<crate::titulky::Titulky>,
    pub opensubtitles: Option<crate::opensubtitles::OpenSubtitles>,
}

/// What a search found for an episode in one language.
pub struct Search {
    pub best: Option<Tried>,
    /// How many were offered, on all sites
    pub offered: usize,
    /// Problems with a site (it was down, its daily limit…), when nothing was found
    pub problem: Option<String>,
}

/// What is kept between the episodes of one search: seasons' lists, OpenSubtitles' answers per
/// episode, the release that fitted per season.
#[derive(Default)]
pub struct Memo {
    seasons: std::collections::HashMap<(String, u32), std::result::Result<Vec<Entry>, String>>,
    offers: std::collections::HashMap<PathBuf, std::result::Result<Vec<crate::opensubtitles::Offer>, String>>,
    fitted: std::collections::HashMap<(String, u32), String>,
}

impl Sites {
    pub fn download(&self, c: &Candidate) -> Result<File> {
        match &c.source {
            Source::Titulky(id) => {
                let site = self.titulky.as_ref().ok_or_else(|| anyhow::anyhow!("titulky.com is not set up"))?;
                site.download(id)?.into_iter().next().ok_or_else(|| anyhow::anyhow!("titulky.com: no subtitles in the download"))
            }
            Source::OpenSubtitles(id) => {
                let site = self.opensubtitles.as_ref().ok_or_else(|| anyhow::anyhow!("OpenSubtitles is not set up"))?;
                Ok(File { name: format!("{id}.srt"), bytes: site.download(*id)? })
            }
        }
    }

    /// Subtitles in `language` ("cs", "sk", "en") for a video's episode: on every site set up
    /// (titulky.com has Czech and Slovak), the best of them by `pick`. `kept`: how old the sites'
    /// kept lists may be, the season's (titulky.com lists a season) and the episode's.
    #[allow(clippy::too_many_arguments)]
    pub fn find(
        &self,
        memo: &mut Memo,
        video: &Path,
        imdb: &str,
        season: u32,
        episode: u32,
        language: &str,
        languages: &[&str],
        reference: Option<&Reference>,
        tolerance: i64,
        kept: (std::time::Duration, std::time::Duration),
    ) -> Search {
        // titulky.com first for Czech and Slovak (the better source for them), OpenSubtitles after
        let mut first: Vec<Candidate> = Vec::new();
        let mut list: Vec<Candidate> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        if let Some(site) = &self.titulky
            && let Some(lang) = match language {
                "cs" => Some(Language::Czech),
                "sk" => Some(Language::Slovak),
                _ => None,
            }
        {
            let entries = memo.seasons.entry((imdb.to_string(), season)).or_insert_with(|| site.season(imdb, season, kept.0).map_err(|e| format!("{e:#}")));
            match entries {
                Ok(e) => first.extend(from_titulky(e, episode, lang)),
                Err(e) => problems.push(e.clone()),
            }
        }
        if let Some(site) = &self.opensubtitles {
            let offers = memo.offers.entry(video.to_path_buf()).or_insert_with(|| {
                let hash = crate::opensubtitles::hash(video).ok();
                site.search(imdb, season, episode, languages, hash.as_deref(), kept.1).map_err(|e| format!("{e:#}"))
            });
            match offers {
                Ok(o) => list.extend(from_opensubtitles(o, language)),
                Err(e) => problems.push(e.clone()),
            }
        }
        let offered = first.len() + list.len();
        let name = released_as(video);
        let fitted = memo.fitted.get(&(imdb.to_string(), season)).cloned();
        let download = |c: &Candidate| self.download(c);
        // titulky.com's that fit; else OpenSubtitles' that fit; else titulky.com's with fixed
        // timing (or not checked: nothing to compare with), else OpenSubtitles'
        let best_of = |list: Vec<Candidate>, problems: &mut Vec<String>| -> Option<Tried> {
            if list.is_empty() {
                return None;
            }
            let mut list = list;
            rank(&mut list, &name);
            if let Some(r) = &fitted {
                prefer(&mut list, r);
            }
            match pick(&download, &list, reference, tolerance, 3) {
                Ok(b) => b,
                Err(e) => {
                    problems.push(format!("{e:#}"));
                    None
                }
            }
        };
        let fits = |t: &Option<Tried>| matches!(t.as_ref().and_then(|t| t.fit.as_ref()), Some(Fit::Fine));
        let preferred = best_of(first, &mut problems);
        let best = if fits(&preferred) {
            preferred
        } else {
            let other = best_of(list, &mut problems);
            if fits(&other) || preferred.is_none() { other } else { preferred }
        };
        if let Some(t) = &best
            && matches!(t.fit, Some(Fit::Fine))
        {
            memo.fitted.insert((imdb.to_string(), season), t.entry.release.clone());
        }
        let problem = if best.is_none() && !problems.is_empty() { Some(problems.join("; ")) } else { None };
        Search { best, offered, problem }
    }
}

/// A downloaded file read as subtitles (to check its timing).
fn subtitles_of(file: &File) -> Option<Subtitles> {
    let ext = file.name.rsplit_once('.').map_or("srt", |(_, e)| e).to_lowercase();
    let tmp = std::env::temp_dir().join(format!("episodist-{}-{}.{ext}", std::process::id(), rand_name(&file.bytes)));
    std::fs::write(&tmp, &file.bytes).ok()?;
    let subs = Subtitles::read(&tmp).ok();
    let _ = std::fs::remove_file(&tmp);
    subs
}

fn rand_name(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for x in b.iter().take(4096) {
        h = (h ^ u64::from(*x)).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Where downloaded subtitles go: next to the video, named like it with the language code
/// ("05 - Solitude.cs.srt"). None when such a file is there already.
pub fn target(video: &Path, language: &str, file: &File) -> Option<PathBuf> {
    let ext = file.name.rsplit_once('.').map_or("srt", |(_, e)| e).to_lowercase();
    let stem = video.file_stem()?.to_string_lossy().into_owned();
    let p = video.with_file_name(format!("{stem}.{language}.{ext}"));
    (!p.exists()).then_some(p)
}

/// Does the video have subtitles in `language` next to it already ("X.cs.srt", or "X.srt")?
/// The most wanted of the languages `present` (`wanted` in order, most first); none wanted: the
/// first one there.
pub fn best_language(present: &[String], wanted: &[String]) -> Option<String> {
    wanted.iter().find(|w| present.contains(w)).cloned().or_else(|| present.first().cloned())
}

/// A subtitle file named without a language code given its code ("06 - Title.srt" in English →
/// "06 - Title.en.srt"; that taken: numbered): it makes room for subtitles in a language wanted
/// more. Its language must be known and other than `for_language`; else it stays.
pub fn give_code(path: &Path, for_language: &str) -> Option<PathBuf> {
    let l = subtitle_language(path)?;
    if l == for_language {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let ext = path.extension()?.to_string_lossy().into_owned();
    let to = crate::fsops::free_name(&path.with_file_name(format!("{stem}.{l}.{ext}")));
    std::fs::rename(path, &to).ok()?;
    // a VobSub's pictures go with their index
    if ext.eq_ignore_ascii_case("idx") {
        let sub = path.with_extension("sub");
        if sub.is_file() {
            let _ = std::fs::rename(&sub, to.with_extension("sub"));
        }
    }
    Some(to)
}

static PICTURES_BESIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Subtitles in pictures (VobSub, PGS) as any subtitles, beside the episode (the setting
/// `pictures_beside`); else into "Subs", for the timing only.
pub fn set_pictures_beside(on: bool) {
    PICTURES_BESIDE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn pictures_beside() -> bool {
    PICTURES_BESIDE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Subtitles in pictures to be kept apart ("Subs"; not counted as subtitles to watch).
pub fn picture_apart(path: &Path) -> bool {
    !pictures_beside() && crate::plan::is_picture_subtitle(path)
}

pub fn has_subtitles(video: &Path, language: &str) -> bool {
    let Some(stem) = video.file_stem().map(|s| s.to_string_lossy().into_owned()) else { return false };
    let Some(dir) = video.parent() else { return false };
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        crate::plan::media_kind(&e.path()) == Some(crate::plan::MediaKind::Subtitle)
            // pictures (VobSub, PGS) do not count: many players and TVs cannot show them (unless
            // set to be kept beside, as any)
            && !picture_apart(&e.path())
            && name.starts_with(&format!("{stem}."))
            // in no language that can be told: taken for any
            && subtitle_language(&e.path()).is_none_or(|l| l == language)
    })
}

/// "cz", "czech", "cze", "cs-CZ" → "cs": a language tag in a subtitle file's name, short.
fn tag_language(tag: &str) -> Option<String> {
    let t = tag.to_lowercase();
    if !crate::naming::has_language_code(&format!("x.{t}")) {
        return None;
    }
    match t.as_str() {
        "cz" | "czech" => Some("cs".into()),
        "slovak" => Some("sk".into()),
        "english" => Some("en".into()),
        _ => crate::sync::short_language(&t),
    }
}

/// The language a subtitle file says in its name.
pub fn named_language(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let (_, tags) = crate::naming::split_subtitle_tags(&stem);
    tags.iter().find_map(|t| tag_language(t))
}

/// The language of a subtitle file: by its name, else by what it says (read once per file
/// version, then remembered for this run).
pub fn subtitle_language(path: &Path) -> Option<String> {
    if let Some(l) = named_language(path) {
        return Some(l);
    }
    type Known = std::sync::Mutex<std::collections::HashMap<PathBuf, (u64, Option<std::time::SystemTime>, Option<String>)>>;
    static KNOWN: std::sync::OnceLock<Known> = std::sync::OnceLock::new();
    let known = KNOWN.get_or_init(Default::default);
    let meta = std::fs::metadata(path).ok()?;
    let version = (meta.len(), meta.modified().ok());
    if let Some((len, time, l)) = known.lock().unwrap().get(path)
        && (*len, *time) == version
    {
        return l.clone();
    }
    let l = crate::sync::file_language(path);
    known.lock().unwrap().insert(path.to_path_buf(), (version.0, version.1, l.clone()));
    l
}

/// The video has subtitles in `language` inside (forced ones, a few lines, do not count) that
/// are enough by `inside`.
pub fn inside_has(e: &crate::sync::Embedded, language: &str, inside: crate::config::Inside) -> bool {
    use crate::config::Inside;
    inside != Inside::Never
        && e.tracks.iter().any(|t| {
            !t.forced && t.language.as_deref() == Some(language) && (t.text || inside == Inside::Enough)
        })
}

/// What an episode downloaded from a torrent asks for: its subtitles in `languages`, saved next
/// to its video while it still downloads (it plays already); `wanted`: the languages wanted, most
/// first (the most wanted one there goes without a code when `drop_code`).
pub struct ForDownload<'a> {
    pub video: &'a Path,
    pub imdb: &'a str,
    pub season: u32,
    pub episode: u32,
    pub languages: &'a [String],
    pub wanted: &'a [String],
    pub drop_code: bool,
    pub inside: crate::config::Inside,
    pub tolerance: i64,
}

/// The subtitles of a video being downloaded, found on the sites set up and saved next to it
/// (those its torrent brought, or its header says it has inside, enough: none looked for). Its
/// timing cannot be checked yet (the video is not whole): the version made for this file or its
/// release is taken. `reference`: when it is whole, what to check against (then checked, fixed).
/// The files saved, with their language.
pub fn save_for_download(sites: &Sites, memo: &mut Memo, d: &ForDownload, reference: Option<&Reference>) -> Vec<(String, PathBuf)> {
    let header = crate::sync::Embedded { reference: None, tracks: crate::sync::header_tracks(d.video) };
    let todo: Vec<&String> = d
        .languages
        .iter()
        .filter(|l| !has_subtitles(d.video, l) && !inside_has(&header, l, d.inside))
        .collect();
    let langs: Vec<&str> = todo.iter().map(|l| l.as_str()).collect();
    let mut saved = Vec::new();
    let kept = (std::time::Duration::from_secs(1800), std::time::Duration::from_secs(1800));
    for l in todo {
        let found = sites.find(memo, d.video, d.imdb, d.season, d.episode, l, &langs, reference, d.tolerance, kept);
        let video_name = d.video.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Some(t) = found.best else {
            crate::log(&format!("subtitles: {video_name} [{l}]: none found"));
            continue;
        };
        let timing = match (&t.fit, reference.is_some()) {
            (_, false) => "timing not checked (nothing to compare with yet)".to_string(),
            (Some(Fit::Fine), _) => "timing fits".to_string(),
            (Some(Fit::Off { shift, .. }), _) => format!("shifted {:+.2} s, fixed", *shift as f64 / 1000.0),
            _ => "timing unsure".to_string(),
        };
        crate::log(&format!("subtitles: {video_name} [{l}]: {} ({timing})", if t.entry.release.is_empty() { "no release named" } else { t.entry.release.as_str() }));
        let bytes = t.fixed.clone().unwrap_or_else(|| t.file.bytes.clone());
        let ext = t.file.name.rsplit_once('.').map_or("srt", |(_, e)| e).to_lowercase();
        let Some(stem) = d.video.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
        // the languages the episode has now and gets: the most wanted one without a code
        let mut present: Vec<String> = subtitle_files(d.video).iter().filter_map(|p| subtitle_language(p)).collect();
        present.push(l.clone());
        let best = best_language(&present, d.wanted);
        let to = if d.drop_code && best.as_deref() == Some(l.as_str()) {
            d.video.with_file_name(format!("{stem}.{ext}"))
        } else {
            d.video.with_file_name(format!("{stem}.{l}.{ext}"))
        };
        if to.is_file() {
            let _ = give_code(&to, l);
        }
        let to = crate::fsops::free_name(&to);
        if std::fs::write(&to, &bytes).is_ok() {
            if reference.is_some() && matches!(t.fit, Some(Fit::Fine | Fit::Off { .. })) {
                crate::sync::remember_fit(&to, d.video, d.tolerance);
            }
            saved.push((l.clone(), to));
        }
    }
    saved
}

/// After the video is whole: the subtitles saved while it downloaded checked against it (its own
/// subtitles, or those its timing comes from); fixed when off; another version when they do not
/// fit (and one does). Those that cannot be checked stay as they are.
/// `reference`: what to check against (else the video's own, or the source set for it).
pub fn check_downloaded(sites: &Sites, d: &ForDownload, saved: &[(String, PathBuf)], reference: Option<&Reference>) {
    let found;
    let reference = match reference {
        Some(r) => r,
        None => {
            let Ok(Some(r)) = crate::sync::reference_for(d.video, None) else { return };
            found = r;
            &found
        }
    };
    let mut memo = Memo::default();
    for (l, file) in saved {
        let Ok(subs) = Subtitles::read_for(file, Some(d.video)) else { continue };
        if !reference.covers(&subs) {
            continue;
        }
        let s = align(&subs, reference, d.tolerance);
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if matches!(s.fit, Fit::Fine) {
            crate::log(&format!("subtitles: {name}: timing fits"));
            crate::sync::remember_fit(file, d.video, d.tolerance);
            continue;
        }
        // not fitting as they are: first another version that fits as it is (the one made for
        // this release, checked against the video now), else these with their timing fixed, else
        // another one fixed
        let kept = (std::time::Duration::from_secs(1800), std::time::Duration::from_secs(1800));
        let langs = [l.as_str()];
        let found = sites.find(&mut memo, d.video, d.imdb, d.season, d.episode, l, &langs, Some(reference), d.tolerance, kept);
        let off = |fit: &Fit| match fit {
            Fit::Off { shift, parts, speed } => format!("shifted {:+.2} s{}{}", *shift as f64 / 1000.0, if *parts > 1 { format!(", {parts} parts") } else { String::new() }, speed.map(|s| format!(", speed {s:.3}")).unwrap_or_default()),
            Fit::Fine => "fits".into(),
            Fit::Unsure => "unsure".into(),
        };
        let bytes = match (found.best, &s.fit) {
            (Some(t), _) if matches!(t.fit, Some(Fit::Fine)) => {
                crate::log(&format!("subtitles: {name}: {} (another version fits as it is: {})", off(&s.fit), t.entry.release));
                t.file.bytes
            }
            (_, Fit::Off { .. }) => {
                crate::log(&format!("subtitles: {name}: {}, fixed", off(&s.fit)));
                s.fixed(&subs)
            }
            (Some(t), _) if matches!(t.fit, Some(Fit::Off { .. })) => {
                crate::log(&format!("subtitles: {name}: {} (another version, {}, fixed: {})", off(&s.fit), off(t.fit.as_ref().unwrap_or(&Fit::Unsure)), t.entry.release));
                t.fixed.unwrap_or(t.file.bytes)
            }
            _ => {
                crate::log(&format!("subtitles: {name}: {}, left as they are", off(&s.fit)));
                continue;
            }
        };
        if std::fs::write(file, &bytes).is_ok() {
            crate::sync::remember_fit(file, d.video, d.tolerance);
        }
    }
}

/// The subtitle files next to a video ("X.srt", "X.cs.srt").
pub fn subtitle_files(video: &Path) -> Vec<PathBuf> {
    let Some(stem) = video.file_stem().map(|s| s.to_string_lossy().into_owned()) else { return Vec::new() };
    let Some(dir) = video.parent() else { return Vec::new() };
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| crate::plan::media_kind(p) == Some(crate::plan::MediaKind::Subtitle) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{stem}."))))
        .collect()
}

/// Which episodes of a season have subtitles in each of `languages`, on the sites set up
/// (titulky.com for Czech and Slovak, OpenSubtitles): searched, nothing downloaded.
pub fn season_coverage(sites: &Sites, imdb: &str, season: u32, languages: &[String]) -> std::collections::HashMap<String, std::collections::BTreeSet<u32>> {
    let kept = std::time::Duration::from_secs(3600);
    let mut out: std::collections::HashMap<String, std::collections::BTreeSet<u32>> = languages.iter().map(|l| (l.clone(), Default::default())).collect();
    if let Some(site) = &sites.titulky
        && languages.iter().any(|l| l == "cs" || l == "sk")
        && let Ok(entries) = site.season(imdb, season, kept)
    {
        for e in entries {
            let l = match e.language {
                Language::Czech => "cs",
                Language::Slovak => "sk",
            };
            if let Some(set) = out.get_mut(l) {
                set.insert(e.episode);
            }
        }
    }
    if let Some(site) = &sites.opensubtitles {
        let langs: Vec<&str> = languages.iter().map(String::as_str).collect();
        if let Ok(found) = site.season_episodes(imdb, season, &langs, kept) {
            for (l, e) in found {
                if let Some(set) = out.get_mut(&l) {
                    set.insert(e);
                }
            }
        }
    }
    out
}

/// Saves the picked subtitles next to the video.
pub fn save(video: &Path, language: &str, t: &Tried) -> Result<PathBuf> {
    let Some(p) = target(video, language, &t.file) else { bail!("subtitles in that language are there already") };
    std::fs::write(&p, &t.file.bytes)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases() {
        let v = "nocturne.2026.s01e06.1080p.web.h264-cakes.mkv";
        let same = release_score("Nocturne.S01E06.1080p.WEB.H264-CAKES", v);
        let other_group = release_score("Nocturne.S01E06.1080p.WEB.H264-NTb", v);
        let other = release_score("Nocturne.S01E06.2160p.ATVP.WEB-DL.DDP5.1.HEVC-FLUX", v);
        assert!(same > other_group && other_group > other, "{same} {other_group} {other}");
        assert_eq!(release_score("", v), 0);
        let e = |id: &str, release: &str, approved: bool| Entry { id: id.into(), episode: 6, release: release.into(), approved, language: Language::Czech };
        let list = candidates(&[e("1", "Nocturne.S01E06.2160p-FLUX", true), e("2", "Nocturne.S01E06.1080p.WEB.H264-CAKES", false)], 6, Language::Czech, v);
        assert_eq!(list[0].source, Source::Titulky("2".into()));
        // made for exactly this file wins over a release name
        let mut both = list.clone();
        both.push(Candidate { source: Source::OpenSubtitles(9), release: String::new(), approved: true, hash_match: true, downloads: 0, newer: 0 });
        rank(&mut both, v);
        assert_eq!(both[0].source, Source::OpenSubtitles(9));
    }

    #[test]
    fn lists_kept_by_age() {
        let h = |n: u64| std::time::Duration::from_secs(n * 3600);
        assert_eq!(lists_kept(Some(&crate::plan::days_ago(2))), std::time::Duration::from_secs(30 * 60));
        assert_eq!(lists_kept(Some(&crate::plan::days_ago(30))), h(12));
        assert_eq!(lists_kept(Some("2019-05-01")), h(7 * 24));
        assert_eq!(lists_kept(None), h(12));
        // not aired yet: as new
        assert_eq!(lists_kept(Some(&crate::plan::days_ago(-3))), std::time::Duration::from_secs(30 * 60));
    }
}

#[cfg(test)]
mod best_language_tests {
    use super::best_language;

    #[test]
    fn most_wanted_there() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(best_language(&s(&["en", "cs"]), &s(&["cs", "en"])).as_deref(), Some("cs"));
        assert_eq!(best_language(&s(&["en"]), &s(&["cs", "en"])).as_deref(), Some("en"));
        // none wanted: the first there
        assert_eq!(best_language(&s(&["de"]), &s(&["cs"])).as_deref(), Some("de"));
        assert_eq!(best_language(&[], &s(&["cs"])), None);
    }
}
