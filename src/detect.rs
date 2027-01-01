//! Which TVmaze show does a folder belong to?
//!
//! Order: TVmaze id in the folder name → exact name (+ year) match →
//! episode titles of files already in the folder → ask the user.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::naming::{is_placeholder, norm};
use crate::parse::{EpisodeRef, ShowHint};
use crate::tvmaze::{Client, Episode, Show};
use anyhow::Result;

/// A file already in the folder, used as evidence (e.g. "01 - Lazarus, Come Forth!").
pub struct Sibling {
    pub season: Option<u32>,
    pub episode: EpisodeRef,
    /// normalized file name without extension
    pub stem_norm: String,
}

#[allow(clippy::large_enum_variant)]
pub enum Detection {
    Found {
        show: Show,
        episodes: Option<Vec<Episode>>,
        reason: String,
    },
    Ambiguous(Vec<Show>),
    NotFound,
}

const MAX_CANDIDATES: usize = 5;

/// `identify`: the IMDb id of the show the folder's files are, by their content (OpenSubtitles:
/// subtitles uploaded for exactly such a file); asked only when the name leaves several shows.
pub fn detect(client: &Client, hint: &ShowHint, siblings: &[Sibling], identify: &dyn Fn() -> Option<String>) -> Result<Detection> {
    if let Some(id) = hint.tvmaze_id {
        return Ok(Detection::Found {
            show: client.show(id)?,
            episodes: None,
            reason: "TVmaze id in folder name".into(),
        });
    }

    let mut shows = client.search(&hint.name)?;
    // Folder names cannot contain ':' – "Castlevania - Nocturne" is "Castlevania: Nocturne";
    // "Song of the Samurai (Chiruran - Shinsengumi Requiem)" has an alternative name in brackets.
    for alt in alternative_names(&hint.name) {
        if !shows.is_empty() {
            break;
        }
        shows = client.search(&alt)?;
    }
    if shows.is_empty() {
        // "Supacell - Supergen": the name without its last part, then without the one before;
        // taken only when a show is named exactly so (one: that one, several: the user picks)
        for short in shorter_names(&hint.name) {
            let exact: Vec<Show> = client.search(&short)?.into_iter().filter(|s| norm(&s.name) == norm(&short)).collect();
            if exact.is_empty() {
                continue;
            }
            let same_year: Vec<&Show> = exact.iter().filter(|s| hint.year.is_some() && s.year() == hint.year).collect();
            if let [one] = same_year.as_slice() {
                return Ok(found((*one).clone(), "exact shorter name and year"));
            }
            if let [one] = exact.as_slice() {
                return Ok(found(one.clone(), "exact shorter name"));
            }
            if let Some(show) = by_file(&exact, identify) {
                return Ok(show);
            }
            return Ok(Detection::Ambiguous(exact.into_iter().take(MAX_CANDIDATES).collect()));
        }
        return Ok(Detection::NotFound);
    }

    let targets: Vec<String> =
        std::iter::once(hint.name.clone()).chain(alternative_names(&hint.name)).map(|n| norm(&n)).collect();
    let exact: Vec<Show> = shows.iter().filter(|s| targets.contains(&norm(&s.name))).cloned().collect();

    if let Some(year) = hint.year {
        let same_year: Vec<&Show> = exact.iter().filter(|s| s.year() == Some(year)).collect();
        if let [one] = same_year.as_slice() {
            return Ok(found((*one).clone(), "exact name and year"));
        }
    }
    if let [one] = exact.as_slice() {
        return Ok(found(one.clone(), "exact name"));
    }

    // Several (or no) exact matches: look at episodes already in the folder.
    let all = shows.clone();
    let pool: Vec<Show> = if exact.is_empty() { shows } else { exact };
    let pool: Vec<Show> = pool.into_iter().take(MAX_CANDIDATES).collect();

    if siblings.iter().any(|s| !s.stem_norm.is_empty()) {
        let mut scored = Vec::new();
        for show in &pool {
            let episodes = client.episodes(show.id)?;
            let score = sibling_score(&episodes, siblings);
            scored.push((score, show.clone(), episodes));
        }
        scored.sort_by_key(|s| std::cmp::Reverse(s.0));
        if let [(best, _, _), rest @ ..] = scored.as_slice() {
            let second = rest.first().map_or(0, |r| r.0);
            if *best > 0 && *best > second {
                let (score, show, episodes) = scored.swap_remove(0);
                return Ok(Detection::Found {
                    show,
                    episodes: Some(episodes),
                    reason: format!("{score} episode title(s) in the folder match"),
                });
            }
        }
    }

    // Still several: the files themselves (only one of those found by the name is taken)
    if let Some(show) = by_file(&all, identify) {
        return Ok(show);
    }
    Ok(Detection::Ambiguous(pool))
}

/// The one of `shows` the files are by their content (see `detect`).
fn by_file(shows: &[Show], identify: &dyn Fn() -> Option<String>) -> Option<Detection> {
    let imdb = identify()?;
    let show = shows.iter().find(|s| s.externals.imdb.as_deref() == Some(imdb.as_str()))?;
    Some(found(show.clone(), "subtitles uploaded for exactly these files (OpenSubtitles)"))
}

/// The name cut at its last separator (" - ", "–", "_", ".", "("), then again: at most two.
fn shorter_names(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = name.trim().to_string();
    for _ in 0..2 {
        let cut = [" - ", "–", "_", ".", "("].iter().filter_map(|s| rest.rfind(s)).max();
        let Some(at) = cut else { break };
        rest = rest[..at].trim_end_matches([' ', '-', '–', '_', '.']).trim().to_string();
        if rest.is_empty() {
            break;
        }
        out.push(rest.clone());
    }
    out
}

fn alternative_names(name: &str) -> Vec<String> {
    let mut alts = vec![norm(name)];
    if let (Some(open), Some(close)) = (name.find('('), name.rfind(')'))
        && open < close
    {
        alts.push(name[..open].trim().to_string());
        alts.push(name[open + 1..close].trim().to_string());
    }
    alts.retain(|a| !a.is_empty() && a.to_lowercase() != name.to_lowercase());
    alts
}

fn found(show: Show, reason: &str) -> Detection {
    Detection::Found { show, episodes: None, reason: reason.into() }
}

/// How many files in the folder contain the title of the episode they are numbered as.
pub fn sibling_score(episodes: &[Episode], siblings: &[Sibling]) -> usize {
    siblings
        .iter()
        .filter(|sib| {
            let Some(season) = sib.season.or(sib.episode.season) else { return false };
            let Some(&number) = sib.episode.episodes.first() else { return false };
            let Some(ep) = episodes.iter().find(|e| e.season == season && e.number == Some(number))
            else {
                return false;
            };
            let title = norm(&ep.name);
            !is_placeholder(&ep.name)
                && title.len() >= 3
                && format!(" {} ", sib.stem_norm).contains(&format!(" {title} "))
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorter_names_cut_at_separators() {
        assert_eq!(shorter_names("Supacell - Supergen"), vec!["Supacell"]);
        assert_eq!(shorter_names("A.B_C - D"), vec!["A.B_C", "A.B"]);
        assert_eq!(shorter_names("Show (Extra)"), vec!["Show"]);
        assert!(shorter_names("Supacell").is_empty());
    }
    use crate::parse::default_rules;

    fn ep(season: u32, number: u32, name: &str) -> Episode {
        Episode { season, number: Some(number), name: name.into(), airdate: None, airstamp: None, runtime: None }
    }

    fn sib(stem: &str) -> Sibling {
        Sibling { season: Some(1), episode: default_rules().parse_episode(stem, Some(1), None).unwrap(), stem_norm: norm(stem) }
    }

    #[test]
    fn siblings_identify_show() {
        let nocturne = [ep(1, 1, "Lazarus, Come Forth!"), ep(1, 5, "Solitude")];
        let other = [ep(1, 1, "Pilot"), ep(1, 5, "Blood")];
        let files = [
            sib("01 - Lazarus, Come Forth!"),
            sib("Nocturne S01E05 Solitude 1080p ATVP WEB-DL"),
            sib("nocturne.2026.s01e08.1080p"),
        ];
        assert_eq!(sibling_score(&nocturne, &files), 2);
        assert_eq!(sibling_score(&other, &files), 0);
    }

    #[test]
    fn title_must_match_episode_number() {
        let show = [ep(1, 1, "Solitude"), ep(1, 5, "Other")];
        assert_eq!(sibling_score(&show, &[sib("05 - Solitude")]), 0);
    }
}
