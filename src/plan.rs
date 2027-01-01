//! Collect episode files, work out their new names and rename them.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::detect::{Detection, Sibling, detect};
use crate::fsops::{self, Op};
use crate::naming::{strip_numbering, SubtitleLanguage, Vars, is_placeholder, join_titles, norm, render, split_subtitle_tags, subtitle_name};
use crate::parse::{EpisodeRef, Rules, ShowHint, parse_show_dir};
use crate::tvmaze::{Client, Episode, Show};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const VIDEO_EXT: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "mpg", "mpeg", "flv", "ogm",
];
pub const SUBTITLE_EXT: &[&str] = &["srt", "ass", "ssa", "sub", "idx", "vtt", "sup", "smi"];

/// The nearest folder above `dir` (three up at most) with videos in it, when `dir` has none:
/// subtitles in "Subs\\" or "Subs\\English\\" go next to them.
fn videos_above(dir: &Path) -> Option<PathBuf> {
    let has_videos = |d: &Path| list_dir(d).is_ok_and(|l| l.iter().any(|p| media_kind(p) == Some(MediaKind::Video)));
    if has_videos(dir) {
        return None;
    }
    dir.ancestors().skip(1).take(3).find(|d| has_videos(d)).map(Path::to_path_buf)
}

/// Subtitles made of pictures: VobSub (.idx, and its .sub: told from the text kind by its
/// first bytes) and Blu-ray's PGS (.sup).
pub fn is_picture_subtitle(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "idx" | "sup" => true,
        "sub" => {
            let mut head = [0u8; 4];
            std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && head == [0, 0, 1, 0xBA]
        }
        _ => false,
    }
}

/// How deep `collect` looks into a selected folder (show → season → files, downloads → release → files).
const MAX_DEPTH: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Subtitle,
}

pub fn media_kind(p: &Path) -> Option<MediaKind> {
    let ext = p.extension()?.to_str()?;
    if VIDEO_EXT.iter().any(|x| x.eq_ignore_ascii_case(ext)) {
        Some(MediaKind::Video)
    } else if SUBTITLE_EXT.iter().any(|x| x.eq_ignore_ascii_case(ext)) {
        Some(MediaKind::Subtitle)
    } else {
        None
    }
}

/// Files of one show in one folder.
pub struct Group {
    pub dir: PathBuf,
    pub hint: ShowHint,
    /// Where the show name came from ("folder", "file name", "release folder")
    pub hint_source: &'static str,
    /// Season from a "Season N" or release folder
    pub dir_season: Option<u32>,
    pub files: Vec<(PathBuf, MediaKind)>,
}

pub enum Action {
    /// New name of the file (may equal the old one when only subtitles change)
    Rename(PathBuf),
    Unchanged,
    Skip(String),
}

/// A different file has the new name already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnConflict {
    /// The new file gets a number: "06 - Title (2).mkv", subtitles "06 - Title.cs.2.srt"
    #[default]
    KeepBoth,
    /// The file there goes to the Recycle Bin
    Replace,
}

/// What the new name ran into.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Clash {
    #[default]
    None,
    /// A different file has the name (given here); this one got a numbered name
    KeptBoth(PathBuf),
    /// A different file has the name; it goes to the Recycle Bin
    Replaces(PathBuf),
    /// The same file (same content) is there already: this one is a copy, to the Recycle Bin
    Same(PathBuf),
}

impl Clash {
    /// A different file was in the way (not a copy of this one)
    pub fn is_conflict(&self) -> bool {
        matches!(self, Clash::KeptBoth(_) | Clash::Replaces(_))
    }
}

pub struct Item {
    pub src: PathBuf,
    pub action: Action,
    /// Subtitles renamed together with the video: (from, to)
    pub companions: Vec<Companion>,
    /// Selected for renaming. Renames that only have a placeholder title so far are proposed
    /// but not selected (the GUI shows them unchecked).
    pub checked: bool,
    /// Why the item is not selected, e.g. "S01E10 has no title yet".
    pub note: Option<String>,
    /// The episode the file was matched to (for previews of other formats)
    pub episode: Option<EpisodeInfo>,
    /// The episode has no real title yet: checked only one by one, not with "all"
    pub waiting: bool,
    /// The file is not in its folder of the library (moved there when moving is on)
    pub misplaced: bool,
    pub clash: Clash,
}

/// A subtitle file named like the video ("X.mkv" + "X.cs.srt"), renamed together with it.
#[derive(Clone, Debug)]
pub struct Companion {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Selected for renaming; follows the video unless changed separately.
    pub checked: bool,
    pub clash: Clash,
}

#[derive(Clone, Debug)]
pub struct EpisodeInfo {
    pub season: u32,
    pub episodes: Vec<u32>,
    pub title: String,
    pub airdate: Option<String>,
}

pub struct GroupPlan {
    pub dir: PathBuf,
    pub hint: ShowHint,
    pub show: Option<Show>,
    pub reason: String,
    /// The show was picked by the user (worth remembering)
    pub chosen_by_user: bool,
    pub items: Vec<Item>,
    /// Why nothing could be done for this group
    pub error: Option<String>,
}

/// The library: its folder, the folders in it ("{show}\\Season {season}"), and whether files
/// are moved there (otherwise they are only marked as misplaced).
#[derive(Clone, Debug)]
pub struct Library {
    pub root: PathBuf,
    pub structure: String,
    pub move_files: bool,
}

/// The folder of `show`'s season `season` in the library. A show or season folder that is there
/// already is used even when named differently ("Nocturne" for "{show} ({year})", "S01" for
/// "Season {season}"), so a library is not split in two.
pub fn library_dir(library: &Library, show: &Show, season: u32, rules: &Rules, windows: bool) -> Option<PathBuf> {
    let vars = Vars { show: &show.name, year: show.year(), season, episodes: &[], title: "", airdate: None, release: "" };
    let mut path = library.root.clone();
    for part in library.structure.split(['\\', '/']).filter(|p| !p.trim().is_empty()) {
        let name = render(part, &vars, windows).ok()?;
        if name.is_empty() {
            continue;
        }
        let existing = if part.contains("{show") {
            find_dir(&path, |n| {
                let h = parse_show_dir(n);
                h.tvmaze_id == Some(show.id)
                    || (norm(&h.name) == norm(&show.name) && h.year.is_none_or(|y| Some(y) == show.year()))
            })
        } else if part.contains("{season") {
            find_dir(&path, |n| rules.season_from_dir(n) == Some(season))
        } else {
            None
        };
        path = path.join(existing.unwrap_or(name));
    }
    Some(path)
}

/// The name of a folder in `dir` that `wanted` accepts (the exact name first).
fn find_dir(dir: &Path, wanted: impl Fn(&str) -> bool) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| wanted(n))
        .collect();
    names.sort();
    names.into_iter().next()
}

/// Picks a show when it cannot be determined automatically; None = skip.
pub type ChooseShow<'a> = dyn FnMut(&Path, &ShowHint, &[Show]) -> Option<Show> + 'a;

pub struct Options<'a> {
    pub rules: &'a Rules,
    /// Names stay as they are (only the episodes are found: for subtitles)
    pub keep_names: bool,
    pub template: String,
    pub windows_compatible: bool,
    pub subtitle_language: SubtitleLanguage,
    /// The subtitle languages wanted, first the most ("cs", "en"): with codes left out, only the
    /// subtitles of an episode in the most wanted language it has go without one
    pub languages: Vec<String>,
    pub allow_placeholder: bool,
    /// Use generic titles of aired episodes ("Odcinek 3") instead of leaving the title out
    pub keep_generic_titles: bool,
    /// Keep the current name when the new one differs only in letter case or punctuation
    pub ignore_minor_differences: bool,
    /// Use this name instead of the detected one ("Nocturne (2026)" also works)
    pub show_name: Option<String>,
    pub show_id: Option<u64>,
    /// Folders of the library, to move the files into
    pub library: Option<Library>,
    /// When a different file has the new name
    pub on_conflict: OnConflict,
    /// New names given so far (also across folders: two downloads of one episode)
    pub taken: HashSet<String>,
    /// TVmaze id remembered for a show name (config.json)
    pub remembered: &'a dyn Fn(&str) -> Option<u64>,
    pub choose: &'a mut ChooseShow<'a>,
    /// The IMDb id of the show a video file is, by its content (OpenSubtitles), when the name
    /// leaves several shows
    pub identify: &'a dyn Fn(&Path) -> Option<String>,
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn is_sample(p: &Path) -> bool {
    norm(&stem(p)).split(' ').any(|w| w == "sample")
}

/// Files not on the disk yet: a torrent's, to be downloaded. They are planned as files in a
/// folder are ("torrent:<hash>\\Show.S05\\Show.S05E01.mkv"), their folders read from here.
static VIRTUAL: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// The root of a torrent's files ("torrent:<hash>").
pub fn torrent_root(hash: &str) -> PathBuf {
    PathBuf::from(format!("torrent:{}", hash.to_lowercase()))
}

/// Whether a path is a torrent's file or folder (not on the disk).
pub fn is_virtual(p: &Path) -> bool {
    p.to_string_lossy().starts_with("torrent:")
}

/// A torrent's files (their paths in it), under its root; those it had before replaced.
pub fn set_virtual(root: &Path, files: &[String]) {
    let mut v = VIRTUAL.lock().unwrap();
    v.retain(|f| !f.starts_with(root));
    v.extend(files.iter().map(|f| root.join(f.replace('/', std::path::MAIN_SEPARATOR_STR))));
}

/// A torrent taken away (its files no longer listed).
pub fn forget_virtual(root: &Path) {
    VIRTUAL.lock().unwrap().retain(|f| !f.starts_with(root));
}

/// A torrent's folder: whether it has files under it.
fn virtual_dir(p: &Path) -> bool {
    VIRTUAL.lock().unwrap().iter().any(|f| f != p && f.starts_with(p))
}

fn list_dir(dir: &Path) -> Result<Vec<PathBuf>> {
    if is_virtual(dir) {
        let mut v: Vec<PathBuf> = VIRTUAL
            .lock()
            .unwrap()
            .iter()
            .filter_map(|f| f.strip_prefix(dir).ok()?.components().next().map(|c| dir.join(c)))
            .collect();
        v.sort();
        v.dedup();
        return Ok(v);
    }
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    v.sort();
    Ok(v)
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> Result<()> {
    for p in list_dir(dir)? {
        if if is_virtual(&p) { virtual_dir(&p) } else { p.is_dir() } {
            // a folder inside that cannot be read (no access, a system link) is left out;
            // only the folder given has to be readable
            if depth < MAX_DEPTH {
                let _ = walk(&p, depth + 1, out);
            }
        } else if media_kind(&p).is_some() && !is_sample(&p) {
            out.push(p);
        }
    }
    Ok(())
}

/// The video a subtitle belongs to ("X.mkv" for "X.cs.srt"), if it is in the same folder, or
/// (the subtitle in a "Subs" folder, as subtitles in pictures are kept) in the folder above.
pub fn video_for_subtitle(sub: &Path) -> Option<PathBuf> {
    let name = file_name(sub);
    let dir = sub.parent()?;
    let find = |d: &Path| list_dir(d).ok()?.into_iter().find(|v| media_kind(v) == Some(MediaKind::Video) && name.starts_with(&format!("{}.", stem(v))));
    find(dir).or_else(|| if is_subs_dir(dir) { find(dir.parent()?) } else { None })
}

/// A folder of a video's subtitles beside it ("Subs", as releases have them).
fn is_subs_dir(dir: &Path) -> bool {
    file_name(dir).eq_ignore_ascii_case("subs")
}

/// Turn the selected files and folders into groups (one show in one folder each).
/// A file given by name that cannot be renamed (folders are only searched for videos and subtitles).
#[derive(Debug, Clone)]
pub struct Ignored {
    pub path: PathBuf,
    pub missing: bool,
}

impl std::fmt::Display for Ignored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.missing {
            write!(f, "does not exist: {}", self.path.display())
        } else {
            write!(f, "not a video or subtitle file, ignored: {}", self.path.display())
        }
    }
}

pub fn collect(paths: &[PathBuf], rules: &Rules) -> Result<(Vec<Group>, Vec<Ignored>)> {
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    for p in paths {
        // a torrent's files: from its list
        if is_virtual(p) {
            if virtual_dir(p) {
                walk(p, 0, &mut files)?;
            }
            continue;
        }
        let p = std::path::absolute(p).with_context(|| format!("invalid path {}", p.display()))?;
        if p.is_dir() {
            walk(&p, 0, &mut files)?;
        } else if p.is_file() {
            if media_kind(&p).is_some() {
                files.push(p);
            } else {
                warnings.push(Ignored { path: p, missing: false });
            }
        } else {
            warnings.push(Ignored { path: p, missing: true });
        }
    }

    // Subtitles that belong to a video are renamed with it.
    let mut selected: Vec<(PathBuf, MediaKind)> = Vec::new();
    for f in files {
        let kind = media_kind(&f).unwrap();
        let entry = match kind {
            MediaKind::Subtitle => match video_for_subtitle(&f) {
                Some(video) => (video, MediaKind::Video),
                None => (f, kind),
            },
            MediaKind::Video => (f, kind),
        };
        if !selected.contains(&entry) {
            selected.push(entry);
        }
    }

    let mut groups: BTreeMap<(PathBuf, String), Group> = BTreeMap::new();
    for (path, kind) in selected {
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let dir_name = file_name(&dir);
        let base = match kind {
            MediaKind::Subtitle => split_subtitle_tags(&stem(&path)).0.to_string(),
            MediaKind::Video => stem(&path),
        };
        // Show and season: "Show\Season N" folders first, then the file name,
        // then a release folder ("Show.S01.1080p…"), then simply the parent folder.
        let (hint, hint_source, dir_season) = if let Some(s) = rules.season_from_dir(&dir_name) {
            let show_dir = dir.parent().map(file_name).unwrap_or_default();
            (parse_show_dir(&show_dir), "folder", Some(s))
        } else {
            let release = rules.release_dir(&dir_name);
            match (rules.show_from_filename(&base), release) {
                (Some(h), r) => (h, "file name", r.map(|r| r.1)),
                (None, Some((h, s))) => (h, "release folder", Some(s)),
                (None, None) => (parse_show_dir(&dir_name), "folder", None),
            }
        };
        // "Nocturne.S01E04" and "nocturne.2026.s01e07" in one folder are the same show.
        let key = (dir.clone(), norm(&hint.name));
        let year = hint.year;
        let group = groups
            .entry(key)
            .or_insert_with(|| Group { dir, hint, hint_source, dir_season, files: Vec::new() });
        group.hint.year = group.hint.year.or(year);
        group.files.push((path, kind));
    }
    Ok((groups.into_values().collect(), warnings))
}

/// Work out the new names for one group (does not touch any files).
pub fn plan_group(client: &Client, group: &Group, opts: &mut Options) -> Result<GroupPlan> {
    let mut hint = match &opts.show_name {
        Some(name) => parse_show_dir(name),
        None => group.hint.clone(),
    };
    hint.tvmaze_id = opts.show_id.or_else(|| (opts.remembered)(&hint.name));

    let mut plan = GroupPlan {
        dir: group.dir.clone(),
        hint: hint.clone(),
        show: None,
        reason: String::new(),
        chosen_by_user: false,
        items: Vec::new(),
        error: None,
    };
    if hint.name.is_empty() && hint.tvmaze_id.is_none() {
        plan.error = Some("cannot tell the show name (use --show)".into());
        return Ok(plan);
    }

    // All videos in the folder (not only the selected ones) help to recognise the show.
    let siblings: Vec<Sibling> = list_dir(&group.dir)?
        .iter()
        .filter(|p| media_kind(p) == Some(MediaKind::Video))
        .filter_map(|p| {
            let s = stem(p);
            Some(Sibling {
                season: group.dir_season,
                episode: opts.rules.parse_episode(&s, group.dir_season, Some(&hint.name))?,
                stem_norm: norm(&s),
            })
        })
        .collect();

    // the group's own videos (not others in the folder): the first one known says it
    let videos: Vec<&PathBuf> = group.files.iter().filter(|(_, k)| *k == MediaKind::Video).map(|(p, _)| p).take(3).collect();
    let identify = || videos.iter().find_map(|v| (opts.identify)(v));
    let (show, episodes, reason) = match detect(client, &hint, &siblings, &identify)? {
        Detection::Found { show, episodes, reason } => {
            let reason = if opts.show_id.is_none() && hint.tvmaze_id.is_some() && opts.show_name.is_none() {
                "remembered choice".to_string()
            } else {
                reason
            };
            (show, episodes, reason)
        }
        Detection::Ambiguous(candidates) => match (opts.choose)(&group.dir, &hint, &candidates) {
            Some(show) => {
                plan.chosen_by_user = true;
                (show, None, "chosen by user".to_string())
            }
            None => {
                plan.error = Some(format!("several shows match \"{}\" (use --show-id)", hint.name));
                return Ok(plan);
            }
        },
        Detection::NotFound => {
            plan.error = Some(format!("no show called \"{}\" on TVmaze", hint.name));
            return Ok(plan);
        }
    };
    let episodes = match episodes {
        Some(e) => e,
        None => client.episodes(show.id)?,
    };
    let by_number: HashMap<(u32, u32), &Episode> =
        episodes.iter().filter_map(|e| Some(((e.season, e.number?), e))).collect();

    // Show folder without "Season N" folders and files named only "01 - …": fine if the show has one season.
    let seasons: HashSet<u32> = episodes.iter().filter(|e| e.number.is_some() && e.season > 0).map(|e| e.season).collect();
    let single_season = if seasons.len() == 1 { seasons.into_iter().next() } else { None };

    let paired = pair_lone_subtitle(group, &hint, opts.rules)?;

    let mut taken = std::mem::take(&mut opts.taken);
    let ctx = FileCtx {
        show: &show,
        hint: &hint,
        dir_season: group.dir_season,
        single_season,
        by_number: &by_number,
        aired_before: days_ago(PLACEHOLDER_GRACE_DAYS),
        paired: paired.as_ref().map(|(p, e)| (p.as_path(), e)),
    };
    for (src, kind) in &group.files {
        plan.items.push(plan_file(src, *kind, &ctx, opts, &mut taken));
    }
    opts.taken = taken;
    plan.show = Some(show);
    plan.reason = reason;
    Ok(plan)
}

struct FileCtx<'a> {
    show: &'a Show,
    hint: &'a ShowHint,
    dir_season: Option<u32>,
    single_season: Option<u32>,
    by_number: &'a HashMap<(u32, u32), &'a Episode>,
    /// "YYYY-MM-DD": a generic title ("Episode 3") of an episode aired before this date is final
    aired_before: String,
    /// A subtitle without an episode number that can only belong to one episode
    paired: Option<(&'a Path, &'a EpisodeRef)>,
}

/// Subtitles downloaded by hand are often called "12345.srt". When the folder has exactly one such
/// file and exactly one video without subtitles, they belong together.
fn pair_lone_subtitle(group: &Group, hint: &ShowHint, rules: &Rules) -> Result<Option<(PathBuf, EpisodeRef)>> {
    let parse = |p: &Path, kind: MediaKind| {
        let s = stem(p);
        let base = match kind {
            MediaKind::Subtitle => split_subtitle_tags(&s).0.to_string(),
            MediaKind::Video => s.clone(),
        };
        (base.clone(), rules.parse_episode(&base, group.dir_season, Some(&hint.name)))
    };
    let mut videos = Vec::new();
    let mut subtitles = Vec::new();
    for p in list_dir(&group.dir)? {
        match media_kind(&p) {
            Some(MediaKind::Video) if !is_sample(&p) => videos.push((p.clone(), parse(&p, MediaKind::Video))),
            Some(MediaKind::Subtitle) => subtitles.push((p.clone(), parse(&p, MediaKind::Subtitle))),
            _ => {}
        }
    }
    let unnumbered: Vec<&PathBuf> = subtitles.iter().filter(|(_, (_, e))| e.is_none()).map(|(p, _)| p).collect();
    let [lone] = unnumbered.as_slice() else { return Ok(None) };
    if !group.files.iter().any(|(p, _)| p == *lone) {
        return Ok(None);
    }
    let without: Vec<&EpisodeRef> = videos
        .iter()
        .filter_map(|(_, (base, e))| {
            let e = e.as_ref()?;
            let has = subtitles.iter().any(|(_, (sbase, se))| {
                sbase == base || se.as_ref().is_some_and(|se| se.episodes == e.episodes && se.season == e.season)
            });
            (!has).then_some(e)
        })
        .collect();
    Ok(match without.as_slice() {
        [e] => Some(((*lone).clone(), (*e).clone())),
        _ => None,
    })
}

/// A generic title of a recently aired episode may still change to the real one.
const PLACEHOLDER_GRACE_DAYS: i64 = 14;

/// Date `days` ago as "YYYY-MM-DD" (UTC).
pub fn days_ago(days: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    // Days since 1970-01-01 → civil date (Howard Hinnant's algorithm)
    let z = now / 86_400 - days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn plan_file(src: &Path, kind: MediaKind, ctx: &FileCtx, opts: &Options, taken: &mut HashSet<String>) -> Item {
    let skip = |why: String| Item {
        src: src.to_path_buf(),
        action: Action::Skip(why),
        companions: vec![],
        checked: false,
        note: None,
        episode: None,
        waiting: false,
        misplaced: false,
        clash: Clash::None,
    };
    let mut pending = None;
    let dir = src.parent().unwrap_or(Path::new("."));
    let old_stem = stem(src);
    let ext = src.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let (base, tags) = match kind {
        MediaKind::Subtitle => split_subtitle_tags(&old_stem),
        MediaKind::Video => (old_stem.as_str(), vec![]),
    };

    let (found, paired_note) = match opts.rules.parse_episode(base, ctx.dir_season, Some(&ctx.hint.name)) {
        Some(f) => (f, None),
        None => match ctx.paired {
            Some((p, e)) if p == src => (e.clone(), Some("paired with the only episode without subtitles".to_string())),
            _ => return skip("no episode number in the file name".into()),
        },
    };
    let stem_norm = norm(base);
    let first = found.episodes[0];
    let season = match (ctx.dir_season, found.season) {
        (Some(d), Some(f)) if d != f => return skip(format!("folder says season {d}, the file says season {f}")),
        (_, Some(s)) | (Some(s), None) => s,
        (None, None) => match ctx.single_season.or_else(|| season_by_title(ctx, first, &stem_norm)) {
            Some(s) => s,
            None => return skip("unknown season (no S01E05 in the name, no season folder)".into()),
        },
    };
    // "03 - Blood Between Brothers" when TVmaze has that title as episode 1: the numbering is off.
    if let Some(other) = other_episode_titled(ctx, season, first, &stem_norm) {
        return skip(format!(
            "the name contains the title of S{:02}E{:02} (\"{}\") – check the numbering",
            other.season,
            other.number.unwrap_or(0),
            other.name
        ));
    }

    let mut titles = Vec::new();
    let mut airdate = None;
    for &e in &found.episodes {
        match ctx.by_number.get(&(season, e)) {
            Some(ep) if is_placeholder(&ep.name) => {
                // "Episode 3": long aired → the show simply has no titles; otherwise wait for the real one.
                let final_title = ep.airdate.as_deref().is_some_and(|d| *d < *ctx.aired_before);
                if !final_title {
                    let when = ep.airdate.as_deref().map(|d| format!(", airs {d}")).unwrap_or_default();
                    pending = Some(format!("S{season:02}E{e:02} has no title yet (\"{}\"{when})", ep.name));
                }
                titles.push(if opts.keep_generic_titles { ep.name.as_str() } else { "" });
                airdate = airdate.or(ep.airdate.as_deref());
            }
            Some(ep) => {
                // "Capítulo 01: Cubos" → "Cubos": the number is in the file name already
                titles.push(if opts.keep_generic_titles { ep.name.as_str() } else { strip_numbering(&ep.name) });
                airdate = airdate.or(ep.airdate.as_deref());
            }
            None => return skip(format!("S{season:02}E{e:02} is not on TVmaze")),
        }
    }

    // what it was released as: from its first name (before Episodist renamed it), or this one
    // (of subtitles without their tags: ".cs", ".forced")
    let first_name = crate::origins::original(src).map(|n| n.rsplit_once('.').map_or(n.clone(), |(s, _)| s.to_string()));
    let named = match (&first_name, kind) {
        (Some(n), MediaKind::Subtitle) => split_subtitle_tags(n).0.to_string(),
        (Some(n), MediaKind::Video) => n.clone(),
        (None, _) => base.to_string(),
    };
    let full_title = ctx.by_number.get(&(season, first)).map_or("", |e| e.name.as_str());
    let release = crate::naming::release_part(&named, full_title).to_string();
    let vars = Vars {
        show: &ctx.show.name,
        year: ctx.show.year(),
        season,
        episodes: &found.episodes,
        title: &join_titles(&titles),
        airdate,
        release: &release,
    };
    let info = EpisodeInfo {
        season,
        episodes: found.episodes.clone(),
        title: vars.title.to_string(),
        airdate: airdate.map(str::to_string),
    };
    // names kept: the file and the subtitles named like it as they are
    if opts.keep_names {
        let mut companions = Vec::new();
        if kind == MediaKind::Video {
            let prefix = format!("{old_stem}.");
            for sub in list_dir(dir).unwrap_or_default().into_iter().filter(|p| media_kind(p) == Some(MediaKind::Subtitle) && file_name(p).starts_with(&prefix)) {
                companions.push(Companion { from: sub.clone(), to: sub, checked: true, clash: Clash::None });
            }
        }
        return Item {
            src: src.to_path_buf(),
            action: Action::Unchanged,
            companions,
            checked: false,
            note: None,
            episode: Some(info),
            waiting: false,
            misplaced: false,
            clash: Clash::None,
        };
    }
    let new_stem = match render(&opts.template, &vars, opts.windows_compatible) {
        // "Mr Razzles" vs "Mr. Razzles", "Measure Of" vs "Measure of": keep the current name.
        Ok(s) if opts.ignore_minor_differences && norm(&s) == norm(base) => base.to_string(),
        Ok(s) if !s.is_empty() => s,
        Ok(_) => return skip("the template produced an empty name".into()),
        Err(e) => return skip(format!("template: {e}")),
    };

    // Its folder in the library (when there is one): moved there, or only marked
    let target = opts.library.as_ref().and_then(|l| library_dir(l, ctx.show, season, opts.rules, opts.windows_compatible));
    let misplaced = target.as_ref().is_some_and(|t| key(t) != key(dir));
    // subtitles in a folder of their own beside videos ("Season 3\\Subs\\"): next to them,
    // where players look
    let beside = (kind == MediaKind::Subtitle).then(|| videos_above(dir)).flatten();
    let to_dir: &Path = match (&target, &opts.library) {
        (Some(t), Some(l)) if l.move_files => t,
        _ => beside.as_deref().unwrap_or(dir),
    };

    // Windows: a whole path of at most 259 characters (room kept for subtitles' tags and a
    // number: ".cs.forced.2.srt"); a too long one gets the episode's title shortened ("…"),
    // and is skipped when even that is not enough. Names Windows keeps for devices ("CON",
    // "NUL") get "_".
    let new_stem = if opts.windows_compatible {
        const MOST: usize = 259;
        const ROOM: usize = 20;
        let length = |stem: &str| to_dir.to_string_lossy().encode_utf16().count() + 1 + stem.encode_utf16().count() + ROOM;
        let mut stem = new_stem;
        if length(&stem) > MOST {
            let over = length(&stem) - MOST;
            let title: Vec<char> = vars.title.chars().collect();
            let keep = title.len().saturating_sub(over + 1);
            let shortened = (keep > 0)
                .then(|| format!("{}…", title[..keep].iter().collect::<String>().trim_end()))
                .and_then(|t| render(&opts.template, &Vars { title: &t, ..vars }, true).ok())
                .filter(|s| length(s) <= MOST);
            match shortened {
                Some(s) => stem = s,
                None => return skip("the path would be too long for Windows (move the library higher up)".into()),
            }
        }
        if crate::naming::is_reserved_name(&stem) {
            stem.push('_');
        }
        stem
    } else {
        new_stem
    };

    // The file itself; subtitles in pictures (VobSub, PGS) into "Subs" beside the episodes (as
    // releases have them; players show the text ones beside the video), always with their code
    let subs_dir = to_dir.join("Subs");
    let place_as = |src: &Path, candidates: Vec<String>, numbered: &dyn Fn(u32) -> String, taken: &mut HashSet<String>| {
        let dir = if crate::subtitles::picture_apart(src) { subs_dir.as_path() } else { to_dir };
        place(src, dir, candidates, numbered, opts.on_conflict, taken)
    };
    let (dst, clash) = match kind {
        MediaKind::Video => {
            let dot = if ext.is_empty() { String::new() } else { format!(".{ext}") };
            match place_as(src, vec![format!("{new_stem}{dot}")], &|n| format!("{new_stem} ({n}){dot}"), taken) {
                Ok(d) => d,
                Err(why) => return skip(why),
            }
        }
        MediaKind::Subtitle => {
            // (alone: the most wanted language at all; in pictures: with its code)
            let mode = if crate::subtitles::picture_apart(src) { SubtitleLanguage::Keep } else { code_mode(src, opts, opts.languages.first().map(String::as_str)) };
            let tags = with_language(src, &new_stem, tags.clone(), &ext, mode);
            let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
            let (candidates, numbered) = subtitle_names(&new_stem, &tags, &ext, mode);
            match place_as(src, candidates, &numbered, taken) {
                Ok(d) => d,
                Err(why) => return skip(why),
            }
        }
    };

    // Subtitles next to a video: "old.srt", "old.cs.srt", "old.en.forced.srt" …
    let mut companions = Vec::new();
    if kind == MediaKind::Video {
        let prefix = format!("{old_stem}.");
        // (and those in "Subs" beside it)
        let subs_beside = list_dir(dir).unwrap_or_default().into_iter().find(|d| is_subs_dir(d) && d.is_dir());
        let subs: Vec<PathBuf> = list_dir(dir)
            .unwrap_or_default()
            .into_iter()
            .chain(subs_beside.map(|d| list_dir(&d).unwrap_or_default()).unwrap_or_default())
            .filter(|p| media_kind(p) == Some(MediaKind::Subtitle) && file_name(p).starts_with(&prefix))
            .collect();
        // the most wanted language this episode's text subtitles are in: those go without a code
        let present: Vec<String> = subs.iter().filter(|s| !crate::subtitles::picture_apart(s)).filter_map(|s| crate::subtitles::subtitle_language(s)).collect();
        let best = crate::subtitles::best_language(&present, &opts.languages);
        // the best language's last: others named without a code (there before) take theirs
        // first, and leave that name to it
        let mut subs = subs;
        subs.sort_by_key(|s| crate::subtitles::subtitle_language(s).is_some_and(|l| Some(&l) == best.as_ref()));
        for sub in subs {
            let rest = file_name(&sub)[prefix.len()..].to_string();
            let (rest_stem, sub_ext) = rest.rsplit_once('.').unwrap_or(("", rest.as_str()));
            let sub_tags: Vec<&str> = rest_stem.split('.').filter(|t| !t.is_empty()).collect();
            let mode = if crate::subtitles::picture_apart(&sub) { SubtitleLanguage::Keep } else { code_mode(&sub, opts, best.as_deref()) };
            let sub_tags = with_language(&sub, &new_stem, sub_tags, sub_ext, mode);
            let sub_tags: Vec<&str> = sub_tags.iter().map(String::as_str).collect();
            let (candidates, numbered) = subtitle_names(&new_stem, &sub_tags, sub_ext, mode);
            match place_as(&sub, candidates, &numbered, taken) {
                // also when named right already (its timing may still need fixing)
                Ok((to, clash)) => {
                    if key(&to) != key(&sub) {
                        taken.insert(vacated(&sub));
                    }
                    companions.push(Companion { from: sub, to, checked: true, clash })
                }
                Err(why) => return skip(why),
            }
        }
    }

    if dst == src && companions.iter().all(|c| c.from == c.to) {
        return Item {
            src: src.to_path_buf(),
            action: Action::Unchanged,
            companions,
            checked: false,
            note: None,
            episode: Some(info),
            waiting: false,
            misplaced,
            clash,
        };
    }
    let checked = pending.is_none() || opts.allow_placeholder;
    for c in &mut companions {
        // a copy of what is there already goes to the Recycle Bin only when asked for
        c.checked = checked && !matches!(c.clash, Clash::Same(_));
    }
    let waiting = pending.is_some();
    let note = pending.or(paired_note);
    let checked = checked && !matches!(clash, Clash::Same(_));
    Item { src: src.to_path_buf(), action: Action::Rename(dst), companions, checked, note, episode: Some(info), waiting, misplaced, clash }
}

/// `title` appears in the (normalized) file name as whole words.
fn title_in(stem_norm: &str, title: &str) -> bool {
    let t = norm(title);
    !is_placeholder(title) && t.len() >= 3 && format!(" {stem_norm} ").contains(&format!(" {t} "))
}

/// Season in which episode `number` has the title found in the file name.
fn season_by_title(ctx: &FileCtx, number: u32, stem_norm: &str) -> Option<u32> {
    let mut seasons = ctx
        .by_number
        .values()
        .filter(|e| e.number == Some(number) && title_in(stem_norm, &e.name))
        .map(|e| e.season);
    let s = seasons.next()?;
    if seasons.next().is_none() { Some(s) } else { None }
}

/// Another episode whose (distinctive) title is in the file name, while this episode's title is not.
fn other_episode_titled<'a>(ctx: &FileCtx<'a>, season: u32, number: u32, stem_norm: &str) -> Option<&'a Episode> {
    if ctx.by_number.get(&(season, number)).is_some_and(|e| title_in(stem_norm, &e.name)) {
        return None;
    }
    // One-word titles ("Brothers") only count when they are the whole name after the number.
    let after_number = stem_norm.split_once(' ').map_or("", |(_, rest)| rest);
    let distinctive = |t: &str| {
        let n = norm(t);
        n.contains(' ') || n == after_number
    };
    let mut others: Vec<&&Episode> = ctx
        .by_number
        .values()
        .filter(|e| !(e.season == season && e.number == Some(number)))
        .filter(|e| distinctive(&e.name) && title_in(stem_norm, &e.name))
        .collect();
    // Prefer the same season; longest title wins (most specific).
    others.sort_by_key(|e| (e.season != season, std::cmp::Reverse(e.name.len())));
    others.first().map(|e| **e)
}

/// Names for a subtitle, best first: without the language code when asked to, with it (when
/// that clashes: "cs" and "en" subtitles of one episode, or older subtitles there), then numbered
/// ("06 - Title.cs.2.srt").
/// A subtitle file's tags, with its language put in front when its name says none and its text
/// tells it (also for one named right otherwise: the code taken out before comes back when it
/// is no longer to be left out); not when language codes are to be left out.
fn with_language(sub: &Path, _new_stem: &str, tags: Vec<&str>, _ext: &str, lang: SubtitleLanguage) -> Vec<String> {
    let mut out: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
    if lang == SubtitleLanguage::Remove || tags.iter().any(|t| crate::naming::has_language_code(&format!("x.{t}"))) {
        return out;
    }
    if let Some(l) = crate::subtitles::subtitle_language(sub) {
        out.insert(0, l);
    }
    out
}

/// Whether a subtitle's language code is left out: as asked, but only for `best` (the most
/// wanted language the episode has, or one that cannot be told); others keep theirs
/// ("06 - Title.en.srt"), so the name without a code is the best one's.
fn code_mode(sub: &Path, opts: &Options, best: Option<&str>) -> SubtitleLanguage {
    if opts.subtitle_language != SubtitleLanguage::Remove {
        return opts.subtitle_language;
    }
    match (best, crate::subtitles::subtitle_language(sub)) {
        (Some(best), Some(l)) if l != best => SubtitleLanguage::Keep,
        _ => SubtitleLanguage::Remove,
    }
}

fn subtitle_names(new_stem: &str, tags: &[&str], ext: &str, lang: SubtitleLanguage) -> (Vec<String>, impl Fn(u32) -> String) {
    let preferred = subtitle_name(new_stem, tags, ext, lang);
    let kept = subtitle_name(new_stem, tags, ext, SubtitleLanguage::Keep);
    let mut names = vec![preferred];
    if !names.contains(&kept) {
        names.push(kept.clone());
    }
    let numbered_base = kept.strip_suffix(&format!(".{ext}")).unwrap_or(&kept).to_string();
    let ext = ext.to_string();
    (names, move |n| format!("{numbered_base}.{n}.{ext}"))
}

/// Where `src` goes in `dir`: the first of `names` that no other planned file has. A different
/// file there already: replaced (`Replace`), or the next name is tried (`KeepBoth`, after
/// `names` the numbered ones). The same content there: this file is a copy.
fn place(
    src: &Path,
    dir: &Path,
    names: Vec<String>,
    numbered: &dyn Fn(u32) -> String,
    on_conflict: OnConflict,
    taken: &mut HashSet<String>,
) -> Result<(PathBuf, Clash), String> {
    let mut in_way: Option<PathBuf> = None;
    let candidates = names.into_iter().chain((2..100).map(numbered));
    for name in candidates {
        let p = dir.join(&name);
        // the file itself (also spelled in other letter case) is never in its own way; staying
        // where it is, it is not "taken": another file coming there finds it on the disk
        if key(&p) == key(src) {
            return Ok((p, Clash::None));
        }
        if taken.contains(&key(&p)) {
            continue;
        }
        // (a file there that is itself renamed away in this plan leaves the name free)
        let clash = if !p.exists() || taken.contains(&vacated(&p)) {
            in_way.clone().map_or(Clash::None, Clash::KeptBoth)
        } else if is_virtual(src) {
            // (a torrent's: the episode is had already, nothing to download)
            Clash::Same(p.clone())
        } else if fsops::same_content(src, &p) {
            Clash::Same(p.clone())
        } else if on_conflict == OnConflict::Replace {
            Clash::Replaces(p.clone())
        } else {
            in_way.get_or_insert(p);
            continue;
        };
        taken.insert(key(&p));
        return Ok((p, clash));
    }
    Err("no free name".into())
}

fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

/// How a file renamed away in a plan is noted among the names taken: its old name is free.
fn vacated(p: &Path) -> String {
    format!("vacated:{}", key(p))
}

/// What the checked files need: renames and moves (replacing a file there when chosen so), and
/// copies of files already there to the Recycle Bin.
pub fn operations(plans: &[GroupPlan]) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut add = |from: &PathBuf, to: &PathBuf, clash: &Clash| match clash {
        Clash::Same(_) => ops.push(Op::Trash(from.clone())),
        _ if from != to => ops.push(Op::Move { from: from.clone(), to: to.clone(), replace: matches!(clash, Clash::Replaces(_)) }),
        _ => {}
    };
    for item in plans.iter().flat_map(|p| &p.items).filter(|i| !is_virtual(&i.src)) {
        let Action::Rename(dst) = &item.action else { continue };
        if item.checked {
            add(&item.src, dst, &item.clash);
        }
        for c in item.companions.iter().filter(|c| c.checked) {
            add(&c.from, &c.to, &c.clash);
        }
    }
    ops
}

/// What `apply_ops` did.
#[derive(Default, Debug)]
pub struct Outcome {
    /// Renamed or moved: (from, to)
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Copies put in the Recycle Bin
    pub trashed: usize,
    /// Everything put in the Recycle Bin (copies, replaced files): (where it was, where it is in
    /// the bin), so that undo brings it back
    pub in_bin: Vec<(PathBuf, PathBuf)>,
    pub errors: Vec<String>,
}

/// Does `ops` (Windows: with the system's dialog when it takes a while, owned by `owner`). Then
/// removes the folders left empty that were a release folder ("Show.S01.1080p…") or a season
/// folder; no other folder, and nothing that is not empty.
pub fn apply_ops(ops: &[Op], rules: &Rules, owner: isize) -> Outcome {
    let mut out = Outcome::default();
    let mut left: Vec<PathBuf> = Vec::new();
    let performed = fsops::perform(ops, owner);
    out.in_bin = performed.trashed;
    let moved: Vec<(PathBuf, PathBuf)> = ops
        .iter()
        .zip(&performed.results)
        .filter_map(|(op, r)| match (op, r) {
            (Op::Move { from, to, .. }, Ok(())) => Some((from.clone(), to.clone())),
            _ => None,
        })
        .collect();
    // the first names, for {release} and for finding subtitles later
    crate::origins::remember(&moved);
    for (op, result) in ops.iter().zip(performed.results) {
        let from = match op {
            Op::Move { from, .. } | Op::Trash(from) => from,
        };
        match result {
            Ok(()) => {
                match op {
                    Op::Move { from, to, .. } => out.moved.push((from.clone(), to.clone())),
                    Op::Trash(_) => out.trashed += 1,
                }
                let moved_out = match op {
                    Op::Move { from, to, .. } => from.parent() != to.parent(),
                    Op::Trash(_) => true,
                };
                if moved_out && let Some(dir) = from.parent() && !left.iter().any(|d| d == dir) {
                    left.push(dir.to_path_buf());
                }
            }
            Err(e) => out.errors.push(format!("{}: {e}", from.display())),
        }
    }
    for dir in left {
        let name = file_name(&dir);
        if rules.release_dir(&name).is_some() || rules.season_from_dir(&name).is_some() {
            fsops::remove_if_empty(&dir);
        }
    }
    out
}

/// Renames (and moves) the checked files; gives back the ones done (from, to) and the errors.
pub fn apply(plans: &[GroupPlan], rules: &Rules) -> Outcome {
    apply_ops(&operations(plans), rules, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tvmaze::Show;

    #[test]
    fn lone_subtitle_pairs_with_lone_video() {
        let dir = std::env::temp_dir().join(format!("episodist-pair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["show.s01e06.mkv", "show.s01e07.mkv", "Show.S01E07.srt", "12345.srt"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let rules = Rules::new(&[], &[]).unwrap();
        let hint = ShowHint { name: "Show".into(), ..Default::default() };
        let group = |files: &[&str]| Group {
            dir: dir.clone(),
            hint: hint.clone(),
            hint_source: "folder",
            dir_season: Some(1),
            files: files.iter().map(|f| (dir.join(f), media_kind(&dir.join(f)).unwrap())).collect(),
        };
        let paired = pair_lone_subtitle(&group(&["12345.srt"]), &hint, &rules).unwrap();
        assert_eq!(paired.map(|(p, e)| (p, e.episodes)), Some((dir.join("12345.srt"), vec![6])));

        // two unnumbered subtitles: no guessing
        std::fs::write(dir.join("titulky-48213.srt"), "").unwrap();
        assert!(pair_lone_subtitle(&group(&["12345.srt"]), &hint, &rules).unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn ep(season: u32, number: u32, name: &str) -> Episode {
        Episode { season, number: Some(number), name: name.into(), airdate: Some("2020-01-01".into()), airstamp: None, runtime: None }
    }

    fn with_ctx(episodes: &[Episode], f: impl FnOnce(&FileCtx)) {
        let show = Show { id: 1, name: "Show".into(), premiered: None, network: None, web_channel: None, summary: None, image: None, genres: vec![], language: None, externals: Default::default(), average_runtime: None };
        let hint = ShowHint::default();
        let by_number: HashMap<(u32, u32), &Episode> =
            episodes.iter().map(|e| ((e.season, e.number.unwrap()), e)).collect();
        let ctx = FileCtx {
            show: &show,
            hint: &hint,
            dir_season: None,
            single_season: None,
            by_number: &by_number,
            aired_before: days_ago(14),
            paired: None,
        };
        f(&ctx);
    }

    #[test]
    fn clashes_keep_both_replace_or_same() {
        let dir = std::env::temp_dir().join(format!("episodist-clash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |n: &str, t: &str| std::fs::write(dir.join(n), t).unwrap();
        write("new.mkv", "new");
        write("06 - Title.mkv", "old");
        let video = |on: OnConflict| {
            let names = vec!["06 - Title.mkv".to_string()];
            place(&dir.join("new.mkv"), &dir, names, &|n| format!("06 - Title ({n}).mkv"), on, &mut HashSet::new()).unwrap()
        };
        assert_eq!(video(OnConflict::KeepBoth), (dir.join("06 - Title (2).mkv"), Clash::KeptBoth(dir.join("06 - Title.mkv"))));
        assert_eq!(video(OnConflict::Replace), (dir.join("06 - Title.mkv"), Clash::Replaces(dir.join("06 - Title.mkv"))));
        write("06 - Title.mkv", "new");
        assert_eq!(video(OnConflict::KeepBoth), (dir.join("06 - Title.mkv"), Clash::Same(dir.join("06 - Title.mkv"))));

        // subtitles: without the code, then with it, then numbered
        write("x.cs.srt", "a");
        write("06 - Title.srt", "b");
        let sub = |on: OnConflict| {
            let (names, numbered) = subtitle_names("06 - Title", &["cs"], "srt", SubtitleLanguage::Remove);
            place(&dir.join("x.cs.srt"), &dir, names, &numbered, on, &mut HashSet::new()).unwrap()
        };
        assert_eq!(sub(OnConflict::KeepBoth), (dir.join("06 - Title.cs.srt"), Clash::KeptBoth(dir.join("06 - Title.srt"))));
        assert_eq!(sub(OnConflict::Replace).1, Clash::Replaces(dir.join("06 - Title.srt")));
        write("06 - Title.cs.srt", "c");
        assert_eq!(sub(OnConflict::KeepBoth).0, dir.join("06 - Title.cs.2.srt"));
        // a file planned under a name is not replaced by another planned file
        let mut taken = HashSet::new();
        taken.insert(key(&dir.join("06 - Title.mkv")));
        let names = vec!["06 - Title.mkv".to_string()];
        let (p, _) = place(&dir.join("new.mkv"), &dir, names, &|n| format!("06 - Title ({n}).mkv"), OnConflict::Replace, &mut taken).unwrap();
        assert_eq!(p, dir.join("06 - Title (2).mkv"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_left_is_free() {
        let dir = std::env::temp_dir().join(format!("episodist-vacated-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("06 - Title.srt"), "english").unwrap();
        std::fs::write(dir.join("06 - Title.cs.srt"), "czech").unwrap();
        let mut taken = HashSet::new();
        // the English ones take their code first …
        let (names, numbered) = subtitle_names("06 - Title", &["en"], "srt", SubtitleLanguage::Keep);
        let (en, _) = place(&dir.join("06 - Title.srt"), &dir, names, &numbered, OnConflict::KeepBoth, &mut taken).unwrap();
        assert_eq!(en, dir.join("06 - Title.en.srt"));
        taken.insert(vacated(&dir.join("06 - Title.srt")));
        // … and the Czech ones get the name without a code, nothing in the way
        let (names, numbered) = subtitle_names("06 - Title", &["cs"], "srt", SubtitleLanguage::Remove);
        let (cs, clash) = place(&dir.join("06 - Title.cs.srt"), &dir, names, &numbered, OnConflict::KeepBoth, &mut taken).unwrap();
        assert_eq!((cs, clash), (dir.join("06 - Title.srt"), Clash::None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dates() {
        let d = days_ago(0);
        assert_eq!(d.len(), 10);
        assert!(d.as_str() > "2024-01-01");
        assert!(days_ago(14) < d);
    }

    #[test]
    fn season_from_title() {
        let eps = [ep(1, 3, "Grenade"), ep(2, 3, "Something Else")];
        with_ctx(&eps, |ctx| {
            assert_eq!(season_by_title(ctx, 3, &norm("03 - Grenade")), Some(1));
            assert_eq!(season_by_title(ctx, 3, &norm("03")), None);
        });
    }

    #[test]
    fn shifted_numbering_is_detected() {
        let eps = [ep(1, 1, "Blood Between Brothers"), ep(1, 3, "The Death Pillar"), ep(1, 5, "Brothers")];
        with_ctx(&eps, |ctx| {
            let other = other_episode_titled(ctx, 1, 3, &norm("03 - Blood Between Brothers")).unwrap();
            assert_eq!(other.number, Some(1));
            // correct title → fine
            assert!(other_episode_titled(ctx, 1, 3, &norm("03 - The Death Pillar")).is_none());
            // one-word title only counts as the whole name
            assert!(other_episode_titled(ctx, 1, 3, &norm("03 - The Pavlovich Brothers")).is_none());
            assert!(other_episode_titled(ctx, 1, 3, &norm("03 - Brothers")).is_some());
        });
    }
}

#[cfg(test)]
mod virtual_tests {
    use super::*;

    #[test]
    fn a_torrents_files_are_collected_as_a_folders() {
        let root = torrent_root("ABC1");
        set_virtual(&root, &["Show.S05.1080p-X/Show.S05E01.1080p-X.mkv".into(), "Show.S05.1080p-X/Show.S05E02.1080p-X.mkv".into(), "Show.S05.1080p-X/Show.S05E01.1080p-X.cs.srt".into(), "Show.S05.1080p-X/readme.txt".into()]);
        let rules = Rules::new(&[], &[]).unwrap();
        let (groups, _) = collect(std::slice::from_ref(&root), &rules).unwrap();
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!(g.hint.name.to_lowercase(), "show");
        assert_eq!(g.files.len(), 2, "{:?}", g.files);
        assert!(list_dir(&root.join("Show.S05.1080p-X")).unwrap().iter().any(|p| p.ends_with("Show.S05E01.1080p-X.cs.srt")));
        forget_virtual(&root);
        assert!(!virtual_dir(&root));
    }
}

#[cfg(test)]
mod subs_dir_tests {
    use super::*;

    #[test]
    fn subtitles_in_subs_belong_to_the_video_above() {
        let dir = std::env::temp_dir().join(format!("episodist-subs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Show").join("Season 4").join("Subs")).unwrap();
        let season = dir.join("Show").join("Season 4");
        std::fs::write(season.join("01 - One.mkv"), "").unwrap();
        std::fs::write(season.join("Subs").join("01 - One.cs.idx"), "").unwrap();
        std::fs::write(season.join("Subs").join("01 - One.cs.sub"), "").unwrap();
        assert_eq!(video_for_subtitle(&season.join("Subs").join("01 - One.cs.idx")), Some(season.join("01 - One.mkv")));
        let rules = Rules::new(&[], &[]).unwrap();
        let (groups, _) = collect(std::slice::from_ref(&season), &rules).unwrap();
        assert_eq!(groups.len(), 1, "{:?}", groups.iter().map(|g| &g.dir).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
