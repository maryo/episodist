//! Subtitle timing: compare subtitles with the video's own (in an MKV) and fix them when they are
//! off. The alignment is alass (alass-core): one offset, or a few where the timing jumps (a cut
//! scene, a longer intro), and a different frame rate (25 vs 23.976 fps).
// SPDX-License-Identifier: GPL-3.0-or-later

use alass_core::{TimeDelta, TimePoint, TimeSpan};
use anyhow::{Context, Result, bail};
use std::path::Path;

/// One line of subtitles: its times (ms) and where they are written in the file.
#[derive(Clone, Debug)]
struct Cue {
    start: i64,
    end: i64,
    /// Byte ranges of the start and end time in the file
    at: (std::ops::Range<usize>, std::ops::Range<usize>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    /// 00:01:02,345 --> 00:01:04,000
    Srt,
    /// 00:01:02.345 --> 00:01:04.000 (hours may be left out)
    Vtt,
    /// Dialogue: 0,0:01:02.34,0:01:04.00,…
    Ass,
    /// {1490}{1540}Text: frames, at this many a second (MicroDVD .sub)
    MicroDvd(f64),
    /// 00:01:02.34,00:01:04.00 (SubViewer .sub)
    SubViewer,
}

/// A subtitle file: the bytes as they are (any encoding) and its lines' times.
pub struct Subtitles {
    bytes: Vec<u8>,
    format: Format,
    cues: Vec<Cue>,
}

impl Subtitles {
    pub fn read(path: &Path) -> Result<Subtitles> {
        Self::read_for(path, None)
    }

    /// As `read`; `video` (the one they are for) tells a MicroDVD .sub's frame rate when the file
    /// does not say it.
    pub fn read_for(path: &Path, video: Option<&Path>) -> Result<Subtitles> {
        let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let format = match ext.as_str() {
            "srt" => Format::Srt,
            "vtt" => Format::Vtt,
            "ass" | "ssa" => Format::Ass,
            "sub" => text_sub_format(&bytes, video)?,
            _ => bail!("cannot read the times of .{ext} subtitles"),
        };
        let cues = parse(&bytes, format);
        if cues.is_empty() {
            bail!("no subtitle lines found");
        }
        Ok(Subtitles { bytes, format, cues })
    }

    fn spans(&self) -> Vec<TimeSpan> {
        self.cues.iter().map(|c| span(c.start, c.end)).collect()
    }

    /// The file with every line at its new times (ms); nothing else changes, byte for byte.
    fn retimed(&self, times: &[(i64, i64)]) -> Vec<u8> {
        let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        for (c, &(start, end)) in self.cues.iter().zip(times) {
            let original = |r: &std::ops::Range<usize>| String::from_utf8_lossy(&self.bytes[r.clone()]).into_owned();
            edits.push((c.at.0.clone(), format_time(start.max(0), self.format, &original(&c.at.0))));
            edits.push((c.at.1.clone(), format_time(end.max(0), self.format, &original(&c.at.1))));
        }
        edits.sort_by_key(|(r, _)| r.start);
        let mut out = Vec::with_capacity(self.bytes.len());
        let mut pos = 0;
        for (r, text) in edits {
            out.extend_from_slice(&self.bytes[pos..r.start]);
            out.extend_from_slice(text.as_bytes());
            pos = r.end;
        }
        out.extend_from_slice(&self.bytes[pos..]);
        out
    }
}

fn span(start: i64, end: i64) -> TimeSpan {
    TimeSpan::new_safe(TimePoint::from(start), TimePoint::from(end.max(start + 1)))
}

fn parse(bytes: &[u8], format: Format) -> Vec<Cue> {
    let mut cues = Vec::new();
    match format {
        Format::Srt | Format::Vtt => {
            // hours optional (VTT), "," or "." before the milliseconds
            let re = regex::bytes::Regex::new(
                r"(?m)^[ \t]*((?:\d+:)?\d{1,2}:\d{2}[,.]\d{1,3})[ \t]*-->[ \t]*((?:\d+:)?\d{1,2}:\d{2}[,.]\d{1,3})",
            )
            .unwrap();
            for c in re.captures_iter(bytes) {
                let (a, b) = (c.get(1).unwrap(), c.get(2).unwrap());
                if let (Some(s), Some(e)) = (time_ms(a.as_bytes()), time_ms(b.as_bytes())) {
                    cues.push(Cue { start: s, end: e, at: (a.range(), b.range()) });
                }
            }
        }
        Format::MicroDvd(fps) => {
            // "{1}{1}23.976" (the frame rate, said in the file) is no line
            let re = regex::bytes::Regex::new(r"(?m)^[ \t]*\{(\d+)\}\{(\d+)\}(.*)$").unwrap();
            for c in re.captures_iter(bytes) {
                let (a, b) = (c.get(1).unwrap(), c.get(2).unwrap());
                let frame = |m: &regex::bytes::Match| std::str::from_utf8(m.as_bytes()).ok()?.parse::<i64>().ok();
                let text = String::from_utf8_lossy(c.get(3).unwrap().as_bytes());
                if let (Some(s), Some(e)) = (frame(&a), frame(&b)) {
                    if s <= 1 && e <= 1 && text.trim().parse::<f64>().is_ok() {
                        continue;
                    }
                    let ms = |f: i64| (f as f64 * 1000.0 / fps).round() as i64;
                    cues.push(Cue { start: ms(s), end: ms(e), at: (a.range(), b.range()) });
                }
            }
        }
        Format::SubViewer => {
            let re = regex::bytes::Regex::new(r"(?m)^[ \t]*(\d{1,2}:\d{2}:\d{2}\.\d{2,3}),(\d{1,2}:\d{2}:\d{2}\.\d{2,3})").unwrap();
            for c in re.captures_iter(bytes) {
                let (a, b) = (c.get(1).unwrap(), c.get(2).unwrap());
                if let (Some(s), Some(e)) = (time_ms(a.as_bytes()), time_ms(b.as_bytes())) {
                    cues.push(Cue { start: s, end: e, at: (a.range(), b.range()) });
                }
            }
        }
        Format::Ass => {
            let re = regex::bytes::Regex::new(r"(?m)^Dialogue:[^,\r\n]*,[ \t]*(\d+:\d{2}:\d{2}[.:]\d{1,3})[ \t]*,[ \t]*(\d+:\d{2}:\d{2}[.:]\d{1,3})").unwrap();
            for c in re.captures_iter(bytes) {
                let (a, b) = (c.get(1).unwrap(), c.get(2).unwrap());
                if let (Some(s), Some(e)) = (time_ms(a.as_bytes()), time_ms(b.as_bytes())) {
                    cues.push(Cue { start: s, end: e, at: (a.range(), b.range()) });
                }
            }
        }
    }
    cues
}

/// "01:02:03,456", "02:03.456", "1:02:03.45" → ms
fn time_ms(t: &[u8]) -> Option<i64> {
    let t = std::str::from_utf8(t).ok()?;
    let (main, frac) = t.rsplit_once([',', '.'])?;
    let mut secs = 0i64;
    for part in main.split(':') {
        secs = secs * 60 + part.parse::<i64>().ok()?;
    }
    // "45" in 1:02:03.45 is hundredths
    let ms = match frac.len() {
        1 => frac.parse::<i64>().ok()? * 100,
        2 => frac.parse::<i64>().ok()? * 10,
        _ => frac[..3].parse::<i64>().ok()?,
    };
    Some(secs * 1000 + ms)
}

/// A time written the way `like` was (hours or not, digits of the fraction).
fn format_time(ms: i64, format: Format, like: &str) -> String {
    let (h, m, s, f) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    match format {
        Format::Srt => format!("{h:02}:{m:02}:{s:02},{f:03}"),
        Format::Vtt if like.matches(':').count() == 1 && h == 0 => format!("{m:02}:{s:02}.{f:03}"),
        Format::Vtt => format!("{h:02}:{m:02}:{s:02}.{f:03}"),
        Format::Ass => format!("{h}:{m:02}:{s:02}.{:02}", f / 10),
        Format::MicroDvd(fps) => format!("{}", (ms as f64 * fps / 1000.0).round() as i64),
        Format::SubViewer => format!("{h:02}:{m:02}:{s:02}.{:02}", f / 10),
    }
}

/// Which text kind a .sub is: MicroDVD (frames: its frame rate from its first line, "{1}{1}25",
/// else from `video`) or SubViewer (times). Pictures (VobSub) are no text.
fn text_sub_format(bytes: &[u8], video: Option<&Path>) -> Result<Format> {
    if bytes.starts_with(&[0, 0, 1, 0xBA]) {
        bail!("VobSub pictures: their times come with their .idx");
    }
    let micro = regex::bytes::Regex::new(r"(?m)^[ \t]*\{(\d+)\}\{(\d+)\}(.*)$").unwrap();
    if let Some(first) = micro.captures(bytes) {
        let said = std::str::from_utf8(first.get(3).unwrap().as_bytes()).ok().and_then(|t| t.trim().parse::<f64>().ok());
        let small = |i: usize| std::str::from_utf8(first.get(i).unwrap().as_bytes()).ok().and_then(|t| t.parse::<i64>().ok()).is_some_and(|n| n <= 1);
        let fps = said
            .filter(|f| small(1) && small(2) && (10.0..=120.0).contains(f))
            .or_else(|| video.and_then(video_fps))
            .context("MicroDVD subtitles count frames, and the frame rate is not known (neither in the file nor in the video)")?;
        return Ok(Format::MicroDvd(fps));
    }
    let viewer = regex::bytes::Regex::new(r"(?m)^[ \t]*\d{1,2}:\d{2}:\d{2}\.\d{2,3},\d{1,2}:\d{2}:\d{2}\.\d{2,3}").unwrap();
    if viewer.is_match(bytes) {
        return Ok(Format::SubViewer);
    }
    bail!("an unknown kind of .sub")
}

/// Whether a .sub's times can be read (a text kind whose frame rate, if it counts frames, is
/// known); pictures need their .idx (see `is_whole_vobsub`).
pub fn readable_text_sub(path: &Path, video: &Path) -> bool {
    let mut head = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, 64 << 10), &mut head));
    read.is_ok() && text_sub_format(&head, Some(video)).is_ok()
}

/// A video's frame rate, from its header (MKV: its video track's frame duration).
pub fn video_fps(video: &Path) -> Option<f64> {
    use matroska_demuxer::{MatroskaFile, TrackType};
    let ext = video.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "mkv" | "webm") {
        return None;
    }
    let file = std::fs::File::open(video).ok()?;
    let mkv = MatroskaFile::open(std::io::BufReader::with_capacity(1 << 16, file)).ok()?;
    let ns = mkv.tracks().iter().find(|t| t.track_type() == TrackType::Video)?.default_duration()?.get();
    let fps = 1e9 / ns as f64;
    // 23.976… as written (24000/1001)
    Some(if (fps - 23.976).abs() < 0.01 { 24000.0 / 1001.0 } else if (fps - 29.97).abs() < 0.01 { 30000.0 / 1001.0 } else { fps })
}

/// A subtitle track inside a video.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    /// "cs", "en" … (None: not said, and not told by its text)
    pub language: Option<String>,
    /// Text (SRT, ASS…), not pictures (PGS, VobSub)
    pub text: bool,
    pub forced: bool,
    /// The language was told from the text (the track did not say it)
    pub guessed: bool,
}

/// What a video has inside: its subtitle tracks, and the times to compare subtitles with.
#[derive(Clone, Default)]
pub struct Embedded {
    pub reference: Option<Reference>,
    pub tracks: Vec<Track>,
}

/// "cze", "ces", "cs", "cs-CZ" → "cs"; "und", "" → None. Other codes as they are, lowercase.
pub fn short_language(code: &str) -> Option<String> {
    let c = code.trim().to_lowercase();
    let c = c.split(['-', '_']).next().unwrap_or_default().to_string();
    const TABLE: &[(&str, &str)] = &[
        ("cze", "cs"), ("ces", "cs"), ("slo", "sk"), ("slk", "sk"), ("eng", "en"), ("ger", "de"), ("deu", "de"),
        ("fre", "fr"), ("fra", "fr"), ("spa", "es"), ("ita", "it"), ("pol", "pl"), ("rus", "ru"), ("ukr", "uk"),
        ("hun", "hu"), ("por", "pt"), ("dut", "nl"), ("nld", "nl"), ("swe", "sv"), ("dan", "da"), ("nor", "no"),
        ("nob", "nb"), ("fin", "fi"), ("gre", "el"), ("ell", "el"), ("tur", "tr"), ("ara", "ar"), ("heb", "he"),
        ("jpn", "ja"), ("kor", "ko"), ("chi", "zh"), ("zho", "zh"), ("cmn", "zh"), ("hin", "hi"), ("rum", "ro"),
        ("ron", "ro"), ("bul", "bg"), ("hrv", "hr"), ("srp", "sr"), ("slv", "sl"), ("est", "et"), ("lav", "lv"),
        ("lit", "lt"), ("tha", "th"), ("vie", "vi"), ("ind", "id"), ("may", "ms"), ("msa", "ms"), ("cat", "ca"),
        ("ice", "is"), ("isl", "is"), ("per", "fa"), ("fas", "fa"), ("bos", "bs"), ("mac", "mk"), ("mkd", "mk"),
        ("alb", "sq"), ("sqi", "sq"), ("geo", "ka"), ("kat", "ka"), ("arm", "hy"), ("hye", "hy"), ("baq", "eu"),
        ("eus", "eu"), ("glg", "gl"), ("bel", "be"), ("aze", "az"), ("kaz", "kk"), ("uzb", "uz"), ("tam", "ta"),
        ("tel", "te"), ("ben", "bn"), ("urd", "ur"), ("tgl", "tl"), ("fil", "tl"), ("afr", "af"), ("swa", "sw"),
    ];
    match c.as_str() {
        "" | "und" | "mis" | "mul" | "zxx" => None,
        _ => Some(TABLE.iter().find(|(l, _)| *l == c).map_or(c.clone(), |(_, s)| s.to_string())),
    }
}

/// Windows-1250 (Central European, old Czech and Slovak subtitles) above 0x7F; 0 where undefined.
const CP1250: [u16; 128] = [
    0x20AC, 0, 0x201A, 0, 0x201E, 0x2026, 0x2020, 0x2021, 0, 0x2030, 0x0160, 0x2039, 0x015A, 0x0164, 0x017D, 0x0179,
    0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0, 0x2122, 0x0161, 0x203A, 0x015B, 0x0165, 0x017E, 0x017A,
    0x00A0, 0x02C7, 0x02D8, 0x0141, 0x00A4, 0x0104, 0x00A6, 0x00A7, 0x00A8, 0x00A9, 0x015E, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x017B,
    0x00B0, 0x00B1, 0x02DB, 0x0142, 0x00B4, 0x00B5, 0x00B6, 0x00B7, 0x00B8, 0x0105, 0x015F, 0x00BB, 0x013D, 0x02DD, 0x013E, 0x017C,
    0x0154, 0x00C1, 0x00C2, 0x0102, 0x00C4, 0x0139, 0x0106, 0x00C7, 0x010C, 0x00C9, 0x0118, 0x00CB, 0x011A, 0x00CD, 0x00CE, 0x010E,
    0x0110, 0x0143, 0x0147, 0x00D3, 0x00D4, 0x0150, 0x00D6, 0x00D7, 0x0158, 0x016E, 0x00DA, 0x0170, 0x00DC, 0x00DD, 0x0162, 0x00DF,
    0x0155, 0x00E1, 0x00E2, 0x0103, 0x00E4, 0x013A, 0x0107, 0x00E7, 0x010D, 0x00E9, 0x0119, 0x00EB, 0x011B, 0x00ED, 0x00EE, 0x010F,
    0x0111, 0x0144, 0x0148, 0x00F3, 0x00F4, 0x0151, 0x00F6, 0x00F7, 0x0159, 0x016F, 0x00FA, 0x0171, 0x00FC, 0x00FD, 0x0163, 0x02D9,
];

/// A subtitle file's text: UTF-8 (with or without BOM), UTF-16 with BOM, else Windows-1250.
fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) }).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, false);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes
            .iter()
            .map(|&b| if b < 0x80 { b as char } else { char::from_u32(CP1250[(b - 0x80) as usize] as u32).filter(|_| CP1250[(b - 0x80) as usize] != 0).unwrap_or('\u{FFFD}') })
            .collect(),
    }
}

/// The language of a subtitle file by what it says (SRT, VTT, ASS/SSA), when it can be told.
pub fn file_language(path: &Path) -> Option<String> {
    // VobSub: its index says it ("id: en, index: 0")
    if let Some(idx) = vobsub_index(path) {
        let text = String::from_utf8_lossy(&std::fs::read(idx).ok()?).into_owned();
        let id = text.lines().find_map(|l| l.trim().strip_prefix("id:"))?.split(',').next()?.trim().to_lowercase();
        return short_language(&id).or_else(|| (id.len() == 2).then_some(id));
    }
    if crate::plan::is_picture_subtitle(path) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let text = decode(&bytes);
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let lines: Vec<Vec<u8>> = if matches!(ext.as_str(), "ass" | "ssa") {
        // Dialogue: Layer,Start,End,Style,Name,MarginL,MarginR,MarginV,Effect,Text
        text.lines()
            .filter_map(|l| l.strip_prefix("Dialogue:"))
            .filter_map(|l| l.splitn(10, ',').nth(9))
            .map(|t| t.as_bytes().to_vec())
            .collect()
    } else {
        // the text lines: not the numbers, times or the header
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.contains("-->") && !l.chars().all(|c| c.is_ascii_digit()) && *l != "WEBVTT")
            .map(|t| t.as_bytes().to_vec())
            .collect()
    };
    language_of(&lines, false)
}

/// The language of subtitle lines (their text, as in the video: SRT text, or ASS events whose
/// text is after the 8th comma and has {\tags}), when it can be told.
fn language_of(lines: &[Vec<u8>], ass: bool) -> Option<String> {
    let mut text = String::new();
    for l in lines {
        let l = String::from_utf8_lossy(l);
        let t = if ass { l.splitn(9, ',').nth(8).unwrap_or_default().to_string() } else { l.into_owned() };
        // no styling tags, no line breaks
        let mut plain = String::new();
        let mut depth = 0;
        for c in t.chars() {
            match c {
                '{' | '<' => depth += 1,
                '}' | '>' => depth = (depth - 1).max(0),
                _ if depth == 0 => plain.push(c),
                _ => {}
            }
        }
        text.push_str(&plain.replace("\\N", " ").replace("\\n", " "));
        text.push(' ');
        if text.len() > 20_000 {
            break;
        }
    }
    let info = whatlang::detect(&text)?;
    if std::env::var_os("EPISODIST_DEBUG").is_some() {
        eprintln!("language: {:?} confidence {:.2} reliable {}", info.lang(), info.confidence(), info.is_reliable());
    }
    // close languages (Czech, Slovak) are told apart with less confidence; with a lot of text
    // that is still right
    if !info.is_reliable() && !(info.confidence() >= 0.5 && text.len() > 2000) {
        return None;
    }
    short_language(info.lang().code())
}

/// The subtitle tracks of an MKV, and the times of its longest track to compare with (a track of
/// forced lines only has a few). Text or pictures (PGS), only the times matter. A text track that
/// does not say its language: told from its text.
/// An MKV's subtitle tracks as its header says them (their language when they say it; none is
/// told from the text here): quick, the video itself is not read. Empty for other videos.
pub fn header_tracks(video: &Path) -> Vec<Track> {
    use matroska_demuxer::{MatroskaFile, TrackType};
    let ext = video.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "mkv" | "mka" | "webm") {
        return Vec::new();
    }
    let Ok(file) = std::fs::File::open(video) else { return Vec::new() };
    let Ok(mkv) = MatroskaFile::open(std::io::BufReader::with_capacity(1 << 16, file)) else { return Vec::new() };
    mkv.tracks()
        .iter()
        .filter(|t| t.track_type() == TrackType::Subtitle)
        .map(|t| Track {
            language: t.language_bcp47().or(t.language()).and_then(short_language),
            text: t.codec_id().starts_with("S_TEXT"),
            forced: t.flag_forced(),
            guessed: false,
        })
        .collect()
}

/// The languages an MKV's sound tracks say they are in ("en", "cs"; one that says none or
/// "und": None), from its header. None: not an MKV, or its header cannot be read (yet).
pub fn audio_languages(video: &Path) -> Option<Vec<Option<String>>> {
    use matroska_demuxer::{MatroskaFile, TrackType};
    let ext = video.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // (a file still downloading: "….mkv.part")
    let ext = if ext == "part" { video.file_stem().and_then(|s| Path::new(s).extension()).map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() } else { ext };
    if !matches!(ext.as_str(), "mkv" | "mka" | "webm") {
        return None;
    }
    let file = std::fs::File::open(video).ok()?;
    let mkv = MatroskaFile::open(std::io::BufReader::with_capacity(1 << 16, file)).ok()?;
    let list: Vec<Option<String>> = mkv
        .tracks()
        .iter()
        .filter(|t| t.track_type() == TrackType::Audio)
        .map(|t| t.language_bcp47().or(t.language()).filter(|l| !l.eq_ignore_ascii_case("und")).and_then(short_language))
        .collect();
    (!list.is_empty()).then_some(list)
}

/// "English" (TVmaze's language) as a code: "en"; None: not known here.
pub fn language_code(name: &str) -> Option<&'static str> {
    const NAMES: &[(&str, &str)] = &[
        ("english", "en"), ("czech", "cs"), ("slovak", "sk"), ("german", "de"), ("french", "fr"), ("spanish", "es"),
        ("italian", "it"), ("polish", "pl"), ("russian", "ru"), ("ukrainian", "uk"), ("hungarian", "hu"),
        ("portuguese", "pt"), ("dutch", "nl"), ("swedish", "sv"), ("danish", "da"), ("norwegian", "no"),
        ("finnish", "fi"), ("greek", "el"), ("turkish", "tr"), ("arabic", "ar"), ("hebrew", "he"), ("japanese", "ja"),
        ("korean", "ko"), ("chinese", "zh"), ("mandarin", "zh"), ("hindi", "hi"), ("romanian", "ro"), ("icelandic", "is"),
    ];
    let n = name.trim().to_lowercase();
    NAMES.iter().find(|(k, _)| *k == n).map(|(_, v)| *v)
}

/// Per track: the times (ms) of its lines and their durations when known.
pub type CueTimes = std::collections::HashMap<u64, Vec<(i64, Option<i64>)>>;

/// An MKV's index (Cues): for each track it lists, the times (ms) of its blocks it points at
/// and their durations when it says them (MKVToolNix lists every subtitle line, with its
/// duration). Read from the index alone: a few hundred kB at the file's end. None: no index.
pub fn cue_times(video: &Path) -> Option<CueTimes> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::io::BufReader::with_capacity(1 << 16, std::fs::File::open(video).ok()?);
    // an element id (marker kept) or size (marker dropped; None: unknown)
    fn vint(f: &mut impl Read, keep: bool) -> Option<(u64, usize)> {
        let mut b = [0u8];
        f.read_exact(&mut b).ok()?;
        let len = b[0].leading_zeros() as usize + 1;
        if len > 8 {
            return None;
        }
        let mut v = if keep { u64::from(b[0]) } else { u64::from(b[0]) & (0xFF >> len) };
        for _ in 1..len {
            f.read_exact(&mut b).ok()?;
            v = (v << 8) | u64::from(b[0]);
        }
        Some((v, len))
    }
    fn uint(f: &mut impl Read, n: u64) -> Option<u64> {
        let mut v = 0u64;
        let mut b = [0u8];
        for _ in 0..n {
            f.read_exact(&mut b).ok()?;
            v = (v << 8) | u64::from(b[0]);
        }
        Some(v)
    }
    // EBML header, the segment, its seek head (where the index and the info are)
    let (_, _) = vint(&mut f, true)?;
    let (n, _) = vint(&mut f, false)?;
    f.seek_relative(n as i64).ok()?;
    if vint(&mut f, true)?.0 != 0x1853_8067 {
        return None;
    }
    vint(&mut f, false)?;
    let segment = f.stream_position().ok()?;
    let (mut cues, mut info) = (None, None);
    // the first elements of the segment: the seek head among them
    for _ in 0..8 {
        let (id, _) = vint(&mut f, true)?;
        let (size, _) = vint(&mut f, false)?;
        if id == 0x114D_9B74 {
            let end = f.stream_position().ok()? + size;
            while f.stream_position().ok()? < end {
                let (sid, _) = vint(&mut f, true)?;
                let (ssize, _) = vint(&mut f, false)?;
                if sid != 0x4DBB {
                    f.seek_relative(ssize as i64).ok()?;
                    continue;
                }
                let send = f.stream_position().ok()? + ssize;
                let (mut what, mut at) = (0u64, 0u64);
                while f.stream_position().ok()? < send {
                    let (eid, _) = vint(&mut f, true)?;
                    let (esize, _) = vint(&mut f, false)?;
                    match eid {
                        0x53AB => what = uint(&mut f, esize)?,
                        0x53AC => at = uint(&mut f, esize)?,
                        _ => f.seek_relative(esize as i64).ok()?,
                    }
                }
                match what {
                    0x1C53_BB6B => cues = Some(segment + at),
                    0x1549_A966 => info = Some(segment + at),
                    _ => {}
                }
            }
            break;
        }
        f.seek_relative(size as i64).ok()?;
    }
    // the time scale (ns a tick; 1 ms by default)
    let mut scale = 1_000_000u64;
    if let Some(at) = info {
        f.seek(SeekFrom::Start(at)).ok()?;
        vint(&mut f, true)?;
        let (size, _) = vint(&mut f, false)?;
        let end = at + size + 12;
        while f.stream_position().ok()? < end {
            let Some((id, _)) = vint(&mut f, true) else { break };
            let Some((n, _)) = vint(&mut f, false) else { break };
            if id == 0x2AD7B1 {
                scale = uint(&mut f, n)?;
                break;
            }
            f.seek_relative(n as i64).ok()?;
        }
    }
    f.seek(SeekFrom::Start(cues?)).ok()?;
    if vint(&mut f, true)?.0 != 0x1C53_BB6B {
        return None;
    }
    let (size, _) = vint(&mut f, false)?;
    let end = f.stream_position().ok()? + size;
    let ms = |t: u64| (t as f64 * scale as f64 / 1e6) as i64;
    let mut out: std::collections::HashMap<u64, Vec<(i64, Option<i64>)>> = Default::default();
    while f.stream_position().ok()? < end {
        let (id, _) = vint(&mut f, true)?;
        let (n, _) = vint(&mut f, false)?;
        if id != 0xBB {
            f.seek_relative(n as i64).ok()?;
            continue;
        }
        let pend = f.stream_position().ok()? + n;
        let mut time = 0u64;
        let mut positions: Vec<(u64, Option<u64>)> = Vec::new();
        while f.stream_position().ok()? < pend {
            let (eid, _) = vint(&mut f, true)?;
            let (en, _) = vint(&mut f, false)?;
            match eid {
                0xB3 => time = uint(&mut f, en)?,
                0xB7 => {
                    let tend = f.stream_position().ok()? + en;
                    let (mut track, mut duration) = (0u64, None);
                    while f.stream_position().ok()? < tend {
                        let (tid, _) = vint(&mut f, true)?;
                        let (tn, _) = vint(&mut f, false)?;
                        match tid {
                            0xF7 => track = uint(&mut f, tn)?,
                            0xB2 => duration = Some(uint(&mut f, tn)?),
                            _ => f.seek_relative(tn as i64).ok()?,
                        }
                    }
                    positions.push((track, duration));
                }
                _ => f.seek_relative(en as i64).ok()?,
            }
        }
        for (track, duration) in positions {
            out.entry(track).or_default().push((ms(time), duration.map(ms)));
        }
    }
    Some(out)
}

/// An MKV's subtitle tracks as `header_tracks`, those that say no language told from a few of
/// their lines at the start (at most 40, at most the first 200 MB read; video and sound are
/// skipped over): much quicker than reading the whole video.
pub fn quick_tracks(video: &Path) -> Vec<Track> {
    use matroska_demuxer::{MatroskaFile, TrackType};
    let mut tracks = header_tracks(video);
    if !tracks.iter().any(|t| t.text && !t.forced && t.language.is_none()) {
        return tracks;
    }
    let Ok(file) = std::fs::File::open(video) else { return tracks };
    let Ok(mkv) = MatroskaFile::open(std::io::BufReader::with_capacity(1 << 16, file)) else { return tracks };
    // the subtitle tracks in the header's order: their numbers, and whether they are ASS
    let numbers: Vec<(u64, bool)> = mkv
        .tracks()
        .iter()
        .filter(|t| t.track_type() == TrackType::Subtitle)
        .map(|t| (t.track_number().get(), t.codec_id().contains("ASS") || t.codec_id().contains("SSA")))
        .collect();
    drop(mkv);
    let unsaid: Vec<u64> =
        tracks.iter().zip(&numbers).filter(|(t, _)| t.text && !t.forced && t.language.is_none()).map(|(_, (n, _))| *n).collect();
    let Ok(blocks) = subtitle_blocks_until(video, &unsaid, &unsaid, Some((40, 200 << 20))) else { return tracks };
    for (t, (number, ass)) in tracks.iter_mut().zip(&numbers) {
        if unsaid.contains(number) {
            let lines: Vec<Vec<u8>> = blocks.iter().filter(|b| b.track == *number).map(|b| b.data.clone()).collect();
            if let Some(l) = language_of(&lines, *ass) {
                t.language = Some(l);
                t.guessed = true;
            }
        }
    }
    tracks
}

/// How long an MKV video is, in minutes, from its header (quick). None: not an MKV, or its
/// header says no length.
pub fn video_minutes(video: &Path) -> Option<f64> {
    use matroska_demuxer::MatroskaFile;
    // (one still downloading: "….mkv.part")
    let named = match video.extension().is_some_and(|e| e.eq_ignore_ascii_case("part")) {
        true => video.with_extension(""),
        false => video.to_path_buf(),
    };
    let ext = named.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "mkv" | "mka" | "webm") {
        return None;
    }
    let file = std::fs::File::open(video).ok()?;
    let mkv = MatroskaFile::open(std::io::BufReader::with_capacity(1 << 16, file)).ok()?;
    let ticks = mkv.info().duration()?;
    Some(ticks * mkv.info().timestamp_scale().get() as f64 / 60e9)
}

/// The languages an MKV's subtitle tracks say they are in (forced ones and those that say no
/// language left out), from its header only: quick, the video itself is not read.
pub fn header_languages(video: &Path) -> Vec<String> {
    use matroska_demuxer::{MatroskaFile, TrackType};
    let ext = video.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "mkv" | "mka" | "webm") {
        return Vec::new();
    }
    let Ok(file) = std::fs::File::open(video) else { return Vec::new() };
    let Ok(mkv) = MatroskaFile::open(std::io::BufReader::with_capacity(1 << 16, file)) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for t in mkv.tracks().iter().filter(|t| t.track_type() == TrackType::Subtitle && !t.flag_forced()) {
        if let Some(l) = t.language_bcp47().or(t.language()).and_then(short_language)
            && !out.contains(&l)
        {
            out.push(l);
        }
    }
    out
}

pub fn embedded_from_mkv(video: &Path) -> Result<Embedded> {
    use matroska_demuxer::{MatroskaFile, TrackType};
    let ext = video.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "mkv" | "mka" | "webm") {
        return Ok(Embedded::default());
    }
    let file = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(video)?);
    let mkv = MatroskaFile::open(file).map_err(|e| anyhow::anyhow!("{e}")).context("cannot read the video as MKV")?;
    let scale = mkv.info().timestamp_scale().get() as f64 / 1e6;
    struct T {
        number: u64,
        label: String,
        pictures: bool,
        text: bool,
        ass: bool,
        forced: bool,
        language: Option<String>,
    }
    let tracks: Vec<T> = mkv
        .tracks()
        .iter()
        .filter(|t| t.track_type() == TrackType::Subtitle)
        .map(|t| {
            let label = [t.language_bcp47().or(t.language()), t.name()].into_iter().flatten().collect::<Vec<_>>().join(", ");
            let codec = t.codec_id();
            T {
                number: t.track_number().get(),
                label,
                pictures: codec.contains("PGS"),
                text: codec.starts_with("S_TEXT"),
                ass: codec.contains("ASS") || codec.contains("SSA"),
                forced: t.flag_forced(),
                language: t.language_bcp47().or(t.language()).and_then(short_language),
            }
        })
        .collect();
    if tracks.is_empty() {
        return Ok(Embedded::default());
    }
    drop(mkv);
    // only the subtitle blocks are read; video and sound are skipped over without reading them;
    // of text tracks that do not say their language, also the text
    let wanted: Vec<u64> = tracks.iter().map(|t| t.number).collect();
    let keep: Vec<u64> = tracks.iter().filter(|t| t.text && t.language.is_none()).map(|t| t.number).collect();
    let mut frames: std::collections::HashMap<u64, Vec<(i64, Option<i64>, usize)>> = Default::default();
    let mut texts: std::collections::HashMap<u64, Vec<Vec<u8>>> = Default::default();
    // MKVToolNix lists every subtitle line in the index with its duration: then the times come
    // from there (the index alone: well under a second, instead of the whole video), and the
    // text of tracks that do not say their language from their first lines
    let indexed = cue_times(video).filter(|_| std::env::var_os("EPISODIST_NO_INDEX").is_none()).filter(|cues| {
        tracks.iter().filter(|t| t.text).all(|t| cues.get(&t.number).is_some_and(|c| !c.is_empty() && c.iter().all(|(_, d)| d.is_some())))
            && tracks.iter().any(|t| t.text)
    });
    if let Some(cues) = indexed {
        for t in tracks.iter().filter(|t| t.text) {
            for &(start, duration) in &cues[&t.number] {
                frames.entry(t.number).or_default().push((start, duration, 0));
            }
        }
        if !keep.is_empty() {
            for b in subtitle_blocks_until(video, &keep, &keep, Some((40, 200 << 20)))? {
                if !b.data.is_empty() {
                    texts.entry(b.track).or_default().push(b.data);
                }
            }
        }
    } else {
        for b in subtitle_blocks(video, &wanted, &keep)? {
            let start = (b.time as f64 * scale) as i64;
            let duration = b.duration.map(|d| (d as f64 * scale) as i64);
            frames.entry(b.track).or_default().push((start, duration, b.size));
            if !b.data.is_empty() {
                texts.entry(b.track).or_default().push(b.data);
            }
        }
    }
    let mut best: Option<Reference> = None;
    let mut out = Vec::new();
    for t in tracks {
        let mut list = frames.remove(&t.number).unwrap_or_default();
        list.sort_by_key(|f| f.0);
        let mut spans = Vec::new();
        for (i, &(start, duration, size)) in list.iter().enumerate() {
            let end = match duration {
                Some(d) => start + d,
                // pictures: shown until the next (often empty, clearing) one
                None if t.pictures && size > 64 => list.get(i + 1).map_or(start + 2000, |n| n.0),
                None if t.pictures => continue,
                None => start + 2000,
            };
            spans.push(span(start, end));
        }
        let (language, guessed) = match t.language {
            Some(l) => (Some(l), false),
            None if t.text => {
                let l = texts.get(&t.number).and_then(|lines| language_of(lines, t.ass));
                let g = l.is_some();
                (l, g)
            }
            None => (None, false),
        };
        out.push(Track { language, text: t.text, forced: t.forced, guessed });
        // forced ones (signs, foreign speech only) are no reference for whole subtitles
        if t.forced || t.label.to_lowercase().contains("forced") {
            continue;
        }
        if best.as_ref().is_none_or(|b| spans.len() > b.spans.len()) {
            best = Some(Reference { spans, label: format!("track {} ({})", t.number, t.label) });
        }
    }
    Ok(Embedded { reference: best.filter(|b| b.spans.len() >= 20), tracks: out })
}

/// The times to compare subtitles with from an MKV's header and index alone: its longest text
/// track (not forced) whose every line the index lists with its duration. Read from the file's
/// start and end only: there while the rest still downloads. None: no such index.
pub fn reference_from_index(video: &Path) -> Option<Reference> {
    use matroska_demuxer::{MatroskaFile, TrackType};
    let ext = video.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "mkv" | "mka" | "webm") {
        return None;
    }
    let file = std::io::BufReader::with_capacity(1 << 16, std::fs::File::open(video).ok()?);
    let mkv = MatroskaFile::open(file).ok()?;
    let tracks: Vec<(u64, String)> = mkv
        .tracks()
        .iter()
        .filter(|t| t.track_type() == TrackType::Subtitle && t.codec_id().starts_with("S_TEXT") && !t.flag_forced())
        .filter(|t| !t.name().is_some_and(|n| n.to_lowercase().contains("forced")))
        .map(|t| (t.track_number().get(), [t.language_bcp47().or(t.language()), t.name()].into_iter().flatten().collect::<Vec<_>>().join(", ")))
        .collect();
    drop(mkv);
    let cues = cue_times(video)?;
    let (number, label, list) = tracks
        .into_iter()
        .filter_map(|(n, l)| cues.get(&n).filter(|c| !c.is_empty() && c.iter().all(|(_, d)| d.is_some())).map(|c| (n, l, c)))
        .max_by_key(|(_, _, c)| c.len())?;
    let mut list = list.clone();
    list.sort_by_key(|c| c.0);
    let spans: Vec<TimeSpan> = list.iter().map(|&(start, d)| span(start, start + d.unwrap_or(2000))).collect();
    (spans.len() >= 20).then(|| Reference { spans, label: format!("track {number} ({label}), from the index") })
}

/// The times to compare subtitles with: the video's longest subtitle track (None: it has none).
pub fn reference_from_mkv(video: &Path) -> Result<Option<Reference>> {
    Ok(embedded_from_mkv(video)?.reference)
}

impl Reference {
    /// Whether it can tell the timing of `subs`: not when it has far fewer lines (less than 40 %:
    /// partial subtitles, such as for signs only, which say nothing of the rest).
    pub fn covers(&self, subs: &Subtitles) -> bool {
        self.spans.len() * 10 >= subs.cues.len() * 4
    }

    /// What it is made of, to compare: its label, how many lines, a checksum of their times.
    pub fn summary(&self) -> String {
        let sum: i64 = self.spans.iter().map(|s| s.start().as_i64() * 3 + s.end().as_i64()).fold(0i64, |a, b| a.wrapping_add(b));
        let first: Vec<String> = self.spans.iter().take(3).map(|s| format!("{}–{}", s.start().as_i64(), s.end().as_i64())).collect();
        format!("{}: {} lines, first {}, checksum {sum}", self.label, self.spans.len(), first.join(" "))
    }

    /// Another subtitle file to compare with (one known to fit the video): text ones, or
    /// VobSub (pictures: their times from the .idx, their ends from the .sub).
    pub fn from_subtitles(path: &Path) -> Result<Reference> {
        Self::from_subtitles_for(path, None)
    }

    /// As `from_subtitles`, for `video` (a MicroDVD's frame rate).
    pub fn from_subtitles_for(path: &Path, video: Option<&Path>) -> Result<Reference> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(idx) = vobsub_index(path) {
            let spans = vobsub_spans(&idx)?;
            if spans.is_empty() {
                bail!("no subtitle lines found");
            }
            return Ok(Reference { spans, label: name });
        }
        let subs = Subtitles::read_for(path, video)?;
        Ok(Reference { spans: subs.spans(), label: name })
    }
}

/// What a video has inside (subtitle tracks, their times), kept on disk: a video is read only
/// once (it takes a while), until it changes. Kept for half a year since last used.
pub fn embedded(video: &Path) -> Result<Embedded> {
    if let Some(e) = embedded_known(video) {
        return Ok(e);
    }
    let found = embedded_from_mkv(video)?;
    if let Some((key, f)) = embedded_file(video) {
        let value = serde_json::json!({
            "key": key,
            "label": found.reference.as_ref().map(|r| r.label.clone()),
            "spans": found.reference.as_ref().map(|r| r.spans.iter().map(|s| [s.start().as_i64(), s.end().as_i64()]).collect::<Vec<_>>()),
            "tracks": found.tracks,
        });
        // a cache that cannot be written is no cache, not an error
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(&f, value.to_string());
            forget_old(dir);
        }
    }
    Ok(found)
}

/// What a video has inside, when it was read before (nothing is read now).
pub fn embedded_known(video: &Path) -> Option<Embedded> {
    let (key, f) = embedded_file(video)?;
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&f).ok()?).ok()?;
    if v["key"] != key.as_str() {
        return None;
    }
    // used: kept longer
    let _ = std::fs::File::options().write(true).open(&f).and_then(|h| h.set_modified(std::time::SystemTime::now()));
    let reference = v["spans"].as_array().map(|a| Reference {
        spans: a.iter().filter_map(|p| Some(span(p[0].as_i64()?, p[1].as_i64()?))).collect(),
        label: v["label"].as_str().unwrap_or_default().to_string(),
    });
    let tracks = serde_json::from_value(v["tracks"].clone()).unwrap_or_default();
    Some(Embedded { reference, tracks })
}

/// The video's kept file: its key (name, size, time; "v2": with the tracks) and where.
fn embedded_file(video: &Path) -> Option<(String, std::path::PathBuf)> {
    // (v3: forced tracks are no reference any more)
    let key = format!("v3|{}", file_key(video));
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    let dir = crate::tvmaze::DiskCache::default_dir()?.join("subtitle-times");
    Some((key, dir.join(format!("{h:016x}.json"))))
}

/// The video's own subtitle times (kept on disk, see `embedded`).
pub fn reference_cached(video: &Path) -> Result<Option<Reference>> {
    Ok(embedded(video)?.reference)
}

/// What tells a file apart for the kept results: name, size, time.
fn file_key(p: &Path) -> String {
    let meta = std::fs::metadata(p).ok();
    let modified = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    format!("{name}|{}|{modified}", meta.map_or(0, |m| m.len()))
}

fn check_file(sub: &Path, video: &Path, tolerance: i64) -> Option<(String, std::path::PathBuf)> {
    let key = format!("{}#{}#{tolerance}", file_key(sub), file_key(video));
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    let dir = crate::tvmaze::DiskCache::default_dir()?.join("subtitle-checks");
    Some((key, dir.join(format!("{h:016x}.json"))))
}

/// The subtitles were found to fit the video before (and neither changed since).
pub fn known_to_fit(sub: &Path, video: &Path, tolerance: i64) -> bool {
    let Some((key, file)) = check_file(sub, video, tolerance) else { return false };
    let fits = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v["key"] == key.as_str());
    if fits {
        let _ = std::fs::File::options().write(true).open(&file).and_then(|h| h.set_modified(std::time::SystemTime::now()));
    }
    fits
}

/// Forgets that the subtitles fit the video (checked again next time: the source of the timing
/// changed, or a check asked for by hand).
pub fn forget_fit(sub: &Path, video: &Path, tolerance: i64) {
    if let Some((_, file)) = check_file(sub, video, tolerance) {
        let _ = std::fs::remove_file(file);
    }
}

/// Keeps that the subtitles fit the video (they are not checked again until one of them changes).
pub fn remember_fit(sub: &Path, video: &Path, tolerance: i64) {
    let Some((key, file)) = check_file(sub, video, tolerance) else { return };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(&file, serde_json::json!({ "key": key }).to_string());
        forget_old(dir);
    }
}

/// A file's content as far as renaming goes: its size and time of change (both kept when it is
/// renamed or moved, so a mark stays with the file under any name).
fn content_key(p: &Path) -> Option<String> {
    let m = std::fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("{}|{t}", m.len()))
}

/// Subtitles known to fit their video, to compare others with (made for exactly this file on
/// OpenSubtitles, or marked so by hand): per video (size, time) the subtitles' contents (hash).
static REFERENCES: std::sync::Mutex<Option<std::collections::HashMap<String, Vec<String>>>> = std::sync::Mutex::new(None);

fn references_file() -> Option<std::path::PathBuf> {
    Some(crate::tvmaze::DiskCache::default_dir()?.join("subtitle-references.json"))
}

fn with_references<T>(f: impl FnOnce(&mut std::collections::HashMap<String, Vec<String>>) -> T) -> T {
    let mut guard = REFERENCES.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(|| {
        references_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    });
    f(map)
}

/// A subtitle file's content: a hash of its bytes (a few kB: quick), the same under any name.
fn text_key(p: &Path) -> Option<String> {
    // kept while the file stays as it is (the window asks at every redraw)
    static KNOWN: std::sync::Mutex<Option<std::collections::HashMap<(std::path::PathBuf, String), String>>> = std::sync::Mutex::new(None);
    let now = content_key(p)?;
    let id = (p.to_path_buf(), now);
    if let Some(k) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).get(&id) {
        return Some(k.clone());
    }
    let bytes = std::fs::read(p).ok()?;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in &bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
    }
    let key = format!("{h:016x}|{}", bytes.len());
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(id, key.clone());
    Some(key)
}

/// Whether `sub` is a reference for the timing of `video`'s other subtitles.
pub fn is_reference(sub: &Path, video: &Path) -> bool {
    let (Some(s), Some(v)) = (text_key(sub), content_key(video)) else { return false };
    with_references(|m| m.get(&v).is_some_and(|l| l.contains(&s)))
}

/// Marks `sub` as a reference for `video` (or takes the mark away).
pub fn set_reference(sub: &Path, video: &Path, on: bool) {
    let (Some(s), Some(v)) = (text_key(sub), content_key(video)) else { return };
    with_references(|m| {
        let list = m.entry(v.clone()).or_default();
        list.retain(|x| *x != s);
        if on {
            list.push(s);
        }
        if list.is_empty() {
            m.remove(&v);
        }
        if let Some(p) = references_file() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, serde_json::to_string(m).unwrap_or_default());
        }
    });
}

/// Whether `path` is a VobSub .idx with its .sub beside it (usable as a timing source).
pub fn is_whole_vobsub(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("idx")) && ["sub", "SUB"].iter().any(|e| path.with_extension(e).is_file())
}

/// The VobSub index of `path`: itself (.idx), or the .idx beside a VobSub .sub (pictures, not
/// the text kind of .sub).
fn vobsub_index(path: &Path) -> Option<std::path::PathBuf> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    match ext.as_str() {
        "idx" => Some(path.to_path_buf()),
        "sub" => {
            let mut head = [0u8; 4];
            let binary = std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && head == [0, 0, 1, 0xBA];
            let idx = path.with_extension("idx");
            let idx = if idx.is_file() { idx } else { path.with_extension("IDX") };
            (binary && idx.is_file()).then_some(idx)
        }
        _ => None,
    }
}

/// The times of a VobSub's lines (its first track): where they start, from the .idx
/// ("timestamp: 00:01:02:345, filepos: 0000a000"); where they end, from each picture's own
/// "stop" in the .sub. No guessing: lines whose end cannot be read are left out, and a VobSub
/// without its .sub, or missing more than a tenth of its ends, is not used.
fn vobsub_spans(idx: &Path) -> Result<Vec<TimeSpan>> {
    let text = String::from_utf8_lossy(&std::fs::read(idx).with_context(|| format!("cannot read {}", idx.display()))?).into_owned();
    let Some(sub) = ["sub", "SUB"].iter().map(|e| idx.with_extension(e)).find(|p| p.is_file()) else {
        bail!("its .sub (the pictures, with when each line ends) is missing");
    };
    let data = std::fs::read(&sub).with_context(|| format!("cannot read {}", sub.display()))?;
    let mut starts: Vec<(i64, usize)> = Vec::new();
    let (mut tracks, mut delay) = (0, 0i64);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("id:") {
            tracks += 1;
            delay = 0;
        } else if tracks <= 1 {
            if let Some(d) = line.strip_prefix("delay:") {
                let d = d.trim();
                let (neg, d) = d.strip_prefix('-').map_or((false, d), |x| (true, x));
                if let Some(ms) = idx_time(d) {
                    delay += if neg { -ms } else { ms };
                }
            } else if let Some(rest) = line.strip_prefix("timestamp:") {
                let mut parts = rest.split(',');
                let t = parts.next().and_then(|t| idx_time(t.trim()));
                let pos = parts.next().and_then(|p| p.trim().strip_prefix("filepos:")).and_then(|p| usize::from_str_radix(p.trim(), 16).ok());
                if let (Some(t), Some(pos)) = (t, pos) {
                    starts.push((t + delay, pos));
                }
            }
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for &(start, pos) in &starts {
        if let Some(shown) = spu_duration(&data, pos).filter(|d| *d > 0 && *d < 20_000) {
            out.push(span(start, start + shown));
        }
    }
    if (starts.len() - out.len()) * 10 > starts.len() {
        bail!("the ends of {} of its {} lines cannot be read", starts.len() - out.len(), starts.len());
    }
    Ok(out)
}

/// "00:01:02:345" (the .idx's times) → ms
fn idx_time(t: &str) -> Option<i64> {
    let p: Vec<i64> = t.split(':').map(|x| x.trim().parse().ok()).collect::<Option<_>>()?;
    match p.as_slice() {
        [h, m, s, ms] => Some(((h * 60 + m) * 60 + s) * 1000 + ms),
        _ => None,
    }
}

/// How long the picture at `pos` of a VobSub .sub is shown (ms): its packets' payload put
/// together, then its control sequences' "stop display" date (in 1024/90000 s).
fn spu_duration(data: &[u8], pos: usize) -> Option<i64> {
    let mut spu: Vec<u8> = Vec::new();
    let mut want: Option<usize> = None;
    let mut at = pos;
    while at + 14 <= data.len() && want.is_none_or(|w| spu.len() < w) {
        // the pack header (MPEG-2: 14 bytes and stuffing)
        if data[at..at + 4] != [0, 0, 1, 0xBA] {
            return None;
        }
        let stuffing = (data[at + 13] & 7) as usize;
        at += 14 + stuffing;
        if at + 9 > data.len() || data[at..at + 3] != [0, 0, 1] {
            return None;
        }
        let id = data[at + 3];
        let len = u16::from_be_bytes([data[at + 4], data[at + 5]]) as usize;
        let body = at + 6;
        let end = (body + len).min(data.len());
        if id == 0xBD {
            let header = data[body + 2] as usize;
            let payload = body + 3 + header + 1; // (+1: the substream's id)
            if payload <= end {
                spu.extend_from_slice(&data[payload..end]);
            }
            if want.is_none() && spu.len() >= 2 {
                want = Some(u16::from_be_bytes([spu[0], spu[1]]) as usize);
            }
        }
        at = end;
        // the next pack may be another picture's: stop when this one is whole
    }
    let size = want?;
    if spu.len() < size || size < 4 {
        return None;
    }
    let spu = &spu[..size];
    let mut ctrl = u16::from_be_bytes([spu[2], spu[3]]) as usize;
    for _ in 0..32 {
        if ctrl + 4 > spu.len() {
            return None;
        }
        let date = u16::from_be_bytes([spu[ctrl], spu[ctrl + 1]]) as i64;
        let next = u16::from_be_bytes([spu[ctrl + 2], spu[ctrl + 3]]) as usize;
        let mut i = ctrl + 4;
        while i < spu.len() {
            let cmd = spu[i];
            i += 1;
            match cmd {
                0x02 => return Some(date * 1024 / 90),
                0x00 | 0x01 => {}
                0x03 | 0x04 => i += 2,
                0x05 => i += 6,
                0x06 => i += 4,
                0x07 => return None,
                _ => break,
            }
        }
        if next == ctrl {
            return None;
        }
        ctrl = next;
    }
    None
}

/// The files in the video's folder and the folders in it ("Subs\\", "Subs\\English\\", three
/// deep): where its subtitles are looked for.
fn subtitle_places(video: &Path) -> Vec<std::path::PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 3 {
                    walk(&p, depth + 1, out);
                }
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(dir) = video.parent() {
        walk(dir, 0, &mut out);
    }
    out
}

/// Subtitles next to the video marked as a reference for it (its name's beginning is the
/// video's), the first one found.
pub fn reference_beside(video: &Path) -> Option<Reference> {
    let stem = video.file_stem()?.to_string_lossy().to_lowercase();
    let mut list: Vec<std::path::PathBuf> = subtitle_places(video)
        .into_iter()
        .filter(|p| p != video && p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with(&stem)))
        .filter(|p| p.extension().is_some_and(|e| matches!(e.to_string_lossy().to_lowercase().as_str(), "srt" | "ass" | "ssa" | "sub" | "vtt" | "idx")))
        .collect();
    list.sort();
    list.into_iter().find(|p| is_reference(p, video)).and_then(|p| Reference::from_subtitles_for(&p, Some(video)).ok())
}

/// The subtitle file next to `video` ending so (its name the video's, then ".en.srt").
pub fn source_file(video: &Path, ending: &str) -> Option<std::path::PathBuf> {
    let stem = video.file_stem()?.to_string_lossy().into_owned();
    let want = format!("{stem}{ending}").to_lowercase();
    subtitle_places(video).into_iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == want))
}

/// What to compare `video`'s subtitles with: subtitles marked as its source (by hand, or made
/// for it), else the subtitle file ending as chosen for its show or season (`ending`), else the
/// video's own whole subtitles.
pub fn reference_for(video: &Path, ending: Option<&str>) -> Result<Option<Reference>> {
    if let Some(r) = reference_beside(video) {
        remember_source(video, &r);
        return Ok(Some(r));
    }
    if let Some(f) = ending.and_then(|e| source_file(video, e)) {
        let r = Reference::from_subtitles_for(&f, Some(video)).ok();
        if let Some(r) = &r {
            remember_source(video, r);
        }
        return Ok(r);
    }
    // the source chosen is not there (left behind when the video was moved): its times as read
    // before
    let marked = content_key(video).is_some_and(|v| with_references(|m| m.contains_key(&v)));
    if (ending.is_some() || marked)
        && let Some(r) = remembered_source(video)
    {
        return Ok(Some(r));
    }
    reference_cached(video)
}

fn sources_file() -> Option<std::path::PathBuf> {
    Some(crate::tvmaze::DiskCache::default_dir()?.join("timing-sources.json"))
}

type Remembered = std::collections::HashMap<String, (String, Vec<(i64, i64)>)>;

fn with_sources<T>(f: impl FnOnce(&mut Remembered) -> T) -> T {
    static KNOWN: std::sync::Mutex<Option<Remembered>> = std::sync::Mutex::new(None);
    let mut guard = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(|| sources_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
    f(map)
}

/// Keeps the times of `video`'s timing source (by the video's size and time: also after it is
/// moved), so they serve when the source file is not beside it any more.
fn remember_source(video: &Path, r: &Reference) {
    let Some(v) = content_key(video) else { return };
    let spans: Vec<(i64, i64)> = r.spans.iter().map(|s| (s.start().as_i64(), s.end().as_i64())).collect();
    with_sources(|m| {
        if m.get(&v).is_some_and(|(l, s)| *l == r.label && *s == spans) {
            return;
        }
        m.insert(v, (r.label.clone(), spans));
        if let Some(p) = sources_file() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, serde_json::to_string(m).unwrap_or_default());
        }
    });
}

/// Whether the times of a timing source of `video` are kept (it can be checked without it).
pub fn has_kept_source(video: &Path) -> bool {
    content_key(video).is_some_and(|v| with_sources(|m| m.contains_key(&v)))
}

/// The times of `video`'s timing source as kept (see `remember_source`).
fn remembered_source(video: &Path) -> Option<Reference> {
    let v = content_key(video)?;
    with_sources(|m| m.get(&v).cloned()).map(|(label, spans)| Reference { spans: spans.into_iter().map(|(a, b)| span(a, b)).collect(), label: format!("{label} (kept)") })
}

/// Removes the kept times not used for half a year.
fn forget_old(dir: &Path) {
    let Some(limit) = std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(183 * 86_400)) else { return };
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < limit) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// A block of a track in an MKV: its time (in the file's units), duration, size.
struct Block {
    track: u64,
    time: i64,
    duration: Option<i64>,
    size: usize,
    /// The block's content, for the tracks asked for (else empty)
    data: Vec<u8>,
}

/// The blocks of `tracks` in an MKV, read straight from the file: of every other block only its
/// first bytes (the track number) are read, the rest is skipped. Reading a whole video through a
/// demuxer copies every frame and takes ~15 s for 4 GB; this reads a few MB.
fn subtitle_blocks(path: &Path, tracks: &[u64], keep: &[u64]) -> Result<Vec<Block>> {
    subtitle_blocks_until(path, tracks, keep, None)
}

/// As `subtitle_blocks`, stopping early when `enough` is given: once every track in `keep` has
/// that many lines, or after that many bytes of the file (whichever comes first).
fn subtitle_blocks_until(path: &Path, tracks: &[u64], keep: &[u64], enough: Option<(usize, u64)>) -> Result<Vec<Block>> {
    use std::io::{BufRead, BufReader, Read};
    const SEGMENT: u32 = 0x1853_8067;
    const CLUSTER: u32 = 0x1F43_B675;
    const TIMESTAMP: u32 = 0xE7;
    const SIMPLE_BLOCK: u32 = 0xA3;
    const BLOCK_GROUP: u32 = 0xA0;
    const BLOCK: u32 = 0xA1;
    const BLOCK_DURATION: u32 = 0x9B;
    // elements that end a cluster of unknown size
    const TOP: &[u32] = &[CLUSTER, 0x1C53_BB6B, 0x1254_C367, 0x1043_A770, 0x1941_A469, 0x114D_9B74, 0x1549_A966, 0x1654_AE6B];

    struct R {
        r: BufReader<std::fs::File>,
        pos: u64,
    }
    impl R {
        fn byte(&mut self) -> std::io::Result<u8> {
            let mut b = [0u8];
            self.r.read_exact(&mut b)?;
            self.pos += 1;
            Ok(b[0])
        }
        /// An element id (with its length marker) or a size (without it; None: unknown).
        fn vint(&mut self, keep_marker: bool) -> std::io::Result<(u64, bool)> {
            let first = self.byte()?;
            let len = first.leading_zeros() as usize + 1;
            if len > 8 {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "bad MKV number"));
            }
            let mut v = if keep_marker { u64::from(first) } else { u64::from(first) & (0xFF >> len) };
            let mut all_ones = v == (0xFF >> len) as u64;
            for _ in 1..len {
                let b = self.byte()?;
                all_ones &= b == 0xFF;
                v = (v << 8) | u64::from(b);
            }
            Ok((v, all_ones && !keep_marker))
        }
        fn id(&mut self) -> std::io::Result<u32> {
            Ok(self.vint(true)?.0 as u32)
        }
        fn size(&mut self) -> std::io::Result<Option<u64>> {
            let (v, unknown) = self.vint(false)?;
            Ok(if unknown { None } else { Some(v) })
        }
        fn uint(&mut self, len: u64) -> std::io::Result<u64> {
            let mut v = 0u64;
            for _ in 0..len {
                v = (v << 8) | u64::from(self.byte()?);
            }
            Ok(v)
        }
        fn skip(&mut self, n: u64) -> std::io::Result<()> {
            // within what is read already: no new read; otherwise a seek (nothing read in between)
            let buffered = self.r.buffer().len() as u64;
            if n <= buffered {
                self.r.consume(n as usize);
            } else {
                self.r.seek_relative(n as i64)?;
            }
            self.pos += n;
            Ok(())
        }
        /// A block's header: track, time relative to its cluster; its content when its track is
        /// in `keep` (a subtitle line, short), else skipped.
        fn block(&mut self, size: u64, keep: &[u64]) -> std::io::Result<(u64, i64, Vec<u8>)> {
            let start = self.pos;
            let (track, _) = self.vint(false)?;
            let rel = i16::from_be_bytes([self.byte()?, self.byte()?]);
            let mut data = Vec::new();
            if keep.contains(&track) && size < 64 * 1024 {
                let _flags = self.byte()?;
                let n = size.saturating_sub(self.pos - start) as usize;
                data = vec![0; n];
                self.r.read_exact(&mut data)?;
                self.pos += n as u64;
            } else {
                let used = self.pos - start;
                self.skip(size.saturating_sub(used))?;
            }
            Ok((track, i64::from(rel), data))
        }
    }

    let file = std::fs::File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut r = R { r: BufReader::with_capacity(64 * 1024, file), pos: 0 };
    let mut out = Vec::new();
    let eof = |e: &std::io::Error| e.kind() == std::io::ErrorKind::UnexpectedEof;
    let result = (|| -> std::io::Result<()> {
        // EBML header, then the segment
        let _ = r.id()?;
        let size = r.size()?.unwrap_or(0);
        r.skip(size)?;
        if r.id()? != SEGMENT {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "no MKV segment"));
        }
        let _ = r.size()?;
        let mut pending: Option<u32> = None;
        loop {
            if let Some((lines, bytes)) = enough
                && (r.pos > bytes || keep.iter().all(|k| out.iter().filter(|b: &&Block| b.track == *k && !b.data.is_empty()).count() >= lines))
            {
                return Ok(());
            }
            let id = match pending.take() {
                Some(id) => id,
                None => r.id()?,
            };
            let size = r.size()?;
            if id != CLUSTER {
                match size {
                    Some(n) => r.skip(n)?,
                    None => return Ok(()),
                }
                continue;
            }
            let end = size.map(|n| r.pos + n);
            let mut cluster_time = 0i64;
            while end.is_none_or(|e| r.pos < e) {
                let child = r.id()?;
                if end.is_none() && TOP.contains(&child) {
                    pending = Some(child);
                    break;
                }
                let Some(n) = r.size()? else { break };
                match child {
                    TIMESTAMP => cluster_time = r.uint(n)? as i64,
                    SIMPLE_BLOCK => {
                        let (track, rel, data) = r.block(n, keep)?;
                        if tracks.contains(&track) {
                            out.push(Block { track, time: cluster_time + rel, duration: None, size: n as usize, data });
                        }
                    }
                    BLOCK_GROUP => {
                        let group_end = r.pos + n;
                        let (mut found, mut duration) = (None, None);
                        while r.pos < group_end {
                            let gid = r.id()?;
                            let Some(gn) = r.size()? else { break };
                            match gid {
                                BLOCK => {
                                    let (track, rel, data) = r.block(gn, keep)?;
                                    found = Some((track, rel, gn, data));
                                }
                                BLOCK_DURATION => duration = Some(r.uint(gn)? as i64),
                                _ => r.skip(gn)?,
                            }
                        }
                        if let Some((track, rel, gn, data)) = found
                            && tracks.contains(&track)
                        {
                            out.push(Block { track, time: cluster_time + rel, duration, size: gn as usize, data });
                        }
                    }
                    _ => r.skip(n)?,
                }
            }
        }
    })();
    match result {
        // the end of the file ends the reading (also a file cut short)
        Err(e) if !eof(&e) => Err(anyhow::Error::new(e).context("cannot read the video as MKV")),
        _ => Ok(out),
    }
}

/// What the subtitles are compared with.
#[derive(Clone)]
pub struct Reference {
    spans: Vec<TimeSpan>,
    /// "track 3 (en)"
    pub label: String,
}

/// How the subtitles fit the video.
#[derive(Clone, Debug, PartialEq)]
pub enum Fit {
    /// Off by at most the tolerance: left as they are
    Fine,
    /// To be fixed: the most common shift (ms), how many parts with their own shift, a frame
    /// rate change (e.g. 25 → 23.976)
    Off { shift: i64, parts: usize, speed: Option<f64> },
    /// The result is not to be trusted (little of it matches the video)
    Unsure,
}

/// The fix found for a subtitle file.
pub struct Sync {
    pub fit: Fit,
    /// How much of the subtitles' time overlaps the reference, before and after (0..1)
    pub before: f64,
    pub after: f64,
    /// The shift most lines get (ms; after a frame rate change)
    pub shift: i64,
    /// Each line's new times (ms)
    times: Vec<(i64, i64)>,
}

impl Sync {
    /// The fixed file (bytes).
    pub fn fixed(&self, subs: &Subtitles) -> Vec<u8> {
        subs.retimed(&self.times)
    }
}

/// Puts `bytes` in place of `path`; the old file goes to the Recycle Bin (where it went there is
/// given back, for undo).
pub fn replace_with(path: &Path, bytes: &[u8], owner: isize) -> std::result::Result<std::path::PathBuf, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!("{name}.episodist.tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let ops = [crate::fsops::Op::Move { from: tmp.clone(), to: path.to_path_buf(), replace: true }];
    let mut done = crate::fsops::perform(&ops, owner);
    match done.results.remove(0) {
        Ok(()) => Ok(done.trashed.into_iter().find(|(p, _)| p == path).map(|(_, bin)| bin).unwrap_or_default()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Frame rate changes worth trying (subtitles made for another frame rate drift away).
const SPEEDS: &[f64] = &[1.0, 25.0 / 23.976, 23.976 / 25.0, 25.0 / 24.0, 24.0 / 25.0, 24.0 / 23.976, 23.976 / 24.0];

/// Aligns `subs` to `reference`. `tolerance` (ms): a line moved by at most this much counts as fitting.
pub fn align(subs: &Subtitles, reference: &Reference, tolerance: i64) -> Sync {
    let list = subs.spans();
    let before = overlap(&reference.spans, &list);
    // a frame rate change first (as alass does): the scale with the best plain overlap
    let scaled = |k: f64| -> Vec<TimeSpan> {
        subs.cues.iter().map(|c| span((c.start as f64 * k) as i64, (c.end as f64 * k) as i64)).collect()
    };
    let speed = SPEEDS
        .iter()
        .copied()
        .map(|k| {
            let (_, score) = alass_core::align_nosplit(&reference.spans, &scaled(k), alass_core::overlap_scoring, alass_core::NoProgressHandler);
            (k, score)
        })
        .fold((1.0, f64::MIN), |best, (k, s)| if s > best.1 * 1.01 { (k, s) } else { best })
        .0;
    let base = scaled(speed);
    let (shifts, _) = alass_core::align(&reference.spans, &base, 7.0, Some(1.0), alass_core::standard_scoring, alass_core::NoProgressHandler);
    // after the frame rate change: the shift of each line (the same within a part)
    let shifts: Vec<i64> = shifts.iter().map(TimeDelta::as_i64).collect();
    // each line's new times: rescaled (start and end alike), then shifted
    let times: Vec<(i64, i64)> = subs
        .cues
        .iter()
        .zip(&shifts)
        .map(|(c, d)| ((c.start as f64 * speed).round() as i64 + d, (c.end as f64 * speed).round() as i64 + d))
        .collect();
    let deltas: Vec<i64> = subs.cues.iter().zip(&times).map(|(c, t)| (t.0 - c.start).abs().max((t.1 - c.end).abs())).collect();
    let moved: Vec<TimeSpan> = times.iter().map(|&(a, b)| span(a, b)).collect();
    let after = overlap(&reference.spans, &moved);
    let worst = deltas.iter().copied().max().unwrap_or(0);
    // moving them gains nothing over how they lie, and they lie well: they fit as they are (a
    // line or two "off" by a little more than the tolerance is the matching's noise)
    let as_good = before >= 0.5 && after <= before + 0.002;
    let fit = if worst <= tolerance || as_good {
        Fit::Fine
    } else if after < 0.5 || after < before {
        Fit::Unsure
    } else {
        let shift = most_common(&shifts);
        let parts = 1 + shifts.windows(2).filter(|w| (w[0] - w[1]).abs() > tolerance).count();
        let speed = (speed != 1.0).then_some(speed);
        if std::env::var_os("EPISODIST_DEBUG").is_some() {
            eprintln!("speed {speed:?} parts {parts} shift {shift} worst {worst}");
        }
        if parts > 6 { Fit::Unsure } else { Fit::Off { shift, parts, speed } }
    };
    Sync { fit, before, after, times, shift: most_common(&shifts) }
}

/// The share of the subtitles' time that lies within the reference's lines.
fn overlap(reference: &[TimeSpan], list: &[TimeSpan]) -> f64 {
    let mut refs: Vec<(i64, i64)> = reference.iter().map(|s| (s.start().as_i64(), s.end().as_i64())).collect();
    refs.sort();
    let (mut total, mut shared) = (0i64, 0i64);
    for s in list {
        let (a, b) = (s.start().as_i64(), s.end().as_i64());
        total += b - a;
        let first = refs.partition_point(|r| r.1 <= a);
        for r in &refs[first..] {
            if r.0 >= b {
                break;
            }
            shared += r.1.min(b) - r.0.max(a);
        }
    }
    if total == 0 { 0.0 } else { (shared as f64 / total as f64).min(1.0) }
}

/// The shift most lines have (rounded to 10 ms).
fn most_common(deltas: &[i64]) -> i64 {
    let mut counts: std::collections::HashMap<i64, usize> = Default::default();
    for d in deltas {
        *counts.entry((d / 10) * 10).or_default() += 1;
    }
    counts.into_iter().max_by_key(|&(d, n)| (n, -d.abs())).map_or(0, |(d, _)| d)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "1\r\n00:00:01,000 --> 00:00:02,500\r\nAhoj\r\n\r\n2\r\n00:01:00,000 --> 00:01:03,000\r\nČau\r\n";

    #[test]
    fn times_are_read_and_written_back_alike() {
        let subs = Subtitles { bytes: SRT.as_bytes().to_vec(), format: Format::Srt, cues: parse(SRT.as_bytes(), Format::Srt) };
        assert_eq!(subs.cues.len(), 2);
        assert_eq!((subs.cues[1].start, subs.cues[1].end), (60_000, 63_000));
        let out = String::from_utf8(subs.retimed(&[(2250, 3750), (61_250, 64_250)])).unwrap();
        assert_eq!(out, SRT.replace("00:00:01,000 --> 00:00:02,500", "00:00:02,250 --> 00:00:03,750").replace("00:01:00,000 --> 00:01:03,000", "00:01:01,250 --> 00:01:04,250"));
        let ass = "Dialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,Ahoj\n";
        let cues = parse(ass.as_bytes(), Format::Ass);
        assert_eq!((cues[0].start, cues[0].end), (1000, 2500));
        assert_eq!(format_time(61_250, Format::Ass, ""), "0:01:01.25");
        assert_eq!(time_ms(b"02:03.456"), Some(123_456));
    }

    #[test]
    fn finds_a_shift_and_leaves_what_fits() {
        // a reference of 300 lines of varying length and gap
        let mut refs = Vec::new();
        let mut t = 5_000i64;
        for i in 0..300 {
            let len = 900 + (i * 377 % 2100);
            refs.push((t, t + len));
            t += len + 300 + (i * 211 % 1700);
        }
        let reference = Reference { spans: refs.iter().map(|&(a, b)| span(a, b)).collect(), label: String::new() };
        let make = |shift: i64| {
            let mut text = String::new();
            for (i, (a, b)) in refs.iter().enumerate() {
                let f = |ms: i64| format_time(ms, Format::Srt, "");
                text += &format!("{}\n{} --> {}\nx\n\n", i + 1, f(a + shift), f(b + shift));
            }
            Subtitles { cues: parse(text.as_bytes(), Format::Srt), bytes: text.into_bytes(), format: Format::Srt }
        };
        let fits = align(&make(40), &reference, 150);
        assert_eq!(fits.fit, Fit::Fine);
        let off = align(&make(-1700), &reference, 150);
        match off.fit {
            Fit::Off { shift, parts, speed } => {
                assert!((shift - 1700).abs() <= 20, "{shift}");
                assert_eq!((parts, speed), (1, None));
            }
            other => panic!("{other:?}"),
        }
        assert!(off.after > 0.9 && off.before < 0.5, "{} {}", off.before, off.after);
    }
}

#[cfg(test)]
mod mkv_tests {
    /// The quick reading finds the same subtitle blocks as reading every frame (set EPISODIST_MKV).
    #[test]
    #[ignore]
    fn quick_reading_matches_the_demuxer() {
        use matroska_demuxer::{Frame, MatroskaFile, TrackType};
        let Some(path) = std::env::var_os("EPISODIST_MKV") else { return };
        let path = std::path::PathBuf::from(path);
        let t = std::time::Instant::now();
        let mut mkv = MatroskaFile::open(std::io::BufReader::new(std::fs::File::open(&path).unwrap())).unwrap();
        let tracks: Vec<u64> = mkv.tracks().iter().filter(|t| t.track_type() == TrackType::Subtitle).map(|t| t.track_number().get()).collect();
        let mut slow = Vec::new();
        let mut f = Frame::default();
        while mkv.next_frame(&mut f).unwrap() {
            if tracks.contains(&f.track) {
                slow.push((f.track, f.timestamp as i64, f.duration.map(|d| d as i64)));
            }
        }
        let slow_took = t.elapsed();
        let t = std::time::Instant::now();
        let quick: Vec<(u64, i64, Option<i64>)> = super::subtitle_blocks(&path, &tracks, &[]).unwrap().into_iter().map(|b| (b.track, b.time, b.duration)).collect();
        eprintln!("demuxer {} blocks in {slow_took:?}, quick {} blocks in {:?}", slow.len(), quick.len(), t.elapsed());
        let mut a = slow.clone();
        let mut b = quick.clone();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    #[ignore]
    fn tracks_and_languages() {
        let Some(path) = std::env::var_os("EPISODIST_MKV") else { return };
        let e = super::embedded_from_mkv(std::path::Path::new(&path)).unwrap();
        for t in &e.tracks {
            eprintln!("{t:?}");
        }
    }
}

#[cfg(test)]
mod decode_tests {
    #[test]
    fn decodes_windows_1250_and_utf8() {
        // "Příliš žluťoučký" in Windows-1250
        let cp = [0x50, 0xF8, 0xED, 0x6C, 0x69, 0x9A, 0x20, 0x9E, 0x6C, 0x75, 0x9D, 0x6F, 0x75, 0xE8, 0x6B, 0xFD];
        assert_eq!(super::decode(&cp), "Příliš žluťoučký");
        assert_eq!(super::decode("Příliš".as_bytes()), "Příliš");
        assert_eq!(super::decode(&[0xEF, 0xBB, 0xBF, b'a']), "a");
    }
}

#[cfg(test)]
mod vobsub_tests {
    use super::*;

    #[test]
    fn idx_times() {
        assert_eq!(idx_time("00:01:02:345"), Some(62_345));
        assert_eq!(idx_time("01:00:00:000"), Some(3_600_000));
        assert_eq!(idx_time("1:2"), None);
    }

    /// A real VobSub (EPISODIST_VOBSUB=…\x.idx): its lines' times.
    #[test]
    #[ignore]
    fn real_vobsub() {
        let p = std::path::PathBuf::from(std::env::var("EPISODIST_VOBSUB").unwrap());
        let r = Reference::from_subtitles(&p).unwrap();
        println!("{}", r.summary());
        let shown: Vec<i64> = r.spans.iter().map(|s| s.end().as_i64() - s.start().as_i64()).collect();
        println!("lines {}, first durations {:?}", shown.len(), &shown[..10.min(shown.len())]);
    }
}

#[cfg(test)]
mod text_sub_tests {
    use super::*;

    #[test]
    fn micro_dvd_with_its_rate() {
        let bytes = b"{1}{1}25\n{250}{300}Hello\n{500}{550}World|again\n".to_vec();
        let format = text_sub_format(&bytes, None).unwrap();
        assert_eq!(format, Format::MicroDvd(25.0));
        let cues = parse(&bytes, format);
        assert_eq!(cues.iter().map(|c| (c.start, c.end)).collect::<Vec<_>>(), vec![(10_000, 12_000), (20_000, 22_000)]);
        // moved by a second: frames again, the rest as it was
        let subs = Subtitles { bytes: bytes.clone(), format, cues };
        let out = subs.retimed(&[(11_000, 13_000), (21_000, 23_000)]);
        assert_eq!(String::from_utf8(out).unwrap(), "{1}{1}25\n{275}{325}Hello\n{525}{575}World|again\n");
    }

    #[test]
    fn micro_dvd_without_a_rate_needs_the_video() {
        assert!(text_sub_format(b"{250}{300}Hello\n", None).is_err());
    }

    #[test]
    fn sub_viewer() {
        let bytes = b"[INFORMATION]\n00:00:10.00,00:00:12.50\nHello\n\n00:00:20.00,00:00:22.00\nWorld\n".to_vec();
        let format = text_sub_format(&bytes, None).unwrap();
        assert_eq!(format, Format::SubViewer);
        let cues = parse(&bytes, format);
        assert_eq!(cues.iter().map(|c| (c.start, c.end)).collect::<Vec<_>>(), vec![(10_000, 12_500), (20_000, 22_000)]);
        let subs = Subtitles { bytes: bytes.clone(), format, cues };
        let out = String::from_utf8(subs.retimed(&[(11_000, 13_500), (21_000, 23_000)])).unwrap();
        assert!(out.contains("00:00:11.00,00:00:13.50") && out.contains("00:00:21.00,00:00:23.00"), "{out}");
    }

    #[test]
    fn vobsub_sub_is_no_text() {
        assert!(text_sub_format(&[0, 0, 1, 0xBA, 0x44], None).is_err());
    }
}

#[cfg(test)]
mod video_fps_tests {
    /// A real video (EPISODIST_VIDEO=…\x.mkv): its frame rate.
    #[test]
    #[ignore]
    fn real_video_fps() {
        let p = std::path::PathBuf::from(std::env::var("EPISODIST_VIDEO").unwrap());
        println!("fps {:?}", super::video_fps(&p));
    }
}

#[cfg(test)]
mod compare_tests {
    use super::*;

    /// Subtitles (EPISODIST_SUBS=a.srt;b.srt) against a reference (EPISODIST_REF=…\x.idx): how
    /// each fits.
    #[test]
    #[ignore]
    fn real_compare() {
        let r = Reference::from_subtitles(std::path::Path::new(&std::env::var("EPISODIST_REF").unwrap())).unwrap();
        for p in std::env::var("EPISODIST_SUBS").unwrap().split(';') {
            let subs = Subtitles::read(std::path::Path::new(p)).unwrap();
            let s = align(&subs, &r, 150);
            println!("{p}: {:?} shift {} overlap {:.3} → {:.3}, lines {}", s.fit, s.shift, s.before, s.after, subs.cues.len());
        }
    }
}
