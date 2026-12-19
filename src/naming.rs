//! Building the new file name: templates, presets, safe characters, subtitle suffixes.
// SPDX-License-Identifier: GPL-3.0-or-later

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// Built-in formats: (label, template). The first one is the default.
pub const PRESETS: &[(&str, &str)] = &[
    ("Episode and title", "{episode:2} - {title}"),
    ("Plex / Jellyfin / Kodi", "{show} - S{season:2}E{episode:2} - {title}"),
    ("With year", "{show} ({year}) - S{season:2}E{episode:2} - {title}"),
    ("Compact", "{show} S{season:2}E{episode:2}"),
    ("Dots", "{show:dots}.S{season:2}E{episode:2}.{title:dots}"),
];

pub const DEFAULT_TEMPLATE: &str = PRESETS[0].1;

/// Everything a template can use.
pub struct Vars<'a> {
    pub show: &'a str,
    pub year: Option<i32>,
    pub season: u32,
    pub episodes: &'a [u32],
    pub title: &'a str,
    pub airdate: Option<&'a str>,
    /// What the file was released as: "1080p.WEB.H264-CAKES" (may be empty)
    pub release: &'a str,
}

const PLACEHOLDERS: &[&str] = &["show", "year", "season", "episode", "episode_last", "title", "airdate", "release"];

/// Words that tell a release apart: resolution, source, codec, audio, HDR, service, release
/// kind. Only words that are not also ordinary words ("red", "it", "max", "complete" are left
/// out: an episode title could have them). From what guessit and Sonarr know, and more.
pub const RELEASE_WORDS: &[&str] = &[
    // resolution
    "2160p", "1440p", "1080p", "1080i", "720p", "576p", "540p", "480p", "480i", "4k", "uhd", "fhd",
    // source
    "web", "webdl", "webrip", "webmux", "bluray", "bdrip", "brrip", "bdremux", "remux", "hdtv", "pdtv", "sdtv", "hdrip", "dvdrip", "dvd", "tvrip",
    // video
    "x264", "x265", "h264", "h265", "hevc", "avc", "av1", "vp9", "xvid", "10bit", "8bit", "hdr", "hdr10", "hdr10plus", "dv", "dovi", "hlg", "sdr",
    // audio
    "aac", "aac2", "ac3", "eac3", "dd", "ddp", "ddp2", "ddp5", "dd2", "dd5", "dts", "dtshd", "truehd", "atmos", "flac", "opus", "lpcm", "2ch", "6ch", "8ch",
    // services
    "atvp", "aptv", "amzn", "nf", "dsnp", "dsny", "hmax", "hbo", "hulu", "pcok", "pmtp", "crav", "itvx", "bbc", "nowtv", "skyshowtime", "sho",
    "stz", "roku", "tubi", "cr", "funi", "vrv", "viki", "iqiyi", "rktn", "aubc", "cbc", "ctv", "bnge", "dscp", "vmeo",
    // release kind
    "repack", "proper", "rerip", "internal", "hybrid", "multi",
];

/// The release part of a file name ("Show.S01E06.Title.1080p.WEB.H264-CAKES" → "1080p.WEB.H264-CAKES";
/// none: ""): what follows the episode's number and its `title` (known from TVmaze, so a release
/// word not known here does not matter); without an episode number, from the first release word.
pub fn release_part<'a>(stem: &'a str, title: &str) -> &'a str {
    static EPISODE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let episode = EPISODE.get_or_init(|| regex::Regex::new(r"(?i)\bS\d{1,3}[ ._-]?E\d{1,4}(?:[-E]+\d{1,4})*\b|\b\d{1,2}x\d{1,3}\b").unwrap());
    if let Some(m) = episode.find(stem) {
        let mut rest = &stem[m.end()..];
        // the episode's title right after it ("Only.Connect")
        let title_words: Vec<String> = norm(title).split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect();
        let mut words = 0;
        let mut at = 0;
        for (i, w) in rest.split(|c: char| !c.is_alphanumeric()).enumerate() {
            let pos = rest[at..].find(w).map_or(at, |p| at + p);
            if i == 0 && w.is_empty() {
                continue;
            }
            if w.is_empty() {
                continue;
            }
            if words < title_words.len() && norm(w) == title_words[words] {
                words += 1;
                at = pos + w.len();
                continue;
            }
            at = pos;
            break;
        }
        if words == title_words.len() || words == 0 {
            rest = &rest[at.min(rest.len())..];
        }
        let rest = rest.trim_start_matches(|c: char| !c.is_alphanumeric());
        // what follows is the release only when it looks like one (else: from the first release word)
        if !rest.is_empty() && rest.split(|c: char| !c.is_alphanumeric()).any(|w| RELEASE_WORDS.contains(&w.to_lowercase().as_str())) {
            return rest;
        }
    }
    let mut start = None;
    let mut word_start = 0;
    let mut chars = stem.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let ends = chars.peek().is_none_or(|(_, n)| !n.is_alphanumeric());
        if !c.is_alphanumeric() {
            word_start = i + c.len_utf8();
            continue;
        }
        if ends {
            let word = stem[word_start..i + c.len_utf8()].to_lowercase();
            if RELEASE_WORDS.contains(&word.as_str()) {
                start = Some(word_start);
                break;
            }
        }
    }
    start.map_or("", |s| &stem[s..])
}

enum Piece {
    Text(String),
    Var { name: String, format: Option<String> },
    /// `[ … ]` – left out when a placeholder inside is empty
    Optional(Vec<Piece>),
}

fn parse_template(t: &str) -> Result<Vec<Piece>, String> {
    fn parse(chars: &mut std::iter::Peekable<std::str::Chars>, nested: bool) -> Result<Vec<Piece>, String> {
        let mut out = Vec::new();
        let mut text = String::new();
        while let Some(c) = chars.next() {
            match c {
                // Doubled brackets are literal: "[[1080p]]" → "[1080p]".
                '[' | ']' | '{' | '}' if chars.peek() == Some(&c) => {
                    chars.next();
                    text.push(c);
                }
                '{' => {
                    let mut inner = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(c) => inner.push(c),
                            None => return Err("missing }".into()),
                        }
                    }
                    let (name, format) = match inner.split_once(':') {
                        Some((n, f)) => (n.trim().to_string(), Some(f.trim().to_string())),
                        None => (inner.trim().to_string(), None),
                    };
                    if !PLACEHOLDERS.contains(&name.as_str()) {
                        return Err(format!("unknown placeholder {{{name}}}"));
                    }
                    if let Some(f) = &format {
                        let numeric = matches!(name.as_str(), "season" | "episode" | "episode_last");
                        let ok = if numeric { f.parse::<usize>().is_ok_and(|w| w <= 4) } else { f == "dots" };
                        if !ok {
                            return Err(format!("invalid format {{{name}:{f}}}"));
                        }
                    }
                    if !text.is_empty() {
                        out.push(Piece::Text(std::mem::take(&mut text)));
                    }
                    out.push(Piece::Var { name, format });
                }
                '[' if !nested => {
                    if !text.is_empty() {
                        out.push(Piece::Text(std::mem::take(&mut text)));
                    }
                    out.push(Piece::Optional(parse(chars, true)?));
                }
                '[' => return Err("[ ] cannot be nested".into()),
                ']' if nested => {
                    if !text.is_empty() {
                        out.push(Piece::Text(text));
                    }
                    return Ok(out);
                }
                ']' => return Err("] without [".into()),
                '}' => return Err("} without {".into()),
                c => text.push(c),
            }
        }
        if nested {
            return Err("missing ]".into());
        }
        if !text.is_empty() {
            out.push(Piece::Text(text));
        }
        Ok(out)
    }
    parse(&mut t.chars().peekable(), false)
}

/// Check a template; returns a readable error.
pub fn validate(template: &str) -> Result<(), String> {
    let pieces = parse_template(template)?;
    if !uses_var(&pieces, "episode") {
        return Err("the template needs {episode}".into());
    }
    Ok(())
}

fn value(name: &str, format: Option<&str>, v: &Vars, windows: bool) -> String {
    let num = |n: u32| match format.and_then(|f| f.parse::<usize>().ok()) {
        Some(w) => format!("{n:0w$}"),
        None => n.to_string(),
    };
    let text = |s: &str| {
        let s = sanitize(s, windows);
        if format == Some("dots") { dots(&s) } else { s }
    };
    match name {
        "show" => text(v.show),
        "title" => text(v.title),
        "year" => v.year.map(|y| y.to_string()).unwrap_or_default(),
        "airdate" => v.airdate.unwrap_or_default().to_string(),
        "release" => sanitize(v.release, windows),
        "season" => num(v.season),
        "episode" => v.episodes.first().map(|&e| num(e)).unwrap_or_default(),
        "episode_last" if v.episodes.len() > 1 => num(*v.episodes.last().unwrap()),
        _ => String::new(),
    }
}

/// Characters that only separate parts of a name: " - ", "_", ".", " (".
fn is_separator(c: char) -> bool {
    c.is_whitespace() || "-_.,;:–—·([{".contains(c)
}

fn uses_var(p: &[Piece], var: &str) -> bool {
    p.iter().any(|p| match p {
        Piece::Var { name, .. } => name == var,
        Piece::Optional(inner) => uses_var(inner, var),
        Piece::Text(_) => false,
    })
}

/// Render pieces. Inside `[ ]` (`optional`) an empty value drops the whole section. Elsewhere
/// an empty value takes the separator before it along ("10 - {title}" → "10", "{show} ({year})"
/// → "Nocturne"). With `auto_range`, {episode} of a multi-episode file becomes a range that
/// repeats the letters in front of it: "S01E{episode:2}" → "S01E05-E06".
fn render_pieces(pieces: &[Piece], v: &Vars, windows: bool, optional: bool, auto_range: bool) -> Option<String> {
    let mut out = String::new();
    let mut dropped = false;
    for p in pieces {
        match p {
            Piece::Text(t) => {
                let mut t = t.as_str();
                if dropped {
                    t = t.trim_start_matches([')', ']', '}']);
                    if out.is_empty() {
                        t = t.trim_start_matches(is_separator);
                    }
                }
                dropped = false;
                out.push_str(t);
            }
            Piece::Var { name, format } => {
                let mut val = value(name, format.as_deref(), v, windows);
                if name == "episode" && auto_range && v.episodes.len() > 1 {
                    let letters: Vec<char> = out.chars().rev().take_while(|c| c.is_alphabetic()).collect();
                    let prefix: String = letters.into_iter().rev().collect();
                    val = format!("{val}-{prefix}{}", value("episode_last", format.as_deref(), v, windows));
                }
                if val.is_empty() {
                    if optional {
                        return None;
                    }
                    let keep = out.trim_end_matches(is_separator).len();
                    out.truncate(keep);
                    dropped = true;
                    continue;
                }
                dropped = false;
                out.push_str(&val);
            }
            Piece::Optional(inner) => {
                if let Some(s) = render_pieces(inner, v, windows, true, auto_range) {
                    out.push_str(&s);
                }
            }
        }
    }
    Some(out)
}

/// Render a template. `windows`: make the name valid on Windows (no : ? * etc.).
pub fn render(template: &str, v: &Vars, windows: bool) -> Result<String, String> {
    let pieces = parse_template(template)?;
    let auto_range = !uses_var(&pieces, "episode_last");
    let out = render_pieces(&pieces, v, windows, false, auto_range).unwrap_or_default();
    let out = sanitize(&out, windows);
    Ok(out.trim_matches(|c: char| c.is_whitespace() || "-_.,".contains(c)).to_string())
}

/// Make a string usable as a file name. With `windows`, also on Windows (and therefore everywhere).
/// A name Windows keeps for devices ("CON", "nul", "COM1"; also with an extension after it):
/// no file may have it.
pub fn is_reserved_name(stem: &str) -> bool {
    let first = stem.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((first.starts_with("COM") || first.starts_with("LPT"))
            && first.len() == 4
            && first.as_bytes()[3].is_ascii_digit()
            && first.as_bytes()[3] != b'0')
}

pub fn sanitize(s: &str, windows: bool) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '/' | '\0' => o.push('-'),
            ':' if windows => o.push_str(" -"),
            '?' | '*' | '<' | '>' if windows => {}
            '"' if windows => o.push('\''),
            '\\' | '|' if windows => o.push('-'),
            c if c.is_control() => {}
            c => o.push(c),
        }
    }
    let collapsed = o.split_whitespace().collect::<Vec<_>>().join(" ");
    if windows {
        collapsed.trim_end_matches(['.', ' ']).to_string()
    } else {
        collapsed
    }
}

/// "Lazarus, Come Forth!" → "Lazarus.Come.Forth"
fn dots(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '-' | '&' | '+'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(".")
        .replace(".-.", "-")
}

/// "Episode" (and "part", "chapter") in many languages. The number may come before or after
/// the word, as digits, a Roman numeral or a number word: "Odcinek 3", "3. díl", "třetí díl".
pub const GENERIC_WORDS: &[(&str, &[&str])] = &[
    ("English", &["episode", "ep", "chapter", "part"]),
    ("Čeština", &["díl", "dil", "epizoda", "část", "cast", "kapitola"]),
    ("Slovenčina", &["diel", "epizóda", "epizoda", "časť", "cast", "kapitola"]),
    ("Polski", &["odcinek", "część", "czesc", "rozdział"]),
    ("Deutsch", &["folge", "teil", "kapitel", "episode"]),
    ("Français", &["épisode", "episode", "chapitre", "partie"]),
    ("Español", &["episodio", "capítulo", "capitulo", "parte"]),
    ("Português", &["episódio", "episodio", "capítulo", "capitulo", "parte"]),
    ("Italiano", &["episodio", "puntata", "capitolo", "parte"]),
    ("Nederlands", &["aflevering", "deel", "hoofdstuk"]),
    ("Svenska", &["avsnitt", "del", "kapitel"]),
    ("Dansk / Norsk", &["afsnit", "episode", "del", "kapittel"]),
    ("Suomi", &["jakso", "osa", "luku"]),
    ("Magyar", &["epizód", "rész"]),
    ("Română", &["episodul", "episod", "partea"]),
    ("Hrvatski / Srpski / Slovenščina", &["epizoda", "dio", "deo", "del", "poglavlje"]),
    ("Русский", &["серия", "эпизод", "часть", "глава"]),
    ("Українська", &["серія", "епізод", "частина", "розділ"]),
    ("Български", &["епизод", "серия", "част"]),
    ("Türkçe", &["bölüm"]),
    ("Ελληνικά", &["επεισόδιο", "μέρος"]),
    ("עברית", &["פרק"]),
    ("العربية", &["الحلقة", "حلقة"]),
    ("Tiếng Việt", &["tập"]),
    ("ไทย", &["ตอนที่", "ตอน"]),
    ("Bahasa", &["episode", "episod", "bagian", "bahagian"]),
    ("日本語 / 한국어", &["エピソード", "에피소드"]),
];

/// Titles that are only a number in a script without word spacing: "第3話", "第12集", "제3화", "3화".
static GENERIC_CJK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:第\s*\d+\s*[話话集回章]|제?\s*\d+\s*[화회])\s*$").expect("cjk regex"));

/// Numbers written as words, cardinal or ordinal, 1 to 12, compared after removing diacritics:
/// "Part One", "třetí díl", "Teil Drei", "Odcinek trzeci", "Deuxième partie".
pub const NUMBER_WORDS: &[(&str, &str)] = &[
    ("English", r"one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|first|second|third|fourth|fifth|sixth|seventh|eighth|ninth|tenth|eleventh|twelfth"),
    ("Čeština", r"jeden|jedna|jedno|dva|dve|tri|ctyri|pet|sest|sedm|osm|devet|deset|jedenact|dvanact|prvni|druh(?:y|a|e|eho)|treti|ctvrt(?:y|a|e)|pat(?:y|a|e)|sest(?:y|a|e)|sedm(?:y|a|e)|osm(?:y|a|e)|devat(?:y|a|e)|desat(?:y|a|e)|jedenact(?:y|a|e)|dvanact(?:y|a|e)"),
    ("Slovenčina", r"styri|sedem|osem|devat|desat|prv(?:y|a|e)|treti(?:a|e)?|stvrt(?:y|a|e)|piat(?:y|a|e)|siest(?:y|a|e)|siedm(?:y|a|e)|deviat(?:y|a|e)|desiat(?:y|a|e)"),
    ("Polski", r"dwa|trzy|cztery|piec|szesc|siedem|osiem|dziewiec|dziesiec|pierwsz(?:y|a|e)|drug(?:i|a|ie)|trzec(?:i|ia|ie)|czwart(?:y|a|e)|piat(?:y|a|e)|szost(?:y|a|e)|siodm(?:y|a|e)|osm(?:y|a|e)|dziewiat(?:y|a|e)|dziesiat(?:y|a|e)"),
    ("Deutsch", r"eins|zwei|drei|vier|funf|sechs|sieben|acht|neun|zehn|elf|zwolf|(?:erst|zweit|dritt|viert|funft|sechst|siebt|acht|neunt|zehnt)(?:e|er|es|en)?"),
    ("Français", r"un|une|deux|trois|quatre|cinq|six|sept|huit|neuf|dix|premier|premiere|second|seconde|[a-z]+ieme"),
    ("Español / Português / Italiano", r"uno|una|dos|tres|cuatro|cinco|seis|siete|ocho|nueve|diez|um|uma|dois|duas|quatro|sete|oito|nove|dez|due|tre|quattro|cinque|sei|sette|otto|dieci|primer|(?:primer|segund|tercer|cuart|quint|sext|septim|setim|settim|octav|oitav|ottav|noven|non|decim|second|terz|quart|sest)(?:o|a)"),
];

static NUMBER_WORD: LazyLock<Regex> = LazyLock::new(|| {
    let all: Vec<&str> = NUMBER_WORDS.iter().map(|(_, w)| *w).collect();
    Regex::new(&format!("^(?:{})$", all.join("|"))).expect("number words regex")
});

/// "3", "1.5", "IV", "3rd", "3e", "3º" or a number word.
static NUMBER_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:\d+(?:\.\d+)?|\d+(?:st|nd|rd|th|e|er|eme|ème|o|a|º|ª)|x{0,3}(?:ix|iv|v?i{1,3}|v)|x{1,3})$")
        .expect("number token regex")
});

fn fold(s: &str) -> String {
    deunicode::deunicode(s).to_lowercase()
}

fn is_number_token(t: &str) -> bool {
    NUMBER_TOKEN.is_match(t) || NUMBER_WORD.is_match(&fold(t))
}

fn is_generic_word(t: &str) -> bool {
    let f = fold(t);
    GENERIC_WORDS.iter().flat_map(|(_, w)| w.iter()).any(|w| *w == t || fold(w) == f)
}

/// True when the title is only a placeholder: "Episode 10", "TBA", "Odcinek 3", "3. díl",
/// "třetí díl", "Part One", "第3話". Word and number may come in either order.
pub fn is_placeholder(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    if lower.is_empty() || matches!(lower.as_str(), "tba" | "tbd" | "tbc" | "n/a") || GENERIC_CJK.is_match(&lower) {
        return true;
    }
    let tokens: Vec<&str> = lower
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| matches!(c, '.' | '#' | ':' | ',' | '-' | '(' | ')')))
        .filter(|t| !t.is_empty())
        .collect();
    match tokens.as_slice() {
        [a, b] => (is_generic_word(a) && is_number_token(b)) || (is_number_token(a) && is_generic_word(b)),
        _ => false,
    }
}

static NUMBERING_SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*(?:[:–—]|\s-\s|\.\s)\s*").unwrap());

/// "Capítulo 01: Cubos" → "Cubos", "Chapter 3 – The Sin" → "The Sin", "3. díl: Návrat" → "Návrat":
/// the numbering in front of a real title. Other titles stay as they are.
pub fn strip_numbering(title: &str) -> &str {
    for m in NUMBERING_SEP.find_iter(title) {
        let (prefix, rest) = (&title[..m.start()], &title[m.end()..]);
        if prefix.len() > 30 {
            break;
        }
        if !prefix.trim().is_empty() && is_placeholder(prefix) && !rest.trim().is_empty() && !is_placeholder(rest) {
            return rest.trim();
        }
    }
    title
}

static PART_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s*[(\[]?\s*(?:part|pt\.?|část)?\s*\d+\s*[)\]]?\s*$").unwrap());

/// Title for a multi-episode file: "Finale (1)" + "Finale (2)" → "Finale", otherwise joined with " & ".
pub fn join_titles(titles: &[&str]) -> String {
    let titles: Vec<&str> = titles.iter().copied().filter(|t| !t.is_empty()).collect();
    if titles.len() > 1 {
        let strip = |t: &str| PART_SUFFIX.replace(t, "").trim_end_matches([',', ';', ':', '-', ' ']).to_string();
        let base = strip(titles[0]);
        if !base.is_empty() && titles.iter().all(|t| strip(t) == base) {
            return base;
        }
    }
    titles.join(" & ")
}

/// Loose form for comparing names and titles: ASCII, lowercase, words separated by single spaces.
pub fn norm(s: &str) -> String {
    deunicode::deunicode(&s.replace('&', " and "))
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------- subtitles

/// What to do with the language code in subtitle names ("05 - Solitude.cs.srt").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleLanguage {
    #[default]
    Keep,
    Remove,
}

const LANGUAGE_CODES: &[&str] = &[
    "cs", "cz", "cze", "ces", "czech", "sk", "slo", "slk", "slovak", "en", "eng", "english", "de", "ger", "deu",
    "german", "fr", "fre", "fra", "french", "es", "spa", "spanish", "it", "ita", "italian", "pl", "pol", "polish",
    "hu", "hun", "ru", "rus", "uk", "ukr", "pt", "por", "pt-br", "nl", "dut", "nld", "sv", "swe", "da", "dan", "no",
    "nor", "nb", "fi", "fin", "ja", "jpn", "zh", "chi", "zho", "ko", "kor", "hr", "hrv", "sr", "srp", "sl", "slv",
    "ro", "rum", "ron", "bg", "bul", "el", "gre", "ell", "tr", "tur", "he", "heb", "ar", "ara",
];
const SUBTITLE_TAGS: &[&str] = &["forced", "sdh", "cc", "hi", "default", "full"];

fn is_language(token: &str) -> bool {
    LANGUAGE_CODES.contains(&token.to_lowercase().as_str())
}

/// Split the end of a subtitle name into tags: "Show.S01E05.cs.forced" → ("Show.S01E05", ["cs", "forced"]).
/// True when a subtitle file name carries a language code: "Show.S01E05.cs.srt".
pub fn has_language_code(stem: &str) -> bool {
    split_subtitle_tags(stem).1.iter().any(|t| is_language(&t.to_lowercase()))
}

pub fn split_subtitle_tags(stem: &str) -> (&str, Vec<&str>) {
    let mut base = stem;
    let mut tags = Vec::new();
    while let Some((head, last)) = base.rsplit_once('.') {
        let l = last.to_lowercase();
        if is_language(&l) || SUBTITLE_TAGS.contains(&l.as_str()) {
            tags.insert(0, last);
            base = head;
        } else {
            break;
        }
    }
    (base, tags)
}

/// New subtitle file name: new stem + tags (without language codes if `Remove`) + extension.
pub fn subtitle_name(new_stem: &str, tags: &[&str], ext: &str, lang: SubtitleLanguage) -> String {
    let mut name = new_stem.to_string();
    for t in tags {
        if lang == SubtitleLanguage::Remove && is_language(t) {
            continue;
        }
        name.push('.');
        name.push_str(t);
    }
    name.push('.');
    name.push_str(ext);
    name
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbering_in_titles() {
        use super::strip_numbering as s;
        assert_eq!(s("Capítulo 01: Cubos"), "Cubos");
        assert_eq!(s("Chapter 3: The Sin"), "The Sin");
        assert_eq!(s("Chapter Three – The Sin"), "The Sin");
        assert_eq!(s("Part 2 - Homecoming"), "Homecoming");
        assert_eq!(s("3. díl: Návrat"), "Návrat");
        // nothing to take off
        assert_eq!(s("Solitude"), "Solitude");
        assert_eq!(s("Mr. Robot: Pilot"), "Mr. Robot: Pilot");
        assert_eq!(s("Episode 10"), "Episode 10");
        assert_eq!(s("Star Wars: A New Hope"), "Star Wars: A New Hope");
    }

    use super::*;

    fn vars<'a>(eps: &'a [u32], title: &'a str) -> Vars<'a> {
        Vars { show: "Nocturne", year: Some(2026), season: 1, episodes: eps, title, airdate: Some("2026-11-20"), release: "" }
    }
    fn r(t: &str, v: &Vars) -> String {
        render(t, v, true).unwrap()
    }

    #[test]
    fn presets() {
        let v = vars(&[5], "Solitude");
        let out: Vec<String> = PRESETS.iter().map(|(_, t)| r(t, &v)).collect();
        assert_eq!(
            out,
            [
                "05 - Solitude",
                "Nocturne - S01E05 - Solitude",
                "Nocturne (2026) - S01E05 - Solitude",
                "Nocturne S01E05",
                "Nocturne.S01E05.Solitude",
            ]
        );
        for (_, t) in PRESETS {
            validate(t).unwrap();
        }
    }

    #[test]
    fn multi_episode() {
        let v = vars(&[1, 2], "Pilot");
        assert_eq!(r(PRESETS[0].1, &v), "01-02 - Pilot");
        assert_eq!(r(PRESETS[1].1, &v), "Nocturne - S01E01-E02 - Pilot");
    }

    #[test]
    fn optional_parts() {
        let mut v = vars(&[5], "Solitude");
        v.year = None;
        assert_eq!(r(PRESETS[2].1, &v), "Nocturne - S01E05 - Solitude");
        assert_eq!(r("{airdate} {title}", &v), "2026-11-20 Solitude");
        assert_eq!(r("{season}x{episode:3}", &v), "1x005");
        let v = vars(&[5], "");
        assert_eq!(r(PRESETS[0].1, &v), "05");
        assert_eq!(r(PRESETS[4].1, &v), "Nocturne.S01E05");
    }

    #[test]
    fn dots_format() {
        let v = vars(&[1], "Lazarus, Come Forth!");
        assert_eq!(r(PRESETS[4].1, &v), "Nocturne.S01E01.Lazarus.Come.Forth");
        let mut v = vars(&[2], "Horror Beyond Nightmares");
        v.show = "Castlevania: Nocturne";
        assert_eq!(r(PRESETS[4].1, &v), "Castlevania-Nocturne.S01E02.Horror.Beyond.Nightmares");
    }

    #[test]
    fn invalid_templates() {
        assert!(validate("{title}").is_err());
        assert!(validate("{episode} {nope}").is_err());
        assert!(validate("{episode:x}").is_err());
        assert!(validate("{episode} [{title}").is_err());
        assert!(validate("{episode} [[{title}]]").is_ok()); // literal brackets
        assert!(validate("{episode} - {title:dots}").is_ok());
    }

    #[test]
    fn sanitizing() {
        assert_eq!(sanitize("Castlevania: Nocturne", true), "Castlevania - Nocturne");
        assert_eq!(sanitize("Castlevania: Nocturne", false), "Castlevania: Nocturne");
        assert_eq!(sanitize("What? Why*", true), "What Why");
        assert_eq!(sanitize("He said \"no\"", true), "He said 'no'");
        assert_eq!(sanitize("AC/DC", false), "AC-DC");
        assert_eq!(sanitize("Ends with dots...", true), "Ends with dots");
        assert_eq!(sanitize("Lazarus, Come Forth!", true), "Lazarus, Come Forth!");
    }

    #[test]
    fn separators_without_brackets() {
        let one = Vars { show: "Nocturne", year: None, season: 1, episodes: &[10], title: "", airdate: None, release: "" };
        let two = Vars { episodes: &[5, 6], title: "Solitude", year: Some(2026), ..one };
        let cases = [
            ("{episode:2} - {title}", "10", "05-06 - Solitude"),
            ("{episode:2}_{title}", "10", "05-06_Solitude"),
            ("{episode:2} ({title})", "10", "05-06 (Solitude)"),
            ("{title} - {episode:2}", "10", "Solitude - 05-06"),
            ("{show} ({year}) - S{season:2}E{episode:2} - {title}", "Nocturne - S01E10", "Nocturne (2026) - S01E05-E06 - Solitude"),
            ("{show:dots}.S{season:2}E{episode:2}.{title:dots}", "Nocturne.S01E10", "Nocturne.S01E05-E06.Solitude"),
            ("{season}x{episode:2} {title}", "1x10", "1x05-x06 Solitude"),
            ("{episode:2}[-{episode_last:2}][ - {title}]", "10", "05-06 - Solitude"),
        ];
        for (t, a, b) in cases {
            assert_eq!(render(t, &one, true).unwrap(), a, "{t}");
            assert_eq!(render(t, &two, true).unwrap(), b, "{t}");
        }
    }

    #[test]
    fn literal_brackets() {
        let v = Vars { show: "Nocturne", year: None, season: 1, episodes: &[5], title: "Solitude", airdate: None, release: "" };
        assert_eq!(render("{episode:2} [[{show}]][ - {title}]", &v, true).unwrap(), "05 [Nocturne] - Solitude");
        assert_eq!(render("S{season}E{episode:3}", &v, true).unwrap(), "S1E005");
        let v = Vars { episodes: &[123], ..v };
        assert_eq!(render("{episode:2}", &v, true).unwrap(), "123");
    }

    #[test]
    fn empty_title_leaves_no_separator() {
        let v = Vars { show: "Nocturne", year: None, season: 1, episodes: &[10], title: "", airdate: None, release: "" };
        assert_eq!(render("{episode:2} - {title}", &v, true).unwrap(), "10");
        assert_eq!(render(DEFAULT_TEMPLATE, &v, true).unwrap(), "10");
    }

    #[test]
    fn placeholders() {
        assert!(is_placeholder("Episode 10"));
        assert!(is_placeholder("TBA"));
        assert!(is_placeholder(""));
        assert!(!is_placeholder("Solitude"));
        assert!(!is_placeholder("The Episode Where 10 Things Happen"));
        for t in [
            "Odcinek 3", "Episodio 5", "Episódio 12", "Folge 7", "Aflevering 2", "Avsnitt 4", "Jakso 1",
            "3. rész", "5. Bölüm", "Bölüm 5", "Серия 8", "Епізод 2", "第3話", "第12集", "제3화", "3화",
            "Tập 9", "Episode #1.5", "Ep. 4", "Díl 3", "Kapitola 2", "N/A",
        ] {
            assert!(is_placeholder(t), "{t}");
        }
        for t in [
            "třetí díl", "Díl třetí", "Díl tři", "Pátá epizoda", "Epizoda 5", "Část druhá", "3. díl", "3. epizoda", "Part One", "Part II", "Chapter Three", "Teil Drei",
            "Dritter Teil", "Odcinek trzeci", "Deuxième partie", "Episodio tres", "Tercera parte", "3rd Part", "Episode IV",
        ] {
            assert!(is_placeholder(t), "{t}");
        }
        for t in ["Part of the Plan", "The 3rd Part", "Odcinek specjalny", "Třetí muž", "One Night", "Last Part", "Pilot"] {
            assert!(!is_placeholder(t), "{t}");
        }
        assert!(!is_placeholder("Capítulo 01: Cubos"));
    }

    #[test]
    fn multi_titles() {
        assert_eq!(join_titles(&["Finale (1)", "Finale (2)"]), "Finale");
        assert_eq!(join_titles(&["Finale, Part 1", "Finale, Part 2"]), "Finale");
        assert_eq!(join_titles(&["Pilot", "Second"]), "Pilot & Second");
        assert_eq!(join_titles(&["Solitude"]), "Solitude");
        assert_eq!(join_titles(&["", "Second"]), "Second");
        assert_eq!(join_titles(&[""]), "");
    }

    #[test]
    fn normalizing() {
        assert_eq!(norm("Lazarus, Come Forth!"), "lazarus come forth");
        assert_eq!(norm("Café & Crème"), "cafe and creme");
    }

    #[test]
    fn subtitle_tags() {
        assert_eq!(split_subtitle_tags("Show.S01E05.cs"), ("Show.S01E05", vec!["cs"]));
        assert_eq!(split_subtitle_tags("Show.S01E05.cze.forced"), ("Show.S01E05", vec!["cze", "forced"]));
        assert_eq!(split_subtitle_tags("05 - Solitude"), ("05 - Solitude", vec![]));
        let k = SubtitleLanguage::Keep;
        let rm = SubtitleLanguage::Remove;
        assert_eq!(subtitle_name("05 - Solitude", &["cs"], "srt", k), "05 - Solitude.cs.srt");
        assert_eq!(subtitle_name("05 - Solitude", &["cs"], "srt", rm), "05 - Solitude.srt");
        assert_eq!(subtitle_name("05 - Solitude", &["cs", "forced"], "srt", rm), "05 - Solitude.forced.srt");
    }

    #[test]
    fn release_part_of_names() {
        assert_eq!(release_part("Nocturne.S01E06.Only.Connect.1080p.WEB.H264-CAKES", "Only Connect"), "1080p.WEB.H264-CAKES");
        assert_eq!(release_part("nocturne.2026.s01e06.1080p.web.h264-cakes", "Only Connect"), "1080p.web.h264-cakes");
        assert_eq!(release_part("Severance.S02E01.Hello.Ms.Cobel.2160p.ATVP.WEB-DL", "Hello, Ms. Cobel"), "2160p.ATVP.WEB-DL");
        // a title with words that are release words elsewhere ("It"), a word not in the list ("ZZZ")
        assert_eq!(release_part("Show.S01E02.It.Follows.1080p.ZZZ.WEB.x265-GRP", "It Follows"), "1080p.ZZZ.WEB.x265-GRP");
        assert_eq!(release_part("06 - Only Connect", "Only Connect"), "");
        assert_eq!(release_part("Show.S01E02", "Pilot"), "");
        let v = Vars { show: "Nocturne", year: None, season: 1, episodes: &[6], title: "Only Connect", airdate: None, release: "1080p.WEB.H264-CAKES" };
        assert_eq!(render("{episode:2} - {title}[ [[{release}]]]", &v, true).unwrap(), "06 - Only Connect [1080p.WEB.H264-CAKES]");
        let v = Vars { release: "", ..v };
        assert_eq!(render("{episode:2} - {title}[ [[{release}]]]", &v, true).unwrap(), "06 - Only Connect");
    }
}

#[cfg(test)]
mod reserved_tests {
    use super::is_reserved_name;

    #[test]
    fn device_names() {
        for n in ["CON", "nul", "Com1", "LPT9", "aux.cs", "CON "] {
            assert!(is_reserved_name(n), "{n}");
        }
        for n in ["01 - CON", "Console", "COM0", "COM10", "Nocturne"] {
            assert!(!is_reserved_name(n), "{n}");
        }
    }
}
