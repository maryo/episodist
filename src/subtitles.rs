//! Finding subtitles for an episode and picking the ones that fit the video best: by the release
//! they were made for (its name against the video's), then, with the video's own subtitles to
//! compare with, by how well their timing fits.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::sync::{Fit, Reference, Subtitles, align};
use crate::titulky::{Entry, File, Language, Titulky};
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
    // the group: the last word after "-" ("…h264-CAKES")
    let group = |name: &str| name.rsplit_once('-').map(|(_, g)| g.split('.').next().unwrap_or(g).to_lowercase());
    let mut score = 0;
    if let (Some(a), Some(b)) = (group(release), group(video))
        && a == b
    {
        score += 10;
    }
    const KEY: &[&str] = &["2160p", "1080p", "720p", "480p", "web", "webdl", "webrip", "bluray", "bdrip", "hdtv", "dl", "x264", "x265", "h264", "h265", "hevc", "hdr", "dv", "atvp", "nf", "amzn", "dsnp", "hmax"];
    for w in &r {
        if v.contains(w) {
            score += if KEY.contains(&w.as_str()) { 2 } else { 1 };
        }
    }
    score
}

/// One downloaded candidate and how it fits.
pub struct Tried {
    pub entry: Entry,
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

/// The episode's subtitles in `language` on the site, best first (by release, approved first).
pub fn candidates(entries: &[Entry], episode: u32, language: Language, video_name: &str) -> Vec<Entry> {
    let mut list: Vec<Entry> = entries.iter().filter(|e| e.episode == episode && e.language == language).cloned().collect();
    list.sort_by_key(|e| std::cmp::Reverse((release_score(&e.release, video_name), e.approved)));
    list
}

/// Subtitles made for `release` first (the one that fitted another episode of the season: a
/// season is mostly one release).
pub fn prefer(list: &mut [Entry], release: &str) {
    if !release.is_empty() {
        list.sort_by_key(|e| !e.release.eq_ignore_ascii_case(release));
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
    site: &Titulky,
    list: &[Entry],
    reference: Option<&Reference>,
    tolerance: i64,
    tries: usize,
) -> Result<Option<Tried>> {
    let mut tried: Vec<Tried> = Vec::new();
    for entry in list.iter().take(tries) {
        let files = site.download(&entry.id)?;
        // an archive of several: the first one (the site has one per entry, mostly)
        let Some(file) = files.into_iter().next() else { continue };
        let (fit, overlap, shift, fixed) = match reference {
            Some(r) => match subtitles_of(&file) {
                Some(subs) => {
                    let s = align(&subs, r, tolerance);
                    let fixed = matches!(s.fit, Fit::Off { .. }).then(|| s.fixed(&subs));
                    (Some(s.fit.clone()), s.after, s.shift, fixed)
                }
                None => (None, 0.0, 0, None),
            },
            None => (None, 0.0, 0, None),
        };
        let fine = matches!(fit, Some(Fit::Fine));
        tried.push(Tried { entry: entry.clone(), file, fit, overlap, shift, fixed });
        // fits as it is: no need to download more
        if fine || reference.is_none() {
            break;
        }
    }
    let rank = |t: &Tried| match &t.fit {
        Some(Fit::Fine) => (2, (t.overlap * 1000.0) as i64),
        Some(Fit::Off { .. }) => (1, (t.overlap * 1000.0) as i64),
        Some(Fit::Unsure) => (-1, 0),
        None => (0, 0),
    };
    tried.sort_by_key(|t| std::cmp::Reverse(rank(t)));
    Ok(tried.into_iter().find(|t| !matches!(t.fit, Some(Fit::Unsure))))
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
pub fn target(video: &Path, language: Language, file: &File) -> Option<PathBuf> {
    let ext = file.name.rsplit_once('.').map_or("srt", |(_, e)| e).to_lowercase();
    let stem = video.file_stem()?.to_string_lossy().into_owned();
    let p = video.with_file_name(format!("{stem}.{}.{ext}", language.code()));
    (!p.exists()).then_some(p)
}

/// Does the video have subtitles in `language` next to it already ("X.cs.srt", or "X.srt")?
pub fn has_subtitles(video: &Path, language: Language) -> bool {
    let Some(stem) = video.file_stem().map(|s| s.to_string_lossy().into_owned()) else { return false };
    let Some(dir) = video.parent() else { return false };
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        crate::plan::media_kind(&e.path()) == Some(crate::plan::MediaKind::Subtitle)
            && name.starts_with(&format!("{stem}."))
            && {
                let tags = &name[stem.len() + 1..];
                let tags: Vec<&str> = tags.split('.').collect();
                tags.len() == 1 || tags.iter().any(|t| t.eq_ignore_ascii_case(language.code()))
            }
    })
}

/// Saves the picked subtitles next to the video.
pub fn save(video: &Path, language: Language, t: &Tried) -> Result<PathBuf> {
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
        assert_eq!(list[0].id, "2");
    }
}
