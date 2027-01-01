//! A season's missing episodes (aired, by TVmaze, not in the library), looked for: their
//! releases through Prowlarr, what to take of them; the releases offered for a season (a group
//! in a quality). Used by the window and by the downloading process (for the phones).
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;

/// The groups releases of a season are from: (group, "1080p WEB-DL H.264", how many of
/// `episodes` it has), most episodes first, then as `ranked` has them.
pub fn season_groups(ranked: &[crate::release::Candidate], episodes: &[u32]) -> Vec<(String, String, usize)> {
    let mut out: Vec<(String, String, usize)> = Vec::new();
    for c in ranked {
        let Some(g) = c.info.group.clone() else { continue };
        if out.iter().any(|(x, ..)| x.eq_ignore_ascii_case(&g)) {
            continue;
        }
        let n = episodes.iter().filter(|e| ranked.iter().any(|d| (d.info.is_season_pack() || d.info.episodes.contains(e)) && d.info.group.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&g)))).count();
        let desc = [c.info.quality, c.info.source, c.info.codec_label()].into_iter().flatten().collect::<Vec<_>>().join(" ");
        out.push((g, desc, n));
    }
    out.sort_by_key(|(_, _, n)| std::cmp::Reverse(*n));
    out
}

/// A release to choose for a season in the "Download a show" dialog: a group in a quality.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct SeasonOption {
    pub group: String,
    /// Where its group (who signed it) releases, as its first release says ("MIRCrew"): shown
    /// beside the group, "Me7alh (MIRCrew)"
    pub community: Option<String>,
    /// What it is besides its group: quality, source, codec ("1080p|WEB-DL|H.264")
    pub quality: String,
    /// "1080p WEB-DL H.264"
    pub desc: String,
    /// How many of the episodes it has
    pub count: usize,
    /// Which of the episodes missing it has (their numbers)
    pub has: Vec<u32>,
    /// How many torrents it is downloaded from (1: a pack, or one episode)
    pub torrents: usize,
    /// Its average size an episode (bytes; None: not known)
    pub per_episode: Option<i64>,
    /// How good its picture likely is (by its bit rate; None: its size not known)
    pub picture: Option<crate::release::Picture>,
    /// The same in halves of a star (2 to 10)
    #[serde(default)]
    pub half_stars: Option<u8>,
    /// The fewest seeders of its releases (None: not known), and whether it is several releases
    pub seeders: Option<i64>,
    pub several: bool,
    /// What its seeders are said by: "checked" (its torrents asked now), "source" (the source's
    /// number, young or many), "partly" (some of its releases known: the fewest of those),
    /// "asking", "unknown"
    pub seeders_by: &'static str,
    /// Of its releases, how many have their seeders known ("partly": the rest not yet)
    pub known_of: (usize, usize),
    /// The fewest seeders its source said (told when not known now: an old torrent's)
    pub said: Option<i64>,
    /// A pack with fewer files than its seasons' episodes, which ones not known: (its files, the
    /// episodes); it may hold only some of them
    pub short: Option<(i64, i64)>,
}


/// The releases of a season to choose from (any quality), best first; and every candidate.
/// The preferences with the season's episode titles (cut out of names before a known group is
/// looked for in them).
pub fn search_prefs(prefs: &crate::release::Prefs, hunt: &SeasonSearch) -> crate::release::Prefs {
    let mut p = prefs.clone();
    if let SeasonSearch::Done { missing, names, year, last_year, aired, .. } = hunt {
        p.titles = missing.iter().map(|m| m.title.clone()).filter(|t| !t.trim().is_empty()).collect();
        p.runtime = usual_runtime(missing);
        p.names = names.clone();
        p.year = *year;
        p.last_year = *last_year;
        p.aired = aired.clone();
    }
    p
}

pub fn season_options(hunt: &SeasonSearch, season: u32, prefs: &crate::release::Prefs) -> (Vec<SeasonOption>, Vec<crate::release::Candidate>) {
    let prefs = &search_prefs(prefs, hunt);
    let SeasonSearch::Done { found, missing, show, language, .. } = hunt else { return (Vec::new(), Vec::new()) };
    let numbers: Vec<u32> = missing.iter().map(|m| m.episode).collect();
    // (who shares them as learned now, not the source's old numbers)
    let found = &crate::swarm::apply(found);
    let ranked = crate::release::ranked(found, show, language.as_deref(), season, &numbers, &crate::release::any_quality(prefs));
    let mut out: Vec<SeasonOption> = Vec::new();
    // (each one's kind, once for all: see `kinds`)
    let kinds = kinds(&ranked, missing);
    let of_option = |g: &str, kind: &str| -> Vec<&crate::release::Candidate> { ranked.iter().zip(&kinds).filter(|(d, k)| same_option(d, k, g, kind)).map(|(d, _)| d).collect() };
    for (c, kind) in ranked.iter().zip(&kinds) {
        // (a release without a group in its name: an option of its own, not lumped with other
        // such ones: "=" and its name for the group)
        let Some(q) = c.info.quality else { continue };
        let g = c.info.group.clone().unwrap_or_else(|| format!("={}", c.release.title));
        // (one group's releases of another source or codec: another option)
        let kind = kind.clone();
        if out.iter().any(|o| same_group(&o.group, &g) && o.quality == kind) {
            continue;
        }
        let members = of_option(&g, &kind);
        let has: Vec<u32> = numbers.iter().copied().filter(|&e| option_has(c, e) || members.iter().any(|d| option_has(d, e))).collect();
        let count = has.len();
        // (no quality said: nothing written, its absence says it)
        let shown_quality = (q != "?").then_some(q);
        let sound = sound_label(&c.info);
        let desc = [shown_quality, c.info.source, c.info.codec_label(), c.info.picture_kind(), sound.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
        // its releases (the best of each episode): an average size an episode, the fewest seeders
        let mut taken: Vec<&crate::release::Candidate> = Vec::new();
        for &e in &numbers {
            if let Some(d) = members.iter().copied().find(|d| option_has(d, e))
                && !taken.iter().any(|t| std::ptr::eq(*t, d))
            {
                taken.push(d);
            }
        }
        let sizes_known = !taken.is_empty() && taken.iter().all(|t| t.release.size > 0);
        // (each release's size an episode: a pack's over its episodes, several seasons' too)
        let per_episode = (sizes_known && count > 0 && taken.iter().all(|t| t.per_episode > 0)).then(|| taken.iter().map(|t| t.per_episode).sum::<i64>() / taken.len() as i64);
        // its seeders: the fewest of its releases known (one known to have none: none, it cannot
        // be had whole); some not known yet: of those known, said so ("partly")
        let known: Vec<(i64, &str)> = taken.iter().filter_map(|t| Some((t.release.seeders?, crate::swarm::said_by(&t.release)))).collect();
        let dead = known.iter().find(|(n, _)| *n <= 0);
        // (some known, the others' only as an old torrent's source says: the fewest of all, the
        // option no better than its weakest episode is said to be)
        let said_rest = taken.iter().filter(|t| t.release.seeders.is_none()).filter_map(|t| t.release.said).min();
        let seeders = dead.map(|d| d.0).or_else(|| known.iter().map(|k| k.0).min().map(|n| said_rest.map_or(n, |s| n.min(s))));
        let by_of = |list: &[&str]| ["asking", "unknown", "source", "checked"].into_iter().find(|b| list.contains(b)).unwrap_or("unknown");
        let seeders_by = match dead {
            Some((_, b)) => *b,
            None if known.len() == taken.len() => by_of(&known.iter().map(|k| k.1).collect::<Vec<_>>()),
            None if !known.is_empty() => "partly",
            None => by_of(&taken.iter().map(|t| crate::swarm::said_by(&t.release)).collect::<Vec<_>>()),
        };
        let known_of = (known.len(), taken.len());
        // (not known: what the source said, old, told as such)
        let said = if taken.iter().all(|t| t.release.said.is_some()) { taken.iter().filter_map(|t| t.release.said).min() } else { None };
        // how good its picture is: its releases' bit rates against the ideal one, on average
        let rates: Vec<f64> = taken.iter().filter_map(|t| t.picture_ratio(prefs.runtime)).collect();
        // (its resolution not known: none told, its picture cannot be judged; its place among the
        // others as before)
        let picture = (!rates.is_empty() && rates.len() == taken.len() && c.info.quality != Some("?")).then(|| crate::release::Picture::of(rates.iter().sum::<f64>() / rates.len() as f64).capped(c.info.quality));
        let half_stars = picture.map(|_| crate::release::Picture::half_stars(rates.iter().sum::<f64>() / rates.len() as f64, c.info.quality));
        let short = taken.iter().find_map(|t| t.short);
        let community = taken.iter().find_map(|t| t.info.community.clone());
        let torrents = taken.len();
        out.push(SeasonOption { group: g, community, quality: kind, desc, count, has, torrents, per_episode, picture, half_stars, seeders, several: taken.len() > 1, seeders_by, known_of, said, short });
    }
    // the order (the first one is the one chosen), each step deciding only between those alike in
    // the ones before: one known not to be had whole (a release nobody shares) last; the
    // library's release (its group and resolution) first, the season not a mixture; more
    // episodes; enough seeders known, then not known, then too few; the resolutions wanted, in
    // their order (a weak one after a higher one with a very good picture); from four stars the codec preferred, then the better picture (under four:
    // the picture first) (but a sound wanted more, of three stars at least, before the resolution
    // and the picture); then as ranked but for the seeders (sound, picture to the tenth, range,
    // source…), then more seeders of the whole, fewer torrents; then as ranked
    let library = if let SeasonSearch::Done { group, .. } = hunt { group.clone() } else { None };
    let place = |o: &SeasonOption| ranked.iter().zip(&kinds).position(|(c, k)| same_group(&c.info.group.clone().unwrap_or_else(|| format!("={}", c.release.title)), &o.group) && *k == o.quality);
    // their pictures told apart as groups from the best: the best begins one, those at most a
    // twentieth of the ideal worse than it in it (1080p: 0.45 Mb/s), the first further begins the next (no fixed steps:
    // 4.49 and 4.51 Mb/s alike as 4.4 and 4.6 are; nor a chain of ones a little apart each
    // drifting far): within a group their seeders decide
    let value = |o: &SeasonOption| place(o).map_or(0.6, |i| ranked[i].picture_value(prefs.runtime));
    let groups = groups_from_best(&out.iter().map(value).collect::<Vec<_>>(), 0.05);
    let picture_group: std::collections::HashMap<(String, String), i64> = out.iter().zip(&groups).map(|(o, g)| ((o.group.clone(), o.quality.clone()), -(*g as i64))).collect();
    let key = |o: &SeasonOption| {
        let first = place(o).map(|i| &ranked[i]);
        let dead = o.seeders == Some(0);
        let ours = !dead && library.as_deref().is_some_and(|l| same_as_library(o, l));
        let enough = match o.seeders {
            Some(n) if n >= prefs.min_seeders => 0,
            None => 1,
            Some(_) => 2,
        };
        let quality = o.quality.split('|').next().unwrap_or("");
        let stars = o.picture.map_or(0, |p| p.stars()) as i64;
        // (the resolutions wanted first; a weak one of them, two stars or fewer, after a higher
        // one not wanted with four stars or more: scaled down it looks better)
        let wanted_list = if prefs.allowed.is_empty() { &prefs.qualities } else { &prefs.allowed };
        let wanted = wanted_list.iter().position(|q| q == quality);
        let rank = |q: &str| crate::release::QUALITIES.iter().position(|x| *x == q).unwrap_or(crate::release::QUALITIES.len());
        let best_wanted = wanted_list.iter().map(|q| rank(q)).min().unwrap_or(crate::release::QUALITIES.len());
        let higher = rank(quality) < best_wanted;
        let resolution = match (wanted, higher) {
            (Some(p), _) if stars >= 3 || o.picture.is_none() => (0, p),
            (None, true) if stars >= 4 => (1, rank(quality)),
            (Some(p), _) => (2, p),
            _ => (3, rank(quality)),
        };
        let codec = first.map_or(i64::MIN, |c| crate::release::codec_rank(&prefs.codecs, &c.info));
        // (the more stars in halves first; alike, the codec preferred: half a star better goes
        // before it)
        let half = o.half_stars.map_or(0, i64::from);
        let picture = (-half, -codec, -stars);
        // (a pack that may not be whole: as many episodes as its files, likely)
        let count = match o.short {
            Some((files, episodes)) if episodes > 0 => (o.count as i64 * files / episodes).max(1) as usize,
            _ => o.count,
        };
        // (then as its first release is ranked, all of that (the sound wanted, its picture to the
        // tenth, range, source…) but for its seeders; those of the whole instead (its weakest
        // torrent's, as told), then fewer torrents (a pack before an episode each))
        let group_of_picture = picture_group.get(&(o.group.clone(), o.quality.clone())).copied().unwrap_or(i64::MIN);
        let ranked_so = first.map(|c| crate::release::rank_but_seeders(c, language.as_deref(), prefs, group_of_picture));
        // (alike in stars and codec: the range and source wanted before a finer bit rate (81 or 89
        // % of the ideal hardly seen; HDR a TV cannot show, or a stream encoded again, are))
        let taste = first.map(|c| std::cmp::Reverse(crate::release::taste(c, prefs)));
        // (a sound wanted more, of three stars at least: before a better picture: dubbed ones are
        // few, one who wants them takes a fair picture for it)
        let sound = first.and_then(|c| c.info.sound_rank(&prefs.sounds, language.as_deref())).unwrap_or(usize::MAX);
        let sound_first = if stars >= 3 { sound } else { usize::MAX };
        (dead, !ours, std::cmp::Reverse(count), enough, sound_first, resolution, picture, taste, ranked_so, std::cmp::Reverse(o.seeders.unwrap_or(-1)), o.torrents, place(o).unwrap_or(usize::MAX))
    };
    out.sort_by_key(|o| key(o));
    (out, ranked)
}

/// What a release's name says besides what is read from it already: the show, the episode,
/// resolution, source, codec, the file's extension, a site's tag left out ("Tulsa King S04E10
/// 1080p WEB H264 CHS&ENG mkv": "CHS&ENG"). Tells apart releases without a group.
pub fn name_rest(name: &str) -> String {
    use std::sync::LazyLock;
    static EPISODE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bS\d{1,2}(?:[ ._-]?E\d{1,3}(?:[ ._-]*E?\d{1,3})*)?\b").unwrap());
    static KNOWN: LazyLock<regex::Regex> = LazyLock::new(|| {
        // (what a release is, its sound and picture and the service it came from: known otherwise;
        // its languages, subtitles and a repack kept, they tell releases apart)
        regex::Regex::new(r"(?i)\b(?:2160p|1440p|1080p|720p|576p|480p|4k|uhd|web[ ._-]?dl|webrip|web|bluray|blu[ ._-]?ray|bdrip|hdtv|dvdrip|[hx][ ._]?26[45]|hevc|avc|av1|xvid|10[ ._-]?bit|mkv|mp4|avi|eztvx?|ettv|rartv|tgx|primewire|e?ac3|aac(?:\d(?:\.\d)?)?|ddp?\+?(?:\d(?:\.\d)?)?|dts(?:-hd)?|truehd|atmos|opus|flac|\d\.\d|hdr(?:10(?:\+|plus)?)?|dv|dovi|sdr|hmax|max|amzn|nf|dsnp|atvp|hulu|pcok|pmtp|skyst|skysho)\b").unwrap()
    });
    static SPACES: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[ _]+").unwrap());
    // (what stands for no group at its end left out: "-Anonymous", "-NoTag")
    static NO_GROUP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)[-\s.](?:anonymous|nogroup|notag|nogrp|ngrp|unknown|uploader|mixed)(?:\.(?:mkv|mp4|avi))?\s*$").unwrap());
    let name = &*NO_GROUP.replace(name, "");
    let after = EPISODE.find(name).map_or(name, |m| &name[m.end()..]);
    // (dots as spaces, but in a number: "5.1")
    let chars: Vec<char> = after.chars().collect();
    let spaced: String = chars
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let in_number = c == '.' && i > 0 && chars[i - 1].is_ascii_digit() && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
            if c == '.' && !in_number { ' ' } else { c }
        })
        .collect();
    // known words cut out with one space beside them (the one after, at a bracket's start or
    // where none is before; else the one before): "[720p Ita" "[Ita", "Spa 720p]" "Spa]"
    let spaced = SPACES.replace_all(&spaced, " ").into_owned();
    let mut rest = String::new();
    let mut from = 0;
    let mut skip_space = false;
    for m in KNOWN.find_iter(&spaced) {
        let mut before = &spaced[from..m.start()];
        if skip_space {
            before = before.strip_prefix(' ').unwrap_or(before);
        }
        rest.push_str(before);
        let after = spaced[m.end()..].chars().next();
        let opened = rest.is_empty() || rest.ends_with(['[', '(']);
        skip_space = after == Some(' ') && (opened || !rest.ends_with(' '));
        if !skip_space && rest.ends_with(' ') {
            rest.pop();
        }
        from = m.end();
    }
    let tail = &spaced[from..];
    rest.push_str(if skip_space { tail.strip_prefix(' ').unwrap_or(tail) } else { tail });
    // (a Spanish source's episode number, "Cap.201": the episode's mark once more, nothing new)
    static CAP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bcap[ ._]?\d{3,4}\b").unwrap());
    let rest = CAP.replace_all(&rest, " ");
    // (a bracket closed whose opening one was before the episode's mark, cut with it: "][Cap")
    let mut open = 0usize;
    let rest: String = rest
        .chars()
        .filter(|&c| match c {
            '[' | '(' => {
                open += 1;
                true
            }
            ']' | ')' if open == 0 => false,
            ']' | ')' => {
                open -= 1;
                true
            }
            _ => true,
        })
        .collect();
    // (brackets left with nothing in them: "[1080p]", "()", those in them too: "[[Cap.201]]")
    static EMPTY: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\[\s*\]|\(\s*\)").unwrap());
    let mut rest = rest;
    while EMPTY.is_match(&rest) {
        rest = EMPTY.replace_all(&rest, " ").into_owned();
    }
    let rest = SPACES.replace_all(&rest, " ");
    rest.trim_matches(|c: char| c == ' ' || c == '-' || c == '.').to_string()
}

/// Whether a candidate (of the kind `its`, see `kinds`) is of an option (its group and kind).
fn same_option(c: &crate::release::Candidate, its: &str, group: &str, kind: &str) -> bool {
    match group.strip_prefix('=') {
        // a release without a group: those named as it is but for the episode ("1923 [HDTV
        // 720p][S02E05][[Cap.205]]", "…[S02E06][[Cap.206]]": one uploader's, one after the other)
        Some(title) => c.info.group.is_none() && its == kind && no_group_stem(&c.release.title) == no_group_stem(title),
        None => its == kind && c.info.group.as_deref().is_some_and(|g| g.eq_ignore_ascii_case(group)),
    }
}

/// Each candidate's kind (`kind_of`), one group's releases of one kind told apart further by
/// their bit rates where those are sure: an episode alone (not a pack: how many episodes it
/// holds may not be known), its size and that episode's length known (TVmaze's, not the show's
/// usual one: a long finale). One more than 1.5 times another's: another encoding, another
/// option ("…|~1"); a rate not sure: of the first one of its kind. Computed once for all who
/// tell options by it (their releases the same ones everywhere).
fn kinds(ranked: &[crate::release::Candidate], missing: &[MissingEpisode]) -> Vec<String> {
    let rate = |c: &crate::release::Candidate| -> Option<f64> {
        if c.info.is_season_pack() || c.info.episodes.len() != 1 || c.release.size <= 0 {
            return None;
        }
        let minutes = missing.iter().find(|m| m.episode == c.info.episodes[0])?.runtime? as f64;
        (minutes > 0.0).then(|| c.release.size as f64 * 8.0 / (minutes * 60.0))
    };
    // (the rates each group and kind's options began with, in the ranking's order)
    let mut anchors: std::collections::HashMap<(String, String), Vec<f64>> = std::collections::HashMap::new();
    ranked
        .iter()
        .map(|c| {
            let base = kind_of(c);
            let group = match &c.info.group {
                Some(g) => g.to_lowercase(),
                None => format!("={}", no_group_stem(&c.release.title)),
            };
            let Some(r) = rate(c) else { return base };
            let list = anchors.entry((group, base.clone())).or_default();
            let at = match list.iter().position(|a| r.max(*a) <= 1.5 * r.min(*a)) {
                Some(i) => i,
                None => {
                    list.push(r);
                    list.len() - 1
                }
            };
            if at == 0 { base } else { format!("{base}|~{at}") }
        })
        .collect()
}

/// Values told apart as groups from the best: the highest begins the first (0), those at most
/// `within` under it in it, the first further begins the next, and so on (each value's group).
fn groups_from_best(values: &[f64], within: f64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|a, b| values[*b].total_cmp(&values[*a]));
    let mut out = vec![0; values.len()];
    let (mut anchor, mut at) = (None::<f64>, 0);
    for i in order {
        match anchor {
            Some(a) if a - values[i] <= within + 1e-9 => {}
            Some(_) => {
                at += 1;
                anchor = Some(values[i]);
            }
            None => anchor = Some(values[i]),
        }
        out[i] = at;
    }
    out
}

/// What an option without a group says besides what it is, to tell it apart: of one torrent, the
/// rest of its name (`name_rest`); of several, only the words of what a release is or where it
/// came from after the episode's mark ("PrimeWire"): the first one's episode title is not theirs.
pub fn option_rest(o: &SeasonOption) -> Option<String> {
    let title = o.group.strip_prefix('=')?;
    if o.torrents <= 1 {
        return Some(name_rest(title));
    }
    use std::sync::LazyLock;
    static MARK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bS\d{1,2}[ ._-]?E\d{1,3}(?:[ ._-]*-?E?\d{1,3})*\b|\b\d{1,2}x\d{1,3}\b").unwrap());
    let (before, after) = MARK.find(title).map_or((title, ""), |m| (&title[..m.start()], &title[m.end()..]));
    // (what it is, said in its description already: only where it came from and its languages)
    let said = |w: &str| o.desc.split(' ').any(|d| d.eq_ignore_ascii_case(w));
    let rest = after.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && crate::release::release_word(w) && !said(w)).collect::<Vec<_>>().join(" ");
    // (nothing of that, nor a description: what they all begin with, "1923 (2022)", not the first
    // one's whole name)
    if rest.is_empty() && o.desc.is_empty() {
        return Some(before.trim_matches(|c: char| c == ' ' || c == '-' || c == '.' || c == '_').to_string());
    }
    Some(rest)
}

/// Whether two options' groups are one: by name (case aside); without a group (`=` and a
/// release's name), their names but for the episode.
fn same_group(a: &str, b: &str) -> bool {
    match (a.strip_prefix('='), b.strip_prefix('=')) {
        (Some(x), Some(y)) => no_group_stem(x) == no_group_stem(y),
        (None, None) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

/// A release's name without what says its episode ("S02E05", "2x05", "E05", "Cap.205") and its
/// episode's title: the words before its mark, and after it those of what a release is or where
/// it came from ("720p", "HDTV", "PrimeWire"), small letters. Releases without a group named so
/// are one uploader's ("1923 (2022) S02E04- Journey the Rivers of Iron - PrimeWire", "…S02E05-
/// Only Gunshots to Guide Us - PrimeWire").
fn no_group_stem(title: &str) -> String {
    use std::sync::LazyLock;
    static MARK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bS\d{1,2}[ ._-]?E\d{1,3}(?:[ ._-]*-?E?\d{1,3})*\b|\b\d{1,2}x\d{1,3}\b|\bE\d{1,3}\b|\bcap[ ._]?\d{3,4}\b|\bep(?:isode)?[ ._]?\d{1,3}\b").unwrap());
    let words = |s: &str| s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let (before, after) = match MARK.find(title) {
        Some(m) => (&title[..m.start()], &title[m.end()..]),
        None => (title, ""),
    };
    let after = MARK.replace_all(after, " ");
    let mut stem = words(before);
    stem.extend(words(&after).into_iter().filter(|w| crate::release::release_word(w)));
    stem.join(" ").to_lowercase()
}

/// A candidate's quality, source, codec, picture and sound ("1080p|WEB-DL|H.264||multi"): with its
/// group, an option (one group's releases of other sound another option: a season of one option
/// does not mix dubbed episodes with the original ones).
pub fn kind_of(c: &crate::release::Candidate) -> String {
    format!("{}|{}|{}|{}|{}", c.info.quality.unwrap_or(""), c.info.source.unwrap_or(""), c.info.codec.unwrap_or(""), c.info.picture_kind().unwrap_or(""), sound_of(&c.info))
}

/// What its name (or its header, read before) says of its sound: "multi", "dub:czech",
/// "italian"; nothing said: "" (the original).
fn sound_of(i: &crate::release::Info) -> String {
    if i.multi {
        return "multi".into();
    }
    let langs = i.languages.join("+");
    if i.dubbed { format!("dub:{langs}") } else { langs }
}

/// Its sound as an option's description says it: "MULTi", "CZ dabing", "ITA"; the original: none.
fn sound_label(i: &crate::release::Info) -> Option<String> {
    if i.multi {
        return Some("MULTi".into());
    }
    let short = |l: &str| match l {
        "czech" => "CZ".to_string(),
        "slovak" => "SK".to_string(),
        l => l.chars().take(3).collect::<String>().to_uppercase(),
    };
    let langs = i.languages.iter().map(|l| short(l)).collect::<Vec<_>>().join(" ");
    match (i.dubbed, langs.is_empty()) {
        (true, true) => Some("dabing".into()),
        (true, false) => Some(format!("{langs} dabing")),
        (false, true) => None,
        (false, false) => Some(langs),
    }
}

/// Whether a candidate has an episode of the season looked for: a pack all of them, unless its
/// files read say which.
pub fn option_has(c: &crate::release::Candidate, episode: u32) -> bool {
    if c.info.is_season_pack() {
        return c.release.holds.as_ref().filter(|h| !h.is_empty()).is_none_or(|h| h.contains(&(c.season, episode)));
    }
    c.info.episodes.contains(&episode)
}

/// The option taken for a season: chosen by hand, else what the choice took (its group and
/// quality), else the first.
pub fn season_option(_hunt: &SeasonSearch, options: &[SeasonOption], picked: Option<&(String, String)>) -> Option<SeasonOption> {
    if let Some((g, q)) = picked
        && let Some(o) = options.iter().find(|o| o.group == *g && o.quality == *q)
    {
        return Some(o.clone());
    }
    // (the first offered: the options' order is the choice)
    options.first().cloned()
}

/// What an option gives the season's missing episodes: (episode, its release), the best of each.
pub fn option_releases(hunt: &SeasonSearch, ranked: &[crate::release::Candidate], option: &SeasonOption) -> Vec<(u32, crate::release::Candidate)> {
    let SeasonSearch::Done { missing, .. } = hunt else { return Vec::new() };
    let kinds = kinds(ranked, missing);
    missing
        .iter()
        .filter_map(|m| ranked.iter().zip(&kinds).find(|(c, k)| same_option(c, k, &option.group, &option.quality) && option_has(c, m.episode)).map(|(c, _)| (m.episode, c.clone())))
        .collect()
}


/// Looks for the missing episodes of `seasons` of `show` (those aired that `present` lacks),
/// each season's releases through Prowlarr and what to take of them; told season by season.
#[allow(clippy::too_many_arguments)]
pub fn search_seasons(
    client: &crate::tvmaze::Client,
    show: &crate::tvmaze::Show,
    seasons: &[u32],
    present: &HashMap<u32, Vec<u32>>,
    groups: &HashMap<u32, String>,
    prowlarr: Option<&crate::prowlarr::Prowlarr>,
    prefs: &crate::release::Prefs,
    tell: &dyn Fn(u32, SeasonSearch),
) {
        let episodes = match client.episodes(show.id) {
            Ok(e) => e,
            Err(e) => {
                for &s in seasons {
                    tell(s, SeasonSearch::Failed(format!("TVmaze: {e:#}")));
                }
                return;
            }
        };
        let mut sources: Option<Result<usize, String>> = None;
        // (its other names: asked of TVmaze once, when a season is searched)
        let mut names_asked: Option<Vec<String>> = None;
        // (its episodes aired: how many a season, a pack, has)
        let aired: Vec<(u32, String)> = episodes.iter().filter(|e| e.aired()).filter_map(|e| Some((e.season, e.airdate.clone()?))).collect();
        for &season in seasons {
            let have = present.get(&season).cloned().unwrap_or_default();
            // (the year the season ended: a release that says a later one is another show)
            let last_year: Option<i32> = episodes.iter().filter(|e| e.season == season).filter_map(|e| e.airdate.as_deref()?.get(..4)?.parse().ok()).max();
            let missing: Vec<MissingEpisode> = episodes
                .iter()
                .filter(|e| e.season == season && e.aired())
                // (an episode without its length: the show's usual one)
                .filter_map(|e| Some(MissingEpisode { episode: e.number?, title: e.name.clone(), runtime: e.runtime.or(show.average_runtime).map(|m| played(show, m)) }))
                .filter(|m| !have.contains(&m.episode))
                .collect();
            if missing.is_empty() {
                tell(season, SeasonSearch::Complete);
                continue;
            }
            let Some(p) = &prowlarr else {
                tell(
                    season,
                    SeasonSearch::Failed(
                        "Prowlarr was not found. Install it (prowlarr.com) and add sources in it, or give its address in Settings (Torrents)."
                        .into(),
                    ),
                );
                continue;
            };
            // its sources: none set up, nothing can be found (said once, the first season)
            match sources.get_or_insert_with(|| p.indexers().map(|i| i.len()).map_err(|e| format!("{e:#}"))) {
                Ok(0) => {
                    tell(season, SeasonSearch::Failed("Prowlarr has no sources (Indexers) on: add them in its window.".into()));
                    continue;
                }
                Err(e) => {
                    tell(season, SeasonSearch::Failed(e.clone()));
                    continue;
                }
                Ok(_) => {}
            }
            let numbers: Vec<u32> = missing.iter().map(|m| m.episode).collect();
            let w = crate::prowlarr::Wanted {
                show: &show.name,
                imdb: show.externals.imdb.as_deref(),
                tvdb: show.externals.thetvdb,
                tvmaze: Some(show.id),
                season,
                episode: (numbers.len() == 1).then(|| numbers[0]),
            };
            let names = names_asked.get_or_insert_with(|| client.akas(show.id)).clone();
            set_phase((show.id, season), Some("searching"));
            let searched = p.find_episode(&w);
            set_phase((show.id, season), None);
            match searched {
                Ok(found) => {
                    // (the season's episode titles: cut out of names before a known group is looked for)
                    let mut titled = prefs.clone();
                    titled.titles = missing.iter().map(|m| m.title.clone()).filter(|t| !t.trim().is_empty()).collect();
                    titled.runtime = usual_runtime(&missing);
                    titled.names = names.clone();
                    titled.year = show.year();
                    titled.last_year = last_year;
                    titled.aired = aired.clone();
                    let prefs = &titled;
                    // in the log: what the sources gave, and why each is left out (any quality)
                    let loose = crate::release::any_quality(prefs);
                    crate::log(&format!("hunt {} S{season:02}: {} found", show.name, found.len()));
                    for r in &found {
                        let why = crate::release::why_not(r, &show.name, show.language.as_deref(), season, &numbers, &loose).unwrap_or_else(|| "candidate".into());
                        crate::log(&format!("  {} [{} MB, {} seeders, hash {:?}] {why}", r.title, r.size / 1_000_000, r.seeders.unwrap_or(-1), r.info_hash));
                    }
                    // the best of them asked who shares them now (their trackers: seconds; the
                    // rest, DHT's peers, in the background)
                    // (the best options, each of their releases in the episodes' order: of them the twenty best
                    // with any to ask about asked)
                    let looked = SeasonSearch::Done {
                        missing: missing.clone(),
                        found: found.clone(),
                        choice: crate::release::Choice::Incomplete { have: Vec::new() },
                        show: show.name.clone(),
                        language: show.language.clone(),
                        names: names.clone(),
                        year: show.year(),
                        last_year,
                        aired: aired.clone(),
                        group: groups.get(&season).cloned(),
                    };
                    let (options, ranked) = season_options(&looked, season, prefs);
                    let taken: Vec<Vec<crate::release::Candidate>> = options.iter().take(40).map(|o| option_releases(&looked, &ranked, o).into_iter().map(|(_, c)| c).collect()).collect();
                    // (of a pack that may not be whole, its files read too: which episodes it holds)
                    let mut inside: Vec<crate::prowlarr::Release> = Vec::new();
                    for c in taken.iter().flatten().filter(|c| c.short.is_some()) {
                        if !inside.iter().any(|r| r.title == c.release.title && r.size == c.release.size) {
                            inside.push(c.release.clone());
                        }
                    }
                    let ask: Vec<Vec<crate::prowlarr::Release>> = taken.into_iter().map(|o| o.into_iter().map(|c| c.release).collect()).collect();
                    set_phase((show.id, season), Some("checking"));
                    crate::swarm::ask_options(ask, inside, std::time::Duration::from_secs(10));
                    set_phase((show.id, season), None);
                    let found_now = crate::swarm::apply(&found);
                    let mut choice = crate::release::choose(&found_now, &show.name, show.language.as_deref(), season, &numbers, prefs, groups.get(&season).map(String::as_str));
                    // nothing whole in an allowed quality: the best there is (said as a doubt)
                    if matches!(choice, crate::release::Choice::Incomplete { .. }) {
                        let any = crate::release::choose(&found_now, &show.name, show.language.as_deref(), season, &numbers, &crate::release::any_quality(prefs), groups.get(&season).map(String::as_str));
                        if matches!(any, crate::release::Choice::Picked { .. }) {
                            choice = any;
                        }
                    }
                    tell(season, SeasonSearch::Done { missing, found, choice, show: show.name.clone(), language: show.language.clone(), names: names.clone(), year: show.year(), last_year, aired: aired.clone(), group: groups.get(&season).cloned() });
                }
                Err(e) => tell(season, SeasonSearch::Failed(format!("{e:#}"))),
            }
        }
}

/// What a season's search does now (show's TVmaze id, season): "searching" (the sources asked),
/// "checking" (who shares its releases); none: done.
static PHASES: std::sync::Mutex<Option<HashMap<(u64, u32), &'static str>>> = std::sync::Mutex::new(None);
static PHASE_HOOK: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Told each time a season's search goes on to another step.
pub fn on_phase(hook: fn()) {
    let _ = PHASE_HOOK.set(hook);
}

fn set_phase(key: (u64, u32), phase: Option<&'static str>) {
    {
        let mut p = PHASES.lock().unwrap();
        let m = p.get_or_insert_with(HashMap::new);
        match phase {
            Some(ph) => m.insert(key, ph),
            None => m.remove(&key),
        };
    }
    if let Some(h) = PHASE_HOOK.get() {
        h();
    }
}

/// What a season's search does now (None: nothing, or done).
pub fn phase(show: u64, season: u32) -> Option<&'static str> {
    PHASES.lock().unwrap().as_ref()?.get(&(show, season)).copied()
}

/// Every season being searched, and what its search does now.
pub fn phases() -> Vec<((u64, u32), &'static str)> {
    PHASES.lock().unwrap().as_ref().map(|m| m.iter().map(|(k, v)| (*k, *v)).collect()).unwrap_or_default()
}

/// An episode the library lacks (aired, by TVmaze): its number and title.
#[derive(Clone, Debug, serde::Serialize)]
pub struct MissingEpisode {
    pub episode: u32,
    pub title: String,
    /// Minutes (TVmaze; None: not known)
    pub runtime: Option<u32>,
}

/// How long an episode plays (minutes): a TV channel's shows say their slot (60 for about 42
/// played with adverts, 52 without them): a whole slot (30, 60, 90 minutes) of a channel's show
/// counted as 4/5 of it (48 of 60), between the two. (A streaming service's say what plays.)
pub fn played(show: &crate::tvmaze::Show, minutes: u32) -> u32 {
    if show.network.is_some() && show.web_channel.is_none() && minutes >= 30 && minutes.is_multiple_of(30) {
        minutes * 4 / 5
    } else {
        minutes
    }
}

/// The episodes' usual length (minutes): what most of them run.
pub fn usual_runtime(missing: &[MissingEpisode]) -> Option<u32> {
    let mut r: Vec<u32> = missing.iter().filter_map(|m| m.runtime).filter(|m| *m > 0).collect();
    r.sort_unstable();
    r.get(r.len() / 2).copied()
}


/// Looking for a season's missing episodes (key: the show's TVmaze id and the season).
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum SeasonSearch {
    Searching,
    /// Done: the missing episodes, all releases found, what is chosen of them
    /// Done: the missing episodes, all releases found, what is chosen of them; the show's
    /// name and language (to rank them again)
    Done {
        missing: Vec<MissingEpisode>,
        found: Vec<crate::prowlarr::Release>,
        choice: crate::release::Choice,
        show: String,
        language: Option<String>,
        /// The show's other names (TVmaze's) and the year it began: to know its releases by
        names: Vec<String>,
        year: Option<i32>,
        last_year: Option<i32>,
        /// The show's episodes aired: (season, airdate)
        aired: Vec<(u32, String)>,
        /// The group the season's episodes in the library came from (its options first)
        group: Option<String>,
    },
    /// Nothing missing
    Complete,
    Failed(String),
}



/// The release group the season's episodes in the library came from (their first names, as
/// released): the one most of them have. None: not known.
pub fn library_group(library: &crate::plan::Library, show: &crate::tvmaze::Show, season: u32, rules: &crate::parse::Rules, windows_compatible: bool) -> Option<String> {
    let dir = crate::plan::library_dir(library, show, season, rules, windows_compatible)?;
    let mut names = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = e.path();
        let video = p.extension().is_some_and(|x| ["mkv", "mp4", "avi", "m4v", "ts", "mov", "wmv", "webm", "mpg"].contains(&x.to_string_lossy().to_lowercase().as_str()));
        if video {
            names.push(crate::origins::original(&p).unwrap_or_else(|| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        }
    }
    library_release(&names)
}

/// The release most of these names (episodes' first names) are of: its group and resolution,
/// as "group@1080p" (the resolution not said: "group"). None: no group read.
pub fn library_release(names: &[String]) -> Option<String> {
    let mut count: HashMap<String, usize> = HashMap::new();
    for name in names {
        let info = crate::release::read(name);
        if let Some(g) = info.group {
            let key = match info.quality.filter(|q| *q != "?") {
                Some(q) => format!("{}@{q}", g.to_lowercase()),
                None => g.to_lowercase(),
            };
            *count.entry(key).or_default() += 1;
        }
    }
    count.into_iter().max_by_key(|(_, n)| *n).map(|(g, _)| g)
}

/// A library's release ("group@1080p", see `library_release`): its group and resolution.
pub fn library_parts(library: &str) -> (&str, Option<&str>) {
    match library.split_once('@') {
        Some((g, q)) => (g, Some(q)),
        None => (library, None),
    }
}

/// Whether an option is the release the library's episodes are of: its group, in their
/// resolution (when said).
pub fn same_as_library(option: &SeasonOption, library: &str) -> bool {
    let (group, quality) = library_parts(library);
    option.group.eq_ignore_ascii_case(group) && quality.is_none_or(|q| option.quality.split('|').next() == Some(q))
}

/// The episodes of a season had in the library (its season folder's videos, by their names;
/// one still downloading, played already, not).
pub fn library_had(library: &crate::plan::Library, show: &crate::tvmaze::Show, season: u32, rules: &crate::parse::Rules, windows_compatible: bool) -> Vec<u32> {
    let Some(dir) = crate::plan::library_dir(library, show, season, rules, windows_compatible) else { return Vec::new() };
    let mut had = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = e.path();
        let video = p.extension().is_some_and(|x| ["mkv", "mp4", "avi", "m4v", "ts", "mov", "wmv", "webm", "mpg"].contains(&x.to_string_lossy().to_lowercase().as_str()));
        if !video || crate::download::playable_kept(&p) {
            continue;
        }
        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(ep) = rules.parse_episode(&stem, Some(season), Some(&show.name))
            && ep.season.is_none_or(|s| s == season)
        {
            had.extend(ep.episodes);
        }
    }
    had.sort_unstable();
    had.dedup();
    had
}

#[cfg(test)]
mod name_rest_tests {
    use super::name_rest;
    #[test]
    fn what_is_left() {
        assert_eq!(name_rest("Tulsa King S04E10 1080p CHS&ENG"), "CHS&ENG");
        // (the bracket the mark was in closed after it; a Spanish source's episode number)
        assert_eq!(name_rest("1923 [HDTV][S02E01][[Cap.201]]"), "");
        // (a site's name at the end, no group: left out)
        assert_eq!(name_rest("1923 (2022) S02E05- Only Gunshots to Guide Us - PrimeWire"), "Only Gunshots to Guide Us");
        // (one uploader's releases without a group: one name but for the episode)
        assert_eq!(super::no_group_stem("1923 [HDTV 720p][S02E05][[Cap.205]]"), super::no_group_stem("1923 [HDTV 720p][S02E06][[Cap.206]]"));
        assert_ne!(super::no_group_stem("1923 [HDTV 720p][S02E05][[Cap.205]]"), super::no_group_stem("1923 [HDTV][S02E05][[Cap.205]]"));
        // (the episode's title left out)
        assert_eq!(super::no_group_stem("1923 (2022) S02E04- Journey the Rivers of Iron - PrimeWire"), super::no_group_stem("1923 (2022) S02E05- Only Gunshots to Guide Us - PrimeWire"));
        assert_eq!(name_rest("1923 [HDTV 720p][S02E05][[Cap.205]] Spa"), "Spa");
        assert_eq!(name_rest("Tulsa King S04e10 Final Vostfr Web H264"), "Final Vostfr");
        assert_eq!(name_rest("Tulsa King S04E10 WEB-DL 1080p x264 DUAL 5.1"), "DUAL");
        assert_eq!(name_rest("Tulsa King S04E01 - E10"), "");
        assert_eq!(name_rest("Gomorrah.S05E03.SUBFRENCH.1080p.WEB.DD5.1.H.264-Anonymous"), "SUBFRENCH");
        assert_eq!(name_rest("Gomorrah.S05E03.REPACK.SUBFRENCH.1080p.HMAX.WEB-DL.DD5.1.H.264-Anonymous"), "REPACK SUBFRENCH");
        assert_eq!(name_rest("Gomorra S05e03-04 [720p Ita 5 1 Sub Eng Spa][MirCrewRelease] byMe7alh"), "[Ita 5 1 Sub Eng Spa][MirCrewRelease] byMe7alh");
        assert_eq!(name_rest("Show S01 (1080p WEB-DL) [ x265 ]"), "");
        // (a space on both sides of the word: one of them kept)
        assert_eq!(name_rest("Show S01 Ita 1080p WEB Final [Eng 720p] (x264 Spa)"), "Ita Final [Eng] (Spa)");
    }
}


#[cfg(test)]
mod kinds_tests {
    use super::{MissingEpisode, kinds};
    use crate::prowlarr::Release;
    use crate::release::Candidate;

    fn cand(title: &str, mb: i64) -> Candidate {
        let release = Release { title: title.into(), size: mb * 1_000_000, ..Default::default() };
        Candidate { per_episode: release.size, info: crate::release::read(title), release, season: 1, short: None }
    }

    #[test]
    fn bit_rates_tell_encodings_apart() {
        let missing: Vec<MissingEpisode> = (1..=3).map(|e| MissingEpisode { episode: e, title: String::new(), runtime: Some(if e == 3 { 90 } else { 45 }) }).collect();
        let ranked = vec![
            cand("Show S01E01 1080p WEB-DL H.264-GRP", 3000),
            // (an episode twice as long, twice as big: the same encoding)
            cand("Show S01E03 1080p WEB-DL H.264-GRP", 6000),
            // (a third of the rate: another one)
            cand("Show S01E02 1080p WEB-DL H.264-GRP", 1000),
            // (a pack: not sure, of the first)
            cand("Show S01 1080p WEB-DL H.264-GRP", 9000),
        ];
        let k = kinds(&ranked, &missing);
        assert_eq!(k[0], k[1]);
        assert_ne!(k[0], k[2]);
        assert_eq!(k[0], k[3]);
    }
}

#[cfg(test)]
mod option_rest_tests {
    #[test]
    fn several_torrents_say_only_where_from() {
        let mut o = super::SeasonOption { group: "=1923 (2022) S02E05- Only Gunshots to Guide Us - PrimeWire".into(), torrents: 2, ..Default::default() };
        assert_eq!(super::option_rest(&o).as_deref(), Some("PrimeWire"));
        o.torrents = 1;
        assert_eq!(super::option_rest(&o).as_deref(), Some("Only Gunshots to Guide Us"));
        // (no site nor description: what they begin with)
        let o = super::SeasonOption { group: "=1923 (2022) S02E05- Only Gunshots to Guide Us".into(), torrents: 2, ..Default::default() };
        assert_eq!(super::option_rest(&o).as_deref(), Some("1923 (2022)"));
    }
}

#[cfg(test)]
mod picture_groups_tests {
    #[test]
    fn groups_from_the_best() {
        // (4.4 and 4.6 Mb/s over 9 alike, as 4.49 and 4.51)
        assert_eq!(super::groups_from_best(&[0.49, 0.51], 0.1), vec![0, 0]);
        // (a little apart each, no chain: 0.9 and 0.78 not alike)
        assert_eq!(super::groups_from_best(&[0.9, 0.86, 0.82, 0.78], 0.05), vec![0, 0, 1, 1]);
    }
}
