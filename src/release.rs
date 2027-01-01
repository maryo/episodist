//! Releases found for a show: what their names say (quality, source, codec, group; an episode
//! or a whole season), whether they are what is wanted, and which to take for a season.
//!
//! The rules (agreed with the user): only the qualities allowed, in their order; a whole season
//! in one quality (the first allowed one in which every missing episode is there, as a season
//! pack or one by one), else nothing is picked and the user decides; within a quality, one
//! group for all episodes when there is one (the one already in the library first), a season
//! pack when there is one; then preferred groups, source, codec, original audio, seeders.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::naming::norm;
use crate::prowlarr::Release;
use std::collections::BTreeSet;
use std::sync::LazyLock;

/// What a release's name says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// Where who signed it releases, said beside the signature ("byMe7alh [MIRCrew]":
    /// "MIRCrew"; the group is who signed it): only shown, not what tells options apart
    pub community: Option<String>,
    /// "2160p", "1440p", "1080p", "720p", "576p", "480p", "?" (no resolution said)
    pub quality: Option<&'static str>,
    /// "WEB-DL", "WEBRip", "WEB", "BluRay", "HDTV", "DVD"
    pub source: Option<&'static str>,
    /// "H.264", "H.265", "AV1", "XviD"
    pub codec: Option<&'static str>,
    /// The group at its end ("NTb" of "…H264-NTb")
    pub group: Option<String>,
    /// The show's name it starts with
    pub show: Option<String>,
    pub season: Option<u32>,
    /// Several seasons in one ("S01-S03": 1 to 3; "Complete Series": 1 to `u32::MAX`), `season`
    /// the first of them
    pub seasons: Option<(u32, u32)>,
    /// Its episodes (empty: a whole season)
    pub episodes: Vec<u32>,
    /// Dubbed (an original sound track is preferred)
    pub dubbed: bool,
    /// The languages its name says its sound is in ("german", "czech"; none said: none)
    pub languages: Vec<&'static str>,
    /// Several sound tracks (MULTi, DUAL, German.DL): the original among them
    pub multi: bool,
    /// 10-bit video (a TV may have to convert it: 8-bit preferred)
    pub ten_bit: bool,
    /// Dolby Vision (alone, or with HDR10 for what lacks it: `hdr10` too)
    pub dolby_vision: bool,
    /// HDR10 (or HDR10+): what every HDR player shows
    pub hdr10: bool,
    /// Encoded by its group ("x264", "x265": an encoder's name), not the stream or disc as it
    /// came ("H.264", "H 265")
    pub encoded: bool,
}

/// Sound languages as release names say them: (word, language). Only words that are not
/// ordinary ones ("it", "de" left out).
const LANGUAGE_WORDS: &[(&str, &str)] = &[
    ("english", "english"), ("eng", "english"),
    ("german", "german"), ("deutsch", "german"), ("ger", "german"),
    ("french", "french"), ("fre", "french"), ("fra", "french"), ("truefrench", "french"), ("vff", "french"), ("vf2", "french"), ("vfq", "french"), ("vf", "french"),
    ("italian", "italian"), ("ita", "italian"),
    ("spanish", "spanish"), ("castellano", "spanish"), ("latino", "spanish"), ("esp", "spanish"), ("spa", "spanish"),
    ("czech", "czech"), ("cz", "czech"), ("cze", "czech"), ("czdub", "czech"), ("dabing", "czech"),
    ("slovak", "slovak"), ("svk", "slovak"),
    ("polish", "polish"), ("pldub", "polish"), ("dubpl", "polish"), ("lektor", "polish"),
    ("russian", "russian"), ("rus", "russian"),
    ("hungarian", "hungarian"), ("hun", "hungarian"),
    ("portuguese", "portuguese"), ("dublado", "portuguese"),
    ("dutch", "dutch"), ("flemish", "dutch"),
    ("turkish", "turkish"), ("japanese", "japanese"), ("korean", "korean"), ("hindi", "hindi"),
    ("swedish", "swedish"), ("danish", "danish"), ("norwegian", "norwegian"), ("finnish", "finnish"),
];

/// A sound track's language code ("en", "cze") as the names say languages ("english", "czech").
fn language_of_code(code: &str) -> Option<&'static str> {
    Some(match code.to_lowercase().as_str() {
        "en" | "eng" => "english",
        "cs" | "cze" | "ces" => "czech",
        "sk" | "slo" | "slk" => "slovak",
        "de" | "ger" | "deu" => "german",
        "fr" | "fre" | "fra" => "french",
        "it" | "ita" => "italian",
        "es" | "spa" => "spanish",
        "pl" | "pol" => "polish",
        "ru" | "rus" => "russian",
        "hu" | "hun" => "hungarian",
        "pt" | "por" => "portuguese",
        "nl" | "dut" | "nld" => "dutch",
        "tr" | "tur" => "turkish",
        "ja" | "jpn" => "japanese",
        "ko" | "kor" => "korean",
        "hi" | "hin" => "hindi",
        "sv" | "swe" => "swedish",
        "da" | "dan" => "danish",
        "no" | "nor" | "nb" | "nob" => "norwegian",
        "fi" | "fin" => "finnish",
        _ => return None,
    })
}

impl Info {
    /// Its codec as said to people: "x264", "x265" when its group encoded it (not the stream or
    /// disc as it came: judged by its bit rate alone), else "H.264", "H.265"…
    pub fn codec_label(&self) -> Option<&'static str> {
        match (self.codec, self.encoded) {
            (Some("H.264"), true) => Some("x264"),
            (Some("H.265"), true) => Some("x265"),
            (c, _) => c,
        }
    }

    /// The dynamic ranges it plays in: "SDR", "HDR10", "Dolby Vision" (Dolby Vision with HDR10
    /// beside: both, whichever a player has).
    pub fn ranges(&self) -> Vec<&'static str> {
        match (self.dolby_vision, self.hdr10) {
            (true, true) => vec!["HDR10", "Dolby Vision"],
            (true, false) => vec!["Dolby Vision"],
            (false, true) => vec!["HDR10"],
            (false, false) => vec!["SDR"],
        }
    }

    /// What its picture is besides its resolution, source and codec: "HDR10", "Dolby Vision",
    /// "DV HDR10", "10bit" (said only when its name says so).
    pub fn picture_kind(&self) -> Option<&'static str> {
        match (self.dolby_vision, self.hdr10) {
            (true, true) => Some("DV HDR10"),
            (true, false) => Some("Dolby Vision"),
            (false, true) => Some("HDR10"),
            (false, false) if self.ten_bit && self.codec == Some("H.265") => Some("10bit"),
            _ => None,
        }
    }

    /// Where its sound is in the languages wanted (`sounds`: "original", "czech", "any"; best
    /// first): the first one it has. The original is always fine as the last resort (after
    /// them all: offered, never taken by itself). None: none of them, nor the original.
    pub fn sound_rank(&self, sounds: &[String], original: Option<&str>) -> Option<usize> {
        let at = sounds.iter().position(|s| match s.to_lowercase().as_str() {
            "original" => self.has_original(original),
            "any" => true,
            l => self.has_language(l, original),
        });
        at.or_else(|| self.has_original(original).then_some(sounds.len()))
    }

    /// Whether its sound has the language `l` ("czech"): said in its name, or the original one
    /// when it is that (a release names no language then).
    pub fn has_language(&self, l: &str, original: Option<&str>) -> bool {
        let l = l.to_lowercase();
        self.languages.iter().any(|x| *x == l) || (original.is_some_and(|o| o.eq_ignore_ascii_case(&l)) && self.has_original(original))
    }

    /// Whether its sound has the show's original language (`original`: TVmaze's, "English").
    /// Several tracks, or no language said (a scene release in its original one), or the
    /// original one said: yes; only other languages, or dubbed alone: no.
    pub fn has_original(&self, original: Option<&str>) -> bool {
        if self.multi {
            return true;
        }
        let original = original.map(str::to_lowercase);
        if self.languages.is_empty() {
            // "DUBBED" without saying into which: not the original
            return !self.dubbed;
        }
        original.is_some_and(|o| self.languages.iter().any(|l| *l == o))
    }
}

impl Info {
    pub fn is_season_pack(&self) -> bool {
        self.season.is_some() && self.episodes.is_empty()
    }

    /// Whether it is (or has) this season.
    pub fn has_season(&self, season: u32) -> bool {
        match self.seasons {
            Some((a, b)) => (a..=b).contains(&season),
            None => self.season == Some(season),
        }
    }

    /// How many seasons it has (none known: 1; a complete series: not known, None).
    pub fn season_count(&self) -> Option<u32> {
        match self.seasons {
            Some((_, u32::MAX)) => None,
            Some((a, b)) => Some(b - a + 1),
            None => Some(1),
        }
    }
}

/// The words of a name, lower case ("The.Show.S01E02.1080p.WEB-DL" → the, show, s01e02, 1080p, web, dl).
fn words(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// A group in a bracket at the end ("… [QxR]"); not a site's tag ("[eztv]") nor a quality or
/// other mark ("[1080p]").
fn bracket_group(name: &str) -> Option<String> {
    static END: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[([\p{L}\p{N}][\p{L}\p{N}_-]*)\]\s*(?:\.(?:mkv|mp4|avi))?\s*$").unwrap());
    let g = END.captures(name.trim())?[1].to_string();
    (!not_a_group(&g)).then_some(g)
}

/// Words of what a release is (not of a title): a quality, a codec, a source, its sound, its
/// language and subtitles.
const TECH_WORDS: &str = r"\d{3,4}[pi]|4k|uhd|[hx][ .]?26[45]|hevc|avc|av1|xvid|divx|web|web-?dl|webrip|(?:web|dl|bd|dvd)?mux|(?:web-?)?(?:dl|bd|br|dvd|hd|hdtv|tv|sat|cam|ts|vhs)?rip|bluray|blu-ray|hdtv|dvd|[a-z]?subs?|multi-?subs?|ita|eng|multi|dual|dub|aac\w*|e?ac3|dts\w*|ddp?(?:\d[\d.]*)?|dd\+|truehd|atmos|flac|mp3|opus|\d{1,2}[- ]?bits?|hdr(?:10(?:\+|plus)?)?|\d(?:[.,]\d)?ch|bits?|(?:ukr|rus|eng|ita|ger|fre|fra|spa|esp|pol|cze|jap|jpn|kor|chi|hin|tur|ara)+|re-?enc(?:ode)?|handmade|dvd\d{1,2}|dvdr|bd\d{2}|aud|hvec|[mda]vo|dv[ .]?p\d|p[5-8]|dv|sdr|vost\w*|subfrench|lektor|napisy\w*|dubb?pl";

/// Something of a release in a name (not of a title): one of its words, or a bracket.
static TECH: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(&format!(r"(?i)\b(?:{TECH_WORDS})\b|[\[\]]")).unwrap());

/// What is never a group, whichever way it stands where one would: a word of what a release is
/// ("1080p", "WEB", "AAC", "HDR"), a site's tag ("eztv"), an episode's mark ("S01E05"), a number,
/// a checksum ("[DF5E813A]"), what describes a release ("Complete", "Repack"), a word after a dash
/// that belongs to the one before ("WEB-DL", "DTS-HD", "AAC-EN"), what stands for no group
/// ("Anonymous"), an extension.
fn not_a_group(g: &str) -> bool {
    tech_word(g)
        || tech_word(g.split(' ').next().unwrap_or(g))
        || g.contains('-') && g.split('-').all(|w| tech_word(w) || not_a_group_after_dash(w))
        || not_a_group_after_dash(g)
}

/// A word of what a release is, or where it came from: "1080p", "HEVC", "Ita", "PrimeWire"
/// (not of an episode's title).
pub fn release_word(w: &str) -> bool {
    let lower = w.to_lowercase();
    tech_word(w) || SITES.contains(&lower.as_str()) || LANGUAGE_WORDS.iter().any(|(word, _)| *word == lower)
}

/// A word of what a release is ("1080p", "HEVC", "MultiSubs").
fn tech_word(w: &str) -> bool {
    static WORD: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(&format!(r"(?i)^(?:{TECH_WORDS})$")).unwrap());
    WORD.is_match(w)
}

/// What is never a group after a dash: `not_a_group` but a group named as a word of what a
/// release is ("x265-HEVC").
fn not_a_group_after_dash(g: &str) -> bool {
    const NAMED_SO: &[&str] = &["hevc"];
    // (said where a group would be, yet none: a language, a service, what describes the release,
    // what stands for no group)
    const OTHERS: &[&str] = &[
        "dl", "hd", "sd", "fhd", "ma", "x", "es", "en", "cat", "ger", "fra", "fre", "pl", "ru", "bit", "rip", "audio", "mkv", "mp4", "avi", "the", "anonymous", "nogroup", "notag", "nogrp", "ngrp", "unknown", "uploader", "mixed",
        "fiona9", "alusia", "toalien", "original", "castellano", "latino", "espanol", "español", "dubbed", "netflix", "amazon", "amzn", "nf", "dsnp", "disney", "hmax", "hbo", "atvp", "appletv", "hulu",
        "crunchyroll", "skyshowtime", "paramount", "peacock",
    ];
    let lower = g.to_lowercase();
    let first = g.split(' ').next().unwrap_or(g);
    let first_lower = first.to_lowercase();
    static SIZE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^\d+(?:[.,]\d+)?\s?(?:[kmg]i?b)$").unwrap());
    if NAMED_SO.contains(&lower.as_str()) {
        return false;
    }
    (first != g && tech_word(first))
        || OTHERS.contains(&lower.as_str())
        || OTHERS.contains(&first_lower.as_str())
        || DESCRIPTIONS.contains(&lower.as_str())
        || SITES.contains(&first_lower.as_str())
        || LANGUAGE_WORDS.iter().any(|(w, _)| *w == lower)
        || g.chars().count() == 1
        || SIZE.is_match(g)
        || SITES.contains(&lower.as_str())
        || EPISODE_MARK.is_match(first)
        || g.chars().all(|c| c.is_ascii_digit())
        || g.len() == 8 && g.chars().all(|c| c.is_ascii_hexdigit()) && g.chars().any(|c| c.is_ascii_digit())
}

/// A group after a dash with spaces, at the end ("… 1080p BrRip H264 - YIFY"), after something
/// of a release (not an episode's title: "S01E01 - Pilot").
fn spaced_group(name: &str) -> Option<String> {
    static SPACED: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s[-~]\s*([\p{L}\p{N}]+(?:[_-][\p{L}\p{N}]+)?)\s*(?:\.(?:mkv|mp4|avi))?\s*$").unwrap());
    let c = SPACED.captures(name.trim())?;
    let at = c.get(0)?.start();
    // (a word of a release, a bracket not enough: "[KH] Show - 14.5 - Debriefing")
    static SEASON_SAID: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\b(?:season|s\d{1,2})\b").unwrap());
    let before = &name.trim()[..at];
    // (or a season said, no episode: "Season 1 2 3 4 - threesixtyp", "Season 1 Complete - ChameE")
    (TECH.find_iter(before).any(|m| !m.as_str().starts_with(['[', ']'])) || SEASON_SAID.is_match(before) && !EPISODE_SAID.is_match(before)).then_some(())?;
    let g = c[1].to_string();
    (!not_a_group(&g)).then_some(g)
}

/// An episode said in a name ("E05", "S01E05", "1x05", "Episode 5", "Ep 5", "Díl 5").
static EPISODE_SAID: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|[^a-z])(?:s?\d{0,2}e\d{1,4}|\d{1,2}x\d{2,3}|episodes?|ep|d[ií]l|odcinek|folge|cap)(?:[^a-z]|$)").unwrap());

/// An episode's or a season's mark ("S02E05", "E05", "S02").
static EPISODE_MARK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^(?:s\d{1,2}(?:e\d{1,4})?|e\d{1,4})$").unwrap());

/// A group after a dash at the end of what a bracket says ("[POLISH 1080p WEB H264-FLAME]",
/// "[…DDP5.1-K83] [Lektor PL] [mkv] [FIONA9]": K83, the last one an uploader's tag), the last such.
fn inner_dash_group(name: &str) -> Option<String> {
    static INNER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[[^\]]*[ .][^\] ]*-([A-Za-z0-9]+)\]").unwrap());
    // (more than a name in the bracket: not "[Erai-raws]")
    static SHORT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[([^\]\s-]+)-([\p{L}\p{N}]+)\]").unwrap());
    let long = INNER.captures_iter(name).map(|c| (c.get(0).map_or(0, |m| m.start()), c[1].to_string()));
    let short = SHORT.captures_iter(name).filter(|c| tech_word(&c[1]) || TECH.is_match(&c[1])).map(|c| (c.get(0).map_or(0, |m| m.start()), c[2].to_string()));
    let mut all: Vec<(usize, String)> = long.chain(short).filter(|(_, g)| !not_a_group(g)).collect();
    all.sort_by_key(|(at, _)| *at);
    all.pop().map(|(_, g)| g)
}

/// Teams whose encoders sign their releases, the team in a bracket at the end: "(… 10bit AAC 5.1
/// Ghost) [QxR]", "DDP 5.1 Kira [SEV]", "byMe7alh [MIRCrew]". The encoder is the group (one
/// encoder's episodes alike; another of the team's encodes otherwise), the team said beside it.
const TEAMS: &[&str] = &["QxR", "UTR", "UTR-HD", "SEV", "TAoE", "MIRCrew", "MirCrewRelease"];

/// The encoder and the team of a release named so (see `TEAMS`): the team in a bracket at the
/// end, the encoder in a group's place before it (signed, after what a release is, or one Sonarr
/// knows); a team alone: the team, as the group.
fn teamed(name: &str) -> Option<(String, Option<String>)> {
    static TEAM_END: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s*\[([\p{L}\p{N}-]+)\]\s*(?:\.(?:mkv|mp4|avi))?\s*$").unwrap());
    let c = TEAM_END.captures(name.trim())?;
    let team = TEAMS.iter().find(|t| t.eq_ignore_ascii_case(&c[1]))?.to_string();
    let before = &name.trim()[..c.get(0).map_or(0, |m| m.start())];
    let encoder = listed_group(before).or_else(|| signed_group(before)).or_else(|| word_after_tech(before)).filter(|e| !TEAMS.iter().any(|t| t.eq_ignore_ascii_case(e)));
    Some(match encoder {
        Some(e) => (e, Some(team)),
        None => (team, None),
    })
}

/// A group Sonarr knows to name its releases otherwise than "-Group" (its lists): an encoder or a
/// team said before ")" or "]", the last one ("(… 10bit AAC 5.1 Joy) [UTR]": UTR; QxR and TAoE
/// added, teams too, so their encoder is not taken: "(… RCVR) [QxR]"), or a group
/// written so that no rule reads it ("-BEN.THE.MEN", "QxR" anywhere).
fn listed_group(name: &str) -> Option<String> {
    static CLOSING: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:^|[._ \[(])(Joy|ImE|t3nzin|Anime Time|Project Angel|Hakata Ramen|HONE|Vyndros|SEV|Garshasp|Kappa|Natty|RCVR|SAMPA|YOGI|r00t|EDGE2020|Celdra)[\])]").unwrap()
    });
    static ANYWHERE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(Fight-BB|VARYG|E\.N\.D|KRaLiMaRKo|BluDragon|DarQ|KCRT|BEN[_. ]THE[_. ]MEN|TAoE|QxR|Vialle)\b").unwrap()
    });
    let last = |re: &regex::Regex| re.captures_iter(name).last().map(|c| c[1].to_string());
    last(&CLOSING).or_else(|| last(&ANYWHERE).map(|g| g.replace(['.', '_'], " ")))
}

/// A word after what a release is, no dash before it ("1080p WEBRip EzzRips", "x265 5.1 BONE",
/// "AC3 ITA ENG G66", "(… DDP 5 1 - Goki)", "H.264 AL3X [R68]", "[…H265.DarK] [Lektor PL]"): the
/// last word of the name, of its last parenthesis, or of one of its brackets at the end, after a
/// word of what a release is (or a number after one: "5.1").
fn word_after_tech(name: &str) -> Option<String> {
    static BRACKET_END: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s*\[([^\[\]]*)\]\s*$").unwrap());
    static PAREN_END: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\(([^()]*)\)\s*$").unwrap());
    static NUMBER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\d{1,2}(?:[.,]\d)?$").unwrap());
    let from = |scope: &str| -> Option<String> {
        let words: Vec<&str> = scope.split([' ', '.', '_']).filter(|w| !w.is_empty() && *w != "-" && *w != "~").collect();
        let (&last, before) = words.split_last()?;
        let last = last.trim_start_matches('-');
        let tech_at = |i: usize| -> bool {
            tech_word(before[i]) || i > 0 && tech_word(&format!("{}.{}", before[i - 1], before[i])) || before[i].contains('-') && before[i].split('-').all(tech_word)
        };
        let n = before.len();
        let after_tech = n > 0 && (tech_at(n - 1) || NUMBER.is_match(before[n - 1]) && (n.saturating_sub(4)..n - 1).any(tech_at));
        // (not after a voice-over's mark, a dubbing studio's name follows it: "MVO IdeaFilm"; three
        // characters at least: a name cut off, "1080p.WE", is none)
        let voice_over = n > 0 && ["mvo", "dvo", "avo"].contains(&before[n - 1].to_lowercase().as_str());
        (after_tech && !voice_over && last.chars().count() >= 3 && last.chars().all(|c| c.is_alphanumeric() || c == '_') && !last.chars().all(|c| c.is_ascii_digit()) && !not_a_group(last))
            .then(|| last.to_string())
    };
    // the brackets at the end, the last first, then what is before them
    static EXTENSION: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\.(?:mkv|mp4|avi)\s*$|\.\s*$").unwrap());
    let mut rest = EXTENSION.replace(name.trim(), "").trim().to_string();
    let mut brackets: Vec<String> = Vec::new();
    while let Some(c) = BRACKET_END.captures(&rest) {
        brackets.push(c[1].to_string());
        let at = c.get(0).map_or(0, |m| m.start());
        rest.truncate(at);
    }
    for b in &brackets {
        if let Some(g) = from(b) {
            return Some(g);
        }
    }
    let rest = rest.trim();
    match PAREN_END.captures(rest) {
        Some(c) => from(&c[1]),
        None => from(rest),
    }
}

/// A group in square brackets at the start ("[SubsPlease] One Piece - 1111 (480p)", as anime
/// fansubs write it): one word (dashes in it), no site ("[www.site.com]", "[eztv]") nor what a
/// release is ("[1080p]", "[DLMux 720p H264]").
fn leading_group(name: &str) -> Option<String> {
    static LEADING: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\[([\p{L}\p{N}][\p{L}\p{N}_-]*(?: [\p{L}\p{N}][\p{L}\p{N}_-]*){0,2})\]").unwrap());
    let g = LEADING.captures(name.trim())?[1].to_string();
    (!g.split(' ').any(|w| not_a_group(w) || TECH.is_match(w))).then_some(g)
}

/// Who signed a release at the end of its name, as many do (Italian ones most): "by Morpheus",
/// "by.IperB.mkv", "by-Name", "by_Name", "byMe7alh [MIRCrew]", "[…]By GiuseppeTnT Littlelinx", "By IGM+GiuseppeTnT"
/// (the first). After it at most a word, a bracket and the extension; "by" so written (not
/// "-BYOR", a group), and not in the middle of an episode's title ("Blinded by Blue Lights").
fn signed_group(name: &str) -> Option<String> {
    signed(name).map(|(g, _)| g)
}

/// Who signed a release (see `signed_group`), and the bracket beside the signature, before it or
/// after it ("[MirCrewRelease] byMe7alh", "byMe7alh [MIRCrew]"), when a name (no tag of a release).
fn signed(name: &str) -> Option<(String, Option<String>)> {
    static SIGNED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?:^|[\s._\-\[\]()])[bB]y(?:[\s._-]+([A-Za-z0-9]+(?:\+[A-Za-z0-9]+)*)|([A-Z0-9][A-Za-z0-9]*(?:\+[A-Za-z0-9]+)*))(?:[\s._-]+[A-Za-z0-9]+)?(?:\s*\[[^\]]*\])?(?:\.(?:mkv|mp4|avi))?\s*$").unwrap()
    });
    // (something of a release before it, else the end of a title: "Stand by Me")
    // (underscores as spaces: "x264_by_Name")
    let name = without_description(&name.replace('_', " "));
    let name = name.as_str();
    let c = SIGNED.captures(name.trim())?;
    let at = c.get(0)?.start();
    TECH.is_match(&name.trim()[..at + 1]).then_some(())?;
    let g = c.get(1).or(c.get(2))?.as_str().to_string();
    if g.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    static AFTER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[([A-Za-z0-9_-]+)\]\s*(?:\.(?:mkv|mp4|avi))?\s*$").unwrap());
    static BEFORE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[([A-Za-z0-9_-]+)\]\s*$").unwrap());
    let signature = &name.trim()[at..];
    let community = AFTER
        .captures(signature)
        .or_else(|| BEFORE.captures(name.trim()[..at + 1].trim_end_matches(|c: char| !c.is_whitespace() && c != ']')))
        .map(|c| c[1].trim().to_string())
        // (one word, a name: not "[COMPLETE SERIES]", "[Final]")
        .filter(|c| !not_a_group(c) && !c.eq_ignore_ascii_case(&g));
    Some((g, community))
}

/// A name without what is said after the release itself, which is never its group: a note after
/// " | " ("-Ralf | Lektor & Napisy PL"), ".torrent", an IMDb id ("{imdb-tt34675596}"), a site's
/// tag in a bracket or after a dash ("-RARBG-[rarbg]", "[eztv]", "-KILLERS-eztv").
fn without_tags(name: &str) -> String {
    static TAIL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:\.torrent|\s*-?\s*[\[{(]\s*(?:(?:imdb|tmdb|tvdb)(?:id)?-?)?(?:tt)?\d{4,}\s*[\]})]|\s*-?\s*\[\s*(?:eztvx?(?:\.re|\.to)?|ettv|rartv|rarbg|tgx|cttv|publichd)\s*\]|-(?:eztvx?|ettv|rartv|tgx|cttv|publichd))\s*$").unwrap()
    });
    // (a name with underscores for spaces: "[Mazui]_Hyouka_-_03_[DF5E813A].mkv")
    let name = if name.contains(' ') { name.trim().to_string() } else { name.trim().replace('_', " ") };
    // (punctuation left at the end: "x264-KILLERS [rartv] !")
    let mut name = name.trim_end_matches(['!', '?', '*', ' ']).to_string();
    if let Some(at) = name.find(" | ").filter(|at| *at > 0 && !name.trim_end().ends_with(']')) {
        name.truncate(at);
    }
    // (" / Serial PL [ToAlien]": a note of a few words after what a release is; not the parts of
    // a tracker's name, "Show / Season: 1 / Episodes: 1-8 of 8 [2023, USA, …]")
    if let Some(at) = name.rfind(" / ").filter(|at| *at > 0) {
        let after = &name[at + 3..];
        let words = after.split(['[', ']']).step_by(2).flat_map(|p| p.split_whitespace()).count();
        // (what is before it said of a release: not two names of the show, "Lasuch / Sweet Tooth […]")
        if words <= 3 && !after.contains(':') && !after.contains(',') && TECH.find_iter(&name[..at]).any(|m| !m.as_str().starts_with(['[', ']'])) {
            name.truncate(at);
        }
    }
    while let Some(m) = TAIL.find(&name).filter(|m| m.start() > 0) {
        name.truncate(m.start());
    }
    name.trim().to_string()
}

/// The group after the last dash ("-NTb", "-MeM.GP" as "MeM GP", "-Tsundere-Raws"), when one.
fn dash_group(c: &regex::Captures, whole: &str) -> Option<String> {
    static RAWS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[\s-]([\p{L}\p{N}]+)$").unwrap());
    // (a group with a dash after a dash with spaces: "- K-LITY", "- DD-CREW")
    static SPACED_FIRST: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s[-~]\s+([\p{L}\p{N}]+)$").unwrap());
    if let Some(first) = SPACED_FIRST.captures(&whole[..c.get(0).map_or(0, |m| m.start())]) {
        return Some(format!("{}-{}", &first[1], &c[1])).filter(|g| !not_a_group_after_dash(g));
    }
    // (anime's "-Tsundere-Raws": two words)
    if c[1].eq_ignore_ascii_case("raws")
        && let Some(before) = RAWS.captures(&whole[..c.get(0).map_or(0, |m| m.start())])
    {
        return Some(format!("{}-{}", &before[1], &c[1]));
    }
    // ("MeM.GP" as "MeM GP"; an extension in capitals no word of it: "-NTb.MKV"; a known group with
    // its uploader after "_": "-playWEB_Morgann23")
    let g = c[1].replace('.', " ");
    let g = match g.split_once('_') {
        Some((known, _)) if KNOWN_GROUPS.iter().any(|k| k.eq_ignore_ascii_case(known)) => known.to_string(),
        _ => g,
    };
    let g = match g.rsplit_once(' ') {
        Some((first, ext)) if ["MKV", "AVI", "MP4"].contains(&ext) => first.to_string(),
        _ => g,
    };
    // (nothing that is no group, "WEB-DL", "S01E01-S02E05"; but RARBG, a site's tag: it released
    // its own x265 encodes as a group, "x265-RARBG"; and groups named as words of a release, "HEVC")
    (g.eq_ignore_ascii_case("rarbg") || !not_a_group_after_dash(&g) && (!tech_word(&g) || g.eq_ignore_ascii_case("hevc"))).then_some(g)
}

/// What describes a release, said at the end of its name after its group ("REPACK", "Final"):
/// left out there, and never a group.
const DESCRIPTIONS: &[&str] = &["complete", "final", "proper", "repack", "internal", "extended", "special", "batch"];

/// A name without what describes the release said at its end, after the group or who signed it
/// ("by Fratposa - Complete Season", "x264-NTb [COMPLETE SERIES]", "-FLUX REPACK"): no group.
fn without_description(name: &str) -> String {
    static DESCRIBED: LazyLock<regex::Regex> = LazyLock::new(|| {
        let words = format!(r"complete(?:\s+(?:season|series))?|(?:full\s+)?season(?:\s*\d{{1,2}})?|series|{}", DESCRIPTIONS.join("|"));
        regex::Regex::new(&r"(?i)\s*[-–]?\s*(?:\[\s*(?:WORDS)\s*\]|\(\s*(?:WORDS)\s*\)|(?:WORDS))\s*$".replace("WORDS", &words)).unwrap()
    });
    let mut name = name.trim().to_string();
    while let Some(m) = DESCRIBED.find(&name).filter(|m| m.start() > 0) {
        name.truncate(m.start());
    }
    name
}

/// Where who signed a release releases, when the group read is who signed it.
fn community_of(group: &Option<String>, name: &str) -> Option<String> {
    let (signer, community) = signed(name)?;
    (group.as_deref() == Some(signer.as_str())).then_some(community).flatten()
}

/// Sites that put their tag in names ("[eztv]", "rarbg"): no group.
const SITES: &[&str] = &["eztv", "eztvx", "ettv", "rartv", "rarbg", "vtv", "tgx", "torrentgalaxy", "publichd", "primewire"];

/// Groups known to release TV shows, as they write their names (to tell them in a name that lost
/// its dash, wherever they stand in it; any case: the episode's title is cut out first).
const KNOWN_GROUPS: &[&str] = &[
    // (none a word a show's or an episode's name may have: those are in `SPELLINGS`, only written
    // so when read in a group's place)
    "NTb", "SuccessfulCrab", "MeGusta", "GalaxyTV", "ION10", "ION265", "KOGi", "NTG", "CasStudio", "RTN", "SiGMA", "PSA", "QxR", "AVS", "SVA",
    "FUM", "TBS", "playWEB", "GGEZ", "GGWP", "CtrlHD", "EbP", "CRiSC", "MZABI", "HiQVE", "NAISU", "ViSUM", "SHORTBREHD", "W4F", "JFF", "xlf",
    "NHTFS", "BATV", "AFG", "FQM", "SKGTV", "2HD", "HDTVO", "ORENJI", "TEPES", "AFO", "AJP69", "AKTEP", "AL3X", "AMB3R", "AMRAP", "AOC",
    "B4ND1T69", "BeechyBoy", "BIGDOC", "BiOMA", "BlackBit", "BlackTV", "BTM", "BTT", "BULTOR", "BYOR", "CBFM", "CiELOS", "d3g", "DARKFLiX",
    "dAV1nci", "DeeJayAhmed", "dem3nt3", "EDGE2020", "EniaHD", "EzzRips", "FCK", "FENiX", "Feranki1980", "FERVEX", "Fratposa", "Frqc",
    "FTMVHD", "G66", "Gl0p", "GLHF", "heTOrico", "HHWEB", "HiggsBoson", "HODL", "i_c", "Justiso", "K83", "KPFR", "Lullozzo", "Master5",
    "Me7alh", "MeM GP", "Mesc", "MRN", "mSD", "MUSHR00M", "NeoNoir", "PGW", "Pir8", "POOTLED", "R3MiX", "Ralf", "Rapta", "RAV1NE", "RMTeam",
    "RUBiK", "RVKD", "SH0W", "SiCFoI", "SKGTV", "STARCKFILMES", "STC", "SYLiX", "T0PAZ", "TBK", "TFA", "TheBiscuitMan", "TheBlackKing",
    "THESYNDiCATE", "threesixtyp", "TiPEX", "ToonsHub", "TURG", "TyHD", "UTR", "V3SP4EV3R", "VARYG", "Vodes", "Vyndros", "XEBEC", "XEN0N",
    "YELLOWBiRD", "ZMNT", "ImE", "t3nzin", "Garshasp", "RCVR", "SAMPA", "r00t", "Celdra", "KRaLiMaRKo", "BluDragon", "DarQ", "KCRT", "TAoE",
];

/// Groups named as words a show's or an episode's name may have ("DEPTH", "GRACE", "Joy"): never
/// looked for anywhere in a name, only written as they write themselves when read in a group's
/// place ("elite": "ELiTE").
const SPELLINGS: &[&str] = &[
    "FLUX", "CAKES", "EDITH", "SMURF", "KiNGS", "ELiTE", "BLOOM", "SYNCOPY", "HONE", "PECULATE", "DEPTH", "ROVERS", "DEMAND", "KILLERS", "FLEET",
    "LOL", "DIMENSION", "KOMPOST", "APEX", "TRiPS", "CAFFEiNE", "DEFLATE", "TOMMY", "BAE", "STRiFE", "TiMELORDS", "DEFiNE", "AMIABLE",
    "SPARKS", "REWARD", "TURBO", "ETHEL", "RAWR", "MiNX", "PHOENiX", "ASAP", "IMMERSE", "SNEAkY", "TLA", "FTP", "EVO", "Joy", "AMBER", "Amen",
    "BONE", "BRiNK", "BONBON", "CRiMSON", "DarK", "DiRT", "EMBER", "EXTREME", "FLAME", "FRATERNiTY", "FRESH", "GHOSTS", "GRACE", "Judas",
    "KIN", "Kitsune", "KONTRAST", "ORGANiC", "PIX", "PROTON", "RiVER", "SPANK", "SUPPLY", "WEEDS", "Goki", "Morpheus", "FT", "FW", "RX",
    "OFT", "RARBG", "Kappa", "Natty", "YOGI", "Fight-BB", "Vialle",
];

/// A known group in a name, after its season or episode ("S04E02", "S04"; the show's and
/// episode's words before it are not taken for one), written as the group writes it.
fn known_group(name: &str, titles: &[String]) -> Option<String> {
    let lower = |w: &str| w.to_lowercase();
    // words: anything else than letters and digits parts them ("The.Scandal..of - Altruism");
    // apostrophes left out ("Don't" as "Dont"), "&" as "and"
    let words_of = |t: &str| -> Vec<String> {
        t.replace(['\'', '\u{2019}'], "").replace('&', " and ").split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(lower).collect()
    };
    let words: Vec<String> = words_of(name);
    static EPISODE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^s\d{1,2}(e\d{1,3})*$").unwrap());
    let from = words.iter().position(|w| EPISODE.is_match(w))? + 1;
    let mut rest: Vec<Option<String>> = words[from..].iter().cloned().map(Some).collect();
    // the episode's title cut out (its words in a row, any case and punctuation)
    for t in titles {
        let title: Vec<String> = words_of(t);
        if title.is_empty() || title.len() > rest.len() {
            continue;
        }
        for i in 0..=rest.len() - title.len() {
            if rest[i..i + title.len()].iter().zip(&title).all(|(w, t)| w.as_deref() == Some(t.as_str())) {
                rest[i..i + title.len()].iter_mut().for_each(|w| *w = None);
            }
        }
    }
    // (any case: the group as it writes itself)
    rest.iter().rev().flatten().find_map(|w| KNOWN_GROUPS.iter().find(|g| g.to_lowercase() == *w)).map(|g| g.to_string())
}

/// Reads a release's name.
pub fn read(name: &str) -> Info {
    read_titled(name, &[])
}

/// A group written as the user writes it in the preferred or avoided groups ("ntb" → "NTb").
fn with_groups_spelling(mut info: Info, prefs: &Prefs) -> Info {
    if let Some(g) = &info.group
        && let Some(w) = prefs.groups.iter().chain(&prefs.avoided_groups).find(|w| w.eq_ignore_ascii_case(g))
    {
        info.group = Some(w.clone());
    }
    info
}

/// Reads a release's name, the season's episode titles known (see `Prefs::titles`).
pub fn read_titled(name: &str, titles: &[String]) -> Info {
    read_for(name, None, titles)
}

/// The episodes a name says it has by now: "Episodes: 1-7 of 7", "Серии: 1-7 из 7" (first, last).
fn episodes_said(name: &str) -> Option<(u32, u32)> {
    static SAID: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bepisodes?\s*:?\s*(\d{1,3})\s*-\s*(\d{1,3})\b").unwrap());
    let english = english(name);
    let c = SAID.captures(&english)?;
    let (a, b): (u32, u32) = (c[1].parse().ok()?, c[2].parse().ok()?);
    (a >= 1 && b >= a && b - a < 100).then_some((a, b))
}

/// A Russian name's words of seasons and episodes as English ones ("2 сезон (1-13 из 13)": "2
/// Season (1-13 of 13)", "Сезон: 4 / Серии: 1-6"), to be read as such.
fn english(name: &str) -> std::borrow::Cow<'_, str> {
    static RUSSIAN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)сезон[а-я]*|(сери[а-я]*|эпизод[а-я]*)|( из )").unwrap());
    RUSSIAN.replace_all(name, |c: &regex::Captures| if c.get(1).is_some() { "Episodes" } else if c.get(2).is_some() { " of " } else { "Season" })
}

/// Reads a release's name of a show known (`show`: what is searched): the name that starts with
/// it is that show, its numbers read only after it ("12.12.12.S01E05": episode 5, not 12;
/// "Show [HDTV 720p][S01E06]"). A name that does not start with it is read as any.
pub fn read_for(name: &str, show: Option<&str>, titles: &[String]) -> Info {
    let name = &*english(name);
    let w = words(name);
    // (a resolution glued to letters before it counts too: "HD1080p", "BD1080p")
    let has = |x: &str| w.iter().any(|y| y == x || x.ends_with('p') && x.len() >= 4 && y.ends_with(x) && y[..y.len() - x.len()].chars().all(|c| c.is_ascii_alphabetic()));
    let pair = |a: &str, b: &str| w.windows(2).any(|p| p[0] == a && p[1] == b);
    // (a resolution said beats "4K" and "UHD", which are also said of a source: "4K Remastered
    // BluRay 1080p", "4k to 1080p")
    let said = ["2160p", "1440p", "1080p", "1080i", "fhd", "720p", "576p", "480p", "480i"].iter().any(|r| has(r));
    let quality = if has("2160p") || !said && (has("4k") || has("uhd")) {
        Some("2160p")
    } else if has("1440p") {
        Some("1440p")
    } else if has("1080p") || has("1080i") || has("fhd") {
        Some("1080p")
    } else if has("720p") {
        Some("720p")
    } else if has("576p") {
        Some("576p")
    } else if has("480p") || has("480i") {
        Some("480p")
    } else {
        // no resolution said ("DVDRip.XviD", "HDTV.x264"): not known (it may be anything)
        Some("?")
    };
    // ("WEB-DLRip": a WEB-DL encoded again, as Russian sources say it)
    let source = if has("webdlrip") || pair("web", "dlrip") || has("dlrip") {
        Some("WEBRip")
    } else if has("webdl") || pair("web", "dl") {
        Some("WEB-DL")
    } else if has("webrip") || pair("web", "rip") {
        Some("WEBRip")
    } else if has("web") {
        Some("WEB")
    } else if ["bluray", "bdrip", "brrip", "bdremux", "remux", "bd"].iter().any(|x| has(x)) {
        Some("BluRay")
    } else if has("hdtv") || has("pdtv") || has("sdtv") {
        Some("HDTV")
    } else if has("dvdrip") || has("dvd") {
        Some("DVD")
    } else {
        None
    };
    let codec = if has("x265") || has("h265") || has("hevc") || pair("h", "265") {
        Some("H.265")
    } else if has("x264") || has("h264") || has("avc") || pair("h", "264") {
        Some("H.264")
    } else if has("av1") {
        Some("AV1")
    } else if has("xvid") || has("divx") {
        Some("XviD")
    } else {
        None
    };
    // (a group of two words, the second short and in capitals: "MeM GP")
    static GROUP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[-~]([\p{L}\p{N}]+(?:_[\p{L}\p{N}]+)*(?:[ .][A-Z]{1,3})?)\.?(?:\.(?:mkv|mp4|avi))?(?:\s*(?:\[[^\]]*\]|\([^)]*\)))*\s*(?:\.(?:mkv|mp4|avi))?\s*$").unwrap());
    // (a name cut off inside a bracket at its end: "x264-DEPTH [Season 4 Four Complete")
    static CUT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s*[\[(][^\])]*$").unwrap());
    let whole = without_tags(name);
    let whole = CUT.replace(whole.trim(), "");
    let whole = without_description(&whole);
    // what uploaders add after the group ("-NTb-Obfuscated", "-FLUX-postbot"), as Sonarr cuts it
    static JUNK: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(-(RP|1|NZBGeek|Obfuscated|Scrambled|sample|Pre|postbot|xpost|Rakuv[a-z0-9]*|WhiteRev|BUYMORE|AsRequested|AlternativeToRequested|GEROV|Z0iDS3N|Chamele0n|4P|4Planet|AlteZachen|RePACKPOST))+(\s*(\[[^\]]*\]|\([^)]*\)))?(\.(mkv|mp4|avi))?\s*$").unwrap()
    });
    let whole = JUNK.replace(whole.trim(), "");
    // (a dash left after the group: "English-HONE-.mkv")
    static DASH_AFTER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"-+(\.(?:mkv|mp4|avi))?\s*$").unwrap());
    let whole = DASH_AFTER.replace(whole.trim(), "$1");
    // (a name whose dots became spaces: "H.264-MeM GP mkv", "h264-DiRT EZTV": the extension and
    // the site's tag after the group left out)
    let mut whole = whole.trim().to_string();
    while let Some((rest, last)) = whole.rsplit_once(' ') {
        let l = last.to_lowercase();
        if ["mkv", "mp4", "avi"].contains(&l.as_str()) || SITES.contains(&l.as_str()) {
            whole = rest.trim_end().to_string();
        } else {
            break;
        }
    }
    let whole = whole.trim().to_string();
    let teams = teamed(&whole);
    let group = teams
        .as_ref()
        .map(|(g, _)| g.clone())
        .or_else(|| listed_group(&whole))
        .or_else(|| GROUP.captures(&whole).and_then(|c| dash_group(&c, &whole)))
        .or_else(|| known_group(&whole, titles))
        .or_else(|| signed_group(&whole))
        .or_else(|| spaced_group(&whole))
        .or_else(|| inner_dash_group(&whole))
        .or_else(|| leading_group(&whole))
        .or_else(|| word_after_tech(&whole))
        .or_else(|| bracket_group(&whole))
        // (said in a group's place, yet none: "-Anonymous", "-NoGroup", "-Unknown"; a number)
        .filter(|g| g.eq_ignore_ascii_case("rarbg") || !not_a_group_after_dash(g))
        // written as the group writes itself, when known ("ntb", "NTB": "NTb")
        .map(|g| KNOWN_GROUPS.iter().chain(SPELLINGS).find(|k| k.eq_ignore_ascii_case(&g)).map_or(g, |k| k.to_string()));
    let dubbed = has("dub") || has("dubbed") || has("dabing") || has("czdub") || has("dublado") || has("pldub");
    let mut languages: Vec<&'static str> = Vec::new();
    for (word, lang) in LANGUAGE_WORDS {
        if has(word) && !languages.contains(lang) {
            languages.push(lang);
        }
    }
    // "German.DL", "DL.1080p": dual language (not WEB-DL, read above)
    let dual_language = w.windows(2).any(|p| p[1] == "dl" && p[0] != "web" && LANGUAGE_WORDS.iter().any(|(word, _)| *word == p[0]));
    let multi = has("multi") || has("dual") || has("dualaudio") || dual_language || languages.len() > 1;

    let encoded = has("x264") || has("x265") || has("xvid") || has("divx");
    let rules = crate::parse::default_rules();
    let stem = name.trim_end_matches(".torrent");
    if let Some(rest) = show.and_then(|s| after_show(stem, s, true)) {
        let (season, seasons, episodes) = numbers(rest, false);
        let ten_bit = has("10bit") || pair("10", "bit") || has("hi10p") || has("hdr") || has("hdr10") || has("dv");
        let dolby_vision = has("dv") || has("dovi") || has("dolbyvision") || pair("dolby", "vision");
        let hdr10 = has("hdr") || w.iter().any(|y| y.starts_with("hdr10"));
        let show = show.map(str::to_string);
        let community = teams.as_ref().and_then(|(_, t)| t.clone()).or_else(|| community_of(&group, name));
        return Info { community, quality, source, codec, group, show, season, seasons, episodes, dubbed, languages, multi, ten_bit, dolby_vision, hdr10, encoded };
    }
    // (an episode without a season read in a season's name is a number of the show's name:
    // "12.12.12.S01.1080p" is the season, not episode 12)
    let episode = rules.parse_episode(stem, None, None);
    let dir = rules.release_dir(stem);
    let (show, season, episodes) = if let Some(e) = episode.filter(|e| e.season.is_some() || dir.is_none()) {
        (rules.show_from_filename(stem).map(|h| h.name), e.season, e.episodes)
    } else if let Some((hint, s)) = dir {
        // ("Show (2026) Season 1 S01": the season and year are no part of the name)
        static TAIL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)(\s*(\(\d{4}\)|season\s*\d+|s\d{1,2}))+\s*$").unwrap());
        let name = TAIL.replace(&hint.name, "").trim().to_string();
        (Some(if name.is_empty() { hint.name } else { name }), Some(s), Vec::new())
    } else if let Some(c) = SEASON_WORDS.captures(stem) {
        // "The Show - Season 1 (Complete)"
        let show = c.name("show").map(|m| m.as_str().trim_matches(|ch: char| !ch.is_alphanumeric()).to_string()).filter(|s| !s.is_empty());
        (show, c["s"].parse().ok(), Vec::new())
    } else {
        (None, None, Vec::new())
    };
    let ten_bit = has("10bit") || pair("10", "bit") || has("hi10p") || has("hdr") || has("hdr10") || has("dv");
    let dolby_vision = has("dv") || has("dovi") || has("dolbyvision") || pair("dolby", "vision");
    let hdr10 = has("hdr") || w.iter().any(|y| y.starts_with("hdr10"));
    let seasons = None;
    let community = teams.as_ref().and_then(|(_, t)| t.clone()).or_else(|| community_of(&group, name));
    Info { community, quality, source, codec, group, show, season, seasons, episodes, dubbed, languages, multi, ten_bit, dolby_vision, hdr10, encoded }
}

/// What follows the show's name at a name's start (a site's or group's tag before it left out:
/// "[Group] Show", "www.site.org - Show"): letters and digits compared alone, any case or
/// accent ("Marvels.Agents.of.S.H.I.E.L.D." is "Marvel's Agents of S.H.I.E.L.D.", "Shogun" is
/// "Shōgun", "and" is "&"); "The" may be left out. None: it does not start with it, or another
/// show's name goes on after it ("Lost Girl S01" is not "Lost").
fn after_show<'a>(name: &'a str, show: &str, strict: bool) -> Option<&'a str> {
    let key = |s: &str| -> Vec<char> { deunicode::deunicode(&s.replace('&', " and ")).to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect() };
    let full = key(show);
    let bare = show.trim().strip_prefix("The ").map(key).unwrap_or_default();
    // where the name may start: its start, after tags in brackets, after "site - "
    static LEAD: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)^\s*(?:(?:\[[^\]]*\]|【[^】]*】)\s*-?\s*|(?:www\.)?[a-z0-9-]+\.(?:com|org|net|to|tv|cc|me|io|xyz|info|club|se|ws|nz|li|lol|mx)\s*-?\s*)+").unwrap()
    });
    let lead = LEAD.find(name).map_or(0, |m| m.end());
    // and after another name of it ("Problem trzech ciał / 3 Body Problem", "Szōgun - Shōgun",
    // "Yellowstone: 1923"): after " / ", " - ", ": ", " | " before the first number mark
    static SPLIT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r" / | - | \| |: ").unwrap());
    let mut starts = vec![0, lead];
    starts.extend(SPLIT.find_iter(name).map(|m| m.end()).take(3));
    for start in starts {
        for want in [&full, &bare] {
            if want.is_empty() {
                continue;
            }
            let mut matched = 0;
            let mut end = None;
            let mut went_on = false;
            for (i, c) in name[start..].char_indices() {
                let k = key(&c.to_string());
                if k.is_empty() {
                    if matched == want.len() {
                        end = Some(start + i);
                        break;
                    }
                    continue;
                }
                if matched == want.len() {
                    // ("The 100" in "1000-lb Sisters")
                    went_on = true;
                    break;
                }
                if !want[matched..].starts_with(&k) {
                    break;
                }
                matched += k.len();
            }
            let end = match end {
                Some(e) => e,
                None if matched == want.len() && !went_on => name.len(),
                None => continue,
            };
            let rest = &name[end..];
            if strict && goes_on(rest) {
                continue;
            }
            // after another name, only with its season or episode after it: "[SubsPlease]
            // Dandadan - 24 (1080p)" is no "24"
            if start > lead && start > 0 && numbers(rest, false) == (None, None, Vec::new()) {
                continue;
            }
            return Some(rest);
        }
    }
    None
}

/// Whether what follows a show's name is more of another show's name: a word before its season
/// or episode that is none of what names say there ("Doctor Who 2005 S01", "The Office US S01",
/// "Show (2026) [1080p]", "Show Complete Series", "Show Season 1" are not; "Lost Girl S01" is).
fn goes_on(rest: &str) -> bool {
    static BRACKETS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[[^\]]*\]?|\([^)]*\)?|【[^】]*】?|\{[^}]*\}?").unwrap());
    // (another name of it after a dash or slash: "Severance - Scissione - Stagione 02")
    let t = rest.trim_start();
    if t.starts_with("- ") || t.starts_with("/ ") || t.starts_with("| ") {
        return false;
    }
    // only what is before the first bracket ("Severance (S01-S02) AV1", "Show [1080p]")
    let plain = rest.split(['[', '(', '{', '【']).next().unwrap_or("");
    let plain = BRACKETS.replace_all(plain, " ").replace("U.S.", "US").replace("U.K.", "UK");
    const SAID: &[&str] = &[
        "complete", "the", "series", "serie", "season", "seasons", "saison", "saisons", "staffel", "temporada", "temporadas", "stagione", "sezona", "seria", "collection",
        "integrale", "intégrale", "entire", "full", "all", "box", "set", "boxset", "remastered", "extended", "uncut", "proper", "repack", "multi", "dual", "audio", "web", "webrip", "webdl",
        "hdtv", "bluray", "dvd", "dvdrip", "bdrip", "ita", "eng", "fra", "ger", "spa", "esp", "cz", "czech", "english", "german", "french", "italian", "spanish",
        "polish", "russian", "hindi", "korean", "japanese", "us", "uk", "au", "nz", "ca", "ova", "tv", "mini", "miniseries", "episode", "episodes", "ep", "part", "pt",
        "vol", "volume", "chapter", "book", "sezon", "komplet", "sezony", "nf", "amzn", "atvp", "dsnp", "hmax", "max", "hulu", "pcok", "peacock", "netflix", "amazon", "hbo", "pmtp", "stan", "itvx", "bbc", "iplayer", "now", "skyshowtime", "crav", "it", "ru", "pl", "lektor", "napisy", "dubbing", "subs", "sub", "vostfr", "vf", "vff", "truefrench", "french", "latino", "castellano", "kompletni", "kompletní", "řada", "rada", "série", "díl", "dil", "x264", "x265", "h264", "h265", "hevc", "avc",
    ];
    for word in plain.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let l = word.to_lowercase();
        // a season or episode mark, a number, a resolution: the name ended before it
        if l.chars().next().is_some_and(|c| c.is_ascii_digit())
            || (l.len() > 1 && (l.starts_with('s') || l.starts_with('e')) && l[1..].chars().next().is_some_and(|c| c.is_ascii_digit()))
            || l.starts_with("se") && l[2..].chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            return false;
        }
        if !SAID.contains(&l.as_str()) {
            return true;
        }
        // (a word names say after the name: the name ended; "The" may begin "The Complete…")
        if l != "the" {
            return false;
        }
    }
    false
}

/// Season, seasons and episodes of what follows a show's name (" S01E05 1080p…", " (2026)
/// Season 1 S01 (2160p…)", " S01-S03 Complete", " E01-E08"): (season, several seasons, episodes).
fn numbers(rest: &str, whole: bool) -> (Option<u32>, Option<(u32, u32)>, Vec<u32>) {
    let rules = crate::parse::default_rules();
    // (no checksums: "[E61FB285]" is no episode 61)
    static CRC: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[\[(][0-9A-Fa-f]{8}[\])]").unwrap());
    let n = crate::parse::normalize(&english(&CRC.replace_all(rest, " ")));
    static SEASONS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s|seasons?|series|s[ée]rie|[řr]ady?|staffel|saison|temporadas?|sezony?):? ?0*(?P<a>\d{1,2}) ?(?:-|to|až|&|and|a|\+|~) ?(?:s|season|series|s[ée]rie|staffel|saison)? ?0*(?P<b>\d{1,2})(?:[^0-9a-z]|$)").unwrap()
    });
    static COMPLETE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:^|[^a-z])(?:complete[ .-]*series|full[ .-]*series|entire[ .-]*series|the[ .-]*complete[ .-]*collection|all[ .-]*seasons|int[ée]grale|kompletn[ií][ .-]*seri[aá]l|complete[ .-]*box[ .-]*set)(?:[^a-z]|$)").unwrap()
    });
    static RANGE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s(?P<s>\d{1,2}) ?)?e(?P<a>\d{1,3})(?P<rest>(?: ?[-+] ?(?:s\d{1,2})?e?\d{1,3})+)(?:[^0-9a-z]|$)").unwrap()
    });
    static SEASON: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s|season|series|s[ée]rie|[řr]ada|staffel|saison|temporada|stagione|sezona|sez[óo]na|sezon):? ?0*(?P<s>\d{1,3})(?:[^0-9a-z]|$)|(?:^|[^a-z0-9])0*(?P<t>\d{1,2})(?:st|nd|rd|th|\.)? (?:season|s[ée]rie|[řr]ada|staffel)(?:[^a-z]|$)").unwrap()
    });
    // "Show - 1140 (1080p)", "Show - 05v2 [1080p]": an episode counted from the show's first
    // (the season not said)
    static ABSOLUTE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\s*-\s*(?P<e>\d{1,4})(?:v\d)?(?:\s|$)").unwrap());
    if !whole && let Some(c) = ABSOLUTE.captures(&n) {
        return (None, None, vec![c["e"].parse().unwrap_or(0)]);
    }
    // "Season: 1 / Episodes: 1-8 of 8" (all: the season), "Season: 1-7 of 7", "Episodes: 3 of 8"
    static OF: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)season: ?(?P<s>\d{1,3})(?: ?- ?(?P<s2>\d{1,3}))?(?: of \d+)?(?: / episodes?: ?(?P<a>\d{1,4})(?: ?- ?(?P<b>\d{1,4}))?(?: ?\((?P<u>\d+)\))?(?: of (?P<t>\d{1,4}))?)?").unwrap()
    });
    static OF_SPACED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)season:? ?(?P<s>\d{1,3}) / episodes?:? ?(?P<a>\d{1,4})(?: ?- ?(?P<b>\d{1,4}))?(?: ?\((?P<u>\d+)\))?(?: of (?P<t>\d{1,4}))?").unwrap()
    });
    if let Some(c) = OF.captures(&n).filter(|c| c.name("a").is_some()).or_else(|| OF_SPACED.captures(&n)).or_else(|| OF.captures(&n)) {
        let num = |k: &str| c.name(k).and_then(|m| m.as_str().parse::<u32>().ok());
        let s = num("s").unwrap_or(1);
        if let Some(s2) = num("s2").filter(|&b| b > s) {
            return (Some(s), Some((s, s2)), Vec::new());
        }
        return match (num("a"), num("b"), num("t").or(num("u"))) {
            (Some(1), Some(b), Some(t)) if b >= t => (Some(s), None, Vec::new()),
            (Some(a), Some(b), _) if b > a => (Some(s), None, (a..=b).collect()),
            (Some(a), None, _) => (Some(s), None, vec![a]),
            _ => (Some(s), None, Vec::new()),
        };
    }
    // "[Cap.102]": season 1, episode 2 (Spanish sites; "Cap.1012": season 10)
    static CAP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)cap[ .]?(?P<s>\d{1,2})(?P<e>\d{2})(?:[^0-9]|$)").unwrap());
    if let Some(c) = CAP.captures(&n) {
        return (c["s"].parse().ok(), None, vec![c["e"].parse().unwrap_or(0)]);
    }
    // several seasons' marks, each said ("S01 S02 S03", "S01S02S03", "S01, S02", "S01.S04",
    // "S01E01-S04E10"): the seasons from the least to the most. A mark is a word of its own
    // ("s0urce", "H4S5S" are none), not in square brackets (a note: "[2017 S01 The Return]");
    // season 0 (specials, another numbering beside: "S04E29 … S00E36") left out
    static MARKS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^(?:s\d{1,2}(?:e\d{1,4})?)+$").unwrap());
    static MARK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)s(\d{1,2})").unwrap());
    static NOTE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[[^\]]*\]").unwrap());
    let mut marked: Vec<u32> = Vec::new();
    for word in NOTE.replace_all(&n, " ").split(|c: char| !c.is_alphanumeric()).filter(|w| MARKS.is_match(w)) {
        for m in MARK.captures_iter(word) {
            if let Ok(season) = m[1].parse::<u32>()
                && season > 0
                && !marked.contains(&season)
            {
                marked.push(season);
            }
        }
    }
    if marked.len() > 1 {
        let (a, b) = (*marked.iter().min().unwrap(), *marked.iter().max().unwrap());
        return (Some(a), Some((a, b)), Vec::new());
    }
    // several seasons
    if let Some(c) = SEASONS.captures(&n) {
        let (a, b): (u32, u32) = (c["a"].parse().unwrap_or(0), c["b"].parse().unwrap_or(0));
        if b > a {
            return (Some(a), Some((a, b)), Vec::new());
        }
    }
    // "S01-05E01-50": seasons from-to, their episodes from-to (a whole series)
    static SEASONS_EPISODES: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|[^a-z0-9])s0*(?P<a>\d{1,2}) ?- ?s?0*(?P<b>\d{1,2}) ?e\d{1,3} ?- ?e?\d{1,3}(?:[^0-9a-z]|$)").unwrap());
    if let Some(c) = SEASONS_EPISODES.captures(&n) {
        let (a, b): (u32, u32) = (c["a"].parse().unwrap_or(0), c["b"].parse().unwrap_or(0));
        if b > a {
            return (Some(a), Some((a, b)), Vec::new());
        }
    }
    // "(1-8 сезон)": the numbers before the word
    static SEASONS_BEFORE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|[^0-9a-z])0*(?P<a>\d{1,2}) ?- ?0*(?P<b>\d{1,2}) seasons?(?:[^a-z]|$)").unwrap());
    if let Some(c) = SEASONS_BEFORE.captures(&n) {
        let (a, b): (u32, u32) = (c["a"].parse().unwrap_or(0), c["b"].parse().unwrap_or(0));
        if b > a {
            return (Some(a), Some((a, b)), Vec::new());
        }
    }
    // "Season 1 2 3 4 5", "Season 1,2,3,4,5&6": seasons listed
    static LIST: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|[^a-z])seasons?:? ?(\d{1,2}(?: ?(?:,|&|\+|and| ) ?\d{1,2}){2,})(?:[^0-9]|$)").unwrap());
    if let Some(c) = LIST.captures(&n) {
        let all: Vec<u32> = c[1].split(|ch: char| !ch.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect();
        if let (Some(&a), Some(&b)) = (all.iter().min(), all.iter().max()) && b > a {
            return (Some(a), Some((a, b)), Vec::new());
        }
    }
    // "3x01-08", "3x01-3x08"
    static XRANGE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|[^a-z0-9])(?P<s>\d{1,2})x(?P<a>\d{2,3}) ?- ?(?:\d{1,2}x)?(?P<b>\d{2,3})(?:[^0-9a-z]|$)").unwrap());
    if let Some(c) = XRANGE.captures(&n) {
        let (a, b): (u32, u32) = (c["a"].parse().unwrap_or(0), c["b"].parse().unwrap_or(0));
        if b > a && b - a < 100 {
            return (c["s"].parse().ok(), None, (a..=b).collect());
        }
    }
    // episodes from–to said by a word ("Episode 121-125", "EP(01-08)"), of the season said
    static EPISODES: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:^|[^a-z0-9])ep(?:isodes?|s)?:? ?\(?0*(?P<a>\d{1,4}) ?- ?0*(?P<b>\d{1,4})\)?(?:[^0-9a-z]|$)").unwrap()
    });
    if let Some(c) = EPISODES.captures(&n) {
        let (a, b): (u32, u32) = (c["a"].parse().unwrap_or(0), c["b"].parse().unwrap_or(0));
        if b > a && b - a < 100 {
            let season = SEASON.captures(&n).and_then(|c| c.name("s").or(c.name("t"))).and_then(|s| s.as_str().parse().ok());
            return (season, None, (a..=b).collect());
        }
    }
    // episodes from–to ("S01E01-08", "E01-E08")
    // (to the last one said: "E01-02-03"; "S1E1-S1E6" of one season; "E01+02" those listed)
    static EACH_IN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)([-+]) ?(?:s(\d{1,2}))?e?(\d{1,3})").unwrap());
    if let Some(c) = RANGE.captures(&n) {
        let a: u32 = c["a"].parse().unwrap_or(0);
        let parts: Vec<(bool, Option<u32>, u32)> = EACH_IN.captures_iter(&c["rest"]).map(|p| (&p[1] == "+", p.get(2).and_then(|s| s.as_str().parse().ok()), p[3].parse().unwrap_or(0))).collect();
        let season_said = c.name("s").and_then(|s| s.as_str().parse::<u32>().ok());
        let one_season = parts.iter().all(|(_, s, _)| s.is_none() || *s == season_said);
        let b = parts.last().map_or(a, |p| p.2);
        if one_season && parts.iter().all(|(plus, _, _)| *plus) {
            let mut listed: Vec<u32> = std::iter::once(a).chain(parts.iter().map(|p| p.2)).collect();
            listed.sort_unstable();
            listed.dedup();
            let season = season_said.or_else(|| SEASON.captures(&n).and_then(|c| c.name("s").or(c.name("t"))).and_then(|s| s.as_str().parse().ok()));
            return (season, None, listed);
        }
        if one_season && b > a && b - a < 100 {
            let season = c.name("s").and_then(|s| s.as_str().parse().ok()).or_else(|| SEASON.captures(&n).and_then(|c| c.name("s").or(c.name("t"))).and_then(|s| s.as_str().parse().ok()));
            return (season, None, (a..=b).collect());
        }
    }
    // (a whole name, its show's not cut off: a number alone may be the show's, "24 Godziny")
    // episodes listed one by one ("8x12 8x13", "S01E01 S01E02"), of one season
    static EACH: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\b(?:s(?P<s>\d{1,2}) ?e(?P<e>\d{1,3})|(?P<t>\d{1,2})x(?P<f>\d{2,3}))\b").unwrap());
    let each: Vec<(u32, u32)> = EACH
        .captures_iter(&n)
        .filter_map(|c| Some((c.name("s").or(c.name("t"))?.as_str().parse().ok()?, c.name("e").or(c.name("f"))?.as_str().parse().ok()?)))
        .collect();
    if each.len() > 1 && each.iter().all(|(s, _)| *s == each[0].0) {
        let mut episodes: Vec<u32> = each.iter().map(|(_, e)| *e).collect();
        episodes.sort_unstable();
        episodes.dedup();
        if episodes.len() > 1 {
            return (Some(each[0].0), None, episodes);
        }
    }
    // ("1 série", "2. serie", "3rd Season": a season, no episode)
    if let Some(t) = SEASON.captures(&n).and_then(|c| c.name("t")).and_then(|t| t.as_str().parse::<u32>().ok())
        && !EPISODE_SAID.is_match(&n)
    {
        return (Some(t), None, Vec::new());
    }
    if let Some(e) = rules.parse_episode(&n, None, None).filter(|e| !whole || e.season.is_some()) {
        // (an episode alone: its season said elsewhere, "Season 2 Episode 5" read above, "[S2] - 05")
        let season = e.season.or_else(|| SEASON.captures(&n).and_then(|c| c.name("s").or(c.name("t"))).and_then(|s| s.as_str().parse().ok()));
        return (season, None, e.episodes);
    }
    if let Some(c) = SEASON.captures(&n) {
        return (c.name("s").or(c.name("t")).and_then(|s| s.as_str().parse().ok()), None, Vec::new());
    }
    // "Complete Series", or "COMPLETE" with no season said: every season
    static ALONE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|[^a-z])(?:complete|completa|komplet|kompletn[ií])(?:[^a-z]|$)").unwrap());
    if COMPLETE.is_match(&n) || ALONE.is_match(&n) {
        return (Some(1), Some((1, u32::MAX)), Vec::new());
    }
    (None, None, Vec::new())
}

static SEASON_WORDS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^(?P<show>.*?)\b(?:season|série|serie|řada|staffel|saison)\s*(?P<s>\d{1,2})\b").unwrap());

/// How a user wants releases picked.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// The qualities taken, best first ("1080p"); nothing else is ever picked by itself
    pub qualities: Vec<String>,
    /// Groups preferred, best first
    pub groups: Vec<String>,
    /// Groups never taken
    pub avoided_groups: Vec<String>,
    /// Sources, best first (one not listed: after them)
    pub sources: Vec<String>,
    /// Codecs, best first; "H.265 10bit" sets 10-bit apart ("H.265" alone: both)
    pub codecs: Vec<String>,
    /// Dynamic ranges, best first: "SDR", "HDR10", "Dolby Vision" (one not listed: after them;
    /// what a player cannot show it converts, or shows wrong)
    pub ranges: Vec<String>,
    /// The sound's languages wanted, best first: "original" (the show's own), a language
    /// ("czech": a dub), "any". The original is always fine as the last resort.
    pub sounds: Vec<String>,
    /// Seeders a release needs to count as available: available ones before the others,
    /// whatever else (a preferred codec without seeders loses to another that comes)
    pub min_seeders: i64,
    /// Seeders a release needs to be downloaded without asking (with every preference met)
    pub sure_seeders: i64,
    /// The episodes' titles (TVmaze) of the season looked for: cut out of names before a known
    /// group is looked for in them (an episode called like a group is no group). Not kept.
    #[serde(skip)]
    pub titles: Vec<String>,
    /// The show's other names (TVmaze's): a release named so is it. Not kept.
    #[serde(skip)]
    pub names: Vec<String>,
    /// The year the show began: a release that says an earlier one is another show of its name
    /// ("Doctor Who (1963)" for the one of 2005). Not kept.
    #[serde(skip)]
    pub year: Option<i32>,
    /// The year the season searched ended: a release that says a later one is another show of
    /// its name ("Doctor Who 2005" for the one of 1963). Not kept.
    #[serde(skip)]
    pub last_year: Option<i32>,
    /// The show's episodes aired, (season, airdate "2024-03-21"): how many episodes a pack has
    /// (a season, several, every season up to when it was published). Not kept.
    #[serde(skip)]
    pub aired: Vec<(u32, String)>,
    /// How long the season's episodes are (minutes; TVmaze): with a release's size, its bit rate
    /// (how good its picture is). Not kept.
    #[serde(skip)]
    pub runtime: Option<u32>,
    /// The qualities the user allows, when `qualities` was widened to every one (see
    /// `any_quality`; empty: `qualities` are). Not kept.
    #[serde(skip)]
    pub allowed: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            qualities: vec!["1080p".into()],
            groups: Vec::new(),
            avoided_groups: Vec::new(),
            // (WEB-DL and BluRay one place: the codec decides between them)
            sources: vec!["WEB-DL / BluRay".into(), "WEB".into(), "WEBRip".into()],
            // H.265 first (a smaller file for the same quality; TVs play it since about 2016),
            // H.264 (every TV), AV1 last (only newer TVs, about 2021 on, play it). An older TV
            // may want H.264 first. The bit depth told apart only when listed: "H.265 10bit"
            codecs: vec!["H.265".into(), "H.264".into(), "AV1".into()],
            ranges: vec!["SDR".into(), "HDR10".into(), "Dolby Vision".into()],
            sounds: vec!["original".into()],
            min_seeders: 3,
            sure_seeders: 10,
            titles: Vec::new(),
            names: Vec::new(),
            year: None,
            last_year: None,
            aired: Vec::new(),
            runtime: None,
            allowed: Vec::new(),
        }
    }
}

/// The least size an episode can have in a quality (MB): a smaller one is no real release.
fn least_mb(quality: &str) -> i64 {
    match quality {
        "2160p" => 800,
        "1440p" => 400,
        "1080p" => 250,
        "720p" => 120,
        _ => 50,
    }
}

/// A release that is what is wanted, with what its name says.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub release: Release,
    pub info: Info,
    /// Its size an episode (bytes; 0: not known)
    pub per_episode: i64,
    /// The season looked for
    pub season: u32,
    /// A pack with fewer files than its seasons' episodes, which ones it holds not read from its
    /// files: (its files, the episodes): it may not be whole
    pub short: Option<(i64, i64)>,
}

/// How good a picture likely is, by its bit rate against the ideal for its resolution (the
/// codec counted in), as said to people.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Picture {
    Poor,
    Fair,
    Good,
    VeryGood,
    Excellent,
    /// Over twice the ideal: room taken for what can hardly be seen (a remux)
    NeedlesslyBig,
}

impl Picture {
    /// Its stars (a needlessly big one: five, its picture as good as it gets).
    pub fn stars(self) -> u8 {
        match self {
            Picture::Poor => 1,
            Picture::Fair => 2,
            Picture::Good => 3,
            Picture::VeryGood => 4,
            Picture::Excellent | Picture::NeedlesslyBig => 5,
        }
    }

    /// At most what its resolution can show, on one scale for all (1080p and above: five
    /// stars; 720p: two; lower or not said: one): sharper than its pixels it never is.
    pub fn capped(self, quality: Option<&str>) -> Picture {
        let most = match quality {
            Some("2160p" | "1440p" | "1080p") => return self,
            Some("720p") => Picture::Fair,
            _ => Picture::Poor,
        };
        if self.stars() > most.stars() { most } else { self }
    }

    /// Its stars in halves (2 to 10), from the bit rate over the ideal one: each star's band split
    /// (four stars 0.7 to 0.9: 4 to 0.8, 4.5 from it); on its resolution's scale (1080p and
    /// above up to five; 720p its own stars made smaller, up to two; lower one).
    pub fn half_stars(ratio: f64, quality: Option<&str>) -> u8 {
        // (each half star down 22 % fewer bits: the picture grows as the log of them, not in
        // step; five from the ideal; so on a corpus of 4800 releases spread, not most at one
        // and a half or five)
        let half = HALF_STEPS.iter().position(|t| ratio >= *t).map_or(2, |i| 10 - i as u8);
        // (720p on its own scale made smaller, not cut: its best two stars, as a weak 1080p; a
        // very good one one and a half; lower resolutions one)
        match quality {
            Some("2160p" | "1440p" | "1080p") => half,
            Some("720p") => ((f64::from(half) * 0.4).round() as u8).max(2),
            _ => 2,
        }
    }

    /// From the bit rate over the ideal one (the whole stars of half_stars).
    pub fn of(ratio: f64) -> Picture {
        match ratio {
            r if r < HALF_STEPS[6] => Picture::Poor,
            r if r < HALF_STEPS[4] => Picture::Fair,
            r if r < HALF_STEPS[2] => Picture::Good,
            r if r < HALF_STEPS[0] => Picture::VeryGood,
            r if r <= 2.0 => Picture::Excellent,
            _ => Picture::NeedlesslyBig,
        }
    }
}

/// Where each half star begins, in bit rate over the ideal one, the best first: five from the
/// ideal, each half star down 22 % fewer bits (0.78 of the one above).
const HALF_STEPS: [f64; 8] = [1.0, 0.78, 0.608, 0.475, 0.370, 0.289, 0.225, 0.176];

/// A WEB-DL, the service's stream as it sent it, counted as this many times its bit rate: the
/// service's encoder, from the master, beats an encoding of the stream again at the same bit rate
/// (no step: the same bit rate half a star or so above an encoded one, not one and a half).
const STREAM_AS_SENT: f64 = 1.3;

impl Candidate {
    /// Its picture's bit rate, as H.264 would need for the same (H.265 about 1.5 times fewer
    /// bits, 1.65 when 10-bit, AV1 about 1.8 times; XviD's 0.6 of them), Mb/s: its size an episode over the episode's length, less what
    /// its sound tracks besides the first take (several: about 0.4 Mb/s each, a dub in AC3 5.1
    /// or AAC).
    /// None: its size not known.
    pub fn video_mbps(&self, runtime: Option<u32>) -> Option<f64> {
        if self.per_episode <= 0 {
            return None;
        }
        let seconds = f64::from(runtime.filter(|m| *m > 0).unwrap_or(45)) * 60.0;
        let all = self.per_episode as f64 * 8.0 / seconds / 1e6;
        // (MULTi, DUAL: at least one track besides; languages named: one each besides the first)
        let extra = if self.info.multi { self.info.languages.len().saturating_sub(1).max(1) } else { 0 };
        let video = (all - 0.4 * extra as f64).max(all * 0.5);
        Some(
            video
                * match self.info.codec {
                    // (10-bit, said: a little more saved; not said or 8-bit: less)
                    Some("H.265") if self.info.ten_bit => 1.65,
                    Some("H.265") => 1.5,
                    Some("AV1") => 1.8,
                    // (an older codec: H.264 needs about 0.6 of its bits)
                    Some("XviD") => 0.6,
                    _ => 1.0,
                },
        )
    }

    /// The bit rate (as H.264, Mb/s) at which its resolution looks as good as it gets: more
    /// takes room and shows little (3 GB for 45 minutes of 1080p, a good BluRay encode's).
    pub fn ideal_mbps(&self) -> f64 {
        match self.info.quality {
            Some("2160p") => 25.0,
            Some("1440p") => 14.0,
            Some("720p") => 4.0,
            Some("576p") | Some("480p") => 2.0,
            _ => 9.0,
        }
    }

    /// Its picture's bit rate over the ideal one (None: its size not known). A WEB-DL, the
    /// service's own stream as sent: its bit rate counted 1.3 times (see STREAM_AS_SENT).
    /// Encoded again (a WEBRip, a WEB-DL "x265"): by its bit rate, four and a half stars at most.
    pub fn picture_ratio(&self, runtime: Option<u32>) -> Option<f64> {
        let r = self.video_mbps(runtime)? / self.ideal_mbps();
        Some(match self.info.source {
            // (encoded by its group, "x265": no stream as it came, judged by its bit rate; a
            // "WEB" one with the stream's own codec, "H264", is one)
            Some("WEB-DL") | Some("WEB") if !self.info.encoded => r * STREAM_AS_SENT,
            // (a stream encoded again, a WEBRip or a WEB-DL its group encoded ("x265"), alike:
            // from a WEB-DL, or a better one (4K), judged by its bit rate, four and a half stars at
            // most: encoded twice, some is lost; a bigger one not better, so a ceiling)
            Some("WEBRip") | Some("WEB-DL") | Some("WEB") => r.min(0.89),
            _ => r,
        })
    }

    /// How good its picture is likely to be (higher is better), in tenths of the ideal bit
    /// rate: more is better up to the ideal; over it alike (a smaller one then as good), over
    /// twice it (a remux, 30 GB an episode) worse the bigger. Not known: as 0.6 of the ideal.
    /// (Steps of a tenth: ones about as big are alike, their seeders decide.)
    /// Its stars in halves (see Picture::half_stars; None: its size not known).
    pub fn half_stars(&self, runtime: Option<u32>) -> Option<u8> {
        self.picture_ratio(runtime).map(|r| Picture::half_stars(r, self.info.quality))
    }

    pub fn picture(&self, runtime: Option<u32>) -> i64 {
        (self.picture_value(runtime) * 10.0).round() as i64
    }

    /// The same not in steps: 1.0 the ideal (options tell themselves apart by it, see
    /// missing::season_options).
    pub fn picture_value(&self, runtime: Option<u32>) -> f64 {
        let r = self.picture_ratio(runtime).unwrap_or(0.6);
        if r <= 1.0 {
            r
        } else if r <= 2.0 {
            1.0
        } else {
            1.0 - (r - 2.0) * 0.5
        }
    }
}

/// A release's name read as of the show searched (see `read_for`). One the source paired with
/// the show by its ID is the show whatever its name says ("hovno.1080p"); one of the show that
/// says no season ("Show E05", "Show 1080p") is of the season searched (the whole season when no
/// episode is read).
fn read_release(r: &Release, show: &str, season: u32, prefs: &Prefs) -> Info {
    let mut info = with_groups_spelling(read_for(&r.title, Some(show), &prefs.titles), prefs);
    // by another of its names ("Problem trzech ciał S01E03")
    if info.show.as_deref() != Some(show) {
        for name in &prefs.names {
            let other = with_groups_spelling(read_for(&r.title, Some(name), &prefs.titles), prefs);
            if other.show.as_deref() == Some(name.as_str()) {
                info = Info { show: Some(show.to_string()), ..other };
                break;
            }
        }
    }
    if r.of_show {
        if info.show.as_deref() != Some(show) {
            // the source says it is the show: so it is, whatever its name; its numbers read from
            // the whole name (a number alone not taken: it may be the show's, "24 Godziny")
            let (s, seasons, episodes) = numbers(&r.title, true);
            (info.season, info.seasons, info.episodes) = (s, seasons, episodes);
            info.show = Some(show.to_string());
        }
    } else if info.show.as_deref() == Some(show)
        && let Some(said) = year_in(&r.title)
        && (prefs.year.is_some_and(|began| said + 1 < began) || prefs.last_year.is_some_and(|ended| said > ended + 1))
    {
        // a year before the show began, or after the season ended: another show of its name
        // ("Doctor Who (1963)" for the one of 2005, "Doctor Who 2005" for the one of 1963)
        info.show = None;
    }
    if info.show.as_deref() == Some(show) && info.season.is_none() {
        info.season = Some(season);
    }
    // the episodes its name says it has by now ("Episodes: 1-7 of 7", "Серии: 1-7 из 7"): a
    // source that adds each one as it airs to the same torrent, its date the first one's
    if info.episodes.is_empty()
        && let Some((a, b)) = episodes_said(&r.title)
    {
        info.episodes = (a..=b).collect();
    }
    // its sound read from a video's header before (its torrent downloaded once): that, not what
    // its name says (a release whose sound proved not the one wanted not taken again)
    if let Some(sound) = crate::facts::of(&r.title, crate::facts::hash_of(r).as_deref(), r.size).and_then(|f| f.sound).filter(|s| !s.is_empty()) {
        info.languages = sound.iter().filter_map(|c| language_of_code(c)).collect();
        info.languages.dedup();
        info.multi = sound.len() > 1;
        info.dubbed = false;
    }
    // every season: the ones begun when it was published (none known: as many as there are)
    if let Some((first, u32::MAX)) = info.seasons {
        let by = published(r);
        let last = prefs.aired.iter().filter(|(s, d)| *s > 0 && by.is_none_or(|b| d.as_str() <= b)).map(|(s, _)| *s).max();
        if let Some(last) = last.filter(|l| *l >= first) {
            info.seasons = Some((first, last));
        }
    }
    info
}

/// The day a release was published ("2024-03-21"), as its source says.
fn published(r: &Release) -> Option<&str> {
    r.publish_date.as_deref().and_then(|d| d.get(..10)).filter(|d| d.len() == 10 && d.as_bytes()[4] == b'-')
}

/// How many episodes it has: of a pack, the episodes its seasons had aired when it was published
/// (as TVmaze says; not known: the episodes wanted a season); else the episodes its name says.
fn episode_count(r: &Release, info: &Info, wanted: &[u32], prefs: &Prefs) -> i64 {
    if !info.is_season_pack() {
        return info.episodes.len().max(1) as i64;
    }
    let (a, b) = info.seasons.unwrap_or((info.season.unwrap_or(0), info.season.unwrap_or(0)));
    let guess = wanted.len().max(1) as i64 * info.season_count().unwrap_or(1) as i64;
    if b == u32::MAX || prefs.aired.is_empty() {
        return guess;
    }
    let by = published(r);
    let count = |s: u32| prefs.aired.iter().filter(|(x, d)| *x == s && by.is_none_or(|b| d.as_str() <= b)).count() as i64;
    let counts: Vec<i64> = (a..=b).map(count).collect();
    // (a season with none aired by then: not known, the guess)
    if counts.contains(&0) { guess } else { counts.iter().sum() }
}

/// How many days a release may come out before its season airs (TVmaze's dates are a
/// broadcast's: a streaming service may give the season a few weeks earlier).
const EARLY_DAYS: i64 = 30;

/// The day number of a date ("2024-03-21"), to count days between two.
fn day_number(date: &str) -> Option<i64> {
    let (y, m, d) = (date.get(..4)?.parse::<i64>().ok()?, date.get(5..7)?.parse::<i64>().ok()?, date.get(8..10)?.parse::<i64>().ok()?);
    // (days from civil: March first, so a leap day ends the year)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy)
}

/// The day its season began airing (TVmaze), when a release came out well before it: so it is
/// another numbering's season, not this one (Netflix's "Season 3" of August 2020 is the
/// broadcast's S02E07-12; its season 3 began in February 2021).
fn before_airing(r: &Release, info: &Info, prefs: &Prefs) -> Option<String> {
    let by = day_number(published(r)?)?;
    let season = info.seasons.map(|(a, _)| a).or(info.season).filter(|s| *s > 0)?;
    let first = prefs.aired.iter().filter(|(s, _)| *s == season).map(|(_, d)| d.as_str()).min()?;
    (by + EARLY_DAYS < day_number(first)?).then(|| first.to_string())
}

/// Whether a torrent has fewer files than the episodes of its seasons (said by the source), one in
/// ten spared: it may not be whole. (More files say nothing: subtitles, samples, pictures go with
/// the episodes; one file: a source's number not to be believed.)
pub fn too_few_files(r: &Release, episodes: i64) -> bool {
    // (a file may hold two episodes, "E01-E02" a pilot: one in ten may be missing)
    let spare = (episodes / 10).max(1);
    r.files.is_some_and(|f| f > 1 && f + spare < episodes.max(2))
}

/// Whether a pack's files were read and hold none of the season's episodes (they are of
/// others: another numbering's season, the other seasons of several).
fn holds_none_of(r: &Release, season: u32) -> bool {
    r.holds.as_ref().is_some_and(|h| !h.is_empty() && !h.iter().any(|(s, _)| *s == season))
}

/// The year a name says of its show: in brackets ("Show (2005) S01", "Show [2017-2020]") or right
/// after its name ("Doctor.Who.2005.S01"); 2005, 2017.
fn year_in(name: &str) -> Option<i32> {
    static YEAR: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)[(\[*]\s*((?:19|20)\d{2})\s*(?:[)\]*]|[-–,/ ])|[ .]((?:19|20)\d{2})[ .]+(?:s\d{1,2}|season|complete)").unwrap()
    });
    let c = YEAR.captures(name)?;
    c.get(1).or(c.get(2))?.as_str().parse().ok()
}

/// The releases that are this show's season (one of `wanted`, or the whole season), in an
/// allowed quality, not avoided: the rest left out (another show, another season, no seeders, too small to be real).
/// `original`: the show's original language (TVmaze's, "English"): a release without it is
/// never taken (more than its quality).
pub fn candidates(found: &[Release], show: &str, original: Option<&str>, season: u32, wanted: &[u32], prefs: &Prefs) -> Vec<Candidate> {
    let show_n = norm(show);
    let mut seen = BTreeSet::new();
    found
        .iter()
        // the same torrent from several sources once: the same hash and size (a source that
        // gives one hash, or none, for all its releases would make them one)
        .filter(|r| match r.info_hash.as_deref().filter(|h| !h.trim().is_empty()) {
            Some(h) => seen.insert((h.to_lowercase(), r.size)),
            None => true,
        })
        .filter_map(|r| {
            let info = read_release(r, show, season, prefs);
            let quality = info.quality?;
            let same_show = info.show.as_deref().is_some_and(|s| {
                let s = norm(s);
                s == show_n || s.trim_start_matches("the ") == show_n.trim_start_matches("the ")
            });
            let count = episode_count(r, &info, wanted, prefs);
            let episodes_ok = (info.is_season_pack() && !holds_none_of(r, season)) || info.episodes.iter().any(|e| wanted.contains(e));
            let short = (info.is_season_pack() && too_few_files(r, count) && r.holds.as_ref().is_none_or(Vec::is_empty)).then(|| (r.files.unwrap_or(0), count));
            let real_size = r.size <= 0 || r.size / 1_000_000 >= least_mb(quality) * count;
            (same_show
                && info.sound_rank(&prefs.sounds, original).is_some()
                && info.has_season(season)
                && episodes_ok
                // (none known by asking its torrent: kept, its option told dead, ranked last; a
                // source's none: left out)
                && (r.seeders.is_none_or(|s| s > 0) || r.checked.is_some_and(|s| s.seeds().is_some()))
                && real_size
                && before_airing(r, &info, prefs).is_none()
                && prefs.qualities.iter().any(|q| q == quality))
            .then(|| {
                // (a pack's size over the episodes it holds, when its files were read)
                let held = r.holds.as_ref().map_or(0, |h| h.len() as i64);
                let per_episode = match () {
                    _ if r.size <= 0 || info.season_count().is_none() => 0,
                    _ if held > 0 => r.size / held,
                    // (as few files as a source says, over them: the pack may hold only so many;
                    // one file said, not believed: some sources say 1 of any torrent)
                    _ => r.size / short.filter(|(f, _)| *f > 1).map_or(count, |(f, _)| f),
                };
                Candidate { per_episode, release: r.clone(), info, season, short }
            })
        })
        .collect()
}

/// Why a release found is no candidate (None: it is one): for the log, to see what a source
/// gives and what is left out.
pub fn why_not(r: &Release, show: &str, original: Option<&str>, season: u32, wanted: &[u32], prefs: &Prefs) -> Option<String> {
    let info = read_release(r, show, season, prefs);
    let Some(quality) = info.quality else { return Some("no quality read".into()) };
    let show_n = norm(show);
    if !info.show.as_deref().is_some_and(|s| {
        let s = norm(s);
        s == show_n || s.trim_start_matches("the ") == show_n.trim_start_matches("the ")
    }) {
        return Some(format!("show read as {:?}", info.show));
    }
    if !info.has_season(season) {
        return Some(format!("season read as {:?} {:?}", info.season, info.seasons));
    }
    if let Some(first) = before_airing(r, &info, prefs) {
        return Some(format!("published {}, before its season aired ({first}): another numbering", published(r).unwrap_or("?")));
    }
    if info.is_season_pack() && holds_none_of(r, season) {
        return Some(format!("its files hold none of season {season}: {:?}", r.holds.as_deref().unwrap_or_default()));
    }
    if !(info.is_season_pack() || info.episodes.iter().any(|e| wanted.contains(e))) {
        return Some(format!("episodes {:?} not wanted", info.episodes));
    }
    if info.sound_rank(&prefs.sounds, original).is_none() {
        return Some("sound not allowed".into());
    }
    if r.seeders.is_some_and(|s| s <= 0) {
        return Some("no seeders".into());
    }
    let count = episode_count(r, &info, wanted, prefs);
    if r.size > 0 && r.size / 1_000_000 < least_mb(quality) * count {
        return Some(format!("too small ({} MB)", r.size / 1_000_000));
    }
    if !prefs.qualities.iter().any(|q| q == quality) {
        return Some(format!("quality {quality} not allowed"));
    }
    if info.group.is_none() {
        return Some("candidate, no group".into());
    }
    None
}

/// How good a candidate is within its quality (higher is better): one that comes (enough
/// seeders) first; then the group wanted (the library's); a very good picture or better (four
/// stars) before a worse one, among those the codec preferred (with its bit depth, as listed)
/// before the better picture, among worse ones the better picture first (see
/// `Candidate::picture`); then source, preferred groups, original sound, seeders.
type Score = (i8, bool, i64, i64, i64, i64, i64, i64, bool, i64);

/// Where a release's source is in `sources` (higher is better); an entry may name several sharing
/// one place ("WEB-DL / BluRay": the codec then decides between them).
fn source_rank(sources: &[String], source: Option<&str>) -> i64 {
    source
        .and_then(|v| sources.iter().position(|x| x.split('/').any(|y| y.trim().eq_ignore_ascii_case(v))))
        .map_or(-(sources.len() as i64) - 1, |p| -(p as i64))
}

/// What the settings prefer of a release besides its picture and codec (higher is better): its
/// dynamic range, its source ("WEB" with the stream's own codec, "H264", not encoded by its
/// group: a WEB-DL, as the scene says it since 2020; judged so for its picture too), not dubbed.
pub fn taste(c: &Candidate, prefs: &Prefs) -> (i64, i64, bool) {
    let source = if c.info.source == Some("WEB") && !c.info.encoded { Some("WEB-DL") } else { c.info.source };
    (range_rank(&prefs.ranges, &c.info), source_rank(&prefs.sources, source), !c.info.dubbed)
}

fn score(c: &Candidate, prefs: &Prefs, group: Option<&str>) -> Score {
    let g = c.info.group.as_deref();
    let seeders = c.release.seeders.unwrap_or(0);
    let picture = c.picture(prefs.runtime);
    let codec = codec_rank(&prefs.codecs, &c.info);
    // the more stars (in halves) first; alike in them, the codec preferred (the better picture by
    // half a star goes before it: it is seen)
    let half = c.half_stars(prefs.runtime).map_or(0, i64::from);
    (
        // enough seeders known first, then not known (may come), then too few known
        match c.release.seeders {
            Some(s) if s >= prefs.min_seeders => 2,
            None => 1,
            Some(_) => 0,
        },
        group.is_some_and(|want| {
            let (want, quality) = crate::missing::library_parts(want);
            g.is_some_and(|g| g.eq_ignore_ascii_case(want)) && quality.is_none_or(|q| c.info.quality == Some(q))
        }),
        half,
        codec,
        picture,
        codec,
        range_rank(&prefs.ranges, &c.info),
        taste(c, prefs).1,
        !c.info.dubbed,
        seeders,
    )
}

/// Where a release's dynamic range is in `ranges` (higher is better): the best of those it plays
/// in; none listed: after all.
pub fn range_rank(ranges: &[String], info: &Info) -> i64 {
    info.ranges()
        .iter()
        .filter_map(|r| ranges.iter().position(|x| x.eq_ignore_ascii_case(r)))
        .min()
        .map_or(-(ranges.len() as i64) - 1, |p| -(p as i64))
}

/// Where a release's codec is in `codecs` (higher is better): "H.265 10bit" when listed so,
/// else its codec ("H.265"); not listed: after all.
pub fn codec_rank(codecs: &[String], info: &Info) -> i64 {
    let Some(codec) = info.codec else { return -(codecs.len() as i64) - 1 };
    let with_depth = format!("{codec} {}", if info.ten_bit { "10bit" } else { "8bit" });
    codecs
        .iter()
        .position(|x| x.eq_ignore_ascii_case(&with_depth))
        .or_else(|| codecs.iter().position(|x| x.eq_ignore_ascii_case(codec)))
        .map_or(-(codecs.len() as i64) - 1, |p| -(p as i64))
}

/// Why a choice is not sure enough to download without asking.
#[derive(Clone, Debug, PartialEq)]
pub enum Doubt {
    /// Fewer seeders than `sure_seeders` (unknown: -1)
    FewSeeders { release: String, seeders: i64 },
    /// A codec not among those listed
    Codec { release: String, codec: String },
    /// A source not among those listed
    Source { release: String, source: String },
    /// Not in the first language wanted (none had it)
    Sound { release: String },
    /// In a quality not allowed (nothing in one allowed): which, and whether it is better than
    /// the best allowed
    Quality { release: String, quality: String, higher: bool },
    /// Its picture likely poor (two stars or fewer, by its bit rate)
    PoorPicture { release: String },
}

/// What doubts a release taken leaves (see `Doubt`).
pub fn doubts_of(c: &Candidate, prefs: &Prefs, original: Option<&str>) -> Vec<Doubt> {
    let title = || c.release.title.clone();
    let mut out = Vec::new();
    let seeders = c.release.seeders.unwrap_or(-1);
    if seeders < prefs.sure_seeders {
        out.push(Doubt::FewSeeders { release: title(), seeders });
    }
    // (the order of those listed says which come first; a warning only for one not listed)
    if !prefs.codecs.is_empty() && c.info.codec.is_some() && codec_rank(&prefs.codecs, &c.info) == -(prefs.codecs.len() as i64) - 1 {
        out.push(Doubt::Codec { release: title(), codec: c.info.codec.unwrap_or("?").to_string() + if c.info.ten_bit { " 10bit" } else { "" } });
    }
    if !prefs.sources.is_empty() && c.info.source.is_some() && source_rank(&prefs.sources, c.info.source) == -(prefs.sources.len() as i64) - 1 {
        out.push(Doubt::Source { release: title(), source: c.info.source.unwrap_or("?").to_string() });
    }
    if c.info.sound_rank(&prefs.sounds, original).is_none_or(|r| r > 0) {
        out.push(Doubt::Sound { release: title() });
    }
    if c.picture_ratio(prefs.runtime).is_some_and(|r| r < GOOD_PICTURE) {
        out.push(Doubt::PoorPicture { release: title() });
    }
    if let Some(q) = c.info.quality
        && !prefs.qualities.iter().any(|x| x == q)
    {
        let rank = |x: &str| QUALITIES.iter().position(|y| *y == x).unwrap_or(QUALITIES.len());
        let best_allowed = prefs.qualities.iter().map(|x| rank(x)).min().unwrap_or(QUALITIES.len());
        out.push(Doubt::Quality { release: title(), quality: q.to_string(), higher: q != "?" && rank(q) < best_allowed });
    }
    out
}

/// Every quality, best first; "?": not said (last: it may be anything).
pub const QUALITIES: &[&str] = &["2160p", "1440p", "1080p", "720p", "576p", "480p", "?"];

/// `prefs` taking any quality: the allowed ones first, then the others, best first (when none
/// allowed is to be had, the best there is).
pub fn any_quality(prefs: &Prefs) -> Prefs {
    let mut p = prefs.clone();
    if p.allowed.is_empty() {
        p.allowed = prefs.qualities.clone();
    }
    for q in QUALITIES {
        if !p.qualities.iter().any(|x| x == q) {
            p.qualities.push(q.to_string());
        }
    }
    p
}

/// What is taken for a season.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // one per season: its size does not matter
pub enum Choice {
    /// In this quality: a season pack, or one release per episode (episode, release). `doubts`:
    /// why it is not sure (empty: every preference met, downloaded without asking; else the
    /// user chooses, from `ranked`)
    Picked { quality: String, pack: Option<Candidate>, episodes: Vec<(u32, Candidate)>, doubts: Vec<Doubt> },
    /// No allowed quality has every episode: per quality, the episodes it has (best first).
    /// The user decides (take those, or look at other releases).
    Incomplete { have: Vec<(String, Vec<u32>)> },
}

/// The candidates best first (for the user to choose from).
pub fn ranked(found: &[Release], show: &str, original: Option<&str>, season: u32, wanted: &[u32], prefs: &Prefs) -> Vec<Candidate> {
    let mut all = candidates(found, show, original, season, wanted, prefs);
    let quality = |c: &Candidate| prefs.qualities.iter().position(|q| Some(q.as_str()) == c.info.quality).unwrap_or(usize::MAX);
    let sound = |c: &Candidate| c.info.sound_rank(&prefs.sounds, original).unwrap_or(usize::MAX);
    all.sort_by_key(|c| (picture_tier(c, prefs), quality(c), sound(c), std::cmp::Reverse(score(c, prefs, None))));
    all
}

/// How `ranked` orders a release, but for its own seeders (the last of its score): an option's
/// releases told apart by all else as a release is, then by the option's seeders (its weakest
/// release's) and how many torrents it has.
/// `picture`: its picture as the options are told apart by it (higher is better), in the place
/// of its own.
pub fn rank_but_seeders(c: &Candidate, original: Option<&str>, prefs: &Prefs, picture: i64) -> impl Ord {
    let quality = prefs.qualities.iter().position(|q| Some(q.as_str()) == c.info.quality).unwrap_or(usize::MAX);
    let sound = c.info.sound_rank(&prefs.sounds, original).unwrap_or(usize::MAX);
    let (a, b, d, e, _picture, g, h, i, j, _seeders) = score(c, prefs, None);
    (picture_tier(c, prefs), quality, sound, std::cmp::Reverse((a, b, d, e, picture, g, h, i, j)))
}

/// Under this share of the ideal bit rate a picture is poor (two and a half stars or fewer).
const GOOD_PICTURE: f64 = HALF_STEPS[4];

/// Where a release stands before its resolution is looked at: 0 a good picture (or not known);
/// 1 a resolution above every allowed one, with a good picture, in a dynamic range listed (a 4K
/// one scaled down beats a poor 1080p); 2 a poor picture, or above and in no range listed.
fn picture_tier(c: &Candidate, prefs: &Prefs) -> u8 {
    if c.picture_ratio(prefs.runtime).is_some_and(|r| r < GOOD_PICTURE) {
        return 2;
    }
    let allowed = if prefs.allowed.is_empty() { &prefs.qualities } else { &prefs.allowed };
    let rank = |x: &str| QUALITIES.iter().position(|y| *y == x).unwrap_or(QUALITIES.len());
    let best_allowed = allowed.iter().map(|x| rank(x)).min().unwrap_or(QUALITIES.len());
    let above = c.info.quality.is_some_and(|q| q != "?" && rank(q) < best_allowed);
    if !above {
        0
    } else if range_rank(&prefs.ranges, &c.info) > -(prefs.ranges.len() as i64) - 1 {
        1
    } else {
        2
    }
}

/// Which releases to take for `wanted` (episodes of one season), by the rules above. `library`:
/// the group of episodes of this season already there (kept the same).
pub fn choose(found: &[Release], show: &str, original: Option<&str>, season: u32, wanted: &[u32], prefs: &Prefs, library: Option<&str>) -> Choice {
    let all = candidates(found, show, original, season, wanted, prefs);
    let mut have = Vec::new();
    for quality in &prefs.qualities {
        let mut here: Vec<&Candidate> = all.iter().filter(|c| c.info.quality == Some(quality.as_str())).collect();
        // the best sound there is (a dub wanted: the releases with it, when there are any)
        if let Some(best) = here.iter().filter_map(|c| c.info.sound_rank(&prefs.sounds, original)).min() {
            here.retain(|c| c.info.sound_rank(&prefs.sounds, original) == Some(best));
        }
        // a season pack: one release, one group, all episodes
        let best_pack = here.iter().filter(|c| c.info.is_season_pack()).max_by_key(|c| score(c, prefs, library)).copied();
        if let Some(pack) = best_pack {
            let doubts = doubts_of(pack, prefs, original);
            return Choice::Picked { quality: quality.clone(), pack: Some(pack.clone()), episodes: Vec::new(), doubts };
        }
        let covered: Vec<u32> = wanted.iter().copied().filter(|e| here.iter().any(|c| c.info.episodes.contains(e))).collect();
        if covered.len() < wanted.len() {
            have.push((quality.clone(), covered));
            continue;
        }
        // one group for them all: the library's, else the one with most of them (preferred
        // groups first among equals)
        let groups: BTreeSet<String> = here.iter().filter_map(|c| c.info.group.clone()).collect();
        // (counting releases that come: a group nobody shares is no group to keep to)
        let comes = |c: &Candidate| c.release.seeders.is_none_or(|s| s >= prefs.min_seeders);
        let covers = |g: &str| wanted.iter().filter(|e| here.iter().any(|c| comes(c) && c.info.episodes.contains(e) && c.info.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(g)))).count();
        // (among equals: the preferred one, then the one whose best release is best: source,
        // codec, seeders)
        let best_of = |g: &str| here.iter().filter(|c| c.info.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(g))).map(|c| score(c, prefs, None)).max();
        let group = library
            .filter(|l| covers(l) > 0)
            .map(str::to_string)
            .or_else(|| {
                groups
                    .iter()
                    .max_by_key(|g| (covers(g), best_of(g)))
                    .cloned()
            });
        let lead = group.as_deref().and_then(|g| here.iter().find(|c| c.info.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(g))));
        let mut episodes = Vec::new();
        for &e in wanted {
            let best = here
                .iter()
                .filter(|c| c.info.episodes.contains(&e))
                // the group's; else the most like it (its source and codec), then the best
                .max_by_key(|c| {
                    let like = lead.map_or((false, false), |l| (c.info.source == l.info.source, c.info.codec == l.info.codec));
                    let s = score(c, prefs, group.as_deref());
                    // available first, then the group's, then the most like it
                    (s.0, s.1, like, s)
                });
            if let Some(b) = best {
                episodes.push((e, (*b).clone()));
            }
        }
        let doubts = episodes.iter().flat_map(|(_, c)| doubts_of(c, prefs, original)).collect();
        return Choice::Picked { quality: quality.clone(), pack: None, episodes, doubts };
    }
    have.sort_by_key(|(_, eps)| std::cmp::Reverse(eps.len()));
    Choice::Incomplete { have }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn rel(title: &str, mb: i64, seeds: i64) -> Release {
        Release {
            title: title.into(),
            size: mb * 1_000_000,
            seeders: Some(seeds),
            leechers: None,
            magnet_url: None,
            download_url: None,
            // one per release (the same title is the same torrent)
            info_hash: Some(title.to_lowercase()),
            indexer: "test".into(),
            publish_date: None,
            protocol: "torrent".into(),
            info_url: None,
            ..Default::default()
        }
    }

    #[test]
    fn names() {
        let i = read("Supacell.S01E03.1080p.NF.WEB-DL.DDP5.1.H.264-FLUX");
        assert_eq!((i.quality, i.source, i.codec, i.group.as_deref(), i.season, i.episodes.clone()), (Some("1080p"), Some("WEB-DL"), Some("H.264"), Some("FLUX"), Some(1), vec![3]));
        assert_eq!(i.show.as_deref().map(norm).as_deref(), Some("supacell"));
        let p = read("Supacell.S01.2160p.WEB.H265-NTb");
        assert!(p.is_season_pack());
        assert_eq!((p.quality, p.source, p.codec), (Some("2160p"), Some("WEB"), Some("H.265")));
        let s = read("The Beverly Hillbillies - Season 1 (Complete)");
        assert_eq!((s.season, s.is_season_pack()), (Some(1), true));
    }

    #[test]
    fn original_sound() {
        let en = Some("English");
        assert!(read("Show.S01E01.1080p.WEB-DL.H264-NTb").has_original(en));
        assert!(!read("Show.S01E01.GERMAN.1080p.WEB.H264-ABC").has_original(en));
        assert!(read("Show.S01E01.German.DL.1080p.WEB.H264-ABC").has_original(en));
        assert!(read("Show.S01E01.MULTi.1080p.WEB.H264-ABC").has_original(en));
        assert!(!read("Show.S01E01.1080p.CZ.dabing.H264").has_original(en));
        assert!(read("Show.S01E01.1080p.CZ.ENG.H264").has_original(en));
        assert!(!read("Show.S01E01.DUBBED.1080p.WEB.H264-ABC").has_original(en));
        // a Czech show: Czech is the original
        assert!(read("Serial.S01E01.1080p.CZ.H264").has_original(Some("Czech")));
        // never taken, whatever its quality
        let prefs = Prefs::default();
        let found = vec![rel("Show.S01E01.GERMAN.1080p.WEB.H264-ABC", 1500, 99)];
        assert!(matches!(choose(&found, "Show", en, 1, &[1], &prefs, None), Choice::Incomplete { .. }));
        // set to any sound, or to German: taken
        let any = Prefs { sounds: vec!["any".into()], ..Prefs::default() };
        assert!(matches!(choose(&found, "Show", en, 1, &[1], &any, None), Choice::Picked { .. }));
        let german = Prefs { sounds: vec!["german".into(), "original".into()], ..Prefs::default() };
        assert!(matches!(choose(&found, "Show", en, 1, &[1], &german, None), Choice::Picked { .. }));
        // preferring a dub: an original one is taken when no dub is there, with a doubt
        let only_original = vec![rel("Show.S01E01.1080p.WEB-DL.H265-NTb", 1500, 99)];
        match choose(&only_original, "Show", en, 1, &[1], &german, None) {
            Choice::Picked { doubts, .. } => assert!(doubts.iter().any(|d| matches!(d, Doubt::Sound { .. }))),
            other => panic!("{other:?}"),
        }
        // and the dub wins when there is one
        let both = vec![rel("Show.S01E01.1080p.WEB-DL.H265-NTb", 1500, 99), rel("Show.S01E01.GERMAN.1080p.WEB.H265-Dubber", 1500, 5)];
        match choose(&both, "Show", en, 1, &[1], &german, None) {
            Choice::Picked { episodes, .. } => assert_eq!(episodes[0].1.info.group.as_deref(), Some("Dubber")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn one_quality_one_group() {
        let prefs = Prefs { qualities: vec!["1080p".into()], ..Prefs::default() };
        let found = vec![
            rel("Show.S01E01.1080p.WEB-DL.H264-NTb", 1500, 10),
            rel("Show.S01E02.1080p.WEB-DL.H264-NTb", 1500, 5),
            rel("Show.S01E02.1080p.WEB-DL.H264-FLUX", 1500, 50),
            rel("Show.S01E01.720p.WEB.H264-XYZ", 700, 99),
            rel("Other.Show.S01E01.1080p.WEB-DL.H264-NTb", 1500, 99),
        ];
        match choose(&found, "Show", Some("English"), 1, &[1, 2], &prefs, None) {
            Choice::Picked { quality, pack, episodes, .. } => {
                assert_eq!(quality, "1080p");
                assert!(pack.is_none());
                let groups: Vec<_> = episodes.iter().map(|(e, c)| (*e, c.info.group.clone().unwrap())).collect();
                // NTb has both: kept for both, though FLUX has more seeders for episode 2
                assert_eq!(groups, vec![(1, "NTb".into()), (2, "NTb".into())]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn group_when_dots_became_spaces() {
        assert_eq!(read("Tulsa King S04E10 Colloquio di fine rapporto ITA ENG 1080p AMZN WEB-DL DDP5 1 H 264-MeM GP mkv").group.as_deref(), Some("MeM GP"));
        assert_eq!(read("Tulsa King S04E10 720p WEB h264-DiRT EZTV").group.as_deref(), Some("DiRT"));
        assert_eq!(read("Show.S01E01.1080p.WEB.H264-NTb").group.as_deref(), Some("NTb"));
    }

    #[test]
    fn picture_by_bit_rate() {
        // (Tulsa King S04E10: Amazon's 1.7 GB against SkyShowtime's MULTi 2.8 GB with more
        // sound tracks: the bigger picture wins though it has fewer seeders)
        let prefs = Prefs { runtime: Some(45), ..Prefs::default() };
        let found = vec![
            rel("Tulsa.King.S04E10.1080p.AMZN.WEB-DL.DDP5.1.H.264-GeneMige", 1739, 60),
            rel("Tulsa.King.S04E10.MULTi.1080p.SKTS.WEB-DL.H.264.DDP5.1.Atmos-K83", 2780, 49),
        ];
        match choose(&found, "Tulsa King", Some("English"), 4, &[10], &prefs, None) {
            Choice::Picked { episodes, .. } => assert_eq!(episodes[0].1.info.group.as_deref(), Some("K83")),
            other => panic!("{other:?}"),
        }
        // over the ideal: alike, the seeders decide; a remux (10 times it): last
        let found = vec![
            rel("Show.S01E01.1080p.WEB-DL.H264-BIG", 4000, 20),
            rel("Show.S01E01.1080p.WEB-DL.H264-FINE", 3000, 80),
            rel("Show.S01E01.1080p.BluRay.REMUX.H264-HUGE", 30000, 200),
        ];
        match choose(&found, "Show", Some("English"), 1, &[1], &prefs, None) {
            Choice::Picked { episodes, .. } => assert_eq!(episodes[0].1.info.group.as_deref(), Some("FINE")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn one_episode_most_seeders() {
        let prefs = Prefs::default();
        let found = vec![rel("Show.S01E02.1080p.WEB-DL.H264-TEST", 1500, 20), rel("Show.S01E02.1080p.WEB-DL.H264-OTHER", 1500, 80)];
        match choose(&found, "Show", Some("English"), 1, &[2], &prefs, None) {
            Choice::Picked { episodes, .. } => assert_eq!(episodes[0].1.info.group.as_deref(), Some("OTHER")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn codec_after_availability() {
        // (an older TV: H.264 first)
        let prefs = Prefs { codecs: vec!["H.264".into(), "H.265".into(), "AV1".into()], ..Prefs::default() };
        // H.264 that comes beats H.265 with many more seeders (both as good a picture: the H.265
        // smaller, as it needs fewer bits)
        let found = vec![rel("Show.S01E02.1080p.WEB-DL.H264-GrpA", 1500, 4), rel("Show.S01E02.1080p.WEB-DL.H265-GrpB", 900, 200)];
        let pick = |found: &[Release]| match choose(found, "Show", Some("English"), 1, &[2], &prefs, None) {
            Choice::Picked { episodes, .. } => episodes[0].1.info.group.clone().unwrap(),
            other => panic!("{other:?}"),
        };
        assert_eq!(pick(&found), "GrpA");
        // H.264 hardly anybody has: the H.265 that comes
        let found = vec![rel("Show.S01E02.1080p.WEB-DL.H264-GrpA", 1500, 1), rel("Show.S01E02.1080p.WEB-DL.H265-GrpB", 1500, 200)];
        assert_eq!(pick(&found), "GrpB");
        // the bit depth not told apart unless listed (more seeders win)…
        let found = vec![rel("Show.S01E02.1080p.WEB-DL.10bit.H265-GrpC", 1500, 50), rel("Show.S01E02.1080p.WEB-DL.H265-GrpD", 1500, 10)];
        assert_eq!(pick(&found), "GrpC");
        // the default order: newer first
        let both = vec![rel("Show.S01E02.1080p.WEB-DL.H264-GrpA", 1500, 40), rel("Show.S01E02.1080p.WEB-DL.H265-GrpB", 1500, 10)];
        match choose(&both, "Show", Some("English"), 1, &[2], &Prefs::default(), None) {
            Choice::Picked { episodes, .. } => assert_eq!(episodes[0].1.info.group.as_deref(), Some("GrpB")),
            other => panic!("{other:?}"),
        }
        // (8-bit listed first: still the 10-bit one, half a star better at the same size)
        let eight_first = Prefs { codecs: vec!["H.264".into(), "H.265 8bit".into(), "H.265 10bit".into()], ..Prefs::default() };
        match choose(&found, "Show", Some("English"), 1, &[2], &eight_first, None) {
            Choice::Picked { episodes, .. } => assert_eq!(episodes[0].1.info.group.as_deref(), Some("GrpC")),
            other => panic!("{other:?}"),
        }
        // …and 10-bit first when listed so
        let tenbit_first = Prefs { codecs: vec!["H.265 10bit".into(), "H.265".into(), "H.264".into()], ..Prefs::default() };
        match choose(&found, "Show", Some("English"), 1, &[2], &tenbit_first, None) {
            Choice::Picked { episodes, .. } => assert_eq!(episodes[0].1.info.group.as_deref(), Some("GrpC")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn sounds_in_order() {
        let en = Some("English");
        let prefs = Prefs { sounds: vec!["czech".into(), "slovak".into(), "original".into()], ..Prefs::default() };
        let pick = |found: &[Release]| match choose(found, "Show", en, 1, &[1], &prefs, None) {
            Choice::Picked { episodes, doubts, .. } => (episodes[0].1.info.group.clone().unwrap(), doubts.iter().any(|d| matches!(d, Doubt::Sound { .. }))),
            other => panic!("{other:?}"),
        };
        let sk_and_en = vec![rel("Show.S01E01.SLOVAK.1080p.WEB.H265-SkGrp", 1500, 50), rel("Show.S01E01.1080p.WEB-DL.H265-EnGrp", 1500, 50)];
        // Slovak before the original, but not the first wanted: a doubt
        assert_eq!(pick(&sk_and_en), ("SkGrp".to_string(), true));
        let with_cz = vec![rel("Show.S01E01.CZ.dabing.1080p.WEB.H265-CzGrp", 1500, 50), rel("Show.S01E01.SLOVAK.1080p.WEB.H265-SkGrp", 1500, 50)];
        assert_eq!(pick(&with_cz), ("CzGrp".to_string(), false));
        // the default (original): no doubt for an original one
        assert!(matches!(choose(&[rel("Show.S01E01.1080p.WEB-DL.H265-EnGrp", 1500, 50)], "Show", en, 1, &[1], &Prefs::default(), None), Choice::Picked { doubts, .. } if doubts.is_empty()));
    }

    #[test]
    fn sure_or_not() {
        let prefs = Prefs::default();
        let sure = vec![rel("Show.S01E02.1080p.WEB-DL.H265-GrpA", 1500, 40)];
        assert!(matches!(choose(&sure, "Show", Some("English"), 1, &[2], &prefs, None), Choice::Picked { doubts, .. } if doubts.is_empty()));
        let few = vec![rel("Show.S01E02.1080p.WEB-DL.H265-GrpA", 1500, 4)];
        assert!(matches!(choose(&few, "Show", Some("English"), 1, &[2], &prefs, None), Choice::Picked { doubts, .. } if matches!(doubts[0], Doubt::FewSeeders { seeders: 4, .. })));
        // a codec or source listed, though not first: no warning; one not listed: a warning
        let listed = Prefs { codecs: vec!["H.265".into(), "H.264".into()], sources: vec!["WEB-DL".into(), "WEB".into(), "WEBRip".into()], ..Prefs::default() };
        // (H.264 big enough for a good picture: no doubt about that either)
        let second = vec![rel("Show.S01E02.1080p.WEBRip.H264-GrpA", 3000, 40)];
        assert!(matches!(choose(&second, "Show", Some("English"), 1, &[2], &listed, None), Choice::Picked { doubts, .. } if doubts.is_empty()));
        let only = Prefs { codecs: vec!["H.265".into()], sources: vec!["WEB-DL".into()], ..Prefs::default() };
        let codec = vec![rel("Show.S01E02.1080p.WEB-DL.H264-GrpA", 1500, 40)];
        assert!(matches!(choose(&codec, "Show", Some("English"), 1, &[2], &only, None), Choice::Picked { doubts, .. } if matches!(doubts[0], Doubt::Codec { .. })));
        let hdtv = vec![rel("Show.S01E02.1080p.HDTV.H265-GrpA", 1500, 40)];
        assert!(matches!(choose(&hdtv, "Show", Some("English"), 1, &[2], &only, None), Choice::Picked { doubts, .. } if matches!(doubts[0], Doubt::Source { .. })));
    }

    #[test]
    fn dynamic_range_and_poor_pictures() {
        let i = read("Show.S01E01.2160p.ATVP.WEB-DL.DDP5.1.DV.HDR.H.265-FLUX");
        assert!(i.dolby_vision && i.hdr10);
        assert_eq!(i.ranges(), vec!["HDR10", "Dolby Vision"]);
        assert_eq!(read("Show.S01E01.2160p.WEB-DL.DV.H.265-X").ranges(), vec!["Dolby Vision"]);
        assert_eq!(read("Show.S01E01.1080p.WEB-DL.H.264-X").ranges(), vec!["SDR"]);
        // a poor allowed one (1080p, 600 MB H.264: under what a service sends in full) after a good
        // 4K one in HDR10; a Dolby Vision alone one not listed after both
        let prefs = Prefs { runtime: Some(45), ranges: vec!["SDR".into(), "HDR10".into()], ..Prefs::default() };
        let found = vec![
            rel("Show.S01E01.1080p.WEB-DL.H264-POOR", 600, 90),
            rel("Show.S01E01.2160p.WEB-DL.HDR.H265-UHDGrp", 12000, 30),
            rel("Show.S01E01.2160p.WEB-DL.DV.H265-DVONLY", 12000, 30),
        ];
        let order: Vec<String> = ranked(&found, "Show", Some("English"), 1, &[1], &any_quality(&prefs)).into_iter().filter_map(|c| c.info.group).collect();
        assert_eq!(order, vec!["UHDGrp", "POOR", "DVONLY"]);
        // the poor one, when taken by itself (allowed): a doubt, so asked
        assert!(matches!(choose(&found, "Show", Some("English"), 1, &[1], &prefs, None), Choice::Picked { doubts, .. } if doubts.iter().any(|d| matches!(d, Doubt::PoorPicture { .. }))));
    }

    #[test]
    fn group_that_comes() {
        let prefs = Prefs::default();
        let found = vec![
            rel("Show.S01E01.1080p.WEB-DL.H264-DEAD", 1500, 0),
            rel("Show.S01E02.1080p.WEB-DL.H264-DEAD", 1500, 0),
            rel("Show.S01E01.1080p.WEB-DL.H264-LIVE", 1500, 30),
            rel("Show.S01E02.1080p.WEB-DL.H264-LIVE", 1500, 30),
        ];
        match choose(&found, "Show", Some("English"), 1, &[1, 2], &prefs, None) {
            Choice::Picked { episodes, .. } => assert!(episodes.iter().all(|(_, c)| c.info.group.as_deref() == Some("LIVE"))),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn never_another_quality_by_itself() {
        let prefs = Prefs { qualities: vec!["1080p".into()], ..Prefs::default() };
        let found = vec![rel("Show.S01E01.1080p.WEB-DL.H264-NTb", 1500, 10), rel("Show.S01E02.720p.WEB.H264-NTb", 700, 10)];
        match choose(&found, "Show", Some("English"), 1, &[1, 2], &prefs, None) {
            Choice::Incomplete { have } => assert_eq!(have, vec![("1080p".to_string(), vec![1])]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn season_pack_and_library_group() {
        let prefs = Prefs { qualities: vec!["2160p".into(), "1080p".into()], ..Prefs::default() };
        let found = vec![rel("Show.S01.1080p.WEB-DL.H264-NTb", 12000, 20), rel("Show.S01E01.2160p.WEB.H265-FLUX", 5000, 9)];
        // 2160p lacks episode 2: the 1080p season pack
        match choose(&found, "Show", Some("English"), 1, &[1, 2], &prefs, None) {
            Choice::Picked { quality, pack: Some(p), .. } => assert_eq!((quality.as_str(), p.info.group.as_deref()), ("1080p", Some("NTb"))),
            other => panic!("{other:?}"),
        }
        let prefs = Prefs { qualities: vec!["1080p".into()], ..Prefs::default() };
        let singles = vec![rel("Show.S01E04.1080p.WEB-DL.H264-NTb", 1500, 50), rel("Show.S01E04.1080p.WEB-DL.H264-FLUX", 1500, 5)];
        match choose(&singles, "Show", Some("English"), 1, &[4], &prefs, Some("FLUX")) {
            Choice::Picked { episodes, .. } => assert_eq!(episodes[0].1.info.group.as_deref(), Some("FLUX")),
            other => panic!("{other:?}"),
        }
    }
}

#[cfg(test)]
mod probe_season_word {
    #[test]
    fn probe() {
        for t in ["Orphan Black Season 4 1080p NF WEBRip DD5 1 x264-NTb", "Orphan Black Season 4 Complete 1080p NF WEBRip DD5.1 x264-NTb[rartv]", "Orphan Black (2013) Season 4 S04 + Extras (1080p BluRay x265 HEVC 10bit AAC 5 1 English+German RCVR) [QxR]"] {
            let i = super::read(t);
            println!("{t}\n  show={:?} season={:?} eps={:?} pack={} q={:?} src={:?} codec={:?} group={:?}", i.show, i.season, i.episodes, i.is_season_pack(), i.quality, i.source, i.codec, i.group);
        }
    }
}

#[cfg(test)]
mod cut_names {
    use super::*;
    use super::tests::rel;

    #[test]
    fn names_of_a_show_known() {
        // (name, show searched) → (show read is it, season, seasons, episodes)
        let cases: &[(&str, &str, bool, Option<u32>, Option<(u32, u32)>, &[u32])] = &[
            ("12.12.12.S01E05.1080p.WEBRip.10Bit.DDP5.1.x265-NeoNoir", "12 12 12", true, Some(1), None, &[5]),
            ("12.12.12.S01.MULTi.VFF.AD.1080p.WEB.EAC3.5.1.Atmos.H264-FRQC", "12 12 12", true, Some(1), None, &[]),
            ("12 12 12 (2026) Season 1 S01 (2160p ATVP WEB-DL x265 HEVC 10bit DDP 5.1 Vyndros)", "12 12 12", true, Some(1), None, &[]),
            ("12 12 12 / (2026)(ENG)[1080p][S01-E3] HEVC", "12 12 12", true, Some(1), None, &[3]),
            ("12 12 12 [HDTV 720p][S01E06][Cap.106]", "12 12 12", true, Some(1), None, &[6]),
            ("12 12 12 / Season: 1 / Episodes: 1 of 8 [2026, USA, thriller, WEB-DL 1080p]", "12 12 12", true, Some(1), None, &[1]),
            ("12.12.12.S01E06-07.1080p.ATVP.WEB-DL.ITA.ENG.DDP5.1.Atmos.H.265-G66", "12 12 12", true, Some(1), None, &[6, 7]),
            ("12 12 12 S1-E7(2026) (ENG)[1080p][AVC]", "12 12 12", true, Some(1), None, &[7]),
            ("1923 S01E03 1080p WEB H264-NTb", "1923", true, Some(1), None, &[3]),
            // (seasons listed; Russian names; episodes from-to said by a word)
            ("The Sopranos: The Complete Series (Season 1,2,3,4,5&6) + Extras", "The Sopranos", true, Some(1), Some((1, 6)), &[]),
            ("Игра престолов (1-8 сезон) / Game of Thrones", "Game of Thrones", false, Some(1), Some((1, 8)), &[]),
            ("1923 Сезон 1-2", "1923", true, Some(1), Some((1, 2)), &[]),
            ("Клан Сопрано 2 сезон (1-13 из 13) / The Sopranos (2000) WEB-DL", "The Sopranos", false, Some(2), None, &[]),
            ("Черное зеркало / Black Mirror / Сезон 4 / Серии 1-6 (6) [2017, США, WEBRip 1080p] MVO + Eng Sub", "Black Mirror", true, Some(4), None, &[]),
            ("Черное зеркало / Black Mirror / Сезон 4 / Серии 1-3 (6) [2017, США, WEBRip 1080p]", "Black Mirror", true, Some(4), None, &[1, 2, 3]),
            ("The Wheel of Time (2021) Season 01 EP(01-08) [720p HQ HDRip]", "The Wheel of Time", true, Some(1), None, &[1, 2, 3, 4, 5, 6, 7, 8]),
            ("Morfeusz S01E01+02 2160p CZ SKST WEB-DL DD 5 1 H 265", "Morfeusz", true, Some(1), None, &[1, 2]),
            ("Do posledního samuraje / Ikusagami (2025) S1E1-S1E6 [1080p][WEB-DL][x264][DDP5.1]", "Ikusagami", true, Some(1), None, &[1, 2, 3, 4, 5, 6]),
            ("Reacher.S04E01-02-03.1080p.WEB-DL.x264.DUAL.5.1", "Reacher", true, Some(4), None, &[1, 2, 3]),
            ("Blade Runner 2099 1 série (2026)(CZ/EN)[2160p][HDR10/DV][HEVC]", "Blade Runner 2099", true, Some(1), None, &[]),
            ("Gentlemani / The Gentlemen 2. serie (CZ/EN)[1080p][WEB-DL]", "The Gentlemen", true, Some(2), None, &[]),
            ("Orphan Black S01-05E01-50 [Ita 1080p] [COMPLETE SERIES]", "Orphan Black", true, Some(1), Some((1, 5)), &[]),
            ("THE AGENCY S01E01-S02E10", "The Agency", true, Some(1), Some((1, 2)), &[]),
            ("1883 [HDTV 720p][Cap.104]", "1883", true, Some(1), None, &[4]),
            ("Slow Horses [HDTV 1080p][Cap.602]", "Slow Horses", true, Some(6), None, &[2]),
            ("1923 / 1923 / Season: 2 / Episodes: 1-7 of 7 [2025, USA, drama, western, WEB-DLRip]", "1923", true, Some(2), None, &[]),
            ("Yellowstone: 1923 (2022) S01-S02 (1080p BluRay x265 10bit EAC3 5.1 Ghost) [QxR]", "1923", true, Some(1), Some((1, 2)), &[]),
            ("The 100 S05E01 1080p WEB H264", "The 100", true, Some(5), None, &[1]),
            ("The 100 Girlfriends Who Really Really Love You S03E07 1080p", "The 100", false, Some(3), None, &[7]),
            ("1000-lb Sisters S09E04 1080p", "The 100", false, Some(9), None, &[4]),
            ("Lost Girl S01E01 720p HDTV", "Lost", false, Some(1), None, &[1]),
            ("Dark Matter 2024 S02E06 1080p WEB H264-CAKES", "Dark", false, Some(2), None, &[6]),
            ("9-1-1 Lone Star S02E10 WEB x264-PHOENiX", "9-1-1", false, Some(2), None, &[10]),
            ("Doctor Who 2005 S00E161 WEBRip x264-PHOENiX", "Doctor Who", true, Some(0), None, &[161]),
            ("The Office US (2005) Season 1-9 S01-S09 (1080p Mixed x265 HEVC 10bit AAC 5 1 LION) REPACK [QxR]", "The Office", true, Some(1), Some((1, 9)), &[]),
            ("[moon] The Office U.S. - Season 3 1080p WEBRip x264 AC3 MultiSubs", "The Office", true, Some(3), None, &[]),
            ("The Office US Season 1 2 3 4 5 6 7 8 9 - threesixtyp", "The Office", true, Some(1), Some((1, 9)), &[]),
            ("Friends.COMPLETE.S01-S10.iNTERNAL.MULTi.1080p.WEB.x264-N3TFL1X", "Friends", true, Some(1), Some((1, 10)), &[]),
            ("Friends [Complete Series Boxset] UNCUT DVDRip XviD-SAiNTS-SiSO", "Friends", true, Some(1), Some((1, u32::MAX)), &[]),
            ("Dark.NF.COMPLETE.German.1080p.WEBRip.DS4K.AV1.DDP.5.1-dAV1nci", "Dark", true, Some(1), Some((1, u32::MAX)), &[]),
            ("Dark *2017-2020* [Sezon 01-03] [1080p WEB-DL H264 AC3 5 1-FT] [Lektor PL]", "Dark", true, Some(1), Some((1, 3)), &[]),
            ("Dark 3x01-08 WEBRip XviD Ita Eng Deu Ac3 Earine", "Dark", true, Some(3), None, &[1, 2, 3, 4, 5, 6, 7, 8]),
            ("Dark S02 E01-08 1080p NF WEB-DL Complete English DDP 5 1 H 264-Telly", "Dark", true, Some(2), None, &[1, 2, 3, 4, 5, 6, 7, 8]),
            ("Monk 2002 Seasons 1 to 8 Complete Mixed x264 [i_c]", "Monk", true, Some(1), Some((1, 8)), &[]),
            ("Defective Detective / Monk / Season: 1-8 of 8 / Episodes: 1-125 of 125 [2002-2009, USA]", "Monk", true, Some(1), Some((1, 8)), &[]),
            ("Severance (S01-S02) AV1 O5.1 1080p 7RIP", "Severance", true, Some(1), Some((1, 2)), &[]),
            ("Severance - Scissione - Stagione 02 (2025 ITA/ENG) [COMPLETA] [Pir8][1080p]", "Severance", true, Some(2), None, &[]),
            ("Problem trzech ciał / 3 Body Problem (2024) S01E03 [PL.1080p.NF.WEB-DL.x264-SnOoP]", "3 Body Problem", true, Some(1), None, &[3]),
            ("Szōgun - Shōgun *2024* [S01 E08] [Mini serial] [WEB-DL] [XviD] [Lektor PL]", "Shōgun", true, Some(1), None, &[8]),
            ("Shogun.S01E04-05.WEB-DL.1080p.E-AC3-AC3.ITA.ENG.SUBS.S-K", "Shōgun", true, Some(1), None, &[4, 5]),
            ("Marvels.Agents.of.S.H.I.E.L.D.S07E01.1080p.WEB.H264", "Marvel's Agents of S.H.I.E.L.D.", true, Some(7), None, &[1]),
            ("24 Season 2 Episode 11 Day 2 6 00 p m -7 00 p m H265 1080p WEBRip EzzRips", "24", true, Some(2), None, &[11]),
            ("[SubsPlease] Dandadan - 24 (1080p) [AD3DEA4E].mkv", "24", false, None, None, &[24]),
            ("[SubsPlease] Sono Bisque Doll wa Koi wo Suru - 24 (1080p) [E61FB285].mkv", "24", false, None, None, &[24]),
            ("The Last of Us 2x05 Feel Her Love 1080p.H265 Ita Eng AC3 5.1 Multisub", "The Last of Us", true, Some(2), None, &[5]),
            // several seasons' marks: from the least to the most
            ("Ted Lasso COMPLETE S01 S02 S03 720p 10bit WEBRip x265-budgetbits", "Ted Lasso", true, Some(1), Some((1, 3)), &[]),
            ("Ted.Lasso.S01S02S03.1080p.WEB.H264-NTb", "Ted Lasso", true, Some(1), Some((1, 3)), &[]),
            ("Ted Lasso S01, S02, S03 1080p WEB H264", "Ted Lasso", true, Some(1), Some((1, 3)), &[]),
            ("Ted.Lasso.S01.S04.1080p.WEB.H264-NTb", "Ted Lasso", true, Some(1), Some((1, 4)), &[]),
            ("Ted Lasso S01E01-S04E10 1080p WEB H264", "Ted Lasso", true, Some(1), Some((1, 4)), &[]),
            ("Ted Lasso S03 1080p WEB H264-NTb", "Ted Lasso", true, Some(3), None, &[]),
            ("Ted Lasso S02E05 1080p WEB H264-NTb", "Ted Lasso", true, Some(2), None, &[5]),
            ("Mr Robot S01E07 eps1 6v1ew-s0urce flv 1080p HEVC x265-MeGusta EZTV", "Mr Robot", true, Some(1), None, &[7]),
            ("Peaky.Blinders.S02.MULTi.1080p.BluRay.HDLight.x265-H4S5S", "Peaky Blinders", true, Some(2), None, &[]),
            ("Twin Peaks S03 1080p BluRay X264-REWARD [2017 S01 The Return]", "Twin Peaks", true, Some(3), None, &[]),
            ("[Baws] Attack on Titan - S04E29 v4 - The Final Chapters (Part 1) (WEB 1080p HEVC EAC3 AAC) [Dual Audio] | Shingeki no Kyojin - E88 - S00E36 - SP01", "Attack on Titan", true, Some(4), None, &[29]),
            ("Dark (S01)(S02)(S03)(2017–2020)[WebRip][1080p]", "Dark", true, Some(1), Some((1, 3)), &[]),
            ("Ted Lasso Full Series 1080p WEB H264", "Ted Lasso", true, Some(1), Some((1, u32::MAX)), &[]),
            ("Ted Lasso Entire Series 1080p WEB H264", "Ted Lasso", true, Some(1), Some((1, u32::MAX)), &[]),
            ("Ted Lasso Intégrale MULTi 1080p WEB H264", "Ted Lasso", true, Some(1), Some((1, u32::MAX)), &[]),
            ("Ted Lasso Integrale MULTi 1080p WEB H264", "Ted Lasso", true, Some(1), Some((1, u32::MAX)), &[]),
            ("[SubsPlease] One Piece - 1140 (1080p) [EEC80774].mkv", "One Piece", true, None, None, &[1140]),
            ("Peaky.Blinders.Integrale.WEB-DL.1080P.x264-Notag", "Peaky Blinders", true, Some(1), Some((1, u32::MAX)), &[]),
            ("Orphan Black Echoes S01E02 MULTi 1080p WEB H264-AMB3R EZTV", "Orphan Black", false, None, None, &[]),
            ("NCIS Los Angeles S10E02 HDTV x264-SVA", "NCIS", false, None, None, &[]),
            ("22.11.63.S01E04.FRENCH.720p.BluRay.x264-LiBERTY", "11.22.63", false, None, None, &[]),
        ];
        for &(name, show, is_it, season, seasons, episodes) in cases {
            let i = read_for(name, Some(show), &[]);
            assert_eq!(i.show.as_deref() == Some(show), is_it, "{name}: show {:?}", i.show);
            if is_it {
                assert_eq!((i.season, i.seasons, i.episodes.as_slice()), (season, seasons, episodes), "{name}");
            }
        }
    }

    #[test]
    fn other_names_and_years() {
        let trusted_not = |t: &str| Release { title: t.into(), ..Default::default() };
        let prefs = Prefs { names: vec!["Problem trzech ciał".into()], year: Some(2024), ..Prefs::default() };
        let i = read_release(&trusted_not("Problem.trzech.ciał.S01E03.PL.1080p.NF.WEB-DL.x264"), "3 Body Problem", 1, &prefs);
        assert_eq!((i.show.as_deref(), i.season, i.episodes.as_slice()), (Some("3 Body Problem"), Some(1), &[3][..]));
        let who = Prefs { year: Some(2005), ..Prefs::default() };
        assert_eq!(read_release(&trusted_not("Doctor Who (1963) Season 1 Complete 1080p"), "Doctor Who", 1, &who).show, None);
        assert_eq!(read_release(&trusted_not("Doctor Who (2005) S01 1080p BluRay x265"), "Doctor Who", 1, &who).show.as_deref(), Some("Doctor Who"));
        // after the season searched ended: another show
        let classic = Prefs { year: Some(1963), last_year: Some(1964), ..Prefs::default() };
        assert_eq!(read_release(&trusted_not("Doctor.Who.2005.S01.1080p.BluRay.x265"), "Doctor Who", 1, &classic).show, None);
        assert_eq!(read_release(&trusted_not("Doctor Who (1963) Season 1 Complete"), "Doctor Who", 1, &classic).show.as_deref(), Some("Doctor Who"));
        // a later season's year is no other show
        let sev = Prefs { year: Some(2022), last_year: Some(2025), ..Prefs::default() };
        assert_eq!(read_release(&trusted_not("Rozdzielenie / Severance (2025) [S02E10] [1080p]"), "Severance", 2, &sev).show.as_deref(), Some("Severance"));
        // several episodes listed
        let m = read_for("Monk 8x12 8x13 HDTV DVB Spanish", Some("Monk"), &[]);
        assert_eq!((m.season, m.episodes.as_slice()), (Some(8), &[12, 13][..]));
    }

    #[test]
    fn a_web_dl_in_full_is_very_good() {
        let c = |t: &str, mb: i64| candidates(&[rel(t, mb, 50)], "Show", None, 1, &[1], &Prefs { runtime: Some(45), ..Prefs::default() }).remove(0);
        // Netflix's 1080p, 1.7 GB for 45 minutes (5 Mb/s): very good, as a WEBRip of it would not be
        let web = c("Show.S01E01.1080p.NF.WEB-DL.DD5.1.H.264-playWEB", 1717);
        assert_eq!(Picture::of(web.picture_ratio(Some(45)).unwrap()), Picture::VeryGood);
        let rip = c("Show.S01E01.1080p.WEBRip.x264-GrpA", 1717);
        assert_eq!(Picture::of(rip.picture_ratio(Some(45)).unwrap()), Picture::Good);
        // a BluRay of more bits (7 Mb/s) beats it
        // a WEBRip however big: very good at most
        let big = c("Show.S01E01.1080p.WEBRip.x264-GrpA", 4000);
        assert_eq!(Picture::of(big.picture_ratio(Some(45)).unwrap()), Picture::VeryGood);
        let bluray = c("Show.S01E01.1080p.BluRay.x264-GrpB", 2362);
        assert!(bluray.picture_ratio(Some(45)).unwrap() > web.picture_ratio(Some(45)).unwrap());
    }

    #[test]
    fn more_stars_before_the_codec_preferred_alike_the_codec() {
        let prefs = Prefs { codecs: vec!["H.264".into(), "H.265 8bit".into(), "H.265 10bit".into()], runtime: Some(45), ..Prefs::default() };
        let order = |a: (&str, i64), b: (&str, i64)| -> String {
            let found = [rel(a.0, a.1, 50), rel(b.0, b.1, 50)];
            ranked(&found, "Show", None, 1, &[1], &prefs)[0].release.title.clone()
        };
        // H.265 10-bit of five stars before H.264 of four (7 Mb/s): the better picture is seen
        assert_eq!(order(("Show.S01E01.1080p.BluRay.x264-GrpA", 2362), ("Show.S01E01.1080p.BluRay.x265.10bit-GrpB", 1900)), "Show.S01E01.1080p.BluRay.x265.10bit-GrpB");
        // alike in stars (five both): the H.264 preferred
        assert_eq!(order(("Show.S01E01.1080p.BluRay.x264-GrpA", 3200), ("Show.S01E01.1080p.BluRay.x265.10bit-GrpB", 1900)), "Show.S01E01.1080p.BluRay.x264-GrpA");
        // of three stars (5.5 Mb/s): the five stars first
        assert_eq!(order(("Show.S01E01.1080p.BluRay.x264-GrpA", 1856), ("Show.S01E01.1080p.BluRay.x265.10bit-GrpB", 1900)), "Show.S01E01.1080p.BluRay.x265.10bit-GrpB");
        // one codec: the better picture
        assert_eq!(order(("Show.S01E01.1080p.BluRay.x264-GrpA", 2362), ("Show.S01E01.1080p.BluRay.x264-GrpB", 2900)), "Show.S01E01.1080p.BluRay.x264-GrpB");
    }

    #[test]
    fn packs_counted_by_the_episodes_aired() {
        // season 1: 8 episodes (2020), season 2: 10 (2022), season 3: 6 (2024)
        let mut aired = Vec::new();
        for (s, n, y) in [(1, 8, 2020), (2, 10, 2022), (3, 6, 2024)] {
            for e in 1..=n {
                aired.push((s, format!("{y}-03-{e:02}")));
            }
        }
        let prefs = Prefs { aired, ..Prefs::default() };
        let rel = |t: &str, files: i64, date: Option<&str>| Release { title: t.into(), size: 24_000_000_000, seeders: Some(50), files: Some(files), publish_date: date.map(str::to_string), ..Default::default() };
        // the whole show published in 2023: seasons 1 and 2, 18 episodes
        let r = rel("Show.Complete.Series.1080p.WEB.H264-NTb", 40, Some("2023-01-01T00:00:00Z"));
        let i = read_release(&r, "Show", 1, &prefs);
        assert_eq!(i.seasons, Some((1, 2)));
        assert_eq!(episode_count(&r, &i, &[1, 2], &prefs), 18);
        // S02 of 6 files: may not be whole (10 episodes), kept, said short, its size over its files;
        // of 9: may be (two episodes in a file); of 12: may be
        let c = candidates(&[rel("Show.S02.1080p.WEB.H264-NTb", 6, None)], "Show", None, 2, &[1, 2], &prefs);
        assert_eq!((c.len(), c[0].short, c[0].per_episode), (1, Some((6, 10)), 4_000_000_000));
        let c = candidates(&[rel("Show.S02.1080p.WEB.H264-NTb", 9, None)], "Show", None, 2, &[1, 2], &prefs);
        assert_eq!((c.len(), c[0].short), (1, None));
        let c = candidates(&[rel("Show.S02.1080p.WEB.H264-NTb", 12, None)], "Show", None, 2, &[1, 2], &prefs);
        assert_eq!((c.len(), c[0].short), (1, None));
        assert_eq!(c[0].per_episode, 2_400_000_000);
        // its files read: those of season 2 (its size over them), not short; none of season 2: out
        let mut r = rel("Show.S02.1080p.WEB.H264-NTb", 6, None);
        r.holds = Some((1..=6).map(|e| (2, e)).collect());
        let c = candidates(std::slice::from_ref(&r), "Show", None, 2, &[1, 2], &prefs);
        assert_eq!((c.len(), c[0].short, c[0].per_episode), (1, None, 4_000_000_000));
        r.holds = Some((7..=12).map(|e| (1, e)).collect());
        assert!(candidates(std::slice::from_ref(&r), "Show", None, 2, &[1, 2], &prefs).is_empty());
        assert!(why_not(&r, "Show", None, 2, &[1, 2], &prefs).unwrap().contains("hold none of season 2"));
        // S01-S03: 24 episodes
        let r = rel("Show.S01-S03.1080p.WEB.H264-NTb", 30, None);
        assert_eq!(episode_count(&r, &read_release(&r, "Show", 1, &prefs), &[1], &prefs), 24);
    }

    #[test]
    fn a_title_like_a_cinema_recording_taken() {
        // ".tc" of the episode's title, not a telecine
        let prefs = Prefs { qualities: vec!["1080p".into()], ..Prefs::default() };
        let r = Release { title: "Mr.Robot.S02E02.eps2.0.unm4sk-pt2.tc.1080p.HEVC.x265-MeGusta".into(), size: 1_000_000_000, seeders: Some(50), ..Default::default() };
        assert_eq!(candidates(&[r], "Mr Robot", None, 2, &[2], &prefs).len(), 1);
    }

    #[test]
    fn published_before_its_season_aired_another_numbering() {
        // season 2: 2022-03-01.., season 3: 2024-03-01..
        let mut aired = Vec::new();
        for (s, y) in [(1, 2020), (2, 2022), (3, 2024)] {
            for e in 1..=6 {
                aired.push((s, format!("{y}-03-{e:02}")));
            }
        }
        let prefs = Prefs { aired, ..Prefs::default() };
        let rel = |t: &str, date: &str| Release { title: t.into(), size: 12_000_000_000, seeders: Some(50), publish_date: Some(date.into()), ..Default::default() };
        let taken = |t: &str, date: &str| candidates(&[rel(t, date)], "Show", None, 3, &[1, 2], &prefs).len();
        // a "season 3" of 2023 (a streaming service's half of season 2): not season 3
        assert_eq!(taken("Show.S03.1080p.NF.WEBRip.x264-AMRAP", "2023-08-21T00:00:00Z"), 0);
        assert_eq!(taken("Show.S03E02.1080p.WEB.H264-AMRAP", "2023-08-21T00:00:00Z"), 0);
        assert!(why_not(&rel("Show.S03.1080p.WEB.H264-AMRAP", "2023-08-21"), "Show", None, 3, &[1, 2], &prefs).unwrap().contains("another numbering"));
        // weeks before the broadcast (streamed first), or after: season 3
        assert_eq!(taken("Show.S03.1080p.WEB.H264-NTb", "2024-02-10T00:00:00Z"), 1);
        assert_eq!(taken("Show.S03E02.1080p.WEB.H264-NTb", "2024-03-02T00:00:00Z"), 1);
        // a pack of seasons 2-3: by its first season, aired by then
        assert_eq!(taken("Show.S02-S03.1080p.WEB.H264-NTb", "2024-05-01T00:00:00Z"), 1);
        assert_eq!(day_number("2024-03-01").unwrap() - day_number("2024-02-28").unwrap(), 2);
        assert_eq!(day_number("2023-03-01").unwrap() - day_number("2023-02-28").unwrap(), 1);
    }

    #[test]
    fn paired_by_id_whatever_its_name_says() {
        let prefs = Prefs::default();
        let trusted = |t: &str| Release { title: t.into(), of_show: true, ..Default::default() };
        // another of its names, its season said
        let i = read_release(&trusted("24 heures chrono S05 Multi 1080p Web-Rip x265 AC3-Dam"), "24", 1, &prefs);
        assert_eq!((i.show.as_deref(), i.season), (Some("24"), Some(5)));
        let i = read_release(&trusted("24 Godziny (2001-2010) [720p] [BRRip] [H264] [Lektor PL] [Sezon:03]"), "24", 1, &prefs);
        assert_eq!((i.show.as_deref(), i.season, i.episodes.len()), (Some("24"), Some(3), 0));
        // nothing said: the season searched, whole
        let i = read_release(&trusted("hovno 1080p WEB H264-NTb"), "24", 2, &prefs);
        assert_eq!((i.show.as_deref(), i.season, i.is_season_pack()), (Some("24"), Some(2), true));
    }

    #[test]
    fn paired_by_id_whatever_its_name() {
        let mut r = rel("hovno 1080p WEB H264-NTb", 4000, 50);
        let prefs = Prefs::default();
        assert!(candidates(std::slice::from_ref(&r), "12 12 12", None, 1, &[1, 2], &prefs).is_empty());
        r.of_show = true;
        let c = candidates(std::slice::from_ref(&r), "12 12 12", None, 1, &[1, 2], &prefs);
        assert_eq!(c.len(), 1);
        assert!(c[0].info.is_season_pack());
        // of fewer files than the episodes wanted (one spared): may not be whole (one file: a
        // source's number not believed); more: may be
        r.files = Some(1);
        assert_eq!(candidates(std::slice::from_ref(&r), "12 12 12", None, 1, &[1, 2, 3], &prefs)[0].short, None);
        r.files = Some(6);
        assert_eq!(candidates(std::slice::from_ref(&r), "12 12 12", None, 1, &[1, 2, 3, 4, 5, 6, 7, 8], &prefs)[0].short, Some((6, 8)));
        r.files = Some(20);
        assert_eq!(candidates(std::slice::from_ref(&r), "12 12 12", None, 1, &[1, 2, 3, 4, 5, 6, 7, 8], &prefs).len(), 1);
    }

    #[test]
    fn season_of_a_show_named_by_numbers() {
        for n in ["12.12.12.S01.MULTi.VFF.AD.1080p.WEB.EAC3.5.1.Atmos.H264-FRQC", "12.12.12.S01.Complete.1080p.WEBRip.10Bit.DDP5.1.x265-NeoNoir", "12 12 12 (2026) Season 1 S01 (2160p ATVP WEB-DL x265 HEVC 10bit DDP 5.1 Vyndros)"] {
            let i = read(n);
            assert_eq!((i.show.as_deref(), i.season, i.is_season_pack()), (Some("12 12 12"), Some(1), true), "{n}");
        }
        let e = read("12.12.12.S01E05.1080p.WEBRip.10Bit.DDP5.1.x265-NeoNoir");
        assert_eq!((e.show.as_deref(), e.season, e.episodes), (Some("12 12 12"), Some(1), vec![5]));
    }

    #[test]
    fn group_before_a_bracket_cut_off() {
        assert_eq!(read("Orphan Black S04 1080p BluRay x264-DEPTH [Season 4 Four Complete").group.as_deref(), Some("DEPTH"));
        assert_eq!(read("Orphan Black S04E01 HDTV x264-KILLERS[ettv]").group.as_deref(), Some("KILLERS"));
        assert_eq!(read("Show S01E01 1080p WEB H264-NTb (Season 1").group.as_deref(), Some("NTb"));
        // dots, dash and brackets turned into spaces
        assert_eq!(read("Orphan Black S04E02 720p HDTV x264 KILLERS eztv mkv").group.as_deref(), Some("KILLERS"));
        assert_eq!(read("Orphan Black S04E08 720p HDTV x264 AVS VTV mkv").group.as_deref(), Some("AVS"));
        assert_eq!(read("Orphan Black S04E01 HDTV x264 KILLERS rarbg").group.as_deref(), Some("KILLERS"));
        assert_eq!(read("Orphan Black S04 MULTI 1080p Netflix WebRip x264").group, None);
        assert_eq!(read("Orphan Black - S04 - Multi Web-DL 1080p HEVC AC3").group, None);
        // a known group anywhere after the episode; not the show's or episode's words
        assert_eq!(read("Show S01E02 NTb 1080p WEB H264 eztv").group.as_deref(), Some("NTb"));
        assert_eq!(read("Edith Finch S01E02 1080p WEB H264").group, None);
        // any case; the episode's title (known) cut out first
        assert_eq!(read("show s01e02 1080p web h264 ntb eztv").group.as_deref(), Some("NTb"));
        // after a dash too: as the group writes itself
        assert_eq!(read("show.s01e02.1080p.web.h264-ntb").group.as_deref(), Some("NTb"));
        let titles = vec!["The Bloom".to_string()];
        assert_eq!(read_titled("Show S01E02 The Bloom 1080p WEB H264", &titles).group, None);
        assert_eq!(read_titled("Show S01E02 The Bloom 1080p WEB H264 KILLERS", &titles).group.as_deref(), Some("KILLERS"));
        // (a group named as a word is never looked for anywhere: "The Bloom" may be the episode's)
        assert_eq!(read("Show S01E02 The Bloom 1080p WEB H264").group, None);
        assert_eq!(read("Show S01E02 MeGusta 1080p WEB H264").group.as_deref(), Some("MeGusta"));
        let titles = vec!["Don't Bloom & Joy".to_string()];
        assert_eq!(read_titled("Show.S01E02.Dont.Bloom.and..Joy.1080p.WEB.H264", &titles).group, None);
        assert_eq!(read("Spider-Man S01E02 1080p WEB H264-FLUX").group.as_deref(), Some("FLUX"));
        // what uploaders add after the group; a group in a bracket at the end
        assert_eq!(read("Show.S01E02.1080p.WEB.H264-NTb-Obfuscated").group.as_deref(), Some("NTb"));
        assert_eq!(read("Show.S01E02.1080p.WEB.H264-FLUX-postbot.mkv").group.as_deref(), Some("FLUX"));
        // an encoder of a team: the encoder the group, the team beside it
        let i = read("Orphan Black (2013) Season 4 S04 + Extras (1080p BluRay x265 HEVC 10bit AAC 5 1 English+German RCVR) [QxR]");
        assert_eq!((i.group.as_deref(), i.community.as_deref()), (Some("RCVR"), Some("QxR")));
        let i = read("Show S05 (1080p BluRay x265 HEVC 10bit AAC 5.1 Kira [SEV]");
        assert_eq!((i.group.as_deref(), i.community.as_deref()), (Some("Kira"), Some("SEV")));
        let i = read("Show S01 (1080p BluRay x265 HEVC 10bit AAC 5.1) [QxR]");
        assert_eq!((i.group.as_deref(), i.community), (Some("QxR"), None));
        assert_eq!(read("Show S01E02 1080p WEB H264 [eztv]").group, None);
        assert_eq!(read("Show S01E02 WEB H264 [1080p]").group, None);
        // a checksum is no group; a group after a dash with spaces, or with a dash after it
        assert_eq!(read("Show S01E02 1080p HDTVRip x264 AAC 5.1 [2.2GB] - QRips").group.as_deref(), Some("QRips"));
        assert_eq!(read("Show S01E02 - Pilot").group, None);
        // a group after a dash in a bracket beats an uploader's tag after it; dotted; no episode
        assert_eq!(read("Krew z krwi (2012) S03E06 [PL.1080p.WEB-DL.x264-BRX] [Lektor PL] [mp4] [FIONA9]").group.as_deref(), Some("BRX"));
        assert_eq!(read("Sweet Tooth [S03] [POLISH 1080p WEB H264-FLAME] [Lektor i napisy PL]").group.as_deref(), Some("FLAME"));
        assert_eq!(read("The.Acolyte.S01E05.Notte.ITA.ENG.1080p.DSNP.WEB-DL.DDP5.1.H.264-MeM.GP.mkv").group.as_deref(), Some("MeM GP"));
        assert_eq!(read("Show.S01E02.1080p.WEB.H264-NTb.MKV").group.as_deref(), Some("NTb"));
        assert_eq!(read("The.Agency.2024 S01E01-S02E05").group, None);
        assert_eq!(read("Fauda.S05E01-E09.RUS").group, None);
        assert_eq!(read("Justified Season 1-6 S01-S06 1080p BluRay x264-MiXED").group, None);
        assert_eq!(read("Shadow and Bone - S01 - Saison 01 [MULTI][WEB-Rip][1080p][H265_10b][HE-AAC_5.1] - K-LITY").group.as_deref(), Some("K-LITY"));
        // checked against 8,198 names labelled by hand: a word after what a release is, the team
        // of an encoder (as Sonarr), a short bracket with a dash, notes and tags after the group
        assert_eq!(read("Yellowstone (2018) Season 5 S05 (1080p AMZN WEB-DL x265 HEVC 10bit DDP5.1 Vyndros)").group.as_deref(), Some("Vyndros"));
        let i = read("The Mandalorian (2019) Season 01 S01 (1080p WEBRip x265 HEVC 10bit AAC 5 1 Joy) [UTR]");
        assert_eq!((i.group.as_deref(), i.community.as_deref()), (Some("Joy"), Some("UTR")));
        assert_eq!(read("Devs Season 1 Episode 2 H265 1080p WEBRip EzzRips").group.as_deref(), Some("EzzRips"));
        assert_eq!(read("Drelich S01E07 PL 1080p WEB-DL H.264 AL3X [R68].mp4").group.as_deref(), Some("AL3X"));
        assert_eq!(read("Drelich (2025) S01E07 [POLISH.720p.edition-WEB-DL.H265.DarK] [Lektor PL] [mkv] [FIONA9]").group.as_deref(), Some("DarK"));
        assert_eq!(read("Krew z krwi (2025) [S03E09] [540p] [WEB-DL] [H264-RX] [Serial polski]").group.as_deref(), Some("RX"));
        assert_eq!(read("Yellowstone (2022) S5B MULTi.1080p.AMZN.WEB-DL.DDP2.0.H264-Ralf | Lektor & Napisy PL").group.as_deref(), Some("Ralf"));
        assert_eq!(read("Morfeusz (2026) [S01E01-04] PL.720p.SKST.WEB-DL.DD5.1.XviD-H3Q / Serial PL [ToAlien]").group.as_deref(), Some("H3Q"));
        assert_eq!(read("Lasuch / Sweet Tooth [S03E06] [MULTi] [1080p] [NF] [WEB-DL] [H264] [DDP5 1-K83] [Lektor PL i Napisy PL]").group.as_deref(), Some("K83"));
        assert_eq!(read("Reacher 2022 Season 4 Complete 1080p WEB x264 [i_c]").group.as_deref(), Some("i_c"));
        assert_eq!(read("Cape Fear S01E01-E09 1080p ATVP WEB-DL DD5.1 Atmos H264-playWEB_Morgann23").group.as_deref(), Some("playWEB"));
        assert_eq!(read("Nathan for You Season 1 2 3 4 - threesixtyp").group.as_deref(), Some("threesixtyp"));
        assert_eq!(read("Fallout (2024) [tmdbid-106379]").group, None);
        assert_eq!(read("Show Season 1 [Lektor PL] [FIONA9]").group, None);
        assert_eq!(read("Gomorrah.S05E03.SUBFRENCH.1080p.WEB.DD5.1.H.264-Anonymous").group, None);
        assert_eq!(read("[WEB] The Furious Yama - Seasons 1 + 2 [1080P][HEVC][x265][10-bit][HFR][AAC]").group, None);
        assert_eq!(read("Furious.S01E01-E07.HD1080p.WEBRip.Rus").quality, Some("1080p"));
        assert_eq!(read("[KH] Sword Art Online II - 14.5 - Debriefing.mkv").group.as_deref(), Some("KH"));
        // a group in brackets at the start (fansubs), not a site's nor what a release is
        assert_eq!(read("[SubsPlease] One Piece - 1111 (480p) [2E05E658].mkv").group.as_deref(), Some("SubsPlease"));
        assert_eq!(read("[Erai-raws] Show Season 3 - 14 [1080p CR WEBRip HEVC AAC][MultiSub]").group.as_deref(), Some("Erai-raws"));
        assert_eq!(read("[DLMux 720p H264 Mp3 Ita] NCIS S11e07").group, None);
        assert_eq!(read("[eztv] Show S01E02 720p").group, None);
        assert_eq!(read("Show.S01E02.2160p_NF_WEB-DL_H265_DDP_5.1_English-HONE-.mkv").group.as_deref(), Some("HONE"));
        // a resolution said beats "4K"; FRE and SPA
        assert_eq!(read("The Boys S04E01 E02 E03 4k to 1080p AMZN WEBrip x265 DDP5 1 D0c").quality, Some("1080p"));
        assert_eq!(read("Show S01E01 4K HDR WEB H265").quality, Some("2160p"));
        assert_eq!(read("Show S01E01 1080p [AC3 ENG FRE SPA]").languages, vec!["english", "french", "spanish"]);
        // who signed it, however written (the same one before a group's bracket or after it)
        assert_eq!(read("Gomorra S05e03-04 [720p Ita 5 1 Sub Eng Spa][MirCrewRelease] byMe7alh").group.as_deref(), Some("Me7alh"));
        assert_eq!(read("House Of The Dragon S03e07 [1080p Ita Eng Spa 5.1 HEVC10 SubS] byMe7alh [MIRCrew]").group.as_deref(), Some("Me7alh"));
        assert_eq!(read("[DLMux 720p H264 Mp3 Ita] NCIS S11e07 - Il codice Jalaa.by.IperB.mkv").group.as_deref(), Some("IperB"));
        assert_eq!(read("Twin Peaks S03e04[Mux 1080p - H264 - Ita Eng Ac3 - Sub Ita Eng] WEBMux by Morpheus").group.as_deref(), Some("Morpheus"));
        assert_eq!(read("11 22 63 S01e04[Mux - 720p - H264 - Ita Eng Ac3 - Sub Ita Eng]by GiuseppeTnT Littlelinx").group.as_deref(), Some("GiuseppeTnT"));
        assert_eq!(read("Orphan Black S02e04[BDmux - 720p - H264 - Ita Eng Ac3 - Sub Ita Eng]By IGM+GiuseppeTnT").group.as_deref(), Some("IGM+GiuseppeTnT"));
        assert_eq!(read("Show.S01E02.1080p.WEB.H264-FLUX REPACK").group.as_deref(), Some("FLUX"));
        assert_eq!(read("Lost.S05E05.sub.ita.by.ro579").group.as_deref(), Some("ro579"));
        // where who signed it releases, beside the signature (only shown)
        let i = read("Gomorra S05e03-04 [720p Ita 5 1 Sub Eng Spa][MirCrewRelease] byMe7alh");
        assert_eq!((i.group.as_deref(), i.community.as_deref()), (Some("Me7alh"), Some("MirCrewRelease")));
        let i = read("House Of The Dragon S03e07 [1080p Ita Eng Spa 5.1 HEVC10 SubS] byMe7alh [MIRCrew]");
        assert_eq!((i.group.as_deref(), i.community.as_deref()), (Some("Me7alh"), Some("MIRCrew")));
        assert_eq!(read("Twin Peaks S03e04[Mux 1080p - H264 - Ita Eng Ac3 - Sub Ita Eng] WEBMux by Morpheus").community, None);
        assert_eq!(read("The Americans S01-06E01-75 [Ita-Eng DLMux] by Pir8 [COMPLETE SERIES]").community, None);
        assert_eq!(read("Fargo S04 [720p - H264 - Ita Ac3 Eng Aac - Sub Ita Eng] DLMux by Fratposa - Complete Season").group.as_deref(), Some("Fratposa"));
        assert_eq!(read("Show S01E02 720p x264 by-Name").group.as_deref(), Some("Name"));
        assert_eq!(read("Show S01E02 720p x264 by - Name").group.as_deref(), Some("Name"));
        assert_eq!(read("Show_S01E02_720p_x264_by_Name").group.as_deref(), Some("Name"));
        // not a signature: a group after a dash, an episode's title
        assert_eq!(read("House.Of.The.Dragon.S03E07.MULTi.1080p.HMAX.WEB.SDR.H265-BYOR").group.as_deref(), Some("BYOR"));
        assert_eq!(read("Orphan Black S02E04 Governed as It Were by Chance 1080p NF WEB-DL DD 5 1 H 264-playWEB").group.as_deref(), Some("playWEB"));
        assert_eq!(read("Show S01E02 Stand by Me").group, None);
        // a known group before a bracket at the end (that may be anyone's tag)
        assert_eq!(read("Show S01E02 1080p WEB H264 KILLERS [someuploader]").group.as_deref(), Some("KILLERS"));
        // after a dash, yet no group
        assert_eq!(read("Show.S01E02.1080p.WEB-DL").group, None);
        assert_eq!(read("Show.S01E02.1080p.BluRay.DTS-HD").group, None);
        assert_eq!(read("Show.S01E02.1080p.WEB-DL.x264-NTb").group.as_deref(), Some("NTb"));
        // a site's tag after a dash: no group (the group before it, when known); RARBG's own encodes
        assert_eq!(read("Show.S01E02.720p.HDTV.x264-KILLERS-eztv").group.as_deref(), Some("KILLERS"));
        assert_eq!(read("Orphan Black S04 1080p BluRay x265-RARBG").group.as_deref(), Some("RARBG"));
    }

    #[test]
    fn picture_by_bit_rate() {
        // a 43-minute episode: 3.5 GB H.264 very good; 764 MB H.265 good; 280 MB H.264 poor
        let prefs = Prefs { runtime: Some(43), qualities: vec!["1080p".into()], codecs: vec!["H.264".into(), "H.265".into()], ..Prefs::default() };
        let found = vec![
            rel("Show.S01E02.1080p.WEB-DL.H264-SMALL", 280, 40),
            rel("Show.S01E02.1080p.WEB-DL.H265-HEVC", 764, 40),
            rel("Show.S01E02.1080p.BluRay.x264-DEPTH", 3500, 20),
        ];
        let order: Vec<String> = ranked(&found, "Show", Some("English"), 1, &[2], &prefs).into_iter().filter_map(|c| c.info.group).collect();
        assert_eq!(order, vec!["DEPTH", "HEVC", "SMALL"]);
    }

    #[test]
    fn sources_sharing_a_place() {
        let prefs = Prefs { sources: vec!["WEB-DL / BluRay".into(), "WEB".into(), "WEBRip".into()], codecs: vec!["H.264".into(), "H.265".into()], qualities: vec!["1080p".into()], ..Prefs::default() };
        let found = vec![
            rel("Show.S01.1080p.WEB-DL.H265-AAA", 9000, 40),
            rel("Show.S01.1080p.WEBRip.H264-BBB", 9000, 40),
            rel("Show.S01.1080p.BluRay.x264-DEPTH", 9000, 40),
        ];
        let order: Vec<String> = ranked(&found, "Show", Some("English"), 1, &[1, 2], &prefs).into_iter().filter_map(|c| c.info.group).collect();
        // (five stars both, the codec preferred first; a WEBRip four at most)
        assert_eq!(order, vec!["DEPTH", "AAA", "BBB"]);
    }
}

#[cfg(test)]
mod corpus {
    /// Reads every name of a corpus (CORPUS: JSON lines of {show, title}) and writes what was
    /// read (CORPUS_OUT), to look over by hand: `cargo test corpus -- --ignored`.
    #[test]
    #[ignore]
    fn read_corpus() {
        let (Ok(input), Ok(output)) = (std::env::var("CORPUS"), std::env::var("CORPUS_OUT")) else { return };
        let mut out = String::new();
        for line in std::fs::read_to_string(input).unwrap().lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let (show, title) = (v["show"].as_str().unwrap(), v["title"].as_str().unwrap());
            // paired as Prowlarr said (its IDs against the show's), else by the search's kind
            let id = |k: &str| v[k].as_i64().filter(|i| *i > 0);
            let imdb = v["imdb"].as_str().and_then(|i| i.trim_start_matches("tt").parse::<i64>().ok());
            let paired = match v.get("imdbId") {
                Some(_) => (imdb.is_some() && id("imdbId") == imdb) || (id("tvMazeId").is_some() && id("tvMazeId") == v["tvmaze"].as_i64()),
                None => v["kind"] == "tvsearch",
            };
            let r = super::Release { title: title.to_string(), of_show: paired, files: v["files"].as_i64(), ..Default::default() };
            let i = super::read_release(&r, show, 1, &super::Prefs::default());
            let g = super::read(title);
            out.push_str(&serde_json::json!({"show": show, "title": title, "files": v["files"], "kind": v["kind"], "paired": paired, "read_show": i.show, "season": i.season, "seasons": i.seasons, "episodes": i.episodes, "quality": i.quality, "group": i.group, "generic_show": g.show, "generic_season": g.season, "generic_seasons": g.seasons, "generic_episodes": g.episodes, "generic_group": g.group, "community": i.community, "generic_quality": g.quality, "generic_source": g.source, "generic_codec": g.codec, "generic_languages": g.languages, "generic_dubbed": g.dubbed, "generic_multi": g.multi}).to_string());
            out.push('\n');
        }
        std::fs::write(output, out).unwrap();
    }
}



#[cfg(test)]
mod said_tests {
    #[test]
    fn episodes_said_and_dlrip() {
        assert_eq!(super::episodes_said("1923: A Yellowstone Origin Story / 1923 / Season: 2 / Episodes: 1-7 of 7 [2025, USA, drama, western, WEB-DLRip] MVO"), Some((1, 7)));
        assert_eq!(super::episodes_said("Черное зеркало / Black Mirror / Сезон 4 / Серии 1-6 (6) [2017]"), Some((1, 6)));
        assert_eq!(super::episodes_said("Show S01E01-E03 1080p"), None);
        assert_eq!(super::read("1923 / Season: 2 / Episodes: 1-7 of 7 [2025, WEB-DLRip]").source, Some("WEBRip"));
    }
}

#[cfg(test)]
mod vf_tests {
    #[test]
    fn version_francaise_is_french() {
        assert_eq!(super::read("1923 S02E06 Only Gunshots to Guide Us HD VF").languages, vec!["french"]);
    }
}

#[cfg(test)]
mod corpus_stars {
    /// The stars of a corpus of real releases (tmp/corpus: corpus.jsonl, runtimes.json), written
    /// to tmp/corpus/stars.tsv: quality, source, codec, encoded, Mb/s, ratio, half stars, title.
    #[test]
    #[ignore]
    fn corpus() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tmp/corpus");
        let runtimes: std::collections::HashMap<String, Option<u32>> = serde_json::from_str(&std::fs::read_to_string(dir.join("runtimes.json")).unwrap()).unwrap();
        let mut by: std::collections::BTreeMap<(String, u32, u64), Vec<crate::prowlarr::Release>> = Default::default();
        for l in std::fs::read_to_string(dir.join("corpus.jsonl")).unwrap().lines() {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let (show, season, tvmaze) = (v["show"].as_str().unwrap_or("").to_string(), v["season"].as_u64().unwrap_or(1) as u32, v["tvmaze"].as_u64().unwrap_or(0));
            let r = crate::prowlarr::Release { title: v["title"].as_str().unwrap_or("").to_string(), size: v["size"].as_i64().unwrap_or(0), seeders: v["seeders"].as_i64(), ..Default::default() };
            by.entry((show, season, tvmaze)).or_default().push(r);
        }
        let mut out = String::new();
        for ((show, season, tvmaze), found) in by {
            let runtime = runtimes.get(&tvmaze.to_string()).copied().flatten();
            let prefs = super::Prefs { runtime, qualities: vec!["2160p".into(), "1080p".into(), "720p".into(), "480p".into()], ..super::Prefs::default() };
            let wanted: Vec<u32> = (1..=40).collect();
            for c in super::candidates(&found, &show, None, season, &wanted, &prefs) {
                let (Some(r), Some(mbps)) = (c.picture_ratio(runtime), c.video_mbps(runtime)) else { continue };
                out.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{:.2}\t{:.3}\t{}\t{}\n",
                    c.info.quality.unwrap_or("?"),
                    c.info.source.unwrap_or("-"),
                    c.info.codec.unwrap_or("-"),
                    c.info.encoded,
                    mbps,
                    r,
                    c.half_stars(runtime).unwrap_or(0),
                    c.release.title
                ));
            }
        }
        std::fs::write(dir.join("stars.tsv"), out).unwrap();
    }
}
