//! Reading season / episode numbers and show names from file and folder names.
// SPDX-License-Identifier: GPL-3.0-or-later

use regex::{Captures, Regex};
use std::sync::LazyLock;

/// Season / episode numbers found in a file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeRef {
    pub season: Option<u32>,
    pub episodes: Vec<u32>,
}

/// What we know about a show from a folder or file name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShowHint {
    pub name: String,
    pub year: Option<i32>,
    /// Known id (from config.json or --show-id)
    pub tvmaze_id: Option<u64>,
}

fn re(s: &str) -> Regex {
    Regex::new(s).unwrap_or_else(|e| panic!("invalid built-in regex {s}: {e}"))
}

/// Dots, underscores, tabs, non-breaking spaces → space; en/em dash → '-'; single spaces.
pub fn normalize(s: &str) -> String {
    let replaced: String = s
        .chars()
        .map(|c| match c {
            '.' | '_' | '\t' | '\u{a0}' => ' ',
            '–' | '—' => '-',
            c => c,
        })
        .collect();
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------- rules

enum Kind {
    /// groups: s, e, optional x (more episodes: "E02E03", "-E03")
    SeasonEpisode,
    /// group e only
    EpisodeOnly,
}

struct Rule {
    re: Regex,
    kind: Kind,
    /// Text before the match can be the show name ("Nocturne 2026 S01E08 …")
    marks_show: bool,
}

/// Rules for reading file and folder names: built-in ones plus custom ones from config.json.
pub struct Rules {
    episode: Vec<Rule>,
    season_dirs: Vec<Regex>,
}

/// Season folders: "Season 1", "Season 01", "S01", "S1", "Série 2", "Řada 3", "1. série", "Specials" …
const SEASON_DIRS: &[&str] = &[
    r"(?i)^(?:season|series|s[ée]rie|serie|staffel|saison|temporada|seizoen|sezona|sez[óo]na|stagione|[řr]ada|s) ?-? ?0*(?P<s>\d{1,3})$",
    r"(?i)^0*(?P<s>\d{1,3}) ?(?:s[ée]rie|serie|[řr]ada|season|sezona|sez[óo]na)$",
];
static SPECIALS_DIR: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:specials?|speci[áa]ly)$"));

// Built-in episode rules, tried in this order (after the "1.23" rule, see `parse_episode`).
const EPISODE_RULES: &[(&str, bool)] = &[
    // S01E05, s1e5, S01 E05, S01--E05, S01E01E02, S01E01-E03
    (r"(?i)(?:^|[^a-z0-9])s(?P<s>\d{1,3})[ -]*e(?P<e>\d{1,4})(?P<x>(?:[ -]*e\d{1,4})*)(?:[^0-9]|$)", true),
    // se01e05, se1ep1, se01xep01
    (r"(?i)(?:^|[^a-z0-9])se(?P<s>\d{1,3}) ?(?:xep|ep|e|x) ?(?P<e>\d{1,4})(?:[^0-9]|$)", true),
    // S01 D05 (díl)
    (r"(?i)(?:^|[^a-z0-9])s(?P<s>\d{1,3}) ?d(?P<e>\d{1,4})(?:[^0-9]|$)", true),
    // 1x05, 01x05, s1x05
    (r"(?i)(?:^|[^a-z0-9])s?(?P<s>\d{1,2})x(?P<e>\d{2,3})(?:[^0-9]|$)", true),
    // 1e05
    (r"(?i)(?:^|[^a-z0-9])(?P<s>\d{1,2})e(?P<e>\d{2,3})(?:[^0-9]|$)", true),
    // Season 1 Episode 5, Série 1 díl 5, Řada 1, epizoda 5
    (r"(?i)(?:season|series|s[ée]rie|[řr]ada) ?(?P<s>\d{1,3}) ?[-,]? ?(?:episode|epizoda|d[ií]l|ep) ?(?P<e>\d{1,4})", true),
    // 1. série, 5. díl
    (r"(?i)(?:^|[^a-z0-9])(?P<s>\d{1,3}) (?:s[ée]rie|serie|[řr]ada) ?[-,]? ?(?P<e>\d{1,4}) (?:d[ií]l|epizoda)(?:[^a-z]|$)", true),
];
// Episode first, season second: "Episode 5 - Season 1"
const EPISODE_SEASON_RULE: &str = r"(?i)(?:^|[^a-z0-9])(?:episode|epizoda|d[ií]l|ep|e) ?(?P<e>\d{1,4}) ?[-,] ?(?:season|series|s[ée]rie|[řr]ada) ?(?P<s>\d{1,3})";
const EPISODE_ONLY_RULES: &[&str] = &[
    // 5. díl, 5. epizoda
    r"(?i)(?:^|[^a-z0-9])(?P<e>\d{1,4}) (?:d[ií]l|epizoda)(?:[^a-z]|$)",
    // Episode 5, Ep 5, Díl 5, Epizoda 5
    r"(?i)(?:^|[^a-z0-9])(?:episode|epizoda|ep|d[ií]l) ?(?P<e>\d{1,4})(?:[^0-9]|$)",
    // E05
    r"(?i)(?:^|[^a-z0-9])e(?P<e>\d{1,4})(?:[^0-9]|$)",
    // "05 - Title", "05-Title", "05 Title", "05. Title", "05) Title", "05: Title"
    r"^(?P<e>\d{1,3})(?: ?[-:)] ?| |$)",
    // "Show - 05 - Title"
    r" - (?P<e>\d{1,3})(?: - |$)",
];
// "1.23 Title" – only when the season matches the folder (checked on the raw name).
static DOT_RULE: LazyLock<Regex> = LazyLock::new(|| re(r"^(?P<s>\d{1,2})\.(?P<e>\d{2})(?:[ ._-]|$)"));

static DEFAULT_RULES: LazyLock<Rules> = LazyLock::new(|| Rules::new(&[], &[]).expect("built-in rules"));

/// The built-in rules (no custom patterns).
pub fn default_rules() -> &'static Rules {
    &DEFAULT_RULES
}

impl Rules {
    /// `custom_episode`: regexes with named groups `e` and optionally `s` (tried first).
    /// `custom_season_dirs`: folder templates like "Řada {season}" (tried first).
    pub fn new(custom_episode: &[String], custom_season_dirs: &[String]) -> Result<Rules, String> {
        let mut episode = Vec::new();
        for p in custom_episode {
            let r = Regex::new(&format!("(?i){p}")).map_err(|e| format!("invalid pattern {p}: {e}"))?;
            if !r.capture_names().any(|n| n == Some("e")) {
                return Err(format!("pattern {p} needs a group named e: (?P<e>\\d+)"));
            }
            let kind = if r.capture_names().any(|n| n == Some("s")) { Kind::SeasonEpisode } else { Kind::EpisodeOnly };
            episode.push(Rule { re: r, kind, marks_show: false });
        }
        for (p, marks_show) in EPISODE_RULES {
            episode.push(Rule { re: re(p), kind: Kind::SeasonEpisode, marks_show: *marks_show });
        }
        episode.push(Rule { re: re(EPISODE_SEASON_RULE), kind: Kind::SeasonEpisode, marks_show: false });
        for p in EPISODE_ONLY_RULES {
            episode.push(Rule { re: re(p), kind: Kind::EpisodeOnly, marks_show: false });
        }

        let mut season_dirs = Vec::new();
        for t in custom_season_dirs {
            season_dirs.push(season_template_regex(t)?);
        }
        season_dirs.extend(SEASON_DIRS.iter().map(|p| re(p)));
        Ok(Rules { episode, season_dirs })
    }

    /// Season number of a folder like "Season 1"; Specials = 0.
    pub fn season_from_dir(&self, name: &str) -> Option<u32> {
        let n = normalize(name);
        if SPECIALS_DIR.is_match(&n) {
            return Some(0);
        }
        self.season_dirs
            .iter()
            .find_map(|r| r.captures(&n))
            .and_then(|c| c["s"].parse().ok())
    }

    /// Season / episode in a file name (without extension).
    /// `dir_season`: season known from the folder; `show`: show name to ignore in the file name.
    pub fn parse_episode(&self, stem: &str, dir_season: Option<u32>, show: Option<&str>) -> Option<EpisodeRef> {
        if let (Some(c), Some(ds)) = (DOT_RULE.captures(stem), dir_season) {
            let s: u32 = c["s"].parse().ok()?;
            if s == ds {
                return Some(EpisodeRef { season: Some(s), episodes: vec![c["e"].parse().ok()?] });
            }
        }
        let n = strip_show(&normalize(stem), show);
        self.episode.iter().find_map(|rule| rule.re.captures(&n).and_then(|c| episode_from(&rule.kind, &c)))
    }

    /// Show name from the start of a file name: "nocturne.2026.s01e08.1080p" → "nocturne" (2026).
    pub fn show_from_filename(&self, stem: &str) -> Option<ShowHint> {
        let n = normalize(stem);
        let m = self
            .episode
            .iter()
            .filter(|r| r.marks_show)
            .find_map(|r| r.re.captures(&n))?
            .get(0)?;
        show_hint_from_prefix(&n[..m.start()])
    }

    /// Release folder "Nocturne.S01.1080p.WEB-DL-NTb" or "Nocturne.S01E05.1080p…" → show and season.
    pub fn release_dir(&self, name: &str) -> Option<(ShowHint, u32)> {
        static RELEASE: LazyLock<Regex> =
            LazyLock::new(|| re(r"(?i)^(?P<show>.+?) s(?P<s>\d{1,2})(?:[ -]*e\d{1,4})*(?: |$)"));
        let n = normalize(name);
        let c = RELEASE.captures(&n)?;
        Some((show_hint_from_prefix(&c["show"])?, c["s"].parse().ok()?))
    }
}

fn episode_from(kind: &Kind, c: &Captures) -> Option<EpisodeRef> {
    let first: u32 = c.name("e")?.as_str().parse().ok()?;
    match kind {
        Kind::EpisodeOnly => Some(EpisodeRef { season: None, episodes: vec![first] }),
        Kind::SeasonEpisode => {
            let season = c.name("s").and_then(|s| s.as_str().parse().ok());
            let rest = c.name("x").map_or("", |m| m.as_str());
            static EXTRA: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)e(\d{1,4})"));
            let extra: Vec<u32> = EXTRA.captures_iter(rest).filter_map(|m| m[1].parse().ok()).collect();
            let episodes = if extra.len() == 1 && rest.contains('-') && extra[0] > first {
                (first..=extra[0]).collect() // S01E01-E03 = 1, 2, 3
            } else {
                std::iter::once(first).chain(extra).collect()
            };
            Some(EpisodeRef { season, episodes })
        }
    }
}

/// Remove the show name from the start of the file name, and its 3+ digit numbers anywhere
/// ("1923 S01E03" must not be read as season 19, episode 23).
fn strip_show(n: &str, show: Option<&str>) -> String {
    let Some(show) = show.map(normalize).filter(|s| !s.is_empty()) else {
        return n.to_string();
    };
    let mut out = match n.get(..show.len()) {
        Some(head) if head.to_lowercase() == show.to_lowercase() => n[show.len()..].to_string(),
        _ => n.to_string(),
    };
    static NUM: LazyLock<Regex> = LazyLock::new(|| re(r"\d{3,}"));
    for m in NUM.find_iter(&show) {
        out = re(&format!(r"\b{}\b", m.as_str())).replace_all(&out, "").into_owned();
    }
    out.trim_start_matches([' ', '-', ':', ',']).trim_end().to_string()
}

static GROUP_TAG: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:\[[^\]]*\] ?)+"));
static TRAILING_YEAR: LazyLock<Regex> = LazyLock::new(|| re(r"^(?P<name>.+?) ?[(\[]?(?P<y>(?:19|20)\d{2})[)\]]?$"));

/// "Nocturne 2026 " → Nocturne (2026); "[Group] Show - " → Show
fn show_hint_from_prefix(prefix: &str) -> Option<ShowHint> {
    let p = GROUP_TAG.replace(prefix.trim(), "");
    // tags in brackets after the name, but a year ("Show [HDTV 720p][", "Show / (2026)(ENG)[1080p]")
    static TAIL_TAG: LazyLock<Regex> = LazyLock::new(|| re(r"(?:\s*(?:\[[^\]]*\]|\((?:[^)0-9][^)]*|\d{0,3}|\d{5,})\)|\[|\(|/|\|))+\s*$"));
    let p = TAIL_TAG.replace(p.trim(), "");
    let p = p.trim().trim_end_matches(['-', '(', '[', ',', ' ', '/', '|']).trim();
    if !p.chars().any(char::is_alphanumeric) {
        return None;
    }
    if let Some(c) = TRAILING_YEAR.captures(p) {
        return Some(ShowHint { name: c["name"].to_string(), year: c["y"].parse().ok(), tvmaze_id: None });
    }
    Some(ShowHint { name: p.to_string(), year: None, tvmaze_id: None })
}

static YEAR_SUFFIX: LazyLock<Regex> = LazyLock::new(|| re(r"[(\[]\s*((?:19|20)\d{2})\s*[)\]]\s*$"));

/// Show folder name: "Nocturne", "Doctor Who (2005)"
pub fn parse_show_dir(name: &str) -> ShowHint {
    let s = name.trim();
    match YEAR_SUFFIX.captures(s) {
        Some(c) => ShowHint {
            name: s[..c.get(0).unwrap().start()].trim().to_string(),
            year: c[1].parse().ok(),
            tvmaze_id: None,
        },
        None => ShowHint { name: s.to_string(), year: None, tvmaze_id: None },
    }
}

/// "Řada {season}" → regex matching "Řada 1", "Řada 01" (case-insensitive, on the normalized name).
fn season_template_regex(t: &str) -> Result<Regex, String> {
    let t = normalize(t);
    let mut pat = String::from("(?i)^");
    let mut rest = t.as_str();
    let mut has_season = false;
    while let Some(i) = rest.find('{') {
        pat.push_str(&regex::escape(&rest[..i]));
        let end = rest[i..].find('}').ok_or_else(|| format!("missing }} in {t}"))? + i;
        match &rest[i + 1..end] {
            "season" | "season:2" => {
                if has_season {
                    return Err(format!("{{season}} twice in {t}"));
                }
                has_season = true;
                pat.push_str(r"0*(?P<s>\d{1,3})");
            }
            other => return Err(format!("unknown placeholder {{{other}}} in folder pattern {t}")),
        }
        rest = &rest[end + 1..];
    }
    pat.push_str(&regex::escape(rest));
    pat.push('$');
    if !has_season {
        return Err(format!("folder pattern {t} needs {{season}}"));
    }
    Regex::new(&pat).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> &'static Rules {
        default_rules()
    }
    fn ep(s: Option<u32>, e: &[u32]) -> Option<EpisodeRef> {
        Some(EpisodeRef { season: s, episodes: e.to_vec() })
    }
    fn p(stem: &str) -> Option<EpisodeRef> {
        rules().parse_episode(stem, None, None)
    }

    #[test]
    fn season_dirs() {
        let r = rules();
        for (name, s) in [
            ("Season 1", Some(1)),
            ("Season 01", Some(1)),
            ("season.2", Some(2)),
            ("S02", Some(2)),
            ("S1", Some(1)),
            ("Série 3", Some(3)),
            ("Serie 3", Some(3)),
            ("1. série", Some(1)),
            ("2. řada", Some(2)),
            ("Řada 4", Some(4)),
            ("Specials", Some(0)),
            ("Season 0", Some(0)),
            ("Nocturne", None),
            ("Desktop", None),
            ("Downloads", None),
        ] {
            assert_eq!(r.season_from_dir(name), s, "{name}");
        }
    }

    #[test]
    fn custom_season_dir() {
        let r = Rules::new(&[], &["Kniha {season}".into()]).unwrap();
        assert_eq!(r.season_from_dir("Kniha 02"), Some(2));
        assert_eq!(r.season_from_dir("Season 3"), Some(3)); // built-in still works
        assert!(Rules::new(&[], &["Kniha".into()]).is_err());
    }

    #[test]
    fn show_dirs() {
        assert_eq!(parse_show_dir("Nocturne").name, "Nocturne");
        let h = parse_show_dir("Doctor Who (2005)");
        assert_eq!((h.name.as_str(), h.year), ("Doctor Who", Some(2005)));
        let h = parse_show_dir("1923");
        assert_eq!((h.name.as_str(), h.year), ("1923", None));
    }

    #[test]
    fn season_and_episode() {
        assert_eq!(p("nocturne.2026.s01e08.1080p.web.h264-cakes"), ep(Some(1), &[8]));
        assert_eq!(p("nocturne.2026.s01e07.1080p.web.h264-cakes[EZTVx.to]"), ep(Some(1), &[7]));
        assert_eq!(p("Nocturne S01E02 For Such a Time as This 1080p ATVP WEB-DL DDP5 1 H 264-NTb"), ep(Some(1), &[2]));
        assert_eq!(p("Show S01E01E02"), ep(Some(1), &[1, 2]));
        assert_eq!(p("Show S01E01-E03 720p"), ep(Some(1), &[1, 2, 3]));
        assert_eq!(p("Show S01--E04"), ep(Some(1), &[4]));
        assert_eq!(p("Show - S01 - E05"), ep(Some(1), &[5]));
        assert_eq!(p("Show.S01.E06"), ep(Some(1), &[6]));
        assert_eq!(p("Show 2x05 Title"), ep(Some(2), &[5]));
        assert_eq!(p("Show s2x05"), ep(Some(2), &[5]));
        assert_eq!(p("Show 3e23"), ep(Some(3), &[23]));
        assert_eq!(p("Show se01e05"), ep(Some(1), &[5]));
        assert_eq!(p("Show se1ep1"), ep(Some(1), &[1]));
        assert_eq!(p("Show se01xep01"), ep(Some(1), &[1]));
        assert_eq!(p("Show Season 1 Episode 4"), ep(Some(1), &[4]));
        assert_eq!(p("Show Episode 4 - Season 2"), ep(Some(2), &[4]));
        assert_eq!(p("Seriál S01 D05"), ep(Some(1), &[5]));
        assert_eq!(p("Seriál 1. série, 5. díl"), ep(Some(1), &[5]));
        assert_eq!(p("Seriál Série 2 díl 3"), ep(Some(2), &[3]));
    }

    #[test]
    fn episode_only() {
        for name in [
            "01 - Lazarus, Come Forth!",
            "01-Lazarus",
            "01 Lazarus",
            "01. Lazarus",
            "01) Lazarus",
            "01: Lazarus",
            "1 - Lazarus",
            "01\u{a0}–\u{a0}Lazarus",
            "Show - 01 - Lazarus",
            "Show Ep 1",
            "Show Episode 1",
            "Seriál 1. díl",
            "Seriál Díl 1",
            "Seriál dil 01",
            "Seriál 1. epizoda",
            "Seriál E01",
        ] {
            assert_eq!(p(name), ep(None, &[1]), "{name}");
        }
    }

    #[test]
    fn traps() {
        assert_eq!(p("1920x1080 sample"), None);
        assert_eq!(p("No numbers here"), None);
        assert_eq!(p("Movie 1080p x264 DDP5.1"), None);
        assert_eq!(p("Show 2026 1080p"), None);
    }

    #[test]
    fn dot_rule_needs_folder_season() {
        let r = rules();
        assert_eq!(r.parse_episode("1.23 Title", Some(1), None), ep(Some(1), &[23]));
        // folder season differs → it is just "episode 1"
        assert_eq!(r.parse_episode("1.23 Title", Some(2), None), ep(None, &[1]));
    }

    #[test]
    fn show_name_with_numbers() {
        let r = rules();
        assert_eq!(r.parse_episode("1923 S01E03", Some(1), Some("1923")), ep(Some(1), &[3]));
        assert_eq!(r.parse_episode("1923 - 05 - Title", Some(1), Some("1923")), ep(None, &[5]));
        assert_eq!(r.parse_episode("24 - 05 - Title", Some(1), Some("24")), ep(None, &[5]));
    }

    #[test]
    fn show_from_filename() {
        let r = rules();
        let h = r.show_from_filename("nocturne.2026.s01e08.1080p.web.h264-cakes").unwrap();
        assert_eq!((h.name.as_str(), h.year), ("nocturne", Some(2026)));
        let h = r.show_from_filename("Nocturne S01E02 For Such a Time as This 1080p").unwrap();
        assert_eq!((h.name.as_str(), h.year), ("Nocturne", None));
        let h = r.show_from_filename("[SubGroup] Some Show - S02E05 [1080p]").unwrap();
        assert_eq!(h.name, "Some Show");
        let h = r.show_from_filename("Doctor.Who.(2005).2x05").unwrap();
        assert_eq!((h.name.as_str(), h.year), ("Doctor Who", Some(2005)));
        assert_eq!(r.show_from_filename("05 - Solitude"), None);
        assert_eq!(r.show_from_filename("S01E05"), None);
    }

    #[test]
    fn release_dirs() {
        let r = rules();
        let (h, s) = r.release_dir("Nocturne.S01.1080p.ATVP.WEB-DL-NTb").unwrap();
        assert_eq!((h.name.as_str(), s), ("Nocturne", 1));
        let (h, s) = r.release_dir("Nocturne.2026.S01E05.1080p").unwrap();
        assert_eq!((h.name.as_str(), h.year, s), ("Nocturne", Some(2026), 1));
        assert_eq!(r.release_dir("Downloads"), None);
        assert_eq!(r.release_dir("Season 1"), None);
    }

    #[test]
    fn custom_episode_rule() {
        let r = Rules::new(&[r"part (?P<e>\d+)".into()], &[]).unwrap();
        assert_eq!(r.parse_episode("Show Part 3", Some(1), None), ep(None, &[3]));
        assert!(Rules::new(&["no group".into()], &[]).is_err());
    }
}
